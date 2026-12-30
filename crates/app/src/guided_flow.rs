//! Passo a passo (#198, ADR 0037 decision 8): the Guided Flow takes one
//! affiliate product from its Program to its result, one step at a time. Each
//! step is the section Afiliação or Divulgação already shows, focused on
//! the product, so it leaves the same records and asks the same
//! confirmations; the screen holds no business rule. The step a product is
//! at comes from what the Affiliate and the Marketing hold (a link, a post,
//! a spend, a sale), never from a state of its own. Only becoming an
//! affiliate is marked by the owner, since no Platform tells the app (#243,
//! ADR 0041).

mod progress;
mod results;

use chrono::{TimeDelta, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Entity, EventEmitter, Subscription, Window, div, px};
use mascate_affiliate::{AffiliateLink, AffiliatePlatform, CommissionFilter, Program};
use mascate_kernel::RecordId;
use mascate_marketing::{ChannelKind, PromotionChannel};

use crate::affiliate::{self, CommissionChanges, affiliate};
use crate::affiliate_links::{
    AffiliateLinkCreated, AffiliateLinksSection, LinkFocus, ProgramAdded, tagger,
};
use crate::affiliation_step::{AffiliationChanged, AffiliationSection, standing_text};
use crate::appearance::look;
use crate::catalog::NO_DATABASE;
use crate::controls::{Button, Input, Textarea};
use crate::destination;
use crate::forms::{Outcome, input, notice};
use crate::kit;
use crate::kit::LongText as _;
use crate::layout;
use crate::offer_posts::{OfferPostsSection, PostChanges, StartPost, offer_posts, post_failure};
use crate::parts::ScreenParts;
use crate::preferences;
use crate::promotion_channels::{
    self, ChannelChanges, failure as channel_failure, kind_note, promotion_channels, typed_channel,
};
use crate::promotion_rules::PromotionRulesSection;
use crate::promotion_spends::{self, SpendChanges, SpendsSection, promotion_spends};
use crate::result_promises::findings_notice;
use crate::span::{SpanChanged, SpanPicker};
use crate::table::{scaled, table_row};

use progress::{Held, Progress, Step, Underway, paid, step_text, underway};
use results::Results;

/// The product the screen has open, and the step it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Open {
    /// `None` until the first step picks or adds one.
    program: Option<RecordId>,
    /// `None` until the Program names it or a link is created.
    product: Option<String>,
    step: Step,
}

/// A Promotion Channel being created from the Link step.
struct NewChannel {
    name: Entity<InputState>,
    kind: ChannelKind,
    keywords: Entity<InputState>,
    chat: Entity<InputState>,
    outcome: Option<Outcome>,
}

/// The owner gave up on a product and wants another from Garimpo.
pub struct OpenProspects;

impl EventEmitter<OpenProspects> for GuidedFlowScreen {}

pub struct GuidedFlowScreen {
    held: Held,
    underway: Vec<Underway>,
    open: Option<Open>,
    /// The open Program was just picked: the next read says whether its
    /// affiliation or its link comes next.
    landing: bool,
    affiliation: Entity<AffiliationSection>,
    links: Entity<AffiliateLinksSection>,
    rules: Entity<PromotionRulesSection>,
    posts: Entity<OfferPostsSection>,
    spends: Entity<SpendsSection>,
    span: Entity<SpanPicker>,
    results: Option<Result<Results, String>>,
    /// The text of an ad, checked as the owner types.
    ad_text: Entity<TextareaState>,
    new_channel: Option<NewChannel>,
    busy: bool,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    /// The same, for Resultado's reads.
    result_reads: u64,
    outcome: Option<Outcome>,
    _subscriptions: Vec<Subscription>,
}

