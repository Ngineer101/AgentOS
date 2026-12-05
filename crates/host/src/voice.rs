//! Voice input: local speech-to-text models on the host.
//!
//! Two models, as exported to ONNX by sherpa-onnx, run on the CPU in this
//! process:
//!
//! - [`MODEL`], NVIDIA's Nemotron 3.5 ASR (0.6B, streaming, multilingual), writes the
//!   words while you talk. A streaming model hears each word once, with
//!   half a second of what follows, so it gets words wrong; it also hears
//!   quiet audio badly, so its audio is levelled first
//!   ([`crate::voice_level`]).
//! - [`FINAL_MODEL`], Parakeet Ultra (Moondream's further training of
//!   NVIDIA's Parakeet TDT 0.6B v3; 25 European languages), listens to the
//!   whole recording again when you stop, and its text is the one you keep.
//!   Hearing the sentence whole it makes well under half the mistakes, and
//!   it does not mind a quiet microphone. Where it can't help
//!   (a language it doesn't know, or it isn't downloaded yet) the live
//!   model's text stands.
//!
//! Both are downloaded once, when a user first asks for voice input, into
//! `<data>/models/` (about 960 MB together, each checked against a pinned
//! SHA-256). The desktop and paired phones either stream audio while you
//! talk (the text so far comes back with each piece) or send a finished
//! recording (WAV) as an upload; nothing leaves the machine.

use crate::bus::{Bus, BusMsg};
use crate::voice_level::Leveler;
use agenthost_proto::jsonrpc::{codes, RpcError};
use agenthost_proto::*;
use anyhow::{anyhow, bail, Context, Result};
use sha2::Digest;
use std::io::{Read, Write};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct ModelSpec {
    pub name: &'static str,
    /// Folder under `<data>/models`.
    pub dir: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
    pub encoder: &'static str,
    pub decoder: &'static str,
    pub joiner: &'static str,
    pub tokens: &'static str,
}

impl ModelSpec {
    fn files(&self) -> [&'static str; 4] {
        [self.encoder, self.decoder, self.joiner, self.tokens]
    }
}

/// Writes the words while you talk.
pub const MODEL: ModelSpec = ModelSpec {
    name: "NVIDIA Nemotron 3.5 ASR",
    dir: "nemotron-3.5-asr-streaming-0.6b-560ms-int8",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11.tar.bz2",
    sha256: "c6bf5e0df765f9d5b43bc9e0536d4b4b3e7d40bdf5ecf13e45f134c51c05ae3a",
    bytes: 475_271_763,
    encoder: "encoder.int8.onnx",
    decoder: "decoder.int8.onnx",
    joiner: "joiner.int8.onnx",
    tokens: "tokens.txt",
};

/// Listens to a finished dictation again; see the module's notes.
pub const FINAL_MODEL: ModelSpec = ModelSpec {
    name: "Parakeet Ultra",
    dir: "nemo-parakeet-tdt-0.6b-ultra-int8",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-ultra-int8.tar.bz2",
    sha256: "d216b71d7f628b3f2f2a20ee7ead39ff0b075984959eb4bf6ddf8dc8da737c09",
    bytes: FINAL_BYTES,
    encoder: "encoder.int8.onnx",
    decoder: "decoder.int8.onnx",
    joiner: "joiner.int8.onnx",
    tokens: "tokens.txt",
};

/// Languages [`FINAL_MODEL`] knows. A dictation in another keeps the live model's text.
const FINAL_LANGUAGES: [&str; 25] = [
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt", "pl", "pt", "ro",
    "sk", "sl", "es", "sv", "ru", "uk",
];

const FINAL_BYTES: u64 = 487_134_290;
/// Longest stretch [`FINAL_MODEL`] hears in one go.
const FINAL_PIECE_SECONDS: f32 = 30.0;

/// Longest recording accepted.
const MAX_SECONDS: f32 = 10.0 * 60.0;
/// Live streams open at once, across all connections.
const MAX_STREAMS: usize = 8;
/// A live stream nobody fed for this long is dropped.
const STREAM_IDLE: Duration = Duration::from_secs(60);

/// Loaded models nobody has used for this long are let go (well over a
/// gigabyte of memory between them); the next dictation loads them again,
/// which takes a few seconds.
const MODELS_IDLE: Duration = Duration::from_secs(15 * 60);

/// One live dictation.
struct Live {
    stream: engine::Live,
    leveler: Leveler,
    /// Everything heard, as it came, for the second listen.
    audio: Vec<f32>,
    language: Option<String>,
    rate: u32,
    /// Samples received so far.
    samples: u64,
    touched: Instant,
}

#[derive(Default)]
struct State {
    progress: Option<VoiceProgress>,
    error: Option<String>,
}

pub struct Voice {
    models_dir: PathBuf,
    bus: Bus,
    http: reqwest::Client,
    state: Mutex<State>,
    /// Loaded on first use, kept while voice input is in use ([`MODELS_IDLE`]).
    engine: Mutex<Option<Arc<engine::Engine>>>,
    final_engine: Mutex<Option<Arc<engine::Final>>>,
    /// Live dictations by stream id.
    live: Mutex<HashMap<String, Arc<Mutex<Live>>>>,
    /// When voice input was last used, and whether something is waiting to
    /// let the models go.
    used: Mutex<Instant>,
    watching: std::sync::atomic::AtomicBool,
}

