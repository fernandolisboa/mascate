//! Every Product, by SKU, with what the owner decides on: the units on
//! hand, what one cost and where it is listed. A click opens its sheet.

use std::collections::HashMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, px};
use mascate_catalog::Product;
use mascate_commerce::{Listing, ListingStatus};
use mascate_inventory::{LowStock, Stock};
use mascate_kernel::{Money, RecordId};

use super::ProductsScreen;
use crate::appearance::look;
use crate::destination::{self, Destination};
use crate::keyboard;
use crate::kit;
use crate::list_filter::{Findable, Situation};
use crate::parts::Place;
use crate::table::{
    action_cell, count_cell, money_cell, row_name, table_heading, table_row, with_figures,
};

/// The least room for a Product's name beside its figures.
const LEAST_NAME: f32 = 260.;
const CHEVRON: f32 = 16.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductSituation {
    InStock,
    OutOfStock,
    /// At or below its Reorder Point.
    Low,
    /// On no Sales Channel.
    NotListed,
}

impl Situation for ProductSituation {
    const ALL: &'static [Self] = &[
        ProductSituation::InStock,
        ProductSituation::OutOfStock,
        ProductSituation::Low,
        ProductSituation::NotListed,
    ];

    fn name(self) -> &'static str {
        match self {
            ProductSituation::InStock => "Com estoque",
            ProductSituation::OutOfStock => "Sem estoque",
            ProductSituation::Low => "Estoque baixo",
            ProductSituation::NotListed => "Sem anúncio",
        }
    }
}

/// What the list shows of a Product besides its name and SKU.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct ProductFacts {
    on_hand: i64,
    average_cost: Option<Money>,
    low: bool,
    /// Its Listings not closed.
    listings: usize,
    /// The lowest price among those.
    lowest_price: Option<Money>,
}

impl ProductFacts {
    fn is(&self, situation: ProductSituation) -> bool {
        match situation {
            ProductSituation::InStock => self.on_hand > 0,
            ProductSituation::OutOfStock => self.on_hand <= 0,
            ProductSituation::Low => self.low,
            ProductSituation::NotListed => self.listings == 0,
        }
    }
}

/// The facts of each of `products`, in their order.
pub(super) fn facts(
    products: &[Product],
    stock: &Stock,
    low: &[LowStock],
    listings: &[Listing],
) -> Vec<ProductFacts> {
    let mut facts: HashMap<RecordId, ProductFacts> = HashMap::new();
    for stock in &stock.products {
        let facts = facts.entry(stock.product).or_default();
        facts.on_hand = stock.valuation.quantity();
        facts.average_cost = stock.valuation.average_cost();
    }
    // One that never moved can be low too.
    for low in low {
        facts.entry(low.product).or_default().low = true;
    }
    let open = listings
        .iter()
        .filter(|listing| listing.listed.status != ListingStatus::Closed);
    for listing in open {
        let Some(product) = listing.product else {
            continue;
        };
        let facts = facts.entry(product).or_default();
        let price = listing.listed.price;
        facts.listings += 1;
        // Prices in another currency do not compare; the first one stays.
        facts.lowest_price = Some(match facts.lowest_price {
            Some(lowest)
                if lowest.currency() != price.currency() || lowest.amount() <= price.amount() =>
            {
                lowest
            }
            _ => price,
        });
    }
    products
        .iter()
        .map(|product| facts.get(&product.id).copied().unwrap_or_default())
        .collect()
}

/// What each of `products` is found by, in their order.
pub(super) fn findable(products: &[Product]) -> Vec<Findable> {
    products
        .iter()
        .map(|product| Findable::by([product.name.as_str(), &product.sku.to_string()]))
        .collect()
}

