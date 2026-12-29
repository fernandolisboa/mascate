//! Repasses on the Afiliação screen (#79): each Payout with the Commissions
//! it covers and the difference, and "Registrar repasse" for Platforms that
//! report none. The app proposes the approved Commissions the Payout
//! covers, oldest first; the owner adjusts and confirms, and only then are
//! they paid. A Shopee Payout is read by the `validationId` the owner pastes
//! from Shopee's billing page (#80). A Kiwify withdrawal (#84) or an Eduzz
//! transfer (#85) arrives with the Sync but without its sales: the owner
//! confirms its Commissions from the same proposal. The rules live in Affiliate (ADR 0030).

use std::ops::Range;
use std::sync::Arc;

use chrono::Local;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, EventEmitter, SharedString, Window, div, px};
use mascate_affiliate::{
    Affiliate, AffiliateError, AffiliatePlatform, Commission, ManualPayout, Payout, PayoutProposal,
    Recorded,
};
use mascate_integrations::{Connection, ConnectionState};
use mascate_kernel::{Currency, Money, RecordId, Timestamp, parse_amount};

use crate::affiliate::{
    PlatformSelect, affiliate, failure, form_platform, platform_field, platform_select,
};
use crate::appearance::look;
use crate::catalog::day;
use crate::connections::AppConnections;
use crate::destination;
use crate::forms::{Outcome, input, notice, parse_day};
use crate::kit;
use crate::preferences;
use crate::sales::day_start;
use crate::shopee;
use crate::work_context;

/// A Payout was recorded or deleted: the Commissions it covers changed
/// status.
pub struct PayoutsChanged;

pub struct PayoutsSection {
    paid: Range<Timestamp>,
    payouts: Vec<Payout>,
    platform: PlatformSelect,
    paid_on: Entity<InputState>,
    amount: Entity<InputState>,
    currency: Currency,
    /// What the owner is confirming, as they adjust it: a Payout typed in
    /// the form, or the Commissions of one a Platform reported.
    proposal: Option<PayoutProposal>,
    /// Whether the form for a new Payout is open.
    writing: bool,
    /// What confirming a reported Payout's Commissions did.
    covering: Option<Outcome>,
    /// The Payout asking to confirm its deletion.
    deleting: Option<RecordId>,
    busy: bool,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    form: Option<Outcome>,
    outcome: Option<Outcome>,
    /// The Shopee Connection, once read.
    shopee: Option<ConnectionState>,
    validation_id: Entity<InputState>,
    validated_on: Entity<InputState>,
    validated: Option<Outcome>,
}

impl EventEmitter<PayoutsChanged> for PayoutsSection {}

