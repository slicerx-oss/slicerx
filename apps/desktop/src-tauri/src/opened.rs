// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! Files and links the system hands to the app: a double-clicked model or project, and "Open in" links
//! (`slicerx://open?url=https://...`, with the edition's own scheme in a white-label build). Files join the same registry the open dialog uses, so the webview
//! still never names a path. A link's file is downloaded to the app's cache folder first: https only, a size
//! limit, and only the model extensions below. Vault links (`slicerx://vault/<slug>`, from a design's page on the
//! website) go to the page, which opens that design's sheet.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri::{AppHandle, Emitter, Manager, State};

use crate::files::{FileRef, OpenFiles};

/// What the app opens. Everything else the system passes is ignored.
const EXTENSIONS: [&str; 11] = [
    "stl", "3mf", "sx3mf", "sxlock", "gcode", "obj", "amf", "step", "stp", "igs", "iges",
];
const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;

/// Files that arrived before the webview was listening.
#[derive(Default)]
pub struct Pending(Mutex<Vec<FileRef>>);

/// Sign-in links (`slicerx://auth/callback?code=...`) waiting for the page to finish them.
#[derive(Default)]
pub struct PendingAuth(Mutex<Vec<String>>);

/// Vault designs asked for by link (`slicerx://vault/<slug>`, from a design's page on the website), by slug.
#[derive(Default)]
pub struct PendingVault(Mutex<Vec<String>>);

/// The design a Vault link names: `<scheme>://vault/<slug>`, with the slug as the Vault writes them.
pub fn vault_link_slug(url: &str) -> Option<String> {
    vault_link_slug_for(&crate::brand::get().scheme, url)
}

fn vault_link_slug_for(scheme: &str, url: &str) -> Option<String> {
    let rest = url.strip_prefix(scheme)?.strip_prefix("://vault/")?;
    let slug = rest.split(['?', '#']).next()?.trim_end_matches('/');
    let ok = (2..=81).contains(&slug.len())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !slug.starts_with('-');
    ok.then(|| slug.to_owned())
}

