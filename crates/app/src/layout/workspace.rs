//! Workspace (#40): a sidebar of places grouped by area, pages with room
//! around them.

use std::rc::Rc;

use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Pixels, Window, div, px};

use crate::appearance::{look, text_scale};
use crate::keyboard;
use crate::parts::{Navigation, Place, ScreenParts};
use crate::table::scaled;

/// The height of a line of the sidebar, a place or a heading, with room
/// around it, and what the sidebar and the title bar take besides them.
const ROOMY_LINE: Pixels = px(37.);
const AROUND_LINES: Pixels = px(64.);

/// Whether `lines` of the sidebar fit with room around them in a window
/// `height` tall. Closer together, every place shows in the window the app
/// first opens, instead of the last ones waiting under a scroll.
fn fits_roomy(lines: usize, height: Pixels, scale: f32) -> bool {
    (ROOMY_LINE * lines + AROUND_LINES) * scale <= height
}

pub(super) fn shell(
    navigation: Navigation,
    screen: AnyElement,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let t = &look(cx).tokens;
    h_flex()
        .size_full()
        .items_start()
        .bg(t.app)
        .text_color(t.text)
        .child(sidebar(navigation, window.viewport_size().height, cx))
        .child(div().flex_1().h_full().min_w_0().child(screen))
        .into_any_element()
}

fn sidebar(nav: Navigation, height: Pixels, cx: &App) -> AnyElement {
    let t = look(cx).tokens;
    let groups: Vec<(Option<&str>, Vec<Place>)> = Place::GROUPS
        .iter()
        .map(|group| (group.name, group.shown(nav.context)))
        .filter(|(_, places)| !places.is_empty())
        .collect();
    let pinned: Vec<Place> = Place::PINNED
        .into_iter()
        .filter(|place| place.shows_in(nav.context))
        .collect();
    let lines = pinned.len()
        + groups
            .iter()
            .map(|(name, places)| places.len() + usize::from(name.is_some()))
            .sum::<usize>();
    let roomy = fits_roomy(lines, height, text_scale(look(cx).text_size));
    let row = |place: Place| {
        let pick = Rc::clone(&nav.on_pick);
        let selected = place == nav.current;
        let row = h_flex()
            .id(("nav", place as usize))
            .gap_2()
            .px_2()
            .map(|row| if roomy { row.py_1p5() } else { row.py_0p5() })
            .rounded(t.radius)
            .cursor_pointer()
            .text_sm()
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .map(|row| {
                if selected {
                    row.bg(t.selected).text_color(t.text)
                } else {
                    row.text_color(t.text2).hover(|row| row.bg(t.hover))
                }
            })
            .child(
                Icon::new(place.icon())
                    .size(px(16.))
                    .text_color(if selected { t.accent_text } else { t.text2 }),
            )
            .child(div().flex_1().min_w_0().truncate().child(place.name()))
            .on_click(move |_, window, cx| pick(place, window, cx));
        keyboard::stop(row)
    };

    let groups = groups.into_iter().map(|(name, places)| {
        v_flex()
            .when(roomy, |group| group.gap_0p5())
            .children(name.map(|name| {
                div()
                    .px_2()
                    .map(|heading| {
                        if roomy {
                            heading.pt_3().pb_1()
                        } else {
                            heading.pt_0p5()
                        }
                    })
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(t.text2)
                    .child(name.to_uppercase())
            }))
            .children(places.into_iter().map(row))
    });

    v_flex()
        .flex_none()
        .w(scaled(216.))
        .h_full()
        .p_2p5()
        .bg(t.surface)
        .border_r(t.border_width)
        .border_color(t.border)
        // A short window scrolls the places and keeps Settings at the foot.
        .child(keyboard::follow_focus(
            "nav-follow",
            v_flex()
                .id("nav-places")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(groups),
        ))
        .child(
            v_flex()
                .gap_0p5()
                .map(|foot| if roomy { foot.pt_2() } else { foot.pt_1() })
                .border_t(t.border_width)
                .border_color(t.border)
                .children(pinned.into_iter().map(row)),
        )
        .into_any_element()
}

pub(super) fn screen(parts: ScreenParts, cx: &App) -> AnyElement {
    let t = look(cx).tokens;
    let page = v_flex()
        .id("workspace-screen")
        .size_full()
        .overflow_y_scroll()
        .px_8()
        .py_6()
        .gap_5()
        .bg(t.app)
        .text_color(t.text)
        .child(
            h_flex()
                .flex_wrap()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_2xl()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(parts.title),
                )
                .children(parts.actions),
        )
        .children(parts.notices)
        .children(parts.content);
    keyboard::follow_focus("workspace-follow", page).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sidebar_closes_up_in_the_first_window_and_opens_in_a_tall_one() {
        let every_line = Place::PINNED.len()
            + Place::GROUPS
                .iter()
                .map(|group| group.places.len() + usize::from(group.name.is_some()))
                .sum::<usize>();

        assert!(!fits_roomy(every_line, px(720.), 1.));
        assert!(fits_roomy(every_line, px(1000.), 1.));
        assert!(!fits_roomy(every_line, px(1000.), 1.25));
    }

    #[test]
    fn a_context_with_few_places_keeps_its_room() {
        assert!(fits_roomy(10, px(720.), 1.));
    }
}
