// The Settings tab: four panes (transcription, clean-up, recording, output).
// Every change saves at once; text fields commit on Enter or when they lose
// focus, like the web UI's change events.

use ears_core::{CaptureMethod, DEVICE_ID, Role};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::dictate::mic_choices;
use super::main::{MainView, act};
use super::{Choice, Palette, card, dropdown, hint, icon_btn, label, row, rule};
use crate::app::{Ears, Pane, StatusKind, ears, role_index};

const LANGUAGES: [(&str, &str); 14] = [
    ("auto", "Auto-detect"),
    ("en", "English"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("ja", "Japanese"),
    ("zh", "Chinese"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("ko", "Korean"),
    ("it", "Italian"),
    ("nl", "Dutch"),
    ("ar", "Arabic"),
    ("hi", "Hindi"),
];

const KEY_SAVED: &str = "••••••••";

/// A server URL without the scheme and `/v1`, for the list rows.
pub fn host_of(url: &str) -> String {
    let url = url.trim();
    let url = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let url = url.trim_end_matches('/');
    let url = url.strip_suffix("/v1").unwrap_or(url);
    let url = url.trim_end_matches('/');
    if url.is_empty() {
        "no address yet".into()
    } else {
        url.into()
    }
}

/// Clamp a typed number, falling back when it isn't one.
pub fn clamp_int(text: &str, min: i64, max: i64, fallback: i64) -> i64 {
    text.trim()
        .parse::<i64>()
        .map(|v| v.clamp(min, max))
        .unwrap_or(fallback)
}

fn commits(ev: &InputEvent) -> bool {
    matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. })
}

/// The fields of the selected server of one role.
pub struct ServerInputs {
    pub id: String,
    pub name: Entity<InputState>,
    pub url: Entity<InputState>,
    pub key: Entity<InputState>,
    _subs: Vec<Subscription>,
}

impl ServerInputs {
    fn new(role: Role, window: &mut Window, cx: &mut Context<MainView>) -> Self {
        let e = ears(cx);
        let srv = e.read(cx).selected_server(role).clone();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Name")
                .default_value(srv.name.clone())
        });
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://…/v1")
                .default_value(srv.url.clone())
        });
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(if srv.api_key.is_empty() {
                    "none"
                } else {
                    KEY_SAVED
                })
        });
        let subs = vec![
            cx.subscribe_in(&name, window, move |_, s, ev, _, cx| {
                if commits(ev) {
                    let v = s.read(cx).value().to_string();
                    ears(cx).update(cx, |e, cx| e.set_server_name(role, &v, cx));
                }
            }),
            cx.subscribe_in(&url, window, move |_, s, ev, _, cx| {
                if commits(ev) {
                    let v = s.read(cx).value().to_string();
                    ears(cx).update(cx, |e, cx| e.set_server_url(role, &v, cx));
                }
            }),
            cx.subscribe_in(&key, window, move |_, s, ev, window, cx| {
                if commits(ev) {
                    let v = s.read(cx).value().to_string();
                    if ears(cx).update(cx, |e, cx| e.set_server_key(role, &v, cx)) {
                        s.update(cx, |s, cx| {
                            s.set_value("", window, cx);
                            s.set_placeholder(KEY_SAVED, window, cx);
                        });
                    }
                }
            }),
        ];
        ServerInputs {
            id: srv.id,
            name,
            url,
            key,
            _subs: subs,
        }
    }
}

pub struct SettingsInputs {
    pub servers: [ServerInputs; 2],
    pub prompt: Entity<TextareaState>,
    pub silence: Entity<InputState>,
    pub maxdur: Entity<InputState>,
    pub histlimit: Entity<InputState>,
    _subs: Vec<Subscription>,
}

fn number_input(
    value: impl ToString,
    window: &mut Window,
    cx: &mut Context<MainView>,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()))
}

