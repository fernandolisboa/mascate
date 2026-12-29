use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Hsla, SharedString, Subscription, Window, div};

use crate::affiliation_alerts::AffiliationAlertsArea;
use crate::appearance::{Tokens, look};
use crate::attention::counted;
use crate::background::BackgroundFailuresArea;
use crate::backups;
use crate::event_alerts::EventAlertsArea;
use crate::kit;
use crate::layout;
use crate::low_stock::LowStockArea;
use crate::on_order_risk::OnOrderRiskArea;
use crate::order_alerts::OrderAlertsArea;
use crate::parts::{Place, ScreenParts};
use crate::preferences;
use crate::question_alerts::QuestionAlertsArea;
use crate::reminders::RemindersArea;
use crate::reputation_alerts::ReputationAlertsArea;
use crate::updates::UpdateNotice;
use crate::work_context::WorkContext;

/// One part of Hoje that may need attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Area {
    Background,
    Orders,
    Questions,
    OnOrderRisk,
    LowStock,
    Affiliations,
    Reputation,
    SalesEvents,
}

impl Area {
    /// In the order Hoje shows them: what costs a sale or a deadline first,
    /// what is only good to know last.
    const ALL: [Area; 8] = [
        Area::Background,
        Area::Orders,
        Area::Questions,
        Area::OnOrderRisk,
        Area::LowStock,
        Area::Affiliations,
        Area::Reputation,
        Area::SalesEvents,
    ];

    fn ink(self, t: &Tokens) -> Hsla {
        match self {
            Area::Background => t.danger,
            _ => t.accent_text,
        }
    }

    /// How `count` of what the area shows reads in the summary at the top.
    fn summed(self, count: usize) -> String {
        counted([(
            count,
            match self {
                Area::Background => ["falha", "falhas"],
                Area::Orders => ["pedido", "pedidos"],
                Area::Questions => ["pergunta", "perguntas"],
                Area::OnOrderRisk => ["risco na reputação", "riscos na reputação"],
                Area::LowStock => ["produto com estoque baixo", "produtos com estoque baixo"],
                Area::Affiliations => ["afiliação", "afiliações"],
                Area::Reputation => ["aviso de reputação", "avisos de reputação"],
                Area::SalesEvents => ["data de venda", "datas de venda"],
            },
        )])
    }

    /// Whether the area shows in `context` (ADR 0037, decision 3): an area
    /// wherever its screen does, and always the Sales Events, which every
    /// seller and affiliate plans around, and what failed in the background,
    /// which picks what to show by itself.
    fn shows_in(self, context: WorkContext) -> bool {
        match self {
            Area::Orders => Place::Orders.shows_in(context),
            Area::Questions => Place::Questions.shows_in(context),
            Area::Reputation | Area::OnOrderRisk => Place::Reputation.shows_in(context),
            Area::LowStock => Place::Stock.shows_in(context),
            Area::Affiliations => Place::Prospects.shows_in(context),
            Area::Background | Area::SalesEvents => true,
        }
    }
}

/// The first screen: what needs attention today (what failed in the
/// background and the logins to redo, Orders to dispatch or
/// returns to receive, questions waiting for an answer, tools the
/// Reputation unlocked, low Reviews, the Reputation close to losing the
/// green while On-Order Listings sell, low stock, Affiliation Requests to
/// follow up and the Sales Events inside their lead time), summed up in one
/// line, a newer version of the app at its top and the Reminders at its
/// foot. A Platform's Work Context shows only its own
/// besides what belongs to everyone.
pub struct Home {
    /// Why the database is not ready, if it isn't.
    problem: Option<SharedString>,
    update: Entity<UpdateNotice>,
    pub background: Entity<BackgroundFailuresArea>,
    pub order_alerts: Entity<OrderAlertsArea>,
    pub question_alerts: Entity<QuestionAlertsArea>,
    pub reputation_alerts: Entity<ReputationAlertsArea>,
    on_order_risk: Entity<OnOrderRiskArea>,
    pub low_stock: Entity<LowStockArea>,
    pub affiliation_alerts: Entity<AffiliationAlertsArea>,
    pub event_alerts: Entity<EventAlertsArea>,
    reminders: Entity<RemindersArea>,
    _subscriptions: Vec<Subscription>,
}

