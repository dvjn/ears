// The recording state machine and everything around a dictation: settings,
// history, provider checks, and what happens to the text once it's final.

use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::cleanup::{self, PostProcessConfig};
use crate::providers::{self, ProviderStatus, Role};
use crate::session::{self, ApiConfig, FinalTranscript, Session};
use crate::settings::{
    default_postprocess_prompt, merge_server, migrate_flat_settings, settings_view, ProviderKind,
    Server, Settings,
};
use crate::{history, local, typing, Event, EventSink, Phase, Shell, Store, TranscriptionError};

enum RecordingState {
    Idle,
    LiveRecording { session: Box<Session> },
    Transcribing,
}

/// What [`Engine::status`] reports: the recording state (`idle`, `recording`
/// or `transcribing`, which covers clean-up too) and the latest result.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub state: &'static str,
    pub last_result: Option<String>,
}

/// The ears backend. Create one with [`Engine::new`], call [`Engine::load`]
/// once at startup, and share the `Arc` with whatever drives it.
pub struct Engine {
    recording: Mutex<RecordingState>,
    /// Clean-up models the provider marked cleanup-tuned at the last check.
    cleanup_models: Mutex<Vec<String>>,
    settings: Mutex<Settings>,
    /// The transcription models on this device, while they are in use.
    device: local::Device,
    last_result: Mutex<Option<String>>,
    history: Mutex<Vec<String>>,
    events: Arc<dyn EventSink>,
    shell: Arc<dyn Shell>,
    store: Arc<dyn Store>,
}

impl Engine {
    pub fn new(
        events: Arc<dyn EventSink>,
        shell: Arc<dyn Shell>,
        store: Arc<dyn Store>,
    ) -> Arc<Engine> {
        Arc::new(Engine {
            recording: Mutex::new(RecordingState::Idle),
            cleanup_models: Mutex::new(Vec::new()),
            settings: Mutex::new(Settings::default()),
            device: local::Device::default(),
            last_result: Mutex::new(None),
            history: Mutex::new(Vec::new()),
            events,
            shell,
            store,
        })
    }

    /// Read the settings (migrating older files) and the history.
    pub fn load(&self) {
        self.load_settings();
        self.load_history();
    }

    // ---- Settings persistence ----------------------------------------------

    fn load_settings(&self) {
        let settings = match self.store.get("settings") {
            Some(v) => {
                let current = v.get("stt_servers").is_some();
                let settings = Settings::from_stored(v);
                if !current {
                    // Rewrite a file from before server lists in the new shape.
                    self.persist_settings(&settings);
                }
                settings
            }
            None => {
                let migrated = migrate_flat_settings(|k| self.store.get(k));
                self.persist_settings(&migrated);
                migrated
            }
        };
        *self.settings.lock().unwrap() = settings;
    }

    fn load_history(&self) {
        let Some(dir) = self.store.data_dir() else {
            return;
        };
        if let Some(history) = history::load(&dir) {
            *self.history.lock().unwrap() = history;
        }
    }

    fn save_history(&self, history: &[String]) {
        if let Some(dir) = self.store.data_dir() {
            history::save(&dir, history);
        }
    }

    /// Once loaded, call this with the settings still locked, or an older copy
    /// could be written over a newer one.
    fn persist_settings(&self, settings: &Settings) {
        self.store.save_settings(serde_json::json!(settings));
    }

    // ---- Settings and history ----------------------------------------------

    /// The current settings, API keys included.
    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    /// The settings for the UI, with every API key blanked out (see
    /// [`settings_view`]).
    pub fn settings_view(&self) -> serde_json::Value {
        settings_view(&self.settings.lock().unwrap())
    }

