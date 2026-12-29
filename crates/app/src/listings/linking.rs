//! The queue of Listings still without a Product: confirm the suggested one,
//! pick another, or make a Product from the Listing.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::select::Select;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Window, div, px};
use mascate_catalog::Product;
use mascate_commerce::{CatalogProduct, LinkedAll, Listing, SuggestedBy};
use mascate_kernel::RecordId;

use super::ListingsScreen;
use super::wording::failure;
use crate::appearance::look;
use crate::catalog;
use crate::forms::{Outcome, notice};
use crate::kit;

/// The step a listing to link is in, below it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    PickProduct,
    CreateProduct,
}

pub(super) fn catalog_product(product: &Product) -> CatalogProduct {
    CatalogProduct {
        id: product.id,
        sku: product.sku.to_string(),
        name: product.name.clone(),
    }
}

/// How the suggestions about to be linked were found.
fn suggested_by(sku: usize, title: usize) -> String {
    match (sku, title) {
        (_, 0) => "Todos pelo SKU do anúncio".to_owned(),
        (0, _) => "Todos pelo título".to_owned(),
        _ => format!("{sku} pelo SKU do anúncio, {title} pelo título"),
    }
}

/// "1 anúncio vinculado", "24 anúncios vinculados".
fn linked_text(count: usize) -> String {
    match count {
        1 => "1 anúncio vinculado".to_owned(),
        count => format!("{count} anúncios vinculados"),
    }
}

impl ListingsScreen {
    fn open_step(
        &mut self,
        listing: RecordId,
        step: Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step = Some((listing, step));
        self.price = None;
        self.on_order_form = None;
        self.row_outcome = None;
        self.outcome = None;
        let Some(entry) = self
            .to_link
            .iter()
            .find(|entry| entry.listing.id == listing)
        else {
            return;
        };
        match step {
            Step::PickProduct => {
                let suggested = entry.suggestion.map(|suggestion| suggestion.product);
                self.product_pick.update(cx, |select, cx| match suggested {
                    Some(product) => select.set_selected_value(&product, window, cx),
                    None => select.set_selected_index(None, window, cx),
                });
            }
            Step::CreateProduct => {
                let listed = &entry.listing.listed;
                let name = match &listed.variation {
                    Some(variation) => format!("{} ({})", listed.title, variation.name),
                    None => listed.title.clone(),
                };
                let seller_sku = listed.seller_sku.clone();
                self.product_name
                    .update(cx, |input, cx| input.set_value(name.clone(), window, cx));
                self.product_sku.update(cx, |input, cx| {
                    input.set_value(seller_sku.clone().unwrap_or_default(), window, cx)
                });
                // The seller SKU already names the Product in the channel;
                // without one, the catalog suggests a free SKU.
                if seller_sku.is_none() {
                    self.run(
                        window,
                        cx,
                        move |_, catalog| async move {
                            catalog
                                .suggest_sku(&name)
                                .await
                                .map(Some)
                                .map_err(|e| catalog::failure(&e))
                        },
                        |this, sku: mascate_catalog::Sku, window, cx| {
                            this.product_sku.update(cx, |input, cx| {
                                input.set_value(sku.to_string(), window, cx)
                            });
                        },
                    );
                }
            }
        }
        cx.notify();
    }

    fn close_step(&mut self, cx: &mut Context<Self>) {
        self.step = None;
        self.row_outcome = None;
        cx.notify();
    }

    pub(super) fn link(
        &mut self,
        listing: RecordId,
        product: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .product(product)
            .map(|product| format!("{} · {}", product.sku, product.name))
            .unwrap_or_default();
        self.row_outcome = None;
        self.run(
            window,
            cx,
            move |listings, _| async move {
                listings
                    .link(listing, product)
                    .await
                    .map(Some)
                    .map_err(|e| failure(&e))
            },
            move |this, _: Listing, _, _| {
                this.step = None;
                this.outcome = Some(Outcome::Done(format!("Anúncio vinculado a {name}.").into()));
            },
        );
    }

