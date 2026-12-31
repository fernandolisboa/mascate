//! The rounds that bring Orders, Fees and Money Releases from every Sales
//! Channel and send the stock back, on their own or when the owner asks, and
//! what each one tells the owner.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::thread;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use futures::executor::block_on;
use gpui_kit::{App, Global, SystemNotification, Task};
use mascate_catalog::{Catalog, Product};
use mascate_commerce::{
    Order, OrderError, OrderSync, Orders, SoldOnOrder, SoldWithoutStock, StockMirror, StockSend,
};
use mascate_kernel::SalesChannelKind;
use mascate_platform::{ErasureError, RestoreError, default_owner_folder};

use super::{LABELS_FOLDER, failure, failure_on, line_text, orders, sold_text};
use crate::ads;
use crate::background::{self, Failure, Job, Party};
use crate::backups::AppBackups;
use crate::catalog;
use crate::destination::Destination;
use crate::failures;
use crate::forms::ChannelLine;
use crate::low_stock;
use crate::notification;
use crate::parts::Place;
use crate::promotions;
use crate::questions;
use crate::repricing;
use crate::reputation;
use crate::sales_channels::{self, ChannelPorts};
use crate::side_by_side::joined;
use crate::stock_mirror;

/// The Order Syncs since the app opened; the Pedidos screen reads the
/// Orders again after each.
#[derive(Default)]
pub struct OrderSyncs {
    pub finished: u64,
}

impl Global for OrderSyncs {}

/// What the Order Sync of one Sales Channel came to.
pub struct ChannelRound {
    pub kind: SalesChannelKind,
    /// Absent on a channel whose Orders the app does not read.
    pub orders: Option<Result<OrderSync, Failure>>,
    pub fees: Option<Failure>,
    pub releases: Option<Failure>,
}

/// What one round of Orders and stock did.
pub struct Round {
    /// Each connected channel, in the owner's order.
    pub channels: Vec<ChannelRound>,
    /// The stock sent after the Orders.
    pub sent: StockSend,
    /// Why the stock did not get to every listing.
    pub stock: Vec<(Party, Failure)>,
}

/// `None` when no channel is connected.
pub type RoundOutcome = Option<Round>;

/// What a channel's Order Sync has to tell the owner, with the Products its
/// notifications name.
pub struct Arrived {
    synced: OrderSync,
    products: Vec<Product>,
}

/// One channel's answer about its Orders, or why there was none.
pub struct Answer {
    kind: SalesChannelKind,
    orders: Result<Arrived, Failure>,
}

/// Erases the buyer data past its time and the labels that carry it, then
/// has the Backups lose it too without waiting for them, and keeps what
/// failed for Hoje. Runs when the app opens, after each Order Sync and when
/// the owner changes the time.
pub(super) fn tidy_buyer_data(cx: &mut App) -> Option<Task<()>> {
    let orders = orders(cx)?;
    let folder = default_owner_folder(LABELS_FOLDER);
    let tidying = cx.background_executor().spawn(async move {
        orders.erase_expired_buyer_data().await.map_err(|error| {
            let what = "Não consegui apagar os dados de compradores que passaram do prazo";
            failures::technical(what, &error)
        })?;
        if let Some(folder) = folder {
            orders
                .remove_expired_labels(&folder)
                .await
                .map_err(|error| {
                    let what = "Não consegui apagar uma etiqueta que passou do prazo (se o PDF \
                                estiver aberto, feche-o)";
                    failures::technical(what, &error)
                })?;
        }
        Ok::<_, String>(())
    });
    Some(cx.spawn(async move |cx| {
        let failed = tidying
            .await
            .err()
            .map(|why| (Party::App, Failure::from(why)));
        cx.update(|cx| {
            background::ran(Job::BuyerData, failed.into_iter().collect(), cx);
            tidy_backups(cx);
        });
    }))
}

