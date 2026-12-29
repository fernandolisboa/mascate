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

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Entity, EventEmitter, Hsla, Subscription, Window, div, px,
};
use mascate_affiliate::{
    Affiliate, AffiliateError, Affiliation, AffiliationRequest, FOLLOW_UP_AFTER_DAYS,
    NewRequirement, Program, ProgramAffiliation, RequestStatus, RequestTexts, Requirement,
    RequirementKind,
};
use mascate_kernel::{RecordId, Timestamp, channel_day};
use mascate_marketing::{ProducerAsk, compare, follow_up_message, template_message};

use crate::affiliate::{affiliate, failure};
use crate::affiliate_markets::{Market, affiliation_link, market};
use crate::appearance::look;
use crate::destination;
use crate::forms::{Outcome, day_text, input, notice};
use crate::kit;
use crate::listing_copy::{anthropic_state, listing_copy, writing_off};
use crate::ordered_saves::OrderedSaves;
use crate::promoter_profile::{PromoterProfileSection, coverage_view, today};
use crate::request_writing::{
    ask_of, brief_of, kind_of, plan_warnings, product_of, reading_failure, reading_text,
    request_writing, writing_failure, written_text,
};
use crate::table::table_row;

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

/// The texts of a request the owner writes, each in its field.
struct TextFields {
    producer_text: Entity<TextareaState>,
    message: Entity<TextareaState>,
    plan: Entity<TextareaState>,
    sample_posts: Entity<TextareaState>,
}

impl TextFields {
    fn all(&self) -> [&Entity<TextareaState>; 4] {
        [
            &self.producer_text,
            &self.message,
            &self.plan,
            &self.sample_posts,
        ]
    }

    fn typed(&self, cx: &App) -> RequestTexts {
        let typed = |field: &Entity<TextareaState>| field.read(cx).value().to_string();
        RequestTexts {
            producer_text: typed(&self.producer_text),
            message: typed(&self.message),
            plan: typed(&self.plan),
            sample_posts: typed(&self.sample_posts),
        }
    }

    fn fill(&self, texts: &RequestTexts, window: &mut Window, cx: &mut App) {
        for (field, text) in self.all().into_iter().zip([
            &texts.producer_text,
            &texts.message,
            &texts.plan,
            &texts.sample_posts,
        ]) {
            if field.read(cx).value().as_ref() != text.as_str() {
                field.update(cx, |field, cx| field.set_value(text.clone(), window, cx));
            }
        }
    }
}

/// Something the AI read in the producer's text, until the owner adds it.
struct Proposal {
    kind: RequirementKind,
    text: Entity<InputState>,
    excerpt: String,
    kept: bool,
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

