//! Garimpo (#219, ADR 0039): affiliate Prospects ranked by their score,
//! each part with its reason, the apostas in a filter of their own, the
//! owner's own entries from any Platform's market, the Hotmart vitrine
//! (#220) and the logged-in affiliate markets of Hotmart (#221), Kiwify
//! (#222), Eduzz (#223) and Monetizze (#224), each read on the owner's
//! click while its flag is on, and the way from a Prospect to the Passo a
//! passo or to the bin.
//! The ranking and every rule are the Affiliate's; this screen only calls
//! it.

mod form;
mod markets;

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, EventEmitter, SharedString, Window, div, px};
use mascate_affiliate::{
    Affiliate, AffiliateError, AffiliatePlatform, Affiliation, Program, Prospect, ProspectCategory,
    ProspectSource, SignalOrigin,
};
use mascate_integrations::AffiliateMarket;
use mascate_kernel::RecordId;

use crate::affiliate::{affiliate, failure};
use crate::affiliate_markets::{MARKET_PLATFORMS, affiliation_link};
use crate::appearance::look;
use crate::catalog::NO_DATABASE;
use crate::crawlers;
use crate::failures;
use crate::forms::{Outcome, input, notice};
use crate::kit;
use crate::layout;
use crate::long_list::LongList;
use crate::parts::ScreenParts;
use crate::preferences;

use form::Form;
use markets::{VITRINE, capitalized};

/// "Quero divulgar" gave this Program: the Passo a passo opens on it.
pub struct OpenGuidedFlow(pub Program);

/// What a background change hands back.
enum Changed {
    Nothing,
    Saved(String),
    Read(String),
    /// A reader's failure, already in the owner's words.
    Failed(String),
    Dismissed(String),
    Promoted(Program),
}

pub struct ProspectsScreen {
    prospects: Vec<Prospect>,
    dismissed: u64,
    /// The Platform picked in All; `None` shows every Platform.
    picked: Option<AffiliatePlatform>,
    only_bets: bool,
    /// The Prospect whose "Descartar" is open.
    dismissing: Option<RecordId>,
    /// The product whose card shows what its score leaves out and where the
    /// numbers came from.
    detailed: Option<RecordId>,
    /// Whether "Onde garimpar" is open, once the owner said; else it opens
    /// while there is nothing to rank.
    guidance: Option<bool>,
    reason: Entity<InputState>,
    form: Option<Form>,
    /// The Hotmart vitrine's reader, while its flag is on.
    vitrine: Option<Arc<dyn ProspectSource>>,
    /// The logged-in affiliate markets whose flag is on, each with its
    /// reader.
    markets: Vec<Arc<dyn AffiliateMarket>>,
    /// The vitrine's category "Garimpar" reads; `None` for its best
    /// sellers.
    category: Option<ProspectCategory>,
    busy: bool,
    list: LongList,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    /// The same, for the reads of the readers' flags.
    flag_reads: u64,
    outcome: Option<Outcome>,
    row_outcome: Option<Outcome>,
}

impl EventEmitter<OpenGuidedFlow> for ProspectsScreen {}

