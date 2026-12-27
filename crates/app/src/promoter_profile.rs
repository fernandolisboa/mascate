//! "Perfil de divulgador" (#244, ADR 0041 decision 3): what the owner tells
//! producers about themselves, filled in once, on Divulgação or right in
//! the Afiliação step, and what it answers to each thing a producer asks.
//! The profile and the comparison live in the Marketing.

use std::sync::Arc;

use chrono::{NaiveDate, Utc};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Global, Subscription, Window, div, px};
use mascate_kernel::{RecordId, channel_day};
use mascate_marketing::{
    ADDRESS_MAX_CHARS, AUDIENCE_GOOD_FOR_DAYS, Audience, ChannelFacts, ChannelKind, Coverage,
    Doubt, Gap, ProfileAbout, ProfileChannel, ProfileError, ProfileFact, ProfileField,
    PromoterProfile, PromoterProfiles, typed_people,
};

use crate::appearance::look;
use crate::forms::{Outcome, day_text, input, notice, parse_day};
use crate::kit;
use crate::promotion_channels::ChannelChanges;

/// The app's Promoter Profile; absent when the database did not open.
pub struct AppPromoterProfiles(pub Arc<PromoterProfiles>);

impl Global for AppPromoterProfiles {}

fn promoter_profiles(cx: &App) -> Option<Arc<PromoterProfiles>> {
    cx.try_global::<AppPromoterProfiles>()
        .map(|app| app.0.clone())
}

/// Counts the changes to the profile, so each section showing it reads it
/// again.
#[derive(Default)]
struct ProfileChanges(u64);

impl Global for ProfileChanges {}

fn today() -> NaiveDate {
    channel_day(Utc::now())
}

fn failure(error: &ProfileError) -> String {
    match error {
        ProfileError::TooLong(field) => format!(
            "{} passou do limite de {} caracteres.",
            match field {
                ProfileField::Introduction => "A apresentação",
                ProfileField::Niches => "A lista de nichos",
                ProfileField::Experience => "A experiência",
                ProfileField::Results => "O texto dos resultados",
                ProfileField::Posts => "O que você publica num canal",
            },
            field.max_chars()
        ),
        ProfileError::BadAddress => format!(
            "O endereço público é um link ou um @nome, sem espaços, com até {ADDRESS_MAX_CHARS} \
             caracteres."
        ),
        ProfileError::CheckedInTheFuture => {
            "O dia em que você conferiu a audiência não pode ser depois de hoje.".into()
        }
        ProfileError::NoSuchChannel => {
            "Um dos canais foi apagado; a lista foi atualizada. Salve de novo.".into()
        }
        ProfileError::Unreadable(_) | ProfileError::Sql(_) => {
            format!("Não consegui ler ou gravar o perfil no banco: {error}")
        }
    }
}

/// "5.200".
fn grouped(number: u32) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push('.');
        }
        text.push(digit);
    }
    text
}

/// What a channel of `kind` calls the people it reaches.
fn people(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::TelegramChannel => "inscritos",
        ChannelKind::WhatsAppGroup => "membros",
        ChannelKind::Instagram | ChannelKind::TikTok | ChannelKind::Pinterest => "seguidores",
        ChannelKind::PaidSearch | ChannelKind::PaidSocial | ChannelKind::Other => "pessoas",
    }
}

