//! MCP OAuth discovery, dynamic client registration, PKCE flow, and token refresh.

use super::*;

impl Gateway {
    // -----------------------------------------------------------------------
    // OAuth (MCP authorization: protected resource metadata, authorization
    // server metadata, dynamic client registration, PKCE)
    // -----------------------------------------------------------------------

    async fn discover(&self, c: &ConnectorRow) -> Result<Value> {
        let server = url::Url::parse(&c.url)?;
        // The resource metadata URL from WWW-Authenticate, else the well-known path.
        let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":MCP_PROTOCOL,"capabilities":{},"clientInfo":{"name":"agenthost","version":"0"}}});
        let (_, _, _, headers) = self.post(c, &init, None, None).await?;
        let challenge = headers
            .get("www-authenticate")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let mut prm_url = auth_param(challenge, "resource_metadata");
        // The scopes to ask for, by the MCP spec's order: the challenge's
        // `scope`, else the protected resource's `scopes_supported`, else none.
        // Never the authorization server's list: that is every scope the
        // server knows (hundreds, for Cloudflare), not what this resource needs.
        let mut scope = auth_param(challenge, "scope");
        if prm_url.is_none() {
            let mut u = server.clone();
            u.set_path(&format!(
                "/.well-known/oauth-protected-resource{}",
                server.path().trim_end_matches('/')
            ));
            prm_url = Some(u.to_string());
        }
        let mut as_url: Option<String> = None;
        let mut resource = c.url.clone();
        if let Some(p) = prm_url {
            if let Ok(r) = self.http.get(&p).send().await {
                if r.status().is_success() {
                    if let Ok(v) = r.json::<Value>().await {
                        as_url = v["authorization_servers"][0].as_str().map(str::to_string);
                        if let Some(res) = v["resource"].as_str() {
                            resource = res.to_string();
                        }
                        if scope.is_none() {
                            scope = v["scopes_supported"].as_array().and_then(|a| {
                                let s: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                                (!s.is_empty()).then(|| s.join(" "))
                            });
                        }
                    }
                }
            }
        }
        let issuer = url::Url::parse(
            &as_url.unwrap_or_else(|| format!("{}://{}", server.scheme(), server.authority())),
        )?;
        let mut meta = None;
        let path = issuer.path().trim_end_matches('/').to_string();
        for wk in ["oauth-authorization-server", "openid-configuration"] {
            let mut u = issuer.clone();
            u.set_path(&format!("/.well-known/{wk}{path}"));
            if let Ok(r) = self.http.get(u.as_str()).send().await {
                if r.status().is_success() {
                    if let Ok(v) = r.json::<Value>().await {
                        meta = Some(v);
                        break;
                    }
                }
            }
        }
        let mut meta = meta
            .ok_or_else(|| anyhow!("no OAuth authorization server metadata found for {}", c.url))?;
        meta["resource"] = json!(resource);
        meta["scope"] = json!(scope);
        Ok(meta)
    }