/// Erases the buyer data past its time from the copies of the database, and
/// keeps what failed for Hoje.
fn tidy_backups(cx: &mut App) {
    let (Some(orders), Some(app)) = (orders(cx), cx.try_global::<AppBackups>()) else {
        return;
    };
    let backups = app.backups.clone();
    let tidying = cx
        .background_executor()
        .spawn(async move { orders.erase_expired_buyer_data_in(&backups).await });
    cx.spawn(async move |cx| {
        let failed = tidying
            .await
            .err()
            .map(|error| (Party::App, Failure::from(copy_failure(&error))));
        cx.update(|cx| {
            background::ran(Job::BuyerDataInBackups, failed.into_iter().collect(), cx);
        });
    })
    .detach();
}

/// Why a copy of the database still has buyer data past its time.
fn copy_failure(error: &OrderError) -> String {
    const WHAT: &str = "Não consegui apagar os dados de compradores que passaram do prazo";
    let OrderError::Copy(ErasureError { path, cause }) = error else {
        return failures::technical(&format!("{WHAT} nos Backups"), error);
    };
    let what = format!("{WHAT} em {}", path.display());
    match cause {
        RestoreError::Damaged { .. } | RestoreError::NotMascate(_) => {
            failures::note(&what, error);
            format!(
                "{what}: o arquivo está danificado e não serve para restaurar. Se não precisar \
                 dele, apague-o."
            )
        }
        _ => failures::technical(
            &format!("{what} (se outro programa estiver usando o arquivo, feche-o)"),
            error,
        ),
    }
}

/// Erases the buyer data past its time, then keeps each Sync running for as
/// long as the app runs, window open or not: the Orders, each round of them
/// followed by one of Automatic Repricing (#135), and apart from them the
/// buyers' questions (#24) and, when due, the Reputation and the Reviews
/// (#25), the Promotions (#26) and the ads (#27), so none waits for another
/// (ADR 0042). The first Sync covers the time the app was closed.
pub fn start_polling(cx: &mut App) {
    if orders(cx).is_none() {
        return;
    }
    cx.set_global(OrderSyncs::default());
    cx.spawn(async move |cx| {
        if let Some(tidying) = cx.update(tidy_buyer_data) {
            tidying.await;
        }
        // Only now: the first Sync writes to the same Orders.
        cx.update(|cx| {
            keep_syncing(cx, |cx| {
                let round = sync_now(cx)?;
                Some(cx.spawn(async move |cx| {
                    let outcome = round.await;
                    cx.update(|cx| finished(&outcome, cx));
                    if let Some(round) = cx.update(repricing::sync_now) {
                        let outcome = round.await;
                        cx.update(|cx| repricing::finished(&outcome, cx));
                    }
                }))
            });
            keep_syncing(cx, |cx| {
                let round = questions::sync_now(cx)?;
                Some(cx.spawn(async move |cx| {
                    let outcome = round.await;
                    cx.update(|cx| questions::finished(&outcome, cx));
                }))
            });
            keep_syncing(cx, |cx| {
                let round = reputation::sync_now(cx, false)?;
                Some(cx.spawn(async move |cx| {
                    let outcome = round.await;
                    cx.update(|cx| reputation::finished(&outcome, cx));
                }))
            });
            keep_syncing(cx, |cx| {
                let rounds = promotions::sync_now(cx, false)?;
                Some(cx.spawn(async move |cx| {
                    let rounds = rounds.await;
                    cx.update(|cx| promotions::finished(&rounds, cx));
                }))
            });
            keep_syncing(cx, |cx| {
                let rounds = ads::sync_now(cx, false)?;
                Some(cx.spawn(async move |cx| {
                    let rounds = rounds.await;
                    cx.update(|cx| ads::finished(&rounds, cx));
                }))
            });
        });
    })
    .detach();
}

/// Runs `sync` now and again after the minutes the owner chose, each time
/// once the one before is done.
fn keep_syncing(cx: &mut App, sync: fn(&mut App) -> Option<Task<()>>) {
    let Some(orders) = orders(cx) else {
        return;
    };
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        loop {
            if let Some(running) = cx.update(sync) {
                running.await;
            }
            let reading = orders.clone();
            let every = executor
                .spawn(async move { reading.settings().await })
                .await
                .unwrap_or_default()
                .sync_every_minutes;
            executor
                .timer(Duration::from_secs(u64::from(every) * 60))
                .await;
        }
    })
    .detach();
}

