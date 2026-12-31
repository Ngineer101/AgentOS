//! Signed GitHub Release verification, verified downloads, and atomic
//! self-update for AgentOS (`agenthostd`, `agenthost`, and `agenthost-desktop`).
//!
//! Security model:
//! - Every release's `SHA256SUMS.txt` is signed offline with a dedicated
//!   Ed25519 release-signing key (`~/.config/agenthost/release-signing.key`),
//!   separate from the `tools.json` adapter-signing key.
//! - The signature covers a domain separator, the exact normalized release tag
//!   (e.g. `v0.2.0`), and the raw `SHA256SUMS.txt` bytes. Binding the tag
//!   prevents replaying an older signed `SHA256SUMS.txt` under a newer tag.
//! - Updaters enforce strict semver monotonicity (`candidate > current`) and
//!   never downgrade.
//! - Only builds stamped at compile time with `AGENTHOST_RELEASE_VERSION`
//!   enable self-update by default (development builds stay untouched unless
//!   `AGENTHOST_ALLOW_DEV_UPDATE=1` is explicitly set for testing).

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use tar::Archive;
use url::Url;

/// Default GitHub repository hosting releases.
pub const DEFAULT_REPO: &str = "Ngineer101/AgentOS";

/// Compiled-in Ed25519 public key (32 bytes, standard base64) that verifies
/// `SHA256SUMS.txt.sig` for AgentOS binary releases.
///
/// Separate from `tools.json`'s `TOOLS_MANIFEST_PUBLIC_KEY`. Bootstrap with
/// `agenthostd release-keygen` (or `scripts/release.sh --publish`) and commit
/// the public key here once.
pub const RELEASE_SIGNING_PUBLIC_KEY: Option<&str> = Some("ekvQuZf7hijHvVx+GnjuiY8+8ZyMSE/e3bFG8XRttWM=");

/// Domain-separation prefix signed before `<tag>\n<raw SHA256SUMS.txt>`.
pub const RELEASE_SIGNING_DOMAIN: &[u8] = b"agenthost-release-sums-v1\n";

/// Dedicated non-zero exit code used by `agenthostd` after replacing its own
/// binary so `systemd --user` (`Restart=on-failure`) and `launchd`
/// (`KeepAlive: SuccessfulExit=false`) immediately start the new binary.
pub const RESTART_EXIT_CODE: i32 = 75;

const MAX_SUMS_BYTES: usize = 256 * 1024;
const MAX_SIG_BYTES: usize = 1024;
const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;

/// A cryptographically verified GitHub release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedRelease {
    /// Release tag with leading `v` (e.g. `v0.2.0`).
    pub tag: String,
    /// Release version without leading `v` (e.g. `0.2.0`).
    pub version: String,
    /// Verified filename -> lowercase hex SHA-256 map from `SHA256SUMS.txt`.
    pub assets: HashMap<String, String>,
    /// Human-facing URL for the release page.
    pub release_url: String,
}

/// Where release metadata and archives are fetched from.
#[derive(Debug, Clone)]
pub struct ReleaseSource {
    /// Base URL, e.g. `https://github.com/Ngineer101/AgentOS`.
    pub base_url: String,
}

impl ReleaseSource {
    pub fn github(repo: &str) -> Self {
        Self {
            base_url: format!("https://github.com/{}", repo.trim_matches('/')),
        }
    }

    pub fn default_or_env() -> Self {
        if let Ok(base) = std::env::var("AGENTHOST_UPDATE_BASE_URL") {
            let trimmed = base.trim();
            if !trimmed.is_empty() {
                return Self {
                    base_url: trimmed.trim_end_matches('/').to_string(),
                };
            }
        }
        let repo = std::env::var("AGENTHOST_REPO")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_REPO.to_string());
        Self::github(&repo)
    }

    fn validated_base(&self) -> Result<String> {
        let trimmed = self.base_url.trim_end_matches('/');
        validate_remote_url(trimmed, "release source")?;
        Ok(trimmed.to_string())
    }

    pub fn latest_url(&self) -> Result<String> {
        Ok(format!("{}/releases/latest", self.validated_base()?))
    }

    pub fn release_page_url(&self, tag: &str) -> String {
        format!("{}/releases/tag/{tag}", self.base_url.trim_end_matches('/'))
    }

    pub fn asset_url(&self, tag: &str, filename: &str) -> Result<String> {
        validate_asset_filename(filename)?;
        Ok(format!(
            "{}/releases/download/{tag}/{filename}",
            self.validated_base()?
        ))
    }
}

