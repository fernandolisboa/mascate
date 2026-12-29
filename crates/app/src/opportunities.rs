//! Oportunidades (#11): Supplier Offers crossed with Mercado Livre demand,
//! ranked by score, with the Estimated Margin after the channel's Fees; the
//! best sellers of the owner's Mascate Categories (#237); the assumptions behind
//! the margins; and the steps from an Opportunity to a Product (the #9 flow)
//! or to the bin, with a reason.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Entity, EventEmitter, SharedString, Subscription, Window, div, px};
use mascate_catalog::{
    Catalog, CatalogError, DemandCategory, DemandSync, DiscoverySettings, MascateCategory,
    Opportunity, OpportunityFilter, Product, RankedBestSeller, Sku,
};
use mascate_integrations::{Connection, ConnectionState};
use mascate_kernel::{Currency, ListingType, Money, Percentage, RecordId, Timestamp, parse_amount};

use crate::appearance::look;
use crate::catalog::{self, NO_DATABASE, failure};
use crate::connections::AppConnections;
use crate::controls::{Button, Input};
use crate::destination::{self, Destination};
use crate::failures;
use crate::forms::{Outcome, amount_text, count, input, notice, percent_text};
use crate::kit::{self, Framed as _};
use crate::layout;
use crate::long_list::LongList;
use crate::mascate_categories::{CategoriesChanged, MascateCategoriesSection};
use crate::mercado_livre;
use crate::offers::OpenProduct;
use crate::parts::{Place, ScreenParts};
use crate::pricing;
use crate::table::scaled;

/// The step an Opportunity's row is in, below it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    CreateProduct,
    Dismiss,
}

/// Everything the screen shows, read in one go off the UI thread.
struct Snapshot {
    settings: DiscoverySettings,
    tax: Percentage,
    followed: Vec<MascateCategory>,
    opportunities: Vec<Opportunity>,
    best_sellers: Vec<RankedBestSeller>,
    offers: usize,
    dismissed: u64,
    last_sync: Option<Timestamp>,
    products: Vec<Product>,
    connection: ConnectionState,
}

/// What a background change hands back for the screen to act on.
enum Changed {
    Nothing,
    Synced(DemandSync),
    Product(Product),
    Sku(Sku),
    Saved(&'static str),
}

/// Why a change failed, as the owner reads it.
enum Failure {
    Catalog(CatalogError),
    Text(String),
}

impl From<CatalogError> for Failure {
    fn from(error: CatalogError) -> Self {
        Failure::Catalog(error)
    }
}

pub struct OpportunitiesScreen {
    settings: DiscoverySettings,
    listing_type: ListingType,
    /// Whether the assumptions are open as a form.
    editing_assumptions: bool,
    fee: Entity<InputState>,
    shipping: Entity<InputState>,
    /// The tax rate every margin uses, set in Settings.
    tax: Percentage,
    min_margin: Entity<InputState>,
    min_price: Entity<InputState>,
    max_price: Entity<InputState>,
    category: Option<String>,
    filter: OpportunityFilter,
    /// The owner's Mascate Categories, the chips over the best sellers.
    followed: Vec<MascateCategory>,
    categories: Entity<MascateCategoriesSection>,
    opportunities: Vec<Opportunity>,
    best_sellers: Vec<RankedBestSeller>,
    /// The category chip on over the best sellers; `None` lists them all.
    best_seller_category: Option<RecordId>,
    /// How many Supplier Offers there are to compare.
    offers: usize,
    dismissed: u64,
    last_sync: Option<Timestamp>,
    products: Vec<Product>,
    connection: Option<ConnectionState>,
    /// The Opportunity whose row is open, and for what.
    step: Option<(RecordId, Step)>,
    product_name: Entity<InputState>,
    product_sku: Entity<InputState>,
    reason: Entity<InputState>,
    busy: bool,
    syncing: bool,
    list: LongList,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    /// The outcome of the last action on the whole screen.
    outcome: Option<Outcome>,
    /// The outcome of the last step on a row.
    row_outcome: Option<Outcome>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OpenProduct> for OpportunitiesScreen {}

impl OpportunitiesScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let categories = cx.new(|cx| MascateCategoriesSection::new(window, cx));
        let subscriptions = vec![cx.subscribe_in(
            &categories,
            window,
            |this, _, _: &CategoriesChanged, window, cx| this.read(window, cx),
        )];
        let mut screen = Self {
            settings: DiscoverySettings::default(),
            listing_type: ListingType::default(),
            editing_assumptions: false,
            fee: input("14", window, cx),
            shipping: input("20,00", window, cx),
            tax: Percentage::ZERO,
            min_margin: input("Ex.: 20", window, cx),
            min_price: input("De", window, cx),
            max_price: input("Até", window, cx),
            category: None,
            filter: OpportunityFilter::default(),
            followed: Vec::new(),
            categories,
            opportunities: Vec::new(),
            best_sellers: Vec::new(),
            best_seller_category: None,
            offers: 0,
            dismissed: 0,
            last_sync: None,
            products: Vec::new(),
            connection: None,
            step: None,
            product_name: input("Nome do produto", window, cx),
            product_sku: input("SKU", window, cx),
            reason: input("Por que não serve? Ex.: produto diferente", window, cx),
            busy: false,
            syncing: false,
            list: LongList::new("opportunities"),
            reads: 0,
            loaded: false,
            outcome: None,
            row_outcome: None,
            _subscriptions: subscriptions,
        };
        screen.read(window, cx);
        screen
    }

