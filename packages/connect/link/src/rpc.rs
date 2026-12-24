// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! The WebSocket protocol: pairing, then JSON requests mirroring `PrinterHost`.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use futures::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use sx_connect::services::{HomeAssistantPlugin, SpoolmanPlugin};
use sx_connect::{
    ApprovalGate, ApprovalToken, Error as ConnectError, JobFile, JobKind, PrinterConfig, PrinterConnector,
    PrinterEvent, PrinterSession, PrinterStatus, SecretStore, ServicePlugin,
};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::advert::MdnsConfig;
use crate::camera;
use crate::fleets::{FleetError, Fleets};
use crate::hub::{Hub, Loaded};
use crate::hub_rpc;
use crate::inbox::{ClaimError, Inbox};
use crate::lan::{DEFAULT_PAIR_PORT, Lan, MAX_FRAME, PairLimits};
use crate::net::{is_lan_host, origin_allowed};
use crate::pairing::PairingCode;
use crate::roles::{self, Role};

const MAX_MESSAGE: usize = 256 * 1024 * 1024;
const MAX_PAIR_ATTEMPTS: u32 = 5;
const GLOBAL_FAILURES: u32 = 10;
const LOCKOUT: Duration = Duration::from_secs(60);

/// How often a watched printer whose connected app does not answer is tried again.
const APP_RETRY: Duration = Duration::from_secs(5);

/// Agents the agent code may remember at once.
const MAX_REMEMBERED_AGENTS: usize = 32;

pub(crate) struct Bridge {
    gate: Arc<dyn ApprovalGate>,
    secrets: Arc<dyn SecretStore>,
    code: PairingCode,
    agent_code: PairingCode,
    /// The detector code: in memory only, never on disk, handed to the detector the app spawns
    /// (`Link::fresh_watch_code`).
    pub(crate) watch_code: StdMutex<PairingCode>,
    identity: crate::identity::HubIdentity,
    pub(crate) extra_origins: Vec<String>,
    port: u16,
    connectors: Vec<Box<dyn PrinterConnector>>,
    pub(crate) printers: Mutex<HashMap<String, Registered>>,
    sessions: Mutex<HashMap<String, Arc<dyn PrinterSession>>>,
    /// Per printer: held while a session is being opened.
    connecting: Mutex<HashMap<String, Opening>>,
    /// One camera connection per printer, shared by every reader (`feeds.rs`).
    pub(crate) feeds: Arc<crate::feeds::Feeds>,
    pub(crate) services: Mutex<HashMap<String, ServiceConfig>>,
    /// Counts changes to the connected apps printers are reached through (`app_changed`).
    apps_changed: tokio::sync::watch::Sender<u64>,
    pub(crate) fleets: Mutex<Fleets>,
    pub(crate) broker: Option<Arc<sx_permit::ApprovalBroker>>,
    pub(crate) inbox: Option<Arc<Inbox>>,
    pub(crate) lan: Arc<Lan>,
    mdns: MdnsConfig,
    failures: StdMutex<(u32, Option<Instant>)>,
    pub(crate) hub: Hub,
    /// Numbers connections, so a card can be traced to the connection that registered it.
    next_conn: AtomicU64,
    /// Request id to the connection that registered it, for cards agents raise.
    pub(crate) card_owners: StdMutex<HashMap<String, u64>>,
    /// Request id to the partner app that raised it, by the name its key was made with. The hub
    /// adds it to the card as `partner`, so the app can say who asked without reading the
    /// partner's own lines.
    pub(crate) card_partners: StdMutex<HashMap<String, String>>,
    /// Request id to who raised it: the role and the key (client id) or pairing that asked. A partner
    /// phone never approves a card a partner app raised (`remote_rpc::phone_may_approve`).
    pub(crate) card_raisers: StdMutex<HashMap<String, CardRaiser>>,
    /// Agent work waiting for a person's answer.
    pub(crate) agent_work: crate::agent_work::Waiting,
    /// Remote start's working state: file heat read once per file, starts approved from afar, and
    /// queued plates' cards a client asked for.
    pub(crate) remote_start: crate::remote_start::State,
    /// Live connections of remembered clients, so revoking a key closes them at once.
    pub(crate) live_clients: StdMutex<Vec<(String, mpsc::UnboundedSender<Message>)>>,
    /// The app link's host and the agent calls in flight (`app_link.rs`).
    pub(crate) app_link: crate::app_link::Link,
    /// Pairings the hub answers over the relay, and the relay connection.
    pub(crate) remote: crate::remote::Remote,
    /// Names Bambu Lab printers announce for themselves (SSDP `DevName`), by serial. Heard by a
    /// search or a probe the person started, or by asking the one printer (`ask_own_name`); the hub
    /// never listens for them on the network on its own.
    own_names: StdMutex<crate::own_names::OwnNames>,
    /// The serials asked for their name since the hub started: once each per launch.
    names_asked: StdMutex<HashSet<String>>,
    /// The ports a Bambu Lab printer answers that question on (2021 and 1990).
    name_ports: Vec<u16>,
}

pub(crate) struct Registered {
    pub(crate) config: PrinterConfig,
    pub(crate) info: Value,
}

pub(crate) struct ServiceConfig {
    pub(crate) base_url: String,
    pub(crate) secret_ref: Option<String>,
}

impl Bridge {
    #[allow(clippy::too_many_arguments)] // Each argument is a separate dependency of the bridge.
    pub(crate) fn new(
        gate: Arc<dyn ApprovalGate>,
        secrets: Arc<dyn SecretStore>,
        code: PairingCode,
        agent_code: PairingCode,
        watch_code: PairingCode,
        identity: crate::identity::HubIdentity,
        extra_origins: Vec<String>,
        port: u16,
        broker: Option<Arc<sx_permit::ApprovalBroker>>,
        inbox: Option<Arc<Inbox>>,
        pair_limits: PairLimits,
        mdns: MdnsConfig,
        lan_bind: Option<std::net::IpAddr>,
        discovery_bind: Option<std::net::IpAddr>,
        name_ports: Vec<u16>,
        hub: Hub,
        loaded: Loaded,
    ) -> Self {
        let connectors = sx_connect::registry_with(
            gate.clone(),
            discovery_bind.unwrap_or(std::net::Ipv4Addr::UNSPECIFIED.into()),
        );
        let lan = Arc::new(Lan::new(
            pair_limits,
            extra_origins.clone(),
            mdns.clone(),
            lan_bind,
        ));
        let printers = loaded
            .printers
            .into_iter()
            .map(|p| {
                (
                    p.config.id.clone(),
                    Registered {
                        config: p.config,
                        info: p.info,
                    },
                )
            })
            .collect();
        let services = loaded
            .services
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    ServiceConfig {
                        base_url: v.base_url,
                        secret_ref: v.secret_ref,
                    },
                )
            })
            .collect();
        let remote = crate::remote::Remote::load(hub.dir.as_ref(), secrets.as_ref());
        Self {
            gate,
            secrets,
            code,
            agent_code,
            watch_code: StdMutex::new(watch_code),
            identity,
            extra_origins,
            port,
            connectors,
            printers: Mutex::new(printers),
            sessions: Mutex::new(HashMap::new()),
            connecting: Mutex::new(HashMap::new()),
            feeds: Arc::default(),
            services: Mutex::new(services),
            apps_changed: tokio::sync::watch::Sender::new(0),
            fleets: Mutex::new(loaded.fleets),
            broker,
            inbox,
            lan,
            mdns,
            failures: StdMutex::new((0, None)),
            hub,
            next_conn: AtomicU64::new(1),
            card_owners: StdMutex::new(HashMap::new()),
            card_partners: StdMutex::new(HashMap::new()),
            card_raisers: StdMutex::new(HashMap::new()),
            agent_work: crate::agent_work::Waiting::default(),
            remote_start: crate::remote_start::State::default(),
            live_clients: StdMutex::new(Vec::new()),
            app_link: crate::app_link::Link::default(),
            remote,
            own_names: StdMutex::new(crate::own_names::OwnNames::default()),
            names_asked: StdMutex::new(HashSet::new()),
            name_ports,
        }
    }

    /// Keeps the names Bambu Lab printers announced for themselves, by serial.
    pub(crate) fn remember_names(&self, found: &[sx_connect::DiscoveredPrinter]) {
        self.own_names
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remember(found);
    }

    fn own_name(&self, serial: &str) -> Option<String> {
        self.own_names
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(serial)
            .map(str::to_owned)
    }

    /// The hub's own public key (`hub-key.pub`), for clients to pin.
    pub(crate) fn hub_key(&self) -> String {
        self.identity.public_b64()
    }

    pub(crate) fn secrets(&self) -> &dyn SecretStore {
        self.secrets.as_ref()
    }

    pub(crate) fn secrets_ref(&self) -> &dyn sx_connect::Secrets {
        self.secrets.as_ref()
    }

    pub(crate) fn secrets_ref_store(&self) -> &dyn SecretStore {
        self.secrets.as_ref()
    }

    /// Registered printer ids with their `PrinterInfo` JSON.
    pub(crate) async fn printer_infos(&self) -> Vec<(String, Value)> {
        let mut v: Vec<(String, Value)> = self
            .printers
            .lock()
            .await
            .iter()
            .map(|(id, r)| (id.clone(), r.info.clone()))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    pub(crate) async fn has_printer(&self, id: &str) -> bool {
        self.printers.lock().await.contains_key(id)
    }

    fn locked(&self) -> bool {
        let mut f = self
            .failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match f.1 {
            Some(until) if until > Instant::now() => true,
            Some(_) => {
                *f = (0, None);
                false
            }
            None => false,
        }
    }

    fn record_failure(&self) {
        let mut f = self
            .failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f.0 += 1;
        if f.0 >= GLOBAL_FAILURES {
            f.1 = Some(Instant::now() + LOCKOUT);
        }
    }

    fn host_ok(&self, host: &str) -> bool {
        let p = self.port;
        host == format!("127.0.0.1:{p}") || host == format!("localhost:{p}")
    }
}

/// Who raised a card, by role: the app, an agent key, a partner app (its key or one of its phones) or one
/// of our phones. Kept per card so the partner phone rule goes by the raiser's role, never by a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RaiserRole {
    App,
    Agent,
    Partner,
    Phone,
}

/// Who raised a card: its role, and the key's client id or the phone's pairing id when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CardRaiser {
    pub role: RaiserRole,
    pub id: Option<String>,
}

impl CardRaiser {
    /// The role of a hub connection that raises a card: a partner app key, the app, or an agent key.
    pub(crate) fn role_of(partner: bool, role: Role) -> RaiserRole {
        if partner {
            RaiserRole::Partner
        } else if role == Role::App {
            RaiserRole::App
        } else {
            RaiserRole::Agent
        }
    }
}

/// Forgets who raised each card, and the partner each names, once the broker no longer holds the card
/// open (decided or expired), so both maps keep only cards still waiting.
pub(crate) fn forget_closed_cards(
    broker: &sx_permit::ApprovalBroker,
    raisers: &mut HashMap<String, CardRaiser>,
    partners: &mut HashMap<String, String>,
) {
    raisers.retain(|id, _| broker.is_open(id));
    partners.retain(|id, _| broker.is_open(id));
}

impl Bridge {
    /// [`forget_closed_cards`] on this hub's maps, after a decision and on every watch tick (expiry).
    pub(crate) fn forget_closed_cards(&self) {
        if let Some(broker) = &self.broker {
            forget_closed_cards(
                broker,
                &mut crate::hub::lock(&self.card_raisers),
                &mut crate::hub::lock(&self.card_partners),
            );
        }
    }
}

/// Error body sent to the client: `{ code, message }`, codes from `PrinterErrorCode` plus
/// `bad_request`, `locked` and `unauthorized`.
#[derive(Debug, Clone)]
pub(crate) struct RpcError {
    pub(crate) code: String,
    pub(crate) message: String,
    /// Structured facts the app attached to a refusal; sent on as `error.details`.
    pub(crate) details: Option<Value>,
}

impl RpcError {
    pub(crate) fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            details: None,
        }
    }

    pub(crate) fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
}

impl From<FleetError> for RpcError {
    fn from(e: FleetError) -> Self {
        match e {
            FleetError::NotFound(m) => RpcError::new("not_found", m),
            FleetError::Invalid(m) => RpcError::new("protocol", m),
        }
    }
}

impl From<ConnectError> for RpcError {
    fn from(e: ConnectError) -> Self {
        let code = serde_json::to_value(e.code())
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "protocol".to_owned());
        // A tunnel's refusal keeps its reason, so the app and clients say which one in plain words.
        let details = e.tunnel_problem().map(|t| json!({ "tunnelProblem": t }));
        Self {
            code,
            message: e.to_string(),
            details,
        }
    }
}

impl RpcError {
    /// The remote tunnel's reason, when this error is one of its refusals (`{ tunnelProblem }` in the details).
    pub(crate) fn tunnel_problem(&self) -> Option<Value> {
        self.details.as_ref()?.get("tunnelProblem").cloned()
    }
}

pub(crate) type Rpc<T> = Result<T, RpcError>;

