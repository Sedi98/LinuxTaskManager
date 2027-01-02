//! Looks shared by every page: the color theme, headers, panels and status marks.

use crate::{
    lang::{self, Language, tf},
    format::{count, duration},
    sampler::Snapshot,
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, StyledExt as _, Theme, ThemeConfig, h_flex, v_flex,
        window_corner_radii,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{borrow::Cow, rc::Rc, sync::Arc};

/// The typeface of titles and large figures.
pub const DISPLAY_FONT: &str = "Red Hat Display";

/// The system's fonts that write a language which the application's own can't, the best first: for text
/// and titles, and for figures. Left to itself the system mixes letters of several fonts in one word,
/// drops marks of Vietnamese, or takes a typeface with serifs.
fn system_fonts(language: Language) -> [&'static [&'static str]; 2] {
    const MONO: &[&str] = &["Noto Sans Mono", "DejaVu Sans Mono"];
    match language {
        Language::Russian | Language::Ukrainian | Language::Vietnamese => [&["Noto Sans", "DejaVu Sans"], MONO],
        Language::Japanese => [&["Noto Sans CJK JP", "Source Han Sans JP"], &[]],
        Language::Korean => [&["Noto Sans CJK KR", "Source Han Sans KR"], &[]],
        Language::SimplifiedChinese => [&["Noto Sans CJK SC", "Source Han Sans SC"], &[]],
        Language::TraditionalChinese => [&["Noto Sans CJK TC", "Source Han Sans TC"], &[]],
        _ => [&[], &[]],
    }
}

/// The typeface of titles and large figures in the current language.
pub fn display_font(cx: &App) -> SharedString {
    match system_fonts(lang::current())[0] {
        [] => DISPLAY_FONT.into(),
        // The theme has the one that was found for this language.
        _ => cx.theme().font_family.clone(),
    }
}

/// Gives both themes the fonts of the current language. Call it when the language changes.
pub fn use_fonts(cx: &mut App) {
    let installed = cx.text_system().all_font_names();
    let [text, mono] = system_fonts(lang::current())
        .map(|wanted| wanted.iter().find(|w| installed.iter().any(|i| i == *w)).map(|w| SharedString::from(*w)));
    let load = |json| -> Rc<ThemeConfig> {
        let mut theme: ThemeConfig = serde_json::from_str(json).expect("bundled themes are valid");
        theme.font_family = text.clone().or(theme.font_family);
        theme.mono_font_family = mono.clone().or(theme.mono_font_family);
        Rc::new(theme)
    };
    let light = load(include_str!("../themes/light.json"));
    let dark = load(include_str!("../themes/dark.json"));
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    let mode = cx.theme().mode;
    Theme::change(mode, None, cx);
}

/// Registers the application's own fonts and its light and dark themes.
pub fn init(cx: &mut App) {
    let fonts: [&[u8]; 5] = [
        include_bytes!("../fonts/InstrumentSans-Regular.ttf"),
        include_bytes!("../fonts/InstrumentSans-Medium.ttf"),
        include_bytes!("../fonts/InstrumentSans-SemiBold.ttf"),
        include_bytes!("../fonts/RedHatDisplay-SemiBold.ttf"),
        include_bytes!("../fonts/RedHatMono-Regular.ttf"),
    ];
    // Without them text falls back to the system's fonts, which is still usable.
    cx.text_system().add_fonts(fonts.map(Cow::Borrowed).to_vec()).ok();
    use_fonts(cx);
}

/// An icon from the bundled set by file name.
pub fn icon(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

/// Digits of equal width, so changing figures don't shift.
pub fn tabular_digits() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

/// The title row at the top of every page. Commands go after it.
pub fn page_header(title: &'static str, summary: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .h_16()
        .px_4()
        .gap_3()
        .child(
            div()
                .flex_none()
                .font_family(display_font(cx))
                .text_2xl()
                .font_semibold()
                .child(title),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(summary.into()),
        )
}

/// A quiet surface that groups related content.
pub fn panel(cx: &App) -> Div {
    v_flex()
        .p_4()
        .gap_3()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().group_box)
}

pub fn dot(color: Hsla) -> Div {
    div().flex_none().size_2().rounded_full().bg(color)
}

/// The line under a page: what it is about, the state of the whole system, and the version.
pub fn footer(
    summary: impl Into<SharedString>,
    live: bool,
    s: &Snapshot,
    window: &Window,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    h_flex()
        .flex_none()
        .h_8()
        .px_6()
        .gap_3()
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.status_bar)
        .rounded_br(window_corner_radii(window, cx).bottom_right)
        .text_xs()
        .child(dot(if live { theme.primary } else { theme.muted_foreground }))
        .child(div().flex_1().min_w_0().truncate().child(summary.into()))
        .child(
            div()
                .flex_none()
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.muted_foreground)
                .child(tf!(
                    "Uptime {time} · {processes} processes · {threads} threads",
                    time = duration(s.uptime),
                    processes = count(s.procs.len() as u64),
                    threads = count(s.threads),
                )),
        )
        .child(crate::updates::version_button(cx).flex_none())
}

/// A small number next to a name.
pub fn count_badge(n: usize, cx: &App) -> Div {
    div()
        .flex_none()
        .px_2()
        .py_0p5()
        .rounded_full()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().group_box)
        .text_xs()
        .font_medium()
        .text_color(cx.theme().muted_foreground)
        .child(count(n as u64))
}

/// A message that takes the place of a page's content.
pub fn placeholder(image: &str, title: String, hint: Option<&'static str>, cx: &App) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .text_color(cx.theme().muted_foreground)
        .child(icon(image).size_8())
        .child(div().text_color(cx.theme().foreground).child(title))
        .when_some(hint, |this, hint| this.child(div().text_sm().child(hint)))
}