/// Resolve the active release-signing public key (env override or compiled-in).
pub fn active_public_key() -> Option<String> {
    if let Ok(k) = std::env::var("AGENTHOST_RELEASE_PUBLIC_KEY") {
        let trimmed = k.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    RELEASE_SIGNING_PUBLIC_KEY.map(str::to_string)
}

/// Whether self-updates are permitted for this build (true for release builds,
/// or when `AGENTHOST_ALLOW_DEV_UPDATE=1` is set).
pub fn dev_updates_allowed() -> bool {
    matches!(
        std::env::var("AGENTHOST_ALLOW_DEV_UPDATE").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes")
    )
}

/// Target triple string used in release archive filenames.
pub fn current_target() -> Option<&'static str> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Some("linux-x86_64")
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        Some("linux-aarch64")
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some("darwin-arm64")
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
    )))]
    {
        None
    }
}

pub fn host_asset_name(tag: &str, target: &str) -> String {
    let tag = normalize_tag(tag);
    format!("agentos-host-{tag}-{target}.tar.gz")
}

pub fn desktop_asset_name(tag: &str, target: &str) -> String {
    let tag = normalize_tag(tag);
    if target.starts_with("darwin-") {
        format!("AgentOS-{tag}-{target}.tar.gz")
    } else {
        format!("agentos-desktop-{tag}-{target}.tar.gz")
    }
}

pub fn normalize_tag(tag: &str) -> String {
    let t = tag.trim();
    if t.starts_with('v') {
        t.to_string()
    } else {
        format!("v{t}")
    }
}

pub fn strip_v(version: &str) -> &str {
    version.trim().strip_prefix('v').unwrap_or(version.trim())
}