#[allow(clippy::too_many_lines)] // One loop: handshake, pairing, dispatch and cleanup.
pub(crate) async fn handle_connection(bridge: Arc<Bridge>, stream: TcpStream) {
    // The page's origin, kept so only the desktop app's window can host the app link.
    let origin = Arc::new(StdMutex::new(None::<String>));
    let check = {
        let bridge = bridge.clone();
        let origin = origin.clone();
        #[allow(clippy::result_large_err)] // Same callback trait.
        move |req: &Request, resp: Response| {
            *crate::hub::lock(&origin) = req
                .headers()
                .get("origin")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            handshake_check(&bridge, req, resp)
        }
    };
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_MESSAGE);
    cfg.max_frame_size = Some(MAX_MESSAGE);
    let Ok(ws) = tokio_tungstenite::accept_hdr_async_with_config(stream, check, Some(cfg)).await else {
        return;
    };
    let (mut sink, mut source) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    let queued = Arc::new(AtomicUsize::new(0));
    let written = queued.clone();
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            let size = if let Message::Binary(b) = &m { b.len() } else { 0 };
            let sent = sink.send(m).await;
            if size > 0 {
                // Camera frames are counted when queued and released here, so the stream task can see a backlog.
                written.fetch_sub(size, Ordering::Relaxed);
            }
            if sent.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    let mut conn = Conn {
        hello: None,
        pake: None,
        id: bridge.next_conn.fetch_add(1, Ordering::Relaxed),
        role: Role::Agent,
        paired: false,
        attempts: 0,
        subs: HashMap::new(),
        next_sub: 1,
        streams: HashMap::new(),
        next_stream: 1,
        queued,
        client: None,
        partner: None,
        detector: false,
        origin: crate::hub::lock(&origin).take(),
    };
    while let Some(Ok(msg)) = source.next().await {
        let Message::Text(text) = msg else {
            if matches!(msg, Message::Close(_)) {
                break;
            }
            continue;
        };
        let (id, method, params) = match parse_request(text.as_str()) {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.send(reply(&Value::Null, Err(e)));
                continue;
            }
        };
        // The hub proves who it is before a client sends any code (identity.rs).
        if method == "hello" {
            let out = bridge.identity.hello(&params, bridge.port).map(|(r, h)| {
                conn.hello = Some(h);
                r
            });
            let _ = tx.send(reply(&id, out));
            continue;
        }
        if !conn.paired {
            if method != "pair" {
                let _ = tx.send(reply(&id, Err(RpcError::new("unauthorized", "pair first"))));
                continue;
            }
            // A remembered key is 32 random bytes, so it cannot be guessed and is accepted even while
            // code pairing is locked: wrong codes from someone else never lock out a known client.
            let by_key = params
                .get("clientKey")
                .and_then(Value::as_str)
                .and_then(|k| bridge.hub.client_for_key(k));
            // A code sent in clear has already crossed the socket to whatever answered, and a
            // version 1 proof (an HMAC of the code) lets whatever answered test codes offline. Every
            // current client runs the code exchange instead, so both are refused without being
            // compared: the refusal says nothing about the code.
            if by_key.is_none() && (params.get("code").is_some() || params.get("proof").is_some()) {
                conn.attempts += 1;
                let _ = tx.send(reply(
                    &id,
                    Err(RpcError::new(
                        "unauthorized",
                        "this hub no longer takes a pairing code or a version 1 proof; update the app or tool you are connecting with",
                    )),
                ));
                if conn.attempts >= MAX_PAIR_ATTEMPTS {
                    break;
                }
                continue;
            }
            let mut by_code: Option<(Role, [u8; 32])> = None;
            if by_key.is_none() {
                if bridge.locked() {
                    let _ = tx.send(reply(
                        &id,
                        Err(RpcError::new(
                            "locked",
                            "too many wrong codes, try again in a minute",
                        )),
                    ));
                    break;
                }
                // First step of the code exchange (CPace, sx-cpace): answer the client's message
                // once per code. A run gives the client one guess, checked at its confirm.
                if let Some(ya) = params.get("pake") {
                    let out = pake_answer(&bridge, conn.hello.as_ref(), ya).map(|(answer, r)| {
                        conn.pake = Some(answer);
                        r
                    });
                    let _ = tx.send(reply(&id, out));
                    continue;
                }
                let tags: Vec<(&str, Vec<u8>)> = params
                    .get("confirm")
                    .and_then(Value::as_object)
                    .map(|o| {
                        o.iter()
                            .filter_map(|(k, v)| Some((k.as_str(), B64.decode(v.as_str()?).ok()?)))
                            .collect()
                    })
                    .unwrap_or_default();
                by_code = conn
                    .pake
                    .take()
                    .and_then(|a| a.check(&tags))
                    .and_then(|(role, confirm)| {
                        let role = match role {
                            "app" => Role::App,
                            "agent" => Role::Agent,
                            "watch" => Role::Watch,
                            _ => return None,
                        };
                        Some((role, confirm))
                    });
            }
            let role = by_key.as_ref().map(|(_, r, _)| *r).or(by_code.map(|(r, _)| r));
            if let Some(role) = role {
                let partner = by_key.as_ref().and_then(|(_, _, p)| p.clone());
                // A client may ask for the narrower role, never a wider one. A partner app stays an
                // agent: the detector's reports could pause a print with no card.
                let granted = role;
                let role = if partner.is_some() {
                    Role::Agent
                } else {
                    roles::narrowed(role, params.get("role").and_then(Value::as_str))
                };
                // Only the detector code (handed over stdin at start) or a detector key the person made in
                // the app: the app code narrowed to watch may sit in a file on a headless hub.
                conn.detector = role == Role::Watch && granted == Role::Watch && partner.is_none();
                // Each remembered agent can ask the person through the app link, so the agent code
                // remembers only so many; the person revokes old ones in Settings.
                if by_code.is_some()
                    && role == Role::Agent
                    && params.get("remember").and_then(Value::as_bool) == Some(true)
                    && bridge.hub.agent_clients() >= MAX_REMEMBERED_AGENTS
                {
                    let _ = tx.send(reply(
                        &id,
                        Err(RpcError::new(
                            "too_many",
                            format!(
                                "this bridge already remembers {MAX_REMEMBERED_AGENTS} agents; revoke one in {} Settings, Printer bridge, Devices",
                                crate::app_name()
                            ),
                        )),
                    ));
                    continue;
                }
                conn.paired = true;
                conn.role = role;
                if let Some((client_id, _, _)) = &by_key {
                    tie_to_client(&bridge, &mut conn, &tx, client_id);
                }
                let mut out = serde_json::Map::new();
                out.insert("paired".into(), json!(true));
                out.insert("role".into(), json!(role.as_str()));
                if partner.is_some() {
                    out.insert("partner".into(), json!(true));
                }
                conn.partner = partner;
                // The hub's half of the key confirmation: proof that it holds the same code.
                if let Some((_, confirm)) = &by_code {
                    out.insert("confirm".into(), json!(B64.encode(confirm)));
                }
                // A client that pairs with a code can ask to be remembered, so it can come back
                // after the hub restarts without the code. The key is shown once.
                if by_code.is_some() && params.get("remember").and_then(Value::as_bool) == Some(true) {
                    let name = params.get("name").and_then(Value::as_str).unwrap_or("client");
                    let (key, client_id) = bridge.hub.remember_client(name, role);
                    tie_to_client(&bridge, &mut conn, &tx, &client_id);
                    out.insert("clientKey".into(), json!(key));
                    out.insert("clientId".into(), json!(client_id));
                    hub_rpc::save(&bridge).await;
                }
                let _ = tx.send(reply(&id, Ok(Value::Object(out))));
                // After the reply, so a client sees phone frames that waited for it as events.
                forward_events(&bridge, &mut conn, &tx);
            } else {
                if params.get("clientKey").is_none() {
                    bridge.record_failure();
                }
                conn.attempts += 1;
                let _ = tx.send(reply(
                    &id,
                    Err(RpcError::new("unauthorized", "wrong pairing code")),
                ));
                if conn.attempts >= MAX_PAIR_ATTEMPTS {
                    break;
                }
            }
            continue;
        }
        // A revoked key gets nothing more, even before its close frame goes out.
        if let Some(c) = &conn.client
            && !crate::hub::lock(&bridge.hub.clients).iter().any(|r| &r.id == c)
        {
            let _ = tx.send(Message::Close(None));
            break;
        }
        // A print on its way to one printer never holds a pause or a stop of another: a call that can
        // take minutes runs beside the ones after it, and its reply goes out when it is done.
        if is_long(&method) && permitted(&conn, &method).is_ok() {
            let (bridge, tx) = (bridge.clone(), tx.clone());
            tokio::spawn(async move {
                let out = long_call(&bridge, &method, &params).await;
                let _ = tx.send(reply(&id, out));
            });
            continue;
        }
        let out = dispatch(&bridge, &mut conn, &tx, &method, params).await;
        let _ = tx.send(reply(&id, out));
    }
    if bridge.app_link.closed(conn.id) {
        // mimir's question cannot be answered from a phone while the app is closed.
        bridge
            .hub
            .emit("mimir.question", json!({ "live": false, "waiting": null }));
    }
    // A remembered client's connection left a sender in `live_clients` (for revoking it). It goes with the
    // connection: while it was kept, the writer below never saw its channel end, so the hub never closed the
    // socket and the client waited on its close for good.
    crate::hub::lock(&bridge.live_clients).retain(|(_, t)| !t.same_channel(&tx));
    // A partner desktop's routes go with its connection.
    crate::partner_route::conn_closed(&bridge, conn.id);
    for (_, h) in conn.subs.drain() {
        h.abort();
    }
    for (id, (h, _, printer)) in conn.streams.drain() {
        sx_connect::trace(
            &printer,
            format_args!("live view {id} closed (the app's connection to the bridge closed)"),
        );
        h.abort();
    }
    drop(tx);
    let _ = writer.await;
}

/// Refuses the upgrade unless the Host header names this listener (DNS rebinding) and any
/// Origin is on the allow-list.
#[allow(clippy::result_large_err)] // The error type is fixed by tungstenite's callback trait.
fn handshake_check(bridge: &Bridge, req: &Request, resp: Response) -> Result<Response, ErrorResponse> {
    let reject = |why: &str| -> ErrorResponse {
        let mut r = ErrorResponse::new(Some(why.to_owned()));
        *r.status_mut() = StatusCode::FORBIDDEN;
        r
    };
    let host = req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !bridge.host_ok(host) {
        return Err(reject("bad host"));
    }
    if let Some(origin) = req.headers().get("origin")
        && !origin_allowed(origin.to_str().unwrap_or(""), &bridge.extra_origins)
    {
        return Err(reject("origin not allowed"));
    }
    Ok(resp)
}

/// Notes the remembered client a connection belongs to, so revoking its key closes the connection.
fn tie_to_client(bridge: &Bridge, conn: &mut Conn, tx: &mpsc::UnboundedSender<Message>, client_id: &str) {
    conn.client = Some(client_id.to_owned());
    let mut live = crate::hub::lock(&bridge.live_clients);
    live.retain(|(_, t)| !t.is_closed());
    live.push((client_id.to_owned(), tx.clone()));
}

/// Starts the tasks that forward inbox and phone events to a client that just paired.
fn forward_events(bridge: &Arc<Bridge>, conn: &mut Conn, tx: &mpsc::UnboundedSender<Message>) {
    let me = conn.id;
    // Agents and detectors get only events addressed to them (and a detector the "this is fine"
    // answers); the app's cards, queue, beds and deliveries are not theirs.
    let role = conn.role;
    let agent = role != Role::App;
    let detector = conn.detector;
    let forward = |mut rx: broadcast::Receiver<Value>, wrap: bool| {
        let tx = tx.clone();
        tokio::spawn(async move {
            loop {
                let mut data = match rx.recv().await {
                    Ok(d) => d,
                    // A slow reader missed some events; it keeps the ones still to come.
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                // Events for one connection carry `to`; the others never see them.
                match data.get("to").and_then(Value::as_u64) {
                    Some(to) if to != me => continue,
                    Some(_) => {
                        if let Some(o) = data.as_object_mut() {
                            o.remove("to");
                        }
                    }
                    None if !roles::sees_broadcast(
                        role,
                        data.get("event").and_then(Value::as_str).unwrap_or(""),
                    ) || (!detector
                        && matches!(
                            data.get("event").and_then(Value::as_str),
                            Some("watch.plate" | "watch.look")
                        )) =>
                    {
                        continue;
                    }
                    None => {}
                }
                let body = if wrap {
                    json!({ "event": "inbox", "data": data })
                } else {
                    data
                };
                if tx.send(Message::text(body.to_string())).is_err() {
                    break;
                }
            }
        })
    };
    // Phones talk to the app only. Subscribe first, then hand over what phones sent while no
    // client was attached.
    if conn.role == Role::App {
        let phones = bridge.lan.events.subscribe();
        for e in bridge.lan.take_backlog() {
            let _ = tx.send(Message::text(e.to_string()));
        }
        conn.subs.insert(u64::MAX, forward(phones, false));
    }
    conn.subs
        .insert(u64::MAX - 1, forward(bridge.hub.events.subscribe(), false));
    if let Some(inbox) = &bridge.inbox
        && !agent
    {
        conn.subs.insert(0, forward(inbox.events.subscribe(), true));
    }
}

/// `pair {pake}`: the hub's messages for one code exchange over this connection's hello.
fn pake_answer(
    bridge: &Bridge,
    hello: Option<&crate::identity::Hello>,
    ya: &Value,
) -> Rpc<(sx_cpace::pair::Answer, Value)> {
    let h = hello.ok_or_else(|| RpcError::new("unauthorized", "say hello first"))?;
    let ya = ya
        .as_str()
        .and_then(|t| B64.decode(t).ok())
        .ok_or_else(|| RpcError::new("bad_request", "pake is base64"))?;
    let ctx = sx_cpace::pair::Context {
        hub_key: bridge.identity.public_bytes(),
        port: bridge.port,
        client_nonce: &h.client,
        hub_nonce: &h.hub,
    };
    let watch = crate::hub::lock(&bridge.watch_code).clone();
    let codes = [
        ("app", bridge.code.raw()),
        ("agent", bridge.agent_code.raw()),
        ("watch", watch.raw()),
    ];
    let mut failed = false;
    let answer = sx_cpace::pair::Answer::new(&codes, &ctx, &ya, || {
        let mut b = [0u8; 32];
        failed |= getrandom::fill(&mut b).is_err();
        b
    })
    .ok_or_else(|| RpcError::new("bad_request", "pake is not a valid message"))?;
    if failed {
        return Err(RpcError::new("protocol", "no randomness"));
    }
    let messages: serde_json::Map<String, Value> = answer
        .messages
        .iter()
        .map(|(role, yb)| ((*role).to_owned(), json!(B64.encode(yb))))
        .collect();
    Ok((answer, json!({ "pake": messages })))
}

struct Conn {
    /// The nonces of this connection's `hello`, which the code exchange is bound to.
    hello: Option<crate::identity::Hello>,
    /// The hub's side of a code exchange waiting for the client's confirm.
    pake: Option<sx_cpace::pair::Answer>,
    /// Unique for the life of the bridge.
    id: u64,
    /// Set at pairing; `Agent` until then.
    role: Role,
    paired: bool,
    attempts: u32,
    subs: HashMap<u64, JoinHandle<()>>,
    next_sub: u64,
    /// Open camera streams: the task, what steers it, and the printer.
    streams: HashMap<u32, (JoinHandle<()>, Arc<camera::Control>, String)>,
    next_stream: u32,
    /// Camera bytes queued for this connection's writer and not yet written.
    queued: Arc<AtomicUsize>,
    /// The remembered client this connection paired as, by its key or by asking to be
    /// remembered, so a revoked key stops at its next call.
    client: Option<String>,
    /// The partner app's name, when it paired with a partner key (roles.rs).
    partner: Option<String>,
    /// The camera guard's own detector: the watch role from the detector code (handed over stdin at
    /// start) or from a detector key the person made in the app, never the app, agent or partner
    /// code or key narrowed to it. Only it gets plate
    /// checks and looks, and only it may answer them.
    detector: bool,
    /// The Origin header of the upgrade, when it had one.
    origin: Option<String>,
}

fn parse_request(text: &str) -> Rpc<(Value, String, Value)> {
    let v: Value = serde_json::from_str(text).map_err(|_| RpcError::new("bad_request", "not JSON"))?;
    let id = v.get("id").cloned().unwrap_or(Value::Null);
    let method = v
        .get("method")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new("bad_request", "missing method"))?
        .to_owned();
    Ok((id, method, v.get("params").cloned().unwrap_or_else(|| json!({}))))
}

