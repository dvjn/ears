//! Headless checks (GPUI test platform, no display): core events drive the
//! app entity as the web UI's listeners did, and every view renders in every
//! state without panicking.

use std::sync::{Arc, OnceLock};

use ears_core::{Engine, Event, FileStore, Phase, TranscriptionError};
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use crate::app::{Dict, Ears, Pane, Tab, ears, to_level};
use crate::host::{Host, Msg};
use crate::ui::main::MainView;
use crate::ui::overlay::Overlay;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    })
}

fn setup(cx: &mut TestAppContext) -> (Entity<Ears>, async_channel::Receiver<Msg>) {
    let (tx, rx) = async_channel::unbounded();
    let host = Arc::new(Host::new(tx, FileStore::in_dir(None)));
    let engine = Engine::new(host.clone(), host.clone(), host.clone());
    let state = cx.update(|cx| {
        gpui_kit::init(cx);
        Ears::init(engine, runtime().handle().clone(), host.clipboard(), cx)
    });
    (state, rx)
}

fn apply(state: &Entity<Ears>, cx: &mut TestAppContext, event: Event) {
    state.update(cx, |e, cx| e.apply(event, cx));
}

#[gpui_kit::test]
fn the_timer_waits_for_the_microphone(cx: &mut TestAppContext) {
    let (state, _rx) = setup(cx);
    apply(&state, cx, Event::LiveReset);
    apply(&state, cx, Event::Phase(Phase::Recording));
    assert!(state.read_with(cx, |e, _| e.started.is_none()));
    apply(&state, cx, Event::Listening);
    assert!(state.read_with(cx, |e, _| e.started.is_some()));
    // The next session starts over.
    apply(&state, cx, Event::LiveReset);
    assert!(state.read_with(cx, |e, _| e.started.is_none()));
}

#[gpui_kit::test]
fn overlay_bars_move_with_the_audio(cx: &mut TestAppContext) {
    let (state, _rx) = setup(cx);
    let tail = |cx: &mut TestAppContext| -> (Vec<f32>, f32) {
        state.read_with(cx, |e, _| {
            let bars: Vec<f32> = e.overlay_bars().collect();
            (bars[bars.len() - 2..].to_vec(), e.overlay_scroll())
        })
    };
    apply(&state, cx, Event::LiveReset);
    // Nothing before the microphone is heard.
    for _ in 0..4 {
        apply(&state, cx, Event::MicLevel(0.1));
    }
    assert_eq!(tail(cx), (vec![0.0, 0.0], 0.0));

    apply(&state, cx, Event::Listening);
    // Two levels half-fill the newest bar and scroll it halfway in.
    apply(&state, cx, Event::MicLevel(0.2));
    apply(&state, cx, Event::MicLevel(0.01));
    assert_eq!(tail(cx), (vec![0.0, to_level(0.2)], 0.5));
    // Four complete it: it becomes the newest whole bar, and the next starts.
    apply(&state, cx, Event::MicLevel(0.01));
    apply(&state, cx, Event::MicLevel(0.01));
    assert_eq!(tail(cx), (vec![to_level(0.2), 0.0], 0.0));
}

#[gpui_kit::test]
fn a_dictation_moves_through_the_phases(cx: &mut TestAppContext) {
    let (state, _rx) = setup(cx);
    let dict = |cx: &mut TestAppContext| state.read_with(cx, |e, _| e.dict);

    state.update(cx, |e, _| e.tab = Tab::History);
    apply(&state, cx, Event::LiveReset);
    apply(&state, cx, Event::Phase(Phase::Recording));
    assert_eq!(dict(cx), Dict::Recording);
    // Recording brings the Dictate tab forward.
    assert_eq!(state.read_with(cx, |e, _| e.tab), Tab::Dictate);

    apply(&state, cx, Event::LiveCommit("so the plan".into()));
    apply(&state, cx, Event::LivePartial("is".into()));
    apply(&state, cx, Event::MicLevel(0.1));
    apply(&state, cx, Event::SilenceCountdown(Some(2)));
    state.read_with(cx, |e, _| {
        assert_eq!(e.committed, "so the plan");
        assert_eq!(e.partial, "is");
        assert!(e.level > 0.0);
        assert_eq!(e.countdown, Some(2));
        assert!(!e.overlay_busy);
    });

    apply(&state, cx, Event::Phase(Phase::Transcribing));
    assert_eq!(dict(cx), Dict::Transcribing);
    assert!(state.read_with(cx, |e, _| e.overlay_busy));
    apply(&state, cx, Event::Phase(Phase::Cleaning));
    assert_eq!(dict(cx), Dict::Cleaning);

    // The result comes before the return to idle, which then keeps "done".
    apply(
        &state,
        cx,
        Event::TranscriptionDone("So the plan is.".into()),
    );
    apply(&state, cx, Event::Phase(Phase::Idle));
    state.read_with(cx, |e, _| {
        assert_eq!(e.dict, Dict::Done);
        assert_eq!(e.last, "So the plan is.");
    });
}

