//! ears: press a shortcut, speak, and ears types or copies what you said.
//!
//! The backend is ears-core. This binary is its GPUI front end: a tray icon,
//! a main window (Dictate, History, Settings) and a recording overlay. The
//! core's events and shell requests arrive over a channel and are applied to
//! one `Ears` entity on the main thread; the windows observe it.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(target_os = "linux")]
mod fonts;
mod host;
mod single;
mod tray;
mod ui;

use std::sync::{Arc, OnceLock};

use ears_core::{Engine, FileStore};
use gpui_kit::*;

use crate::app::{Ears, ears};
use crate::host::{Host, Msg};
use crate::single::Command;
use crate::tray::{Tray, TrayMsg};

/// The core's tokio runtime, alive for the whole process.
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Apply one core message on the main thread.
fn apply(msg: Msg, cx: &mut App) {
    let state = ears(cx);
    match msg {
        Msg::Event(event) => state.update(cx, |e, cx| e.apply(event, cx)),
        Msg::ShowOverlay => ui::overlay::open(cx),
        Msg::HideOverlay => ui::overlay::close(cx),
        Msg::ShowMainWindow => ui::main::show_main(cx),
        Msg::TrayRecording(recording) => {
            if let Some(tray) = &state.read(cx).tray {
                tray.set_recording(recording);
            }
        }
        Msg::TrayLastResult(text) => {
            if let Some(tray) = &state.read(cx).tray {
                tray.set_last_result(&text);
            }
        }
    }
}

fn on_tray(msg: TrayMsg, cx: &mut App) {
    match msg {
        TrayMsg::Toggle => ears(cx).update(cx, |e, cx| e.toggle(cx)),
        TrayMsg::Show => ui::main::show_main(cx),
        TrayMsg::Quit => cx.quit(),
    }
}

fn main() {
    let command = Command::from_args(std::env::args());
    if single::forward(command) {
        return;
    }

    // Tray clicks and later launches (`ears`, `ears toggle`) share one channel
    // into the main thread. Listen before anything slow: a launch that finds
    // nobody listening becomes a second ears. Commands wait in the channel.
    let (tray_tx, tray_rx) = async_channel::unbounded::<TrayMsg>();
    let launches = tray_tx.clone();
    if let Err(err) = single::listen(move |command| {
        let _ = launches.try_send(match command {
            Command::Toggle => TrayMsg::Toggle,
            Command::Show => TrayMsg::Show,
        });
    }) {
        // Another launch may have got there first.
        if single::forward(command) {
            return;
        }
        eprintln!("single instance: {err}");
    }

    let runtime = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("ears-core")
            .build()
            .expect("tokio runtime")
    });

    let (tx, rx) = async_channel::unbounded::<Msg>();
    let host = Arc::new(Host::new(tx, FileStore::new()));
    let engine = Engine::new(host.clone(), host.clone(), host.clone());
    engine.load();

    let app = gpui_kit::application();
    // macOS doesn't start an app that is already running: opening it again, or
    // clicking it in the Dock, arrives here instead of at `single::listen`.
    app.on_reopen(ui::main::show_main);
    app.with_assets(ui::Assets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            #[cfg(target_os = "linux")]
            fonts::ensure(cx);
            gpui_kit::init(cx);
            gpui_kit::component::Theme::update(cx, |t| {
                t.radius = px(6.);
                t.radius_lg = px(10.);
                t.font_size = px(13.);
            });
            let state = Ears::init(engine, runtime.handle().clone(), host.clipboard(), cx);

            let tray = Tray::spawn(tray_tx);
            state.update(cx, |e, _| e.tray = tray);
            cx.spawn(async move |cx| {
                while let Ok(msg) = tray_rx.recv().await {
                    cx.update(|cx| on_tray(msg, cx));
                }
            })
            .detach();
            cx.spawn(async move |cx| {
                while let Ok(msg) = rx.recv().await {
                    cx.update(|cx| apply(msg, cx));
                }
            })
            .detach();

            // What the main window did when it loaded: check both servers
            // and list the microphones.
            state.update(cx, |e, cx| {
                e.check(ears_core::Role::Stt, cx);
                e.check(ears_core::Role::Llm, cx);
                e.load_devices(cx);
            });

            if command == Command::Toggle {
                state.update(cx, |e, cx| e.toggle(cx));
            }
            if std::env::var_os("EARS_SHOW").is_some() {
                ui::main::show_main(cx);
            }
        });
}

#[cfg(test)]
mod tests;
