// The recording overlay: a translucent strip at the bottom of the screen with
// the waveform, the clock, a microphone picker and a stop button, and the
// live captions above it. A layer-shell surface on Wayland (no focus, clicks
// pass through outside the panel), a plain pop-up window elsewhere.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::dictate::partial_highlight;
use super::{Palette, icon, palette};
use crate::app::{Ears, ears, fmt_time};

const W: f32 = 720.;
const H: f32 = 200.;

pub struct Overlay {
    _sub: Subscription,
}

impl Overlay {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Overlay {
            _sub: cx.observe(&ears(cx), |_, _, cx| cx.notify()),
        }
    }
}

fn options(kind: WindowKind, bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // On macOS a title bar, even a transparent one, brings the close,
        // minimize and zoom buttons.
        titlebar: (!cfg!(target_os = "macos")).then(|| TitlebarOptions {
            title: Some("ears - live".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        focus: false,
        show: true,
        kind,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(ears_core::APP_ID.into()),
        ..Default::default()
    }
}

/// Bottom-center of the primary display, 90 px up (best-effort: some
/// compositors place windows themselves).
fn bottom_center(cx: &App) -> Bounds<Pixels> {
    let size = size(px(W), px(H));
    match cx.primary_display() {
        Some(display) => {
            let screen = display.bounds();
            let x = screen.origin.x + (screen.size.width - size.width) / 2.;
            let y = screen.origin.y + screen.size.height - size.height - px(90.);
            Bounds::new(point(x.max(px(0.)), y.max(px(0.))), size)
        }
        None => Bounds::centered(None, size, cx),
    }
}

pub fn open(cx: &mut App) {
    let state = ears(cx);
    state.update(cx, |e, _| e.overlay_wanted = true);
    if let Some(h) = state.read(cx).overlay
        && h.update(cx, |_, _, _| ()).is_ok()
    {
        return;
    }
    if state.update(cx, |e, _| std::mem::replace(&mut e.overlay_opening, true)) {
        return;
    }
    let build = |window: &mut Window, cx: &mut App| {
        // Only the panel takes pointer input; the rest clicks through.
        window.set_input_region(Some(&[Bounds::new(
            point(px(12.), px(12.)),
            size(px(W - 24.), px(H - 24.)),
        )]));
        cx.new(Overlay::new)
    };
    let bounds = bottom_center(cx);
    cx.spawn(async move |cx| {
        let res = open_window(cx, bounds, build).await;
        cx.update(|cx| {
            let wanted = state.update(cx, |e, _| {
                e.overlay_opening = false;
                e.overlay_wanted
            });
            match res {
                Ok(h) => {
                    state.update(cx, |e, _| e.overlay = Some(h.into()));
                    // Closed while it was opening.
                    if !wanted {
                        close(cx);
                    }
                }
                Err(err) => eprintln!("overlay: {err:#}"),
            }
        });
    })
    .detach();
}

#[cfg(target_os = "linux")]
async fn open_window(
    cx: &mut AsyncApp,
    bounds: Bounds<Pixels>,
    build: impl Fn(&mut Window, &mut App) -> Entity<Overlay> + Copy + 'static,
) -> Result<WindowHandle<Overlay>> {
    use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
    let xdg = std::env::var("EARS_OVERLAY").as_deref() == Ok("xdg")
        || std::env::var_os("WAYLAND_DISPLAY").is_none();
    if xdg {
        return popup(cx, bounds, build).await;
    }
    let layer = WindowKind::LayerShell(LayerShellOptions {
        namespace: "ears-live".into(),
        layer: Layer::Overlay,
        anchor: Anchor::BOTTOM,
        margin: Some((px(0.), px(0.), px(78.), px(0.))),
        keyboard_interactivity: KeyboardInteractivity::None,
        ..Default::default()
    });
    match cx
        .update(|cx| cx.open_window(options(layer, bounds), build))
        .await
    {
        Ok(h) => Ok(h),
        Err(err) => {
            eprintln!("overlay: layer-shell failed ({err:#}), using a pop-up window");
            popup(cx, bounds, build).await
        }
    }
}

#[cfg(not(target_os = "linux"))]
async fn open_window(
    cx: &mut AsyncApp,
    bounds: Bounds<Pixels>,
    build: impl Fn(&mut Window, &mut App) -> Entity<Overlay> + Copy + 'static,
) -> Result<WindowHandle<Overlay>> {
    popup(cx, bounds, build).await
}

async fn popup(
    cx: &mut AsyncApp,
    bounds: Bounds<Pixels>,
    build: impl Fn(&mut Window, &mut App) -> Entity<Overlay> + Copy + 'static,
) -> Result<WindowHandle<Overlay>> {
    cx.update(|cx| cx.open_window(options(WindowKind::PopUp, bounds), build))
        .await
}

pub fn close(cx: &mut App) {
    let handle = ears(cx).update(cx, |e, _| {
        e.overlay_wanted = false;
        e.overlay.take()
    });
    if let Some(h) = handle {
        // Deferred: when the overlay's own stop button leads here, the
        // overlay window is mid-dispatch and can't be updated yet.
        cx.defer(move |cx| {
            if let Err(err) = h.update(cx, |_, w, _| w.remove_window()) {
                eprintln!("overlay: close failed: {err:#}");
            }
        });
    }
}

fn act(
    f: impl Fn(&mut Ears, &mut Context<Ears>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, _, cx| ears(cx).update(cx, |e, cx| f(e, cx))
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(window);
        let e = ears(cx).read(cx);
        let busy = e.overlay_busy;
        // Same colors as the live window's CSS: its panel is the bg tone.
        let panel = if p.dark { rgb(0x17181b) } else { rgb(0xffffff) };
        let line = if p.dark { rgb(0x383b43) } else { p.line };
        let tail = if e.partial == "…" {
            String::new()
        } else {
            e.partial.clone()
        };
        let partial = if !e.committed.is_empty() && !tail.is_empty() {
            format!(" {tail}")
        } else {
            tail
        };
        let caption = format!("{}{partial}", e.committed);
        let show_caption = !caption.trim().is_empty() && e.overlay_mics.is_none();
        let picker_open = e.overlay_mics.is_some();
        let (raised, text) = (p.raised, p.text);

        let mic_picker = e.overlay_mics.as_ref().map(|mics| {
            let current = e.settings.input_device.clone().unwrap_or_default();
            let mut options = vec![(String::new(), "System default".to_string())];
            options.extend(mics.iter().map(|m| (m.id.clone(), m.label.clone())));
            div()
                .id("pop")
                .w_full()
                .max_h(px(120.))
                .overflow_y_scroll()
                .p(px(6.))
                .rounded(px(10.))
                .bg(panel)
                .border_1()
                .border_color(line)
                .shadow_lg()
                .grid()
                .grid_cols(4)
                .gap(px(4.))
                .children(options.into_iter().enumerate().map(|(i, (id, label))| {
                    let cur = id == current;
                    div()
                        .id(("mic", i))
                        .h(px(30.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .map(|d| {
                            if cur {
                                d.bg(p.accent_soft)
                                    .text_color(p.accent)
                                    .font_weight(FontWeight::SEMIBOLD)
                            } else {
                                d.text_color(p.dim)
                                    .hover(move |s| s.bg(raised).text_color(text))
                            }
                        })
                        .on_click(act(move |e, cx| {
                            e.switch_mic((!id.is_empty()).then(|| id.clone()), cx)
                        }))
                        .child(label)
                }))
        });

        div()
            .size_full()
            .p(px(12.))
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .gap(px(10.))
            .text_color(p.text)
            .text_size(px(13.))
            .when(show_caption, |d| {
                d.child(
                    div()
                        .max_w(px(640.))
                        .max_h(px(64.))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .justify_end()
                        .bg(panel)
                        .rounded(px(10.))
                        .px(px(16.))
                        .py(px(6.))
                        .shadow_lg()
                        .text_size(px(17.))
                        .line_height(px(26.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_center()
                        .child(
                            StyledText::new(caption.clone()).with_highlights(partial_highlight(
                                &e.committed,
                                &partial,
                                &p,
                            )),
                        ),
                )
            })
            .when_some(mic_picker, |d, m| d.child(m))
            .child(
                div()
                    .w_full()
                    .h(px(44.))
                    .flex_none()
                    .rounded(px(10.))
                    .bg(panel)
                    .border_1()
                    .border_color(line)
                    .shadow_lg()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .child(
                        div()
                            .relative()
                            .size(px(22.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .path("ears/mark.svg")
                                    .size(px(22.))
                                    .text_color(p.text),
                            )
                            .child(div().size(px(7.)).rounded_full().bg(if busy {
                                p.line2
                            } else {
                                p.rec
                            })),
                    )
                    .child(waveform(e, busy, &p))
                    .when_some(e.started, |d, t| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.dim)
                                .child(fmt_time(t.elapsed())),
                        )
                    })
                    .child(
                        div()
                            .id("mic")
                            .size(px(32.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(picker_open, |d| d.bg(raised))
                            .hover(move |s| s.bg(raised))
                            .when(!busy, |d| {
                                d.on_click(act(|e, cx| e.toggle_overlay_mics(cx)))
                            })
                            .child(icon(
                                "ears/mic.svg",
                                15.,
                                if picker_open { p.text } else { p.dim },
                            )),
                    )
                    .child(
                        div()
                            .id("stop")
                            .size(px(32.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .bg(if busy { p.raised } else { p.rec })
                            .when(!busy, |d| {
                                d.cursor_pointer().on_click(act(|e, cx| e.toggle(cx)))
                            })
                            .child(div().size(px(10.)).rounded(px(2.)).bg(if busy {
                                p.faint
                            } else {
                                white().into()
                            })),
                    ),
            )
    }
}

/// Bar width plus gap: the distance the waveform scrolls per bar.
const BAR_PITCH: f32 = 6.;

/// The level history, newest on the right, sliding left as each bar scrolls
/// in. Until the microphone is heard there is nothing to draw, and no clock,
/// so nobody speaks into a microphone that isn't on yet.
fn waveform(e: &Ears, busy: bool, p: &Palette) -> Div {
    let area = div()
        .flex_1()
        .min_w_0()
        .h(px(32.))
        .relative()
        .overflow_hidden();
    if e.started.is_none() {
        return area
            .flex()
            .items_center()
            .text_size(px(13.))
            .text_color(p.faint)
            .child("Starting the microphone…");
    }
    let color = if busy { p.line2 } else { p.accent };
    area.child(
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-(1. - e.overlay_scroll()) * BAR_PITCH))
            .flex()
            .items_center()
            .gap(px(BAR_PITCH - 3.))
            .children(e.overlay_bars().map(|v| {
                div()
                    .w(px(3.))
                    .h(px((3. + v * 29.).round()))
                    .flex_none()
                    .rounded(px(2.))
                    .bg(color)
            })),
    )
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn no_window_buttons_on_macos() {
        let options = super::options(gpui_kit::WindowKind::PopUp, Default::default());
        assert!(options.titlebar.is_none());
    }
}
