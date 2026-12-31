//! End-to-end tests for `fetch_latest_release` and `download_verified_asset`
//! against a local mock HTTP release server.

use agenthost_updater::{
    build_http_client, download_verified_asset, fetch_latest_release, keygen, sign_sums,
    ReleaseSource,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn spawn_mock_release_server(
    latest_tag: &'static str,
    files: HashMap<String, Vec<u8>>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://127.0.0.1:{}", addr.port());
    let files = Arc::new(files);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let files = files.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let Ok(n) = sock.read(&mut buf).await else { return };
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");

                if path == "/releases/latest" {
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: /releases/tag/{latest_tag}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                } else if path == format!("/releases/tag/{latest_tag}") {
                    let body = b"ok";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.write_all(body).await;
                } else if let Some(body) = files.get(path) {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.write_all(body).await;
                } else {
                    let _ = sock
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            });
        }
    });
    base
}

#[tokio::test]
async fn verifies_signed_release_and_downloads_matching_asset() {
    let (sk, pk) = keygen();
    let payload = b"pretend-tar-gz-archive-payload-for-v0.2.0".to_vec();
    let digest = hex::encode(Sha256::digest(&payload));
    let asset = "agentos-host-v0.2.0-linux-x86_64.tar.gz";
    let sums = format!("{digest}  {asset}\n");
    let sig = sign_sums("v0.2.0", sums.as_bytes(), &sk).unwrap();

    let mut files = HashMap::new();
    files.insert("/releases/download/v0.2.0/SHA256SUMS.txt".into(), sums.into_bytes());
    files.insert("/releases/download/v0.2.0/SHA256SUMS.txt.sig".into(), sig.into_bytes());
    files.insert(format!("/releases/download/v0.2.0/{asset}"), payload.clone());

    let base = spawn_mock_release_server("v0.2.0", files).await;
    let source = ReleaseSource { base_url: base };
    let client = build_http_client("agenthost-test/0.1.0").unwrap();

    let rel = fetch_latest_release(&client, &source, &pk).await.unwrap();
    assert_eq!(rel.tag, "v0.2.0");
    assert_eq!(rel.version, "0.2.0");

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join(asset);
    let mut progress_calls = 0usize;
    download_verified_asset(&client, &source, &rel, asset, &out, |_done, _total| {
        progress_calls += 1;
    })
    .await
    .unwrap();
    assert!(progress_calls >= 1);
    assert_eq!(std::fs::read(&out).unwrap(), payload);

    // Wrong public key must fail verification.
    let (_, other_pk) = keygen();
    assert!(fetch_latest_release(&client, &source, &other_pk).await.is_err());
}

#[tokio::test]
async fn rejects_corrupted_asset_hash() {
    let (sk, pk) = keygen();
    let good = b"good-bytes";
    let bad = b"tampered-bytes".to_vec();
    let digest = hex::encode(Sha256::digest(good));
    let asset = "agentos-host-v0.2.0-linux-x86_64.tar.gz";
    let sums = format!("{digest}  {asset}\n");
    let sig = sign_sums("v0.2.0", sums.as_bytes(), &sk).unwrap();

    let mut files = HashMap::new();
    files.insert("/releases/download/v0.2.0/SHA256SUMS.txt".into(), sums.into_bytes());
    files.insert("/releases/download/v0.2.0/SHA256SUMS.txt.sig".into(), sig.into_bytes());
    files.insert(format!("/releases/download/v0.2.0/{asset}"), bad);

    let base = spawn_mock_release_server("v0.2.0", files).await;
    let source = ReleaseSource { base_url: base };
    let client = build_http_client("agenthost-test/0.1.0").unwrap();
    let rel = fetch_latest_release(&client, &source, &pk).await.unwrap();

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join(asset);
    let err = download_verified_asset(&client, &source, &rel, asset, &out, |_, _| {})
        .await
        .unwrap_err();
    assert!(err.to_string().contains("SHA-256 mismatch"), "{err:#}");
    assert!(!out.exists());
}
