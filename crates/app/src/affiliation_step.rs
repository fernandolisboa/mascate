//! The Afiliação step of the Passo a passo (#243, ADR 0041): between
//! choosing the product and creating its link, the owner becomes its
//! affiliate. The section shows what the Affiliate holds of the open
//! Program and keeps what the owner types and marks; it only opens the
//! Platform's page, and never clicks or sends anything there. Each thing
//! the producer asks is compared with the Promoter Profile (#244), which
//! the owner fills in right here. The AI reads what the producer wrote and
//! writes the request's texts (#245), and both only enter the request as
//! drafts the owner confirms or edits. A request left without an answer
//! asks for a follow-up, and a refused one starts again from its texts or
//! gives way to another product (#246).

mod preparing;

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Entity, EventEmitter, Subscription, Window, div, px,
};
use mascate_affiliate::{
    Affiliate, AffiliateError, Affiliation, AffiliationRequest, FOLLOW_UP_AFTER_DAYS, Program,
    ProgramAffiliation, RequestStatus, RequestTexts, RequirementKind,
};
use mascate_kernel::{RecordId, Timestamp, channel_day};
use mascate_marketing::follow_up_message;

use crate::affiliate::{affiliate, failure};
use crate::affiliate_markets::{Market, affiliation_link, market};
use crate::appearance::look;
use crate::controls::{Button, Input};
use crate::destination;
use crate::forms::{Outcome, day_text, input, notice};
use crate::kit;
use crate::ordered_saves::OrderedSaves;
use crate::promoter_profile::PromoterProfileSection;
use crate::request_writing::product_of;
use crate::table::{scaled, table_row};

use preparing::{Proposal, TextFields};

/// How long the owner stops typing before the texts are saved.
const SAVE_AFTER: Duration = Duration::from_millis(600);

/// The owner changed something in the open affiliation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AffiliationChanged {
    /// The affiliation has to be read again.
    Updated,
    /// They are an affiliate now: the link is next.
    Affiliated,
    /// They gave up on the product: Garimpo is next.
    GivenUp,
}

/// What the step shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// Past the step: approved, with a link or with a sale.
    Affiliated,
    /// Nothing says how the producer takes affiliates.
    Unknown,
    /// Taken at once: open the page and confirm.
    Immediate,
    /// The producer approves, and no attempt was started yet.
    Starting,
    Preparing,
    Asked,
    Refused,
}

impl Form {
    /// The attempt under way speaks first, then what the owner `answered`,
    /// then what the Prospect says.
    fn of(affiliation: &ProgramAffiliation, answered: Option<Affiliation>) -> Self {
        if !affiliation.awaited {
            return Form::Affiliated;
        }
        match affiliation.request.as_ref().map(|request| request.status) {
            Some(RequestStatus::Preparing) => Form::Preparing,
            Some(RequestStatus::Asked) => Form::Asked,
            Some(RequestStatus::Refused) => Form::Refused,
            Some(RequestStatus::Approved) => Form::Affiliated,
            None => match answered.or(affiliation.takes) {
                Some(Affiliation::Immediate) => Form::Immediate,
                Some(Affiliation::OnRequest) => Form::Starting,
                None => Form::Unknown,
            },
        }
    }
}

/// "27/12/2026": the day of `at` in Brasília.
fn day_of(at: Timestamp) -> String {
    day_text(channel_day(at))
}

/// Where the affiliation stands, in the list of products under way.
pub fn standing_text(affiliation: &ProgramAffiliation) -> String {
    let Some(request) = &affiliation.request else {
        return "falta se afiliar".into();
    };
    match request.status {
        RequestStatus::Preparing => "pedido de afiliação em preparação".into(),
        RequestStatus::Asked => {
            let asked = match request.asked_at {
                Some(at) => format!("pedido enviado em {}, sem resposta", day_of(at)),
                None => "pedido enviado, sem resposta".into(),
            };
            if affiliation.follow_up {
                format!("{asked}: hora de cobrar")
            } else {
                asked
            }
        }
        RequestStatus::Approved => "afiliação aprovada".into(),
        RequestStatus::Refused => "pedido recusado pelo produtor".into(),
    }
}