impl ProspectsScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut screen = Self {
            prospects: Vec::new(),
            dismissed: 0,
            picked: None,
            only_bets: false,
            dismissing: None,
            detailed: None,
            guidance: None,
            reason: input("Por que não serve? Ex.: nicho saturado", window, cx),
            form: None,
            vitrine: None,
            markets: Vec::new(),
            category: None,
            busy: false,
            list: LongList::new("prospects"),
            reads: 0,
            loaded: false,
            flag_reads: 0,
            outcome: None,
            row_outcome: None,
        };
        screen.refresh(window, cx);
        screen
    }

    /// Reads everything again, as when the screen comes into view.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_flags(cx);
        self.run(window, cx, |_| async { Ok(Changed::Nothing) });
    }

    /// Follows a new Work Context: the Platform picked in All and what was
    /// open close, and the list reads the context's Platform.
    pub fn follow_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = None;
        self.form = None;
        self.dismissing = None;
        self.outcome = None;
        self.refresh(window, cx);
    }

    /// The Platform the list shows: the Work Context's, else the one
    /// picked in All.
    fn platform(&self, cx: &App) -> Option<AffiliatePlatform> {
        preferences::work_context(cx)
            .affiliate_platform()
            .or(self.picked)
    }

    fn run<F, Fut>(&mut self, window: &mut Window, cx: &mut Context<Self>, change: F)
    where
        F: FnOnce(Arc<Affiliate>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Changed, AffiliateError>> + Send,
    {
        let Some(affiliate) = affiliate(cx) else {
            return;
        };
        let platform = self.platform(cx);
        self.reads += 1;
        let read = self.reads;
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            let changed = change(affiliate.clone()).await;
            let read = async {
                Ok::<_, AffiliateError>((
                    affiliate.prospects(platform).await?,
                    affiliate.dismissed_prospects(platform).await?,
                ))
            }
            .await;
            (changed, read)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (changed, read_back) = working.await;
            let _ = this.update(cx, |this, cx| {
                if this.reads == read {
                    this.loaded = true;
                    this.busy = false;
                    match read_back {
                        Ok((prospects, dismissed)) => {
                            this.prospects = prospects;
                            this.dismissed = dismissed;
                        }
                        Err(error) => {
                            this.outcome = Some(Outcome::Failed(
                                failures::technical("Não consegui ler o garimpo", &error).into(),
                            ))
                        }
                    }
                }
                match changed {
                    Ok(Changed::Nothing) => {}
                    Ok(Changed::Saved(text)) => {
                        this.form = None;
                        this.outcome = Some(Outcome::Done(text.into()));
                    }
                    Ok(Changed::Read(text)) => this.outcome = Some(Outcome::Done(text.into())),
                    Ok(Changed::Failed(text)) => this.outcome = Some(Outcome::Failed(text.into())),
                    Ok(Changed::Dismissed(text)) => {
                        this.dismissing = None;
                        this.outcome = Some(Outcome::Done(text.into()));
                    }
                    Ok(Changed::Promoted(program)) => {
                        this.outcome = None;
                        cx.emit(OpenGuidedFlow(program));
                    }
                    Err(error) => this.failed(&error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn failed(&mut self, error: &AffiliateError) {
        let text = match error {
            AffiliateError::Platform(error) => crawlers::failure(VITRINE, error),
            error => failure(error),
        };
        if let Some(form) = self.form.as_mut() {
            form.outcome = Some(Outcome::Failed(text.into()));
        } else if self.dismissing.is_some() {
            self.row_outcome = Some(Outcome::Failed(text.into()));
        } else {
            self.outcome = Some(Outcome::Failed(text.into()));
        }
    }

    fn dismiss(&mut self, prospect: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let reason = self.reason.read(cx).value().to_string();
        let name = self
            .prospects
            .iter()
            .find(|shown| shown.id == prospect)
            .map(|shown| shown.name.clone())
            .unwrap_or_default();
        self.row_outcome = None;
        self.run(window, cx, move |affiliate| async move {
            affiliate.dismiss_prospect(prospect, &reason).await?;
            Ok(Changed::Dismissed(format!(
                "{name} descartado; ele não volta nem numa nova leitura."
            )))
        });
    }

    fn promote(&mut self, prospect: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        self.outcome = None;
        self.run(window, cx, move |affiliate| async move {
            Ok(Changed::Promoted(
                affiliate.promote_prospect(prospect).await?,
            ))
        });
    }
}

impl ProspectsScreen {
    fn render_platforms(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if preferences::work_context(cx).affiliate_platform().is_some() {
            return None;
        }
        let chip = |index: usize, label: &'static str, value: Option<AffiliatePlatform>| {
            Button::new(("prospect-platform", index))
                .label(label)
                .small()
                .map(|b| {
                    if self.picked == value {
                        b.primary()
                    } else {
                        b.outline()
                    }
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.picked = value;
                    this.refresh(window, cx);
                }))
        };
        Some(
            h_flex()
                .flex_wrap()
                .gap_1()
                .child(chip(0, "Todas", None))
                .children(
                    MARKET_PLATFORMS
                        .iter()
                        .enumerate()
                        .map(|(index, platform)| chip(index + 1, platform.name(), Some(*platform))),
                )
                .into_any_element(),
        )
    }

    fn render_prospect(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let prospect = &self.prospects[index];
        let id = prospect.id;
        let platform = prospect.platform;
        let dismissing = self.dismissing == Some(id);
        let all = preferences::work_context(cx).affiliate_platform().is_none();
        let mut tags = h_flex().flex_wrap().gap_1();
        if all {
            tags = tags.child(kit::tag(prospect.platform.name(), t.text2, cx));
        }
        if prospect.bet {
            tags = tags.child(kit::tag("aposta", t.accent_text, cx));
        }
        if prospect.program.is_some() {
            tags = tags.child(kit::tag(
                if prospect.chosen {
                    "escolhido"
                } else {
                    "já divulga"
                },
                t.success,
                cx,
            ));
        }
        if prospect.score.partial() {
            tags = tags.child(kit::tag("nota parcial", t.text2, cx));
        }
        if let Some(format) = prospect.signals.format {
            tags = tags.child(kit::tag(format.name(), t.text2, cx));
        }
        if let Some(category) = &prospect.signals.category {
            tags = tags.child(kit::tag(category.clone(), t.text2, cx));
        }
        if let Some(affiliation) = prospect.signals.affiliation {
            tags = tags.child(kit::tag(
                match affiliation {
                    Affiliation::Immediate => "afiliação imediata",
                    Affiliation::OnRequest => "afiliação com aprovação",
                },
                t.text2,
                cx,
            ));
        }
        let parts = h_flex()
            .flex_wrap()
            .gap_x_4()
            .children(prospect.score.parts.iter().map(|part| {
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .items_start()
                    .text_sm()
                    .child(div().flex_none().text_color(t.text2).child(format!(
                        "{} {}",
                        capitalized(part.area.name()),
                        part.points
                    )))
                    .child(div().min_w_0().child(part.reason.clone()))
            }));
        let detailed = self.detailed == Some(id);
        let has_details = !prospect.score.missing.is_empty() || !prospect.readings.is_empty();
        let missing = (!prospect.score.missing.is_empty()).then(|| {
            let wanted: Vec<&str> = prospect
                .score
                .missing
                .iter()
                .map(|area| area.wanted())
                .collect();
            div().text_xs().text_color(t.text2).child(format!(
                "Fica de fora da nota, sem sinal: {}. Complete os números para uma nota inteira.",
                wanted.join("; ")
            ))
        });
        let mut origins: Vec<SignalOrigin> = Vec::new();
        for reading in &prospect.readings {
            if !origins.contains(&reading.origin) {
                origins.push(reading.origin);
            }
        }
        let origins = (!origins.is_empty()).then(|| {
            let names: Vec<&str> = origins.iter().map(|origin| origin.name()).collect();
            div()
                .text_xs()
                .text_color(t.text2)
                .child(format!("Sinais: {}.", names.join(", ")))
        });
        let affiliation_page = affiliation_link(
            prospect.platform,
            prospect.signals.affiliation_page.as_deref(),
        );
        let shown = prospect.clone();
        let actions = h_flex()
            .gap_2()
            .flex_wrap()
            .items_center()
            .child(
                Button::new(("promote", index))
                    .label(if prospect.program.is_some() {
                        "Abrir no Passo a passo"
                    } else {
                        "Quero divulgar"
                    })
                    .primary()
                    .small()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| this.promote(id, window, cx))),
            )
            .child(
                Button::new(("complete", index))
                    .label("Completar números")
                    .outline()
                    .small()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_form(Some(shown.clone()), window, cx)
                    })),
            )
            .when(
                self.vitrine.is_some()
                    && prospect.platform == AffiliatePlatform::Hotmart
                    && prospect.signals.product_page.is_some(),
                |row| {
                    row.child(
                        Button::new(("read-page", index))
                            .label("Ler a página do produto")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.read_page(id, window, cx)
                            })),
                    )
                },
            )
            .when(
                self.market(prospect.platform).is_some()
                    && prospect.signals.affiliation_page.is_some(),
                |row| {
                    row.child(
                        Button::new(("read-market", index))
                            .label("Ler no mercado")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.read_in_market(id, platform, window, cx)
                            })),
                    )
                },
            )
            .when(has_details, |row| {
                row.child(
                    Button::new(("details", index))
                        .label(if detailed {
                            "Ocultar detalhes"
                        } else {
                            "Detalhes"
                        })
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.detailed = (!detailed).then_some(id);
                            cx.notify();
                        })),
                )
            })
            .when(!dismissing, |row| {
                row.child(
                    Button::new(("dismiss", index))
                        .label("Descartar")
                        .ghost()
                        .small()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dismissing = Some(id);
                            this.row_outcome = None;
                            this.reason
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            cx.notify();
                        })),
                )
            })
            .children(prospect.signals.product_page.clone().map(|page| {
                kit::external_link(
                    SharedString::from(format!("product-page-{index}")),
                    "Abrir página do produto",
                    page,
                    cx,
                )
            }))
            .children(affiliation_page.map(|(label, page)| {
                kit::external_link(
                    SharedString::from(format!("affiliation-page-{index}")),
                    label,
                    page,
                    cx,
                )
            }));
        let dismiss_form = dismissing.then(|| {
            h_flex()
                .flex_wrap()
                .gap_2()
                .items_end()
                .child(
                    v_flex()
                        .gap_1()
                        .w(px(420.))
                        .child(div().text_sm().font_medium().child("Motivo"))
                        .child(Input::new(&self.reason).small()),
                )
                .child(
                    Button::new(("confirm-dismiss", index))
                        .label("Descartar")
                        .danger()
                        .small()
                        .loading(self.busy)
                        .disabled(self.busy)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.dismiss(id, window, cx)),
                        ),
                )
                .child(
                    Button::new(("cancel-dismiss", index))
                        .label("Cancelar")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismissing = None;
                            this.row_outcome = None;
                            cx.notify();
                        })),
                )
        });
        let score_ink = match prospect.score.total {
            70.. => t.success,
            40.. => t.accent_text,
            _ => t.text2,
        };
        v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(if dismissing { t.accent_edge } else { t.frame })
            .bg(t.surface)
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .justify_between()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .min_w_0()
                            .flex_1()
                            .gap_2()
                            .child(div().min_w_0().font_medium().child(prospect.name.clone()))
                            .child(tags),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_baseline()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_semibold()
                                    .text_color(score_ink)
                                    .child(prospect.score.total.to_string()),
                            )
                            .child(div().text_xs().text_color(t.text2).child("de 100")),
                    ),
            )
            .child(parts)
            .when(detailed, |card| card.children(missing).children(origins))
            .child(actions)
            .children(dismiss_form)
            .when(dismissing, |card| {
                card.children(self.row_outcome.as_ref().map(|outcome| notice(outcome, cx)))
            })
            .into_any_element()
    }
}