/// Runs an Order Sync of every connected Sales Channel off the UI thread,
/// then sends the stock still to send; see `round`. `None` when the
/// database did not open.
pub fn sync_now(cx: &mut App) -> Option<Task<RoundOutcome>> {
    let (Some(orders), Some(mirror), Some(catalog)) =
        (orders(cx), stock_mirror::mirror(cx), catalog::catalog(cx))
    else {
        return None;
    };
    let reach = sales_channels::reach(cx);
    let tell = announcer(cx);
    Some(cx.background_executor().spawn(async move {
        let channels = reach.connected().await;
        round(&orders, &mirror, &catalog, &channels, tell).await
    }))
}

/// Hands each channel's Orders, or why they failed, to the owner as soon as
/// it answers: the round goes on while the others do.
pub fn announcer(cx: &mut App) -> impl Fn(Answer) + Send + Sync + 'static {
    let (tell, mut told) = mpsc::unbounded::<Answer>();
    cx.spawn(async move |cx| {
        while let Some(Answer { kind, orders }) = told.next().await {
            cx.update(|cx| {
                if let Ok(arrived) = &orders {
                    notify(arrived, cx);
                }
                background::answered(Job::Orders, kind.into(), orders.err(), cx);
                cx.default_global::<OrderSyncs>().finished += 1;
            });
        }
    })
    .detach();
    move |answer| {
        // Only fails once the app is closing.
        let _ = tell.unbounded_send(answer);
    }
}

/// An Order Sync of each of `channels`, all at once so a slow or failing
/// one holds back no other (ADR 0042), each telling `answered` how it went
/// and then asking for the Fees and Money Releases. The stock still
/// to send goes only after every channel answered about its Orders: a send
/// before that could put back on sale a unit a buyer took since the last
/// Sync (ADR 0017, ADR 0033), so every stock send goes through here.
pub async fn round(
    orders: &Orders,
    mirror: &StockMirror,
    catalog: &Catalog,
    channels: &[ChannelPorts],
    answered: impl Fn(Answer) + Sync,
) -> RoundOutcome {
    if channels.is_empty() {
        return None;
    }
    let answered = &answered;
    let (synced, stock) = thread::scope(|scope| {
        // Each channel drops its end once its Orders are in, or panics.
        let (answering, all_answered) = std::sync::mpsc::channel::<Infallible>();
        let syncing: Vec<_> = channels
            .iter()
            .map(|channel| {
                let answering = answering.clone();
                scope.spawn(move || {
                    block_on(sync_channel(orders, catalog, channel, answered, answering))
                })
            })
            .collect();
        drop(answering);
        let sending = scope.spawn(move || {
            let _ = all_answered.recv();
            block_on(stock_mirror::send(mirror, channels))
        });
        let synced = syncing.into_iter().map(joined).collect();
        (synced, joined(sending))
    });
    let (sent, stock) = stock;
    Some(Round {
        channels: synced,
        sent,
        stock,
    })
}

/// One channel's part of a round; `answering` drops as soon as its Orders
/// are in.
async fn sync_channel(
    orders: &Orders,
    catalog: &Catalog,
    channel: &ChannelPorts,
    answered: &(impl Fn(Answer) + Sync),
    answering: std::sync::mpsc::Sender<Infallible>,
) -> ChannelRound {
    let kind = channel.kind();
    let failed = |error: OrderError| match &error {
        OrderError::Platform(refused) => Failure::of(refused, failure_on(kind, &error)),
        error => failure(error).into(),
    };
    let synced = match &channel.orders {
        Some(port) => Some(orders.sync(port.as_ref()).await.map_err(failed)),
        None => None,
    };
    drop(answering);
    if let Some(synced) = &synced {
        let orders = match synced {
            Ok(synced) => Ok(Arrived {
                synced: synced.clone(),
                products: if synced.reached_reorder_point.is_empty() {
                    Vec::new()
                } else {
                    catalog.products().await.unwrap_or_default()
                },
            }),
            Err(failure) => Err(failure.clone()),
        };
        answered(Answer { kind, orders });
    }
    let fees = match &channel.billing {
        Some(billing) => orders.import_fees(billing.as_ref()).await.err(),
        None => None,
    };
    let releases = match &channel.payments {
        Some(payments) => orders.import_releases(payments.as_ref()).await.err(),
        None => None,
    };
    ChannelRound {
        kind,
        orders: synced,
        fees: fees.map(failed),
        releases: releases.map(failed),
    }
}

