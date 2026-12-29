//! A Prospect the owner types or completes by hand.

use chrono::NaiveDate;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Entity, Window, div};
use mascate_affiliate::{
    AffiliatePlatform, Affiliation, FoundProspect, Prospect, SignalOrigin, Signals, Support,
    prospect_key_of,
};
use mascate_kernel::{Currency, Money, Percentage, parse_amount};
use rust_decimal::Decimal;

use super::{Changed, ProspectsScreen};
use crate::affiliate_markets::MARKET_PLATFORMS;
use crate::appearance::look;
use crate::controls::{Button, Input};
use crate::forms::{Outcome, amount_text, day_text, input, notice, parse_day, percent_text};
use crate::kit::Framed as _;
use crate::preferences;
use crate::table::scaled;

/// What the owner typed in "Cadastrar à mão", as text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Typed {
    pub link: String,
    pub name: String,
    pub price: String,
    pub commission: String,
    pub commission_rate: String,
    pub temperature: String,
    pub blueprint: String,
    pub satisfaction: String,
    pub rating: String,
    pub reviews: String,
    pub students: String,
    pub launched: String,
    pub classes: String,
    pub hours: String,
    pub creator: String,
    pub creator_since: String,
    pub certificate: Option<bool>,
    pub video: Option<bool>,
    pub creator_verified: Option<bool>,
    pub affiliation: Option<Affiliation>,
    pub support: Option<Support>,
}

/// The Prospect `typed` describes on `platform`, keyed by its link unless
/// it completes `known`, which keeps its own key and gets only the signals
/// the owner changed. The error names the field to fix.
pub fn typed_prospect(
    platform: AffiliatePlatform,
    typed: &Typed,
    known: Option<&Prospect>,
) -> Result<FoundProspect, String> {
    let link = typed.link.trim();
    let key = match known {
        Some(known) => known.key.clone(),
        None => prospect_key_of(link).ok_or(
            "Cole o endereço da página do produto, começando com https://, para o app não \
             cadastrar o mesmo produto duas vezes.",
        )?,
    };
    if typed.name.trim().is_empty() {
        return Err("Digite o nome do produto.".into());
    }
    let money = |text: &str, what: &str| {
        optional(text, |text| {
            parse_amount(text)
                .filter(|amount| !amount.is_sign_negative())
                .map(|amount| Money::new(amount, Currency::Brl))
        })
        .map_err(|_| format!("Digite {what} como 97,00."))
    };
    let rate = |text: &str, what: &str| {
        optional(text, Percentage::parse)
            .map_err(|_| format!("Digite {what} como porcentagem de 0 a 100, ex.: 40."))
    };
    let count = |text: &str, what: &str| {
        optional(text, |text| text.replace('.', "").parse::<u32>().ok())
            .map_err(|_| format!("Digite {what} como número inteiro, ex.: 1200."))
    };
    let decimal = |text: &str, what: &str| {
        optional(text, |text| {
            parse_amount(text).filter(|d| !d.is_sign_negative())
        })
        .map_err(|_| format!("Digite {what} como número, ex.: 4,8."))
    };
    let day = |text: &str, what: &str| {
        optional(text, parse_day_or_year).map_err(|_| format!("Digite {what} como 07/11/2026."))
    };
    let page = (!link.is_empty()).then(|| link.to_owned());
    let signals = Signals {
        price: money(&typed.price, "o preço")?,
        commission: money(&typed.commission, "a comissão em R$")?,
        commission_rate: rate(&typed.commission_rate, "a comissão em %")?,
        temperature: count(&typed.temperature, "a temperatura")?,
        blueprint: rate(&typed.blueprint, "o Blueprint")?,
        satisfaction: rate(&typed.satisfaction, "a satisfação")?,
        rating: decimal(&typed.rating, "a nota")?,
        reviews: count(&typed.reviews, "as avaliações")?,
        students: count(&typed.students, "os alunos")?,
        launched: day(&typed.launched, "quando entrou")?,
        classes: count(&typed.classes, "as aulas")?,
        hours: decimal(&typed.hours, "as horas")?,
        creator: (!typed.creator.trim().is_empty()).then(|| typed.creator.trim().to_owned()),
        creator_since: day(&typed.creator_since, "desde quando o produtor está lá")?,
        certificate: typed.certificate,
        video: typed.video,
        creator_verified: typed.creator_verified,
        affiliation: typed.affiliation,
        support: typed.support,
        product_page: page,
        ..Signals::default()
    };
    Ok(FoundProspect {
        platform,
        key,
        name: typed.name.trim().to_owned(),
        signals: match known {
            Some(known) => signals.changed_from(&known.signals),
            None => signals,
        },
    })
}