/// Holds a Vault link for the page, which opens the design's sheet, and brings the window forward.
fn hand_over_vault(app: &AppHandle, slug: String) {
    {
        let state = app.state::<PendingVault>();
        let mut pending = state.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // A cold start can see the same link twice (the launch arguments and the deep link plugin).
        if !pending.contains(&slug) {
            pending.push(slug);
        }
    }
    let _ = app.emit("sx-open-vault", ());
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// True for this edition's sign-in callback link, which the page exchanges for a session.
pub fn is_auth_callback(url: &str) -> bool {
    is_auth_callback_for(&crate::brand::get().scheme, url)
}

fn is_auth_callback_for(scheme: &str, url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix(scheme)
        .and_then(|r| r.strip_prefix("://auth/callback"))
    else {
        return false;
    };
    rest.is_empty() || rest.starts_with(['?', '#']) || rest.starts_with("/?")
}

/// Holds a sign-in link for the page and brings the window forward, since the link came from the browser.
fn hand_over_sign_in(app: &AppHandle, url: String) {
    {
        let state = app.state::<PendingAuth>();
        let mut pending = state.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // A cold start can see the same link twice (the launch arguments and the deep link plugin).
        if !pending.contains(&url) {
            pending.push(url);
        }
    }
    let _ = app.emit("sx-auth-callback", ());
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

pub fn wanted(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The https address in an "Open in" link with this edition's scheme, or None for anything else.
pub fn link_target(url: &str) -> Option<String> {
    link_target_for(&crate::brand::get().scheme, url)
}

fn link_target_for(scheme: &str, url: &str) -> Option<String> {
    let rest = url.strip_prefix(scheme)?.strip_prefix("://open")?;
    let rest = rest.strip_prefix("/?").or_else(|| rest.strip_prefix('?'))?;
    let (_, value) = rest
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == "url")?;
    let decoded = percent_decode(value)?;
    let target = decoded.strip_prefix("https://")?;
    // A host is required, and a login in the address would be sent along.
    let host = target.split(['/', '?', '#']).next().unwrap_or("");
    (!host.is_empty() && !host.contains('@')).then_some(decoded)
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The file name a link's address ends in, when it is one of ours.
fn name_from(target: &str) -> Option<String> {
    let path = target.strip_prefix("https://")?.split(['?', '#']).next()?;
    let name = path.rsplit('/').next()?;
    let ok = !name.is_empty()
        && name.len() <= 120
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._- ()".contains(c))
        && !name.starts_with('.')
        && wanted(Path::new(name));
    ok.then(|| name.to_owned())
}

fn register(app: &AppHandle, path: PathBuf) -> FileRef {
    let files = app.state::<OpenFiles>();
    files.add(path)
}

fn announce(app: &AppHandle, refs: Vec<FileRef>) {
    if refs.is_empty() {
        return;
    }
    let pending = app.state::<Pending>();
    // Held until the webview asks, then the event is for later arrivals; both paths hand over each file once.
    add_pending(
        &mut pending
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        refs,
    );
    let _ = app.emit("sx-open-files", ());
}

/// Adds files to those waiting for the webview, each path once: a file the system hands over twice before the
/// webview asks opens once.
fn add_pending(pending: &mut Vec<FileRef>, refs: Vec<FileRef>) {
    for r in refs {
        if !pending.iter().any(|p| p.path() == r.path()) {
            pending.push(r);
        }
    }
}

/// The links among what the deep link plugin passes on, without `file://` URLs. On macOS the plugin passes on every
/// URL of the system's open event, double-clicked files included, and the app's own handler of that event already
/// opens them. Taken from the plugin as well, a double-clicked project opened twice, its plates added a second time.
pub fn links_only<I: IntoIterator<Item = String>>(urls: I) -> Vec<String> {
    urls.into_iter()
        .filter(|u| !u.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("file://")))
        .collect()
}

/// The files among a second launch's arguments, for `handle`. A name relative to the folder that launch was started
/// in (`cwd`) gets its full path: the running app works in another folder. Links go to the deep link plugin.
pub fn launch_items(argv: Vec<String>, cwd: &str) -> Vec<String> {
    argv.into_iter()
        .skip(1)
        .filter_map(|a| {
            if a.starts_with("file://") {
                Some(a)
            } else if a.contains("://") {
                None
            } else {
                Some(Path::new(cwd).join(a).to_string_lossy().into_owned())
            }
        })
        .collect()
}

/// The "Open in" link whose dialog or download is under way. Links are taken one at a time, so a page cannot stack up
/// dialogs: the same link again while it is in hand is dropped (a cold start can also deliver it twice), and another
/// link is refused with a message until the first is answered and done.
static LINK_IN_HAND: Mutex<Option<String>> = Mutex::new(None);

/// Holds the link's turn; the next link may come once it is dropped.
struct LinkTurn(&'static Mutex<Option<String>>);

impl Drop for LinkTurn {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

#[derive(Debug, PartialEq)]
enum Claim {
    Took,
    Same,
    Busy,
}

fn claim_link(slot: &'static Mutex<Option<String>>, link: &str) -> (Claim, Option<LinkTurn>) {
    let mut held = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    match held.as_deref() {
        Some(l) if l == link => (Claim::Same, None),
        Some(_) => (Claim::Busy, None),
        None => {
            *held = Some(link.to_owned());
            (Claim::Took, Some(LinkTurn(slot)))
        }
    }
}

/// This link's turn, or None when it is a repeat of the one in hand (dropped) or another link is in hand (refused,
/// with a message).
fn take_turn(app: &AppHandle, link: &str) -> Option<LinkTurn> {
    let (claim, turn) = claim_link(&LINK_IN_HAND, link);
    if claim == Claim::Busy {
        let _ = app.emit(
            "sx-open-failed",
            format!(
                "{} is already asking about a link. Answer that one first, then open this link again.",
                crate::brand::get().name
            ),
        );
    }
    turn
}

/// Handles what the system passed: file paths, `file://` URLs and "Open in" links.
pub fn handle(app: &AppHandle, items: Vec<String>) {
    let mut refs = Vec::new();
    for item in items {
        if is_auth_callback(&item) {
            hand_over_sign_in(app, item);
            continue;
        }
        if let Some(slug) = vault_link_slug(&item) {
            hand_over_vault(app, slug);
            continue;
        }
        if let Some((sha, name)) = download_link(&item) {
            let Some(turn) = take_turn(app, &item) else {
                continue;
            };
            let app = app.clone();
            std::thread::spawn(move || {
                let _turn = turn;
                if !confirmed_download(&app, &name) {
                    return;
                }
                let found = match app.path().download_dir() {
                    Ok(dir) => downloaded_model(&dir, &sha, &name, std::time::SystemTime::now()),
                    Err(_) => Err(not_in_downloads(&name)),
                };
                match found {
                    Ok(path) => announce(&app, vec![register(&app, path)]),
                    Err(e) => {
                        let _ = app.emit("sx-open-failed", e);
                    }
                }
            });
            continue;
        }
        if let Some(target) = link_target(&item) {
            let Some(turn) = take_turn(app, &item) else {
                continue;
            };
            let app = app.clone();
            std::thread::spawn(move || {
                let _turn = turn;
                let host = host_of(&target).unwrap_or_else(|| "an unknown site".to_owned());
                let name = name_from(&target).unwrap_or_default();
                match if confirmed(&app, &host, &name, false) {
                    download(&app, &target)
                } else {
                    Ok(None)
                } {
                    Ok(Some(path)) => announce(&app, vec![register(&app, path)]),
                    Ok(None) => {}
                    Err(e) => {
                        let _ = app.emit("sx-open-failed", e);
                    }
                }
            });
            continue;
        }
        let path = item
            .strip_prefix("file://")
            .map(|p| PathBuf::from(percent_decode(p).unwrap_or_else(|| p.to_owned())))
            .unwrap_or_else(|| PathBuf::from(&item));
        if path.is_file() && wanted(&path) {
            refs.push(register(app, path));
        }
    }
    announce(app, refs);
}

/// A web page's "open what I just downloaded" link (`<scheme>://open?download=<sha256>&name=<file>`): the file's
/// SHA-256 and its name. The page never names a path; the app looks for that content in the Downloads folder.
pub fn download_link(url: &str) -> Option<(String, String)> {
    download_link_for(&crate::brand::get().scheme, url)
}

fn download_link_for(scheme: &str, url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix(scheme)?.strip_prefix("://open")?;
    let rest = rest.strip_prefix("/?").or_else(|| rest.strip_prefix('?'))?;
    let mut sha = None;
    let mut name = None;
    for (k, v) in rest.split('&').filter_map(|kv| kv.split_once('=')) {
        match k {
            "download" => sha = Some(v.to_ascii_lowercase()),
            "name" => name = percent_decode(v),
            _ => {}
        }
    }
    let sha = sha.filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))?;
    let name = name.filter(|n| link_name(n) && !n.contains(['/', '\\']))?;
    Some((sha, name))
}

/// How recently a page's download must have landed for its link to open it.
const DOWNLOAD_WINDOW: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// The model file in `dir` changed in the last ten minutes, no bigger than a link may fetch, whose content hashes to
/// `sha`, with its bytes. A browser that renames a second copy ("name (1).sx3mf") is still found by its content.
fn find_download(dir: &Path, sha: &str, now: std::time::SystemTime) -> Option<(PathBuf, Vec<u8>)> {
    use sha2::{Digest, Sha256};
    let mut candidates: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let path = e.path();
            let meta = e.metadata().ok()?;
            let changed = meta.modified().ok()?;
            let fresh = now
                .duration_since(changed)
                .is_ok_and(|age| age <= DOWNLOAD_WINDOW);
            (meta.is_file() && meta.len() <= MAX_DOWNLOAD && fresh && link_name(&path.to_string_lossy()))
                .then_some((changed, path))
        })
        .collect();
    // newest first: the file the page just saved
    candidates.sort_by_key(|c| std::cmp::Reverse(c.0));
    candidates.into_iter().find_map(|(_, p)| {
        let bytes = std::fs::read(&p).ok()?;
        let digest = Sha256::digest(&bytes);
        (digest.iter().map(|b| format!("{b:02x}")).collect::<String>() == sha).then_some((p, bytes))
    })
}

