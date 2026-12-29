//! One Listing in Anúncios: a card with what it sells, its state, price and
//! units; a click opens the rest, its codes, its stock and every action.

use std::collections::HashMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, div, px};
use mascate_catalog::Product;
use mascate_commerce::{Listing, ListingStatus};
use mascate_kernel::RecordId;

use super::ListingsScreen;
use super::on_order::{days, on_order_line};
use super::wording::{status_ink, status_name, stock_line};
use crate::appearance::look;
use crate::keyboard;
use crate::kit;
use crate::list_filter::{Findable, Sifted, Situation};
use crate::offers::OpenProduct;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListingSituation {
    Active,
    Paused,
    OutOfStock,
    /// Held by the channel, for review or another reason it gives.
    Held,
    Closed,
    WithoutProduct,
    OnOrder,
}

impl Situation for ListingSituation {
    const ALL: &'static [Self] = &[
        ListingSituation::Active,
        ListingSituation::Paused,
        ListingSituation::OutOfStock,
        ListingSituation::Held,
        ListingSituation::Closed,
        ListingSituation::WithoutProduct,
        ListingSituation::OnOrder,
    ];

    fn name(self) -> &'static str {
        match self {
            ListingSituation::Active => "Ativos",
            ListingSituation::Paused => "Pausados",
            ListingSituation::OutOfStock => "Sem estoque",
            ListingSituation::Held => "Em revisão ou inativos",
            ListingSituation::Closed => "Encerrados",
            ListingSituation::WithoutProduct => "Sem produto",
            ListingSituation::OnOrder => "Sob encomenda",
        }
    }
}

fn is(listing: &Listing, on_order: bool, situation: ListingSituation) -> bool {
    let status = listing.listed.status;
    match situation {
        ListingSituation::Active => status == ListingStatus::Active,
        ListingSituation::Paused => status == ListingStatus::Paused,
        ListingSituation::OutOfStock => status == ListingStatus::OutOfStock,
        ListingSituation::Held => {
            matches!(status, ListingStatus::UnderReview | ListingStatus::Inactive)
        }
        ListingSituation::Closed => status == ListingStatus::Closed,
        ListingSituation::WithoutProduct => listing.product.is_none(),
        ListingSituation::OnOrder => on_order,
    }
}

/// What each of `listings` is found by, in their order: its title and
/// codes, and the Product it sells.
pub(super) fn findable(listings: &[Listing], products: &[Product]) -> Vec<Findable> {
    let products: HashMap<RecordId, (String, &str)> = products
        .iter()
        .map(|product| (product.id, (product.sku.to_string(), product.name.as_str())))
        .collect();
    listings
        .iter()
        .map(|listing| {
            let listed = &listing.listed;
            let product = listing.product.and_then(|id| products.get(&id));
            Findable::by(
                [
                    Some(listed.title.as_str()),
                    listed.variation.as_ref().map(|found| found.name.as_str()),
                    Some(listed.id.as_str()),
                    listed.seller_sku.as_deref(),
                    product.map(|(sku, _)| sku.as_str()),
                    product.map(|(_, name)| *name),
                ]
                .into_iter()
                .flatten(),
            )
        })
        .collect()
}

impl ListingsScreen {
    /// The listings among `among` the owner's search and filter leave.
    pub(super) fn sift(&self, among: Vec<usize>) -> Sifted<ListingSituation> {
        self.filter.sift(among, &self.findable, |at, situation| {
            let listing = &self.listings[at];
            is(listing, self.on_order_of(listing.id).is_some(), situation)
        })
    }

    /// Whether a panel of the listing is open below it.
    fn panel_open(&self, listing: RecordId) -> bool {
        self.on_order_form == Some(listing)
            || self
                .price
                .as_ref()
                .is_some_and(|panel| panel.listing == listing)
    }

    /// Opens the card, or closes it with the panel below it, sending
    /// nothing.
    fn toggle(&mut self, listing: RecordId, cx: &mut Context<Self>) {
        let panel = self.panel_open(listing);
        if self.open.remove(&listing) || panel {
            if panel {
                self.price = None;
                self.on_order_form = None;
                self.row_outcome = None;
            }
        } else {
            self.open.insert(listing);
        }
        cx.notify();
    }

    pub(super) fn render_listing(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let listing = &self.listings[index];
        let id = listing.id;
        let panel_open = self.panel_open(id);
        let open = panel_open || self.open.contains(&id);
        let detail = open.then(|| self.render_detail(index, listing, cx));
        let on_order_form =
            (self.on_order_form == Some(id)).then(|| self.render_on_order(listing, cx));
        let price = self
            .price
            .as_ref()
            .filter(|panel| panel.listing == id)
            .map(|panel| self.render_price(panel, cx));
        v_flex()
            .gap_3()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(if panel_open { t.accent_edge } else { t.frame })
            .bg(t.surface)
            .child(self.render_summary(index, listing, open, cx))
            .children(self.sent_price_note(listing, cx))
            .children(detail)
            .children(on_order_form)
            .children(price)
            .into_any_element()
    }

