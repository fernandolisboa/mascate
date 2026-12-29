//! Fees and Realized Margin (#22): what the Sales Channel billed for each
//! Order, read from its billing once the Order is billed and again when the
//! Order changes (ADR 0020), and the margin each sale left. The margin is
//! the price the buyer kept paid, minus the Fees, the tax and the cost the
//! units left the ledger with (ADR 0019): the same rule as the Estimated
//! Margin (`Margin::of`). Until the billing has the Order, its Fees are the
//! ones the Order itself reports and the margin is provisional. What
//! Product Ads cost (#27) comes from the caller, by listing and day, and is
//! split across the month's sales of each listing by value (ADR 0025).

use std::collections::BTreeMap;
use std::ops::Range;

use chrono::{Datelike, NaiveDate, TimeDelta};
use libsql::{Connection, TransactionBehavior, params};
use mascate_inventory::StockMovement;
use mascate_kernel::{
    Currency, CurrencyMismatch, Margin, Money, Percentage, PlatformError, RecordId,
    SalesChannelKind, Timestamp, channel_day, channel_day_start,
};
use mascate_platform::{Migration, StoredRow, stored};
use rust_decimal::Decimal;

use crate::freight::split_by_value;
use crate::{
    LineStock, OnSalesChannel, Order, OrderError, OrderLine, OrderStatus, Orders, ShipmentStatus,
};

pub(crate) const ADD_FEES: Migration = Migration {
    version: 8,
    name: "add the Fees of each Order",
    risky: false,
    sql: "ALTER TABLE commerce_orders ADD COLUMN refunded TEXT;
    ALTER TABLE commerce_orders ADD COLUMN shipment_seller_cost TEXT;
    ALTER TABLE commerce_orders ADD COLUMN fees_checked_at TEXT;
    CREATE TABLE commerce_order_fees (
        id           TEXT PRIMARY KEY,
        order_id     TEXT NOT NULL REFERENCES commerce_orders (id),
        ml_charge_id TEXT NOT NULL,
        kind         TEXT NOT NULL,
        description  TEXT NOT NULL,
        amount       TEXT NOT NULL,
        currency     TEXT NOT NULL,
        created_at   TEXT NOT NULL,
        updated_at   TEXT NOT NULL,
        deleted_at   TEXT
    );
    CREATE UNIQUE INDEX commerce_order_fees_by_charge
        ON commerce_order_fees (order_id, ml_charge_id)
        WHERE deleted_at IS NULL;",
};

/// The channel bills an Order some time after the sale; an Order it has
/// not billed yet is asked about again after this long.
const UNBILLED_RETRY_HOURS: i64 = 6;

/// Past this long after the sale, an Order the channel never billed stops
/// being asked about, and its margin stays provisional.
const UNBILLED_GIVE_UP_DAYS: i64 = 60;

/// What a Fee pays for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FeeKind {
    /// The channel's fee for the sale.
    SaleFee,
    /// What the channel charges the owner to ship.
    Shipping,
    /// Anything else the channel bills on the sale.
    Other,
    /// The sale's share of what Product Ads cost its listing that month.
    Ads,
}

impl FeeKind {
    const ALL: [FeeKind; 4] = [
        FeeKind::SaleFee,
        FeeKind::Shipping,
        FeeKind::Other,
        FeeKind::Ads,
    ];

    fn code(self) -> &'static str {
        match self {
            FeeKind::SaleFee => "sale_fee",
            FeeKind::Shipping => "shipping",
            FeeKind::Other => "other",
            FeeKind::Ads => "ads",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }
}

/// One charge the channel billed on an Order, or gave back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelFee {
    /// The channel's id of the charge: what keeps it from counting twice.
    pub id: String,
    pub kind: FeeKind,
    /// The channel's own words for it.
    pub description: String,
    /// Negative for a charge the channel gave back, as on a cancellation.
    pub amount: Money,
}