impl Render for ProspectsScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let mut parts = ScreenParts::new("Garimpo");
        if affiliate(cx).is_none() {
            parts
                .notices
                .push(kit::error_notice(NO_DATABASE, cx).into_any_element());
            return layout::screen(parts, cx);
        }
        parts.actions.push(
            Button::new("add-prospect")
                .label("Cadastrar à mão")
                .outline()
                .small()
                .disabled(self.busy || self.form.is_some())
                .on_click(cx.listener(|this, _, window, cx| this.open_form(None, window, cx)))
                .into_any_element(),
        );
        parts
            .notices
            .extend(self.outcome.as_ref().map(|outcome| notice(outcome, cx)));
        let bets = self.prospects.iter().filter(|p| p.bet).count();
        let shown: Vec<usize> = (0..self.prospects.len())
            .filter(|index| !self.only_bets || self.prospects[*index].bet)
            .collect();
        let platforms = self.render_platforms(cx);
        let vitrine = self.render_vitrine(cx);
        let logged_markets = self.render_logged_markets(cx);
        let market = self.render_market(cx);
        // Under its product's card, or on top while the filter hides it.
        let completing = self
            .form
            .as_ref()
            .and_then(|form| form.known.as_ref().map(|known| known.id))
            .filter(|id| shown.iter().any(|at| self.prospects[*at].id == *id));
        let form = completing.is_none().then(|| self.render_form(cx)).flatten();
        let (reading, off): (Vec<_>, Vec<_>) = logged_markets.into_iter().partition(|(on, _)| *on);
        let (vitrine_on, vitrine_off) = if self.vitrine.is_some() {
            (vitrine, None)
        } else {
            (None, vitrine)
        };
        let guiding = self
            .guidance
            .unwrap_or(self.loaded && self.prospects.is_empty());
        let guidance = Button::new("where-to-prospect")
            .label("Onde garimpar")
            .icon(if guiding {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .ghost()
            .small()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.guidance = Some(!guiding);
                cx.notify();
            }));
        let filter = |id: &'static str, label: String, on: bool, only_bets: bool| {
            Button::new(id)
                .label(label)
                .small()
                .map(|b| if on { b.primary() } else { b.outline() })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.only_bets = only_bets;
                    cx.notify();
                }))
        };
        let empty = if !self.loaded {
            "Lendo o garimpo…"
        } else if self.only_bets {
            "Nenhuma aposta ainda: produto que entrou há até 90 dias, com Blueprint de 80% ou \
             nota 4,5 com 10 avaliações, e temperatura até 40°."
        } else if (self.vitrine.is_some() && self.shows_vitrine(cx))
            || self
                .platform(cx)
                .map_or(!self.markets.is_empty(), |platform| {
                    self.market(platform).is_some()
                })
        {
            "Nenhum produto no garimpo ainda. Clique em Garimpar, com uma categoria onde o \
             cartão oferece, ou traga os números do mercado em Cadastrar à mão."
        } else {
            "Nenhum produto no garimpo ainda. Abra o mercado da plataforma, escolha os que \
             parecem bons e traga os números em Cadastrar à mão."
        };
        let mut list = v_flex()
            .gap_3()
            .children(platforms)
            .children(vitrine_on)
            .children(reading.into_iter().map(|(_, card)| card))
            .child(h_flex().child(guidance))
            .when(guiding, |list| {
                list.children(vitrine_off)
                    .children(off.into_iter().map(|(_, card)| card))
                    .child(market)
            })
            .children(form)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(filter(
                        "all-prospects",
                        format!("Todos ({})", self.prospects.len()),
                        !self.only_bets,
                        false,
                    ))
                    .child(filter(
                        "bet-prospects",
                        format!("Apostas ({bets})"),
                        self.only_bets,
                        true,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text2)
                            .child("pela nota: comissão por venda, vendas, material e criador"),
                    ),
            );
        if shown.is_empty() {
            list = list.child(div().text_sm().text_color(t.text2).child(empty));
        }
        let ids = shown.iter().map(|at| self.prospects[*at].id).collect();
        list = list.child(self.list.rows(ids, px(8.), cx, move |this, row, cx| {
            let index = shown[row];
            let card = this.render_prospect(index, cx);
            if completing != Some(this.prospects[index].id) {
                return card;
            }
            v_flex()
                .gap_2()
                .child(card)
                .children(this.render_form(cx))
                .into_any_element()
        }));
        if self.dismissed > 0 {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child(match self.dismissed {
                        1 => "1 produto descartado não aparece mais.".to_owned(),
                        count => format!("{count} produtos descartados não aparecem mais."),
                    }),
            );
        }
        parts.content.push(list.into_any_element());
        layout::screen(parts, cx)
    }
}