#[gpui_kit::test]
fn errors_come_after_idle_and_stay(cx: &mut TestAppContext) {
    let (state, _rx) = setup(cx);
    let dict = |cx: &mut TestAppContext| state.read_with(cx, |e, _| e.dict);

    apply(&state, cx, Event::Phase(Phase::Recording));
    apply(&state, cx, Event::Phase(Phase::Transcribing));
    apply(&state, cx, Event::Phase(Phase::Idle));
    assert_eq!(dict(cx), Dict::Idle);
    apply(
        &state,
        cx,
        Event::TranscriptionError(TranscriptionError::NoSpeech),
    );
    assert_eq!(dict(cx), Dict::ErrNoSpeech);

    apply(
        &state,
        cx,
        Event::TranscriptionError(TranscriptionError::Failed("down".into())),
    );
    state.read_with(cx, |e, _| {
        assert_eq!(e.dict, Dict::ErrServer);
        assert_eq!(e.error, "down");
    });

    apply(&state, cx, Event::NoApiKey);
    assert_eq!(dict(cx), Dict::ErrKey);

    apply(&state, cx, Event::Phase(Phase::Idle));
    assert_eq!(dict(cx), Dict::ErrKey, "idle doesn't clear an error");

    apply(&state, cx, Event::Phase(Phase::Idle));
    apply(&state, cx, Event::MicFailed("gone".into()));
    state.read_with(cx, |e, _| {
        assert_eq!(e.dict, Dict::ErrMic);
        assert_eq!(e.error, "gone");
    });

    apply(
        &state,
        cx,
        Event::InputDeviceChanged(Some("pulse:x".into())),
    );
    state.read_with(cx, |e, _| {
        assert_eq!(e.settings.input_device.as_deref(), Some("pulse:x"))
    });
}

#[gpui_kit::test]
fn the_host_forwards_in_order(cx: &mut TestAppContext) {
    use ears_core::{EventSink, Shell};
    let (tx, rx) = async_channel::unbounded();
    let host = Host::new(tx, FileStore::in_dir(None));
    host.emit(Event::LiveReset);
    host.show_overlay();
    host.set_tray_recording(true);
    host.emit(Event::Phase(Phase::Recording));
    let got: Vec<Msg> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(
        got,
        vec![
            Msg::Event(Event::LiveReset),
            Msg::ShowOverlay,
            Msg::TrayRecording(true),
            Msg::Event(Event::Phase(Phase::Recording)),
        ]
    );
    let _ = cx;
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui_kit::test]
fn every_view_renders(cx: &mut TestAppContext) {
    let (state, _rx) = setup(cx);
    let mut main = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| MainView::new(window, cx));
        main = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let main = main.unwrap();

    let phases = [
        vec![],
        vec![
            Event::Phase(Phase::Recording),
            Event::LiveCommit("hello".into()),
        ],
        vec![Event::SilenceCountdown(Some(1))],
        vec![Event::Phase(Phase::Transcribing)],
        vec![Event::Phase(Phase::Cleaning)],
        vec![
            Event::TranscriptionDone("hello".into()),
            Event::Phase(Phase::Idle),
        ],
        vec![Event::TranscriptionError(TranscriptionError::NoSpeech)],
        vec![Event::MicFailed("gone".into())],
        vec![Event::TranscriptionError(TranscriptionError::Failed(
            "x".into(),
        ))],
        vec![Event::NoApiKey],
    ];
    for events in phases {
        vcx.update(|_, cx| {
            state.update(cx, |e, cx| {
                events.into_iter().for_each(|ev| e.apply(ev, cx))
            })
        });
        draw(vcx);
    }

    // A menu open, then every tab and settings pane.
    main.update(vcx, |m, cx| {
        m.open_menu = Some("banner-mic");
        cx.notify()
    });
    draw(vcx);
    for tab in [Tab::History, Tab::Settings] {
        vcx.update(|_, cx| state.update(cx, |e, cx| e.set_tab(tab, cx)));
        draw(vcx);
    }
    vcx.update(|_, cx| {
        state.update(cx, |e, cx| {
            e.history = vec!["one".into(), "two".into()];
            e.clear_confirm = true;
            e.tab = Tab::History;
            cx.notify();
        })
    });
    draw(vcx);
    for pane in [Pane::Stt, Pane::Llm, Pane::Rec, Pane::Out] {
        vcx.update(|_, cx| {
            state.update(cx, |e, cx| {
                e.open_settings(pane, cx);
                e.settings.cleanup_enabled = pane == Pane::Llm;
                e.settings.postprocess_use_screenshot = true;
            })
        });
        draw(vcx);
    }
    // Adding a server selects it, which rebuilds its fields.
    vcx.update(|_, cx| {
        state.update(cx, |e, cx| {
            e.pane = Pane::Stt;
            e.add_server(ears_core::Role::Stt, cx);
        })
    });
    draw(vcx);
    let ids = main.read_with(vcx, |m, cx| {
        (
            m.settings.servers[0].id.clone(),
            ears(cx).read(cx).settings.stt_selected.clone(),
        )
    });
    assert_eq!(ids.0, ids.1);
}