impl Voice {
    pub fn new(data_dir: &Path, bus: Bus) -> Arc<Voice> {
        Arc::new(Voice {
            models_dir: data_dir.join("models"),
            bus,
            http: reqwest::Client::builder()
                .user_agent(concat!("agenthost/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(std::time::Duration::from_secs(20))
                .build()
                .expect("http client"),
            state: Mutex::new(State::default()),
            engine: Mutex::new(None),
            final_engine: Mutex::new(None),
            live: Mutex::new(HashMap::new()),
            used: Mutex::new(Instant::now()),
            watching: Default::default(),
        })
    }

    pub fn model_dir(&self) -> PathBuf {
        self.dir_of(&MODEL)
    }

    pub fn dir_of(&self, m: &ModelSpec) -> PathBuf {
        self.models_dir.join(m.dir)
    }

    fn has(&self, m: &ModelSpec) -> bool {
        let d = self.dir_of(m);
        m.files().iter().all(|f| d.join(f).is_file())
    }

    /// Voice input works: the live model is here. The second listen needs
    /// [`FINAL_MODEL`] too, which hosts set up before it existed fetch the
    /// next time voice input is used.
    fn installed(&self) -> bool {
        self.has(&MODEL)
    }

    fn missing(&self) -> Vec<&'static ModelSpec> {
        [&MODEL, &FINAL_MODEL].into_iter().filter(|m| !self.has(m)).collect()
    }

    pub fn status(&self) -> VoiceStatus {
        let st = self.state.lock().unwrap();
        let error = if !engine::AVAILABLE {
            Some("this build of agenthostd has no voice support".into())
        } else {
            st.error.clone()
        };
        VoiceStatus {
            model: "Parakeet Ultra and NVIDIA Nemotron".into(),
            download_bytes: MODEL.bytes + FINAL_MODEL.bytes,
            ready: engine::AVAILABLE && self.installed(),
            streaming: engine::AVAILABLE,
            progress: st.progress.clone(),
            error,
        }
    }

    fn publish(&self) {
        self.bus.publish(BusMsg::VoiceChanged(self.status()));
    }

    /// Start downloading the models that are missing, unless they are already coming.
    pub fn download(self: &Arc<Self>) -> VoiceStatus {
        let missing = self.missing();
        if !engine::AVAILABLE || missing.is_empty() {
            return self.status();
        }
        let total: u64 = missing.iter().map(|m| m.bytes).sum();
        {
            let mut st = self.state.lock().unwrap();
            if st.progress.is_some() {
                drop(st);
                return self.status();
            }
            st.progress = Some(VoiceProgress { received: 0, total });
            st.error = None;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let mut r = Ok(());
            let mut before = 0;
            for m in missing {
                r = me.fetch(m, before, total).await.with_context(|| m.name);
                if r.is_err() {
                    break;
                }
                tracing::info!(model = m.name, "voice model installed");
                before += m.bytes;
            }
            {
                let mut st = me.state.lock().unwrap();
                st.progress = None;
                if let Err(e) = &r {
                    st.error = Some(format!("download failed: {e:#}"));
                }
            }
            if let Err(e) = r {
                tracing::warn!("voice model download failed: {e:#}");
            }
            me.publish();
        });
        self.publish();
        self.status()
    }

