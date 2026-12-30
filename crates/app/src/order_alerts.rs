//! What the Orders ask of the owner on the home screen (#21): the sales on
//! On-Order Listings still waiting for their units, to buy or bought (#208),
//! those late to dispatch or close to their time, and the returns waiting
//! for the owner to say they arrived. Read again after every Order Sync.

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, EventEmitter, SharedString, Subscription, Window, div};
use mascate_commerce::{DispatchAlert, DispatchDue, OnOrderSale, Order, Orders};

use crate::appearance::look;
use crate::attention::{SHOWN, counted, heading};
use crate::catalog;
use crate::controls::Button;
use crate::destination::{self, Destination};
use crate::kit::{self, Framed as _, LongText as _};
use crate::orders::{OrderSyncs, asks_to_buy, due_tag, failure, on_order_text, orders, sold_text};
use crate::preferences;
use crate::purchases::{BuyForSale, units_text};
use crate::table;
use crate::work_context::WorkContext;

/// The owner asked to see the Orders.
pub struct OpenOrders;

/// A sale on an On-Order Listing still waiting for its units, and how close
/// its Order is to its Dispatch Deadline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OnOrderAlert {
    pub sale: OnOrderSale,
    pub due: Option<DispatchDue>,
}

/// What the Orders ask of the owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OrderAlerts {
    /// Sales on On-Order Listings waiting for their units, the soonest to
    /// dispatch first.
    pub on_order: Vec<OnOrderAlert>,
    /// Late to dispatch or close to their time, the soonest first; an
    /// Order with a sale on order shows there instead.
    pub dispatch: Vec<DispatchAlert>,
    /// Waiting for the owner to say the units came back.
    pub returning: Vec<Order>,
}

impl OrderAlerts {
    /// Reads what every channel's Orders ask of the owner.
    pub(crate) async fn read(orders: &Orders) -> Result<Self, String> {
        let (on_order, dispatch) = with_sales_on_order(
            orders.on_order_sales().await.map_err(|e| failure(&e))?,
            orders.dispatch_alerts().await.map_err(|e| failure(&e))?,
        );
        let returning = orders
            .orders()
            .await
            .map_err(|e| failure(&e))?
            .into_iter()
            .filter(|order| order.units_awaiting_return() > 0)
            .collect();
        Ok(Self {
            on_order,
            dispatch,
            returning,
        })
    }

    /// What the Orders on a channel `context` shows ask, the most urgent
    /// first and among those the soonest to dispatch.
    fn asks(&self, context: WorkContext) -> Vec<Ask<'_>> {
        let mut asks: Vec<Ask> = self
            .on_order
            .iter()
            .map(Ask::OnOrder)
            .chain(self.dispatch.iter().map(Ask::Dispatch))
            .chain(self.returning.iter().map(Ask::Returning))
            .filter(|ask| context.shows_channel(ask.order().channel))
            .collect();
        asks.sort_by_key(Ask::urgency);
        asks
    }
}

/// One thing an Order asks of the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask<'a> {
    OnOrder(&'a OnOrderAlert),
    Dispatch(&'a DispatchAlert),
    Returning(&'a Order),
}

/// How soon an Order needs the owner, the most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Urgency {
    Late,
    ToBuy,
    Soon,
    Returning,
    /// Sold on order and bought, or with its units here: nothing to do now.
    OnTrack,
}

impl Urgency {
    const ALL: [Urgency; 5] = [
        Urgency::Late,
        Urgency::ToBuy,
        Urgency::Soon,
        Urgency::Returning,
        Urgency::OnTrack,
    ];

    /// How it reads after one Order and after more.
    fn words(self) -> [&'static str; 2] {
        match self {
            Urgency::Late => ["atrasado", "atrasados"],
            Urgency::ToBuy => ["a comprar"; 2],
            Urgency::Soon => ["com prazo perto"; 2],
            Urgency::Returning => ["devolução", "devoluções"],
            Urgency::OnTrack => ["sob encomenda em dia"; 2],
        }
    }
}

impl<'a> Ask<'a> {
    fn order(&self) -> &'a Order {
        match self {
            Ask::OnOrder(alert) => &alert.sale.order,
            Ask::Dispatch(alert) => &alert.order,
            Ask::Returning(order) => order,
        }
    }

    fn urgency(&self) -> Urgency {
        let due = match self {
            Ask::OnOrder(alert) => alert.due,
            Ask::Dispatch(alert) => Some(alert.due),
            Ask::Returning(_) => return Urgency::Returning,
        };
        match (self, due) {
            (_, Some(DispatchDue::Late)) => Urgency::Late,
            (Ask::OnOrder(alert), _) if asks_to_buy(&alert.sale) => Urgency::ToBuy,
            (_, Some(DispatchDue::Soon)) => Urgency::Soon,
            (_, None) => Urgency::OnTrack,
        }
    }
}

