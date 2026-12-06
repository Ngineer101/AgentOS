//! Paired devices and APNs/relay push registrations.

use agenthost_proto::methods::Capability;
use agenthost_proto::*;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};

use crate::util::now_ms;

use super::{json_parse, Store};

#[derive(Debug, Clone)]
pub struct DeviceRecord {
    pub device: Device,
    /// Noise static public key (hex).
    pub public_key: String,
    /// Relay authentication public key (hex).
    pub relay_key: String,
}

/// A device's APNs registration.
#[derive(Debug, Clone, PartialEq)]
pub struct PushRow {
    pub device_id: String,
    /// The device's name (from `devices`).
    pub name: String,
    pub token: String,
    pub topic: String,
    pub environment: PushEnvironment,
    /// 32 bytes the phone chose: notifications' content is sealed with it.
    pub content_key: Vec<u8>,
    pub prefs: PushPrefs,
    pub registered_at: i64,
    pub last_error: Option<String>,
    /// The relay that sends to Apple for it; none: the host does, with its key.
    pub gateway: Option<PushGateway>,
}

impl PushRow {
    pub fn view(&self) -> PushDevice {
        PushDevice {
            device_id: self.device_id.clone(),
            name: self.name.clone(),
            environment: self.environment,
            prefs: self.prefs,
            registered_at: self.registered_at,
            last_error: self.last_error.clone(),
            last_error_text: self
                .last_error
                .as_deref()
                .map(|r| push_error_text(r, self.gateway.is_some())),
            gateway: self.gateway.as_ref().map(|g| g.url.clone()),
        }
    }
}

const PUSH_COLS: &str = "p.device_id, d.name, p.token, p.topic, p.environment, p.content_key, p.prefs, p.registered_at, p.last_error, p.gateway_url, p.gateway_handle";

fn row_push(r: &rusqlite::Row) -> rusqlite::Result<PushRow> {
    let env: String = r.get(4)?;
    let prefs: String = r.get(6)?;
    Ok(PushRow {
        device_id: r.get(0)?,
        name: r.get(1)?,
        token: r.get(2)?,
        topic: r.get(3)?,
        environment: PushEnvironment::parse(&env).unwrap_or(PushEnvironment::Production),
        content_key: r.get(5)?,
        prefs: serde_json::from_str(&prefs).unwrap_or_default(),
        registered_at: r.get(7)?,
        last_error: r.get(8)?,
        gateway: match (r.get::<_, Option<String>>(9)?, r.get::<_, Option<String>>(10)?) {
            (Some(url), Some(handle)) => Some(PushGateway { url, handle }),
            _ => None,
        },
    })
}

fn row_device(r: &Row) -> rusqlite::Result<DeviceRecord> {
    Ok(DeviceRecord {
        device: Device {
            device_id: r.get(0)?,
            name: r.get(1)?,
            capabilities: json_parse(&r.get::<_, String>(4)?)?,
            created_at: r.get(5)?,
            last_seen_at: r.get(6)?,
            revoked_at: r.get(7)?,
        },
        public_key: r.get(2)?,
        relay_key: r.get(3)?,
    })
}
const DEV_COLS: &str =
    "device_id, name, public_key, relay_key, capabilities, created_at, last_seen_at, revoked_at";

/// Capabilities as stored for a device.
pub fn caps_to_json(c: &[Capability]) -> String {
    serde_json::to_string(c).unwrap_or_else(|_| "[]".into())
}

impl Store {
    // ---- devices ----

    pub fn device_insert(&self, d: &DeviceRecord) -> Result<()> {
        self.db().execute(
            &format!("INSERT INTO devices ({DEV_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"),
            params![
                d.device.device_id,
                d.device.name,
                d.public_key,
                d.relay_key,
                serde_json::to_string(&d.device.capabilities)?,
                d.device.created_at,
                d.device.last_seen_at,
                d.device.revoked_at
            ],
        )?;
        Ok(())
    }

