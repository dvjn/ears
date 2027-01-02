//! The ears backend, with no UI toolkit in it.
//!
//! [`Engine`] owns the settings, the history and the recording state machine.
//! The app drives it (toggle, switch mic, save settings, ...) and supplies three
//! small seams:
//!
//! - [`EventSink`] receives typed [`Event`]s for the UI (state changes, live
//!   preview text, mic level, errors).
//! - [`Shell`] does what only the desktop shell can: the overlay window, the
//!   tray, the main window, the clipboard and notifications.
//! - [`Store`] keeps the settings and says where the app's data lives.
//!   [`FileStore`] is one in the app's data directory.
//!
//! Typing at the cursor (enigo), the microphone (cpal), screen OCR and the
//! history file need no UI and live here.
//!
//! Without the default `desktop` feature only the dictation itself is here: a
//! [`Session`] takes the audio its caller pushes and reports to an
//! [`EventSink`]. The Android app is built on that (see `ffi/`).
//!
//! The core's async work runs on tokio. Call [`Engine`]'s async methods from
//! within a tokio runtime: they spawn tasks with `tokio::spawn`.

#[cfg(feature = "desktop")]
mod cleanup;
#[cfg(feature = "desktop")]
mod engine;
#[cfg(feature = "desktop")]
mod file_store;
#[cfg(feature = "desktop")]
mod history;
mod http;
mod local;
#[cfg(feature = "desktop")]
pub mod mics;
#[cfg(feature = "desktop")]
mod ocr;
pub mod providers;
mod session;
pub mod settings;
mod stream;
#[cfg(target_os = "android")]
mod tls;
mod transcribe;
#[cfg(feature = "desktop")]
mod typing;

use std::path::PathBuf;

#[cfg(feature = "desktop")]
pub use engine::{Engine, Status};
#[cfg(feature = "desktop")]
pub use file_store::{default_data_dir, FileStore, APP_ID};
pub use http::validate_base_url;
pub use local::Device;
pub use providers::{ProviderStatus, Role};
pub use session::{ApiConfig, FinalTranscript, Recording, Session};
pub use settings::{CaptureMethod, ProviderKind, Server, Settings, DEVICE_ID};

/// What the recording is doing, as the UI shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Recording,
    Transcribing,
    /// The language-model clean-up pass after transcription.
    Cleaning,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Recording => "recording",
            Phase::Transcribing => "transcribing",
            Phase::Cleaning => "cleaning",
        }
    }
}

/// Why a dictation produced no text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptionError {
    /// Nothing was heard, or nothing transcribed.
    NoSpeech,
    /// The server could not transcribe it (or has no URL).
    Failed(String),
}

/// Everything the core tells the UI.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The recording moved to a new phase.
    Phase(Phase),
    /// A new recording is about to show: clear the previous session's text.
    LiveReset,
    /// The microphone sent its first audio: what is said from now on is heard.
    Listening,
    /// Everything the live preview has transcribed so far.
    LiveCommit(String),
    /// The volatile tail after the committed preview text; empty clears it.
    /// "…" while an utterance is being spoken.
    LivePartial(String),
    /// The live preview failed (the final pass may still succeed).
    LiveError(String),
    /// RMS level of the latest ~30 ms of audio, for a level meter.
    MicLevel(f32),
    /// Seconds left before the silence auto-stop, or `None` while not counting.
    SilenceCountdown(Option<u64>),
    /// The final text of a dictation.
    TranscriptionDone(String),
    TranscriptionError(TranscriptionError),
    /// The transcription server needs an API key and has none.
    NoApiKey,
    /// The microphone could not be opened or sent no audio.
    MicFailed(String),
    /// The saved microphone changed (`None` is the system default).
    InputDeviceChanged(Option<String>),
}

/// Where the core reports [`Event`]s. Called from the core's own tasks and
/// threads, so implementations must not block.
pub trait EventSink: Send + Sync + 'static {
    fn emit(&self, event: Event);
}

/// What the desktop shell does for the core. Every call is best-effort and
/// must not block.
pub trait Shell: Send + Sync + 'static {
    /// Show the live overlay (pinned bottom-center where the platform allows).
    fn show_overlay(&self);
    fn hide_overlay(&self);
    /// Bring the main window to the front (after the microphone failed).
    fn show_main_window(&self);
    /// Mark the tray as recording or idle.
    fn set_tray_recording(&self, recording: bool);
    /// Show the latest result in the tray menu.
    fn set_tray_last_result(&self, text: &str);
    fn write_clipboard(&self, text: &str) -> Result<(), String>;
    fn notify(&self, title: &str, body: &str);
}

/// Where the app keeps its settings and data.
pub trait Store: Send + Sync + 'static {
    /// The value stored under `key` in the settings store: `"settings"` for
    /// the current format, other keys only for migrating old files.
    fn get(&self, key: &str) -> Option<serde_json::Value>;
    /// Replace the whole settings store with `settings` under `"settings"`.
    fn save_settings(&self, settings: serde_json::Value);
    /// The app's data directory (history, downloaded models).
    fn data_dir(&self) -> Option<PathBuf>;
}