impl SettingsInputs {
    pub fn new(window: &mut Window, cx: &mut Context<MainView>) -> Self {
        let s = ears(cx).read(cx).settings.clone();
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(5)
                .default_value(s.postprocess_prompt.clone())
        });
        let silence = number_input(s.silence_stop_secs, window, cx);
        let maxdur = number_input(s.max_duration_secs, window, cx);
        let histlimit = number_input(s.history_limit, window, cx);

        type Apply = fn(&mut ears_core::Settings, i64);
        let number = |state: &Entity<InputState>,
                      (min, max, fallback): (i64, i64, i64),
                      apply: Apply,
                      window: &mut Window,
                      cx: &mut Context<MainView>| {
            cx.subscribe_in(state, window, move |_, s, ev, window, cx| {
                if !commits(ev) {
                    return;
                }
                let n = clamp_int(&s.read(cx).value(), min, max, fallback);
                s.update(cx, |s, cx| {
                    if s.value() != n.to_string() {
                        s.set_value(n.to_string(), window, cx)
                    }
                });
                ears(cx).update(cx, |e, cx| {
                    e.edit(cx, |s| apply(s, n));
                });
            })
        };
        let subs = vec![
            cx.subscribe_in(&prompt, window, |_, s, ev: &InputEvent, _, cx| {
                if commits(ev) && !matches!(ev, InputEvent::PressEnter { .. }) {
                    let v = s.read(cx).value().trim().to_string();
                    ears(cx).update(cx, |e, cx| {
                        if e.settings.postprocess_prompt != v {
                            e.edit(cx, |s| s.postprocess_prompt = v);
                        }
                    });
                }
            }),
            number(
                &silence,
                (0, 60, 3),
                |s, n| s.silence_stop_secs = n as u32,
                window,
                cx,
            ),
            number(
                &maxdur,
                (5, 600, 120),
                |s, n| s.max_duration_secs = n as u32,
                window,
                cx,
            ),
            number(
                &histlimit,
                (1, 9999, 10),
                |s, n| s.history_limit = n as usize,
                window,
                cx,
            ),
        ];
        SettingsInputs {
            servers: [
                ServerInputs::new(Role::Stt, window, cx),
                ServerInputs::new(Role::Llm, window, cx),
            ],
            prompt,
            silence,
            maxdur,
            histlimit,
            _subs: subs,
        }
    }

    /// Rebuild a server's fields when another server is selected.
    pub fn sync(&mut self, window: &mut Window, cx: &mut Context<MainView>) {
        for role in [Role::Stt, Role::Llm] {
            let ix = role_index(role);
            let selected = ears(cx).read(cx).selected_server(role).id.clone();
            if self.servers[ix].id != selected {
                self.servers[ix] = ServerInputs::new(role, window, cx);
            }
        }
    }
}

fn sub_tabs(e: &Ears, p: &Palette) -> impl IntoElement {
    let panes = [
        (Pane::Stt, "Transcription", Some(Role::Stt)),
        (Pane::Llm, "Clean-up", Some(Role::Llm)),
        (Pane::Rec, "Recording", None),
        (Pane::Out, "Output", None),
    ];
    div()
        .flex_none()
        .flex()
        .gap(px(4.))
        .px(px(12.))
        .pt(px(10.))
        .pb(px(6.))
        .children(panes.into_iter().map(|(pane, text, role)| {
            let on = e.pane == pane;
            let dot = role.and_then(|role| {
                let st = &e.status[role_index(role)];
                let show = matches!(st.kind, StatusKind::Warn | StatusKind::Err)
                    && (role == Role::Stt || e.settings.cleanup_enabled);
                show.then_some(if st.kind == StatusKind::Err {
                    p.err
                } else {
                    p.warn
                })
            });
            let (raised, hover_text) = (p.raised, p.text);
            div()
                .id(text)
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .when(on, |d| d.bg(p.accent_soft).text_color(p.accent))
                .when(!on, |d| {
                    d.text_color(p.dim)
                        .hover(move |s| s.bg(raised).text_color(hover_text))
                })
                .on_click(act(move |e, cx| {
                    e.pane = pane;
                    cx.notify();
                }))
                .child(text)
                .when_some(dot, |d, c| d.child(div().size(px(6.)).rounded_full().bg(c)))
        }))
}

/// A one-line input as tall as the dropdowns and buttons.
fn text_input(state: &Entity<InputState>) -> Input {
    Input::new(state).small().h(px(28.)).text_size(px(12.5))
}

fn field(label_text: &'static str, input: impl IntoElement, p: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .w(px(120.))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(label(label_text, p)),
        )
        .child(div().flex_1().min_w_0().child(input))
}

