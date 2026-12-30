//! Creating, changing and ending a Seller Promotion: the form, the margin
//! guard's answer and the owner's confirmation before anything reaches the
//! Sales Channel.

use chrono::{TimeDelta, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, SharedString, Task, Window, div};
use mascate_catalog::Product;
use mascate_commerce::{
    CouponDiscount, CouponTerms, DiscountPlan, Listing, PromotionCheck, PromotionError,
    PromotionKind, PromotionPlan, PromotionRequest, promotion_kinds,
};
use mascate_kernel::{
    Currency, Money, Percentage, RecordId, SalesChannelKind, channel_day, parse_amount,
};
use mascate_marketing::SellerTool;

use super::{
    PromotionSyncs, PromotionsScreen, coupon_text, days_text, failure, in_campaign, kind_name,
    promotions,
};
use crate::appearance::look;
use crate::catalog;
use crate::controls::{Button, Input};
use crate::destination;
use crate::forms::{Outcome, Picker, day_text, notice, parse_day, record_select, record_slot};
use crate::kit;
use crate::listings::breakdown_line;
use crate::pricing;
use crate::sales_channels::{on, to};
use crate::table::scaled;

/// What the owner is filling in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    New(PromotionKind),
    /// New name and days for a campaign or coupon.
    Edit(RecordId),
    /// A listing into a campaign or coupon.
    Join(RecordId),
}

/// A Promotion checked and waiting for the owner's confirmation.
pub(super) struct Pending {
    pub(super) request: PromotionRequest,
    /// What goes to the channel, in words.
    pub(super) summary: String,
    pub(super) listing: Option<RecordId>,
}

/// A Promotion the margin guard refused.
pub(super) struct Blocked {
    pub(super) check: PromotionCheck,
}

/// Why a Promotion was not checked: the margin guard refused it, or
/// something else went wrong.
enum NotPrepared {
    Below(Box<PromotionCheck>),
    Failed(String),
}

impl NotPrepared {
    fn from(
        error: PromotionError,
        channel: SalesChannelKind,
        listing: Option<RecordId>,
        products: &[Product],
    ) -> Self {
        match error {
            PromotionError::BelowMinimum(check) => NotPrepared::Below(check),
            error => NotPrepared::Failed(failure(&error, channel, listing, products)),
        }
    }
}

/// An "Encerrar" waiting for its confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ending {
    Offer(RecordId),
    Promotion(RecordId),
}

/// The fields of the form, one per thing a Promotion may need.
pub(super) struct Fields {
    pub(super) listing: Picker,
    pub(super) name: Entity<InputState>,
    pub(super) starts: Entity<InputState>,
    pub(super) ends: Entity<InputState>,
    pub(super) price: Entity<InputState>,
    pub(super) coupon_value: Entity<InputState>,
    pub(super) coupon_minimum: Entity<InputState>,
    pub(super) coupon_maximum: Entity<InputState>,
    pub(super) coupon_budget: Entity<InputState>,
    pub(super) coupon_percent: bool,
}

/// The Margin Guard's rule, naming the coupon only where the channel has coupons.
pub(super) fn minimum_rule(minimum: Percentage, channel: SalesChannelKind) -> String {
    let after_coupon = if promotion_kinds(channel).contains(&PromotionKind::Coupon) {
        ", depois do cupom,"
    } else {
        ""
    };
    format!(
        "Margem mínima: {}. Nenhuma promoção passa se uma unidade vendida no menor \
         preço{after_coupon} ficar com margem abaixo dela. Mude em Configurações › Vendas › \
         Preços e margens.",
        minimum.to_pt_br()
    )
}

