// ears-core's seams for the GPUI app. The core calls them from its tokio
// threads; everything that touches the UI goes over one channel, in order, to
// a task on GPUI's main thread (see `main.rs`). The clipboard and
// notifications need no UI and run where they are called.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ears_core::{Event, EventSink, FileStore, Shell, Store};

/// What the core asks of the UI, in the order it asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    Event(Event),
    ShowOverlay,
    HideOverlay,
    ShowMainWindow,
    TrayRecording(bool),
    TrayLastResult(String),
}

pub struct Host {
    tx: async_channel::Sender<Msg>,
    store: FileStore,
    clipboard: Arc<Clipboard>,
}

impl Host {
    pub fn new(tx: async_channel::Sender<Msg>, store: FileStore) -> Host {
        Host {
            tx,
            store,
            clipboard: Arc::new(Clipboard::default()),
        }
    }

    pub fn clipboard(&self) -> Arc<Clipboard> {
        self.clipboard.clone()
    }

    fn send(&self, msg: Msg) {
        let _ = self.tx.try_send(msg);
    }
}

impl EventSink for Host {
    fn emit(&self, event: Event) {
        self.send(Msg::Event(event));
    }
}

impl Shell for Host {
    fn show_overlay(&self) {
        self.send(Msg::ShowOverlay);
    }
    fn hide_overlay(&self) {
        self.send(Msg::HideOverlay);
    }
    fn show_main_window(&self) {
        self.send(Msg::ShowMainWindow);
    }
    fn set_tray_recording(&self, recording: bool) {
        self.send(Msg::TrayRecording(recording));
    }
    fn set_tray_last_result(&self, text: &str) {
        self.send(Msg::TrayLastResult(text.to_string()));
    }
    fn write_clipboard(&self, text: &str) -> Result<(), String> {
        self.clipboard.write(text)
    }
    fn notify(&self, title: &str, body: &str) {
        notify(title, body);
    }
}

impl Store for Host {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        self.store.get(key)
    }
    fn save_settings(&self, settings: serde_json::Value) {
        self.store.save_settings(settings);
    }
    fn data_dir(&self) -> Option<PathBuf> {
        self.store.data_dir()
    }
}

/// The system clipboard, kept open: on X11 the text is served from this
/// process for as long as the handle lives.
#[derive(Default)]
pub struct Clipboard(Mutex<Option<arboard::Clipboard>>);

impl Clipboard {
    pub fn write(&self, text: &str) -> Result<(), String> {
        let mut guard = self.0.lock().unwrap();
        if guard.is_none() {
            *guard = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
        }
        let clipboard = guard.as_mut().expect("clipboard opened above");
        clipboard.set_text(text).map_err(|e| e.to_string())
    }
}

/// A desktop notification, best-effort. On its own thread: the D-Bus call
/// blocks, and the core calls this from a tokio worker.
pub fn notify(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        claim_notifications();
        let _ = notify_rust::Notification::new()
            .appname("ears")
            .summary(&title)
            .body(&body)
            .show();
    });
}

/// Send notifications as ears. Until an app is named, the first one looks for
/// an app called "use_default", and macOS asks the user where that is.
#[cfg(target_os = "macos")]
fn claim_notifications() {
    // Only the first call counts; later ones report that the name is set.
    let _ = notify_rust::set_application(ears_core::APP_ID);
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn notifications_have_an_app() {
        super::claim_notifications();
        let err = notify_rust::set_application("use_default").unwrap_err();
        assert!(format!("{err:?}").contains("AlreadySet"), "{err:?}");
    }
}