fn status_line(e: &Ears, role: Role, p: &Palette) -> impl IntoElement {
    let st = &e.status[role_index(role)];
    let (color, dot) = match st.kind {
        StatusKind::Ok => (p.text, Some(p.ok)),
        StatusKind::Warn => (p.warn, Some(p.warn)),
        StatusKind::Err => (p.err, Some(p.err)),
        StatusKind::Idle => (p.dim, Some(p.line2)),
        StatusKind::Busy => (p.dim, None),
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(12.5))
        .text_color(color)
        .child(match dot {
            Some(c) => div()
                .size(px(8.))
                .flex_none()
                .rounded_full()
                .bg(c)
                .into_any_element(),
            None => Spinner::new()
                .xsmall()
                .color(p.dim.into())
                .into_any_element(),
        })
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(st.text.clone()),
        )
}

/// The refresh button beside a status line.
fn recheck(role: Role, tag: &'static str, p: &Palette) -> impl IntoElement {
    icon_btn((tag, 2000usize), "ears/refresh.svg", 14., false, p)
        .border_1()
        .border_color(p.line)
        .bg(p.bg)
        .on_click(act(move |e, cx| e.check(role, cx)))
}

/// Transcription inside the app, listed after the servers. It has nothing to
/// configure and can't be removed.
fn device_item(e: &Ears, p: &Palette) -> impl IntoElement {
    let on = e.settings.stt_on_device();
    let accent = p.accent;
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .border_b_1()
        .border_color(p.line)
        .when(on, |d| d.bg(if p.dark { p.raised } else { p.accent_soft }))
        .child(
            div()
                .id("stt-device")
                .group("sl-device")
                .h(px(40.))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .cursor_pointer()
                .on_click(act(|e, cx| e.select_server(Role::Stt, DEVICE_ID, cx)))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .group_hover("sl-device", move |s| s.text_color(accent))
                        .child("This device"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .text_color(p.faint)
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child("no server, English only"),
                ),
        )
        .when(on, |d| {
            d.child(
                div()
                    .px(px(12.))
                    .pb(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(status_line(e, Role::Stt, p))
                    .child(recheck(Role::Stt, "stt-device-check", p)),
            )
        })
}

fn server_list(e: &Ears, role: Role, inputs: &ServerInputs, p: &Palette) -> impl IntoElement {
    let servers = e.servers(role).to_vec();
    let selected = e.selected_server(role).id.clone();
    let many = servers.len() > 1;
    let tag = match role {
        Role::Stt => "stt",
        Role::Llm => "llm",
    };
    let items = servers.into_iter().enumerate().map(|(i, srv)| {
        let on = srv.id == selected;
        let group: SharedString = format!("sl-{tag}-{i}").into();
        let id = srv.id.clone();
        let del_id = srv.id.clone();
        let accent = p.accent;
        let mut item = div()
            .group(group.clone())
            .flex()
            .flex_col()
            .min_w_0()
            .border_b_1()
            .border_color(p.line)
            .when(on, |d| d.bg(if p.dark { p.raised } else { p.accent_soft }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pr(px(8.))
                    .min_w_0()
                    .child(
                        div()
                            .id((tag, i))
                            .flex_1()
                            .min_w_0()
                            .h(px(40.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(12.))
                            .cursor_pointer()
                            .on_click(act(move |e, cx| e.select_server(role, &id, cx)))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.6))
                                    .font_weight(FontWeight::MEDIUM)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .group_hover(group.clone(), move |s| s.text_color(accent))
                                    .child(if srv.name.is_empty() {
                                        "Unnamed".to_string()
                                    } else {
                                        srv.name.clone()
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .text_color(p.faint)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(host_of(&srv.url)),
                            ),
                    )
                    .when(many, |d| {
                        d.child(
                            icon_btn((tag, i + 1000), "ears/trash.svg", 14., true, p)
                                .when(!on, |b| {
                                    b.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.))
                                })
                                .on_click(act(move |e, cx| e.remove_server(role, &del_id, cx))),
                        )
                    }),
            );
        if on {
            item = item.child(
                div()
                    .px(px(12.))
                    .pt(px(4.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .min_w_0()
                    .child(field("Name", text_input(&inputs.name), p))
                    .child(field("Server URL", text_input(&inputs.url), p))
                    .child(field("API key", text_input(&inputs.key), p))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .pt(px(4.))
                            .child(status_line(e, role, p))
                            .child(recheck(role, tag, p)),
                    ),
            );
        }
        item
    });
    let raised = p.raised;
    let device = (role == Role::Stt).then(|| device_item(e, p));
    card(p).children(items).children(device).child(
        div()
            .id((tag, 3000usize))
            .h(px(38.))
            .flex()
            .items_center()
            .px(px(12.))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.accent)
            .cursor_pointer()
            .hover(move |s| s.bg(raised))
            .on_click(act(move |e, cx| e.add_server(role, cx)))
            .child("+ Add server"),
    )
}