/// The charges the channel billed on one Order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BilledOrder {
    /// The channel's id of the Order.
    pub order: String,
    pub fees: Vec<ChannelFee>,
}

/// The billing of one of the owner's Sales Channels, as a Platform's
/// adapter reports it. Calls block on the network, so they run off the UI
/// thread.
pub trait ChannelBilling: OnSalesChannel + Send + Sync {
    /// What the channel billed on each of `orders` (the channel's ids). An
    /// Order the channel has not billed yet is left out, or comes without
    /// charges.
    fn billed_fees(&self, orders: &[String]) -> Result<Vec<BilledOrder>, PlatformError>;
}

/// What Product Ads cost on one listing in one day of the Sales Channel,
/// as the caller read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdCost {
    pub channel: SalesChannelKind,
    /// The channel's id of the listing.
    pub listing: String,
    pub day: NaiveDate,
    pub cost: Money,
}

/// A Fee that came out of a sale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fee {
    pub kind: FeeKind,
    /// The channel's words for a billed Fee; `None` for one the Order
    /// itself reports, before the billing has it.
    pub description: Option<String>,
    pub amount: Money,
}

/// What asking the channel's billing did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FeeImport {
    /// Orders asked about.
    pub asked: usize,
    /// Orders the channel had billed.
    pub billed: usize,
}

/// What a sale left: the price the buyer kept paid, minus the Fees, the
/// tax and the cost of the units that did not come back to the shelf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealizedMargin {
    /// The items' price less what went back to the buyer; nothing for a
    /// cancelled Order.
    pub revenue: Money,
    pub fees: Vec<Fee>,
    pub tax: Money,
    /// What the units cost when they left the stock, less those back on
    /// the shelf; `None` when some never left the ledger (sold before the
    /// first Order Sync, still to leave, or shipped by the Supplier).
    pub cost: Option<Money>,
    /// `None` without the cost.
    pub margin: Option<Margin>,
    /// The channel has not billed the Order yet: the Fees are the ones the
    /// Order reports, and may still change.
    pub provisional: bool,
}

impl RealizedMargin {
    /// Whether the sale goes into a margin summed over several: it has a
    /// cost and left money somewhere.
    fn counts(&self) -> bool {
        self.cost.is_some_and(|cost| {
            !Margin::nothing_at_stake(&[self.revenue, self.fees_total(), self.tax, cost])
        })
    }

    /// Every Fee together.
    pub fn fees_total(&self) -> Money {
        self.sum_fees(|_| true)
    }

    /// The Fees the channel charges: every one but Product Ads.
    pub fn channel_fees(&self) -> Money {
        self.sum_fees(|fee| fee.kind != FeeKind::Ads)
    }

    /// The Fees of one kind together.
    pub fn fees_of(&self, kind: FeeKind) -> Money {
        self.sum_fees(|fee| fee.kind == kind)
    }

    fn sum_fees(&self, keep: impl Fn(&Fee) -> bool) -> Money {
        let currency = self.revenue.currency();
        Money::new(
            self.fees
                .iter()
                .filter(|fee| keep(fee))
                .map(|fee| fee.amount.amount())
                .sum(),
            currency,
        )
    }
}

/// One line of a sale with its share of what the Order left: the revenue,
/// Fees and tax split by the line's value, and the cost its own units left
/// the stock with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineMargin {
    /// The channel's id of the listing sold.
    pub item: String,
    /// The channel's id of the variation sold, when the listing has them.
    pub variation: Option<String>,
    pub units: u32,
    pub revenue: Money,
    /// Every Fee, Product Ads included.
    pub fees: Money,
    pub tax: Money,
    /// `None` when its units never left the ledger.
    pub cost: Option<Money>,
}

/// An Order with what it left, in all and line by line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sale {
    pub order: Order,
    pub margin: RealizedMargin,
    /// The Order's lines in its order; they add up to `margin`.
    pub lines: Vec<LineMargin>,
}