fn reply(id: &Value, r: Rpc<Value>) -> Message {
    let body = match r {
        Ok(result) => json!({ "id": id, "result": result }),
        Err(e) => match e.details {
            Some(details) => {
                json!({ "id": id, "error": { "code": e.code, "message": e.message, "details": details } })
            }
            None => json!({ "id": id, "error": { "code": e.code, "message": e.message } }),
        },
    };
    Message::text(body.to_string())
}

pub(crate) fn arg<T: for<'de> Deserialize<'de>>(params: &Value, key: &str) -> Rpc<T> {
    let v = params
        .get(key)
        .ok_or_else(|| RpcError::new("bad_request", format!("{key} is required")))?;
    serde_json::from_value(v.clone()).map_err(|_| RpcError::new("bad_request", format!("{key} is malformed")))
}

pub(crate) fn str_arg(params: &Value, key: &str) -> Rpc<String> {
    arg(params, key)
}

/// Whether this connection's role, and its partner key when it has one, may call `method`.
fn permitted(conn: &Conn, method: &str) -> Rpc<()> {
    if !roles::allowed(conn.role, method) {
        return Err(RpcError::new(
            "forbidden",
            format!(
                "{method} is for the {} app; this connection paired with the agent code",
                crate::app_name()
            ),
        ));
    }
    if conn.partner.is_some() && !roles::partner_allowed(method) {
        return Err(RpcError::new(
            "forbidden",
            format!(
                "{method} is not open to partner apps; a person does it in the {} app",
                crate::app_name()
            ),
        ));
    }
    Ok(())
}

/// Calls that send a file to a printer, wait for one that is on its way, or wait for a person at the
/// printer (`long_call`).
fn is_long(method: &str) -> bool {
    matches!(
        method,
        "print.local" | "upload" | "start" | "files.start" | "printers.authorize"
    )
}

/// The calls `is_long` names. They need nothing of the connection but its permission.
async fn long_call(b: &Arc<Bridge>, method: &str, p: &Value) -> Rpc<Value> {
    match method {
        "print.local" => hub_rpc::print_local(b, p).await,
        "upload" => upload_call(b, p).await,
        "start" => hub_rpc::start_with_token(b, p).await,
        "files.start" => crate::device::call(b, method, p).await,
        "printers.authorize" => authorize_printer(b, p).await,
        other => Err(RpcError::new("bad_request", format!("unknown method {other}"))),
    }
}

#[allow(clippy::too_many_lines)] // One flat table from method name to handler.
async fn dispatch(
    b: &Arc<Bridge>,
    conn: &mut Conn,
    tx: &mpsc::UnboundedSender<Message>,
    method: &str,
    p: Value,
) -> Rpc<Value> {
    if conn.role == Role::Agent
        && method == "callTool"
        && roles::tool_needs_person(
            p.get("pluginId").and_then(Value::as_str).unwrap_or(""),
            p.get("tool").and_then(Value::as_str).unwrap_or(""),
        )
    {
        return Err(RpcError::new(
            "forbidden",
            format!(
                "Home Assistant service calls switch power; a person makes them in the {} app",
                crate::app_name()
            ),
        ));
    }
    // Agents receive no deliveries, so this list holds nothing of theirs. They read the queue to ask
    // a person to start a queued plate (`queue.start`), and still never queue one.
    if conn.role == Role::Agent && method == "inbox.list" {
        return Ok(Value::Array(Vec::new()));
    }
    permitted(conn, method)?;
    match method {
        "plugins" => Ok(hub_rpc::plugins(b, &p)),
        "printers.add" => {
            let out = add_printer(b, &p).await?;
            hub_rpc::save(b).await;
            if let Some(id) = out.get("id").and_then(Value::as_str) {
                ask_own_name(b, id).await;
            }
            Ok(out)
        }
        "printers.remove" => {
            let id = str_arg(&p, "printerId")?;
            b.printers.lock().await.remove(&id);
            // A viewer still reading (a phone, a remote view) would keep the camera session open for
            // a printer that is gone.
            b.feeds.close(&id);
            b.sessions.lock().await.remove(&id);
            b.fleets.lock().await.forget_printer(&id);
            crate::hub::lock(&b.hub.beds).remove(&id);
            // A new printer under this id starts with no remote start and no empty-plate picture.
            crate::hub::lock(&b.hub.settings).remote_start.remove(&id);
            crate::guard::forget_printer(b, &id);
            hub_rpc::save(b).await;
            Ok(json!({ "removed": true }))
        }
        m if m.starts_with("bed.") => hub_rpc::bed_call(b, m, &p).await,
        "queue.start" => {
            let words = match (&conn.partner, &conn.client) {
                (Some(p), _) => Some(format!("{p}, a partner app")),
                _ if conn.role == Role::App => None,
                (None, Some(id)) => Some(
                    crate::hub::lock(&b.hub.clients)
                        .iter()
                        .find(|c| &c.id == id)
                        .map_or_else(
                            || "a connected agent".to_owned(),
                            |c| format!("{}, a connected agent", c.name),
                        ),
                ),
                (None, None) => Some("a connected agent".to_owned()),
            };
            let asker = words.map(|words| hub_rpc::Asker {
                words,
                partner: conn.partner.as_deref(),
                role: CardRaiser::role_of(conn.partner.is_some(), conn.role),
                client: conn.client.as_deref(),
            });
            hub_rpc::queue_start(b, asker.as_ref(), &p).await
        }
        // Agents and partner apps read the queue redacted; a partner only the plates it queued.
        "queue.list" if conn.role == Role::Agent => Ok(Value::Array(
            crate::hub::lock(&b.hub.queue)
                .iter()
                .filter(|i| conn.partner.is_none() || i.queued_by == conn.partner)
                .map(crate::hub::QueueItem::to_client_json)
                .collect(),
        )),
        m if m.starts_with("queue.") => hub_rpc::queue_call(b, m, &p).await,
        "remoteStart.get" => crate::remote_start::get_call(b, &p).await,
        "remoteStart.set" => crate::remote_start::set_call(b, &p).await,
        m if m.starts_with("settings.") => hub_rpc::settings_call(b, m, &p).await,
        m if m.starts_with("clients.") => hub_rpc::clients_call(b, m, &p).await,
        "app.call" => {
            crate::app_link::agent_call(b, conn.role, conn.client.as_deref(), conn.partner.is_some(), &p)
                .await
        }
        m if m.starts_with("appLink.") => {
            crate::app_link::app_call(b, conn.id, conn.origin.as_deref(), m, &p).await
        }
        m if m.starts_with("push.") => crate::push::call(b, m, &p).await,
        m if m.starts_with("relay.partnerRoute.") => {
            let who = crate::partner_route::Caller {
                conn: conn.id,
                role: conn.role,
                partner: conn.partner.as_deref(),
                client: conn.client.as_deref(),
                tx,
            };
            crate::partner_route::call(b, &who, m, &p).await
        }
        // The partner phones the hub answers over the relay (read only, no keys).
        "partners.devices" => Ok(crate::remote::partner_devices(b)),
        m if m.starts_with("remote.") => {
            crate::remote::call(b, m, &p, crate::remote::owner_of(conn.client.as_deref(), &p))
        }
        "inbox.list" => match &b.inbox {
            Some(i) => Ok(Value::Array(i.list().await)),
            None => Err(RpcError::new("not_supported", "this bridge has no inbox")),
        },
        "inbox.decline" => {
            let i = b
                .inbox
                .as_ref()
                .ok_or_else(|| RpcError::new("not_supported", "this bridge has no inbox"))?;
            if i.end(b, &str_arg(&p, "deliveryId")?, "declined", None).await {
                Ok(json!({ "declined": true }))
            } else {
                Err(RpcError::new("not_found", "no such delivery"))
            }
        }
        "pair.listen" => {
            let enabled: bool = arg(&p, "enabled")?;
            if enabled {
                let port = p
                    .get("port")
                    .and_then(Value::as_u64)
                    .map_or(Ok(DEFAULT_PAIR_PORT), u16::try_from)
                    .map_err(|_| RpcError::new("bad_request", "port is out of range"))?;
                let (port, advertised) = b
                    .lan
                    .start(port)
                    .await
                    .map_err(|m| RpcError::new("unreachable", m))?;
                *crate::hub::lock(&b.hub.lan_port) = Some(port);
                hub_rpc::save(b).await;
                Ok(json!({
                    "listening": true,
                    "port": port,
                    "addresses": crate::lan::lan_addresses(),
                    "advertised": advertised,
                }))
            } else {
                b.lan.stop().await;
                *crate::hub::lock(&b.hub.lan_port) = None;
                hub_rpc::save(b).await;
                Ok(json!({ "listening": false }))
            }
        }
        "pair.send" => {
            let frame = str_arg(&p, "frame")?;
            if frame.len() > MAX_FRAME {
                return Err(RpcError::new("bad_request", "frame is too large"));
            }
            if b.lan.send(&str_arg(&p, "conn")?, &frame) {
                Ok(json!({ "sent": true }))
            } else {
                Err(RpcError::new("not_found", "no such phone connection"))
            }
        }
        "pair.close" => {
            if b.lan.close(&str_arg(&p, "conn")?) {
                Ok(json!({ "closed": true }))
            } else {
                Err(RpcError::new("not_found", "no such phone connection"))
            }
        }
        m if m.starts_with("approvals.") => approval_call(b, conn, m, &p).await,
        m if m.starts_with("fleets.") => {
            let out = fleet_call(b, m, &p).await?;
            if m != "fleets.list" {
                hub_rpc::save(b).await;
            }
            Ok(out)
        }
        "discover" => discover(b, &p).await,
        "probe" => probe(b, &p).await,
        "camera.open" => camera_open(b, conn, tx, &p).await,
        "camera.quality" => {
            let id: u32 = arg(&p, "stream")?;
            let q = camera::parse_quality(&str_arg(&p, "quality")?)
                .ok_or_else(|| RpcError::new("bad_request", "quality is low, medium, high or auto"))?;
            let (_, ctl, _) = conn
                .streams
                .get(&id)
                .ok_or_else(|| RpcError::new("not_found", "no such stream"))?;
            ctl.quality.store(q, Ordering::Relaxed);
            ctl.ceiling.store(q, Ordering::Relaxed);
            Ok(json!({ "quality": camera::quality_name(q) }))
        }
        "camera.close" => {
            let id: u32 = arg(&p, "stream")?;
            if let Some((h, _, printer)) = conn.streams.remove(&id) {
                let reason = camera::close_reason(&p);
                sx_connect::trace(&printer, format_args!("live view {id} closed ({reason})"));
                h.abort();
            }
            Ok(json!({ "closed": true }))
        }
        "camera.probe" => camera_probe(b, &p).await,
        "camera.grab" => crate::watch::grab_call(b, &p).await,
        "watch.subscribe" => {
            let (every, only) = crate::watch::subscribe_args(&p)?;
            let id = conn.next_sub;
            conn.next_sub += 1;
            conn.subs.insert(
                id,
                tokio::spawn(crate::watch::feed(
                    b.clone(),
                    id,
                    every,
                    only,
                    conn.detector,
                    tx.clone(),
                )),
            );
            Ok(json!({ "subscription": id }))
        }
        "watch.unsubscribe" => {
            let id: u64 = arg(&p, "subscription")?;
            if let Some(h) = conn.subs.remove(&id) {
                h.abort();
            }
            Ok(json!({ "unsubscribed": true }))
        }
        "watch.report" => crate::watch::report(b, &p).await,
        "watch.autoPause" => crate::watch::auto_pause_call(b, &p).await,
        "watch.mask" => crate::watch::mask_call(b, &p).await,
        "watch.masks" => Ok(crate::watch::masks_call(b)),
        "watch.huginn" => crate::watch::huginn_call(b, &p).await,
        "watch.huginnPrinters" => Ok(crate::watch::huginn_printers(b)),
        "watch.dismiss" => crate::watch::dismiss_call(b, &p),
        "watch.grab" => crate::guard::grab_call(b, &p).await,
        "watch.plateResult" | "watch.lookResult" => crate::guard::plate_result_call(b, conn.detector, &p),
        "watch.handCheck" => crate::guard::hand_check_call(b, &p).await,
        "watch.resume" => crate::guard::resume_call(b, &p).await,
        "watch.plateClear" => crate::guard::plate_clear_call(b, &p).await,
        "watch.plateCheck" => crate::guard::plate_check_call(b, &p).await,
        "watch.plateIgnore" => crate::guard::plate_ignore_call(b, &p).await,
        "watch.guard" => crate::guard::guard_call(b, &p).await,
        "watch.guardState" => Ok(crate::guard::guard_state_call(b)),
        "watch.evidence" => crate::guard::evidence_call(b, &p).await,
        m if m.starts_with("adjust") => crate::adjust::call(b, m, &p).await,
        method @ ("files.list" | "history.list" | "issues.list" | "objects.list" | "objects.skip" | "jog"
        | "home") => crate::device::call(b, method, &p).await,
        "cameras.discover" => discover_cameras(b, &p).await,
        "camera.webrtc" => {
            let id = str_arg(&p, "printerId")?;
            let sdp = str_arg(&p, "sdp")?;
            if !sx_connect::camera::valid_sdp(&sdp) {
                return Err(RpcError::new("bad_request", "sdp is not a session description"));
            }
            match session(b, &id).await?.webrtc_offer(&sdp).await? {
                Some(answer) => Ok(json!({ "sdp": answer })),
                None => Err(RpcError::new(
                    "not_supported",
                    "this printer's camera has no WebRTC service",
                )),
            }
        }
        "printers.test" => test_printer(b, &p).await,
        "list" => Ok(Value::Array(
            b.printers.lock().await.values().map(listed).collect(),
        )),
        "status" => printer_status(b, &str_arg(&p, "printerId")?).await,
        "printers.tunnel" => tunnel_report(b, &str_arg(&p, "printerId")?).await,
        "printers.setTunnel" => {
            let out = set_tunnel(b, &p).await?;
            hub_rpc::save(b).await;
            Ok(out)
        }
        "subscribe" => {
            let id = str_arg(&p, "printerId")?;
            let mut events = Box::pin(printer_events(b, &id).await?);
            let sub = conn.next_sub;
            conn.next_sub += 1;
            let tx = tx.clone();
            let h = tokio::spawn(async move {
                while let Some(data) = events.next().await {
                    let body =
                        json!({ "event": "printer", "subscription": sub, "printerId": id, "data": data });
                    if tx.send(Message::text(body.to_string())).is_err() {
                        break;
                    }
                }
            });
            conn.subs.insert(sub, h);
            Ok(json!({ "subscription": sub }))
        }
        "unsubscribe" => {
            let sub: u64 = arg(&p, "subscription")?;
            if let Some(h) = conn.subs.remove(&sub) {
                h.abort();
            }
            Ok(json!({ "ok": true }))
        }
        "planToolheads" => {
            let id = str_arg(&p, "printerId")?;
            let needs: Vec<sx_connect::toolhead_map::ToolheadNeed> = arg(&p, "needs")?;
            let selected: std::collections::BTreeMap<u8, u8> = p
                .get("selected")
                .map(|_| arg(&p, "selected"))
                .transpose()?
                .unwrap_or_default();
            to_json(&session(b, &id).await?.plan_toolheads(&needs, &selected).await?)
        }
        "prepareToolheads" => {
            let id = str_arg(&p, "printerId")?;
            let file = hub_rpc::decode_file(&p)?;
            let needs: Vec<sx_connect::toolhead_map::ToolheadNeed> = arg(&p, "needs")?;
            let selected: std::collections::BTreeMap<u8, u8> = arg(&p, "selected")?;
            let (prepared, plan) = session(b, &id)
                .await?
                .prepare_toolheads(file, &needs, &selected)
                .await?;
            Ok(
                json!({ "file": { "name": prepared.name, "kind": prepared.kind, "sha256": prepared.sha256, "dataBase64": B64.encode(&prepared.data) }, "plan": plan }),
            )
        }
        "prepareUpload" => prepare_upload_call(b, &p).await,
        "pause" | "resume" | "cancel" => {
            let id = str_arg(&p, "printerId")?;
            let token: ApprovalToken = arg(&p, "token")?;
            let s = session(b, &id).await?;
            match method {
                "pause" => s.pause(&token).await?,
                "resume" => s.resume(&token).await?,
                _ => s.cancel(&token).await?,
            }
            Ok(json!({ "ok": true }))
        }
        "gcode" => {
            let id = str_arg(&p, "printerId")?;
            let line = str_arg(&p, "line")?;
            // One command per call, the same rule agent work follows (N1).
            if let Some(why) = sx_connect::gcode_line_problem(&line) {
                return Err(RpcError::new("bad_request", format!("line: {why}")));
            }
            let token: ApprovalToken = arg(&p, "token")?;
            // A home goes under the home rules and any other line that can move the head under the
            // motion guard, whoever approved it; `plateClear` with `epoch` answers the plate question.
            let answer = crate::device::plate_answer(&p)?;
            crate::device::line_checked(b, &id, answer, &line, &token).await?;
            Ok(json!({ "ok": true }))
        }
        "snapshot" => {
            let id = str_arg(&p, "printerId")?;
            if let Some(e) = camera_off_through_tunnel(b, &id).await {
                return Err(e);
            }
            crate::watch::snapshot_call(b, &p).await
        }
        "services.configure" => {
            let plugin = str_arg(&p, "pluginId")?;
            let base_url = str_arg(&p, "baseUrl")?;
            if !matches!(plugin.as_str(), "spoolman" | "home-assistant" | "bambuddy") {
                return Err(RpcError::new("not_found", format!("no service plugin {plugin}")));
            }
            let host = url_host(&base_url).unwrap_or_default();
            if !(base_url.starts_with("http://") || base_url.starts_with("https://")) || !is_lan_host(&host) {
                return Err(RpcError::new(
                    "bad_request",
                    "service URLs must be http(s) on the local network",
                ));
            }
            if sx_connect::is_experimental(&plugin) && !b.hub.experimental() {
                return Err(hub_rpc::experimental_refusal(&plugin));
            }
            b.services.lock().await.insert(
                plugin.clone(),
                ServiceConfig {
                    base_url,
                    secret_ref: p.get("secretRef").and_then(Value::as_str).map(str::to_owned),
                },
            );
            app_changed(b, &plugin).await;
            hub_rpc::save(b).await;
            Ok(json!({ "ok": true }))
        }
        // The configured services, by plugin id. Addresses only: a secret stays a keychain name.
        "services.list" => {
            let svc = b.services.lock().await;
            let list: Vec<Value> = svc
                .iter()
                .map(|(id, c)| json!({ "pluginId": id, "baseUrl": c.base_url, "hasSecret": c.secret_ref.is_some() }))
                .collect();
            Ok(Value::Array(list))
        }
        // Whether a connected app answers at its address with its key. BamBuddy only: Spoolman is
        // checked through its tools.
        "services.check" => {
            let plugin = str_arg(&p, "pluginId")?;
            if plugin != "bambuddy" {
                return Err(RpcError::new("not_supported", format!("{plugin} has no check")));
            }
            let probe: PrinterConfig = serde_json::from_value(json!({
                "id": "bambuddy", "name": "BamBuddy", "plugin": "bambuddy", "host": ""
            }))
            .map_err(|e| RpcError::new("internal", e.to_string()))?;
            let cfg = through_app(b, probe).await?;
            let printers = sx_connect::drivers::bambuddy::server_printers(&cfg, b.secrets.as_ref()).await?;
            Ok(json!({ "ok": true, "printers": printers }))
        }
        "services.remove" => {
            let plugin = str_arg(&p, "pluginId")?;
            let removed = b.services.lock().await.remove(&plugin).is_some();
            if removed {
                app_changed(b, &plugin).await;
                hub_rpc::save(b).await;
            }
            Ok(json!({ "removed": removed }))
        }
        "callTool" => call_tool(b, &p).await,
        "secrets.set" => {
            let name = str_arg(&p, "name")?;
            let value = str_arg(&p, "value")?;
            // A keychain that refuses the write does not stop the caller: the bridge keeps the value for
            // the session and says so (`kept`), for the app to tell the person.
            let kept = match b.secrets.set_kept(&name, &value)? {
                sx_connect::Kept::Stored => "stored",
                sx_connect::Kept::Session => "session",
            };
            Ok(json!({ "ok": true, "kept": kept }))
        }
        "secrets.has" => Ok(json!({ "has": b.secrets.has(&str_arg(&p, "name")?) })),
        "secrets.delete" => {
            b.secrets.delete(&str_arg(&p, "name")?)?;
            Ok(json!({ "ok": true }))
        }
        m if m.starts_with("llm.") || m.starts_with("approvals.") => Err(RpcError::new(
            "not_supported",
            "available once sx-llm and sx-permit are wired into sx-link",
        )),
        other => Err(RpcError::new("bad_request", format!("unknown method {other}"))),
    }
}