    /// Start an OAuth sign-in: returns the URL to open in a browser. A
    /// loopback listener on 127.0.0.1 waits up to 5 minutes for the redirect,
    /// then closes.
    pub(super) async fn oauth_start(self: &Arc<Self>, c: &ConnectorRow) -> Result<String> {
        let meta = self.discover(c).await?;
        let authorize = meta["authorization_endpoint"]
            .as_str()
            .ok_or_else(|| anyhow!("no authorization_endpoint"))?
            .to_string();
        let token_ep = meta["token_endpoint"]
            .as_str()
            .ok_or_else(|| anyhow!("no token_endpoint"))?
            .to_string();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let redirect = format!("http://127.0.0.1:{port}/callback");
        let reg_ep = meta["registration_endpoint"]
            .as_str()
            .ok_or_else(|| anyhow!("the server does not support dynamic client registration"))?;
        let reg = self
            .http
            .post(reg_ep)
            .json(&json!({
                "client_name": "AgentOS",
                // A desktop app with a loopback redirect. Without this, some
                // servers assume a web client and refuse http://127.0.0.1.
                "application_type": "native",
                "redirect_uris": [redirect],
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none"
            }))
            .send()
            .await?;
        let reg = oauth_json(reg, "client registration").await?;
        let client_id = reg["client_id"]
            .as_str()
            .ok_or_else(|| anyhow!("registration returned no client_id"))?
            .to_string();
        let client_secret = reg["client_secret"].as_str().map(str::to_string);
        let verifier = random_hex(32);
        use base64::Engine;
        use sha2::Digest;
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(sha2::Sha256::digest(verifier.as_bytes()));
        let state = random_hex(16);
        let resource = meta["resource"].as_str().unwrap_or(&c.url).to_string();
        let mut u = url::Url::parse(&authorize)?;
        {
            let mut q = u.query_pairs_mut();
            q.append_pair("response_type", "code")
                .append_pair("client_id", &client_id)
                .append_pair("redirect_uri", &redirect)
                .append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", "S256")
                .append_pair("state", &state)
                .append_pair("resource", &resource);
            if let Some(scope) = meta["scope"].as_str() {
                q.append_pair("scope", scope);
            }
        }
        let gw = self.clone();
        let cid = c.connector_id.clone();
        let task = tokio::spawn(async move {
            let r = tokio::time::timeout(Duration::from_secs(300), async {
                loop {
                    let (mut s, _) = listener.accept().await?;
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut buf = vec![0u8; 8192];
                    let n = s.read(&mut buf).await?;
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    let target = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let u = url::Url::parse(&format!("http://127.0.0.1{target}"))?;
                    if u.path() != "/callback" {
                        let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                        continue;
                    }
                    let q: HashMap<String, String> = u.query_pairs().into_owned().collect();
                    let ok = q.get("state") == Some(&state) && q.contains_key("code");
                    let page = if ok { "Signed in. You can close this tab." } else { "Sign-in failed. You can close this tab." };
                    let _ = s
                        .write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len()).as_bytes())
                        .await;
                    if !ok {
                        bail!("{}", q.get("error_description").or(q.get("error")).cloned().unwrap_or_else(|| "state mismatch".into()));
                    }
                    return Ok::<String, anyhow::Error>(q["code"].clone());
                }
            })
            .await;
            let outcome: Result<()> = async {
                let code = r.map_err(|_| anyhow!("sign-in timed out"))??;
                let mut form = vec![
                    ("grant_type", "authorization_code".to_string()),
                    ("code", code),
                    ("redirect_uri", redirect.clone()),
                    ("client_id", client_id.clone()),
                    ("code_verifier", verifier.clone()),
                    ("resource", resource.clone()),
                ];
                if let Some(cs) = &client_secret {
                    form.push(("client_secret", cs.clone()));
                }
                let tok = gw.http.post(&token_ep).form(&form).send().await?;
                let tok = oauth_json(tok, "token exchange").await?;
                gw.store_tokens(
                    &cid,
                    &tok,
                    &client_id,
                    client_secret.as_deref(),
                    &token_ep,
                    &resource,
                )?;
                Ok(())
            }
            .await;
            if let Ok(Some(mut c)) = gw.ctx.store.connector_get(&cid) {
                match outcome {
                    Ok(()) => {
                        c.auth = ConnectorAuth::Oauth;
                        gw.remotes.lock().unwrap().remove(&cid);
                        gw.refresh_tools(&mut c).await;
                    }
                    Err(e) => {
                        c.status = "error".into();
                        c.status_detail = Some(format!("sign-in failed: {e:#}"));
                        let _ = gw.ctx.store.connector_save(&c);
                        gw.ctx.bus.publish(BusMsg::ConnectorChanged(cid.clone()));
                    }
                }
            }
            gw.oauth.lock().unwrap().remove(&cid);
        });
        if let Some(old) = self
            .oauth
            .lock()
            .unwrap()
            .insert(c.connector_id.clone(), task)
        {
            old.abort();
        }
        Ok(u.to_string())
    }

    fn store_tokens(
        &self,
        cid: &str,
        tok: &Value,
        client_id: &str,
        client_secret: Option<&str>,
        token_ep: &str,
        resource: &str,
    ) -> Result<()> {
        let access = tok["access_token"]
            .as_str()
            .ok_or_else(|| anyhow!("token response has no access_token"))?;
        let expires_at = tok["expires_in"].as_i64().map(|s| now_ms() + s * 1000);
        let rec = json!({
            "access_token": access,
            "refresh_token": tok["refresh_token"],
            "expires_at": expires_at,
            "client_id": client_id,
            "client_secret": client_secret,
            "token_endpoint": token_ep,
            "resource": resource,
        });
        self.secrets
            .set(&secret_name(cid, "oauth"), rec.to_string().as_bytes())
    }

    pub(super) async fn oauth_refresh(&self, c: &ConnectorRow, tok: &Value) -> Result<Value> {
        let mut form = vec![
            ("grant_type", "refresh_token".to_string()),
            (
                "refresh_token",
                tok["refresh_token"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            ),
            (
                "client_id",
                tok["client_id"].as_str().unwrap_or_default().to_string(),
            ),
        ];
        if let Some(r) = tok["resource"].as_str() {
            form.push(("resource", r.to_string()));
        }
        if let Some(cs) = tok["client_secret"].as_str() {
            form.push(("client_secret", cs.to_string()));
        }
        let ep = tok["token_endpoint"]
            .as_str()
            .ok_or_else(|| anyhow!("no token endpoint"))?;
        let resp = self.http.post(ep).form(&form).send().await?;
        let status = resp.status().as_u16();
        // Only a refusal means the sign-in is gone; a server having a bad
        // moment (5xx, rate limit) is worth trying again later.
        if matches!(status, 400 | 401 | 403) {
            bail!(NeedsSignIn);
        }
        if !resp.status().is_success() {
            bail!("could not renew the sign-in: HTTP {status}");
        }
        let mut new: Value = resp.json().await?;
        if new["refresh_token"].is_null() {
            new["refresh_token"] = tok["refresh_token"].clone();
        }
        self.store_tokens(
            &c.connector_id,
            &new,
            tok["client_id"].as_str().unwrap_or_default(),
            tok["client_secret"].as_str(),
            ep,
            tok["resource"].as_str().unwrap_or(&c.url),
        )?;
        let raw = self
            .secrets
            .get(&secret_name(&c.connector_id, "oauth"))?
            .unwrap_or_default();
        Ok(serde_json::from_slice(&raw)?)
    }

    /// Renew the sign-in after the server refused `used` (the header a call
    /// sent). Does nothing when another call already renewed it meanwhile.
    pub(super) async fn force_refresh(&self, c: &ConnectorRow, used: Option<&str>) -> Result<()> {
        let lock = self.token_lock(&c.connector_id);
        let _one = lock.lock().await;
        let raw = self
            .secrets
            .get(&secret_name(&c.connector_id, "oauth"))?
            .ok_or(NeedsSignIn)?;
        let tok: Value = serde_json::from_slice(&raw)?;
        let current = format!("Bearer {}", tok["access_token"].as_str().unwrap_or_default());
        if used.is_some_and(|u| u != current) {
            return Ok(());
        }
        if !tok["refresh_token"].is_string() {
            bail!(NeedsSignIn);
        }
        self.oauth_refresh(c, &tok).await.map(|_| ())
    }
}