/// Keeps what failed in a round for Hoje, and tells the screens it ran.
pub fn finished(outcome: &RoundOutcome, cx: &mut App) {
    let channels = outcome.iter().flat_map(|round| &round.channels);
    let failed = |why: fn(&ChannelRound) -> Option<&Failure>| -> Vec<(Party, Failure)> {
        channels
            .clone()
            .filter_map(|channel| Some((channel.kind.into(), why(channel)?.clone())))
            .collect()
    };
    let orders = failed(|channel| channel.orders.as_ref()?.as_ref().err());
    let fees = failed(|channel| channel.fees.as_ref());
    let releases = failed(|channel| channel.releases.as_ref());
    let stock = outcome
        .iter()
        .flat_map(|round| round.stock.clone())
        .collect();
    background::ran(Job::Orders, orders, cx);
    background::ran(Job::Fees, fees, cx);
    background::ran(Job::MoneyReleases, releases, cx);
    background::ran(Job::Stock, stock, cx);
    cx.default_global::<OrderSyncs>().finished += 1;
    if let Some(tidying) = tidy_buyer_data(cx) {
        tidying.detach();
    }
}

/// Tells the owner what one channel's Order Sync brought.
pub(super) fn notify(arrived: &Arrived, cx: &mut App) {
    let Arrived { synced, products } = arrived;
    notify_arrived(&synced.arrived, cx);
    for sold in &synced.sold_without_stock {
        notify_sold_without_stock(sold, cx);
    }
    for sold in &synced.sold_on_order {
        notify_sold_on_order(sold, cx);
    }
    for low in &synced.reached_reorder_point {
        low_stock::notify(*low, products, cx);
    }
}

/// Above this many new Orders in one Sync, as after days closed, one
/// notification sums them up instead of one each.
const NOTIFIED_ONE_BY_ONE: usize = 3;

/// A system notification for each new Order, or one for all of them when
/// many arrived at once.
fn notify_arrived(arrived: &[Order], cx: &App) {
    if arrived.len() > NOTIFIED_ONE_BY_ONE {
        let body = arrived
            .iter()
            .take(NOTIFIED_ONE_BY_ONE)
            .map(sold_text)
            .collect::<Vec<_>>()
            .join("; ");
        cx.show_system_notification(SystemNotification {
            tag: notification::tag(&Destination::Place(Place::Orders), "new").into(),
            title: arrived_title(arrived).into(),
            body: format!("{body} e outros.").into(),
            actions: Vec::new(),
        });
        return;
    }
    for order in arrived {
        let mut body = format!("{} · {}", sold_text(order), order.sold.total.to_pt_br());
        if let Some(by) = order.dispatch_by() {
            body.push_str(&format!(". Despachar até {}", catalog::day_and_time(by)));
        }
        cx.show_system_notification(SystemNotification {
            tag: notification::tag(&Destination::Order(order.sold.id.clone().into()), "new").into(),
            title: format!("Pedido novo {}", sales_channels::on(order.channel)).into(),
            body: format!("{body}.").into(),
            actions: Vec::new(),
        });
    }
}

/// "Vendido sem estoque", once for each line the units on hand could not
/// cover (ADR 0033): the owner buys the units or cancels the sale.
fn notify_sold_without_stock(sold: &SoldWithoutStock, cx: &App) {
    cx.show_system_notification(SystemNotification {
        tag: notification::tag(
            &Destination::Order(sold.order.sold.id.clone().into()),
            &format!("without-stock-{}", sold.line.id),
        )
        .into(),
        title: "Vendido sem estoque".into(),
        body: format!(
            "{} {}, pedido {}. O app não tem essas unidades: compre-as ou cancele a venda.",
            line_text(&sold.line),
            sales_channels::on(sold.order.channel),
            sold.order.sold.id
        )
        .into(),
        actions: Vec::new(),
    });
}

