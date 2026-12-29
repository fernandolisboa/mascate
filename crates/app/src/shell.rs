use std::rc::Rc;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Entity, FocusHandle, SharedString, Subscription, Window, div};
use mascate_affiliate::Program;
use mascate_kernel::RecordId;
use mascate_platform::TextSize;

use crate::affiliate::AffiliateScreen;
use crate::appearance;
use crate::backups::AppBackups;
use crate::dashboard::DashboardScreen;
use crate::destination::{self, Destination};
use crate::drafts::StartDraft;
use crate::event_alerts::OpenCalendar;
use crate::guided_flow::{GuidedFlowScreen, OpenProspects};
use crate::home::Home;
use crate::layout;
use crate::listings::ListingsScreen;
use crate::low_stock::{OpenLowStock, OpenStock};
use crate::offer_posts::StartPost;
use crate::offers::{OffersScreen, OpenProduct};
use crate::opportunities::OpportunitiesScreen;
use crate::order_alerts::OpenOrders;
use crate::orders::OrdersScreen;
use crate::parts::{AppState, Navigation, Place};
use crate::preferences;
use crate::products::ProductsScreen;
use crate::promotion_channels::{PromotionScreen, PromotionTab};
use crate::promotions::PromotionsScreen;
use crate::prospects::{OpenGuidedFlow, ProspectsScreen};
use crate::purchases::{BuyForSale, PurchasesScreen};
use crate::quality::QualityScreen;
use crate::question_alerts::OpenQuestions;
use crate::questions::QuestionsScreen;
use crate::reputation::ReputationScreen;
use crate::reputation_alerts::OpenReputation;
use crate::sales::SalesScreen;
use crate::settings::{SettingsScreen, SettingsTab};
use crate::shortcuts::{self, Command};
use crate::stock::StockScreen;
use crate::title_bar;
use crate::window_size;
use crate::work_context::WorkContext;