impl PayoutsSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let paid_on = input("dd/mm/aaaa", window, cx);
        paid_on.update(cx, |field, cx| field.set_value(today(), window, cx));
        let validated_on = input("dd/mm/aaaa", window, cx);
        validated_on.update(cx, |field, cx| field.set_value(today(), window, cx));
        Self {
            paid: Timestamp::MIN_UTC..Timestamp::MAX_UTC,
            payouts: Vec::new(),
            platform: platform_select(window, cx),
            paid_on,
            amount: input("120,00", window, cx),
            currency: Currency::Brl,
            proposal: None,
            writing: false,
            covering: None,
            deleting: None,
            busy: false,
            reads: 0,
            loaded: false,
            form: None,
            outcome: None,
            shopee: None,
            validation_id: input("1234567890", window, cx),
            validated_on,
            validated: None,
        }
    }

    /// Reads the Payouts made during `paid` and the Shopee Connection
    /// again; the Connection off the UI thread, because the system store may
    /// ask to be unlocked.
    pub fn refresh(&mut self, paid: Range<Timestamp>, window: &mut Window, cx: &mut Context<Self>) {
        self.paid = paid;
        self.run(window, cx, |_| async { Ok(None) }, |_, _: (), _, _| {});
        let connections = cx.global::<AppConnections>().0.clone();
        let reading = cx
            .background_executor()
            .spawn(async move { connections.state(Connection::ShopeeAffiliates) });
        cx.spawn(async move |this, cx| {
            let state = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.shopee = Some(state);
                cx.notify();
            });
        })
        .detach();
    }

    /// Follows a new Work Context: a proposal of a Platform it does not show
    /// closes without paying anything.
    pub fn follow_context(&mut self, cx: &mut Context<Self>) {
        let context = preferences::work_context(cx);
        work_context::close_outside_platform(&mut self.proposal, context, |proposal| {
            Some(proposal.payout.platform)
        });
        self.deleting = None;
        cx.notify();
    }

    /// Runs `change` off the UI thread, then reads the Payouts again and
    /// hands what the change returned to `then`.
    fn run<T, F, Fut>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: F,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: FnOnce(Arc<Affiliate>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Option<T>, AffiliateError>> + Send,
    {
        let Some(affiliate) = affiliate(cx) else {
            return;
        };
        let paid = self.paid.clone();
        self.reads += 1;
        let read = self.reads;
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            let changed = change(affiliate.clone()).await;
            (changed, affiliate.payouts(paid).await)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (changed, payouts) = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.reads == read {
                    this.loaded = true;
                    this.busy = false;
                    match payouts {
                        Ok(payouts) => this.payouts = payouts,
                        Err(error) => this.outcome = Some(Outcome::Failed(failure(&error).into())),
                    }
                }
                match changed {
                    Ok(Some(value)) => then(this, value, window, cx),
                    Ok(None) => {}
                    Err(error) => this.form = Some(Outcome::Failed(failure(&error).into())),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The Payout the form describes, or why it cannot be one yet.
    fn written(&self, cx: &App) -> Result<ManualPayout, &'static str> {
        let platform = form_platform(&self.platform, cx).ok_or("Escolha a plataforma.")?;
        let paid_on = parse_day(&self.paid_on.read(cx).value())
            .ok_or("Digite a data do repasse como 01/10/2026.")?;
        let amount = parse_amount(&self.amount.read(cx).value())
            .filter(|amount| amount.is_sign_positive() && !amount.is_zero())
            .ok_or("Digite o valor do repasse como 120,00.")?;
        Ok(ManualPayout {
            platform,
            paid_at: day_start(paid_on),
            amount: Money::new(amount, self.currency),
        })
    }

    fn propose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let payout = match self.written(cx) {
            Ok(payout) => payout,
            Err(why) => {
                self.form = Some(Outcome::Failed(why.into()));
                cx.notify();
                return;
            }
        };
        self.form = None;
        self.proposal = None;
        self.run(
            window,
            cx,
            move |affiliate| async move { affiliate.propose_payout(&payout).await.map(Some) },
            |this, proposal: PayoutProposal, _, _| this.proposal = Some(proposal),
        );
    }

    /// Proposes the Commissions of `payout`, which the Platform reported
    /// without naming them.
    fn propose_cover(&mut self, payout: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        self.proposal = None;
        self.covering = None;
        self.run(
            window,
            cx,
            move |affiliate| async move {
                Ok(Some(
                    affiliate
                        .propose_cover(payout)
                        .await
                        .map_err(|error| failure(&error)),
                ))
            },
            |this, proposed: Result<PayoutProposal, String>, _, _| match proposed {
                Ok(proposal) => this.proposal = Some(proposal),
                Err(why) => this.covering = Some(Outcome::Failed(why.into())),
            },
        );
    }

    /// Reads the Payout of the `validationId` the owner pasted and keeps it
    /// by that id: pasting it again changes nothing.
    fn read_validated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = shopee::adapter(cx) else {
            return;
        };
        let validation_id = self.validation_id.read(cx).value().trim().to_owned();
        let paid_on = parse_day(&self.validated_on.read(cx).value());
        let paid_at = match (validation_id.is_empty(), paid_on) {
            (true, _) => Err("Cole o validationId que a Shopee mostra no faturamento."),
            (false, None) => Err("Digite a data do repasse como 01/10/2026."),
            (false, Some(paid_on)) => Ok(day_start(paid_on)),
        };
        let paid_at = match paid_at {
            Ok(paid_at) => paid_at,
            Err(why) => {
                self.validated = Some(Outcome::Failed(why.into()));
                cx.notify();
                return;
            }
        };
        self.validated = None;
        self.run(
            window,
            cx,
            move |affiliate| async move {
                let payout = match source.validated_payout(&validation_id, paid_at) {
                    Ok(payout) => payout,
                    Err(error) => return Ok(Some(Err(shopee::validated_failure(&error)))),
                };
                let amount = payout.amount;
                let recorded = affiliate
                    .record_platform_payouts(AffiliatePlatform::Shopee, &[payout])
                    .await;
                Ok(Some(
                    recorded
                        .map(|recorded| (recorded, amount))
                        .map_err(|error| failure(&error)),
                ))
            },
            |this, read: Result<(Recorded, Money), String>, window, cx| match read {
                Ok((recorded, amount)) => {
                    this.validation_id
                        .update(cx, |field, cx| field.set_value("", window, cx));
                    this.validated = Some(Outcome::Done(validated_text(&recorded, amount).into()));
                    cx.emit(PayoutsChanged);
                }
                Err(why) => this.validated = Some(Outcome::Failed(why.into())),
            },
        );
    }

    fn toggle(&mut self, commission: RecordId, cx: &mut Context<Self>) {
        if let Some(proposal) = &mut self.proposal {
            match proposal.proposed.iter().position(|id| *id == commission) {
                Some(at) => {
                    proposal.proposed.remove(at);
                }
                None => proposal.proposed.push(commission),
            }
            cx.notify();
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(proposal) = &self.proposal else {
            return;
        };
        let payout = proposal.payout;
        let covers = proposal.proposed.clone();
        self.form = None;
        self.outcome = None;
        self.covering = None;
        if let Some(reported) = proposal.of {
            self.run(
                window,
                cx,
                move |affiliate| async move {
                    Ok(Some(
                        affiliate
                            .cover_payout(reported, &covers)
                            .await
                            .map_err(|error| failure(&error)),
                    ))
                },
                |this, covered: Result<Payout, String>, _, cx| match covered {
                    Ok(covered) => {
                        this.proposal = None;
                        this.covering =
                            Some(Outcome::Done(covered_outcome(covered.covers.len()).into()));
                        cx.emit(PayoutsChanged);
                    }
                    Err(why) => this.covering = Some(Outcome::Failed(why.into())),
                },
            );
            return;
        }
        self.run(
            window,
            cx,
            move |affiliate| async move { affiliate.record_payout(payout, &covers).await.map(Some) },
            |this, recorded: Payout, window, cx| {
                this.proposal = None;
                this.writing = false;
                this.amount
                    .update(cx, |field, cx| field.set_value("", window, cx));
                this.form = Some(Outcome::Done(recorded_text(recorded.covers.len()).into()));
                cx.emit(PayoutsChanged);
            },
        );
    }

    fn delete(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        self.outcome = None;
        self.run(
            window,
            cx,
            move |affiliate| async move { affiliate.delete_payout(id).await.map(Some) },
            |this, (), _, cx| {
                this.deleting = None;
                this.outcome = Some(Outcome::Done(
                    "Repasse excluído; as comissões que ele cobria voltaram a aprovadas.".into(),
                ));
                cx.emit(PayoutsChanged);
            },
        );
    }

    fn render_payout(&self, payout: &Payout, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let id = payout.id;
        let button = |name: &'static str, label: &'static str| {
            Button::new(SharedString::from(format!("{name}-{id}")))
                .label(label)
                .ghost()
                .small()
                .disabled(self.busy)
        };
        let confirming = self
            .proposal
            .as_ref()
            .filter(|proposal| proposal.of == Some(id));
        let unconfirmed = !payout.manual && payout.covers.is_empty() && confirming.is_none();
        let check = unconfirmed.then(|| {
            button("cover-payout", "Conferir comissões").on_click(
                cx.listener(move |this, _, window, cx| this.propose_cover(id, window, cx)),
            )
        });
        let actions = payout.manual.then(|| {
            if self.deleting == Some(id) {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .child("Excluir? As comissões voltam a aprovadas."),
                    )
                    .child(
                        button("confirm-delete-payout", "Excluir")
                            .danger()
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.delete(id, window, cx)),
                            ),
                    )
                    .child(button("keep-payout", "Voltar").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.deleting = None;
                            cx.notify();
                        },
                    )))
            } else {
                h_flex().child(button("delete-payout", "Excluir").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.deleting = Some(id);
                        cx.notify();
                    },
                )))
            }
        });
        let covers = payout.covers.iter().map(|commission| {
            h_flex()
                .gap_2()
                .text_xs()
                .text_color(t.text2)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(commission_line(commission)),
                )
                .child(
                    div()
                        .whitespace_nowrap()
                        .child(commission.amount.to_pt_br()),
                )
        });
        v_flex()
            .gap_1()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(kit::tag(payout.platform.name(), t.accent_text, cx))
                                    .child(
                                        div()
                                            .font_medium()
                                            .child(format!("repasse em {}", day(payout.paid_at))),
                                    )
                                    .when(payout.manual, |row| {
                                        row.child(kit::tag("à mão", t.text2, cx))
                                    }),
                            )
                            .child(div().text_xs().text_color(t.text2).child(format!(
                                "cobre {}: {} · diferença {}",
                                covered_text(payout.covers.len()),
                                payout.covered().to_pt_br(),
                                signed(payout.difference())
                            ))),
                    )
                    .children(check)
                    .children(actions)
                    .child(
                        div()
                            .font_semibold()
                            .whitespace_nowrap()
                            .child(payout.amount.to_pt_br()),
                    ),
            )
            .children(covers)
            .children(confirming.map(|proposal| self.render_proposal(proposal, cx)))
            .into_any_element()
    }

    fn render_proposal(&self, proposal: &PayoutProposal, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        if proposal.candidates.is_empty() {
            let (why, confirm) = match proposal.of {
                Some(_) => (
                    "Nenhuma comissão aprovada dessa plataforma e moeda está sem repasse. \
                     Confira de novo depois do próximo Sync.",
                    None,
                ),
                None => (
                    "Nenhuma comissão aprovada dessa plataforma e moeda está sem repasse. O \
                     repasse pode ser registrado assim mesmo, sem cobrir comissões.",
                    Some(self.render_confirm(proposal, cx)),
                ),
            };
            return v_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child(destination::text(why, cx)),
                )
                .children(confirm)
                .children(proposal.of.is_some().then(|| discard_button(cx)))
                .into_any_element();
        }
        let entity = cx.entity().downgrade();
        let candidates = proposal
            .candidates
            .iter()
            .enumerate()
            .map(|(index, commission)| {
                let id = commission.id;
                let this = entity.clone();
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div().flex_1().min_w_0().child(
                            Checkbox::new(("payout-commission", index))
                                .label(commission_line(commission))
                                .checked(proposal.proposed.contains(&id))
                                .on_click(move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| this.toggle(id, cx));
                                }),
                        ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .whitespace_nowrap()
                            .child(commission.amount.to_pt_br()),
                    )
            });
        v_flex()
            .gap_2()
            .child(div().text_sm().text_color(t.text2).child(format!(
                "Comissões aprovadas dessa plataforma e moeda sem repasse, da venda mais \
                 antiga para a mais nova. Marquei as que cabem em {}; ajuste antes de \
                 confirmar.",
                proposal.payout.amount.to_pt_br()
            )))
            .children(candidates)
            .child(div().text_sm().font_medium().child(format!(
                "{}: {} · repasse {} · diferença {}",
                covered_text(proposal.proposed.len()),
                proposal.covered().to_pt_br(),
                proposal.payout.amount.to_pt_br(),
                signed(proposal.difference())
            )))
            .child(div().text_xs().text_color(t.text2).child(
                "Diferença negativa costuma ser taxa ou imposto retido pela plataforma; ela \
                 não impede o registro.",
            ))
            .child(self.render_confirm(proposal, cx))
            .into_any_element()
    }

    fn render_confirm(&self, proposal: &PayoutProposal, cx: &mut Context<Self>) -> AnyElement {
        let label = match proposal.of {
            Some(_) => "Confirmar as comissões deste repasse".to_owned(),
            None => format!(
                "Confirmar repasse de {} em {}",
                proposal.payout.amount.to_pt_br(),
                day(proposal.payout.paid_at)
            ),
        };
        h_flex()
            .gap_2()
            .child(
                Button::new("confirm-payout")
                    .label(label)
                    .primary()
                    .small()
                    .loading(self.busy)
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
            )
            .child(discard_button(cx))
            .into_any_element()
    }

    /// The proposal for a Payout typed in the form, if that is the one open.
    fn typed_proposal(&self) -> Option<&PayoutProposal> {
        self.proposal
            .as_ref()
            .filter(|proposal| proposal.of.is_none())
    }

    fn render_validated(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !preferences::work_context(cx).shows_platform(AffiliatePlatform::Shopee) {
            return None;
        }
        let state = self.shopee.as_ref()?;
        let t = look(cx).tokens;
        let card = v_flex()
            .gap_3()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(kit::section_heading("Repasse da Shopee"));
        if let Some(off) = shopee::validated_off(state) {
            return Some(
                card.child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child(destination::text(off, cx)),
                )
                .into_any_element(),
            );
        }
        let field = |label: &'static str, input: AnyElement| {
            v_flex()
                .gap_1()
                .child(div().text_sm().font_medium().child(label))
                .child(input)
        };
        Some(
            card.child(div().text_sm().text_color(t.text2).child(
                "Cole o validationId de um pagamento da página de faturamento da Shopee. O app \
                 lê na Shopee as conversões validadas nele, registra o repasse pelo valor \
                 líquido e deixa pagas as comissões que ele cobre. A Shopee pede meio minuto \
                 entre duas consultas, então a leitura pode demorar um pouco.",
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_end()
                    .child(div().w(px(200.)).child(field(
                        "validationId",
                        Input::new(&self.validation_id).small().into_any_element(),
                    )))
                    .child(div().w(px(130.)).child(field(
                        "Data do repasse",
                        Input::new(&self.validated_on).small().into_any_element(),
                    )))
                    .child(
                        Button::new("read-validated")
                            .label("Ler na Shopee")
                            .outline()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.read_validated(window, cx)),
                            ),
                    ),
            )
            .children(self.validated.as_ref().map(|outcome| notice(outcome, cx)))
            .into_any_element(),
        )
    }

    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let field = |label: &'static str, input: AnyElement| {
            v_flex()
                .gap_1()
                .child(div().text_sm().font_medium().child(label))
                .child(input)
        };
        let currency = |value: Currency| {
            let button = Button::new(("payout-currency", value as usize))
                .label(value.symbol())
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.currency = value;
                    cx.notify();
                }));
            if self.currency == value {
                button.primary()
            } else {
                button.outline()
            }
        };
        v_flex()
            .gap_3()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(if self.typed_proposal().is_some() {
                t.accent_edge
            } else {
                t.frame
            })
            .bg(t.surface)
            .child(
                h_flex()
                    .gap_4()
                    .items_center()
                    .child(kit::section_heading("Registrar repasse"))
                    .child(div().flex_1())
                    .child(
                        Button::new("close-payout")
                            .label("Cancelar")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.writing = false;
                                if this.typed_proposal().is_some() {
                                    this.proposal = None;
                                }
                                this.form = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().text_sm().text_color(t.text2).child(
                "Para plataformas que não informam repasses. O app propõe as comissões \
                 aprovadas mais antigas que cabem no valor; nada fica pago antes de você \
                 confirmar.",
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_end()
                    .child(
                        div()
                            .w(px(180.))
                            .child(field("Plataforma", platform_field(&self.platform, cx))),
                    )
                    .child(div().w(px(130.)).child(field(
                        "Data do repasse",
                        Input::new(&self.paid_on).small().into_any_element(),
                    )))
                    .child(div().w(px(130.)).child(field(
                        "Valor",
                        Input::new(&self.amount).small().into_any_element(),
                    )))
                    .child(field(
                        "Moeda",
                        h_flex()
                            .gap_1()
                            .child(currency(Currency::Brl))
                            .child(currency(Currency::Usd))
                            .into_any_element(),
                    ))
                    .child(
                        Button::new("propose-payout")
                            .label("Propor comissões")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.propose(window, cx))),
                    ),
            )
            .children(
                self.typed_proposal()
                    .map(|proposal| self.render_proposal(proposal, cx)),
            )
            .children(self.form.as_ref().map(|outcome| notice(outcome, cx)))
            .into_any_element()
    }
}

