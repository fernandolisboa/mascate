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

mod card;
mod settings;
mod situation;
mod sync;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, EventEmitter, Global, Hsla, SharedString, Subscription, Task, Window,
    div, px,
};
use mascate_catalog::Product;
use mascate_commerce::{
    DispatchDue, LineStock, OnOrderSale, Order, OrderError, OrderLine, OrderSettings, Orders,
    RealizedMargin, ReturnReceipt, Sale, ShippingLabel, StockShort,
};
use mascate_integrations::ConnectionState;
use mascate_kernel::{RecordId, SalesChannelKind, Timestamp};
use mascate_platform::default_owner_folder;

use crate::ads;
use crate::appearance::{Tokens, look};
use crate::background::{self, Job};
use crate::catalog::{self, NO_DATABASE};
use crate::controls::Button;
use crate::failures;
use crate::forms::{Outcome, channel_report, input, notice};
use crate::kit;
use crate::layout;
use crate::list_filter::{Findable, ListFilter, Situation as _};
use crate::long_list::LongList;
use crate::mercado_livre;
use crate::parts::ScreenParts;
use crate::preferences;
use crate::pricing;
use crate::purchases::{BuyForSale, units_text};
use crate::sales;
use crate::sales_channels::{self, ChannelFilter};
use crate::stock_mirror;
use crate::work_context;

pub use settings::OrderSettingsSection;
use situation::OrderSituation;
pub(crate) use situation::findable;
#[cfg(test)]
pub use sync::Round;
pub use sync::{
    OrderSyncs, RoundOutcome, announcer, finished, round, round_lines, start_polling, sync_now,
};

/// The app's Orders; absent when the database did not open.
pub struct AppOrders(pub Arc<Orders>);

impl Global for AppOrders {}

pub fn orders(cx: &App) -> Option<Arc<Orders>> {
    cx.try_global::<AppOrders>().map(|app| app.0.clone())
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
    /// What each sale's Order is found by.
    findable: Vec<Findable>,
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
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    outcome: Option<Outcome>,
    channel_filter: ChannelFilter,
    filter: ListFilter<Self, OrderSituation>,
    /// What each Order is found by, in their order.
    findable: Vec<Findable>,
    /// The Orders open in full.
    open: BTreeSet<RecordId>,
    /// The Order a notification named, to open once it is read.
    wanted: Option<SharedString>,
    list: LongList,
    _subscriptions: Vec<Subscription>,
}

impl OrdersScreen {
    /// Takes the keyboard to the list's search.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.focus(window, cx);
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            loaded: false,
            outcome: None,
            channel_filter: ChannelFilter::default(),
            filter: ListFilter::new(
                "Produto, pedido ou comprador",
                |this: &mut Self| &mut this.filter,
                window,
                cx,
            ),
            findable: Vec::new(),
            open: BTreeSet::new(),
            wanted: None,
            list: LongList::new("orders"),
            _subscriptions: subscriptions,
        };
        screen.refresh(cx);
        screen
    }

    /// Shows the Orders Hoje asks for, on every channel.
    pub fn show_asking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.channel_filter = ChannelFilter::default();
        self.filter
            .show_only(OrderSituation::AsksForAction, window, cx);
    }

    /// Shows the one Order the Platform knows by `id`, open.
    pub fn show_order(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.channel_filter = ChannelFilter::default();
        self.filter.search_for(&id, window, cx);
        self.wanted = Some(id);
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
            let sales = orders
                .sales(tax, sales::ever(), &ad_costs)
                .await
                .map_err(|e| failure(&e))?
                .sales;
            Ok::<_, String>(Snapshot {
                findable: sales.iter().map(|sale| findable(&sale.order)).collect(),
                sales,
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
                this.loaded = true;
                match read_back {
                    Ok(snapshot) => {
                        this.margins = snapshot
                            .sales
                            .iter()
                            .map(|sale| (sale.order.id, sale.margin.clone()))
                            .collect();
                        this.orders = snapshot.sales.into_iter().map(|sale| sale.order).collect();
                        this.findable = snapshot.findable;
                        this.on_order = snapshot.on_order;
                        this.products = snapshot.products;
                        this.last_sync = snapshot.last_sync;
                        this.settings = snapshot.settings;
                        this.states = snapshot.states;
                        if let Some(wanted) = this.wanted.take()
                            && let Some(order) = this
                                .orders
                                .iter()
                                .find(|order| order.sold.id == wanted.as_ref())
                        {
                            this.open.insert(order.id);
                        }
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
}

impl EventEmitter<BuyForSale> for OrdersScreen {}

impl Render for OrdersScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let on_channel: Vec<usize> = (0..self.orders.len())
            .filter(|index| filter.shows(self.orders[*index].channel, &held))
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
        let short = on_channel
            .iter()
            .flat_map(|index| &self.orders[*index].lines)
            .filter(|line| {
                matches!(line.stock, LineStock::Short(short) if short != StockShort::OnOrder)
            })
            .count();
        if short > 0 {
            parts.notices.push(
                kit::error_notice(
                    format!(
                        "{} ainda sem baixa no estoque. Filtre por \"{}\" para ver o motivo em cada \
                         pedido.",
                        items_text(short),
                        OrderSituation::NotTaken.name()
                    ),
                    cx,
                )
                .into_any_element(),
            );
        }
        let sifted = self.sift(on_channel, chrono::Utc::now());
        let mut heading = match sifted.rows.len() {
            0 => "Pedidos".to_owned(),
            count => sales::orders_text(count),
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
                .map(|list| {
                    if !self.loaded {
                        return list.child(kit::reading("os pedidos", cx));
                    }
                    if self.orders.is_empty() {
                        return list.child(kit::empty_state(
                            format!(
                                "Nenhum pedido ainda. Com um canal de venda conectado em \
                                 Configurações › Conexões, o app busca os pedidos ao abrir e a \
                                 cada {} minutos, também na bandeja; cada pedido novo dá baixa \
                                 no estoque e chega como notificação.",
                                self.settings.sync_every_minutes
                            ),
                            sales_channels::connect_first(cx),
                            cx,
                        ));
                    }
                    let list = list.child(self.filter.bar(&sifted, cx));
                    if sifted.rows.is_empty() {
                        return list.child(self.filter.nothing_left("Nenhum pedido", cx));
                    }
                    let ids = sifted.rows.iter().map(|at| self.orders[*at].id).collect();
                    let shown = sifted.rows;
                    list.child(self.list.rows(ids, px(8.), cx, move |this, at, cx| {
                        this.render_order(shown[at], cx)
                    }))
                })
                .into_any_element(),
        );
        layout::screen(parts, cx)
    }
}

#[cfg(test)]
mod tests {
    use mascate_commerce::OrderSync;

    use super::sync::synced_text;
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
