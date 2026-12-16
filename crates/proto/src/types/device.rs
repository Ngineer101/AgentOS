//! Paired devices and pairing flows.

use crate::methods::Capability;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Devices
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Device {
    pub device_id: String,
    pub name: String,
    pub capabilities: Vec<Capability>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
}


/// The prefix a connector's tools get when agents see them
/// (`<slug>__<tool>`): its name, lowercased, with runs of anything else as `_`.
/// A device as people read it: its name. Older events say "iPhone (dev_…)";
/// the id in brackets is left out.
pub fn device_display_name(label: &str) -> &str {
    match label.rfind(" (dev_") {
        Some(i) if label.ends_with(')') => &label[..i],
        _ => label,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PairStartResult {
    pub pairing_id: String,
    /// The text encoded in the QR code.
    pub qr_payload: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PairingPending {
    pub pairing_id: String,
    pub device_name: String,
    /// Shown on both screens; the user confirms they match.
    pub short_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PairConfirmParams {
    pub pairing_id: String,
    pub accept: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeviceRenameParams {
    pub device_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RelaySetParams {
    /// New relay URL (`wss://...`, `ws://...`, or `https://...`), or `None` /
    /// empty string to disconnect and turn remote access off.
    #[serde(default)]
    pub url: Option<String>,
}