    /// Reads everything again, as when the screen comes into view.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.categories
            .update(cx, |categories, cx| categories.refresh(window, cx));
        self.read(window, cx);
    }

    /// Reads the screen's own data again.
    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run(
            window,
            cx,
            |_| async { Ok(Changed::Nothing) },
            |_, _, _, _| {},
        );
    }

    /// Runs `change` off the UI thread, then reads the screen's data again
    /// and hands what the change returned to `then`.
    fn run<F, Fut>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: F,
        then: impl FnOnce(&mut Self, Changed, &mut Window, &mut Context<Self>) + 'static,
    ) where
        F: FnOnce(Arc<Catalog>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Changed, Failure>> + Send,
    {
        let (Some(catalog), Some(taxes)) = (catalog::catalog(cx), pricing::taxes(cx)) else {
            return;
        };
        let connections = cx.global::<AppConnections>().0.clone();
        let filter = self.filter.clone();
        self.reads += 1;
        let read = self.reads;
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            let changed = change(catalog.clone()).await;
            let read = async {
                let tax = taxes.rate().await.map_err(|error| {
                    Failure::Text(failures::technical(
                        "Não consegui ler a alíquota de imposto",
                        &error,
                    ))
                })?;
                Ok::<_, Failure>(Snapshot {
                    settings: catalog.discovery_settings().await?,
                    followed: catalog.mascate_categories().await?,
                    opportunities: catalog.opportunities(&filter, tax).await?,
                    best_sellers: catalog.best_sellers().await?,
                    offers: catalog.offers().await?.len(),
                    dismissed: catalog.dismissed_opportunities().await?,
                    last_sync: catalog.last_demand_sync().await?,
                    products: catalog.products().await?,
                    connection: connections.state(Connection::MercadoLivre),
                    tax,
                })
            }
            .await;
            (changed, read)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (changed, read_back) = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.reads == read {
                    this.loaded = true;
                    this.busy = false;
                    this.syncing = false;
                    match read_back {
                        Ok(snapshot) => this.show(snapshot, window, cx),
                        Err(error) => this.outcome = Some(Outcome::Failed(reading(&error).into())),
                    }
                }
                match changed {
                    Ok(changed) => then(this, changed, window, cx),
                    Err(error) => this.failed(&error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows a failure where the owner acted: the open row, or the screen.
    fn failed(&mut self, error: &Failure) {
        let text = Outcome::Failed(reading(error).into());
        if self.step.is_some() {
            self.row_outcome = Some(text);
        } else {
            self.outcome = Some(text);
        }
    }

    fn show(&mut self, snapshot: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        // The fields show what is saved until the owner types over them.
        if self.settings != snapshot.settings {
            self.settings = snapshot.settings;
            self.fill_assumptions(window, cx);
        }
        self.tax = snapshot.tax;
        if self
            .step
            .is_some_and(|(open, _)| !snapshot.opportunities.iter().any(|o| o.id == open))
        {
            self.step = None;
        }
        self.followed = snapshot.followed;
        self.opportunities = snapshot.opportunities;
        self.best_sellers = snapshot.best_sellers;
        if self
            .best_seller_category
            .as_ref()
            .is_some_and(|chosen| !self.followed.iter().any(|category| category.id == *chosen))
        {
            self.best_seller_category = None;
        }
        self.offers = snapshot.offers;
        self.dismissed = snapshot.dismissed;
        self.last_sync = snapshot.last_sync;
        self.products = snapshot.products;
        self.connection = Some(snapshot.connection);
    }

    fn connected(&self) -> bool {
        self.connection == Some(ConnectionState::Connected)
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = mercado_livre::adapter(cx) else {
            return;
        };
        self.outcome = None;
        self.step = None;
        self.syncing = true;
        self.run(
            window,
            cx,
            move |catalog| async move {
                Ok(Changed::Synced(catalog.sync_demand(source.as_ref()).await?))
            },
            |this, changed, _, _| {
                if let Changed::Synced(report) = changed {
                    this.outcome = Some(Outcome::Done(synced(&report).into()));
                }
            },
        );
    }

    /// Puts the saved assumptions in the form.
    fn fill_assumptions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.listing_type = self.settings.listing_type;
        let fee = percent_text(self.settings.estimated_fee);
        let shipping = amount_text(self.settings.estimated_shipping);
        self.fee
            .update(cx, |input, cx| input.set_value(fee, window, cx));
        self.shipping
            .update(cx, |input, cx| input.set_value(shipping, window, cx));
    }

    fn save_assumptions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fee = Percentage::parse(&self.fee.read(cx).value());
        let shipping = parse_amount(&self.shipping.read(cx).value())
            .filter(|amount| !amount.is_sign_negative())
            .map(|amount| Money::new(amount, Currency::Brl));
        let (Some(fee), Some(shipping)) = (fee, shipping) else {
            self.outcome = Some(Outcome::Failed(
                "Digite a tarifa como porcentagem de 0 a 100 (ex.: 14 ou 12,5) e o frete como \
                 20,00."
                    .into(),
            ));
            cx.notify();
            return;
        };
        let settings = DiscoverySettings {
            listing_type: self.listing_type,
            estimated_fee: fee,
            estimated_shipping: shipping,
        };
        self.outcome = None;
        self.run(
            window,
            cx,
            move |catalog| async move {
                catalog.save_discovery_settings(settings).await?;
                Ok(Changed::Saved(
                    "Premissas salvas; as margens abaixo já usam os valores novos.",
                ))
            },
            |this, changed, _, _| {
                if let Changed::Saved(text) = changed {
                    this.editing_assumptions = false;
                    this.outcome = Some(Outcome::Done(text.into()));
                }
            },
        );
    }

    fn apply_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let number = |input: &Entity<InputState>| {
            let text = input.read(cx).value().to_string();
            if text.trim().is_empty() {
                Ok(None)
            } else {
                parse_amount(text.trim_end_matches('%')).map(Some).ok_or(())
            }
        };
        let (Ok(min_margin), Ok(min_price), Ok(max_price)) = (
            number(&self.min_margin),
            number(&self.min_price),
            number(&self.max_price),
        ) else {
            self.outcome = Some(Outcome::Failed(
                "Digite os filtros como números: margem 20, preço 49,90.".into(),
            ));
            cx.notify();
            return;
        };
        self.filter = OpportunityFilter {
            min_margin,
            category: self.category.clone(),
            min_price,
            max_price,
        };
        self.outcome = None;
        self.read(window, cx);
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for input in [&self.min_margin, &self.min_price, &self.max_price] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.category = None;
        self.filter = OpportunityFilter::default();
        self.read(window, cx);
    }

    fn open_step(
        &mut self,
        opportunity: RecordId,
        step: Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step = Some((opportunity, step));
        self.row_outcome = None;
        self.outcome = None;
        let Some(found) = self.opportunities.iter().find(|o| o.id == opportunity) else {
            return;
        };
        match step {
            Step::CreateProduct => {
                let name = found.product_name.clone();
                self.product_name
                    .update(cx, |input, cx| input.set_value(name.clone(), window, cx));
                self.product_sku
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.run(
                    window,
                    cx,
                    move |catalog| async move { Ok(Changed::Sku(catalog.suggest_sku(&name).await?)) },
                    |this, changed, window, cx| {
                        if let Changed::Sku(sku) = changed {
                            this.product_sku.update(cx, |input, cx| {
                                input.set_value(sku.to_string(), window, cx)
                            });
                        }
                    },
                );
            }
            Step::Dismiss => {
                self.reason
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        cx.notify();
    }

    /// The #9 flow: the Opportunity's offer becomes a Product with its folder.
    fn create_product(&mut self, offer: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.product_name.read(cx).value().to_string();
        let sku = self.product_sku.read(cx).value().to_string();
        self.row_outcome = None;
        self.run(
            window,
            cx,
            move |catalog| async move {
                Ok(Changed::Product(
                    catalog.create_product(offer, &name, &sku).await?,
                ))
            },
            |this, changed, _, _| {
                if let Changed::Product(product) = changed {
                    this.step = None;
                    this.outcome = Some(Outcome::Done(
                        format!(
                            "Produto {} criado, com a pasta para os arquivos dele.",
                            product.sku
                        )
                        .into(),
                    ));
                }
            },
        );
    }

    fn dismiss(&mut self, opportunity: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let reason = self.reason.read(cx).value().to_string();
        self.row_outcome = None;
        self.run(
            window,
            cx,
            move |catalog| async move {
                catalog.dismiss_opportunity(opportunity, &reason).await?;
                Ok(Changed::Saved(
                    "Oportunidade descartada; ela não volta nos próximos Syncs.",
                ))
            },
            |this, changed, _, _| {
                if let Changed::Saved(text) = changed {
                    this.step = None;
                    this.outcome = Some(Outcome::Done(text.into()));
                }
            },
        );
    }

    fn render_sync(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let when = match self.last_sync {
            Some(at) => format!("Último Sync: {}", catalog::day_and_time(at)),
            None => "Nenhum Sync ainda.".into(),
        };
        h_flex()
            .gap_2()
            .items_center()
            .child(div().text_xs().text_color(t.text2).child(when))
            .child(
                Button::new("sync-demand")
                    .label("Sincronizar")
                    .icon(IconName::RefreshCw)
                    .primary()
                    .small()
                    .loading(self.syncing)
                    .disabled(self.busy || !self.connected())
                    .on_click(cx.listener(|this, _, window, cx| this.sync(window, cx))),
            )
            .into_any_element()
    }

    fn render_assumptions(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        if !self.editing_assumptions {
            return self.render_saved_assumptions(cx);
        }
        let field = |label: &'static str, width: f32, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .w(scaled(width))
                .child(div().text_sm().font_medium().child(label))
                .child(Input::new(input).small())
        };
        let listing = |kind: ListingType| {
            let on = self.listing_type == kind;
            Button::new(("listing-type", kind as usize))
                .label(kind.name())
                .small()
                .map(|button| {
                    if on {
                        button.primary()
                    } else {
                        button.outline()
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.listing_type = kind;
                    cx.notify();
                }))
        };
        v_flex()
            .gap_3()
            .p_4()
            .framed(&t)
            .child(kit::section_heading("Premissas do cálculo"))
            .child(div().text_sm().text_color(t.text2).child(destination::text(
                format!(
                    "A tarifa vem do Mercado Livre para a categoria e o preço; sem ela, vale a \
                 tarifa estimada. O frete estimado entra a partir de R$ 79,00, quando o frete \
                 grátis é obrigatório, e vale também para a sugestão de preço dos anúncios. O \
                 imposto ({}) vem de Configurações › Vendas › Preços e margens.",
                    self.tax.to_pt_br()
                ),
                cx,
            )))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_end()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_sm().font_medium().child("Tipo de anúncio"))
                            .child(h_flex().gap_1().children(ListingType::ALL.map(listing))),
                    )
                    .child(field("Tarifa estimada (%)", 150., &self.fee))
                    .child(field("Frete estimado (R$)", 150., &self.shipping))
                    .child(
                        Button::new("save-assumptions")
                            .label("Salvar premissas")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.save_assumptions(window, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("close-assumptions")
                            .label("Cancelar")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing_assumptions = false;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    /// The assumptions as they are saved, and the button that opens them.
    fn render_saved_assumptions(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let values = format!(
            "Anúncio {} · tarifa estimada de {} · frete estimado de {} · imposto de {}",
            self.settings.listing_type.name(),
            self.settings.estimated_fee.to_pt_br(),
            self.settings.estimated_shipping.to_pt_br(),
            self.tax.to_pt_br()
        );
        h_flex()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .items_center()
            .p_4()
            .framed(&t)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(scaled(260.))
                    .gap_1()
                    .child(kit::section_heading("Premissas do cálculo"))
                    .when(self.loaded, |lines| {
                        lines.child(div().text_sm().text_color(t.text2).child(values))
                    }),
            )
            .child(
                Button::new("edit-assumptions")
                    .label("Editar premissas")
                    .outline()
                    .small()
                    .disabled(!self.loaded)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.fill_assumptions(window, cx);
                        this.editing_assumptions = true;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let mut categories: Vec<DemandCategory> = Vec::new();
        for opportunity in &self.opportunities {
            if let Some(category) = &opportunity.category
                && !categories.iter().any(|known| known.id == category.id)
            {
                categories.push(category.clone());
            }
        }
        if let Some(wanted) = &self.filter.category
            && !categories.iter().any(|known| &known.id == wanted)
        {
            categories.push(DemandCategory {
                id: wanted.clone(),
                name: wanted.clone(),
            });
        }
        let chip = |index: usize, label: SharedString, value: Option<String>| {
            let on = self.category == value;
            Button::new(("category-filter", index))
                .label(label)
                .small()
                .map(|b| if on { b.primary() } else { b.outline() })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.category = value.clone();
                    this.apply_filters(window, cx);
                }))
        };
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .w(scaled(130.))
                .child(div().text_xs().text_color(t.text2).child(label))
                .child(Input::new(input).small())
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(chip(0, "Todas as categorias".into(), None))
                    .children(categories.iter().enumerate().map(|(index, category)| {
                        chip(
                            index + 1,
                            category.name.clone().into(),
                            Some(category.id.clone()),
                        )
                    })),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_end()
                    .child(field("Margem mínima (%)", &self.min_margin))
                    .child(field("Preço de (R$)", &self.min_price))
                    .child(field("Preço até (R$)", &self.max_price))
                    .child(
                        Button::new("apply-filters")
                            .label("Filtrar")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.apply_filters(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("clear-filters")
                            .label("Limpar")
                            .ghost()
                            .small()
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.clear_filters(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_opportunity(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let opportunity = &self.opportunities[index];
        let id = opportunity.id;
        let offer = opportunity.offer.id;
        let step = self
            .step
            .filter(|(open, _)| *open == id)
            .map(|(_, step)| step);
        let product = opportunity
            .offer
            .product
            .and_then(|product| self.products.iter().find(|p| p.id == product));
        let margin_ink = if opportunity.margin.amount.is_negative() {
            t.danger
        } else {
            t.success
        };
        let estimated = |estimated: bool| if estimated { " (estimado)" } else { "" };
        let breakdown = format!(
            "{} médio − tarifa {}{} − frete {}{} − imposto {} − custo {}",
            opportunity.sale_price.to_pt_br(),
            opportunity.sale_fee.amount.to_pt_br(),
            estimated(opportunity.sale_fee.estimated),
            opportunity.shipping.amount.to_pt_br(),
            estimated(
                opportunity.shipping.estimated && !opportunity.shipping.amount.amount().is_zero()
            ),
            opportunity.tax.to_pt_br(),
            opportunity.cost.to_pt_br(),
        );
        let mut tags = h_flex().flex_wrap().gap_1();
        if let Some(position) = opportunity.best_seller {
            tags = tags.child(kit::tag(
                format!("{position}º mais vendido"),
                t.accent_text,
                cx,
            ));
        }
        if let Some(category) = &opportunity.category {
            tags = tags.child(kit::tag(category.name.clone(), t.text2, cx));
        }
        tags = tags
            .child(kit::tag(
                competitors_text(opportunity.competitors),
                t.text2,
                cx,
            ))
            .child(kit::tag(
                format!(
                    "{} a {}",
                    opportunity.lowest_price.to_pt_br(),
                    opportunity.highest_price.to_pt_br()
                ),
                t.text2,
                cx,
            ))
            .child(kit::tag(
                format!(
                    "pontuação {}",
                    opportunity
                        .score
                        .round_dp(1)
                        .normalize()
                        .to_string()
                        .replace('.', ",")
                ),
                t.text2,
                cx,
            ));

        let actions = h_flex()
            .gap_2()
            .flex_wrap()
            .items_center()
            .map(|row| match (product, step) {
                (Some(product), _) => {
                    let product_id = product.id;
                    row.child(kit::tag(product.sku.to_string(), t.accent_text, cx))
                        .child(
                            Button::new(("open-product", index))
                                .label("Abrir ficha")
                                .icon(IconName::ChevronRight)
                                .ghost()
                                .small()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(OpenProduct(product_id));
                                })),
                        )
                }
                (None, None) => row.child(
                    Button::new(("create-product", index))
                        .label("Criar produto")
                        .outline()
                        .small()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_step(id, Step::CreateProduct, window, cx)
                        })),
                ),
                (None, Some(_)) => row,
            })
            .when(step.is_none(), |row| {
                row.child(
                    Button::new(("dismiss", index))
                        .label("Descartar")
                        .ghost()
                        .small()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_step(id, Step::Dismiss, window, cx)
                        })),
                )
            });

        let cancel = Button::new(("cancel-step", index))
            .label("Cancelar")
            .ghost()
            .small()
            .on_click(cx.listener(|this, _, _, cx| {
                this.step = None;
                this.row_outcome = None;
                cx.notify();
            }));
        let step_form =
            step.map(|step| {
                let row = h_flex().flex_wrap().gap_2().items_end();
                match step {
                    Step::CreateProduct => row
                        .child(
                            v_flex()
                                .gap_1()
                                .w(scaled(300.))
                                .child(div().text_sm().font_medium().child("Nome do produto"))
                                .child(Input::new(&self.product_name).small()),
                        )
                        .child(
                            v_flex()
                                .gap_1()
                                .w(scaled(200.))
                                .child(div().text_sm().font_medium().child("SKU"))
                                .child(Input::new(&self.product_sku).small()),
                        )
                        .child(
                            Button::new(("confirm-create", index))
                                .label("Criar")
                                .primary()
                                .small()
                                .loading(self.busy)
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.create_product(offer, window, cx)
                                })),
                        )
                        .child(cancel),
                    Step::Dismiss => row
                        .child(
                            v_flex()
                                .gap_1()
                                .w(scaled(420.))
                                .child(div().text_sm().font_medium().child("Motivo"))
                                .child(Input::new(&self.reason).small()),
                        )
                        .child(
                            Button::new(("confirm-dismiss", index))
                                .label("Descartar")
                                .danger()
                                .small()
                                .loading(self.busy)
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dismiss(id, window, cx)
                                })),
                        )
                        .child(cancel),
                }
            });

        v_flex()
            .gap_2()
            .p_3()
            .framed(&t)
            .border_color(if step.is_some() {
                t.accent_edge
            } else {
                t.frame
            })
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .justify_between()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_0p5()
                            .child(div().font_medium().child(opportunity.product_name.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(t.text2)
                                    .truncate()
                                    .child(format!(
                                        "Oferta: {} · {}",
                                        opportunity.offer.title, opportunity.offer.supplier.name
                                    )),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_none()
                            .items_end()
                            .gap_0p5()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(margin_ink)
                                    .child(opportunity.margin.amount.to_pt_br()),
                            )
                            .child(div().text_xs().text_color(margin_ink).child(format!(
                                "margem estimada {}",
                                opportunity.margin.percent_to_pt_br()
                            ))),
                    ),
            )
            .child(tags)
            .child(div().text_xs().text_color(t.text2).child(breakdown))
            .child(actions)
            .children(step_form)
            .when(step.is_some(), |card| {
                card.children(self.row_outcome.as_ref().map(|outcome| notice(outcome, cx)))
            })
            .into_any_element()
    }

    fn render_best_sellers(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let mut section = v_flex().gap_3().child(
            h_flex()
                .gap_2()
                .items_baseline()
                .flex_wrap()
                .child(kit::section_heading("Mais vendidos no Mercado Livre"))
                .when(!self.best_sellers.is_empty(), |heading| {
                    heading.child(div().text_xs().text_color(t.text2).child(format!(
                        "{}, cada um uma vez só, das suas {}",
                        count(self.best_sellers.len(), "produto", "produtos"),
                        count(self.followed.len(), "categoria", "categorias")
                    )))
                }),
        );
        if !self.loaded {
            return section
                .child(kit::reading("os mais vendidos", cx))
                .into_any_element();
        }
        if self.best_sellers.is_empty() {
            let text = best_sellers_missing(self.followed.len(), self.last_sync.is_some());
            return section
                .child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child(destination::text(text, cx)),
                )
                .into_any_element();
        }
        let chosen = self.best_seller_category;
        let chip = |index: usize, label: String, value: Option<RecordId>| {
            let on = chosen == value;
            Button::new(("best-seller-category", index))
                .label(label)
                .small()
                .map(|b| if on { b.primary() } else { b.outline() })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.best_seller_category = value;
                    cx.notify();
                }))
        };
        section = section.child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .child(chip(
                    0,
                    format!("Todas ({})", self.best_sellers.len()),
                    None,
                ))
                .children(self.followed.iter().enumerate().map(|(index, category)| {
                    let ranked = self
                        .best_sellers
                        .iter()
                        .filter(|b| b.position_in(category.id).is_some())
                        .count();
                    chip(
                        index + 1,
                        format!("{} ({ranked})", category.name),
                        Some(category.id),
                    )
                })),
        );
        let rows = shown_best_sellers(&self.best_sellers, chosen);
        section
            .child(
                v_flex()
                    .gap_1()
                    .p_3()
                    .framed(&t)
                    .children(rows.into_iter().map(|(position, ranked)| {
                        let seller = &ranked.best_seller;
                        let places = ranked
                            .rankings
                            .iter()
                            .map(|rank| format!("{} {}º", rank.category.name, rank.position))
                            .collect::<Vec<_>>()
                            .join(" · ");
                        h_flex()
                            .gap_2()
                            .items_center()
                            .text_sm()
                            .children(position.map(|position| {
                                div()
                                    .w(px(28.))
                                    .flex_none()
                                    .text_color(t.text2)
                                    .child(format!("{position}º"))
                            }))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(seller.title.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.text2)
                                            .truncate()
                                            .child(places),
                                    ),
                            )
                            .children(seller.price.map(|price| {
                                div()
                                    .flex_none()
                                    .text_color(t.text2)
                                    .child(price.to_pt_br())
                            }))
                            .child(if ranked.has_opportunity {
                                kit::tag("com oferta", t.success, cx)
                            } else {
                                kit::tag("sem oferta", t.text2, cx)
                            })
                    })),
            )
            .into_any_element()
    }
}