/// "Pedido enviado em 22/12/2026, cobrado em 27/12/2026".
pub fn asked_text(request: &AffiliationRequest) -> String {
    let asked = match request.asked_at {
        Some(at) => format!("Pedido enviado em {}", day_of(at)),
        None => "Pedido enviado".into(),
    };
    match request.followed_up_at {
        Some(at) => format!("{asked}, cobrado em {}", day_of(at)),
        None => asked,
    }
}

/// How an attempt that is over went: "Tentativa 1 · enviada em 20/12/2026,
/// recusada em 22/12/2026: poucos seguidores".
fn attempt_text(request: &AffiliationRequest) -> String {
    let mut dates = Vec::new();
    if let Some(at) = request.asked_at {
        dates.push(format!("enviada em {}", day_of(at)));
    }
    let answer = match request.status {
        RequestStatus::Refused => Some("recusada"),
        RequestStatus::Approved => Some("aprovada"),
        RequestStatus::Preparing | RequestStatus::Asked => None,
    };
    if let (Some(answer), Some(at)) = (answer, request.answered_at) {
        dates.push(format!("{answer} em {}", day_of(at)));
    }
    let mut text = format!("Tentativa {}", request.attempt);
    if !dates.is_empty() {
        text = format!("{text} · {}", dates.join(", "));
    }
    if !request.refusal_reason.is_empty() {
        text = format!("{text}: {}", request.refusal_reason);
    }
    text
}

/// The text that asks the producer of `program` for an answer.
pub fn follow_up_text(program: &Program, request: &AffiliationRequest) -> Option<String> {
    request
        .asked_at
        .map(|at| follow_up_message(product_of(program), channel_day(at)))
}

/// The Program the step is on, as the Affiliate holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    program: Program,
    affiliation: ProgramAffiliation,
}

/// What the AI is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writing {
    Reading,
    Texts,
}

