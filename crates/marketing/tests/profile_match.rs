//! What a producer asks compared with the Promoter Profile: covered and by
//! which fact, missing and what, or that the profile can't tell.

use chrono::NaiveDate;
use mascate_kernel::RecordId;
use mascate_marketing::{
    Audience, ChannelFacts, ChannelKind, Coverage, Doubt, Gap, ProfileAbout, ProfileAsk,
    ProfileChannel, ProfileFact, PromoterProfile, compare, typed_people,
};
use proptest::prelude::*;

fn channel(name: &str, kind: ChannelKind, address: &str, audience: Option<u32>) -> ProfileChannel {
    ProfileChannel {
        channel: RecordId::from_u128(name.bytes().map(u128::from).sum()),
        name: name.into(),
        kind,
        facts: ChannelFacts {
            address: address.into(),
            audience: audience.map(|size| Audience {
                size,
                checked_on: NaiveDate::from_ymd_opt(2026, 12, 20).unwrap(),
            }),
            posts: String::new(),
        },
    }
}

fn instagram(audience: Option<u32>) -> ProfileChannel {
    let mut instagram = channel("Achados", ChannelKind::Instagram, "@achados", audience);
    instagram.facts.posts = "Receitas fáceis e achados de cozinha".into();
    instagram
}

fn telegram(audience: Option<u32>) -> ProfileChannel {
    channel(
        "Ofertas",
        ChannelKind::TelegramChannel,
        "t.me/ofertas",
        audience,
    )
}

fn with(channels: Vec<ProfileChannel>) -> PromoterProfile {
    PromoterProfile {
        about: ProfileAbout {
            introduction: "Divulgo o que uso em casa.".into(),
            niches: vec!["culinária".into(), "casa".into()],
            experience: "Dois anos como afiliado, com tráfego pago na Meta.".into(),
            results: "120 vendas na Hotmart em 2026.".into(),
        },
        channels,
    }
}

fn asks(text: &str, channels: Vec<ProfileChannel>) -> Coverage {
    compare(ProfileAsk::Channel, text, &with(channels))
}

fn covered_by(channels: Vec<ProfileChannel>) -> Coverage {
    Coverage::Covered(ProfileFact::Channels(channels))
}

const WORDING: Coverage = Coverage::CannotTell(Doubt::Wording);

#[test]
fn an_empty_profile_covers_nothing_and_says_what_is_missing() {
    let empty = PromoterProfile::default();
    for (ask, missing) in [
        (ProfileAsk::Channel, Gap::AnyChannel),
        (ProfileAsk::ContentSample, Gap::AnyChannel),
        (ProfileAsk::Experience, Gap::Experience),
        (ProfileAsk::Results, Gap::Results),
    ] {
        assert_eq!(
            compare(ask, "", &empty),
            Coverage::Missing(missing),
            "{ask:?}"
        );
    }
    // A channel the profile says nothing of covers nothing either.
    let bare = channel("Achados", ChannelKind::Instagram, "", None);
    for ask in [ProfileAsk::Channel, ProfileAsk::ContentSample] {
        let profile = PromoterProfile {
            channels: vec![bare.clone()],
            ..PromoterProfile::default()
        };
        assert_eq!(
            compare(ask, "Perfil no Instagram", &profile),
            Coverage::Missing(Gap::FactsOf(bare.clone()))
        );
    }
}

#[test]
fn a_named_channel_is_covered_by_the_channel_on_that_network() {
    let both = || vec![instagram(Some(5_200)), telegram(None)];
    for ask in [
        "Perfil ativo no Instagram",
        "ter instagram",
        "Precisa ter uma conta própria no Insta.",
    ] {
        assert_eq!(asks(ask, both()), covered_by(vec![instagram(Some(5_200))]));
    }
    assert_eq!(
        asks("Canal no Telegram", both()),
        covered_by(vec![telegram(None)])
    );
    assert_eq!(
        asks("Canal no YouTube", both()),
        Coverage::Missing(Gap::ChannelOn("YouTube"))
    );
    assert_eq!(
        asks("Perfil no TikTok", both()),
        Coverage::Missing(Gap::ChannelOn("TikTok"))
    );
    // Any channel does when none is named, the largest first.
    assert_eq!(
        asks("Ter um canal ou perfil ativo", both()),
        covered_by(vec![instagram(Some(5_200))])
    );
}