    pub fn device_list(&self, include_revoked: bool) -> Result<Vec<DeviceRecord>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {DEV_COLS} FROM devices WHERE (?1 OR revoked_at IS NULL) ORDER BY created_at"
        ))?;
        let rows = st
            .query_map(params![include_revoked], row_device)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn device_get(&self, id: &str) -> Result<Option<DeviceRecord>> {
        Ok(self
            .db()
            .query_row(
                &format!("SELECT {DEV_COLS} FROM devices WHERE device_id = ?1"),
                params![id],
                row_device,
            )
            .optional()?)
    }

    pub fn device_by_key(&self, public_key_hex: &str) -> Result<Option<DeviceRecord>> {
        Ok(self
            .db()
            .query_row(
                &format!(
                    "SELECT {DEV_COLS} FROM devices WHERE public_key = ?1 AND revoked_at IS NULL"
                ),
                params![public_key_hex],
                row_device,
            )
            .optional()?)
    }

    pub fn device_rename(&self, id: &str, name: &str) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE devices SET name = ?2 WHERE device_id = ?1",
            params![id, name],
        )? > 0)
    }

    pub fn device_seen(&self, id: &str) -> Result<()> {
        self.db().execute(
            "UPDATE devices SET last_seen_at = ?2 WHERE device_id = ?1",
            params![id, now_ms()],
        )?;
        Ok(())
    }

    /// Revoke: the key is deleted from the host (replaced by an unusable
    /// marker so the row keeps its history) and the device can never
    /// complete a handshake again.
    /// Its push registration goes too.
    pub fn device_revoke(&self, id: &str) -> Result<bool> {
        let db = self.db();
        let n = db.execute(
            "UPDATE devices SET revoked_at = ?2, public_key = 'revoked:' || device_id, relay_key = 'revoked:' || device_id WHERE device_id = ?1 AND revoked_at IS NULL",
            params![id, now_ms()],
        )?;
        db.execute("DELETE FROM push_devices WHERE device_id = ?1", params![id])?;
        Ok(n > 0)
    }

    // ---- push registrations ----

    /// Register (or replace) a device's APNs token, or the relay handle
    /// that stands for it (`token` is then empty).
    #[allow(clippy::too_many_arguments)]
    pub fn push_register(
        &self,
        device_id: &str,
        token: &str,
        gateway: Option<&PushGateway>,
        topic: &str,
        environment: PushEnvironment,
        content_key: &[u8],
        prefs: &PushPrefs,
    ) -> Result<()> {
        self.db().execute(
            "INSERT INTO push_devices (device_id, token, topic, environment, content_key, prefs, registered_at, last_error, gateway_url, gateway_handle)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?9)
             ON CONFLICT(device_id) DO UPDATE SET token = excluded.token, topic = excluded.topic,
               environment = excluded.environment, content_key = excluded.content_key,
               prefs = excluded.prefs, registered_at = excluded.registered_at, last_error = NULL,
               gateway_url = excluded.gateway_url, gateway_handle = excluded.gateway_handle",
            params![
                device_id,
                token,
                topic,
                environment.as_str(),
                content_key,
                serde_json::to_string(prefs)?,
                now_ms(),
                gateway.map(|g| g.url.as_str()),
                gateway.map(|g| g.handle.as_str()),
            ],
        )?;
        Ok(())
    }

    pub fn push_unregister(&self, device_id: &str) -> Result<bool> {
        Ok(self
            .db()
            .execute("DELETE FROM push_devices WHERE device_id = ?1", params![device_id])?
            > 0)
    }

    pub fn push_set_prefs(&self, device_id: &str, prefs: &PushPrefs) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE push_devices SET prefs = ?2 WHERE device_id = ?1",
            params![device_id, serde_json::to_string(prefs)?],
        )? > 0)
    }

    /// APNs answered with a token from the other environment (an app built
    /// differently than it thought): remember the one that works.
    pub fn push_set_environment(&self, device_id: &str, env: PushEnvironment) -> Result<()> {
        self.db().execute(
            "UPDATE push_devices SET environment = ?2 WHERE device_id = ?1",
            params![device_id, env.as_str()],
        )?;
        Ok(())
    }

    pub fn push_set_error(&self, device_id: &str, error: Option<&str>) -> Result<()> {
        self.db().execute(
            "UPDATE push_devices SET last_error = ?2 WHERE device_id = ?1",
            params![device_id, error],
        )?;
        Ok(())
    }

    pub fn push_get(&self, device_id: &str) -> Result<Option<PushRow>> {
        Ok(self
            .db()
            .query_row(
                &format!("SELECT {PUSH_COLS} FROM push_devices p JOIN devices d ON d.device_id = p.device_id WHERE p.device_id = ?1 AND d.revoked_at IS NULL"),
                params![device_id],
                row_push,
            )
            .optional()?)
    }

    /// Registrations of devices that are still paired.
    pub fn push_list(&self) -> Result<Vec<PushRow>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {PUSH_COLS} FROM push_devices p JOIN devices d ON d.device_id = p.device_id WHERE d.revoked_at IS NULL ORDER BY p.registered_at"
        ))?;
        let rows = st
            .query_map([], row_push)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
