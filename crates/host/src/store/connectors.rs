//! Remote MCP connectors and per-tool approval policies.

use agenthost_proto::*;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};
use serde_json::Value;

use super::{enum_parse, enum_str, json_parse, Store};

/// A tool as fetched from the server, before policy is applied.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct RawTool {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub kind: ToolKind,
    /// The tool's full MCP definition (input schema etc.), forwarded to agents.
    #[serde(default)]
    pub definition: Value,
}

/// A connector row before the per-tool policy is joined in.
#[derive(Debug, Clone)]
pub struct ConnectorRow {
    pub connector_id: String,
    pub name: String,
    pub url: String,
    pub auth: ConnectorAuth,
    pub enabled: bool,
    pub status: String,
    pub status_detail: Option<String>,
    pub read_policy: ToolPolicy,
    pub write_policy: ToolPolicy,
    pub tools: Vec<RawTool>,
    pub oauth_meta: Option<Value>,
    pub created_at: i64,
    /// A `data:` URL, set in the background after the connector is added.
    pub icon: Option<String>,
    /// Harness-aware schema delivery mode (protocol 31).
    pub delivery_mode: McpDeliveryMode,
}

impl ConnectorRow {
    pub fn effective_policy(
        &self,
        tool: &RawTool,
        overrides: &[(String, ToolPolicy)],
    ) -> (ToolPolicy, Option<ToolPolicy>) {
        let ov = overrides
            .iter()
            .find(|(t, _)| *t == tool.name)
            .map(|(_, p)| *p);
        let base = match tool.kind {
            ToolKind::Read => self.read_policy,
            ToolKind::Write => self.write_policy,
        };
        (ov.unwrap_or(base), ov)
    }
}

fn row_connector(r: &Row) -> rusqlite::Result<ConnectorRow> {
    Ok(ConnectorRow {
        connector_id: r.get(0)?,
        name: r.get(1)?,
        url: r.get(2)?,
        auth: enum_parse(&r.get::<_, String>(3)?)?,
        enabled: r.get::<_, i64>(4)? != 0,
        status: r.get(5)?,
        status_detail: r.get(6)?,
        read_policy: enum_parse(&r.get::<_, String>(7)?)?,
        write_policy: enum_parse(&r.get::<_, String>(8)?)?,
        tools: json_parse(&r.get::<_, String>(9)?)?,
        oauth_meta: r
            .get::<_, Option<String>>(10)?
            .map(|s| json_parse(&s))
            .transpose()?,
        created_at: r.get(11)?,
        icon: r.get(12)?,
        delivery_mode: r
            .get::<_, Option<String>>(13)?
            .as_deref()
            .and_then(McpDeliveryMode::parse)
            .unwrap_or_default(),
    })
}
const CONN_COLS: &str = "connector_id, name, url, auth, enabled, status, status_detail, read_policy, write_policy, tools, oauth_meta, created_at, icon, delivery_mode";

impl Store {
    // ---- connectors ----

    pub fn connector_insert(&self, c: &ConnectorRow) -> Result<()> {
        self.db().execute(
            &format!("INSERT INTO connectors ({CONN_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"),
            params![
                c.connector_id,
                c.name,
                c.url,
                enum_str(&c.auth),
                c.enabled as i64,
                c.status,
                c.status_detail,
                enum_str(&c.read_policy),
                enum_str(&c.write_policy),
                serde_json::to_string(&c.tools)?,
                c.oauth_meta.as_ref().map(|v| v.to_string()),
                c.created_at,
                c.icon,
                c.delivery_mode.as_str()
            ],
        )?;
        Ok(())
    }

    pub fn connector_save(&self, c: &ConnectorRow) -> Result<()> {
        self.db().execute(
            "UPDATE connectors SET name = ?2, url = ?3, auth = ?4, enabled = ?5, status = ?6, status_detail = ?7, read_policy = ?8, write_policy = ?9, tools = ?10, oauth_meta = ?11, delivery_mode = ?12 WHERE connector_id = ?1",
            params![
                c.connector_id,
                c.name,
                c.url,
                enum_str(&c.auth),
                c.enabled as i64,
                c.status,
                c.status_detail,
                enum_str(&c.read_policy),
                enum_str(&c.write_policy),
                serde_json::to_string(&c.tools)?,
                c.oauth_meta.as_ref().map(|v| v.to_string()),
                c.delivery_mode.as_str()
            ],
        )?;
        Ok(())
    }

