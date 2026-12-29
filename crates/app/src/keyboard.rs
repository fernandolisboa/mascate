//! Using the app without the mouse (#266). A [`Stop`] is something of
//! Mascate's own that Tab reaches and Enter or Space presses, with a ring
//! around it while the keyboard is in use, and [`follow_focus`] scrolls a
//! screen to wherever the keyboard goes. Stock buttons and fields bring
//! their own focus; [`crate::controls`] has them follow it too.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, Corners, Div, Element, ElementId, FocusHandle,
    GlobalElementId, InspectorElementId, InteractiveElement, IntoElement, LayoutId, Pixels, Point,
    ScrollHandle, Stateful, StatefulInteractiveElement, Styled as _, TextLayout, Window, div,
    outline, point, px,
};

use crate::appearance::look;

/// Kept in sight around what has the focus, so that the rows beside it are
/// drawn and Tab can go on to them in a long list.
const AROUND: Pixels = px(48.);

const RING: Pixels = px(2.);

/// Makes `element`, which has an `on_click`, a stop of the Tab key, with the
/// hand over it.
pub fn stop(element: Stateful<Div>) -> Stop {
    let element = element.cursor_pointer();
    Stop {
        id: Element::id(&element),
        element: Some(element),
    }
}

pub struct Stop {
    /// The element's own, asked for again after the element is taken.
    id: Option<ElementId>,
    element: Option<Stateful<Div>>,
}

/// Whether the screen already went to where the focus is, so that the owner
/// can scroll away from it afterwards.
#[derive(Clone, Copy, Default)]
struct Followed(bool);