    /// What it sells, its state, price and units, over one click that opens
    /// the rest.
    fn render_summary(
        &self,
        index: usize,
        listing: &Listing,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let id = listing.id;
        let listed = &listing.listed;
        let title = match &listed.variation {
            Some(variation) => format!("{} · {}", listed.title, variation.name),
            None => listed.title.clone(),
        };
        let (product, ink) = match listing.product {
            Some(product) => (
                self.product(product)
                    .map_or_else(|| "produto removido".into(), |found| found.sku.to_string()),
                t.accent_text,
            ),
            None => ("sem produto".to_owned(), t.text2),
        };
        keyboard::stop(
            h_flex()
                .id(("listing", index))
                // Out to the card's edges and back, so its padding opens it too.
                .m_neg_3()
                .p_3()
                .gap_3()
                .items_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(id, cx)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(div().text_sm().font_medium().truncate().child(title))
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_x_2()
                                .gap_y_1()
                                .items_center()
                                .child(kit::tag(listing.channel.name(), t.text2, cx))
                                .child(kit::tag(
                                    status_name(listed.status),
                                    status_ink(listed.status, &t),
                                    cx,
                                ))
                                .children(self.on_order_of(id).map(|mark| {
                                    kit::tag(
                                        format!(
                                            "Sob encomenda · {}",
                                            days(mark.terms.availability_days)
                                        ),
                                        t.accent_text,
                                        cx,
                                    )
                                }))
                                .child(kit::tag(product, ink, cx)),
                        ),
                )
                .child(
                    v_flex()
                        .flex_none()
                        .items_end()
                        .gap_1()
                        .child(div().font_medium().child(listed.price.to_pt_br()))
                        .child(div().text_xs().text_color(t.text2).child(
                            match listed.available_quantity {
                                0 => "sem estoque".to_owned(),
                                units => format!("{units} em estoque"),
                            },
                        )),
                )
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(px(16.))
                    .flex_none()
                    .text_color(t.text2),
                ),
        )
        .into_any_element()
    }

    /// Its codes and stock, and everything the owner can do with it.
    fn render_detail(&self, index: usize, listing: &Listing, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let id = listing.id;
        let status = listing.listed.status;
        let closed = status == ListingStatus::Closed;
        let on_order = self.on_order_of(id);
        let follows = matches!(
            status,
            ListingStatus::Active | ListingStatus::Paused | ListingStatus::OutOfStock
        );
        let stock = match (on_order, self.stock_of(id)) {
            (Some(mark), Some(stock)) if follows => Some(on_order_line(listing, mark, stock)),
            _ => listing
                .product
                .filter(|_| follows)
                .map(|_| stock_line(listing, self.stock_of(id))),
        }
        .map(|text| div().text_xs().text_color(t.text2).child(text));
        let offline = self.busy || !self.connected();
        let button = |name: &'static str, label: &'static str| {
            Button::new((name, index)).label(label).small()
        };
        let mut actions = h_flex().flex_wrap().gap_2().items_center();
        if listing.product.is_some() && !closed {
            actions = actions.child(
                button("price", "Preço")
                    .outline()
                    .disabled(offline)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_price(id, window, cx)),
                    ),
            );
        }
        let switch = match status {
            ListingStatus::Active => Some(("Pausar", true)),
            ListingStatus::Paused => Some(("Reativar", false)),
            _ => None,
        };
        if let Some((label, pause)) = switch {
            actions = actions.child(
                button("status", label)
                    .outline()
                    .disabled(offline)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change_status(id, pause, window, cx)
                    })),
            );
        }
        if on_order.is_some() && !closed {
            actions = actions
                .child(
                    button("change-on-order", "Mudar prazo ou encomendas")
                        .ghost()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_on_order(id, window, cx)
                        })),
                )
                .child(
                    button("unmark-on-order", "Deixar de vender sob encomenda")
                        .ghost()
                        .disabled(offline)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.unmark_on_order(id, window, cx)
                        })),
                );
        } else if !closed {
            let sells_on_order = self.availability_of(id, cx).is_some();
            actions = actions.child(
                button("open-on-order", "Vender sob encomenda")
                    .ghost()
                    .disabled(self.busy || (sells_on_order && !self.connected()))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_on_order(id, window, cx)),
                    ),
            );
        }
        if let Some(product) = listing.product {
            actions = actions
                .when(self.product(product).is_some(), |row| {
                    row.child(
                        button("open-product", "Abrir ficha")
                            .icon(IconName::ChevronRight)
                            .ghost()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(OpenProduct(product));
                            })),
                    )
                })
                .child(
                    button("unlink", "Desvincular")
                        .ghost()
                        .disabled(self.busy)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.unlink(id, window, cx)),
                        ),
                );
        }
        v_flex()
            .gap_2()
            .child(self.codes(&format!("listing-{index}"), listing, cx))
            .children(stock)
            .child(actions)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{listing, product};

    #[test]
    fn a_listing_is_in_its_channel_s_state_and_in_what_the_app_knows_of_it() {
        use ListingSituation::*;
        let situations = |listing: &Listing, on_order| -> Vec<ListingSituation> {
            ListingSituation::ALL
                .iter()
                .copied()
                .filter(|situation| is(listing, on_order, *situation))
                .collect()
        };
        let linked = listing(1, Some(9), 50);
        let mut in_review = listing(2, None, 50);
        in_review.listed.status = ListingStatus::UnderReview;

        assert_eq!(situations(&linked, false), [Active]);
        assert_eq!(situations(&linked, true), [Active, OnOrder]);
        assert_eq!(situations(&in_review, false), [Held, WithoutProduct]);
    }

    #[test]
    fn a_listing_is_found_by_its_codes_and_by_the_product_it_sells() {
        let mut sold = listing(1, Some(9), 50);
        sold.listed.seller_sku = Some("MEU-7".into());
        let title = sold.listed.title.clone();
        let id = sold.listed.id.clone();

        let found = findable(&[sold], &[product(9, "FONE-02", "Fone sem fio")]);

        assert_eq!(
            found,
            [Findable::by([
                title.as_str(),
                id.as_str(),
                "MEU-7",
                "FONE-02",
                "Fone sem fio"
            ])]
        );
    }
}
