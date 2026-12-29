//! Anúncios (#15): the owner's Mercado Livre listings, synced, and the
//! queue of the ones still without a Product: confirm the suggested one,
//! pick another, or make a Product from the listing. Each linked listing
//! opens its price (#19): the Price Suggestion from the target margin and
//! the price simulator. A price reaches Mercado Livre only when the owner
//! sends it. The stock of each linked listing follows the app's (#18): the
//! queue shows what is still to send and why it did not go, and each
//! listing can be paused and reactivated. A Mercado Livre listing can be
//! sold on order (#207, ADR 0038): the owner sets the days to be ready and
//! how many orders it takes at once, and its stock becomes the orders that
//! still fit.

mod card;
mod linking;
mod on_order;
mod price;
mod wording;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, EventEmitter, Global, Subscription, Window, div, px};
use mascate_catalog::{Catalog, Product};
use mascate_commerce::{
    CatalogProduct, Listing, ListingStatus, ListingToLink, Listings, MirroredStock, OnOrderListing,
    SalesChannel, SentPriceState,
};
use mascate_integrations::ConnectionState;
use mascate_kernel::{RecordId, SalesChannelKind, Timestamp};

use crate::ad_groups;
use crate::ads;
use crate::appearance::look;
use crate::catalog::{self, NO_DATABASE, product_choice};
use crate::destination;
use crate::drafts::{DraftPublished, DraftsSection};
use crate::forms::{ChannelLine, Outcome, Picker, channel_report, input, notice, picker, refill};
use crate::keyboard;
use crate::kit;
use crate::layout;
use crate::list_filter::{Findable, ListFilter};
use crate::long_list::LongList;
use crate::offers::OpenProduct;
use crate::orders;
use crate::parts::ScreenParts;
use crate::preferences;
use crate::pricing;
use crate::quality;
use crate::repricing;
use crate::sales_channels::{self, ChannelFilter};
use crate::side_by_side::side_by_side;
use crate::stock_mirror;
use crate::work_context;

use card::ListingSituation;
use linking::{Step, catalog_product};
use on_order::days;
use price::{PricePanel, Simulator};
pub(crate) use price::{breakdown_line, price_failure};
pub(crate) use wording::{channel_failure, failure};
use wording::{sent_price_text, status_ink, status_name, stock_sent, stock_text, synced_line};

/// The app's Listings; absent when the database did not open.
pub struct AppListings(pub Arc<Listings>);

impl Global for AppListings {}

pub(crate) fn listings(cx: &App) -> Option<Arc<Listings>> {
    cx.try_global::<AppListings>().map(|app| app.0.clone())
}

/// What a listing sells, as the screens that name it by Product see it.
pub(crate) struct ListingProduct {
    /// The Product a variation is linked to, the first one found.
    pub product: Option<RecordId>,
    /// That Product's name, else the listing's title.
    pub name: String,
    /// Whether any variation is still active or paused.
    pub open: bool,
}

/// The Listings on `kind`.
pub(crate) async fn channel_listings(
    listings: &Listings,
    kind: SalesChannelKind,
) -> Result<Vec<Listing>, String> {
    Ok(listings
        .listings()
        .await
        .map_err(|e| failure(&e))?
        .into_iter()
        .filter(|listing| listing.channel == kind)
        .collect())
}

/// What each Mercado Livre listing sells, by the channel's id: the only
/// ones questions and Reputation read, which only Mercado Livre offers by
/// API (ADR 0033).
pub(crate) async fn listing_products(
    listings: &Listings,
    catalog: &Catalog,
) -> Result<std::collections::BTreeMap<String, ListingProduct>, String> {
    listing_products_on(listings, catalog, SalesChannelKind::MercadoLivre).await
}

/// What each listing on `kind` sells, by the channel's id.
pub(crate) async fn listing_products_on(
    listings: &Listings,
    catalog: &Catalog,
    kind: SalesChannelKind,
) -> Result<std::collections::BTreeMap<String, ListingProduct>, String> {
    let products: std::collections::BTreeMap<RecordId, String> = catalog
        .products()
        .await
        .map_err(|e| catalog::failure(&e))?
        .into_iter()
        .map(|product| (product.id, product.name))
        .collect();
    let mut sold = std::collections::BTreeMap::new();
    for listing in channel_listings(listings, kind).await? {
        let open = listing.listed.status != ListingStatus::Closed;
        let linked = listing
            .product
            .and_then(|product| Some((product, products.get(&product)?.clone())));
        let entry = sold
            .entry(listing.listed.id)
            .or_insert_with(|| ListingProduct {
                product: None,
                name: listing.listed.title,
                open: false,
            });
        entry.open |= open;
        if let (None, Some((product, name))) = (entry.product, linked) {
            entry.product = Some(product);
            entry.name = name;
        }
    }
    Ok(sold)
}