/// What the owner typed for `prospect`, to complete it.
pub fn typed_from(prospect: &Prospect) -> Typed {
    let signals = &prospect.signals;
    let money = |money: Option<Money>| money.map(amount_text).unwrap_or_default();
    let rate = |rate: Option<Percentage>| rate.map(percent_text).unwrap_or_default();
    let count = |count: Option<u32>| count.map(|c| c.to_string()).unwrap_or_default();
    let decimal = |value: Option<Decimal>| {
        value
            .map(|value| value.normalize().to_string().replace('.', ","))
            .unwrap_or_default()
    };
    let day = |day: Option<NaiveDate>| day.map(day_text).unwrap_or_default();
    Typed {
        link: signals.product_page.clone().unwrap_or_default(),
        name: prospect.name.clone(),
        price: money(signals.price),
        commission: money(signals.commission),
        commission_rate: rate(signals.commission_rate),
        temperature: count(signals.temperature),
        blueprint: rate(signals.blueprint),
        satisfaction: rate(signals.satisfaction),
        rating: decimal(signals.rating),
        reviews: count(signals.reviews),
        students: count(signals.students),
        launched: day(signals.launched),
        classes: count(signals.classes),
        hours: decimal(signals.hours),
        creator: signals.creator.clone().unwrap_or_default(),
        creator_since: day(signals.creator_since),
        certificate: signals.certificate,
        video: signals.video,
        creator_verified: signals.creator_verified,
        affiliation: signals.affiliation,
        support: signals.support,
    }
}

/// Empty is `None`; anything else must read.
fn optional<T>(text: &str, read: impl Fn(&str) -> Option<T>) -> Result<Option<T>, ()> {
    match text.trim() {
        "" => Ok(None),
        text => read(text).map(Some).ok_or(()),
    }
}

/// A day, or a year alone as its first day: the vitrine shows since when a
/// producer is there by year.
fn parse_day_or_year(text: &str) -> Option<NaiveDate> {
    parse_day(text).or_else(|| {
        text.parse::<i32>()
            .ok()
            .filter(|year| (2000..=2100).contains(year))
            .and_then(|year| NaiveDate::from_ymd_opt(year, 1, 1))
    })
}

/// The fields of "Cadastrar à mão", as text inputs.
pub(super) struct Form {
    /// The Prospect being completed; `None` for a new one.
    pub(super) known: Option<Prospect>,
    pub(super) platform: AffiliatePlatform,
    pub(super) link: Entity<InputState>,
    pub(super) name: Entity<InputState>,
    pub(super) price: Entity<InputState>,
    pub(super) commission: Entity<InputState>,
    pub(super) commission_rate: Entity<InputState>,
    pub(super) temperature: Entity<InputState>,
    pub(super) blueprint: Entity<InputState>,
    pub(super) satisfaction: Entity<InputState>,
    pub(super) rating: Entity<InputState>,
    pub(super) reviews: Entity<InputState>,
    pub(super) students: Entity<InputState>,
    pub(super) launched: Entity<InputState>,
    pub(super) classes: Entity<InputState>,
    pub(super) hours: Entity<InputState>,
    pub(super) creator: Entity<InputState>,
    pub(super) creator_since: Entity<InputState>,
    pub(super) certificate: Option<bool>,
    pub(super) video: Option<bool>,
    pub(super) creator_verified: Option<bool>,
    pub(super) affiliation: Option<Affiliation>,
    pub(super) support: Option<Support>,
    pub(super) outcome: Option<Outcome>,
}