    /// Download and unpack one model. `before` of `total` bytes came with the models before it.
    async fn fetch(&self, m: &'static ModelSpec, before: u64, total: u64) -> Result<()> {
        crate::config::create_private_dir(&self.models_dir)?;
        let archive = self.models_dir.join(format!(".{}.tar.bz2.part", m.dir));
        let mut resp = self
            .http
            .get(m.url)
            .send()
            .await?
            .error_for_status()
            .context("model download")?;
        let mut file = std::fs::File::create(&archive)?;
        let mut hash = sha2::Sha256::new();
        let mut received = 0u64;
        let mut last_pct = 0;
        while let Some(chunk) = resp.chunk().await? {
            file.write_all(&chunk)?;
            hash.update(&chunk);
            received += chunk.len() as u64;
            if received > m.bytes + 1024 * 1024 {
                bail!("the download is larger than expected");
            }
            let so_far = (before + received).min(total);
            let pct = so_far * 100 / total.max(1);
            if pct != last_pct {
                last_pct = pct;
                self.state.lock().unwrap().progress = Some(VoiceProgress { received: so_far, total });
                self.publish();
            }
        }
        file.sync_all()?;
        drop(file);
        let got = hex::encode(hash.finalize());
        if got != m.sha256 {
            let _ = std::fs::remove_file(&archive);
            bail!("checksum mismatch (got {got})");
        }
        let target = self.dir_of(m);
        let staging = self.models_dir.join(format!(".{}.extract", m.dir));
        let (a, s) = (archive.clone(), staging.clone());
        tokio::task::spawn_blocking(move || extract(m, &a, &s))
            .await
            .map_err(|e| anyhow!("{e}"))??;
        let _ = std::fs::remove_file(&archive);
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&staging, &target)?;
        Ok(())
    }

    /// Transcribe a WAV file. Runs on a blocking thread; one at a time.
    pub async fn transcribe(
        self: &Arc<Self>,
        wav: &Path,
        language: Option<String>,
    ) -> Result<String, RpcError> {
        self.usable()?;
        let me = self.clone();
        let wav = wav.to_path_buf();
        self.prepare_second_listen();
        tokio::task::spawn_blocking(move || -> Result<String> {
            let (rate, samples) = read_wav(&wav)?;
            let engine = me.engine()?;
            let mut levelled = samples.clone();
            Leveler::new(rate).level(&mut levelled);
            let heard = engine.transcribe(rate, &levelled, language.as_deref())?;
            Ok(me.listen_again(heard, rate, &samples, language.as_deref()))
        })
        .await
        .map_err(|e| RpcError::internal(e.to_string()))?
        .map_err(|e| RpcError::invalid_params(format!("could not transcribe: {e:#}")))
    }

    fn usable(&self) -> Result<(), RpcError> {
        if !engine::AVAILABLE {
            return Err(RpcError::new(
                codes::UNAVAILABLE,
                "this build of agenthostd has no voice support",
            ));
        }
        if !self.installed() {
            return Err(RpcError::new(
                codes::UNAVAILABLE,
                "the voice model is not installed",
            )
            .with_data(serde_json::json!({"needs_download": true})));
        }
        Ok(())
    }

    /// Open a live dictation. Loads the model the first time (a second or two).
    pub async fn stream_begin(self: &Arc<Self>, p: VoiceStreamBeginParams) -> Result<String, RpcError> {
        self.usable()?;
        if !(8000..=192_000).contains(&p.sample_rate) {
            return Err(RpcError::invalid_params("sample_rate must be 8000 to 192000 Hz"));
        }
        {
            let mut live = self.live.lock().unwrap();
            live.retain(live_stream_in_use);
            if live.len() >= MAX_STREAMS {
                return Err(RpcError::new(codes::UNAVAILABLE, "too many dictations at once; try again in a moment"));
            }
        }
        self.prepare_second_listen();
        let me = self.clone();
        let language = p.language.clone();
        let stream = tokio::task::spawn_blocking(move || -> Result<engine::Live> {
            let engine = me.engine()?;
            Ok(engine.live(p.language.as_deref()))
        })
        .await
        .map_err(|e| RpcError::internal(e.to_string()))?
        .map_err(|e| RpcError::internal(format!("{e:#}")))?;
        let id = format!("vs_{}", uuid::Uuid::new_v4().simple());
        let l = Live {
            stream,
            leveler: Leveler::new(p.sample_rate),
            audio: vec![],
            language,
            rate: p.sample_rate,
            samples: 0,
            touched: Instant::now(),
        };
        self.live.lock().unwrap().insert(id.clone(), Arc::new(Mutex::new(l)));
        Ok(id)
    }

    fn stream(&self, id: &str) -> Result<Arc<Mutex<Live>>, RpcError> {
        self.live
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::invalid_params("no such voice stream (it may have been idle too long)"))
    }

    /// Feed a live dictation; returns the text so far.
    pub async fn stream_append(self: &Arc<Self>, p: VoiceStreamAppendParams) -> Result<String, RpcError> {
        let l = self.stream(&p.stream_id)?;
        let pcm = decode_pcm(&p.data)?;
        let r = self.feed(l, pcm, false).await;
        if r.is_err() {
            self.live.lock().unwrap().remove(&p.stream_id);
        }
        r
    }

    /// End a live dictation; returns the final text (empty when cancelled).
    pub async fn stream_finish(self: &Arc<Self>, p: VoiceStreamFinishParams) -> Result<String, RpcError> {
        let l = self
            .live
            .lock()
            .unwrap()
            .remove(&p.stream_id)
            .ok_or_else(|| RpcError::invalid_params("no such voice stream (it may have been idle too long)"))?;
        if p.cancel {
            return Ok(String::new());
        }
        let pcm = match &p.data {
            Some(d) => decode_pcm(d)?,
            None => vec![],
        };
        self.feed(l, pcm, true).await
    }

    /// Add audio to a live stream on a blocking thread; the text so far, or
    /// at the end the text to keep.
    async fn feed(self: &Arc<Self>, l: Arc<Mutex<Live>>, pcm: Vec<f32>, last: bool) -> Result<String, RpcError> {
        self.touch();
        let me = self.clone();
        tokio::task::spawn_blocking(move || -> Result<String, RpcError> {
            let mut l = l.lock().unwrap();
            l.samples += pcm.len() as u64;
            l.touched = Instant::now();
            if l.samples as f32 / l.rate as f32 > MAX_SECONDS {
                return Err(RpcError::invalid_params(format!(
                    "the dictation is longer than {} minutes",
                    MAX_SECONDS as u32 / 60
                )));
            }
            let rate = l.rate;
            l.audio.extend_from_slice(&pcm);
            let mut levelled = pcm;
            l.leveler.level(&mut levelled);
            let r = if last { l.stream.finish(rate, &levelled) } else { l.stream.feed(rate, &levelled) };
            let heard = r.map_err(|e| RpcError::internal(format!("could not transcribe: {e:#}")))?;
            if !last {
                return Ok(heard);
            }
            let audio = std::mem::take(&mut l.audio);
            Ok(me.listen_again(heard, rate, &audio, l.language.as_deref()))
        })
        .await
        .map_err(|e| RpcError::internal(e.to_string()))?
    }

    /// Voice input is in use. The first time, start a watch that lets the
    /// loaded models go once it has not been for [`MODELS_IDLE`].
    fn touch(self: &Arc<Self>) {
        use std::sync::atomic::Ordering;
        *self.used.lock().unwrap() = Instant::now();
        if self.watching.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(MODELS_IDLE / 15).await;
                let Some(me) = me.upgrade() else { return };
                if me.unload_if_idle(MODELS_IDLE) {
                    me.watching.store(false, Ordering::SeqCst);
                    return;
                }
            }
        });
    }

    /// Let the loaded models go if voice input has not been used for `idle`
    /// and no dictation is open; whether they are gone.
    fn unload_if_idle(&self, idle: Duration) -> bool {
        self.live.lock().unwrap().retain(live_stream_in_use);
        if self.used.lock().unwrap().elapsed() < idle || !self.live.lock().unwrap().is_empty() {
            return false;
        }
        let a = self.engine.lock().unwrap().take();
        let b = self.final_engine.lock().unwrap().take();
        if a.is_some() || b.is_some() {
            drop((a, b));
            // The models were a gigabyte or two: hand what the allocator
            // kept of it back to the computer.
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            // SAFETY: malloc_trim only releases free memory; it is safe to call at any time.
            unsafe {
                libc::malloc_trim(0);
            }
            tracing::info!("voice models unloaded: not used for a while");
        }
        true
    }

    /// Voice input is being used: fetch [`FINAL_MODEL`] if this host was set
    /// up before it existed, and have it loaded by the time the talking stops.
    fn prepare_second_listen(self: &Arc<Self>) {
        self.touch();
        if !self.has(&FINAL_MODEL) {
            self.download();
            return;
        }
        if self.final_engine.lock().unwrap().is_some() {
            return;
        }
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = me.final_engine() {
                tracing::warn!("voice: {e:#}");
            }
        });
    }

    /// The text to keep for a finished recording: [`FINAL_MODEL`]'s, from
    /// hearing all of it at once, or `heard` (the live model's) where that
    /// model can't help.
    fn listen_again(&self, heard: String, rate: u32, samples: &[f32], language: Option<&str>) -> String {
        if !self.has(&FINAL_MODEL) || !second_listen_knows(&heard, language) {
            return heard;
        }
        let t = Instant::now();
        let again = self.final_engine().and_then(|e| e.transcribe(rate, samples));
        match again {
            Ok(text) if !text.is_empty() => {
                tracing::debug!(
                    ms = t.elapsed().as_millis() as u64,
                    seconds = samples.len() as f32 / rate as f32,
                    changed = text != heard,
                    "voice: second listen"
                );
                text
            }
            Ok(_) => heard,
            Err(e) => {
                tracing::warn!("voice: second listen failed: {e:#}");
                heard
            }
        }
    }

    fn final_engine(&self) -> Result<Arc<engine::Final>> {
        let mut slot = self.final_engine.lock().unwrap();
        if let Some(e) = slot.as_ref() {
            return Ok(e.clone());
        }
        let e = Arc::new(engine::Final::load(&self.dir_of(&FINAL_MODEL))?);
        *slot = Some(e.clone());
        Ok(e)
    }

    fn engine(&self) -> Result<Arc<engine::Engine>> {
        let mut slot = self.engine.lock().unwrap();
        if let Some(e) = slot.as_ref() {
            return Ok(e.clone());
        }
        let d = self.model_dir();
        let e = Arc::new(engine::Engine::load(&d)?);
        *slot = Some(e.clone());
        Ok(e)
    }
}