/// Brings `bounds`, the place of what now `has_focus` or not, into sight
/// once each time the keyboard arrives there, and says whether to ring it.
/// `id` keeps the state.
fn follow(
    id: &GlobalElementId,
    has_focus: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> bool {
    let keyboard = window.last_input_was_keyboard();
    let ringed = has_focus && keyboard;
    let arrived = window.with_element_state(id, |followed: Option<Followed>, _| {
        let Followed(followed) = followed.unwrap_or_default();
        let arrived = ringed && !followed;
        // Kept while the focus stays, whatever the mouse does meanwhile.
        (arrived, Followed(has_focus && (followed || arrived)))
    });
    if arrived {
        window.request_autoscroll(bounds.dilate(AROUND));
    }
    ringed
}

impl IntoElement for Stop {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Stop {
    type RequestLayoutState = (AnyElement, FocusHandle);
    type PrepaintState = bool;

    fn id(&self) -> Option<ElementId> {
        self.id.clone()
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let id = id.expect("a stop has an id");
        let focus = window.with_element_state(id, |focus: Option<FocusHandle>, _| {
            let focus = focus.unwrap_or_else(|| cx.focus_handle());
            (focus.clone(), focus)
        });
        let element = self.element.take().expect("a stop is laid out once");
        let focus = focus.tab_index(0).tab_stop(true);
        let mut element = element.track_focus(&focus).into_any_element();
        (element.request_layout(window, cx), (element, focus))
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (element, focus): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        element.prepaint(window, cx);
        let has_focus = focus.is_focused(window);
        follow(id.expect("a stop has an id"), has_focus, bounds, window)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (element, _): &mut Self::RequestLayoutState,
        ringed: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
        if *ringed {
            let t = &look(cx).tokens;
            let mut ring = outline(bounds, t.focus, BorderStyle::Solid);
            ring.border_widths = RING.into();
            ring.corner_radii = Corners::all(t.radius);
            window.paint_quad(ring);
        }
    }
}

/// `control`, a stock one that takes the keyboard by itself, through `focus`
/// or something in it, and draws its own ring, brought into sight like a [`Stop`].
pub fn followed(focus: FocusHandle, control: impl IntoElement) -> Control {
    Control {
        focus,
        element: Some(control.into_any_element()),
    }
}

pub struct Control {
    focus: FocusHandle,
    element: Option<AnyElement>,
}

impl IntoElement for Control {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Control {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some((&self.focus).into())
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
    ) -> (LayoutId, AnyElement) {
        let mut element = self.element.take().expect("laid out once");
        (element.request_layout(window, cx), element)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        element: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.prepaint(window, cx);
        // What has just appeared with the focus is in no drawn frame yet.
        let has_focus = self.focus.is_focused(window) || self.focus.contains_focused(window, cx);
        follow(id.expect("has an id"), has_focus, bounds, window);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        element: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
    }
}

type Press = Box<dyn Fn(&mut Window, &mut App)>;

/// Words of a text that Tab reaches and Enter or Space presses.
pub struct TextStop {
    /// Where in the text.
    pub range: Range<usize>,
    pub press: Press,
}

/// `text`, laid out in `layout`, with each of `stops` over its words. They
/// leave the mouse to the text.
pub fn text_stops(text: impl IntoElement, layout: TextLayout, stops: Vec<TextStop>) -> TextStops {
    TextStops {
        text: Some(text.into_any_element()),
        layout,
        stops,
    }
}

pub struct TextStops {
    text: Option<AnyElement>,
    layout: TextLayout,
    stops: Vec<TextStop>,
}

/// How many texts with this id the frame being drawn has so far. Two rows
/// that say the same share the id, and Tab would go around in circles
/// between two stops with one focus.
#[derive(Clone, Default)]
pub struct Alike(Rc<Cell<usize>>);

impl IntoElement for TextStops {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for TextStops {
    type RequestLayoutState = AnyElement;
    type PrepaintState = (Vec<AnyElement>, Alike);

    fn id(&self) -> Option<ElementId> {
        Some("text-stops".into())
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
    ) -> (LayoutId, AnyElement) {
        let mut text = self.text.take().expect("laid out once");
        (text.request_layout(window, cx), text)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        text: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        text.prepaint(window, cx);
        let alike = window.with_element_state(id.expect("has an id"), |alike: Option<Alike>, _| {
            let alike = alike.unwrap_or_default();
            (alike.clone(), alike)
        });
        let before = alike.0.replace(alike.0.get() + 1);
        let line = self.layout.line_height();
        let stops = std::mem::take(&mut self.stops);
        let stops = stops.into_iter().enumerate().filter_map(|(at, words)| {
            let from = self.layout.position_for_index(words.range.start)?;
            let to = self.layout.position_for_index(words.range.end)?;
            // The ring goes around the letters, not over them.
            let place = words_place(bounds, from, to, line).dilate(RING);
            let press = words.press;
            let mut stop = stop(
                div()
                    .id(ElementId::Name(format!("words:{before}:{at}").into()))
                    .w(place.size.width)
                    .h(place.size.height)
                    .on_click(move |click, window, cx| {
                        if click.is_keyboard() {
                            press(window, cx);
                        }
                    }),
            )
            .into_any_element();
            stop.prepaint_as_root(place.origin, place.size.into(), window, cx);
            Some(stop)
        });
        (stops.collect(), alike)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        text: &mut AnyElement,
        (stops, alike): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        text.paint(window, cx);
        for stop in stops {
            stop.paint(window, cx);
        }
        alike.0.set(0);
    }
}

/// The place of words that go from `from` to `to` in a text at `text`, both
/// at the top of a line: words that go on to another line take the text's
/// whole width.
fn words_place(
    text: Bounds<Pixels>,
    from: Point<Pixels>,
    to: Point<Pixels>,
    line: Pixels,
) -> Bounds<Pixels> {
    if from.y == to.y {
        return Bounds::from_corners(from, point(to.x, to.y + line));
    }
    Bounds::from_corners(point(text.left(), from.y), point(text.right(), to.y + line))
}

/// Something the screen was asked to scroll to, such as a field a shortcut
/// took the keyboard to.
#[derive(Clone, Default)]
pub struct Wanted(Rc<Cell<bool>>);

impl Wanted {
    pub fn ask(&self) {
        self.0.set(true);
    }

    /// `element`, brought into sight the next time it is drawn after
    /// [`Wanted::ask`].
    pub fn show(&self, element: impl IntoElement) -> Shown {
        Shown {
            wanted: self.0.clone(),
            element: Some(element.into_any_element()),
        }
    }
}

pub struct Shown {
    wanted: Rc<Cell<bool>>,
    element: Option<AnyElement>,
}

impl IntoElement for Shown {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Shown {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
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
    ) -> (LayoutId, AnyElement) {
        let mut element = self.element.take().expect("laid out once");
        (element.request_layout(window, cx), element)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        element: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.prepaint(window, cx);
        if self.wanted.take() {
            window.request_autoscroll(bounds.dilate(AROUND));
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        element: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
    }
}

/// Scrolls `scroller`, a box that scrolls its content up and down, to each
/// [`Stop`] and [`Control`] in it that the keyboard reaches.
pub fn follow_focus(id: &'static str, scroller: Stateful<Div>) -> Follow {
    Follow {
        id,
        scroller: Some(scroller),
    }
}

pub struct Follow {
    id: &'static str,
    scroller: Option<Stateful<Div>>,
}

impl IntoElement for Follow {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Follow {
    type RequestLayoutState = (AnyElement, ScrollHandle);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let id = id.expect("has an id");
        let handle = window.with_element_state(id, |handle: Option<ScrollHandle>, _| {
            let handle = handle.unwrap_or_default();
            (handle.clone(), handle)
        });
        let scroller = self.scroller.take().expect("laid out once");
        let mut scroller = scroller.track_scroll(&handle).into_any_element();
        (scroller.request_layout(window, cx), (scroller, handle))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (scroller, handle): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // A request from outside this box is not its own to answer.
        let outside = window.take_autoscroll();
        scroller.prepaint(window, cx);
        if let Some(wanted) = window.take_autoscroll() {
            let by = scroll_by(
                (bounds.top(), bounds.bottom()),
                (wanted.top(), wanted.bottom()),
            );
            if by != Pixels::ZERO {
                let mut offset = handle.offset();
                offset.y += by;
                handle.set_offset(offset);
                window.on_next_frame(|window, _| window.refresh());
            }
        }
        if let Some(outside) = outside {
            window.request_autoscroll(outside);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (scroller, _): &mut Self::RequestLayoutState,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        scroller.paint(window, cx);
    }
}

/// How far to move the content for `wanted` to fit in `view`, each a top and
/// a bottom: down when positive. Something taller than the view shows from
/// its top.
fn scroll_by(view: (Pixels, Pixels), wanted: (Pixels, Pixels)) -> Pixels {
    let (top, bottom) = view;
    let (from, to) = wanted;
    if from < top {
        top - from
    } else if to > bottom {
        (bottom - to).max(top - from)
    } else {
        Pixels::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(wanted: (f32, f32)) -> Pixels {
        scroll_by((px(100.), px(500.)), (px(wanted.0), px(wanted.1)))
    }

    #[test]
    fn what_is_in_sight_leaves_the_screen_where_it_is() {
        assert_eq!(moved((100., 500.)), px(0.));
        assert_eq!(moved((200., 260.)), px(0.));
    }

    #[test]
    fn what_is_above_or_below_comes_into_sight() {
        assert_eq!(moved((40., 100.)), px(60.));
        assert_eq!(moved((480., 560.)), px(-60.));
    }

    #[test]
    fn words_on_one_line_are_ringed_alone_and_broken_ones_with_their_lines() {
        let text = Bounds::from_corners(point(px(10.), px(100.)), point(px(210.), px(160.)));
        let place = |to: (f32, f32)| {
            let to = point(px(to.0), px(to.1));
            words_place(text, point(px(150.), px(120.)), to, px(20.))
        };
        assert_eq!(
            place((190., 120.)),
            Bounds::from_corners(point(px(150.), px(120.)), point(px(190.), px(140.)))
        );
        assert_eq!(
            place((40., 140.)),
            Bounds::from_corners(point(px(10.), px(120.)), point(px(210.), px(160.)))
        );
    }

    #[test]
    fn something_taller_than_the_screen_shows_from_its_top() {
        assert_eq!(moved((300., 900.)), px(-200.));
    }
}