/// The main window: the navigation and the current screen; where each goes
/// is the layout's ([`crate::layout`]).
pub struct Shell {
    place: Place,
    state: AppState,
    /// Holds the keyboard while nothing on screen does, so that Tab always
    /// has somewhere to go on from.
    focus: FocusHandle,
    home: Entity<Home>,
    opportunities: Entity<OpportunitiesScreen>,
    offers: Entity<OffersScreen>,
    prospects: Entity<ProspectsScreen>,
    products: Entity<ProductsScreen>,
    listings: Entity<ListingsScreen>,
    quality: Entity<QualityScreen>,
    questions: Entity<QuestionsScreen>,
    reputation: Entity<ReputationScreen>,
    promotions: Entity<PromotionsScreen>,
    orders: Entity<OrdersScreen>,
    sales: Entity<SalesScreen>,
    dashboard: Entity<DashboardScreen>,
    purchases: Entity<PurchasesScreen>,
    stock: Entity<StockScreen>,
    guided: Entity<GuidedFlowScreen>,
    affiliate: Entity<AffiliateScreen>,
    promotion: Entity<PromotionScreen>,
    settings: Entity<SettingsScreen>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    /// `problem` says why the database is not ready, if it isn't.
    pub fn new(problem: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = match problem {
            None => AppState::Ready,
            Some(_) => AppState::DatabaseUnavailable,
        };
        // Back from a merge, the app opens on its report in Settings.
        let place = if cx
            .try_global::<AppBackups>()
            .is_some_and(|backups| backups.merged.is_some())
        {
            Place::Settings
        } else {
            Place::first(preferences::work_context(cx))
        };
        let home = cx.new(|cx| Home::new(problem, cx));
        let opportunities = cx.new(|cx| OpportunitiesScreen::new(window, cx));
        let offers = cx.new(|cx| OffersScreen::new(window, cx));
        let prospects = cx.new(|cx| ProspectsScreen::new(window, cx));
        let products = cx.new(|cx| ProductsScreen::new(window, cx));
        let listings = cx.new(|cx| ListingsScreen::new(window, cx));
        let quality = cx.new(|cx| QualityScreen::new(window, cx));
        let questions = cx.new(|cx| QuestionsScreen::new(window, cx));
        let reputation = cx.new(|cx| ReputationScreen::new(window, cx));
        let promotions = cx.new(|cx| PromotionsScreen::new(window, cx));
        let orders = cx.new(|cx| OrdersScreen::new(window, cx));
        let sales = cx.new(|cx| SalesScreen::new(window, cx));
        let dashboard = cx.new(|cx| DashboardScreen::new(window, cx));
        let purchases = cx.new(|cx| PurchasesScreen::new(window, cx));
        let stock = cx.new(|cx| StockScreen::new(window, cx));
        let guided = cx.new(|cx| GuidedFlowScreen::new(window, cx));
        let affiliate = cx.new(|cx| AffiliateScreen::new(window, cx));
        let promotion = cx.new(|cx| PromotionScreen::new(window, cx));
        let settings = cx.new(|cx| SettingsScreen::new(window, cx));
        // The startup theme guessed the system's appearance before any window
        // existed; this window knows it.
        appearance::follow(
            preferences::appearance(cx).theme,
            appearance::system_mode(window),
            cx,
        );
        let shell = cx.entity().downgrade();
        destination::install(
            move |destination, window, cx| {
                let _ = shell.update(cx, |shell, cx| shell.open(destination, window, cx));
            },
            cx,
        );
        let keyboard = cx.entity().downgrade();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let subscriptions = vec![
            cx.subscribe_in(
                &opportunities,
                window,
                |shell, _, open: &OpenProduct, window, cx| {
                    shell.open_product(open.0, window, cx);
                },
            ),
            cx.subscribe_in(
                &offers,
                window,
                |shell, _, open: &OpenProduct, window, cx| {
                    shell.open_product(open.0, window, cx);
                },
            ),
            cx.subscribe_in(
                &listings,
                window,
                |shell, _, open: &OpenProduct, window, cx| {
                    shell.open_product(open.0, window, cx);
                },
            ),
            cx.subscribe_in(
                &products,
                window,
                |shell, _, start: &StartDraft, window, cx| {
                    shell.go(Place::Listings, window, cx);
                    shell.listings.update(cx, |listings, cx| {
                        listings.refresh(window, cx);
                        listings.start_draft(start.0, window, cx);
                    });
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &home.read(cx).low_stock.clone(),
                window,
                |shell, _, open: &OpenStock, window, cx| {
                    shell
                        .stock
                        .update(cx, |stock, cx| stock.open(Some(open.0), window, cx));
                    shell.go(Place::Stock, window, cx);
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &home.read(cx).low_stock.clone(),
                window,
                |shell, _, _: &OpenLowStock, window, cx| {
                    shell
                        .stock
                        .update(cx, |stock, cx| stock.show_low(window, cx));
                    shell.go(Place::Stock, window, cx);
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &home.read(cx).background.clone(),
                window,
                |shell, _, fix: &Destination, window, cx| shell.open(fix.clone(), window, cx),
            ),
            cx.subscribe_in(
                &home.read(cx).question_alerts.clone(),
                window,
                |shell, _, _: &OpenQuestions, window, cx| {
                    shell.questions.update(cx, QuestionsScreen::refresh);
                    shell.go(Place::Questions, window, cx);
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &home.read(cx).reputation_alerts.clone(),
                window,
                |shell, _, _: &OpenReputation, window, cx| {
                    shell.reputation.update(cx, ReputationScreen::refresh);
                    shell.go(Place::Reputation, window, cx);
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &home.read(cx).order_alerts.clone(),
                window,
                |shell, _, _: &OpenOrders, window, cx| {
                    shell.orders.update(cx, |orders, cx| {
                        orders.show_asking(window, cx);
                        orders.refresh(cx);
                    });
                    shell.go(Place::Orders, window, cx);
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &home.read(cx).order_alerts.clone(),
                window,
                |shell, _, buy: &BuyForSale, window, cx| shell.buy_for(buy, window, cx),
            ),
            cx.subscribe_in(&orders, window, |shell, _, buy: &BuyForSale, window, cx| {
                shell.buy_for(buy, window, cx)
            }),
            cx.subscribe_in(
                &home.read(cx).event_alerts.clone(),
                window,
                |shell, _, _: &OpenCalendar, window, cx| {
                    shell.promotion.update(cx, |promotion, cx| {
                        promotion.open(PromotionTab::Calendar, cx);
                        promotion.refresh(window, cx);
                    });
                    shell.go(Place::Promotion, window, cx);
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &affiliate.read(cx).affiliate_links.clone(),
                window,
                |shell, _, start: &StartPost, window, cx| shell.start_post(start, window, cx),
            ),
            cx.subscribe_in(
                &offers.read(cx).shopee.clone(),
                window,
                |shell, _, start: &StartPost, window, cx| shell.start_post(start, window, cx),
            ),
            cx.subscribe_in(
                &home.read(cx).affiliation_alerts.clone(),
                window,
                |shell, _, open: &OpenGuidedFlow, window, cx| {
                    shell.open_guided(&open.0, window, cx)
                },
            ),
            cx.subscribe_in(
                &guided,
                window,
                |shell, _, _: &OpenProspects, window, cx| {
                    shell
                        .prospects
                        .update(cx, |prospects, cx| prospects.refresh(window, cx));
                    shell.go(Place::Prospects, window, cx);
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &prospects,
                window,
                |shell, _, open: &OpenGuidedFlow, window, cx| {
                    shell.open_guided(&open.0, window, cx)
                },
            ),
            window_size::remember(window, cx),
            // What had the keyboard left the screen.
            cx.on_focus_lost(window, |shell, window, cx| window.focus(&shell.focus, cx)),
            cx.intercept_keystrokes(move |event, window, cx| {
                let Some(command) = shortcuts::command(&event.keystroke) else {
                    return;
                };
                cx.stop_propagation();
                let _ = keyboard.update(cx, |shell, cx| shell.run(command, window, cx));
            }),
            // "Seguir o sistema" switches with the system's light/dark setting.
            cx.observe_window_appearance(window, |_, window, cx| {
                let preference = preferences::appearance(cx).theme;
                appearance::follow(preference, appearance::system_mode(window), cx);
            }),
        ];
        Self {
            place,
            state,
            focus,
            home,
            opportunities,
            offers,
            prospects,
            products,
            listings,
            quality,
            questions,
            reputation,
            promotions,
            orders,
            sales,
            dashboard,
            purchases,
            stock,
            guided,
            affiliate,
            promotion,
            settings,
            _subscriptions: subscriptions,
        }
    }

    /// Opens `place`, asked from another screen; a place the Work Context
    /// does not list brings back All, which lists every place.
    fn go(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if !place.shows_in(preferences::work_context(cx)) {
            self.switch_context(WorkContext::All, window, cx);
        }
        self.place = place;
    }

    fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::Open(place) => self.open(Destination::Place(place), window, cx),
            Command::Shortcuts => {
                self.open(Destination::Settings(SettingsTab::Appearance), window, cx)
            }
            Command::Search => match self.place {
                Place::Orders => self
                    .orders
                    .update(cx, |orders, cx| orders.focus_search(window, cx)),
                Place::Sales => self
                    .sales
                    .update(cx, |sales, cx| sales.focus_search(window, cx)),
                Place::Products => self
                    .products
                    .update(cx, |products, cx| products.focus_search(window, cx)),
                Place::Listings => self
                    .listings
                    .update(cx, |listings, cx| listings.focus_search(window, cx)),
                Place::Stock => self
                    .stock
                    .update(cx, |stock, cx| stock.focus_search(window, cx)),
                _ => {}
            },
            Command::NextTab => self.step_tab(1, cx),
            Command::PreviousTab => self.step_tab(-1, cx),
            Command::LargerText | Command::SmallerText | Command::StandardText => {
                let size = preferences::appearance(cx).text_size;
                let size = match command {
                    Command::LargerText => size.up(),
                    Command::SmallerText => size.down(),
                    _ => TextSize::Standard,
                };
                self.settings
                    .update(cx, |settings, cx| settings.set_text_size(size, cx));
            }
        }
    }

    fn step_tab(&mut self, by: isize, cx: &mut Context<Self>) {
        match self.place {
            Place::Affiliate => self
                .affiliate
                .update(cx, |affiliate, cx| affiliate.step_tab(by, cx)),
            Place::Promotion => self
                .promotion
                .update(cx, |promotion, cx| promotion.step_tab(by, cx)),
            Place::Settings => self
                .settings
                .update(cx, |settings, cx| settings.step_tab(by, cx)),
            _ => {}
        }
    }

    /// Opens Compras with a new Purchase Order filled in for a sale on an
    /// On-Order Listing.
    fn buy_for(&mut self, buy: &BuyForSale, window: &mut Window, cx: &mut Context<Self>) {
        self.purchases.update(cx, |purchases, cx| {
            purchases.buy_for(buy.0.clone(), window, cx)
        });
        self.go(Place::Purchases, window, cx);
        cx.notify();
    }

    fn open_product(&mut self, product: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        self.products
            .update(cx, |products, cx| products.open(product, window, cx));
        self.go(Place::Products, window, cx);
        cx.notify();
    }

    /// Opens a new post from a link, in All when the Work Context does not
    /// show the link's Platform.
    fn start_post(&mut self, start: &StartPost, window: &mut Window, cx: &mut Context<Self>) {
        if !preferences::work_context(cx).shows_platform(start.platform) {
            self.switch_context(WorkContext::All, window, cx);
        }
        self.promotion
            .update(cx, |promotion, cx| promotion.start_post(start, window, cx));
        self.go(Place::Promotion, window, cx);
        cx.notify();
    }

    fn navigation(&self, cx: &mut Context<Self>) -> Navigation {
        let shell = cx.entity().downgrade();
        Navigation {
            current: self.place,
            context: preferences::work_context(cx),
            state: self.state.clone(),
            on_pick: Rc::new(move |place, window, cx| {
                let _ = shell.update(cx, |shell, cx| shell.visit(place, window, cx));
            }),
        }
    }

    /// Shows `place`, read again.
    fn visit(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.place = place;
        // Each visit reads its data again: another screen may
        // have changed it.
        match place {
            Place::Opportunities => self
                .opportunities
                .update(cx, |opportunities, cx| opportunities.refresh(window, cx)),
            Place::Offers => self
                .offers
                .update(cx, |offers, cx| offers.refresh(window, cx)),
            Place::Prospects => self
                .prospects
                .update(cx, |prospects, cx| prospects.refresh(window, cx)),
            Place::Products => self
                .products
                .update(cx, |products, cx| products.refresh(window, cx)),
            Place::Listings => self
                .listings
                .update(cx, |listings, cx| listings.refresh(window, cx)),
            Place::Quality => self.quality.update(cx, QualityScreen::refresh),
            Place::Questions => self.questions.update(cx, QuestionsScreen::refresh),
            Place::Reputation => self.reputation.update(cx, ReputationScreen::refresh),
            Place::Promotions => self
                .promotions
                .update(cx, |promotions, cx| promotions.refresh(window, cx)),
            Place::Orders => self.orders.update(cx, OrdersScreen::refresh),
            Place::Sales => self.sales.update(cx, SalesScreen::refresh),
            Place::Dashboard => self.dashboard.update(cx, DashboardScreen::refresh),
            Place::Purchases => self
                .purchases
                .update(cx, |purchases, cx| purchases.refresh(window, cx)),
            Place::Stock => self.stock.update(cx, |stock, cx| stock.refresh(window, cx)),
            Place::GuidedFlow => self
                .guided
                .update(cx, |guided, cx| guided.refresh(window, cx)),
            Place::Affiliate => self
                .affiliate
                .update(cx, |affiliate, cx| affiliate.refresh(window, cx)),
            Place::Promotion => self
                .promotion
                .update(cx, |promotion, cx| promotion.refresh(window, cx)),
            Place::Today => self.home.update(cx, Home::refresh),
            Place::Settings => {}
        }
        cx.notify();
    }

    /// Goes where a link or a button asked, reading it again.
    fn open(&mut self, destination: Destination, window: &mut Window, cx: &mut Context<Self>) {
        let place = match destination {
            // A screen named without a tab is its first one, not the one the
            // owner last left.
            Destination::Place(place) => {
                match place {
                    Place::Affiliate => self
                        .affiliate
                        .update(cx, |affiliate, cx| affiliate.open(Default::default(), cx)),
                    Place::Promotion => self
                        .promotion
                        .update(cx, |promotion, cx| promotion.open(Default::default(), cx)),
                    _ => {}
                }
                place
            }
            Destination::Affiliate(tab) => {
                self.affiliate
                    .update(cx, |affiliate, cx| affiliate.open(tab, cx));
                Place::Affiliate
            }
            Destination::Promotion(tab) => {
                self.promotion
                    .update(cx, |promotion, cx| promotion.open(tab, cx));
                Place::Promotion
            }
            Destination::Settings(tab) => {
                self.settings
                    .update(cx, |settings, cx| settings.open(tab, cx));
                Place::Settings
            }
            Destination::Connection(connection) => {
                self.settings.update(cx, |settings, cx| {
                    settings.open_connection(connection, cx);
                });
                Place::Settings
            }
            Destination::Order(id) => {
                self.orders
                    .update(cx, |orders, cx| orders.show_order(id, window, cx));
                Place::Orders
            }
            Destination::Question(id) => {
                self.questions
                    .update(cx, |questions, cx| questions.show_question(id, cx));
                Place::Questions
            }
            Destination::Product(product) => {
                self.stock
                    .update(cx, |stock, cx| stock.open(Some(product), window, cx));
                Place::Stock
            }
        };
        self.go(place, window, cx);
        self.visit(place, window, cx);
    }
}

impl Shell {
    /// Shows the Passo a passo on `program`.
    fn open_guided(&mut self, program: &Program, window: &mut Window, cx: &mut Context<Self>) {
        self.guided
            .update(cx, |guided, cx| guided.open_program(program, window, cx));
        self.go(Place::GuidedFlow, window, cx);
        cx.notify();
    }

    /// Shows `context` from the next frame on: each screen closes what it
    /// had open on another channel or Platform without sending it, and a
    /// place the context does not list gives way to its first place.
    fn switch_context(
        &mut self,
        context: WorkContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if preferences::work_context(cx) == context {
            return;
        }
        let saving = preferences::set_work_context(context, cx);
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = saving.await {
                    mascate_platform::log_error!("{error}");
                }
            })
            .detach();
        self.listings
            .update(cx, |listings, cx| listings.follow_context(window, cx));
        self.orders.update(cx, OrdersScreen::follow_context);
        self.promotions
            .update(cx, |promotions, cx| promotions.follow_context(window, cx));
        self.affiliate
            .update(cx, |affiliate, cx| affiliate.follow_context(window, cx));
        self.guided
            .update(cx, |guided, cx| guided.follow_context(window, cx));
        self.prospects
            .update(cx, |prospects, cx| prospects.follow_context(window, cx));
        self.promotion.update(cx, PromotionScreen::follow_context);
        self.dashboard.update(cx, DashboardScreen::refresh);
        self.offers.update(cx, |_, cx| cx.notify());
        self.quality.update(cx, |_, cx| cx.notify());
        self.sales.update(cx, |_, cx| cx.notify());
        self.home.update(cx, |_, cx| cx.notify());
        if !self.place.shows_in(context) {
            self.place = Place::first(context);
            match self.place {
                Place::GuidedFlow => self
                    .guided
                    .update(cx, |guided, cx| guided.refresh(window, cx)),
                _ => self.home.update(cx, Home::refresh),
            }
        }
        cx.notify();
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let navigation = self.navigation(cx);
        let shell = cx.entity().downgrade();
        let screen = match self.place {
            Place::Today => self.home.clone().into_any_element(),
            Place::Opportunities => self.opportunities.clone().into_any_element(),
            Place::Offers => self.offers.clone().into_any_element(),
            Place::Prospects => self.prospects.clone().into_any_element(),
            Place::Products => self.products.clone().into_any_element(),
            Place::Listings => self.listings.clone().into_any_element(),
            Place::Quality => self.quality.clone().into_any_element(),
            Place::Questions => self.questions.clone().into_any_element(),
            Place::Reputation => self.reputation.clone().into_any_element(),
            Place::Promotions => self.promotions.clone().into_any_element(),
            Place::Orders => self.orders.clone().into_any_element(),
            Place::Sales => self.sales.clone().into_any_element(),
            Place::Dashboard => self.dashboard.clone().into_any_element(),
            Place::Purchases => self.purchases.clone().into_any_element(),
            Place::Stock => self.stock.clone().into_any_element(),
            Place::GuidedFlow => self.guided.clone().into_any_element(),
            Place::Affiliate => self.affiliate.clone().into_any_element(),
            Place::Promotion => self.promotion.clone().into_any_element(),
            Place::Settings => self.settings.clone().into_any_element(),
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .child(title_bar::title_bar(
                preferences::work_context(cx),
                Rc::new(move |context, window, cx| {
                    let _ = shell.update(cx, |shell, cx| shell.switch_context(context, window, cx));
                }),
                window,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(layout::shell(navigation, screen, window, cx)),
            )
    }
}
