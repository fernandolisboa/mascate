//! The last step: what the product brought, by Promotion Channel, against what
//! the owner spent on it.

use std::collections::HashSet;

use gpui_kit::component::{StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, Window, div};
use mascate_affiliate::{
    ClickReport, Commission, CommissionFilter, CommissionGroup, CommissionReport, GroupOrder,
    LinkClicks,
};
use mascate_kernel::{ChannelSpend, RecordId};

use super::GuidedFlowScreen;
use super::progress::{Underway, paid};
use crate::affiliate::{self, affiliate};
use crate::appearance::{Tokens, look};
use crate::commission_dashboard::{money_text, pause_text, profit_ink, roas_text};
use crate::destination;
use crate::kit::{self, figure};
use crate::preferences;
use crate::promotion_spends::{self, promotion_spends};
use crate::table::table_row;

/// What the Resultado step read for the period.
#[derive(Default)]
pub(super) struct Results {
    pub(super) reports: Vec<CommissionReport>,
    pub(super) clicks: Vec<LinkClicks>,
    pub(super) commissions: Vec<Commission>,
}

/// The figures of the product's own group.
fn product_figures(
    group: &CommissionGroup<String>,
    clicks: u64,
    shortened: bool,
    t: &Tokens,
) -> Vec<Div> {
    let mut figures = vec![
        figure("Cliques", clicks_text(clicks, shortened), t),
        figure("Vendas", group.sales.to_string(), t),
        figure("Ganho", group.totals.earned().to_pt_br(), t),
        figure("Pendente", group.totals.pending.to_pt_br(), t),
    ];
    if !group.spent.amount().is_zero() {
        figures.extend([
            figure("Gasto", group.spent.to_pt_br(), t),
            figure("Lucro", money_text(group.profit()), t)
                .text_color(profit_ink(group.profit(), t)),
            figure("ROAS", roas_text(group.roas()), t),
            figure(
                "Lucro se as pendentes aprovarem",
                money_text(group.profit_if_pending_approve()),
                t,
            )
            .text_color(profit_ink(group.profit_if_pending_approve(), t)),
        ]);
    }
    figures
}

/// The clicks, or a dash when no link of the product has a Short Link to
/// count them.
fn clicks_text(clicks: u64, shortened: bool) -> String {
    if shortened {
        clicks.to_string()
    } else {
        "–".into()
    }
}

