//! Promoções (#26, #136): the owner's Promotions on each Sales Channel, one
//! channel at a time. On Mercado Livre a listing's own price discount, a
//! campaign of theirs and a coupon; on Shopee the shop's discounts; Amazon
//! and Magalu offer sellers none by their APIs, and the screen says so.
//! The margin guard refuses any that would leave a sale below the minimum
//! margin and shows the calculation. Creating one on Mercado Livre needs
//! the Reputation that unlocks Promotions (from Marketing); each is
//! checked, shown and sent only once the owner confirms it. The active ones
//! are listed by listing, with their last day and the margin left in the
//! worst case. Read hourly after an Order Sync and on this screen's button.
//! The rules live in Commerce (ADR 0024).

mod form;

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Global, SharedString, Subscription, Task, Window, div};
use mascate_catalog::Product;
use mascate_commerce::{
    CouponDiscount, CouponTerms, Listing, ListingStatus, Offer, Promotion, PromotionCheck,
    PromotionError, PromotionKind, PromotionStatus, PromotionSync, Promotions, promotion_kinds,
};
use mascate_integrations::ConnectionState;
use mascate_kernel::{Percentage, PlatformError, RecordId, SalesChannelKind, Timestamp};
use mascate_marketing::SellerTool;

use crate::appearance::{Tokens, look};
use crate::background::{self, Failure, Job};
use crate::catalog::{self, NO_DATABASE};
use crate::destination;
use crate::failures;
use crate::forms::{Choice, Outcome, channel_report, day_text, input, notice, picker, refill};
use crate::kit;
use crate::layout;
use crate::listings::{self, listings, price_failure};
use crate::parts::ScreenParts;
use crate::preferences;
use crate::pricing;
use crate::reputation::reputation;
use crate::sales_channels::{self, ChannelPorts, of_channel, on, opening};
use crate::side_by_side::side_by_side;

use form::{Blocked, Ending, Fields, Form, Pending};

/// The app's Promotions; absent when the database did not open.
pub struct AppPromotions(pub Arc<Promotions>);

impl Global for AppPromotions {}

pub(crate) fn promotions(cx: &App) -> Option<Arc<Promotions>> {
    cx.try_global::<AppPromotions>().map(|app| app.0.clone())
}

/// The Syncs of the Promotions since the app opened; the screen reads them
/// again after each.
#[derive(Default)]
pub struct PromotionSyncs {
    pub finished: u64,
}

impl Global for PromotionSyncs {}

/// Why a Promotion on `channel` was not checked, sent or read, as the
/// owner reads it. `listing` is the one being priced, when there is one.
pub(crate) fn failure(
    error: &PromotionError,
    channel: SalesChannelKind,
    listing: Option<RecordId>,
    products: &[Product],
) -> String {
    match error {
        PromotionError::Locked => format!(
            "Promoções pedem {}; sua reputação ainda não chegou lá. Veja em Reputação.",
            SellerTool::Promotions.requirement()
        ),
        PromotionError::Listing(error) => listings::failure(error),
        PromotionError::Closed => format!("O anúncio está encerrado {}.", on(channel)),
        PromotionError::UnknownPromotion(_) | PromotionError::UnknownOffer(_) => {
            "Essa promoção não existe mais; atualize a tela.".into()
        }
        PromotionError::NotOwn => format!(
            "Campanhas {} se aceitam e se encerram no próprio canal.",
            of_channel(channel)
        ),
        PromotionError::NotOffered { kind, channel } => format!(
            "{} não oferece {} pela API.",
            opening(*channel),
            kind_name(*kind, *channel).to_lowercase()
        ),
        PromotionError::NoName => "Dê um nome à promoção.".into(),
        PromotionError::EndsBeforeStart => "O último dia vem antes do primeiro.".into(),
        PromotionError::StartsInPast => "O primeiro dia já passou; comece hoje ou depois.".into(),
        PromotionError::AlreadyStarted => {
            "A promoção já começou: o primeiro dia fica como está.".into()
        }
        PromotionError::OnlyShortens(channel) => format!(
            "{} só deixa encurtar uma promoção: o primeiro dia pode ficar mais tarde e o último \
             mais cedo, nunca o contrário.",
            opening(*channel)
        ),
        PromotionError::TooLong(days) => format!(
            "Esse tipo de promoção dura no máximo {days} dias, contando o primeiro e o último."
        ),
        PromotionError::NotADiscount => "O preço da promoção precisa ser maior que zero e menor \
             que o preço do anúncio."
            .into(),
        PromotionError::InvalidCoupon => "O cupom precisa de um desconto maior que zero (em %, \
             abaixo de 100), uma compra mínima e um orçamento maiores que zero."
            .into(),
        PromotionError::AlreadyDiscounted => {
            "O anúncio já tem um desconto; encerre-o antes de criar outro.".into()
        }
        PromotionError::AlreadyIn => "O anúncio já está nessa promoção.".into(),
        PromotionError::BelowMinimum(_) => "A margem ficaria abaixo da mínima.".into(),
        PromotionError::Sending => format!(
            "Essa promoção já está a caminho {}; aguarde a resposta.",
            of_channel(channel)
        ),
        PromotionError::Pricing(error) => match listing {
            Some(listing) => price_failure(error, channel, listing, products),
            None => failures::technical("Não consegui calcular a margem", error),
        },
        PromotionError::Platform(error) => sales_channels::failure(channel, error),
        PromotionError::Currencies(_) => "Os valores estão em moedas diferentes.".into(),
        error => minimum_failure(error),
    }
}

