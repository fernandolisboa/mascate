//! Using the app without the mouse (#266). A [`Stop`] is something of
//! Mascate's own that Tab reaches and Enter or Space presses, with a ring
//! around it while the keyboard is in use, and [`follow_focus`] scrolls a
//! screen to wherever the keyboard goes. Stock buttons and fields bring
//! their own focus.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, Corners, Div, Element, ElementId, FocusHandle,
    GlobalElementId, InspectorElementId, InteractiveElement, IntoElement, LayoutId, Pixels,
    ScrollHandle, Stateful, StatefulInteractiveElement, Window, outline, px,
};

use crate::appearance::look;

/// Kept in sight around what has the focus, so that the rows beside it are
/// drawn and Tab can go on to them in a long list.
const AROUND: Pixels = px(48.);

const RING: Pixels = px(2.);

/// Makes `element`, which has an `on_click`, a stop of the Tab key.
pub fn stop(element: Stateful<Div>) -> Stop {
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

/// A stop's focus, kept between frames, and whether the screen already
/// followed it, so that the owner can scroll away from it afterwards.
#[derive(Clone)]
struct Held {
    focus: FocusHandle,
    followed: bool,
}

impl IntoElement for Stop {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Stop {
    type RequestLayoutState = AnyElement;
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
    ) -> (LayoutId, AnyElement) {
        let id = id.expect("a stop has an id");
        let focus = window.with_element_state(id, |held: Option<Held>, _| {
            let held = held.unwrap_or_else(|| Held {
                focus: cx.focus_handle(),
                followed: false,
            });
            (held.focus.clone(), held)
        });
        let element = self.element.take().expect("a stop is laid out once");
        let focus = focus.tab_index(0).tab_stop(true);
        let mut element = element.track_focus(&focus).into_any_element();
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
    ) -> bool {
        element.prepaint(window, cx);
        let keyboard = window.last_input_was_keyboard();
        let id = id.expect("a stop has an id");
        let (focused, arrived) = window.with_element_state(id, |held: Option<Held>, window| {
            let mut held = held.expect("laid out before");
            let has_focus = held.focus.is_focused(window);
            let ringed = has_focus && keyboard;
            let arrived = ringed && !held.followed;
            // Kept while the focus stays, whatever the mouse does meanwhile.
            held.followed = has_focus && (held.followed || arrived);
            ((ringed, arrived), held)
        });
        if arrived {
            window.request_autoscroll(bounds.dilate(AROUND));
        }
        focused
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        element: &mut AnyElement,
        focused: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
        if *focused {
            let t = &look(cx).tokens;
            let mut ring = outline(bounds, t.focus, BorderStyle::Solid);
            ring.border_widths = RING.into();
            ring.corner_radii = Corners::all(t.radius);
            window.paint_quad(ring);
        }
    }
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
/// [`Stop`] in it that the keyboard reaches.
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
    fn something_taller_than_the_screen_shows_from_its_top() {
        assert_eq!(moved((300., 900.)), px(-200.));
    }
}