    fn add_requirement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.request().map(|request| request.id) else {
            return;
        };
        let text = self.requirement.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.outcome = Some(Outcome::Failed(
                failure(&AffiliateError::NoRequirement).into(),
            ));
            cx.notify();
            return;
        }
        let kind = self.kind;
        self.requirement
            .update(cx, |field, cx| field.set_value("", window, cx));
        self.run(
            AffiliationChanged::Updated,
            window,
            cx,
            move |affiliate| async move {
                affiliate
                    .add_requirements(request, &[NewRequirement::typed(kind, text)])
                    .await
            },
        );
    }

    /// Reads the producer's text with the AI and proposes what it found.
    fn read_producer_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(writing), Some((_, writer)), Some((request, texts))) =
            (request_writing(cx), listing_copy(cx), self.written(cx))
        else {
            return;
        };
        self.writing = Some(Writing::Reading);
        self.reading_outcome = None;
        let working = cx.background_executor().spawn(async move {
            writing
                .read_asks(writer.as_ref(), &texts.producer_text)
                .await
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.writing = None;
                if this.is_preparing(request) {
                    this.reading_outcome = Some(match read {
                        Ok(read) => {
                            this.propose(&read.asks, window, cx);
                            Outcome::Done(reading_text(&read, this.proposals.len()).into())
                        }
                        Err(error) => Outcome::Failed(reading_failure(&error).into()),
                    });
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The request is still the one shown, with its texts open.
    fn is_preparing(&self, request: RecordId) -> bool {
        self.request()
            .is_some_and(|kept| kept.id == request && kept.status == RequestStatus::Preparing)
    }

    fn propose(&mut self, asks: &[ProducerAsk], window: &mut Window, cx: &mut Context<Self>) {
        self.choosing_kind = None;
        self.proposals = asks
            .iter()
            .map(|ask| Proposal {
                kind: kind_of(ask.kind),
                text: cx.new(|cx| InputState::new(window, cx).default_value(ask.text.clone())),
                excerpt: ask.excerpt.clone(),
                kept: true,
            })
            .collect();
        self.drop_added_proposals(cx);
    }

    /// Takes out the proposals the request already has.
    fn drop_added_proposals(&mut self, cx: &App) {
        let Some(shown) = &self.shown else {
            return;
        };
        let added = shown
            .affiliation
            .request
            .as_ref()
            .map_or(&[][..], |request| &request.requirements);
        let before = self.proposals.len();
        self.proposals.retain(|proposal| {
            let text = proposal.text.read(cx).value();
            !added
                .iter()
                .any(|requirement| requirement.text == text.trim())
        });
        if self.proposals.len() != before {
            self.choosing_kind = None;
        }
    }

    /// Adds the proposals the owner kept, as they left them; the others go.
    fn confirm_proposals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.request().map(|request| request.id) else {
            return;
        };
        self.proposals.retain(|proposal| proposal.kept);
        self.choosing_kind = None;
        self.reading_outcome = None;
        let added: Vec<NewRequirement> = self
            .proposals
            .iter()
            .map(|proposal| NewRequirement {
                kind: proposal.kind,
                text: proposal.text.read(cx).value().to_string(),
                excerpt: proposal.excerpt.clone(),
            })
            .collect();
        self.run(
            AffiliationChanged::Updated,
            window,
            cx,
            move |affiliate| async move { affiliate.add_requirements(request, &added).await },
        );
    }

    fn discard_proposals(&mut self, cx: &mut Context<Self>) {
        self.proposals.clear();
        self.choosing_kind = None;
        self.reading_outcome = None;
        cx.notify();
    }

    /// Writes the message, the plan and the sample posts with the AI.
    fn write_texts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(writing), Some((_, writer)), Some(shown), Some(profile)) = (
            request_writing(cx),
            listing_copy(cx),
            &self.shown,
            self.profile.read(cx).profile(),
        ) else {
            return;
        };
        let Some(request) = &shown.affiliation.request else {
            return;
        };
        let brief = brief_of(&shown.program, request, profile);
        let request = request.id;
        self.writing = Some(Writing::Texts);
        self.writing_outcome = None;
        let working = cx
            .background_executor()
            .spawn(async move { writing.write_texts(writer.as_ref(), &brief).await });
        cx.spawn_in(window, async move |this, cx| {
            let written = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.writing = None;
                if this.is_preparing(request) {
                    this.writing_outcome = Some(match written {
                        Ok(written) => {
                            let said = written_text(&written);
                            this.replace_texts(
                                RequestTexts {
                                    message: written.message,
                                    plan: written.plan,
                                    sample_posts: written.sample_posts,
                                    ..this.texts.typed(cx)
                                },
                                window,
                                cx,
                            );
                            Outcome::Done(said.into())
                        }
                        Err(error) => Outcome::Failed(writing_failure(&error).into()),
                    });
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Puts the fixed message in place, filled with the profile.
    fn use_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(shown), Some(profile)) = (&self.shown, self.profile.read(cx).profile()) else {
            return;
        };
        let message = template_message(product_of(&shown.program), profile, today());
        self.replace_texts(
            RequestTexts {
                message,
                ..self.texts.typed(cx)
            },
            window,
            cx,
        );
        self.writing_outcome = Some(Outcome::Done(
            "Mensagem pronta com o que está no seu perfil. Complete com o que ele pede.".into(),
        ));
        cx.notify();
    }

    /// Puts `texts` in the fields, keeping what they replace.
    fn replace_texts(&mut self, texts: RequestTexts, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.texts.typed(cx);
        let had_texts = [&before.message, &before.plan, &before.sample_posts]
            .iter()
            .any(|text| !text.trim().is_empty());
        self.replaced = (had_texts && before != texts).then_some(before);
        self.texts.fill(&texts, window, cx);
        self.edited(cx);
    }

    /// Takes back the texts the last writing replaced; what the producer
    /// wrote stays as it is now.
    fn restore_texts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(before) = self.replaced.take() else {
            return;
        };
        let texts = RequestTexts {
            producer_text: self.texts.typed(cx).producer_text,
            ..before
        };
        self.texts.fill(&texts, window, cx);
        self.edited(cx);
        self.writing_outcome = Some(Outcome::Done("Seus textos de antes voltaram.".into()));
        cx.notify();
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

    fn render_preparing(
        &self,
        shown: &Shown,
        market: &Market,
        request: &AffiliationRequest,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let note = |text: &'static str, cx: &App| {
            div()
                .text_sm()
                .text_color(t.text2)
                .child(destination::text(text, cx))
        };
        let refused = shown
            .affiliation
            .earlier
            .last()
            .filter(|earlier| earlier.status == RequestStatus::Refused);
        v_flex()
            .gap_4()
            .children(refused.map(|refused| {
                kit::info_notice(
                    if refused.refusal_reason.is_empty() {
                        "Pedido novo, com o que ele pede e os textos do anterior. Mude o que \
                         achar melhor antes de pedir de novo."
                            .to_owned()
                    } else {
                        format!(
                            "Pedido novo, com o que ele pede e os textos do anterior. Ele recusou \
                             por: {}. Responda a isso antes de pedir de novo.",
                            refused.refusal_reason.trim_end_matches('.')
                        )
                    },
                    cx,
                )
            }))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_medium()
                            .child("Este produtor precisa aprovar você"),
                    )
                    .child(note(
                        "Junte aqui o que ele pede e prepare os textos. Tudo fica guardado \
                         enquanto você digita; quem envia o pedido é você, na plataforma.",
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().font_medium().child("1. O que o produtor escreveu"))
                    .children(page_row(self.page_button(shown).map(Button::outline)))
                    .child(Textarea::new(&self.texts.producer_text).small())
                    .child(self.render_reading(cx)),
            )
            .children(self.render_proposals(cx))
            .child(self.render_requirements("2. O que ele pede", request, true, cx))
            .child(self.render_texts(&shown.program, cx))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().font_medium().child("4. Faça o pedido"))
                    .child(note(market.affiliating, cx))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("affiliation-asked")
                                    .label("Já pedi")
                                    .primary()
                                    .small()
                                    .loading(self.busy)
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mark_asked(window, cx)
                                    })),
                            )
                            .child(self.affiliated_button("Já sou afiliado", cx).ghost()),
                    ),
            )
            .into_any_element()
    }

    /// The button that reads the producer's text, and how it went.
    fn render_reading(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let off = writing_off(&anthropic_state(cx), "ler o que ele pede");
        let empty = self.texts.producer_text.read(cx).value().trim().is_empty();
        let hint = off.clone().unwrap_or_else(|| {
            "O texto acima vai para a API da Claude, que lista o que ele pede para você conferir."
                .into()
        });
        v_flex()
            .gap_1()
            .child(
                h_flex().child(
                    Button::new("affiliation-read")
                        .label("Ler com IA o que ele pede")
                        .outline()
                        .small()
                        .loading(self.writing == Some(Writing::Reading))
                        .disabled(self.writing.is_some() || off.is_some() || empty)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.read_producer_text(window, cx)),
                        ),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child(destination::text(hint, cx)),
            )
            .children(
                self.reading_outcome
                    .as_ref()
                    .map(|outcome| notice(outcome, cx)),
            )
            .into_any_element()
    }

    /// What the AI read, for the owner to correct and add.
    fn render_proposals(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.proposals.is_empty() {
            return None;
        }
        let t = look(cx).tokens;
        let rows: Vec<AnyElement> = self
            .proposals
            .iter()
            .enumerate()
            .map(|(index, proposal)| self.render_proposal(index, proposal, cx))
            .collect();
        let kept = self
            .proposals
            .iter()
            .filter(|proposal| proposal.kept)
            .count();
        Some(
            v_flex()
                .gap_2()
                .p_3()
                .rounded(t.radius_lg)
                .border(t.border_width)
                .border_color(t.border)
                .child(div().font_medium().child("A IA leu estes pedidos"))
                .children(rows)
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::new("proposals-add")
                                .label("Adicionar os marcados")
                                .primary()
                                .small()
                                .disabled(self.busy || kept == 0)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_proposals(window, cx)
                                })),
                        )
                        .child(
                            Button::new("proposals-discard")
                                .label("Descartar todos")
                                .ghost()
                                .small()
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| this.discard_proposals(cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_proposal(
        &self,
        index: usize,
        proposal: &Proposal,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let choosing = self.choosing_kind == Some(index);
        let kinds = choosing.then(|| {
            let chips = RequirementKind::ALL
                .into_iter()
                .enumerate()
                .map(|(at, kind)| {
                    let chip = Button::new(("proposal-kind", index * 100 + at))
                        .label(kind.name())
                        .small();
                    if kind == proposal.kind {
                        chip.primary()
                    } else {
                        chip.ghost()
                    }
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(proposal) = this.proposals.get_mut(index) {
                            proposal.kind = kind;
                        }
                        this.choosing_kind = None;
                        cx.notify();
                    }))
                });
            h_flex().pl_6().flex_wrap().gap_1().children(chips)
        });
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Checkbox::new(("proposal-keep", index))
                            .checked(proposal.kept)
                            .on_click(cx.listener(move |this, kept: &bool, _, cx| {
                                if let Some(proposal) = this.proposals.get_mut(index) {
                                    proposal.kept = *kept;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.))
                            .child(Input::new(&proposal.text).small()),
                    )
                    .child(
                        Button::new(("proposal-choose-kind", index))
                            .label(format!("Tipo: {}", proposal.kind.name()))
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.choosing_kind =
                                    (this.choosing_kind != Some(index)).then_some(index);
                                cx.notify();
                            })),
                    ),
            )
            .children(kinds)
            .child(excerpt_line(&proposal.excerpt, t.text2))
            .into_any_element()
    }

    /// The texts of the request, with the buttons that write them.
    fn render_texts(&self, program: &Program, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let note = |text: String, cx: &App| {
            div()
                .text_sm()
                .text_color(t.text2)
                .child(destination::text(text, cx))
        };
        let texts = self.texts.typed(cx);
        let off = writing_off(&anthropic_state(cx), "escrever os textos");
        let has_key = off.is_none();
        let no_profile = self.profile.read(cx).profile().is_none();
        let hint = off.unwrap_or_else(|| {
            "O que está no seu perfil de divulgador e o que ele pede vão para a API da Claude, \
             menos os endereços dos canais: esses o app põe na mensagem. O que falta no perfil \
             não é inventado."
                .into()
        });
        let template = Button::new("affiliation-template")
            .label("Usar mensagem pronta")
            .small()
            .disabled(self.writing.is_some() || no_profile)
            .on_click(cx.listener(|this, _, window, cx| this.use_template(window, cx)));
        let part = |id: &'static str,
                    title: &'static str,
                    field: &Entity<TextareaState>,
                    text: String,
                    copied: &'static str,
                    cx: &mut Context<Self>| {
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .justify_between()
                        .child(div().text_sm().font_medium().child(title))
                        .child(copy_button(id, text, copied, cx)),
                )
                .child(Textarea::new(field).small())
        };
        v_flex()
            .gap_3()
            .child(div().font_medium().child("3. Textos do pedido"))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("affiliation-write")
                                    .label("Escrever com IA")
                                    .outline()
                                    .small()
                                    .loading(self.writing == Some(Writing::Texts))
                                    .disabled(self.writing.is_some() || !has_key || no_profile)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.write_texts(window, cx)
                                    })),
                            )
                            .child(if has_key {
                                template.ghost()
                            } else {
                                template.outline()
                            })
                            .children(self.replaced.is_some().then(|| {
                                Button::new("affiliation-restore")
                                    .label("Voltar aos textos de antes")
                                    .ghost()
                                    .small()
                                    .disabled(self.writing.is_some())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.restore_texts(window, cx)
                                    }))
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text2)
                            .child(destination::text(hint, cx)),
                    )
                    .children(
                        self.writing_outcome
                            .as_ref()
                            .map(|outcome| notice(outcome, cx)),
                    ),
            )
            .child(
                part(
                    "affiliation-copy-message",
                    "Mensagem ao produtor",
                    &self.texts.message,
                    texts.message,
                    "Mensagem copiada.",
                    cx,
                )
                .child(note(
                    "Se a página não tiver campo de mensagem, use o texto num contato direto com \
                     o produtor."
                        .into(),
                    cx,
                )),
            )
            .child({
                let warnings = plan_warnings(&texts.plan, &program.rules);
                part(
                    "affiliation-copy-plan",
                    "Plano de divulgação",
                    &self.texts.plan,
                    texts.plan,
                    "Plano copiado.",
                    cx,
                )
                .children(
                    warnings
                        .into_iter()
                        .map(|text| div().text_sm().text_color(t.accent_text).child(text)),
                )
            })
            .child(part(
                "affiliation-copy-posts",
                "Posts de exemplo",
                &self.texts.sample_posts,
                texts.sample_posts,
                "Posts copiados.",
                cx,
            ))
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
                    .w(px(420.))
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
                            row.child(
                                div()
                                    .text_sm()
                                    .text_color(t.text2)
                                    .child("Nada anotado do que ele pedia."),
                            )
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

    /// The Requirements, and the field that adds one while the request is
    /// `open`.
    fn render_requirements(
        &self,
        title: &'static str,
        request: &AffiliationRequest,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let rows: Vec<AnyElement> = request
            .requirements
            .iter()
            .enumerate()
            .map(|(index, requirement)| self.render_requirement(index, requirement, open, cx))
            .collect();
        let kinds = RequirementKind::ALL
            .into_iter()
            .enumerate()
            .map(|(index, kind)| {
                let chip = Button::new(("requirement-kind", index))
                    .label(kind.name())
                    .small();
                if kind == self.kind {
                    chip.primary()
                } else {
                    chip.ghost()
                }
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.kind = kind;
                    cx.notify();
                }))
            });
        v_flex()
            .gap_2()
            .child(div().font_medium().child(title))
            .when(rows.is_empty(), |list| {
                list.child(div().text_sm().text_color(t.text2).child(if open {
                    "Nada anotado. Se ele não pede nada, siga em frente."
                } else {
                    "Nada anotado."
                }))
            })
            .children(rows)
            .when(open, |list| {
                list.child(h_flex().flex_wrap().gap_1().children(kinds))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(420.))
                                    .child(Input::new(&self.requirement).small()),
                            )
                            .child(
                                Button::new("requirement-add")
                                    .label("Adicionar")
                                    .icon(IconName::Plus)
                                    .outline()
                                    .small()
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_requirement(window, cx)
                                    })),
                            ),
                    )
                    .child(self.profile.clone())
            })
            .into_any_element()
    }

    fn render_requirement(
        &self,
        index: usize,
        requirement: &Requirement,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let id = requirement.id;
        // An answered attempt stays as it was; today's profile says nothing
        // of it.
        let coverage = self
            .profile
            .read(cx)
            .profile()
            .filter(|_| open)
            .map(|profile| compare(ask_of(requirement.kind), &requirement.text, profile))
            .map(|coverage| div().w_full().child(coverage_view(&coverage, cx)));
        table_row(&t)
            .flex_wrap()
            .child(
                div().flex_1().min_w(px(220.)).child(
                    Checkbox::new(("requirement-done", index))
                        .label(requirement.text.clone())
                        .checked(requirement.done)
                        .disabled(!open || self.busy)
                        .on_click(cx.listener(move |this, done: &bool, window, cx| {
                            let done = *done;
                            this.run(
                                AffiliationChanged::Updated,
                                window,
                                cx,
                                move |affiliate| async move {
                                    affiliate.mark_requirement(id, done).await
                                },
                            );
                        })),
                ),
            )
            .child(kit::tag(requirement.kind.name(), t.text2, cx))
            .when(open, |row| {
                row.child(
                    Button::new(("requirement-remove", index))
                        .label("Tirar")
                        .ghost()
                        .small()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(
                                    AffiliationChanged::Updated,
                                    window,
                                    cx,
                                    move |affiliate| async move {
                                        affiliate.remove_requirement(id).await
                                    },
                                );
                        })),
                )
            })
            .children(
                (!requirement.excerpt.is_empty() && requirement.excerpt != requirement.text).then(
                    || {
                        div()
                            .w_full()
                            .child(excerpt_line(&requirement.excerpt, t.text2))
                    },
                ),
            )
            .children(coverage)
            .into_any_element()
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

/// The producer's words something was read from.
fn excerpt_line(excerpt: &str, ink: Hsla) -> AnyElement {
    div()
        .pl_6()
        .text_xs()
        .text_color(ink)
        .child(format!("Ele escreveu: “{excerpt}”"))
        .into_any_element()
}

/// Copies `text`, then says `copied`.
fn copy_button(
    id: &'static str,
    text: String,
    copied: &'static str,
    cx: &mut Context<AffiliationSection>,
) -> Button {
    Button::new(id)
        .label("Copiar")
        .outline()
        .small()
        .disabled(text.trim().is_empty())
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.trim().to_owned()));
            this.writing_outcome = Some(Outcome::Done(copied.into()));
            cx.notify();
        }))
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