/// The sales of a period, and what Product Ads cost in it that no sale
/// took: a listing's ads in a month it sold nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalesPeriod {
    pub sales: Vec<Sale>,
    pub unplaced_ads: Vec<AdCost>,
}

impl SalesPeriod {
    /// The same period on one Sales Channel only: its sales and the Product
    /// Ads on it that no sale took.
    pub fn on(&self, channel: SalesChannelKind) -> Self {
        Self {
            sales: self
                .sales
                .iter()
                .filter(|sale| sale.order.channel == channel)
                .cloned()
                .collect(),
            unplaced_ads: self
                .unplaced_ads
                .iter()
                .filter(|ad| ad.channel == channel)
                .cloned()
                .collect(),
        }
    }
}

/// Several sales together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalesSummary {
    pub orders: usize,
    pub revenue: Money,
    /// What the channel charged: the Fees but Product Ads.
    pub fees: Money,
    /// What Product Ads cost: the sales' shares and what no sale took.
    pub ads: Money,
    /// What Product Ads cost that no sale took.
    pub unplaced_ads: Money,
    pub tax: Money,
    /// The cost of the sales that have one.
    pub cost: Money,
    /// The margin of the sales that have a cost and left money somewhere,
    /// less the Product Ads no sale took. `None` with neither, and while no
    /// such sale has a cost: the ads alone would pass for a loss.
    pub margin: Option<Margin>,
    /// Sales whose Fees the channel has not billed yet.
    pub provisional: usize,
    /// Sales left out of the margin for want of a cost.
    pub without_cost: usize,
}

impl SalesSummary {
    pub fn of(period: &SalesPeriod, currency: Currency) -> Result<Self, CurrencyMismatch> {
        let sales = &period.sales;
        let total = |pick: &dyn Fn(&RealizedMargin) -> Money, sales: &[&Sale]| {
            Money::sum(currency, sales.iter().map(|sale| pick(&sale.margin)))
        };
        let all: Vec<&Sale> = sales.iter().collect();
        let costed: Vec<&Sale> = sales.iter().filter(|sale| sale.margin.counts()).collect();
        let unplaced_ads = Money::sum(currency, period.unplaced_ads.iter().map(|ad| ad.cost))?;
        let without_cost = sales
            .iter()
            .filter(|sale| sale.margin.cost.is_none())
            .count();
        let only_ads = costed.is_empty();
        let margin = if only_ads && (without_cost > 0 || unplaced_ads.amount().is_zero()) {
            None
        } else {
            Some(Margin::of(
                total(&|m| m.revenue, &costed)?,
                &[
                    total(&RealizedMargin::fees_total, &costed)?,
                    total(&|m| m.tax, &costed)?,
                    total(&|m| m.cost.unwrap_or(Money::zero(currency)), &costed)?,
                    unplaced_ads,
                ],
            )?)
        };
        Ok(Self {
            orders: sales.len(),
            revenue: total(&|m| m.revenue, &all)?,
            fees: total(&RealizedMargin::channel_fees, &all)?,
            ads: total(&|m| m.fees_of(FeeKind::Ads), &all)?.checked_add(unplaced_ads)?,
            unplaced_ads,
            tax: total(&|m| m.tax, &all)?,
            cost: total(&|m| m.cost.unwrap_or(Money::zero(currency)), &costed)?,
            margin,
            provisional: sales.iter().filter(|sale| sale.margin.provisional).count(),
            without_cost,
        })
    }

    /// There is no margin to show because of the sales without a cost,
    /// not because nothing was sold.
    pub fn margin_lacks_cost(&self) -> bool {
        self.margin.is_none() && self.without_cost > 0
    }