/// Everything the screen shows, read in one go off the UI thread.
struct Snapshot {
    listings: Vec<Listing>,
    /// What each listing is found by.
    findable: Vec<Findable>,
    mirrored: Vec<MirroredStock>,
    on_order: Vec<OnOrderListing>,
    to_link: Vec<ListingToLink>,
    products: Vec<Product>,
    last_sync: Option<Timestamp>,
    connections: Vec<(SalesChannelKind, ConnectionState)>,
    ads: BTreeMap<String, String>,
}

pub struct ListingsScreen {
    listings: Vec<Listing>,
    /// How each listing's stock follows the app's, by listing.
    mirrored: Vec<MirroredStock>,
    /// The listings sold on order, with their terms.
    on_order: Vec<OnOrderListing>,
    to_link: Vec<ListingToLink>,
    products: Vec<Product>,
    last_sync: Option<Timestamp>,
    /// Each Sales Channel's Connection, once read.
    connections: Vec<(SalesChannelKind, ConnectionState)>,
    /// Where each Mercado Livre listing's ad stands in Product Ads, by its
    /// id.
    ads: BTreeMap<String, String>,
    /// The listing to link whose row is open, and for what.
    step: Option<(RecordId, Step)>,
    /// The owner asked to link every suggestion and has yet to confirm.
    linking_all: bool,
    product_pick: Picker,
    product_name: Entity<InputState>,
    product_sku: Entity<InputState>,
    busy: bool,
    syncing: bool,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    /// The outcome of the last action on the whole screen.
    outcome: Option<Outcome>,
    /// The outcome of the last step on a row.
    row_outcome: Option<Outcome>,
    price: Option<PricePanel>,
    /// The listing whose on-order terms are open below its row.
    on_order_form: Option<RecordId>,
    on_order_days: Entity<InputState>,
    on_order_accepted: Entity<InputState>,
    simulator: Simulator,
    drafts: Entity<DraftsSection>,
    channel_filter: ChannelFilter,
    filter: ListFilter<Self, ListingSituation>,
    /// What each listing is found by, in their order.
    findable: Vec<Findable>,
    /// The listings open in full.
    open: BTreeSet<RecordId>,
    list: LongList,
    to_link_list: LongList,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OpenProduct> for ListingsScreen {}

impl ListingsScreen {
    /// Takes the keyboard to the list's search.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.focus(window, cx);
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let simulator = Simulator::new(window, cx);
        // The simulator's margin follows every keystroke.
        let drafts = cx.new(|cx| DraftsSection::new(window, cx));
        let mut subscriptions: Vec<Subscription> = simulator
            .fields()
            .into_iter()
            .map(|field| {
                cx.subscribe(field, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
            })
            .collect();
        // A published draft is one more listing.
        subscriptions.push(cx.subscribe_in(
            &drafts,
            window,
            |this, _, _: &DraftPublished, window, cx| this.refresh(window, cx),
        ));
        let mut screen = Self {
            listings: Vec::new(),
            mirrored: Vec::new(),
            on_order: Vec::new(),
            to_link: Vec::new(),
            products: Vec::new(),
            last_sync: None,
            connections: Vec::new(),
            ads: BTreeMap::new(),
            step: None,
            linking_all: false,
            product_pick: picker(window, cx),
            product_name: input("Nome do produto", window, cx),
            product_sku: input("SKU", window, cx),
            busy: false,
            syncing: false,
            reads: 0,
            loaded: false,
            outcome: None,
            row_outcome: None,
            price: None,
            on_order_form: None,
            on_order_days: input("15", window, cx),
            on_order_accepted: input("3", window, cx),
            simulator,
            drafts,
            channel_filter: ChannelFilter::default(),
            filter: ListFilter::new(
                "Título, código ou SKU",
                |this: &mut Self| &mut this.filter,
                window,
                cx,
            ),
            findable: Vec::new(),
            open: BTreeSet::new(),
            list: LongList::new("listings"),
            to_link_list: LongList::new("listings-to-link"),
            _subscriptions: subscriptions,
        };
        screen.refresh(window, cx);
        screen
    }