/// Rewrites a file the way `upload` will, and returns those bytes with their sha256.
/// No token: nothing is sent. The caller approves this sha256, then uploads this file.
async fn prepare_upload_call(b: &Arc<Bridge>, p: &Value) -> Rpc<Value> {
    let id = str_arg(p, "printerId")?;
    let file = hub_rpc::decode_file(p)?;
    let plugin = b
        .printers
        .lock()
        .await
        .get(&id)
        .map(|r| r.config.plugin.clone())
        .ok_or_else(|| RpcError::new("not_found", format!("no printer {id}")))?;
    // Only a plugin that rewrites files connects here; every other file comes back as it is.
    let prepared = if sx_connect::rewrites_upload(&plugin) {
        session(b, &id).await?.prepare_upload(file).await?
    } else {
        file
    };
    Ok(json!({
        "name": prepared.name,
        "kind": prepared.kind,
        "sha256": prepared.sha256,
        "dataBase64": B64.encode(&prepared.data),
    }))
}

async fn upload_call(b: &Arc<Bridge>, p: &Value) -> Rpc<Value> {
    if let Some(delivery) = p.get("deliveryId").and_then(Value::as_str) {
        return upload_delivery(b, p, delivery).await;
    }
    let id = str_arg(p, "printerId")?;
    let token: ApprovalToken = arg(p, "token")?;
    let file = hub_rpc::decode_file(p)?;
    // Held for the whole upload: a start waits for it, and it waits for a start, so a file never
    // lands between a start's hash check and the start.
    let held = b.hub.printer_lock(&id);
    let _held = held.lock().await;
    let size = u64::try_from(file.data.len()).unwrap_or(u64::MAX);
    let s = session(b, &id).await?;
    let rf = s.upload(file, &token).await?;
    hub_rpc::record_upload(b, &rf, size).await;
    to_json(&rf)
}

/// Uploads a file the inbox delivered. The approval token binds the same parameters as any upload
/// (`{printerId, name, sha256}`), taken from the delivery the bridge verified.
async fn upload_delivery(b: &Arc<Bridge>, p: &Value, delivery: &str) -> Rpc<Value> {
    let inbox = b
        .inbox
        .as_ref()
        .ok_or_else(|| RpcError::new("not_supported", "this bridge has no inbox"))?;
    let id = str_arg(p, "printerId")?;
    let token: ApprovalToken = arg(p, "token")?;
    let (name, sha256, data) = inbox.claim(delivery, &id).await.map_err(|e| match e {
        ClaimError::Unknown => RpcError::new("not_found", "no such delivery, or it was already uploaded"),
        ClaimError::WrongPrinter => RpcError::new("bad_request", "the delivery is for another printer"),
    })?;
    let lower = name.to_ascii_lowercase();
    let kind = if lower.ends_with(".gcode.3mf") {
        JobKind::Gcode3mf
    } else if lower.ends_with(".bgcode") {
        JobKind::Bgcode
    } else {
        JobKind::Gcode
    };
    let held = b.hub.printer_lock(&id);
    let _held = held.lock().await;
    let s = session(b, &id).await?;
    match s
        .upload(
            JobFile {
                name,
                kind,
                data: data.as_ref().clone(),
                sha256,
            },
            &token,
        )
        .await
    {
        Ok(rf) => {
            hub_rpc::record_upload(b, &rf, u64::try_from(data.len()).unwrap_or(u64::MAX)).await;
            inbox.uploaded(b, delivery).await;
            to_json(&rf)
        }
        Err(e) => {
            // A refused approval can be retried; anything else ends the delivery.
            if !matches!(
                e.code(),
                sx_connect::ErrorCode::ApprovalRequired | sx_connect::ErrorCode::ApprovalInvalid
            ) {
                inbox
                    .end(
                        b,
                        delivery,
                        "failed",
                        Some("the printer did not accept the upload"),
                    )
                    .await;
            }
            Err(e.into())
        }
    }
}

/// A printer reached through a connected app (`BamBuddy`) takes that app's address, port and key from
/// Settings, Connected apps each time: the printer itself only names its id in the app. Any other
/// printer's config is returned unchanged.
pub(crate) async fn through_app(b: &Bridge, mut config: PrinterConfig) -> Rpc<PrinterConfig> {
    let Some(app) = sx_connect::connected_app(&config.plugin) else {
        return Ok(config);
    };
    let name = sx_connect::manifest(app).map_or_else(|| app.to_owned(), |m| m.name);
    let services = b.services.lock().await;
    let service = services.get(app).ok_or_else(|| {
        RpcError::new(
            "not_configured",
            format!("add {name} in Settings, Connected apps first"),
        )
    })?;
    let bad = || {
        RpcError::new(
            "bad_request",
            format!("the {name} address in Connected apps is malformed"),
        )
    };
    let (scheme, rest) = service.base_url.split_once("://").ok_or_else(bad)?;
    let host = url_host(&service.base_url).ok_or_else(bad)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let port = authority
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok());
    config.host = host;
    config.port = port;
    config.tls = Some(scheme.eq_ignore_ascii_case("https"));
    config.credential_ref = service.secret_ref.clone();
    Ok(config)
}

/// A connected app was set up again or removed: the sessions of the printers reached through it hold
/// its old address and key, so they close and the next use opens new ones.
async fn app_changed(b: &Bridge, app: &str) {
    let ids: Vec<String> = b
        .printers
        .lock()
        .await
        .iter()
        .filter(|(_, r)| sx_connect::connected_app(&r.config.plugin) == Some(app))
        .map(|(id, _)| id.clone())
        .collect();
    // Before the sessions go, so one being opened with the old address is not kept (`session`).
    b.apps_changed.send_modify(|n| *n += 1);
    let mut sessions = b.sessions.lock().await;
    for id in ids {
        sessions.remove(&id);
    }
}

/// Returns when a connected app changed, or after `APP_RETRY` while a printer's app does not answer.
async fn app_moved(apps: &mut tokio::sync::watch::Receiver<u64>, lost: bool) {
    let changed = async {
        if apps.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    if lost {
        let _ = tokio::time::timeout(APP_RETRY, changed).await;
    } else {
        changed.await;
    }
}

/// The host part of an http(s) URL, without userinfo or port. `None` when userinfo is present.
fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    if let Some(v6) = authority.strip_prefix('[') {
        return v6.split_once(']').map(|(h, _)| h.to_owned());
    }
    match authority.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|c| c.is_ascii_digit()) => Some(h.to_owned()),
        _ => Some(authority.to_owned()),
    }
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

pub(crate) fn to_json<T: serde::Serialize>(v: &T) -> Rpc<Value> {
    serde_json::to_value(v).map_err(|_| RpcError::new("protocol", "could not encode reply"))
}

fn offline(id: &str, e: &ConnectError) -> PrinterStatus {
    let mut s = PrinterStatus::offline(id);
    s.message = Some(e.to_string());
    s
}