    /// Save settings from the UI. Servers come back without their keys (and
    /// maybe without a model or kind); those are kept from the saved server
    /// with the same id.
    pub fn save_settings(&self, settings: Settings) -> Result<(), String> {
        let mut settings = settings;
        for srv in settings
            .stt_servers
            .iter_mut()
            .chain(&mut settings.llm_servers)
        {
            srv.url = srv.url.trim().to_string();
            srv.name = srv.name.trim().to_string();
            if !srv.url.is_empty() {
                crate::validate_base_url(&srv.url)?;
            }
        }
        let mut cur = self.settings.lock().unwrap();
        for srv in &mut settings.stt_servers {
            merge_server(srv, &cur.stt_servers);
        }
        for srv in &mut settings.llm_servers {
            merge_server(srv, &cur.llm_servers);
        }
        // An empty prompt falls back to the built-in default rather than
        // persisting a blank system prompt.
        if settings.postprocess_prompt.trim().is_empty() {
            settings.postprocess_prompt = default_postprocess_prompt();
        }
        settings.normalize();
        self.persist_settings(&settings);
        *cur = settings;
        if !cur.stt_on_device() {
            self.device.unload();
        }
        Ok(())
    }

    /// Get transcription on this device ready: download its models if they
    /// aren't here yet, and load them.
    pub async fn prepare_device(&self) -> Result<(), String> {
        let dir = self.store.data_dir();
        self.device.prepare(dir.as_deref()).await?;
        // Another choice may have been made while this was downloading.
        if !self.settings.lock().unwrap().stt_on_device() {
            self.device.unload();
        }
        Ok(())
    }

    /// Check a saved server, detect its kind, and list its models. The detected
    /// kind is cached on the server for the next dictation.
    pub async fn check_provider(&self, role: Role, id: &str) -> Result<ProviderStatus, String> {
        let server = {
            let mut s = self.settings.lock().unwrap();
            servers_mut(&mut s, role)
                .iter()
                .find(|srv| srv.id == id)
                .cloned()
                .ok_or_else(|| "unknown server".to_string())?
        };
        let url = server.url.trim();
        if url.is_empty() {
            return Err("Enter a server URL".to_string());
        }
        let status = providers::check(role, url, &server.api_key).await?;
        if role == Role::Llm {
            *self.cleanup_models.lock().unwrap() = status.cleanup_models.clone();
        }
        let mut s = self.settings.lock().unwrap();
        let srv = servers_mut(&mut s, role)
            .iter_mut()
            .find(|srv| srv.id == id && srv.url == server.url);
        if let Some(srv) = srv.filter(|srv| srv.kind != Some(status.kind)) {
            srv.kind = Some(status.kind);
            self.persist_settings(&s);
        }
        Ok(status)
    }

    pub fn status(&self) -> Status {
        let state = match &*self.recording.lock().unwrap() {
            RecordingState::Idle => Phase::Idle,
            RecordingState::LiveRecording { .. } => Phase::Recording,
            RecordingState::Transcribing => Phase::Transcribing,
        };
        Status {
            state: state.as_str(),
            last_result: self.last_result.lock().unwrap().clone(),
        }
    }

    pub fn history(&self) -> Vec<String> {
        self.history.lock().unwrap().clone()
    }

    pub fn remove_history_item(&self, index: usize) {
        let mut history = self.history.lock().unwrap();
        if index < history.len() {
            history.remove(index);
            self.save_history(&history);
        }
    }

    pub fn clear_history(&self) {
        let mut history = self.history.lock().unwrap();
        history.clear();
        if let Some(dir) = self.store.data_dir() {
            history::clear(&dir);
        }
    }

    // ---- Recording ---------------------------------------------------------