fn not_in_downloads(name: &str) -> String {
    format!("{name} is not in your Downloads folder. Open it from where you saved it.")
}

/// The page's download, held to what a link's own download is held to: it must be the file the dialog named and
/// the model its name says (looks_like_mesh). A browser's numbered copy of the name counts as that name.
fn downloaded_model(
    dir: &Path,
    sha: &str,
    shown: &str,
    now: std::time::SystemTime,
) -> Result<PathBuf, String> {
    let product = &crate::brand::get().name;
    let (path, bytes) = find_download(dir, sha, now).ok_or_else(|| not_in_downloads(shown))?;
    let found = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !same_download_name(shown, found) {
        return Err(format!(
            "The file in your Downloads folder is not {shown}, so {product} did not open it."
        ));
    }
    if !looks_like_mesh(found, &bytes) {
        return Err(format!("{shown} is not a model {product} can read."));
    }
    Ok(path)
}

/// True when `found` is `shown`, or a copy a browser numbered because the name was taken: "clip (1).sx3mf"
/// (Chrome, Edge), "clip(1).sx3mf" (Firefox), "clip 2.sx3mf" or "clip-2.sx3mf". The type must be the same.
fn same_download_name(shown: &str, found: &str) -> bool {
    let split = |n: &str| -> Option<(String, String)> {
        let p = Path::new(n);
        let stem = p.file_stem()?.to_str()?.to_lowercase();
        let ext = p.extension()?.to_str()?.to_ascii_lowercase();
        Some((stem, ext))
    };
    let (Some((want, want_ext)), Some((got, got_ext))) = (split(shown), split(found)) else {
        return false;
    };
    if want_ext != got_ext {
        return false;
    }
    if got == want {
        return true;
    }
    let Some(rest) = got.strip_prefix(&want) else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let numbered = |s: &str| {
        s.strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .is_some_and(digits)
    };
    rest.strip_prefix(' ').is_some_and(|r| numbered(r) || digits(r))
        || numbered(rest)
        || rest.strip_prefix('-').is_some_and(digits)
}

/// A link may only fetch a model: STL, 3MF or SlicerX project.
const LINK_EXTENSIONS: [&str; 3] = ["stl", "3mf", "sx3mf"];

fn link_name(name: &str) -> bool {
    LINK_EXTENSIONS.contains(
        &Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
    )
}

/// The host of an https address, lower case, with no port, login or brackets. Only the default port is allowed.
fn host_of(target: &str) -> Option<String> {
    let rest = target.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') || authority.is_empty() {
        return None;
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        let (h, tail) = v6.split_once(']')?;
        if !(tail.is_empty() || tail == ":443") {
            return None;
        }
        h
    } else {
        match authority.split_once(':') {
            Some((h, "443")) => h,
            Some(_) => return None,
            None => authority,
        }
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Public internet addresses only: nothing loopback, private, link-local, shared (CGNAT), multicast or unspecified.
pub fn is_public(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || v.is_documentation()
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || o[0] == 0
                || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return is_public(IpAddr::V4(m));
            }
            let s = v.segments();
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80)
        }
    }
}

/// Resolves a link's host and refuses it unless every address is public. Returns the address to connect to, so a
/// second lookup (DNS rebinding) cannot change it.
pub fn vet(
    target: &str,
    resolve: &dyn Fn(&str) -> Vec<std::net::IpAddr>,
) -> Result<(String, std::net::IpAddr), String> {
    let host = host_of(target).ok_or("That link is not a plain https address.")?;
    let addrs = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => resolve(&host),
    };
    if addrs.is_empty() {
        return Err(format!("Could not find {host}."));
    }
    if addrs.iter().any(|a| !is_public(*a)) {
        return Err(format!(
            "{host} is not a public internet address, so {} will not fetch from it.",
            crate::brand::get().name
        ));
    }
    Ok((host, addrs[0]))
}

fn system_resolve(host: &str) -> Vec<std::net::IpAddr> {
    use std::net::ToSocketAddrs;
    (host, 443)
        .to_socket_addrs()
        .map(|it| it.map(|a| a.ip()).collect())
        .unwrap_or_default()
}

/// The Location of a redirect, resolved against the address it came from. Only absolute https and root relative paths.
pub fn redirect_target(from: &str, headers: &str) -> Option<String> {
    let line = headers
        .lines()
        .rev()
        .find_map(|l| {
            l.strip_prefix("location:")
                .or_else(|| l.strip_prefix("Location:"))
        })?
        .trim();
    if line.starts_with("https://") {
        Some(line.to_owned())
    } else if line.starts_with('/') && !line.starts_with("//") {
        let host_end = from
            .strip_prefix("https://")?
            .find(['/', '?', '#'])
            .map_or(from.len(), |i| i + 8);
        Some(format!("{}{line}", &from[..host_end]))
    } else {
        None
    }
}