/// Pairs with a printer that asks for confirmation on its own screen (Snapmaker 2.0) and keeps
/// the credential it returns in the keychain under the printer's `credentialRef`. The credential
/// itself is never sent back to the client.
/// `approvals.register`. An agent's card gets origin `mcp`; a person-only one must carry its work.
/// One printer's status with its print watch state. A printer that is off reads as offline.
pub(crate) async fn printer_status(b: &Arc<Bridge>, id: &str) -> Rpc<Value> {
    ask_own_name(b, id).await;
    match session(b, id).await {
        Ok(s) => match s.status().await {
            Ok(st) => {
                hub_rpc::record(b, id, &st);
                let serial = announced_serial(b, id).await;
                let mut v = to_json(&st)?;
                if let Some(o) = v.as_object_mut() {
                    note_model(s.as_ref(), o);
                    note_own_name(b, serial.as_deref(), o);
                    o.insert("watch".into(), json!(b.hub.watch_state(id, crate::hub::now_ms())));
                    crate::watch::note_paused_heat(b, id, s.pause_heater_timeout().is_none(), o);
                }
                Ok(v)
            }
            Err(e) => {
                let problem = e.tunnel_problem();
                let mut v = to_json(&offline(id, &e))?;
                if let (Some(t), Some(o)) = (problem, v.as_object_mut()) {
                    o.insert("tunnelProblem".into(), json!(t));
                }
                Ok(v)
            }
        },
        // A tunnel that refused the connection (access removed, data used up, plugin offline): offline, with
        // the tunnel's reason for the card.
        Err(e) if e.tunnel_problem().is_some() => {
            let mut v = to_json(&PrinterStatus::offline(id))?;
            if let Some(o) = v.as_object_mut() {
                o.insert("message".into(), json!(e.message));
                o.insert("tunnelProblem".into(), e.tunnel_problem().unwrap_or(Value::Null));
            }
            Ok(v)
        }
        // A printer that is off is a normal state for the printers list, not an error.
        Err(e) if matches!(e.code.as_str(), "unreachable" | "tls" | "timeout") => {
            to_json(&PrinterStatus::offline(id))
        }
        // Not stored here: the printers list shows it offline and asks for the code (`needsCode`).
        Err(e) if e.code == "credential_missing" => {
            let code_ref = b
                .printers
                .lock()
                .await
                .get(id)
                .and_then(|r| r.config.credential_ref.clone());
            let mut v = to_json(&PrinterStatus::offline(id))?;
            if let Some(o) = v.as_object_mut() {
                o.insert("needsCode".into(), json!(true));
                // Where the app stores the code it asks for: a name, never a secret.
                o.insert("codeRef".into(), json!(code_ref));
            }
            Ok(v)
        }
        Err(e) => Err(e),
    }
}

/// Adds `model` and `firmware` to a status object when the printer reports them itself (Bambu Lab
/// `get_version`).
fn note_model(s: &dyn PrinterSession, st: &mut serde_json::Map<String, Value>) {
    if let Some(m) = s.reported_model() {
        st.insert("model".into(), json!(m));
    }
    if let Some(f) = s.reported_firmware() {
        st.insert("firmware".into(), json!(f));
    }
}

/// The serial of a registered Bambu Lab printer, the key its announced name is kept under.
async fn announced_serial(b: &Bridge, id: &str) -> Option<String> {
    let printers = b.printers.lock().await;
    let c = &printers.get(id)?.config;
    if c.plugin == "bambu-lan" {
        c.serial.clone()
    } else {
        None
    }
}

/// Adds `ownName` to a status object: the name the printer announces for itself (Bambu Lab SSDP
/// `DevName`, "Tawain #1"), which the app shows when the printer was added under its model alone.
fn note_own_name(b: &Bridge, serial: Option<&str>, st: &mut serde_json::Map<String, Value>) {
    if let Some(n) = serial.and_then(|s| b.own_name(s)) {
        st.insert("ownName".into(), json!(n));
    }
}

/// How long the hub waits for a printer to answer when it asks for its name.
const NAME_ASK: Duration = Duration::from_secs(2);

/// Asks a Bambu Lab printer for the name it announces, once per launch, when the hub does not know
/// it yet: the search question sent to that printer's own address only (`bambu::ask_one`), from a
/// connected socket on an ephemeral port. It listens on no discovery port and broadcasts nothing,
/// so it is not a network search.
async fn ask_own_name(b: &Arc<Bridge>, id: &str) {
    let (serial, host) = {
        let printers = b.printers.lock().await;
        let Some(r) = printers.get(id) else { return };
        let c = &r.config;
        if c.plugin != "bambu-lan" {
            return;
        }
        let Some(serial) = c.serial.clone() else {
            return;
        };
        (serial, c.host.clone())
    };
    let Ok(ip) = host.parse::<std::net::Ipv4Addr>() else {
        return;
    };
    if b.own_name(&serial).is_some()
        || !b
            .names_asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(serial)
    {
        return;
    }
    let b = b.clone();
    tokio::spawn(async move {
        if let Some(found) = sx_connect::drivers::bambu::ask_one(ip, &b.name_ports, NAME_ASK).await {
            b.remember_names(&[found]);
        }
    });
}

/// One printer's events. A printer reached through a connected app follows that app to a new address
/// or key, and reads offline while the app is gone or does not answer.
struct Followed {
    bridge: Arc<Bridge>,
    printer: String,
    apps: tokio::sync::watch::Receiver<u64>,
    through_app: bool,
    sess: Arc<dyn PrinterSession>,
    events: futures::stream::BoxStream<'static, PrinterEvent>,
    /// The connected app has no server that answers: tried again until it has one.
    lost: bool,
}

impl Followed {
    async fn next(&mut self) -> Option<PrinterEvent> {
        loop {
            tokio::select! {
                e = self.events.next() => return e,
                () = app_moved(&mut self.apps, self.lost), if self.through_app => {}
            }
            match session(&self.bridge, &self.printer).await {
                Ok(s) => {
                    self.lost = false;
                    self.events = s.events();
                    self.sess = s;
                }
                Err(_) if self.lost => {}
                Err(e) => {
                    self.lost = true;
                    self.events = futures::stream::pending().boxed();
                    let mut status = PrinterStatus::offline(&self.printer);
                    status.message = Some(e.message);
                    return Some(PrinterEvent::Status { status });
                }
            }
        }
    }
}

/// Events of one printer, with the print watch state on status events, for the app's subscriptions
/// and a phone's.
pub(crate) async fn printer_events(
    b: &Arc<Bridge>,
    id: &str,
) -> Rpc<impl futures::Stream<Item = Value> + Send + 'static + use<>> {
    let apps = b.apps_changed.subscribe();
    let s = session(b, id).await?;
    let keeps_heat = s.pause_heater_timeout().is_none();
    let serial = announced_serial(b, id).await;
    let through_app = {
        let printers = b.printers.lock().await;
        printers
            .get(id)
            .is_some_and(|r| sx_connect::connected_app(&r.config.plugin).is_some())
    };
    let followed = Followed {
        bridge: b.clone(),
        printer: id.to_owned(),
        apps,
        through_app,
        events: s.events(),
        sess: s,
        lost: false,
    };
    Ok(futures::stream::unfold(followed, move |mut f| {
        let serial = serial.clone();
        async move {
            let e = f.next().await?;
            let mut data = to_value(&e);
            // Status events carry the print watch state too, so the app's watch dot is live.
            if let Some(st) = data.get_mut("status").and_then(Value::as_object_mut) {
                note_model(f.sess.as_ref(), st);
                note_own_name(&f.bridge, serial.as_deref(), st);
                st.insert(
                    "watch".into(),
                    json!(f.bridge.hub.watch_state(&f.printer, crate::hub::now_ms())),
                );
                crate::watch::note_paused_heat(&f.bridge, &f.printer, keeps_heat, st);
            }
            Some((data, f))
        }
    }))
}

fn register_card(b: &Arc<Bridge>, broker: &sx_permit::ApprovalBroker, conn: &Conn, p: &Value) -> Rpc<Value> {
    let bad = |e: sx_permit::Error| RpcError::new("bad_request", e.to_string());
    let mut req: sx_permit::ApprovalRequest = arg(p, "request")?;
    if conn.role == Role::Agent {
        // Whatever the agent claims, its cards are agent cards, and they wait minutes, not days,
        // so an agent cannot hold the waiting slots with far-off expiry (N2).
        req.origin = Some(sx_permit::StartOrigin::Mcp);
        broker.cap_expiry(&mut req, crate::agent_work::AGENT_CARD_TTL);
    }
    if let Some(name) = &conn.partner {
        // A slot write is one printer.adjust carrying slot work; `hold` checks its hash is that slot's.
        let slot = p.get("work").and_then(|w| w.get("kind")).and_then(Value::as_str) == Some("slot")
            && roles::partner_may_ask_slot(req.actions.iter().map(|a| a.action.as_str()));
        if !(slot || roles::partner_may_ask(req.actions.iter().map(|a| a.action.as_str()))) {
            return Err(RpcError::new(
                "forbidden",
                "a partner app may ask only to print, pause, cancel, skip an object or set an AMS slot",
            ));
        }
        // The card says who asked, in the hub's words, above the partner's own lines.
        req.lines.insert(0, format!("Asked by {name}, a partner app"));
    }
    let id = req.id.clone();
    let printer = req.printer_id.clone();
    // A partner answers only its pause and cancel cards; anything else it raises waits for a person.
    let person = (conn.partner.is_some()
        && !roles::partner_may_grant(req.actions.iter().map(|a| a.action.as_str())))
        || roles::person_only(req.actions.iter().map(|a| (a.action.as_str(), a.target.as_str())));
    let mut card = serde_json::to_value(&req).unwrap_or(Value::Null);
    // An agent's person-only card carries its work; the hub runs it once a person approves.
    let work = crate::agent_work::work_arg(p)?;
    if let Some(w) = &work {
        w.check_epoch(b)?;
    }
    if let (Some(w), Some(o)) = (&work, card.as_object_mut()) {
        o.insert(
            "work".into(),
            crate::agent_work::with_printer_facts(b, w.summary()),
        );
    }
    if let (Some(name), Some(o)) = (&conn.partner, card.as_object_mut()) {
        o.insert("partner".into(), json!(name));
    }
    match (conn.role, person, work) {
        (Role::Agent, true, Some(w)) => b
            .agent_work
            .hold(&req, conn.id, w, None, |id| broker.is_open(id))?,
        (Role::Agent, true, None) => {
            return Err(RpcError::new(
                "bad_request",
                if conn.partner.is_some() {
                    "a partner app's card needs its work, which the hub runs once a person approves"
                } else {
                    "a card that starts a print, resumes or sends G-code needs its work, which the hub runs once a person approves"
                },
            ));
        }
        (_, _, Some(_)) => {
            return Err(RpcError::new(
                "bad_request",
                "work rides only with an agent's card that a person has to approve",
            ));
        }
        _ => {}
    }
    if let Err(e) = broker.register(req) {
        let _ = b.agent_work.take(&id);
        return Err(bad(e));
    }
    if let Some(name) = &conn.partner {
        crate::hub::lock(&b.card_partners).insert(id.clone(), name.clone());
    }
    crate::hub::lock(&b.card_raisers).insert(
        id.clone(),
        CardRaiser {
            role: CardRaiser::role_of(conn.partner.is_some(), conn.role),
            id: conn.client.clone(),
        },
    );
    if conn.role == Role::Agent {
        crate::hub::lock(&b.card_owners).insert(id.clone(), conn.id);
        if person {
            b.hub.emit("approval", card);
            b.hub.emit(
                    "alert",
                    json!({ "printerId": printer, "kind": "approval_waiting", "requestId": id, "at": crate::hub::iso(crate::hub::now_ms()) }),
                );
            crate::push::alert(b, "approval_waiting", printer.as_deref(), Some(&id));
        }
    }
    Ok(
        json!({ "registered": true, "answeredIn": if conn.role == Role::Agent && person { "app" } else { "here" } }),
    )
}

/// `approvals.register`, `approvals.grant`, `approvals.deny` and `approvals.pending` on the broker,
/// with the role rules in `roles.rs`. A card an agent registers gets origin `mcp`, is shown to the
/// app (an `approval` event and an `approval_waiting` alert), and when a person answers it the token
/// goes to the agent alone as an `approval.granted` event (or `approval.denied`).
async fn approval_call(b: &Arc<Bridge>, conn: &Conn, method: &str, p: &Value) -> Rpc<Value> {
    let broker = b
        .broker
        .as_ref()
        .ok_or_else(|| RpcError::new("not_supported", "this bridge has no approval broker"))?;
    let bad = |e: sx_permit::Error| RpcError::new("bad_request", e.to_string());
    let owner = |id: &str| crate::hub::lock(&b.card_owners).get(id).copied();
    let needs_person = |id: &str| {
        broker.request(id).is_some_and(|r| {
            roles::person_only(r.actions.iter().map(|a| (a.action.as_str(), a.target.as_str())))
        })
    };
    let via = if conn.partner.is_some() {
        "partner"
    } else if conn.role == Role::Agent {
        "agent"
    } else {
        "app"
    };
    match method {
        "approvals.register" => {
            crate::agent_work::check_slot(b, p).await?;
            register_card(b, broker, conn, p)
        }
        "approvals.grant" => {
            let id = str_arg(p, "requestId")?;
            let own = owner(&id) == Some(conn.id);
            // A partner answers only its own pause or cancel card.
            let partner_stop = || {
                broker
                    .request(&id)
                    .is_some_and(|r| roles::partner_may_grant(r.actions.iter().map(|a| a.action.as_str())))
            };
            if (conn.partner.is_some() && !partner_stop())
                || !roles::may_answer(conn.role, own, needs_person(&id))
            {
                return Err(RpcError::new(
                    "forbidden",
                    format!(
                        "a person answers this card in the {} app or on a paired phone",
                        crate::app_name()
                    ),
                ));
            }
            let out = hub_rpc::grant(b, broker, p).await?;
            // A home card's plate answer is about the plate as it is now, when the person answered.
            if p.get("bedClear").and_then(Value::as_bool) == Some(true) {
                b.agent_work.answer_plate(&id, |printer| b.hub.bed(printer).epoch);
            }
            hub_rpc::resolved(b, &id, true, via, conn.partner.as_deref());
            // Agent work runs here, under the person's token; the agent never gets the token.
            if let Some((owner, work)) = b.agent_work.take(&id) {
                let token: ApprovalToken = serde_json::from_value(out.clone())
                    .map_err(|_| RpcError::new("protocol", "the broker gave no token"))?;
                // Answered on this hub's own connection (the app): not a start approved from afar.
                crate::agent_work::run(b, id.clone(), work, token, owner, false);
                return Ok(json!({ "granted": true, "runBy": "hub" }));
            }
            Ok(out)
        }
        "approvals.deny" => {
            let id = str_arg(p, "requestId")?;
            let own = owner(&id) == Some(conn.id);
            if !roles::may_answer(conn.role, own, false) {
                return Err(RpcError::new(
                    "forbidden",
                    "an agent can withdraw only its own cards",
                ));
            }
            hub_rpc::declined(b, &id);
            broker.deny(&id).map_err(bad)?;
            hub_rpc::resolved(b, &id, false, via, conn.partner.as_deref());
            let _ = b.agent_work.take(&id);
            if let Some(to) = owner(&id).filter(|o| *o != conn.id) {
                b.hub.emit_to("approval.denied", json!({ "requestId": id }), to);
            }
            Ok(json!({ "denied": true }))
        }
        "approvals.pending" => Ok(Value::Array(
            broker
                .pending()
                .iter()
                .filter(|id| conn.role == Role::App || owner(id) == Some(conn.id))
                .filter_map(|id| broker.request(id))
                .map(|r| {
                    let mut v = serde_json::to_value(&r).unwrap_or(Value::Null);
                    if let (Some(w), Some(o)) = (b.agent_work.summary(&r.id), v.as_object_mut()) {
                        o.insert("work".into(), crate::agent_work::with_printer_facts(b, w));
                    }
                    if let (Some(name), Some(o)) = (
                        crate::hub::lock(&b.card_partners).get(&r.id).cloned(),
                        v.as_object_mut(),
                    ) {
                        o.insert("partner".into(), json!(name));
                    }
                    v
                })
                .collect(),
        )),
        other => Err(RpcError::new("bad_request", format!("unknown method {other}"))),
    }
}

