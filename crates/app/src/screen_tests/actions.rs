//! What a click does across screens, on the app as the owner has it.

use gpui_kit::prelude::*;
use gpui_kit::{
    Context, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Render, Window, div,
};

use super::*;
use crate::affiliate::CommissionChanges;
use crate::dashboard::DashboardScreen;
use crate::keyboard;
use crate::long_list::LongList;

impl Running {
    /// Opens the app tall enough to have all of every screen drawn.
    fn tall() -> Self {
        let window = size(window_size::FIRST.width, TALL);
        Self::open(LayoutId::Workspace, TextSize::Standard, window)
    }

    /// Clicks the `nth` text with `text` in it, from the top, of the screen
    /// now shown.
    #[track_caller]
    pub(super) fn click(&mut self, text: &str, nth: usize) -> Painted {
        let painted = self.draw();
        let Some(position) = painted.middle_of(text, nth) else {
            panic!("no {text:?} to click in {:#?}", painted.lines());
        };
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
        self.draw()
    }
}

#[track_caller]
fn shows(painted: &Painted, text: &str) -> bool {
    painted.lines().iter().any(|line| line.contains(text))
}

#[track_caller]
fn assert_shows(painted: &Painted, text: &str) {
    assert!(
        shows(painted, text),
        "no {text:?} in {:#?}",
        painted.lines()
    );
}

#[test]
fn a_reminder_check_that_fails_shows_in_hoje_until_it_goes_through() {
    let mut app = Running::tall();
    let database = app.database.clone();
    let rename = |from: &str, to: &str| {
        let renaming = format!("ALTER TABLE {from} RENAME TO {to}");
        futures::executor::block_on(database.connection().execute(&renaming, ())).unwrap();
    };
    let failed = "O que não funcionou em segundo plano";
    assert!(!shows(&app.show(&Destination::Place(Place::Today)), failed));

    rename("affiliate_commissions", "away");
    app.app
        .update(|cx| cx.default_global::<CommissionChanges>().0 += 1);

    let hoje = app.draw();
    assert_shows(&hoje, failed);
    assert_shows(&hoje, "Não atualizou: lembretes");

    rename("away", "affiliate_commissions");
    app.app
        .update(|cx| cx.default_global::<CommissionChanges>().0 += 1);

    assert!(!shows(&app.draw(), failed));
}

#[test]
fn an_order_row_in_hoje_opens_that_order() {
    let mut app = Running::tall();
    app.show(&Destination::Place(Place::Today));

    let orders = app.click("2× Produto de exemplo", 0);

    // Searched by its number and open, as only the card in full is.
    assert_shows(&orders, "2000000000001");
    assert_shows(&orders, "Receita R$ 118,00");
}

#[test]
fn a_question_row_in_hoje_opens_the_answer_to_it() {
    let mut app = Running::tall();
    app.show(&Destination::Place(Place::Today));

    let questions = app.click("“Funciona com iPhone?”", 0);

    assert_shows(&questions, "1 pergunta esperando resposta");
    assert_shows(&questions, "Revisar resposta");
}

#[test]
fn discarding_a_listing_draft_asks_first() {
    let mut app = Running::tall();
    app.show(&Destination::Place(Place::Listings));
    // An Amazon draft starts without asking the channel anything.
    app.click("Amazon", 0);
    app.click("Produto do anúncio", 0);
    app.click("EXEMPLO-001 · Produto de exemplo", 0);
    app.click("Novo rascunho", 0);

    let asked = app.click("Descartar", 0);

    assert_shows(&asked, "Descartar o rascunho?");
    let kept = app.click("Manter", 0);
    assert!(!shows(&kept, "Descartar o rascunho?"));
    assert_shows(&kept, "Salvar");

    app.click("Descartar", 0);
    let discarded = app.click("Descartar", 1);

    assert_shows(&discarded, "Rascunho descartado.");
}

#[test]
fn removing_an_affiliation_requirement_asks_first() {
    let mut app = Running::tall();
    app.show(&Destination::Place(Place::GuidedFlow));
    // The second product in progress waits for its producer.
    app.click("Continuar", 1);

    let asked = app.click("Tirar", 0);

    assert_shows(&asked, "Tirar o requisito?");
    let kept = app.click("Manter", 0);
    assert!(!shows(&kept, "Tirar o requisito?"));
    assert_shows(&kept, "Perfil ativo no Instagram");

    app.click("Tirar", 0);
    // The question has the word too.
    let removed = app.click("Tirar", 1);

    assert!(
        !shows(&removed, "Ele escreveu: “quem tem perfil ativo”"),
        "{:#?}",
        removed.lines()
    );
}

#[test]
fn opportunities_without_offers_leads_to_offers() {
    let window = size(window_size::FIRST.width, TALL);
    let mut app = Running::open_on(None, LayoutId::Workspace, TextSize::Standard, window);
    app.show(&Destination::Place(Place::Opportunities));

    let offers = app.click("Ir para Ofertas", 0);

    assert!(!shows(&offers, "Ir para Ofertas"), "{:#?}", offers.lines());
    assert_shows(&offers, "Ofertas");
}

#[test]
fn the_dashboard_says_it_is_reading_until_the_figures_arrive() {
    let mut app = Running::tall();
    let reader = app.reader.clone();
    let window = app.app.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                window_size::FIRST,
            ))),
            ..WindowOptions::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| DashboardScreen::new(window, cx))
        })
        .unwrap()
        .0
    });
    // Drawn before anything in the background has run.
    app.app
        .update_window(window, |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
    app.app.capture_screenshot(window).unwrap();

    assert_shows(&reader.painted(), "Lendo os números do período…");
}

/// More rows than a window holds, below a screen's worth of other things.
struct LongPage {
    list: LongList<usize>,
}

impl Render for LongPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self
            .list
            .rows((0..200).collect(), px(12.), cx, |_, row, _| {
                div()
                    .h(px(40. + (row % 3) as f32 * 30.))
                    .child(format!("linha {row}."))
                    .into_any_element()
            });
        keyboard::follow_focus(
            "long-page",
            div()
                .id("long-page")
                .size_full()
                .overflow_y_scroll()
                .child(div().h(px(900.)))
                .child(rows),
        )
    }
}

#[test]
fn a_long_list_scrolls_to_the_row_asked_for() {
    let reader = Reader::default();
    let renderer = reader.clone();
    let mut app =
        HeadlessAppContext::with_platform(Arc::new(Letters), Arc::new(Assets), move || {
            Ok(Some(renderer.renderer()))
        });
    let (window, page) = app.update(|cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(500.), px(400.)),
            ))),
            ..WindowOptions::default()
        };
        let mut page = None;
        let window = gpui_kit::open_window(options, cx, |_, cx| {
            let made = cx.new(|_| LongPage {
                list: LongList::new("rows"),
            });
            page = Some(made.clone());
            made
        })
        .unwrap()
        .0;
        (window, page.unwrap())
    });
    app.update(|cx| page.update(cx, |page, _| page.list.reveal(150)));

    // As many frames as the scroll takes to settle.
    for _ in 0..6 {
        app.update_window(window, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
    }
    app.capture_screenshot(window).unwrap();

    let painted = reader.painted();
    let at = painted.middle_of("linha 150.", 0);
    assert!(
        at.is_some_and(|at| at.y > px(0.) && at.y < px(400.)),
        "{at:?}: {:#?}",
        painted.lines()
    );
}
