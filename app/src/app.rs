// All app state lives in one entity, `Ears`; windows observe it and close
// and reopen freely (GPUI can't hide a window on Linux). Core events arrive
// through `apply`, in the order the core sent them.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ears_core::mics::Mic;
use ears_core::{Engine, Event, Phase, ProviderKind, Role, Server, Settings, TranscriptionError};
use gpui_kit::*;

use crate::host::Clipboard;
use crate::tray::Tray;

/// What the Dictate tab shows. Errors stay until the next dictation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dict {
    Idle,
    Recording,
    Transcribing,
    Cleaning,
    Done,
    ErrNoSpeech,
    ErrMic,
    ErrServer,
    ErrKey,
}

impl Dict {
    pub fn busy(self) -> bool {
        matches!(self, Dict::Transcribing | Dict::Cleaning)
    }
    pub fn is_error(self) -> bool {
        matches!(
            self,
            Dict::ErrNoSpeech | Dict::ErrMic | Dict::ErrServer | Dict::ErrKey
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Dictate,
    History,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Stt,
    Llm,
    Rec,
    Out,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Idle,
    Busy,
    Ok,
    Warn,
    Err,
}

/// A server check's outcome, shown under the selected server.
#[derive(Debug, Clone)]
pub struct RoleStatus {
    pub kind: StatusKind,
    pub text: SharedString,
    pub models: Vec<String>,
    pub cleanup: Vec<String>,
}

impl RoleStatus {
    fn new(kind: StatusKind, text: impl Into<SharedString>) -> Self {
        RoleStatus {
            kind,
            text: text.into(),
            models: Vec::new(),
            cleanup: Vec::new(),
        }
    }
}

pub fn role_index(role: Role) -> usize {
    match role {
        Role::Stt => 0,
        Role::Llm => 1,
    }
}

/// Main-window waveform bar heights in px, left side (the right mirrors it).
pub const BARS: [f32; 11] = [8., 12., 10., 16., 14., 22., 18., 28., 24., 34., 40.];
/// Overlay waveform: one bar per 120 ms of audio, scrolling in from the
/// right; more than fit, so the row always reaches the strip's left edge.
pub const OVERLAY_BARS: usize = 128;
/// Level updates (~30 ms of audio each) per overlay bar.
const LEVELS_PER_BAR: u32 = 4;
const FRAME: Duration = Duration::from_millis(33);
const PREFERRED_MODEL: [&str; 2] = ["medium.en", "granite-4.2-3b"];

/// RMS to 0..1 on a log scale: -55 dB (room noise) to -15 dB (loud speech).
pub fn to_level(rms: f32) -> f32 {
    let db = 20.0 * rms.max(1e-6).log10();
    ((db + 55.0) / 40.0).clamp(0.0, 1.0)
}

pub fn fmt_time(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub struct Ears {
    pub engine: Arc<Engine>,
    rt: tokio::runtime::Handle,
    clipboard: Arc<Clipboard>,

    pub dict: Dict,
    pub committed: String,
    pub partial: String,
    pub last: String,
    /// When the microphone first sent audio; `None` until it does.
    pub started: Option<Instant>,
    pub countdown: Option<u64>,
    pub error: String,
    pub level: f32,
    /// Main-window bars, 0..1 each, smoothed toward the level.
    pub shown: [f32; BARS.len() * 2],
    pub overlay_levels: VecDeque<f32>,
    /// The bar being filled: its loudest level so far, and how many levels
    /// it has. The row scrolls by the levels, so it moves with the audio.
    peak: f32,
    bar_levels: u32,
    /// The overlay's stop button is off while the dictation finishes.
    pub overlay_busy: bool,
    /// The overlay's microphone picker, with the mics to offer.
    pub overlay_mics: Option<Vec<Mic>>,

    pub history: Vec<String>,
    pub settings: Settings,
    pub status: [RoleStatus; 2],
    check_seq: [u64; 2],
    pub mics: Vec<Mic>,
    pub mics_loading: bool,

    pub toast: Option<SharedString>,
    toast_gen: u64,
    pub saved: bool,
    saved_gen: u64,
    pub tab: Tab,
    pub pane: Pane,
    pub clear_confirm: bool,

    ticker: Option<Task<()>>,
    pub tray: Option<Tray>,
    pub main_window: Option<AnyWindowHandle>,
    /// The main window is being opened: windows open asynchronously.
    pub main_opening: bool,
    pub overlay: Option<AnyWindowHandle>,
    pub overlay_opening: bool,
    /// Whether the overlay should be up. It can be closed while it is still
    /// opening, and then goes away as soon as it exists.
    pub overlay_wanted: bool,
}

struct EarsGlobal(Entity<Ears>);
impl Global for EarsGlobal {}

pub fn ears(cx: &App) -> Entity<Ears> {
    cx.global::<EarsGlobal>().0.clone()
}

impl Ears {
    /// Create the app entity and make it reachable through [`ears`].
    pub fn init(
        engine: Arc<Engine>,
        rt: tokio::runtime::Handle,
        clipboard: Arc<Clipboard>,
        cx: &mut App,
    ) -> Entity<Ears> {
        let status = engine.status();
        let entity = cx.new(|_| Ears {
            settings: engine.settings(),
            history: engine.history(),
            last: status.last_result.unwrap_or_default(),
            engine,
            rt,
            clipboard,
            dict: Dict::Idle,
            committed: String::new(),
            partial: String::new(),
            started: None,
            countdown: None,
            error: String::new(),
            level: 0.0,
            shown: [0.14; BARS.len() * 2],
            overlay_levels: VecDeque::from(vec![0.0; OVERLAY_BARS]),
            peak: 0.0,
            bar_levels: 0,
            overlay_busy: false,
            overlay_mics: None,
            status: [
                RoleStatus::new(StatusKind::Idle, "Not checked yet"),
                RoleStatus::new(StatusKind::Idle, "Not checked yet"),
            ],
            check_seq: [0, 0],
            mics: Vec::new(),
            mics_loading: false,
            toast: None,
            toast_gen: 0,
            saved: false,
            saved_gen: 0,
            tab: Tab::Dictate,
            pane: Pane::Stt,
            clear_confirm: false,
            ticker: None,
            tray: None,
            main_window: None,
            main_opening: false,
            overlay: None,
            overlay_opening: false,
            overlay_wanted: false,
        });
        cx.set_global(EarsGlobal(entity.clone()));
        entity
    }

    /// Run `fut` on the core's tokio runtime and hand its result to `done`
    /// on the main thread.
    fn spawn_core<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        fut: impl Future<Output = T> + Send + 'static,
        done: impl FnOnce(&mut Ears, T, &mut Context<Ears>) + 'static,
    ) {
        let handle = self.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            if let Ok(value) = handle.await {
                let _ = this.update(cx, |e, cx| done(e, value, cx));
            }
        })
        .detach();
    }