    /// The period's sales summed up channel by channel, for each channel
    /// that sold in it. The Product Ads no sale took stay out: they show in
    /// the period's own summary only.
    pub fn by_channel(
        period: &SalesPeriod,
        currency: Currency,
    ) -> Result<Vec<(SalesChannelKind, Self)>, CurrencyMismatch> {
        let mut by_channel: BTreeMap<SalesChannelKind, Vec<Sale>> = BTreeMap::new();
        for sale in &period.sales {
            by_channel
                .entry(sale.order.channel)
                .or_default()
                .push(sale.clone());
        }
        by_channel
            .into_iter()
            .map(|(channel, sales)| {
                let of_channel = SalesPeriod {
                    sales,
                    unplaced_ads: Vec::new(),
                };
                Ok((channel, Self::of(&of_channel, currency)?))
            })
            .collect()
    }
}

/// An Order's state as the billing import reads it.
struct FeeState {
    id: RecordId,
    channel_id: String,
    /// As stored, to write over only if no Sync changed it meanwhile.
    checked_text: Option<String>,
    checked_at: Option<Timestamp>,
    billed: bool,
    cancelled_before_shipping: bool,
    ordered_at: Timestamp,
}

impl FeeState {
    fn due(&self, now: Timestamp) -> bool {
        if self.cancelled_before_shipping && !self.billed {
            // Nothing was billed, or it all came back: nothing to ask.
            return false;
        }
        let Some(checked) = self.checked_at else {
            return true;
        };
        !self.billed
            && checked <= now - TimeDelta::hours(UNBILLED_RETRY_HOURS)
            && self.ordered_at >= now - TimeDelta::days(UNBILLED_GIVE_UP_DAYS)
    }
}

impl Orders {
    /// Asks the channel's billing for the Fees of each Order not asked
    /// about since it last changed, and of each Order not billed yet, every
    /// few hours for its first 60 days, and keeps them by the channel's id
    /// of each charge: asking again changes nothing. An Order cancelled
    /// before it shipped, and never billed, is not asked about. Only the
    /// Orders of the billing's own channel are asked about.
    pub async fn import_fees(&self, billing: &dyn ChannelBilling) -> Result<FeeImport, OrderError> {
        let now = self.clock.now();
        let due: Vec<FeeState> = fee_states(self.database.connection(), billing.sales_channel())
            .await?
            .into_iter()
            .filter(|state| state.due(now))
            .collect();
        if due.is_empty() {
            return Ok(FeeImport::default());
        }
        let asked: Vec<String> = due.iter().map(|state| state.channel_id.clone()).collect();
        let mut billed: BTreeMap<String, Vec<ChannelFee>> = BTreeMap::new();
        for found in billing.billed_fees(&asked)? {
            billed.entry(found.order).or_default().extend(found.fees);
        }

        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut report = FeeImport {
            asked: due.len(),
            billed: 0,
        };
        for state in &due {
            if let Some(fees) = billed
                .remove(&state.channel_id)
                .filter(|fees| !fees.is_empty())
            {
                self.write_fees(&transaction, state.id, &fees, now).await?;
                report.billed += 1;
            }
            // Only if no Order Sync changed the Order meanwhile: a change
            // asks again.
            transaction
                .execute(
                    "UPDATE commerce_orders SET fees_checked_at = ?1
                     WHERE id = ?2 AND COALESCE(fees_checked_at, '') = COALESCE(?3, '')",
                    params![
                        stored(now),
                        state.id.to_string(),
                        state.checked_text.clone()
                    ],
                )
                .await?;
        }
        transaction.commit().await?;
        Ok(report)
    }