impl GuidedFlowScreen {
    /// Reads the period's Commissions, spends and clicks for Resultado, as
    /// Afiliação sums them for the Work Context.
    pub(super) fn read_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(affiliate), Some(spending)) = (affiliate(cx), promotion_spends(cx)) else {
            return;
        };
        let during = self.span.read(cx).during();
        let days = self.span.read(cx).days();
        let context = preferences::work_context(cx);
        self.result_reads += 1;
        let read = self.result_reads;
        let working = cx.background_executor().spawn(async move {
            let commissions = affiliate
                .commissions(&CommissionFilter {
                    statuses: Vec::new(),
                    sold: during.clone(),
                })
                .await
                .map_err(|e| affiliate::failure(&e))?;
            let links = affiliate
                .links()
                .await
                .map_err(|e| affiliate::failure(&e))?;
            let clicks = affiliate
                .link_clicks(during)
                .await
                .map_err(|e| affiliate::failure(&e))?;
            let spent: Vec<ChannelSpend> = spending
                .spent(days)
                .await
                .map_err(|e| promotion_spends::failure(&e))?;
            let spends = context.spends_in(&spent, &commissions, &links);
            let shown: Vec<Commission> = commissions
                .into_iter()
                .filter(|commission| context.shows_platform(commission.platform))
                .collect();
            Ok::<_, String>(Results {
                reports: CommissionReport::of(&shown, &spends, GroupOrder::Earned),
                clicks,
                commissions: shown,
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let results = working.await;
            let _ = this.update(cx, |this, cx| {
                if this.result_reads == read {
                    this.results = Some(results);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn render_result(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let Some(current) = self.current() else {
            return div().into_any_element();
        };
        let body = match &self.results {
            None => div()
                .text_sm()
                .text_color(t.text2)
                .child("Lendo o resultado…")
                .into_any_element(),
            Some(Err(error)) => kit::error_notice(error.clone(), cx).into_any_element(),
            Some(Ok(results)) => self.render_figures(current, results, &t),
        };
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_center()
                    .child(div().text_sm().text_color(t.text2).child("Período"))
                    .child(self.span.clone()),
            )
            .child(body)
            .when(
                !current.links.iter().any(|link| link.short.is_some()),
                |step| {
                    step.child(div().text_sm().text_color(t.text2).child(
                        "Sem link curto, o app não conta os cliques: use \"Encurtar no Short.io\" \
                     no passo Link, onde os termos permitem.",
                    ))
                },
            )
            .child(div().text_xs().text_color(t.text2).child(destination::text(
                "Ganho soma as comissões aprovadas e pagas do produto; lucro é o ganho menos a \
                 parte dele no gasto dos canais, e ROAS é o ganho dividido pelo gasto, como em \
                 Afiliação. Os cliques contam só no link curto. O app só sugere pausar: nada é \
                 pausado daqui.",
                cx,
            )))
            .into_any_element()
    }

    fn render_figures(&self, current: &Underway, results: &Results, t: &Tokens) -> AnyElement {
        let ids: HashSet<RecordId> = current.links.iter().map(|link| link.id).collect();
        let clicks: u64 = ClickReport::of(&results.clicks, &results.commissions)
            .by_link
            .iter()
            .filter(|group| ids.contains(&group.of))
            .map(|group| group.clicks)
            .sum();
        let shortened = current.links.iter().any(|link| link.short.is_some());
        let mut blocks: Vec<AnyElement> = Vec::new();
        for report in &results.reports {
            let product = report
                .by_product
                .iter()
                .find(|group| group.of == current.product);
            let figures = match product {
                Some(group) => product_figures(group, clicks, shortened, t),
                None => vec![
                    figure("Cliques", clicks_text(clicks, shortened), t),
                    figure("Vendas", "0", t),
                ],
            };
            let channels: Vec<AnyElement> = report
                .by_channel
                .iter()
                .filter(|group| {
                    group.of.is_some_and(|channel| {
                        current.links.iter().any(|link| link.channel == channel)
                            && self.channel(channel).is_some_and(|c| paid(c.kind))
                    })
                })
                .map(|group| self.channel_line(group, t))
                .collect();
            blocks.push(
                v_flex()
                    .gap_2()
                    .when(results.reports.len() > 1, |block| {
                        block.child(
                            div()
                                .text_sm()
                                .font_medium()
                                .child(format!("Em {}", report.currency.code())),
                        )
                    })
                    .when(product.is_none(), |block| {
                        block.child(
                            div()
                                .text_sm()
                                .text_color(t.text2)
                                .child("Nenhuma venda deste produto no período."),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_stretch()
                            .gap_3()
                            .children(figures),
                    )
                    .children(channels)
                    .into_any_element(),
            );
        }
        if blocks.is_empty() {
            blocks.push(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(t.text2)
                            .child("Nenhuma venda nem gasto no período."),
                    )
                    .child(h_flex().child(figure("Cliques", clicks_text(clicks, shortened), t)))
                    .into_any_element(),
            );
        }
        v_flex().gap_3().children(blocks).into_any_element()
    }

    /// A paid channel of the product: its spend, profit and ROAS, and the
    /// pause it suggests.
    fn channel_line(&self, group: &CommissionGroup<Option<RecordId>>, t: &Tokens) -> AnyElement {
        let channel = group.of.and_then(|id| self.channel(id));
        let name = channel.map_or_else(|| "canal apagado".to_owned(), |c| c.name.clone());
        let pause = group
            .suggests_pausing()
            .then(|| pause_text(channel.map(|channel| channel.kind)));
        table_row(t)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .font_medium()
                            .truncate()
                            .child(format!("Canal {name}")),
                    )
                    .child(div().text_xs().text_color(t.text2).child(format!(
                        "Gasto {} · ganho {} · lucro {} · ROAS {}",
                        group.spent.to_pt_br(),
                        group.totals.earned().to_pt_br(),
                        money_text(group.profit()),
                        roas_text(group.roas())
                    )))
                    .children(pause.map(|text| div().text_xs().text_color(t.danger).child(text))),
            )
            .into_any_element()
    }
}