    /// Store a connector's icon (a `data:` URL). False if it was removed meanwhile.
    pub fn connector_set_icon(&self, id: &str, icon: &str) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE connectors SET icon = ?2 WHERE connector_id = ?1",
            params![id, icon],
        )? > 0)
    }

    pub fn connector_get(&self, id: &str) -> Result<Option<ConnectorRow>> {
        Ok(self
            .db()
            .query_row(
                &format!("SELECT {CONN_COLS} FROM connectors WHERE connector_id = ?1"),
                params![id],
                row_connector,
            )
            .optional()?)
    }

    pub fn connector_list(&self) -> Result<Vec<ConnectorRow>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {CONN_COLS} FROM connectors ORDER BY created_at"
        ))?;
        let rows = st
            .query_map([], row_connector)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn connector_remove(&self, id: &str) -> Result<bool> {
        Ok(self.db().execute(
            "DELETE FROM connectors WHERE connector_id = ?1",
            params![id],
        )? > 0)
    }

    pub fn tool_policies(&self, connector_id: &str) -> Result<Vec<(String, ToolPolicy)>> {
        let db = self.db();
        let mut st =
            db.prepare("SELECT tool, policy FROM connector_tool_policy WHERE connector_id = ?1")?;
        let rows = st
            .query_map(params![connector_id], |r| {
                Ok((r.get::<_, String>(0)?, enum_parse(&r.get::<_, String>(1)?)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn set_tool_policy(
        &self,
        connector_id: &str,
        tool: &str,
        policy: Option<ToolPolicy>,
    ) -> Result<()> {
        let db = self.db();
        match policy {
            Some(p) => db.execute(
                "INSERT INTO connector_tool_policy (connector_id, tool, policy) VALUES (?1, ?2, ?3)
                 ON CONFLICT(connector_id, tool) DO UPDATE SET policy = excluded.policy",
                params![connector_id, tool, enum_str(&p)],
            )?,
            None => db.execute(
                "DELETE FROM connector_tool_policy WHERE connector_id = ?1 AND tool = ?2",
                params![connector_id, tool],
            )?,
        };
        Ok(())
    }

    /// The connector as clients see it, with effective tool policy and schema weights.
    pub fn connector_view(&self, c: &ConnectorRow) -> Result<Connector> {
        let overrides = self.tool_policies(&c.connector_id)?;
        let slug = agenthost_proto::connector_slug(&c.name);
        let mut total_bytes: u64 = 0;
        let mut total_tokens: u64 = 0;
        let tools = c
            .tools
            .iter()
            .map(|t| {
                let (policy, policy_override) = c.effective_policy(t, &overrides);
                let exposed = format!("{slug}__{}", t.name);
                let desc = format!("[{}] {}", c.name, t.description.as_deref().unwrap_or_default());
                let (schema_bytes, schema_tokens) = crate::usage::tokenizer::tool_schema_size(
                    &exposed,
                    Some(desc.trim()),
                    &t.definition,
                );
                if policy != ToolPolicy::Disabled {
                    total_bytes = total_bytes.saturating_add(schema_bytes);
                    total_tokens = total_tokens.saturating_add(schema_tokens);
                }
                ConnectorTool {
                    name: t.name.clone(),
                    description: t.description.clone(),
                    kind: t.kind,
                    policy,
                    policy_override,
                    schema_bytes,
                    schema_tokens,
                }
            })
            .collect();
        Ok(Connector {
            connector_id: c.connector_id.clone(),
            name: c.name.clone(),
            url: c.url.clone(),
            auth: c.auth,
            enabled: c.enabled,
            status: c.status.clone(),
            status_detail: c.status_detail.clone(),
            write_policy: c.write_policy,
            read_policy: c.read_policy,
            tools,
            created_at: c.created_at,
            icon: c.icon.clone(),
            delivery_mode: c.delivery_mode,
            schema_bytes: total_bytes,
            schema_tokens: total_tokens,
        })
    }
}
