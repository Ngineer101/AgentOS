//! Signed `tools.json` manifest verification, signing, and adapter updates.
//!
//! AgentHost pins its ACP agent adapters (`@agentclientprotocol/claude-agent-acp`
//! and `@agentclientprotocol/codex-acp`) inside `tools_dir` so sessions don't
//! depend on arbitrary globally installed packages. To deliver new models and
//! adapter fixes without shipping a new Rust binary every time, `agenthostd
//! update-tools` fetches a signed `tools.json` manifest (`tools.json` +
//! `tools.json.sig`), verifies its Ed25519 signature against the compiled-in
//! public key, checks rollback protection (`revision`), independently checks
//! each npm tarball's SHA-512 integrity hash, and installs only the allowlisted
//! adapters with `npm install --ignore-scripts --save-exact`.
//!
//! Security boundary:
//! - `@anthropic-ai/sandbox-runtime` is part of the sandbox TCB and is NEVER
//!   updated through `tools.json`; it stays pinned in `crates/host/src/agents.rs`.
//! - Only the two exact allowlisted adapter packages may appear in a manifest.
//! - Optional `codex.extra_overrides` may only disable Codex feature flags
//!   (`features.<ident>=false`) — never enable features or modify other settings.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::path::{Path, PathBuf};
use url::Url;

/// Default URL for the signed adapter manifest (`<url>.sig` holds the Ed25519 signature).
pub const DEFAULT_MANIFEST_URL: &str = "https://agentos.minimalizt.dev/tools.json";
/// Default npm registry used to verify tarball SHA-512 hashes before `npm install`.
pub const DEFAULT_NPM_REGISTRY: &str = "https://registry.npmjs.org";

/// Compiled-in Ed25519 public key (32 bytes, standard base64) that signs
/// `tools.json`. Set this after generating a release signing keypair with
/// `agenthostd tools-keygen`, or pass `--public-key` / `AGENTHOST_TOOLS_PUBLIC_KEY`.
pub const TOOLS_MANIFEST_PUBLIC_KEY: Option<&str> = Some("GfN/PTV9w0T5wzCZvpqEXFfs+k4mJF1lfSkzRgGHIso=");

/// Domain-separation prefix signed alongside the raw `tools.json` bytes.
pub const SIGNING_DOMAIN: &[u8] = b"agenthost-tools-manifest-v1\n";
pub const SCHEMA_VERSION: u32 = 1;

pub const CLAUDE_PACKAGE_NAME: &str = "@agentclientprotocol/claude-agent-acp";
pub const CODEX_PACKAGE_NAME: &str = "@agentclientprotocol/codex-acp";