/// "12 atrasados · 2 a comprar · 1 devolução".
fn summary(asks: &[Ask]) -> String {
    counted(Urgency::ALL.map(|urgency| {
        let count = asks.iter().filter(|ask| ask.urgency() == urgency).count();
        (count, urgency.words())
    }))
}

/// Each sale on order with how close its Order is to its time, and the
/// other Orders to dispatch: one row per Order, the purchase first.
fn with_sales_on_order(
    sales: Vec<OnOrderSale>,
    mut dispatch: Vec<DispatchAlert>,
) -> (Vec<OnOrderAlert>, Vec<DispatchAlert>) {
    let on_order: Vec<OnOrderAlert> = sales
        .into_iter()
        .map(|sale| OnOrderAlert {
            due: dispatch
                .iter()
                .find(|alert| alert.order.id == sale.order.id)
                .map(|alert| alert.due),
            sale,
        })
        .collect();
    dispatch.retain(|alert| {
        !on_order
            .iter()
            .any(|found| found.sale.order.id == alert.order.id)
    });
    (on_order, dispatch)
}

pub struct OrderAlertsArea {
    alerts: OrderAlerts,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OpenOrders> for OrderAlertsArea {}

impl EventEmitter<BuyForSale> for OrderAlertsArea {}

impl OrderAlertsArea {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe_global::<OrderSyncs>(Self::refresh)];
        let mut area = Self {
            alerts: OrderAlerts::default(),
            reads: 0,
            loaded: false,
            error: None,
            _subscriptions: subscriptions,
        };
        area.refresh(cx);
        area
    }

    /// Whether its first read has landed.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// Whether nothing on a channel `context` shows asks for the owner.
    pub fn is_empty_in(&self, context: WorkContext) -> bool {
        self.alerts.asks(context).is_empty() && self.error.is_none()
    }

    /// How many Orders on a channel `context` shows ask for the owner.
    pub fn waiting_in(&self, context: WorkContext) -> usize {
        self.alerts
            .asks(context)
            .iter()
            .filter(|ask| ask.urgency() != Urgency::OnTrack)
            .count()
    }

    /// Reads the Orders again, as when the home screen comes into view.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(orders) = orders(cx) else {
            return;
        };
        self.reads += 1;
        let read = self.reads;
        let reading = cx
            .background_executor()
            .spawn(async move { OrderAlerts::read(&orders).await });
        cx.spawn(async move |this, cx| {
            let read_back = reading.await;
            let _ = this.update(cx, |this, cx| {
                if this.reads != read {
                    return;
                }
                this.loaded = true;
                match read_back {
                    Ok(alerts) => {
                        this.alerts = alerts;
                        this.error = None;
                    }
                    Err(error) => {
                        this.error = Some(error.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_ask(&self, index: usize, ask: Ask, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let order = ask.order();
        let ((tag, ink), detail, action) = match ask {
            Ask::OnOrder(OnOrderAlert { sale, due }) => (
                due.map_or(("Sob encomenda", t.accent_text), |due| due_tag(due, &t)),
                on_order_text(sale),
                asks_to_buy(sale).then(|| {
                    let sale = sale.clone();
                    Button::new(("buy-for-sale", index))
                        .label("Comprar para este pedido")
                        .primary()
                        .small()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            // The row under it opens the Order.
                            cx.stop_propagation();
                            cx.emit(BuyForSale(sale.clone()))
                        }))
                }),
            ),
            Ask::Dispatch(alert) => {
                let by = order
                    .sold
                    .shipment
                    .as_ref()
                    .and_then(|shipment| shipment.dispatch_by)
                    .map(catalog::day_and_time)
                    .unwrap_or_default();
                (due_tag(alert.due, &t), format!("despachar até {by}"), None)
            }
            Ask::Returning(order) => (
                ("Devolução", t.accent_text),
                format!(
                    "{} voltando; confirme quando chegar",
                    units_text(order.units_awaiting_return())
                ),
                None,
            ),
        };
        let id = SharedString::from(order.sold.id.clone());
        let row = h_flex()
            .gap_3()
            .items_center()
            .p_3()
            .framed(&t)
            .child(kit::tag(tag, ink, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .child(div().wrapped().font_medium().child(sold_text(order)))
                    .child(
                        div()
                            .text_color(t.text2)
                            .child(format!("Pedido {} · {detail}", order.sold.id)),
                    ),
            )
            .children(action)
            .child(table::chevron_cell(&t));
        table::opening_row(("order-ask", index), row, &t, move |_, window, cx| {
            destination::go(Destination::Order(id.clone()), window, cx)
        })
        .into_any_element()
    }
}

impl Render for OrderAlertsArea {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let context = preferences::work_context(cx);
        if self.is_empty_in(context) {
            return div().into_any_element();
        }
        let t = look(cx).tokens;
        let asks = self.alerts.asks(context);
        let rows: Vec<AnyElement> = asks
            .iter()
            .take(SHOWN)
            .enumerate()
            .map(|(index, ask)| self.render_ask(index, *ask, cx))
            .collect();
        let more = asks.len() - rows.len();
        let open = Button::new("open-orders")
            .label("Ver pedidos")
            .ghost()
            .small()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenOrders)));
        v_flex()
            .gap_2()
            .child(heading("Pedidos", summary(&asks), Some(open), cx))
            .when_some(self.error.clone(), |area, error| {
                area.child(kit::error_notice(error, cx))
            })
            .children(rows)
            .when(more > 0, |area| {
                area.child(div().text_sm().text_color(t.text2).child(format!(
                    "E mais {}.",
                    counted([(more, ["pedido", "pedidos"])])
                )))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use mascate_kernel::SalesChannelKind;

    use super::*;
    use crate::testing::{Store, sold_on_order};

    fn channels(asks: &[Ask]) -> Vec<SalesChannelKind> {
        asks.iter().map(|ask| ask.order().channel).collect()
    }

    #[test]
    fn an_order_sold_on_order_shows_once_with_its_purchase_and_how_close_it_is() {
        let close = sold_on_order(10);
        let far = sold_on_order(20);
        let other = sold_on_order(30).order;
        let dispatch = vec![
            DispatchAlert {
                order: close.order.clone(),
                due: DispatchDue::Late,
            },
            DispatchAlert {
                order: other.clone(),
                due: DispatchDue::Soon,
            },
        ];

        let (on_order, dispatch) = with_sales_on_order(vec![close.clone(), far.clone()], dispatch);

        assert_eq!(
            on_order,
            [
                OnOrderAlert {
                    sale: close,
                    due: Some(DispatchDue::Late)
                },
                OnOrderAlert {
                    sale: far,
                    due: None
                },
            ]
        );
        assert_eq!(dispatch.len(), 1);
        assert_eq!(dispatch[0].order, other);
    }

    #[test]
    fn hoje_starts_with_what_is_late_and_ends_with_what_is_on_track() {
        let on_order = |id, due, bought: bool| {
            let mut sale = sold_on_order(id);
            if bought {
                sale.missing = 0;
            }
            OnOrderAlert { sale, due }
        };
        let dispatch = |id, due| DispatchAlert {
            order: sold_on_order(id).order,
            due,
        };
        let alerts = OrderAlerts {
            on_order: vec![
                on_order(10, Some(DispatchDue::Late), false),
                on_order(20, None, true),
                on_order(30, None, false),
            ],
            dispatch: vec![
                dispatch(40, DispatchDue::Late),
                dispatch(50, DispatchDue::Soon),
            ],
            returning: vec![sold_on_order(60).order],
        };

        let asks = alerts.asks(WorkContext::All);

        let ids: Vec<&str> = asks
            .iter()
            .map(|ask| ask.order().sold.id.as_str())
            .collect();
        assert_eq!(ids, ["10", "40", "30", "50", "60", "20"]);
        assert_eq!(
            summary(&asks),
            "2 atrasados · 1 a comprar · 1 com prazo perto · 1 devolução · 1 sob encomenda em dia"
        );
    }

    #[test]
    fn hoje_in_a_channel_s_context_asks_only_for_that_channel_s_orders() {
        block_on(async {
            let store = Store::selling_and_promoting().await;

            let alerts = OrderAlerts::read(&store.orders).await.unwrap();

            assert_eq!(
                channels(&alerts.asks(WorkContext::All)),
                [SalesChannelKind::MercadoLivre, SalesChannelKind::Shopee]
            );
            assert_eq!(
                channels(&alerts.asks(WorkContext::MercadoLivre)),
                [SalesChannelKind::MercadoLivre]
            );
            assert_eq!(
                channels(&alerts.asks(WorkContext::Shopee)),
                [SalesChannelKind::Shopee]
            );
            for context in [WorkContext::Amazon, WorkContext::Hotmart] {
                assert!(alerts.asks(context).is_empty(), "{}", context.name());
            }
        });
    }
}