/// The model picker, when the server offers a choice.
#[allow(clippy::too_many_arguments)]
fn model_row(
    e: &Ears,
    role: Role,
    p: &Palette,
    view: &WeakEntity<MainView>,
    open_menu: Option<&'static str>,
    hint_text: Option<SharedString>,
) -> Option<Div> {
    let st = &e.status[role_index(role)];
    let models = if matches!(st.kind, StatusKind::Ok | StatusKind::Busy) {
        st.models.clone()
    } else {
        Vec::new()
    };
    if models.len() < 2 {
        return None;
    }
    let choices: Vec<Choice> = models
        .iter()
        .map(|m| {
            let text = if st.cleanup.contains(m) {
                format!("{m} (dictation only)")
            } else {
                m.clone()
            };
            Choice::new(m.clone(), text)
        })
        .collect();
    let id = match role {
        Role::Stt => "stt-model",
        Role::Llm => "llm-model",
    };
    let (tv, pv) = (view.clone(), view.clone());
    Some(row("Model", hint_text, p).child(dropdown(
        id,
        &choices,
        &e.selected_server(role).model,
        px(236.),
        open_menu == Some(id),
        true,
        p,
        move |_, cx| MainView::toggle_menu(&tv, id, cx),
        move |m, _, cx| {
            MainView::close_menu(&pv, cx);
            ears(cx).update(cx, |e, cx| e.set_model(role, m, cx));
        },
    )))
}