impl Form {
    fn new(
        platform: AffiliatePlatform,
        known: Option<Prospect>,
        window: &mut Window,
        cx: &mut Context<ProspectsScreen>,
    ) -> Self {
        let typed = known.as_ref().map(typed_from).unwrap_or_default();
        let mut field = |placeholder: &'static str, value: &str| {
            let state = input(placeholder, window, cx);
            let value = value.to_owned();
            state.update(cx, |state, cx| state.set_value(value, window, cx));
            state
        };
        Self {
            platform,
            link: field(
                "https://hotmart.com/pt-br/marketplace/produtos/…",
                &typed.link,
            ),
            name: field("Curso de Excel do Zero", &typed.name),
            price: field("497,00", &typed.price),
            commission: field("149,10", &typed.commission),
            commission_rate: field("30", &typed.commission_rate),
            temperature: field("35", &typed.temperature),
            blueprint: field("85", &typed.blueprint),
            satisfaction: field("90", &typed.satisfaction),
            rating: field("4,8", &typed.rating),
            reviews: field("963", &typed.reviews),
            students: field("12000", &typed.students),
            launched: field("28/09/2026", &typed.launched),
            classes: field("40", &typed.classes),
            hours: field("12", &typed.hours),
            creator: field("Nome do produtor", &typed.creator),
            creator_since: field("2019", &typed.creator_since),
            certificate: typed.certificate,
            video: typed.video,
            creator_verified: typed.creator_verified,
            affiliation: typed.affiliation,
            support: typed.support,
            known,
            outcome: None,
        }
    }

    fn typed(&self, cx: &Context<ProspectsScreen>) -> Typed {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        Typed {
            link: text(&self.link),
            name: text(&self.name),
            price: text(&self.price),
            commission: text(&self.commission),
            commission_rate: text(&self.commission_rate),
            temperature: text(&self.temperature),
            blueprint: text(&self.blueprint),
            satisfaction: text(&self.satisfaction),
            rating: text(&self.rating),
            reviews: text(&self.reviews),
            students: text(&self.students),
            launched: text(&self.launched),
            classes: text(&self.classes),
            hours: text(&self.hours),
            creator: text(&self.creator),
            creator_since: text(&self.creator_since),
            certificate: self.certificate,
            video: self.video,
            creator_verified: self.creator_verified,
            affiliation: self.affiliation,
            support: self.support,
        }
    }
}

impl ProspectsScreen {
    pub(super) fn open_form(
        &mut self,
        known: Option<Prospect>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let platform = known
            .as_ref()
            .map(|known| known.platform)
            .or(self.platform(cx))
            .unwrap_or(AffiliatePlatform::Hotmart);
        self.dismissing = None;
        self.outcome = None;
        self.form = Some(Form::new(platform, known, window, cx));
        cx.notify();
    }

