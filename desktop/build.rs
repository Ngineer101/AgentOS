fn main() {
    println!("cargo:rerun-if-env-changed=AGENTHOST_RELEASE_VERSION");
    let raw = std::env::var("AGENTHOST_RELEASE_VERSION").unwrap_or_default();
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    if !trimmed.is_empty() {
        println!("cargo:rustc-env=AGENTHOST_BUILD_VERSION={trimmed}");
        println!("cargo:rustc-env=AGENTHOST_IS_RELEASE=1");
    } else {
        let pkg = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());
        println!("cargo:rustc-env=AGENTHOST_BUILD_VERSION={pkg}");
        println!("cargo:rustc-env=AGENTHOST_IS_RELEASE=0");
    }
}
