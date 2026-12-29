//! Pedidos (#20, #21, #127): the owner's Orders on every connected Sales
//! Channel, read by an Order Sync when the app opens and every few minutes
//! after, window open or in the tray (ADR 0018). Each new Order comes with a
//! system notification, and its units leave the stock; the stock of the
//! listings follows right after. Each Order waiting for dispatch prints its
//! label, or on a channel that prints none, as Amazon, takes the carrier and
//! tracking code the owner shipped it with, and shows when it is late or
//! close; units on their way back wait for the owner to say they arrived
//! (ADR 0019). After each Sync the app asks each channel's billing for the
//! Orders' Fees, and each Order shows its Realized Margin (ADR 0020). A
//! sale on an On-Order Listing asks for its purchase, which opens in
//! Compras filled in for it (#208). Settings › Pedidos sets how often, how
//! long the buyer's data stays and how early the warning comes. The rules
//! live in Commerce.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use futures::executor::block_on;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, EventEmitter, Global, Hsla, SharedString, Subscription,
    SystemNotification, Task, Window, div, px,
};
use mascate_catalog::{Catalog, Product};
use mascate_commerce::{
    DispatchDue, LineStock, OnOrderSale, Order, OrderError, OrderLine, OrderSettings, OrderStatus,
    OrderSync, Orders, RealizedMargin, Receiver, ReturnReceipt, Sale, ShipmentStatus,
    ShippingLabel, SoldOnOrder, SoldWithoutStock, StockMirror, StockSend, StockShort,
};
use mascate_integrations::ConnectionState;
use mascate_kernel::{RecordId, SalesChannelKind, Timestamp};
use mascate_platform::default_owner_folder;

use crate::ads;
use crate::appearance::{Tokens, look};
use crate::background::{self, Failure, Job, Party};
use crate::catalog::{self, NO_DATABASE};
use crate::failures;
use crate::forms::{ChannelLine, Outcome, channel_report, input, notice};
use crate::kit;
use crate::layout;
use crate::low_stock;
use crate::mercado_livre;
use crate::parts::ScreenParts;
use crate::preferences;
use crate::pricing;
use crate::promotions;
use crate::purchases::{BuyForSale, units_text};
use crate::questions;
use crate::repricing;
use crate::reputation;
use crate::sales;
use crate::sales_channels::{self, ChannelFilter, ChannelPorts};
use crate::shopee_seller;
use crate::side_by_side::joined;
use crate::stock::product_label;
use crate::stock_mirror;
use crate::work_context;

/// The app's Orders; absent when the database did not open.
pub struct AppOrders(pub Arc<Orders>);

impl Global for AppOrders {}

pub fn orders(cx: &App) -> Option<Arc<Orders>> {
    cx.try_global::<AppOrders>().map(|app| app.0.clone())
}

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

/// Why reading or saving the Orders failed, as the owner reads it.
pub fn failure(error: &OrderError) -> String {
    match error {
        OrderError::Platform(error) => mercado_livre::failure(error),
        OrderError::InvalidSettings => "O Sync roda a cada 1 a 60 minutos, os dados do \
                                        comprador ficam de 7 a 1825 dias e o aviso de despacho \
                                        vem de 1 a 72 horas antes."
            .into(),
        OrderError::NoLabel => "Este pedido não está esperando despacho, então não tem etiqueta \
                                para imprimir. Sincronize os pedidos para ver o estado atual."
            .into(),
        OrderError::NoReturnAwaiting => {
            "Este pedido não tem unidades voltando; nada mudou no estoque.".into()
        }
        OrderError::NotAwaitingShipment => "Este pedido não está esperando envio: já foi \
                                            enviado, foi cancelado ou ainda não foi pago. \
                                            Sincronize os pedidos para ver o estado atual."
            .into(),
        OrderError::NoTracking => "Digite a transportadora e o código de rastreio, cada um com \
                                   até 64 caracteres."
            .into(),
        error => failures::technical("Não consegui ler ou gravar os pedidos no banco", error),
    }
}

/// Why a call about an Order on the channel `kind` failed, naming the
/// channel when the channel failed or holds the Order.
fn failure_on(kind: SalesChannelKind, error: &OrderError) -> String {
    let channel = sales_channels::opening(kind);
    match error {
        OrderError::Platform(error) => sales_channels::failure(kind, error),
        OrderError::AwaitingInvoice => format!(
            "{channel} pede a NF-e deste pedido antes do envio. Envie a nota no painel de \
             vendedor e baixe a etiqueta de novo."
        ),
        OrderError::ArrangeOnChannel => format!(
            "{channel} pede para este envio dados que o app não preenche, como a agência de \
             postagem. Organize o envio no painel de vendedor; depois a etiqueta baixa por \
             aqui."
        ),
        OrderError::LabelNotReady => format!(
            "{channel} ainda está preparando a etiqueta. Tente de novo em alguns minutos: o \
             que já foi feito não se repete."
        ),
        error => failure(error),
    }
}

/// Erases the buyer data past its time, then keeps each Sync running for as
/// long as the app runs, window open or not: the Orders, each round of them
/// followed by one of Automatic Repricing (#135), and apart from them the
/// buyers' questions (#24) and, when due, the Reputation and the Reviews
/// (#25), the Promotions (#26) and the ads (#27), so none waits for another
/// (ADR 0042). The first Sync covers the time the app was closed.
pub fn start_polling(cx: &mut App) {
    let Some(orders) = orders(cx) else {
        return;
    };
    cx.set_global(OrderSyncs::default());
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let erased = executor
            .spawn(async move { orders.erase_expired_buyer_data().await })
            .await;
        let failed = erased.err().map(|error| {
            let what = "Não consegui apagar os dados de compradores que passaram do prazo";
            (Party::App, failures::technical(what, &error).into())
        });
        cx.update(|cx| background::ran(Job::BuyerData, failed.into_iter().collect(), cx));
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
}