async fn fleet_call(b: &Arc<Bridge>, method: &str, p: &Value) -> Rpc<Value> {
    let known: std::collections::HashSet<String> = b.printers.lock().await.keys().cloned().collect();
    let is_known = |id: &str| known.contains(id);
    let mut fleets = b.fleets.lock().await;
    let opt = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_owned);
    let fleet_id = || str_arg(p, "fleetId");
    match method {
        "fleets.list" => to_json(&fleets.all()),
        "fleets.create" => {
            let ids: Vec<String> = p
                .get("printerIds")
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()
                .map_err(|_| RpcError::new("bad_request", "printerIds is malformed"))?
                .unwrap_or_default();
            to_json(&fleets.create(&str_arg(p, "name")?, opt("color"), opt("icon"), ids, &is_known)?)
        }
        "fleets.rename" => to_json(&fleets.rename(&fleet_id()?, &str_arg(p, "name")?)?),
        "fleets.update" => to_json(&fleets.update(&fleet_id()?, p)?),
        "fleets.delete" => {
            fleets.delete(&fleet_id()?)?;
            Ok(json!({ "deleted": true }))
        }
        "fleets.add" => to_json(&fleets.add(&fleet_id()?, &str_arg(p, "printerId")?, &is_known)?),
        "fleets.remove" => to_json(&fleets.remove(&fleet_id()?, &str_arg(p, "printerId")?)?),
        other => Err(RpcError::new("bad_request", format!("unknown method {other}"))),
    }
}

async fn authorize_printer(b: &Arc<Bridge>, p: &Value) -> Rpc<Value> {
    let id = str_arg(p, "printerId")?;
    let secs: u64 = p
        .get("timeoutSeconds")
        .and_then(Value::as_u64)
        .unwrap_or(60)
        .min(120);
    let config = b
        .printers
        .lock()
        .await
        .get(&id)
        .map(|r| r.config.clone())
        .ok_or_else(|| RpcError::new("not_found", format!("no printer {id}")))?;
    let reference = config.credential_ref.clone().ok_or_else(|| {
        RpcError::new(
            "bad_request",
            "the printer needs a credentialRef to store its pairing token",
        )
    })?;
    let connector = b
        .connectors
        .iter()
        .find(|c| c.manifest().id == config.plugin)
        .ok_or_else(|| RpcError::new("not_found", "no plugin"))?;
    match connector
        .authorize(&config, std::time::Duration::from_secs(secs))
        .await?
    {
        Some(token) => {
            b.secrets.set(&reference, &token)?;
            b.sessions.lock().await.remove(&id);
            Ok(json!({ "authorized": true, "stored": true }))
        }
        None => Ok(json!({ "authorized": true, "stored": false })),
    }
}

/// Where a printer may be: on the local network, or behind a remote tunnel whose host the tunnel's
/// allow-list accepts (`sx_connect::tunnel`). `Err` says why not, in plain words.
pub(crate) fn printer_place(config: &PrinterConfig) -> Result<(), String> {
    match config.tunnel {
        Some(_) => sx_connect::tunnel::check_config(config).map_err(|e| e.to_string()),
        None if is_lan_host(&config.host) => Ok(()),
        None => Err("printers must be on the local network".to_owned()),
    }
}

async fn add_printer(b: &Arc<Bridge>, p: &Value) -> Rpc<Value> {
    let config: PrinterConfig = arg(p, "config")?;
    let config = through_app(b, config).await?;
    if let Err(why) = printer_place(&config) {
        return Err(RpcError::new("bad_request", why));
    }
    if !b.connectors.iter().any(|c| c.manifest().id == config.plugin) {
        return Err(RpcError::new("not_found", format!("no plugin {}", config.plugin)));
    }
    if sx_connect::is_experimental(&config.plugin) && !b.hub.experimental() {
        return Err(hub_rpc::experimental_refusal(&config.plugin));
    }
    if let Some(url) = &config.camera_url {
        let host = url
            .split_once("://")
            .filter(|(scheme, _)| matches!(*scheme, "rtsp" | "rtsps" | "http" | "onvif"))
            .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
            .filter(|a| !a.contains('@'))
            .map(|a| match a.rsplit_once(':') {
                Some((h, port)) if port.bytes().all(|c| c.is_ascii_digit()) => h,
                _ => a,
            })
            .map(|h| h.trim_matches(['[', ']']));
        if !host.is_some_and(is_lan_host) {
            return Err(RpcError::new(
                "bad_request",
                "the camera must be on the local network, at an rtsp, rtsps, onvif or http address with no user name in it",
            ));
        }
    }
    let manifest = sx_connect::manifest(&config.plugin);
    let info_in = p.get("info").cloned().unwrap_or_else(|| json!({}));
    let info = json!({
        "id": config.id,
        "name": config.name,
        "vendor": info_in.get("vendor").cloned().unwrap_or_else(|| json!(manifest.as_ref().map_or("", |m| m.name.as_str()))),
        "model": info_in.get("model").cloned().unwrap_or_else(|| json!("")),
        "plugin": config.plugin,
        "host": config.host,
        "nozzleCount": info_in.get("nozzleCount").cloned().unwrap_or_else(|| json!(1)),
        "filamentSystem": info_in.get("filamentSystem"),
        "tunnel": config.tunnel,
    });
    let id = config.id.clone();
    b.sessions.lock().await.remove(&id);
    b.printers.lock().await.insert(
        id,
        Registered {
            config,
            info: strip_nulls(info.clone()),
        },
    );
    Ok(strip_nulls(info))
}

/// A registered printer as `list` and the phone's `printers.list` show it: its info, with the tunnel it is reached
/// through, the port saved for its connection and whether that connection uses TLS taken from its config (a printer
/// saved before the info carried them still says so). The app builds the link to the printer's own web page from the
/// port and the TLS flag.
pub(crate) fn listed(r: &Registered) -> Value {
    let mut v = r.info.clone();
    if let Some(o) = v.as_object_mut() {
        if let Some(t) = r.config.tunnel {
            o.insert("tunnel".into(), json!(t));
        }
        if let Some(p) = r.config.port {
            o.insert("port".into(), json!(p));
        }
        if r.config.tls == Some(true) {
            o.insert("tls".into(), json!(true));
        }
    }
    v
}

/// `printers.tunnel {printerId}`: how a printer reached through a remote tunnel is doing, for the app and
/// clients: the tunnel's host (never its user name or password), the problem it gave last, whether the last
/// reading came through, this month's data and the running print's failure score. The camera is off through
/// a tunnel. A printer on the local network is refused with `not_supported` and `{ reason: "no_tunnel" }`.
pub(crate) async fn tunnel_report(b: &Arc<Bridge>, id: &str) -> Rpc<Value> {
    let config = b
        .printers
        .lock()
        .await
        .get(id)
        .map(|r| r.config.clone())
        .ok_or_else(|| RpcError::new("not_found", format!("no printer {id}")))?;
    let Some(kind) = config.tunnel else {
        return Err(RpcError::new(
            "not_supported",
            format!("printer {id} is on the local network, not reached through a tunnel"),
        )
        .with_details(json!({ "reason": "no_tunnel" })));
    };
    let mut out = json!({
        "printerId": id,
        "tunnel": kind,
        "host": sx_connect::tunnel::redact_userinfo(&config.host),
        "camera": false,
        "problem": null,
        "connected": null,
        "usage": null,
        "prediction": null,
    });
    let o = out
        .as_object_mut()
        .ok_or_else(|| RpcError::new("protocol", "could not encode reply"))?;
    match session(b, id).await {
        Ok(s) => {
            if let Some(Value::Object(r)) = s.tunnel().await.map(|r| to_value(&r)) {
                for k in ["problem", "connected", "usage", "prediction"] {
                    if let Some(v) = r.get(k) {
                        o.insert(k.into(), v.clone());
                    }
                }
            }
        }
        // The tunnel refused the connection, or nothing answered: no reading, and the reason when the tunnel gave one.
        Err(e) => {
            o.insert("connected".into(), json!(false));
            if let Some(t) = e.tunnel_problem() {
                o.insert("problem".into(), t);
            } else if !matches!(e.code.as_str(), "unreachable" | "timeout" | "tls") {
                return Err(e);
            }
        }
    }
    Ok(out)
}

/// `printers.setTunnel {printerId, host, credential}`: a new address for a printer already reached through a
/// tunnel, as the person pastes it after the tunnel's access was removed. Only the host and the access stored
/// under the printer's `credentialRef` change: the id, name, info, fleets and queued jobs stay. The host and the
/// credential are checked before anything is written, so a refused call changes nothing, and neither the reply
/// nor a refusal carries the credential. App only (roles.rs): agents and partner apps never set a printer's access.
async fn set_tunnel(b: &Arc<Bridge>, p: &Value) -> Rpc<Value> {
    let id = str_arg(p, "printerId")?;
    let host = str_arg(p, "host")?;
    let credential = str_arg(p, "credential")?;
    let kept = {
        let mut printers = b.printers.lock().await;
        let r = printers
            .get_mut(&id)
            .ok_or_else(|| RpcError::new("not_found", format!("no printer {id}")))?;
        let Some(kind) = r.config.tunnel else {
            return Err(RpcError::new(
                "not_supported",
                format!("printer {id} is on the local network, not reached through a tunnel"),
            )
            .with_details(json!({ "reason": "no_tunnel" })));
        };
        let bad_host = || {
            RpcError::new(
                "bad_request",
                "the address is not an Obico tunnel address (<id>.tunnels.app.obico.io)",
            )
        };
        let host = sx_connect::tunnel::tunnel_host(kind, host.trim()).ok_or_else(bad_host)?;
        let mut next = r.config.clone();
        next.host = host;
        sx_connect::tunnel::check_config(&next).map_err(|e| RpcError::new("bad_request", e.to_string()))?;
        if !tunnel_credential_ok(&credential) {
            return Err(RpcError::new(
                "bad_request",
                "the tunnel access must be a user name and a password",
            ));
        }
        let reference = next
            .credential_ref
            .get_or_insert_with(|| format!("printer-{id}"))
            .clone();
        let kept = match b.secrets.set_kept(&reference, &credential)? {
            sx_connect::Kept::Stored => "stored",
            sx_connect::Kept::Session => "session",
        };
        if let Some(o) = r.info.as_object_mut() {
            o.insert("host".into(), json!(next.host));
        }
        r.config = next;
        kept
    };
    // The next reading opens the tunnel again with the new host and access.
    b.sessions.lock().await.remove(&id);
    let host = b
        .printers
        .lock()
        .await
        .get(&id)
        .map(|r| r.config.host.clone())
        .unwrap_or_default();
    Ok(json!({ "printerId": id, "host": host, "kept": kept }))
}

/// `user:password` as a tunnel takes it: both parts present, one colon between them, no control characters.
fn tunnel_credential_ok(credential: &str) -> bool {
    credential
        .split_once(':')
        .is_some_and(|(user, pass)| !user.is_empty() && !pass.is_empty())
        && !credential.chars().any(char::is_control)
}

/// The refusal for a still from a printer reached through a tunnel, whose camera is off there for now.
async fn camera_off_through_tunnel(b: &Bridge, id: &str) -> Option<RpcError> {
    let through = b
        .printers
        .lock()
        .await
        .get(id)
        .is_some_and(|r| r.config.tunnel.is_some());
    through.then(|| {
        RpcError::new(
            "not_supported",
            format!("the camera of printer {id} is off while it is reached through Obico"),
        )
        .with_details(json!({ "reason": "camera_off_tunnel" }))
    })
}

fn strip_nulls(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(_, v)| !v.is_null()).collect()),
        other => other,
    }
}

/// The last failed attempt to open a printer's session and when it ended, behind the lock its openers share.
type Opening = Arc<Mutex<Option<(Instant, RpcError)>>>;

/// The printer's session, opened on first use. One connection per printer: a caller that arrives while
/// one is being opened waits for it and shares its outcome. Two connections at once would double the
/// load on the printer, and two MQTT sessions with one client id knock each other offline.
pub(crate) async fn session(b: &Arc<Bridge>, id: &str) -> Rpc<Arc<dyn PrinterSession>> {
    if let Some(s) = b.sessions.lock().await.get(id) {
        return Ok(s.clone());
    }
    let asked = Instant::now();
    let slot = b
        .connecting
        .lock()
        .await
        .entry(id.to_owned())
        .or_default()
        .clone();
    let mut last = slot.lock().await;
    if let Some(s) = b.sessions.lock().await.get(id) {
        return Ok(s.clone());
    }
    if let Some((at, e)) = last.as_ref()
        && *at >= asked
    {
        return Err(e.clone());
    }
    let config = b
        .printers
        .lock()
        .await
        .get(id)
        .map(|r| r.config.clone())
        .ok_or_else(|| RpcError::new("not_found", format!("no printer {id}")))?;
    let apps = *b.apps_changed.borrow();
    let config = through_app(b, config).await?;
    let connector = b
        .connectors
        .iter()
        .find(|c| c.manifest().id == config.plugin)
        .ok_or_else(|| RpcError::new("not_found", "no plugin"))?;
    // The printer names a typed credential the store does not have: one the keychain kept only for an
    // earlier session, or one removed by hand. Nothing was refused, so the printer is not asked. (A
    // pairing printer has none until it pairs; that stays an auth error for the pairing flow.)
    // A tunnel printer's stored credential is its tunnel access: without it, the person connects it through
    // the tunnel again rather than typing a printer code.
    if config.tunnel.is_some()
        && config
            .credential_ref
            .as_deref()
            .is_none_or(|r| sx_connect::Secrets::get(b.secrets.as_ref(), r).is_none())
    {
        let e = RpcError::from(ConnectError::Tunnel {
            printer: id.to_owned(),
            problem: sx_connect::TunnelProblem::NoAccess,
        });
        *last = Some((Instant::now(), e.clone()));
        return Err(e);
    }
    if !connector.pairs()
        && let Some(r) = config.credential_ref.as_deref()
        && sx_connect::Secrets::get(b.secrets.as_ref(), r).is_none()
    {
        return Err(RpcError::new(
            "credential_missing",
            format!("no access code is stored for printer {id} on this computer; enter it again"),
        ));
    }
    match connector.connect(&config, b.secrets.as_ref()).await {
        Ok(s) => {
            let s: Arc<dyn PrinterSession> = Arc::from(s);
            let mut sessions = b.sessions.lock().await;
            if sx_connect::connected_app(&config.plugin).is_none() || *b.apps_changed.borrow() == apps {
                sessions.insert(id.to_owned(), s.clone());
            }
            *last = None;
            Ok(s)
        }
        Err(e) => {
            let e = RpcError::from(e);
            *last = Some((Instant::now(), e.clone()));
            Err(e)
        }
    }
}