/// "Achados (Instagram): @achados, 5.200 seguidores em 20/12/2026, publica
/// receitas".
fn channel_text(channel: &ProfileChannel) -> String {
    let facts = &channel.facts;
    let said: Vec<String> = [
        (!facts.address.is_empty()).then(|| facts.address.clone()),
        facts.audience.map(|audience| {
            format!(
                "{} {} em {}",
                grouped(audience.size),
                people(channel.kind),
                day_text(audience.checked_on)
            )
        }),
        (!facts.posts.is_empty()).then(|| format!("publica {}", facts.posts)),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!(
        "{} ({}): {}",
        channel.name,
        channel.kind.name(),
        said.join(", ")
    )
}

fn channels_text(channels: &[ProfileChannel]) -> String {
    channels
        .iter()
        .map(channel_text)
        .collect::<Vec<_>>()
        .join("; ")
}

fn fact_text(fact: &ProfileFact) -> String {
    match fact {
        ProfileFact::Channels(channels) => channels_text(channels),
        ProfileFact::Experience(text) | ProfileFact::Results(text) => text.clone(),
    }
}

/// The channels whose audience a comparison leaned on.
fn channels_of(coverage: &Coverage) -> &[ProfileChannel] {
    match coverage {
        Coverage::Covered(ProfileFact::Channels(channels))
        | Coverage::CannotTell(
            Doubt::SaysMore(ProfileFact::Channels(channels)) | Doubt::SeveralNetworks(channels),
        ) => channels,
        Coverage::Missing(Gap::Audience { channel, .. }) => std::slice::from_ref(channel),
        _ => &[],
    }
}

/// Asks to look again at the audience numbers of `channels` that are old on
/// `today`.
fn check_again_text(channels: &[ProfileChannel], today: NaiveDate) -> Option<String> {
    let old: Vec<&str> = channels
        .iter()
        .filter(|channel| {
            channel
                .facts
                .audience
                .is_some_and(|audience| audience.is_old(today))
        })
        .map(|channel| channel.name.as_str())
        .collect();
    (!old.is_empty()).then(|| {
        format!(
            "O número de {} tem mais de {AUDIENCE_GOOD_FOR_DAYS} dias: confira de novo.",
            old.join(", ")
        )
    })
}

/// How a comparison reads: a word for where it stands, and the fact that
/// covers it or what to do.
fn coverage_text(coverage: &Coverage) -> (&'static str, String) {
    match coverage {
        Coverage::Covered(fact) => ("Coberto", fact_text(fact)),
        Coverage::Missing(gap) => ("Falta", gap_text(gap)),
        Coverage::CannotTell(Doubt::OutsideTheApp) => (
            "Fora do app",
            "Combine direto com o produtor e marque aqui quando estiver feito.".into(),
        ),
        Coverage::CannotTell(Doubt::PerProduct) => (
            "Fora do perfil",
            "O plano é deste produto: escreva na mensagem como você vai divulgar.".into(),
        ),
        Coverage::CannotTell(doubt) => ("Não dá para saber", doubt_text(doubt)),
    }
}

fn gap_text(gap: &Gap) -> String {
    match gap {
        Gap::Experience => "Conte a sua experiência no perfil abaixo.".into(),
        Gap::Results => "Escreva no perfil abaixo os resultados que você pode provar.".into(),
        Gap::AnyChannel => {
            "Você não tem canal de divulgação cadastrado: crie um em Divulgação.".into()
        }
        Gap::ChannelOn(network) => format!(
            "Você não tem canal de {network} cadastrado. Se já tem um, cadastre em Divulgação; \
             senão, crie antes de pedir."
        ),
        Gap::FactsOf(channel) => format!(
            "O perfil não diz nada do canal {}: preencha abaixo.",
            channel.name
        ),
        Gap::AddressOf(channel) => format!(
            "Preencha no perfil o endereço público de {}, para o produtor ver o que você publica.",
            channel.name
        ),
        Gap::Audience { channel, minimum } => {
            let size = channel.facts.audience.map_or(0, |audience| audience.size);
            format!(
                "Ele pede pelo menos {} e {} tem {} {}. Cresça o canal, ou explique na mensagem por que vale \
                 a pena mesmo assim.",
                grouped(*minimum),
                channel.name,
                grouped(size),
                people(channel.kind)
            )
        }
    }
}

fn doubt_text(doubt: &Doubt) -> String {
    match doubt {
        Doubt::Wording => "O app não consegue comparar este pedido: confira você.".into(),
        Doubt::SaysMore(fact) => format!(
            "O perfil diz: {}. O pedido diz mais que isso: confira você.",
            fact_text(fact).trim_end_matches('.')
        ),
        Doubt::AudienceOf(channel) => format!(
            "O perfil não diz quantos {} {} tem: preencha abaixo.",
            people(channel.kind),
            channel.name
        ),
        Doubt::PostsOf(channel) => format!(
            "O perfil não diz o que você publica em {}: preencha abaixo.",
            channel.name
        ),
        Doubt::NetworkOf(channel) => format!(
            "O app não sabe em que rede fica {}. Se é a que ele pede, ponha o nome da rede no \
             canal, em Divulgação.",
            channel.name
        ),
        Doubt::SeveralNetworks(channels) => format!(
            "Você tem {}, e falta o resto. Veja se um só basta.",
            channels_text(channels)
        ),
        Doubt::NoKind => "O perfil não responde a isto: confira você.".into(),
        // `coverage_text` says these with a word of their own.
        Doubt::PerProduct | Doubt::OutsideTheApp => String::new(),
    }
}

/// What the profile answers to one Requirement, under it.
pub(crate) fn coverage_view(coverage: &Coverage, cx: &App) -> AnyElement {
    let t = look(cx).tokens;
    let (standing, detail) = coverage_text(coverage);
    let ink = match coverage {
        Coverage::Covered(_) => t.success,
        Coverage::Missing(_) => t.accent_text,
        Coverage::CannotTell(_) => t.text2,
    };
    h_flex()
        .items_start()
        .gap_2()
        .pl_6()
        .child(kit::tag(standing, ink, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(t.text2)
                .child(detail)
                .children(
                    check_again_text(channels_of(coverage), today())
                        .map(|text| div().text_color(t.accent_text).child(text)),
                ),
        )
        .into_any_element()
}

/// The texts of a channel's fields: address, audience, the day it was
/// checked and what it posts.
type ChannelTexts = [String; 4];

fn channel_texts(facts: &ChannelFacts) -> ChannelTexts {
    [
        facts.address.clone(),
        facts
            .audience
            .map_or_else(String::new, |audience| grouped(audience.size)),
        facts
            .audience
            .map_or_else(String::new, |audience| day_text(audience.checked_on)),
        facts.posts.clone(),
    ]
}

/// The facts typed for `channel`; a number without a day was checked
/// `today`.
fn typed_facts(
    [address, audience, checked_on, posts]: ChannelTexts,
    channel: &str,
    today: NaiveDate,
) -> Result<ChannelFacts, String> {
    let audience = if audience.trim().is_empty() {
        None
    } else {
        let size = typed_people(&audience).ok_or_else(|| {
            format!("Em {channel}, digite a audiência como um número: 5.200 ou 5 mil.")
        })?;
        let checked_on = if checked_on.trim().is_empty() {
            today
        } else {
            parse_day(&checked_on)
                .ok_or_else(|| format!("Em {channel}, digite o dia como {}.", day_text(today)))?
        };
        Some(Audience { size, checked_on })
    };
    Ok(ChannelFacts {
        address,
        audience,
        posts,
    })
}

/// The texts of the profile's own fields: introduction, niches, experience
/// and results.
fn about_texts(about: &ProfileAbout) -> [String; 4] {
    [
        about.introduction.clone(),
        about.niches.join(", "),
        about.experience.clone(),
        about.results.clone(),
    ]
}

fn typed_about([introduction, niches, experience, results]: [String; 4]) -> ProfileAbout {
    ProfileAbout {
        introduction,
        niches: niches.split(',').map(str::to_owned).collect(),
        experience,
        results,
    }
}

/// One channel's fields, with the texts they were last filled with.
struct ChannelFields {
    channel: RecordId,
    name: String,
    kind: ChannelKind,
    fields: [Entity<InputState>; 4],
    filled: ChannelTexts,
    _audience: Subscription,
}

impl ChannelFields {
    fn texts(&self, cx: &App) -> ChannelTexts {
        self.fields
            .each_ref()
            .map(|field| field.read(cx).value().to_string())
    }
}

pub struct PromoterProfileSection {
    /// As last read; `None` until then.
    profile: Option<PromoterProfile>,
    /// The fields are open.
    editing: bool,
    introduction: Entity<TextareaState>,
    niches: Entity<InputState>,
    experience: Entity<TextareaState>,
    results: Entity<TextareaState>,
    /// The texts the fields above were last filled with: what differs was
    /// typed and not saved yet.
    filled: [String; 4],
    channels: Vec<ChannelFields>,
    busy: bool,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    outcome: Option<Outcome>,
    _subscriptions: Vec<Subscription>,
}

impl PromoterProfileSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 8)
                    .placeholder(placeholder)
            })
        };
        let subscriptions = vec![
            cx.observe_global_in::<ProfileChanges>(window, Self::refresh),
            cx.observe_global_in::<ChannelChanges>(window, Self::refresh),
        ];
        let mut section = Self {
            profile: None,
            editing: false,
            introduction: text("Quem é você e como divulga", window, cx),
            niches: input("culinária, casa, organização", window, cx),
            experience: text(
                "Há quanto tempo divulga, em que plataformas, com que tipo de produto",
                window,
                cx,
            ),
            results: text(
                "Só o que você pode provar, como vendas que aparecem no painel",
                window,
                cx,
            ),
            filled: Default::default(),
            channels: Vec::new(),
            busy: false,
            reads: 0,
            outcome: None,
            _subscriptions: subscriptions,
        };
        section.refresh(window, cx);
        section
    }

    /// The profile as last read.
    pub fn profile(&self) -> Option<&PromoterProfile> {
        self.profile.as_ref()
    }

    /// Reads the profile again; what the owner typed and did not save stays.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profiles) = promoter_profiles(cx) else {
            return;
        };
        self.reads += 1;
        let read = self.reads;
        let working = cx
            .background_executor()
            .spawn(async move { profiles.profile().await });
        cx.spawn_in(window, async move |this, cx| {
            let profile = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.reads != read {
                    return;
                }
                match profile {
                    Ok(profile) => this.fill(profile, window, cx),
                    Err(error) => this.outcome = Some(Outcome::Failed(failure(&error).into())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn about_typed(&self, cx: &App) -> [String; 4] {
        [
            self.introduction.read(cx).value().to_string(),
            self.niches.read(cx).value().to_string(),
            self.experience.read(cx).value().to_string(),
            self.results.read(cx).value().to_string(),
        ]
    }

    fn set_about(&self, at: usize, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let area = match at {
            0 => &self.introduction,
            1 => {
                self.niches
                    .update(cx, |field, cx| field.set_value(text, window, cx));
                return;
            }
            2 => &self.experience,
            _ => &self.results,
        };
        area.update(cx, |field, cx| field.set_value(text, window, cx));
    }

    /// Puts `profile` in the fields the owner did not change.
    fn fill(&mut self, profile: PromoterProfile, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.about_typed(cx);
        let texts = about_texts(&profile.about);
        for (at, text) in texts.iter().enumerate() {
            if typed[at] == self.filled[at] && typed[at] != *text {
                self.set_about(at, text.clone(), window, cx);
            }
        }
        self.filled = texts;
        let mut before = std::mem::take(&mut self.channels);
        self.channels = profile
            .channels
            .iter()
            .map(|channel| {
                let mut fields = before
                    .iter()
                    .position(|fields| fields.channel == channel.channel)
                    .map(|at| before.swap_remove(at))
                    .unwrap_or_else(|| Self::channel_fields(channel, window, cx));
                fields.name = channel.name.clone();
                fields.kind = channel.kind;
                let typed = fields.texts(cx);
                let texts = channel_texts(&channel.facts);
                for (at, text) in texts.iter().enumerate() {
                    if typed[at] == fields.filled[at] && typed[at] != *text {
                        fields.fields[at]
                            .update(cx, |field, cx| field.set_value(text.clone(), window, cx));
                    }
                }
                fields.filled = texts;
                fields
            })
            .collect();
        self.profile = Some(profile);
    }

    fn channel_fields(
        channel: &ProfileChannel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ChannelFields {
        let fields = [
            input("Link ou @nome", window, cx),
            input("5.200", window, cx),
            input("Vazio, hoje", window, cx),
            input("Receitas rápidas, 3 posts por semana", window, cx),
        ];
        let id = channel.channel;
        let audience = cx.subscribe_in(
            &fields[1],
            window,
            move |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.audience_typed(id, window, cx);
                }
            },
        );
        ChannelFields {
            channel: id,
            name: channel.name.clone(),
            kind: channel.kind,
            fields,
            filled: Default::default(),
            _audience: audience,
        }
    }

    /// A new audience number was read today: the old day no longer says
    /// when, unless the owner typed another one.
    fn audience_typed(&mut self, channel: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = self
            .channels
            .iter()
            .find(|fields| fields.channel == channel)
        else {
            return;
        };
        let [_, audience, checked_on, _] = fields.texts(cx);
        let [_, filled_audience, filled_day, _] = &fields.filled;
        if audience != *filled_audience && !filled_day.is_empty() && checked_on == *filled_day {
            fields.fields[2].update(cx, |field, cx| {
                field.set_value(day_text(today()), window, cx)
            });
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profiles) = promoter_profiles(cx).filter(|_| !self.busy) else {
            return;
        };
        let about = self.about_typed(cx);
        let sent: Vec<ChannelTexts> = self
            .channels
            .iter()
            .map(|fields| fields.texts(cx))
            .collect();
        let facts = self
            .channels
            .iter()
            .zip(&sent)
            .map(|(fields, texts)| {
                Ok((
                    fields.channel,
                    typed_facts(texts.clone(), &fields.name, today())?,
                ))
            })
            .collect::<Result<Vec<_>, String>>();
        let facts = match facts {
            Ok(facts) => facts,
            Err(text) => {
                self.outcome = Some(Outcome::Failed(text.into()));
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.outcome = None;
        let typed = typed_about(about.clone());
        let sent: Vec<(RecordId, ChannelTexts)> = self
            .channels
            .iter()
            .map(|fields| fields.channel)
            .zip(sent)
            .collect();
        let working = cx
            .background_executor()
            .spawn(async move { profiles.save(&typed, &facts).await });
        cx.spawn_in(window, async move |this, cx| {
            let saved = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match saved {
                    Ok(profile) => {
                        // What was typed after "Salvar" stays, and keeps the
                        // fields open.
                        let changed_since = this.about_typed(cx) != about
                            || this.channels.iter().any(|fields| {
                                sent.iter().any(|(channel, texts)| {
                                    *channel == fields.channel && *texts != fields.texts(cx)
                                })
                            });
                        this.filled = about;
                        for (channel, texts) in sent {
                            if let Some(fields) = this
                                .channels
                                .iter_mut()
                                .find(|fields| fields.channel == channel)
                            {
                                fields.filled = texts;
                            }
                        }
                        this.editing = changed_since;
                        this.fill(profile, window, cx);
                        this.outcome = Some(Outcome::Done("Perfil salvo.".into()));
                        cx.update_default_global::<ProfileChanges, _>(|changes, _| changes.0 += 1);
                    }
                    Err(error) => {
                        this.outcome = Some(Outcome::Failed(failure(&error).into()));
                        if matches!(error, ProfileError::NoSuchChannel) {
                            this.refresh(window, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Closes the fields, back to what is saved.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (at, text) in self.filled.clone().into_iter().enumerate() {
            self.set_about(at, text, window, cx);
        }
        for fields in &self.channels {
            for (field, text) in fields.fields.iter().zip(&fields.filled) {
                field.update(cx, |field, cx| field.set_value(text.clone(), window, cx));
            }
        }
        self.editing = false;
        self.outcome = None;
        cx.notify();
    }

    /// The profile as saved, a line for each thing filled in.
    fn render_saved(&self, profile: &PromoterProfile, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let [introduction, niches, experience, results] = about_texts(&profile.about);
        let filled: Vec<ProfileChannel> = profile
            .channels
            .iter()
            .filter(|channel| !channel.facts.is_empty())
            .cloned()
            .collect();
        let lines: Vec<(&'static str, String)> = [
            ("Apresentação", introduction),
            ("Nichos", niches),
            ("Experiência", experience),
            ("Resultados", results),
        ]
        .into_iter()
        .filter(|(_, text)| !text.is_empty())
        .chain(
            filled
                .iter()
                .map(|channel| ("Canal", channel_text(channel))),
        )
        .collect();
        let empty = lines.is_empty();
        v_flex()
            .gap_2()
            .when(empty, |view| {
                view.child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child("Nada preenchido ainda. Tudo é opcional."),
                )
            })
            .children(lines.into_iter().map(|(label, text)| {
                h_flex()
                    .items_start()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .w(px(100.))
                            .flex_shrink_0()
                            .text_color(t.text2)
                            .child(label),
                    )
                    .child(div().flex_1().min_w_0().child(text))
            }))
            .children(
                check_again_text(&filled, today())
                    .map(|text| div().text_sm().text_color(t.accent_text).child(text)),
            )
            .child(
                h_flex().child(
                    Button::new("edit-profile")
                        .label(if empty {
                            "Preencher perfil"
                        } else {
                            "Editar perfil"
                        })
                        .outline()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.editing = true;
                            this.outcome = None;
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    fn render_fields(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let label = |text: &'static str| div().text_sm().child(text);
        let area = |text: &'static str, field: &Entity<TextareaState>| {
            v_flex()
                .gap_1()
                .child(label(text))
                .child(Textarea::new(field).small())
        };
        let channels = self.channels.iter().map(|fields| {
            let [address, audience, checked_on, posts] = &fields.fields;
            let field = |text: &'static str, width: f32, field: &Entity<InputState>| {
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(t.text2).child(text))
                    .child(div().w(px(width)).child(Input::new(field).small()))
            };
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().font_medium().child(fields.name.clone()))
                        .child(kit::tag(fields.kind.name(), t.text2, cx)),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(field("Endereço público", 240., address))
                        .child(field("Audiência", 110., audience))
                        .child(field("Conferida em", 120., checked_on))
                        .child(field("O que você publica ali", 320., posts)),
                )
        });
        v_flex()
            .gap_3()
            .child(area("Apresentação", &self.introduction))
            .child(
                v_flex()
                    .gap_1()
                    .child(label("Nichos, separados por vírgula"))
                    .child(div().w(px(420.)).child(Input::new(&self.niches).small())),
            )
            .child(area("Experiência", &self.experience))
            .child(area("Resultados que você pode provar", &self.results))
            .when(self.channels.is_empty(), |form| {
                form.child(div().text_sm().text_color(t.text2).child(
                    "Sem canal de divulgação ainda. Crie um em Divulgação para dizer onde você \
                     publica e para quantas pessoas.",
                ))
            })
            .children(channels)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("save-profile")
                            .label("Salvar perfil")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("cancel-profile")
                            .label("Cancelar")
                            .ghost()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for PromoterProfileSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = look(cx).tokens;
        let body = match &self.profile {
            _ if self.editing => Some(self.render_fields(cx)),
            Some(profile) => Some(self.render_saved(&profile.clone(), cx)),
            None => None,
        };
        v_flex()
            .gap_3()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface)
            .child(
                v_flex()
                    .gap_1()
                    .child(kit::section_heading("Perfil de divulgador"))
                    .child(div().text_sm().text_color(t.text2).child(
                        "O que você conta aos produtores quando pede afiliação. Preencha uma vez: \
                         o app compara com o que cada um pede e mostra o que falta.",
                    )),
            )
            .children(self.outcome.as_ref().map(|outcome| notice(outcome, cx)))
            .children(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, month, day).unwrap()
    }

    fn achados(audience: Option<Audience>) -> ProfileChannel {
        ProfileChannel {
            channel: RecordId::from_u128(1),
            name: "Achados".into(),
            kind: ChannelKind::Instagram,
            facts: ChannelFacts {
                address: "@achados".into(),
                audience,
                posts: String::new(),
            },
        }
    }

    fn audience(size: u32, checked_on: NaiveDate) -> Option<Audience> {
        Some(Audience { size, checked_on })
    }

    #[test]
    fn numbers_are_grouped_as_brazilians_read_them() {
        for (number, text) in [
            (0, "0"),
            (999, "999"),
            (5_200, "5.200"),
            (1_234_567, "1.234.567"),
        ] {
            assert_eq!(grouped(number), text);
            assert_eq!(typed_people(text), Some(number));
        }
    }

    #[test]
    fn a_covered_requirement_shows_the_fact_and_a_small_audience_what_to_do() {
        let channel = achados(audience(5_200, day(12, 20)));
        assert_eq!(
            coverage_text(&Coverage::Covered(ProfileFact::Channels(vec![
                channel.clone()
            ]))),
            (
                "Coberto",
                "Achados (Instagram): @achados, 5.200 seguidores em 20/12/2026".into()
            )
        );
        let (standing, detail) = coverage_text(&Coverage::Missing(Gap::Audience {
            channel,
            minimum: 10_000,
        }));
        assert_eq!(standing, "Falta");
        assert!(detail.starts_with("Ele pede pelo menos 10.000 e Achados tem 5.200 seguidores."));
        assert_eq!(
            coverage_text(&Coverage::CannotTell(Doubt::OutsideTheApp)).0,
            "Fora do app"
        );
    }

    #[test]
    fn an_old_audience_asks_to_be_checked_again_wherever_it_was_compared() {
        let channel = achados(audience(5_200, day(9, 1)));
        for coverage in [
            Coverage::Covered(ProfileFact::Channels(vec![channel.clone()])),
            Coverage::Missing(Gap::Audience {
                channel: channel.clone(),
                minimum: 10_000,
            }),
        ] {
            let text = |today| check_again_text(channels_of(&coverage), today);
            assert_eq!(text(day(11, 30)), None);
            assert_eq!(
                text(day(12, 1)).as_deref(),
                Some("O número de Achados tem mais de 90 dias: confira de novo.")
            );
        }
        assert_eq!(check_again_text(&[achados(None)], day(12, 1)), None);
    }

    #[test]
    fn what_is_filled_in_the_fields_reads_back_the_same() {
        let facts = achados(audience(5_200, day(12, 20))).facts;
        assert_eq!(
            typed_facts(channel_texts(&facts), "Achados", day(12, 27)),
            Ok(facts)
        );
        assert_eq!(
            typed_facts(
                channel_texts(&ChannelFacts::default()),
                "Achados",
                day(12, 27)
            ),
            Ok(ChannelFacts::default())
        );
        let about = ProfileAbout {
            introduction: "Oi".into(),
            niches: vec!["casa".into(), "culinária".into()],
            experience: "Dois anos".into(),
            results: String::new(),
        };
        assert_eq!(
            typed_about(about_texts(&about)).niches,
            vec!["casa", " culinária"]
        );
    }

    #[test]
    fn a_number_without_a_day_was_checked_today() {
        let typed = |audience: &str, checked_on: &str| {
            typed_facts(
                [
                    String::new(),
                    audience.into(),
                    checked_on.into(),
                    String::new(),
                ],
                "Achados",
                day(12, 27),
            )
        };
        assert_eq!(
            typed("5 mil", " ").unwrap().audience,
            audience(5_000, day(12, 27))
        );
        assert_eq!(
            typed("5.200", "20/12/2026").unwrap().audience,
            audience(5_200, day(12, 20))
        );
        assert!(typed("muitos", "").unwrap_err().contains("Achados"));
        assert!(typed("5.200", "ontem").unwrap_err().contains("27/12/2026"));
    }
}