    // ---- Core events -------------------------------------------------------

    pub fn apply(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Phase(Phase::Recording) => {
                self.set_dict(Dict::Recording, cx);
                self.overlay_busy = false;
                self.tab = Tab::Dictate;
            }
            Event::Phase(Phase::Transcribing) => {
                self.set_dict(Dict::Transcribing, cx);
                self.set_overlay_busy();
            }
            Event::Phase(Phase::Cleaning) => {
                self.set_dict(Dict::Cleaning, cx);
                self.set_overlay_busy();
            }
            Event::Phase(Phase::Idle) => {
                // transcription-done comes first; errors come right after.
                if matches!(
                    self.dict,
                    Dict::Recording | Dict::Transcribing | Dict::Cleaning
                ) {
                    self.set_dict(Dict::Idle, cx);
                }
            }
            Event::LiveReset => {
                self.committed.clear();
                self.partial.clear();
                self.overlay_levels.iter_mut().for_each(|l| *l = 0.0);
                self.peak = 0.0;
                self.bar_levels = 0;
                self.started = None;
                self.overlay_busy = false;
                self.overlay_mics = None;
            }
            Event::LiveCommit(text) => self.committed = text,
            Event::LivePartial(text) => self.partial = text,
            Event::LiveError(message) => self.show_toast(format!("Live preview: {message}"), cx),
            Event::Listening => self.started = Some(Instant::now()),
            Event::MicLevel(rms) => {
                self.level = to_level(rms);
                if self.started.is_some() && !self.overlay_busy {
                    self.peak = self.peak.max(self.level);
                    self.bar_levels += 1;
                    if self.bar_levels == LEVELS_PER_BAR {
                        self.overlay_levels.pop_front();
                        self.overlay_levels.push_back(self.peak);
                        self.peak = 0.0;
                        self.bar_levels = 0;
                    }
                }
                return; // the ticker repaints
            }
            Event::SilenceCountdown(left) => {
                if left == self.countdown {
                    return;
                }
                self.countdown = left;
            }
            Event::TranscriptionDone(text) => {
                self.last = text;
                self.set_dict(Dict::Done, cx);
                self.history = self.engine.history();
            }
            Event::TranscriptionError(err) => {
                let (dict, message) = match err {
                    TranscriptionError::NoSpeech => (Dict::ErrNoSpeech, String::new()),
                    TranscriptionError::Failed(m) => (Dict::ErrServer, m),
                };
                self.error = message;
                self.set_dict(dict, cx);
                self.tab = Tab::Dictate;
            }
            Event::NoApiKey => {
                self.set_dict(Dict::ErrKey, cx);
                self.tab = Tab::Dictate;
            }
            Event::MicFailed(message) => {
                self.error = message;
                self.set_dict(Dict::ErrMic, cx);
                self.tab = Tab::Dictate;
                self.load_devices(cx);
            }
            Event::InputDeviceChanged(id) => {
                // The overlay switched microphones; keep the pickers in step
                // so the next save doesn't put the old one back.
                self.settings.input_device = id;
                self.load_devices(cx);
            }
        }
        cx.notify();
    }

    fn set_overlay_busy(&mut self) {
        self.overlay_busy = true;
        self.overlay_mics = None;
    }

    fn set_dict(&mut self, dict: Dict, cx: &mut Context<Self>) {
        let was = self.dict;
        self.dict = dict;
        if dict == Dict::Recording && was != Dict::Recording {
            self.committed.clear();
            self.partial.clear();
            self.countdown = None;
            self.level = 0.0;
            self.start_ticker(cx);
        }
        if dict != Dict::Recording {
            self.ticker = None;
            self.shown = [0.14; BARS.len() * 2];
        }
    }

    /// Animate the waveforms while recording: the main window's bars follow
    /// the level with a wobble.
    fn start_ticker(&mut self, cx: &mut Context<Self>) {
        let start = Instant::now();
        self.ticker = Some(cx.spawn(async move |this, cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor().timer(FRAME).await;
                let go = this
                    .update(cx, |e, cx| {
                        if e.dict != Dict::Recording {
                            return false;
                        }
                        let now = Instant::now();
                        let dt = (now - last).as_secs_f32().min(0.1);
                        last = now;
                        e.tick(start.elapsed().as_secs_f32(), dt);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
        }));
    }

    pub(crate) fn tick(&mut self, t: f32, dt: f32) {
        for (i, shown) in self.shown.iter_mut().enumerate() {
            let i = i as f32;
            let wobble = 0.6 + 0.4 * (t * (6.0 + (i % 7.0) * 1.3) + i * 2.1).sin();
            let goal = 0.14 + 0.86 * self.level * wobble;
            let rate = if goal > *shown { 30.0 } else { 8.0 };
            *shown += (goal - *shown) * (1.0 - (-rate * dt).exp());
        }
    }

    /// The overlay's bars, oldest first, ending with the one being filled.
    pub fn overlay_bars(&self) -> impl Iterator<Item = f32> + '_ {
        self.overlay_levels.iter().copied().chain([self.peak])
    }

    /// How far the bar being filled has scrolled in, 0..1.
    pub fn overlay_scroll(&self) -> f32 {
        self.bar_levels as f32 / LEVELS_PER_BAR as f32
    }

    // ---- Actions -----------------------------------------------------------

    /// Start or stop a dictation (record button, overlay, tray, hotkey).
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        self.spawn_core(
            cx,
            async move { engine.toggle().await.map_err(|e| e.to_string()) },
            |e, result, cx| {
                if let Err(err) = result {
                    e.show_toast(err, cx);
                }
            },
        );
    }

    /// Pick the microphone from the overlay: saves it and restarts the
    /// running dictation on it.
    pub fn switch_mic(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.overlay_mics = None;
        let engine = self.engine.clone();
        self.spawn_core(cx, async move { engine.switch_mic(id).await }, |_, _, _| {});
        cx.notify();
    }

    /// Open or close the overlay's microphone picker.
    pub fn toggle_overlay_mics(&mut self, cx: &mut Context<Self>) {
        if self.overlay_mics.take().is_some() {
            cx.notify();
            return;
        }
        self.spawn_core(cx, ears_core::mics::list_async(), |e, mics, cx| {
            if !e.overlay_busy {
                e.overlay_mics = Some(mics);
                cx.notify();
            }
        });
    }

    pub fn copy_text(&mut self, text: &str, cx: &mut Context<Self>) {
        match self.clipboard.write(text) {
            Ok(()) => self.show_toast("Copied", cx),
            Err(e) => self.show_toast(format!("Copy failed: {e}"), cx),
        }
    }

    pub fn show_toast(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.toast = Some(text.into());
        self.toast_gen += 1;
        let gen_ = self.toast_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1800))
                .await;
            let _ = this.update(cx, |e, cx| {
                if e.toast_gen == gen_ {
                    e.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.clear_confirm = false;
        if tab == Tab::History {
            self.history = self.engine.history();
        }
        cx.notify();
    }

    pub fn open_settings(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.set_tab(Tab::Settings, cx);
        self.pane = pane;
    }

    // ---- History -----------------------------------------------------------

    pub fn remove_history_item(&mut self, index: usize, cx: &mut Context<Self>) {
        self.engine.remove_history_item(index);
        self.history = self.engine.history();
        if self.history.is_empty() {
            self.clear_confirm = false;
        }
        cx.notify();
    }

    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.engine.clear_history();
        self.history = self.engine.history();
        self.clear_confirm = false;
        self.show_toast("History cleared", cx);
    }

    // ---- Settings ----------------------------------------------------------

    pub fn servers(&self, role: Role) -> &[Server] {
        match role {
            Role::Stt => &self.settings.stt_servers,
            Role::Llm => &self.settings.llm_servers,
        }
    }

    fn servers_mut(&mut self, role: Role) -> &mut Vec<Server> {
        match role {
            Role::Stt => &mut self.settings.stt_servers,
            Role::Llm => &mut self.settings.llm_servers,
        }
    }

    fn selected_id_mut(&mut self, role: Role) -> &mut String {
        match role {
            Role::Stt => &mut self.settings.stt_selected,
            Role::Llm => &mut self.settings.llm_selected,
        }
    }

    pub fn selected_server(&self, role: Role) -> &Server {
        match role {
            Role::Stt => self.settings.stt_server(),
            Role::Llm => self.settings.llm_server(),
        }
    }

    fn selected_server_mut(&mut self, role: Role) -> Option<&mut Server> {
        let id = self.selected_server(role).id.clone();
        self.servers_mut(role).iter_mut().find(|s| s.id == id)
    }

    /// Save the settings now. Every change saves at once; a "Saved" cue
    /// shows in the footer.
    pub fn save(&mut self, cx: &mut Context<Self>) -> bool {
        if let Err(e) = self.engine.save_settings(self.settings.clone()) {
            self.show_toast(format!("Not saved: {e}"), cx);
            return false;
        }
        self.settings = self.engine.settings();
        self.saved = true;
        self.saved_gen += 1;
        let gen_ = self.saved_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |e, cx| {
                if e.saved_gen == gen_ {
                    e.saved = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
        true
    }

    /// Change the settings with `f`, then save.
    pub fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) -> bool {
        f(&mut self.settings);
        self.save(cx)
    }

    pub fn select_server(&mut self, role: Role, id: &str, cx: &mut Context<Self>) {
        if self.selected_server(role).id == id {
            return;
        }
        *self.selected_id_mut(role) = id.to_string();
        self.save(cx);
        self.check(role, cx);
    }

    pub fn add_server(&mut self, role: Role, cx: &mut Context<Self>) {
        let id = format!(
            "s{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or_default()
        );
        self.servers_mut(role).push(Server {
            id: id.clone(),
            name: "New server".into(),
            ..Server::default()
        });
        *self.selected_id_mut(role) = id;
        self.status[role_index(role)] = RoleStatus::new(StatusKind::Warn, "Enter a server URL");
        self.save(cx);
    }

    pub fn remove_server(&mut self, role: Role, id: &str, cx: &mut Context<Self>) {
        let was_selected = self.selected_server(role).id == id;
        self.servers_mut(role).retain(|s| s.id != id);
        if was_selected {
            let first = self.servers(role)[0].id.clone();
            *self.selected_id_mut(role) = first;
        }
        self.save(cx);
        if was_selected {
            self.check(role, cx);
        }
        self.show_toast("Server removed", cx);
    }

    pub fn set_server_name(&mut self, role: Role, name: &str, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if let Some(srv) = self.selected_server_mut(role) {
            if srv.name == name {
                return;
            }
            srv.name = name;
        }
        self.save(cx);
    }

    /// A new URL forgets the detected kind and the model, and rechecks.
    pub fn set_server_url(&mut self, role: Role, url: &str, cx: &mut Context<Self>) {
        let url = url.trim().to_string();
        if let Some(srv) = self.selected_server_mut(role) {
            if srv.url == url {
                return;
            }
            srv.url = url;
            srv.kind = None;
            srv.model.clear();
        }
        if self.save(cx) {
            self.check(role, cx);
        }
    }

    /// A typed key is saved and rechecked; an empty field keeps the saved key.
    pub fn set_server_key(&mut self, role: Role, key: &str, cx: &mut Context<Self>) -> bool {
        let key = key.trim().to_string();
        if key.is_empty() {
            return false;
        }
        if let Some(srv) = self.selected_server_mut(role) {
            srv.api_key = key;
        }
        let saved = self.save(cx);
        if saved {
            self.check(role, cx);
        }
        saved
    }

    pub fn set_model(&mut self, role: Role, model: String, cx: &mut Context<Self>) {
        if let Some(srv) = self.selected_server_mut(role) {
            srv.model = model;
        }
        self.save(cx);
    }

    pub fn set_cleanup(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit(cx, |s| s.cleanup_enabled = on);
        if on {
            self.check(Role::Llm, cx);
        }
    }

    /// The selected clean-up model is cleanup-tuned: it uses its own prompt
    /// and no screen text.
    pub fn cleanup_tuned(&self) -> bool {
        let model = &self.selected_server(Role::Llm).model;
        self.status[1].cleanup.contains(model)
    }

    /// Check the selected server, detect its kind and list its models.
    pub fn check(&mut self, role: Role, cx: &mut Context<Self>) {
        let ix = role_index(role);
        let srv = self.selected_server(role).clone();
        self.check_seq[ix] += 1;
        let seq = self.check_seq[ix];
        if role == Role::Stt && self.settings.stt_on_device() {
            return self.prepare_device(seq, cx);
        }
        if srv.url.is_empty() {
            self.status[ix] = RoleStatus::new(StatusKind::Warn, "Enter a server URL");
            cx.notify();
            return;
        }
        self.status[ix].kind = StatusKind::Busy;
        self.status[ix].text = "Checking…".into();
        cx.notify();
        let engine = self.engine.clone();
        let id = srv.id.clone();
        let checked = srv.id;
        self.spawn_core(
            cx,
            async move { engine.check_provider(role, &id).await },
            move |e, result, cx| {
                if e.check_seq[ix] != seq {
                    return;
                }
                match result {
                    Ok(st) => {
                        let text = match role {
                            Role::Llm => "Connected",
                            Role::Stt if st.kind == ProviderKind::Ears && st.streaming => {
                                "Connected · live preview"
                            }
                            Role::Stt => "Connected · preview updates at pauses",
                        };
                        let models = st.models.clone();
                        e.status[ix] = RoleStatus {
                            kind: StatusKind::Ok,
                            text: text.into(),
                            models: st.models,
                            cleanup: st.cleanup_models,
                        };
                        let mut save = false;
                        if let Some(srv) = e.servers_mut(role).iter_mut().find(|s| s.id == checked)
                        {
                            srv.kind = Some(st.kind);
                            // Keep the saved model when the server still has
                            // it, else take the usual default or the first.
                            if !models.is_empty() && !models.contains(&srv.model) {
                                srv.model = models
                                    .iter()
                                    .find(|m| m.contains(PREFERRED_MODEL[ix]))
                                    .unwrap_or(&models[0])
                                    .clone();
                                save = true;
                            }
                        }
                        if save {
                            e.save(cx);
                        }
                    }
                    Err(msg) => {
                        let warn = msg.contains("needs an API key") || msg.contains("Enter ");
                        let kind = if warn {
                            StatusKind::Warn
                        } else {
                            StatusKind::Err
                        };
                        e.status[ix] = RoleStatus::new(kind, msg);
                    }
                }
                cx.notify();
            },
        );
    }

    /// Get transcription on this device ready, downloading its model the
    /// first time.
    fn prepare_device(&mut self, seq: u64, cx: &mut Context<Self>) {
        let ix = role_index(Role::Stt);
        self.status[ix] = RoleStatus::new(
            StatusKind::Busy,
            "Getting the speech model (35 MB, first time only)…",
        );
        cx.notify();
        let engine = self.engine.clone();
        self.spawn_core(
            cx,
            async move { engine.prepare_device().await },
            move |e, result, cx| {
                if e.check_seq[ix] != seq {
                    return;
                }
                e.status[ix] = match result {
                    Ok(()) => RoleStatus::new(StatusKind::Ok, "Ready · live preview"),
                    Err(msg) => RoleStatus::new(StatusKind::Err, msg),
                };
                cx.notify();
            },
        );
    }

    /// Refresh the microphone list (Recording pane and the error banner).
    pub fn load_devices(&mut self, cx: &mut Context<Self>) {
        self.mics_loading = true;
        self.spawn_core(cx, ears_core::mics::list_async(), |e, mics, cx| {
            e.mics = mics;
            e.mics_loading = false;
            cx.notify();
        });
    }

    pub fn pick_mic(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.edit(cx, |s| s.input_device = id);
    }

    /// The label of the saved microphone, for the status line.
    pub fn mic_label(&self) -> String {
        match &self.settings.input_device {
            None => "System default".into(),
            Some(id) => self
                .mics
                .iter()
                .find(|m| &m.id == id)
                .map(|m| m.label.clone())
                .unwrap_or_else(|| "Saved microphone".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fmt_time, to_level};
    use std::time::Duration;

    #[test]
    fn levels_follow_the_log_scale() {
        assert_eq!(to_level(0.0), 0.0);
        assert_eq!(to_level(1.0), 1.0);
        let mid = to_level(10f32.powf(-35.0 / 20.0));
        assert!((mid - 0.5).abs() < 1e-3);
    }

    #[test]
    fn time_is_minutes_and_seconds() {
        assert_eq!(fmt_time(Duration::from_secs(0)), "0:00");
        assert_eq!(fmt_time(Duration::from_secs(75)), "1:15");
    }
}