#[test]
fn a_network_without_a_kind_is_found_by_name_or_address() {
    let video = channel(
        "Meu canal",
        ChannelKind::Other,
        "https://youtube.com/@achados",
        None,
    );
    assert_eq!(
        asks("Canal no YouTube", vec![video.clone()]),
        covered_by(vec![video.clone()])
    );
    // Known to be on YouTube, so it is not the blog.
    assert_eq!(
        asks("Blog próprio", vec![video]),
        Coverage::Missing(Gap::ChannelOn("blog ou site"))
    );
    let unplaced = channel("Dicas", ChannelKind::Other, "dicasdecasa.com.br", None);
    assert_eq!(
        asks("Blog próprio", vec![unplaced.clone()]),
        Coverage::CannotTell(Doubt::NetworkOf(unplaced))
    );
}

#[test]
fn a_minimum_audience_compares_with_the_right_channel_at_the_exact_edge() {
    let ask = "Mínimo de 5.000 seguidores no Instagram";
    let crowd = || telegram(Some(90_000));
    assert_eq!(
        asks(ask, vec![instagram(Some(5_000)), crowd()]),
        covered_by(vec![instagram(Some(5_000))])
    );
    assert_eq!(
        asks(ask, vec![instagram(Some(4_999)), crowd()]),
        Coverage::Missing(Gap::Audience {
            channel: instagram(Some(4_999)),
            minimum: 5_000
        })
    );
    // "Mais de" leaves the number itself out.
    let above = "Mais de 5 mil seguidores no Instagram";
    assert_eq!(
        asks(above, vec![instagram(Some(5_000))]),
        Coverage::Missing(Gap::Audience {
            channel: instagram(Some(5_000)),
            minimum: 5_001
        })
    );
    assert_eq!(
        asks(above, vec![instagram(Some(5_001))]),
        covered_by(vec![instagram(Some(5_001))])
    );
    // No channel named: the largest one is measured.
    assert_eq!(
        asks(
            "Audiência mínima de 5 mil",
            vec![instagram(Some(10)), crowd()]
        ),
        covered_by(vec![crowd()])
    );
}

#[test]
fn an_audience_is_read_as_brazilians_write_it() {
    for (ask, minimum) in [
        ("5000 seguidores", 5_000),
        ("5.000 seguidores", 5_000),
        ("pelo menos 5 mil seguidores", 5_000),
        ("5mil seguidores", 5_000),
        ("5k seguidores", 5_000),
        ("+10K seguidores", 10_000),
        ("1,5 mil inscritos", 1_500),
        ("2.5k membros", 2_500),
        ("1 milhão de seguidores", 1_000_000),
        ("1.200.000 seguidores", 1_200_000),
        ("5 mil ou mais seguidores", 5_000),
        ("a partir de 300 participantes", 300),
        ("Seguidores: mínimo 800", 800),
        ("público de 5 mil", 5_000),
        ("canal com seguidores", 1),
    ] {
        assert_eq!(
            asks(ask, vec![instagram(Some(minimum))]),
            covered_by(vec![instagram(Some(minimum))]),
            "{ask}"
        );
        assert_eq!(
            asks(ask, vec![instagram(Some(minimum - 1))]),
            Coverage::Missing(Gap::Audience {
                channel: instagram(Some(minimum - 1)),
                minimum
            }),
            "{ask}"
        );
    }
}