impl ProductsScreen {
    pub(super) fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        if !self.loaded {
            return kit::reading("os produtos", cx).into_any_element();
        }
        if self.products.is_empty() {
            return kit::empty_state(
                "Nenhum produto ainda. Em Ofertas, registre uma oferta e use \"Criar produto\".",
                vec![destination::button(
                    "go-offers",
                    "Ir para Ofertas",
                    Destination::Place(Place::Offers),
                )],
                cx,
            )
            .into_any_element();
        }
        let sifted = self
            .filter
            .sift(0..self.products.len(), &self.findable, |at, situation| {
                self.facts[at].is(situation)
            });
        let heading = match sifted.rows.len() {
            1 => "1 produto".to_owned(),
            count => format!("{count} produtos"),
        };
        let list = v_flex()
            .gap_3()
            .child(kit::section_heading(heading))
            .child(self.filter.bar(&sifted, cx));
        if sifted.rows.is_empty() {
            return list
                .child(self.filter.nothing_left("Nenhum produto", cx))
                .into_any_element();
        }
        let header = with_figures(
            table_heading(&t),
            LEAST_NAME,
            "Produto",
            [
                count_cell("Em estoque"),
                money_cell("Custo médio"),
                count_cell("Anúncios"),
                money_cell("Menor preço"),
                // Over the rows' chevron.
                action_cell(CHEVRON),
            ],
        );
        let ids = sifted.rows.iter().map(|at| self.products[*at].id).collect();
        let shown = sifted.rows;
        list.child(v_flex().gap_2().child(header).child(self.list.rows(
            ids,
            px(8.),
            cx,
            move |this, at, cx| this.render_product(shown[at], cx),
        )))
        .into_any_element()
    }

    fn render_product(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let product = &self.products[index];
        let facts = self.facts[index];
        let id = product.id;
        let what = v_flex()
            .gap_1()
            .child(row_name(product.name.clone()))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(kit::tag(product.sku.to_string(), t.accent_text, cx))
                    .when(facts.low, |tags| {
                        tags.child(kit::tag("estoque baixo", t.danger, cx))
                    }),
            );
        let money = |amount: Option<Money>| amount.map_or_else(|| "–".to_owned(), Money::to_pt_br);
        keyboard::stop(
            with_figures(
                table_row(&t),
                LEAST_NAME,
                what,
                [
                    count_cell(facts.on_hand.to_string()).font_semibold(),
                    money_cell(money(facts.average_cost)),
                    count_cell(facts.listings.to_string()),
                    money_cell(money(facts.lowest_price)),
                    action_cell(CHEVRON).child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(CHEVRON))
                            .text_color(t.text2),
                    ),
                ],
            )
            .id(("product", index))
            .cursor_pointer()
            .hover(|row| row.border_color(t.accent_edge))
            .on_click(cx.listener(move |this, _, window, cx| this.open(id, window, cx))),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{brl, listing, product, stock_of};

    #[test]
    fn a_product_shows_its_stock_and_the_lowest_price_of_its_open_listings() {
        let products = [
            product(1, "FONE-02", "Fone"),
            product(2, "CAPA-01", "Capa"),
            product(3, "CABO-03", "Cabo"),
        ];
        let stock = Stock {
            products: vec![stock_of(1, 4, Some(5))],
        };
        let low = [1, 3].map(|id| LowStock {
            product: RecordId::from_u128(id),
            quantity: 4,
            reorder_point: 5,
        });
        let mut closed = listing(10, Some(1), 50);
        closed.listed.status = ListingStatus::Closed;
        let listings = [
            closed,
            listing(11, Some(1), 99),
            listing(12, Some(1), 89),
            listing(13, None, 10),
        ];

        let facts = facts(&products, &stock, &low, &listings);

        assert_eq!(
            facts,
            [
                ProductFacts {
                    on_hand: 4,
                    average_cost: Some(brl(10)),
                    low: true,
                    listings: 2,
                    lowest_price: Some(brl(89)),
                },
                ProductFacts::default(),
                ProductFacts {
                    low: true,
                    ..ProductFacts::default()
                },
            ]
        );
    }

    #[test]
    fn a_product_that_never_moved_is_out_of_stock_and_one_only_closed_is_not_listed() {
        use ProductSituation::*;
        let situations = |facts: ProductFacts| -> Vec<ProductSituation> {
            ProductSituation::ALL
                .iter()
                .copied()
                .filter(|situation| facts.is(*situation))
                .collect()
        };

        assert_eq!(situations(ProductFacts::default()), [OutOfStock, NotListed]);
        assert_eq!(
            situations(ProductFacts {
                on_hand: 2,
                low: true,
                listings: 1,
                ..ProductFacts::default()
            }),
            [InStock, Low]
        );
    }
}
