//! The sales of the period in Vendas: a table with each sale's margin, the
//! search and the situations over it. A click on a sale opens its margin
//! Fee by Fee.

use gpui_kit::component::{StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, div, px};
use mascate_commerce::{FeeKind, OrderStatus, Sale};
use mascate_kernel::RecordId;

use super::{
    LEAST_SALE, SalesScreen, cost_text, margin_detail, margin_ink, margin_tag, margin_text,
};
use crate::appearance::look;
use crate::catalog;
use crate::destination::{self, Destination};
use crate::keyboard;
use crate::kit;
use crate::list_filter::{Findable, Situation};
use crate::orders::{self, sold_text};
use crate::parts::Place;
use crate::table::scaled;
use crate::table::{margin_cell, money_cell, row_name, table_heading, table_row, with_figures};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaleSituation {
    /// Sold for less than it cost.
    AtALoss,
    Provisional,
    WithoutCost,
    Cancelled,
}

impl Situation for SaleSituation {
    const ALL: &'static [Self] = &[
        SaleSituation::AtALoss,
        SaleSituation::Provisional,
        SaleSituation::WithoutCost,
        SaleSituation::Cancelled,
    ];

    fn name(self) -> &'static str {
        match self {
            SaleSituation::AtALoss => "Com prejuízo",
            SaleSituation::Provisional => "Margem provisória",
            SaleSituation::WithoutCost => "Sem custo",
            SaleSituation::Cancelled => "Canceladas",
        }
    }
}

/// Whether `sale` is in `situation`; a cancelled one is only that.
fn is(sale: &Sale, situation: SaleSituation) -> bool {
    let cancelled = sale.order.sold.status == OrderStatus::Cancelled;
    match situation {
        SaleSituation::Cancelled => cancelled,
        _ if cancelled => false,
        SaleSituation::AtALoss => sale
            .margin
            .margin
            .is_some_and(|margin| margin.amount.is_negative()),
        SaleSituation::Provisional => sale.margin.provisional,
        SaleSituation::WithoutCost => sale.margin.cost.is_none(),
    }
}

/// What each of `sales` is found by, in their order.
pub(super) fn findable(sales: &[Sale]) -> Vec<Findable> {
    sales
        .iter()
        .map(|sale| orders::findable(&sale.order))
        .collect()
}

impl SalesScreen {
    /// The sales at the places `among` of the period's, under their
    /// heading, or why there are none.
    pub(super) fn render_sales(
        &self,
        among: Vec<usize>,
        channel: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        if !self.loaded {
            return kit::reading("as vendas", cx).into_any_element();
        }
        if among.is_empty() {
            return v_flex()
                .gap_3()
                .child(kit::section_heading(format!("0 vendas{channel}")))
                .child(kit::empty_state(
                    "Nenhuma venda neste período. Os pedidos chegam pelo Sync de pedidos, e as \
                     tarifas, pelo faturamento do canal de venda logo depois.",
                    vec![destination::button(
                        "go-orders",
                        "Ver pedidos",
                        Destination::Place(Place::Orders),
                    )],
                    cx,
                ))
                .into_any_element();
        }
        let sales = &self.sold.sales;
        let shows_ads = among
            .iter()
            .any(|at| !sales[*at].margin.fees_of(FeeKind::Ads).amount().is_zero());
        let sifted = self.filter.sift(among, &self.findable, |at, situation| {
            is(&sales[at], situation)
        });
        let heading = match sifted.rows.len() {
            1 => "1 venda".to_owned(),
            count => format!("{count} vendas"),
        };
        let list = v_flex()
            .gap_3()
            .child(kit::section_heading(format!("{heading}{channel}")))
            .child(self.filter.bar(&sifted, cx));
        if sifted.rows.is_empty() {
            return list
                .child(self.filter.nothing_left("Nenhuma venda", cx))
                .into_any_element();
        }
        let header = with_figures(
            table_heading(&t),
            LEAST_SALE,
            h_flex()
                .gap_3()
                .child(day_cell().child("Data"))
                .child("Pedido"),
            [money_cell("Receita"), money_cell("Tarifas")]
                .into_iter()
                .chain(shows_ads.then(|| money_cell("Product Ads")))
                .chain([
                    money_cell("Imposto"),
                    money_cell("Custo"),
                    margin_cell().child("Margem"),
                ]),
        );
        let ids: Vec<RecordId> = sifted.rows.iter().map(|at| sales[*at].order.id).collect();
        let shown = sifted.rows;
        list.child(v_flex().gap_2().child(header).child(self.list.rows(
            ids,
            px(8.),
            cx,
            move |this, at, cx| this.render_sale(shown[at], shows_ads, cx),
        )))
        .into_any_element()
    }