/// "Curso de Fotografia · venda em 01/09/2026".
fn commission_line(commission: &Commission) -> String {
    format!(
        "{} · venda em {}",
        commission.product,
        day(commission.sold_at)
    )
}

fn discard_button(cx: &mut Context<PayoutsSection>) -> Button {
    Button::new("discard-payout")
        .label("Descartar")
        .ghost()
        .small()
        .on_click(cx.listener(|this, _, _, cx| {
            this.proposal = None;
            cx.notify();
        }))
}

/// "+R$ 2,00", "-R$ 2,50", "R$ 0,00".
fn signed(amount: Money) -> String {
    if amount.amount().is_sign_positive() && !amount.amount().is_zero() {
        format!("+{}", amount.to_pt_br())
    } else {
        amount.to_pt_br()
    }
}

/// "nenhuma comissão", "1 comissão", "3 comissões".
fn covered_text(count: usize) -> String {
    match count {
        0 => "nenhuma comissão".into(),
        1 => "1 comissão".into(),
        count => format!("{count} comissões"),
    }
}

/// What reading a `validationId` did.
fn validated_text(recorded: &Recorded, amount: Money) -> String {
    if recorded.added > 0 {
        format!(
            "Repasse da Shopee de {} registrado; as comissões que ele cobre ficaram pagas.",
            amount.to_pt_br()
        )
    } else if recorded.changed > 0 {
        format!("Repasse da Shopee atualizado: {}.", amount.to_pt_br())
    } else {
        "Esse repasse da Shopee já estava registrado; nada mudou.".into()
    }
}

