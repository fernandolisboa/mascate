//! The price of a Listing (#19): the Price Suggestion from the target margin
//! and the simulator. A price reaches the Sales Channel only when the owner
//! sends it.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Subscription, Window, div};
use mascate_catalog::Product;
use mascate_commerce::{
    Listing, PriceBreakdown, PriceScenario, PriceSuggestion, PricingError, SaleFee,
};
use mascate_kernel::{Money, Percentage, RecordId, SalesChannelKind, parse_amount};
use rust_decimal::Decimal;

use super::ListingsScreen;
use super::wording::{channel_failure, send_to};
use crate::appearance::look;
use crate::catalog;
use crate::controls::{Button, Input};
use crate::destination;
use crate::failures;
use crate::forms::{Outcome, amount_text, input, notice, percent_text};
use crate::kit;
use crate::pricing;
use crate::repricing::RepricingPanel;
use crate::sales_channels;
use crate::table::scaled;

/// A listing's price, open below its row.
pub(super) struct PricePanel {
    pub(super) listing: RecordId,
    pub(super) loading: bool,
    /// Its Automatic Repricing and price history (#135).
    pub(super) repricing: Entity<RepricingPanel>,
    pub(super) _repricing_changes: Subscription,
    /// Today's sale, where the simulator starts, or why there is none.
    pub(super) today: Option<Result<PriceScenario, String>>,
    /// The Price Suggestion, or why there is none.
    pub(super) suggestion: Option<Result<PriceSuggestion, String>>,
}

/// The simulator's fields, one per part of the sale.
pub(super) struct Simulator {
    pub(super) price: Entity<InputState>,
    pub(super) discount: Entity<InputState>,
    pub(super) fee_rate: Entity<InputState>,
    pub(super) fee_fixed: Entity<InputState>,
    pub(super) shipping: Entity<InputState>,
    pub(super) ads: Entity<InputState>,
    pub(super) tax: Entity<InputState>,
    pub(super) cost: Entity<InputState>,
}

impl Simulator {
    pub(super) fn new(window: &mut Window, cx: &mut Context<ListingsScreen>) -> Self {
        Self {
            price: input("0,00", window, cx),
            discount: input("0", window, cx),
            fee_rate: input("0", window, cx),
            fee_fixed: input("0,00", window, cx),
            shipping: input("0,00", window, cx),
            ads: input("0,00", window, cx),
            tax: input("0", window, cx),
            cost: input("0,00", window, cx),
        }
    }

    pub(super) fn fields(&self) -> [&Entity<InputState>; 8] {
        [
            &self.price,
            &self.discount,
            &self.fee_rate,
            &self.fee_fixed,
            &self.shipping,
            &self.ads,
            &self.tax,
            &self.cost,
        ]
    }