/// Mono 16-bit little-endian PCM from base64, as floats.
fn decode_pcm(b64: &str) -> Result<Vec<f32>, RpcError> {
    use base64::Engine as _;
    if b64.len() > VOICE_STREAM_CHUNK_BYTES / 3 * 4 + 4 {
        return Err(RpcError::invalid_params("audio piece too large"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| RpcError::invalid_params("audio is not valid base64"))?;
    Ok(bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
        .collect())
}

/// Whether a live stream is still fed. One busy decoding is in use; don't wait for it.
fn live_stream_in_use(_: &String, l: &mut Arc<Mutex<Live>>) -> bool {
    match l.try_lock() {
        Ok(l) => l.touched.elapsed() < STREAM_IDLE,
        Err(std::sync::TryLockError::WouldBlock) => true,
        Err(std::sync::TryLockError::Poisoned(_)) => false,
    }
}

/// Whether [`FINAL_MODEL`] can hear this dictation: `language` is one of its
/// own (when given), and the live model heard nothing written in a script it
/// can't write (it knows Latin, Cyrillic and Greek; Vietnamese is Latin but
/// not one of its languages, and is told by its letters).
fn second_listen_knows(heard: &str, language: Option<&str>) -> bool {
    if let Some(l) = language.filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("auto")) {
        let l = l.split(['-', '_']).next().unwrap_or(l).to_ascii_lowercase();
        if !FINAL_LANGUAGES.contains(&l.as_str()) {
            return false;
        }
    }
    // Up to U+052F: Latin with its European extensions, Greek, Cyrillic.
    !heard.chars().any(|c| c.is_alphabetic() && c as u32 > 0x052F)
}

/// Where to cut a long recording for the second listen: pieces of at most
/// `longest` seconds, each cut in the quietest moment of its last third, so
/// a cut falls in a pause and not in a word.
fn pieces(samples: &[f32], rate: u32, longest: f32) -> Vec<&[f32]> {
    let max = (rate as f32 * longest) as usize;
    let win = (rate as usize / 5).max(1);
    let mut out = vec![];
    let mut rest = samples;
    while rest.len() > max {
        let from = max - max / 3;
        let mut best = (f32::MAX, max);
        let mut i = from;
        while i + win <= max {
            let e: f32 = rest[i..i + win].iter().map(|s| s * s).sum();
            if e < best.0 {
                best = (e, i + win / 2);
            }
            i += win / 2;
        }
        let (a, b) = rest.split_at(best.1);
        out.push(a);
        rest = b;
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// Unpack only the model's four files, flat, into `dest`.
fn extract(m: &ModelSpec, archive: &Path, dest: &Path) -> Result<()> {
    let _ = std::fs::remove_dir_all(dest);
    crate::config::create_private_dir(dest)?;
    let wanted = m.files();
    let f = std::fs::File::open(archive)?;
    let mut tar = tar::Archive::new(bzip2::read::BzDecoder::new(std::io::BufReader::new(f)));
    let mut found = 0;
    for entry in tar.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?.into_owned();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // Only the top folder's files (not test_wavs/), by exact name.
        if path.components().count() > 2 || !wanted.contains(&name) {
            continue;
        }
        let mut out = std::fs::File::create(dest.join(name))?;
        std::io::copy(&mut entry, &mut out)?;
        out.sync_all()?;
        found += 1;
    }
    if found != wanted.len() {
        bail!("the archive is missing model files");
    }
    Ok(())
}

/// Mono f32 samples from a PCM or float WAV, any rate.
pub fn read_wav(path: &Path) -> Result<(u32, Vec<f32>)> {
    let mut bytes = vec![];
    std::fs::File::open(path)?.read_to_end(&mut bytes)?;
    let mut r = hound::WavReader::new(std::io::Cursor::new(bytes)).context("not a WAV file")?;
    let spec = r.spec();
    if spec.channels == 0 || spec.sample_rate < 8000 {
        bail!("unsupported WAV format");
    }
    let n = r.duration() as f32 / spec.sample_rate as f32;
    if n > MAX_SECONDS {
        bail!("the recording is longer than {} minutes", MAX_SECONDS as u32 / 60);
    }
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()?
        }
    };
    let ch = spec.channels as usize;
    let mono = if ch == 1 {
        interleaved
    } else {
        interleaved
            .chunks(ch)
            .map(|f| f.iter().sum::<f32>() / ch as f32)
            .collect()
    };
    Ok((spec.sample_rate, mono))
}