/// Tells the owner what one channel's Order Sync brought.
fn notify(arrived: &Arrived, cx: &mut App) {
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
            tag: "new-orders".into(),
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
            tag: format!("order-{}", order.sold.id).into(),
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
        tag: format!("sold-without-stock-{}", sold.line.id).into(),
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
        tag: format!("sold-on-order-{}", sold.line.id).into(),
        title: "Comprar para este pedido".into(),
        body: body.into(),
        actions: Vec::new(),
    });
}

/// "2× Fone Bluetooth · Cor: Preto".
pub fn line_text(line: &OrderLine) -> String {
    let sold = &line.sold;
    match &sold.variation_name {
        Some(variation) => format!("{}× {} · {variation}", sold.quantity, sold.title),
        None => format!("{}× {}", sold.quantity, sold.title),
    }
}

/// Where a sale on an On-Order Listing stands: what to buy, or bought,
/// with the time to dispatch it by.
pub fn on_order_text(sale: &OnOrderSale) -> String {
    let by = sale
        .order
        .dispatch_by()
        .map(|by| format!("despachar até {}", catalog::day_and_time(by)));
    match (sale.purchase, sale.missing, by) {
        (Some(_), _, Some(by)) => format!("Comprado; {by}"),
        (Some(_), _, None) => "Comprado; a baixa sai quando as unidades entrarem no estoque".into(),
        (None, 0, _) => "As unidades já estão no estoque; a baixa sai no próximo Sync".into(),
        (None, missing, Some(by)) => {
            format!("Comprar para este pedido: {}; {by}", units_text(missing))
        }
        (None, missing, None) => format!("Comprar para este pedido: {}", units_text(missing)),
    }
}