impl Render for OpportunitiesScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let mut parts = ScreenParts::new("Oportunidades");
        if catalog::catalog(cx).is_none() {
            parts
                .notices
                .push(kit::error_notice(NO_DATABASE, cx).into_any_element());
            return layout::screen(parts, cx);
        }
        parts.actions.push(self.render_sync(cx));
        if let Some(state) = &self.connection
            && *state != ConnectionState::Connected
        {
            parts
                .notices
                .push(kit::info_notice(mercado_livre::not_connected(state), cx).into_any_element());
        }
        if self.step.is_none() {
            parts
                .notices
                .extend(self.outcome.as_ref().map(|outcome| notice(outcome, cx)));
        }
        let heading = match self.opportunities.len() {
            0 => "Oportunidades".to_owned(),
            1 => "1 oportunidade".to_owned(),
            count => format!("{count} oportunidades"),
        };
        let empty = if !self.loaded {
            "Lendo as oportunidades…".to_owned()
        } else if self.filter == OpportunityFilter::default() {
            no_opportunities(self.offers, self.last_sync.is_some())
        } else {
            "Nenhuma oportunidade passa nesses filtros.".to_owned()
        };
        let ids = self
            .opportunities
            .iter()
            .map(|opportunity| opportunity.id)
            .collect();
        let rows = self.list.rows(ids, px(12.), cx, |this, at, cx| {
            this.render_opportunity(at, cx)
        });
        parts.content.push(
            v_flex()
                .gap_3()
                .child(kit::heading_with_hint(
                    heading,
                    "ordenadas pela pontuação: margem estimada, mais vendido e concorrência",
                    cx,
                ))
                .child(self.render_filters(cx))
                .when(self.opportunities.is_empty(), |list| {
                    // Without a single offer, registering one is the next step.
                    let next = (self.loaded && self.offers == 0).then(|| {
                        destination::button(
                            "go-to-offers",
                            "Ir para Ofertas",
                            Destination::Place(Place::Offers),
                        )
                    });
                    list.child(kit::empty_state(empty, next.into_iter().collect(), cx))
                })
                .child(rows)
                .when(self.dismissed > 0, |list| {
                    list.child(
                        div()
                            .text_xs()
                            .text_color(t.text2)
                            .child(match self.dismissed {
                                1 => "1 oportunidade descartada não aparece mais.".to_owned(),
                                count => {
                                    format!("{count} oportunidades descartadas não aparecem mais.")
                                }
                            }),
                    )
                })
                .into_any_element(),
        );
        parts.content.push(self.render_best_sellers(cx));
        parts
            .content
            .push(self.categories.clone().into_any_element());
        parts.content.push(self.render_assumptions(cx));
        layout::screen(parts, cx)
    }
}