/// Why the minimum margin, the same on every channel, was not read or
/// saved.
pub(crate) fn minimum_failure(error: &PromotionError) -> String {
    match error {
        PromotionError::InvalidMinimum => "A margem mínima vai de 0 até menos de 100%.".into(),
        error => failures::technical("Não consegui ler ou gravar as promoções no banco", error),
    }
}

/// Runs a Sync of the Promotions of every connected channel that has them,
/// all at once and off the UI thread: when `forced`, or when its last one
/// is an hour old.
pub fn sync_now(cx: &mut App, forced: bool) -> Option<Task<Vec<PromotionRound>>> {
    let promotions = promotions(cx)?;
    let reach = sales_channels::reach(cx).only(|channel| channel.promotions.is_some());
    Some(cx.background_executor().spawn(async move {
        let channels = reach.connected().await;
        side_by_side(&channels, |channel| {
            sync_channel(&promotions, channel, forced)
        })
    }))
}

/// What one channel's Sync of Promotions did: `Ok(None)` when it was not
/// due.
pub struct PromotionRound {
    channel: SalesChannelKind,
    outcome: Result<Option<PromotionSync>, Failure>,
}

async fn sync_channel(
    promotions: &Promotions,
    channel: &ChannelPorts,
    forced: bool,
) -> PromotionRound {
    let kind = channel.kind();
    let synced = async {
        let Some(port) = &channel.promotions else {
            return Ok(None);
        };
        if !forced && !promotions.is_due(kind).await? {
            return Ok(None);
        }
        promotions.sync(port.as_ref()).await.map(Some)
    }
    .await;
    PromotionRound {
        channel: kind,
        outcome: synced.map_err(|error| {
            let why = failure(&error, kind, None, &[]);
            match &error {
                PromotionError::Platform(refused) => Failure::of(refused, why),
                _ => why.into(),
            }
        }),
    }
}

/// Keeps what failed for Hoje, and tells the screen a Sync ran.
pub fn finished(rounds: &[PromotionRound], cx: &mut App) {
    let failed = rounds
        .iter()
        .filter_map(|round| {
            let failure = round.outcome.as_ref().err()?;
            Some((round.channel.into(), failure.clone()))
        })
        .collect();
    background::ran(Job::Promotions, failed, cx);
    cx.default_global::<PromotionSyncs>().finished += 1;
}

/// What the channel calls the kind: Shopee's campaign of the owner's is
/// the shop's discount.
pub(crate) fn kind_name(kind: PromotionKind, channel: SalesChannelKind) -> String {
    match (kind, channel) {
        (PromotionKind::PriceDiscount, _) => "Desconto no anúncio".into(),
        (PromotionKind::SellerCampaign, SalesChannelKind::Shopee) => "Desconto da loja".into(),
        (PromotionKind::SellerCampaign, _) => "Campanha do vendedor".into(),
        (PromotionKind::Coupon, _) => "Cupom".into(),
        (PromotionKind::ChannelCampaign, _) => format!("Campanha {}", of_channel(channel)),
    }
}

fn status_name(status: PromotionStatus) -> &'static str {
    match status {
        PromotionStatus::Pending => "Agendada",
        PromotionStatus::Started => "Em andamento",
    }
}

/// "05/10/2026 a 18/10/2026".
fn days_text(starts: chrono::NaiveDate, ends: chrono::NaiveDate) -> String {
    format!("{} a {}", day_text(starts), day_text(ends))
}