/// Whether the sale still asks the owner to buy its units.
pub fn asks_to_buy(sale: &OnOrderSale) -> bool {
    sale.purchase.is_none() && sale.missing > 0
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

/// "2× Fone Bluetooth", and "+ 1 item" for each other line.
pub fn sold_text(order: &Order) -> String {
    let mut lines = order.lines.iter();
    let Some(first) = lines.next() else {
        return format!("Pedido {}", order.sold.id);
    };
    let mut text = format!("{}× {}", first.sold.quantity, first.sold.title);
    match lines.count() {
        0 => {}
        1 => text.push_str(" + 1 item"),
        more => text.push_str(&format!(" + {more} itens")),
    }
    text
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
fn synced_text(synced: &OrderSync) -> String {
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

/// Where labels go: `Documentos/Mascate/Etiquetas`.
const LABELS_FOLDER: &str = "Etiquetas";

/// Downloads the label of `order` off the UI thread, saves it in the
/// labels folder and opens it in the system's PDF viewer, ready to print.
/// Says what happened.
pub fn print_label(
    order: RecordId,
    channel: SalesChannelKind,
    cx: &mut App,
) -> Option<Task<Result<String, String>>> {
    let orders = orders(cx)?;
    let Some(labels) = sales_channels::of(cx, channel).and_then(|channel| channel.labels) else {
        return Some(Task::ready(Err(format!(
            "O app ainda não baixa etiquetas {}.",
            sales_channels::of_channel(channel)
        ))));
    };
    let folder = default_owner_folder(LABELS_FOLDER)?;
    let saving = cx.background_executor().spawn(async move {
        let label: ShippingLabel = orders
            .shipping_label(labels.as_ref(), order)
            .await
            .map_err(|e| failure_on(channel, &e))?;
        std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(folder.join(&label.file_name), &label.pdf))
            .map_err(|error| {
                failures::technical(
                    &format!("Não consegui salvar a etiqueta em {}", folder.display()),
                    &error,
                )
            })?;
        Ok::<_, String>(folder.join(&label.file_name))
    });
    Some(cx.spawn(async move |cx| {
        let path = saving.await?;
        cx.update(|cx| cx.open_with_system(&path));
        Ok(format!(
            "Etiqueta salva em {} e aberta para imprimir.",
            path.display()
        ))
    }))
}

/// "Atrasado" or "Despachar logo", in the ink that says how urgent.
pub fn due_tag(due: DispatchDue, t: &Tokens) -> (&'static str, Hsla) {
    match due {
        DispatchDue::Late => ("Atrasado", t.danger),
        DispatchDue::Soon => ("Prazo perto", t.accent_text),
    }
}

fn items_text(count: usize) -> String {
    match count {
        1 => "1 item".into(),
        count => format!("{count} itens"),
    }
}

/// Everything the screen shows, read in one go off the UI thread.
struct Snapshot {
    sales: Vec<Sale>,
    on_order: Vec<OnOrderSale>,
    products: Vec<Product>,
    last_sync: Option<Timestamp>,
    settings: OrderSettings,
    states: Vec<(SalesChannelKind, ConnectionState)>,
}

/// The shipment the owner is confirming, with what they type.
struct ShipmentForm {
    order: RecordId,
    carrier: Entity<InputState>,
    tracking: Entity<InputState>,
}

/// The carrier a shipment form starts with.
const USUAL_CARRIER: &str = "Correios";

pub struct OrdersScreen {
    orders: Vec<Order>,
    /// The sales on On-Order Listings still waiting for their units.
    on_order: Vec<OnOrderSale>,
    /// Each Order's Realized Margin, by the Order.
    margins: BTreeMap<RecordId, RealizedMargin>,
    products: Vec<Product>,
    last_sync: Option<Timestamp>,
    settings: OrderSettings,
    /// Each Sales Channel's Connection, empty until the first read.
    states: Vec<(SalesChannelKind, ConnectionState)>,
    syncing: bool,
    /// The Order whose label, shipment or return is on its way.
    working_on: Option<RecordId>,
    shipping: Option<ShipmentForm>,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    outcome: Option<Outcome>,
    channel_filter: ChannelFilter,
    _subscriptions: Vec<Subscription>,
}

impl OrdersScreen {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        // A Sync in the background brings Orders this screen has not read,
        // and one of Product Ads their share of what the ads cost.
        let subscriptions = vec![
            cx.observe_global::<OrderSyncs>(Self::refresh),
            cx.observe_global::<ads::AdsSyncs>(Self::refresh),
        ];
        let mut screen = Self {
            orders: Vec::new(),
            on_order: Vec::new(),
            margins: BTreeMap::new(),
            products: Vec::new(),
            last_sync: None,
            settings: OrderSettings::default(),
            states: Vec::new(),
            syncing: false,
            working_on: None,
            shipping: None,
            reads: 0,
            outcome: None,
            channel_filter: ChannelFilter::default(),
            _subscriptions: subscriptions,
        };
        screen.refresh(cx);
        screen
    }

    /// Reads the Orders again, as when the screen comes into view.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let (Some(orders), Some(catalog), Some(taxes)) =
            (orders(cx), catalog::catalog(cx), pricing::taxes(cx))
        else {
            return;
        };
        let reach = sales_channels::reach(cx);
        let product_ads = ads::product_ads(cx);
        self.reads += 1;
        let read = self.reads;
        let reading = cx.background_executor().spawn(async move {
            let tax = taxes
                .rate()
                .await
                .map_err(|e| failures::technical("Não consegui ler a alíquota de imposto", &e))?;
            let ad_costs = ads::costs(product_ads.as_deref()).await?;
            Ok::<_, String>(Snapshot {
                sales: orders
                    .sales(tax, sales::ever(), &ad_costs)
                    .await
                    .map_err(|e| failure(&e))?
                    .sales,
                on_order: orders.on_order_sales().await.map_err(|e| failure(&e))?,
                products: catalog.products().await.map_err(|e| catalog::failure(&e))?,
                last_sync: orders.last_sync().await.map_err(|e| failure(&e))?,
                settings: orders.settings().await.map_err(|e| failure(&e))?,
                states: reach.states(),
            })
        });
        cx.spawn(async move |this, cx| {
            let read_back = reading.await;
            let _ = this.update(cx, |this, cx| {
                if this.reads != read {
                    return;
                }
                match read_back {
                    Ok(snapshot) => {
                        this.margins = snapshot
                            .sales
                            .iter()
                            .map(|sale| (sale.order.id, sale.margin.clone()))
                            .collect();
                        this.orders = snapshot.sales.into_iter().map(|sale| sale.order).collect();
                        this.on_order = snapshot.on_order;
                        this.products = snapshot.products;
                        this.last_sync = snapshot.last_sync;
                        this.settings = snapshot.settings;
                        this.states = snapshot.states;
                    }
                    Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(round) = sync_now(cx) else {
            return;
        };
        self.syncing = true;
        self.outcome = None;
        cx.spawn(async move |this, cx| {
            let outcome = round.await;
            let _ = this.update(cx, |this, cx| {
                this.syncing = false;
                this.outcome = Some(match &outcome {
                    Some(round) => channel_report(round_lines(round)),
                    None => Outcome::Failed(
                        "Conecte uma conta de vendedor em Configurações › Conexões para \
                         sincronizar."
                            .into(),
                    ),
                });
                // Reads the Orders again, through the screen's observer.
                finished(&outcome, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Follows a new Work Context: a shipment form of an Order on a channel
    /// it does not show closes without sending.
    pub fn follow_context(&mut self, cx: &mut Context<Self>) {
        let context = preferences::work_context(cx);
        let orders = &self.orders;
        work_context::close_outside(&mut self.shipping, context, |form| {
            orders
                .iter()
                .find(|order| order.id == form.order)
                .map(|order| order.channel)
        });
        cx.notify();
    }

    fn connected_on(&self, kind: SalesChannelKind) -> bool {
        self.states
            .iter()
            .any(|(channel, state)| *channel == kind && *state == ConnectionState::Connected)
    }

    /// Opens the shipment form of `order`, with the usual carrier filled in.
    fn open_shipment(&mut self, order: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let carrier = input("Transportadora", window, cx);
        carrier.update(cx, |input, cx| input.set_value(USUAL_CARRIER, window, cx));
        let tracking = input("Código de rastreio", window, cx);
        self.shipping = Some(ShipmentForm {
            order,
            carrier,
            tracking,
        });
        self.outcome = None;
        cx.notify();
    }

    /// Tells the Order's channel the carrier and tracking code typed in the
    /// shipment form, off the UI thread.
    fn confirm_shipment(&mut self, cx: &mut Context<Self>) {
        let (Some(orders), Some(form)) = (orders(cx), self.shipping.as_ref()) else {
            return;
        };
        let order = form.order;
        let Some(channel) = self
            .orders
            .iter()
            .find(|found| found.id == order)
            .map(|found| found.channel)
        else {
            return;
        };
        let Some(shipments) = sales_channels::of(cx, channel).and_then(|ports| ports.shipments)
        else {
            return;
        };
        let carrier = form.carrier.read(cx).value().to_string();
        let tracking = form.tracking.read(cx).value().to_string();
        self.working_on = Some(order);
        self.outcome = None;
        let confirming = cx.background_executor().spawn(async move {
            orders
                .confirm_shipment(shipments.as_ref(), order, &carrier, &tracking)
                .await
                .map_err(|e| failure_on(channel, &e))
        });
        cx.spawn(async move |this, cx| {
            let confirmed = confirming.await;
            let _ = this.update(cx, |this, cx| {
                this.working_on = None;
                this.outcome = Some(match confirmed {
                    Ok(sent) => {
                        this.shipping = None;
                        Outcome::Done(
                            format!(
                                "Envio confirmado {}: {}, rastreio {}. O comprador já pode \
                                 acompanhar o pacote.",
                                sales_channels::to(channel),
                                sent.carrier,
                                sent.tracking_code
                            )
                            .into(),
                        )
                    }
                    Err(error) => Outcome::Failed(error.into()),
                });
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn print_label(&mut self, order: RecordId, channel: SalesChannelKind, cx: &mut Context<Self>) {
        let Some(printing) = print_label(order, channel, cx) else {
            return;
        };
        self.working_on = Some(order);
        self.outcome = None;
        cx.spawn(async move |this, cx| {
            let printed = printing.await;
            let _ = this.update(cx, |this, cx| {
                this.working_on = None;
                this.outcome = Some(match printed {
                    Ok(done) => Outcome::Done(done.into()),
                    Err(error) => Outcome::Failed(error.into()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn receive_return(&mut self, order: RecordId, receipt: ReturnReceipt, cx: &mut Context<Self>) {
        let Some(orders) = orders(cx) else {
            return;
        };
        self.working_on = Some(order);
        self.outcome = None;
        let receiving = cx.background_executor().spawn(async move {
            orders
                .receive_return(order, receipt)
                .await
                .map_err(|e| failure(&e))
        });
        cx.spawn(async move |this, cx| {
            let received = receiving.await;
            let _ = this.update(cx, |this, cx| {
                this.working_on = None;
                this.outcome = Some(match received {
                    Ok(received) if received.restocked > 0 => {
                        stock_mirror::send_after_movement(cx);
                        Outcome::Done(
                            format!("{} de volta ao estoque.", units_text(received.restocked))
                                .into(),
                        )
                    }
                    Ok(received) => Outcome::Done(
                        format!(
                            "Devolução fechada: {} sem condição de venda, o estoque não mudou.",
                            units_text(received.units)
                        )
                        .into(),
                    ),
                    Err(error) => Outcome::Failed(error.into()),
                });
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn render_sync(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let when = match self.last_sync {
            Some(at) => format!(
                "Último Sync: {} · a cada {} min",
                catalog::day_and_time(at),
                self.settings.sync_every_minutes
            ),
            None => "Nenhum Sync ainda.".into(),
        };
        h_flex()
            .gap_2()
            .items_center()
            .child(div().text_xs().text_color(t.text2).child(when))
            .child(
                Button::new("sync-orders")
                    .label("Sincronizar")
                    .icon(IconName::RefreshCw)
                    .primary()
                    .small()
                    .loading(self.syncing)
                    .disabled(self.syncing || !sales_channels::any_connected(&self.states))
                    .on_click(cx.listener(|this, _, _, cx| this.sync(cx))),
            )
            .into_any_element()
    }

    fn render_order(&self, index: usize, order: &Order, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let sold = &order.sold;
        let ships_itself = ships_itself(order.channel, cx);
        let mut facts = vec![catalog::day_and_time(sold.ordered_at)];
        facts.extend(sold.pack.as_ref().map(|pack| format!("carrinho {pack}")));
        let buyer = match (&sold.buyer, order.buyer_data_erased_at) {
            (_, Some(at)) => format!(
                "Dados do comprador apagados em {} (prazo de {} dias)",
                catalog::day_and_time(at),
                self.settings_days()
            ),
            (Some(buyer), None) => {
                let mut parts: Vec<String> = buyer.nickname.iter().cloned().collect();
                if let Some(receiver) = &buyer.receiver {
                    parts.push(format!("para {}", receiver_text(receiver, ships_itself)));
                }
                parts.join(" · ")
            }
            // Amazon tells the address only to a seller with the role to
            // ship to its buyers.
            (None, None) if ships_itself => format!(
                "Endereço de entrega só no painel {}",
                sales_channels::of_channel(order.channel)
            ),
            (None, None) => "Comprador sem dados".into(),
        };
        let shipment = sold.shipment.as_ref().map(|shipment| {
            let mut text = shipment_name(shipment.status).to_owned();
            if let Some(by) = shipment
                .dispatch_by
                .filter(|_| shipment.status.awaits_dispatch())
            {
                text.push_str(&format!(" até {}", catalog::day_and_time(by)));
            }
            (text, shipment_ink(shipment.status, &t))
        });
        let due = order
            .dispatch_due(chrono::Utc::now(), self.settings.dispatch_warning())
            .map(|due| due_tag(due, &t));
        let actions = self.render_actions(index, order, cx);
        let lines: Vec<AnyElement> = order
            .lines
            .iter()
            .map(|line| self.render_line(line, cx))
            .collect();
        v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .child(
                        // The number is what the owner looks an Order up by, so
                        // the tags go to a second line before it gets cut.
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .flex_wrap()
                            .gap_x_2()
                            .gap_y_1()
                            .items_center()
                            .child(div().font_medium().child(format!("Pedido {}", sold.id)))
                            .child(kit::tag(order.channel.name(), t.text2, cx))
                            .child(kit::tag(
                                status_name(sold.status),
                                status_ink(sold.status, &t),
                                cx,
                            ))
                            .children(shipment.map(|(text, ink)| kit::tag(text, ink, cx)))
                            .children(due.map(|(text, ink)| kit::tag(text, ink, cx))),
                    )
                    .child(div().flex_none().font_medium().child(sold.total.to_pt_br())),
            )
            .child(div().text_xs().text_color(t.text2).child(facts.join(" · ")))
            .child(div().text_sm().child(buyer))
            .children(lines)
            .children(
                self.margins
                    .get(&order.id)
                    .map(|margin| sales::margin_detail(margin, order.channel, cx)),
            )
            .children(actions)
            .into_any_element()
    }

    /// The label to print, or the shipment to confirm, while the Order
    /// waits for dispatch, and the owner's word on units on their way back.
    fn render_actions(
        &self,
        index: usize,
        order: &Order,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = look(cx).tokens;
        let id = order.id;
        let channel = order.channel;
        let busy = self.working_on.is_some();
        let shipment = order
            .sold
            .shipment
            .as_ref()
            .filter(|_| order.sold.status != OrderStatus::Cancelled)
            .map(|shipment| shipment.status);
        let waiting = shipment == Some(ShipmentStatus::ReadyToShip);
        let invoice_first = shipment == Some(ShipmentStatus::AwaitingInvoice)
            && channel == SalesChannelKind::Shopee;
        let awaiting = order.units_awaiting_return();
        if !waiting && !invoice_first && awaiting == 0 {
            return None;
        }
        let ports = sales_channels::of(cx, channel);
        let prints_label = ports.as_ref().is_some_and(|ports| ports.labels.is_some());
        let confirms = ports
            .as_ref()
            .is_some_and(|ports| ports.shipments.is_some());
        let connected = self.connected_on(channel);
        let form = self
            .shipping
            .as_ref()
            .filter(|form| form.order == id && waiting && confirms);
        let key = |name: &'static str| (name, index);
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .when(waiting && confirms && form.is_none(), |row| {
                    row.child(
                        Button::new(key("open-shipment"))
                            .label("Confirmar envio")
                            .icon(IconName::Check)
                            .outline()
                            .small()
                            .disabled(busy || !connected)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_shipment(id, window, cx)
                            })),
                    )
                })
                .children(form.map(|form| {
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(div().w(px(160.)).child(Input::new(&form.carrier).small()))
                        .child(div().w(px(220.)).child(Input::new(&form.tracking).small()))
                        .child(
                            Button::new(key("confirm-shipment"))
                                .label(format!("Confirmar {}", sales_channels::on(channel)))
                                .primary()
                                .small()
                                .loading(self.working_on == Some(id))
                                .disabled(busy || !connected)
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_shipment(cx))),
                        )
                        .child(
                            Button::new(key("cancel-shipment"))
                                .label("Cancelar")
                                .ghost()
                                .small()
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.shipping = None;
                                    cx.notify();
                                })),
                        )
                }))
                .when(waiting && prints_label, |row| {
                    row.child(
                        Button::new(key("print-label"))
                            .label("Baixar etiqueta")
                            .icon(IconName::ArrowDown)
                            .outline()
                            .small()
                            .loading(self.working_on == Some(id))
                            .disabled(busy || !connected)
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.print_label(id, channel, cx)
                                }),
                            ),
                    )
                })
                .when(invoice_first, |row| {
                    row.child(div().text_sm().text_color(t.accent_text).child(
                        "A Shopee pede a NF-e antes do envio; a etiqueta sai depois que a nota \
                         for enviada.",
                    ))
                    .child(kit::external_link(
                        format!("seller-center-{index}"),
                        "Abrir a Central do Vendedor",
                        shopee_seller::SELLER_CENTER,
                        cx,
                    ))
                })
                .when(awaiting > 0, |row| {
                    row.child(div().text_sm().text_color(t.accent_text).child(format!(
                        "{} voltando. Quando chegar, confirme:",
                        units_text(awaiting)
                    )))
                    .child(
                        Button::new(key("return-in-stock"))
                            .label("Chegou, volta ao estoque")
                            .primary()
                            .small()
                            .loading(self.working_on == Some(id))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.receive_return(id, ReturnReceipt::BackInStock, cx)
                            })),
                    )
                    .child(
                        Button::new(key("return-unsellable"))
                            .label("Chegou sem condição de venda")
                            .ghost()
                            .small()
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.receive_return(id, ReturnReceipt::Unsellable, cx)
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    fn settings_days(&self) -> u32 {
        self.settings.keep_buyer_data_days
    }

    fn render_line(&self, line: &OrderLine, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let sold = &line.sold;
        let mut title = format!("{}× {}", sold.quantity, sold.title);
        if let Some(variation) = &sold.variation_name {
            title.push_str(&format!(" ({variation})"));
        }
        let on_order = self
            .on_order
            .iter()
            .find(|sale| sale.line.id == line.id)
            .filter(|_| line.stock == LineStock::Short(StockShort::OnOrder));
        let (stock, ink) = match on_order {
            Some(sale) => (on_order_text(sale), t.accent_text),
            None => self.stock_text(line, &t),
        };
        let buy = on_order.filter(|sale| asks_to_buy(sale)).map(|sale| {
            let sale = sale.clone();
            Button::new(SharedString::from(format!("buy-for-sale-{}", line.id)))
                .label("Comprar para este pedido")
                .icon(IconName::Plus)
                .primary()
                .small()
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(BuyForSale(sale.clone()))))
        });
        h_flex()
            .gap_3()
            .items_start()
            .justify_between()
            .pl_3()
            .border_l_2()
            .border_color(t.border)
            .child(
                v_flex()
                    .min_w_0()
                    .gap_0p5()
                    .child(div().text_sm().truncate().child(title))
                    .child(div().text_xs().text_color(ink).child(stock))
                    .children(buy.map(|button| h_flex().pt_1().child(button))),
            )
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .text_color(t.text2)
                    .child(format!("{} cada", sold.unit_price.to_pt_br())),
            )
            .into_any_element()
    }

    fn stock_text(&self, line: &OrderLine, t: &Tokens) -> (String, Hsla) {
        match line.stock {
            LineStock::Taken { product, .. } => {
                let (sku, _) = product_label(&self.products, product);
                let mut text = match line.sold.quantity {
                    1 => format!("1 unidade saiu do estoque de {sku}"),
                    units => format!("{units} unidades saíram do estoque de {sku}"),
                };
                let back = line.back;
                if back.restocked > 0 {
                    text.push_str(&format!("; {} de volta", units_text(back.restocked)));
                }
                if back.unsellable > 0 {
                    text.push_str(&format!(
                        "; {} sem condição de venda",
                        units_text(back.unsellable)
                    ));
                }
                if back.awaiting > 0 {
                    text.push_str(&format!("; {} voltando", units_text(back.awaiting)));
                    return (text, t.accent_text);
                }
                (text, t.success)
            }
            LineStock::Short(StockShort::NoListing) => (
                "Sem baixa: o anúncio ainda não está em Anúncios. Sincronize os anúncios e \
                 vincule-o a um produto; a baixa sai no próximo Sync."
                    .into(),
                t.danger,
            ),
            LineStock::Short(StockShort::NoProduct) => (
                "Sem baixa: o anúncio não está vinculado a um produto. Vincule em Anúncios; a \
                 baixa sai no próximo Sync."
                    .into(),
                t.danger,
            ),
            LineStock::Short(StockShort::NotEnoughStock) => (
                "Sem baixa: o estoque do app tem menos unidades do que as vendidas. Registre a \
                 entrada ou a contagem em Estoque; a baixa sai no próximo Sync."
                    .into(),
                t.danger,
            ),
            LineStock::Short(StockShort::OnOrder) => (
                "Sob encomenda: a baixa sai quando as unidades compradas entrarem no estoque."
                    .into(),
                t.accent_text,
            ),
            LineStock::BeforeFirstSync => (
                "Vendido antes do primeiro Sync de pedidos: o estoque já não tinha estas \
                 unidades."
                    .into(),
                t.text2,
            ),
            LineStock::Cancelled => ("Cancelado antes da baixa.".into(), t.text2),
            LineStock::Dropship => ("Enviado pelo fornecedor.".into(), t.text2),
        }
    }
}

/// Whether the owner ships the channel's Orders through a carrier of their
/// own, confirming each shipment in the app.
fn ships_itself(kind: SalesChannelKind, cx: &App) -> bool {
    sales_channels::of(cx, kind).is_some_and(|ports| ports.shipments.is_some())
}

/// "Ana Souza, São Paulo / SP", with the street and the CEP when the owner
/// ships the package themselves.
fn receiver_text(receiver: &Receiver, ships_itself: bool) -> String {
    let mut parts = vec![receiver.name.clone()];
    if ships_itself {
        parts.extend(receiver.address.clone());
    }
    let place: Vec<&str> = [receiver.city.as_deref(), receiver.state.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if !place.is_empty() {
        parts.push(place.join(" / "));
    }
    if ships_itself && let Some(zip_code) = &receiver.zip_code {
        parts.push(format!("CEP {zip_code}"));
    }
    parts.join(", ")
}

fn status_name(status: OrderStatus) -> &'static str {
    match status {
        OrderStatus::AwaitingPayment => "Aguardando pagamento",
        OrderStatus::Paid => "Pago",
        OrderStatus::Cancelled => "Cancelado",
    }
}

fn status_ink(status: OrderStatus, t: &Tokens) -> Hsla {
    match status {
        OrderStatus::Paid => t.success,
        OrderStatus::AwaitingPayment => t.accent_text,
        OrderStatus::Cancelled => t.text2,
    }
}

fn shipment_name(status: ShipmentStatus) -> &'static str {
    match status {
        ShipmentStatus::Pending => "Envio pendente",
        ShipmentStatus::ReadyToShip => "Despachar",
        ShipmentStatus::AwaitingInvoice => "Aguardando NF-e",
        ShipmentStatus::Shipped => "Enviado",
        ShipmentStatus::Delivered => "Entregue",
        ShipmentStatus::NotDelivered => "Não entregue",
        ShipmentStatus::Cancelled => "Envio cancelado",
    }
}

fn shipment_ink(status: ShipmentStatus, t: &Tokens) -> Hsla {
    match status {
        ShipmentStatus::ReadyToShip | ShipmentStatus::AwaitingInvoice => t.accent_text,
        ShipmentStatus::Delivered => t.success,
        ShipmentStatus::NotDelivered => t.danger,
        ShipmentStatus::Pending | ShipmentStatus::Shipped | ShipmentStatus::Cancelled => t.text2,
    }
}

impl EventEmitter<BuyForSale> for OrdersScreen {}

impl Render for OrdersScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let mut parts = ScreenParts::new("Pedidos");
        if orders(cx).is_none() {
            parts
                .notices
                .push(kit::error_notice(NO_DATABASE, cx).into_any_element());
            return layout::screen(parts, cx);
        }
        parts.actions.push(self.render_sync(cx));
        let context = preferences::work_context(cx);
        let filter = self.channel_filter.in_context(context);
        let held: BTreeSet<SalesChannelKind> =
            self.orders.iter().map(|order| order.channel).collect();
        let shown: Vec<(usize, &Order)> = self
            .orders
            .iter()
            .enumerate()
            .filter(|(_, order)| filter.shows(order.channel, &held))
            .collect();
        let states = sales_channels::shown_states(&self.states, context);
        for notice_text in sales_channels::connection_notices(&states) {
            parts
                .notices
                .push(kit::info_notice(notice_text, cx).into_any_element());
        }
        match &self.outcome {
            Some(outcome) => parts.notices.push(notice(outcome, cx)),
            None => parts.notices.extend(
                background::texts(&[Job::Orders, Job::Fees, Job::MoneyReleases], context, cx)
                    .into_iter()
                    .map(|error| {
                        kit::error_notice(format!("No último Sync de pedidos: {error}"), cx)
                            .into_any_element()
                    }),
            ),
        }
        // A sale on order waits for its purchase by design; its line says
        // so.
        let short = shown
            .iter()
            .flat_map(|(_, order)| &order.lines)
            .filter(|line| {
                matches!(line.stock, LineStock::Short(short) if short != StockShort::OnOrder)
            })
            .count();
        if short > 0 {
            parts.notices.push(
                kit::error_notice(
                    format!(
                        "{} ainda sem baixa no estoque; o motivo está em cada pedido.",
                        items_text(short)
                    ),
                    cx,
                )
                .into_any_element(),
            );
        }
        let cards: Vec<AnyElement> = shown
            .into_iter()
            .map(|(index, order)| self.render_order(index, order, cx))
            .collect();
        let mut heading = match cards.len() {
            0 => "Pedidos".to_owned(),
            1 => "1 pedido".to_owned(),
            count => format!("{count} pedidos"),
        };
        if let Some(only) = filter.only(&held) {
            heading = format!("{heading} {}", sales_channels::on(only));
        }
        let chips = filter.chips("order-channel", &held, cx, |this: &mut Self, filter, cx| {
            this.channel_filter = filter;
            cx.notify();
        });
        parts.content.push(
            v_flex()
                .gap_3()
                .child(kit::section_heading(heading))
                .children(chips)
                .when(self.orders.is_empty(), |list| {
                    list.child(div().text_sm().text_color(t.text2).child(format!(
                        "Nenhum pedido ainda. Com um canal de venda conectado em Configurações › \
                         Conexões, o app busca os pedidos ao abrir e a cada {} minutos, também na \
                         bandeja; cada pedido novo dá baixa no estoque e chega como notificação.",
                        self.settings.sync_every_minutes
                    )))
                })
                .children(cards)
                .into_any_element(),
        );
        layout::screen(parts, cx)
    }
}

/// Settings › Vendas › Pedidos: how often the app reads Orders and how long the
/// buyer's data stays.
pub struct OrderSettingsSection {
    every: Entity<InputState>,
    keep: Entity<InputState>,
    warn: Entity<InputState>,
    busy: bool,
    outcome: Option<Outcome>,
}

impl OrderSettingsSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let section = Self {
            every: input("5", window, cx),
            keep: input("90", window, cx),
            warn: input("24", window, cx),
            busy: false,
            outcome: None,
        };
        section.load(window, cx);
        section
    }

    fn load(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(orders) = orders(cx) else {
            return;
        };
        let reading = cx
            .background_executor()
            .spawn(async move { orders.settings().await.map_err(|e| failure(&e)) });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match read {
                    Ok(settings) => {
                        this.every.update(cx, |input, cx| {
                            input.set_value(settings.sync_every_minutes.to_string(), window, cx)
                        });
                        this.keep.update(cx, |input, cx| {
                            input.set_value(settings.keep_buyer_data_days.to_string(), window, cx)
                        });
                        this.warn.update(cx, |input, cx| {
                            let hours = settings.warn_before_dispatch_hours.to_string();
                            input.set_value(hours, window, cx)
                        });
                    }
                    Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(orders) = orders(cx) else {
            return;
        };
        let number = |field: &Entity<InputState>| field.read(cx).value().trim().parse::<u32>();
        let (Ok(every), Ok(keep), Ok(warn)) =
            (number(&self.every), number(&self.keep), number(&self.warn))
        else {
            self.outcome = Some(Outcome::Failed(
                "Digite os minutos entre os Syncs (1 a 60), os dias para guardar os dados do \
                 comprador (7 a 1825) e as horas de aviso antes do prazo de despacho (1 a 72)."
                    .into(),
            ));
            cx.notify();
            return;
        };
        let settings = OrderSettings {
            sync_every_minutes: every,
            keep_buyer_data_days: keep,
            warn_before_dispatch_hours: warn,
        };
        self.busy = true;
        self.outcome = None;
        let saving = cx.background_executor().spawn(async move {
            orders
                .save_settings(settings)
                .await
                .map_err(|e| failure(&e))
        });
        cx.spawn(async move |this, cx| {
            let saved = saving.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.outcome = Some(match saved {
                    Ok(()) => Outcome::Done(
                        format!(
                            "Salvo: Sync de pedidos a cada {every} min a partir do próximo, \
                             dados do comprador por {keep} dias e aviso de despacho {warn} h \
                             antes do prazo."
                        )
                        .into(),
                    ),
                    Err(error) => Outcome::Failed(error.into()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for OrderSettingsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .w(px(260.))
                .child(div().text_sm().font_medium().child(label))
                .child(Input::new(input).small())
        };
        v_flex()
            .gap_3()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(div().text_sm().text_color(t.text2).child(
                "Com o app aberto ou na bandeja, os pedidos de cada canal de venda conectado chegam \
                 por Sync: ao abrir o app (cobrindo o tempo em que ficou fechado) e depois a cada \
                 intervalo. Do comprador o app guarda só apelido, nome de quem recebe e endereço de entrega, \
                 e apaga esses dados dos pedidos mais antigos que o prazo. Pedidos a despachar \
                 aparecem em Hoje quando o prazo chega perto, e atrasados quando passa.",
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_end()
                    .child(field("Sync a cada (minutos)", &self.every))
                    .child(field("Guardar dados do comprador (dias)", &self.keep))
                    .child(field(
                        "Avisar antes do prazo de despacho (horas)",
                        &self.warn,
                    ))
                    .child(
                        Button::new("save-order-settings")
                            .label("Salvar")
                            .outline()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
            .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sync(new: usize, changed: usize, taken: usize, short: usize) -> OrderSync {
        OrderSync {
            new,
            changed,
            taken,
            short,
            ..OrderSync::default()
        }
    }

    #[test]
    fn a_sale_on_order_says_what_to_buy_then_that_it_was_bought_with_the_time_to_dispatch() {
        let mut sale = crate::testing::sold_on_order(10);
        let by = catalog::day_and_time(sale.order.dispatch_by().unwrap());
        sale.missing = 2;
        assert_eq!(
            on_order_text(&sale),
            format!("Comprar para este pedido: 2 unidades; despachar até {by}")
        );
        assert!(asks_to_buy(&sale));

        sale.purchase = Some(RecordId::from_u128(50));
        assert_eq!(
            on_order_text(&sale),
            format!("Comprado; despachar até {by}")
        );
        assert!(!asks_to_buy(&sale));

        sale.purchase = None;
        sale.missing = 0;
        assert_eq!(
            on_order_text(&sale),
            "As unidades já estão no estoque; a baixa sai no próximo Sync"
        );
        assert!(!asks_to_buy(&sale));

        sale.order.sold.shipment = None;
        sale.missing = 1;
        assert_eq!(on_order_text(&sale), "Comprar para este pedido: 1 unidade");
    }

    #[test]
    fn a_sync_reads_in_portuguese() {
        assert_eq!(
            synced_text(&sync(0, 0, 0, 0)),
            "Nenhum pedido novo ou alterado."
        );
        assert_eq!(
            synced_text(&sync(2, 1, 3, 0)),
            "2 pedidos novos. 3 itens baixados do estoque."
        );
        // What is still short shows on the screen, not in the Sync's line.
        assert_eq!(synced_text(&sync(1, 0, 0, 1)), "1 pedido novo.");
        assert_eq!(synced_text(&sync(0, 2, 0, 0)), "2 pedidos alterados.");
        assert_eq!(
            synced_text(&OrderSync {
                restocked: 1,
                ..sync(0, 1, 0, 0)
            }),
            "1 pedido alterado. 1 pedido cancelado antes do envio devolveu as unidades ao \
             estoque."
        );
    }

    #[test]
    fn the_receiver_shows_the_whole_address_when_the_owner_ships_the_package() {
        let receiver = Receiver {
            name: "Ana Souza".into(),
            address: Some("Rua das Flores, 123, apto 4".into()),
            city: Some("São Paulo".into()),
            state: Some("SP".into()),
            zip_code: Some("01310-100".into()),
        };

        assert_eq!(receiver_text(&receiver, false), "Ana Souza, São Paulo / SP");
        assert_eq!(
            receiver_text(&receiver, true),
            "Ana Souza, Rua das Flores, 123, apto 4, São Paulo / SP, CEP 01310-100"
        );
    }

    #[test]
    fn a_failure_on_a_channel_names_it_and_the_apps_own_does_not() {
        assert_eq!(
            failure_on(
                SalesChannelKind::Amazon,
                &OrderError::Platform(mascate_kernel::PlatformError::RateLimited)
            ),
            "A Amazon pediu para esperar antes de consultar de novo. Tente daqui a alguns \
             minutos; o que já foi lido ficou salvo."
        );
        assert_eq!(
            failure_on(SalesChannelKind::Amazon, &OrderError::NoTracking),
            "Digite a transportadora e o código de rastreio, cada um com até 64 caracteres."
        );
        assert!(
            failure_on(SalesChannelKind::Amazon, &OrderError::NotAwaitingShipment)
                .starts_with("Este pedido não está esperando envio")
        );
    }
}

/// A round of Orders and stock over fake channels, on a real database.
#[cfg(test)]
mod round_tests {
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, channel};

    use chrono::NaiveDate;
    use mascate_commerce::{
        BilledOrder, ChannelBilling, ChannelCategory, ChannelListing, ChannelOrder, ChannelOrders,
        ChannelStock, FeeBasis, ListingStatus, Listings, NewPurchaseLine, NewPurchaseOrder,
        OnSalesChannel, PurchaseOrders, Receiving, SaleFee, SalesChannel,
    };
    use mascate_integrations::Connection;
    use mascate_inventory::HOME_LOCATION;
    use mascate_kernel::{Money, PlatformError};

    use super::*;
    use crate::testing::{Store, brl, late_order};

    const PRODUCT: RecordId = RecordId::from_u128(0xf0);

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
