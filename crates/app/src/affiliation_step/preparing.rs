//! Before the request goes: what the producer asks for, read by the AI or
//! typed, and the texts the owner copies.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClipboardItem, Entity, Hsla, Window, div, px};
use mascate_affiliate::{
    AffiliateError, AffiliationRequest, NewRequirement, Program, RequestStatus, RequestTexts,
    Requirement, RequirementKind,
};
use mascate_kernel::RecordId;
use mascate_marketing::{ProducerAsk, compare, template_message};

use super::{AffiliationChanged, AffiliationSection, Shown, Writing, page_row};
use crate::affiliate::failure;
use crate::affiliate_markets::Market;
use crate::appearance::look;
use crate::controls::{Button, Checkbox, Input, Textarea};
use crate::destination;
use crate::forms::{Outcome, notice};
use crate::kit;
use crate::listing_copy::{anthropic_state, listing_copy, writing_off};
use crate::promoter_profile::{coverage_view, today};
use crate::request_writing::{
    ask_of, brief_of, kind_of, plan_warnings, product_of, reading_failure, reading_text,
    request_writing, writing_failure, written_text,
};
use crate::table::{scaled, table_row};

/// The texts of a request the owner writes, each in its field.
pub(super) struct TextFields {
    pub(super) producer_text: Entity<TextareaState>,
    pub(super) message: Entity<TextareaState>,
    pub(super) plan: Entity<TextareaState>,
    pub(super) sample_posts: Entity<TextareaState>,
}

impl TextFields {
    pub(super) fn all(&self) -> [&Entity<TextareaState>; 4] {
        [
            &self.producer_text,
            &self.message,
            &self.plan,
            &self.sample_posts,
        ]
    }

    pub(super) fn typed(&self, cx: &App) -> RequestTexts {
        let typed = |field: &Entity<TextareaState>| field.read(cx).value().to_string();
        RequestTexts {
            producer_text: typed(&self.producer_text),
            message: typed(&self.message),
            plan: typed(&self.plan),
            sample_posts: typed(&self.sample_posts),
        }
    }

    pub(super) fn fill(&self, texts: &RequestTexts, window: &mut Window, cx: &mut App) {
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
pub(super) struct Proposal {
    pub(super) kind: RequirementKind,
    pub(super) text: Entity<InputState>,
    pub(super) excerpt: String,
    pub(super) kept: bool,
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

impl AffiliationSection {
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
    pub(super) fn drop_added_proposals(&mut self, cx: &App) {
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

    pub(super) fn render_preparing(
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

    /// The Requirements, and the field that adds one while the request is
    /// `open`.
    pub(super) fn render_requirements(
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
                                    .w(scaled(420.))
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
                if self.removing != Some(id) {
                    return row.child(
                        Button::new(("requirement-remove", index))
                            .label("Tirar")
                            .ghost()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.removing = Some(id);
                                cx.notify();
                            })),
                    );
                }
                row.child(div().text_xs().child("Tirar o requisito?"))
                    .child(
                        Button::new(("requirement-confirm-remove", index))
                            .label("Tirar")
                            .danger()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.removing = None;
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
                    .child(
                        Button::new(("requirement-keep", index))
                            .label("Manter")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.removing = None;
                                cx.notify();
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
}
