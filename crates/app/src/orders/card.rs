//! One Order in Pedidos: a card with what was sold, where it stands and its
//! margin, plus what it asks of the owner; a click opens the rest, its
//! lines, its buyer and the margin Fee by Fee.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Hsla, SharedString, div, px};
use mascate_commerce::{
    LineStock, Order, OrderLine, OrderStatus, Receiver, ReturnReceipt, ShipmentStatus, StockShort,
};
use mascate_kernel::SalesChannelKind;

use super::{OrdersScreen, asks_to_buy, due_tag, on_order_text, sold_text};
use crate::appearance::{Tokens, look};
use crate::catalog;
use crate::destination;
use crate::keyboard;
use crate::kit;
use crate::purchases::{BuyForSale, units_text};
use crate::sales;
use crate::sales_channels;
use crate::shopee_seller;
use crate::stock::product_label;

impl OrdersScreen {
    pub(super) fn render_order(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let order = &self.orders[index];
        let id = order.id;
        let open = self.open.contains(&id);
        let detail = open.then(|| self.render_detail(order, cx));
        // Closed, the card still shows what a line asks for, and names the
        // line where the title above does not say it by itself.
        let named = open || order.lines.len() > 1;
        let lines: Vec<AnyElement> = order
            .lines
            .iter()
            .filter(|line| open || asks_attention(line))
            .map(|line| self.render_line(line, named, cx))
            .collect();
        let margin = self.margins.get(&id).filter(|_| open);
        v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(self.render_summary(index, order, open, cx))
            .children(detail)
            .children(lines)
            .children(margin.map(|margin| sales::margin_detail(margin, order.channel, cx)))
            .children(self.render_actions(index, order, cx))
            .into_any_element()
    }

