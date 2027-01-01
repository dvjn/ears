use std::sync::LazyLock;
use std::sync::mpsc;

use ksni::blocking::TrayMethods;

use super::{TrayMsg, decode_png, last_result_label, start_stop_label};

struct EarsTray {
    recording: bool,
    last_result: Option<String>,
    tx: async_channel::Sender<TrayMsg>,
}

type Update = Box<dyn FnOnce(&mut EarsTray) + Send>;
type Activate = Box<dyn Fn(&mut EarsTray, Option<String>) + Send>;

/// The running tray. Updates go to a thread of their own: ksni's
/// `Handle::update` blocks on the tray's D-Bus thread.
pub struct Tray {
    updates: mpsc::Sender<Update>,
}

impl Tray {
    pub fn spawn(tx: async_channel::Sender<TrayMsg>) -> Option<Tray> {
        // Don't fail if the panel's watcher isn't up yet (or at all).
        let handle = EarsTray {
            recording: false,
            last_result: None,
            tx,
        }
        .assume_sni_available(true)
        .spawn();
        let handle = match handle {
            Ok(h) => h,
            Err(e) => {
                eprintln!("tray unavailable: {e}");
                return None;
            }
        };
        let (updates, rx) = mpsc::channel::<Update>();
        std::thread::Builder::new()
            .name("ears-tray".into())
            .spawn(move || {
                for update in rx {
                    handle.update(update);
                }
            })
            .ok()?;
        Some(Tray { updates })
    }

    pub fn set_recording(&self, recording: bool) {
        let _ = self
            .updates
            .send(Box::new(move |t: &mut EarsTray| t.recording = recording));
    }

    pub fn set_last_result(&self, text: &str) {
        let label = last_result_label(text);
        let _ = self.updates.send(Box::new(move |t: &mut EarsTray| {
            t.last_result = Some(label)
        }));
    }
}

fn icon(bytes: &[u8]) -> ksni::Icon {
    let (width, height, mut data) = decode_png(bytes);
    data.as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|px| px.rotate_right(1)); // RGBA -> ARGB
    ksni::Icon {
        width: width as i32,
        height: height as i32,
        data,
    }
}

static IDLE: LazyLock<ksni::Icon> =
    LazyLock::new(|| icon(include_bytes!("../../icons-tray/idle.png")));
static RECORDING: LazyLock<ksni::Icon> =
    LazyLock::new(|| icon(include_bytes!("../../icons-tray/recording.png")));

impl ksni::Tray for EarsTray {
    fn id(&self) -> String {
        ears_core::APP_ID.into()
    }
    fn title(&self) -> String {
        "ears".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![if self.recording { &*RECORDING } else { &*IDLE }.clone()]
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: if self.recording {
                super::RECORDING_TOOLTIP
            } else {
                super::IDLE_TOOLTIP
            }
            .into(),
            ..Default::default()
        }
    }
    // Left click.
    fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
        let _ = self.tx.try_send(TrayMsg::Toggle);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let send = |msg: TrayMsg| -> Activate {
            Box::new(move |t: &mut Self, _xdg_token| {
                let _ = t.tx.try_send(msg);
            })
        };
        vec![
            StandardItem {
                label: start_stop_label(self.recording).into(),
                activate: send(TrayMsg::Toggle),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Settings".into(),
                activate: send(TrayMsg::Show),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: self
                    .last_result
                    .clone()
                    .unwrap_or_else(|| super::NO_RESULT.into()),
                enabled: self.last_result.is_some(),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                activate: send(TrayMsg::Quit),
                ..Default::default()
            }
            .into(),
        ]
    }
}
