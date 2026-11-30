//! Local files for a workspace's browser: `http://files.localhost/<full path>`, answered
//! by the proxy itself (see [`super::ProxyHooks::file_roots`]).
//!
//! The browser is signed in as the user and agents drive it, so what it can read of the
//! computer is kept to the folders an agent of that workspace can read anyway:
//! - only files whose real place (links followed) is inside one of the roots, checked on
//!   the file once it is open, so nothing swapped in between gets through;
//! - only when the browser says the request is its own (`Sec-Fetch-Site: none`, an address
//!   opened directly) or comes from a page served here (`same-origin`): a site on the web
//!   can't pull a workspace's files into its own page;
//! - reading only.

use anyhow::Result;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

/// What a folder shows when asked for itself.
const INDEX: &str = "index.html";

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "txt" | "md" | "log" | "csv" => "text/plain; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "pdf" => "application/pdf",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// Where an open file really is, links followed.
fn real_path(f: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).ok()
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut buf = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: F_GETPATH writes at most PATH_MAX bytes, NUL-terminated, into the buffer.
        let ok = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } == 0;
        ok.then(|| {
            buf.truncate(buf.iter().position(|b| *b == 0).unwrap_or(0));
            PathBuf::from(std::ffi::OsString::from_vec(buf))
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = f;
        None
    }
}

/// Why a file isn't served, as an HTTP status and a sentence.
type Refusal = (&'static str, &'static str);
const NOT_FOUND: Refusal = ("404 Not Found", "there is no such file in this workspace's folders");

/// Open `path` (absolute; a folder means its index.html) if it really is a file inside
/// one of `roots`.
pub fn open_within(roots: &[PathBuf], path: &Path) -> Result<(std::fs::File, PathBuf, u64), Refusal> {
    if !path.is_absolute() {
        return Err(NOT_FOUND);
    }
    let roots: Vec<PathBuf> = roots.iter().filter_map(|r| std::fs::canonicalize(r).ok()).collect();
    let mut at = path.to_path_buf();
    for _ in 0..2 {
        // Outside every root and inside but missing are told apart by nothing: a page can't
        // use this to learn what exists elsewhere.
        let f = std::fs::File::open(&at).map_err(|_| NOT_FOUND)?;
        let real = real_path(&f).ok_or(NOT_FOUND)?;
        if !roots.iter().any(|r| real.starts_with(r)) {
            return Err(NOT_FOUND);
        }
        let meta = f.metadata().map_err(|_| NOT_FOUND)?;
        if meta.is_file() {
            return Ok((f, real, meta.len()));
        }
        if !meta.is_dir() {
            return Err(NOT_FOUND);
        }
        at = real.join(INDEX);
    }
    Err(NOT_FOUND)
}

/// Whether the browser says this request is its own or a served page's (see the module).
fn asked_from_here(head: &str) -> bool {
    head.split("\r\n")
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("sec-fetch-site"))
        .is_some_and(|(_, v)| matches!(v.trim().to_ascii_lowercase().as_str(), "none" | "same-origin"))
}