    /// Links every suggestion in `links`, asked once and confirmed once.
    fn link_suggested(
        &mut self,
        links: Vec<(RecordId, RecordId)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.linking_all = false;
        self.row_outcome = None;
        self.run(
            window,
            cx,
            move |listings, _| async move { Ok(Some(listings.link_all(&links).await)) },
            |this, all: LinkedAll, _, _| {
                this.step = None;
                this.outcome = Some(match all.failed.first() {
                    None => Outcome::Done(linked_text(all.linked).into()),
                    Some((_, error)) => Outcome::Failed(
                        format!(
                            "{}; {} não: {}",
                            linked_text(all.linked),
                            all.failed.len(),
                            failure(error)
                        )
                        .into(),
                    ),
                });
            },
        );
    }

    /// "Vincular os 24 sugeridos", then its confirmation.
    pub(super) fn render_link_all(
        &self,
        shown: &[usize],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = look(cx).tokens;
        let suggested: Vec<(RecordId, RecordId, SuggestedBy)> = shown
            .iter()
            .filter_map(|at| {
                let entry = &self.to_link[*at];
                let suggestion = entry.suggestion?;
                self.product(suggestion.product)?;
                Some((entry.listing.id, suggestion.product, suggestion.by))
            })
            .collect();
        // One alone has its own "Confirmar".
        if suggested.len() < 2 {
            return None;
        }
        let count = suggested.len();
        if !self.linking_all {
            return Some(
                h_flex()
                    .child(
                        Button::new("link-all")
                            .label(format!("Vincular os {count} sugeridos"))
                            .icon(IconName::Check)
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.linking_all = true;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        let by_sku = suggested
            .iter()
            .filter(|(.., by)| *by == SuggestedBy::SellerSku)
            .count();
        let links: Vec<(RecordId, RecordId)> = suggested
            .into_iter()
            .map(|(listing, product, _)| (listing, product))
            .collect();
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(div().text_sm().text_color(t.text2).child(format!(
                    "Vincular {count} anúncios ao produto sugerido? {}.",
                    suggested_by(by_sku, count - by_sku)
                )))
                .child(
                    Button::new("confirm-link-all")
                        .label("Vincular")
                        .primary()
                        .small()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.link_suggested(links.clone(), window, cx)
                        })),
                )
                .child(
                    Button::new("keep-unlinked")
                        .label("Cancelar")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.linking_all = false;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    fn link_picked(&mut self, listing: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        match self.product_pick.read(cx).selected_value().copied() {
            Some(product) => self.link(listing, product, window, cx),
            None => {
                self.row_outcome = Some(Outcome::Failed("Escolha o produto.".into()));
                cx.notify();
            }
        }
    }

    /// A new Product, with its folder, linked to the listing it came from.
    fn create_product(&mut self, listing: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.product_name.read(cx).value().to_string();
        let sku = self.product_sku.read(cx).value().to_string();
        self.row_outcome = None;
        self.run(
            window,
            cx,
            move |listings, catalog| async move {
                let product = catalog
                    .add_product(&name, &sku)
                    .await
                    .map_err(|e| catalog::failure(&e))?;
                listings.link(listing, product.id).await.map_err(|e| {
                    format!(
                        "O produto {} foi criado, mas não consegui vinculá-lo ao anúncio: {}",
                        product.sku,
                        failure(&e)
                    )
                })?;
                Ok(Some(product))
            },
            |this, product: Product, _, _| {
                this.step = None;
                this.outcome = Some(Outcome::Done(
                    format!(
                        "Produto {} criado, com a pasta para os arquivos dele, e vinculado ao anúncio.",
                        product.sku
                    )
                    .into(),
                ));
            },
        );
    }

    pub(super) fn unlink(
        &mut self,
        listing: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.outcome = None;
        self.step = None;
        self.price = None;
        self.on_order_form = None;
        self.run(
            window,
            cx,
            move |listings, _| async move {
                listings
                    .unlink(listing)
                    .await
                    .map(Some)
                    .map_err(|e| failure(&e))
            },
            |this, _: Listing, _, _| {
                this.outcome = Some(Outcome::Done(
                    "Anúncio desvinculado do produto; ele voltou para a fila a vincular.".into(),
                ));
            },
        );
    }

    pub(super) fn render_to_link(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let entry = &self.to_link[index];
        let id = entry.listing.id;
        let step = self
            .step
            .filter(|(open, _)| *open == id)
            .map(|(_, step)| step);
        let suggested = entry
            .suggestion
            .and_then(|suggestion| Some((suggestion, self.product(suggestion.product)?)));

        let suggestion = suggested.map(|(suggestion, product)| {
            let product_id = product.id;
            h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .text_sm()
                .child(div().text_color(t.text2).child("Sugestão:"))
                .child(kit::tag(product.sku.to_string(), t.accent_text, cx))
                .child(div().child(product.name.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text2)
                        .child(match suggestion.by {
                            SuggestedBy::SellerSku => "pelo SKU do anúncio",
                            SuggestedBy::Title => "pelo título",
                        }),
                )
                .when(step.is_none(), |row| {
                    row.child(
                        Button::new(("confirm-suggestion", index))
                            .label("Confirmar")
                            .icon(IconName::Check)
                            .primary()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.link(id, product_id, window, cx)
                            })),
                    )
                })
        });