#[test]
fn the_owner_types_a_count_the_same_way() {
    assert_eq!(typed_people(" 5.200 "), Some(5_200));
    assert_eq!(typed_people("5 mil"), Some(5_000));
    assert_eq!(typed_people("0"), Some(0));
    for not_a_count in ["", "cinco", "5,5", "5 e 6", "5%", "@5000a", "-"] {
        assert_eq!(typed_people(not_a_count), None, "{not_a_count}");
    }
}

#[test]
fn a_number_the_app_cannot_place_is_never_guessed() {
    for ask in [
        "Entre 1.000 e 5.000 seguidores",
        "No máximo 5 mil seguidores",
        "Menos de 5 mil seguidores",
        "Até 5 mil seguidores no Instagram",
        "Instagram com 5% de engajamento",
        "3 posts por semana no Instagram",
        "5 posts por semana para seguidores",
        "5 mil seguidores e 3 posts por semana",
        "1,234 seguidores",
        "5000000000 seguidores",
        "5 mil seguidores somando Instagram e TikTok",
        "Não divulgar no Instagram",
        "Não usar WhatsApp",
        "Tráfego pago no Facebook",
    ] {
        assert_eq!(asks(ask, vec![instagram(Some(9_000))]), WORDING, "{ask}");
    }
    // Numbers in words are words the profile does not explain.
    for ask in ["dez mil seguidores", "quinhentos seguidores"] {
        assert_eq!(
            asks(ask, vec![instagram(Some(100))]),
            Coverage::CannotTell(Doubt::SaysMore(ProfileFact::Channels(vec![instagram(
                Some(100)
            )]))),
            "{ask}"
        );
    }
}

#[test]
fn an_audience_the_profile_does_not_have_cannot_be_told() {
    assert_eq!(
        asks("5 mil seguidores no Instagram", vec![instagram(None)]),
        Coverage::CannotTell(Doubt::AudienceOf(instagram(None)))
    );
    // The one it has is small, and the other may be large.
    assert_eq!(
        asks(
            "Canal com 5 mil pessoas",
            vec![instagram(Some(10)), telegram(None)]
        ),
        Coverage::CannotTell(Doubt::AudienceOf(telegram(None)))
    );
}

#[test]
fn what_else_the_producer_asks_has_to_be_in_the_profile() {
    assert_eq!(
        asks("Instagram de culinária", vec![instagram(None)]),
        covered_by(vec![instagram(None)])
    );
    assert_eq!(
        asks("Instagram de receitas", vec![instagram(None)]),
        covered_by(vec![instagram(None)])
    );
    assert_eq!(
        asks("Instagram verificado", vec![instagram(None)]),
        Coverage::CannotTell(Doubt::SaysMore(ProfileFact::Channels(vec![instagram(
            None
        )])))
    );
    // A network the app does not know is not covered by another one.
    assert!(matches!(
        asks("Comunidade no Reddit", vec![instagram(None)]),
        Coverage::CannotTell(_)
    ));
}

#[test]
fn several_networks_follow_how_the_producer_joins_them() {
    let both = vec![instagram(Some(6_000)), telegram(Some(7_000))];
    assert_eq!(
        asks("Instagram e Telegram com 5 mil seguidores", both.clone()),
        covered_by(both.clone())
    );
    let only = vec![instagram(Some(6_000))];
    assert_eq!(
        asks("Instagram e TikTok ativos", only.clone()),
        Coverage::Missing(Gap::ChannelOn("TikTok"))
    );
    assert_eq!(
        asks("Instagram, TikTok ou YouTube", only.clone()),
        covered_by(only.clone())
    );
    assert_eq!(
        asks("Instagram/TikTok", only.clone()),
        Coverage::CannotTell(Doubt::SeveralNetworks(only))
    );
    assert_eq!(
        asks("TikTok ou YouTube", vec![telegram(None)]),
        Coverage::Missing(Gap::ChannelOn("TikTok"))
    );
}

