//! Push notifications (`push.*`) and desktop presence.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Push notifications (APNs)
// ---------------------------------------------------------------------------

/// Which events a phone wants a notification for.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PushPrefs {
    /// A tool call waits for approval.
    #[serde(default = "yes")]
    pub approvals: bool,
    /// The agent finished its turn (the session is waiting for you).
    #[serde(default)]
    pub turn_done: bool,
    /// A session failed.
    #[serde(default)]
    pub failed: bool,
    /// An automation's run finished or failed.
    #[serde(default = "yes")]
    pub automations: bool,
}

fn yes() -> bool {
    true
}

impl Default for PushPrefs {
    fn default() -> Self {
        Self {
            approvals: true,
            turn_done: false,
            failed: false,
            automations: true,
        }
    }
}

/// APNs environment a device token belongs to.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PushEnvironment {
    /// Development-signed builds (`api.sandbox.push.apple.com`).
    Sandbox,
    /// TestFlight and App Store builds (`api.push.apple.com`).
    Production,
}

impl PushEnvironment {
    pub fn as_str(&self) -> &'static str {
        match self {
            PushEnvironment::Sandbox => "sandbox",
            PushEnvironment::Production => "production",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "sandbox" => PushEnvironment::Sandbox,
            "production" => PushEnvironment::Production,
            _ => return None,
        })
    }
    pub fn other(&self) -> Self {
        match self {
            PushEnvironment::Sandbox => PushEnvironment::Production,
            PushEnvironment::Production => PushEnvironment::Sandbox,
        }
    }
}

/// `push.set_key`: the host's APNs auth key (from the Apple Developer
/// account the iOS app is signed with). Stored in the host's secret store.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushSetKeyParams {
    /// The `.p8` file's contents (PEM, PKCS#8, P-256).
    pub key_p8: String,
    /// The key's 10-character id (in the file name: `AuthKey_<KEY_ID>.p8`).
    pub key_id: String,
    /// The 10-character Apple team id.
    pub team_id: String,
}

/// A relay that sends notifications to Apple for the host (`POST
/// /v1/push/register` on it gave the phone `handle`). Protocol 6.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PushGateway {
    /// The relay's base URL (`https://…`).
    pub url: String,
    /// The phone's APNs token, sealed by that relay for this host only.
    pub handle: String,
}

/// `push.register`: this device wants notifications. Paired devices only.
/// Either `gateway` (the relay sends to Apple; the host needs no APNs key)
/// or `token` (the host sends to Apple itself with its own key).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushRegisterParams {
    /// The APNs device token, hex. Empty with `gateway`.
    #[serde(default)]
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<PushGateway>,
    /// The app's bundle id (the APNs topic).
    pub topic: String,
    pub environment: PushEnvironment,
    /// 32 random bytes (base64url) the phone made: the host encrypts each
    /// notification's content with it (ChaCha20-Poly1305), so Apple sees
    /// only a generic alert.
    pub key: String,
    #[serde(default)]
    pub prefs: PushPrefs,
}

/// `push.set_prefs`: change what this device is notified about.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushSetPrefsParams {
    pub prefs: PushPrefs,
}

/// `client.presence`: whether you are at this desktop app right now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClientPresenceParams {
    pub active: bool,
}

/// `push.test`: send a test notification. A device tests itself; the desktop
/// names one (`device_id`) or, leaving it out, every registered device.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct PushTestParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushTestResult {
    /// Devices that got it.
    pub sent: u32,
    /// Why it did not reach the others: `<device name>: <push_error_text>`,
    /// which ends with APNs' or the relay's reason in brackets (hosts before
    /// this change sent the bare reason).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

/// One device that gets notifications.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushDevice {
    pub device_id: String,
    pub name: String,
    pub environment: PushEnvironment,
    pub prefs: PushPrefs,
    pub registered_at: i64,
    /// The last time APNs refused a notification for it, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// `last_error` in words ([`push_error_text`]), for clients to show as is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_text: Option<String>,
    /// The relay that sends its notifications (protocol 6); none: the host
    /// sends them with its own APNs key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<String>,
}

