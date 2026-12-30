//! Shared pieces that carry the presentation rules (#39). Colors come from
//! the current [`look`], so every piece repaints with the theme.

use gpui_kit::assets::IconName;
use gpui_kit::component::tab::Tab;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, ElementId, Hsla, SharedString, Window, div, px};

use crate::appearance::{Tokens, look};
use crate::controls::{Button, TabBar};
use crate::destination;
use crate::keyboard::{self, Stop};

/// The tabs of a screen that holds more than one subject, `selected` picked.
pub fn tab_bar(
    id: &'static str,
    names: impl IntoIterator<Item = &'static str>,
    selected: usize,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> TabBar {
    let look = look(cx);
    let t = look.tokens;
    // The bar remembers where its tabs were to slide the mark between them,
    // so another text size is another bar.
    let id = format!("{id}-{}", look.text_size.code());
    TabBar::new(id, |bar| {
        bar.underline()
            .selected_index(selected)
            .children(names.into_iter().map(|name| {
                Tab::new()
                    .label(name)
                    .tab_index(0)
                    .focus_visible(move |tab| tab.border_2().border_color(t.focus).bg(t.hover))
            }))
            .on_click(move |index, window, cx| on_pick(*index, window, cx))
    })
}

/// The frame of cards, rows and panels.
pub trait Framed: Styled + Sized {
    /// Frames it as a card on the screen's background. A state that asks for
    /// another border color sets it after.
    fn framed(self, t: &Tokens) -> Self {
        self.rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
    }
}

impl<E: Styled> Framed for E {}

/// A part of a screen: its heading over `body` in a frame.
pub fn section(heading: impl Into<SharedString>, body: impl IntoElement, t: &Tokens) -> AnyElement {
    v_flex()
        .gap_2()
        .child(section_heading(heading))
        .child(div().p_3().framed(t).child(body))
        .into_any_element()
}

/// A line of explanation, in the quieter ink.
#[track_caller]
pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(look(cx).tokens.text2)
        .child(destination::text(text, cx))
}

/// A section heading.
pub fn section_heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_lg()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .child(text.into())
}

/// A section heading with a short explanation beside it, or under it where
/// the window leaves no room.
#[track_caller]
pub fn heading_with_hint(
    heading: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    cx: &App,
) -> Div {
    h_flex()
        .flex_wrap()
        .gap_x_2()
        .items_baseline()
        .child(section_heading(heading))
        .child(
            div()
                .min_w_0()
                .text_xs()
                .text_color(look(cx).tokens.text2)
                .child(destination::text(hint, cx)),
        )
}

/// A card with one number: its label over its value, which never breaks
/// nor leaves the card, so a card is as wide as its value asks for.
pub fn figure(label: impl Into<SharedString>, value: impl Into<SharedString>, t: &Tokens) -> Div {
    v_flex()
        .flex_1()
        .gap_1()
        .p_4()
        .framed(t)
        .child(
            div()
                .min_w(px(120.))
                .text_sm()
                .text_color(t.text2)
                .child(label.into()),
        )
        .child(
            div()
                .text_xl()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(value.into()),
        )
}

/// Something that went wrong: icon and text in the danger ink.
#[track_caller]
pub fn error_notice(text: impl Into<SharedString>, cx: &App) -> Div {
    notice(IconName::CircleX, look(cx).tokens.danger, text.into(), cx)
}

/// Something to know, neither good nor bad: icon and text in the accent ink.
#[track_caller]
pub fn info_notice(text: impl Into<SharedString>, cx: &App) -> Div {
    notice(IconName::Info, look(cx).tokens.accent_text, text.into(), cx)
}

/// Something that went well: icon and text in the success ink.
#[track_caller]
pub fn success_notice(text: impl Into<SharedString>, cx: &App) -> Div {
    notice(
        IconName::CircleCheck,
        look(cx).tokens.success,
        text.into(),
        cx,
    )
}

#[track_caller]
fn notice(icon: IconName, ink: Hsla, text: SharedString, cx: &App) -> Div {
    h_flex()
        .min_w_0()
        .gap_1p5()
        .items_start()
        .text_sm()
        .text_color(ink)
        .child(
            div()
                .flex_none()
                .pt(px(2.))
                .child(Icon::new(icon).size(px(14.)).text_color(ink)),
        )
        .child(div().min_w_0().child(destination::text(text, cx)))
}

/// What a screen says while its data is on the way, in place of saying it
/// has none.
pub fn reading(what: &str, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(look(cx).tokens.text2)
        .child(format!("Lendo {what}…"))
}

/// A list with nothing in it: why, and the buttons for the next step.
#[track_caller]
pub fn empty_state(text: impl Into<SharedString>, next: Vec<Button>, cx: &App) -> Div {
    v_flex()
        .gap_2()
        .items_start()
        .child(muted(text, cx))
        .when(!next.is_empty(), |empty| {
            empty.child(h_flex().flex_wrap().gap_2().children(next))
        })
}

/// A radio mark, filled when `on`.
pub fn radio(on: bool, cx: &App) -> Div {
    let t = look(cx).tokens;
    div()
        .flex_none()
        .size(px(16.))
        .rounded_full()
        .bg(t.raised)
        .border_color(if on { t.accent } else { t.border_strong })
        .map(|dot| {
            if on {
                dot.border(px(5.))
            } else {
                dot.border_1()
            }
        })
}

/// A small outlined label in `ink`: a state, a kind, a phase.
pub fn tag(text: impl Into<SharedString>, ink: Hsla, cx: &App) -> Div {
    let t = look(cx).tokens;
    div()
        .flex_none()
        .px_2()
        .py_0p5()
        .rounded(t.radius)
        .border(t.border_width)
        .border_color(ink)
        .text_xs()
        .text_color(ink)
        .child(text.into())
}

/// A link to a page on the web, opened in the system browser.
pub fn external_link(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    url: impl Into<String>,
    cx: &App,
) -> Stop {
    let url = url.into();
    let link = div()
        .id(id)
        .flex()
        .gap_1()
        .items_center()
        .text_xs()
        .text_color(look(cx).tokens.accent_text)
        .child(label.into())
        .child(Icon::new(IconName::ExternalLink).size(px(12.)))
        .on_click(move |_, _, cx| cx.open_url(&url));
    keyboard::stop(link)
}

/// A name or a title, which may be as long as a Platform allows.
pub(crate) trait LongText: Styled + Sized {
    /// Wraps it instead of cutting it at the end of its line; past the third
    /// line, "…" says there is more.
    fn wrapped(self) -> Self {
        self.overflow_hidden().line_clamp(3).text_ellipsis()
    }
}

impl<E: Styled> LongText for E {}

/// The address of a page on the web, cut where the room ends, which opens
/// it in the system browser.
pub fn web_address(id: impl Into<ElementId>, url: impl Into<SharedString>, cx: &App) -> Stop {
    let url = url.into();
    keyboard::stop(
        div()
            .id(id)
            .text_xs()
            .text_color(look(cx).tokens.accent_text)
            .truncate()
            .child(url.clone())
            .on_click(move |_, _, cx| cx.open_url(&url)),
    )
}