/// "Comprar para este pedido", once for each sale on an On-Order Listing
/// the units on hand could not cover (ADR 0038), in place of "Vendido sem
/// estoque".
fn notify_sold_on_order(sold: &SoldOnOrder, cx: &App) {
    let mut body = format!(
        "{} sob encomenda {}, pedido {}.",
        line_text(&sold.line),
        sales_channels::on(sold.order.channel),
        sold.order.sold.id
    );
    if let Some(by) = sold.order.dispatch_by() {
        body.push_str(&format!(" Despachar até {}.", catalog::day_and_time(by)));
    }
    cx.show_system_notification(SystemNotification {
        tag: notification::tag(
            &Destination::Order(sold.order.sold.id.clone().into()),
            &format!("on-order-{}", sold.line.id),
        )
        .into(),
        title: "Comprar para este pedido".into(),
        body: body.into(),
        actions: Vec::new(),
    });
}

/// "5 pedidos novos no Mercado Livre", or with no channel when they came
/// from more than one.
fn arrived_title(arrived: &[Order]) -> String {
    let channels: BTreeSet<SalesChannelKind> = arrived.iter().map(|order| order.channel).collect();
    match channels.iter().collect::<Vec<_>>()[..] {
        [only] => format!(
            "{} pedidos novos {}",
            arrived.len(),
            sales_channels::on(*only)
        ),
        _ => format!("{} pedidos novos", arrived.len()),
    }
}

/// What a round did with each channel's Orders, one line per channel, and
/// each thing that failed with its own.
pub fn round_lines(round: &Round) -> Vec<ChannelLine> {
    let mut lines: Vec<ChannelLine> = Vec::new();
    for channel in &round.channels {
        let name = channel.kind.name().to_owned();
        if let Some(synced) = &channel.orders {
            let line = match synced {
                Ok(synced) => Ok(synced_text(synced)),
                Err(failure) => Err(failure.text.clone()),
            };
            lines.push((name.clone(), line));
        }
        // What stopped the Orders stops these too, and says so once.
        let told = channel
            .orders
            .as_ref()
            .and_then(|orders| orders.as_ref().err());
        let fees = channel.fees.as_ref().filter(|why| Some(*why) != told);
        let releases = channel.releases.as_ref().filter(|why| Some(*why) != told);
        let unread =
            |what: &str, why: &Failure| (name.clone(), Err(format!("não li {what}. {}", why.text)));
        match (fees, releases) {
            (Some(fees), Some(releases)) if fees == releases => {
                lines.push(unread("as tarifas nem os repasses", fees));
            }
            _ => {
                lines.extend(fees.map(|why| unread("as tarifas", why)));
                lines.extend(releases.map(|why| unread("os repasses", why)));
            }
        }
    }
    for (party, failure) in &round.stock {
        lines.push((party.name(), Err(failure.text.clone())));
    }
    lines
}

/// "3 pedidos novos. 2 itens baixados do estoque." What is still short
/// shows on the screen, with its reason.
pub(super) fn synced_text(synced: &OrderSync) -> String {
    let mut text = match (synced.new, synced.changed) {
        (0, 0) => "Nenhum pedido novo ou alterado.".to_owned(),
        (0, 1) => "1 pedido alterado.".to_owned(),
        (0, changed) => format!("{changed} pedidos alterados."),
        (1, _) => "1 pedido novo.".to_owned(),
        (new, _) => format!("{new} pedidos novos."),
    };
    match synced.taken {
        0 => {}
        1 => text.push_str(" 1 item baixado do estoque."),
        taken => text.push_str(&format!(" {taken} itens baixados do estoque.")),
    }
    match synced.restocked {
        0 => {}
        1 => text.push_str(" 1 pedido cancelado antes do envio devolveu as unidades ao estoque."),
        restocked => text.push_str(&format!(
            " {restocked} pedidos cancelados antes do envio devolveram as unidades ao estoque."
        )),
    }
    text
}