fn competitors_text(count: u32) -> String {
    match count {
        1 => "1 concorrente".into(),
        count => format!("{count} concorrentes"),
    }
}

/// What the Sync read and, when it found no Opportunity, why.
fn synced(report: &DemandSync) -> String {
    let mut text = if report.categories == 0 {
        "Sync concluído, mas você ainda não tem categorias: crie uma em Suas categorias, \
         abaixo, para ler os mais vendidos."
            .to_owned()
    } else {
        format!(
            "Sync concluído: {} entre os mais vendidos de {} ({} do Mercado Livre).",
            count(report.best_sellers, "produto", "produtos"),
            count(report.categories, "categoria sua", "categorias suas"),
            report.channel_categories
        )
    };
    if report.offers == 0 {
        text.push_str(
            " Nenhuma oportunidade porque você ainda não tem ofertas registradas: registre em \
             Ofertas onde comprar (Shopee, Amazon, Magalu ou à mão) e sincronize de novo.",
        );
        return text;
    }
    text.push_str(&format!(
        " {} com o catálogo do Mercado Livre: {}.",
        count(report.offers, "oferta comparada", "ofertas comparadas"),
        count(report.opportunities, "oportunidade", "oportunidades")
    ));
    if report.unmatched > 0 {
        text.push_str(&format!(
            " {} sem produto correspondente no catálogo do Mercado Livre.",
            report.unmatched
        ));
    }
    if report.other_currency > 0 {
        text.push_str(&format!(
            " {} em outra moeda ficaram de fora.",
            report.other_currency
        ));
    }
    text
}