fn stt_pane(
    e: &Ears,
    p: &Palette,
    view: &WeakEntity<MainView>,
    open_menu: Option<&'static str>,
    inputs: &SettingsInputs,
) -> Div {
    let languages: Vec<Choice> = LANGUAGES.iter().map(|(v, l)| Choice::new(*v, *l)).collect();
    let current = e.settings.language.clone().unwrap_or_else(|| "auto".into());
    let (tv, pv) = (view.clone(), view.clone());
    let mut grp = card(p);
    if let Some(r) = model_row(e, Role::Stt, p, view, open_menu, None) {
        grp = grp.child(r).child(rule(p));
    }
    grp = if e.settings.stt_on_device() {
        // The saved language stays for the servers.
        grp.child(
            row("Language", None, p)
                .child(div().text_size(px(12.5)).text_color(p.dim).child("English")),
        )
    } else {
        grp.child(row("Language", None, p).child(dropdown(
            "lang",
            &languages,
            &current,
            px(236.),
            open_menu == Some("lang"),
            true,
            p,
            move |_, cx| MainView::toggle_menu(&tv, "lang", cx),
            move |v, _, cx| {
                MainView::close_menu(&pv, cx);
                ears(cx).update(cx, |e, cx| {
                    e.edit(cx, |s| s.language = (v != "auto").then_some(v));
                });
            },
        )))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(server_list(e, Role::Stt, &inputs.servers[0], p))
        .child(grp)
}

fn switch(
    id: &'static str,
    on: bool,
    enabled: bool,
    p: &Palette,
    f: impl Fn(&mut Ears, bool, &mut Context<Ears>) + 'static,
) -> Switch {
    Switch::new(id)
        .checked(on)
        .color(p.accent)
        .disabled(!enabled)
        .on_change(move |v, _, cx| {
            let v = *v;
            ears(cx).update(cx, |e, cx| f(e, v, cx));
        })
}

fn llm_pane(
    e: &Ears,
    p: &Palette,
    view: &WeakEntity<MainView>,
    open_menu: Option<&'static str>,
    inputs: &SettingsInputs,
) -> Div {
    let on = e.settings.cleanup_enabled;
    let tuned = e.cleanup_tuned();
    let screen = e.settings.postprocess_use_screenshot && !tuned;
    let captures = [
        Choice::new("auto", "Auto"),
        Choice::new("portal", "Desktop portal"),
        Choice::new("grim", "grim"),
    ];
    let capture = match e.settings.screenshot_method {
        CaptureMethod::Auto => "auto",
        CaptureMethod::Portal => "portal",
        CaptureMethod::Grim => "grim",
    };
    let (tv, pv) = (view.clone(), view.clone());

    let mut rest = div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(10.))
        .min_w_0()
        .child(server_list(e, Role::Llm, &inputs.servers[1], p));
    if let Some(r) = model_row(
        e,
        Role::Llm,
        p,
        view,
        open_menu,
        tuned.then(|| "Dictation only".into()),
    ) {
        rest = rest.child(card(p).child(r));
    }
    let mut screen_grp = card(p).child(
        row(
            "Read the screen",
            Some("Takes a screenshot so on-screen names and jargon are spelled right".into()),
            p,
        )
        .child(switch("screen", screen, !tuned, p, |e, v, cx| {
            e.edit(cx, |s| s.postprocess_use_screenshot = v);
        })),
    );
    if screen {
        screen_grp = screen_grp.child(rule(p)).child(
            row(
                "Capture method",
                Some("How the screenshot is taken (Linux)".into()),
                p,
            )
            .child(dropdown(
                "capture",
                &captures,
                capture,
                px(176.),
                open_menu == Some("capture"),
                !tuned,
                p,
                move |_, cx| MainView::toggle_menu(&tv, "capture", cx),
                move |v, _, cx| {
                    MainView::close_menu(&pv, cx);
                    let method = match v.as_str() {
                        "portal" => CaptureMethod::Portal,
                        "grim" => CaptureMethod::Grim,
                        _ => CaptureMethod::Auto,
                    };
                    ears(cx).update(cx, |e, cx| {
                        e.edit(cx, |s| s.screenshot_method = method);
                    });
                },
            )),
        );
    }
    rest = rest.child(screen_grp).child(
        card(p).child(
            div()
                .flex()
                .flex_col()
                .gap(px(7.))
                .px(px(12.))
                .py(px(9.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(label("Instructions", p))
                        .child(hint(
                            if tuned {
                                "Not used by this model"
                            } else {
                                "Tells the model how to clean up the transcript"
                            },
                            p,
                        )),
                )
                .child(
                    Textarea::new(&inputs.prompt)
                        .small()
                        .h(px(118.))
                        .disabled(tuned),
                ),
        ),
    );
    if !on {
        // Dim in place and ignore the pointer while clean-up is off.
        rest = rest.opacity(0.4).child(
            div()
                .id("llm-off")
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .occlude(),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            card(p).child(
                row(
                    "Clean up transcripts",
                    Some("A language model fixes the text before it is copied".into()),
                    p,
                )
                .child(switch("llm-on", on, true, p, |e, v, cx| {
                    e.set_cleanup(v, cx)
                })),
            ),
        )
        .child(rest)
}

fn number(input: &Entity<InputState>, unit: bool, p: &Palette) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().w(px(62.)).child(text_input(input)))
        .when(unit, |d| {
            d.child(div().text_size(px(12.)).text_color(p.faint).child("s"))
        })
}