/// Whether the bytes are the model they claim to be: binary or text STL, or a zip (3MF) holding a model part.
pub fn looks_like_mesh(name: &str, bytes: &[u8]) -> bool {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "stl" => {
            let binary = bytes.len() >= 84 && {
                let n = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
                n > 0 && bytes.len() == 84 + n * 50
            };
            binary
                || (bytes.starts_with(b"solid")
                    && bytes.windows(5).any(|w| w == b"facet")
                    && bytes.windows(6).any(|w| w == b"vertex"))
        }
        "3mf" | "sx3mf" => {
            bytes.starts_with(b"PK\x03\x04") && bytes.windows(16).any(|w| w == b"3D/3dmodel.model")
        }
        _ => false,
    }
}

/// A new folder only this user can enter, for curl's header file. `mkdir` fails on a name that
/// exists, so nothing another local user planted in the shared temp folder (a symlink to one of the
/// person's files, say) is ever written through.
fn private_dir() -> Result<std::path::PathBuf, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    for _ in 0..16 {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sx-open-{}-{nanos}-{n}", std::process::id()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        if b.create(&dir).is_ok() {
            return Ok(dir);
        }
    }
    Err("Could not download the file: no private temporary folder.".to_owned())
}

/// One request's answer: the status code, the body and the headers.
type Fetched = Result<(u16, Vec<u8>, String), String>;

/// One https GET to a vetted address, without following redirects, reading at most the cap plus one byte. Returns
/// the status class, the body and the headers. Uses the system's curl so the app carries no second TLS stack.
fn fetch_once(host: &str, ip: std::net::IpAddr, target: &str) -> Fetched {
    use std::io::Read;
    let dir = private_dir()?;
    let hdr = dir.join("headers");
    let mut curl = std::process::Command::new("curl");
    let mut child = crate::launch::no_window(&mut curl)
        .args([
            "--silent",
            "--show-error",
            "--globoff",
            "--proto",
            "=https",
            "--max-time",
            "120",
            "--write-out",
            "%{http_code}",
            "--resolve",
        ])
        .arg(format!("{host}:443:{ip}"))
        .arg("--dump-header")
        .arg(&hdr)
        .arg("--output")
        .arg("-")
        .arg(target)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| {
            let _ = std::fs::remove_dir_all(&dir);
            "Could not download the file: curl is not available.".to_owned()
        })?;
    let mut body = Vec::new();
    let mut out = child.stdout.take().ok_or("curl gave no output")?;
    // The status code follows the body (--write-out), so keep room for it.
    let read = (&mut out)
        .take(MAX_DOWNLOAD + 8)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string());
    if body.len() as u64 > MAX_DOWNLOAD + 3 {
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!(
            "That file is larger than {} will download from a link.",
            crate::brand::get().name
        ));
    }
    read?;
    let _ = child.wait();
    let headers = std::fs::read_to_string(&hdr).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    if body.len() < 3 {
        return Err("Could not download the file from that link.".to_owned());
    }
    let code: u16 = String::from_utf8_lossy(&body[body.len() - 3..])
        .parse()
        .unwrap_or(0);
    body.truncate(body.len() - 3);
    Ok((code, body, headers))
}

/// Follows a link to its file: at most four redirects, each to an https address. Every host the file is fetched
/// from has been named to the person first: the link's own host in the first dialog, and any other host a redirect
/// leads to in a dialog of its own (`ask`) before anything is fetched from it. Declining ends it with None.
fn fetch_model(
    target: &str,
    fetch: &mut dyn FnMut(&str) -> Fetched,
    ask: &mut dyn FnMut(&str) -> bool,
) -> Result<Option<Vec<u8>>, String> {
    let mut url = target.to_owned();
    let mut named: Vec<String> = host_of(target).into_iter().collect();
    for _ in 0..5 {
        let (code, body, headers) = fetch(&url)?;
        match code {
            200 => return Ok(Some(body)),
            301 | 302 | 303 | 307 | 308 => {
                url = redirect_target(&url, &headers).ok_or_else(|| {
                    format!(
                        "The link redirected somewhere {} will not follow.",
                        crate::brand::get().name
                    )
                })?;
                let host = host_of(&url).ok_or("That link is not a plain https address.")?;
                if !named.contains(&host) {
                    if !ask(&host) {
                        return Ok(None);
                    }
                    named.push(host);
                }
            }
            _ => return Err("Could not download the file from that link.".to_owned()),
        }
    }
    Err("The link redirected too many times.".to_owned())
}

/// Downloads a vetted model: every hop is https to a public address (resolved first and pinned), every host named to
/// the person before it is fetched from, a size cap, and the bytes must look like the model their name says. Nothing
/// is run or opened. None when the person declined a host a redirect led to.
fn download(app: &AppHandle, target: &str) -> Result<Option<PathBuf>, String> {
    let name = name_from(target)
        .filter(|n| link_name(n))
        .ok_or("That link does not point to an STL or 3MF file.")?;
    let fetched = fetch_model(
        target,
        &mut |url| {
            let (host, ip) = vet(url, &system_resolve)?;
            fetch_once(&host, ip, url)
        },
        &mut |host| confirmed(app, host, &name, true),
    )?;
    let Some(bytes) = fetched else {
        return Ok(None);
    };
    let product = &crate::brand::get().name;
    if bytes.len() as u64 > MAX_DOWNLOAD {
        return Err(format!(
            "That file is larger than {product} will download from a link."
        ));
    }
    if !looks_like_mesh(&name, &bytes) {
        return Err(format!("That file is not a model {product} can read."));
    }
    keep_download(&link_folder(app)?, &name, &bytes)
        .map(Some)
        .map_err(|e| e.to_string())
}

/// Where links download to, in the app's cache folder.
pub fn link_folder(app: &AppHandle) -> Result<PathBuf, String> {
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    Ok(cache.join("opened"))
}