/// Why the list of Opportunities is empty with no filter on, and what to
/// do: `offers` Supplier Offers registered, `synced` once a Sync ran.
fn no_opportunities(offers: usize, synced: bool) -> String {
    match (offers, synced) {
        (0, _) => "Nenhuma oportunidade porque você ainda não tem ofertas registradas. Uma \
                   oportunidade é uma oferta de fornecedor (da Shopee, da Amazon, da Magalu ou \
                   registrada à mão) que combina com um produto vendido no Mercado Livre. \
                   Registre ofertas em Ofertas e clique em Sincronizar: cada uma é \
                   comparada com o catálogo do Mercado Livre, com a margem estimada."
            .to_owned(),
        (offers, synced) => {
            let yours = match offers {
                1 => "a sua oferta".to_owned(),
                offers => format!("as suas {offers} ofertas"),
            };
            if synced {
                format!(
                    "No último Sync, nada do catálogo do Mercado Livre combinou com {yours}. Um \
                     título parecido com o que o Mercado Livre usa ajuda a achar o produto."
                )
            } else {
                format!(
                    "Clique em Sincronizar para comparar {yours} com o catálogo do Mercado Livre."
                )
            }
        }
    }
}

/// Why the best sellers are empty, and what to do: `followed` categories,
/// `synced` once a Sync ran.
fn best_sellers_missing(followed: usize, synced: bool) -> String {
    match (followed, synced) {
        (0, _) => "Crie abaixo, em Suas categorias, uma categoria para cada assunto que você \
                   quer garimpar, como Café: o Sync traz os 20 mais vendidos de cada categoria \
                   do Mercado Livre que entra nela, numa lista só, sem repetir produto."
            .to_owned(),
        (1, false) => {
            "Clique em Sincronizar para ler os mais vendidos da sua categoria.".to_owned()
        }
        (followed, false) => format!(
            "Clique em Sincronizar para ler os mais vendidos das suas {followed} categorias."
        ),
        (_, true) => "O Mercado Livre não devolveu mais vendidos para essas categorias no \
                      último Sync, ou nenhum tem as palavras-chave delas no título. As de \
                      último nível costumam ter ranking."
            .to_owned(),
    }
}