    /// Reads everything again, as when the screen comes into view.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drafts
            .update(cx, |drafts, cx| drafts.refresh(window, cx));
        self.run(window, cx, |_, _| async { Ok(None) }, |_, _: (), _, _| {});
    }

    /// Follows a new Work Context: a listing's open row or price panel on a
    /// channel it does not show closes without sending, as does a draft's
    /// editor; the drafts themselves stay saved.
    pub fn follow_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let context = preferences::work_context(cx);
        let channel_of = |id: RecordId| {
            self.listings
                .iter()
                .chain(self.to_link.iter().map(|entry| &entry.listing))
                .find(|listing| listing.id == id)
                .map(|listing| listing.channel)
        };
        let (mut step, mut price) = (self.step.take(), self.price.take());
        let mut on_order_form = self.on_order_form.take();
        work_context::close_outside(&mut step, context, |(id, _)| channel_of(*id));
        work_context::close_outside(&mut price, context, |panel| channel_of(panel.listing));
        work_context::close_outside(&mut on_order_form, context, |id| channel_of(*id));
        (self.step, self.price, self.on_order_form) = (step, price, on_order_form);
        self.drafts
            .update(cx, |drafts, cx| drafts.follow_context(window, cx));
        cx.notify();
    }

    /// Starts a draft of `product`, asked from its sheet in Produtos.
    pub fn start_draft(&mut self, product: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        self.drafts
            .update(cx, |drafts, cx| drafts.start(product, window, cx));
    }

    /// Runs `change` off the UI thread, then reads the screen's data again
    /// and hands what the change returned to `then`.
    fn run<T, F, Fut>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: F,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: FnOnce(Arc<Listings>, Arc<Catalog>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Option<T>, String>> + Send,
    {
        let (Some(listings), Some(catalog), Some(mirror)) =
            (listings(cx), catalog::catalog(cx), stock_mirror::mirror(cx))
        else {
            return;
        };
        let reach = sales_channels::reach(cx);
        let ad_campaigns = ads::ad_campaigns(cx);
        self.reads += 1;
        let read = self.reads;
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            let changed = change(listings.clone(), catalog.clone()).await;
            let read = async {
                let products = catalog.products().await.map_err(|e| catalog::failure(&e))?;
                let known: Vec<CatalogProduct> = products.iter().map(catalog_product).collect();
                let all = listings.listings().await.map_err(|e| failure(&e))?;
                Ok::<_, String>(Snapshot {
                    findable: card::findable(&all, &products),
                    listings: all,
                    mirrored: mirror.mirrored().await.map_err(|e| failure(&e))?,
                    on_order: listings.on_order().await.map_err(|e| failure(&e))?,
                    to_link: listings.to_link(&known).await.map_err(|e| failure(&e))?,
                    last_sync: listings.last_sync().await.map_err(|e| failure(&e))?,
                    connections: reach.states(),
                    ads: ad_groups::ad_lines(ad_campaigns.as_deref()).await?,
                    products,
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
                        Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                    }
                }
                match changed {
                    Ok(Some(value)) => then(this, value, window, cx),
                    Ok(None) => {}
                    Err(error) => this.failed(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows a failure where the owner acted: the open row, or the screen.
    fn failed(&mut self, error: String) {
        let text = Outcome::Failed(error.into());
        if self.row_open() {
            self.row_outcome = Some(text);
        } else {
            self.outcome = Some(text);
        }
    }

    fn show(&mut self, snapshot: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        refill(
            &self.product_pick,
            snapshot.products.iter().map(product_choice).collect(),
            window,
            cx,
        );
        if self.step.is_some_and(|(open, _)| {
            !snapshot
                .to_link
                .iter()
                .any(|entry| entry.listing.id == open)
        }) {
            self.step = None;
        }
        if self.price.as_ref().is_some_and(|panel| {
            !snapshot
                .listings
                .iter()
                .any(|listing| listing.id == panel.listing && listing.product.is_some())
        }) {
            self.price = None;
        }
        if self.on_order_form.is_some_and(|open| {
            !snapshot
                .listings
                .iter()
                .any(|listing| listing.id == open && listing.listed.status != ListingStatus::Closed)
        }) {
            self.on_order_form = None;
        }
        self.listings = snapshot.listings;
        self.findable = snapshot.findable;
        self.mirrored = snapshot.mirrored;
        self.on_order = snapshot.on_order;
        self.to_link = snapshot.to_link;
        self.products = snapshot.products;
        self.last_sync = snapshot.last_sync;
        self.connections = snapshot.connections;
        self.ads = snapshot.ads;
    }

    /// Whether a row is open below a listing, where its outcome shows.
    fn row_open(&self) -> bool {
        self.step.is_some() || self.price.is_some() || self.on_order_form.is_some()
    }

    /// Whether any Sales Channel is connected.
    fn connected(&self) -> bool {
        sales_channels::any_connected(&self.connections)
    }

    fn product(&self, id: RecordId) -> Option<&Product> {
        self.products.iter().find(|product| product.id == id)
    }

    /// Reads the listings of every connected Sales Channel, sends the stock
    /// still to send, then reads the quality of each listing on the channels
    /// that rate them (#23, #136).
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(mirror), Some(rated), Some(kept)) = (
            stock_mirror::mirror(cx),
            quality::quality(cx),
            orders::orders(cx),
        ) else {
            return;
        };
        let reach = sales_channels::reach(cx);
        let tell = orders::announcer(cx);
        let repricing = repricing::repricing(cx).zip(pricing::taxes(cx));
        self.outcome = None;
        self.step = None;
        self.price = None;
        self.on_order_form = None;
        self.syncing = true;
        self.run(
            window,
            cx,
            move |listings, catalog| async move {
                let channels = reach.connected().await;
                let read = side_by_side(&channels, async |channel| {
                    let kind = channel.kind();
                    let synced = listings.sync(channel.listings.as_ref()).await;
                    let line = synced
                        .map(|report| synced_line(&report))
                        .map_err(|error| channel_failure(kind, &error));
                    (kind.name().to_owned(), line)
                });
                let round = orders::round(&kept, &mirror, &catalog, &channels, tell).await;
                let repriced = match &repricing {
                    Some((repricing, taxes)) => {
                        repricing::round(repricing, &catalog, taxes, &channels).await
                    }
                    None => Default::default(),
                };
                let rated = quality::sync_channels(&listings, &rated, &channels).await;
                Ok(Some((read, round, repriced, rated)))
            },
            |this,
             (read, round, repriced, rated): (
                Vec<ChannelLine>,
                orders::RoundOutcome,
                repricing::RepricingOutcome,
                quality::ChannelsRead,
            ),
             _,
             cx| {
                let mut lines = read;
                if let Some(round) = &round {
                    let failed = orders::round_lines(round)
                        .into_iter()
                        .filter(|(_, line)| line.is_err());
                    lines.extend(failed);
                    let mut sent = stock_sent(&round.sent);
                    sent.push_str(&repricing::sent_text(&repriced));
                    lines.push(("Estoque e preços".into(), Ok(sent.trim().to_owned())));
                }
                lines.extend(repriced.failures.iter().map(|(kind, failure)| {
                    let why = format!("a reprecificação automática falhou. {}", failure.text);
                    (kind.name().to_owned(), Err(why))
                }));
                lines.extend(quality::channel_lines(&rated));
                orders::finished(&round, cx);
                repricing::finished(&repriced, cx);
                this.outcome = Some(channel_report(lines));
            },
        );
    }

    /// Sends the stock in the queue now, right after the Orders of every
    /// channel.
    fn send_stock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(mirror), Some(kept)) = (stock_mirror::mirror(cx), orders::orders(cx)) else {
            return;
        };
        let reach = sales_channels::reach(cx);
        let tell = orders::announcer(cx);
        self.outcome = None;
        self.run(
            window,
            cx,
            move |_, catalog| async move {
                let channels = reach.connected().await;
                Ok(Some(
                    orders::round(&kept, &mirror, &catalog, &channels, tell).await,
                ))
            },
            |this, round: orders::RoundOutcome, _, cx| {
                let mut lines = Vec::new();
                if let Some(round) = &round {
                    let failed = orders::round_lines(round)
                        .into_iter()
                        .filter(|(_, line)| line.is_err());
                    lines.extend(failed);
                    let sent = stock_sent(&round.sent);
                    lines.push(("Estoque".into(), Ok(sent.trim().to_owned())));
                }
                this.outcome = Some(channel_report(lines));
                orders::finished(&round, cx);
            },
        );
    }

    /// The Sales Channel `listing` is on, with the adapter that reaches it.
    fn channel_of(
        &self,
        listing: RecordId,
        cx: &App,
    ) -> Option<(SalesChannelKind, Arc<dyn SalesChannel>)> {
        let kind = self
            .listings
            .iter()
            .find(|known| known.id == listing)?
            .channel;
        sales_channels::of(cx, kind).map(|channel| (kind, channel.listings))
    }

    /// Pauses or reactivates the listing in Mercado Livre, every variation
    /// of it included: only ever on the owner's click.
    fn change_status(
        &mut self,
        listing: RecordId,
        pause: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((kind, channel)) = self.channel_of(listing, cx) else {
            return;
        };
        self.outcome = None;
        self.step = None;
        self.price = None;
        self.on_order_form = None;
        self.run(
            window,
            cx,
            move |listings, _| async move {
                let changed = if pause {
                    listings.pause(listing, channel.as_ref()).await
                } else {
                    listings.reactivate(listing, channel.as_ref()).await
                };
                changed.map(Some).map_err(|e| channel_failure(kind, &e))
            },
            move |this, changed: Vec<Listing>, _, cx| {
                // Its share goes to the product's other listings, or comes
                // back from them.
                stock_mirror::send_after_movement(cx);
                let what = if pause { "pausado" } else { "reativado" };
                let on = sales_channels::on(kind);
                this.outcome = Some(Outcome::Done(
                    match changed.len() {
                        0 | 1 => format!("Anúncio {what} {on}."),
                        count => format!("Anúncio {what} {on}, com as {count} variações dele."),
                    }
                    .into(),
                ));
            },
        );
    }

    /// The Sales Channel `listing` is on, Mercado Livre while unknown.
    fn kind_of(&self, listing: RecordId) -> SalesChannelKind {
        self.listings
            .iter()
            .find(|known| known.id == listing)
            .map_or(SalesChannelKind::MercadoLivre, |known| known.channel)
    }

    fn stock_of(&self, listing: RecordId) -> Option<&MirroredStock> {
        self.mirrored.iter().find(|stock| stock.listing == listing)
    }

    /// The stock still to send, why it did not go yet, and when the last
    /// one did.
    fn render_stock(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = look(cx).tokens;
        if self
            .mirrored
            .iter()
            .all(|stock| stock.on_hand.is_none() && stock.on_order.is_none())
        {
            return None;
        }
        let queue: Vec<(&Listing, &MirroredStock)> = self
            .listings
            .iter()
            .filter_map(|listing| Some((listing, self.stock_of(listing.id)?)))
            .filter(|(_, stock)| stock.to_send.is_some())
            .collect();
        let last_sent = self
            .mirrored
            .iter()
            .filter_map(|stock| stock.last_sent)
            .map(|sent| sent.at)
            .max();
        let heading = kit::heading_with_hint(
            match queue.len() {
                0 => "Estoque em dia".to_owned(),
                count => format!("Estoque a enviar ({count})"),
            },
            match (queue.is_empty(), last_sent) {
                (false, _) => "vai no próximo Sync, as partes que diminuem antes das \
                                       que aumentam; o que falhar fica aqui"
                    .to_owned(),
                (true, Some(at)) => format!(
                    "o saldo de cada produto é dividido entre os anúncios dele · \
                             último envio: {}",
                    catalog::day_and_time(at)
                ),
                (true, None) => {
                    "o saldo de cada produto é dividido entre os anúncios dele".to_owned()
                }
            },
            cx,
        )
        .flex_1()
        .min_w_0();
        let mut section = v_flex().gap_2().child(
            h_flex()
                .gap_3()
                .items_center()
                .justify_between()
                .child(heading)
                .when(!queue.is_empty(), |row| {
                    row.child(
                        Button::new("send-stock")
                            .label("Enviar agora")
                            .icon(IconName::ArrowUp)
                            .outline()
                            .small()
                            .disabled(self.busy || !self.connected())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.send_stock(window, cx)),
                            ),
                    )
                }),
        );
        for (listing, stock) in queue {
            let listed = &listing.listed;
            let title = match &listed.variation {
                Some(variation) => format!("{} · {}", listed.title, variation.name),
                None => listed.title.clone(),
            };
            let change = format!(
                "{}: {} → {}: {}",
                sales_channels::on(listing.channel),
                listed.available_quantity,
                if stock.on_order.is_some() {
                    "encomendas"
                } else {
                    "parte"
                },
                stock.to_send.unwrap_or_default()
            );
            section = section.child(
                v_flex()
                    .gap_0p5()
                    .px_3()
                    .py_2()
                    .rounded(t.radius_lg)
                    .border(t.border_width)
                    .border_color(if stock.last_failure.is_some() {
                        t.danger
                    } else {
                        t.frame
                    })
                    .bg(t.surface)
                    .child(
                        h_flex()
                            .gap_3()
                            .justify_between()
                            .child(div().min_w_0().truncate().text_sm().child(title))
                            .child(div().flex_none().text_sm().font_medium().child(change)),
                    )
                    .children(stock.last_failure.as_ref().map(|failed| {
                        div().text_xs().text_color(t.danger).child(format!(
                            "Não foi em {}: {}",
                            catalog::day_and_time(failed.at),
                            sales_channels::failure(listing.channel, &failed.error)
                        ))
                    })),
            );
        }
        Some(section.into_any_element())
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
                Button::new("sync-listings")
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

    /// Title, variation and the facts the channel reports, with the link.
    fn summary(&self, id: &str, listing: &Listing, cx: &App) -> gpui_kit::Div {
        let t = look(cx).tokens;
        let listed = &listing.listed;
        v_flex()
            .min_w_0()
            .flex_1()
            .gap_0p5()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .min_w_0()
                            .font_medium()
                            .truncate()
                            .child(listed.title.clone()),
                    )
                    .child(kit::tag(listing.channel.name(), t.text2, cx))
                    .child(kit::tag(
                        status_name(listed.status),
                        status_ink(listed.status, &t),
                        cx,
                    ))
                    .children(self.on_order_of(listing.id).map(|mark| {
                        kit::tag(
                            format!("Sob encomenda · {}", days(mark.terms.availability_days)),
                            t.accent_text,
                            cx,
                        )
                    })),
            )
            .children(
                listed
                    .variation
                    .as_ref()
                    .map(|variation| div().text_sm().child(variation.name.clone())),
            )
            .child(self.codes(id, listing, cx))
            .children(self.sent_price_note(listing, cx))
    }

    /// The codes, price and units the channel reports, with the link and
    /// where its ad stands.
    fn codes(&self, id: &str, listing: &Listing, cx: &App) -> gpui_kit::Div {
        let t = look(cx).tokens;
        let listed = &listing.listed;
        let mut facts = vec![
            listed.id.clone(),
            listed.price.to_pt_br(),
            stock_text(listed.available_quantity, listing.channel),
        ];
        // Classic and Premium are Mercado Livre's own listing types.
        if listing.channel == SalesChannelKind::MercadoLivre {
            facts.extend(listed.listing_type.map(|kind| kind.name().to_owned()));
        }
        facts.extend(
            listed
                .seller_sku
                .as_ref()
                .map(|sku| format!("SKU {}: {sku}", sales_channels::on(listing.channel))),
        );
        v_flex()
            .min_w_0()
            .gap_0p5()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_2()
                    .text_xs()
                    .text_color(t.text2)
                    .child(div().min_w_0().child(facts.join(" · ")))
                    .children(listed.link.clone().map(|link| {
                        keyboard::stop(
                            div()
                                .id(gpui_kit::SharedString::from(format!("open-{id}")))
                                .flex()
                                .gap_1()
                                .items_center()
                                .text_color(t.accent_text)
                                .cursor_pointer()
                                .child(format!("Abrir {}", sales_channels::on(listing.channel)))
                                .child(
                                    gpui_kit::component::Icon::new(IconName::ExternalLink)
                                        .size(px(12.)),
                                )
                                .on_click(move |_, _, cx| cx.open_url(&link)),
                        )
                    })),
            )
            .children(
                (listing.channel == SalesChannelKind::MercadoLivre)
                    .then(|| self.ads.get(&listed.id))
                    .flatten()
                    .map(|line| {
                        div()
                            .text_xs()
                            .text_color(t.text2)
                            .child(destination::text(line.clone(), cx))
                    }),
            )
    }

    /// Where a price the channel applies later stands, when one is on its
    /// way.
    fn sent_price_note(&self, listing: &Listing, cx: &App) -> Option<gpui_kit::Div> {
        let t = look(cx).tokens;
        let sent = listing.sent_price.as_ref()?;
        let ink = match sent.state {
            SentPriceState::Waiting => t.text2,
            SentPriceState::NotApplied => t.danger,
        };
        Some(
            div()
                .text_xs()
                .text_color(ink)
                .child(sent_price_text(sent, listing)),
        )
    }
}

