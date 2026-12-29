//! The AI of the Afiliação step (#245, ADR 0041): what the app hands the
//! Marketing to read a producer's text and to write a request's texts, and
//! how the failures and the Program's rules read in Portuguese.

use std::sync::Arc;

use gpui_kit::{App, Global};
use mascate_affiliate::{
    AffiliationRequest, Practice, Program, PromotionRules, RequirementKind, Standing,
};
use mascate_marketing::{
    BriefAsk, PRODUCER_TEXT_MAX_CHARS, PlanPractice, PlanStanding, ProfileAsk, PromoterProfile,
    ReadAsks, ReadError, RequestBrief, RequestProblem, RequestTextError, RequestWriting,
    WrittenTexts, practices_in,
};

use crate::failures;
use crate::forms::count;
use crate::listing_copy::writer_failure;
use crate::promotion_rules::practice_name;

pub struct AppRequestWriting(pub Arc<RequestWriting>);

impl Global for AppRequestWriting {}

pub fn request_writing(cx: &App) -> Option<Arc<RequestWriting>> {
    cx.try_global::<AppRequestWriting>()
        .map(|app| app.0.clone())
}

/// A Requirement in the Marketing's words, which reads and compares it.
pub(crate) fn ask_of(kind: RequirementKind) -> ProfileAsk {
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

/// The Requirement kind of what the Marketing read.
pub(crate) fn kind_of(ask: ProfileAsk) -> RequirementKind {
    match ask {
        ProfileAsk::Channel => RequirementKind::Channel,
        ProfileAsk::Experience => RequirementKind::Experience,
        ProfileAsk::Results => RequirementKind::Results,
        ProfileAsk::PromotionPlan => RequirementKind::PromotionPlan,
        ProfileAsk::ContentSample => RequirementKind::ContentSample,
        ProfileAsk::Contact => RequirementKind::Contact,
        ProfileAsk::Other => RequirementKind::Other,
    }
}

fn practice_of(practice: PlanPractice) -> Practice {
    match practice {
        PlanPractice::PaidSearch => Practice::PaidSearch,
        PlanPractice::BoostedPosts => Practice::BoostedPosts,
        PlanPractice::Email => Practice::Email,
        PlanPractice::DirectMessage => Practice::DirectMessage,
        PlanPractice::Offline => Practice::Offline,
        PlanPractice::Shortener => Practice::Shortener,
    }
}

fn standing_in(rules: &PromotionRules, practice: PlanPractice) -> PlanStanding {
    match rules.standing(practice_of(practice)) {
        Standing::Allowed => PlanStanding::Allowed,
        Standing::Forbidden => PlanStanding::Forbidden,
        Standing::Unknown => PlanStanding::Unknown,
    }
}

/// The product as the owner named it, or its Program.
pub(crate) fn product_of(program: &Program) -> &str {
    program.product.as_deref().unwrap_or(&program.name)
}

/// What the texts of `request` are written from.
pub(crate) fn brief_of(
    program: &Program,
    request: &AffiliationRequest,
    profile: &PromoterProfile,
) -> RequestBrief {
    RequestBrief {
        product: product_of(program).to_owned(),
        platform: program.platform.name().to_owned(),
        asks: request
            .requirements
            .iter()
            .map(|requirement| BriefAsk {
                kind: ask_of(requirement.kind),
                text: requirement.text.clone(),
            })
            .collect(),
        profile: profile.clone(),
        practices: PlanPractice::ALL
            .map(|practice| (practice, standing_in(&program.rules, practice)))
            .into(),
    }
}

/// The practices of `plan` the Program forbids and the ones to ask the
/// producer about, each as a warning.
pub(crate) fn plan_warnings(plan: &str, rules: &PromotionRules) -> Vec<String> {
    let practices = practices_in(plan);
    let named = |standing| {
        practices
            .iter()
            .filter(|practice| standing_in(rules, **practice) == standing)
            .map(|practice| practice_name(practice_of(*practice)))
            .collect::<Vec<_>>()
            .join("; ")
    };
    [
        (
            PlanStanding::Forbidden,
            "As regras deste programa proíbem, e o plano cita",
        ),
        (
            PlanStanding::Unknown,
            "Pergunte ao produtor se ele aceita, porque ninguém conferiu",
        ),
    ]
    .into_iter()
    .filter_map(|(standing, text)| {
        let practices = named(standing);
        (!practices.is_empty()).then(|| format!("{text}: {practices}."))
    })
    .collect()
}

/// What a reading found, of which `new` are not in the request yet.
pub(crate) fn reading_text(read: &ReadAsks, new: usize) -> String {
    let found = match (read.asks.len(), new) {
        (0, _) => "Não achei nenhum pedido no texto. Se houver, anote à mão abaixo.".to_owned(),
        (_, 0) => "Tudo o que ele pede já está anotado abaixo.".to_owned(),
        (_, new) => format!(
            "Achei {}. Confira com o trecho, corrija o que precisar e adicione.",
            count(new, "pedido novo", "pedidos novos")
        ),
    };
    match read.dropped {
        0 => found,
        dropped => format!(
            "{found} Descartei {}, porque o trecho não está no texto.",
            count(dropped, "item", "itens")
        ),
    }
}

pub(crate) fn reading_failure(error: &ReadError) -> String {
    match error {
        ReadError::Empty => "Cole primeiro o que o produtor escreveu.".into(),
        ReadError::TooLong { chars } => format!(
            "O texto tem {chars} caracteres e o limite é {PRODUCER_TEXT_MAX_CHARS}. Deixe só a \
             parte que fala com os afiliados."
        ),
        ReadError::Writer(error) => writer_failure(error),
        ReadError::Sql(error) => {
            failures::technical("Não consegui ler o modelo do texto com IA no banco", &error)
        }
    }
}

/// What was written, and what the profile lacks.
pub(crate) fn written_text(written: &WrittenTexts) -> String {
    let done = "Textos escritos. Leia e edite antes de pedir.";
    if written.missing.is_empty() {
        done.into()
    } else {
        format!(
            "{done} Falta no seu perfil, e a mensagem não diz que você tem: {}.",
            written.missing.join("; ")
        )
    }
}

pub(crate) fn writing_failure(error: &RequestTextError) -> String {
    match error {
        RequestTextError::Writer(error) => writer_failure(error),
        RequestTextError::Rejected(problems) => format!(
            "A IA escreveu duas vezes algo que o app não aceita, então nada mudou nos seus \
             textos. {}. Escreva de novo ou use o modelo pronto.",
            problems
                .iter()
                .map(RequestProblem::describe)
                .collect::<Vec<_>>()
                .join("; ")
        ),
        RequestTextError::Sql(error) => {
            failures::technical("Não consegui ler o modelo do texto com IA no banco", &error)
        }
    }
}

#[cfg(test)]
mod tests {
    use mascate_affiliate::AffiliatePlatform;
    use mascate_marketing::{RequestField, TextProblem};

    use super::*;

    #[test]
    fn every_kind_and_practice_keeps_its_meaning_across_the_modules() {
        for kind in RequirementKind::ALL {
            assert_eq!(kind_of(ask_of(kind)), kind);
        }
        for (plan, practice) in PlanPractice::ALL.into_iter().zip(Practice::ALL) {
            assert_eq!(practice_of(plan), practice);
            for (standing, read) in [
                (Standing::Allowed, PlanStanding::Allowed),
                (Standing::Forbidden, PlanStanding::Forbidden),
                (Standing::Unknown, PlanStanding::Unknown),
            ] {
                let other = if standing == Standing::Allowed {
                    Standing::Unknown
                } else {
                    Standing::Allowed
                };
                let rules = PromotionRules::all(other).with(practice, standing);
                assert_eq!(standing_in(&rules, plan), read);
            }
        }
    }

    #[test]
    fn a_plan_warns_of_what_is_forbidden_and_asks_about_what_nobody_checked() {
        let rules = PromotionRules::defaults(AffiliatePlatform::Hotmart)
            .with(Practice::PaidSearch, Standing::Forbidden)
            .with(Practice::Email, Standing::Allowed);
        let plan = "- Google Ads\n- Impulsionar os melhores posts\n- E-mail para a lista";

        assert_eq!(
            plan_warnings(plan, &rules),
            [
                "As regras deste programa proíbem, e o plano cita: Busca paga (Google Ads, Bing \
                 Ads).",
                "Pergunte ao produtor se ele aceita, porque ninguém conferiu: Impulsionar post \
                 nas suas redes.",
            ]
        );
        assert!(plan_warnings("- Posts no meu canal", &rules).is_empty());
    }

    #[test]
    fn the_outcomes_say_what_was_dropped_what_is_missing_and_what_was_refused() {
        let nothing = ReadAsks {
            asks: Vec::new(),
            dropped: 2,
        };
        assert_eq!(
            reading_text(&nothing, 0),
            "Não achei nenhum pedido no texto. Se houver, anote à mão abaixo. Descartei 2 itens, \
             porque o trecho não está no texto."
        );
        let written = WrittenTexts {
            message: "Olá".into(),
            plan: "- Posts".into(),
            sample_posts: "Post 1".into(),
            missing: vec!["Experiência como afiliado".into()],
        };
        assert!(written_text(&written).ends_with(": Experiência como afiliado."));
        let refused = RequestTextError::Rejected(vec![RequestProblem {
            field: RequestField::Message,
            problem: TextProblem::Number("10000".into()),
        }]);
        assert!(writing_failure(&refused).contains("o número \"10000\" não está no seu perfil"));
    }
}
