//! The Affiliation Requests to follow up on the home screen (#246, ADR
//! 0041): each one the producer left without an answer, with the text to
//! copy and "Já cobrei", which starts the count again. The app sends
//! nothing.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, EventEmitter, Window, div, px};
use mascate_affiliate::{Affiliate, AffiliateError, AffiliationRequest, Program};
use mascate_kernel::RecordId;

use crate::affiliate::{affiliate, failure};
use crate::affiliation_step::{asked_text, follow_up_text};
use crate::appearance::look;
use crate::attention::{Fold, counted, heading};
use crate::forms::{Outcome, notice};
use crate::kit;
use crate::preferences;
use crate::prospects::OpenGuidedFlow;
use crate::request_writing::product_of;
use crate::work_context::WorkContext;

/// A request to follow up, with the Program it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stalled {
    program: Program,
    request: AffiliationRequest,
}

/// The requests to follow up, the one sent first at the top.
async fn stalled(affiliate: &Affiliate) -> Result<Vec<Stalled>, AffiliateError> {
    let programs = affiliate.programs().await?;
    let mut stalled: Vec<Stalled> = affiliate
        .affiliations()
        .await?
        .into_iter()
        .filter(|affiliation| affiliation.follow_up)
        .filter_map(|affiliation| {
            Some(Stalled {
                program: programs
                    .iter()
                    .find(|program| program.id == affiliation.program)?
                    .clone(),
                request: affiliation.request?,
            })
        })
        .collect();
    stalled.sort_by_key(|stalled| stalled.request.asked_at);
    Ok(stalled)
}

fn in_context(stalled: &[Stalled], context: WorkContext) -> Vec<Stalled> {
    stalled
        .iter()
        .filter(|stalled| context.shows_platform(stalled.program.platform))
        .cloned()
        .collect()
}

pub struct AffiliationAlertsArea {
    stalled: Vec<Stalled>,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    busy: bool,
    outcome: Option<Outcome>,
    fold: Fold,
}

impl EventEmitter<OpenGuidedFlow> for AffiliationAlertsArea {}