        let actions = h_flex()
            .gap_2()
            .flex_wrap()
            .when(suggested.is_none(), |row| {
                row.child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child("Sem sugestão de produto."),
                )
            })
            .child(
                Button::new(("pick-product", index))
                    .label(if suggested.is_some() {
                        "Escolher outro"
                    } else {
                        "Escolher produto"
                    })
                    .outline()
                    .small()
                    .disabled(self.busy || self.products.is_empty())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_step(id, Step::PickProduct, window, cx)
                    })),
            )
            .child(
                Button::new(("create-product", index))
                    .label("Criar produto")
                    .outline()
                    .small()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_step(id, Step::CreateProduct, window, cx)
                    })),
            );

        let cancel = Button::new(("cancel-step", index))
            .label("Cancelar")
            .ghost()
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.close_step(cx)));
        let step_form = step.map(|step| {
            let row = h_flex().flex_wrap().gap_2().items_end();
            match step {
                Step::PickProduct => row
                    .child(
                        div().w(px(320.)).child(
                            Select::new(&self.product_pick)
                                .search_placeholder("Buscar")
                                .small()
                                .placeholder("Produto"),
                        ),
                    )
                    .child(
                        Button::new(("confirm-link", index))
                            .label("Vincular")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.link_picked(id, window, cx)
                            })),
                    )
                    .child(cancel),
                Step::CreateProduct => row
                    .child(
                        v_flex()
                            .gap_1()
                            .w(px(320.))
                            .child(div().text_sm().font_medium().child("Nome do produto"))
                            .child(Input::new(&self.product_name).small()),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .w(px(200.))
                            .child(div().text_sm().font_medium().child("SKU"))
                            .child(Input::new(&self.product_sku).small()),
                    )
                    .child(
                        Button::new(("confirm-create", index))
                            .label("Criar e vincular")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.create_product(id, window, cx)
                            })),
                    )
                    .child(cancel),
            }
        });

        v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(if step.is_some() {
                t.accent_edge
            } else {
                t.frame
            })
            .bg(t.surface)
            .child(self.summary(&format!("to-link-{index}"), &entry.listing, cx))
            .children(suggestion)
            .child(actions)
            .children(step_form)
            .when(step.is_some(), |card| {
                card.children(self.row_outcome.as_ref().map(|outcome| notice(outcome, cx)))
            })
            .into_any_element()
    }
}
