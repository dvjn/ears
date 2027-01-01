// The Dictate tab: record button with its waveform, status line, step
// indicator, and the card with the live or last text and error banners.

use std::time::Duration;

use ears_core::Role;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::main::{MainView, act};
use super::{BtnKind, Choice, Palette, btn, card, dropdown, icon};
use crate::app::{BARS, Dict, Ears, Pane, ears, fmt_time};

fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

/// The status line's text and color.
pub fn status(e: &Ears, p: &Palette) -> (String, Option<Rgba>) {
    let (copy, typed) = (e.settings.auto_copy, e.settings.auto_type);
    match e.dict {
        Dict::Idle => ("Ready".into(), None),
        Dict::Recording => {
            let tail = match e.countdown {
                Some(left) => format!("stopping in {left} s"),
                None => e.mic_label(),
            };
            let time = e
                .started
                .map_or("Starting the mic…".into(), |t| fmt_time(t.elapsed()));
            (format!("{time} · {tail}"), None)
        }
        Dict::Transcribing => ("Transcribing…".into(), None),
        Dict::Cleaning => ("Cleaning up…".into(), None),
        Dict::Done => {
            let text = match (copy, typed) {
                (true, true) => "Copied and typed",
                (false, true) => "Typed",
                (true, false) => "Copied",
                (false, false) => "Done",
            };
            (text.into(), Some(p.ok))
        }
        Dict::ErrNoSpeech => ("No speech detected".into(), Some(p.warn)),
        Dict::ErrMic => ("Microphone unavailable".into(), Some(p.err)),
        Dict::ErrServer => ("Transcription failed".into(), Some(p.err)),
        Dict::ErrKey => ("API key needed".into(), Some(p.err)),
    }
}

/// Listen → Transcribe → (Clean up) → Copy, while a dictation runs or just
/// finished: each step done, current or to come.
pub fn steps(e: &Ears) -> Option<Vec<(&'static str, std::cmp::Ordering)>> {
    let order = [
        Dict::Recording,
        Dict::Transcribing,
        Dict::Cleaning,
        Dict::Done,
    ];
    let at = order.iter().position(|d| *d == e.dict)?;
    let mut defs = vec![
        (Dict::Recording, "Listen"),
        (Dict::Transcribing, "Transcribe"),
    ];
    if e.settings.cleanup_enabled {
        defs.push((Dict::Cleaning, "Clean up"));
    }
    let last = if e.settings.auto_type && !e.settings.auto_copy {
        "Type"
    } else {
        "Copy"
    };
    defs.push((Dict::Done, last));
    Some(
        defs.into_iter()
            .map(|(d, label)| {
                let i = order.iter().position(|o| *o == d).unwrap_or(0);
                let state = if e.dict == Dict::Done {
                    std::cmp::Ordering::Less
                } else {
                    i.cmp(&at)
                };
                (label, state)
            })
            .collect(),
    )
}