impl AffiliationAlertsArea {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut area = Self {
            stalled: Vec::new(),
            reads: 0,
            loaded: false,
            busy: false,
            outcome: None,
            fold: Fold::default(),
        };
        area.refresh(cx);
        area
    }

    /// Whether its first read has landed.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// Whether no request on a Platform `context` shows waits for the owner.
    pub fn is_empty_in(&self, context: WorkContext) -> bool {
        in_context(&self.stalled, context).is_empty()
            && !matches!(self.outcome, Some(Outcome::Failed(_)))
    }

    pub fn waiting_in(&self, context: WorkContext) -> usize {
        in_context(&self.stalled, context).len()
    }

    /// Reads the requests again, as when the home screen comes into view.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.outcome = None;
        self.read(cx);
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(affiliate) = affiliate(cx) else {
            return;
        };
        self.reads += 1;
        let read = self.reads;
        let reading = cx
            .background_executor()
            .spawn(async move { stalled(&affiliate).await });
        cx.spawn(async move |this, cx| {
            let read_back = reading.await;
            let _ = this.update(cx, |this, cx| {
                if this.reads != read {
                    return;
                }
                this.loaded = true;
                match read_back {
                    Ok(stalled) => this.stalled = stalled,
                    Err(error) => {
                        this.outcome = Some(Outcome::Failed(
                            format!(
                                "Não consegui ler os pedidos de afiliação: {}",
                                failure(&error)
                            )
                            .into(),
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn mark_followed_up(&mut self, request: RecordId, cx: &mut Context<Self>) {
        let Some(affiliate) = affiliate(cx).filter(|_| !self.busy) else {
            return;
        };
        self.busy = true;
        self.outcome = None;
        let marking = cx
            .background_executor()
            .spawn(async move { affiliate.mark_followed_up(request).await });
        cx.spawn(async move |this, cx| {
            let marked = marking.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if let Err(error) = marked {
                    this.outcome = Some(Outcome::Failed(failure(&error).into()));
                }
                this.read(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_row(&self, index: usize, stalled: Stalled, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let Stalled { program, request } = stalled;
        let text = follow_up_text(&program, &request);
        let id = request.id;
        h_flex()
            .flex_wrap()
            .gap_3()
            .items_center()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(kit::tag(program.platform.name(), t.accent_text, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(220.))
                    .text_sm()
                    .child(
                        div()
                            .truncate()
                            .font_medium()
                            .child(product_of(&program).to_owned()),
                    )
                    .child(
                        div()
                            .text_color(t.text2)
                            .child(format!("{}, sem resposta", asked_text(&request))),
                    ),
            )
            .children(text.map(|text| {
                Button::new(("copy-follow-up", index))
                    .label("Copiar cobrança")
                    .outline()
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        this.outcome = Some(Outcome::Done(
                            "Texto de cobrança copiado. Mande ao produtor e marque \"Já \
                             cobrei\"."
                                .into(),
                        ));
                        cx.notify();
                    }))
            }))
            .child(
                Button::new(("followed-up", index))
                    .label("Já cobrei")
                    .outline()
                    .small()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.mark_followed_up(id, cx))),
            )
            .child(
                Button::new(("open-request", index))
                    .label("Ver pedido")
                    .ghost()
                    .small()
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(OpenGuidedFlow(program.clone()))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for AffiliationAlertsArea {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let context = preferences::work_context(cx);
        if self.is_empty_in(context) {
            return div().into_any_element();
        }
        let stalled = in_context(&self.stalled, context);
        let count = stalled.len();
        let rows: Vec<AnyElement> = stalled
            .into_iter()
            .take(self.fold.shown(count))
            .enumerate()
            .map(|(index, stalled)| self.render_row(index, stalled, cx))
            .collect();
        v_flex()
            .gap_2()
            .child(heading(
                "Afiliações sem resposta",
                counted([(count, ["para cobrar"; 2])]),
                None,
                cx,
            ))
            .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
            .children(rows)
            .children(self.fold.button(
                "more-requests",
                count,
                |area: &mut Self| &mut area.fold,
                cx,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::{TimeDelta, TimeZone, Utc};
    use futures::executor::block_on;
    use mascate_affiliate::{AffiliatePlatform, FOLLOW_UP_AFTER_DAYS, MIGRATIONS, NewProgram};
    use mascate_kernel::testing::{ManualClock, SequentialIds};
    use mascate_platform::{Database, migrate};

    use super::*;

    #[test]
    fn hoje_lists_the_requests_to_follow_up_of_the_context_the_oldest_first() {
        block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let database = Arc::new(
                Database::open(&dir.path().join("mascate.db"))
                    .await
                    .unwrap(),
            );
            let clock = Arc::new(ManualClock::at(
                Utc.with_ymd_and_hms(2026, 12, 27, 15, 0, 0).unwrap(),
            ));
            migrate(&database, clock.as_ref(), &[MIGRATIONS])
                .await
                .unwrap();
            let affiliate =
                Affiliate::new(database, clock.clone(), Arc::new(SequentialIds::default()));
            let ask = async |platform, product: &str| {
                let program = affiliate
                    .add_program(&NewProgram {
                        platform,
                        name: String::new(),
                        product: product.into(),
                    })
                    .await
                    .unwrap();
                let request = affiliate
                    .start_affiliation_request(program.id)
                    .await
                    .unwrap();
                affiliate.mark_asked(request.id).await.unwrap();
                request.id
            };
            let first = ask(AffiliatePlatform::Kiwify, "Curso de Violão").await;
            clock.advance(TimeDelta::days(1));
            ask(AffiliatePlatform::Hotmart, "Curso de Fotografia").await;
            clock.advance(TimeDelta::days(FOLLOW_UP_AFTER_DAYS));
            ask(AffiliatePlatform::Hotmart, "Curso de Excel").await;

            let products = |stalled: &[Stalled]| -> Vec<String> {
                stalled
                    .iter()
                    .map(|stalled| product_of(&stalled.program).to_owned())
                    .collect()
            };
            let all = stalled(&affiliate).await.unwrap();
            assert_eq!(products(&all), ["Curso de Violão", "Curso de Fotografia"]);
            assert_eq!(in_context(&all, WorkContext::All), all);
            assert_eq!(
                products(&in_context(&all, WorkContext::Hotmart)),
                ["Curso de Fotografia"]
            );
            assert!(in_context(&all, WorkContext::Eduzz).is_empty());

            affiliate.mark_followed_up(first).await.unwrap();
            assert_eq!(
                products(&stalled(&affiliate).await.unwrap()),
                ["Curso de Fotografia"]
            );
        });
    }
}