/// "R$ 10,00 de desconto em compras a partir de R$ 50,00 · orçamento R$ 200,00".
pub(crate) fn coupon_text(terms: &CouponTerms) -> String {
    let discount = match terms.discount {
        CouponDiscount::Amount(amount) => format!("{} de desconto", amount.to_pt_br()),
        CouponDiscount::Percent(rate) => match terms.maximum_discount {
            Some(cap) => format!("{} de desconto, até {}", rate.to_pt_br(), cap.to_pt_br()),
            None => format!("{} de desconto", rate.to_pt_br()),
        },
    };
    format!(
        "{discount} em compras a partir de {} · orçamento {}",
        terms.minimum_purchase.to_pt_br(),
        terms.budget.to_pt_br()
    )
}

/// A listing by its channel and the channel's id.
type ChannelId = (SalesChannelKind, String);

/// Everything the screen shows, read in one go off the UI thread.
struct Snapshot {
    promotions: Vec<Promotion>,
    offers: Vec<Offer>,
    listings: Vec<Listing>,
    names: BTreeMap<ChannelId, String>,
    products: Vec<Product>,
    minimum: Percentage,
    unlocks: Option<bool>,
    last_syncs: BTreeMap<SalesChannelKind, Timestamp>,
    connections: Vec<(SalesChannelKind, ConnectionState)>,
}

pub struct PromotionsScreen {
    /// The Sales Channel shown.
    channel: SalesChannelKind,
    promotions: Vec<Promotion>,
    offers: Vec<Offer>,
    /// The open listings, one variation each, for the pickers.
    listings: Vec<Listing>,
    names: BTreeMap<ChannelId, String>,
    products: Vec<Product>,
    minimum: Option<Percentage>,
    /// Whether the Reputation unlocks Mercado Livre's Promotions; `None`
    /// before it is read.
    unlocks: Option<bool>,
    last_syncs: BTreeMap<SalesChannelKind, Timestamp>,
    /// Each channel the app knows, with its Connection.
    connections: Vec<(SalesChannelKind, ConnectionState)>,
    /// The worst-case margin of each listing in a Promotion, or why there
    /// is none.
    margins: BTreeMap<ChannelId, Result<PromotionCheck, String>>,
    fields: Fields,
    form: Option<Form>,
    pending: Option<Pending>,
    blocked: Option<Blocked>,
    ending: Option<Ending>,
    form_outcome: Option<Outcome>,
    syncing: bool,
    busy: bool,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    outcome: Option<Outcome>,
    _subscriptions: Vec<Subscription>,
}