impl GuidedFlowScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let affiliation = cx.new(|cx| AffiliationSection::new(window, cx));
        let links = cx.new(|cx| AffiliateLinksSection::focused(window, cx));
        let rules = cx.new(|cx| PromotionRulesSection::focused(window, cx));
        let posts = cx.new(|cx| OfferPostsSection::focused(window, cx));
        let spends = cx.new(SpendsSection::focused);
        let span = cx.new(|cx| SpanPicker::new(window, cx));
        let ad_text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 12)
                .placeholder("O texto do anúncio, como vai na Meta, no Google ou no TikTok")
        });
        let subscriptions = vec![
            cx.observe_global_in::<ChannelChanges>(window, Self::read),
            cx.observe_global_in::<PostChanges>(window, Self::read),
            cx.observe_global_in::<CommissionChanges>(window, Self::read),
            cx.observe_global_in::<SpendChanges>(window, Self::read),
            cx.subscribe_in(
                &affiliation,
                window,
                |this, _, changed: &AffiliationChanged, window, cx| {
                    let at_the_step = this
                        .open
                        .as_ref()
                        .is_some_and(|open| open.step == Step::Affiliation);
                    match changed {
                        AffiliationChanged::Updated => {}
                        AffiliationChanged::Affiliated => this.landing |= at_the_step,
                        AffiliationChanged::GivenUp => {
                            this.close(cx);
                            cx.emit(OpenProspects);
                        }
                    }
                    this.read(window, cx);
                },
            ),
            // "Nova afiliação" added it, and its form became "Criar link".
            cx.subscribe_in(
                &links,
                window,
                |this, _, added: &ProgramAdded, window, cx| {
                    let product = added.0.product.clone();
                    this.pick(added.0.id, product, window, cx);
                    this.rules.update(cx, |rules, cx| rules.refresh(window, cx));
                },
            ),
            cx.subscribe_in(
                &links,
                window,
                |this, _, created: &AffiliateLinkCreated, window, cx| {
                    if let Some(open) = this.open.as_mut() {
                        open.program = Some(created.0.program.id);
                        open.product = Some(created.0.product.clone());
                    }
                    this.focus_sections(cx);
                    this.read(window, cx);
                },
            ),
            // "Criar post" on a link of the product.
            cx.subscribe_in(&links, window, |this, _, start: &StartPost, window, cx| {
                this.start_post(start, window, cx)
            }),
            cx.subscribe_in(&span, window, |this, _, _: &SpanChanged, window, cx| {
                this.read_results(window, cx)
            }),
            cx.subscribe_in(&ad_text, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let mut screen = Self {
            held: Held::default(),
            underway: Vec::new(),
            open: None,
            landing: false,
            affiliation,
            links,
            rules,
            posts,
            spends,
            span,
            results: None,
            ad_text,
            new_channel: None,
            busy: false,
            reads: 0,
            loaded: false,
            result_reads: 0,
            outcome: None,
            _subscriptions: subscriptions,
        };
        screen.read(window, cx);
        screen
    }

    /// Reads everything again, as when the screen comes into view.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.links.update(cx, |links, cx| links.refresh(window, cx));
        self.rules.update(cx, |rules, cx| rules.refresh(window, cx));
        self.posts.update(cx, |posts, cx| posts.refresh(window, cx));
        self.read(window, cx);
    }

    /// Follows a new Work Context: a product of a Platform it does not show
    /// closes, and each step closes what it had open without sending it.
    pub fn follow_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let context = preferences::work_context(cx);
        if self
            .open
            .as_ref()
            .and_then(|open| self.program(open.program))
            .is_some_and(|program| !context.shows_platform(program.platform))
        {
            self.close(cx);
        }
        self.links.update(cx, AffiliateLinksSection::follow_context);
        self.rules.update(cx, PromotionRulesSection::follow_context);
        self.posts.update(cx, OfferPostsSection::follow_context);
        self.read(window, cx);
    }

    /// Reads what the modules hold, and derives each product's step.
    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(affiliate), Some(posts), Some(channels), Some(spends)) = (
            affiliate(cx),
            offer_posts(cx),
            promotion_channels(cx),
            promotion_spends(cx),
        ) else {
            return;
        };
        self.reads += 1;
        let read = self.reads;
        let working = cx.background_executor().spawn(async move {
            let mut held = Held {
                programs: affiliate
                    .programs()
                    .await
                    .map_err(|e| affiliate::failure(&e))?,
                affiliations: affiliate
                    .affiliations()
                    .await
                    .map_err(|e| affiliate::failure(&e))?,
                links: affiliate
                    .links()
                    .await
                    .map_err(|e| affiliate::failure(&e))?,
                posts: posts.posts().await.map_err(|e| post_failure(&e))?,
                channels: channels
                    .channels()
                    .await
                    .map_err(|e| promotion_channels::failure(&e))?,
                ..Held::default()
            };
            let mut linked: Vec<RecordId> = held.links.iter().map(|link| link.channel).collect();
            linked.sort();
            linked.dedup();
            for channel in held.channels.iter().filter(|channel| paid(channel.kind)) {
                if linked.contains(&channel.id) {
                    held.spends.extend(
                        spends
                            .spends(channel.id)
                            .await
                            .map_err(|e| promotion_spends::failure(&e))?,
                    );
                }
            }
            if let Some(first) = held.links.iter().map(|link| link.created_at).min() {
                held.commissions = affiliate
                    .commissions(&CommissionFilter {
                        statuses: Vec::new(),
                        sold: first..Utc::now() + TimeDelta::days(1),
                    })
                    .await
                    .map_err(|e| affiliate::failure(&e))?;
            }
            Ok::<_, String>(held)
        });
        cx.spawn_in(window, async move |this, cx| {
            let held = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.reads != read {
                    return;
                }
                this.loaded = true;
                match held {
                    Ok(held) => {
                        this.underway = underway(&held);
                        let channels = held.channels.clone();
                        this.held = held;
                        this.spends
                            .update(cx, |spends, cx| spends.set_channels(channels, cx));
                        this.focus_sections(cx);
                        this.show_affiliation(window, cx);
                        if this.landing {
                            this.land(window, cx);
                        }
                        if this
                            .open
                            .as_ref()
                            .is_some_and(|open| open.step == Step::Result)
                        {
                            this.read_results(window, cx);
                        }
                    }
                    Err(error) => this.outcome = Some(Outcome::Failed(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn program(&self, id: Option<RecordId>) -> Option<&Program> {
        self.held
            .programs
            .iter()
            .find(|program| Some(program.id) == id)
    }

    fn channel(&self, id: RecordId) -> Option<&PromotionChannel> {
        self.held.channels.iter().find(|channel| channel.id == id)
    }

    fn channel_name(&self, id: RecordId) -> String {
        self.channel(id).map_or_else(
            || "canal apagado".to_owned(),
            |channel| channel.name.clone(),
        )
    }

    /// The open product as the modules hold it, once it has a Program and a
    /// name.
    fn current(&self) -> Option<&Underway> {
        let open = self.open.as_ref()?;
        self.underway.iter().find(|underway| {
            Some(underway.program.id) == open.program
                && Some(&underway.product) == open.product.as_ref()
        })
    }

    /// Points each step's section at the open product.
    fn focus_sections(&mut self, cx: &mut Context<Self>) {
        let focus = self.open.as_ref().and_then(|open| {
            Some(LinkFocus {
                program: open.program?,
                product: open.product.clone(),
            })
        });
        let program = self.open.as_ref().and_then(|open| open.program);
        let links: Vec<&AffiliateLink> = self
            .current()
            .map_or_else(Vec::new, |current| current.links.iter().collect());
        let link_ids: Vec<RecordId> = links.iter().map(|link| link.id).collect();
        let paid_channels: Vec<RecordId> = links
            .iter()
            .filter(|link| self.channel(link.channel).is_some_and(|c| paid(c.kind)))
            .map(|link| link.channel)
            .collect();
        self.links.update(cx, |links, cx| links.focus(focus, cx));
        self.rules.update(cx, |rules, cx| rules.focus(program, cx));
        self.posts.update(cx, |posts, cx| posts.focus(link_ids, cx));
        self.spends
            .update(cx, |spends, cx| spends.focus(paid_channels, cx));
    }

    /// Points the Afiliação step at the open Program.
    fn show_affiliation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self
            .open
            .as_ref()
            .and_then(|open| self.program(open.program))
            .and_then(|program| Some((program, self.held.affiliation(program.id)?)));
        self.affiliation
            .update(cx, |section, cx| section.show(shown, window, cx));
    }

    /// Whether the open Program still waits for the owner to be its
    /// affiliate.
    fn awaits_affiliation(&self, open: &Open) -> bool {
        open.program
            .is_some_and(|program| self.held.awaits_affiliation(program))
    }

    /// Whether the open product goes through the Afiliação step: by its
    /// Program's Platform, else by the Work Context's; in All, it may.
    fn has_market(&self, open: &Open, cx: &Context<Self>) -> bool {
        self.program(open.program)
            .map(|program| program.platform)
            .or_else(|| preferences::work_context(cx).affiliate_platform())
            .is_none_or(AffiliatePlatform::has_affiliate_market)
    }

    /// Goes to what comes after the Program was picked: its affiliation,
    /// or its link.
    fn land(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            self.landing = false;
            return;
        };
        let step = if self.awaits_affiliation(open) {
            Step::Affiliation
        } else {
            Step::Link
        };
        self.go(step, window, cx);
    }

    /// "Começar com outro produto": the first step, with "Nova afiliação"
    /// open and nothing picked.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = Some(Open {
            program: None,
            product: None,
            step: Step::Product,
        });
        self.outcome = None;
        self.focus_sections(cx);
        self.links
            .update(cx, |links, cx| links.open_adding(window, cx));
        cx.notify();
    }

    /// Opens a product in progress at the step it is at.
    fn resume(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(underway) = self.underway.get(index) else {
            return;
        };
        let step = underway.progress.step();
        self.open = Some(Open {
            program: Some(underway.program.id),
            product: Some(underway.product.clone()),
            step,
        });
        self.outcome = None;
        self.go(step, window, cx);
    }

    /// Opens the Passo a passo on `program`, which Garimpo's "Quero
    /// divulgar" or a stalled request on Hoje gave: its affiliation is next,
    /// or its link.
    pub fn open_program(&mut self, program: &Program, window: &mut Window, cx: &mut Context<Self>) {
        self.outcome = None;
        self.new_channel = None;
        self.links.update(cx, |links, cx| links.refresh(window, cx));
        self.rules.update(cx, |rules, cx| rules.refresh(window, cx));
        self.pick(program.id, program.product.clone(), window, cx);
    }

    /// The first step picked or added `program`: its affiliation is next,
    /// or its link.
    fn pick(
        &mut self,
        program: RecordId,
        product: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let product = product.or_else(|| {
            self.program(Some(program))
                .and_then(|program| program.product.clone())
        });
        self.open = Some(Open {
            program: Some(program),
            product: product.clone(),
            step: Step::Product,
        });
        self.landing = true;
        self.focus_sections(cx);
        self.read(window, cx);
    }

    /// Shows `step` of the open product, opening what the step starts with.
    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        open.step = step;
        self.landing = false;
        let (program, product) = (open.program, open.product.clone());
        self.focus_sections(cx);
        self.show_affiliation(window, cx);
        if step == Step::Affiliation {
            self.affiliation
                .update(cx, |section, cx| section.enter(window, cx));
        }
        let linked = self
            .current()
            .is_some_and(|current| current.progress.linked);
        if step == Step::Link
            && !linked
            && let Some(program) = program
        {
            self.links.update(cx, |links, cx| {
                links.keep_open(program, product, window, cx)
            });
        }
        if step == Step::Result {
            self.read_results(window, cx);
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.landing = false;
        self.new_channel = None;
        self.focus_sections(cx);
        cx.notify();
    }

    /// Starts a post from one of the product's links, on the Divulgar step.
    fn start_post(&mut self, start: &StartPost, window: &mut Window, cx: &mut Context<Self>) {
        self.go(Step::Promote, window, cx);
        self.posts
            .update(cx, |posts, cx| posts.start(start, window, cx));
    }

    fn copy(&mut self, text: String, what: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.outcome = Some(Outcome::Done(format!("{what} copiado.").into()));
        cx.notify();
    }

    fn open_new_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_channel = Some(NewChannel {
            name: input("Anúncio Meta · Curso de Fotografia", window, cx),
            kind: ChannelKind::PaidSocial,
            keywords: input("curso de fotografia, fotografia online", window, cx),
            chat: input("@ofertasdofernando ou -100…", window, cx),
            outcome: None,
        });
        cx.notify();
    }

    /// Creates the channel the owner typed, as Divulgação does, and picks it
    /// for the link.
    fn create_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(channels), Some(form)) = (promotion_channels(cx), self.new_channel.as_ref())
        else {
            return;
        };
        let typed = typed_channel(
            form.name.read(cx).value().to_string(),
            "",
            form.kind,
            &form.keywords.read(cx).value(),
            form.chat.read(cx).value().to_string(),
        );
        self.busy = true;
        let working = cx
            .background_executor()
            .spawn(async move { channels.create(&typed).await });
        cx.spawn_in(window, async move |this, cx| {
            let created = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match created {
                    Ok(channel) => {
                        this.new_channel = None;
                        this.outcome = Some(Outcome::Done(
                            format!(
                                "Canal {} criado, com a marcação {}.",
                                channel.name, channel.default_tag
                            )
                            .into(),
                        ));
                        this.links
                            .update(cx, |links, cx| links.pick_channel(channel.id, window, cx));
                        cx.update_default_global::<ChannelChanges, _>(|changes, _| changes.0 += 1);
                    }
                    Err(error) => {
                        if let Some(form) = this.new_channel.as_mut() {
                            form.outcome = Some(Outcome::Failed(channel_failure(&error).into()));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl GuidedFlowScreen {
    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let context = preferences::work_context(cx);
        let rows: Vec<AnyElement> = self
            .underway
            .iter()
            .enumerate()
            .filter(|(_, underway)| context.shows_platform(underway.program.platform))
            .map(|(index, underway)| {
                let channels: Vec<String> = underway
                    .links
                    .iter()
                    .map(|link| self.channel_name(link.channel))
                    .collect();
                let progress = underway.progress;
                let program = &underway.program;
                let detail = match self.held.affiliation(program.id) {
                    Some(affiliation) if progress.awaiting_affiliation => {
                        standing_text(affiliation)
                    }
                    _ if channels.is_empty() => "sem link ainda".to_owned(),
                    _ => channels.join(", "),
                };
                table_row(&t)
                    .flex_wrap()
                    .child(kit::tag(underway.program.platform.name(), t.text2, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(220.))
                            .child(
                                div()
                                    .font_medium()
                                    .wrapped()
                                    .child(underway.product.clone()),
                            )
                            .child(div().text_xs().text_color(t.text2).wrapped().child(detail)),
                    )
                    .child(kit::tag(
                        step_text(
                            progress.step(),
                            program.platform.has_affiliate_market(),
                            progress.paid,
                        ),
                        t.accent_text,
                        cx,
                    ))
                    .child(
                        Button::new(("resume-product", index))
                            .label(if progress.step() == Step::Result {
                                "Ver resultado"
                            } else {
                                "Continuar"
                            })
                            .outline()
                            .small()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.resume(index, window, cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap_3()
            .child(kit::section_heading("Em andamento"))
            .child(div().text_sm().text_color(t.text2).child(
                "Cada produto de afiliado com o passo em que está, pelo que o app já guarda: já é \
                 afiliado? tem link? tem post? tem gasto? tem venda? Continue de onde parou, ou \
                 comece com outro produto.",
            ))
            .when(!self.loaded, |list| {
                list.child(kit::reading("os produtos", cx))
            })
            .when(self.loaded && rows.is_empty(), |list| {
                list.child(kit::empty_state(
                    "Nenhum produto em andamento. Use \"Começar com outro produto\" para \
                     cadastrar a afiliação e seguir os passos até o resultado.",
                    vec![],
                    cx,
                ))
            })
            .children(rows)
            .into_any_element()
    }

    fn render_steps(&self, open: &Open, cx: &mut Context<Self>) -> AnyElement {
        let progress = self.current().map(|current| current.progress);
        let paid = progress.is_some_and(|progress| progress.paid);
        let reached = progress.map_or(Step::Product, Progress::step);
        let path = Step::path(self.has_market(open, cx), paid);
        let awaited = self.awaits_affiliation(open);
        let reached_at = path.iter().position(|step| *step == reached).unwrap_or(0);
        let linked = progress.is_some_and(|progress| progress.linked);
        let buttons = path.iter().copied().enumerate().map(|(at, step)| {
            let open_ok = match step {
                Step::Product => true,
                Step::Affiliation => open.program.is_some(),
                Step::Link => open.program.is_some() && !awaited,
                Step::Promote | Step::Spend | Step::Result => linked,
            };
            let button = Button::new(("guided-step", at))
                .label(format!("{} {}", at + 1, step.name()))
                .small()
                .disabled(!open_ok);
            let button = if step == open.step {
                button.primary()
            } else if at < reached_at {
                button.outline().icon(IconName::Check)
            } else {
                button.ghost()
            };
            button.on_click(cx.listener(move |this, _, window, cx| this.go(step, window, cx)))
        });
        h_flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .children(buttons)
            .into_any_element()
    }

    /// "Próximo passo" and the way back to the list.
    fn render_moves(&self, open: &Open, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let progress = self.current().map(|current| current.progress);
        let path = Step::path(
            self.has_market(open, cx),
            progress.is_some_and(|progress| progress.paid),
        );
        let next = path
            .iter()
            .position(|step| *step == open.step)
            .and_then(|at| path.get(at + 1))
            .copied();
        let (ready, why) = match open.step {
            Step::Product => (open.program.is_some(), "Escolha ou cadastre a afiliação."),
            Step::Affiliation => (
                !self.awaits_affiliation(open),
                "Marque quando virar afiliado para seguir.",
            ),
            Step::Link => (
                progress.is_some_and(|progress| progress.linked),
                "Crie o link num canal para seguir.",
            ),
            Step::Promote | Step::Spend | Step::Result => (true, ""),
        };
        h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .children(next.map(|next| {
                Button::new("guided-next")
                    .label(format!("Próximo passo: {}", next.name()))
                    .primary()
                    .small()
                    .disabled(!ready)
                    .on_click(cx.listener(move |this, _, window, cx| this.go(next, window, cx)))
            }))
            .child(
                Button::new("guided-back")
                    .label("Voltar à lista")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .when(next.is_some() && !ready, |moves| {
                moves.child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child(destination::text(why, cx)),
                )
            })
            .into_any_element()
    }

    fn render_product(&self, open: &Open, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        if let Some(program) = self.program(open.program) {
            let changeable = !self
                .current()
                .is_some_and(|current| current.progress.linked);
            return v_flex()
                .gap_3()
                .child(div().text_sm().text_color(t.text2).child(
                    "Confira as regras do produtor antes de divulgar: o que ele permite, \
                     proíbe ou ainda não foi conferido. O app avisa em cada link e em cada post \
                     que quebra uma delas.",
                ))
                .when(program.provisional, |step| {
                    step.child(div().text_sm().text_color(t.text2).child(
                        "Afiliação aguardando a primeira venda: quando ela chegar, Afiliação \
                         pergunta se é desta.",
                    ))
                })
                .child(self.rules.clone())
                .when(changeable, |step| {
                    step.child(
                        h_flex().child(
                            Button::new("guided-change-program")
                                .label("Trocar de afiliação")
                                .ghost()
                                .small()
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.start(window, cx)),
                                ),
                        ),
                    )
                })
                .into_any_element();
        }
        let context = preferences::work_context(cx);
        let programs: Vec<AnyElement> = self
            .held
            .programs
            .iter()
            .filter(|program| context.shows_platform(program.platform))
            .filter(|program| tagger(program.platform, cx).is_some())
            .enumerate()
            .map(|(index, program)| {
                let id = program.id;
                table_row(&t)
                    .flex_wrap()
                    .child(kit::tag(program.platform.name(), t.text2, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.))
                            .font_medium()
                            .wrapped()
                            .child(program.name.clone()),
                    )
                    .child(
                        Button::new(("guided-pick-program", index))
                            .label("Usar esta afiliação")
                            .outline()
                            .small()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pick(id, None, window, cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let adding = self.links.read(cx).adding();
        v_flex()
            .gap_3()
            .when(!adding, |step| {
                step.child(div().text_sm().text_color(t.text2).child(
                    "Cadastre a afiliação que você acabou de pegar na plataforma, como aparece \
                     na página de afiliação, ou escolha uma que o app já conhece.",
                ))
                .child(
                    h_flex().child(
                        Button::new("guided-add-program")
                            .label("Nova afiliação")
                            .primary()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.links
                                    .update(cx, |links, cx| links.open_adding(window, cx));
                            })),
                    ),
                )
            })
            .child(self.links.clone())
            .when(!programs.is_empty(), |step| {
                step.child(
                    div()
                        .text_sm()
                        .font_medium()
                        .child("Ou use uma afiliação que você já tem"),
                )
                .children(programs)
            })
            .into_any_element()
    }

    fn render_link(&self, open: &Open, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let Some(program) = self.program(open.program) else {
            return div().into_any_element();
        };
        if tagger(program.platform, cx).is_none() {
            return div()
                .text_sm()
                .text_color(t.text2)
                .child(destination::text(
                    format!(
                        "O app ainda não marca links da {}: crie o link na plataforma e lance as \
                     comissões em Afiliação.",
                        program.platform.name()
                    ),
                    cx,
                ))
                .into_any_element();
        }
        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(t.text2).child(
                "Escolha o canal onde vai divulgar e cole o link de afiliado: o app acrescenta a \
                 marcação do canal, que volta em cada venda. Um canal por criativo deixa o \
                 resultado de cada anúncio separado. Com o Short.io conectado, \"Encurtar\" \
                 cria o link curto que conta os cliques, onde os termos permitem.",
            ))
            .child(self.rules.clone())
            .child(match &self.new_channel {
                Some(form) => self.render_new_channel(form, cx),
                None => {
                    h_flex()
                        .child(
                            Button::new("guided-new-channel")
                                .label("Novo canal")
                                .icon(IconName::Plus)
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_channel(window, cx)
                                })),
                        )
                        .into_any_element()
                }
            })
            .child(self.links.clone())
            .into_any_element()
    }

    fn render_new_channel(&self, form: &NewChannel, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let kinds = ChannelKind::ALL
            .into_iter()
            .enumerate()
            .map(|(index, kind)| {
                let chip = Button::new(("guided-channel-kind", index))
                    .label(kind.name())
                    .small();
                if kind == form.kind {
                    chip.primary()
                } else {
                    chip.ghost()
                }
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = this.new_channel.as_mut() {
                        form.kind = kind;
                    }
                    cx.notify();
                }))
            });
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(div().text_sm().child(label))
                .child(div().w(scaled(360.)).child(Input::new(input).small()))
        };
        v_flex()
            .gap_3()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.border)
            .bg(t.raised)
            .child(div().font_medium().child("Novo canal"))
            .child(field("Nome", &form.name))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child("Tipo"))
                    .child(h_flex().flex_wrap().gap_1().children(kinds)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child(destination::text(kind_note(form.kind), cx)),
            )
            .when(form.kind == ChannelKind::PaidSearch, |fields| {
                fields.child(field("Palavras-chave", &form.keywords))
            })
            .when(form.kind == ChannelKind::TelegramChannel, |fields| {
                fields.child(field("Chat do Telegram", &form.chat))
            })
            .child(div().text_xs().text_color(t.text2).child(destination::text(
                "A marcação sai do nome; mude-a, os horários e o modelo dos posts em Divulgação › Canais.",
                cx,
            )))
            .children(form.outcome.as_ref().map(|outcome| notice(outcome, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("guided-create-channel")
                            .label("Criar canal")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.create_channel(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("guided-cancel-channel")
                            .label("Cancelar")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.new_channel = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_promote(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let Some(current) = self.current() else {
            return div().into_any_element();
        };
        let (paid_links, own_links): (Vec<&AffiliateLink>, Vec<&AffiliateLink>) =
            current.links.iter().partition(|link| {
                self.channel(link.channel)
                    .is_some_and(|channel| paid(channel.kind))
            });
        let mut step = v_flex().gap_3();
        if !own_links.is_empty() {
            // One post per link: a link with one opens it below.
            let rows: Vec<AnyElement> = own_links
                .iter()
                .filter(|link| {
                    !self
                        .held
                        .posts
                        .iter()
                        .any(|post| post.draft.facts.link_id == link.id)
                })
                .enumerate()
                .map(|(index, link)| {
                    let start = StartPost {
                        link: link.id,
                        platform: link.program.platform,
                        found: None,
                        image: None,
                    };
                    table_row(&t)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .wrapped()
                                .child(format!("Post para {}", self.channel_name(link.channel))),
                        )
                        .child(
                            Button::new(("guided-start-post", index))
                                .label("Criar post")
                                .primary()
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.start_post(&start, window, cx)
                                })),
                        )
                        .into_any_element()
                })
                .collect();
            step = step
                .child(div().text_sm().text_color(t.text2).child(
                    "Um post de oferta com o modelo do canal: confira os avisos e copie para \
                     colar no canal, ou publique e agende num canal do Telegram, do Instagram ou \
                     do Pinterest. Nada sai sem você confirmar.",
                ))
                .children(rows)
                .child(self.posts.clone());
        }
        if !paid_links.is_empty() {
            let text = self.ad_text.read(cx).value().to_string();
            let rows: Vec<AnyElement> = paid_links
                .iter()
                .enumerate()
                .map(|(index, link)| {
                    let shared = link.short.clone().unwrap_or_else(|| link.tagged.clone());
                    let ad = if text.trim().is_empty() {
                        shared.clone()
                    } else {
                        format!("{}\n{shared}", text.trim_end())
                    };
                    table_row(&t)
                        .flex_wrap()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(260.))
                                .child(div().font_medium().child(self.channel_name(link.channel)))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(t.text2)
                                        .wrapped()
                                        .child(shared.clone()),
                                ),
                        )
                        .child(
                            Button::new(("guided-copy-ad-link", index))
                                .label("Copiar link")
                                .outline()
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy(shared.clone(), "Link", cx)
                                })),
                        )
                        .child(
                            Button::new(("guided-copy-ad", index))
                                .label("Copiar texto e link")
                                .outline()
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy(ad.clone(), "Texto com o link", cx)
                                })),
                        )
                        .into_any_element()
                })
                .collect();
            step = step
                .child(kit::section_heading("Texto para o anúncio"))
                .child(div().text_sm().text_color(t.text2).child(
                    "Escreva ou cole o texto do anúncio: o app avisa quando ele promete ganho de \
                     dinheiro, perda de peso, cura, resultado garantido ou antes e depois, que a \
                     Meta, o Google e o TikTok reprovam. Depois copie o texto com o link do canal \
                     e cole no Gerenciador de Anúncios. Nada é enviado daqui.",
                ))
                .child(Textarea::new(&self.ad_text).small())
                .children(findings_notice(&text, cx))
                .children(rows);
        }
        step.into_any_element()
    }

    fn render_spend(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(t.text2).child(
                "Lance quanto o anúncio gastou, à mão ou pelo relatório por dia da Meta ou do \
                 Google Ads, para ver o lucro e o ROAS do produto no próximo passo.",
            ))
            .child(self.spends.clone())
            .into_any_element()
    }
}