/// One parameter of a `WWW-Authenticate` challenge (`Bearer realm="x",
/// scope="a b"`), quoted or bare; None when absent or empty.
pub(super) fn auth_param(challenge: &str, name: &str) -> Option<String> {
    let mut rest = challenge;
    while let Some(i) = rest.find(name) {
        let before = rest[..i].chars().next_back();
        let after = &rest[i + name.len()..];
        rest = after;
        if !matches!(before, None | Some(' ' | ',' | '\t')) {
            continue;
        }
        let Some(v) = after.trim_start().strip_prefix('=') else { continue };
        let v = v.trim_start();
        let v = match v.strip_prefix('"') {
            Some(q) => q.split('"').next().unwrap_or(""),
            None => v.split([',', ' ']).next().unwrap_or(""),
        };
        return (!v.is_empty()).then(|| v.to_string());
    }
    None
}

/// The JSON body of an OAuth response, or an error carrying the server's own
/// explanation (`error_description` / `error`) rather than a bare status.
async fn oauth_json(r: reqwest::Response, what: &str) -> Result<Value> {
    let status = r.status();
    let body = r.text().await.unwrap_or_default();
    if status.is_success() {
        return serde_json::from_str(&body).with_context(|| format!("{what}: response is not JSON"));
    }
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let why = v["error_description"]
        .as_str()
        .or(v["error"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| body.chars().take(200).collect());
    if why.trim().is_empty() {
        bail!("{what} failed (HTTP {status})");
    }
    bail!("{what} failed: {} (HTTP {status})", why.trim())
}