impl PromotionsScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe_global_in::<PromotionSyncs>(window, Self::refresh)];
        let fields = Fields {
            listing: picker(window, cx),
            name: input("Nome", window, cx),
            starts: input("dd/mm/aaaa", window, cx),
            ends: input("dd/mm/aaaa", window, cx),
            price: input("0,00", window, cx),
            coupon_value: input("0", window, cx),
            coupon_minimum: input("0,00", window, cx),
            coupon_maximum: input("sem limite", window, cx),
            coupon_budget: input("0,00", window, cx),
            coupon_percent: false,
        };
        let mut screen = Self {
            channel: preferences::work_context(cx)
                .sales_channel()
                .unwrap_or(SalesChannelKind::MercadoLivre),
            promotions: Vec::new(),
            offers: Vec::new(),
            listings: Vec::new(),
            names: BTreeMap::new(),
            products: Vec::new(),
            minimum: None,
            unlocks: None,
            last_syncs: BTreeMap::new(),
            connections: Vec::new(),
            margins: BTreeMap::new(),
            fields,
            form: None,
            pending: None,
            blocked: None,
            ending: None,
            form_outcome: None,
            syncing: false,
            busy: false,
            reads: 0,
            loaded: false,
            outcome: None,
            _subscriptions: subscriptions,
        };
        screen.refresh(window, cx);
        screen
    }

    /// Reads everything again, as when the screen comes into view, then
    /// works out the margin of each listing in a Promotion.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(promotions), Some(listings), Some(catalog), Some(reputation)) = (
            promotions(cx),
            listings(cx),
            catalog::catalog(cx),
            reputation(cx),
        ) else {
            return;
        };
        let reach = sales_channels::reach(cx);
        self.reads += 1;
        let read = self.reads;
        let reading = cx.background_executor().spawn(async move {
            let why = |error: PromotionError| minimum_failure(&error);
            let products = catalog.products().await.map_err(|e| catalog::failure(&e))?;
            let mut open: Vec<Listing> = Vec::new();
            let mut names = BTreeMap::new();
            for listing in listings
                .listings()
                .await
                .map_err(|e| listings::failure(&e))?
            {
                let key = (listing.channel, listing.listed.id.clone());
                let product = listing
                    .product
                    .and_then(|id| products.iter().find(|product| product.id == id));
                if let Some(product) = product {
                    names.insert(key.clone(), product.name.clone());
                } else {
                    names
                        .entry(key.clone())
                        .or_insert_with(|| listing.listed.title.clone());
                }
                if listing.listed.status != ListingStatus::Closed
                    && !open
                        .iter()
                        .any(|kept| (kept.channel, kept.listed.id.clone()) == key)
                {
                    open.push(listing);
                }
            }
            let connections = reach.states();
            let mut last_syncs = BTreeMap::new();
            for (kind, _) in &connections {
                if let Some(at) = promotions.last_sync(*kind).await.map_err(why)? {
                    last_syncs.insert(*kind, at);
                }
            }
            let standing = reputation
                .standing()
                .await
                .map_err(|e| crate::reputation::failure(&e))?;
            Ok::<_, String>(Snapshot {
                promotions: promotions.promotions().await.map_err(why)?,
                offers: promotions.offers().await.map_err(why)?,
                listings: open,
                names,
                products,
                minimum: promotions.minimum_margin().await.map_err(why)?,
                unlocks: standing.map(|standing| {
                    standing
                        .tools
                        .iter()
                        .any(|(tool, unlocked)| *tool == SellerTool::Promotions && *unlocked)
                }),
                last_syncs,
                connections,
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let snapshot = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.reads != read {
                    return;
                }
                this.loaded = true;
                match snapshot {
                    Ok(snapshot) => this.show(snapshot, window, cx),
                    Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show(&mut self, snapshot: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        self.promotions = snapshot.promotions;
        self.offers = snapshot.offers;
        self.listings = snapshot.listings;
        self.names = snapshot.names;
        self.products = snapshot.products;
        self.minimum = Some(snapshot.minimum);
        self.unlocks = snapshot.unlocks;
        self.last_syncs = snapshot.last_syncs;
        self.connections = snapshot.connections;
        self.margins.clear();
        self.refill_listings(window, cx);
        self.read_margins(cx);
    }

    /// The picker offers the open listings on the channel shown.
    fn refill_listings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choices = self
            .listings
            .iter()
            .filter(|listing| listing.channel == self.channel)
            .map(|listing| Choice {
                id: listing.id,
                title: listing_title(&self.names, listing.channel, &listing.listed.id).into(),
            })
            .collect();
        refill(&self.fields.listing, choices, window, cx);
    }

    /// Follows a new Work Context: a Platform's context shows its channel,
    /// closing what was open on another without sending it; All keeps the
    /// channel on screen.
    pub fn follow_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(kind) = preferences::work_context(cx).sales_channel() {
            self.pick_channel(kind, window, cx);
        }
        cx.notify();
    }

    /// Shows the channel `kind`, closing what was open on the one before.
    fn pick_channel(
        &mut self,
        kind: SalesChannelKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.channel == kind {
            return;
        }
        self.channel = kind;
        self.form = None;
        self.pending = None;
        self.blocked = None;
        self.ending = None;
        self.form_outcome = None;
        self.refill_listings(window, cx);
        cx.notify();
    }

    /// The ports of the channel shown, when the app has its adapter.
    fn ports(&self, cx: &App) -> Option<ChannelPorts> {
        sales_channels::of(cx, self.channel)
    }

    /// The channel shown's Promotions port, when it offers Promotions.
    fn promotions_port(&self, cx: &App) -> Option<Arc<dyn mascate_commerce::ChannelPromotions>> {
        self.ports(cx)?.promotions
    }

    /// Works out, on each connected channel's sale fees, the margin each
    /// listing in a Promotion keeps at its lowest price.
    fn read_margins(&mut self, cx: &mut Context<Self>) {
        let (Some(promotions), Some(catalog), Some(taxes)) =
            (promotions(cx), catalog::catalog(cx), pricing::taxes(cx))
        else {
            return;
        };
        let mut items: Vec<(ChannelId, Option<RecordId>, ChannelPorts)> = Vec::new();
        for offer in &self.offers {
            let key = (offer.channel, offer.listed.listing.clone());
            if items.iter().any(|(item, _, _)| *item == key) || !self.connected(offer.channel) {
                continue;
            }
            if let Some(ports) = sales_channels::of(cx, offer.channel) {
                let record = self.listing_record(offer.channel, &offer.listed.listing);
                items.push((key, record, ports));
            }
        }
        if items.is_empty() {
            return;
        }
        let products = self.products.clone();
        let read = self.reads;
        let working = cx.background_executor().spawn(async move {
            let assumptions = pricing::assumptions(&catalog, &taxes).await?;
            let mut margins = BTreeMap::new();
            for (key, listing, ports) in items {
                let margin = promotions
                    .margin_of(&key.1, ports.listings.as_ref(), assumptions)
                    .await
                    .map_err(|error| failure(&error, key.0, listing, &products));
                margins.insert(key, margin);
            }
            Ok::<_, String>(margins)
        });
        cx.spawn(async move |this, cx| {
            let margins = working.await;
            let _ = this.update(cx, |this, cx| {
                if this.reads != read {
                    return;
                }
                this.loaded = true;
                match margins {
                    Ok(margins) => this.margins = margins,
                    Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn listing_record(&self, channel: SalesChannelKind, item: &str) -> Option<RecordId> {
        self.listings
            .iter()
            .find(|listing| listing.channel == channel && listing.listed.id == item)
            .map(|listing| listing.id)
    }

    fn connected(&self, kind: SalesChannelKind) -> bool {
        self.connections
            .iter()
            .any(|(each, state)| *each == kind && *state == ConnectionState::Connected)
    }

    /// Whether the owner may create Promotions on the channel shown: on
    /// Mercado Livre only once the Reputation unlocks them.
    fn unlocked(&self) -> bool {
        self.channel != SalesChannelKind::MercadoLivre || self.unlocks == Some(true)
    }

    /// Reads the Promotions from every connected channel now.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(round) = sync_now(cx, true) else {
            return;
        };
        self.syncing = true;
        self.outcome = None;
        cx.spawn(async move |this, cx| {
            let rounds = round.await;
            let _ = this.update(cx, |this, cx| {
                this.syncing = false;
                this.outcome = Some(if rounds.is_empty() {
                    let why = sales_channels::failure(this.channel, &PlatformError::NotConnected);
                    Outcome::Failed(why.into())
                } else {
                    rounds_report(&rounds)
                });
                finished(&rounds, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn promotion(&self, id: RecordId) -> Option<&Promotion> {
        self.promotions.iter().find(|promotion| promotion.id == id)
    }

    fn name_of(&self, listing: &Listing) -> String {
        listing_title(&self.names, listing.channel, &listing.listed.id)
    }

    /// A chip for each Sales Channel the app knows.
    fn render_channels(&self, cx: &mut Context<Self>) -> AnyElement {
        let chips = self
            .connections
            .iter()
            .enumerate()
            .map(|(index, (kind, _))| {
                let kind = *kind;
                let button = Button::new(("promotion-channel", index))
                    .label(kind.name())
                    .small()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.pick_channel(kind, window, cx)),
                    );
                if kind == self.channel {
                    button.primary()
                } else {
                    button.outline()
                }
            });
        h_flex()
            .flex_wrap()
            .gap_1()
            .children(chips)
            .into_any_element()
    }

    fn render_sync(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let when = match self.last_syncs.get(&self.channel) {
            Some(at) => format!("Lidas em {}", catalog::day_and_time(*at)),
            None => "Promoções ainda não lidas.".into(),
        };
        h_flex()
            .gap_2()
            .items_center()
            .child(div().text_xs().text_color(t.text2).child(when))
            .child(
                Button::new("sync-promotions")
                    .label("Atualizar")
                    .icon(IconName::RefreshCw)
                    .primary()
                    .small()
                    .loading(self.syncing)
                    .disabled(self.syncing || !self.connected(self.channel))
                    .on_click(cx.listener(|this, _, _, cx| this.sync(cx))),
            )
            .into_any_element()
    }

    fn render_promotions(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let shown: Vec<(usize, &Promotion)> = self
            .promotions
            .iter()
            .enumerate()
            .filter(|(_, promotion)| promotion.channel == self.channel)
            .collect();
        let title = match self.channel {
            SalesChannelKind::Shopee => "Descontos da loja",
            _ => "Campanhas e cupons",
        };
        let body = if !self.loaded {
            kit::reading("as promoções", cx).into_any_element()
        } else if shown.is_empty() {
            muted(
                format!(
                    "Nenhuma promoção sua em andamento ou agendada. Crie acima; as que você criar \
                     {} aparecem depois de Atualizar.",
                    on(self.channel)
                ),
                cx,
            )
        } else {
            v_flex()
                .gap_2()
                .children(
                    shown
                        .into_iter()
                        .map(|(index, promotion)| self.render_promotion(index, promotion, cx)),
                )
                .into_any_element()
        };
        section(title, body, &t)
    }

    fn render_promotion(
        &self,
        index: usize,
        promotion: &Promotion,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let id = promotion.id;
        let listed = &promotion.listed;
        let listings = self
            .offers
            .iter()
            .filter(|offer| {
                offer.channel == promotion.channel
                    && offer.listed.promotion.as_deref() == Some(listed.id.as_str())
            })
            .count();
        let mut facts = vec![days_text(listed.starts, listed.ends)];
        if let Some(terms) = &listed.coupon {
            facts.push(coupon_text(terms));
        }
        facts.push(match listings {
            0 => "nenhum anúncio".into(),
            1 => "1 anúncio".into(),
            count => format!("{count} anúncios"),
        });
        let open = matches!(self.form, Some(Form::Edit(form) | Form::Join(form)) if form == id);
        let actions = h_flex()
            .gap_1()
            .flex_none()
            .child(
                Button::new(("join-promotion", index))
                    .label("Adicionar anúncio")
                    .ghost()
                    .small()
                    .disabled(!self.unlocked() || self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_form(Form::Join(id), window, cx)
                    })),
            )
            .child(
                Button::new(("edit-promotion", index))
                    .label("Editar")
                    .ghost()
                    .small()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_form(Form::Edit(id), window, cx)
                    })),
            )
            .child(
                Button::new(("end-promotion", index))
                    .label("Encerrar")
                    .ghost()
                    .small()
                    .disabled(self.busy)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.ask_end(Ending::Promotion(id), cx)),
                    ),
            );
        v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(kit::tag(
                        kind_name(listed.kind, promotion.channel),
                        t.accent_text,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().font_medium().truncate().child(listed.name.clone()))
                            .child(div().text_xs().text_color(t.text2).child(facts.join(" · "))),
                    )
                    .child(kit::tag(
                        status_name(listed.status),
                        status_ink(listed.status, &t),
                        cx,
                    ))
                    .child(actions),
            )
            .when(self.ending == Some(Ending::Promotion(id)), |card| {
                card.child(self.render_end_confirm(Ending::Promotion(id), cx))
            })
            .when_some(self.form.filter(|_| open), |card, form| {
                card.child(self.render_form(form, cx))
            })
            .into_any_element()
    }

    fn render_offers(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let mut by_listing: Vec<(&str, Vec<(usize, &Offer)>)> = Vec::new();
        for (index, offer) in self.offers.iter().enumerate() {
            if offer.channel != self.channel {
                continue;
            }
            let item = offer.listed.listing.as_str();
            match by_listing.iter_mut().find(|(each, _)| *each == item) {
                Some((_, offers)) => offers.push((index, offer)),
                None => by_listing.push((item, vec![(index, offer)])),
            }
        }
        let body = if !self.loaded {
            kit::reading("os anúncios em promoção", cx).into_any_element()
        } else if by_listing.is_empty() {
            muted("Nenhum anúncio em promoção agora.", cx)
        } else {
            v_flex()
                .gap_2()
                .children(
                    by_listing
                        .into_iter()
                        .map(|(item, offers)| self.render_listing(item, &offers, cx)),
                )
                .into_any_element()
        };
        section("Anúncios em promoção", body, &t)
    }

    fn render_listing(
        &self,
        item: &str,
        offers: &[(usize, &Offer)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let channel = self.channel;
        let (margin, ink) = match self.margins.get(&(channel, item.to_owned())) {
            Some(Ok(check)) => {
                let sale = &check.margin.breakdown;
                let passes = check.margin.passes();
                (
                    format!(
                        "Margem no pior caso: {} ({}) por unidade a {}{}; mínima de {}.",
                        sale.margin.amount.to_pt_br(),
                        sale.margin.percent_to_pt_br(),
                        sale.sale_price.to_pt_br(),
                        if check.after_coupon {
                            " depois do cupom"
                        } else {
                            ""
                        },
                        check.margin.minimum.to_pt_br()
                    ),
                    if passes { t.success } else { t.danger },
                )
            }
            Some(Err(error)) => (format!("Sem margem: {error}"), t.text2),
            None if self.connected(channel) => ("Calculando a margem…".into(), t.text2),
            None => (
                format!(
                    "A margem é calculada com a tarifa {}; conecte a conta.",
                    of_channel(channel)
                ),
                t.text2,
            ),
        };
        let rows = offers
            .iter()
            .map(|(index, offer)| {
                let listed = &offer.listed;
                let id = offer.id;
                let mut facts = Vec::new();
                if let Some(price) = listed.price {
                    facts.push(format!("por {}", price.to_pt_br()));
                }
                if let Some(ends) = listed.ends {
                    facts.push(format!("até {}", day_text(ends)));
                }
                h_flex()
                    .gap_3()
                    .items_center()
                    .pl_3()
                    .border_l_2()
                    .border_color(t.border)
                    .child(kit::tag(kind_name(listed.kind, channel), t.accent_text, cx))
                    .child(div().flex_1().min_w_0().text_sm().truncate().child(
                        if facts.is_empty() {
                            listed.name.clone()
                        } else {
                            format!("{} · {}", listed.name, facts.join(" · "))
                        },
                    ))
                    .child(kit::tag(
                        status_name(listed.status),
                        status_ink(listed.status, &t),
                        cx,
                    ))
                    .child(if listed.kind.is_own() {
                        Button::new(("end-offer", *index))
                            .label("Encerrar")
                            .ghost()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ask_end(Ending::Offer(id), cx)
                            }))
                            .into_any_element()
                    } else {
                        div()
                            .text_xs()
                            .text_color(t.text2)
                            .child(on(channel))
                            .into_any_element()
                    })
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        let confirming = offers
            .iter()
            .find(|(_, offer)| self.ending == Some(Ending::Offer(offer.id)))
            .map(|(_, offer)| self.render_end_confirm(Ending::Offer(offer.id), cx));
        v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(
                v_flex()
                    .gap_0p5()
                    .child(div().font_medium().truncate().child(listing_title(
                        &self.names,
                        channel,
                        item,
                    )))
                    .child(div().text_xs().text_color(ink).child(margin)),
            )
            .children(rows)
            .children(confirming)
            .into_any_element()
    }
}

impl Render for PromotionsScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut parts = ScreenParts::new("Promoções");
        if promotions(cx).is_none() || listings(cx).is_none() {
            parts
                .notices
                .push(kit::error_notice(NO_DATABASE, cx).into_any_element());
            return layout::screen(parts, cx);
        }
        let offered = !promotion_kinds(self.channel).is_empty();
        if offered {
            parts.actions.push(self.render_sync(cx));
        }
        if let Some((kind, state)) = self
            .connections
            .iter()
            .find(|(kind, _)| *kind == self.channel)
            .filter(|(_, state)| offered && *state != ConnectionState::Connected)
        {
            parts.notices.push(
                kit::info_notice(sales_channels::not_connected(*kind, state), cx)
                    .into_any_element(),
            );
        }
        parts
            .notices
            .extend(self.outcome.as_ref().map(|outcome| notice(outcome, cx)));
        // A Platform's context fixes the channel: no tabs to pick another.
        if preferences::work_context(cx).sales_channel().is_none() {
            parts.content.push(self.render_channels(cx));
        }
        if offered {
            parts.content.push(self.render_new(cx));
            parts.content.push(self.render_promotions(cx));
            parts.content.push(self.render_offers(cx));
        } else {
            parts
                .content
                .push(kit::info_notice(no_promotions(self.channel), cx).into_any_element());
        }
        layout::screen(parts, cx)
    }
}

