//! The app used with the Tab and Enter keys alone.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::SelectState;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, FocusHandle, Hsla, KeyUpEvent, Keystroke, MouseButton,
    MouseDownEvent, MouseUpEvent, PlatformInput, Render, Window, div,
};

use super::*;
use crate::appearance::look;
use crate::controls::{Button, Checkbox, Input, NumberInput, Select, Textarea};
use crate::{keyboard, kit};

/// A theme that uses the ring's color for nothing else.
const THEME: UiThemePreference = UiThemePreference::Fixed(UiTheme::HighContrastDark);

/// A window whose focus moves by the keyboard.
struct Hands<'a> {
    app: &'a mut HeadlessAppContext,
    window: AnyWindowHandle,
    reader: Reader,
    ring: Hsla,
}

impl Hands<'_> {
    fn press(&mut self, key: &str) {
        let key = Keystroke::parse(key).unwrap();
        self.app
            .update_window(self.window, |_, window, cx| {
                window.dispatch_keystroke(key.clone(), cx);
                window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: key }), cx);
            })
            .unwrap();
        self.draw();
    }

    /// Twice, as a screen that scrolls does it from one frame to the next.
    fn draw(&mut self) {
        self.app.run_until_parked();
        for _ in 0..2 {
            self.app
                .update_window(self.window, |_, window, cx| {
                    window.simulate_next_frame(cx);
                    window.draw(cx).clear(cx);
                })
                .unwrap();
        }
    }

    fn focused(&mut self) -> Option<FocusHandle> {
        self.app
            .update_window(self.window, |_, window, cx| window.focused(cx))
            .unwrap()
    }

    fn rings(&mut self) -> Vec<(Bounds<Pixels>, bool)> {
        self.app.capture_screenshot(self.window).unwrap();
        self.reader.painted().bordered(self.ring)
    }

    /// Whether the ring around what has the focus is there, whole.
    fn ringed(&mut self) -> Result<(), String> {
        let rings = self.rings();
        if !rings.is_empty() && rings.iter().all(|(_, whole)| *whole) {
            Ok(())
        } else {
            Err(format!("{rings:?}"))
        }
    }

    fn click(&mut self, position: gpui_kit::Point<Pixels>) {
        let press = MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..MouseDownEvent::default()
        };
        let release = MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..MouseUpEvent::default()
        };
        for event in [
            PlatformInput::MouseDown(press),
            PlatformInput::MouseUp(release),
        ] {
            self.app
                .update_window(self.window, |_, window, cx| {
                    window.dispatch_event(event, cx);
                })
                .unwrap();
            self.draw();
        }
    }

    /// Presses `key`, Tab one way or the other, until the focus is back where
    /// it began, and answers how many stops it made, each in sight.
    #[track_caller]
    fn walk(&mut self, key: &str) -> usize {
        let mut stops: Vec<FocusHandle> = Vec::new();
        loop {
            self.press(key);
            let focus = self.focused().expect("Tab always has somewhere to go");
            if stops.contains(&focus) {
                assert_eq!(stops.first(), Some(&focus), "Tab goes around in circles");
                return stops.len();
            }
            stops.push(focus);
            if let Err(rings) = self.ringed() {
                panic!("stop {} is out of sight: {rings}", stops.len());
            }
        }
    }
}

/// One of each thing Tab reaches, far from one another in a box that scrolls.
struct Page {
    focus: FocusHandle,
    text: Entity<InputState>,
    number: Entity<InputState>,
    note: Entity<TextareaState>,
    pick: Entity<SelectState<SearchableVec<&'static str>>>,
}

/// How many stops a [`Page`] has: its sentence, there twice, has two links.
const STOPS: usize = 14;

