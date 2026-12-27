//! The Afiliação step of the Passo a passo (#243, ADR 0041): between
//! choosing the product and creating its link, the owner becomes its
//! affiliate. The section shows what the Affiliate holds of the open
//! Program and keeps what the owner types and marks; it only opens the
//! Platform's page, and never clicks or sends anything there. Each thing
//! the producer asks is compared with the Promoter Profile (#244), which
//! the owner fills in right here.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Entity, EventEmitter, Subscription, Window, div, px};
use mascate_affiliate::{
    Affiliate, AffiliateError, AffiliatePlatform, Affiliation, AffiliationRequest, Program,
    ProgramAffiliation, RequestStatus, Requirement, RequirementKind,
};
use mascate_kernel::{RecordId, Timestamp, channel_day};
use mascate_marketing::{ProfileAsk, compare};

use crate::affiliate::{affiliate, failure};
use crate::affiliate_markets::{Market, affiliation_link, market};
use crate::appearance::look;
use crate::forms::{Outcome, day_text, input, notice};
use crate::kit;
use crate::ordered_saves::OrderedSaves;
use crate::promoter_profile::{PromoterProfileSection, coverage_view};
use crate::sales::table_row;

/// How long the owner stops typing before the texts are saved.
const SAVE_AFTER: Duration = Duration::from_millis(600);

/// The owner changed where the affiliation stands.
pub struct AffiliationChanged {
    /// They are an affiliate now: the link is next.
    pub affiliated: bool,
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
        RequestStatus::Asked => match request.asked_at {
            Some(at) => format!("pedido enviado em {}, sem resposta", day_of(at)),
            None => "pedido enviado, sem resposta".into(),
        },
        RequestStatus::Approved => "afiliação aprovada".into(),
        RequestStatus::Refused => "pedido recusado pelo produtor".into(),
    }
}

/// A Requirement in the Marketing's words, which compares it.
fn ask_of(kind: RequirementKind) -> ProfileAsk {
    match kind {
        RequirementKind::Channel => ProfileAsk::Channel,
        RequirementKind::Experience => ProfileAsk::Experience,
        RequirementKind::Results => ProfileAsk::Results,
        RequirementKind::PromotionPlan => ProfileAsk::PromotionPlan,
        RequirementKind::ContentSample => ProfileAsk::ContentSample,
        RequirementKind::Contact => ProfileAsk::Contact,
        RequirementKind::Other => ProfileAsk::Other,
    }
}

/// The Program the step is on, as the Affiliate holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    platform: AffiliatePlatform,
    affiliation: ProgramAffiliation,
}

