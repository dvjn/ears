// The main window: title bar with the three tabs, the tab's content, and a
// toast. Closing it only closes the window; the tray brings it back.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::settings::SettingsInputs;
use super::{Palette, palette};
use crate::app::{Dict, Ears, Tab, ears};

pub struct MainView {
    pub settings: SettingsInputs,
    /// The dropdown whose menu is open.
    pub open_menu: Option<&'static str>,
    pub card_scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

/// A click handler that runs `f` on the app entity.
pub fn act(
    f: impl Fn(&mut Ears, &mut Context<Ears>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, _, cx| ears(cx).update(cx, |e, cx| f(e, cx))
}

impl MainView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = ears(cx);
        let subs = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // Follow the system light/dark setting live.
            window.observe_window_appearance(super::sync_theme),
        ];
        super::sync_theme(window, cx);
        Self {
            settings: SettingsInputs::new(window, cx),
            open_menu: None,
            card_scroll: ScrollHandle::new(),
            _subs: subs,
        }
    }

    /// Open `id`'s menu, or close it when it is open.
    pub fn toggle_menu(view: &WeakEntity<MainView>, id: &'static str, cx: &mut App) {
        let _ = view.update(cx, |v, cx| {
            v.open_menu = if v.open_menu == Some(id) {
                None
            } else {
                Some(id)
            };
            cx.notify();
        });
    }

    pub fn close_menu(view: &WeakEntity<MainView>, cx: &mut App) {
        let _ = view.update(cx, |v, cx| {
            v.open_menu = None;
            cx.notify();
        });
    }

    fn title_bar(e: &Ears, p: &Palette) -> impl IntoElement {
        let tabs = [
            (Tab::Dictate, "Dictate"),
            (Tab::History, "History"),
            (Tab::Settings, "Settings"),
        ];
        let recording = e.dict == Dict::Recording;
        div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(14.))
            .pr(px(8.))
            .border_b_1()
            .border_color(p.line)
            // The whole bar drags the window; controls stop propagation.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(
                div()
                    .w(px(76.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    // macOS draws its window buttons here.
                    .when(!cfg!(target_os = "macos"), |d| {
                        d.child(
                            div()
                                .relative()
                                .size(px(18.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    svg()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .path("ears/brand.svg")
                                        .size(px(18.))
                                        .text_color(p.accent),
                                )
                                .child(
                                    div()
                                        .size(px(if recording { 6. } else { 3. }))
                                        .rounded_full()
                                        .bg(if recording { p.rec } else { p.accent }),
                                ),
                        )
                        .child("ears")
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .p(px(3.))
                    .bg(p.raised)
                    .rounded(px(6.))
                    .children(tabs.into_iter().map(|(tab, text)| {
                        let on = e.tab == tab;
                        let hover = p.text;
                        div()
                            .id(text)
                            .px(px(12.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .line_height(px(18.))
                            .cursor_pointer()
                            .when(on, |d| {
                                d.bg(p.surface)
                                    .text_color(p.text)
                                    .border_1()
                                    .border_color(p.line)
                                    .shadow_sm()
                            })
                            .when(!on, |d| {
                                d.text_color(p.dim).hover(move |s| s.text_color(hover))
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(act(move |e, cx| e.set_tab(tab, cx)))
                            .child(text)
                    })),
            )
            .child(div().flex_1())
            .child(
                div().w(px(76.)).flex().justify_end().child(
                    super::icon_btn("hide", "ears/x.svg", 14., false, p)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        // GPUI can't hide a window on Linux: close it; the tray
                        // reopens it with everything as it was.
                        .on_click(|_, window, _| window.remove_window()),
                ),
            )
    }
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(window);
        self.settings.sync(window, cx);
        let view = cx.entity().downgrade();
        let open_menu = self.open_menu;
        let state = ears(cx);
        let e = state.read(cx);
        if e.dict == Dict::Recording {
            self.card_scroll.scroll_to_bottom();
        }
        let body = match e.tab {
            Tab::Dictate => super::dictate::render(e, &p, &view, open_menu, &self.card_scroll)
                .into_any_element(),
            Tab::History => super::history::render(e, &p).into_any_element(),
            Tab::Settings => {
                super::settings::render(e, &p, &view, open_menu, &self.settings).into_any_element()
            }
        };
        let toast = e.toast.clone();

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(13.))
            .border_1()
            .border_color(p.line)
            .child(Self::title_bar(e, &p))
            .child(body)
            .when_some(toast, |d, text| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(14.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .max_w(px(380.))
                                .px(px(14.))
                                .py(px(6.))
                                .rounded(px(6.))
                                .bg(p.text)
                                .text_color(p.bg)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .shadow_lg()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(text),
                        ),
                )
            })
    }
}

/// Bring the main window up, opening it if it was closed.
pub fn show_main(cx: &mut App) {
    let state = ears(cx);
    if let Some(h) = state.read(cx).main_window
        && h.update(cx, |_, w, _| w.activate_window()).is_ok()
    {
        return;
    }
    if state.update(cx, |e, _| std::mem::replace(&mut e.main_opening, true)) {
        return;
    }
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(420.), px(460.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("ears".into()),
            appears_transparent: true,
            // Centred in the 44 px title bar.
            traffic_light_position: Some(point(px(14.), px(15.))),
        }),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(ears_core::APP_ID.into()),
        window_min_size: Some(size(px(360.), px(380.))),
        ..Default::default()
    };
    let window = gpui_kit::open_window(opts, cx, |window, cx| {
        cx.new(|cx| MainView::new(window, cx))
    });
    cx.spawn(async move |cx| {
        let res = window.await;
        state.update(cx, |e, _| {
            e.main_opening = false;
            match res {
                Ok((handle, _)) => e.main_window = Some(handle),
                Err(err) => {
                    eprintln!("main window: {err:#}");
                    crate::host::notify(
                        "ears can't open its window",
                        "It needs a Vulkan or OpenGL driver.",
                    );
                }
            }
        });
    })
    .detach();
}