#[gpui_kit::test]
fn this_device_is_an_option_beside_the_servers(cx: &mut TestAppContext) {
    let (state, _rx) = setup(cx);
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| MainView::new(window, cx));
        gpui_kit::component::Root::new(view, window, cx)
    });
    let servers = state.read_with(vcx, |e, _| e.settings.stt_servers.clone());
    vcx.update(|_, cx| {
        state.update(cx, |e, cx| {
            e.open_settings(Pane::Stt, cx);
            e.select_server(ears_core::Role::Stt, ears_core::DEVICE_ID, cx);
        })
    });
    draw(vcx);
    state.read_with(vcx, |e, _| {
        assert!(e.settings.stt_on_device());
        assert!(e.engine.settings().stt_on_device());
        assert_eq!(e.settings.stt_servers, servers, "the servers stay");
    });
    // Back to a server.
    vcx.update(|_, cx| {
        state.update(cx, |e, cx| {
            e.select_server(ears_core::Role::Stt, &servers[0].id, cx)
        })
    });
    draw(vcx);
    assert!(!state.read_with(vcx, |e, _| e.settings.stt_on_device()));
}

#[gpui_kit::test]
fn the_overlay_renders(cx: &mut TestAppContext) {
    let (state, _rx) = setup(cx);
    let (_view, vcx) = cx.add_window_view(|_, cx| Overlay::new(cx));
    draw(vcx);
    vcx.update(|_, cx| {
        state.update(cx, |e, cx| {
            e.apply(Event::Phase(Phase::Recording), cx);
            e.apply(Event::LiveCommit("so the plan".into()), cx);
            e.apply(Event::LivePartial("is".into()), cx);
        })
    });
    draw(vcx);
    vcx.update(|_, cx| {
        state.update(cx, |e, cx| {
            e.overlay_mics = Some(vec![ears_core::mics::Mic {
                id: "pulse:x".into(),
                label: "Blue Yeti".into(),
            }]);
            cx.notify();
        })
    });
    draw(vcx);
    vcx.update(|_, cx| state.update(cx, |e, cx| e.apply(Event::Phase(Phase::Transcribing), cx)));
    draw(vcx);
}

#[gpui_kit::test]
fn an_overlay_closed_while_opening_does_not_stay(cx: &mut TestAppContext) {
    let (state, _rx) = setup(cx);
    cx.update(|cx| {
        crate::ui::overlay::open(cx);
        crate::ui::overlay::close(cx);
    });
    cx.run_until_parked();
    assert!(state.read_with(cx, |e, _| e.overlay.is_none() && !e.overlay_opening));
    assert!(cx.windows().is_empty());

    // Opening twice makes one window, and it closes again.
    cx.update(|cx| {
        crate::ui::overlay::open(cx);
        crate::ui::overlay::open(cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    cx.update(crate::ui::overlay::close);
    cx.run_until_parked();
    assert!(cx.windows().is_empty());
}

#[gpui_kit::test]
fn showing_the_main_window_twice_opens_one(cx: &mut TestAppContext) {
    let (state, _rx) = setup(cx);
    cx.update(|cx| {
        crate::ui::main::show_main(cx);
        crate::ui::main::show_main(cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert!(state.read_with(cx, |e, _| e.main_window.is_some() && !e.main_opening));
}
