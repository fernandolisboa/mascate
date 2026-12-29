//! The situations Pedidos filters by, and what an Order is found by.

use mascate_commerce::{LineStock, OnOrderSale, Order, OrderStatus, ShipmentStatus, StockShort};
use mascate_kernel::{RecordId, Timestamp};

use super::{OrdersScreen, asks_to_buy};
use crate::list_filter::{Findable, Sifted, Situation};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderSituation {
    /// What Hoje asks for: late or close to its time, to buy for, or
    /// coming back.
    AsksForAction,
    ToDispatch,
    /// Its units could not be taken from the stock.
    NotTaken,
    AwaitingPayment,
    Shipped,
    Delivered,
    NotDelivered,
    Cancelled,
}

impl Situation for OrderSituation {
    const ALL: &'static [Self] = &[
        OrderSituation::AsksForAction,
        OrderSituation::ToDispatch,
        OrderSituation::NotTaken,
        OrderSituation::AwaitingPayment,
        OrderSituation::Shipped,
        OrderSituation::Delivered,
        OrderSituation::NotDelivered,
        OrderSituation::Cancelled,
    ];

    fn name(self) -> &'static str {
        match self {
            OrderSituation::AsksForAction => "Pedem ação",
            OrderSituation::ToDispatch => "A despachar",
            OrderSituation::NotTaken => "Sem baixa no estoque",
            OrderSituation::AwaitingPayment => "Aguardando pagamento",
            OrderSituation::Shipped => "Enviados",
            OrderSituation::Delivered => "Entregues",
            OrderSituation::NotDelivered => "Não entregues",
            OrderSituation::Cancelled => "Cancelados",
        }
    }
}

/// What the owner looks an Order up by: its number or its cart's, what was
/// sold and who bought it.
pub(crate) fn findable(order: &Order) -> Findable {
    let sold = &order.sold;
    let buyer = sold.buyer.as_ref();
    let receiver = buyer.and_then(|buyer| buyer.receiver.as_ref());
    let lines = order.lines.iter().flat_map(|line| {
        [
            Some(line.sold.title.as_str()),
            line.sold.variation_name.as_deref(),
        ]
    });
    Findable::by(
        [
            Some(sold.id.as_str()),
            sold.pack.as_deref(),
            buyer.and_then(|buyer| buyer.nickname.as_deref()),
            receiver.map(|receiver| receiver.name.as_str()),
        ]
        .into_iter()
        .chain(lines)
        .flatten(),
    )
}

/// Whether `order` is in `situation`; `to_buy` are the Orders with a sale
/// on order still to buy and `soon` whether this one is late or close to
/// its time.
fn is(order: &Order, situation: OrderSituation, to_buy: &[RecordId], soon: bool) -> bool {
    let status = order.sold.status;
    let shipment = order
        .sold
        .shipment
        .as_ref()
        .filter(|_| status != OrderStatus::Cancelled)
        .map(|shipment| shipment.status);
    match situation {
        OrderSituation::AsksForAction => {
            soon || order.units_awaiting_return() > 0 || to_buy.contains(&order.id)
        }
        OrderSituation::ToDispatch => shipment.is_some_and(ShipmentStatus::awaits_dispatch),
        OrderSituation::NotTaken => order.lines.iter().any(
            |line| matches!(line.stock, LineStock::Short(short) if short != StockShort::OnOrder),
        ),
        OrderSituation::AwaitingPayment => status == OrderStatus::AwaitingPayment,
        OrderSituation::Shipped => shipment == Some(ShipmentStatus::Shipped),
        OrderSituation::Delivered => shipment == Some(ShipmentStatus::Delivered),
        OrderSituation::NotDelivered => shipment == Some(ShipmentStatus::NotDelivered),
        OrderSituation::Cancelled => status == OrderStatus::Cancelled,
    }
}

impl OrdersScreen {
    /// The Orders among `among` the owner's search and filter leave.
    pub(super) fn sift(&self, among: Vec<usize>, now: Timestamp) -> Sifted<OrderSituation> {
        let to_buy: Vec<RecordId> = self
            .on_order
            .iter()
            .filter(|sale| asks_to_buy(sale))
            .map(|sale: &OnOrderSale| sale.order.id)
            .collect();
        let warning = self.settings.dispatch_warning();
        self.filter.sift(among, &self.findable, |at, situation| {
            let order = &self.orders[at];
            let soon = order.dispatch_due(now, warning).is_some();
            is(order, situation, &to_buy, soon)
        })
    }
}

#[cfg(test)]
mod tests {
    use mascate_commerce::Buyer;

    use super::*;
    use crate::testing::sold_on_order;

    /// An Order paid and to dispatch, its unit taken from the stock.
    fn to_dispatch() -> Order {
        let mut order = sold_on_order(10).order;
        order.lines[0].stock = LineStock::BeforeFirstSync;
        order
    }

    fn situations(order: &Order, to_buy: &[RecordId], soon: bool) -> Vec<OrderSituation> {
        OrderSituation::ALL
            .iter()
            .copied()
            .filter(|situation| is(order, *situation, to_buy, soon))
            .collect()
    }

    #[test]
    fn an_order_to_dispatch_asks_for_action_once_its_time_is_close() {
        use OrderSituation::*;
        let order = to_dispatch();

        assert_eq!(situations(&order, &[], false), [ToDispatch]);
        assert_eq!(situations(&order, &[], true), [AsksForAction, ToDispatch]);
    }

    #[test]
    fn a_sale_to_buy_and_a_return_ask_for_action() {
        let asks = |order: &Order, to_buy: &[RecordId]| {
            situations(order, to_buy, false).contains(&OrderSituation::AsksForAction)
        };
        let on_order = sold_on_order(10).order;
        let mut returning = to_dispatch();
        returning.lines[0].back.awaiting = 1;

        assert!(asks(&on_order, &[on_order.id]));
        // Bought already, it only waits for the units.
        assert!(!asks(&on_order, &[]));
        assert!(asks(&returning, &[]));
        assert!(!asks(&to_dispatch(), &[]));
    }

    #[test]
    fn an_order_whose_units_were_not_taken_is_found_by_that() {
        use OrderSituation::*;
        let mut unlinked = to_dispatch();
        unlinked.lines[0].stock = LineStock::Short(StockShort::NoProduct);

        assert_eq!(situations(&unlinked, &[], false), [ToDispatch, NotTaken]);
        // On order, the units come with their purchase.
        assert_eq!(
            situations(&sold_on_order(10).order, &[], false),
            [ToDispatch]
        );
    }

    #[test]
    fn a_cancelled_order_is_only_that_whatever_its_shipment_says() {
        let mut order = to_dispatch();
        order.sold.status = OrderStatus::Cancelled;

        assert_eq!(situations(&order, &[], false), [OrderSituation::Cancelled]);
    }

    #[test]
    fn an_order_is_found_by_its_number_what_was_sold_and_who_bought_it() {
        let mut order = to_dispatch();
        order.sold.pack = Some("PACK-77".into());
        order.sold.buyer = Some(Buyer {
            nickname: Some("ANA_SOUZA".into()),
            receiver: None,
        });

        assert_eq!(
            findable(&order),
            Findable::by(["10", "PACK-77", "ANA_SOUZA", "Fone Bluetooth"])
        );
    }
}