const SENTENCE: &str = "Cole a chave em Configurações › Conexões e volte em Estoque.";

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sentence = |_| destination::text(SENTENCE, cx);
        let parts: Vec<AnyElement> = [
            kit::tab_bar("tabs", ["Um", "Dois"], 0, |_, _, _| {}, cx).into_any_element(),
            Button::new("button").label("Salvar").into_any_element(),
            Checkbox::new("checkbox").label("Ligar").into_any_element(),
            Input::new(&self.text).cleanable(true).into_any_element(),
            NumberInput::new(&self.number).into_any_element(),
            Textarea::new(&self.note).into_any_element(),
            Select::new(&self.pick).into_any_element(),
            keyboard::stop(div().id("stop").on_click(|_, _, _| {}).child("Abrir"))
                .into_any_element(),
            kit::web_address("address", "https://example.com", cx).into_any_element(),
        ]
        .into_iter()
        .chain([(), ()].map(sentence))
        .collect();
        div()
            .size_full()
            .track_focus(&self.focus)
            .child(keyboard::follow_focus(
                "page",
                div().id("page").size_full().overflow_y_scroll().children(
                    parts
                        .into_iter()
                        .map(|part| div().p_4().mb(px(600.)).child(part)),
                ),
            ))
    }
}

type Gone = Rc<RefCell<Vec<Destination>>>;

/// Runs `check` on a [`Page`], with where its links took the owner.
fn on_a_page(check: impl FnOnce(Hands, &Gone)) {
    let reader = Reader::default();
    let renderer = reader.clone();
    let mut app =
        HeadlessAppContext::with_platform(Arc::new(Letters), Arc::new(Assets), move || {
            Ok(Some(renderer.renderer()))
        });
    let gone = Gone::default();
    let went = gone.clone();
    let (window, ring) = app.update(|cx| {
        gpui_kit::init(cx);
        appearance::init(THEME, TextSize::Standard, cx);
        destination::install(
            move |destination, _, _| went.borrow_mut().push(destination),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(700.), px(300.)),
            ))),
            ..WindowOptions::default()
        };
        let window = gpui_kit::open_window(options, cx, |window, cx| {
            // Tab needs something focused to go on from, as the shell is.
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            cx.new(|cx| Page {
                focus,
                text: cx.new(|cx| InputState::new(window, cx)),
                number: cx.new(|cx| InputState::new(window, cx)),
                note: cx.new(|cx| TextareaState::new(window, cx)),
                pick: cx.new(|cx| {
                    SelectState::new(SearchableVec::new(vec!["Um", "Dois"]), None, window, cx)
                }),
            })
        })
        .unwrap()
        .0;
        (window, look(cx).tokens.focus)
    });
    let mut hands = Hands {
        app: &mut app,
        window,
        reader,
        ring,
    };
    hands.draw();
    check(hands, &gone);
}

#[test]
fn everything_tab_reaches_comes_into_sight() {
    on_a_page(|mut hands, _| assert_eq!(hands.walk("tab"), STOPS));
    on_a_page(|mut hands, _| assert_eq!(hands.walk("shift-tab"), STOPS));
}

/// The links of the two sentences, which are the last stops of the page.
fn links() -> [Destination; 4] {
    let link = || {
        [
            Destination::Settings(SettingsTab::Connections),
            Destination::Place(Place::Stock),
        ]
    };
    let ([one, two], [three, four]) = (link(), link());
    [one, two, three, four]
}

#[test]
fn enter_on_a_link_in_a_sentence_goes_there() {
    on_a_page(|mut hands, gone| {
        for _ in 0..STOPS - links().len() {
            hands.press("tab");
        }
        for _ in links() {
            hands.press("tab");
            hands.press("enter");
        }
        assert_eq!(*gone.borrow(), links());
    });
}

#[test]
fn a_click_on_a_link_in_a_sentence_goes_there_once() {
    on_a_page(|mut hands, gone| {
        for _ in 0..STOPS - links().len() {
            hands.press("tab");
        }
        for _ in links() {
            hands.press("tab");
            let (link, _) = hands.rings()[0];
            hands.click(link.center());
        }
        assert_eq!(*gone.borrow(), links());
    });
}

/// The longest form of the app, with everything it is really made of.
#[test]
fn tab_brings_every_control_of_a_real_screen_into_sight() {
    let mut app = Running::open(LayoutId::Workspace, TextSize::Standard, window_size::FIRST);
    let ring = app.app.update(|cx| {
        appearance::init(THEME, TextSize::Standard, cx);
        look(cx).tokens.focus
    });
    app.show(&Destination::Settings(SettingsTab::Selling));
    let mut hands = Hands {
        app: &mut app.app,
        window: app.window,
        reader: app.reader.clone(),
        ring,
    };
    assert!(hands.walk("tab") > 40);
}
