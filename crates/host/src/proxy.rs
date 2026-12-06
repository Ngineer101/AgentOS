//! Egress proxy: the only network route out of a sandbox.
//!
//! One proxy per session, with an HTTP listener (CONNECT and absolute-form
//! requests) and a SOCKS5 listener, both on 127.0.0.1 ephemeral ports that
//! the sandbox runtime bridges into the sandbox. The proxy:
//!
//! - allows only the session's hosts, re-read on every connection so a
//!   profile change applies without restarting anything;
//! - refuses IP literals and resolves names itself, dropping loopback,
//!   private, link-local and other non-public addresses;
//! - routes the reserved internal name of the MCP gateway to the gateway's
//!   Unix socket, which nothing else can reach;
//! - on Linux, refuses connections from sockets owned by another user;
//! - asks, when its hooks can, before reaching a host that is not allowed,
//!   holding the connection until you answer or the client gives up;
//! - reports every refusal so it becomes a `net.denied` event.

use anyhow::{anyhow, Result};
use futures::future::BoxFuture;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// The reserved name agents use to reach the MCP gateway.
pub const GATEWAY_HOST: &str = "mcp.agenthost.internal";

mod files;

/// How a question about a host ended ([`ProxyHooks::ask`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Allowed,
    Denied,
    /// Nobody answered in time.
    Unanswered,
}

pub trait ProxyHooks: Send + Sync + 'static {
    /// The hosts allowed right now.
    fn allowed_hosts(&self) -> Vec<String>;
    /// A connection was refused.
    fn on_denied(&self, host: &str, port: u16, reason: &str);
    /// Unix socket of the MCP gateway, if one serves this session.
    fn gateway_socket(&self) -> Option<PathBuf>;
    /// Folders whose files this proxy serves itself, at
    /// `http://files.localhost/<full path>` ([`agenthost_proto::BROWSER_FILES_HOST`]): a
    /// workspace's browser previews local pages this way. None by default: an agent's
    /// own proxy serves no files.
    fn file_roots(&self) -> Vec<PathBuf> {
        vec![]
    }
    /// Ask you whether the sandbox may reach a host that is not allowed;
    /// `None` refuses it at once, without asking (the default). An answer
    /// of yes must also allow the host from then on ([`Self::allowed_hosts`]).
    fn ask(&self, _host: &str, _port: u16) -> Option<BoxFuture<'static, Asked>> {
        None
    }
}

/// Where the proxy is inside the sandbox, as a base URL for the gateway
/// (`{base}/s/<token>/mcp`). On Linux the sandbox runtime bridges it to a
/// fixed port; on macOS the sandbox shares the host's loopback.
pub fn direct_gateway_base(http_port: u16) -> String {
    if cfg!(target_os = "linux") {
        "http://127.0.0.1:3128".into()
    } else {
        format!("http://127.0.0.1:{http_port}")
    }
}