impl Home {
    pub fn new(problem: Option<SharedString>, cx: &mut Context<Self>) -> Self {
        let background = cx.new(BackgroundFailuresArea::new);
        let low_stock = cx.new(LowStockArea::new);
        let order_alerts = cx.new(OrderAlertsArea::new);
        let question_alerts = cx.new(QuestionAlertsArea::new);
        let reputation_alerts = cx.new(ReputationAlertsArea::new);
        let on_order_risk = cx.new(OnOrderRiskArea::new);
        let affiliation_alerts = cx.new(AffiliationAlertsArea::new);
        let event_alerts = cx.new(EventAlertsArea::new);
        // Whether anything needs attention decides what the screen shows.
        let subscriptions = vec![
            cx.observe(&background, |_, _, cx| cx.notify()),
            cx.observe(&low_stock, |_, _, cx| cx.notify()),
            cx.observe(&order_alerts, |_, _, cx| cx.notify()),
            cx.observe(&question_alerts, |_, _, cx| cx.notify()),
            cx.observe(&reputation_alerts, |_, _, cx| cx.notify()),
            cx.observe(&on_order_risk, |_, _, cx| cx.notify()),
            cx.observe(&affiliation_alerts, |_, _, cx| cx.notify()),
            cx.observe(&event_alerts, |_, _, cx| cx.notify()),
        ];
        Self {
            problem,
            update: cx.new(UpdateNotice::new),
            background,
            order_alerts,
            question_alerts,
            reputation_alerts,
            on_order_risk,
            low_stock,
            affiliation_alerts,
            event_alerts,
            reminders: cx.new(RemindersArea::new),
            _subscriptions: subscriptions,
        }
    }

    /// Reads what needs attention again, as when the screen comes into view.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.background.update(cx, BackgroundFailuresArea::refresh);
        self.order_alerts.update(cx, OrderAlertsArea::refresh);
        self.question_alerts.update(cx, QuestionAlertsArea::refresh);
        self.reputation_alerts
            .update(cx, ReputationAlertsArea::refresh);
        self.on_order_risk.update(cx, OnOrderRiskArea::refresh);
        self.low_stock.update(cx, LowStockArea::refresh);
        self.affiliation_alerts
            .update(cx, AffiliationAlertsArea::refresh);
        self.event_alerts.update(cx, EventAlertsArea::refresh);
    }
}

/// An [`Area`] in one frame.
struct Shown {
    area: Area,
    empty: bool,
    /// How much in it waits for the owner; none when all it has to say is
    /// that it could not be read.
    waiting: usize,
    content: AnyElement,
}