/// Writes a link's file into `dir`. Another file that already has its name stays: this one then goes into a numbered
/// folder of its own. The same file downloaded again is used as it is.
fn keep_download(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let mut folder = dir.to_path_buf();
    let mut n = 1;
    while folder.join(name).exists() {
        if std::fs::read(folder.join(name)).is_ok_and(|there| there == bytes) {
            return Ok(folder.join(name));
        }
        n += 1;
        folder = dir.join(n.to_string());
    }
    std::fs::create_dir_all(&folder)?;
    let out = folder.join(name);
    std::fs::write(&out, bytes)?;
    Ok(out)
}

/// Asks first, naming the whole host and the file. Nothing is fetched from a host unless the person says Open; a
/// redirect to another host (`moved`) asks again, naming that host.
fn confirmed(app: &AppHandle, host: &str, name: &str, moved: bool) -> bool {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    let product = &crate::brand::get().name;
    let message = if moved {
        format!(
            "The link to {name} moved to {host}. Open this model from {host}?

A web page asked {product} to download this file. It is checked and added to your plate; nothing is run."
        )
    } else {
        format!(
            "Open this model from {host}?

{name}

A web page asked {product} to download this file. It is checked and added to your plate; nothing is run."
        )
    };
    app.dialog()
        .message(message)
        .title("Open from a link")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Open".to_owned(),
            "Cancel".to_owned(),
        ))
        .blocking_show()
}

fn confirmed_download(app: &AppHandle, name: &str) -> bool {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    app.dialog()
        .message(format!(
            "Open {name} from your Downloads folder?\n\nA web page asked {} to open the design it just saved. It is checked and added to your plate; nothing is run.",
            crate::brand::get().name
        ))
        .title("Open a downloaded design")
        .buttons(MessageDialogButtons::OkCancelCustom("Open".to_owned(), "Cancel".to_owned()))
        .blocking_show()
}