/// The best sellers a chip shows, each with the position to its left: all
/// of them, best first, without one; with category `chosen`, the ones it
/// ranks, in its order and with its positions.
fn shown_best_sellers(
    best_sellers: &[RankedBestSeller],
    chosen: Option<RecordId>,
) -> Vec<(Option<u32>, &RankedBestSeller)> {
    let Some(chosen) = chosen else {
        return best_sellers.iter().map(|ranked| (None, ranked)).collect();
    };
    let mut shown: Vec<(Option<u32>, &RankedBestSeller)> = best_sellers
        .iter()
        .filter_map(|ranked| Some((Some(ranked.position_in(chosen)?), ranked)))
        .collect();
    shown.sort_by_key(|(position, _)| *position);
    shown
}

fn reading(error: &Failure) -> String {
    match error {
        Failure::Text(text) => text.clone(),
        Failure::Catalog(CatalogError::Platform(error)) => mercado_livre::failure(error),
        Failure::Catalog(CatalogError::MissingReason) => {
            "Diga por que a oportunidade não serve antes de descartar.".into()
        }
        Failure::Catalog(error) => failure(error),
    }
}

#[cfg(test)]
mod tests {
    use mascate_catalog::{BestSeller, CategoryPlace};

    use super::*;

    const HEALTH: RecordId = RecordId::from_u128(1);
    const SPORTS: RecordId = RecordId::from_u128(2);