pub struct AffiliationSection {
    shown: Option<Shown>,
    /// What the owner answered when nothing says how the producer takes
    /// affiliates.
    answered: Option<Affiliation>,
    producer_text: Entity<TextareaState>,
    message: Entity<TextareaState>,
    requirement: Entity<InputState>,
    kind: RequirementKind,
    profile: Entity<PromoterProfileSection>,
    /// The texts as last read or sent to the disk.
    saved: (String, String),
    /// The texts have what the disk does not yet.
    unsaved: bool,
    /// Numbers each edit, so only the last one of a burst is saved.
    edits: u64,
    /// Every write goes through it, so an older text never lands over a
    /// newer one or after the request was sent.
    saves: OrderedSaves,
    busy: bool,
    outcome: Option<Outcome>,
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
        let profile = cx.new(|cx| PromoterProfileSection::new(window, cx));
        let mut subscriptions: Vec<Subscription> = [&producer_text, &message]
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
            producer_text,
            message,
            requirement: input("Ex.: perfil ativo no Instagram", window, cx),
            kind: RequirementKind::Channel,
            profile,
            saved: Default::default(),
            unsaved: false,
            edits: 0,
            saves: OrderedSaves::default(),
            busy: false,
            outcome: None,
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
            platform: program.platform,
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
            let (producer_text, message) = self.request().map_or_else(Default::default, |kept| {
                (kept.producer_text.clone(), kept.message.clone())
            });
            self.saved = (producer_text.clone(), message.clone());
            for (field, text) in [
                (&self.producer_text, producer_text),
                (&self.message, message),
            ] {
                field.update(cx, |field, cx| field.set_value(text, window, cx));
            }
            self.unsaved = false;
        }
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
    fn written(&self, cx: &Context<Self>) -> Option<(RecordId, String, String)> {
        let request = self
            .request()
            .filter(|request| request.status == RequestStatus::Preparing)?;
        Some((
            request.id,
            self.producer_text.read(cx).value().to_string(),
            self.message.read(cx).value().to_string(),
        ))
    }

    /// Saves the texts once the owner stops typing.
    fn edited(&mut self, cx: &mut Context<Self>) {
        let same = self
            .written(cx)
            .is_none_or(|(_, producer_text, message)| (producer_text, message) == self.saved);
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
        let (Some(affiliate), Some((request, producer_text, message))) =
            (affiliate(cx), self.written(cx))
        else {
            return;
        };
        self.unsaved = false;
        self.saved = (producer_text.clone(), message.clone());
        let saving = self.saves.save(
            async move {
                affiliate
                    .write_affiliation_request(request, &producer_text, &message)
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
    /// what changed. `affiliated` when it makes the owner an affiliate.
    fn run<F, Fut>(
        &mut self,
        affiliated: bool,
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
        if let Some((_, producer_text, message)) = &texts {
            self.saved = (producer_text.clone(), message.clone());
        }
        let working = self.saves.save(
            async move {
                if let Some((request, producer_text, message)) = texts {
                    affiliate
                        .write_affiliation_request(request, &producer_text, &message)
                        .await
                        .map_err(|error| failure(&error))?;
                }
                change(affiliate).await.map_err(|error| failure(&error))
            },
            cx.background_executor(),
        );
        cx.spawn_in(window, async move |this, cx| {
            let changed = working.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match changed {
                    Ok(()) => cx.emit(AffiliationChanged { affiliated }),
                    Err(text) => {
                        this.unsaved |= had_texts;
                        this.outcome = Some(Outcome::Failed(text.into()));
                        // What the screen shows may be what went stale.
                        cx.emit(AffiliationChanged { affiliated: false });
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
        self.run(false, window, cx, move |affiliate| async move {
            affiliate.start_affiliation_request(program).await?;
            Ok(())
        });
    }

    fn confirm_affiliated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(program) = self.shown.as_ref().map(|shown| shown.affiliation.program) else {
            return;
        };
        self.run(true, window, cx, move |affiliate| async move {
            affiliate.confirm_affiliated(program).await
        });
    }

    fn mark(&mut self, status: RequestStatus, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.request().map(|request| request.id) else {
            return;
        };
        let approved = status == RequestStatus::Approved;
        self.run(approved, window, cx, move |affiliate| async move {
            match status {
                RequestStatus::Asked => affiliate.mark_asked(request).await,
                RequestStatus::Approved => affiliate.approve_request(request).await,
                RequestStatus::Refused => affiliate.refuse_request(request).await,
                RequestStatus::Preparing => Ok(()),
            }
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
        self.run(false, window, cx, move |affiliate| async move {
            affiliate.add_requirement(request, kind, &text).await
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
            (page, _) => affiliation_link(shown.platform, page.as_deref())?,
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
        let message = self.message.read(cx).value().trim().to_owned();
        let note = |text: &'static str| div().text_sm().text_color(t.text2).child(text);
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_medium()
                            .child("Este produtor precisa aprovar você"),
                    )
                    .child(note(
                        "Junte aqui o que ele pede e escreva a mensagem. Tudo fica guardado \
                         enquanto você digita; quem envia o pedido é você, na plataforma.",
                    )),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().font_medium().child("1. O que o produtor escreveu"))
                    .children(page_row(self.page_button(shown).map(Button::outline)))
                    .child(Textarea::new(&self.producer_text).small()),
            )
            .child(self.render_requirements("2. O que ele pede", request, true, cx))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().font_medium().child("3. Mensagem ao produtor"))
                    .child(Textarea::new(&self.message).small())
                    .child(note(
                        "Se a página não tiver campo de mensagem, use o texto num contato direto \
                         com o produtor.",
                    ))
                    .child(
                        h_flex().child(
                            Button::new("affiliation-copy-message")
                                .label("Copiar mensagem")
                                .outline()
                                .small()
                                .disabled(message.is_empty())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_message(message.clone(), cx)
                                })),
                        ),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().font_medium().child("4. Faça o pedido"))
                    .child(note(market.affiliating))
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
                                        this.mark(RequestStatus::Asked, window, cx)
                                    })),
                            )
                            .child(self.affiliated_button("Já sou afiliado", cx).ghost()),
                    ),
            )
            .into_any_element()
    }

    fn copy_message(&mut self, message: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(message));
        self.outcome = Some(Outcome::Done("Mensagem copiada.".into()));
        cx.notify();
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
                    .child(div().font_medium().child(match request.asked_at {
                        Some(at) => format!("Pedido enviado em {}", day_of(at)),
                        None => "Pedido enviado".into(),
                    }))
                    .child(div().text_sm().text_color(t.text2).child(
                        "A plataforma não avisa o app: quando o produtor responder, marque aqui.",
                    )),
            )
            .child(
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
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.mark(RequestStatus::Approved, window, cx)
                            })),
                    )
                    .child(
                        Button::new("affiliation-refused")
                            .label("Recusado")
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.mark(RequestStatus::Refused, window, cx)
                            })),
                    ),
            )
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
                    .child(div().text_sm().text_color(t.text2).child(
                        "Você pode pedir de novo, ou escolher outro produto no Garimpo. Este \
                         pedido fica guardado como foi enviado.",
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
                    .child(self.affiliated_button("Já sou afiliado", cx).ghost()),
            )
            .child(self.render_requirements("O que ele pedia", request, false, cx))
            .children(self.render_sent(request, cx))
            .into_any_element()
    }

    /// The message as it was sent.
    fn render_sent(&self, request: &AffiliationRequest, cx: &Context<Self>) -> Option<AnyElement> {
        let t = look(cx).tokens;
        (!request.message.is_empty()).then(|| {
            v_flex()
                .gap_2()
                .child(div().font_medium().child("Mensagem enviada"))
                .child(
                    div()
                        .p_3()
                        .rounded(t.radius_lg)
                        .border(t.border_width)
                        .border_color(t.border)
                        .text_sm()
                        .child(request.message.clone()),
                )
                .into_any_element()
        })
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
                            this.run(false, window, cx, move |affiliate| async move {
                                affiliate.mark_requirement(id, done).await
                            });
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
                            this.run(false, window, cx, move |affiliate| async move {
                                affiliate.remove_requirement(id).await
                            });
                        })),
                )
            })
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
        let body = match (form, market(shown.platform), &request) {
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
        section.child(body)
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
                producer_text: String::new(),
                requirements: Vec::new(),
                message: String::new(),
                asked_at: (status != RequestStatus::Preparing)
                    .then(|| Utc.with_ymd_and_hms(2026, 12, 27, 15, 0, 0).unwrap()),
                answered_at: None,
            }),
            awaited,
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
    }
}