    /// What was sold, where it stands and what it left, over one click that
    /// opens the rest.
    fn render_summary(
        &self,
        index: usize,
        order: &Order,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let id = order.id;
        let sold = &order.sold;
        let (status, ink) = standing(order, &t);
        let due = order
            .dispatch_due(chrono::Utc::now(), self.settings.dispatch_warning())
            .map(|due| due_tag(due, &t));
        let mut facts = vec![
            format!("Pedido {}", sold.id),
            catalog::day_and_time(sold.ordered_at),
        ];
        facts.extend(sold.buyer.as_ref().and_then(|buyer| buyer.nickname.clone()));
        let margin = self.margins.get(&id).map(|margin| {
            div()
                .text_xs()
                .text_color(sales::margin_ink(margin, &t))
                .child(sales::margin_line(margin))
        });
        keyboard::stop(
            h_flex()
                .id(("order", index))
                // Out to the card's edges and back, so its padding opens it too.
                .m_neg_3()
                .p_3()
                .gap_3()
                .items_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.open.remove(&id) {
                        this.open.insert(id);
                    }
                    cx.notify();
                }))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .truncate()
                                .child(sold_text(order)),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_x_2()
                                .gap_y_1()
                                .items_center()
                                .child(kit::tag(order.channel.name(), t.text2, cx))
                                .child(kit::tag(status, ink, cx))
                                .children(due.map(|(text, ink)| kit::tag(text, ink, cx)))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(t.text2)
                                        .child(facts.join(" · ")),
                                ),
                        ),
                )
                .child(
                    v_flex()
                        .flex_none()
                        .items_end()
                        .gap_1()
                        .child(div().font_medium().child(sold.total.to_pt_br()))
                        .children(margin),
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

    /// Who bought it and where it goes, with the cart it came in.
    fn render_detail(&self, order: &Order, cx: &App) -> AnyElement {
        let sold = &order.sold;
        let ships_itself = ships_itself(order.channel, cx);
        let buyer = match (&sold.buyer, order.buyer_data_erased_at) {
            (_, Some(at)) => format!(
                "Dados do comprador apagados em {} (prazo de {} dias)",
                catalog::day_and_time(at),
                self.settings.keep_buyer_data_days
            ),
            (Some(buyer), None) => {
                let mut parts: Vec<String> = buyer.nickname.iter().cloned().collect();
                if let Some(receiver) = &buyer.receiver {
                    parts.push(format!("para {}", receiver_text(receiver, ships_itself)));
                }
                parts.join(" · ")
            }
            // Amazon tells the address only to a seller with the role to
            // ship to its buyers.
            (None, None) if ships_itself => format!(
                "Endereço de entrega só no painel {}",
                sales_channels::of_channel(order.channel)
            ),
            (None, None) => "Comprador sem dados".into(),
        };
        v_flex()
            .gap_1()
            .text_sm()
            .child(buyer)
            .children(sold.pack.as_ref().map(|pack| {
                div()
                    .text_xs()
                    .text_color(look(cx).tokens.text2)
                    .child(format!("Carrinho {pack}"))
            }))
            .into_any_element()
    }

    /// The label to print, or the shipment to confirm, while the Order
    /// waits for dispatch, and the owner's word on units on their way back.
    fn render_actions(
        &self,
        index: usize,
        order: &Order,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = look(cx).tokens;
        let id = order.id;
        let channel = order.channel;
        let busy = self.working_on.is_some();
        let shipment = order
            .sold
            .shipment
            .as_ref()
            .filter(|_| order.sold.status != OrderStatus::Cancelled)
            .map(|shipment| shipment.status);
        let waiting = shipment == Some(ShipmentStatus::ReadyToShip);
        let invoice_first = shipment == Some(ShipmentStatus::AwaitingInvoice)
            && channel == SalesChannelKind::Shopee;
        let awaiting = order.units_awaiting_return();
        if !waiting && !invoice_first && awaiting == 0 {
            return None;
        }
        let ports = sales_channels::of(cx, channel);
        let prints_label = ports.as_ref().is_some_and(|ports| ports.labels.is_some());
        let confirms = ports
            .as_ref()
            .is_some_and(|ports| ports.shipments.is_some());
        let connected = self.connected_on(channel);
        let form = self
            .shipping
            .as_ref()
            .filter(|form| form.order == id && waiting && confirms);
        let key = |name: &'static str| (name, index);
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .when(waiting && confirms && form.is_none(), |row| {
                    row.child(
                        Button::new(key("open-shipment"))
                            .label("Confirmar envio")
                            .icon(IconName::Check)
                            .outline()
                            .small()
                            .disabled(busy || !connected)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_shipment(id, window, cx)
                            })),
                    )
                })
                .children(form.map(|form| {
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(div().w(px(160.)).child(Input::new(&form.carrier).small()))
                        .child(div().w(px(220.)).child(Input::new(&form.tracking).small()))
                        .child(
                            Button::new(key("confirm-shipment"))
                                .label(format!("Confirmar {}", sales_channels::on(channel)))
                                .primary()
                                .small()
                                .loading(self.working_on == Some(id))
                                .disabled(busy || !connected)
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_shipment(cx))),
                        )
                        .child(
                            Button::new(key("cancel-shipment"))
                                .label("Cancelar")
                                .ghost()
                                .small()
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.shipping = None;
                                    cx.notify();
                                })),
                        )
                }))
                .when(waiting && prints_label, |row| {
                    row.child(
                        Button::new(key("print-label"))
                            .label("Baixar etiqueta")
                            .icon(IconName::ArrowDown)
                            .outline()
                            .small()
                            .loading(self.working_on == Some(id))
                            .disabled(busy || !connected)
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.print_label(id, channel, cx)
                                }),
                            ),
                    )
                })
                .when(invoice_first, |row| {
                    row.child(div().text_sm().text_color(t.accent_text).child(
                        "A Shopee pede a NF-e antes do envio; a etiqueta sai depois que a nota \
                         for enviada.",
                    ))
                    .child(kit::external_link(
                        format!("seller-center-{index}"),
                        "Abrir a Central do Vendedor",
                        shopee_seller::SELLER_CENTER,
                        cx,
                    ))
                })
                .when(awaiting > 0, |row| {
                    row.child(div().text_sm().text_color(t.accent_text).child(format!(
                        "{} voltando. Quando chegar, confirme:",
                        units_text(awaiting)
                    )))
                    .child(
                        Button::new(key("return-in-stock"))
                            .label("Chegou, volta ao estoque")
                            .primary()
                            .small()
                            .loading(self.working_on == Some(id))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.receive_return(id, ReturnReceipt::BackInStock, cx)
                            })),
                    )
                    .child(
                        Button::new(key("return-unsellable"))
                            .label("Chegou sem condição de venda")
                            .ghost()
                            .small()
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.receive_return(id, ReturnReceipt::Unsellable, cx)
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_line(&self, line: &OrderLine, named: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let sold = &line.sold;
        let mut title = format!("{}× {}", sold.quantity, sold.title);
        if let Some(variation) = &sold.variation_name {
            title.push_str(&format!(" ({variation})"));
        }
        let on_order = self
            .on_order
            .iter()
            .find(|sale| sale.line.id == line.id)
            .filter(|_| line.stock == LineStock::Short(StockShort::OnOrder));
        let (stock, ink) = match on_order {
            Some(sale) => (on_order_text(sale), t.accent_text),
            None => self.stock_text(line, &t),
        };
        let buy = on_order.filter(|sale| asks_to_buy(sale)).map(|sale| {
            let sale = sale.clone();
            Button::new(SharedString::from(format!("buy-for-sale-{}", line.id)))
                .label("Comprar para este pedido")
                .icon(IconName::Plus)
                .primary()
                .small()
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(BuyForSale(sale.clone()))))
        });
        h_flex()
            .gap_3()
            .items_start()
            .justify_between()
            .pl_3()
            .border_l_2()
            .border_color(t.border)
            .child(
                v_flex()
                    .min_w_0()
                    .gap_0p5()
                    .when(named, |line| {
                        line.child(div().text_sm().truncate().child(title))
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(ink)
                            .child(destination::text(stock, cx)),
                    )
                    .children(buy.map(|button| h_flex().pt_1().child(button))),
            )
            .when(named, |line| {
                line.child(
                    div()
                        .flex_none()
                        .text_sm()
                        .text_color(t.text2)
                        .child(format!("{} cada", sold.unit_price.to_pt_br())),
                )
            })
            .into_any_element()
    }

    fn stock_text(&self, line: &OrderLine, t: &Tokens) -> (String, Hsla) {
        match line.stock {
            LineStock::Taken { product, .. } => {
                let (sku, _) = product_label(&self.products, product);
                let mut text = match line.sold.quantity {
                    1 => format!("1 unidade saiu do estoque de {sku}"),
                    units => format!("{units} unidades saíram do estoque de {sku}"),
                };
                let back = line.back;
                if back.restocked > 0 {
                    text.push_str(&format!("; {} de volta", units_text(back.restocked)));
                }
                if back.unsellable > 0 {
                    text.push_str(&format!(
                        "; {} sem condição de venda",
                        units_text(back.unsellable)
                    ));
                }
                if back.awaiting > 0 {
                    text.push_str(&format!("; {} voltando", units_text(back.awaiting)));
                    return (text, t.accent_text);
                }
                (text, t.success)
            }
            LineStock::Short(StockShort::NoListing) => (
                "Sem baixa: o anúncio ainda não está em Anúncios. Sincronize os anúncios e \
                 vincule-o a um produto; a baixa sai no próximo Sync."
                    .into(),
                t.danger,
            ),
            LineStock::Short(StockShort::NoProduct) => (
                "Sem baixa: o anúncio não está vinculado a um produto. Vincule em Anúncios; a \
                 baixa sai no próximo Sync."
                    .into(),
                t.danger,
            ),
            LineStock::Short(StockShort::NotEnoughStock) => (
                "Sem baixa: o estoque do app tem menos unidades do que as vendidas. Registre a \
                 entrada ou a contagem em Estoque; a baixa sai no próximo Sync."
                    .into(),
                t.danger,
            ),
            LineStock::Short(StockShort::OnOrder) => (
                "Sob encomenda: a baixa sai quando as unidades compradas entrarem no estoque."
                    .into(),
                t.accent_text,
            ),
            LineStock::BeforeFirstSync => (
                "Vendido antes do primeiro Sync de pedidos: o estoque já não tinha estas \
                 unidades."
                    .into(),
                t.text2,
            ),
            LineStock::Cancelled => ("Cancelado antes da baixa.".into(), t.text2),
            LineStock::Dropship => ("Enviado pelo fornecedor.".into(), t.text2),
        }
    }
}

