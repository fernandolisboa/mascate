//! Configurações › Vendas: how long before the dispatch time Hoje warns, and
//! how long the buyers' data stays.

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Entity, Window, div, px};
use mascate_commerce::OrderSettings;

use super::sync::tidy_buyer_data;
use super::{failure, orders};
use crate::appearance::look;
use crate::destination;
use crate::forms::{Outcome, input, notice};

/// Settings › Vendas › Pedidos: how often the app reads Orders and how long the
/// buyer's data stays.
pub struct OrderSettingsSection {
    every: Entity<InputState>,
    keep: Entity<InputState>,
    warn: Entity<InputState>,
    busy: bool,
    outcome: Option<Outcome>,
}

impl OrderSettingsSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let section = Self {
            every: input("5", window, cx),
            keep: input("90", window, cx),
            warn: input("24", window, cx),
            busy: false,
            outcome: None,
        };
        section.load(window, cx);
        section
    }

    fn load(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(orders) = orders(cx) else {
            return;
        };
        let reading = cx
            .background_executor()
            .spawn(async move { orders.settings().await.map_err(|e| failure(&e)) });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match read {
                    Ok(settings) => {
                        this.every.update(cx, |input, cx| {
                            input.set_value(settings.sync_every_minutes.to_string(), window, cx)
                        });
                        this.keep.update(cx, |input, cx| {
                            input.set_value(settings.keep_buyer_data_days.to_string(), window, cx)
                        });
                        this.warn.update(cx, |input, cx| {
                            let hours = settings.warn_before_dispatch_hours.to_string();
                            input.set_value(hours, window, cx)
                        });
                    }
                    Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(orders) = orders(cx) else {
            return;
        };
        let number = |field: &Entity<InputState>| field.read(cx).value().trim().parse::<u32>();
        let (Ok(every), Ok(keep), Ok(warn)) =
            (number(&self.every), number(&self.keep), number(&self.warn))
        else {
            self.outcome = Some(Outcome::Failed(
                "Digite os minutos entre os Syncs (1 a 60), os dias para guardar os dados do \
                 comprador (7 a 1825) e as horas de aviso antes do prazo de despacho (1 a 72)."
                    .into(),
            ));
            cx.notify();
            return;
        };
        let settings = OrderSettings {
            sync_every_minutes: every,
            keep_buyer_data_days: keep,
            warn_before_dispatch_hours: warn,
        };
        self.busy = true;
        self.outcome = None;
        let saving = cx.background_executor().spawn(async move {
            orders
                .save_settings(settings)
                .await
                .map_err(|e| failure(&e))
        });
        cx.spawn(async move |this, cx| {
            let saved = saving.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if saved.is_ok()
                    && let Some(tidying) = tidy_buyer_data(cx)
                {
                    tidying.detach();
                }
                this.outcome = Some(match saved {
                    Ok(()) => Outcome::Done(
                        format!(
                            "Salvo: Sync de pedidos a cada {every} min a partir do próximo, \
                             dados do comprador por {keep} dias e aviso de despacho {warn} h \
                             antes do prazo."
                        )
                        .into(),
                    ),
                    Err(error) => Outcome::Failed(error.into()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for OrderSettingsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .w(px(260.))
                .child(div().text_sm().font_medium().child(label))
                .child(Input::new(input).small())
        };
        v_flex()
            .gap_3()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(div().text_sm().text_color(t.text2).child(destination::text(
                "Com o app aberto ou na bandeja, os pedidos de cada canal de venda conectado chegam \
                 por Sync: ao abrir o app (cobrindo o tempo em que ficou fechado) e depois a cada \
                 intervalo. Do comprador o app guarda só apelido, nome de quem recebe e endereço de entrega, \
                 e apaga esses dados e as etiquetas em PDF dos pedidos mais antigos que o prazo. Pedidos a despachar \
                 aparecem em Hoje quando o prazo chega perto, e atrasados quando passa.", cx)))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_end()
                    .child(field("Sync a cada (minutos)", &self.every))
                    .child(field("Guardar dados do comprador (dias)", &self.keep))
                    .child(field(
                        "Avisar antes do prazo de despacho (horas)",
                        &self.warn,
                    ))
                    .child(
                        Button::new("save-order-settings")
                            .label("Salvar")
                            .outline()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
            .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
    }
}