    /// The Orders sold within `sold`, newest first, each with its Realized
    /// Margin at the tax rate `tax`, and the `ads` (what Product Ads cost,
    /// by listing and day) of the days within `sold` that no sale took.
    /// Each listing's Ads in a month of the channel are split across the
    /// listing's sales on that channel that month that were not cancelled,
    /// by their value, whatever `sold` is; a month without such a sale
    /// keeps its Ads apart.
    pub async fn sales(
        &self,
        tax: Percentage,
        sold: Range<Timestamp>,
        ads: &[AdCost],
    ) -> Result<SalesPeriod, OrderError> {
        let orders = self.orders().await?;
        let mut billed = read_fees(self.database.connection()).await?;
        let exits: Vec<RecordId> = orders
            .iter()
            .flat_map(|order| &order.lines)
            .filter_map(|line| match line.stock {
                LineStock::Taken { movement, .. } => Some(movement),
                _ => None,
            })
            .collect();
        let exits: BTreeMap<RecordId, StockMovement> = self
            .inventory
            .movements(&exits)
            .await?
            .into_iter()
            .map(|movement| (movement.id, movement))
            .collect();
        let shipping = shipping_shares(&orders);
        let (placed, unplaced_ads) = place_ads(&orders, ads)?;
        let sales = orders
            .into_iter()
            .filter(|order| sold.contains(&order.sold.ordered_at))
            .map(|order| {
                let costs = line_costs(&order, &exits);
                let mut margin = realized_margin(
                    &order,
                    billed.remove(&order.id),
                    shipping.get(&order.id).copied(),
                    &costs,
                    tax,
                )?;
                if let Some(&share) = placed.get(&order.id) {
                    margin.take_ads(share)?;
                }
                let lines = line_margins(&order, &margin, costs)?;
                Ok(Sale {
                    order,
                    margin,
                    lines,
                })
            })
            .collect::<Result<_, OrderError>>()?;
        Ok(SalesPeriod {
            sales,
            unplaced_ads: unplaced_ads
                .into_iter()
                .filter(|ad| sold.contains(&channel_day_start(ad.day)))
                .collect(),
        })
    }