    fn fill(&self, sale: &PriceScenario, window: &mut Window, cx: &mut App) {
        let values = [
            amount_text(sale.price),
            percent_text(sale.discount),
            percent_text(sale.sale_fee.rate),
            amount_text(sale.sale_fee.fixed),
            amount_text(sale.shipping),
            amount_text(sale.ads),
            percent_text(sale.tax),
            amount_text(sale.cost),
        ];
        for (field, value) in self.fields().into_iter().zip(values) {
            field.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    /// The sale as typed, in the currency of `like`; `None` while a field
    /// is not a number.
    fn read(&self, like: &PriceScenario, cx: &App) -> Option<PriceScenario> {
        let currency = like.price.currency();
        let money = |field: &Entity<InputState>| {
            parse_amount(&field.read(cx).value())
                .filter(|amount| !amount.is_sign_negative())
                .map(|amount| Money::new(amount, currency))
        };
        let rate = |field: &Entity<InputState>| Percentage::parse(&field.read(cx).value());
        Some(PriceScenario {
            price: money(&self.price)?,
            discount: rate(&self.discount)?,
            sale_fee: SaleFee {
                rate: rate(&self.fee_rate)?,
                fixed: money(&self.fee_fixed)?,
            },
            shipping: money(&self.shipping)?,
            ads: money(&self.ads)?,
            tax: rate(&self.tax)?,
            cost: money(&self.cost)?,
        })
    }
}

/// "R$ 91,67 − tarifa R$ 12,83 − frete R$ 20,00 − …": where the money of a
/// sale goes.
pub(crate) fn breakdown_line(sale: &PriceBreakdown, cx: &App) -> gpui_kit::Div {
    let t = look(cx).tokens;
    div().text_xs().text_color(t.text2).child(format!(
        "{} − tarifa {} − frete {} − Ads {} − imposto {} − custo {} = margem {} ({})",
        sale.sale_price.to_pt_br(),
        sale.sale_fee.to_pt_br(),
        sale.shipping.to_pt_br(),
        sale.ads.to_pt_br(),
        sale.tax.to_pt_br(),
        sale.cost.to_pt_br(),
        sale.margin.amount.to_pt_br(),
        sale.margin.percent_to_pt_br(),
    ))
}

/// Why a listing has no price to work out, as the owner reads it.
pub(crate) fn price_failure(
    error: &PricingError,
    kind: SalesChannelKind,
    listing: RecordId,
    products: &[Product],
) -> String {
    let sku = |id: RecordId| {
        products
            .iter()
            .find(|product| product.id == id)
            .map(|product| product.sku.to_string())
            .unwrap_or_else(|| "do anúncio".into())
    };
    match error {
        PricingError::Listing(error) => channel_failure(kind, error),
        PricingError::Closed => format!("O anúncio está encerrado {}.", sales_channels::on(kind)),
        PricingError::NotLinked(id) if *id == listing => {
            "Vincule o anúncio a um produto para ter o custo.".into()
        }
        PricingError::NotLinked(_) => "Uma variação deste anúncio está sem produto; vincule-a \
             antes, porque o preço vale para todas as variações."
            .into(),
        PricingError::NoCost(product) => format!(
            "O produto {} ainda não entrou no estoque, então não tem custo médio. Registre o \
             recebimento em Compras.",
            sku(*product)
        ),
        PricingError::NoFeeBasis => format!(
            "{} não informou a categoria ou o tipo do anúncio; sincronize de novo.",
            sales_channels::opening(kind)
        ),
        PricingError::Unreachable => "Nenhum preço chega à margem alvo: tarifa, imposto e \
             margem alvo somam 100% ou mais. Baixe a margem alvo na ficha do produto ou em \
             Configurações › Vendas › Preços e margens."
            .into(),
        PricingError::Unsettled => format!(
            "A tarifa {} mudou a cada preço consultado; use o simulador.",
            sales_channels::of_channel(kind)
        ),
        PricingError::InvalidTarget => pricing::target_failure(error),
        PricingError::Currencies(_) => "O custo e o preço estão em moedas diferentes.".into(),
        PricingError::Platform(error) => sales_channels::failure(kind, error),
        PricingError::Stock(_) | PricingError::Unreadable(_) | PricingError::Sql(_) => {
            failures::technical("Não consegui ler ou gravar no banco", error)
        }
    }
}

impl ListingsScreen {
    /// Opens the listing's price below its row: today's sale, with the
    /// channel's fee at today's price, in the simulator, and the Price
    /// Suggestion. Nothing is sent to the channel.
    pub(super) fn open_price(
        &mut self,
        listing: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some((kind, channel)), Some(pricing), Some(taxes), Some(catalog)) = (
            self.channel_of(listing, cx),
            pricing::pricing(cx),
            pricing::taxes(cx),
            catalog::catalog(cx),
        ) else {
            return;
        };
        self.step = None;
        self.on_order_form = None;
        self.outcome = None;
        self.row_outcome = None;
        let products = self.products.clone();
        let repricing = cx.new(|cx| RepricingPanel::new(listing, kind, products, window, cx));
        // The price buttons follow whether repricing is on.
        let repricing_changes = cx.observe(&repricing, |_, _, cx| cx.notify());
        self.price = Some(PricePanel {
            listing,
            loading: true,
            repricing,
            _repricing_changes: repricing_changes,
            today: None,
            suggestion: None,
        });
        let reading = cx.background_executor().spawn(async move {
            let assumptions = pricing::assumptions(&catalog, &taxes).await?;
            let today = pricing.today(listing, channel.as_ref(), assumptions).await;
            let suggestion = match today {
                Ok(_) => Some(
                    pricing
                        .suggest(listing, channel.as_ref(), assumptions)
                        .await,
                ),
                Err(_) => None,
            };
            Ok::<_, String>((today, suggestion))
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(panel) = this.price.as_mut().filter(|panel| panel.listing == listing)
                else {
                    return;
                };
                panel.loading = false;
                match read {
                    Ok((today, suggestion)) => {
                        if let Ok(sale) = &today {
                            this.simulator.fill(sale, window, cx);
                        }
                        let products = &this.products;
                        let why =
                            |error: PricingError| price_failure(&error, kind, listing, products);
                        let panel = this.price.as_mut().expect("still open");
                        panel.today = Some(today.map_err(why));
                        panel.suggestion = suggestion.map(|found| found.map_err(why));
                    }
                    Err(error) => panel.today = Some(Err(error)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn close_price(&mut self, cx: &mut Context<Self>) {
        self.price = None;
        self.row_outcome = None;
        cx.notify();
    }

    /// Takes the suggested sale into the simulator.
    fn simulate_suggestion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Ok(suggestion)) = self.price.as_ref().and_then(|p| p.suggestion.as_ref()) {
            self.simulator.fill(&suggestion.suggested, window, cx);
        }
        cx.notify();
    }

    /// Sends `price` to the listing's channel for it and its variations:
    /// only ever on the owner's click.
    fn send_price(
        &mut self,
        listing: RecordId,
        price: Money,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((kind, channel)) = self.channel_of(listing, cx) else {
            return;
        };
        self.row_outcome = None;
        self.run(
            window,
            cx,
            move |listings, _| async move {
                listings
                    .change_price(listing, price, channel.as_ref())
                    .await
                    .map(Some)
                    .map_err(|e| channel_failure(kind, &e))
            },
            move |this, changed: Vec<Listing>, _, _| {
                this.price = None;
                let price = price.rounded().to_pt_br();
                let to = sales_channels::to(kind);
                let mut done = match changed.len() {
                    0 | 1 => format!("Preço de {price} enviado {to}."),
                    count => {
                        format!(
                            "Preço de {price} enviado {to} para as {count} variações do anúncio."
                        )
                    }
                };
                if changed.iter().any(|listing| listing.sent_price.is_some()) {
                    done.push_str(&format!(
                        " {} aplica o preço depois; o próximo Sync confirma.",
                        sales_channels::opening(kind)
                    ));
                }
                this.outcome = Some(Outcome::Done(done.into()));
            },
        );
    }

    fn send_simulated(&mut self, listing: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let like = self
            .price
            .as_ref()
            .and_then(|panel| panel.today.as_ref())
            .and_then(|today| today.as_ref().ok())
            .copied();
        match like.and_then(|like| self.simulator.read(&like, cx)) {
            Some(sale) if sale.price.rounded().amount() > Decimal::ZERO => {
                self.send_price(listing, sale.price, window, cx)
            }
            _ => {
                self.row_outcome = Some(Outcome::Failed(
                    "Digite um preço maior que zero e números em todos os campos.".into(),
                ));
                cx.notify();
            }
        }
    }

    pub(super) fn render_price(&self, panel: &PricePanel, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let listing = panel.listing;
        let kind = self.kind_of(listing);
        let repriced = panel.repricing.read(cx).is_repriced();
        let mut body = v_flex().gap_3();
        if panel.loading {
            body = body.child(div().text_sm().text_color(t.text2).child(format!(
                "Consultando a tarifa {} para o preço de hoje e o sugerido…",
                sales_channels::of_channel(kind)
            )));
        }
        if let Some(Err(error)) = &panel.today {
            body = body.child(kit::error_notice(error.clone(), cx));
        }
        match &panel.suggestion {
            Some(Ok(suggestion)) => {
                let product = self
                    .product(suggestion.product)
                    .map(|product| product.sku.to_string())
                    .unwrap_or_default();
                let target = format!(
                    "margem alvo de {} ({}) para {product}",
                    suggestion.target.margin.to_pt_br(),
                    if suggestion.target.own {
                        "do produto"
                    } else {
                        "padrão"
                    }
                );
                let today = suggestion.current.breakdown().ok().map(|today| {
                    format!(
                        "Hoje: {} com margem de {} ({}).",
                        suggestion.current.price.to_pt_br(),
                        today.margin.amount.to_pt_br(),
                        today.margin.percent_to_pt_br()
                    )
                });
                let shared = (suggestion.listings.len() > 1).then(|| {
                    format!(
                        "O preço vale para as {} variações do anúncio; sugerido pelo produto que \
                         precisa do preço mais alto.",
                        suggestion.listings.len()
                    )
                });
                let price = suggestion.price;
                body = body.child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_baseline()
                                .child(div().text_sm().text_color(t.text2).child("Preço sugerido"))
                                .child(div().text_xl().font_semibold().child(price.to_pt_br()))
                                .child(div().text_sm().text_color(t.text2).child(target)),
                        )
                        .children(
                            suggestion
                                .suggested
                                .breakdown()
                                .ok()
                                .map(|sale| breakdown_line(&sale, cx)),
                        )
                        .children(today.into_iter().chain(shared).map(|text| {
                            div()
                                .text_xs()
                                .text_color(t.text2)
                                .child(destination::text(text, cx))
                        }))
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .pt_1()
                                .when(repriced, |row| {
                                    row.child(div().text_xs().text_color(t.text2).child(
                                        "A reprecificação automática cuida do preço deste \
                                         anúncio; desligue-a abaixo para aprovar um preço seu.",
                                    ))
                                })
                                .when(!repriced, |row| {
                                    row.child(
                                        Button::new("approve-price")
                                            .label(format!(
                                                "Aprovar e enviar {} {}",
                                                price.to_pt_br(),
                                                send_to(kind)
                                            ))
                                            .icon(IconName::Check)
                                            .primary()
                                            .small()
                                            .loading(self.busy)
                                            .disabled(self.busy)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.send_price(listing, price, window, cx)
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("simulate-suggestion")
                                        .label("Levar ao simulador")
                                        .outline()
                                        .small()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.simulate_suggestion(window, cx)
                                        })),
                                ),
                        ),
                );
            }
            Some(Err(error)) => {
                body = body.child(kit::info_notice(
                    format!("Sem sugestão de preço. {error}"),
                    cx,
                ));
            }
            None => {}
        }
        if let Some(Ok(like)) = &panel.today {
            body = body.child(self.render_simulator(listing, like, repriced, cx));
        }
        body = body.child(panel.repricing.clone());
        v_flex()
            .gap_2()
            .pt_3()
            .border_t(t.border_width)
            .border_color(t.frame)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().font_medium().child("Preço"))
                    .child(
                        Button::new("close-price")
                            .label("Fechar")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.close_price(cx))),
                    ),
            )
            .child(body)
            .children(self.row_outcome.as_ref().map(|outcome| notice(outcome, cx)))
            .into_any_element()
    }

    fn render_simulator(
        &self,
        listing: RecordId,
        like: &PriceScenario,
        repriced: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let kind = self.kind_of(listing);
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .w(scaled(120.))
                .child(div().text_xs().font_medium().child(label))
                .child(Input::new(input).small())
        };
        let s = &self.simulator;
        let simulated = s.read(like, cx);
        let result = match simulated.as_ref().map(PriceScenario::breakdown) {
            Some(Ok(sale)) => {
                let ink = if sale.margin.amount.is_negative() {
                    t.danger
                } else {
                    t.success
                };
                v_flex()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_baseline()
                            .child(div().text_sm().text_color(t.text2).child("Margem"))
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(ink)
                                    .child(sale.margin.amount.to_pt_br()),
                            )
                            .child(
                                div()
                                    .font_medium()
                                    .text_color(ink)
                                    .child(sale.margin.percent_to_pt_br()),
                            ),
                    )
                    .child(breakdown_line(&sale, cx))
            }
            _ => v_flex().child(div().text_sm().text_color(t.danger).child(
                "Digite números em todos os campos: valores como 89,90 e porcentagens de 0 a 100.",
            )),
        };
        let send = simulated.map(|sale| sale.price.rounded());
        v_flex()
            .gap_2()
            .child(div().font_medium().child("Simulador"))
            .child(div().text_xs().text_color(t.text2).child(
                "Começa com a venda de hoje: tarifa do canal no preço de hoje, frete \
                 estimado a partir de R$ 79,00, imposto das configurações e custo médio do \
                 estoque. Mexa em qualquer parte para ver a margem; a tarifa não é consultada \
                 de novo.",
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(field("Preço (R$)", &s.price))
                    .child(field("Desconto (%)", &s.discount))
                    .child(field("Tarifa (%)", &s.fee_rate))
                    .child(field("Tarifa fixa (R$)", &s.fee_fixed))
                    .child(field("Frete (R$)", &s.shipping))
                    .child(field("Ads por venda (R$)", &s.ads))
                    .child(field("Imposto (%)", &s.tax))
                    .child(field("Custo (R$)", &s.cost)),
            )
            .child(result)
            .child(
                h_flex().child(
                    Button::new("send-simulated")
                        .label(match send {
                            Some(price) => {
                                format!("Enviar {} {}", price.to_pt_br(), send_to(kind))
                            }
                            None => format!("Enviar {}", send_to(kind)),
                        })
                        .outline()
                        .small()
                        .disabled(self.busy || repriced || send.is_none())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.send_simulated(listing, window, cx)
                        })),
                ),
            )
            .into_any_element()
    }
}