    /// Pick the microphone. Saves it as the default and restarts a running
    /// dictation on it (a mic is usually switched because the current one
    /// isn't hearing anything, so the text so far is dropped).
    pub async fn switch_mic(self: &Arc<Self>, id: Option<String>) -> Result<(), String> {
        {
            let mut s = self.settings.lock().unwrap();
            s.input_device = id.clone();
            self.persist_settings(&s);
        }
        self.events.emit(Event::InputDeviceChanged(id));

        let running = {
            let mut guard = self.recording.lock().unwrap();
            match std::mem::replace(&mut *guard, RecordingState::Transcribing) {
                RecordingState::LiveRecording { session } => Some(session),
                other => {
                    *guard = other;
                    None
                }
            }
        };
        if let Some(session) = running {
            drop(session);
            self.start_live().await.map_err(|e| e.to_string())?;
            // It may not have started: this server or device can't transcribe.
            if matches!(*self.recording.lock().unwrap(), RecordingState::Idle) {
                self.shell.hide_overlay();
                self.shell.set_tray_recording(false);
            }
        }
        Ok(())
    }

    /// Start a dictation when idle, stop it while recording; ignored while
    /// the last one is still being transcribed.
    pub async fn toggle(self: &Arc<Self>) -> anyhow::Result<()> {
        enum Action {
            Start,
            Stop,
            Noop,
        }

        let action = {
            let mut guard = self.recording.lock().unwrap();
            match &*guard {
                RecordingState::Idle => {
                    *guard = RecordingState::Transcribing; // reserve; replaced in start_live
                    Action::Start
                }
                RecordingState::LiveRecording { .. } => Action::Stop,
                RecordingState::Transcribing => Action::Noop,
            }
        };

        match action {
            Action::Start => self.start_live().await?,
            Action::Stop => self.stop_live().await?,
            Action::Noop => {}
        }

        Ok(())
    }

    fn api_config(&self) -> ApiConfig {
        let s = self.settings.lock().unwrap();
        let srv = s.stt_server();
        ApiConfig {
            base_url: srv.url.trim().to_string(),
            api_key: srv.api_key.clone(),
            model: srv.model.clone(),
            language: s.language.clone(),
            stream: srv.kind_or_guess() == ProviderKind::Ears,
            input_device: s.input_device.clone(),
            device: None,
        }
    }

    /// Build the post-processing config from settings, or `None` if the
    /// feature is off or unconfigured (no chat model). ears-llm may run without
    /// a key.
    fn postprocess_config(&self) -> Option<PostProcessConfig> {
        let s = self.settings.lock().unwrap();
        let srv = s.llm_server();
        let ears = srv.kind_or_guess() == ProviderKind::Ears;
        if !s.cleanup_enabled
            || srv.url.trim().is_empty()
            || srv.model.is_empty()
            || (srv.api_key.is_empty() && !ears)
        {
            return None;
        }
        Some(PostProcessConfig {
            base_url: srv.url.trim().to_string(),
            api_key: srv.api_key.clone(),
            model: srv.model.clone(),
            ears,
            cleanup_tuned: self.cleanup_models.lock().unwrap().contains(&srv.model),
            prompt: s.postprocess_prompt.clone(),
            use_screenshot: s.postprocess_use_screenshot,
            capture: s.screenshot_method,
        })
    }

    fn set_idle(&self) {
        *self.recording.lock().unwrap() = RecordingState::Idle;
    }

    async fn start_live(self: &Arc<Self>) -> anyhow::Result<()> {
        let mut config = self.api_config();
        let on_device = self.settings.lock().unwrap().stt_on_device();
        if on_device {
            match self.device.load(self.store.data_dir().as_deref()).await {
                Ok(models) => config.device = Some(models),
                Err(e) => {
                    self.set_idle();
                    self.events
                        .emit(Event::TranscriptionError(TranscriptionError::Failed(e)));
                    return Ok(());
                }
            }
        }
        if !on_device && config.base_url.is_empty() {
            self.set_idle();
            self.events
                .emit(Event::TranscriptionError(TranscriptionError::Failed(
                    "The transcription server has no URL.".to_string(),
                )));
            return Ok(());
        }
        // ears-stt on localhost may run without a key; any other provider needs one.
        let keyless_ok = config.stream || on_device;
        if config.api_key.is_empty() && !keyless_ok {
            self.set_idle();
            self.events.emit(Event::NoApiKey);
            return Ok(());
        }

        // Clear the previous session before this one can report anything,
        // its first audio included.
        self.events.emit(Event::LiveReset);
        let session = match session::start(config, self.events.clone()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[live] opening the microphone failed: {e}");
                self.set_idle();
                self.ask_for_mic(&format!("Couldn't open the microphone: {e}"));
                return Ok(());
            }
        };
        let id = session.id();
        let (max_secs, silence_secs) = {
            let s = self.settings.lock().unwrap();
            (s.max_duration_secs, s.silence_stop_secs)
        };