    fn ranked(id: &str, places: &[(RecordId, u32)]) -> RankedBestSeller {
        RankedBestSeller {
            best_seller: BestSeller {
                id: id.into(),
                position: places.iter().map(|(_, at)| *at).min().unwrap_or(0),
                title: id.into(),
                catalog_product: Some(id.into()),
                price: None,
            },
            rankings: Vec::new(),
            categories: places
                .iter()
                .map(|(category, position)| CategoryPlace {
                    category: *category,
                    position: *position,
                })
                .collect(),
            has_opportunity: false,
        }
    }

    #[test]
    fn a_category_chip_lists_what_falls_in_it_best_place_first() {
        let list = [
            ranked("creatina", &[(HEALTH, 2), (SPORTS, 1)]),
            ranked("balanca", &[(HEALTH, 1)]),
            ranked("whey", &[(SPORTS, 3)]),
        ];

        let all: Vec<_> = shown_best_sellers(&list, None)
            .into_iter()
            .map(|(at, r)| (at, r.best_seller.id.as_str()))
            .collect();
        let health: Vec<_> = shown_best_sellers(&list, Some(HEALTH))
            .into_iter()
            .map(|(at, r)| (at, r.best_seller.id.as_str()))
            .collect();

        assert_eq!(all, [(None, "creatina"), (None, "balanca"), (None, "whey")]);
        assert_eq!(health, [(Some(1), "balanca"), (Some(2), "creatina")]);
    }