/// What a Sync of every channel did, for the screen that ran it.
fn rounds_report(rounds: &[PromotionRound]) -> Outcome {
    channel_report(
        rounds
            .iter()
            .filter_map(|round| {
                let line = match &round.outcome {
                    Ok(report) => Ok(synced_text(report.as_ref()?)),
                    Err(failure) => Err(failure.text.clone()),
                };
                Some((round.channel.name().to_owned(), line))
            })
            .collect(),
    )
}

/// One channel's line in it.
fn synced_text(report: &PromotionSync) -> String {
    let mut text = format!(
        "Promoções lidas: {} campanhas e cupons, {} anúncios em promoção.",
        report.promotions, report.offers
    );
    if report.ended > 0 {
        text.push_str(&format!(
            " {} encerradas desde a última leitura.",
            report.ended
        ));
    }
    text
}

/// "Fone Bluetooth · MLB4100000001".
fn listing_title(
    names: &BTreeMap<ChannelId, String>,
    channel: SalesChannelKind,
    item: &str,
) -> String {
    match names.get(&(channel, item.to_owned())) {
        Some(name) => format!("{name} · {item}"),
        None => format!("Anúncio {item}"),
    }
}

/// "na campanha", "no desconto": where a listing goes in a campaign of the
/// owner's.
fn in_campaign(channel: SalesChannelKind) -> &'static str {
    match channel {
        SalesChannelKind::Shopee => "no desconto",
        _ => "na campanha",
    }
}