        *self.recording.lock().unwrap() = RecordingState::LiveRecording {
            session: Box::new(session),
        };

        self.shell.show_overlay();
        self.shell.set_tray_recording(true);
        self.events.emit(Event::Phase(Phase::Recording));

        // Watcher: auto-stop on max duration or on a stretch of silence, and
        // hand a microphone that never sent audio back to the user.
        let engine = self.clone();
        tokio::spawn(async move {
            enum Check {
                Continue(Option<u64>),
                Stop,
                MicFailed,
            }
            let start = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let check = {
                    let mut guard = engine.recording.lock().unwrap();
                    let RecordingState::LiveRecording { session } = &*guard else {
                        return; // no longer live; stop watching
                    };
                    if session.id() != id {
                        return; // a newer recording has its own watcher
                    }
                    if session.mic_failed() {
                        *guard = RecordingState::Idle;
                        Check::MicFailed
                    } else if (max_secs > 0
                        && start.elapsed() >= Duration::from_secs(max_secs as u64))
                        || (silence_secs > 0
                            && session.silent_for(Duration::from_secs(silence_secs as u64)))
                    {
                        Check::Stop
                    } else {
                        // Seconds left before the silence stop, once a pause is
                        // long enough to notice (the main window counts down).
                        let quiet = session.quiet_for().as_secs();
                        Check::Continue(
                            (silence_secs > 0 && quiet >= 1 && quiet < silence_secs as u64)
                                .then(|| silence_secs as u64 - quiet),
                        )
                    }
                };
                match check {
                    Check::Continue(left) => {
                        engine.events.emit(Event::SilenceCountdown(left));
                    }
                    Check::Stop => {
                        if let Err(e) = engine.stop_live().await {
                            eprintln!("live auto-stop error: {e}");
                        }
                        return;
                    }
                    Check::MicFailed => {
                        engine.ask_for_mic(
                            "No audio from the microphone. Reconnect it or pick another one.",
                        );
                        return;
                    }
                }
            }
        });
        Ok(())
    }

    /// The microphone failed: end any recording UI and open the main window
    /// with a microphone picker so the user can switch and try again.
    fn ask_for_mic(&self, message: &str) {
        self.shell.hide_overlay();
        self.shell.set_tray_recording(false);
        self.events.emit(Event::Phase(Phase::Idle));
        self.events.emit(Event::MicFailed(message.to_string()));
        self.shell.show_main_window();
    }

    async fn stop_live(self: &Arc<Self>) -> anyhow::Result<()> {
        let session = {
            let mut guard = self.recording.lock().unwrap();
            match std::mem::replace(&mut *guard, RecordingState::Transcribing) {
                RecordingState::LiveRecording { session } => session,
                other => {
                    *guard = other;
                    return Ok(());
                }
            }
        };

        self.shell.set_tray_recording(false);
        self.events.emit(Event::Phase(Phase::Transcribing));

        // Finish any pending utterances and collect the final transcript.
        let result = (*session).shutdown().await;
        self.shell.hide_overlay();

        let text = match result {
            FinalTranscript::Text(t) => t,
            // Surface the error only if we have nothing better to show.
            FinalTranscript::Error(_, t) if !t.is_empty() => t,
            other => {
                self.set_idle();
                self.events.emit(Event::Phase(Phase::Idle));
                let err = match other {
                    FinalTranscript::NoSpeech | FinalTranscript::NoText => {
                        TranscriptionError::NoSpeech
                    }
                    FinalTranscript::Error(e, _) => TranscriptionError::Failed(e.to_string()),
                    FinalTranscript::Text(_) => unreachable!(),
                };
                self.events.emit(Event::TranscriptionError(err));
                return Ok(());
            }
        };

        self.finalize_transcription(text).await;
        Ok(())
    }

    /// Post-processing after a live dictation completes: copy / type / notify
    /// / history, then emit the final result and return to idle.
    async fn finalize_transcription(&self, text: String) {
        // Optional LLM clean-up pass. On any failure we keep the raw
        // transcript — a flaky post-process must never swallow a dictation.
        let text = if let Some(cfg) = self.postprocess_config() {
            self.events.emit(Event::Phase(Phase::Cleaning));
            eprintln!(
                "post-process: running (model={}, screenshot={})",
                cfg.model, cfg.use_screenshot
            );
            eprintln!("post-process: raw transcript = {text:?}");
            let started = Instant::now();
            let data_dir = self.store.data_dir();
            match cleanup::postprocess(data_dir.as_deref(), &text, &cfg).await {
                Ok(cleaned) if !cleaned.trim().is_empty() => {
                    let changed = cleaned != text;
                    eprintln!(
                        "post-process: done in {:?} (changed={changed}) result = {cleaned:?}",
                        started.elapsed()
                    );
                    cleaned
                }
                Ok(_) => {
                    eprintln!("post-process: model returned empty text, keeping raw transcript");
                    text
                }
                Err(e) => {
                    eprintln!(
                        "post-process: failed after {:?}, using raw transcript: {e}",
                        started.elapsed()
                    );
                    text
                }
            }
        } else {
            eprintln!("post-process: skipped (off, no chat model, or no API key)");
            text
        };

        let (auto_copy, auto_type) = {
            let s = self.settings.lock().unwrap();
            (s.auto_copy, s.auto_type)
        };

        if auto_copy {
            if let Err(e) = self.shell.write_clipboard(&text) {
                eprintln!("clipboard write failed: {e}");
            }
        }

        if auto_type {
            tokio::time::sleep(Duration::from_millis(100)).await;
            typing::type_text(text.clone()).await;
        }

        if !auto_type {
            let (title, body) = notification(&text, auto_copy);
            self.shell.notify(title, &body);
        }

        {
            let limit = self.settings.lock().unwrap().history_limit;
            let mut history = self.history.lock().unwrap();
            history.insert(0, text.clone());
            history.truncate(limit);
            self.save_history(&history);
        }

        *self.last_result.lock().unwrap() = Some(text.clone());
        self.shell.set_tray_last_result(&text);

        self.events.emit(Event::TranscriptionDone(text));
        self.events.emit(Event::Phase(Phase::Idle));
        self.set_idle();
    }
}