    /// Writes the channel's charges over an Order's: each by its id, and
    /// those the channel no longer reports gone.
    async fn write_fees(
        &self,
        on: &Connection,
        order: RecordId,
        fees: &[ChannelFee],
        now: Timestamp,
    ) -> Result<(), OrderError> {
        for fee in fees {
            on.execute(
                "INSERT INTO commerce_order_fees
                     (id, order_id, channel_charge_id, kind, description, amount, currency,
                      created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
                 ON CONFLICT (order_id, channel_charge_id) WHERE deleted_at IS NULL
                 DO UPDATE SET kind = excluded.kind, description = excluded.description,
                     amount = excluded.amount, currency = excluded.currency,
                     updated_at = excluded.updated_at",
                params![
                    self.ids.next_id().to_string(),
                    order.to_string(),
                    fee.id.clone(),
                    fee.kind.code(),
                    fee.description.clone(),
                    fee.amount.amount().to_string(),
                    fee.amount.currency().code(),
                    stored(now)
                ],
            )
            .await?;
        }
        on.execute(
            "UPDATE commerce_order_fees SET deleted_at = ?1, updated_at = ?1
             WHERE order_id = ?2 AND deleted_at IS NULL AND updated_at < ?1",
            params![stored(now), order.to_string()],
        )
        .await?;
        Ok(())
    }
}

/// What each of `channel`'s Orders' lines, status and billing say to the
/// billing import.
async fn fee_states(
    on: &Connection,
    channel: SalesChannelKind,
) -> Result<Vec<FeeState>, OrderError> {
    let mut rows = on
        .query(
            "SELECT ord.id, ord.channel_order_id, ord.fees_checked_at, ord.status,
                 ord.shipment_status, ord.ordered_at,
                 EXISTS (SELECT 1 FROM commerce_order_fees fee
                         WHERE fee.order_id = ord.id AND fee.deleted_at IS NULL)
             FROM commerce_orders ord
             WHERE ord.deleted_at IS NULL AND ord.sales_channel = ?1
             ORDER BY ord.ordered_at, ord.id",
            params![channel.code()],
        )
        .await?;
    let mut states = Vec::new();
    while let Some(row) = rows.next().await? {
        let cancelled = row.get::<String>(3)? == OrderStatus::Cancelled.code();
        let shipped = match row.get::<Option<String>>(4)? {
            Some(code) => ShipmentStatus::from_code(&code)
                .ok_or(OrderError::Unreadable(code))?
                .left_the_owner(),
            None => false,
        };
        states.push(FeeState {
            id: row.id_at(0)?,
            channel_id: row.get(1)?,
            checked_text: row.get(2)?,
            checked_at: row.optional_time_at(2)?,
            cancelled_before_shipping: cancelled && !shipped,
            ordered_at: row.time_at(5)?,
            billed: row.get::<i64>(6)? != 0,
        });
    }
    Ok(states)
}

/// The billed Fees of every Order, by Order.
async fn read_fees(on: &Connection) -> Result<BTreeMap<RecordId, Vec<Fee>>, OrderError> {
    let mut rows = on
        .query(
            "SELECT order_id, kind, description, amount, currency FROM commerce_order_fees
             WHERE deleted_at IS NULL ORDER BY order_id, channel_charge_id",
            (),
        )
        .await?;
    let mut fees: BTreeMap<RecordId, Vec<Fee>> = BTreeMap::new();
    while let Some(row) = rows.next().await? {
        let kind: String = row.get(1)?;
        fees.entry(row.id_at(0)?).or_default().push(Fee {
            kind: FeeKind::from_code(&kind).ok_or(OrderError::Unreadable(kind))?,
            description: Some(row.get(2)?),
            amount: Money::new(row.decimal_at(3)?, row.currency_at(4)?),
        });
    }
    Ok(fees)
}

/// What each Order pays of the shipment it ships in: all of it, or, for
/// Orders bought together in one shipment, a share by the items' value.
fn shipping_shares(orders: &[Order]) -> BTreeMap<RecordId, Money> {
    let mut by_shipment: BTreeMap<&str, (Money, Vec<&Order>)> = BTreeMap::new();
    for order in orders {
        let Some(shipment) = &order.sold.shipment else {
            continue;
        };
        let Some(cost) = shipment.seller_cost else {
            continue;
        };
        by_shipment
            .entry(shipment.id.as_str())
            .or_insert((cost, Vec::new()))
            .1
            .push(order);
    }
    let mut shares = BTreeMap::new();
    for (cost, sharing) in by_shipment.into_values() {
        let values: Vec<Decimal> = sharing
            .iter()
            .map(|order| order.sold.total.amount())
            .collect();
        for (order, share) in sharing.iter().zip(split_by_value(cost, &values)) {
            shares.insert(order.id, share);
        }
    }
    shares
}

/// A listing of a Sales Channel in a month of the channel.
type ListingMonth<'a> = (SalesChannelKind, &'a str, i32, u32);

fn month_of(day: NaiveDate) -> (i32, u32) {
    (day.year(), day.month())
}