pub struct EgressProxy {
    pub http_port: u16,
    pub socks_port: u16,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for EgressProxy {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

type PendingAsks = HashMap<(String, u16), Arc<watch::Sender<Option<Asked>>>>;

struct Shared {
    hooks: Arc<dyn ProxyHooks>,
    recent: Mutex<HashMap<(String, u16), Instant>>,
    listen: [SocketAddr; 2],
    /// Questions waiting for an answer: every connection to the same host
    /// waits on the one question.
    asking: Mutex<PendingAsks>,
    /// Hosts you said no to: refused from then on without asking again.
    refused: Mutex<HashSet<(String, u16)>>,
}

impl Shared {
    fn deny(&self, host: &str, port: u16, reason: &str) {
        let key = (host.to_string(), port);
        {
            let mut r = self.recent.lock().unwrap();
            let now = Instant::now();
            if let Some(t) = r.get(&key) {
                if now.duration_since(*t) < Duration::from_secs(2) {
                    return;
                }
            }
            r.insert(key, now);
        }
        tracing::info!(host, port, reason, "egress denied");
        self.hooks.on_denied(host, port, reason);
    }
}

impl EgressProxy {
    pub async fn start(hooks: Arc<dyn ProxyHooks>) -> Result<EgressProxy> {
        let http = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let socks = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let shared = Arc::new(Shared {
            hooks,
            recent: Mutex::new(HashMap::new()),
            listen: [http.local_addr()?, socks.local_addr()?],
            asking: Mutex::new(HashMap::new()),
            refused: Mutex::new(HashSet::new()),
        });
        let http_port = shared.listen[0].port();
        let socks_port = shared.listen[1].port();
        let s1 = shared.clone();
        let t1 = tokio::spawn(async move {
            while let Ok((stream, peer)) = http.accept().await {
                let s = s1.clone();
                tokio::spawn(async move {
                    if !same_user(peer, s.listen[0]) {
                        tracing::warn!(%peer, "egress proxy: connection from another user refused");
                        return;
                    }
                    if let Err(e) = handle_http(stream, &s).await {
                        tracing::debug!("http proxy connection: {e}");
                    }
                });
            }
        });
        let s2 = shared.clone();
        let t2 = tokio::spawn(async move {
            while let Ok((stream, peer)) = socks.accept().await {
                let s = s2.clone();
                tokio::spawn(async move {
                    if !same_user(peer, s.listen[1]) {
                        tracing::warn!(%peer, "egress proxy: connection from another user refused");
                        return;
                    }
                    if let Err(e) = handle_socks(stream, &s).await {
                        tracing::debug!("socks proxy connection: {e}");
                    }
                });
            }
        });
        Ok(EgressProxy {
            http_port,
            socks_port,
            tasks: vec![t1, t2],
        })
    }
}

// ---------------------------------------------------------------------------
// Policy
// ---------------------------------------------------------------------------

/// The allowlist entry for "any public host" (the `web` preset). Users can't
/// type it as a custom host; addresses are still checked by [`ip_is_denied`].
pub const ANY_PUBLIC_HOST: &str = "*";

/// Whether `host:port` matches an allowlist entry (`name`, `*.suffix`, optional
/// `:port`, or [`ANY_PUBLIC_HOST`]). The rule for one entry is the protocol's
/// [`agenthost_proto::host_entry_matches`], so apps read a list as the proxy does.
pub fn host_allowed(allowed: &[String], host: &str, port: u16) -> bool {
    allowed
        .iter()
        .any(|entry| entry == ANY_PUBLIC_HOST || agenthost_proto::host_entry_matches(entry, host, port))
}

/// Addresses a sandbox must never reach, even through an allowed name.
pub fn ip_is_denied(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_denied(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return v4_denied(v4);
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // unique local
                || (seg[0] & 0xffc0) == 0xfe80 // link local
                || (seg[0] == 0x64 && seg[1] == 0xff9b) // NAT64 embeds v4
                || seg[0] == 0x2002 // 6to4 embeds v4
                || v6 == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)
        }
    }
}

fn v4_denied(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // CGNAT 100.64/10
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF protocol assignments
        || o[0] >= 240
        || ip == Ipv4Addr::new(100, 100, 100, 200)
        || ip == Ipv4Addr::new(168, 63, 129, 16)
}

enum Target {
    Remote(TcpStream),
    Gateway(UnixStream),
}

/// Ask whether the sandbox may reach `host:port`, sharing the question with
/// every other connection waiting for the same host. Whoever asked first
/// leaving does not end the question while others still wait for it.
async fn ask(shared: &Arc<Shared>, host: &str, port: u16, client: &TcpStream) -> Outcome {
    let key = (host.to_string(), port);
    let mut rx = {
        let mut asking = shared.asking.lock().unwrap();
        match asking.get(&key) {
            Some(tx) => tx.subscribe(),
            None => {
                let Some(question) = shared.hooks.ask(host, port) else { return Outcome::NoOneToAsk };
                let (tx, rx) = watch::channel(None);
                let tx = Arc::new(tx);
                asking.insert(key.clone(), tx.clone());
                let s = shared.clone();
                tokio::spawn(async move {
                    // Dropping the question withdraws it: nobody waits any more.
                    tokio::select! {
                        a = question => { let _ = tx.send(Some(a)); }
                        _ = tx.closed() => {}
                    }
                    s.asking.lock().unwrap().remove(&key);
                });
                rx
            }
        }
    };
    let answer = async move {
        match rx.wait_for(Option::is_some).await.ok().and_then(|a| *a) {
            Some(a) => Outcome::Answered(a),
            None => Outcome::Gone,
        }
    };
    tokio::select! {
        a = answer => a,
        _ = hung_up(client) => Outcome::Gone,
    }
}

