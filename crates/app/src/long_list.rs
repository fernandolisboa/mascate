//! Lists that grow with use, such as Orders, drawing only the rows on
//! screen and one out of sight on each side (#260, #266). The list takes its whole height inside the screen that
//! scrolls it, so what comes before and after it scrolls along, and rows
//! may have any height: one is measured each time it shows, and one not
//! shown yet counts as high as the others are on average.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Style, Window, point, px, relative, size,
};
use mascate_kernel::RecordId;

/// The height of a row before any of its list was measured.
const FIRST_GUESS: Pixels = px(72.);

/// How high each row was the last time it showed.
struct Heights<K>(HashMap<K, Pixels>);

impl<K: Eq + Hash> Heights<K> {
    /// The height of each of `rows`, in order: its own, or for one never
    /// shown the average of the ones that were.
    fn of(&self, rows: &[K]) -> Vec<Pixels> {
        let known: Vec<Option<Pixels>> = rows.iter().map(|row| self.0.get(row).copied()).collect();
        let measured = known.iter().flatten().count();
        let guess = if measured == 0 {
            FIRST_GUESS
        } else {
            known.iter().flatten().copied().sum::<Pixels>() / measured as f32
        };
        known
            .into_iter()
            .map(|height| height.unwrap_or(guess))
            .collect()
    }
}

/// The height of a list of rows `heights` high, `gap` apart.
fn total(heights: &[Pixels], gap: Pixels) -> Pixels {
    heights.iter().copied().sum::<Pixels>() + gap * heights.len().saturating_sub(1) as f32
}

/// Where drawing starts: one row before the first on screen, so that Shift+Tab
/// has a row to go back to (#266), as the one past the last gives Tab a row
/// to go on to.
fn first_drawn(heights: &[Pixels], gap: Pixels, above: Pixels) -> (usize, Pixels) {
    let (first, top) = first_shown(heights, gap, above);
    match first.checked_sub(1) {
        Some(before) if first < heights.len() => (before, top - heights[before] - gap),
        _ => (first, top),
    }
}

/// The first row that reaches below `above`, counted from the top of the
/// list, and where it starts.
fn first_shown(heights: &[Pixels], gap: Pixels, above: Pixels) -> (usize, Pixels) {
    let mut top = Pixels::ZERO;
    for (index, height) in heights.iter().enumerate() {
        if top + *height > above {
            return (index, top);
        }
        top += *height + gap;
    }
    (heights.len(), top)
}

/// One long list of a screen, kept by the screen between frames; `K` tells
/// its rows apart.
pub struct LongList<K = RecordId> {
    id: &'static str,
    heights: Rc<RefCell<Heights<K>>>,
    /// The row to scroll to, until it is drawn.
    wanted: Rc<RefCell<Option<K>>>,
}

impl<K: Eq + Hash + 'static> LongList<K> {
    /// `id` tells the lists of a screen apart.
    pub fn new(id: &'static str) -> Self {
        Self {
            id,
            heights: Rc::new(RefCell::new(Heights(HashMap::new()))),
            wanted: Rc::new(RefCell::new(None)),
        }
    }

    /// Scrolls the screen to `row` the next time the list is drawn with it.
    pub fn reveal(&self, row: K) {
        *self.wanted.borrow_mut() = Some(row);
    }

    /// The list of `rows`, `gap` apart, each drawn by `row` from its place
    /// in `rows` while it is on screen.
    pub fn rows<V: 'static>(
        &self,
        rows: Vec<K>,
        gap: Pixels,
        cx: &mut Context<V>,
        row: impl Fn(&mut V, usize, &mut Context<V>) -> AnyElement + 'static,
    ) -> LongListRows<K> {
        let view = cx.entity();
        LongListRows {
            id: self.id,
            heights: self.heights.clone(),
            wanted: self.wanted.clone(),
            rows,
            gap,
            row: Box::new(move |index, cx| view.update(cx, |view, cx| row(view, index, cx))),
        }
    }
}

type DrawRow = dyn Fn(usize, &mut App) -> AnyElement;

/// The rows of a [`LongList`] in one frame.
pub struct LongListRows<K> {
    id: &'static str,
    heights: Rc<RefCell<Heights<K>>>,
    wanted: Rc<RefCell<Option<K>>>,
    rows: Vec<K>,
    gap: Pixels,
    row: Box<DrawRow>,
}

