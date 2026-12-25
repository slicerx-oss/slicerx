// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! A WebSocket connection that stays up: connects, sends a greeting, keeps alive, hands every
//! text frame to a callback, and reconnects every two seconds after a drop or when the printer goes
//! silent. Used by the drivers whose printers push status over a WebSocket (Elegoo SDCP, Creality).
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Bytes, Message};

use crate::error::{Error, Result};

/// How many keepalives in a row may go by with nothing heard before the link counts as down. A printer
/// that loses power or Wi-Fi closes nothing, and sends into its open connection succeed for minutes.
const SILENT_KEEPALIVES: u32 = 3;

/// Handles one text frame and may answer with a text frame of its own.
pub(crate) type OnText = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
/// Called with `true` after each connect and `false` after each drop.
pub(crate) type OnLink = Arc<dyn Fn(bool) + Send + Sync>;
/// Frames to send right after each connect.
pub(crate) type Greeting = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

pub(crate) struct WsLinkSpec {
    pub url: String,
    pub subprotocol: Option<&'static str>,
    pub greeting: Greeting,
    /// A frame sent on an interval so idle printers keep the socket open, and answer: see
    /// [`SILENT_KEEPALIVES`].
    pub keepalive: Option<(Duration, String)>,
}

pub(crate) struct WsLink {
    pub out: mpsc::UnboundedSender<String>,
    task: JoinHandle<()>,
}

impl Drop for WsLink {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl WsLink {
    /// Connects once (failing with `Unreachable` if that does not work within 8 seconds) and then
    /// keeps the link up in the background.
    pub(crate) async fn start(
        printer: &str,
        spec: WsLinkSpec,
        on_text: OnText,
        on_link: OnLink,
    ) -> Result<WsLink> {
        let mut request = spec
            .url
            .as_str()
            .into_client_request()
            .map_err(|e| Error::Config(e.to_string()))?;
        if let Some(p) = spec.subprotocol {
            request.headers_mut().insert(
                "Sec-WebSocket-Protocol",
                p.parse().map_err(|_| Error::Config("subprotocol".to_owned()))?,
            );
        }
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        let (first_tx, first_rx) = oneshot::channel::<Result<()>>();
        let id = printer.to_owned();
        let task = tokio::spawn(async move {
            let mut first = Some(first_tx);
            loop {
                match connect_async(request.clone()).await {
                    Err(e) => {
                        if let Some(tx) = first.take() {
                            let _ = tx.send(Err(Error::unreachable(&id, e)));
                            return;
                        }
                    }
                    Ok((mut ws, _)) => {
                        on_link(true);
                        if let Some(tx) = first.take() {
                            let _ = tx.send(Ok(()));
                        }
                        for frame in (spec.greeting)() {
                            let _ = ws.send(Message::text(frame)).await;
                        }
                        let period = spec.keepalive.as_ref().map_or(Duration::from_secs(3600), |k| k.0);
                        let mut tick = tokio::time::interval(period);
                        // Ticks missed while the computer slept do not come all at once and count as silence.
                        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
                        tick.reset();
                        let mut silent = 0;
                        loop {
                            tokio::select! {
                                msg = ws.next() => {
                                    silent = 0;
                                    match msg {
                                        Some(Ok(Message::Text(t))) => {
                                            if let Some(reply) = on_text(t.as_str())
                                                && ws.send(Message::text(reply)).await.is_err()
                                            {
                                                break;
                                            }
                                        }
                                        Some(Ok(Message::Ping(p))) => { let _ = ws.send(Message::Pong(p)).await; }
                                        Some(Ok(_)) => {}
                                        _ => break,
                                    }
                                }
                                cmd = out_rx.recv() => match cmd {
                                    Some(text) => { if ws.send(Message::text(text)).await.is_err() { break; } }
                                    None => return,
                                },
                                _ = tick.tick() => {
                                    if let Some((_, frame)) = &spec.keepalive {
                                        if silent == SILENT_KEEPALIVES
                                            || ws.send(Message::text(frame.clone())).await.is_err()
                                        {
                                            break;
                                        }
                                        // Every WebSocket peer answers a ping, also one that ignores the frame.
                                        if silent > 0 && ws.send(Message::Ping(Bytes::new())).await.is_err() {
                                            break;
                                        }
                                        silent += 1;
                                    }
                                }
                            }
                        }
                        on_link(false);
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
        match tokio::time::timeout(Duration::from_secs(8), first_rx).await {
            Ok(Ok(Ok(()))) => Ok(WsLink { out, task }),
            Ok(Ok(Err(e))) => Err(e),
            _ => {
                task.abort();
                Err(Error::unreachable(printer, "WebSocket connection timed out"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::push::PushState;
    use crate::types::{PrinterState, PrinterStatus};
    use serde_json::Value;

    fn printing(printer: &str, _: &Value) -> PrinterStatus {
        PrinterStatus {
            state: PrinterState::Printing,
            ..PrinterStatus::offline(printer)
        }
    }

    /// A printer that sends one status after the greeting. Then it reads on, and so answers a ping, or it stops
    /// reading with the connection left open, as a printer without power does.
    async fn connect(alive: bool) -> (Arc<PushState>, WsLink, JoinHandle<()>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", l.local_addr().unwrap());
        let printer = tokio::spawn(async move {
            let (sock, _) = l.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            ws.next().await.unwrap().unwrap();
            ws.send(Message::text(r#"{"state":1}"#)).await.unwrap();
            while alive && ws.next().await.is_some() {}
            std::future::pending::<()>().await;
        });
        let push = Arc::new(PushState::new("bay-1", printing));
        let (on_text, on_link) = (push.clone(), push.clone());
        let link = WsLink::start(
            "bay-1",
            WsLinkSpec {
                url,
                subprotocol: None,
                greeting: Arc::new(|| vec!["state".to_owned()]),
                keepalive: Some((Duration::from_millis(50), "state".to_owned())),
            },
            Arc::new(move |t| {
                if let Ok(Value::Object(update)) = serde_json::from_str(t) {
                    on_text.merge(&update);
                }
                None
            }),
            Arc::new(move |up| on_link.set_link(up)),
        )
        .await
        .unwrap();
        assert!(push.first_state(Duration::from_secs(5)).await);
        assert_eq!(push.snapshot().state, PrinterState::Printing);
        (push, link, printer)
    }

    #[tokio::test]
    async fn a_printer_that_goes_silent_without_closing_reads_as_offline() {
        let (push, _link, printer) = connect(false).await;
        let offline = async {
            while push.is_connected() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let dropped = tokio::time::timeout(Duration::from_secs(3), offline).await;
        assert!(
            dropped.is_ok(),
            "still {:?} after 60 unanswered keepalives",
            push.snapshot().state
        );
        assert_eq!(push.snapshot().state, PrinterState::Offline);
        printer.abort();
    }

    #[tokio::test]
    async fn a_quiet_printer_that_still_answers_a_ping_stays_connected() {
        let (push, _link, printer) = connect(true).await;
        let mut events = push.events();
        events.next().await.unwrap();
        let changed = tokio::time::timeout(Duration::from_secs(1), events.next()).await;
        assert!(changed.is_err(), "{changed:?}");
        assert!(push.is_connected());
        printer.abort();
    }
}
