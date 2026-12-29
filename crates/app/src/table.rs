//! Tables of figures: a heading line over framed rows, whose first cell
//! names the row and whose other cells hold its figures. Where the window
//! leaves no room for the name beside them, the figures go under it, in
//! the heading and in every row alike, so the columns still line up.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, StyledExt as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Div, ElementId, Rems, SharedString, Window, div, px, rems, transparent_black,
};

use crate::appearance::Tokens;
use crate::keyboard::{self, Stop};
use crate::kit::Framed as _;

/// `pixels` at the standard text size, growing with the text.
pub(crate) fn scaled(pixels: f32) -> Rems {
    rems(pixels / 16.)
}

/// A row's frame, for tables and for lists of things.
pub(crate) fn table_row(t: &Tokens) -> Div {
    h_flex().gap_3().p_3().items_center().framed(t).text_sm()
}

/// `row`, which opens what it names on a click or a key.
pub(crate) fn opening_row(
    id: impl Into<ElementId>,
    row: Div,
    t: &Tokens,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stop {
    let marked = t.accent_edge;
    keyboard::stop(
        row.id(id)
            .hover(move |row| row.border_color(marked))
            .on_click(on_click),
    )
}

/// The line on top of a card padded by 3 that opens and closes it: what it
/// is about in `line`, then a chevron.
pub(crate) fn folding_header(
    id: impl Into<ElementId>,
    open: bool,
    line: Div,
    t: &Tokens,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stop {
    let mark = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    keyboard::stop(
        line.id(id)
            // Out to the card's edges and back, so its padding opens it too.
            .m_neg_3()
            .p_3()
            .gap_3()
            .items_center()
            .child(chevron(mark, t))
            .on_click(on_click),
    )
}

const CHEVRON: f32 = 16.;

fn chevron(mark: IconName, t: &Tokens) -> Icon {
    Icon::new(mark)
        .size(px(CHEVRON))
        .flex_none()
        .text_color(t.text2)
}

/// The last cell of a row that opens a page.
pub(crate) fn chevron_cell(t: &Tokens) -> Div {
    chevron_space().child(chevron(IconName::ChevronRight, t))
}

/// The heading's room over the rows' chevrons.
pub(crate) fn chevron_space() -> Div {
    action_cell(CHEVRON)
}

/// The line over the rows. Its unseen border keeps its cells over theirs.
pub(crate) fn table_heading(t: &Tokens) -> Div {
    h_flex()
        .gap_3()
        .px_3()
        .border(t.border_width)
        .border_color(transparent_black())
        .text_xs()
        .text_color(t.text2)
}

/// Fills `line`, a heading or a row, with its `first` cell and the figures
/// after it. The figures go under a first cell left with less than `least`
/// pixels, and those that still do not fit go on a line of their own; a
/// table passes the same `least` and the same cells in every line, so the
/// headings break where the rows do.
pub(crate) fn with_figures(
    line: Div,
    least: f32,
    first: impl IntoElement,
    figures: impl IntoIterator<Item = Div>,
) -> Div {
    line.flex_wrap()
        .gap_y_1()
        .child(div().flex_1().min_w(scaled(least)).child(first))
        .child(
            h_flex()
                .flex_wrap()
                .justify_end()
                .max_w_full()
                .ml_auto()
                .gap_x_3()
                .gap_y_1()
                .items_center()
                .children(figures),
        )
}

/// The name a row starts with, on up to three lines.
pub(crate) fn row_name(name: impl Into<SharedString>) -> Div {
    div()
        .font_medium()
        .line_clamp(3)
        .text_ellipsis()
        .child(name.into())
}

/// A right-aligned cell that gives up some of its `width` before the last
/// ones of a line go under the others.
fn cell(width: f32) -> Div {
    div()
        .w(scaled(width))
        .flex_basis(scaled(width * 0.75))
        .flex_grow(1.)
        .max_w(scaled(width))
        .text_right()
}

/// A column of amounts, wide enough for "R$ 11.190,20".
pub(crate) fn money_cell(text: impl Into<SharedString>) -> Div {
    cell(100.).child(text.into())
}

/// A column of counts, wide enough for its heading.
pub(crate) fn count_cell(text: impl Into<SharedString>) -> Div {
    cell(76.).child(text.into())
}

/// A column of margins, wide enough for "R$ 1.234,56 (12,3%)".
pub(crate) fn margin_cell() -> Div {
    cell(150.)
}

/// A column of tags or buttons, `width` wide.
pub(crate) fn action_cell(width: f32) -> Div {
    div().w(scaled(width)).flex_none().flex().justify_end()
}