/// A round of Orders and stock over fake channels, on a real database.
#[cfg(test)]
mod round_tests {
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Mutex};

    use chrono::NaiveDate;
    use mascate_commerce::{
        BilledOrder, ChannelBilling, ChannelCategory, ChannelListing, ChannelOrder, ChannelOrders,
        ChannelStock, FeeBasis, ListingStatus, Listings, NewPurchaseLine, NewPurchaseOrder,
        OnSalesChannel, PurchaseOrders, Receiving, SaleFee, SalesChannel,
    };
    use mascate_integrations::Connection;
    use mascate_inventory::HOME_LOCATION;
    use mascate_kernel::{Money, PlatformError, RecordId, Timestamp};
    use mascate_platform::BackupError;

    use super::*;
    use crate::forms::{Outcome, channel_report};
    use crate::testing::{Store, brl, late_order};

    const PRODUCT: RecordId = RecordId::from_u128(0xf0);

    #[test]
    fn a_copy_not_cleaned_says_which_file_and_what_to_do() {
        let path = std::path::PathBuf::from("Backups/mascate-1.db");
        let text = |cause| {
            copy_failure(&OrderError::Copy(ErasureError {
                path: path.clone(),
                cause,
            }))
        };

        let damaged = text(RestoreError::Damaged {
            path: path.clone(),
            detail: "malformed page".into(),
        });
        assert!(damaged.contains(&path.display().to_string()));
        assert!(damaged.contains("apague-o"));
        assert!(!damaged.contains("malformed"));

        let busy = text(RestoreError::Backup(BackupError::File {
            path: path.clone(),
            source: std::io::ErrorKind::PermissionDenied.into(),
        }));
        assert!(busy.contains(&path.display().to_string()));
        assert!(busy.contains("feche-o"));
        assert!(!busy.contains("apague-o"));
    }

    /// A Sales Channel with one listing that shows 5 units of the 2 there
    /// are, and one Order.
    struct Shop {
        kind: SalesChannelKind,
        orders: Result<Vec<ChannelOrder>, PlatformError>,
        fees: Result<(), PlatformError>,
        stock: Result<(), PlatformError>,
        /// Answers about the Orders only once told to.
        waits_for: Option<Mutex<Receiver<()>>>,
        log: Arc<Mutex<Vec<String>>>,
    }

    impl Shop {
        fn new(kind: SalesChannelKind, log: &Arc<Mutex<Vec<String>>>) -> Self {
            Self {
                kind,
                orders: Ok(vec![late_order(kind.code(), "Fone Bluetooth", 90)]),
                fees: Ok(()),
                stock: Ok(()),
                waits_for: None,
                log: log.clone(),
            }
        }

        fn note(&self, what: &str) {
            let line = format!("{}: {what}", self.kind.name());
            self.log.lock().unwrap().push(line);
        }

        fn ports(self) -> ChannelPorts {
            let shop = Arc::new(self);
            ChannelPorts {
                connection: Connection::MercadoLivre,
                listings: shop.clone(),
                orders: Some(shop.clone()),
                billing: Some(shop),
                payments: None,
                labels: None,
                shipments: None,
                publisher: None,
                repricing: None,
                quality: None,
                promotions: None,
                ads: None,
                availability: None,
            }
        }
    }

    impl OnSalesChannel for Shop {
        fn sales_channel(&self) -> SalesChannelKind {
            self.kind
        }
    }

    impl ChannelOrders for Shop {
        fn orders_changed_since(&self, _: Timestamp) -> Result<Vec<ChannelOrder>, PlatformError> {
            if let Some(told) = &self.waits_for {
                told.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(20))
                    .expect("the other channel's Orders were held back");
            }
            self.note("orders");
            self.orders.clone()
        }
    }

    impl ChannelBilling for Shop {
        fn billed_fees(&self, _: &[String]) -> Result<Vec<BilledOrder>, PlatformError> {
            self.fees.clone().map(|()| Vec::new())
        }
    }

    impl SalesChannel for Shop {
        fn listing_ids(&self) -> Result<Vec<String>, PlatformError> {
            Ok(vec![format!("{}-1", self.kind.code())])
        }

        fn listings(&self, ids: &[String]) -> Result<Vec<ChannelListing>, PlatformError> {
            let listing = |id: &String| ChannelListing {
                id: id.clone(),
                variation: None,
                title: "Fone Bluetooth".into(),
                price: brl(90),
                available_quantity: 5,
                status: ListingStatus::Active,
                link: None,
                listing_type: None,
                category: None,
                seller_sku: None,
            };
            Ok(ids.iter().map(listing).collect())
        }

        fn set_stock(&self, _: &str, _: &[ChannelStock]) -> Result<(), PlatformError> {
            self.note("stock");
            self.stock.clone()
        }

        fn sale_fee(&self, _: &FeeBasis, _: Money) -> Result<SaleFee, PlatformError> {
            unreachable!("a round asks for no sale fee")
        }

        fn set_price(&self, _: &str, _: Money) -> Result<(), PlatformError> {
            unreachable!("a round changes no price")
        }

        fn pause(&self, _: &str) -> Result<(), PlatformError> {
            unreachable!("a round pauses nothing")
        }

        fn activate(&self, _: &str) -> Result<(), PlatformError> {
            unreachable!("a round reactivates nothing")
        }

        fn category(&self, _: &str) -> Result<ChannelCategory, PlatformError> {
            unreachable!("a round reads no category")
        }
    }

    /// Two units on hand, each shop's listing linked to them, then a round.
    async fn round_over(shops: Vec<Shop>, answered: impl Fn(Answer) + Sync) -> Round {
        let store = Store::selling_and_promoting().await;
        let (database, clock, ids) = (&store.database, &store.clock, &store.ids);
        let purchases = PurchaseOrders::new(
            database.clone(),
            store.inventory.clone(),
            clock.clone(),
            ids.clone(),
        );
        let bought = purchases
            .create(NewPurchaseOrder {
                supplier: RecordId::from_u128(0x5),
                ordered_on: NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(),
                freight: brl(0),
                lines: vec![NewPurchaseLine {
                    product: PRODUCT,
                    quantity: 2,
                    unit_price: brl(20),
                }],
            })
            .await
            .unwrap();
        let received = Receiving {
            line: bought.lines[0].id,
            quantity: 2,
        };
        purchases
            .receive(bought.id, HOME_LOCATION, &[received])
            .await
            .unwrap();
        let channels: Vec<ChannelPorts> = shops.into_iter().map(Shop::ports).collect();
        let listings = Listings::new(database.clone(), clock.clone(), ids.clone());
        for channel in &channels {
            listings.sync(channel.listings.as_ref()).await.unwrap();
        }
        for listing in listings.listings().await.unwrap() {
            listings.link(listing.id, PRODUCT).await.unwrap();
        }
        let mirror = StockMirror::new(
            database.clone(),
            store.inventory.clone(),
            clock.clone(),
            ids.clone(),
        );
        let catalog = Catalog::new(database.clone(), store.files(), clock.clone(), ids.clone());
        round(&store.orders, &mirror, &catalog, &channels, answered)
            .await
            .unwrap()
    }

    #[test]
    fn a_slow_channel_holds_back_the_stock_but_no_other_channels_orders() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (tell, told) = channel();
        let slow = Shop {
            waits_for: Some(Mutex::new(told)),
            ..Shop::new(SalesChannelKind::Amazon, &log)
        };
        let quick = Shop::new(SalesChannelKind::MercadoLivre, &log);

        // Amazon answers only after Mercado Livre's Orders got to the owner.
        let round = block_on(round_over(vec![slow, quick], |answer| {
            assert_eq!(answer.orders.ok().unwrap().synced.new, 1);
            let _ = tell.send(());
        }));

        assert_eq!(
            log.lock().unwrap()[..2],
            ["Mercado Livre: orders", "Amazon: orders"]
        );
        assert_eq!((round.sent.sent, round.sent.failed), (2, 0));
        let kinds: Vec<SalesChannelKind> =
            round.channels.iter().map(|channel| channel.kind).collect();
        assert_eq!(
            kinds,
            [SalesChannelKind::Amazon, SalesChannelKind::MercadoLivre]
        );
    }

    #[test]
    fn a_failing_channel_is_told_while_another_still_answers() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (tell, told) = channel();
        let slow = Shop {
            waits_for: Some(Mutex::new(told)),
            ..Shop::new(SalesChannelKind::MercadoLivre, &log)
        };
        let refused = Shop {
            orders: Err(PlatformError::Expired),
            ..Shop::new(SalesChannelKind::Amazon, &log)
        };
        let failed = Mutex::new(Vec::new());

        // Mercado Livre answers only after the refusal got to the owner.
        block_on(round_over(vec![slow, refused], |answer| {
            if let Err(failure) = answer.orders {
                failed
                    .lock()
                    .unwrap()
                    .push((answer.kind, failure.reconnect));
                let _ = tell.send(());
            }
        }));

        assert_eq!(*failed.lock().unwrap(), [(SalesChannelKind::Amazon, true)]);
    }

    #[test]
    fn a_failing_channel_is_told_beside_what_the_others_brought() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let down = Shop {
            orders: Err(PlatformError::Failed("Amazon answered 500".into())),
            ..Shop::new(SalesChannelKind::Amazon, &log)
        };
        let up = Shop {
            stock: Err(PlatformError::RateLimited),
            ..Shop::new(SalesChannelKind::MercadoLivre, &log)
        };

        let round = block_on(round_over(vec![up, down], |_| {}));

        let Outcome::Failed(text) = channel_report(round_lines(&round)) else {
            panic!("a failure reads as a success");
        };
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Mercado Livre: 1 pedido novo.");
        assert!(
            lines[1].starts_with("Amazon: Não consegui falar com a Amazon agora."),
            "{text}"
        );
        assert!(
            lines[2]
                .starts_with("Mercado Livre: 1 anúncio está no Mercado Livre com o estoque antigo"),
            "{text}"
        );
        assert_eq!(lines.len(), 3, "{text}");
        assert!(!text.contains("answered"), "{text}");
    }

    #[test]
    fn a_refused_login_asks_to_reconnect_once_whatever_it_stopped() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let refused = Shop {
            orders: Err(PlatformError::Expired),
            stock: Err(PlatformError::Expired),
            ..Shop::new(SalesChannelKind::Amazon, &log)
        };

        let round = block_on(round_over(vec![refused], |_| {}));

        assert!(matches!(
            &round.channels[0].orders,
            Some(Err(failure)) if failure.reconnect
        ));
        assert!(round.stock[0].1.reconnect);
        let Outcome::Failed(text) = channel_report(round_lines(&round)) else {
            panic!("a failure reads as a success");
        };
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("Configurações › Conexões"), "{text}");
    }

    #[test]
    fn fees_and_releases_stopped_by_one_reason_share_a_line() {
        let down = || Some(Failure::from("Fora do ar.".to_owned()));
        let round = Round {
            channels: vec![ChannelRound {
                kind: SalesChannelKind::MercadoLivre,
                orders: Some(Ok(OrderSync::default())),
                fees: down(),
                releases: down(),
            }],
            sent: StockSend::default(),
            stock: Vec::new(),
        };

        let Outcome::Failed(text) = channel_report(round_lines(&round)) else {
            panic!("a failure reads as a success");
        };
        assert_eq!(
            text.lines().last(),
            Some("Mercado Livre: não li as tarifas nem os repasses. Fora do ar.")
        );
        assert_eq!(text.lines().count(), 2, "{text}");
    }

    #[test]
    fn fees_that_fail_are_told_though_the_orders_came() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let unbilled = Shop {
            fees: Err(PlatformError::Refused("sem acesso ao faturamento".into())),
            ..Shop::new(SalesChannelKind::Shopee, &log)
        };

        let round = block_on(round_over(vec![unbilled], |_| {}));

        assert!(round.channels[0].orders.as_ref().unwrap().is_ok());
        let fees = round.channels[0].fees.as_ref().unwrap();
        assert!(fees.text.contains("sem acesso ao faturamento"));
        assert!(matches!(
            channel_report(round_lines(&round)),
            Outcome::Failed(text) if text.contains("não li as tarifas")
        ));
    }
}