/// Why a notification wasn't sent, in words: `reason` is what APNs, the
/// relay or the host said (`InvalidProviderToken`, `BadHandle`,
/// `NoAPNsKey`, …); `via_relay` says whose APNs key Apple saw (the relay's
/// Worker secrets, or the host's own key).
pub fn push_error_text(reason: &str, via_relay: bool) -> String {
    let key = if via_relay {
        "the relay's APNs key (its APNS_KEY, APNS_KEY_ID and APNS_TEAM_ID secrets)"
    } else {
        "the host's APNs key (`agenthost push status` shows its key and team id)"
    };
    match reason {
        "InvalidProviderToken" => format!(
            "Apple doesn't accept {key} (InvalidProviderToken). Check, in this order: the key is \
             still listed under Certificates, IDs & Profiles → Keys on developer.apple.com (a \
             revoked key disappears from that list, but its .p8 file still looks fine); the key \
             id is that key's; the team id is the team the key belongs to; the key's environment \
             is Sandbox & Production."
        ),
        "BadEnvironmentKeyInToken" | "BadCertificateEnvironment" => format!(
            "{key} only works in the other APNs environment ({reason}). Builds from Xcode use the \
             sandbox, TestFlight and App Store builds production. Use a key for Sandbox & Production."
        ),
        "ExpiredProviderToken" | "TooManyProviderTokenUpdates" | "MissingProviderToken" => {
            format!("Apple refused the sign-in with {key} ({reason}). Try again in a minute.")
        }
        "TopicDisallowed" | "DeviceTokenNotForTopic" | "BadTopic" => format!(
            "{key} isn't for this app ({reason}): it must belong to the team that signs the app, \
             and a topic-specific key must list the app's bundle id."
        ),
        "BadDeviceToken" => "Apple doesn't recognise this iPhone's token in either environment \
            (BadDeviceToken). Turn notifications off and on again in the app; if that doesn't \
            help, reinstall it."
            .into(),
        "Unregistered" => "The app was removed from the iPhone, or its notifications turned off \
            (Unregistered), so the host forgot it. Turn notifications on again in the app."
            .into(),
        "NoAPNsKey" => "Nothing was sent: no relay sends this iPhone's notifications, and the host \
            has no APNs key (NoAPNsKey). Add the key on the iPhone (Settings → Notifications) or \
            with `agenthost push setup`."
            .into(),
        "RelayKeyInvalid" => "The relay's APNS_KEY secret isn't a .p8 key (RelayKeyInvalid). Paste \
            the whole AuthKey_….p8 file into it, including the BEGIN and END lines."
            .into(),
        "BadSignature" => "The relay didn't accept the host's signature (BadSignature). Check that \
            the host's clock is right."
            .into(),
        "BadHandle" | "PushUnavailable" => format!(
            "The relay no longer takes this iPhone's registration ({reason}). Open the app again \
             so it registers anew."
        ),
        "TooManyRequests" => "Too many notifications in a short time (TooManyRequests); some were \
            held back."
            .into(),
        "ApnsUnreachable" | "InternalServerError" | "ServiceUnavailable" | "Shutdown" => {
            format!("Apple's push service didn't answer ({reason}). Try again later.")
        }
        "BadPayload" | "BadCollapseId" | "PayloadTooLarge" => format!(
            "The relay refused the notification ({reason}), which is a bug in AgentHost."
        ),
        // Already a sentence (e.g. "could not reach the relay …").
        r if r.contains(' ') => r.to_string(),
        r => format!("Not sent ({r})."),
    }
}

/// `push.status`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushStatus {
    /// The host has an APNs key of its own. Phones registered through a
    /// relay (`PushDevice::gateway`) don't need one.
    pub configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    /// The calling device's registration (phones only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub this_device: Option<PushDevice>,
    /// Every registered device (the desktop only; empty for phones).
    #[serde(default)]
    pub devices: Vec<PushDevice>,
}

/// The decrypted content of a notification (the `e` field of the APNs
/// payload, sealed with the device's key).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushContent {
    /// `approval`, `turn_done`, `failed` or `test`.
    pub kind: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
}

