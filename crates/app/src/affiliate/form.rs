//! A Commission the owner types by hand, for a Platform the app does not read.

use chrono::Local;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Window, div, px};
use mascate_affiliate::{Commission, CommissionStatus, ManualCommission};
use mascate_kernel::{Currency, Money, RecordId, parse_amount};

use super::{AffiliateScreen, form_platform, platform_field, today};
use crate::appearance::look;
use crate::forms::{Outcome, amount_text, day_text, notice, parse_day};
use crate::kit;
use crate::sales::day_start;

impl AffiliateScreen {
    /// The Commission the form describes, or why it cannot be one yet.
    fn written(&self, cx: &App) -> Result<ManualCommission, &'static str> {
        let platform = form_platform(&self.platform, cx).ok_or("Escolha a plataforma.")?;
        let product = self.product.read(cx).value().trim().to_owned();
        if product.is_empty() {
            return Err("Digite o produto da venda.");
        }
        let sold_on = parse_day(&self.sold_on.read(cx).value())
            .ok_or("Digite a data da venda como 01/10/2026.")?;
        let amount = parse_amount(&self.amount.read(cx).value())
            .filter(|amount| !amount.is_sign_negative())
            .ok_or("Digite a comissão como 12,40.")?;
        Ok(ManualCommission {
            platform,
            program: self.program.read(cx).value().trim().to_owned(),
            product,
            sold_at: day_start(sold_on),
            amount: Money::new(amount, self.currency),
            status: self.form_status,
        })
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let manual = match self.written(cx) {
            Ok(manual) => manual,
            Err(why) => {
                self.form = Some(Outcome::Failed(why.into()));
                cx.notify();
                return;
            }
        };
        self.form = None;
        self.outcome = None;
        let editing = self.editing;
        self.run(
            window,
            cx,
            move |affiliate| async move {
                match editing {
                    Some(id) => affiliate.edit_manual(id, manual).await.map(Some),
                    None => affiliate.record_manual(manual).await.map(Some),
                }
            },
            move |this, _: Commission, window, cx| {
                this.clear_form(window, cx);
                this.writing = false;
                this.form = Some(Outcome::Done(
                    match editing {
                        Some(_) => "Comissão atualizada.",
                        None => "Comissão lançada.",
                    }
                    .into(),
                ));
            },
        );
    }

    pub(super) fn clear_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.form_status = CommissionStatus::Pending;
        self.sold_on
            .update(cx, |field, cx| field.set_value(today(), window, cx));
        for field in [&self.program, &self.product, &self.amount] {
            field.update(cx, |field, cx| field.set_value("", window, cx));
        }
    }

    /// Opens the form empty, for a new Commission.
    pub(super) fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_form(window, cx);
        self.writing = true;
        self.deleting = None;
        self.form = None;
        cx.notify();
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_form(window, cx);
        self.writing = false;
        self.form = None;
        cx.notify();
    }

    /// Loads a manual Commission into the form to change it.
    pub(super) fn edit(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(commission) = self
            .commissions
            .iter()
            .find(|commission| commission.id == id)
            .cloned()
        else {
            return;
        };
        self.deleting = None;
        self.form = None;
        self.outcome = None;
        self.editing = Some(id);
        self.writing = false;
        self.currency = commission.amount.currency();
        self.form_status = commission.status;
        self.platform.update(cx, |select, cx| {
            select.set_selected_value(&commission.platform, window, cx)
        });
        let program = if commission.program_name == commission.platform.name() {
            String::new()
        } else {
            commission.program_name.clone()
        };
        let sold_on = day_text(commission.sold_at.with_timezone(&Local).date_naive());
        let amount = amount_text(commission.amount);
        for (field, value) in [
            (&self.program, program),
            (&self.product, commission.product.clone()),
            (&self.sold_on, sold_on),
            (&self.amount, amount),
        ] {
            field.update(cx, |field, cx| field.set_value(value, window, cx));
        }
        cx.notify();
    }

    pub(super) fn delete(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        self.outcome = None;
        self.run(
            window,
            cx,
            move |affiliate| async move { affiliate.delete_manual(id).await.map(Some) },
            move |this, (), window, cx| {
                this.deleting = None;
                if this.editing == Some(id) {
                    this.clear_form(window, cx);
                }
                this.outcome = Some(Outcome::Done("Comissão excluída.".into()));
            },
        );
    }

    pub(super) fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let field = |label: &'static str, input: AnyElement| {
            v_flex()
                .gap_1()
                .child(div().text_sm().font_medium().child(label))
                .child(input)
        };
        let currency = |value: Currency| {
            let button = Button::new(("commission-currency", value as usize))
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
        let status = |value: CommissionStatus| {
            let button = Button::new(("commission-status", value as usize))
                .label(value.name())
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.form_status = value;
                    cx.notify();
                }));
            if self.form_status == value {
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
            .border_color(if self.editing.is_some() {
                t.accent_edge
            } else {
                t.frame
            })
            .bg(t.surface)
            .child(kit::section_heading(if self.editing.is_some() {
                "Editar comissão"
            } else {
                "Lançar comissão"
            }))
            .child(div().text_sm().text_color(t.text2).child(
                "Para plataformas sem API nem arquivo, como Mercado Livre e Magalu. Só as \
                 comissões lançadas à mão podem ser editadas.",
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
                    .child(div().w(px(200.)).child(field(
                        "Programa",
                        Input::new(&self.program).small().into_any_element(),
                    )))
                    .child(div().w(px(260.)).child(field(
                        "Produto",
                        Input::new(&self.product).small().into_any_element(),
                    ))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_end()
                    .child(div().w(px(130.)).child(field(
                        "Data da venda",
                        Input::new(&self.sold_on).small().into_any_element(),
                    )))
                    .child(div().w(px(130.)).child(field(
                        "Comissão",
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
                    .child(field(
                        "Status",
                        h_flex()
                            .gap_1()
                            .children(CommissionStatus::ALL.map(status))
                            .into_any_element(),
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("save-commission")
                            .label(if self.editing.is_some() {
                                "Salvar alterações"
                            } else {
                                "Lançar comissão"
                            })
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("stop-editing-commission")
                            .label(if self.editing.is_some() {
                                "Descartar alterações"
                            } else {
                                "Cancelar"
                            })
                            .ghost()
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_form(window, cx)),
                            ),
                    ),
            )
            .children(self.form.as_ref().map(|outcome| notice(outcome, cx)))
            .into_any_element()
    }
}
