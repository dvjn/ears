// macOS and Windows: tray-icon, created and updated on the main thread (GPUI
// runs the platform's event loop there, which the tray needs).

use std::sync::Arc;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::{TrayMsg, decode_png, last_result_label, start_stop_label};

// macOS tints a template image to suit the menu bar, so it gets the
// black-on-clear mark; elsewhere the mark is grey with a red dot while
// recording.
#[cfg(target_os = "macos")]
const IDLE_ICON: &[u8] = include_bytes!("../../icons-tray/idle-template.png");
#[cfg(target_os = "macos")]
const RECORDING_ICON: &[u8] = include_bytes!("../../icons-tray/recording-template.png");
#[cfg(not(target_os = "macos"))]
const IDLE_ICON: &[u8] = include_bytes!("../../icons-tray/idle.png");
#[cfg(not(target_os = "macos"))]
const RECORDING_ICON: &[u8] = include_bytes!("../../icons-tray/recording.png");

pub struct Tray {
    icon: TrayIcon,
    start: MenuItem,
    last_result: MenuItem,
}

fn icon(bytes: &[u8]) -> Option<Icon> {
    let (w, h, rgba) = decode_png(bytes);
    Icon::from_rgba(rgba, w, h).ok()
}

fn with_icon(builder: TrayIconBuilder, icon: Icon) -> TrayIconBuilder {
    #[cfg(target_os = "macos")]
    return builder.with_icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    return builder.with_icon(icon);
}

fn set_icon(tray: &TrayIcon, icon: Option<Icon>) -> tray_icon::Result<()> {
    #[cfg(target_os = "macos")]
    return tray.set_icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    return tray.set_icon(icon);
}

impl Tray {
    pub fn spawn(tx: async_channel::Sender<TrayMsg>) -> Option<Tray> {
        let start = MenuItem::with_id("start", start_stop_label(false), true, None);
        let open = MenuItem::with_id("open", "Settings", true, None);
        let last_result = MenuItem::with_id("last_result", super::NO_RESULT, false, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &start,
            &open,
            &last_result,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .ok()?;

        let menu_tx = tx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let msg = match event.id.as_ref() {
                "start" => TrayMsg::Toggle,
                "open" => TrayMsg::Show,
                "quit" => TrayMsg::Quit,
                _ => return,
            };
            let _ = menu_tx.try_send(msg);
        })));
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = tx.try_send(TrayMsg::Toggle);
            }
        }));

        let built = with_icon(TrayIconBuilder::new(), icon(IDLE_ICON)?)
            .with_title("ears")
            .with_tooltip(super::IDLE_TOOLTIP)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build();
        match built {
            Ok(icon) => Some(Tray {
                icon,
                start,
                last_result,
            }),
            Err(e) => {
                eprintln!("tray unavailable: {e}");
                None
            }
        }
    }

    pub fn set_recording(&self, recording: bool) {
        let bytes = if recording { RECORDING_ICON } else { IDLE_ICON };
        let _ = set_icon(&self.icon, icon(bytes));
        let tooltip = if recording {
            super::RECORDING_TOOLTIP
        } else {
            super::IDLE_TOOLTIP
        };
        let _ = self.icon.set_tooltip(Some(tooltip));
        self.start.set_text(start_stop_label(recording));
    }

    pub fn set_last_result(&self, text: &str) {
        self.last_result.set_text(last_result_label(text));
        self.last_result.set_enabled(true);
    }
}
