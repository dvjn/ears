//! Kotlin-facing API of ears-core.
//!
//! Every call is plain and blocking; Kotlin makes them from background threads.
//! The core's own work (voice detection, the live preview) runs on one shared
//! tokio runtime owned here.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ears_core::{ApiConfig, Device, Event, EventSink, FinalTranscript, Recording, Session};

uniffi::setup_scaffolding!();

#[cfg(target_os = "android")]
mod logcat;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        #[cfg(target_os = "android")]
        logcat::forward_stderr();
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

/// The speech model that runs on this device, shared by every dictation.
fn device() -> &'static Device {
    static DEVICE: OnceLock<Device> = OnceLock::new();
    DEVICE.get_or_init(Device::default)
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum EarsError {
    #[error("{0}")]
    Failed(String),
}

/// What transcribes.
#[derive(uniffi::Enum)]
pub enum Source {
    Server {
        base_url: String,
        api_key: String,
        model: String,
        /// `None` lets the model detect it.
        language: Option<String>,
        /// Use ears-stt's streaming websocket for the live preview.
        streaming: bool,
    },
    /// The model kept under `data_dir`; see [`prepare_device`].
    Device { data_dir: String },
}

#[derive(uniffi::Record)]
pub struct ServerInfo {
    pub models: Vec<String>,
    /// The live preview can stream.
    pub streaming: bool,
}

/// How a dictation ended.
#[derive(uniffi::Enum)]
pub enum Transcript {
    Text { text: String },
    NoSpeech,
    NoText,
    Failed { message: String },
}

/// Implemented in Kotlin. Called from background threads.
#[uniffi::export(with_foreign)]
pub trait DictationEvents: Send + Sync {
    /// Everything transcribed so far.
    fn commit(&self, text: String);
    /// The volatile tail after the committed text; empty clears it.
    fn partial(&self, text: String);
    /// RMS of the latest ~30 ms of audio.
    fn level(&self, rms: f32);
    fn error(&self, message: String);
}

struct Events(Arc<dyn DictationEvents>);

impl EventSink for Events {
    fn emit(&self, event: Event) {
        match event {
            Event::LiveCommit(text) => self.0.commit(text),
            Event::LivePartial(text) => self.0.partial(text),
            Event::MicLevel(rms) => self.0.level(rms),
            Event::LiveError(message) => self.0.error(message),
            // Kotlin watches the microphone itself; the rest come from the
            // desktop engine.
            _ => {}
        }
    }
}

/// One dictation: push microphone audio in, get text out.
#[derive(uniffi::Object)]
pub struct Dictation {
    config: ApiConfig,
    session: Mutex<Option<Session>>,
    /// Kept in memory while transcribing it has failed, for [`Dictation::retry`].
    recording: Mutex<Option<Recording>>,
}

impl Dictation {
    fn transcribe(&self, recording: Recording, config: Result<ApiConfig, EarsError>) -> Transcript {
        let result = config
            .map_err(|e| e.to_string())
            .and_then(|config| runtime().block_on(recording.transcribe(&config)));
        match result {
            Ok(FinalTranscript::Text(text)) => Transcript::Text { text },
            Ok(FinalTranscript::NoSpeech) => Transcript::NoSpeech,
            Ok(FinalTranscript::NoText) => Transcript::NoText,
            Ok(FinalTranscript::Error(message)) | Err(message) => {
                *self.recording.lock().unwrap() = Some(recording);
                Transcript::Failed { message }
            }
        }
    }
}

/// The core's settings for `source`. Loads the speech model when it is used.
fn config(source: Source) -> Result<ApiConfig, EarsError> {
    Ok(match source {
        Source::Server {
            base_url,
            api_key,
            model,
            language,
            streaming,
        } => ApiConfig {
            api_key,
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            model,
            language,
            stream: streaming,
            input_device: None,
            device: None,
        },
        Source::Device { data_dir } => ApiConfig {
            api_key: String::new(),
            base_url: String::new(),
            model: String::new(),
            language: None,
            stream: false,
            input_device: None,
            device: Some(
                runtime()
                    .block_on(device().load(Some(Path::new(&data_dir))))
                    .map_err(EarsError::Failed)?,
            ),
        },
    })
}