impl PromotionsScreen {
    pub(super) fn open_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        self.form = Some(form);
        self.pending = None;
        self.blocked = None;
        self.ending = None;
        self.form_outcome = None;
        let today = channel_day(Utc::now());
        let (name, starts, ends) = match form {
            Form::Edit(id) => match self.promotion(id) {
                Some(promotion) => (
                    promotion.listed.name.clone(),
                    promotion.listed.starts,
                    promotion.listed.ends,
                ),
                None => return,
            },
            _ => (String::new(), today, today + TimeDelta::days(6)),
        };
        let fields = &self.fields;
        let values = [
            (&fields.name, name),
            (&fields.starts, day_text(starts)),
            (&fields.ends, day_text(ends)),
            (&fields.price, String::new()),
        ];
        for (field, value) in values {
            field.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        if let Form::New(_) | Form::Join(_) = form {
            self.fields
                .listing
                .update(cx, |select, cx| select.set_selected_index(None, window, cx));
        }
        cx.notify();
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        self.pending = None;
        self.blocked = None;
        self.form_outcome = None;
        cx.notify();
    }

    fn picked_listing(&self, cx: &App) -> Option<&Listing> {
        let picked = self.fields.listing.read(cx).selected_value().copied()?;
        self.listings.iter().find(|listing| listing.id == picked)
    }

    fn fail_form(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.form_outcome = Some(Outcome::Failed(text.into()));
        cx.notify();
    }