    fn save_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let typed = form.typed(cx);
        let found = match typed_prospect(form.platform, &typed, form.known.as_ref()) {
            Ok(found) => found,
            Err(text) => {
                form.outcome = Some(Outcome::Failed(text.into()));
                cx.notify();
                return;
            }
        };
        form.outcome = None;
        let completing = form.known.is_some();
        self.run(window, cx, move |affiliate| async move {
            affiliate.save_prospect(&found, SignalOrigin::Typed).await?;
            Ok(Changed::Saved(if completing {
                format!("{} atualizado com os números que você digitou.", found.name)
            } else {
                format!(
                    "{} cadastrado; a nota já considera o que você digitou.",
                    found.name
                )
            }))
        });
    }

    pub(super) fn render_form(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.form.as_ref()?;
        let t = look(cx).tokens;
        let field = |label: &'static str, input: &Entity<InputState>, width: f32| {
            v_flex()
                .gap_1()
                .w(scaled(width))
                .child(div().text_xs().text_color(t.text2).child(label))
                .child(Input::new(input).small())
        };
        let group = |title: &'static str| div().text_sm().font_medium().child(title);
        let choice = |id: &'static str, label: &'static str, on: bool, pick: fn(&mut Form)| {
            Button::new(id)
                .label(label)
                .small()
                .map(|b| if on { b.primary() } else { b.outline() })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = this.form.as_mut() {
                        pick(form);
                    }
                    cx.notify();
                }))
        };
        let yes_no = |label: &'static str,
                      value: Option<bool>,
                      ids: [&'static str; 3],
                      set: [fn(&mut Form); 3]| {
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .w(scaled(170.))
                        .text_xs()
                        .text_color(t.text2)
                        .child(label),
                )
                .child(choice(ids[0], "Não sei", value.is_none(), set[0]))
                .child(choice(ids[1], "Sim", value == Some(true), set[1]))
                .child(choice(ids[2], "Não", value == Some(false), set[2]))
        };
        let title = match &form.known {
            Some(known) => format!("Completar {}", known.name),
            None => format!("Cadastrar à mão · {}", form.platform.name()),
        };
        let platform_chips = (form.known.is_none()
            && preferences::work_context(cx).affiliate_platform().is_none())
        .then(|| {
            h_flex()
                .flex_wrap()
                .gap_1()
                .children(
                    MARKET_PLATFORMS
                        .iter()
                        .enumerate()
                        .map(|(index, platform)| {
                            let platform = *platform;
                            Button::new(("form-platform", index))
                                .label(platform.name())
                                .small()
                                .map(|b| {
                                    if form.platform == platform {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    }
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(form) = this.form.as_mut() {
                                        form.platform = platform;
                                    }
                                    cx.notify();
                                }))
                        }),
                )
        });
        Some(
            v_flex()
                .gap_3()
                .p_3()
                .framed(&t)
                .border_color(t.accent_edge)
                .child(div().font_medium().child(title))
                .children(platform_chips)
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(field("Endereço da página do produto", &form.link, 420.))
                        .child(field("Nome do produto", &form.name, 260.)),
                )
                .child(group("Comissão"))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(field("Preço (R$)", &form.price, 110.))
                        .child(field("Comissão (R$)", &form.commission, 110.))
                        .child(field("Comissão (%)", &form.commission_rate, 110.)),
                )
                .child(group("Vendas"))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(field("Temperatura (°)", &form.temperature, 110.))
                        .child(field("Alunos", &form.students, 110.))
                        .child(field("Avaliações", &form.reviews, 110.))
                        .child(field("Entrou em", &form.launched, 120.)),
                )
                .child(group("Material"))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(field("Blueprint (%)", &form.blueprint, 110.))
                        .child(field("Aulas", &form.classes, 110.))
                        .child(field("Horas", &form.hours, 110.)),
                )
                .child(yes_no(
                    "Certificado",
                    form.certificate,
                    ["certificate-unknown", "certificate-yes", "certificate-no"],
                    [
                        |f| f.certificate = None,
                        |f| f.certificate = Some(true),
                        |f| f.certificate = Some(false),
                    ],
                ))
                .child(yes_no(
                    "Vídeo de apresentação",
                    form.video,
                    ["video-unknown", "video-yes", "video-no"],
                    [
                        |f| f.video = None,
                        |f| f.video = Some(true),
                        |f| f.video = Some(false),
                    ],
                ))
                .child(group("Criador"))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(field("Produtor", &form.creator, 200.))
                        .child(field("Na plataforma desde", &form.creator_since, 140.))
                        .child(field("Nota (0 a 5)", &form.rating, 100.))
                        .child(field("Satisfação (%)", &form.satisfaction, 110.)),
                )
                .child(yes_no(
                    "Perfil verificado",
                    form.creator_verified,
                    ["verified-unknown", "verified-yes", "verified-no"],
                    [
                        |f| f.creator_verified = None,
                        |f| f.creator_verified = Some(true),
                        |f| f.creator_verified = Some(false),
                    ],
                ))
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .w(scaled(170.))
                                .text_xs()
                                .text_color(t.text2)
                                .child("Suporte"),
                        )
                        .child(choice(
                            "support-unknown",
                            "Não sei",
                            form.support.is_none(),
                            |f| f.support = None,
                        ))
                        .child(choice(
                            "support-good",
                            "Bom",
                            form.support == Some(Support::Good),
                            |f| f.support = Some(Support::Good),
                        ))
                        .child(choice(
                            "support-bad",
                            "Ruim",
                            form.support == Some(Support::Bad),
                            |f| f.support = Some(Support::Bad),
                        )),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .w(scaled(170.))
                                .text_xs()
                                .text_color(t.text2)
                                .child("Afiliação"),
                        )
                        .child(choice(
                            "affiliation-unknown",
                            "Não sei",
                            form.affiliation.is_none(),
                            |f| f.affiliation = None,
                        ))
                        .child(choice(
                            "affiliation-immediate",
                            "Imediata",
                            form.affiliation == Some(Affiliation::Immediate),
                            |f| f.affiliation = Some(Affiliation::Immediate),
                        ))
                        .child(choice(
                            "affiliation-request",
                            "Com aprovação",
                            form.affiliation == Some(Affiliation::OnRequest),
                            |f| f.affiliation = Some(Affiliation::OnRequest),
                        )),
                )
                .children(form.outcome.as_ref().map(|outcome| notice(outcome, cx)))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("save-prospect")
                                .label("Salvar e pontuar")
                                .primary()
                                .small()
                                .loading(self.busy)
                                .disabled(self.busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.save_form(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("cancel-prospect")
                                .label("Cancelar")
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.form = None;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use mascate_kernel::RecordId;

    use super::*;

    fn typed() -> Typed {
        Typed {
            link: "https://hotmart.com/pt-br/marketplace/produtos/excel/X123?ref=1".into(),
            name: " Excel do Zero ".into(),
            price: "497,00".into(),
            commission_rate: "30".into(),
            temperature: "35".into(),
            reviews: "1.234".into(),
            rating: "4,8".into(),
            launched: "28/09/2026".into(),
            creator_since: "2019".into(),
            certificate: Some(true),
            support: Some(Support::Good),
            ..Typed::default()
        }
    }

    #[test]
    fn what_the_owner_types_becomes_a_prospect_keyed_by_its_link() {
        let found = typed_prospect(AffiliatePlatform::Hotmart, &typed(), None).unwrap();
        assert_eq!(
            found.key,
            "https://hotmart.com/pt-br/marketplace/produtos/excel/X123"
        );
        assert_eq!(found.name, "Excel do Zero");
        let signals = found.signals;
        assert_eq!(
            signals.price,
            Some(Money::new(Decimal::new(49700, 2), Currency::Brl))
        );
        assert_eq!(signals.commission_rate, Percentage::parse("30"));
        assert_eq!(signals.temperature, Some(35));
        assert_eq!(signals.reviews, Some(1234));
        assert_eq!(signals.rating, Some(Decimal::new(48, 1)));
        assert_eq!(signals.launched, NaiveDate::from_ymd_opt(2026, 9, 28));
        assert_eq!(signals.creator_since, NaiveDate::from_ymd_opt(2019, 1, 1));
        assert_eq!(signals.certificate, Some(true));
        assert_eq!(signals.commission, None);
        assert_eq!(
            signals.product_page.as_deref(),
            Some("https://hotmart.com/pt-br/marketplace/produtos/excel/X123?ref=1")
        );
    }

    #[test]
    fn a_field_that_does_not_read_is_named() {
        let bad = Typed {
            temperature: "quente".into(),
            ..typed()
        };
        let error = typed_prospect(AffiliatePlatform::Hotmart, &bad, None).unwrap_err();
        assert!(error.contains("temperatura"), "{error}");
        let no_link = Typed {
            link: "hotmart.com/x".into(),
            ..typed()
        };
        assert!(typed_prospect(AffiliatePlatform::Hotmart, &no_link, None).is_err());
        let negative = Typed {
            price: "-1".into(),
            ..typed()
        };
        assert!(typed_prospect(AffiliatePlatform::Hotmart, &negative, None).is_err());
    }

    #[test]
    fn completing_a_prospect_sends_only_what_changed_under_its_own_key() {
        let found = typed_prospect(AffiliatePlatform::Hotmart, &typed(), None).unwrap();
        let known = Prospect {
            id: RecordId::from_u128(1),
            platform: AffiliatePlatform::Hotmart,
            key: "4021".into(),
            name: found.name.clone(),
            signals: found.signals.clone(),
            readings: Vec::new(),
            score: mascate_affiliate::score(&found.signals, NaiveDate::MIN),
            bet: false,
            program: None,
            chosen: false,
            dismissed: None,
        };
        let mut again = typed_from(&known);
        assert_eq!(
            typed_prospect(AffiliatePlatform::Hotmart, &again, Some(&known))
                .unwrap()
                .signals,
            Signals::default()
        );
        again.commission = "120".into();
        let changed = typed_prospect(AffiliatePlatform::Hotmart, &again, Some(&known)).unwrap();
        assert_eq!(changed.key, "4021");
        assert_eq!(
            changed.signals,
            Signals {
                commission: Some(Money::new(Decimal::from(120), Currency::Brl)),
                ..Signals::default()
            }
        );
    }
}
