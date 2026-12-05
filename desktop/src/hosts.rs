//! A workspace's extra hosts, grouped by the site they belong to, so a long list reads as a
//! short one (Settings › Workspaces). The site is a guess from the name's last labels: there
//! is no public-suffix list here, and a wrong guess only groups rows oddly.

/// The hosts of one site, as they are kept (`api.example.com`, `*.example.com`, either with
/// `:port`), in name order.
#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    pub name: String,
    pub hosts: Vec<String>,
}

/// Sites whose subdomains belong to other people (cloud hosting, storage, tunnels): allowing
/// every subdomain of one would allow far more than the hosts it replaces, so it isn't offered.
const SHARED: &[&str] = &[
    "amazonaws.com", "cloudfront.net", "on.aws", "cloud.run", "run.app", "web.app", "firebaseapp.com", "appspot.com", "googleusercontent.com", "vercel.app", "vercel-storage.com", "netlify.app",
    "github.io", "githubusercontent.com", "gitlab.io", "pages.dev", "workers.dev", "r2.dev", "herokuapp.com", "azurewebsites.net", "windows.net", "azureedge.net", "fly.dev", "onrender.com",
    "supabase.co", "ngrok.io", "ngrok.app", "ngrok-free.app", "trycloudflare.com", "cloudflarestorage.com", "digitaloceanspaces.com", "fastly.net", "akamaihd.net", "akamaized.net", "edgekey.net",
    "b-cdn.net", "blogspot.com", "wordpress.com",
];

/// Second-level names that are registries under a country's two letters (`co.uk`, `com.au`).
const SECOND_LEVEL: &[&str] = &["co", "com", "org", "net", "gov", "ac", "edu"];

/// An entry without its `*.` and its `:port`.
fn bare(entry: &str) -> &str {
    let e = entry.strip_prefix("*.").unwrap_or(entry);
    match e.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') && !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => e,
    }
}

/// The site an entry belongs to: `example.com` for `api.eu.example.com`, `example.co.uk` for
/// `www.example.co.uk`. An address is its own site.
pub fn site_of(entry: &str) -> String {
    let name = bare(entry);
    let labels: Vec<&str> = name.split('.').collect();
    let n = labels.len();
    if n <= 2 || name.contains(':') || labels.iter().all(|l| l.chars().all(|c| c.is_ascii_digit())) {
        return name.to_string();
    }
    let keep = if labels[n - 1].len() == 2 && SECOND_LEVEL.contains(&labels[n - 2]) { 3 } else { 2 };
    labels[n - keep.min(n)..].join(".")
}

/// The hosts by site: sites with several hosts first, then the rest, each in name order.
pub fn group(hosts: &[String]) -> Vec<Site> {
    let mut sites: Vec<Site> = vec![];
    for h in hosts {
        let name = site_of(h);
        match sites.iter_mut().find(|s| s.name == name) {
            Some(s) => s.hosts.push(h.clone()),
            None => sites.push(Site { name, hosts: vec![h.clone()] }),
        }
    }
    for s in &mut sites {
        s.hosts.sort_by(|a, b| bare(a).cmp(bare(b)).then(a.cmp(b)));
    }
    sites.sort_by(|a, b| (a.hosts.len() < 2).cmp(&(b.hosts.len() < 2)).then(a.name.cmp(&b.name)));
    sites
}

/// The entries `*.site` would stand for: the site's subdomains kept by name, for any port.
fn covered(site: &Site) -> impl Iterator<Item = &String> {
    site.hosts.iter().filter(move |h| !h.starts_with("*.") && bare(h) == h.as_str() && h.as_str() != site.name)
}

/// Whether "Allow *.site Instead" is worth offering: it would replace at least two hosts,
/// isn't there already, and the site's subdomains are its own.
pub fn can_merge(site: &Site) -> bool {
    let wild = format!("*.{}", site.name);
    site.name.contains('.') && !SHARED.contains(&site.name.as_str()) && !site.hosts.contains(&wild) && covered(site).count() >= 2
}