/// Each Order's share of `ads`: a listing's Ads in a month of the channel,
/// split across the lines that sold it on that channel that month, in
/// Orders not cancelled, by their value. The Ads of a listing and month without such
/// a line are left over, day by day.
fn place_ads(
    orders: &[Order],
    ads: &[AdCost],
) -> Result<(BTreeMap<RecordId, Money>, Vec<AdCost>), CurrencyMismatch> {
    let mut spent: BTreeMap<ListingMonth, Vec<&AdCost>> = BTreeMap::new();
    for ad in ads {
        let (year, month) = month_of(ad.day);
        spent
            .entry((ad.channel, ad.listing.as_str(), year, month))
            .or_default()
            .push(ad);
    }
    let mut sold: BTreeMap<ListingMonth, Vec<(RecordId, Decimal)>> = BTreeMap::new();
    for order in orders {
        if order.sold.status == OrderStatus::Cancelled {
            continue;
        }
        let (year, month) = month_of(channel_day(order.sold.ordered_at));
        for line in &order.lines {
            sold.entry((order.channel, line.sold.item.as_str(), year, month))
                .or_default()
                .push((
                    order.id,
                    line.sold.unit_price.amount() * Decimal::from(line.sold.quantity),
                ));
        }
    }
    let mut placed: BTreeMap<RecordId, Money> = BTreeMap::new();
    let mut unplaced = Vec::new();
    for (key, days) in spent {
        let Some(lines) = sold.get(&key) else {
            unplaced.extend(days.into_iter().cloned());
            continue;
        };
        let currency = days[0].cost.currency();
        let cost = Money::sum(currency, days.iter().map(|ad| ad.cost))?;
        let values: Vec<Decimal> = lines.iter().map(|(_, value)| *value).collect();
        for ((order, _), share) in lines.iter().zip(split_by_value(cost, &values)) {
            let taken = match placed.get(order) {
                Some(&earlier) => earlier.checked_add(share)?,
                None => share,
            };
            placed.insert(*order, taken);
        }
    }
    Ok((placed, unplaced))
}

impl RealizedMargin {
    /// Takes the sale's `share` of Product Ads as a Fee, out of the margin.
    fn take_ads(&mut self, share: Money) -> Result<(), CurrencyMismatch> {
        if share.amount().is_zero() {
            return Ok(());
        }
        self.fees.push(Fee {
            kind: FeeKind::Ads,
            description: None,
            amount: share,
        });
        if let Some(cost) = self.cost {
            self.margin = Some(Margin::of(
                self.revenue,
                &[self.fees_total(), self.tax, cost],
            )?);
        }
        Ok(())
    }
}

/// What each line's units cost when they left the stock, in the Order's
/// line order.
fn line_costs(order: &Order, exits: &BTreeMap<RecordId, StockMovement>) -> Vec<Option<Money>> {
    let cancelled = order.sold.status == OrderStatus::Cancelled;
    order
        .lines
        .iter()
        .map(|line| line_cost(line, cancelled, exits))
        .collect()
}

/// Each line's share of `margin`: the revenue, Fees and tax split by the
/// lines' value, the last line taking what the split leaves so the shares
/// add up exactly; the cost each line's own.
fn line_margins(
    order: &Order,
    margin: &RealizedMargin,
    costs: Vec<Option<Money>>,
) -> Result<Vec<LineMargin>, CurrencyMismatch> {
    let values: Vec<Decimal> = order
        .lines
        .iter()
        .map(|line| line.sold.unit_price.amount() * Decimal::from(line.sold.quantity))
        .collect();
    let revenue = split_exactly(margin.revenue, &values)?;
    let fees = split_exactly(margin.fees_total(), &values)?;
    let tax = split_exactly(margin.tax, &values)?;
    Ok(order
        .lines
        .iter()
        .zip(costs)
        .enumerate()
        .map(|(at, (line, cost))| LineMargin {
            item: line.sold.item.clone(),
            variation: line.sold.variation.clone(),
            units: line.sold.quantity,
            revenue: revenue[at],
            fees: fees[at],
            tax: tax[at],
            cost,
        })
        .collect())
}

/// `amount` in shares proportional to `values` (equal ones when they add up
/// to nothing), at full precision; the last share is what the others leave.
fn split_exactly(amount: Money, values: &[Decimal]) -> Result<Vec<Money>, CurrencyMismatch> {
    let total: Decimal = values.iter().sum();
    let mut shares: Vec<Money> = values
        .iter()
        .map(|value| {
            let share = if total.is_zero() {
                amount.amount() / Decimal::from(values.len())
            } else {
                amount.amount() * value / total
            };
            Money::new(share, amount.currency())
        })
        .collect();
    if let Some((last, others)) = shares.split_last_mut() {
        let taken = Money::sum(amount.currency(), others.iter().copied())?;
        *last = amount.checked_sub(taken)?;
    }
    Ok(shares)
}