#[test]
fn a_paid_ad_account_is_not_a_channel_with_an_audience() {
    let ads = channel("Meta Ads", ChannelKind::PaidSocial, "@achados", Some(9_000));
    assert_eq!(
        asks("Canal com 5 mil seguidores", vec![ads]),
        Coverage::Missing(Gap::AnyChannel)
    );
}

#[test]
fn a_content_sample_needs_an_address_and_what_is_posted_there() {
    let sample = |channel: ProfileChannel| {
        compare(
            ProfileAsk::ContentSample,
            "Exemplos de posts no Instagram",
            &with(vec![channel]),
        )
    };
    assert_eq!(sample(instagram(None)), covered_by(vec![instagram(None)]));
    let mut hidden = instagram(None);
    hidden.facts.address.clear();
    assert_eq!(
        sample(hidden.clone()),
        Coverage::Missing(Gap::AddressOf(hidden))
    );
    let mut silent = instagram(None);
    silent.facts.posts.clear();
    assert_eq!(
        sample(silent.clone()),
        Coverage::CannotTell(Doubt::PostsOf(silent))
    );
}

#[test]
fn experience_and_results_are_covered_by_what_the_owner_wrote() {
    let profile = with(Vec::new());
    let experience = || ProfileFact::Experience(profile.about.experience.clone());
    let results = || ProfileFact::Results(profile.about.results.clone());
    let compared = |ask, text| compare(ask, text, &profile);

    for text in [
        "Experiência como afiliado",
        "Ter experiência com tráfego pago",
    ] {
        assert_eq!(
            compared(ProfileAsk::Experience, text),
            Coverage::Covered(experience())
        );
    }
    for text in ["2 anos de experiência", "Experiência com lançamentos"] {
        assert_eq!(
            compared(ProfileAsk::Experience, text),
            Coverage::CannotTell(Doubt::SaysMore(experience()))
        );
    }
    assert_eq!(
        compared(ProfileAsk::Experience, "Não precisa de experiência"),
        WORDING
    );

    assert_eq!(
        compared(ProfileAsk::Results, "Prints de vendas na Hotmart"),
        Coverage::Covered(results())
    );
    for text in ["Mais de 500 vendas", "Resultados na Kiwify"] {
        assert_eq!(
            compared(ProfileAsk::Results, text),
            Coverage::CannotTell(Doubt::SaysMore(results()))
        );
    }
}

#[test]
fn what_the_profile_never_holds_is_said_to_be_elsewhere() {
    let profile = with(vec![instagram(Some(5_000))]);
    for (ask, doubt) in [
        (ProfileAsk::PromotionPlan, Doubt::PerProduct),
        (ProfileAsk::Contact, Doubt::OutsideTheApp),
        (ProfileAsk::Other, Doubt::NoKind),
    ] {
        assert_eq!(
            compare(ask, "Instagram", &profile),
            Coverage::CannotTell(doubt)
        );
    }
}

proptest! {
    /// The producer's words are pasted text: whatever they are, they are
    /// compared, and an empty profile never covers them.
    #[test]
    fn any_text_is_compared_and_an_empty_profile_never_covers_it(text in "\\PC{0,120}") {
        for ask in [ProfileAsk::Channel, ProfileAsk::ContentSample, ProfileAsk::Experience, ProfileAsk::Results] {
            let answer = compare(ask, &text, &PromoterProfile::default());
            prop_assert!(!matches!(answer, Coverage::Covered(_)));
            compare(ask, &text, &with(vec![instagram(Some(5)), telegram(None)]));
        }
    }

    /// Whatever the numbers, the audience covers the minimum exactly when it
    /// reaches it.
    #[test]
    fn an_audience_covers_a_minimum_exactly_when_it_reaches_it(
        minimum in 1_u32..3_000_000,
        size in 0_u32..3_000_000,
    ) {
        let answer = asks(&format!("Pelo menos {minimum} seguidores"), vec![instagram(Some(size))]);
        prop_assert_eq!(matches!(answer, Coverage::Covered(_)), size >= minimum);
    }
}