    fn render_sale(&self, index: usize, shows_ads: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let sale = &self.sold.sales[index];
        let order = &sale.order;
        let margin = &sale.margin;
        let id = order.id;
        let (tag, ink) = margin_tag(sale, &t);
        let what = v_flex()
            .flex_1()
            .min_w_0()
            .child(row_name(sold_text(order)))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_2()
                    .gap_y_1()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text2)
                            .child(format!("Pedido {}", order.sold.id)),
                    )
                    .children(tag.map(|tag| kit::tag(tag, ink, cx))),
            );
        let detail = self.open.contains(&id).then(|| {
            div()
                .w_full()
                .child(margin_detail(margin, order.channel, cx))
        });
        keyboard::stop(
            with_figures(
                table_row(&t),
                LEAST_SALE,
                h_flex()
                    .gap_3()
                    .child(day_cell().child(catalog::day(order.sold.ordered_at)))
                    .child(what),
                [
                    money_cell(margin.revenue.to_pt_br()),
                    money_cell(margin.channel_fees().to_pt_br()),
                ]
                .into_iter()
                .chain(shows_ads.then(|| money_cell(margin.fees_of(FeeKind::Ads).to_pt_br())))
                .chain([
                    money_cell(margin.tax.to_pt_br()),
                    money_cell(cost_text(margin)),
                    margin_cell()
                        .font_semibold()
                        .text_color(margin_ink(margin, &t))
                        .child(margin_text(margin)),
                ]),
            )
            .children(detail)
            .id(("sale", index))
            .cursor_pointer()
            .hover(|row| row.border_color(t.accent_edge))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open.remove(&id) {
                    this.open.insert(id);
                }
                cx.notify();
            })),
        )
        .into_any_element()
    }
}

/// The column of a sale's day.
fn day_cell() -> Div {
    div().w(scaled(90.)).flex_none()
}

#[cfg(test)]
mod tests {
    use mascate_commerce::RealizedMargin;
    use mascate_kernel::Margin;

    use super::*;
    use crate::testing::{brl, sold_on_order};

    /// A sale of R$ 90 that cost `cost`, billed.
    fn sale(cost: Option<i64>) -> Sale {
        Sale {
            order: sold_on_order(10).order,
            margin: RealizedMargin {
                revenue: brl(90),
                fees: Vec::new(),
                tax: brl(0),
                cost: cost.map(brl),
                margin: cost.map(|cost| Margin::of(brl(90), &[brl(cost)]).unwrap()),
                provisional: false,
            },
            lines: Vec::new(),
        }
    }

    fn situations(sale: &Sale) -> Vec<SaleSituation> {
        SaleSituation::ALL
            .iter()
            .copied()
            .filter(|situation| is(sale, *situation))
            .collect()
    }

    #[test]
    fn a_sale_is_told_apart_by_what_its_margin_lacks() {
        assert_eq!(situations(&sale(Some(40))), []);
        assert_eq!(situations(&sale(Some(100))), [SaleSituation::AtALoss]);
        assert_eq!(situations(&sale(None)), [SaleSituation::WithoutCost]);
        let mut provisional = sale(None);
        provisional.margin.provisional = true;
        assert_eq!(
            situations(&provisional),
            [SaleSituation::Provisional, SaleSituation::WithoutCost]
        );
    }

    #[test]
    fn a_cancelled_sale_is_only_that() {
        let mut cancelled = sale(None);
        cancelled.margin.provisional = true;
        cancelled.order.sold.status = OrderStatus::Cancelled;

        assert_eq!(situations(&cancelled), [SaleSituation::Cancelled]);
    }
}