/// The Realized Margin of `order`, from its `billed` Fees when the channel
/// has billed it, otherwise from what it reports; its `shipping` share; and
/// the `costs` its lines left the ledger with.
fn realized_margin(
    order: &Order,
    billed: Option<Vec<Fee>>,
    shipping: Option<Money>,
    costs: &[Option<Money>],
    tax: Percentage,
) -> Result<RealizedMargin, OrderError> {
    let sold = &order.sold;
    let currency = sold.total.currency();
    let cancelled = sold.status == OrderStatus::Cancelled;
    let revenue = if cancelled {
        Money::zero(currency)
    } else {
        let refunded = sold.refunded.unwrap_or(Money::zero(currency));
        let refunded = Money::new(refunded.amount().min(sold.total.amount()), currency);
        sold.total.checked_sub(refunded)?
    };
    let shipped = sold
        .shipment
        .as_ref()
        .is_some_and(|shipment| shipment.status.left_the_owner());
    // Cancelled before it shipped, nothing is left to bill.
    let provisional = billed.is_none() && !(cancelled && !shipped);
    let fees = match billed {
        Some(fees) => fees,
        None => reported_fees(order, shipped, shipping)?,
    };
    let tax = tax.of(revenue);
    let cost = costs
        .iter()
        .copied()
        .collect::<Option<Vec<Money>>>()
        .map(|costs| Money::sum(currency, costs))
        .transpose()?;
    let margin = match cost {
        Some(cost) => {
            let fees_total = Money::sum(currency, fees.iter().map(|fee| fee.amount))?;
            Some(Margin::of(revenue, &[fees_total, tax, cost])?)
        }
        None => None,
    };
    Ok(RealizedMargin {
        revenue,
        fees,
        tax,
        cost,
        margin,
        provisional,
    })
}

/// The Fees an Order reports before the channel bills it: the sale fee of
/// each unit, which a cancellation gives back, and the Order's share of
/// what its shipment costs, once the units left the owner or it was not
/// cancelled.
fn reported_fees(
    order: &Order,
    shipped: bool,
    shipping: Option<Money>,
) -> Result<Vec<Fee>, OrderError> {
    let sold = &order.sold;
    let currency = sold.total.currency();
    let cancelled = sold.status == OrderStatus::Cancelled;
    let mut fees = Vec::new();
    if !cancelled {
        let sale_fee = Money::sum(
            currency,
            order.lines.iter().filter_map(|line| {
                line.sold
                    .sale_fee
                    .map(|fee| fee.times(Decimal::from(line.sold.quantity)))
            }),
        )?;
        fees.push(Fee {
            kind: FeeKind::SaleFee,
            description: None,
            amount: sale_fee,
        });
    }
    if let Some(shipping) = shipping.filter(|_| !cancelled || shipped) {
        fees.push(Fee {
            kind: FeeKind::Shipping,
            description: None,
            amount: shipping,
        });
    }
    Ok(fees)
}

/// What a line's units cost when they left the stock, less those back on
/// the shelf: the units that came back unfit to sell stay a cost. Nothing
/// for a cancelled Order whose units never left; `None` for units that
/// never left the ledger otherwise.
fn line_cost(
    line: &OrderLine,
    cancelled: bool,
    exits: &BTreeMap<RecordId, StockMovement>,
) -> Option<Money> {
    match line.stock {
        LineStock::Taken { movement, .. } => {
            let exit = exits.get(&movement)?;
            let left = exit.quantity.unsigned_abs();
            if left == 0 {
                return None;
            }
            let kept = left.saturating_sub(u64::from(line.back.restocked));
            Some(Money::new(
                -exit.cost.amount() * Decimal::from(kept) / Decimal::from(left),
                exit.cost.currency(),
            ))
        }
        _ if cancelled => Some(Money::zero(line.sold.unit_price.currency())),
        _ => None,
    }
}