#[cfg(feature = "voice")]
mod engine {
    use super::MODEL;
    use anyhow::{anyhow, Result};
    use std::path::Path;
    use std::sync::Arc;

    pub const AVAILABLE: bool = true;

    pub struct Engine {
        rec: sherpa_onnx::OnlineRecognizer,
        lock: std::sync::Mutex<()>,
    }

    impl Engine {
        pub fn load(dir: &Path) -> Result<Engine> {
            let f = |n: &str| Some(dir.join(n).to_string_lossy().into_owned());
            let mut c = sherpa_onnx::OnlineRecognizerConfig::default();
            c.model_config.transducer.encoder = f(MODEL.encoder);
            c.model_config.transducer.decoder = f(MODEL.decoder);
            c.model_config.transducer.joiner = f(MODEL.joiner);
            c.model_config.tokens = f(MODEL.tokens);
            c.model_config.num_threads = threads();
            let t = std::time::Instant::now();
            let rec = sherpa_onnx::OnlineRecognizer::create(&c)
                .ok_or_else(|| anyhow!("could not load the voice model"))?;
            tracing::info!(ms = t.elapsed().as_millis() as u64, "voice model loaded");
            Ok(Engine {
                rec,
                lock: std::sync::Mutex::new(()),
            })
        }

        pub fn transcribe(self: &Arc<Self>, rate: u32, samples: &[f32], language: Option<&str>) -> Result<String> {
            self.live(language).finish(rate, samples)
        }

        /// A stream to feed audio as it is recorded.
        pub fn live(self: &Arc<Self>, language: Option<&str>) -> Live {
            let s = self.rec.create_stream();
            if let Some(l) = language.filter(|l| l.len() <= 8 && l.chars().all(|c| c.is_ascii_alphabetic() || c == '-')) {
                s.set_option("language", l);
            }
            Live { s, engine: self.clone() }
        }
    }