/// Why the channel shows no Promotions, and where the owner runs them.
fn no_promotions(channel: SalesChannelKind) -> String {
    format!(
        "{} não oferece promoções de vendedor pela API: crie cupons e ofertas no painel {} se \
         quiser. Os preços dos seus anúncios lá seguem conferidos pela margem em Anúncios e \
         Preços.",
        opening(channel),
        of_channel(channel)
    )
}

fn status_ink(status: PromotionStatus, t: &Tokens) -> gpui_kit::Hsla {
    match status {
        PromotionStatus::Pending => t.text2,
        PromotionStatus::Started => t.success,
    }
}

fn section(title: &str, body: AnyElement, t: &Tokens) -> AnyElement {
    v_flex()
        .gap_2()
        .child(kit::section_heading(title.to_owned()))
        .child(
            div()
                .p_3()
                .rounded(t.radius_lg)
                .border(t.border_width)
                .border_color(t.frame)
                .bg(t.surface)
                .child(body),
        )
        .into_any_element()
}

#[track_caller]
fn muted(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .text_sm()
        .text_color(look(cx).tokens.text2)
        .child(destination::text(text, cx))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use mascate_kernel::{Currency, Money};
    use rust_decimal::Decimal;

    use super::form::minimum_rule;
    use super::*;

    fn brl(amount: i64) -> Money {
        Money::new(Decimal::from(amount), Currency::Brl)
    }

    #[test]
    fn the_minimum_rule_names_the_coupon_only_where_the_channel_has_coupons() {
        let minimum = Percentage::new(10.into()).unwrap();
        assert!(
            minimum_rule(minimum, SalesChannelKind::MercadoLivre)
                .contains("no menor preço, depois do cupom, ficar")
        );
        assert!(
            minimum_rule(minimum, SalesChannelKind::Shopee)
                .contains("no menor preço ficar com margem abaixo dela")
        );
    }

    #[test]
    fn a_coupon_reads_as_the_owner_typed_it() {
        let fixed = CouponTerms {
            discount: CouponDiscount::Amount(brl(10)),
            minimum_purchase: brl(50),
            maximum_discount: None,
            budget: brl(200),
        };
        assert_eq!(
            coupon_text(&fixed),
            "R$ 10,00 de desconto em compras a partir de R$ 50,00 · orçamento R$ 200,00"
        );
        let capped = CouponTerms {
            discount: CouponDiscount::Percent(Percentage::new(15.into()).unwrap()),
            maximum_discount: Some(brl(20)),
            ..fixed
        };
        assert_eq!(
            coupon_text(&capped),
            "15% de desconto, até R$ 20,00 em compras a partir de R$ 50,00 · orçamento R$ 200,00"
        );
    }

    #[test]
    fn a_listing_reads_by_its_product_and_id() {
        let ml = SalesChannelKind::MercadoLivre;
        let names = BTreeMap::from([((ml, "MLB1".to_owned()), "Fone".to_owned())]);
        assert_eq!(listing_title(&names, ml, "MLB1"), "Fone · MLB1");
        assert_eq!(listing_title(&names, ml, "MLB2"), "Anúncio MLB2");
        assert_eq!(
            listing_title(&names, SalesChannelKind::Shopee, "MLB1"),
            "Anúncio MLB1"
        );
    }

    #[test]
    fn each_channel_names_its_promotions_in_its_own_words() {
        assert_eq!(
            kind_name(PromotionKind::SellerCampaign, SalesChannelKind::Shopee),
            "Desconto da loja"
        );
        assert_eq!(
            kind_name(PromotionKind::ChannelCampaign, SalesChannelKind::Shopee),
            "Campanha da Shopee"
        );
        assert_eq!(
            no_promotions(SalesChannelKind::Magalu),
            "A Magalu não oferece promoções de vendedor pela API: crie cupons e ofertas no \
             painel da Magalu se quiser. Os preços dos seus anúncios lá seguem conferidos pela \
             margem em Anúncios e Preços."
        );
    }
}