/// Answer one request for `target_path` (the address's path, still encoded).
pub async fn serve(stream: &mut TcpStream, method: &str, target_path: &str, head: &str, roots: &[PathBuf]) -> Result<()> {
    let head_only = method.eq_ignore_ascii_case("HEAD");
    if !head_only && !method.eq_ignore_ascii_case("GET") {
        super::respond(stream, "405 Method Not Allowed", "local files can only be read").await;
        return Ok(());
    }
    if !asked_from_here(head) {
        super::respond(stream, "403 Forbidden", "local files open only as a page of their own, not from another site").await;
        return Ok(());
    }
    let encoded = target_path.split(['?', '#']).next().unwrap_or("");
    let bytes = agenthost_proto::percent_decode(encoded);
    if bytes.contains(&0) {
        super::respond(stream, NOT_FOUND.0, NOT_FOUND.1).await;
        return Ok(());
    }
    let path = {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    };
    let roots = roots.to_vec();
    let opened = tokio::task::spawn_blocking(move || open_within(&roots, &path)).await?;
    let (file, real, len) = match opened {
        Ok(x) => x,
        Err((status, why)) => {
            super::respond(stream, status, why).await;
            return Ok(());
        }
    };
    // Never cached: a preview shows the file as it is now.
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {len}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        content_type(&real)
    );
    stream.write_all(headers.as_bytes()).await?;
    if !head_only {
        let mut f = tokio::fs::File::from_std(file);
        // No more than it said, should the file grow meanwhile.
        tokio::io::copy(&mut tokio::io::AsyncReadExt::take(&mut f, len), stream).await?;
    }
    stream.shutdown().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::{EgressProxy, ProxyHooks};
    use std::sync::Arc;
    use tokio::io::AsyncReadExt;

    struct Roots(Vec<PathBuf>);
    impl ProxyHooks for Roots {
        fn allowed_hosts(&self) -> Vec<String> {
            vec![]
        }
        fn on_denied(&self, _: &str, _: u16, _: &str) {}
        fn gateway_socket(&self) -> Option<PathBuf> {
            None
        }
        fn file_roots(&self) -> Vec<PathBuf> {
            self.0.clone()
        }
    }

    fn tempdir() -> tempfile::TempDir {
        let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
        tempfile::Builder::new().prefix("ahf").tempdir_in(root).unwrap()
    }

    /// One request through the proxy, as the browser makes it; the whole answer.
    async fn get(port: u16, line: &str, site: Option<&str>) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let site = site.map(|v| format!("Sec-Fetch-Site: {v}\r\n")).unwrap_or_default();
        s.write_all(format!("{line} HTTP/1.1\r\nHost: files.localhost\r\n{site}\r\n").as_bytes()).await.unwrap();
        let mut out = vec![];
        s.read_to_end(&mut out).await.unwrap();
        String::from_utf8_lossy(&out).to_string()
    }

    #[tokio::test]
    async fn a_workspaces_files_open_and_nothing_else_on_the_computer() {
        let dir = tempdir();
        let (ws, other) = (dir.path().join("work"), dir.path().join("other"));
        std::fs::create_dir_all(ws.join("site/my docs")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(ws.join("site/index.html"), "<h1>Hello</h1>").unwrap();
        std::fs::write(ws.join("site/my docs/a b.css"), "body{}").unwrap();
        std::fs::write(other.join("secret.txt"), "the key").unwrap();
        // What an agent could leave in its folder: links out of it.
        std::os::unix::fs::symlink(other.join("secret.txt"), ws.join("site/link.txt")).unwrap();
        std::os::unix::fs::symlink(&other, ws.join("site/out")).unwrap();
        std::os::unix::fs::symlink(ws.join("site/index.html"), ws.join("site/home.html")).unwrap();

        let proxy = EgressProxy::start(Arc::new(Roots(vec![ws.clone()]))).await.unwrap();
        let url = |p: &std::path::Path| agenthost_proto::browser_file_url(p.to_str().unwrap());

        let page = get(proxy.http_port, &format!("GET {}", url(&ws.join("site/index.html"))), Some("none")).await;
        assert!(page.starts_with("HTTP/1.1 200 OK") && page.contains("Content-Type: text/html") && page.contains("Cache-Control: no-store") && page.ends_with("<h1>Hello</h1>"), "{page}");
        // A page's own stylesheet, with spaces in its name and a query; a folder is its index.
        let css = get(proxy.http_port, &format!("GET {}?v=2", url(&ws.join("site/my docs/a b.css"))), Some("same-origin")).await;
        assert!(css.starts_with("HTTP/1.1 200 OK") && css.contains("text/css") && css.ends_with("body{}"), "{css}");
        let index = get(proxy.http_port, &format!("GET {}/", url(&ws.join("site"))), Some("none")).await;
        assert!(index.ends_with("<h1>Hello</h1>"), "{index}");
        let head = get(proxy.http_port, &format!("HEAD {}", url(&ws.join("site/index.html"))), Some("none")).await;
        assert!(head.contains("Content-Length: 14") && head.ends_with("\r\n\r\n"), "{head}");
        // A link that stays inside is fine.
        assert!(get(proxy.http_port, &format!("GET {}", url(&ws.join("site/home.html"))), Some("none")).await.ends_with("<h1>Hello</h1>"));

        // Outside the workspace: directly, by "..", through a link to a file or to a folder.
        for p in [other.join("secret.txt"), ws.join("site/../../other/secret.txt"), ws.join("site/link.txt"), ws.join("site/out/secret.txt"), PathBuf::from("/etc/hostname"), ws.join("site/missing.html")] {
            let r = get(proxy.http_port, &format!("GET {}", url(&p)), Some("none")).await;
            assert!(r.starts_with("HTTP/1.1 404") && !r.contains("the key"), "{}: {r}", p.display());
        }
        // A page on the web asking for a workspace's file, or a client that doesn't say: refused.
        for site in [Some("cross-site"), Some("same-site"), None] {
            let r = get(proxy.http_port, &format!("GET {}", url(&ws.join("site/index.html"))), site).await;
            assert!(r.starts_with("HTTP/1.1 403") && !r.contains("Hello"), "{site:?}: {r}");
        }
        // Reading only.
        assert!(get(proxy.http_port, &format!("POST {}", url(&ws.join("site/index.html"))), Some("none")).await.starts_with("HTTP/1.1 405"));

        // A proxy with no folders (an agent's own) serves none: the name is just refused.
        let bare = EgressProxy::start(Arc::new(Roots(vec![]))).await.unwrap();
        let r = get(bare.http_port, &format!("GET {}", url(&ws.join("site/index.html"))), Some("none")).await;
        assert!(r.starts_with("HTTP/1.1 403") && !r.contains("Hello"), "{r}");
    }
}