impl Render for ListingsScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut parts = ScreenParts::new("Anúncios");
        if listings(cx).is_none() || catalog::catalog(cx).is_none() {
            parts
                .notices
                .push(kit::error_notice(NO_DATABASE, cx).into_any_element());
            return layout::screen(parts, cx);
        }
        parts.actions.push(self.render_sync(cx));
        let context = preferences::work_context(cx);
        let states = sales_channels::shown_states(&self.connections, context);
        for text in sales_channels::connection_notices(&states) {
            parts
                .notices
                .push(kit::info_notice(text, cx).into_any_element());
        }
        if !self.row_open() {
            parts
                .notices
                .extend(self.outcome.as_ref().map(|outcome| notice(outcome, cx)));
        }

        parts.content.push(self.drafts.clone().into_any_element());
        // The stock is one, split across every channel's listings, and goes
        // out only after every channel's Orders (ADR 0017, ADR 0033): its
        // queue shows whole in every context, each row naming its channel.
        parts.content.extend(self.render_stock(cx));

        let to_link: Vec<usize> = (0..self.to_link.len())
            .filter(|index| context.shows_channel(self.to_link[*index].listing.channel))
            .collect();
        if !to_link.is_empty() {
            let ids = to_link
                .iter()
                .map(|index| self.to_link[*index].listing.id)
                .collect();
            parts.content.push(
                v_flex()
                    .gap_3()
                    .child(kit::heading_with_hint(
                        format!("A vincular ({})", to_link.len()),
                        "anúncios sem produto: confirme a sugestão, escolha um produto ou crie \
                         um a partir do anúncio",
                        cx,
                    ))
                    .children(self.render_link_all(&to_link, cx))
                    .child(
                        self.to_link_list
                            .rows(ids, px(12.), cx, move |this, at, cx| {
                                this.render_to_link(to_link[at], cx)
                            }),
                    )
                    .into_any_element(),
            );
        }

        let held: BTreeSet<SalesChannelKind> = self
            .listings
            .iter()
            .map(|listing| listing.channel)
            .collect();
        let filter = self.channel_filter.in_context(context);
        let on_channel: Vec<usize> = (0..self.listings.len())
            .filter(|index| filter.shows(self.listings[*index].channel, &held))
            .collect();
        let none_yet = on_channel.is_empty();
        let sifted = self.sift(on_channel);
        let mut heading = match sifted.rows.len() {
            0 => "Anúncios".to_owned(),
            1 => "1 anúncio".to_owned(),
            count => format!("{count} anúncios"),
        };
        let single = match held.iter().collect::<Vec<_>>()[..] {
            [only] => Some(*only),
            _ => None,
        };
        if let Some(only) = filter.only(&held).or(single) {
            heading = format!("{heading} {}", sales_channels::on(only));
        }
        let chips = filter.chips(
            "listing-channel",
            &held,
            cx,
            |this: &mut Self, filter, cx| {
                this.channel_filter = filter;
                cx.notify();
            },
        );
        parts.content.push(
            v_flex()
                .gap_3()
                .child(kit::section_heading(heading))
                .children(chips)
                .map(|list| {
                    if !self.loaded {
                        return list.child(kit::reading("os anúncios", cx));
                    }
                    if none_yet {
                        let on = filter
                            .only(&held)
                            .map(|kind| format!(" {}", sales_channels::on(kind)))
                            .unwrap_or_default();
                        return list.child(kit::empty_state(
                            format!(
                                "Nenhum anúncio{on} ainda. Sincronize para trazer os anúncios \
                                 ativos e pausados da sua conta; cada variação vira um anúncio \
                                 próprio, vinculado ao produto que ela vende."
                            ),
                            sales_channels::connect_first(cx),
                            cx,
                        ));
                    }
                    let list = list.child(self.filter.bar(&sifted, cx));
                    if sifted.rows.is_empty() {
                        return list.child(self.filter.nothing_left("Nenhum anúncio", cx));
                    }
                    let ids = sifted.rows.iter().map(|at| self.listings[*at].id).collect();
                    let shown = sifted.rows;
                    list.child(self.list.rows(ids, px(8.), cx, move |this, at, cx| {
                        this.render_listing(shown[at], cx)
                    }))
                })
                .into_any_element(),
        );
        layout::screen(parts, cx)
    }
}