fn rec_pane(
    e: &Ears,
    p: &Palette,
    view: &WeakEntity<MainView>,
    open_menu: Option<&'static str>,
    inputs: &SettingsInputs,
) -> Div {
    let (tv, pv) = (view.clone(), view.clone());
    let loading = e.mics_loading;
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            card(p).child(
                row(
                    "Microphone",
                    Some("Also switchable from the overlay while recording".into()),
                    p,
                )
                .child(dropdown(
                    "mic",
                    &mic_choices(e),
                    e.settings.input_device.as_deref().unwrap_or(""),
                    px(176.),
                    open_menu == Some("mic"),
                    true,
                    p,
                    move |_, cx| MainView::toggle_menu(&tv, "mic", cx),
                    move |id, _, cx| {
                        MainView::close_menu(&pv, cx);
                        ears(cx).update(cx, |e, cx| e.pick_mic((!id.is_empty()).then_some(id), cx));
                    },
                ))
                .child(super::disabled(
                    icon_btn("mic-refresh", "ears/refresh.svg", 14., false, p)
                        .when(!loading, |b| b.on_click(act(|e, cx| e.load_devices(cx)))),
                    loading,
                )),
            ),
        )
        .child(
            card(p)
                .child(
                    row(
                        "Stop after silence",
                        Some("Ends the recording by itself. 0 turns this off".into()),
                        p,
                    )
                    .child(number(&inputs.silence, true, p)),
                )
                .child(rule(p))
                .child(
                    row(
                        "Longest recording",
                        Some("Always stops after this long".into()),
                        p,
                    )
                    .child(number(&inputs.maxdur, true, p)),
                ),
        )
        .child(
            card(p).child(
                row(
                    "Hotkey",
                    Some("Bind this command in your desktop's shortcut settings".into()),
                    p,
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.line)
                        .text_size(px(12.))
                        .font_family("monospace")
                        .child("ears toggle"),
                )
                .child(
                    icon_btn("copy-cmd", "ears/copy.svg", 13., false, p)
                        .on_click(act(|e, cx| e.copy_text("ears toggle", cx))),
                ),
            ),
        )
}

fn out_pane(e: &Ears, p: &Palette, inputs: &SettingsInputs) -> Div {
    let s = &e.settings;
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            card(p)
                .child(
                    row(
                        "Copy to clipboard",
                        Some("Ready to paste when the dictation ends".into()),
                        p,
                    )
                    .child(switch("autocopy", s.auto_copy, true, p, |e, v, cx| {
                        e.edit(cx, |s| s.auto_copy = v);
                    })),
                )
                .child(rule(p))
                .child(
                    row(
                        "Type at the cursor",
                        Some("Types the text into the focused window".into()),
                        p,
                    )
                    .child(switch("autotype", s.auto_type, true, p, |e, v, cx| {
                        e.edit(cx, |s| s.auto_type = v);
                    })),
                )
                .when(!s.auto_copy && !s.auto_type, |d| {
                    d.child(rule(p)).child(
                        div()
                            .px(px(12.))
                            .py(px(9.))
                            .text_size(px(12.))
                            .text_color(p.warn)
                            .child(
                                "With both off, a dictation only shows up in this window and in History.",
                            ),
                    )
                }),
        )
        .child(
            card(p).child(
                row("History size", Some("How many past dictations to keep".into()), p)
                    .child(number(&inputs.histlimit, false, p)),
            ),
        )
}

pub fn render(
    e: &Ears,
    p: &Palette,
    view: &WeakEntity<MainView>,
    open_menu: Option<&'static str>,
    inputs: &SettingsInputs,
) -> impl IntoElement {
    let pane = match e.pane {
        Pane::Stt => stt_pane(e, p, view, open_menu, inputs),
        Pane::Llm => llm_pane(e, p, view, open_menu, inputs),
        Pane::Rec => rec_pane(e, p, view, open_menu, inputs),
        Pane::Out => out_pane(e, p, inputs),
    };
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(sub_tabs(e, p))
        .child(
            div()
                .id("s-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(12.))
                .pt(px(4.))
                .pb(px(12.))
                .child(pane),
        )
        .child(
            div()
                .flex_none()
                .h(px(28.))
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(16.))
                .border_t_1()
                .border_color(p.line)
                .text_size(px(11.5))
                .text_color(p.faint)
                .child(if e.saved {
                    div()
                        .text_color(p.ok)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Saved")
                } else {
                    div().child("Changes save automatically")
                })
                .child(div().flex_1())
                .child(concat!("ears ", env!("CARGO_PKG_VERSION"))),
        )
}

#[cfg(test)]
mod tests {
    use super::{clamp_int, host_of};

    #[test]
    fn hosts_drop_scheme_and_v1() {
        assert_eq!(host_of("http://localhost:13278/v1"), "localhost:13278");
        assert_eq!(host_of("https://api.openai.com/v1/"), "api.openai.com");
        assert_eq!(host_of("  "), "no address yet");
    }

    #[test]
    fn numbers_clamp() {
        assert_eq!(clamp_int("90", 0, 60, 3), 60);
        assert_eq!(clamp_int("x", 0, 60, 3), 3);
        assert_eq!(clamp_int(" 7 ", 5, 600, 120), 7);
    }
}