// ---------------------------------------------------------------------------
// Semver parsing & comparison
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let s = strip_v(raw);
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) => {
            if p.is_empty()
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            {
                return None;
            }
            (c, Some(p.to_string()))
        }
        None => (s, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => std::cmp::Ordering::Equal,
                (None, Some(_)) => std::cmp::Ordering::Greater, // stable > prerelease
                (Some(_), None) => std::cmp::Ordering::Less,
                (Some(a), Some(b)) => cmp_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn cmp_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(xn), Ok(yn)) => xn.cmp(&yn),
                    (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                    (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Returns `true` iff both strings are valid semver and `candidate > current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Ed25519 release signing & verification
// ---------------------------------------------------------------------------

/// Generate a new Ed25519 release-signing keypair: returns `(secret_b64, public_b64)`.
pub fn keygen() -> (String, String) {
    let signing = SigningKey::generate(&mut rand::rngs::OsRng);
    let verifying = signing.verifying_key();
    let b64 = base64::engine::general_purpose::STANDARD;
    (b64.encode(signing.to_bytes()), b64.encode(verifying.to_bytes()))
}

/// Derive the base64 Ed25519 public key from a base64 32-byte private key.
pub fn public_key_from_secret(secret_b64: &str) -> Result<String> {
    let secret = decode_exact_32(secret_b64.trim(), "release signing key")?;
    let signing = SigningKey::from_bytes(&secret);
    Ok(base64::engine::general_purpose::STANDARD.encode(signing.verifying_key().to_bytes()))
}

fn signing_payload(tag: &str, raw_sums: &[u8]) -> Result<Vec<u8>> {
    let norm = normalize_tag(tag);
    if parse_semver(&norm).is_none() {
        bail!("invalid release tag {tag:?}");
    }
    let mut out = Vec::with_capacity(RELEASE_SIGNING_DOMAIN.len() + norm.len() + 1 + raw_sums.len());
    out.extend_from_slice(RELEASE_SIGNING_DOMAIN);
    out.extend_from_slice(norm.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(raw_sums);
    Ok(out)
}

fn decode_exact_32(b64: &str, label: &str) -> Result<[u8; 32]> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .with_context(|| format!("decode {label} (base64)"))?;
    bytes
        .try_into()
        .map_err(|_| anyhow!("invalid {label} length (expected 32 bytes)"))
}

/// Sign `SHA256SUMS.txt` bytes bound to `tag` using a base64 Ed25519 private key.
pub fn sign_sums(tag: &str, raw_sums: &[u8], secret_b64: &str) -> Result<String> {
    // Validate sums format before signing so malformed files are caught at release time.
    let _ = parse_sha256sums(raw_sums)?;
    let secret = decode_exact_32(secret_b64.trim(), "release signing key")?;
    let signing = SigningKey::from_bytes(&secret);
    let msg = signing_payload(tag, raw_sums)?;
    let sig = signing.sign(&msg);
    Ok(base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()))
}

/// Verify an Ed25519 signature over `(tag, raw_sums)` and parse the checksums map.
pub fn verify_sums(
    tag: &str,
    raw_sums: &[u8],
    sig_b64: &str,
    pubkey_b64: &str,
) -> Result<HashMap<String, String>> {
    if raw_sums.len() > MAX_SUMS_BYTES {
        bail!("SHA256SUMS.txt exceeds {MAX_SUMS_BYTES} bytes");
    }
    let pk_bytes = decode_exact_32(pubkey_b64.trim(), "release public key")?;
    let verifying = VerifyingKey::from_bytes(&pk_bytes)
        .map_err(|e| anyhow!("invalid Ed25519 release public key: {e}"))?;
    let sig_raw = base64::engine::general_purpose::STANDARD
        .decode(sig_b64.trim())
        .context("decode release signature (base64)")?;
    let sig_arr: [u8; 64] = sig_raw
        .try_into()
        .map_err(|_| anyhow!("invalid Ed25519 signature length (expected 64 bytes)"))?;
    let sig = Signature::from_bytes(&sig_arr);
    let msg = signing_payload(tag, raw_sums)?;
    verifying
        .verify(&msg, &sig)
        .map_err(|_| anyhow!("release signature verification failed"))?;
    parse_sha256sums(raw_sums)
}

pub fn parse_sha256sums(raw: &[u8]) -> Result<HashMap<String, String>> {
    let text = std::str::from_utf8(raw).context("SHA256SUMS.txt is not valid UTF-8")?;
    let mut map = HashMap::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts
            .next()
            .ok_or_else(|| anyhow!("SHA256SUMS.txt line {} missing hash", idx + 1))?;
        let name = parts
            .next()
            .ok_or_else(|| anyhow!("SHA256SUMS.txt line {} missing filename", idx + 1))?;
        if parts.next().is_some() {
            bail!("SHA256SUMS.txt line {} has extra tokens", idx + 1);
        }
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("SHA256SUMS.txt line {} has invalid SHA-256 hex", idx + 1);
        }
        validate_asset_filename(name)?;
        if map.insert(name.to_string(), hash.to_ascii_lowercase()).is_some() {
            bail!("SHA256SUMS.txt has duplicate entry for {name}");
        }
    }
    if map.is_empty() {
        bail!("SHA256SUMS.txt is empty");
    }
    Ok(map)
}

fn validate_asset_filename(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 200
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        bail!("invalid release asset filename {name:?}");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Network fetch & verified download
// ---------------------------------------------------------------------------

pub fn validate_remote_url(raw: &str, label: &str) -> Result<Url> {
    let url = Url::parse(raw).with_context(|| format!("parse {label} URL {raw:?}"))?;
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_loopback_host(url.host_str()) => Ok(url),
        other => bail!("{label} URL must use https (got {other:?})"),
    }
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("127.0.0.1" | "localhost" | "[::1]" | "::1"))
}

pub fn build_http_client(user_agent: &str) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .connect_timeout(std::time::Duration::from_secs(20))
        .user_agent(user_agent)
        .build()
        .context("build HTTP client")
}

async fn fetch_bounded(client: &reqwest::Client, url: &str, max_bytes: usize) -> Result<Vec<u8>> {
    validate_remote_url(url, "download")?;
    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("fetch {url}"))?;
    let status = resp.status();
    if !status.is_success() {
        bail!("GET {url} returned HTTP {status}");
    }
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            bail!("{url} response too large ({len} bytes > {max_bytes})");
        }
    }
    let bytes = resp
        .bytes()
        .await
        .with_context(|| format!("read body from {url}"))?;
    if bytes.len() > max_bytes {
        bail!("{url} response too large ({} bytes > {max_bytes})", bytes.len());
    }
    Ok(bytes.to_vec())
}

/// Resolve the latest published GitHub release tag via `/releases/latest`
/// redirect, then fetch and Ed25519-verify `SHA256SUMS.txt` + `SHA256SUMS.txt.sig`.
pub async fn fetch_latest_release(
    client: &reqwest::Client,
    source: &ReleaseSource,
    pubkey_b64: &str,
) -> Result<VerifiedRelease> {
    let latest_url = source.latest_url()?;
    let resp = client
        .get(&latest_url)
        .send()
        .await
        .with_context(|| format!("check latest release at {latest_url}"))?;
    if !resp.status().is_success() {
        bail!("latest release check returned HTTP {}", resp.status());
    }
    let final_url = resp.url().clone();
    let tag_from_url = final_url
        .path_segments()
        .and_then(|mut segs| segs.next_back())
        .map(str::to_string)
        .filter(|s| !s.is_empty() && s != "latest" && s != "releases");

    let tag = match tag_from_url {
        Some(t) if parse_semver(&t).is_some() => normalize_tag(&t),
        _ => {
            bail!(
                "could not resolve a published release tag from {} (final URL: {})",
                latest_url,
                final_url
            );
        }
    };

    let sums_url = source.asset_url(&tag, "SHA256SUMS.txt")?;
    let sig_url = source.asset_url(&tag, "SHA256SUMS.txt.sig")?;
    let raw_sums = fetch_bounded(client, &sums_url, MAX_SUMS_BYTES)
        .await
        .with_context(|| format!("fetch SHA256SUMS.txt for {tag}"))?;
    let raw_sig = fetch_bounded(client, &sig_url, MAX_SIG_BYTES)
        .await
        .with_context(|| {
            format!("fetch SHA256SUMS.txt.sig for {tag} (release may not be signed)")
        })?;
    let sig_text = String::from_utf8(raw_sig).context("SHA256SUMS.txt.sig is not valid UTF-8")?;

    let assets = verify_sums(&tag, &raw_sums, &sig_text, pubkey_b64)?;
    Ok(VerifiedRelease {
        version: strip_v(&tag).to_string(),
        release_url: source.release_page_url(&tag),
        tag,
        assets,
    })
}

/// Download `asset_name` from `release` into `dest_path`, streaming progress
/// via `on_progress(downloaded, total)` and verifying its SHA-256 against the
/// signed `SHA256SUMS.txt` entry before returning.
pub async fn download_verified_asset<F>(
    client: &reqwest::Client,
    source: &ReleaseSource,
    release: &VerifiedRelease,
    asset_name: &str,
    dest_path: &Path,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(u64, Option<u64>),
{
    let expected_hex = release
        .assets
        .get(asset_name)
        .ok_or_else(|| anyhow!("asset {asset_name} not listed in signed SHA256SUMS.txt for {}", release.tag))?;
    let url = source.asset_url(&release.tag, asset_name)?;
    validate_remote_url(&url, "asset")?;

    let mut resp = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("download {url}"))?;
    if !resp.status().is_success() {
        bail!("GET {url} returned HTTP {}", resp.status());
    }
    let total = resp.content_length();
    if let Some(len) = total {
        if len > MAX_ARCHIVE_BYTES {
            bail!("{asset_name} exceeds maximum archive size ({len} bytes)");
        }
    }

    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp_path = dest_path.with_extension("part");
    let mut file = std::fs::File::create(&tmp_path)
        .with_context(|| format!("create {}", tmp_path.display()))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    on_progress(0, total);

    while let Some(chunk) = resp.chunk().await.context("read download chunk")? {
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > MAX_ARCHIVE_BYTES {
            let _ = std::fs::remove_file(&tmp_path);
            bail!("{asset_name} exceeds maximum archive size ({MAX_ARCHIVE_BYTES} bytes)");
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .with_context(|| format!("write {}", tmp_path.display()))?;
        on_progress(downloaded, total);
    }
    file.flush()?;
    drop(file);

    let actual_hex = hex::encode(hasher.finalize());
    if actual_hex != *expected_hex {
        let _ = std::fs::remove_file(&tmp_path);
        bail!(
            "SHA-256 mismatch for {asset_name}:\n  expected: {expected_hex}\n  actual:   {actual_hex}"
        );
    }
    std::fs::rename(&tmp_path, dest_path)
        .with_context(|| format!("move {} to {}", tmp_path.display(), dest_path.display()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Safe archive extraction & atomic binary/bundle replacement
// ---------------------------------------------------------------------------

/// Check whether `dir` is writable by the current user by creating and removing
/// a tiny probe file.
pub fn dir_is_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".agenthost-write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Evaluate whether this process can perform a self-update.
pub fn check_self_update_capability(
    is_release: bool,
    install_dir: &Path,
) -> std::result::Result<(), String> {
    if !is_release && !dev_updates_allowed() {
        return Err("Development build (not a published release)".into());
    }
    if active_public_key().is_none() {
        return Err("Release signing key is not configured in this build".into());
    }
    if current_target().is_none() {
        return Err("Prebuilt releases are not available for this OS/architecture".into());
    }
    if !dir_is_writable(install_dir) {
        return Err(format!(
            "Install folder {} is not writable by the current user",
            install_dir.display()
        ));
    }
    Ok(())
}

/// Extract a `.tar.gz` archive safely into `dest_dir`, refusing absolute paths,
/// parent directory traversal (`..`), and symlinks pointing outside `dest_dir`.
pub fn extract_tar_gz_safe(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let file = std::fs::File::open(archive_path)
        .with_context(|| format!("open {}", archive_path.display()))?;
    let gz = GzDecoder::new(file);
    let mut tar = Archive::new(gz);
    std::fs::create_dir_all(dest_dir)?;

    for entry in tar.entries().context("read tar entries")? {
        let mut entry = entry.context("read tar entry")?;
        let rel = entry.path().context("tar entry path")?.into_owned();
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            bail!("refusing unsafe tar entry path: {}", rel.display());
        }
        let kind = entry.header().entry_type();
        if kind.is_hard_link() || kind.is_block_special() || kind.is_character_special() || kind.is_fifo() {
            bail!("refusing unsupported tar entry type for {}", rel.display());
        }
        if kind.is_symlink() {
            if let Ok(Some(target)) = entry.link_name() {
                if target.is_absolute()
                    || target
                        .components()
                        .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
                {
                    bail!(
                        "refusing unsafe symlink in tar: {} -> {}",
                        rel.display(),
                        target.display()
                    );
                }
            }
        }
        entry
            .unpack_in(dest_dir)
            .with_context(|| format!("extract {}", rel.display()))?;
    }
    Ok(())
}

/// Atomically replace `dst` with `src` by copying into a same-directory temp
/// file, setting mode `0755`, and renaming into place. Never overwrites a
/// running executable in place.
pub fn atomic_install_binary(src: &Path, dst: &Path) -> Result<()> {
    let parent = dst
        .parent()
        .ok_or_else(|| anyhow!("invalid destination path {}", dst.display()))?;
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.new.{}",
        dst.file_name().and_then(|s| s.to_str()).unwrap_or("bin"),
        std::process::id()
    ));
    std::fs::copy(src, &tmp)
        .with_context(|| format!("copy {} -> {}", src.display(), tmp.display()))?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
        .with_context(|| format!("chmod {}", tmp.display()))?;
    std::fs::rename(&tmp, dst)
        .with_context(|| format!("rename {} -> {}", tmp.display(), dst.display()))?;
    Ok(())
}

/// Run `<binary> --version` and require exit status 0 as a sanity check before
/// swapping an extracted executable into place.
pub fn sanity_check_binary(bin: &Path) -> Result<String> {
    let out = std::process::Command::new(bin)
        .arg("--version")
        .output()
        .with_context(|| format!("run {} --version", bin.display()))?;
    if !out.status.success() {
        bail!(
            "{} --version failed (status: {})",
            bin.display(),
            out.status
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Extract a verified host tarball (`agentos-host-*.tar.gz`), sanity-check the
/// new `agenthostd`, back up the existing binary to `agenthostd.prev`, and
/// atomically install `agenthostd` and `agenthost` into `bin_dir`.
pub fn install_host_archive(archive_path: &Path, bin_dir: &Path) -> Result<()> {
    let tmp = tempfile::tempdir().context("create staging dir")?;
    extract_tar_gz_safe(archive_path, tmp.path())?;

    let new_daemon = tmp.path().join("agenthostd");
    let new_cli = tmp.path().join("agenthost");
    if !new_daemon.is_file() {
        bail!("host archive is missing agenthostd");
    }
    if !new_cli.is_file() {
        bail!("host archive is missing agenthost");
    }
    std::fs::set_permissions(&new_daemon, std::fs::Permissions::from_mode(0o755))?;
    std::fs::set_permissions(&new_cli, std::fs::Permissions::from_mode(0o755))?;

    sanity_check_binary(&new_daemon)?;
    sanity_check_binary(&new_cli)?;

    let dst_daemon = bin_dir.join("agenthostd");
    let dst_cli = bin_dir.join("agenthost");

    // Best-effort backup of previous daemon binary.
    if dst_daemon.is_file() {
        let _ = std::fs::copy(&dst_daemon, bin_dir.join("agenthostd.prev"));
    }

    atomic_install_binary(&new_daemon, &dst_daemon)?;
    atomic_install_binary(&new_cli, &dst_cli)?;
    Ok(())
}

/// Detect the macOS `.app` bundle directory containing `exe`, if running inside
/// a bundle (`.../AgentOS.app/Contents/MacOS/agenthost-desktop`).
pub fn macos_app_bundle_for_exe(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|s| s.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|s| s.to_str()) != Some("Contents") {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if app_dir.extension().and_then(|s| s.to_str()) == Some("app") {
        Some(app_dir.to_path_buf())
    } else {
        None
    }
}

/// Directory that must be writable to self-update the desktop app at `exe`.
pub fn desktop_install_dir(exe: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        if let Some(app) = macos_app_bundle_for_exe(exe) {
            return app.parent().map(Path::to_path_buf);
        }
    }
    exe.parent().map(Path::to_path_buf)
}

/// Outcome of staging/installing a desktop update, telling the caller how to
/// finish relaunching.
#[derive(Debug, Clone)]
pub enum DesktopInstallPlan {
    /// Linux (or standalone binary): binary is already atomically swapped at
    /// `exe_path`; caller should spawn `exe_path` detached and exit.
    RelaunchBinary(PathBuf),
    /// macOS `.app` bundle: new bundle is staged at `staged_app` next to
    /// `target_app`; caller should spawn the post-exit swap helper and exit.
    SwapMacosApp {
        target_app: PathBuf,
        staged_app: PathBuf,
    },
}

/// Extract, sanity-check, and install (or stage on macOS) a verified desktop
/// release archive for the executable currently running at `current_exe`.
pub fn install_desktop_archive(
    archive_path: &Path,
    current_exe: &Path,
) -> Result<DesktopInstallPlan> {
    let tmp = tempfile::tempdir().context("create desktop staging dir")?;
    extract_tar_gz_safe(archive_path, tmp.path())?;

    if cfg!(target_os = "macos") {
        if let Some(target_app) = macos_app_bundle_for_exe(current_exe) {
            let new_app = tmp.path().join("AgentOS.app");
            if !new_app.is_dir() {
                bail!("macOS desktop archive is missing AgentOS.app");
            }
            let new_bin = new_app.join("Contents/MacOS/agenthost-desktop");
            if !new_bin.is_file() {
                bail!("macOS AgentOS.app is missing Contents/MacOS/agenthost-desktop");
            }
            std::fs::set_permissions(&new_bin, std::fs::Permissions::from_mode(0o755))?;
            sanity_check_binary(&new_bin)?;

            // Preserve the symlink to ~/.local/bin/agenthostd if the current bundle had one.
            let old_daemon_link = target_app.join("Contents/MacOS/agenthostd");
            if let Ok(target) = std::fs::read_link(&old_daemon_link) {
                let new_daemon_link = new_app.join("Contents/MacOS/agenthostd");
                let _ = std::fs::remove_file(&new_daemon_link);
                let _ = std::os::unix::fs::symlink(target, new_daemon_link);
            }

            let parent = target_app
                .parent()
                .ok_or_else(|| anyhow!("invalid app bundle path"))?;
            let staged = parent.join(format!("AgentOS.app.new.{}", std::process::id()));
            if staged.exists() {
                let _ = std::fs::remove_dir_all(&staged);
            }
            copy_dir_recursive(&new_app, &staged)?;
            return Ok(DesktopInstallPlan::SwapMacosApp {
                target_app,
                staged_app: staged,
            });
        }
    }

    // Linux (or standalone macOS binary outside a .app bundle).
    let new_bin = tmp.path().join("agenthost-desktop");
    if !new_bin.is_file() {
        bail!("desktop archive is missing agenthost-desktop");
    }
    std::fs::set_permissions(&new_bin, std::fs::Permissions::from_mode(0o755))?;
    sanity_check_binary(&new_bin)?;
    atomic_install_binary(&new_bin, current_exe)?;

    // Update Linux app icon if bundled and user icon dir exists.
    let new_icon = tmp.path().join("app-icon.png");
    if new_icon.is_file() {
        if let Ok(home) = std::env::var("HOME") {
            let data = std::env::var("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from(home).join(".local/share"));
            let icon_dst = data.join("icons/hicolor/512x512/apps/agenthost.png");
            if let Some(parent) = icon_dst.parent() {
                let _ = std::fs::create_dir_all(parent);
                let _ = std::fs::copy(&new_icon, &icon_dst);
            }
        }
    }

    Ok(DesktopInstallPlan::RelaunchBinary(current_exe.to_path_buf()))
}

/// Spawn the relaunch (or macOS post-exit bundle swap) detached from the
/// current process. The caller should exit immediately after this returns `Ok`.
pub fn launch_desktop_relaunch(plan: &DesktopInstallPlan) -> Result<()> {
    match plan {
        DesktopInstallPlan::RelaunchBinary(exe) => {
            std::process::Command::new(exe)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .with_context(|| format!("relaunch {}", exe.display()))?;
            Ok(())
        }
        DesktopInstallPlan::SwapMacosApp {
            target_app,
            staged_app,
        } => {
            let pid = std::process::id();
            let backup = target_app.with_file_name(format!("AgentOS.app.old.{pid}"));
            let script = r#"
pid="$1"
target="$2"
staged="$3"
backup="$4"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 100 ]; do
  sleep 0.1
  i=$((i + 1))
done
rm -rf "$backup"
mv "$target" "$backup" || exit 1
if mv "$staged" "$target"; then
  rm -rf "$backup"
  touch "$target"
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$target" >/dev/null 2>&1 || true
  open -n "$target" >/dev/null 2>&1 || open "$target" >/dev/null 2>&1 || true
else
  mv "$backup" "$target" >/dev/null 2>&1 || true
  exit 1
fi
"#;
            std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(script)
                .arg("agentos-relaunch")
                .arg(pid.to_string())
                .arg(target_app)
                .arg(staged_app)
                .arg(&backup)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .context("spawn macOS app swap helper")?;
            Ok(())
        }
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let s = entry.path();
        let d = dst.join(entry.file_name());
        if ty.is_symlink() {
            let target = std::fs::read_link(&s)?;
            std::os::unix::fs::symlink(target, &d)?;
        } else if ty.is_dir() {
            copy_dir_recursive(&s, &d)?;
        } else {
            std::fs::copy(&s, &d)?;
            let meta = std::fs::metadata(&s)?;
            std::fs::set_permissions(&d, meta.permissions())?;
        }
    }
    Ok(())
}

/// Detect whether `agenthostd` is running under `systemd --user` or `launchd`.
pub fn managed_by_service_manager() -> bool {
    let systemd = std::env::var_os("INVOCATION_ID").is_some();
    #[cfg(target_os = "macos")]
    let launchd = std::env::var("XPC_SERVICE_NAME")
        .map(|s| !s.is_empty() && s != "0")
        .unwrap_or(false);
    #[cfg(not(target_os = "macos"))]
    let launchd = false;
    systemd || launchd
}

/// Read `<bin_dir>/agenthost --version` (best-effort) so host status can
/// report the installed CLI version alongside `agenthostd`.
pub fn probe_cli_version(daemon_exe: &Path) -> Option<String> {
    let cli = daemon_exe.parent()?.join("agenthost");
    if !cli.is_file() {
        return None;
    }
    let out = std::process::Command::new(cli)
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    // clap prints `agenthost 0.2.0`
    raw.split_whitespace().last().map(|s| strip_v(s).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_handles_v_prefix_and_prereleases() {
        assert!(is_newer("v0.2.0", "0.1.1"));
        assert!(is_newer("0.1.2", "0.1.1"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(is_newer("0.2.0", "0.2.0-rc.1"));
        assert!(is_newer("0.2.0-rc.2", "0.2.0-rc.1"));
        assert!(!is_newer("0.1.1", "0.1.1"));
        assert!(!is_newer("0.1.0", "0.1.1"));
        assert!(!is_newer("0.2.0-rc.1", "0.2.0"));
        assert!(!is_newer("not-a-version", "0.1.0"));
    }

    #[test]
    fn sign_and_verify_sums_is_bound_to_tag() {
        let (sk, pk) = keygen();
        let h1 = "a".repeat(64);
        let h2 = "b".repeat(64);
        let sums = format!(
            "{h1}  agentos-host-v0.2.0-linux-x86_64.tar.gz\n\
             {h2}  agentos-desktop-v0.2.0-linux-x86_64.tar.gz\n"
        );
        let sig = sign_sums("v0.2.0", sums.as_bytes(), &sk).unwrap();
        let parsed = verify_sums("v0.2.0", sums.as_bytes(), &sig, &pk).unwrap();
        assert_eq!(
            parsed.get("agentos-host-v0.2.0-linux-x86_64.tar.gz").map(String::as_str),
            Some(h1.as_str())
        );

        // Tag-swap replay attack must fail!
        assert!(verify_sums("v0.3.0", sums.as_bytes(), &sig, &pk).is_err());

        // Tampering or wrong key must fail!
        let mut tampered = sums.as_bytes().to_vec();
        tampered.push(b'\n');
        assert!(verify_sums("v0.2.0", &tampered, &sig, &pk).is_err());
        let (_, other_pk) = keygen();
        assert!(verify_sums("v0.2.0", sums.as_bytes(), &sig, &other_pk).is_err());
    }

    #[test]
    fn rejects_path_traversal_in_sha256sums() {
        let h = "0".repeat(64);
        assert!(parse_sha256sums(format!("{h}  ../evil.tar.gz\n").as_bytes()).is_err());
        assert!(parse_sha256sums(format!("{h}  a/b.tar.gz\n").as_bytes()).is_err());
        assert!(parse_sha256sums(b"nothex  foo.tar.gz\n").is_err());
        assert!(parse_sha256sums(b"").is_err());
    }

    #[test]
    fn detects_macos_app_bundle() {
        let exe = Path::new("/Users/me/Applications/AgentOS.app/Contents/MacOS/agenthost-desktop");
        assert_eq!(
            macos_app_bundle_for_exe(exe),
            Some(PathBuf::from("/Users/me/Applications/AgentOS.app"))
        );
        assert_eq!(
            macos_app_bundle_for_exe(Path::new("/home/me/.local/bin/agenthost-desktop")),
            None
        );
    }

    #[test]
    fn extract_tar_gz_safe_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("bad.tar.gz");
        {
            let f = std::fs::File::create(&archive_path).unwrap();
            let enc = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_size(4);
            header.set_mode(0o644);
            header.set_cksum();
            // Craft a tar entry with `..` in its raw path bytes.
            let mut raw = header.as_mut_bytes().to_vec();
            let name = b"../escape.txt";
            raw[..name.len()].copy_from_slice(name);
            let mut hdr = tar::Header::from_byte_slice(&raw).clone();
            hdr.set_cksum();
            builder.append(&hdr, &b"evil"[..]).unwrap();
            builder.finish().unwrap();
        }
        let out = dir.path().join("out");
        assert!(extract_tar_gz_safe(&archive_path, &out).is_err());
    }

    #[test]
    fn install_host_archive_swaps_binaries_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::write(bin_dir.join("agenthostd"), b"#!/bin/sh\necho 'agenthostd 0.1.0'\n").unwrap();
        std::fs::set_permissions(bin_dir.join("agenthostd"), std::fs::Permissions::from_mode(0o755)).unwrap();

        let archive_path = dir.path().join("host.tar.gz");
        {
            let f = std::fs::File::create(&archive_path).unwrap();
            let enc = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            for (name, body) in [
                ("agenthostd", "#!/bin/sh\necho 'agenthostd 0.2.0'\n"),
                ("agenthost", "#!/bin/sh\necho 'agenthost 0.2.0'\n"),
            ] {
                let mut hdr = tar::Header::new_gnu();
                hdr.set_size(body.len() as u64);
                hdr.set_mode(0o755);
                hdr.set_cksum();
                builder.append_data(&mut hdr, name, body.as_bytes()).unwrap();
            }
            builder.finish().unwrap();
        }

        install_host_archive(&archive_path, &bin_dir).unwrap();
        assert_eq!(sanity_check_binary(&bin_dir.join("agenthostd")).unwrap(), "agenthostd 0.2.0");
        assert_eq!(sanity_check_binary(&bin_dir.join("agenthost")).unwrap(), "agenthost 0.2.0");
        assert_eq!(probe_cli_version(&bin_dir.join("agenthostd")).as_deref(), Some("0.2.0"));
        assert!(bin_dir.join("agenthostd.prev").is_file());
    }
}