    #[test]
    fn the_sync_says_why_there_is_no_opportunity_without_offers() {
        let report = DemandSync {
            categories: 3,
            channel_categories: 8,
            best_sellers: 132,
            ..DemandSync::default()
        };

        let text = synced(&report);

        assert!(text.starts_with(
            "Sync concluído: 132 produtos entre os mais vendidos de 3 categorias suas (8 do \
             Mercado Livre)."
        ));
        assert!(text.contains("você ainda não tem ofertas registradas"));
        assert!(text.contains("registre em Ofertas"));
    }

    #[test]
    fn the_sync_counts_the_offers_compared_and_what_they_left_out() {
        let report = DemandSync {
            categories: 1,
            channel_categories: 2,
            best_sellers: 1,
            offers: 3,
            opportunities: 1,
            unmatched: 2,
            other_currency: 0,
        };

        assert_eq!(
            synced(&report),
            "Sync concluído: 1 produto entre os mais vendidos de 1 categoria sua (2 do Mercado \
             Livre). 3 ofertas \
             comparadas com o catálogo do Mercado Livre: 1 oportunidade. 2 sem produto \
             correspondente no catálogo do Mercado Livre."
        );
        assert!(synced(&DemandSync::default()).contains("você ainda não tem categorias"));
    }

    #[test]
    fn empty_lists_say_what_is_missing() {
        assert!(no_opportunities(0, true).contains("ainda não tem ofertas registradas"));
        assert_eq!(
            no_opportunities(1, false),
            "Clique em Sincronizar para comparar a sua oferta com o catálogo do Mercado Livre."
        );
        assert!(no_opportunities(4, true).contains("combinou com as suas 4 ofertas"));
        assert!(best_sellers_missing(0, false).starts_with("Crie abaixo, em Suas categorias"));
        assert_eq!(
            best_sellers_missing(3, false),
            "Clique em Sincronizar para ler os mais vendidos das suas 3 categorias."
        );
        assert!(best_sellers_missing(3, true).contains("não devolveu"));
    }
}