    /// [`super::FINAL_MODEL`], for a whole recording at once.
    pub struct Final {
        rec: sherpa_onnx::OfflineRecognizer,
        lock: std::sync::Mutex<()>,
    }

    impl Final {
        pub fn load(dir: &Path) -> Result<Final> {
            let m = &super::FINAL_MODEL;
            let f = |n: &str| Some(dir.join(n).to_string_lossy().into_owned());
            let mut c = sherpa_onnx::OfflineRecognizerConfig::default();
            c.model_config.transducer.encoder = f(m.encoder);
            c.model_config.transducer.decoder = f(m.decoder);
            c.model_config.transducer.joiner = f(m.joiner);
            c.model_config.tokens = f(m.tokens);
            c.model_config.model_type = Some("nemo_transducer".into());
            c.model_config.num_threads = threads();
            let t = std::time::Instant::now();
            let rec = sherpa_onnx::OfflineRecognizer::create(&c)
                .ok_or_else(|| anyhow!("could not load the second voice model"))?;
            tracing::info!(ms = t.elapsed().as_millis() as u64, "second voice model loaded");
            Ok(Final { rec, lock: std::sync::Mutex::new(()) })
        }

        /// The text of a whole recording. A long one is heard in pieces cut at pauses.
        pub fn transcribe(&self, rate: u32, samples: &[f32]) -> Result<String> {
            let _one = self.lock.lock().unwrap();
            let mut out = String::new();
            for piece in super::pieces(samples, rate, super::FINAL_PIECE_SECONDS) {
                let s = self.rec.create_stream();
                s.accept_waveform(rate as i32, piece);
                self.rec.decode(&s);
                let text = s.get_result().map(|r| r.text).unwrap_or_default();
                let text = text.trim();
                if !text.is_empty() {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(text);
                }
            }
            Ok(out)
        }
    }

    fn threads() -> i32 {
        std::thread::available_parallelism().map(|n| n.get().clamp(1, 8) as i32).unwrap_or(4)
    }

    /// A streaming recognition. The stream is dropped before the engine.
    pub struct Live {
        s: sherpa_onnx::OnlineStream,
        engine: Arc<Engine>,
    }

    impl Live {
        /// Add audio and decode what can be decoded; the text so far.
        pub fn feed(&self, rate: u32, samples: &[f32]) -> Result<String> {
            let e = &self.engine;
            let _one = e.lock.lock().unwrap();
            if !samples.is_empty() {
                self.s.accept_waveform(rate as i32, samples);
            }
            while e.rec.is_ready(&self.s) {
                e.rec.decode(&self.s);
            }
            Ok(self.text())
        }

        /// Add the last audio and end the stream; the final text.
        pub fn finish(&self, rate: u32, samples: &[f32]) -> Result<String> {
            let e = &self.engine;
            let _one = e.lock.lock().unwrap();
            if !samples.is_empty() {
                self.s.accept_waveform(rate as i32, samples);
            }
            // Trailing silence lets the streaming model emit the last words.
            self.s.accept_waveform(rate as i32, &vec![0.0; rate as usize]);
            self.s.input_finished();
            while e.rec.is_ready(&self.s) {
                e.rec.decode(&self.s);
            }
            Ok(self.text())
        }

        fn text(&self) -> String {
            // The model writes two spaces after a full stop.
            let text = self.engine.rec.get_result(&self.s).map(|r| r.text).unwrap_or_default();
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        }
    }
}

#[cfg(not(feature = "voice"))]
mod engine {
    use anyhow::{bail, Result};
    use std::path::Path;

    pub const AVAILABLE: bool = false;

    pub struct Engine;

    impl Engine {
        pub fn load(_: &Path) -> Result<Engine> {
            bail!("no voice support in this build")
        }
        pub fn transcribe(self: &std::sync::Arc<Self>, _: u32, _: &[f32], _: Option<&str>) -> Result<String> {
            bail!("no voice support in this build")
        }
        pub fn live(self: &std::sync::Arc<Self>, _: Option<&str>) -> Live {
            Live
        }
    }

    pub struct Final;

    impl Final {
        pub fn load(_: &Path) -> Result<Final> {
            bail!("no voice support in this build")
        }
        pub fn transcribe(&self, _: u32, _: &[f32]) -> Result<String> {
            bail!("no voice support in this build")
        }
    }

    pub struct Live;

    impl Live {
        pub fn feed(&self, _: u32, _: &[f32]) -> Result<String> {
            bail!("no voice support in this build")
        }
        pub fn finish(&self, _: u32, _: &[f32]) -> Result<String> {
            bail!("no voice support in this build")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_wav_formats() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&p, spec).unwrap();
        for _ in 0..100 {
            w.write_sample(i16::MAX).unwrap();
            w.write_sample(0i16).unwrap();
        }
        w.finalize().unwrap();
        let (rate, s) = read_wav(&p).unwrap();
        assert_eq!(rate, 44100);
        assert_eq!(s.len(), 100);
        assert!((s[0] - 0.5).abs() < 0.01, "{}", s[0]);
        std::fs::write(&p, b"not a wav").unwrap();
        assert!(read_wav(&p).is_err());
    }