enum Outcome {
    NoOneToAsk,
    Answered(Asked),
    /// The client gave up waiting.
    Gone,
}

/// Resolves when the client closes its side. A client waiting for a proxy's
/// reply sends nothing, so anything it does send only means it is still there.
async fn hung_up(c: &TcpStream) {
    let mut b = [0u8; 1];
    match c.peek(&mut b).await {
        Ok(0) | Err(_) => {}
        Ok(_) => std::future::pending::<()>().await,
    }
}

/// Decide and connect, reporting denials. `client` is watched while you are
/// asked, so a client that gives up withdraws the question.
async fn connect(shared: &Arc<Shared>, host: &str, port: u16, client: &TcpStream) -> Result<Target, String> {
    let host_l = host.trim_end_matches('.').to_ascii_lowercase();
    if host_l == GATEWAY_HOST {
        let Some(sock) = shared.hooks.gateway_socket() else {
            shared.deny(host, port, "no MCP gateway for this session");
            return Err("no gateway".into());
        };
        return UnixStream::connect(sock)
            .await
            .map(Target::Gateway)
            .map_err(|e| e.to_string());
    }
    let literal = host_l
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .ok();
    let allowed = shared.hooks.allowed_hosts();
    if !host_allowed(&allowed, &host_l, port) {
        // An address says nothing you could judge: never asked about.
        if literal.is_some() {
            let reason = "IP addresses are not on the allow list";
            shared.deny(host, port, reason);
            return Err(reason.into());
        }
        let key = (host_l.clone(), port);
        let reason = if shared.refused.lock().unwrap().contains(&key) {
            "you denied it earlier in this session"
        } else {
            match ask(shared, &host_l, port, client).await {
                Outcome::Answered(Asked::Allowed) => "",
                Outcome::Answered(Asked::Denied) => {
                    shared.refused.lock().unwrap().insert(key);
                    "you denied it"
                }
                Outcome::Answered(Asked::Unanswered) => "nobody answered in time",
                Outcome::Gone => "the agent stopped waiting for your answer",
                Outcome::NoOneToAsk => "host is not on the allow list",
            }
        };
        if !reason.is_empty() {
            shared.deny(host, port, reason);
            return Err(reason.into());
        }
    }
    let addrs: Vec<SocketAddr> = match literal {
        Some(ip) => vec![SocketAddr::new(ip, port)],
        None => match tokio::net::lookup_host((host_l.as_str(), port)).await {
            Ok(a) => a.collect(),
            Err(e) => {
                shared.deny(host, port, "name does not resolve");
                return Err(e.to_string());
            }
        },
    };
    let public: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|a| !ip_is_denied(a.ip()))
        .collect();
    if public.is_empty() {
        shared.deny(host, port, "resolves to a private or local address");
        return Err("private address".into());
    }
    let mut last = String::new();
    for a in public {
        match tokio::time::timeout(Duration::from_secs(15), TcpStream::connect(a)).await {
            Ok(Ok(s)) => return Ok(Target::Remote(s)),
            Ok(Err(e)) => last = e.to_string(),
            Err(_) => last = "connect timed out".into(),
        }
    }
    Err(last)
}