pub struct AffiliationSection {
    shown: Option<Shown>,
    /// What the owner answered when nothing says how the producer takes
    /// affiliates.
    answered: Option<Affiliation>,
    texts: TextFields,
    requirement: Entity<InputState>,
    kind: RequirementKind,
    /// The requirement whose removal waits for the owner's confirmation.
    removing: Option<RecordId>,
    profile: Entity<PromoterProfileSection>,
    /// The texts as last read or sent to the disk.
    saved: RequestTexts,
    /// The texts have what the disk does not yet.
    unsaved: bool,
    /// Numbers each edit, so only the last one of a burst is saved.
    edits: u64,
    /// Every write goes through it, so an older text never lands over a
    /// newer one or after the request was sent.
    saves: OrderedSaves,
    busy: bool,
    outcome: Option<Outcome>,
    proposals: Vec<Proposal>,
    /// The proposal whose kind the owner is changing.
    choosing_kind: Option<usize>,
    /// The AI is at work; the owner keeps using the step meanwhile.
    writing: Option<Writing>,
    /// How the last reading went, under its button.
    reading_outcome: Option<Outcome>,
    /// How the last writing went, under its button.
    writing_outcome: Option<Outcome>,
    /// The texts a writing replaced, for the owner to take back.
    replaced: Option<RequestTexts>,
    /// The owner is telling why the producer refused.
    refusing: bool,
    refusal_reason: Entity<InputState>,
    /// The earlier attempt whose texts are open.
    open_attempt: Option<RecordId>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AffiliationChanged> for AffiliationSection {}

impl AffiliationSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(3, 12)
                    .placeholder(placeholder)
            })
        };
        let producer_text = text(
            "Cole aqui o que o produtor escreveu para quem quer se afiliar",
            window,
            cx,
        );
        let message = text(
            "Quem é você, onde divulga e como pretende divulgar este produto",
            window,
            cx,
        );
        let plan = text(
            "Em que canais, com que conteúdo e em que ordem você vai divulgar",
            window,
            cx,
        );
        let sample_posts = text(
            "Um ou dois posts que mostrem ao produtor como você divulgaria",
            window,
            cx,
        );
        let texts = TextFields {
            producer_text,
            message,
            plan,
            sample_posts,
        };
        let profile = cx.new(|cx| PromoterProfileSection::new(window, cx));
        let mut subscriptions: Vec<Subscription> = texts
            .all()
            .map(|field| {
                cx.subscribe_in(field, window, |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.edited(cx);
                    }
                })
            })
            .into();
        subscriptions.push(cx.observe(&profile, |_, _, cx| cx.notify()));
        Self {
            shown: None,
            answered: None,
            texts,
            requirement: input("Ex.: perfil ativo no Instagram", window, cx),
            kind: RequirementKind::Channel,
            removing: None,
            profile,
            saved: Default::default(),
            unsaved: false,
            edits: 0,
            saves: OrderedSaves::default(),
            busy: false,
            outcome: None,
            proposals: Vec::new(),
            choosing_kind: None,
            writing: None,
            reading_outcome: None,
            writing_outcome: None,
            replaced: None,
            refusing: false,
            refusal_reason: input("Ex.: poucos seguidores", window, cx),
            open_attempt: None,
            _subscriptions: subscriptions,
        }
    }

    /// Shows `program` as the Affiliate holds it. What the owner typed
    /// stays while the attempt is the same.
    pub fn show(
        &mut self,
        program: Option<(&Program, &ProgramAffiliation)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = program.map(|(program, affiliation)| Shown {
            program: program.clone(),
            affiliation: affiliation.clone(),
        });
        let program_of = |shown: &Option<Shown>| shown.as_ref().map(|s| s.affiliation.program);
        let request_of = |shown: &Option<Shown>| {
            shown
                .as_ref()
                .and_then(|s| s.affiliation.request.as_ref())
                .map(|request| request.id)
        };
        let other_request = request_of(&self.shown) != request_of(&shown);
        if program_of(&self.shown) != program_of(&shown) {
            self.save_texts(cx);
            self.answered = None;
            self.outcome = None;
            self.requirement
                .update(cx, |field, cx| field.set_value("", window, cx));
        }
        self.shown = shown;
        if other_request {
            self.saved = self
                .request()
                .map(|kept| kept.texts.clone())
                .unwrap_or_default();
            self.texts.fill(&self.saved, window, cx);
            self.unsaved = false;
            self.proposals.clear();
            self.choosing_kind = None;
            self.reading_outcome = None;
            self.writing_outcome = None;
            self.replaced = None;
            self.open_attempt = None;
            self.stop_refusing(window, cx);
        }
        self.drop_added_proposals(cx);
        self.profile
            .update(cx, |profile, cx| profile.refresh(window, cx));
        // Typed while a change was running.
        self.save_texts(cx);
        cx.notify();
    }

    /// The owner came to the step: a producer that approves needs an
    /// attempt to keep what they ask.
    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form() == Some(Form::Starting) {
            self.start(window, cx);
        }
    }

    fn form(&self) -> Option<Form> {
        self.shown
            .as_ref()
            .map(|shown| Form::of(&shown.affiliation, self.answered))
    }

    fn request(&self) -> Option<&AffiliationRequest> {
        self.shown.as_ref()?.affiliation.request.as_ref()
    }

    /// The request whose texts the owner still writes, with them.
    fn written(&self, cx: &App) -> Option<(RecordId, RequestTexts)> {
        let request = self
            .request()
            .filter(|request| request.status == RequestStatus::Preparing)?;
        Some((request.id, self.texts.typed(cx)))
    }

    /// Saves the texts once the owner stops typing.
    fn edited(&mut self, cx: &mut Context<Self>) {
        let same = self
            .written(cx)
            .is_none_or(|(_, texts)| texts == self.saved);
        // Filling the fields with what was read is not an edit.
        if same && !self.unsaved {
            return;
        }
        self.unsaved = true;
        self.edits += 1;
        let edit = self.edits;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                if this.edits == edit {
                    this.save_texts(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Saves what the disk does not have yet; while a change runs it waits
    /// for that change to end.
    fn save_texts(&mut self, cx: &mut Context<Self>) {
        if !self.unsaved || self.busy {
            return;
        }
        let (Some(affiliate), Some((request, texts))) = (affiliate(cx), self.written(cx)) else {
            return;
        };
        self.unsaved = false;
        self.saved = texts.clone();
        let saving = self.saves.save(
            async move {
                affiliate
                    .write_affiliation_request(request, &texts)
                    .await
                    .map_err(|error| failure(&error))
            },
            cx.background_executor(),
        );
        cx.spawn(async move |this, cx| {
            let saved = saving.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(text) = saved {
                    this.unsaved = true;
                    this.outcome = Some(Outcome::Failed(text.into()));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs `change` off the UI thread after saving the texts, then says
    /// that `changed` came of it.
    fn run<F, Fut>(
        &mut self,
        changed: AffiliationChanged,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: F,
    ) where
        F: FnOnce(Arc<Affiliate>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), AffiliateError>> + Send,
    {
        let Some(affiliate) = affiliate(cx).filter(|_| !self.busy) else {
            return;
        };
        let texts = self.written(cx).filter(|_| self.unsaved);
        self.unsaved = false;
        self.busy = true;
        self.outcome = None;
        let had_texts = texts.is_some();
        if let Some((_, texts)) = &texts {
            self.saved = texts.clone();
        }
        let working = self.saves.save(
            async move {
                if let Some((request, texts)) = texts {
                    affiliate
                        .write_affiliation_request(request, &texts)
                        .await
                        .map_err(|error| failure(&error))?;
                }
                change(affiliate).await.map_err(|error| failure(&error))
            },
            cx.background_executor(),
        );
        cx.spawn_in(window, async move |this, cx| {
            let done = working.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(()) => cx.emit(changed),
                    Err(text) => {
                        this.unsaved |= had_texts;
                        this.outcome = Some(Outcome::Failed(text.into()));
                        // What the screen shows may be what went stale.
                        cx.emit(AffiliationChanged::Updated);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(program) = self.shown.as_ref().map(|shown| shown.affiliation.program) else {
            return;
        };
        self.run(
            AffiliationChanged::Updated,
            window,
            cx,
            move |affiliate| async move {
                affiliate.start_affiliation_request(program).await?;
                Ok(())
            },
        );
    }

    fn confirm_affiliated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(program) = self.shown.as_ref().map(|shown| shown.affiliation.program) else {
            return;
        };
        self.run(
            AffiliationChanged::Affiliated,
            window,
            cx,
            move |affiliate| async move { affiliate.confirm_affiliated(program).await },
        );
    }

    fn mark_asked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_request(
            AffiliationChanged::Updated,
            window,
            cx,
            |affiliate, request| async move { affiliate.mark_asked(request).await },
        );
    }

    fn approve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_request(
            AffiliationChanged::Affiliated,
            window,
            cx,
            |affiliate, request| async move { affiliate.approve_request(request).await },
        );
    }

    fn refuse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reason = self.refusal_reason.read(cx).value().to_string();
        self.change_request(
            AffiliationChanged::Updated,
            window,
            cx,
            |affiliate, request| async move { affiliate.refuse_request(request, &reason).await },
        );
    }

    fn stop_refusing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refusing = false;
        self.refusal_reason
            .update(cx, |field, cx| field.set_value("", window, cx));
        cx.notify();
    }

    fn mark_followed_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_request(
            AffiliationChanged::Updated,
            window,
            cx,
            |affiliate, request| async move { affiliate.mark_followed_up(request).await },
        );
    }

    /// "Procurar outro": the product leaves Garimpo and the owner goes
    /// there for another.
    fn give_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(program) = self.shown.as_ref().map(|shown| shown.affiliation.program) else {
            return;
        };
        self.run(
            AffiliationChanged::GivenUp,
            window,
            cx,
            move |affiliate| async move { affiliate.dismiss_refused_product(program).await },
        );
    }

    /// [`Self::run`] on the request shown.
    fn change_request<F, Fut>(
        &mut self,
        changed: AffiliationChanged,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: F,
    ) where
        F: FnOnce(Arc<Affiliate>, RecordId) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), AffiliateError>> + Send,
    {
        let Some(request) = self.request().map(|request| request.id) else {
            return;
        };
        self.run(changed, window, cx, move |affiliate| {
            change(affiliate, request)
        });
    }
}

impl AffiliationSection {
    /// Opens the page where the owner becomes an affiliate: the product's
    /// affiliation page, else its public page, else the market.
    fn page_button(&self, shown: &Shown) -> Option<Button> {
        let affiliation = &shown.affiliation;
        let (label, url) = match (&affiliation.affiliation_page, &affiliation.product_page) {
            (None, Some(page)) => ("Abrir página do produto".into(), page.clone()),
            (page, _) => affiliation_link(shown.program.platform, page.as_deref())?,
        };
        Some(
            Button::new("affiliation-open-page")
                .label(label)
                .icon(IconName::ExternalLink)
                .small()
                .on_click(move |_, _, cx| cx.open_url(&url)),
        )
    }

    fn affiliated_button(&self, label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("affiliation-confirm")
            .label(label)
            .small()
            .disabled(self.busy)
            .on_click(cx.listener(|this, _, window, cx| this.confirm_affiliated(window, cx)))
    }

    fn render_unknown(&self, shown: &Shown, market: &Market, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        v_flex()
            .gap_3()
            .child(
                div()
                    .font_medium()
                    .child("Este produtor aceita afiliados na hora ou precisa aprovar você?"),
            )
            .child(div().text_sm().text_color(t.text2).child(market.approval))
            .children(page_row(self.page_button(shown).map(Button::outline)))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("affiliation-immediate")
                            .label("Aceita na hora")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.answered = Some(Affiliation::Immediate);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("affiliation-on-request")
                            .label("Precisa aprovar")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    )
                    .child(self.affiliated_button("Já sou afiliado", cx).ghost()),
            )
            .into_any_element()
    }

    fn render_immediate(
        &self,
        shown: &Shown,
        market: &Market,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        v_flex()
            .gap_3()
            .child(
                div()
                    .font_medium()
                    .child("Este produtor aceita afiliados na hora"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(t.text2)
                    .child("Abra a página, afilie-se e volte aqui para criar o link."),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(t.text2)
                    .child(market.affiliating),
            )
            .children(page_row(self.page_button(shown).map(Button::primary)))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(self.affiliated_button("Já sou afiliado", cx).outline())
                    .child(
                        Button::new("affiliation-needs-approval")
                            .label("Ele pediu aprovação")
                            .ghost()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_asked(
        &self,
        shown: &Shown,
        market: &Market,
        request: &AffiliationRequest,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().font_medium().child(asked_text(request)))
                    .child(div().text_sm().text_color(t.text2).child(
                        "A plataforma não avisa o app: quando o produtor responder, marque aqui.",
                    )),
            )
            .child(if self.refusing {
                self.render_refusing(cx)
            } else {
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("affiliation-approved")
                            .label("Aprovado")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.approve(window, cx))),
                    )
                    .child(
                        Button::new("affiliation-refused")
                            .label("Recusado")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refusing = true;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .children(self.render_follow_up(shown, request, cx))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(t.text2)
                            .child(market.affiliating),
                    )
                    .children(page_row(self.page_button(shown).map(Button::outline))),
            )
            .child(self.render_requirements("O que ele pede", request, true, cx))
            .children(self.render_sent(request, cx))
            .into_any_element()
    }

    /// Why the producer refused, before the refusal is recorded.
    fn render_refusing(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .child("Por que ele recusou? Deixe em branco se ele não disse."),
            )
            .child(
                div()
                    .w(scaled(420.))
                    .child(Input::new(&self.refusal_reason).small()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("affiliation-confirm-refused")
                            .label("Marcar como recusado")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.refuse(window, cx))),
                    )
                    .child(
                        Button::new("affiliation-cancel-refused")
                            .label("Cancelar")
                            .ghost()
                            .small()
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.stop_refusing(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// The text that asks for an answer, once the request waited long
    /// enough.
    fn render_follow_up(
        &self,
        shown: &Shown,
        request: &AffiliationRequest,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = look(cx).tokens;
        let text = follow_up_text(&shown.program, request)
            .filter(|_| shown.affiliation.follow_up && !self.refusing)?;
        let copied = text.clone();
        Some(
            v_flex()
                .gap_2()
                .p_3()
                .rounded(t.radius_lg)
                .border(t.border_width)
                .border_color(t.accent_edge)
                .child(div().font_medium().child("Hora de cobrar uma resposta"))
                .child(div().text_sm().text_color(t.text2).child(format!(
                    "Já são {FOLLOW_UP_AFTER_DAYS} dias ou mais sem resposta. Mande este texto ao \
                     produtor por um contato direto e marque \"Já cobrei\": o app volta a \
                     lembrar em {FOLLOW_UP_AFTER_DAYS} dias.",
                )))
                .child(div().text_sm().child(destination::text(text, cx)))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::new("affiliation-copy-follow-up")
                                .label("Copiar")
                                .outline()
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copied.clone(),
                                    ));
                                    this.outcome =
                                        Some(Outcome::Done("Texto de cobrança copiado.".into()));
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("affiliation-followed-up")
                                .label("Já cobrei")
                                .outline()
                                .small()
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.mark_followed_up(window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_refused(&self, request: &AffiliationRequest, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().font_medium().child(match request.answered_at {
                        Some(at) => format!("O produtor recusou em {}", day_of(at)),
                        None => "O produtor recusou".into(),
                    }))
                    .when(!request.refusal_reason.is_empty(), |said| {
                        said.child(
                            div()
                                .text_sm()
                                .child(format!("Motivo: {}", request.refusal_reason)),
                        )
                    })
                    .child(div().text_sm().text_color(t.text2).child(
                        "\"Pedir de novo\" abre outro pedido com os textos deste, que fica \
                         guardado como foi enviado. \"Procurar outro\" tira este produto do \
                         Garimpo, com o motivo, e leva você para lá.",
                    )),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("affiliation-again")
                            .label("Pedir de novo")
                            .outline()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    )
                    .child(
                        Button::new("affiliation-give-up")
                            .label("Procurar outro")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.give_up(window, cx))),
                    )
                    .child(self.affiliated_button("Já sou afiliado", cx).ghost()),
            )
            .child(self.render_requirements("O que ele pedia", request, false, cx))
            .children(self.render_sent(request, cx))
            .into_any_element()
    }

    /// The attempts before the one shown, the last one first, each with
    /// what was asked and sent one click away.
    fn render_earlier(&self, shown: &Shown, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = look(cx).tokens;
        let earlier = &shown.affiliation.earlier;
        if earlier.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = earlier
            .iter()
            .rev()
            .enumerate()
            .map(|(index, request)| {
                let id = request.id;
                let open = self.open_attempt == Some(id);
                let asked: Vec<AnyElement> = request
                    .requirements
                    .iter()
                    .map(|requirement| {
                        div()
                            .text_sm()
                            .child(format!("- {}", requirement.text))
                            .into_any_element()
                    })
                    .collect();
                v_flex()
                    .gap_2()
                    .child(
                        table_row(&t)
                            .flex_wrap()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.))
                                    .text_sm()
                                    .child(attempt_text(request)),
                            )
                            .child(
                                Button::new(("affiliation-attempt", index))
                                    .label(if open { "Fechar" } else { "Ver o pedido" })
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_attempt = (!open).then_some(id);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(open, |row| {
                        row.when(asked.is_empty(), |row| {
                            row.child(kit::empty_state(
                                "Nada anotado do que ele pedia.",
                                vec![],
                                cx,
                            ))
                        })
                        .when(!asked.is_empty(), |row| {
                            row.child(div().font_medium().child("O que ele pedia"))
                                .children(asked)
                        })
                        .children(self.render_sent(request, cx))
                    })
                    .into_any_element()
            })
            .collect();
        Some(
            v_flex()
                .gap_2()
                .child(div().font_medium().child("Tentativas anteriores"))
                .children(rows)
                .into_any_element(),
        )
    }

    /// The texts as they were sent.
    fn render_sent(&self, request: &AffiliationRequest, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = look(cx).tokens;
        [
            ("Mensagem enviada", &request.texts.message),
            ("Plano de divulgação", &request.texts.plan),
            ("Posts de exemplo", &request.texts.sample_posts),
        ]
        .into_iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(title, text)| {
            v_flex()
                .gap_2()
                .child(div().font_medium().child(title))
                .child(
                    div()
                        .p_3()
                        .rounded(t.radius_lg)
                        .border(t.border_width)
                        .border_color(t.border)
                        .text_sm()
                        .child(text.clone()),
                )
                .into_any_element()
        })
        .collect()
    }

    fn render_affiliated(&self, shown: &Shown, cx: &Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let approved = shown
            .affiliation
            .request
            .as_ref()
            .filter(|request| request.status == RequestStatus::Approved)
            .and_then(|request| request.answered_at);
        v_flex()
            .gap_1()
            .child(
                div()
                    .font_medium()
                    .child("Você já é afiliado deste produto"),
            )
            .child(div().text_sm().text_color(t.text2).child(match approved {
                Some(at) => format!("Confirmado por você em {}.", day_of(at)),
                None => "O app já guarda um link ou uma venda dele.".into(),
            }))
            .into_any_element()
    }
}

