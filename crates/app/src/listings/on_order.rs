//! A Mercado Livre Listing sold on order (#207, ADR 0038): the days to be
//! ready and how many Orders it takes at once.

use std::sync::Arc;

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Window, div};
use mascate_commerce::{
    Listing, ListingAvailability, ListingError, ListingStatus, MAX_AVAILABILITY_DAYS,
    MirroredStock, OnOrderListing, OnOrderTerms, OrderSlots,
};
use mascate_kernel::{PlatformError, RecordId, SalesChannelKind};

use super::ListingsScreen;
use super::wording::channel_failure;
use crate::appearance::look;
use crate::catalog;
use crate::controls::{Button, Input};
use crate::failures;
use crate::forms::{Outcome, notice};
use crate::kit;
use crate::sales_channels;
use crate::stock_mirror;
use crate::table::scaled;

/// How an On-Order Listing's stock follows the orders it takes, in one
/// line.
pub(super) fn on_order_line(
    listing: &Listing,
    mark: &OnOrderListing,
    stock: &MirroredStock,
) -> String {
    let on = sales_channels::on(listing.channel);
    let accepted = orders(mark.terms.accepted_orders);
    if listing.listed.status == ListingStatus::Paused {
        return format!(
            "Sob encomenda, com prazo de {} e até {accepted} ao mesmo tempo. Pausado por você: \
             ao reativar, mostra as encomendas que ainda cabem.",
            days(mark.terms.availability_days)
        );
    }
    let slots = stock.on_order.unwrap_or(OrderSlots {
        accepted: mark.terms.accepted_orders,
        waiting: 0,
    });
    let waiting = match slots.waiting {
        0 => "nenhuma esperando despacho".to_owned(),
        1 => "1 unidade esperando despacho".to_owned(),
        count => format!("{count} unidades esperando despacho"),
    };
    let open = match slots.open() {
        0 => format!("nenhuma vaga {on}"),
        1 => format!("1 vaga {on}"),
        count => format!("{count} vagas {on}"),
    };
    let shown = match (stock.to_send, stock.last_sent) {
        (Some(_), _) => format!("{open}, na fila para enviar"),
        (None, Some(sent)) => format!("{open}, enviadas em {}", catalog::day_and_time(sent.at)),
        (None, None) => open,
    };
    format!(
        "Sob encomenda: aceita até {accepted} ao mesmo tempo, {waiting}; {shown}. Não recebe \
         parte do estoque do produto."
    )
}

pub(super) fn days(count: u32) -> String {
    match count {
        1 => "1 dia".into(),
        count => format!("{count} dias"),
    }
}

pub(super) fn orders(count: u32) -> String {
    match count {
        1 => "1 encomenda".into(),
        count => format!("{count} encomendas"),
    }
}

/// What marking a listing as on-order did, in one line.
fn marked_text(kind: SalesChannelKind, terms: OnOrderTerms, listings: usize) -> String {
    let variations = match listings {
        0 | 1 => String::new(),
        count => format!(", com as {count} variações dele"),
    };
    format!(
        "Anúncio à venda sob encomenda {}{variations}: prazo de {} para ter o produto e até {} \
         ao mesmo tempo. O estoque dele no canal vai no próximo envio.",
        sales_channels::on(kind),
        days(terms.availability_days),
        orders(terms.accepted_orders)
    )
}

/// Why selling a listing on order, or no longer, failed, as the owner
/// reads it.
fn on_order_failure(kind: SalesChannelKind, error: &ListingError) -> String {
    match error {
        ListingError::Platform(PlatformError::Refused(why)) => format!(
            "{} recusou o prazo para ter o produto: {}. O anúncio continua como estava.",
            sales_channels::opening(kind),
            failures::quoted_reason(why)
        ),
        _ => channel_failure(kind, error),
    }
}

impl ListingsScreen {
    /// The on-order mark of `listing`, when it is sold on order.
    pub(super) fn on_order_of(&self, listing: RecordId) -> Option<&OnOrderListing> {
        self.on_order.iter().find(|mark| mark.listing == listing)
    }

    /// The Sales Channel `listing` is on, with the port its days to be
    /// ready go through; `None` on a channel that shows none.
    pub(super) fn availability_of(
        &self,
        listing: RecordId,
        cx: &App,
    ) -> Option<(SalesChannelKind, Arc<dyn ListingAvailability>)> {
        let kind = self
            .listings
            .iter()
            .find(|known| known.id == listing)?
            .channel;
        sales_channels::of(cx, kind)?
            .availability
            .map(|port| (kind, port))
    }

    /// Opens the on-order terms below the listing's row, filled with the
    /// ones it has when it is sold on order already.
    pub(super) fn open_on_order(
        &mut self,
        listing: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step = None;
        self.price = None;
        self.outcome = None;
        self.row_outcome = None;
        self.on_order_form = Some(listing);
        let (days, accepted) = self
            .on_order_of(listing)
            .map(|mark| {
                (
                    mark.terms.availability_days.to_string(),
                    mark.terms.accepted_orders.to_string(),
                )
            })
            .unwrap_or_default();
        self.on_order_days
            .update(cx, |input, cx| input.set_value(days, window, cx));
        self.on_order_accepted
            .update(cx, |input, cx| input.set_value(accepted, window, cx));
        cx.notify();
    }

    fn close_on_order(&mut self, cx: &mut Context<Self>) {
        self.on_order_form = None;
        self.row_outcome = None;
        cx.notify();
    }

