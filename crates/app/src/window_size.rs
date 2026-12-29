//! How big the window opens, how small it gets and remembering how the
//! owner left it.

use std::time::Duration;

use gpui_kit::{
    App, Bounds, Context, Global, Pixels, Size, Subscription, Task, Window, WindowBounds, px, size,
};
use mascate_platform::WindowSize;

use crate::preferences;

/// The size of the first run.
pub const FIRST: Size<Pixels> = Size {
    width: px(1100.),
    height: px(720.),
};

/// The smallest window every screen still fits in: half of a Full HD screen
/// beside another window, and the height left by a 1366×768 laptop's
/// taskbar.
pub const LEAST: Size<Pixels> = Size {
    width: px(960.),
    height: px(700.),
};

/// How long the window rests before its size is saved: dragging an edge
/// changes it many times a second.
const RESTS: Duration = Duration::from_millis(500);

/// The save waiting for the window to rest, dropped when it changes again.
/// The app holds it, so closing the window to the tray does not lose it.
struct Waiting(#[expect(dead_code, reason = "dropping it cancels the save")] Task<()>);

impl Global for Waiting {}

/// Where the window opens: as the owner left it, in the middle of the
/// screen.
pub fn opening(cx: &App) -> WindowBounds {
    let screen = cx
        .primary_display()
        .map(|display| display.visible_bounds().size);
    let left = preferences::window_size(cx);
    let bounds = Bounds::centered(None, opening_size(left, screen), cx);
    if left.is_some_and(|left| left.maximized) {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

/// The size `left` last time, never under [`LEAST`], nor over the screen
/// when it shrank since: a monitor unplugged, a bigger scale.
fn opening_size(left: Option<WindowSize>, screen: Option<Size<Pixels>>) -> Size<Pixels> {
    let wanted = left.map_or(FIRST, |left| {
        size(px(left.width as f32), px(left.height as f32)).max(&LEAST)
    });
    screen.map_or(wanted, |screen| wanted.min(&screen))
}

/// Remembers the size the owner gives this window.
pub fn remember<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Subscription {
    cx.observe_window_bounds(window, |_, window, cx| {
        let before = preferences::window_size(cx);
        let now = as_left(window.inner_window_bounds(), before);
        if before == Some(now) {
            return;
        }
        preferences::keep_window_size(now, cx);
        let waiting = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(RESTS).await;
            if let Err(error) = cx.update(preferences::save_window_size).await {
                mascate_platform::log_error!("{error}");
            }
        });
        cx.set_global(Waiting(waiting));
    })
}

/// What to keep of a window at `bounds`. Maximized, it keeps the size it
/// had `before`: some systems report the whole screen as its size then.
fn as_left(bounds: WindowBounds, before: Option<WindowSize>) -> WindowSize {
    let size = bounds.get_bounds().size;
    let now = WindowSize {
        width: f32::from(size.width).round() as u32,
        height: f32::from(size.height).round() as u32,
        maximized: false,
    };
    match bounds {
        WindowBounds::Windowed(_) => now,
        WindowBounds::Maximized(_) => WindowSize {
            maximized: true,
            ..before.unwrap_or(first())
        },
        WindowBounds::Fullscreen(_) => before.unwrap_or(first()),
    }
}

fn first() -> WindowSize {
    WindowSize {
        width: f32::from(FIRST.width) as u32,
        height: f32::from(FIRST.height) as u32,
        maximized: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(width: u32, height: u32) -> WindowSize {
        WindowSize {
            width,
            height,
            maximized: false,
        }
    }

    fn at(width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(
            gpui_kit::point(px(40.), px(30.)),
            size(px(width), px(height)),
        )
    }

    const FULL_HD: Size<Pixels> = Size {
        width: px(1920.),
        height: px(1040.),
    };

    #[test]
    fn the_first_run_opens_at_the_default_size() {
        assert_eq!(opening_size(None, Some(FULL_HD)), FIRST);
        assert_eq!(opening_size(None, None), FIRST);
    }

    #[test]
    fn the_next_run_opens_at_the_size_left() {
        assert_eq!(
            opening_size(Some(left(1500, 900)), Some(FULL_HD)),
            size(px(1500.), px(900.))
        );
    }

    #[test]
    fn a_saved_size_never_opens_under_the_least_nor_over_the_screen() {
        assert_eq!(opening_size(Some(left(300, 200)), Some(FULL_HD)), LEAST);
        assert_eq!(opening_size(Some(left(2500, 1400)), Some(FULL_HD)), FULL_HD);
    }

    #[test]
    fn the_first_size_is_not_under_the_least() {
        assert_eq!(FIRST.max(&LEAST), FIRST);
    }

    #[test]
    fn resizing_the_window_keeps_its_new_size() {
        assert_eq!(
            as_left(
                WindowBounds::Windowed(at(1280.4, 799.6)),
                Some(left(1100, 720))
            ),
            left(1280, 800)
        );
    }

    #[test]
    fn maximizing_keeps_the_size_to_come_back_to() {
        let maximized = as_left(
            WindowBounds::Maximized(at(1920., 1040.)),
            Some(left(1280, 800)),
        );
        assert_eq!(
            maximized,
            WindowSize {
                maximized: true,
                ..left(1280, 800)
            }
        );
        // Back from maximized, the window says its own size again.
        assert_eq!(
            as_left(WindowBounds::Windowed(at(1280., 800.)), Some(maximized)),
            left(1280, 800)
        );
        assert_eq!(
            as_left(WindowBounds::Maximized(at(1920., 1040.)), None),
            WindowSize {
                maximized: true,
                ..left(1100, 720)
            }
        );
    }

    #[test]
    fn full_screen_changes_nothing() {
        let before = left(1280, 800);
        assert_eq!(
            as_left(WindowBounds::Fullscreen(at(1920., 1080.)), Some(before)),
            before
        );
    }
}