fn record_button(e: &Ears, p: &Palette) -> impl IntoElement {
    let recording = e.dict == Dict::Recording;
    let busy = e.dict.busy();
    let (bg, ink, soft) = if recording {
        (p.rec, p.rec_ink, p.rec_soft)
    } else if busy {
        (p.raised, p.text, rgba(0))
    } else {
        (p.accent, p.accent_ink, p.accent_soft)
    };
    let rec = p.rec;
    div()
        .relative()
        .size(px(84.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(soft)
        .when(recording, |d| {
            // The ring that pulses out while recording.
            d.child(
                div()
                    .absolute()
                    .rounded_full()
                    .border_2()
                    .border_color(rec)
                    .with_animation(
                        "ring",
                        Animation::new(Duration::from_millis(1600)).repeat(),
                        |d, t| {
                            let t = 1.0 - (1.0 - t).powi(3);
                            let s = 84.0 * (1.0 + 0.28 * t);
                            let off = (84.0 - s) / 2.0;
                            d.size(px(s))
                                .top(px(off))
                                .left(px(off))
                                .opacity(0.55 * (1.0 - t))
                        },
                    ),
            )
        })
        .child(
            div()
                .id("rec")
                .size(px(72.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(bg)
                .text_color(ink)
                .when(!busy, |d| {
                    d.cursor_pointer().on_click(act(|e, cx| e.toggle(cx)))
                })
                .child(if recording {
                    div()
                        .size(px(22.))
                        .rounded(px(4.))
                        .bg(ink)
                        .into_any_element()
                } else if busy {
                    Spinner::new().color(p.text.into()).into_any_element()
                } else {
                    icon("ears/mic.svg", 28., ink).into_any_element()
                }),
        )
}

fn wave(e: &Ears, p: &Palette, right: bool) -> impl IntoElement {
    let recording = e.dict == Dict::Recording;
    let calm = recording && e.countdown.is_some();
    let n = BARS.len();
    let bars: Vec<(f32, f32)> = (0..n)
        .map(|i| {
            if right {
                (BARS[n - 1 - i], e.shown[n + i])
            } else {
                (BARS[i], e.shown[i])
            }
        })
        .collect();
    let opacity = if !recording {
        0.0
    } else if calm {
        0.4
    } else {
        0.9
    };
    div()
        .flex_1()
        .h(px(44.))
        .flex()
        .items_center()
        .gap(px(3.))
        .when(!right, |d| d.justify_end())
        .children(bars.into_iter().map(|(h, scale)| {
            div()
                .w(px(3.))
                .h(px((h * scale).max(1.)))
                .rounded(px(2.))
                .bg(p.rec)
                .opacity(opacity)
        }))
}

fn banner(
    e: &Ears,
    p: &Palette,
    view: &WeakEntity<MainView>,
    open_menu: Option<&'static str>,
) -> Option<impl IntoElement> {
    if !e.dict.is_error() {
        return None;
    }
    let try_again = || btn("banner-try", "Try again", BtnKind::Primary, p);
    let (text, a, b): (String, Stateful<Div>, Option<Stateful<Div>>) = match e.dict {
        Dict::ErrNoSpeech => (
            "ears heard only silence, so nothing was copied. Check that the right microphone is selected and not muted.".into(),
            try_again().on_click(act(|e, cx| e.toggle(cx))),
            Some(
                btn("banner-b", "Microphone settings", BtnKind::Plain, p)
                    .on_click(act(|e, cx| e.open_settings(Pane::Rec, cx))),
            ),
        ),
        Dict::ErrMic => (
            if e.error.is_empty() {
                "Couldn't open the microphone. Pick another input.".into()
            } else {
                e.error.clone()
            },
            try_again().on_click(act(|e, cx| e.toggle(cx))),
            None,
        ),
        Dict::ErrServer => {
            let name = &e.selected_server(Role::Stt).name;
            let name = if name.is_empty() { "The server" } else { name };
            let msg = if e.error.is_empty() {
                "the recording could not be sent."
            } else {
                &e.error
            };
            let check = if e.settings.stt_on_device() {
                "Open settings"
            } else {
                "Check connection"
            };
            (
                format!("{name}: {msg}"),
                btn("banner-a", check, BtnKind::Primary, p).on_click(act(|e, cx| {
                    e.open_settings(Pane::Stt, cx);
                    e.check(Role::Stt, cx);
                })),
                Some(
                    btn("banner-b", "Try again", BtnKind::Plain, p)
                        .on_click(act(|e, cx| e.toggle(cx))),
                ),
            )
        }
        _ => (
            "The transcription server needs an API key. Add it in Settings.".into(),
            btn("banner-a", "Open settings", BtnKind::Primary, p)
                .on_click(act(|e, cx| e.open_settings(Pane::Stt, cx))),
            None,
        ),
    };
    let mic_picker = (e.dict == Dict::ErrMic).then(|| {
        let toggle_view = view.clone();
        let pick_view = view.clone();
        div().flex_1().min_w_0().child(dropdown(
            "banner-mic",
            &mic_choices(e),
            e.settings.input_device.as_deref().unwrap_or(""),
            px(180.),
            open_menu == Some("banner-mic"),
            true,
            p,
            move |_, cx| MainView::toggle_menu(&toggle_view, "banner-mic", cx),
            move |id, _, cx| {
                MainView::close_menu(&pick_view, cx);
                ears(cx).update(cx, |e, cx| e.pick_mic((!id.is_empty()).then_some(id), cx));
            },
        ))
    });
    Some(
        div()
            .mx(px(10.))
            .mt(px(10.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(6.))
            .bg(if e.dict == Dict::ErrNoSpeech {
                p.warn_soft
            } else {
                p.err_soft
            })
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.))
            .text_size(px(12.5))
            .child(div().text_color(p.text).child(text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .when_some(mic_picker, |d, m| d.child(m))
                    .child(a)
                    .when_some(b, |d, b| d.child(b)),
            ),
    )
}

/// System default, the connected mics, and a saved one that isn't connected.
pub fn mic_choices(e: &Ears) -> Vec<Choice> {
    let mut choices = vec![Choice::new("", "System default")];
    choices.extend(
        e.mics
            .iter()
            .map(|m| Choice::new(m.id.clone(), m.label.clone())),
    );
    if let Some(saved) = &e.settings.input_device
        && !e.mics.iter().any(|m| &m.id == saved)
    {
        choices.push(Choice::new(
            saved.clone(),
            "Saved microphone (not connected)",
        ));
    }
    choices
}

pub fn render(
    e: &Ears,
    p: &Palette,
    view: &WeakEntity<MainView>,
    open_menu: Option<&'static str>,
    scroll: &ScrollHandle,
) -> impl IntoElement {
    let recording = e.dict == Dict::Recording;
    let busy = e.dict.busy();
    let (title, title_color) = status(e, p);

    let mut committed = e.last.clone();
    let mut partial = String::new();
    let mut label = "Last transcription";
    let mut soft = false;
    if recording {
        committed = e.committed.clone();
        partial = if e.partial == "…" {
            String::new()
        } else {
            e.partial.clone()
        };
        if !committed.is_empty() && !partial.is_empty() {
            partial = format!(" {partial}");
        }
        label = "Live";
    } else if busy {
        committed = e.committed.clone();
        label = "As heard";
        soft = true;
    } else if e.dict == Dict::Done {
        label = "Result";
    }
    let meta = (!recording && !busy && !committed.is_empty())
        .then(|| format!("{} words", words(&committed)));
    let has = !format!("{committed}{partial}").trim().is_empty();
    let placeholder = if recording {
        "Listening…"
    } else if busy {
        "Finishing…"
    } else {
        "Nothing transcribed yet."
    };
    let copy_text = format!("{committed}{partial}").trim().to_string();
    let can_copy = has && !recording && !busy;

    let steps_row = steps(e).map(|steps| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .mt(px(6.))
            .h(px(18.))
            .children(steps.into_iter().enumerate().map(|(i, (text, state))| {
                use std::cmp::Ordering::*;
                let (dot, color, weight) = match state {
                    Less => (p.ok, p.dim, FontWeight::NORMAL),
                    Equal => (p.accent, p.text, FontWeight::SEMIBOLD),
                    Greater => (p.line2, p.faint, FontWeight::NORMAL),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(11.5))
                    .text_color(color)
                    .font_weight(weight)
                    .when(i > 0, |d| {
                        d.child(div().w(px(12.)).h(px(1.)).mr(px(1.)).bg(p.line2))
                    })
                    .child(
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .bg(dot)
                            .when(state == Equal, |d| {
                                d.border_2().border_color(p.accent_soft).size(px(10.))
                            }),
                    )
                    .child(text)
            }))
    });

    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(18.))
                .px(px(16.))
                .pb(px(12.))
                .gap(px(3.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .mb(px(4.))
                        .child(wave(e, p, false))
                        .child(record_button(e, p))
                        .child(wave(e, p, true)),
                )
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(px(22.))
                        .when_some(title_color, |d, c| d.text_color(c))
                        .child(title),
                )
                .when_some(steps_row, |d, s| d.child(s)),
        )
        .child(
            card(p)
                .flex_1()
                .min_h_0()
                .mx(px(12.))
                .mb(px(12.))
                .when_some(banner(e, p, view, open_menu), |d, b| d.child(b))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .pt(px(9.))
                        .px(px(12.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.faint)
                                .child(label),
                        )
                        .when(recording, |d| {
                            d.child(div().size(px(7.)).rounded_full().bg(p.rec).with_animation(
                                "live-dot",
                                Animation::new(Duration::from_millis(1200)).repeat(),
                                |d, t| d.opacity(1.0 - 0.75 * (1.0 - (2.0 * t - 1.0).abs())),
                            ))
                        }),
                )
                .child(
                    div()
                        .id("card-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .pt(px(6.))
                        .px(px(12.))
                        .pb(px(8.))
                        .map(|d| {
                            if has {
                                d.child(
                                    div()
                                        .text_size(px(14.))
                                        .line_height(rems(1.55))
                                        .text_color(if soft { p.dim } else { p.text })
                                        .child(
                                            StyledText::new(format!("{committed}{partial}"))
                                                .with_highlights(partial_highlight(
                                                    &committed, &partial, p,
                                                )),
                                        ),
                                )
                            } else {
                                d.child(
                                    div()
                                        .text_size(px(13.5))
                                        .text_color(p.faint)
                                        .child(placeholder),
                                )
                            }
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .pl(px(12.))
                        .pr(px(8.))
                        .py(px(7.))
                        .border_t_1()
                        .border_color(p.line)
                        .child(div().text_size(px(11.5)).text_color(p.faint).children(meta))
                        .child(div().flex_1())
                        .child(
                            super::disabled(
                                btn("copy", "Copy", BtnKind::Plain, p).child(icon(
                                    "ears/copy.svg",
                                    13.,
                                    p.text,
                                )),
                                !can_copy,
                            )
                            .when(can_copy, |d| {
                                d.on_click(act(move |e, cx| e.copy_text(&copy_text, cx)))
                            }),
                        ),
                ),
        )
}

/// The volatile tail in the faint color.
pub fn partial_highlight(
    committed: &str,
    partial: &str,
    p: &Palette,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    if partial.is_empty() {
        return Vec::new();
    }
    let start = committed.len();
    vec![(
        start..start + partial.len(),
        HighlightStyle {
            color: Some(p.faint.into()),
            ..Default::default()
        },
    )]
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn word_count() {
        assert_eq!(words("  so the plan  "), 3);
        assert_eq!(words(""), 0);
    }
}