/// `hosts` with a site's subdomains replaced by `*.site`, where the first of them was. The
/// site's own name stays (`*.example.com` is not `example.com`), and so do entries for one port.
pub fn merged(hosts: &[String], site: &Site) -> Vec<String> {
    let gone: Vec<&String> = covered(site).collect();
    let mut out = vec![];
    let mut put = false;
    for h in hosts {
        if gone.contains(&h) {
            if !put {
                out.push(format!("*.{}", site.name));
                put = true;
            }
        } else {
            out.push(h.clone());
        }
    }
    out
}

/// "132 hosts on 41 sites".
pub fn count_line(hosts: usize, sites: usize) -> String {
    let h = if hosts == 1 { "1 host".to_string() } else { format!("{hosts} hosts") };
    if sites == hosts {
        return h;
    }
    format!("{h} on {}", if sites == 1 { "1 site".to_string() } else { format!("{sites} sites") })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(h: &[&str]) -> Vec<String> {
        h.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn a_host_belongs_to_its_site() {
        for (host, site) in [
            ("api.eu.customer.io", "customer.io"),
            ("customer.io", "customer.io"),
            ("*.tryhackme.site", "tryhackme.site"),
            ("o205439.ingest.us.sentry.io:443", "sentry.io"),
            ("www.example.co.uk", "example.co.uk"),
            ("py8f.public.blob.vercel-storage.com", "vercel-storage.com"),
            ("localhost", "localhost"),
            ("10.0.0.7", "10.0.0.7"),
            ("10.0.0.7:8080", "10.0.0.7"),
        ] {
            assert_eq!(site_of(host), site, "{host}");
        }
    }

    #[test]
    fn hosts_group_by_site_with_the_large_sites_first() {
        let sites = group(&list(&["unpkg.com", "us.fly.customer.io", "cdn.jsdelivr.net", "assets.customer.io", "www.google.com", "accounts.google.com"]));
        let shape: Vec<(&str, Vec<&str>)> = sites.iter().map(|s| (s.name.as_str(), s.hosts.iter().map(String::as_str).collect())).collect();
        assert_eq!(
            shape,
            vec![
                ("customer.io", vec!["assets.customer.io", "us.fly.customer.io"]),
                ("google.com", vec!["accounts.google.com", "www.google.com"]),
                ("jsdelivr.net", vec!["cdn.jsdelivr.net"]),
                ("unpkg.com", vec!["unpkg.com"]),
            ]
        );
        assert_eq!(count_line(6, 4), "6 hosts on 4 sites");
        assert_eq!(count_line(1, 1), "1 host");
    }

    #[test]
    fn a_site_merges_into_its_wildcard_only_when_that_allows_no_one_else() {
        let hosts = list(&["docs.rs", "cdp.customer.io", "customer.io", "fly.customer.io", "track.customer.io:8443", "a.blob.vercel-storage.com", "b.blob.vercel-storage.com", "*.tryhackme.site", "staging.tryhackme.site", "www.tryhackme.site"]);
        let sites = group(&hosts);
        let site = |n: &str| sites.iter().find(|s| s.name == n).unwrap();
        assert!(can_merge(site("customer.io")));
        // Other people's buckets live under it; one host is nothing to merge; it is there already.
        assert!(!can_merge(site("vercel-storage.com")));
        assert!(!can_merge(site("docs.rs")));
        assert!(!can_merge(site("tryhackme.site")));
        // The wildcard takes the first subdomain's place; the site itself and the one port stay.
        assert_eq!(
            merged(&hosts, site("customer.io")),
            list(&["docs.rs", "*.customer.io", "customer.io", "track.customer.io:8443", "a.blob.vercel-storage.com", "b.blob.vercel-storage.com", "*.tryhackme.site", "staging.tryhackme.site", "www.tryhackme.site"])
        );
    }
}