    #[test]
    fn the_second_listen_keeps_to_languages_it_knows() {
        assert!(second_listen_knows("Ask not what your country can do for you.", None));
        assert!(second_listen_knows("Alles hat ein Ende, nur die Wurst hat zwei", Some("de")));
        assert!(second_listen_knows("Питай, що твоя країна може зробити", Some("uk-UA")));
        assert!(second_listen_knows("Τι κάνεις;", Some("auto")));
        assert!(second_listen_knows("", None));
        // Told the language, and it isn't one of the model's.
        assert!(!second_listen_knows("", Some("ja")));
        assert!(!second_listen_knows("merhaba", Some("tr")));
        // Not told: by what the live model wrote.
        assert!(!second_listen_knows("不要问你的国家能为你做什么", None));
        assert!(!second_listen_knows("조국이 당신을 위해", None));
        assert!(!second_listen_knows("لا تسأل ماذا يمكنك", None));
        assert!(!second_listen_knows("Hãy hỏi bạn có thể làm gì cho đất nước", None));
    }

    #[test]
    fn long_recordings_are_cut_in_pauses() {
        let rate = 1000;
        // Ten seconds of sound with a pause from 8.0 to 8.5 s, twice over.
        let mut s = vec![0.5f32; 20_000];
        for i in (8_000..8_500).chain(18_000..18_500) {
            s[i] = 0.0;
        }
        let p = pieces(&s, rate, 9.0);
        assert_eq!(p.iter().map(|p| p.len()).sum::<usize>(), s.len());
        assert!(p.iter().all(|p| p.len() <= 9_000));
        // The first cut is inside the first pause.
        assert!((8_000..8_500).contains(&p[0].len()), "{}", p[0].len());
        // Nothing to cut in a short one; nothing at all in an empty one.
        assert_eq!(pieces(&s[..5_000], rate, 9.0).len(), 1);
        assert!(pieces(&[], rate, 9.0).is_empty());
    }

    /// With AGENTHOST_TEST_VOICE_MODEL=<folder with the model files> and
    /// AGENTHOST_TEST_VOICE_WAV=<speech.wav>, transcribe for real.
    #[cfg(feature = "voice")]
    #[test]
    fn transcribes_with_the_real_model() {
        let (Ok(m), Ok(w)) = (
            std::env::var("AGENTHOST_TEST_VOICE_MODEL"),
            std::env::var("AGENTHOST_TEST_VOICE_WAV"),
        ) else {
            eprintln!("skipped: set AGENTHOST_TEST_VOICE_MODEL and AGENTHOST_TEST_VOICE_WAV");
            return;
        };
        let e = engine::Engine::load(Path::new(&m)).unwrap();
        let (rate, s) = read_wav(Path::new(&w)).unwrap();
        let e = Arc::new(e);
        let text = e.transcribe(rate, &s, None).unwrap();
        eprintln!("{text}");
        assert!(!text.is_empty());
        // Live, in 200 ms pieces: words come before the end, and the end matches.
        let live = e.live(None);
        let mut partial = String::new();
        for piece in s.chunks(rate as usize / 5) {
            let t = live.feed(rate, piece).unwrap();
            if partial.is_empty() && !t.is_empty() {
                partial = t;
            }
        }
        assert!(!partial.is_empty(), "no text before the end");
        assert_eq!(live.finish(rate, &[]).unwrap(), text);
    }