/// What recording a Payout that covers `count` Commissions did.
fn recorded_text(count: usize) -> &'static str {
    match count {
        0 => "Repasse registrado, sem cobrir comissões.",
        1 => "Repasse registrado; a comissão ficou paga.",
        _ => "Repasse registrado; as comissões ficaram pagas.",
    }
}

/// What confirming `count` Commissions of a reported Payout did.
fn covered_outcome(count: usize) -> &'static str {
    match count {
        0 => "Nenhuma comissão marcada; o repasse continua sem cobrir comissões.",
        1 => "A comissão ficou paga por este repasse.",
        _ => "As comissões ficaram pagas por este repasse.",
    }
}

fn today() -> String {
    Local::now().format("%d/%m/%Y").to_string()
}

impl Render for PayoutsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let context = preferences::work_context(cx);
        let payouts: Vec<AnyElement> = self
            .payouts
            .iter()
            .filter(|payout| context.shows_platform(payout.platform))
            .map(|payout| self.render_payout(payout, cx))
            .collect();
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_4()
                    .items_center()
                    .child(kit::section_heading(format!(
                        "Repasses ({})",
                        payouts.len()
                    )))
                    .child(
                        Button::new("open-payout")
                            .label("Registrar repasse")
                            .outline()
                            .small()
                            .disabled(self.writing)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.writing = true;
                                this.form = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().text_sm().text_color(t.text2).child(
                "O que cada plataforma repassou e as comissões que cada repasse cobre. A \
                 diferença mostra o que a plataforma reteve (negativa) ou pagou a mais. Os \
                 saques da Kiwify e as transferências da Eduzz chegam pelo Sync sem dizer quais \
                 vendas pagam: confira as comissões de cada um.",
            ))
            .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
            .children(self.covering.as_ref().map(|outcome| notice(outcome, cx)))
            .when(!self.loaded, |list| {
                list.child(kit::reading("os repasses", cx))
            })
            .when(self.loaded && payouts.is_empty(), |list| {
                list.child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child("Nenhum repasse neste período."),
                )
            })
            .children(payouts)
            .children(self.render_validated(cx))
            .map(|section| {
                if self.writing {
                    section.child(self.render_form(cx))
                } else {
                    section.children(self.form.as_ref().map(|outcome| notice(outcome, cx)))
                }
            })
    }
}