async fn splice<C: AsyncRead + AsyncWrite + Unpin>(
    mut client: C,
    target: Target,
    prefix: &[u8],
) -> Result<()> {
    match target {
        Target::Remote(mut s) => {
            s.write_all(prefix).await?;
            let _ = tokio::io::copy_bidirectional(&mut client, &mut s).await;
        }
        Target::Gateway(mut s) => {
            s.write_all(prefix).await?;
            let _ = tokio::io::copy_bidirectional(&mut client, &mut s).await;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

async fn read_head(stream: &mut TcpStream) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(30), stream.read(&mut tmp)).await??;
        if n == 0 {
            return Err(anyhow!("closed before request head"));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(pos + 4);
            return Ok((buf, rest));
        }
        if buf.len() > 64 * 1024 {
            return Err(anyhow!("request head too large"));
        }
    }
}

fn split_host_port(authority: &str, default_port: u16) -> (String, u16) {
    if let Some(rest) = authority.strip_prefix('[') {
        if let Some((h, p)) = rest.split_once(']') {
            let port = p
                .strip_prefix(':')
                .and_then(|p| p.parse().ok())
                .unwrap_or(default_port);
            return (h.to_string(), port);
        }
    }
    match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            (h.to_string(), p.parse().unwrap_or(default_port))
        }
        _ => (authority.to_string(), default_port),
    }
}

async fn respond(stream: &mut TcpStream, status: &str, reason: &str) {
    let body = format!("AgentOS egress proxy: {reason}\n");
    let msg = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nX-Proxy-Error: blocked-by-agenthost\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(msg.as_bytes()).await;
}

async fn handle_http(mut stream: TcpStream, shared: &Arc<Shared>) -> Result<()> {
    let (head, rest) = read_head(&mut stream).await?;
    let text = String::from_utf8_lossy(&head).to_string();
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();
    let version = parts.next().unwrap_or("HTTP/1.1").to_string();

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_host_port(&target, 443);
        match connect(shared, &host, port, &stream).await {
            Ok(t) => {
                stream
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await?;
                splice(stream, t, &rest).await?;
            }
            Err(reason) => respond(&mut stream, "403 Forbidden", &reason).await,
        }
        return Ok(());
    }

    // Origin-form request made to the proxy itself: the MCP gateway, for
    // agents whose MCP client ignores HTTP_PROXY (see `DIRECT_GATEWAY_URL`).
    let direct;
    let target = if target.starts_with("/s/") {
        direct = format!("http://{GATEWAY_HOST}{target}");
        direct.as_str()
    } else {
        target.as_str()
    };
    // Absolute-form request: http://host[:port]/path
    let Some(after) = target.strip_prefix("http://") else {
        respond(
            &mut stream,
            "400 Bad Request",
            "only absolute http:// URLs and CONNECT are supported",
        )
        .await;
        return Ok(());
    };
    let (authority, path) = match after.find('/') {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, "/"),
    };
    let (host, port) = split_host_port(authority, 80);
    if host.eq_ignore_ascii_case(agenthost_proto::BROWSER_FILES_HOST) {
        let roots = shared.hooks.file_roots();
        if !roots.is_empty() {
            return files::serve(&mut stream, &method, path, &text, &roots).await;
        }
    }
    let t = match connect(shared, &host, port, &stream).await {
        Ok(t) => t,
        Err(reason) => {
            respond(&mut stream, "403 Forbidden", &reason).await;
            return Ok(());
        }
    };
    // Rewrite to origin form, one request per connection: a later request on
    // the same client connection must not reach this origin unchecked.
    let mut out = format!("{method} {path} {version}\r\n");
    for l in lines {
        if l.is_empty() {
            continue;
        }
        let lower = l.to_ascii_lowercase();
        if lower.starts_with("proxy-")
            || lower.starts_with("connection:")
            || lower.starts_with("keep-alive:")
        {
            continue;
        }
        out.push_str(l);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    let mut prefix = out.into_bytes();
    prefix.extend_from_slice(&rest);
    splice(stream, t, &prefix).await
}

// ---------------------------------------------------------------------------
// SOCKS5 (no auth, CONNECT only)
// ---------------------------------------------------------------------------