#[uniffi::export]
impl Dictation {
    /// Start a session for mono 16-bit audio at `sample_rate`. Loads the
    /// speech model first when it runs on this device.
    #[uniffi::constructor]
    pub fn start(
        source: Source,
        sample_rate: u32,
        events: Arc<dyn DictationEvents>,
    ) -> Result<Arc<Dictation>, EarsError> {
        let config = config(source)?;
        let _guard = runtime().enter();
        let session = Session::start(config.clone(), sample_rate, Arc::new(Events(events)));
        Ok(Arc::new(Dictation {
            config,
            session: Mutex::new(Some(session)),
            recording: Mutex::new(None),
        }))
    }

    /// Little-endian signed 16-bit mono samples, as `AudioRecord` produces.
    pub fn push_pcm16(&self, pcm: Vec<u8>) {
        if let Some(session) = &*self.session.lock().unwrap() {
            session.push(samples(&pcm));
        }
    }

    /// Speech has been heard and nothing voiced for `ms`.
    pub fn silent_for(&self, ms: u64) -> bool {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.silent_for(Duration::from_millis(ms)))
    }

    /// Stop the session and return the final transcript. Blocks while the last
    /// utterances and the final pass finish. Only the first call returns text.
    pub fn finish(&self) -> Transcript {
        let Some(session) = self.session.lock().unwrap().take() else {
            return Transcript::Failed {
                message: "already finished".into(),
            };
        };
        let recording = runtime().block_on(session.end());
        self.transcribe(recording, Ok(self.config.clone()))
    }

    /// Transcribe the recording again after it failed, with `source`.
    pub fn retry(&self, source: Source) -> Transcript {
        let Some(recording) = self.recording.lock().unwrap().take() else {
            return Transcript::Failed {
                message: "nothing to try again".into(),
            };
        };
        self.transcribe(recording, config(source))
    }
}

fn samples(pcm16: &[u8]) -> Vec<f32> {
    let (pairs, _) = pcm16.as_chunks::<2>();
    pairs
        .iter()
        .map(|b| i16::from_le_bytes(*b) as f32 / 32768.0)
        .collect()
}

/// Get the speech model ready to run on this device: download it into
/// `data_dir` the first time, check it, and load it.
#[uniffi::export]
pub fn prepare_device(data_dir: String) -> Result<(), EarsError> {
    runtime()
        .block_on(device().prepare(Some(Path::new(&data_dir))))
        .map_err(EarsError::Failed)
}

/// Free the memory the speech model takes; the next dictation loads it again.
#[uniffi::export]
pub fn unload_device() {
    device().unload();
}

/// Check that a server is reachable and authorized, see what it is, and list
/// its speech models.
#[uniffi::export]
pub fn check_server(base_url: String, api_key: String) -> Result<ServerInfo, EarsError> {
    let status = runtime()
        .block_on(ears_core::providers::check(
            ears_core::Role::Stt,
            base_url.trim(),
            &api_key,
        ))
        .map_err(EarsError::Failed)?;
    Ok(ServerInfo {
        models: status.models,
        streaming: status.streaming,
    })
}

#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm16_becomes_samples() {
        assert_eq!(samples(&[0, 0, 0, 0x80, 0, 0x40, 7]), [0.0, -1.0, 0.5]);
    }

    struct Quiet;
    impl DictationEvents for Quiet {
        fn commit(&self, _: String) {}
        fn partial(&self, _: String) {}
        fn level(&self, _: f32) {}
        fn error(&self, _: String) {}
    }

    #[test]
    fn silence_ends_as_no_speech() {
        let source = Source::Server {
            base_url: "http://127.0.0.1:9/v1".into(),
            api_key: String::new(),
            model: String::new(),
            language: None,
            streaming: false,
        };
        let dictation = Dictation::start(source, 16000, Arc::new(Quiet)).unwrap();
        dictation.push_pcm16(vec![0; 32000]);
        assert!(!dictation.silent_for(0));
        assert!(matches!(dictation.finish(), Transcript::NoSpeech));
        assert!(matches!(dictation.finish(), Transcript::Failed { .. }));
    }

    #[test]
    fn a_missing_model_is_reported() {
        let source = Source::Device {
            data_dir: "/nonexistent".into(),
        };
        assert!(Dictation::start(source, 16000, Arc::new(Quiet)).is_err());
    }
}