/// Files that arrived since the last call, for the webview to open.
#[tauri::command]
pub fn opened_take(state: State<'_, Pending>) -> Vec<FileRef> {
    std::mem::take(&mut *state.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// Sign-in links that arrived since the page last asked, each handed over once.
#[tauri::command]
pub fn auth_callback_take(state: State<'_, PendingAuth>) -> Vec<String> {
    std::mem::take(&mut *state.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// Vault links that arrived since the page last asked, each handed over once.
#[tauri::command]
pub fn vault_link_take(state: State<'_, PendingVault>) -> Vec<String> {
    std::mem::take(&mut *state.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_links_leave_files_to_the_open_event() {
        let urls = [
            "file:///Users/me/SNES%20Deck%20Box.3mf",
            "FILE:///Users/me/a.stl",
            "slicerx://open?url=https://example.com/a.stl",
            "slicerx://vault/x-mark",
        ];
        assert_eq!(
            links_only(urls.iter().map(|u| (*u).to_owned())),
            vec![
                "slicerx://open?url=https://example.com/a.stl".to_owned(),
                "slicerx://vault/x-mark".to_owned()
            ]
        );
    }

    #[test]
    fn a_second_launch_names_files_from_its_own_folder() {
        let cwd = std::env::temp_dir().join("models");
        let full = |n: &str| cwd.join(n).to_string_lossy().into_owned();
        let absolute = std::env::temp_dir()
            .join("other.stl")
            .to_string_lossy()
            .into_owned();
        let argv = [
            "slicerx",
            "cube.stl",
            &absolute,
            "file:///home/maker/a%20b.stl",
            "slicerx://vault/x-mark",
        ];
        assert_eq!(
            launch_items(
                argv.iter().map(|a| (*a).to_owned()).collect(),
                &cwd.to_string_lossy()
            ),
            vec![
                full("cube.stl"),
                absolute.clone(),
                "file:///home/maker/a%20b.stl".to_owned()
            ]
        );
    }

    #[test]
    fn a_file_handed_over_twice_waits_once() {
        let files = OpenFiles::default();
        let a = files.add(PathBuf::from("/tmp/sx-test-none/SNES Deck Box.3mf"));
        let again = files.add(PathBuf::from("/tmp/sx-test-none/SNES Deck Box.3mf"));
        let b = files.add(PathBuf::from("/tmp/sx-test-none/other.3mf"));
        let mut pending = Vec::new();
        add_pending(&mut pending, vec![a]);
        add_pending(&mut pending, vec![again, b]);
        let paths: Vec<&str> = pending.iter().map(FileRef::path).collect();
        assert_eq!(
            paths,
            vec![
                "/tmp/sx-test-none/SNES Deck Box.3mf",
                "/tmp/sx-test-none/other.3mf"
            ]
        );
    }

    #[test]
    fn vault_links_name_a_design_by_slug() {
        assert_eq!(
            vault_link_slug_for("slicerx", "slicerx://vault/x-mark").as_deref(),
            Some("x-mark")
        );
        assert_eq!(
            vault_link_slug_for("slicerx", "slicerx://vault/temperature-tower/?from=site").as_deref(),
            Some("temperature-tower")
        );
        assert_eq!(
            vault_link_slug_for("acmeslicer", "acmeslicer://vault/cube-20").as_deref(),
            Some("cube-20")
        );
        assert_eq!(vault_link_slug_for("slicerx", "slicerx://vault/"), None);
        assert_eq!(vault_link_slug_for("slicerx", "slicerx://vault/X-Mark"), None);
        assert_eq!(vault_link_slug_for("slicerx", "slicerx://vault/../etc"), None);
        assert_eq!(vault_link_slug_for("slicerx", "slicerx://vault/a/b"), None);
        assert_eq!(vault_link_slug_for("slicerx", "slicerx://vault/-x"), None);
        assert_eq!(vault_link_slug_for("slicerx", "acmeslicer://vault/x-mark"), None);
        assert_eq!(
            vault_link_slug_for("slicerx", "slicerx://open?url=https://example.com/a.stl"),
            None
        );
    }

    #[test]
    fn download_links_carry_a_hash_and_a_model_name() {
        let sha = "ab".repeat(32);
        assert_eq!(
            download_link_for(
                "slicerx",
                &format!("slicerx://open?download={sha}&name=My%20clip.sx3mf")
            ),
            Some((sha.clone(), "My clip.sx3mf".to_owned()))
        );
        // a name that is a path, a file that is not a model, a short hash or another scheme is no link
        assert_eq!(
            download_link_for(
                "slicerx",
                &format!("slicerx://open?download={sha}&name=..%2Fx.sx3mf")
            ),
            None
        );
        assert_eq!(
            download_link_for("slicerx", &format!("slicerx://open?download={sha}&name=run.sh")),
            None
        );
        assert_eq!(
            download_link_for("slicerx", "slicerx://open?download=abc&name=a.3mf"),
            None
        );
        assert_eq!(
            download_link_for("acme", &format!("slicerx://open?download={sha}&name=a.3mf")),
            None
        );
    }

    #[test]
    fn a_download_is_found_by_its_content_while_it_is_fresh() {
        use sha2::{Digest, Sha256};
        let dir = std::env::temp_dir().join(format!("sx-download-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("clip (1).sx3mf"), b"design").unwrap();
        std::fs::write(dir.join("other.3mf"), b"something else").unwrap();
        std::fs::write(dir.join("notes.txt"), b"design").unwrap();
        let sha: String = Sha256::digest(b"design")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let now = std::time::SystemTime::now();
        assert_eq!(
            find_download(&dir, &sha, now),
            Some((dir.join("clip (1).sx3mf"), b"design".to_vec()))
        );
        // an hour later the same file is too old to be the page's
        assert_eq!(
            find_download(&dir, &sha, now + std::time::Duration::from_secs(3600)),
            None
        );
        assert_eq!(find_download(&dir, &"00".repeat(32), now), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn sha_of(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn downloads(tag: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sx-download-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        dir
    }

    const PROJECT: &[u8] = b"PK\x03\x04....3D/3dmodel.model....";

    #[test]
    fn a_download_must_be_the_model_its_name_says() {
        let not_a_mesh: &[u8] = b"these bytes are no model";
        let dir = downloads("content", &[("clip (1).sx3mf", PROJECT), ("box.stl", not_a_mesh)]);
        let now = std::time::SystemTime::now();
        assert_eq!(
            downloaded_model(&dir, &sha_of(PROJECT), "clip.sx3mf", now),
            Ok(dir.join("clip (1).sx3mf"))
        );
        // the hash matches and the name is the one asked about, but the content is not the type its name says
        let refused = downloaded_model(&dir, &sha_of(not_a_mesh), "box.stl", now).unwrap_err();
        assert!(refused.contains("box.stl is not a model"), "{refused}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_download_must_be_the_file_the_dialog_named() {
        let dir = downloads("name", &[("bracket.3mf", PROJECT)]);
        let now = std::time::SystemTime::now();
        let sha = sha_of(PROJECT);
        assert_eq!(
            downloaded_model(&dir, &sha, "bracket.3mf", now),
            Ok(dir.join("bracket.3mf"))
        );
        // the content the hash names sits under another name, or another type, than the dialog showed
        for shown in ["clip.3mf", "bracket.stl", "bracket.sx3mf"] {
            let refused = downloaded_model(&dir, &sha, shown, now).unwrap_err();
            assert!(refused.contains(&format!("is not {shown}")), "{refused}");
        }
        assert_eq!(
            downloaded_model(&dir, &"00".repeat(32), "bracket.3mf", now),
            Err(not_in_downloads("bracket.3mf"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn two_links_with_one_file_name_keep_a_file_each() {
        let dir = downloads("links", &[]).join("opened");
        let first = keep_download(&dir, "project.sx3mf", b"one").unwrap();
        let second = keep_download(&dir, "project.sx3mf", b"two").unwrap();
        let third = keep_download(&dir, "project.sx3mf", b"three").unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        assert_eq!(std::fs::read(&third).unwrap(), b"three");
        // the page shows the file's own name, not a number
        assert_eq!(third.file_name(), first.file_name());
        // the same link again finds the file it brought before
        assert_eq!(keep_download(&dir, "project.sx3mf", b"two").unwrap(), second);
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_browser_numbered_copy_keeps_its_name() {
        for found in [
            "clip.sx3mf",
            "Clip.SX3MF",
            "clip (1).sx3mf",
            "clip(2).sx3mf",
            "clip 2.sx3mf",
            "clip-12.sx3mf",
        ] {
            assert!(same_download_name("clip.sx3mf", found), "{found}");
        }
        for found in [
            "clip.3mf",
            "clipper.sx3mf",
            "clip (x).sx3mf",
            "clip ().sx3mf",
            "clip-.sx3mf",
            "my clip.sx3mf",
            "clip (1) (2).sx3mf",
        ] {
            assert!(!same_download_name("clip.sx3mf", found), "{found}");
        }
    }

    #[test]
    fn sign_in_links_with_the_edition_scheme_go_to_the_page() {
        assert!(is_auth_callback_for(
            "slicerx",
            "slicerx://auth/callback?code=abc"
        ));
        assert!(is_auth_callback_for(
            "slicerx",
            "slicerx://auth/callback/?code=abc"
        ));
        assert!(is_auth_callback_for(
            "slicerx",
            "slicerx://auth/callback?error=access_denied&error_description=expired"
        ));
        assert!(is_auth_callback_for(
            "acmeslicer",
            "acmeslicer://auth/callback?code=abc"
        ));
        // Another edition's scheme, an "Open in" link and look-alike paths are not sign-ins.
        assert!(!is_auth_callback_for(
            "slicerx",
            "acmeslicer://auth/callback?code=abc"
        ));
        assert!(!is_auth_callback_for(
            "slicerx",
            "slicerx://open?url=https://example.com/a.stl"
        ));
        assert!(!is_auth_callback_for(
            "slicerx",
            "slicerx://auth/callbackx?code=abc"
        ));
        assert!(!is_auth_callback_for(
            "slicerx",
            "https://slicerx.app/auth/callback?code=abc"
        ));
    }

    #[test]
    fn l8_the_header_file_lives_in_a_fresh_private_folder() {
        let a = private_dir().unwrap();
        let b = private_dir().unwrap();
        assert_ne!(a, b);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert!(std::fs::read_dir(&a).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn only_https_links_to_model_files_are_followed() {
        assert_eq!(
            link_target("slicerx://open?url=https%3A%2F%2Fexample.com%2Fa%2Fbox.3mf").as_deref(),
            Some("https://example.com/a/box.3mf")
        );
        assert_eq!(
            link_target("slicerx://open?name=x&url=https://example.com/b.stl").as_deref(),
            Some("https://example.com/b.stl")
        );
        assert_eq!(link_target("slicerx://open?url=http://example.com/b.stl"), None);
        assert_eq!(
            link_target("slicerx://open?url=https://user@example.com/b.stl"),
            None
        );
        assert_eq!(link_target("slicerx://open?url=file:///etc/passwd"), None);
        assert_eq!(link_target("slicerx://auth/callback?code=1"), None);
        assert_eq!(link_target("slicerxx://open?url=https://example.com/b.stl"), None);
    }

    #[test]
    fn a_white_label_build_opens_links_with_its_own_scheme() {
        let acme = crate::brand::tests::acme();
        assert_eq!(
            link_target_for(
                &acme.scheme,
                "acmeslicer://open?url=https%3A%2F%2Fexample.com%2Fa%2Fbox.3mf"
            )
            .as_deref(),
            Some("https://example.com/a/box.3mf")
        );
        assert_eq!(
            link_target_for(&acme.scheme, "acmeslicer://open/?url=https://example.com/b.stl").as_deref(),
            Some("https://example.com/b.stl")
        );
        // SlicerX's own links are not the fork's to open.
        assert_eq!(
            link_target_for(&acme.scheme, "slicerx://open?url=https://example.com/b.stl"),
            None
        );
        assert_eq!(
            link_target_for(&acme.scheme, "acmeslicer://open?url=http://example.com/b.stl"),
            None
        );
    }

    #[test]
    fn a_downloaded_name_is_plain_and_one_of_ours() {
        assert_eq!(
            name_from("https://example.com/m/box.STL?x=1").as_deref(),
            Some("box.STL")
        );
        assert_eq!(name_from("https://example.com/m/run.sh"), None);
        assert_eq!(name_from("https://example.com/m/.hidden.stl"), None);
        assert_eq!(name_from("https://example.com/"), None);
        assert!(wanted(Path::new("a.SX3MF")) && wanted(Path::new("b.sxlock")));
        assert!(wanted(Path::new("part.igs")) && wanted(Path::new("PART.IGES")));
    }

    use std::net::IpAddr;
    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }
    fn dns(map: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Vec<IpAddr> {
        move |h| map.iter().filter(|(n, _)| *n == h).map(|(_, a)| ip(a)).collect()
    }

    #[test]
    fn private_loopback_and_local_addresses_are_refused() {
        for a in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.0.1",
            "224.0.0.1",
        ] {
            assert!(!is_public(ip(a)), "{a}");
        }
        for a in ["93.184.216.34", "2606:4700::1111"] {
            assert!(is_public(ip(a)), "{a}");
        }
    }

    #[test]
    fn a_host_that_resolves_to_a_private_address_is_refused_before_any_request() {
        let public = dns(&[("models.example", "93.184.216.34")]);
        assert_eq!(
            vet("https://models.example/a.stl", &public).unwrap().0,
            "models.example"
        );
        let rebinding = dns(&[("evil.example", "192.168.0.10")]);
        assert!(vet("https://evil.example/a.stl", &rebinding).is_err());
        let mixed = |_: &str| vec![ip("93.184.216.34"), ip("127.0.0.1")];
        assert!(vet("https://mixed.example/a.stl", &mixed).is_err());
        assert!(vet("https://127.0.0.1/a.stl", &public).is_err());
        assert!(vet("https://[::1]/a.stl", &public).is_err());
        assert!(vet("https://nothere.example/a.stl", &public).is_err());
        assert!(vet("https://models.example:8443/a.stl", &public).is_err());
        assert!(vet("http://models.example/a.stl", &public).is_err());
    }

    #[test]
    fn redirects_must_stay_https_and_are_resolved_against_the_origin() {
        assert_eq!(
            redirect_target(
                "https://a.example/x/y.stl",
                "HTTP/2 302\r\nlocation: https://b.example/z.stl\r\n"
            )
            .as_deref(),
            Some("https://b.example/z.stl")
        );
        assert_eq!(
            redirect_target("https://a.example/x/y.stl", "HTTP/2 302\r\nLocation: /z.stl\r\n").as_deref(),
            Some("https://a.example/z.stl")
        );
        assert_eq!(
            redirect_target("https://a.example/x", "location: http://b.example/z.stl\r\n"),
            None
        );
        assert_eq!(
            redirect_target("https://a.example/x", "location: //b.example/z.stl\r\n"),
            None
        );
        assert_eq!(
            redirect_target("https://a.example/x", "location: file:///etc/passwd\r\n"),
            None
        );
        // A redirect to a private address is caught by vet on the next hop.
        let to_private = dns(&[("intranet.example", "10.0.0.5")]);
        assert!(
            vet(
                &redirect_target(
                    "https://a.example/x",
                    "location: https://intranet.example/m.stl\r\n"
                )
                .unwrap(),
                &to_private
            )
            .is_err()
        );
    }

    #[test]
    fn only_model_bytes_pass_and_only_model_names_are_fetched() {
        let mut stl = vec![0u8; 80];
        stl.extend_from_slice(&1u32.to_le_bytes());
        stl.extend_from_slice(&[0u8; 50]);
        assert!(looks_like_mesh("a.stl", &stl));
        assert!(!looks_like_mesh("a.stl", &stl[..100]));
        assert!(looks_like_mesh(
            "a.stl",
            b"solid x\nfacet normal 0 0 1\nvertex 0 0 0\nendsolid"
        ));
        assert!(!looks_like_mesh("a.stl", b"#!/bin/sh\nrm -rf /"));
        assert!(looks_like_mesh("a.3mf", b"PK\x03\x04....3D/3dmodel.model...."));
        assert!(!looks_like_mesh("a.3mf", b"PK\x03\x04 no model here"));
        assert!(!looks_like_mesh("a.gcode", b"G1 X1"));
        assert!(link_name("a.STL") && link_name("b.sx3mf") && !link_name("c.gcode") && !link_name("d.sh"));
    }

    #[test]
    fn the_host_shown_in_the_prompt_is_the_whole_host() {
        assert_eq!(
            host_of("https://Models.Example.com/a.stl").as_deref(),
            Some("models.example.com")
        );
        assert_eq!(host_of("https://user@evil.example/a.stl"), None);
        assert_eq!(
            host_of("https://good.example.evil.test/a.stl").as_deref(),
            Some("good.example.evil.test")
        );
    }

    fn slot() -> &'static Mutex<Option<String>> {
        Box::leak(Box::new(Mutex::new(None)))
    }

    #[test]
    fn one_link_is_in_hand_at_a_time() {
        let slot = slot();
        let a = "slicerx://open?url=https://a.example/x.stl";
        let b = format!("slicerx://open?download={}&name=clip.sx3mf", "ab".repeat(32));
        let (claim, turn) = claim_link(slot, a);
        assert_eq!(claim, Claim::Took);
        // the same link again while it is in hand is dropped, another one is refused
        assert!(matches!(claim_link(slot, a), (Claim::Same, None)));
        assert!(matches!(claim_link(slot, &b), (Claim::Busy, None)));
        drop(turn);
        // once the first is done, the next one gets its turn, and holds it in its own right
        let (claim, turn) = claim_link(slot, &b);
        assert_eq!(claim, Claim::Took);
        assert!(matches!(claim_link(slot, a), (Claim::Busy, None)));
        drop(turn);
        assert_eq!(claim_link(slot, a).0, Claim::Took);
    }

    /// A fake web: each address answers with a status and maybe a Location; records what was fetched.
    fn web<'a>(
        routes: &'static [(&'static str, u16, &'static str)],
        fetched: &'a std::cell::RefCell<Vec<String>>,
    ) -> impl FnMut(&str) -> Fetched + 'a {
        move |url| {
            fetched.borrow_mut().push(url.to_owned());
            let (_, code, to) = routes.iter().find(|(u, _, _)| *u == url).expect(url);
            Ok((
                *code,
                b"model".to_vec(),
                format!(
                    "location: {to}
"
                ),
            ))
        }
    }

    #[test]
    fn a_redirect_to_another_host_asks_again_before_anything_is_fetched_from_it() {
        static ROUTES: [(&str, u16, &str); 3] = [
            ("https://a.example/x.stl", 302, "https://b.example/y.stl"),
            ("https://b.example/y.stl", 302, "https://a.example/z.stl"),
            ("https://a.example/z.stl", 200, ""),
        ];
        // declined: b is never fetched from
        let fetched = std::cell::RefCell::new(Vec::new());
        let mut asked = Vec::new();
        let got = fetch_model("https://a.example/x.stl", &mut web(&ROUTES, &fetched), &mut |h| {
            asked.push(h.to_owned());
            false
        });
        assert_eq!(got, Ok(None));
        assert_eq!(asked, ["b.example"]);
        assert_eq!(*fetched.borrow(), ["https://a.example/x.stl"]);
        // accepted: b is asked about once, and the way back to a, already named, asks nothing
        let fetched = std::cell::RefCell::new(Vec::new());
        let mut asked = Vec::new();
        let got = fetch_model("https://a.example/x.stl", &mut web(&ROUTES, &fetched), &mut |h| {
            asked.push(h.to_owned());
            true
        });
        assert_eq!(got, Ok(Some(b"model".to_vec())));
        assert_eq!(asked, ["b.example"]);
        assert_eq!(fetched.borrow().len(), 3);
    }

    #[test]
    fn a_redirect_on_the_same_host_asks_nothing() {
        static ROUTES: [(&str, u16, &str); 2] = [
            ("https://a.example/x.stl", 301, "/files/x.stl"),
            ("https://a.example/files/x.stl", 200, ""),
        ];
        let fetched = std::cell::RefCell::new(Vec::new());
        let got = fetch_model("https://a.example/x.stl", &mut web(&ROUTES, &fetched), &mut |h| {
            panic!("asked about {h}")
        });
        assert_eq!(got, Ok(Some(b"model".to_vec())));
        // and a loop of redirects still ends
        static LOOP: [(&str, u16, &str); 1] = [("https://a.example/x.stl", 302, "https://a.example/x.stl")];
        let fetched = std::cell::RefCell::new(Vec::new());
        assert!(
            fetch_model("https://a.example/x.stl", &mut web(&LOOP, &fetched), &mut |_| {
                true
            })
            .is_err()
        );
        assert_eq!(fetched.borrow().len(), 5);
    }
}