fn servers_mut(s: &mut Settings, role: Role) -> &mut Vec<Server> {
    match role {
        Role::Stt => &mut s.stt_servers,
        Role::Llm => &mut s.llm_servers,
    }
}

/// The title and body of the notification for a result that wasn't typed.
fn notification(text: &str, copied: bool) -> (&'static str, String) {
    let preview: String = text.chars().take(60).collect();
    let body = if text.chars().count() > 60 {
        format!("{preview}...")
    } else {
        preview
    };
    let title = if copied {
        "ears - copied"
    } else {
        "ears - transcribed"
    };
    (title, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::mpsc;

    /// Records everything the engine does through its seams, in order.
    #[derive(Default)]
    struct Fake {
        log: Mutex<Vec<String>>,
        stored: Mutex<serde_json::Map<String, serde_json::Value>>,
        dir: Option<PathBuf>,
    }

    impl Fake {
        fn log(&self, s: String) {
            self.log.lock().unwrap().push(s);
        }
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.log.lock().unwrap())
        }
    }

    impl EventSink for Fake {
        fn emit(&self, event: Event) {
            self.log(format!("{event:?}"));
        }
    }

    impl Shell for Fake {
        fn show_overlay(&self) {
            self.log("show_overlay".into());
        }
        fn hide_overlay(&self) {
            self.log("hide_overlay".into());
        }
        fn show_main_window(&self) {
            self.log("show_main_window".into());
        }
        fn set_tray_recording(&self, recording: bool) {
            self.log(format!("tray_recording({recording})"));
        }
        fn set_tray_last_result(&self, text: &str) {
            self.log(format!("tray_last_result({text})"));
        }
        fn write_clipboard(&self, text: &str) -> Result<(), String> {
            self.log(format!("clipboard({text})"));
            Ok(())
        }
        fn notify(&self, title: &str, body: &str) {
            self.log(format!("notify({title}, {body})"));
        }
    }

    impl Store for Fake {
        fn get(&self, key: &str) -> Option<serde_json::Value> {
            self.stored.lock().unwrap().get(key).cloned()
        }
        fn save_settings(&self, settings: serde_json::Value) {
            let mut stored = self.stored.lock().unwrap();
            stored.clear();
            stored.insert("settings".into(), settings);
            drop(stored);
            self.log("save_settings".into());
        }
        fn data_dir(&self) -> Option<PathBuf> {
            self.dir.clone()
        }
    }

    fn engine(fake: Fake) -> (Arc<Engine>, Arc<Fake>) {
        let fake = Arc::new(fake);
        (Engine::new(fake.clone(), fake.clone(), fake.clone()), fake)
    }

    #[test]
    fn old_flat_file_is_migrated_and_rewritten() {
        let fake = Fake::default();
        fake.stored.lock().unwrap().insert(
            "base_url".into(),
            serde_json::json!("http://localhost:10300/v1"),
        );
        let (engine, fake) = engine(fake);
        engine.load();
        assert_eq!(fake.take(), vec!["save_settings"]);
        let stored = fake.get("settings").unwrap();
        assert_eq!(
            stored["stt_servers"][0]["url"],
            serde_json::json!("http://localhost:10300/v1")
        );
        assert!(fake.get("base_url").is_none());
        assert_eq!(
            engine.settings().stt_server().url,
            "http://localhost:10300/v1"
        );
    }

    #[test]
    fn current_file_is_read_without_rewriting() {
        let fake = Fake::default();
        let s = Settings {
            auto_type: true,
            ..Settings::default()
        };
        fake.stored
            .lock()
            .unwrap()
            .insert("settings".into(), serde_json::json!(s));
        let (engine, fake) = engine(fake);
        engine.load();
        assert!(fake.take().is_empty());
        assert!(engine.settings().auto_type);
    }

    /// Settings files as the releases wrote them, one per format: 0.1, 0.2 to
    /// 0.4, and 0.5 on.
    #[test]
    fn files_of_every_release_load() {
        let files = [
            ("0.1", include_str!("fixtures/settings-0.1.json")),
            ("0.2", include_str!("fixtures/settings-0.2.json")),
            ("0.5", include_str!("fixtures/settings-0.5.json")),
        ];
        for (version, file) in files {
            let dir = std::env::temp_dir().join(format!("ears-{version}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("settings.json"), file).unwrap();
            std::fs::write(dir.join("history.json"), r#"["new","old"]"#).unwrap();
            // Twice: the first load may rewrite the file in the current format.
            for _ in 0..2 {
                let fake = Arc::new(Fake::default());
                let store = Arc::new(crate::FileStore::in_dir(Some(dir.clone())));
                let engine = Engine::new(fake.clone(), fake, store);
                engine.load();
                let s = engine.settings();
                let stt = s.stt_server();
                assert_eq!(stt.url, "https://api.openai.com/v1", "{version}");
                assert_eq!(stt.api_key, "sk-old", "{version}");
                assert_eq!(stt.model, "whisper-1", "{version}");
                assert_eq!(stt.kind, Some(ProviderKind::Openai), "{version}");
                assert_eq!(s.language, None, "{version}");
                assert_eq!(s.max_duration_secs, 90, "{version}");
                assert_eq!(s.silence_stop_secs, 2, "{version}");
                assert!(s.auto_type && !s.auto_copy, "{version}");
                assert_eq!(s.history_limit, 25, "{version}");
                assert_eq!(engine.history(), vec!["new", "old"], "{version}");
                // 0.1 had no clean-up and no choice of microphone.
                if version != "0.1" {
                    assert!(s.cleanup_enabled, "{version}");
                    assert_eq!(s.llm_server().url, "https://llm.example/v1", "{version}");
                    assert_eq!(s.llm_server().api_key, "sk-llm", "{version}");
                    assert_eq!(s.llm_server().model, "gpt-4o-mini", "{version}");
                    assert!(s.postprocess_use_screenshot, "{version}");
                    assert_eq!(s.postprocess_prompt, "fix it", "{version}");
                    assert!(s.input_device.unwrap().ends_with("Blue_Yeti"), "{version}");
                }
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A store whose first save (auto type off) is overtaken by the second, if
    /// the engine lets that one start.
    struct SlowStore {
        saved: Mutex<Vec<serde_json::Value>>,
        first_started: mpsc::Sender<()>,
        second_done: (mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>),
    }

    impl Store for SlowStore {
        fn get(&self, _key: &str) -> Option<serde_json::Value> {
            None
        }
        fn save_settings(&self, settings: serde_json::Value) {
            let second = settings["auto_type"] == true;
            if !second {
                self.first_started.send(()).unwrap();
                let second_done = self.second_done.1.lock().unwrap();
                let _ = second_done.recv_timeout(Duration::from_secs(1));
            }
            self.saved.lock().unwrap().push(settings);
            if second {
                let _ = self.second_done.0.send(());
            }
        }
        fn data_dir(&self) -> Option<PathBuf> {
            None
        }
    }

    #[test]
    fn the_last_save_wins() {
        let (first_started, started) = mpsc::channel();
        let (done, second_done) = mpsc::channel();
        let store = Arc::new(SlowStore {
            saved: Mutex::default(),
            first_started,
            second_done: (done, Mutex::new(second_done)),
        });
        let fake = Arc::new(Fake::default());
        let engine = Engine::new(fake.clone(), fake, store.clone());
        std::thread::scope(|s| {
            s.spawn(|| engine.save_settings(Settings::default()).unwrap());
            started.recv().unwrap();
            let last = Settings {
                auto_type: true,
                ..Settings::default()
            };
            engine.save_settings(last).unwrap();
        });
        let saved = store.saved.lock().unwrap();
        assert_eq!(saved.last().unwrap()["auto_type"], true);
        assert!(engine.settings().auto_type);
    }

    #[test]
    fn clearing_the_history_leaves_no_copies() {
        let dir = std::env::temp_dir().join(format!("ears-clear-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Two that can't be read, one after the other.
        for broken in [r#"["private"#, r#"["also private"#] {
            std::fs::write(dir.join("history.json"), broken).unwrap();
            assert_eq!(history::load(&dir), None);
        }
        std::fs::write(dir.join("settings.json.bad"), "{").unwrap();
        let (engine, _) = engine(Fake {
            dir: Some(dir.clone()),
            ..Fake::default()
        });
        engine.load();
        engine.clear_history();
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["history.json", "settings.json.bad"]);
        assert_eq!(history::load(&dir), Some(Vec::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_keeps_keys_and_restores_an_empty_prompt() {
        let (engine, fake) = engine(Fake::default());
        let mut s = engine.settings();
        s.stt_servers[0].api_key = "secret".into();
        engine.save_settings(s).unwrap();
        // The UI sends settings back without keys.
        let mut s = engine.settings();
        s.stt_servers[0].api_key.clear();
        s.postprocess_prompt = "  ".into();
        engine.save_settings(s).unwrap();
        let s = engine.settings();
        assert_eq!(s.stt_servers[0].api_key, "secret");
        assert_eq!(s.postprocess_prompt, default_postprocess_prompt());
        assert_eq!(
            fake.get("settings").unwrap()["stt_servers"][0]["api_key"],
            "secret"
        );

        let mut bad = engine.settings();
        bad.stt_servers[0].url = "file:///etc".into();
        assert!(engine.save_settings(bad).is_err());
    }

    #[tokio::test]
    async fn a_server_without_url_fails_the_dictation() {
        let (engine, fake) = engine(Fake::default());
        let mut s = engine.settings();
        s.stt_servers[0].url = String::new();
        engine.save_settings(s).unwrap();
        fake.take();
        engine.toggle().await.unwrap();
        assert_eq!(
            fake.take(),
            vec![r#"TranscriptionError(Failed("The transcription server has no URL."))"#]
        );
        assert_eq!(engine.status().state, "idle");
    }

    #[tokio::test]
    async fn an_openai_server_without_key_asks_for_one() {
        let (engine, fake) = engine(Fake::default());
        let mut s = engine.settings();
        s.stt_servers[0].url = "https://api.openai.com/v1".into();
        engine.save_settings(s).unwrap();
        fake.take();
        engine.toggle().await.unwrap();
        assert_eq!(fake.take(), vec!["NoApiKey"]);
        assert_eq!(engine.status().state, "idle");
    }

    #[tokio::test]
    async fn a_finished_dictation_is_copied_notified_and_kept() {
        let dir = std::env::temp_dir().join(format!("ears-engine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (engine, fake) = engine(Fake {
            dir: Some(dir.clone()),
            ..Fake::default()
        });
        engine.finalize_transcription("hello world".into()).await;
        assert_eq!(
            fake.take(),
            vec![
                "clipboard(hello world)",
                "notify(ears - copied, hello world)",
                "tray_last_result(hello world)",
                r#"TranscriptionDone("hello world")"#,
                "Phase(Idle)",
            ]
        );
        assert_eq!(engine.history(), vec!["hello world"]);
        assert_eq!(history::load(&dir), Some(vec!["hello world".to_string()]));
        let status = engine.status();
        assert_eq!(status.state, "idle");
        assert_eq!(status.last_result.as_deref(), Some("hello world"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notification_preview_is_cut_at_60_chars() {
        let long = "a".repeat(61);
        let (title, body) = notification(&long, false);
        assert_eq!(title, "ears - transcribed");
        assert_eq!(body, format!("{}...", "a".repeat(60)));
        assert_eq!(
            notification("hi", true),
            ("ears - copied", "hi".to_string())
        );
    }

    #[tokio::test]
    async fn a_failed_restart_on_another_microphone_ends_the_recording() {
        let (engine, fake) = engine(Fake::default());
        let config = Session::fake_config("http://localhost:9/v1".into());
        *engine.recording.lock().unwrap() = RecordingState::LiveRecording {
            session: Box::new(Session::fake(config, fake.clone())),
        };
        // This device was chosen meanwhile, and its model isn't here.
        let mut s = engine.settings();
        s.stt_selected = crate::DEVICE_ID.into();
        engine.save_settings(s).unwrap();
        fake.take();
        engine.switch_mic(None).await.unwrap();
        let log = fake.take();
        assert_eq!(engine.status().state, "idle");
        for call in ["hide_overlay", "tray_recording(false)"] {
            assert!(log.iter().any(|l| l == call), "no {call} in {log:?}");
        }
    }
}