/// Whether the owner ships the channel's Orders through a carrier of their
/// own, confirming each shipment in the app.
fn ships_itself(kind: SalesChannelKind, cx: &App) -> bool {
    sales_channels::of(cx, kind).is_some_and(|ports| ports.shipments.is_some())
}

/// "Ana Souza, São Paulo / SP", with the street and the CEP when the owner
/// ships the package themselves.
fn receiver_text(receiver: &Receiver, ships_itself: bool) -> String {
    let mut parts = vec![receiver.name.clone()];
    if ships_itself {
        parts.extend(receiver.address.clone());
    }
    let place: Vec<&str> = [receiver.city.as_deref(), receiver.state.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if !place.is_empty() {
        parts.push(place.join(" / "));
    }
    if ships_itself && let Some(zip_code) = &receiver.zip_code {
        parts.push(format!("CEP {zip_code}"));
    }
    parts.join(", ")
}

/// Whether the line asks something of the owner, or waits for units that
/// are still to come.
fn asks_attention(line: &OrderLine) -> bool {
    matches!(line.stock, LineStock::Short(_)) || line.back.awaiting > 0
}

/// Where the Order stands, in one tag: its shipment once it is paid.
fn standing(order: &Order, t: &Tokens) -> (String, Hsla) {
    let status = order.sold.status;
    match &order.sold.shipment {
        Some(shipment) if status == OrderStatus::Paid => {
            let mut text = shipment_name(shipment.status).to_owned();
            if let Some(by) = order.dispatch_by() {
                text.push_str(&format!(" até {}", catalog::day_and_time(by)));
            }
            (text, shipment_ink(shipment.status, t))
        }
        _ => (status_name(status).to_owned(), status_ink(status, t)),
    }
}

fn status_name(status: OrderStatus) -> &'static str {
    match status {
        OrderStatus::AwaitingPayment => "Aguardando pagamento",
        OrderStatus::Paid => "Pago",
        OrderStatus::Cancelled => "Cancelado",
    }
}