/// Persisted state inside `tools_dir` tracking the last verified manifest revision
/// (for rollback protection) and any extra Codex feature disables it shipped.
const STATE_FILE: &str = ".tools-manifest.json";
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_SIG_BYTES: usize = 1024;
const MAX_TARBALL_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolsManifest {
    pub schema_version: u32,
    pub revision: u64,
    pub published_at: String,
    pub min_host_version: String,
    pub adapters: AdapterManifests,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdapterManifests {
    pub claude: AdapterPin,
    pub codex: CodexAdapterPin,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdapterPin {
    pub package: String,
    pub version: String,
    pub integrity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodexAdapterPin {
    pub package: String,
    pub version: String,
    pub integrity: String,
    #[serde(default)]
    pub extra_overrides: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ManifestState {
    pub revision: u64,
    pub published_at: String,
    #[serde(default)]
    pub codex_extra_overrides: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UpdateOptions {
    pub manifest_url: String,
    pub npm_registry: String,
    pub public_key_b64: String,
    pub host_version: String,
    pub check_only: bool,
    pub allow_downgrade: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterDiff {
    pub name: &'static str,
    pub package: String,
    pub installed: Option<String>,
    pub target: String,
}

impl AdapterDiff {
    pub fn changed(&self) -> bool {
        self.installed.as_deref() != Some(self.target.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct UpdateReport {
    pub manifest: ToolsManifest,
    pub previous_revision: Option<u64>,
    pub diffs: Vec<AdapterDiff>,
    pub overrides_changed: bool,
    pub applied: bool,
}

impl UpdateReport {
    pub fn any_change(&self) -> bool {
        self.diffs.iter().any(AdapterDiff::changed) || self.overrides_changed
    }
}

// ---------------------------------------------------------------------------
// Signing & key generation
// ---------------------------------------------------------------------------

/// Generate a new Ed25519 signing keypair: returns `(secret_b64, public_b64)`.
pub fn keygen() -> (String, String) {
    let signing = SigningKey::generate(&mut rand::rngs::OsRng);
    let verifying = signing.verifying_key();
    let b64 = base64::engine::general_purpose::STANDARD;
    (b64.encode(signing.to_bytes()), b64.encode(verifying.to_bytes()))
}

/// Derive the base64 Ed25519 public key from a base64 32-byte private key.
pub fn public_key_from_secret(secret_b64: &str) -> Result<String> {
    let secret = decode_exact_32(secret_b64.trim(), "signing key")?;
    let signing = SigningKey::from_bytes(&secret);
    Ok(base64::engine::general_purpose::STANDARD.encode(signing.verifying_key().to_bytes()))
}

/// Sign raw `tools.json` bytes with a base64-encoded 32-byte Ed25519 secret key.
/// Validates the manifest schema and allowlists before signing so malformed or
/// unsafe manifests are refused at sign time.
pub fn sign_manifest_bytes(raw_json: &[u8], secret_b64: &str) -> Result<String> {
    let _ = parse_and_validate_manifest(raw_json)?;
    let secret = decode_exact_32(secret_b64.trim(), "signing key")?;
    let signing = SigningKey::from_bytes(&secret);
    let msg = signing_payload(raw_json);
    let sig = signing.sign(&msg);
    Ok(base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()))
}

/// Verify an Ed25519 signature over `raw_json`, then parse and strictly validate
/// the manifest (schema, allowlisted packages, semver, SRI hashes, overrides,
/// and `min_host_version <= host_version`).
pub fn verify_and_parse(
    raw_json: &[u8],
    sig_b64: &str,
    pubkey_b64: &str,
    host_version: &str,
) -> Result<ToolsManifest> {
    if raw_json.len() > MAX_MANIFEST_BYTES {
        bail!("manifest exceeds {MAX_MANIFEST_BYTES} bytes");
    }
    let pk_bytes = decode_exact_32(pubkey_b64.trim(), "public key")?;
    let verifying = VerifyingKey::from_bytes(&pk_bytes)
        .map_err(|e| anyhow!("invalid Ed25519 public key: {e}"))?;
    let sig_raw = base64::engine::general_purpose::STANDARD
        .decode(sig_b64.trim())
        .context("decode manifest signature (base64)")?;
    let sig_arr: [u8; 64] = sig_raw
        .try_into()
        .map_err(|_| anyhow!("invalid Ed25519 signature length (expected 64 bytes)"))?;
    let sig = Signature::from_bytes(&sig_arr);
    let msg = signing_payload(raw_json);
    verifying
        .verify(&msg, &sig)
        .map_err(|_| anyhow!("manifest signature verification failed"))?;

    let manifest = parse_and_validate_manifest(raw_json)?;
    if !version_at_least(host_version, &manifest.min_host_version)? {
        bail!(
            "manifest revision {} requires agenthostd >= {} (this host is {}); upgrade AgentOS first",
            manifest.revision,
            manifest.min_host_version,
            host_version
        );
    }
    Ok(manifest)
}

fn signing_payload(raw_json: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SIGNING_DOMAIN.len() + raw_json.len());
    out.extend_from_slice(SIGNING_DOMAIN);
    out.extend_from_slice(raw_json);
    out
}

fn decode_exact_32(b64: &str, label: &str) -> Result<[u8; 32]> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .with_context(|| format!("decode {label} (base64)"))?;
    bytes
        .try_into()
        .map_err(|_| anyhow!("invalid {label} length (expected 32 bytes)"))
}

// ---------------------------------------------------------------------------
// Strict manifest validation
// ---------------------------------------------------------------------------

pub fn parse_and_validate_manifest(raw_json: &[u8]) -> Result<ToolsManifest> {
    let m: ToolsManifest = serde_json::from_slice(raw_json).context("parse tools.json")?;
    if m.schema_version != SCHEMA_VERSION {
        bail!(
            "unsupported tools.json schema_version {} (expected {SCHEMA_VERSION})",
            m.schema_version
        );
    }
    if m.revision == 0 {
        bail!("tools.json revision must be >= 1");
    }
    if m.published_at.trim().is_empty() || m.published_at.len() > 64 {
        bail!("tools.json published_at is invalid");
    }
    parse_semver_core(&m.min_host_version)
        .ok_or_else(|| anyhow!("invalid min_host_version: {:?}", m.min_host_version))?;

    if m.adapters.claude.package != CLAUDE_PACKAGE_NAME {
        bail!(
            "unexpected claude package {:?} (expected {CLAUDE_PACKAGE_NAME:?})",
            m.adapters.claude.package
        );
    }
    validate_version(&m.adapters.claude.version, "claude")?;
    validate_sha512_sri(&m.adapters.claude.integrity, "claude")?;

    if m.adapters.codex.package != CODEX_PACKAGE_NAME {
        bail!(
            "unexpected codex package {:?} (expected {CODEX_PACKAGE_NAME:?})",
            m.adapters.codex.package
        );
    }
    validate_version(&m.adapters.codex.version, "codex")?;
    validate_sha512_sri(&m.adapters.codex.integrity, "codex")?;

    for o in &m.adapters.codex.extra_overrides {
        if !is_valid_codex_extra_override(o) {
            bail!(
                "disallowed codex extra_override {o:?}: only `features.<ident>=false` is permitted"
            );
        }
    }
    Ok(m)
}

/// Only `features.<identifier>=false` is allowed in `codex.extra_overrides`.
/// A manifest can tighten Codex by turning off newly added features, never turn
/// features on or set arbitrary config keys.
pub fn is_valid_codex_extra_override(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("features.") else {
        return false;
    };
    let Some(ident) = rest.strip_suffix("=false") else {
        return false;
    };
    !ident.is_empty()
        && ident.len() <= 64
        && ident.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && ident
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn validate_version(v: &str, label: &str) -> Result<()> {
    if v.is_empty() || v.len() > 64 {
        bail!("invalid {label} version: {v:?}");
    }
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    if parse_semver_core(core).is_none() {
        bail!("invalid {label} semver: {v:?}");
    }
    if let Some(p) = pre {
        if p.is_empty()
            || !p
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            bail!("invalid {label} prerelease tag: {v:?}");
        }
    }
    Ok(())
}

fn parse_semver_core(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let core = s.split_once('-').map(|(c, _)| c).unwrap_or(s);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn version_at_least(current: &str, min_required: &str) -> Result<bool> {
    let cur = parse_semver_core(current)
        .ok_or_else(|| anyhow!("invalid host version: {current:?}"))?;
    let req = parse_semver_core(min_required)
        .ok_or_else(|| anyhow!("invalid min_host_version: {min_required:?}"))?;
    Ok(cur >= req)
}

pub fn validate_sha512_sri(sri: &str, label: &str) -> Result<()> {
    let Some(b64) = sri.strip_prefix("sha512-") else {
        bail!("invalid {label} integrity {sri:?}: must start with \"sha512-\"");
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .with_context(|| format!("invalid base64 in {label} integrity"))?;
    if bytes.len() != 64 {
        bail!(
            "invalid {label} integrity digest length {} (expected 64 bytes for SHA-512)",
            bytes.len()
        );
    }
    Ok(())
}

pub fn compute_sha512_sri(bytes: &[u8]) -> String {
    let digest = Sha512::digest(bytes);
    format!(
        "sha512-{}",
        base64::engine::general_purpose::STANDARD.encode(digest)
    )
}

pub fn verify_sha512_integrity(bytes: &[u8], expected_sri: &str, label: &str) -> Result<()> {
    validate_sha512_sri(expected_sri, label)?;
    let actual = compute_sha512_sri(bytes);
    if actual != expected_sri {
        bail!(
            "{label} tarball integrity mismatch:\n  expected: {expected_sri}\n  actual:   {actual}"
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Local tools_dir inspection & persisted state
// ---------------------------------------------------------------------------

/// Read the actually installed version of an npm package from
/// `<tools_dir>/node_modules/<pkg>/package.json`.
pub fn installed_npm_version(tools_dir: &Path, package: &str) -> Option<String> {
    let pkg_json = tools_dir
        .join("node_modules")
        .join(package)
        .join("package.json");
    let text = std::fs::read_to_string(pkg_json).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v["version"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn state_path(tools_dir: &Path) -> PathBuf {
    tools_dir.join(STATE_FILE)
}

pub fn load_state(tools_dir: &Path) -> Option<ManifestState> {
    let text = std::fs::read_to_string(state_path(tools_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn save_state(tools_dir: &Path, state: &ManifestState) -> Result<()> {
    std::fs::create_dir_all(tools_dir)?;
    let target = state_path(tools_dir);
    let tmp = tools_dir.join(format!("{STATE_FILE}.tmp"));
    let body = serde_json::to_vec_pretty(state)?;
    std::fs::write(&tmp, body).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, &target).with_context(|| format!("rename into {}", target.display()))?;
    Ok(())
}

/// Extra Codex `features.<ident>=false` overrides installed via a verified
/// `tools.json` manifest. Re-validated on read as defense in depth.
pub fn load_codex_extra_overrides(tools_dir: &Path) -> Vec<String> {
    load_state(tools_dir)
        .map(|s| {
            s.codex_extra_overrides
                .into_iter()
                .filter(|o| is_valid_codex_extra_override(o))
                .collect()
        })
        .unwrap_or_default()
}

/// Verify that `<tools_dir>/package-lock.json` recorded the exact expected
/// version and SHA-512 integrity hash for `package`.
pub fn verify_package_lock_integrity(
    tools_dir: &Path,
    package: &str,
    expected_version: &str,
    expected_sri: &str,
) -> Result<()> {
    let lock_path = tools_dir.join("package-lock.json");
    let text = std::fs::read_to_string(&lock_path)
        .with_context(|| format!("read {}", lock_path.display()))?;
    let lock: serde_json::Value = serde_json::from_str(&text)
        .with_context(|| format!("parse {}", lock_path.display()))?;
    let key = format!("node_modules/{package}");
    let entry = lock
        .get("packages")
        .and_then(|p| p.get(&key))
        .ok_or_else(|| anyhow!("{key} missing from {}", lock_path.display()))?;
    let got_ver = entry["version"].as_str().unwrap_or_default();
    if got_ver != expected_version {
        bail!(
            "package-lock.json version mismatch for {package}: expected {expected_version}, got {got_ver}"
        );
    }
    let got_sri = entry["integrity"].as_str().unwrap_or_default();
    if got_sri != expected_sri {
        bail!(
            "package-lock.json integrity mismatch for {package}:\n  expected: {expected_sri}\n  got:      {got_sri}"
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// URL helpers & remote fetch + apply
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

pub fn signature_url(manifest_url: &str) -> String {
    format!("{manifest_url}.sig")
}

pub fn npm_tarball_url(registry_base: &str, package: &str, version: &str) -> Result<String> {
    let base = registry_base.trim_end_matches('/');
    let _ = validate_remote_url(base, "npm registry")?;
    let unscoped = package
        .rsplit_once('/')
        .map(|(_, tail)| tail)
        .unwrap_or(package);
    Ok(format!("{base}/{package}/-/{unscoped}-{version}.tgz"))
}

async fn fetch_bounded(client: &reqwest::Client, url: &str, max_bytes: usize) -> Result<Vec<u8>> {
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

/// Fetch and verify the signed `tools.json` manifest, compare against
/// `tools_dir`, and (unless `opts.check_only`) independently verify tarball
/// SHA-512 hashes and install the updated adapters with `--ignore-scripts`.
pub async fn update_tools(tools_dir: &Path, opts: &UpdateOptions) -> Result<UpdateReport> {
    let manifest_url = validate_remote_url(&opts.manifest_url, "manifest")?;
    let sig_url = signature_url(manifest_url.as_str());
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .user_agent(format!("agenthostd/{}", opts.host_version))
        .build()
        .context("build HTTP client")?;

    let raw_manifest = fetch_bounded(&client, manifest_url.as_str(), MAX_MANIFEST_BYTES).await?;
    let raw_sig = fetch_bounded(&client, &sig_url, MAX_SIG_BYTES).await?;
    let sig_text = String::from_utf8(raw_sig).context("manifest signature is not valid UTF-8")?;

    let manifest = verify_and_parse(
        &raw_manifest,
        &sig_text,
        &opts.public_key_b64,
        &opts.host_version,
    )?;

    let prev_state = load_state(tools_dir);
    let previous_revision = prev_state.as_ref().map(|s| s.revision);
    if let Some(prev) = previous_revision {
        if manifest.revision < prev && !opts.allow_downgrade {
            bail!(
                "refusing rollback: manifest revision {} is older than installed revision {} (pass --allow-downgrade to override)",
                manifest.revision,
                prev
            );
        }
    }

    let diffs = vec![
        AdapterDiff {
            name: "claude",
            package: manifest.adapters.claude.package.clone(),
            installed: installed_npm_version(tools_dir, &manifest.adapters.claude.package),
            target: manifest.adapters.claude.version.clone(),
        },
        AdapterDiff {
            name: "codex",
            package: manifest.adapters.codex.package.clone(),
            installed: installed_npm_version(tools_dir, &manifest.adapters.codex.package),
            target: manifest.adapters.codex.version.clone(),
        },
    ];
    let prev_overrides = prev_state
        .as_ref()
        .map(|s| s.codex_extra_overrides.as_slice())
        .unwrap_or(&[]);
    let overrides_changed = prev_overrides != manifest.adapters.codex.extra_overrides.as_slice();

    let mut report = UpdateReport {
        manifest: manifest.clone(),
        previous_revision,
        diffs,
        overrides_changed,
        applied: false,
    };

    if opts.check_only || !report.any_change() {
        return Ok(report);
    }

    // Independently download & verify SHA-512 integrity of each adapter tarball
    // before touching tools_dir.
    for (label, pkg, ver, sri) in [
        (
            "claude",
            manifest.adapters.claude.package.as_str(),
            manifest.adapters.claude.version.as_str(),
            manifest.adapters.claude.integrity.as_str(),
        ),
        (
            "codex",
            manifest.adapters.codex.package.as_str(),
            manifest.adapters.codex.version.as_str(),
            manifest.adapters.codex.integrity.as_str(),
        ),
    ] {
        let turl = npm_tarball_url(&opts.npm_registry, pkg, ver)?;
        let tarball = fetch_bounded(&client, &turl, MAX_TARBALL_BYTES).await?;
        verify_sha512_integrity(&tarball, sri, label)?;
    }

    // Install only the two allowlisted adapters, never touching sandbox-runtime
    // or screen-relay, and never executing npm lifecycle scripts.
    std::fs::create_dir_all(tools_dir)?;
    let pkg_json = tools_dir.join("package.json");
    if !pkg_json.exists() {
        std::fs::write(&pkg_json, r#"{"name":"agenthost-tools","private":true}"#)?;
    }
    let specs = [
        format!(
            "{}@{}",
            manifest.adapters.claude.package, manifest.adapters.claude.version
        ),
        format!(
            "{}@{}",
            manifest.adapters.codex.package, manifest.adapters.codex.version
        ),
    ];
    let status = std::process::Command::new("npm")
        .arg("install")
        .arg("--ignore-scripts")
        .arg("--save-exact")
        .arg("--no-fund")
        .arg("--no-audit")
        .arg("--prefix")
        .arg(tools_dir)
        .args(&specs)
        .status()
        .context("run npm (is Node.js installed?)")?;
    if !status.success() {
        bail!("npm install failed");
    }

    // Confirm package-lock.json recorded the exact verified versions and hashes.
    verify_package_lock_integrity(
        tools_dir,
        &manifest.adapters.claude.package,
        &manifest.adapters.claude.version,
        &manifest.adapters.claude.integrity,
    )?;
    verify_package_lock_integrity(
        tools_dir,
        &manifest.adapters.codex.package,
        &manifest.adapters.codex.version,
        &manifest.adapters.codex.integrity,
    )?;

    save_state(
        tools_dir,
        &ManifestState {
            revision: manifest.revision,
            published_at: manifest.published_at.clone(),
            codex_extra_overrides: manifest.adapters.codex.extra_overrides.clone(),
        },
    )?;

    report.applied = true;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest_json(revision: u64, extra_overrides: &[&str]) -> Vec<u8> {
        let sri_a = compute_sha512_sri(b"claude-tarball");
        let sri_b = compute_sha512_sri(b"codex-tarball");
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1,
            "revision": revision,
            "published_at": "2026-12-30T12:00:00Z",
            "min_host_version": "0.1.0",
            "adapters": {
                "claude": {
                    "package": CLAUDE_PACKAGE_NAME,
                    "version": "0.120.1",
                    "integrity": sri_a,
                },
                "codex": {
                    "package": CODEX_PACKAGE_NAME,
                    "version": "2.18.0",
                    "integrity": sri_b,
                    "extra_overrides": extra_overrides,
                }
            }
        }))
        .unwrap()
    }

    #[test]
    fn sign_and_verify_roundtrip() {
        let (sk, pk) = keygen();
        let raw = sample_manifest_json(1, &["features.new_unsafe_thing=false"]);
        let sig = sign_manifest_bytes(&raw, &sk).unwrap();
        let m = verify_and_parse(&raw, &sig, &pk, "0.1.0").unwrap();
        assert_eq!(m.revision, 1);
        assert_eq!(m.adapters.claude.version, "0.120.1");
        assert_eq!(m.adapters.codex.version, "2.18.0");
        assert_eq!(
            m.adapters.codex.extra_overrides,
            vec!["features.new_unsafe_thing=false"]
        );
    }

    #[test]
    fn tampered_manifest_or_wrong_key_is_rejected() {
        let (sk, pk) = keygen();
        let (_, other_pk) = keygen();
        let raw = sample_manifest_json(1, &[]);
        let sig = sign_manifest_bytes(&raw, &sk).unwrap();

        let mut tampered = raw.clone();
        tampered.push(b' ');
        assert!(verify_and_parse(&tampered, &sig, &pk, "0.1.0").is_err());
        assert!(verify_and_parse(&raw, &sig, &other_pk, "0.1.0").is_err());
    }

    #[test]
    fn rejects_unallowlisted_packages_and_unsafe_overrides() {
        let (sk, pk) = keygen();
        let sri = compute_sha512_sri(b"x");

        // Package outside allowlist (e.g. attempting to hijack sandbox-runtime).
        let bad_pkg = serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "revision": 1,
            "published_at": "2026-12-30T12:00:00Z",
            "min_host_version": "0.1.0",
            "adapters": {
                "claude": { "package": "@anthropic-ai/sandbox-runtime", "version": "0.0.84", "integrity": sri },
                "codex": { "package": CODEX_PACKAGE_NAME, "version": "2.18.0", "integrity": sri }
            }
        }))
        .unwrap();
        assert!(parse_and_validate_manifest(&bad_pkg).is_err());
        assert!(sign_manifest_bytes(&bad_pkg, &sk).is_err());

        // Enabling a feature or setting a non-feature key is rejected.
        for bad in [
            "features.hooks=true",
            "notify=['sh']",
            "features.bad-name=false",
            "features.=false",
            "mcp_servers.evil.enabled=true",
        ] {
            assert!(!is_valid_codex_extra_override(bad), "should reject {bad}");
            let raw = sample_manifest_json(1, &[bad]);
            assert!(parse_and_validate_manifest(&raw).is_err());
        }

        // min_host_version newer than host is rejected even when validly signed.
        let newer = serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "revision": 1,
            "published_at": "2026-12-30T12:00:00Z",
            "min_host_version": "0.2.0",
            "adapters": {
                "claude": { "package": CLAUDE_PACKAGE_NAME, "version": "0.120.1", "integrity": sri },
                "codex": { "package": CODEX_PACKAGE_NAME, "version": "2.18.0", "integrity": sri }
            }
        }))
        .unwrap();
        let sig = sign_manifest_bytes(&newer, &sk).unwrap();
        assert!(verify_and_parse(&newer, &sig, &pk, "0.1.0").is_err());
        assert!(verify_and_parse(&newer, &sig, &pk, "0.2.0").is_ok());
    }

    #[test]
    fn integrity_and_lockfile_and_state_checks() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"fake-tarball-content";
        let sri = compute_sha512_sri(payload);
        verify_sha512_integrity(payload, &sri, "claude").unwrap();
        assert!(verify_sha512_integrity(b"tampered", &sri, "claude").is_err());

        // package-lock.json verification.
        std::fs::write(
            dir.path().join("package-lock.json"),
            serde_json::to_vec(&serde_json::json!({
                "packages": {
                    "node_modules/@agentclientprotocol/claude-agent-acp": {
                        "version": "0.120.1",
                        "integrity": sri
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        verify_package_lock_integrity(dir.path(), CLAUDE_PACKAGE_NAME, "0.120.1", &sri).unwrap();
        assert!(
            verify_package_lock_integrity(dir.path(), CLAUDE_PACKAGE_NAME, "0.120.2", &sri)
                .is_err()
        );
        assert!(verify_package_lock_integrity(
            dir.path(),
            CLAUDE_PACKAGE_NAME,
            "0.120.1",
            &compute_sha512_sri(b"other")
        )
        .is_err());

        // Installed version reader.
        let pkg_dir = dir.path().join("node_modules").join(CLAUDE_PACKAGE_NAME);
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(pkg_dir.join("package.json"), r#"{"version":"0.120.1"}"#).unwrap();
        assert_eq!(
            installed_npm_version(dir.path(), CLAUDE_PACKAGE_NAME).as_deref(),
            Some("0.120.1")
        );

        // Persisted state filters out any invalid override on read (defense in depth).
        save_state(
            dir.path(),
            &ManifestState {
                revision: 3,
                published_at: "2026-12-30T12:00:00Z".into(),
                codex_extra_overrides: vec![
                    "features.future_flag=false".into(),
                    "features.evil=true".into(),
                ],
            },
        )
        .unwrap();
        assert_eq!(
            load_codex_extra_overrides(dir.path()),
            vec!["features.future_flag=false"]
        );
    }

    #[test]
    fn remote_url_requires_https_except_loopback() {
        assert!(validate_remote_url("https://agentos.minimalizt.dev/tools.json", "m").is_ok());
        assert!(validate_remote_url("http://127.0.0.1:8080/tools.json", "m").is_ok());
        assert!(validate_remote_url("http://example.com/tools.json", "m").is_err());
        assert!(validate_remote_url("file:///etc/passwd", "m").is_err());
    }

    #[test]
    fn npm_tarball_url_formats_scoped_packages() {
        assert_eq!(
            npm_tarball_url(DEFAULT_NPM_REGISTRY, CLAUDE_PACKAGE_NAME, "0.120.1").unwrap(),
            "https://registry.npmjs.org/@agentclientprotocol/claude-agent-acp/-/claude-agent-acp-0.120.1.tgz"
        );
    }

    #[tokio::test]
    async fn end_to_end_check_and_rollback_protection() {
        use hyper::service::service_fn;
        use hyper::{Request, Response, StatusCode};
        use http_body_util::Full;
        use bytes::Bytes;

        let (sk, pk) = keygen();
        let raw_v2 = std::sync::Arc::new(sample_manifest_json(2, &[]));
        let sig_v2 = std::sync::Arc::new(sign_manifest_bytes(&raw_v2, &sk).unwrap());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (r2, s2) = (raw_v2.clone(), sig_v2.clone());
        let server = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { break };
                let (r2, s2) = (r2.clone(), s2.clone());
                tokio::spawn(async move {
                    let io = hyper_util::rt::TokioIo::new(stream);
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(
                            io,
                            service_fn(move |req: Request<hyper::body::Incoming>| {
                                let (r2, s2) = (r2.clone(), s2.clone());
                                async move {
                                    let resp = match req.uri().path() {
                                        "/tools.json" => Response::new(Full::new(Bytes::from((*r2).clone()))),
                                        "/tools.json.sig" => Response::new(Full::new(Bytes::from(s2.as_bytes().to_vec()))),
                                        _ => Response::builder()
                                            .status(StatusCode::NOT_FOUND)
                                            .body(Full::new(Bytes::new()))
                                            .unwrap(),
                                    };
                                    Ok::<_, std::convert::Infallible>(resp)
                                }
                            }),
                        )
                        .await;
                });
            }
        });

        let tools = tempfile::tempdir().unwrap();
        let opts = UpdateOptions {
            manifest_url: format!("http://{addr}/tools.json"),
            npm_registry: format!("http://{addr}"),
            public_key_b64: pk.clone(),
            host_version: "0.1.0".into(),
            check_only: true,
            allow_downgrade: false,
        };
        let report = update_tools(tools.path(), &opts).await.unwrap();
        assert!(report.any_change());
        assert!(!report.applied);
        assert_eq!(report.manifest.revision, 2);

        // Simulate a newer revision already installed -> rollback must be refused.
        save_state(
            tools.path(),
            &ManifestState {
                revision: 5,
                published_at: "2026-12-31T00:00:00Z".into(),
                codex_extra_overrides: vec![],
            },
        )
        .unwrap();
        assert!(update_tools(tools.path(), &opts).await.is_err());

        // With --allow-downgrade, check succeeds.
        let mut allow = opts.clone();
        allow.allow_downgrade = true;
        assert!(update_tools(tools.path(), &allow).await.is_ok());

        server.abort();
    }

    #[test]
    fn committed_website_tools_json_is_valid_and_matches_pins() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../website/public/tools.json");
        let raw = std::fs::read(&path).expect("read website/public/tools.json");
        let m = parse_and_validate_manifest(&raw).expect("website/public/tools.json must be valid");
        assert_eq!(
            format!("{}@{}", m.adapters.claude.package, m.adapters.claude.version),
            crate::agents::CLAUDE_ACP_PACKAGE
        );
        assert_eq!(
            format!("{}@{}", m.adapters.codex.package, m.adapters.codex.version),
            crate::agents::CODEX_ACP_PACKAGE
        );
    }

    #[test]
    fn codex_overrides_for_tools_merges_verified_extra_overrides() {
        let dir = tempfile::tempdir().unwrap();
        save_state(
            dir.path(),
            &ManifestState {
                revision: 2,
                published_at: "2026-12-30T12:00:00Z".into(),
                codex_extra_overrides: vec!["features.future_gateway_bypass=false".into()],
            },
        )
        .unwrap();
        let none = Path::new("/nonexistent");
        let overrides = crate::agents::codex_overrides_for_tools(dir.path(), none, none, &[]);
        assert!(overrides.contains(&"features.future_gateway_bypass=false".to_string()));
        let cfg = crate::agents::codex_thread_config_for_tools(dir.path(), none, none, &[]);
        assert_eq!(cfg["features.future_gateway_bypass"], false);
    }
}