/// The page button in a row of its own, so it does not stretch.
fn page_row(button: Option<Button>) -> Option<AnyElement> {
    button.map(|button| h_flex().child(button).into_any_element())
}

impl Render for AffiliationSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let section = v_flex()
            .gap_3()
            .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)));
        let (Some(shown), Some(form)) = (self.shown.clone(), self.form()) else {
            return section;
        };
        let request = shown.affiliation.request.clone();
        let body = match (form, market(shown.program.platform), &request) {
            (Form::Unknown, Some(market), _) => self.render_unknown(&shown, &market, cx),
            (Form::Immediate, Some(market), _) => self.render_immediate(&shown, &market, cx),
            (Form::Preparing, Some(market), Some(request)) => {
                self.render_preparing(&shown, &market, request, cx)
            }
            (Form::Asked, Some(market), Some(request)) => {
                self.render_asked(&shown, &market, request, cx)
            }
            (Form::Refused, _, Some(request)) => self.render_refused(request, cx),
            // The attempt that failed to start starts again from here.
            (Form::Starting, _, _) if !self.busy => h_flex()
                .gap_2()
                .child(
                    Button::new("affiliation-start")
                        .label("Preparar o pedido")
                        .primary()
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                )
                .into_any_element(),
            (Form::Starting, _, _) => div()
                .text_sm()
                .text_color(t.text2)
                .child("Abrindo o pedido…")
                .into_any_element(),
            _ => self.render_affiliated(&shown, cx),
        };
        section
            .child(body)
            .children(self.render_earlier(&shown, cx))
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::*;

    fn affiliation(
        awaited: bool,
        takes: Option<Affiliation>,
        status: Option<RequestStatus>,
    ) -> ProgramAffiliation {
        let program = RecordId::from_u128(1);
        ProgramAffiliation {
            program,
            takes,
            affiliation_page: None,
            product_page: None,
            request: status.map(|status| AffiliationRequest {
                id: RecordId::from_u128(2),
                program,
                attempt: 1,
                status,
                texts: RequestTexts::default(),
                requirements: Vec::new(),
                asked_at: (status != RequestStatus::Preparing)
                    .then(|| Utc.with_ymd_and_hms(2026, 12, 27, 15, 0, 0).unwrap()),
                followed_up_at: None,
                answered_at: None,
                refusal_reason: String::new(),
            }),
            earlier: Vec::new(),
            awaited,
            follow_up: false,
        }
    }

    #[test]
    fn the_step_shows_the_attempt_then_the_answer_then_the_prospect() {
        use Affiliation::{Immediate, OnRequest};
        let form = |takes, status, answered| Form::of(&affiliation(true, takes, status), answered);

        assert_eq!(form(None, None, None), Form::Unknown);
        assert_eq!(form(Some(Immediate), None, None), Form::Immediate);
        assert_eq!(form(Some(OnRequest), None, None), Form::Starting);
        assert_eq!(form(None, None, Some(Immediate)), Form::Immediate);
        assert_eq!(
            form(Some(OnRequest), None, Some(Immediate)),
            Form::Immediate
        );
        for (status, shown) in [
            (RequestStatus::Preparing, Form::Preparing),
            (RequestStatus::Asked, Form::Asked),
            (RequestStatus::Refused, Form::Refused),
            (RequestStatus::Approved, Form::Affiliated),
        ] {
            assert_eq!(form(Some(Immediate), Some(status), Some(Immediate)), shown);
        }
    }

    #[test]
    fn a_program_past_the_step_never_shows_its_request_as_waiting() {
        for status in [None, Some(RequestStatus::Asked)] {
            assert_eq!(
                Form::of(
                    &affiliation(false, Some(Affiliation::OnRequest), status),
                    None
                ),
                Form::Affiliated
            );
        }
    }

    #[test]
    fn the_list_says_where_the_affiliation_stands() {
        let text = |status| standing_text(&affiliation(true, None, status));
        assert_eq!(text(None), "falta se afiliar");
        assert_eq!(
            text(Some(RequestStatus::Asked)),
            "pedido enviado em 27/12/2026, sem resposta"
        );
        assert_eq!(
            text(Some(RequestStatus::Refused)),
            "pedido recusado pelo produtor"
        );
        let stalled = ProgramAffiliation {
            follow_up: true,
            ..affiliation(true, None, Some(RequestStatus::Asked))
        };
        assert_eq!(
            standing_text(&stalled),
            "pedido enviado em 27/12/2026, sem resposta: hora de cobrar"
        );
    }

    #[test]
    fn a_past_attempt_says_when_it_was_sent_and_why_it_was_refused() {
        let mut request = affiliation(true, None, Some(RequestStatus::Refused))
            .request
            .unwrap();
        request.answered_at = Some(Utc.with_ymd_and_hms(2026, 12, 30, 15, 0, 0).unwrap());
        assert_eq!(
            attempt_text(&request),
            "Tentativa 1 · enviada em 27/12/2026, recusada em 30/12/2026"
        );
        request.refusal_reason = "poucos seguidores".into();
        assert_eq!(
            attempt_text(&request),
            "Tentativa 1 · enviada em 27/12/2026, recusada em 30/12/2026: poucos seguidores"
        );
    }

    #[test]
    fn a_followed_up_request_says_both_days() {
        let mut request = affiliation(true, None, Some(RequestStatus::Asked))
            .request
            .unwrap();
        assert_eq!(asked_text(&request), "Pedido enviado em 27/12/2026");
        request.followed_up_at = Some(Utc.with_ymd_and_hms(2027, 1, 1, 15, 0, 0).unwrap());
        assert_eq!(
            asked_text(&request),
            "Pedido enviado em 27/12/2026, cobrado em 01/01/2027"
        );
    }
}