    /// The live API as clients call it, with the real model (same variables as above).
    #[cfg(feature = "voice")]
    #[tokio::test(flavor = "multi_thread")]
    async fn streams_live_dictation_with_the_real_model() {
        use base64::Engine as _;
        let (Ok(m), Ok(w)) = (
            std::env::var("AGENTHOST_TEST_VOICE_MODEL"),
            std::env::var("AGENTHOST_TEST_VOICE_WAV"),
        ) else {
            eprintln!("skipped: set AGENTHOST_TEST_VOICE_MODEL and AGENTHOST_TEST_VOICE_WAV");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let v = Voice::new(dir.path(), Bus::new());
        let dest = v.model_dir();
        std::fs::create_dir_all(&dest).unwrap();
        for f in [MODEL.encoder, MODEL.decoder, MODEL.joiner, MODEL.tokens] {
            std::os::unix::fs::symlink(Path::new(&m).join(f), dest.join(f)).unwrap();
        }
        assert!(v.status().ready && v.status().streaming);
        let (rate, s) = read_wav(Path::new(&w)).unwrap();
        let pcm = |s: &[f32]| {
            let b: Vec<u8> = s.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
            base64::engine::general_purpose::STANDARD.encode(b)
        };
        let t = std::time::Instant::now();
        let id = v.stream_begin(VoiceStreamBeginParams { sample_rate: rate, language: None }).await.unwrap();
        eprintln!("begin (loads the model): {} ms", t.elapsed().as_millis());
        let mut first = None;
        let mut slowest = Duration::ZERO;
        for (i, piece) in s.chunks(rate as usize / 5).enumerate() {
            let t = std::time::Instant::now();
            let text = v.stream_append(VoiceStreamAppendParams { stream_id: id.clone(), data: pcm(piece) }).await.unwrap();
            slowest = slowest.max(t.elapsed());
            if first.is_none() && !text.is_empty() {
                first = Some(((i + 1) as f32 * 0.2, text));
            }
        }
        let t = std::time::Instant::now();
        let fin = v.stream_finish(VoiceStreamFinishParams { stream_id: id.clone(), data: None, cancel: false }).await.unwrap();
        let (at, words) = first.expect("no words before the end");
        eprintln!(
            "first words {words:?} after {at:.1} s of {:.1} s; slowest piece {} ms; finish {} ms; final: {fin}",
            s.len() as f32 / rate as f32,
            slowest.as_millis(),
            t.elapsed().as_millis()
        );
        assert!(!fin.is_empty());
        // Finished streams are gone; cancelled ones give nothing back.
        assert!(v.stream_append(VoiceStreamAppendParams { stream_id: id, data: String::new() }).await.is_err());
        let id = v.stream_begin(VoiceStreamBeginParams { sample_rate: rate, language: None }).await.unwrap();
        let r = v.stream_finish(VoiceStreamFinishParams { stream_id: id, data: Some(pcm(&s)), cancel: true }).await.unwrap();
        assert!(r.is_empty());
        assert!(v.live.lock().unwrap().is_empty());
    }

    /// A quiet recording through the live API, with both models: the live
    /// model alone loses words, the text kept is the second listen's. Needs
    /// AGENTHOST_TEST_VOICE_MODEL, AGENTHOST_TEST_VOICE_FINAL_MODEL (folders
    /// with each model's files), AGENTHOST_TEST_VOICE_WAV and
    /// AGENTHOST_TEST_VOICE_TEXT (what is said in it).
    #[cfg(feature = "voice")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_quiet_dictation_is_heard_with_both_models() {
        use base64::Engine as _;
        let var = |n: &str| std::env::var(n).ok();
        let (Some(m), Some(fm), Some(w), Some(said)) = (
            var("AGENTHOST_TEST_VOICE_MODEL"),
            var("AGENTHOST_TEST_VOICE_FINAL_MODEL"),
            var("AGENTHOST_TEST_VOICE_WAV"),
            var("AGENTHOST_TEST_VOICE_TEXT"),
        ) else {
            eprintln!("skipped: set AGENTHOST_TEST_VOICE_MODEL, _FINAL_MODEL, _WAV and _TEXT");
            return;
        };
        let words = |t: &str| -> Vec<String> {
            t.to_lowercase()
                .split(|c: char| !c.is_alphanumeric() && c != '\'')
                .filter(|w| !w.is_empty())
                .map(str::to_string)
                .collect()
        };
        let dir = tempfile::tempdir().unwrap();
        let v = Voice::new(dir.path(), Bus::new());
        let link = |spec: &ModelSpec, from: &str| {
            let dest = v.dir_of(spec);
            std::fs::create_dir_all(&dest).unwrap();
            for f in spec.files() {
                std::os::unix::fs::symlink(Path::new(from).join(f), dest.join(f)).unwrap();
            }
        };
        link(&MODEL, &m);
        let (rate, s) = read_wav(Path::new(&w)).unwrap();
        // 40 dB down: a quiet microphone.
        let quiet: Vec<f32> = s.iter().map(|v| v * 0.01).collect();
        let pcm = |s: &[f32]| {
            let b: Vec<u8> = s.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
            base64::engine::general_purpose::STANDARD.encode(b)
        };
        let dictate = |v: Arc<Voice>, s: Vec<f32>| async move {
            let id = v.stream_begin(VoiceStreamBeginParams { sample_rate: rate, language: None }).await.unwrap();
            let mut live = String::new();
            for piece in s.chunks(rate as usize / 10) {
                live = v.stream_append(VoiceStreamAppendParams { stream_id: id.clone(), data: pcm(piece) }).await.unwrap();
            }
            let t = Instant::now();
            let kept = v.stream_finish(VoiceStreamFinishParams { stream_id: id, data: None, cancel: false }).await.unwrap();
            (live, kept, t.elapsed())
        };
        // The live model alone (as on a host still fetching the second): levelled, so it hears.
        let (live, kept, _) = dictate(v.clone(), quiet.clone()).await;
        eprintln!("live model alone: {kept}");
        assert!(!live.is_empty() && !kept.is_empty());
        // Both.
        link(&FINAL_MODEL, &fm);
        let (live, kept, took) = dictate(v.clone(), quiet).await;
        eprintln!("while talking: {live}\nkept: {kept}\nfinish took {} ms", took.as_millis());
        assert_eq!(words(&kept), words(&said));
        assert!(v.final_engine.lock().unwrap().is_some());
        // In use a moment ago: the models stay. Not used for a while: they go, and come back when wanted.
        assert!(!v.unload_if_idle(Duration::from_secs(3600)));
        assert!(v.engine.lock().unwrap().is_some());
        assert!(v.unload_if_idle(Duration::ZERO));
        assert!(v.engine.lock().unwrap().is_none() && v.final_engine.lock().unwrap().is_none());
        // The recording as an upload gets the same.
        assert_eq!(words(&v.transcribe(Path::new(&w), None).await.unwrap()), words(&said));
    }
}