impl<K: Clone + Eq + Hash + 'static> IntoElement for LongListRows<K> {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl<K: Clone + Eq + Hash + 'static> Element for LongListRows<K> {
    /// The height the list asked for.
    type RequestLayoutState = Pixels;
    /// The rows on screen.
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Pixels) {
        let height = total(&self.heights.borrow().of(&self.rows), self.gap);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = height.into();
        // A screen shorter than its content scrolls instead of squeezing it.
        style.flex_shrink = 0.;
        (window.request_layout(style, None, cx), height)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        asked: &mut Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let on_screen = window.content_mask().bounds;
        let (top, bottom) = (
            on_screen.top() - bounds.top(),
            on_screen.bottom() - bounds.top(),
        );
        let heights = self.heights.borrow().of(&self.rows);
        // Where the row asked for is thought to be. Once it is drawn, its
        // own bounds are the ones to scroll to.
        let wanted = self
            .wanted
            .borrow()
            .as_ref()
            .and_then(|wanted| self.rows.iter().position(|row| row == wanted));
        if let Some(index) = wanted {
            let above: Pixels = heights[..index]
                .iter()
                .map(|height| *height + self.gap)
                .sum();
            window.request_autoscroll(Bounds::new(
                bounds.origin + point(px(0.), above),
                size(bounds.size.width, heights[index]),
            ));
            window.request_animation_frame();
        }
        let (first, mut at) = first_drawn(&heights, self.gap, top);
        let space = size(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::MinContent,
        );
        let mut shown = Vec::new();
        let mut past = false;
        for index in first..self.rows.len() {
            if past {
                break;
            }
            past = at >= bottom;
            let row = (self.row)(index, cx);
            let mut row = v_flex().w(bounds.size.width).child(row).into_any_element();
            let height = row.layout_as_root(space, window, cx).height;
            row.prepaint_at(bounds.origin + point(px(0.), at), window, cx);
            // Any part of it in sight will do: a row taller than the screen
            // never fits whole, and the owner must be able to scroll away.
            if wanted == Some(index) && at < bottom && at + height > top {
                window.request_autoscroll(Bounds::new(
                    bounds.origin + point(px(0.), at),
                    size(bounds.size.width, height),
                ));
                self.wanted.borrow_mut().take();
            }
            self.heights
                .borrow_mut()
                .0
                .insert(self.rows[index].clone(), height);
            shown.push(row);
            at += height + self.gap;
        }
        // What was measured now moves the end of the list. While the end is
        // on screen, what follows it has to move along at once; further up,
        // the next frame is soon enough.
        let now = total(&self.heights.borrow().of(&self.rows), self.gap);
        let end_shows = now.min(*asked) <= bottom;
        if end_shows && !shown.is_empty() && (now - *asked).abs() > px(0.5) {
            window.request_animation_frame();
        }
        shown
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Pixels,
        shown: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for row in shown {
            row.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAP: Pixels = px(10.);

    fn rows(count: u128) -> Vec<RecordId> {
        (0..count).map(RecordId::from_u128).collect()
    }

    fn measured(heights: &[(u128, f32)]) -> Heights<RecordId> {
        Heights(
            heights
                .iter()
                .map(|(row, height)| (RecordId::from_u128(*row), px(*height)))
                .collect(),
        )
    }

    #[test]
    fn a_row_never_shown_counts_as_the_average_of_the_shown_ones() {
        let heights = measured(&[(0, 40.), (2, 80.)]);

        assert_eq!(heights.of(&rows(4)), [px(40.), px(60.), px(80.), px(60.)]);
    }

    #[test]
    fn a_row_a_filter_took_away_does_not_weigh_on_the_ones_left() {
        let heights = measured(&[(0, 40.), (7, 400.)]);

        assert_eq!(heights.of(&rows(2)), [px(40.), px(40.)]);
    }

    #[test]
    fn a_row_keeps_its_height_when_others_arrive_above_it() {
        let heights = measured(&[(0, 40.), (1, 300.)]);
        let after: Vec<RecordId> = [5, 0, 1].map(RecordId::from_u128).to_vec();

        assert_eq!(heights.of(&after)[2], px(300.));
    }

    #[test]
    fn the_list_is_as_high_as_its_rows_and_the_gaps_between_them() {
        assert_eq!(total(&[], GAP), px(0.));
        assert_eq!(total(&[px(40.)], GAP), px(40.));
        assert_eq!(total(&[px(40.), px(60.), px(20.)], GAP), px(140.));
    }

    #[test]
    fn a_row_out_of_sight_is_drawn_on_each_side_for_the_keyboard() {
        let heights = [px(40.), px(60.), px(20.)];

        assert_eq!(first_drawn(&heights, GAP, px(-200.)), (0, px(0.)));
        assert_eq!(first_drawn(&heights, GAP, px(40.)), (0, px(0.)));
        assert_eq!(first_drawn(&heights, GAP, px(110.)), (1, px(50.)));
        // Scrolled past the list, none of it is on the way to anywhere.
        assert_eq!(first_drawn(&heights, GAP, px(500.)).0, 3);
    }

    #[test]
    fn drawing_starts_at_the_first_row_that_reaches_the_screen() {
        let heights = [px(40.), px(60.), px(20.)];

        // The list starts below the top of the screen.
        assert_eq!(first_shown(&heights, GAP, px(-200.)), (0, px(0.)));
        assert_eq!(first_shown(&heights, GAP, px(39.)), (0, px(0.)));
        // The gap after a row is already the next one's.
        assert_eq!(first_shown(&heights, GAP, px(40.)), (1, px(50.)));
        assert_eq!(first_shown(&heights, GAP, px(109.)), (1, px(50.)));
        assert_eq!(first_shown(&heights, GAP, px(110.)), (2, px(120.)));
        // Scrolled past the list.
        assert_eq!(first_shown(&heights, GAP, px(500.)).0, 3);
    }
}