impl Render for GuidedFlowScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let mut parts = ScreenParts::new("Passo a passo");
        if affiliate(cx).is_none() {
            parts
                .notices
                .push(kit::error_notice(NO_DATABASE, cx).into_any_element());
            return layout::screen(parts, cx);
        }
        parts
            .notices
            .extend(self.outcome.as_ref().map(|outcome| notice(outcome, cx)));
        let Some(open) = self.open.clone() else {
            parts.actions.push(
                Button::new("guided-start")
                    .label("Começar com outro produto")
                    .primary()
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
                    .into_any_element(),
            );
            parts.content.push(self.render_list(cx));
            return layout::screen(parts, cx);
        };
        let heading = open
            .product
            .clone()
            .or_else(|| {
                self.program(open.program)
                    .map(|program| program.name.clone())
            })
            .unwrap_or_else(|| "Novo produto".into());
        let paid = self.current().is_some_and(|current| current.progress.paid);
        let market = self.has_market(&open, cx);
        let body = match open.step {
            Step::Product => self.render_product(&open, cx),
            Step::Affiliation => self.affiliation.clone().into_any_element(),
            Step::Link => self.render_link(&open, cx),
            Step::Promote => self.render_promote(cx),
            Step::Spend => self.render_spend(cx),
            Step::Result => self.render_result(cx),
        };
        parts.content.push(
            v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_3()
                        .items_center()
                        .child(kit::section_heading(heading))
                        .child(kit::tag(
                            step_text(open.step, market, paid),
                            t.accent_text,
                            cx,
                        )),
                )
                .child(self.render_steps(&open, cx))
                .into_any_element(),
        );
        parts.content.push(body);
        parts.content.push(self.render_moves(&open, cx));
        layout::screen(parts, cx)
    }
}
