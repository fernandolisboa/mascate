//! The stock of every Product: its balance per Stock Location, its Average
//! Cost and value. A click opens its Stock Movements.

use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, div, px};
use mascate_catalog::Product;
use mascate_inventory::{LowStock, ProductStock, Stock, Valuation};
use mascate_kernel::{Currency, RecordId};

use super::{CHEVRON, LEAST_NAME, Shown, StockScreen, cost_text, product_label};
use crate::appearance::look;
use crate::destination::{self, Destination};
use crate::keyboard;
use crate::kit;
use crate::list_filter::{Findable, Situation};
use crate::parts::Place;
use crate::table::{
    action_cell, count_cell, money_cell, row_name, table_heading, table_row, with_figures,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StockSituation {
    InStock,
    /// At or below its Reorder Point.
    Low,
    OutOfStock,
}

impl Situation for StockSituation {
    const ALL: &'static [Self] = &[
        StockSituation::InStock,
        StockSituation::Low,
        StockSituation::OutOfStock,
    ];

    fn name(self) -> &'static str {
        match self {
            StockSituation::InStock => "Com estoque",
            StockSituation::Low => "Estoque baixo",
            StockSituation::OutOfStock => "Sem estoque",
        }
    }
}

fn is(stock: &ProductStock, situation: StockSituation) -> bool {
    match situation {
        StockSituation::InStock => stock.valuation.quantity() > 0,
        StockSituation::Low => stock.is_low(),
        StockSituation::OutOfStock => stock.valuation.quantity() <= 0,
    }
}

/// One Product's stock, under its name.
pub(super) struct StockRow {
    sku: String,
    name: String,
    stock: ProductStock,
}

impl StockRow {
    pub(super) fn findable(&self) -> Findable {
        Findable::by([self.name.as_str(), self.sku.as_str()])
    }
}

/// The Products of `stock`, and those in `low` that never moved, by SKU.
pub(super) fn rows(stock: &Stock, low: &[LowStock], products: &[Product]) -> Vec<StockRow> {
    let moved: HashSet<RecordId> = stock.products.iter().map(|stock| stock.product).collect();
    let never_moved = low
        .iter()
        .filter(|low| !moved.contains(&low.product))
        .map(|low| ProductStock {
            product: low.product,
            by_location: Vec::new(),
            valuation: Valuation::empty(Currency::Brl),
            reorder_point: Some(low.reorder_point),
        });
    let mut rows: Vec<StockRow> = stock
        .products
        .iter()
        .cloned()
        .chain(never_moved)
        .map(|stock| {
            let (sku, name) = product_label(products, stock.product);
            StockRow { sku, name, stock }
        })
        .collect();
    rows.sort_by(|a, b| a.sku.cmp(&b.sku));
    rows
}

impl StockScreen {
    pub(super) fn render_list(&self, shown: &Shown, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        if !self.loaded {
            return kit::reading("o estoque", cx).into_any_element();
        }
        if shown.rows.is_empty() {
            return kit::empty_state(
                "Nada em estoque ainda. Registre uma ordem de compra em Compras e use Receber \
                 quando ela chegar.",
                vec![destination::button(
                    "go-purchases",
                    "Registrar uma compra",
                    Destination::Place(Place::Purchases),
                )],
                cx,
            )
            .into_any_element();
        }
        let sifted = self
            .filter
            .sift(0..shown.rows.len(), &shown.findable, |at, situation| {
                is(&shown.rows[at].stock, situation)
            });
        let list = v_flex().gap_3().child(self.filter.bar(&sifted, cx));
        if sifted.rows.is_empty() {
            return list
                .child(self.filter.nothing_left("Nenhum produto", cx))
                .into_any_element();
        }
        let header = with_figures(
            table_heading(&t),
            LEAST_NAME,
            "Produto",
            shown
                .locations
                .iter()
                .map(|location| count_cell(location.name.clone()))
                .chain([
                    count_cell("Total"),
                    money_cell("Custo médio"),
                    money_cell("Valor"),
                    // Over the rows' chevron.
                    action_cell(CHEVRON),
                ]),
        );
        let ids = sifted
            .rows
            .iter()
            .map(|at| shown.rows[*at].stock.product)
            .collect();
        let places = sifted.rows;
        list.child(v_flex().gap_2().child(header).child(self.list.rows(
            ids,
            px(8.),
            cx,
            move |this, at, cx| this.render_row(places[at], cx),
        )))
        .into_any_element()
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let Some(shown) = &self.shown else {
            return div().into_any_element();
        };
        let StockRow { sku, name, stock } = &shown.rows[index];
        let product = stock.product;
        let valuation = stock.valuation;
        let what = v_flex().gap_1().child(row_name(name.clone())).child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .child(kit::tag(sku.clone(), t.accent_text, cx))
                .when(stock.is_low(), |tags| {
                    tags.child(kit::tag("estoque baixo", t.danger, cx))
                }),
        );
        let balances = shown.locations.iter().map(|location| {
            let quantity = stock
                .by_location
                .iter()
                .find(|balance| balance.location == location.id)
                .map_or(0, |balance| balance.quantity);
            count_cell(quantity.to_string())
        });
        keyboard::stop(
            with_figures(
                table_row(&t),
                LEAST_NAME,
                what,
                balances.chain([
                    count_cell(valuation.quantity().to_string()).font_semibold(),
                    money_cell(cost_text(valuation.average_cost())),
                    money_cell(valuation.value().to_pt_br()),
                    action_cell(CHEVRON).child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(CHEVRON))
                            .text_color(t.text2),
                    ),
                ]),
            )
            .id(("stock-row", index))
            .cursor_pointer()
            .hover(|row| row.border_color(t.accent_edge))
            .on_click(cx.listener(move |this, _, window, cx| this.open(Some(product), window, cx))),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{product, stock_of};

    #[test]
    fn a_product_at_its_reorder_point_is_low_with_or_without_units_left() {
        use StockSituation::*;
        let situations = |units, point| -> Vec<StockSituation> {
            StockSituation::ALL
                .iter()
                .copied()
                .filter(|situation| is(&stock_of(1, units, point), *situation))
                .collect()
        };

        assert_eq!(situations(9, Some(5)), [InStock]);
        assert_eq!(situations(5, Some(5)), [InStock, Low]);
        assert_eq!(situations(0, Some(5)), [Low, OutOfStock]);
        assert_eq!(situations(0, None), [OutOfStock]);
    }

    #[test]
    fn the_stock_lists_by_sku_and_is_found_by_it_or_by_the_name() {
        let products = [
            product(1, "FONE-02", "Fone"),
            product(2, "CAPA-01", "Capa"),
            product(3, "CABO-03", "Cabo"),
        ];
        let stock = Stock {
            products: vec![stock_of(1, 3, None), stock_of(2, 1, None)],
        };
        // The first moved, the third never did.
        let low = [1, 3].map(|id| LowStock {
            product: RecordId::from_u128(id),
            quantity: 0,
            reorder_point: 5,
        });

        let rows = rows(&stock, &low, &products);

        let skus: Vec<&str> = rows.iter().map(|row| row.sku.as_str()).collect();
        assert_eq!(skus, ["CABO-03", "CAPA-01", "FONE-02"]);
        assert!(is(&rows[0].stock, StockSituation::Low));
        assert_eq!(rows[1].findable(), Findable::by(["Capa", "CAPA-01"]));
    }
}