fn status_ink(status: OrderStatus, t: &Tokens) -> Hsla {
    match status {
        OrderStatus::Paid => t.success,
        OrderStatus::AwaitingPayment => t.accent_text,
        OrderStatus::Cancelled => t.text2,
    }
}

fn shipment_name(status: ShipmentStatus) -> &'static str {
    match status {
        ShipmentStatus::Pending => "Envio pendente",
        ShipmentStatus::ReadyToShip => "Despachar",
        ShipmentStatus::AwaitingInvoice => "Aguardando NF-e",
        ShipmentStatus::Shipped => "Enviado",
        ShipmentStatus::Delivered => "Entregue",
        ShipmentStatus::NotDelivered => "Não entregue",
        ShipmentStatus::Cancelled => "Envio cancelado",
    }
}

fn shipment_ink(status: ShipmentStatus, t: &Tokens) -> Hsla {
    match status {
        ShipmentStatus::ReadyToShip | ShipmentStatus::AwaitingInvoice => t.accent_text,
        ShipmentStatus::Delivered => t.success,
        ShipmentStatus::NotDelivered => t.danger,
        ShipmentStatus::Pending | ShipmentStatus::Shipped | ShipmentStatus::Cancelled => t.text2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_receiver_shows_the_whole_address_when_the_owner_ships_the_package() {
        let receiver = Receiver {
            name: "Ana Souza".into(),
            address: Some("Rua das Flores, 123, apto 4".into()),
            city: Some("São Paulo".into()),
            state: Some("SP".into()),
            zip_code: Some("01310-100".into()),
        };

        assert_eq!(receiver_text(&receiver, false), "Ana Souza, São Paulo / SP");
        assert_eq!(
            receiver_text(&receiver, true),
            "Ana Souza, Rua das Flores, 123, apto 4, São Paulo / SP, CEP 01310-100"
        );
    }
}