async fn handle_socks(mut s: TcpStream, shared: &Arc<Shared>) -> Result<()> {
    let mut hdr = [0u8; 2];
    s.read_exact(&mut hdr).await?;
    if hdr[0] != 5 {
        return Err(anyhow!("not SOCKS5"));
    }
    let mut methods = vec![0u8; hdr[1] as usize];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xff]).await?;
        return Ok(());
    }
    s.write_all(&[5, 0]).await?;
    let mut req = [0u8; 4];
    s.read_exact(&mut req).await?;
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l).await?;
            let mut name = vec![0u8; l[0] as usize];
            s.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            Ipv6Addr::from(a).to_string()
        }
        _ => return Err(anyhow!("bad address type")),
    };
    let mut p = [0u8; 2];
    s.read_exact(&mut p).await?;
    let port = u16::from_be_bytes(p);
    if req[1] != 1 {
        // Only CONNECT; BIND and UDP ASSOCIATE are refused.
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Ok(());
    }
    match connect(shared, &host, port, &s).await {
        Ok(t) => {
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            splice(s, t, &[]).await
        }
        Err(_) => {
            s.write_all(&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Peer user check
// ---------------------------------------------------------------------------

/// On Linux, check that the connecting socket belongs to our own user by
/// finding it in /proc/net/tcp. Elsewhere, loopback-only binding is all we have.
fn same_user(peer: SocketAddr, listen: SocketAddr) -> bool {
    #[cfg(target_os = "linux")]
    {
        let uid = unsafe { libc::getuid() };
        match socket_owner(peer, listen) {
            Some(owner) => owner == uid,
            // Not found (raced with close): refuse.
            None => false,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (peer, listen);
        true
    }
}

#[cfg(target_os = "linux")]
fn socket_owner(peer: SocketAddr, listen: SocketAddr) -> Option<u32> {
    let (SocketAddr::V4(p), SocketAddr::V4(l)) = (peer, listen) else {
        return None;
    };
    let enc = |a: &std::net::SocketAddrV4| {
        format!(
            "{:08X}:{:04X}",
            u32::from_le_bytes(a.ip().octets()),
            a.port()
        )
    };
    let want_local = enc(&p);
    let want_remote = enc(&l);
    let table = std::fs::read_to_string("/proc/net/tcp").ok()?;
    for line in table.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() > 7 && cols[1] == want_local && cols[2] == want_remote {
            return cols[7].parse().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_matching() {
        let a = vec![
            "chatgpt.com".to_string(),
            "*.github.com".to_string(),
            "example.org:8443".to_string(),
        ];
        assert!(host_allowed(&a, "chatgpt.com", 443));
        assert!(host_allowed(&a, "ChatGPT.com.", 443));
        assert!(!host_allowed(&a, "ab.chatgpt.com", 443));
        assert!(host_allowed(&a, "api.github.com", 443));
        assert!(!host_allowed(&a, "github.com", 443));
        assert!(!host_allowed(&a, "evilgithub.com", 443));
        assert!(host_allowed(&a, "example.org", 8443));
        assert!(!host_allowed(&a, "example.org", 443));
    }

    #[test]
    fn open_web_allows_any_name_but_no_private_address() {
        let open = vec![ANY_PUBLIC_HOST.to_string()];
        assert!(host_allowed(&open, "example.org", 443));
        assert!(host_allowed(&open, "en.wikipedia.org", 80));
        // Names are allowed; where they resolve is checked separately.
        assert!(ip_is_denied("10.0.0.1".parse().unwrap()));
        assert!(ip_is_denied("127.0.0.1".parse().unwrap()));
        assert!(!host_allowed(&["example.org".to_string()], "other.org", 443));
    }

    #[test]
    fn private_addresses_denied() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.0.1",
            "224.0.0.1",
        ] {
            assert!(ip_is_denied(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "140.82.112.3", "2606:4700::1111"] {
            assert!(!ip_is_denied(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn host_port_split() {
        assert_eq!(split_host_port("a.com:8080", 80), ("a.com".into(), 8080));
        assert_eq!(split_host_port("a.com", 443), ("a.com".into(), 443));
        assert_eq!(split_host_port("[::1]:22", 443), ("::1".into(), 22));
    }

    /// Hooks that allow nothing and answer every question as told, after
    /// `release` is notified, counting the questions and the ones withdrawn.
    struct Asking {
        answer: Asked,
        release: Arc<tokio::sync::Notify>,
        asked: Arc<std::sync::atomic::AtomicUsize>,
        withdrawn: Arc<std::sync::atomic::AtomicUsize>,
        denied: Mutex<Vec<String>>,
    }

    struct Withdrawn(Arc<std::sync::atomic::AtomicUsize>, bool);
    impl Drop for Withdrawn {
        fn drop(&mut self) {
            if !self.1 {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    impl ProxyHooks for Asking {
        fn allowed_hosts(&self) -> Vec<String> {
            vec![]
        }
        fn on_denied(&self, _host: &str, _port: u16, reason: &str) {
            self.denied.lock().unwrap().push(reason.to_string());
        }
        fn gateway_socket(&self) -> Option<PathBuf> {
            None
        }
        fn ask(&self, _host: &str, _port: u16) -> Option<BoxFuture<'static, Asked>> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (answer, release) = (self.answer, self.release.clone());
            let guard = Withdrawn(self.withdrawn.clone(), false);
            Some(Box::pin(async move {
                let mut guard = guard;
                release.notified().await;
                guard.1 = true;
                answer
            }))
        }
    }

    fn asking(answer: Asked) -> Arc<Asking> {
        Arc::new(Asking {
            answer,
            release: Arc::new(tokio::sync::Notify::new()),
            asked: Default::default(),
            withdrawn: Default::default(),
            denied: Mutex::new(vec![]),
        })
    }

    async fn connect_through(port: u16, host: &str) -> TcpStream {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        c.write_all(format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n").as_bytes())
            .await
            .unwrap();
        c
    }

    async fn reply(mut c: TcpStream) -> String {
        let mut out = String::new();
        let _ = tokio::time::timeout(Duration::from_secs(10), c.read_to_string(&mut out)).await;
        out
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    #[tokio::test]
    async fn connections_to_one_host_share_one_question_and_go_on_when_allowed() {
        let h = asking(Asked::Allowed);
        let p = EgressProxy::start(h.clone()).await.unwrap();
        // localhost: allowed by you, then refused for where it resolves, which
        // shows the question was passed.
        let a = connect_through(p.http_port, "localhost").await;
        let b = connect_through(p.http_port, "localhost").await;
        settle().await;
        assert_eq!(h.asked.load(std::sync::atomic::Ordering::SeqCst), 1);
        h.release.notify_waiters();
        for c in [a, b] {
            let r = reply(c).await;
            assert!(r.contains("private address"), "{r}");
        }
    }

    #[tokio::test]
    async fn a_host_you_deny_is_not_asked_about_again() {
        let h = asking(Asked::Denied);
        let p = EgressProxy::start(h.clone()).await.unwrap();
        let a = connect_through(p.http_port, "example.invalid").await;
        settle().await;
        h.release.notify_waiters();
        assert!(reply(a).await.contains("you denied it"));
        let b = connect_through(p.http_port, "example.invalid").await;
        assert!(reply(b).await.contains("denied it earlier"));
        assert_eq!(h.asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_client_that_hangs_up_withdraws_the_question() {
        let h = asking(Asked::Allowed);
        let p = EgressProxy::start(h.clone()).await.unwrap();
        let a = connect_through(p.http_port, "example.invalid").await;
        settle().await;
        drop(a);
        settle().await;
        assert_eq!(h.withdrawn.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(h.denied.lock().unwrap().iter().any(|r| r.contains("stopped waiting")));
        // A later connection asks again.
        let _b = connect_through(p.http_port, "example.invalid").await;
        settle().await;
        assert_eq!(h.asked.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn addresses_are_refused_without_asking() {
        let h = asking(Asked::Allowed);
        let p = EgressProxy::start(h.clone()).await.unwrap();
        let a = connect_through(p.http_port, "93.184.215.14").await;
        assert!(reply(a).await.contains("IP addresses"));
        assert_eq!(h.asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}