impl Home {
    fn shown(&self, area: Area, context: WorkContext, cx: &App) -> Shown {
        let (empty, waiting, content) = match area {
            Area::Background => {
                let area = self.background.read(cx);
                (
                    area.is_empty_in(context, cx),
                    area.waiting_in(context, cx),
                    self.background.clone().into_any_element(),
                )
            }
            Area::Orders => {
                let area = self.order_alerts.read(cx);
                (
                    area.is_empty_in(context),
                    area.waiting_in(context),
                    self.order_alerts.clone().into_any_element(),
                )
            }
            Area::Questions => {
                let area = self.question_alerts.read(cx);
                (
                    area.is_empty(),
                    area.waiting(),
                    self.question_alerts.clone().into_any_element(),
                )
            }
            Area::OnOrderRisk => {
                let area = self.on_order_risk.read(cx);
                (
                    area.is_empty(),
                    area.waiting(),
                    self.on_order_risk.clone().into_any_element(),
                )
            }
            Area::LowStock => {
                let area = self.low_stock.read(cx);
                (
                    area.is_empty(),
                    area.waiting(),
                    self.low_stock.clone().into_any_element(),
                )
            }
            Area::Affiliations => {
                let area = self.affiliation_alerts.read(cx);
                (
                    area.is_empty_in(context),
                    area.waiting_in(context),
                    self.affiliation_alerts.clone().into_any_element(),
                )
            }
            Area::Reputation => {
                let area = self.reputation_alerts.read(cx);
                (
                    area.is_empty(),
                    area.waiting(),
                    self.reputation_alerts.clone().into_any_element(),
                )
            }
            Area::SalesEvents => {
                let area = self.event_alerts.read(cx);
                (
                    area.is_empty(),
                    area.waiting(),
                    self.event_alerts.clone().into_any_element(),
                )
            }
        };
        Shown {
            area,
            empty,
            waiting,
            content,
        }
    }
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let (title, detail) = match &self.problem {
            None => (
                SharedString::from("Nada precisa da sua atenção agora"),
                SharedString::from(
                    "Pedidos, perguntas, avaliações baixas, estoque baixo, afiliações sem \
                     resposta, datas de venda chegando e o que falhar em segundo plano vão \
                     aparecer aqui.",
                ),
            ),
            Some(problem) => ("O app não conseguiu iniciar".into(), problem.clone()),
        };
        let mut parts = ScreenParts::new("Hoje");
        parts.notices.extend(backups::restore_notice(cx));
        parts.content.push(self.update.clone().into_any_element());
        let context = preferences::work_context(cx);
        let shown: Vec<Shown> = Area::ALL
            .into_iter()
            .filter(|area| area.shows_in(context))
            .map(|area| self.shown(area, context, cx))
            .collect();
        let attention = shown.iter().any(|shown| !shown.empty);
        if self.problem.is_none() && attention {
            let waiting: Vec<(Area, usize)> = shown
                .iter()
                .map(|shown| (shown.area, shown.waiting))
                .filter(|(_, waiting)| *waiting > 0)
                .collect();
            // One area says how much waits in it by itself.
            if waiting.len() > 1 {
                parts.content.push(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .children(waiting.into_iter().map(|(area, waiting)| {
                            kit::tag(area.summed(waiting), area.ink(&t), cx)
                        }))
                        .into_any_element(),
                );
            }
            parts
                .content
                .extend(shown.into_iter().map(|shown| shown.content));
        } else {
            parts.content.push(
                v_flex()
                    .flex_1()
                    .min_h_64()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(div().text_lg().child(title))
                    .child(div().text_color(t.text2).child(detail))
                    .into_any_element(),
            );
        }
        parts
            .content
            .push(self.reminders.clone().into_any_element());
        layout::screen(parts, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(context: WorkContext) -> Vec<Area> {
        Area::ALL
            .into_iter()
            .filter(|area| area.shows_in(context))
            .collect()
    }

    #[test]
    fn hoje_shows_the_context_s_areas_and_the_sales_events_everywhere() {
        assert_eq!(shown(WorkContext::All), Area::ALL);
        let but_affiliations: Vec<Area> = Area::ALL
            .into_iter()
            .filter(|area| *area != Area::Affiliations)
            .collect();
        assert_eq!(shown(WorkContext::MercadoLivre), but_affiliations);
        for context in [
            WorkContext::Shopee,
            WorkContext::Amazon,
            WorkContext::Magalu,
        ] {
            assert_eq!(
                shown(context),
                [
                    Area::Background,
                    Area::Orders,
                    Area::LowStock,
                    Area::SalesEvents
                ],
                "{}",
                context.name()
            );
        }
        for context in [
            WorkContext::Hotmart,
            WorkContext::Kiwify,
            WorkContext::Monetizze,
            WorkContext::Eduzz,
        ] {
            assert_eq!(
                shown(context),
                [Area::Background, Area::Affiliations, Area::SalesEvents],
                "{}",
                context.name()
            );
        }
    }
}