    /// Sells the listing on order with the terms typed, every variation of
    /// it included: the days go to the channel only on the owner's click,
    /// and its stock becomes the orders that still fit.
    fn mark_on_order(&mut self, listing: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, channel)) = self.availability_of(listing, cx) else {
            return;
        };
        let typed = |field: &Entity<InputState>| field.read(cx).value().trim().parse::<u32>().ok();
        let (Some(availability_days), Some(accepted_orders)) =
            (typed(&self.on_order_days), typed(&self.on_order_accepted))
        else {
            self.row_outcome = Some(Outcome::Failed(
                "Digite em números inteiros os dias para ter o produto (1 a 60) e quantas \
                 encomendas o anúncio aceita ao mesmo tempo."
                    .into(),
            ));
            cx.notify();
            return;
        };
        let terms = OnOrderTerms {
            availability_days,
            accepted_orders,
        };
        self.row_outcome = None;
        self.run(
            window,
            cx,
            move |listings, _| async move {
                listings
                    .mark_on_order(listing, terms, channel.as_ref())
                    .await
                    .map(Some)
                    .map_err(|e| on_order_failure(kind, &e))
            },
            move |this, marked: Vec<OnOrderListing>, _, cx| {
                this.on_order_form = None;
                // Its share goes to the product's other listings, and the
                // orders that still fit go to it.
                stock_mirror::send_after_movement(cx);
                this.outcome = Some(Outcome::Done(marked_text(kind, terms, marked.len()).into()));
            },
        );
    }

    /// Stops selling the listing on order, every variation of it included:
    /// the days leave the channel first, only on the owner's click.
    pub(super) fn unmark_on_order(
        &mut self,
        listing: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((kind, channel)) = self.availability_of(listing, cx) else {
            return;
        };
        self.outcome = None;
        self.step = None;
        self.price = None;
        self.on_order_form = None;
        self.run(
            window,
            cx,
            move |listings, _| async move {
                listings
                    .unmark_on_order(listing, channel.as_ref())
                    .await
                    .map(Some)
                    .map_err(|e| on_order_failure(kind, &e))
            },
            move |this, unmarked: Vec<RecordId>, _, cx| {
                stock_mirror::send_after_movement(cx);
                let on = sales_channels::on(kind);
                let variations = match unmarked.len() {
                    0 | 1 => String::new(),
                    count => format!(", com as {count} variações dele"),
                };
                this.outcome = Some(Outcome::Done(
                    format!(
                        "O anúncio deixou de vender sob encomenda {on}{variations}: o prazo saiu \
                         do anúncio, e ele volta a receber parte do estoque do produto no \
                         próximo envio."
                    )
                    .into(),
                ));
            },
        );
    }

    /// The on-order terms of `listing`, below its row: what selling on
    /// order does, the days and the orders accepted. On a channel without
    /// days to be ready, why it is not offered.
    pub(super) fn render_on_order(&self, listing: &Listing, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let id = listing.id;
        let kind = listing.channel;
        let close = Button::new("close-on-order")
            .label(if self.availability_of(id, cx).is_some() {
                "Cancelar"
            } else {
                "Fechar"
            })
            .ghost()
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.close_on_order(cx)));
        let heading = div().font_medium().child("Vender sob encomenda");
        let body = if self.availability_of(id, cx).is_none() {
            v_flex()
                .gap_2()
                .child(kit::info_notice(
                    format!(
                        "Vender sob encomenda só funciona no Mercado Livre: {} não mostra, pela \
                         API, um prazo para ter o produto no anúncio.",
                        sales_channels::the(kind)
                    ),
                    cx,
                ))
                .child(h_flex().child(close))
        } else {
            let marked = self.on_order_of(id).is_some();
            let siblings = self
                .listings
                .iter()
                .filter(|other| other.channel == kind && other.listed.id == listing.listed.id)
                .count();
            let field = |label: &'static str, input: &Entity<InputState>| {
                v_flex()
                    .gap_1()
                    .w(scaled(200.))
                    .child(div().text_xs().font_medium().child(label))
                    .child(Input::new(input).small())
            };
            v_flex()
                .gap_2()
                .child(div().text_xs().text_color(t.text2).child(format!(
                    "Você vende antes e compra depois da venda; o produto passa pela sua casa e \
                     sai com a etiqueta do Mercado Livre. O anúncio mostra o prazo para ter o \
                     produto (até {MAX_AVAILABILITY_DAYS} dias) e deixa de receber parte do \
                     estoque: o estoque dele no canal passa a ser as encomendas que ainda cabem. \
                     O Mercado Livre mostra antes os anúncios com estoque e não aceita o prazo \
                     em anúncio com Flex ou no Full."
                )))
                .when(siblings > 1, |form| {
                    form.child(div().text_xs().text_color(t.text2).child(format!(
                        "O prazo vale para as {siblings} variações do anúncio, e cada uma aceita \
                         as suas encomendas."
                    )))
                })
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .items_end()
                        .child(field("Dias para ter o produto", &self.on_order_days))
                        .child(field("Encomendas ao mesmo tempo", &self.on_order_accepted))
                        .child(
                            Button::new("confirm-on-order")
                                .label(if marked {
                                    "Salvar"
                                } else {
                                    "Vender sob encomenda"
                                })
                                .primary()
                                .small()
                                .loading(self.busy)
                                .disabled(self.busy || !self.connected())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.mark_on_order(id, window, cx)
                                })),
                        )
                        .child(close),
                )
        };
        v_flex()
            .gap_2()
            .pt_3()
            .border_t(t.border_width)
            .border_color(t.frame)
            .child(heading)
            .child(body)
            .children(self.row_outcome.as_ref().map(|outcome| notice(outcome, cx)))
            .into_any_element()
    }
}
