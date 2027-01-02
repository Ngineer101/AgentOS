//! File uploads, attachments, agent files, and voice dictation.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Attachments and voice
// ---------------------------------------------------------------------------

/// Largest file one upload may carry.
pub const MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
/// Most attachments on one prompt.
pub const MAX_ATTACHMENTS_PER_PROMPT: usize = 10;
/// Largest raw piece in one `upload.append` (before base64).
pub const UPLOAD_CHUNK_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UploadBeginParams {
    /// File name as the user sees it; the host keeps only the last path part.
    pub name: String,
    /// Total size in bytes.
    pub size: u64,
    /// MIME type if the client knows it; otherwise the host guesses from the name.
    #[serde(default)]
    pub mime: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UploadBeginResult {
    pub upload_id: String,
    /// Send pieces of at most this many bytes (before base64).
    pub chunk_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UploadAppendParams {
    pub upload_id: String,
    /// Byte offset of this piece; must equal the bytes received so far.
    pub offset: u64,
    /// The piece, standard base64.
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UploadAppendResult {
    pub received: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UploadRef {
    pub upload_id: String,
}

/// A file the host holds for a prompt or a transcription.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Attachment {
    pub attachment_id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }
}

/// What an agent sent you: the payload of an `agent.file` event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentFile {
    /// The file; its bytes come from `attachment.read` with the event's
    /// session.
    pub attachment: Attachment,
    #[serde(default)]
    pub kind: AgentFileKind,
    /// What the agent said about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// A still (JPEG) to show for a video before it plays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<Attachment>,
    /// A video's length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// A picture's or video's size in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// The gateway call that sent it (`tool.call` / `tool.result`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentFileKind {
    /// A file from the agent's folder (`agenthost__send_file`).
    #[default]
    File,
    /// A recording of the agent's browser tab (MP4, H.264).
    Recording,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AttachmentReadParams {
    pub session_id: String,
    pub attachment_id: String,
    /// Where this piece starts.
    #[serde(default)]
    pub offset: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AttachmentReadResult {
    pub name: String,
    pub mime: String,
    /// The whole file's size.
    pub size: u64,
    pub offset: u64,
    /// Up to [`UPLOAD_CHUNK_BYTES`] from `offset`, standard base64. Empty at
    /// the end.
    pub data: String,
}

/// MIME type from a file name, for clients and the host alike.
pub fn guess_mime(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" | "cur" => "image/x-icon",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "pdf" => "application/pdf",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "json" => "application/json",
        "zip" => "application/zip",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "html" | "htm" => "text/html",
        "md" | "markdown" | "mdx" => "text/markdown",
        "mmd" | "mermaid" => "text/vnd.mermaid",
        "txt" | "log" | "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "go" | "java" | "kt"
        | "swift" | "c" | "h" | "cc" | "cpp" | "hpp" | "rb" | "php" | "sh" | "toml" | "yaml"
        | "yml" | "xml" | "sql" | "css" | "scss" | "ini" | "cfg" | "conf" | "env" | "diff"
        | "patch" => "text/plain",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceTranscribeParams {
    /// A WAV recording from `upload.finish`.
    pub attachment_id: String,
    /// Language hint such as "en"; the model detects it when absent.
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceTranscribeResult {
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceStreamBeginParams {
    /// Rate of the audio the client will send, in Hz.
    pub sample_rate: u32,
    /// Language hint such as "en"; the model detects it when absent.
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceStreamBeginResult {
    pub stream_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceStreamAppendParams {
    pub stream_id: String,
    /// Mono 16-bit little-endian PCM at the stream's rate, standard base64.
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceStreamFinishParams {
    pub stream_id: String,
    /// The last audio, as in `voice.stream_append`.
    #[serde(default)]
    pub data: Option<String>,
    /// Throw the stream away; the result's text is empty.
    #[serde(default)]
    pub cancel: bool,
}

/// `voice.stream_append` and `voice.stream_finish`: everything heard so far
/// (the whole text, not only the new words).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceStreamText {
    pub text: String,
}

/// Largest decoded piece in one `voice.stream_append`.
pub const VOICE_STREAM_CHUNK_BYTES: usize = 4 * 1024 * 1024;

/// The local speech model, as clients show it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct VoiceStatus {
    /// e.g. "Parakeet Ultra and NVIDIA Nemotron".
    pub model: String,
    /// Download size, for the "download?" prompt.
    pub download_bytes: u64,
    /// Installed and usable.
    pub ready: bool,
    /// Takes live dictation (`voice.stream_*`). Hosts before it leave this out.
    #[serde(default)]
    pub streaming: bool,
    /// Present while downloading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<VoiceProgress>,
    /// Why the last download or load failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceProgress {
    pub received: u64,
    pub total: u64,
}