async fn call_tool(b: &Arc<Bridge>, p: &Value) -> Rpc<Value> {
    let plugin = str_arg(p, "pluginId")?;
    let tool = str_arg(p, "tool")?;
    let input = p.get("input").cloned().unwrap_or_else(|| json!({}));
    let token: Option<ApprovalToken> = p
        .get("token")
        .filter(|t| !t.is_null())
        .map(|t| serde_json::from_value(t.clone()))
        .transpose()
        .map_err(|_| RpcError::new("bad_request", "token is malformed"))?;
    match plugin.as_str() {
        "spoolman" | "home-assistant" => service_call(b, &plugin, &tool, input, token.as_ref()).await,
        _ => {
            let name = tool.strip_prefix(&format!("{plugin}.")).unwrap_or(&tool);
            if name == "status" {
                let id = input
                    .get("printerId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new("bad_request", "printerId is required"))?;
                return to_json(&session(b, id).await?.status().await?);
            }
            Err(RpcError::new(
                "not_supported",
                format!("{plugin}.{name} goes through the printer methods"),
            ))
        }
    }
}

/// Calls a connected app's tool: for an agent's `callTool`, and for a card a person approved
/// (`Work::Plugin` in `agent_work.rs`). The app's key comes from the secret store by name.
pub(crate) async fn service_call(
    b: &Arc<Bridge>,
    plugin: &str,
    tool: &str,
    input: Value,
    token: Option<&ApprovalToken>,
) -> Rpc<Value> {
    let (base, secret_ref) = {
        let svc = b.services.lock().await;
        let c = svc.get(plugin).ok_or_else(|| {
            RpcError::new(
                "not_found",
                format!("{plugin} is not configured; call services.configure"),
            )
        })?;
        (c.base_url.clone(), c.secret_ref.clone())
    };
    let out = if plugin == "spoolman" {
        SpoolmanPlugin::new(&base, b.gate.clone())?
            .call(tool, input, token)
            .await
    } else {
        let secret = secret_ref
            .as_deref()
            .and_then(|r| sx_connect::Secrets::get(b.secrets.as_ref(), r))
            .ok_or_else(|| RpcError::new("auth", "Home Assistant token is not set"))?;
        HomeAssistantPlugin::new(&base, secret, b.gate.clone())?
            .call(tool, input, token)
            .await
    };
    Ok(out?)
}

/// Finds printers on the network: every connector's own discovery (Bambu Lab SSDP announcements,
/// Elegoo's SDCP broadcast) plus an mDNS browse for the network printers that announce themselves. It
/// runs only when a paired client asks, which is the user pressing scan. Results on addresses that
/// are not on the local network are dropped.
async fn discover(b: &Bridge, p: &Value) -> Rpc<Value> {
    let ms = p
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(3000)
        .clamp(300, 10_000);
    let window = Duration::from_millis(ms);
    let by_connector = futures::future::join_all(b.connectors.iter().map(|c| c.discover(window)));
    let by_mdns = async {
        if b.mdns.disabled {
            return Vec::new();
        }
        let target = b
            .mdns
            .browse_target
            .unwrap_or_else(|| (sx_connect::mdns::MDNS_GROUP_V4, sx_connect::mdns::MDNS_PORT).into());
        sx_connect::mdns::browse_printers(target, window).await
    };
    let (lists, mdns) = tokio::join!(by_connector, by_mdns);
    let mut found: Vec<sx_connect::DiscoveredPrinter> = Vec::new();
    let experimental = b.hub.experimental();
    for d in lists.into_iter().flatten().chain(mdns) {
        if !is_lan_host(&d.host) || (!experimental && sx_connect::is_experimental(&d.plugin)) {
            continue;
        }
        // The same printer can be heard twice; a serial or an identical plugin, host and port is one printer.
        let dup = found.iter().any(|f| {
            f.plugin == d.plugin
                && f.host == d.host
                && (f.port == d.port || f.port.is_none() || d.port.is_none())
        });
        if !dup {
            found.push(d);
        }
    }
    found.sort_by(|a, c| (&a.plugin, &a.host).cmp(&(&c.plugin, &c.host)));
    b.remember_names(&found);
    Ok(json!({ "printers": found }))
}

/// Asks one address whether a printer is there, for "Enter IP instead" when a scan heard nothing.
/// Every connector that can ask a single address does (a Bambu Lab printer answers an SSDP search
/// sent to it with its model and serial number; an Elegoo SDCP printer answers `M99999` with its name,
/// model and firmware). Nothing signs in. The reply is `{"printers": [...]}`,
/// empty when nothing answered.
async fn probe(b: &Bridge, p: &Value) -> Rpc<Value> {
    let host = str_arg(p, "host")?;
    if host.parse::<std::net::IpAddr>().is_err() || !is_lan_host(&host) {
        return Err(RpcError::new(
            "bad_request",
            "enter an IP address on the local network",
        ));
    }
    let ms = p
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(1500)
        .clamp(200, 5000);
    let window = Duration::from_millis(ms);
    let experimental = b.hub.experimental();
    let found: Vec<sx_connect::DiscoveredPrinter> =
        futures::future::join_all(b.connectors.iter().map(|c| c.probe(&host, window)))
            .await
            .into_iter()
            .flatten()
            .filter(|d| experimental || !sx_connect::is_experimental(&d.plugin))
            .collect();
    b.remember_names(&found);
    Ok(json!({ "printers": found }))
}

/// Tries a printer without registering it: reach it, sign in, read its state, read its temperatures.
/// Nothing on the printer changes. The reply always succeeds as an RPC; `ok` and `cause` say what
/// happened, and `steps` show how far it got (`ok: null` means not reached). Causes are
/// `unreachable`, `auth`, `timeout`, `protocol`, `not_supported` and `bad_request`. A failure also
/// carries a stable `kind` for the words to show (`tls`, `auth`, `timeout` or `other`) and the raw
/// error in `details`, which is for copying into a report, not for the screen. A Bambu Lab printer's
/// reply adds `certificate`, whether Bambu Lab's CA issued its certificate for that serial; it is
/// recorded only and never refuses the printer. A refused sign-in whose printer said why adds
/// `authNeed` (`not_trusted`, `key_wrong` or `login_required`).
/// The four steps a printer test reports, each passed, failed or not reached (None).
fn test_steps(reach: Option<bool>, sign_in: Option<bool>, state: Option<bool>, temps: Option<bool>) -> Value {
    json!([
        { "id": "reach", "ok": reach },
        { "id": "sign_in", "ok": sign_in },
        { "id": "read_state", "ok": state },
        { "id": "read_temperatures", "ok": temps },
    ])
}

/// A printer test that reached the connector and failed: the steps that passed, the cause in the words older apps
/// know, the finer kind, and the printer's certificate when one was seen.
fn failed_test(rpc: &RpcError, certificate: Option<Value>) -> Value {
    let st = match rpc.code.as_str() {
        // A TLS failure means the printer answered but the secure connection did not come up.
        "unreachable" | "tls" | "timeout" => test_steps(Some(false), None, None, None),
        "auth" => test_steps(Some(true), Some(false), None, None),
        _ => test_steps(Some(true), Some(true), Some(false), None),
    };
    let cause = match rpc.code.as_str() {
        "unreachable" | "auth" | "not_supported" | "timeout" => rpc.code.clone(),
        "tls" => "unreachable".to_owned(),
        _ => "protocol".to_owned(),
    };
    let kind = match rpc.code.as_str() {
        "tls" | "auth" | "timeout" => rpc.code.clone(),
        _ => "other".to_owned(),
    };
    let mut out = json!({ "ok": false, "cause": cause, "kind": kind, "message": rpc.message, "details": rpc.message, "steps": st });
    if let (Some(c), Some(o)) = (certificate, out.as_object_mut()) {
        o.insert("certificate".into(), c);
    }
    if let (Some(t), Some(o)) = (rpc.tunnel_problem(), out.as_object_mut()) {
        o.insert("tunnelProblem".into(), t);
    }
    out
}

async fn test_printer(b: &Bridge, p: &Value) -> Rpc<Value> {
    let config: PrinterConfig = arg(p, "config")?;
    let config = match through_app(b, config).await {
        Ok(c) => c,
        Err(e) => {
            return Ok(
                json!({ "ok": false, "cause": e.code, "kind": "other", "message": e.message, "details": e.message, "steps": test_steps(None, None, None, None) }),
            );
        }
    };
    let fail = |cause: &str, message: String, st: Value| {
        let kind = match cause {
            "auth" => "auth",
            "timeout" => "timeout",
            _ => "other",
        };
        Ok(
            json!({ "ok": false, "cause": cause, "kind": kind, "message": message, "details": message, "steps": st }),
        )
    };
    let certificate = || sx_connect::certificate_check(&config.host).map(|c| json!(c));
    if let Err(why) = printer_place(&config) {
        return fail("bad_request", why, test_steps(None, None, None, None));
    }
    let Some(connector) = b.connectors.iter().find(|c| c.manifest().id == config.plugin) else {
        return fail(
            "not_supported",
            format!("no plugin {}", config.plugin),
            test_steps(None, None, None, None),
        );
    };
    if sx_connect::is_experimental(&config.plugin) && !b.hub.experimental() {
        return fail(
            "not_supported",
            hub_rpc::experimental_refusal(&config.plugin).message,
            test_steps(None, None, None, None),
        );
    }
    let run = async {
        let session = connector.connect(&config, b.secrets.as_ref()).await?;
        let status = session.status().await?;
        // What the printer says about itself, so setup fills the form from it. Not reading it is
        // not a failed test.
        let hardware = session.hardware().await.ok().flatten();
        Ok::<_, ConnectError>((status, hardware))
    };
    match tokio::time::timeout(Duration::from_secs(15), run).await {
        Err(_) => fail(
            "timeout",
            "the printer did not answer in 15 seconds".to_owned(),
            test_steps(None, None, None, None),
        ),
        Ok(Err(e)) => {
            let need = e.login_need();
            let mut out = failed_test(&RpcError::from(e), certificate());
            if let (Some(n), Some(o)) = (need, out.as_object_mut()) {
                o.insert("authNeed".into(), json!(n));
            }
            Ok(out)
        }
        Ok(Ok((status, hardware))) => {
            let has_temps = !status.nozzles.is_empty() || status.bed.is_some();
            let mut out = serde_json::Map::new();
            out.insert("ok".into(), json!(true));
            out.insert("state".into(), json!(status.state));
            out.insert(
                "steps".into(),
                test_steps(Some(true), Some(true), Some(true), Some(has_temps)),
            );
            if let Some(n) = status.nozzles.first() {
                out.insert("nozzleC".into(), json!(n.current.round()));
            }
            if let Some(bed) = &status.bed {
                out.insert("bedC".into(), json!(bed.current.round()));
            }
            if let Some(h) = hardware.and_then(|h| serde_json::to_value(h).ok()) {
                out.insert("hardware".into(), h);
            }
            if let Some(c) = certificate() {
                out.insert("certificate".into(), c);
            }
            Ok(Value::Object(out))
        }
    }
}

/// A reader of the printer's camera: its own `cameraUrl` when the config has one, else the
/// connector's. Every reader of one printer shares one connection (`feeds.rs`): a running feed is
/// joined, else one is opened, one opener at a time. A still while the camera rests after its last
/// session gets that session's last key frame. A viewer whose camera dropped the connection gets a
/// feed that keeps trying; anything else that fails to open is the error. While the camera is held
/// after closing PLAYs in a row, nothing opens it: a still gets the last key frame, or the busy
/// error. `purpose` says in the connection log who asked (a probe, a live view, a still).
pub(crate) async fn camera_source(
    b: &Arc<Bridge>,
    id: &str,
    purpose: &str,
) -> Rpc<sx_connect::camera::FrameStream> {
    use futures::StreamExt;
    let shared = |s| {
        sx_connect::trace(
            id,
            format_args!("camera source for {purpose}: joined the open feed"),
        );
        Ok(s)
    };
    // A still lets go at its first key frame and keeps no feed open after it; anything else does.
    let viewer = purpose != "still";
    // A held camera has no session playing; a feed of it is only waiting to try again.
    if !viewer && let Some(left) = b.feeds.held(id) {
        if let Some(f) = b.feeds.last_key(id) {
            sx_connect::trace(
                id,
                format_args!(
                    "camera source for still: the camera is held for {} s more; the last key frame",
                    left.as_secs()
                ),
            );
            return Ok(futures::stream::iter([f]).boxed());
        }
        sx_connect::trace(
            id,
            format_args!(
                "camera source for still: the camera is held for {} s more; no frame to give",
                left.as_secs()
            ),
        );
        return Err(crate::feeds::busy_error(left));
    }
    if let Some(s) = b.feeds.subscribe(id, viewer) {
        return shared(s);
    }
    let opener = b.feeds.opener(id);
    let _one_at_a_time = opener.lock().await;
    if let Some(s) = b.feeds.subscribe(id, viewer) {
        return shared(s);
    }
    if !viewer && let Some(rest) = b.feeds.resting(id) {
        match rest {
            crate::feeds::Rest::Frame(f) => {
                sx_connect::trace(
                    id,
                    "camera source for still: the camera rests after its last session; its last key frame",
                );
                return Ok(futures::stream::iter([f]).boxed());
            }
            // No frame to reuse: wait the rest out rather than start a PLAY the camera drops.
            crate::feeds::Rest::Wait(left) => {
                sx_connect::trace(
                    id,
                    format_args!(
                        "camera source for still: the camera rests after its last session; waiting {} ms",
                        left.as_millis()
                    ),
                );
                tokio::time::sleep(left).await;
            }
        }
    }
    if !viewer {
        if let Some((f, ago)) = b.feeds.paced_still(id) {
            sx_connect::trace(
                id,
                format_args!(
                    "camera source for still: a still opened a session {} s ago; the last key frame",
                    ago.as_secs()
                ),
            );
            return Ok(futures::stream::iter([f]).boxed());
        }
        b.feeds.still_opening(id);
    }
    let got = open_camera_source(b, id).await;
    match &got {
        Ok(_) => sx_connect::trace(id, format_args!("camera source for {purpose}: open")),
        Err(e) => sx_connect::trace(
            id,
            format_args!("camera source for {purpose}: {} ({})", e.message, e.code),
        ),
    }
    if let Err(e) = &got
        && !(viewer && crate::feeds::retryable(e))
    {
        return Err(e.clone());
    }
    let reopen: crate::feeds::Opener = {
        let (b, id) = (b.clone(), id.to_owned());
        Arc::new(move || {
            let (b, id) = (b.clone(), id.clone());
            Box::pin(async move { open_camera_source(&b, &id).await })
        })
    };
    Ok(b.feeds.start(id, got, viewer, reopen))
}

async fn open_camera_source(b: &Arc<Bridge>, id: &str) -> Rpc<sx_connect::camera::FrameStream> {
    // After closing PLAYs in a row the camera gets a quiet gap: quick tries keep it refusing.
    if let Some(left) = b.feeds.held(id) {
        sx_connect::trace(
            id,
            format_args!(
                "camera session not opened: the camera is held for {} s more",
                left.as_secs()
            ),
        );
        return Err(crate::feeds::busy_error(left));
    }
    let config = b
        .printers
        .lock()
        .await
        .get(id)
        .map(|r| r.config.clone())
        .ok_or_else(|| RpcError::new("not_found", format!("no printer {id}")))?;
    let open = async {
        if config.camera_url.is_some() {
            Ok(sx_connect::camera::open_url(&config, b.secrets_ref()).await)
        } else {
            session(b, id).await?.stream().await.map_err(RpcError::from)
        }
    };
    // The 10 s start after any earlier session of this camera has been ended: waiting out its
    // TEARDOWN never uses up the open's time.
    sx_connect::camera::after_teardowns(&config).await;
    let got = match tokio::time::timeout(Duration::from_secs(10), open).await {
        Ok(Ok(Some(s))) => Ok(s),
        Ok(Ok(None)) => Err(RpcError::new(
            "not_supported",
            "This printer has no camera stream.",
        )),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(RpcError::new(
            "unreachable",
            "The camera did not answer in 10 seconds.",
        )),
    };
    // A camera that dropped the new session (the H2D does now and then) counts as refused.
    let refused = got.as_ref().is_err_and(|e| e.code == "timeout");
    if got.is_ok() || refused {
        let tally = b.feeds.count_open(id, refused);
        sx_connect::trace(
            id,
            format_args!(
                "camera session {}: {tally}",
                if refused { "refused" } else { "opened" }
            ),
        );
    }
    got
}

/// Starts a live camera stream. Frames arrive as binary messages (see `camera.rs`), stats and the end
/// of the stream as `camera.stats` and `camera.ended` events. `quality` is `low`, `medium`, `high` or
/// `auto` (start high and step down when the client falls behind).
async fn camera_open(
    b: &Arc<Bridge>,
    conn: &mut Conn,
    tx: &mpsc::UnboundedSender<Message>,
    p: &Value,
) -> Rpc<Value> {
    let printer = str_arg(p, "printerId")?;
    let quality = match p.get("quality").and_then(Value::as_str) {
        None => camera::HIGH,
        Some(q) => camera::parse_quality(q)
            .ok_or_else(|| RpcError::new("bad_request", "quality is low, medium, high or auto"))?,
    };
    if conn.streams.len() >= camera::MAX_STREAMS {
        return Err(RpcError::new("bad_request", "too many camera streams open"));
    }
    let src = camera_source(b, &printer, "live view").await?;
    let id = conn.next_stream;
    conn.next_stream += 1;
    let ctl = Arc::new(camera::Control {
        quality: AtomicU8::new(quality),
        ceiling: AtomicU8::new(quality),
        // `jpegOnly`: the client (a phone, through the app) cannot decode H.264.
        jpeg_only: p.get("jpegOnly").and_then(Value::as_bool) == Some(true),
        codecs: crate::h264::codec_dir(b.hub.dir.as_ref().map(crate::hub::StateDir::path)),
    });
    sx_connect::trace(
        &printer,
        format_args!("live view {id} opened ({})", camera::quality_name(quality)),
    );
    let status = b.feeds.status(&printer);
    let task = tokio::spawn(camera::run(
        id,
        printer.clone(),
        status,
        src,
        tx.clone(),
        conn.queued.clone(),
        ctl.clone(),
    ));
    conn.streams.insert(id, (task, ctl, printer));
    Ok(json!({ "stream": id, "quality": camera::quality_name(quality), "route": "lan" }))
}

/// Looks at the camera before a stream starts: how fast the first frame comes and how many frames a
/// second the printer gives. `recommended` is a starting quality for the player.
///
/// One probe per camera at a time, and none beside a reader: a probe while another probe of the
/// printer runs, while a live view or still reads its camera, or while the camera is held after
/// closing PLAYs in a row answers `busy` at once (`busyWith` says which; `retryInMs` the hold left)
/// and does not touch the camera. Waiting instead would join a feed under a second old and count the
/// frames it replays as live ones.
async fn camera_probe(b: &Arc<Bridge>, p: &Value) -> Rpc<Value> {
    use sx_connect::camera::FrameKind;
    let printer = str_arg(p, "printerId")?;
    if !b.printers.lock().await.contains_key(printer.as_str()) {
        return Err(RpcError::new("not_found", format!("no printer {printer}")));
    }
    let window = Duration::from_millis(
        p.get("windowMs")
            .and_then(Value::as_u64)
            .unwrap_or(2000)
            .clamp(500, 5000),
    );
    let busy = |with: &str, left: Option<Duration>| {
        sx_connect::trace(&printer, format_args!("camera probe: busy ({with})"));
        let mut out = json!({
            "ok": false, "busy": true, "busyWith": with,
            "kind": null, "firstFrameMs": null, "fps": 0.0, "kbps": 0.0, "recommended": "low",
        });
        if let (Some(left), Some(o)) = (left, out.as_object_mut()) {
            o.insert(
                "retryInMs".to_owned(),
                json!(u64::try_from(left.as_millis()).unwrap_or(u64::MAX).max(1)),
            );
        }
        out
    };
    let Some(_probing) = b.feeds.begin_probe(&printer) else {
        return Ok(busy("probe", None));
    };
    if let Some(left) = b.feeds.held(&printer) {
        return Ok(busy("held", Some(left)));
    }
    if b.feeds.readers(&printer) > 0 {
        return Ok(busy("stream", None));
    }
    let started = Instant::now();
    let mut src = camera_source(b, &printer, "probe").await?;
    let (mut frames, mut bytes, mut first_ms, mut kind) = (0_u32, 0_usize, None, None);
    let (mut first_at, mut last_at) = (None::<Instant>, None::<Instant>);
    let end = tokio::time::Instant::now() + window;
    while let Ok(Some(f)) = tokio::time::timeout_at(end, src.next()).await {
        first_ms.get_or_insert_with(|| u64::try_from(started.elapsed().as_millis()).unwrap_or(0));
        kind = Some(f.kind);
        first_at.get_or_insert_with(Instant::now);
        last_at = Some(Instant::now());
        frames += 1;
        bytes += f.data.len();
        if frames >= 60 {
            break;
        }
    }
    // The rate is measured from the first frame to the last, so connecting does not count against it.
    let secs = match (first_at, last_at) {
        (Some(a), Some(z)) => z.duration_since(a).as_secs_f64().max(0.001),
        _ => 0.001,
    };
    let measured = if frames > 1 {
        f64::from(frames - 1) / secs
    } else {
        0.0
    };
    // A probe that joined a running feed got its replay first; the feed's own rate and whether a
    // frame came lately say whether it is alive. The cached key frame alone is not a live feed.
    let health = b.feeds.health(&printer);
    let fps = health.map_or(measured, |(rate, _)| rate);
    let ok = frames > 0 && health.is_none_or(|(_, fresh)| fresh);
    let recommended = if frames == 0 {
        "low"
    } else if fps >= 8.0 && first_ms.unwrap_or(u64::MAX) < 1500 {
        "high"
    } else if fps >= 2.0 {
        "medium"
    } else {
        "low"
    };
    sx_connect::trace(
        &printer,
        format_args!(
            "camera probe: {frames} frames, {fps:.1} fps{}, first after {first_ms:?} ms{}",
            if health.is_some() {
                " (the open feed's rate)"
            } else {
                ""
            },
            if ok { "" } else { ", not healthy" }
        ),
    );
    Ok(json!({
        "ok": ok,
        "kind": kind.map(|k| if k == FrameKind::Jpeg { "jpeg" } else { "h264" }),
        "firstFrameMs": first_ms,
        "fps": (fps * 10.0).round() / 10.0,
        "kbps": (f64::from(u32::try_from(bytes).unwrap_or(u32::MAX)) * 8.0 / 1000.0 / secs).round(),
        "recommended": recommended,
    }))
}

/// Finds ONVIF cameras with a WS-Discovery probe. A user started action, like `discover`. Cameras off
/// the local network are dropped. `cameraUrl` is what to put in a printer's config to use the camera.
async fn discover_cameras(b: &Bridge, p: &Value) -> Rpc<Value> {
    let ms = p
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(3000)
        .clamp(300, 10_000);
    let cams = if b.mdns.disabled {
        Vec::new()
    } else {
        let target = b.mdns.onvif_target.unwrap_or_else(|| {
            (
                sx_connect::onvif::DISCOVERY_GROUP,
                sx_connect::onvif::DISCOVERY_PORT,
            )
                .into()
        });
        sx_connect::onvif::discover(target, Duration::from_millis(ms)).await
    };
    let list: Vec<Value> = cams
        .into_iter()
        .filter(|c| is_lan_host(&c.host))
        .map(|c| {
            let host = if c.host.contains(':') {
                format!("[{}]", c.host)
            } else {
                c.host.clone()
            };
            json!({
                "host": c.host, "port": c.port, "name": c.name, "hardware": c.hardware,
                "cameraUrl": format!("onvif://{host}:{}", c.port),
            })
        })
        .map(strip_nulls)
        .collect();
    Ok(json!({ "cameras": list }))
}

#[cfg(test)]
mod place_tests {
    use super::printer_place;
    use sx_connect::PrinterConfig;
    use sx_connect::tunnel::TunnelKind;

    fn cfg(plugin: &str, host: &str, tunnel: Option<TunnelKind>) -> PrinterConfig {
        serde_json::from_value(serde_json::json!({
            "id": "p", "name": "p", "plugin": plugin, "host": host,
            "credentialRef": "p-key",
            "tunnel": tunnel,
        }))
        .unwrap()
    }

    #[test]
    fn printers_stay_on_the_local_network_unless_an_allowed_tunnel_carries_them() {
        assert!(printer_place(&cfg("octoprint", "192.168.1.20", None)).is_ok());
        assert!(printer_place(&cfg("octoprint", "abc.tunnels.app.obico.io", None)).is_err());
        let obico = Some(TunnelKind::Obico);
        assert!(printer_place(&cfg("octoprint", "abc.tunnels.app.obico.io", obico)).is_ok());
        assert!(printer_place(&cfg("moonraker", "abc.tunnels.app.obico.io", obico)).is_ok());
        for (plugin, host) in [
            ("octoprint", "192.168.1.20"),
            ("octoprint", "example.com"),
            ("octoprint", "abc.tunnels.app.obico.io.evil.example"),
            ("octoprint", "a.b.tunnels.app.obico.io"),
            ("octoprint", "u:p@abc.tunnels.app.obico.io"),
            ("octoprint", "8.8.8.8"),
            ("bambu", "abc.tunnels.app.obico.io"),
        ] {
            let why = printer_place(&cfg(plugin, host, obico)).unwrap_err();
            assert!(!why.is_empty(), "{plugin} {host}");
        }
        // The kind is a closed list: an unknown one does not parse.
        let unknown: Result<PrinterConfig, _> = serde_json::from_value(serde_json::json!({
            "id": "p", "name": "p", "plugin": "octoprint", "host": "x.octoeverywhere.com", "tunnel": "octoeverywhere",
        }));
        assert!(unknown.is_err());
    }
}

#[cfg(test)]
mod card_map_tests {
    use super::*;

    fn card(id: &str, expires_at: &str) -> sx_permit::ApprovalRequest {
        sx_permit::ApprovalRequest {
            id: id.to_owned(),
            session_id: "s".into(),
            tool: "printer.pause".into(),
            permission: sx_permit::PermissionClass::Start,
            title: String::new(),
            lines: vec![],
            printer_id: Some("bay-1".into()),
            params_hash: sx_permit::hash_params(&json!({})),
            actions: vec![sx_permit::ApprovalAction {
                action: "printer.pause".into(),
                target: "bay-1".into(),
                params_hash: sx_permit::hash_params(&json!({ "printerId": "bay-1" })),
            }],
            expires_at: expires_at.into(),
            origin: None,
        }
    }

    #[test]
    fn the_hub_forgets_who_raised_a_card_once_it_is_decided_or_expires() {
        let broker = sx_permit::ApprovalBroker::new().unwrap();
        let mut raisers = HashMap::new();
        let mut partners = HashMap::new();
        for (id, expires_at) in [
            ("granted", "2099-01-01T00:00:00.000Z"),
            ("denied", "2099-01-01T00:00:00.000Z"),
            ("expired", "2000-01-01T00:00:00.000Z"),
            ("waiting", "2099-01-01T00:00:00.000Z"),
        ] {
            broker.register(card(id, expires_at)).unwrap();
            raisers.insert(
                id.to_owned(),
                CardRaiser {
                    role: RaiserRole::Partner,
                    id: Some("key".into()),
                },
            );
            partners.insert(id.to_owned(), "Example Phone".to_owned());
        }
        broker.grant("granted").unwrap();
        broker.deny("denied").unwrap();
        forget_closed_cards(&broker, &mut raisers, &mut partners);
        assert_eq!(raisers.keys().collect::<Vec<_>>(), ["waiting"], "{raisers:?}");
        assert_eq!(partners.keys().collect::<Vec<_>>(), ["waiting"], "{partners:?}");
        broker.deny("waiting").unwrap();
        forget_closed_cards(&broker, &mut raisers, &mut partners);
        assert!(
            raisers.is_empty() && partners.is_empty(),
            "{raisers:?} {partners:?}"
        );
    }
}