    /// Checks what the form holds: the days, the price, the coupon and the
    /// margin it leaves. Nothing goes to the channel yet.
    fn check(&mut self, cx: &mut Context<Self>) {
        let (Some(form), Some(promotions), Some(ports), Some(catalog), Some(taxes)) = (
            self.form,
            promotions(cx),
            self.ports(cx),
            catalog::catalog(cx),
            pricing::taxes(cx),
        ) else {
            return;
        };
        let on_channel = self.channel;
        let channel = ports.listings;
        let value = |field: &Entity<InputState>| field.read(cx).value().to_string();
        let (Some(starts), Some(ends)) = (
            parse_day(&value(&self.fields.starts)),
            parse_day(&value(&self.fields.ends)),
        ) else {
            return self.fail_form("Digite o primeiro e o último dia como 05/10/2026.", cx);
        };
        let name = value(&self.fields.name).trim().to_owned();
        let unlocks = self.unlocked();
        let days = days_text(starts, ends);
        let products = self.products.clone();
        type Preparing = Task<Result<PromotionRequest, NotPrepared>>;
        let (preparing, summary, listing): (Preparing, String, Option<RecordId>) = match form {
            Form::New(PromotionKind::PriceDiscount) => {
                let Some(listing) = self.picked_listing(cx) else {
                    return self.fail_form("Escolha o anúncio.", cx);
                };
                let currency = listing.listed.price.currency();
                let Some(price) = parse_amount(&value(&self.fields.price)) else {
                    return self.fail_form("Digite o preço da promoção, como 89,90.", cx);
                };
                let price = Money::new(price, currency);
                let summary = format!(
                    "Desconto em {}: de {} por {}, de {days}.",
                    self.name_of(listing),
                    listing.listed.price.to_pt_br(),
                    price.to_pt_br()
                );
                let plan = DiscountPlan {
                    listing: listing.id,
                    price,
                    starts,
                    ends,
                };
                let id = listing.id;
                (
                    cx.background_executor().spawn(async move {
                        let assumptions = pricing::assumptions(&catalog, &taxes)
                            .await
                            .map_err(NotPrepared::Failed)?;
                        promotions
                            .prepare_discount(plan, unlocks, channel.as_ref(), assumptions)
                            .await
                            .map_err(|error| {
                                NotPrepared::from(error, on_channel, Some(id), &products)
                            })
                    }),
                    summary,
                    Some(id),
                )
            }
            Form::New(kind) => {
                let coupon = if kind == PromotionKind::Coupon {
                    match self.coupon_terms(cx) {
                        Some(terms) => Some(terms),
                        None => {
                            return self.fail_form(
                                "Digite o desconto, a compra mínima e o orçamento do cupom em \
                                 números, como 10 ou 49,90.",
                                cx,
                            );
                        }
                    }
                } else {
                    None
                };
                let summary = match &coupon {
                    Some(terms) => format!(
                        "Cupom “{name}”: {}, de {days}. Os anúncios entram nele depois, cada um \
                         com a margem conferida.",
                        coupon_text(terms)
                    ),
                    None => format!(
                        "{} “{name}”, de {days}. Os anúncios entram depois, cada um com seu \
                         preço e a margem conferida.",
                        kind_name(kind, on_channel)
                    ),
                };
                let plan = PromotionPlan {
                    kind,
                    name: name.clone(),
                    starts,
                    ends,
                    coupon,
                };
                let prepared = promotions
                    .prepare_promotion(on_channel, plan, unlocks)
                    .map_err(|error| NotPrepared::from(error, on_channel, None, &products));
                (Task::ready(prepared), summary, None)
            }
            Form::Edit(id) => {
                let kind = self.promotion(id).map_or("Promoção".into(), |promotion| {
                    kind_name(promotion.listed.kind, on_channel)
                });
                let summary = format!("{kind} “{name}” passa a valer de {days}.");
                (
                    cx.background_executor().spawn(async move {
                        promotions
                            .prepare_change(id, &name, starts, ends)
                            .await
                            .map_err(|error| NotPrepared::from(error, on_channel, None, &products))
                    }),
                    summary,
                    None,
                )
            }
            Form::Join(id) => {
                let Some(promotion) = self.promotion(id) else {
                    return self.fail_form("Essa promoção não existe mais; atualize a tela.", cx);
                };
                let Some(listing) = self.picked_listing(cx) else {
                    return self.fail_form("Escolha o anúncio.", cx);
                };
                let (price, summary) = if promotion.listed.kind == PromotionKind::SellerCampaign {
                    let Some(price) = parse_amount(&value(&self.fields.price)) else {
                        return self.fail_form("Digite o preço na promoção, como 89,90.", cx);
                    };
                    let price = Money::new(price, listing.listed.price.currency());
                    let summary = format!(
                        "{} entra {} “{}”: de {} por {}.",
                        self.name_of(listing),
                        in_campaign(on_channel),
                        promotion.listed.name,
                        listing.listed.price.to_pt_br(),
                        price.to_pt_br()
                    );
                    (Some(price), summary)
                } else {
                    let summary = format!(
                        "{} entra no cupom “{}”.",
                        self.name_of(listing),
                        promotion.listed.name
                    );
                    (None, summary)
                };
                let listing = listing.id;
                (
                    cx.background_executor().spawn(async move {
                        let assumptions = pricing::assumptions(&catalog, &taxes)
                            .await
                            .map_err(NotPrepared::Failed)?;
                        promotions
                            .prepare_join(
                                id,
                                listing,
                                price,
                                unlocks,
                                channel.as_ref(),
                                assumptions,
                            )
                            .await
                            .map_err(|error| {
                                NotPrepared::from(error, on_channel, Some(listing), &products)
                            })
                    }),
                    summary,
                    Some(listing),
                )
            }
        };
        self.busy = true;
        self.pending = None;
        self.blocked = None;
        self.form_outcome = None;
        cx.spawn(async move |this, cx| {
            let prepared = preparing.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if this.form != Some(form) {
                    return;
                }
                match prepared {
                    Ok(request) => {
                        this.pending = Some(Pending {
                            request,
                            summary,
                            listing,
                        })
                    }
                    Err(NotPrepared::Below(check)) => {
                        this.blocked = Some(Blocked { check: *check })
                    }
                    Err(NotPrepared::Failed(error)) => {
                        this.form_outcome = Some(Outcome::Failed(error.into()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The coupon as typed; `None` while a field is not a number.
    fn coupon_terms(&self, cx: &App) -> Option<CouponTerms> {
        let fields = &self.fields;
        let text = |field: &Entity<InputState>| field.read(cx).value().to_string();
        let money = |field: &Entity<InputState>| {
            parse_amount(&text(field)).map(|amount| Money::new(amount, Currency::Brl))
        };
        let discount = if fields.coupon_percent {
            CouponDiscount::Percent(Percentage::parse(&text(&fields.coupon_value))?)
        } else {
            CouponDiscount::Amount(money(&fields.coupon_value)?)
        };
        let maximum_discount = match text(&fields.coupon_maximum).trim() {
            _ if !fields.coupon_percent => None,
            "" => None,
            _ => Some(money(&fields.coupon_maximum)?),
        };
        Some(CouponTerms {
            discount,
            minimum_purchase: money(&fields.coupon_minimum)?,
            maximum_discount,
            budget: money(&fields.coupon_budget)?,
        })
    }

    /// Sends the checked Promotion: only ever on the owner's click.
    fn send(&mut self, cx: &mut Context<Self>) {
        let (Some(pending), Some(promotions), Some(channel)) = (
            self.pending.as_ref(),
            promotions(cx),
            self.promotions_port(cx),
        ) else {
            return;
        };
        let kind = pending.request.channel();
        let confirmed = pending.request.clone().confirm();
        let summary = pending.summary.clone();
        let listing = pending.listing;
        self.busy = true;
        self.form_outcome = None;
        let sending = cx
            .background_executor()
            .spawn(async move { promotions.send(channel.as_ref(), confirmed).await });
        cx.spawn(async move |this, cx| {
            let sent = sending.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match sent {
                    Ok(()) => {
                        this.form = None;
                        this.pending = None;
                        this.outcome = Some(Outcome::Done(
                            format!("Enviado {}. {summary}", to(kind)).into(),
                        ));
                        cx.default_global::<PromotionSyncs>().finished += 1;
                    }
                    Err(error) => {
                        this.form_outcome = Some(Outcome::Failed(
                            failure(&error, kind, listing, &this.products).into(),
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn ask_end(&mut self, ending: Ending, cx: &mut Context<Self>) {
        self.ending = Some(ending);
        cx.notify();
    }

    /// Ends a Promotion or takes a listing out of one: only ever on the
    /// owner's confirmed click.
    fn end(&mut self, ending: Ending, cx: &mut Context<Self>) {
        let (Some(promotions), Some(channel)) = (promotions(cx), self.promotions_port(cx)) else {
            return;
        };
        let kind = self.channel;
        self.busy = true;
        self.outcome = None;
        let ending_it = cx.background_executor().spawn(async move {
            match ending {
                Ending::Offer(offer) => promotions.end_offer(channel.as_ref(), offer).await,
                Ending::Promotion(promotion) => {
                    promotions.end_promotion(channel.as_ref(), promotion).await
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let ended = ending_it.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.ending = None;
                this.outcome = Some(match ended {
                    Ok(()) => {
                        cx.default_global::<PromotionSyncs>().finished += 1;
                        Outcome::Done(format!("Encerrada {}.", on(kind)).into())
                    }
                    Err(error) => {
                        Outcome::Failed(failure(&error, kind, None, &this.products).into())
                    }
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_new(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let unlocked = self.unlocked();
        let channel = self.channel;
        let buttons = promotion_kinds(channel).iter().map(|&kind| {
            let open = self.form == Some(Form::New(kind));
            let button = Button::new(SharedString::from(format!("new-{kind:?}")))
                .label(kind_name(kind, channel))
                .icon(IconName::Plus)
                .small()
                .disabled(!unlocked || self.busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_form(Form::New(kind), window, cx)
                }));
            if open {
                button.primary()
            } else {
                button.outline()
            }
        });
        let gate = match self.unlocks {
            _ if channel != SalesChannelKind::MercadoLivre => None,
            Some(true) => None,
            Some(false) => Some(format!(
                "Criar promoções pede {}; sua reputação ainda não chegou lá. Veja em Reputação; \
                 as promoções que já existem continuam abaixo.",
                SellerTool::Promotions.requirement()
            )),
            None => Some(format!(
                "Criar promoções pede {}, e a reputação ainda não foi lida. Conecte a conta e \
                 atualize em Reputação.",
                SellerTool::Promotions.requirement()
            )),
        };
        let minimum = self
            .minimum
            .map(|minimum| minimum_rule(minimum, self.channel));
        let mut body = v_flex()
            .gap_3()
            .child(h_flex().gap_2().flex_wrap().children(buttons))
            .children(gate.map(|gate| kit::info_notice(gate, cx)))
            .children(minimum.map(|text| {
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child(destination::text(text, cx))
            }));
        if let Some(form @ Form::New(_)) = self.form {
            body = body.child(self.render_form(form, cx));
        }
        kit::section("Nova promoção", body.into_any_element(), &t)
    }

    pub(super) fn render_form(&self, form: Form, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let fields = &self.fields;
        let field = |label: &'static str, input: &Entity<InputState>, width: f32| {
            v_flex()
                .gap_1()
                .w(scaled(width))
                .child(div().text_sm().font_medium().child(label))
                .child(Input::new(input).small())
        };
        let listing_field = || {
            record_slot()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().font_medium().child("Anúncio"))
                .child(
                    record_select(&fields.listing)
                        .search_placeholder("Buscar")
                        .small()
                        .placeholder("Anúncio"),
                )
        };
        let kind = match form {
            Form::New(kind) => Some(kind),
            Form::Edit(_) => None,
            Form::Join(id) => self.promotion(id).map(|promotion| promotion.listed.kind),
        };
        let channel = self.channel;
        let max_days = match form {
            Form::New(kind) => kind.max_days(channel),
            Form::Edit(id) => self
                .promotion(id)
                .and_then(|promotion| promotion.listed.kind.max_days(channel)),
            Form::Join(_) => None,
        };
        let mut row = h_flex().flex_wrap().gap_3().items_end();
        match form {
            Form::New(PromotionKind::PriceDiscount) => {
                row = row
                    .child(listing_field())
                    .child(field("Preço na promoção (R$)", &fields.price, 190.))
                    .child(field("Primeiro dia", &fields.starts, 130.))
                    .child(field("Último dia", &fields.ends, 130.));
            }
            Form::New(_) | Form::Edit(_) => {
                row = row
                    .child(field("Nome", &fields.name, 260.))
                    .child(field("Primeiro dia", &fields.starts, 130.))
                    .child(field("Último dia", &fields.ends, 130.));
            }
            Form::Join(_) => {
                row = row.child(listing_field());
                if kind == Some(PromotionKind::SellerCampaign) {
                    row = row.child(field("Preço na promoção (R$)", &fields.price, 190.));
                }
            }
        }
        let coupon = (form == Form::New(PromotionKind::Coupon)).then(|| {
            let percent = fields.coupon_percent;
            let toggle = |label: &'static str, on: bool| {
                let button = Button::new(SharedString::from(format!("coupon-{label}")))
                    .label(label)
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.fields.coupon_percent = on;
                        cx.notify();
                    }));
                if percent == on {
                    button.primary()
                } else {
                    button.outline()
                }
            };
            h_flex()
                .flex_wrap()
                .gap_3()
                .items_end()
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().font_medium().child("Desconto em"))
                        .child(
                            h_flex()
                                .gap_1()
                                .child(toggle("R$", false))
                                .child(toggle("%", true)),
                        ),
                )
                .child(field(
                    if percent {
                        "Desconto (%)"
                    } else {
                        "Desconto (R$)"
                    },
                    &fields.coupon_value,
                    130.,
                ))
                .child(field("Compra mínima (R$)", &fields.coupon_minimum, 150.))
                .when(percent, |row| {
                    row.child(field("Desconto máximo (R$)", &fields.coupon_maximum, 160.))
                })
                .child(field("Orçamento (R$)", &fields.coupon_budget, 140.))
        });
        let rule = max_days.map(|days| {
            let mut rule = format!(
                "Até {days} dias, contando o primeiro e o último, em dias de Brasília. Nada vai {} \
                 antes de você conferir e confirmar.",
                to(channel)
            );
            if channel == SalesChannelKind::Shopee {
                rule.push_str(
                    " A Shopee começa um desconto pelo menos uma hora depois de criado, e depois só \
                     deixa encurtá-lo.",
                );
            }
            rule
        });
        let buttons = h_flex()
            .gap_2()
            .child(
                Button::new("check-promotion")
                    .label("Conferir margem")
                    .icon(IconName::Search)
                    .outline()
                    .small()
                    .loading(self.busy && self.pending.is_none())
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
            )
            .child(
                Button::new("close-promotion")
                    .label("Cancelar")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.close_form(cx))),
            );
        v_flex()
            .gap_3()
            .pt_3()
            .border_t(t.border_width)
            .border_color(t.frame)
            .child(row)
            .children(coupon)
            .children(rule.map(|rule| div().text_xs().text_color(t.text2).child(rule)))
            .child(buttons)
            .children(
                self.pending
                    .as_ref()
                    .map(|pending| self.render_pending(pending, cx)),
            )
            .children(
                self.blocked
                    .as_ref()
                    .map(|blocked| self.render_blocked(blocked, cx)),
            )
            .children(
                self.form_outcome
                    .as_ref()
                    .map(|outcome| notice(outcome, cx)),
            )
            .into_any_element()
    }

    fn render_pending(&self, pending: &Pending, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let margin = pending.request.check().map(|check| {
            let sale = &check.margin.breakdown;
            v_flex()
                .gap_1()
                .child(div().text_sm().text_color(t.success).child(format!(
                    "Margem no pior caso: {} ({}) por unidade, mínima de {}{}.",
                    sale.margin.amount.to_pt_br(),
                    sale.margin.percent_to_pt_br(),
                    check.margin.minimum.to_pt_br(),
                    if check.after_coupon {
                        ", já com o cupom"
                    } else {
                        ""
                    }
                )))
                .child(breakdown_line(sale, cx))
        });
        v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.accent)
            .child(
                div()
                    .font_medium()
                    .child("Conferido. Confirme para enviar:"),
            )
            .child(div().text_sm().child(pending.summary.clone()))
            .children(margin)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("send-promotion")
                            .label(format!(
                                "Confirmar e enviar {}",
                                to(pending.request.channel())
                            ))
                            .icon(IconName::Check)
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                    )
                    .child(
                        Button::new("back-promotion")
                            .label("Voltar")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pending = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_blocked(&self, blocked: &Blocked, cx: &App) -> AnyElement {
        let t = look(cx).tokens;
        let check = &blocked.check;
        let sale = &check.margin.breakdown;
        let after = if check.after_coupon {
            " depois do cupom"
        } else {
            ""
        };
        let lowest = match check.margin.lowest {
            Some(lowest) => format!(
                "O menor preço por unidade{after} que mantém a margem mínima é {}.",
                lowest.to_pt_br()
            ),
            None => "Nenhum preço mantém a margem mínima: tarifa, imposto e margem mínima somam \
                     100% ou mais."
                .into(),
        };
        let variation = self
            .products
            .iter()
            .find(|product| product.id == check.margin.product)
            .map(|product| {
                format!(
                    "Conta feita para {}, a variação de menor margem.",
                    product.sku
                )
            });
        let worst = check.after_coupon.then_some(
            "Pior caso do cupom: um comprador leva só este anúncio, nas menos unidades que a \
             compra mínima pede, e o desconto inteiro cai sobre elas.",
        );
        v_flex()
            .gap_1()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.danger)
            .child(div().font_medium().text_color(t.danger).child(format!(
                "Bloqueada: a margem ficaria em {} ({}) por unidade, abaixo da mínima de {}.",
                sale.margin.amount.to_pt_br(),
                sale.margin.percent_to_pt_br(),
                check.margin.minimum.to_pt_br()
            )))
            .child(breakdown_line(sale, cx))
            .child(div().text_sm().child(lowest))
            .children(
                variation
                    .into_iter()
                    .map(SharedString::from)
                    .chain(worst.map(SharedString::from))
                    .map(|text| div().text_xs().text_color(t.text2).child(text)),
            )
            .into_any_element()
    }

    pub(super) fn render_end_confirm(&self, ending: Ending, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .text_sm()
                    .text_color(t.danger)
                    .child(format!("Encerrar {} agora?", on(self.channel))),
            )
            .child(
                Button::new("confirm-end")
                    .label("Sim, encerrar")
                    .danger()
                    .small()
                    .loading(self.busy)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.end(ending, cx))),
            )
            .child(
                Button::new("cancel-end")
                    .label("Cancelar")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ending = None;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}
