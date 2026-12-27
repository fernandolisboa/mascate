//! Affiliation Requests through the Affiliate module's public interface
//! with a real temporary database: one open attempt per Program, each
//! status only after the one before it, repeated changes that change
//! nothing, and a Program with a link or a sale never waiting for approval.

use std::sync::Arc;

use chrono::{TimeDelta, TimeZone, Utc};
use futures::executor::block_on;
use mascate_affiliate::{
    Affiliate, AffiliateError, AffiliatePlatform, Affiliation, AffiliationRequest,
    CommissionStatus, FOLLOW_UP_AFTER_DAYS, FoundProspect, LinkTagger, MIGRATIONS,
    ManualCommission, NewAffiliateLink, NewProgram, NewRequirement, Program, ProgramAffiliation,
    Promotion, RequestStatus, RequestTexts, RequirementKind, SignalOrigin, Signals, TagRefusal,
};
use mascate_kernel::testing::{ManualClock, SequentialIds};
use mascate_kernel::{Clock as _, Currency, Money, RecordId, Timestamp};
use mascate_platform::{Database, migrate};

fn noon() -> Timestamp {
    Utc.with_ymd_and_hms(2026, 12, 27, 15, 0, 0).unwrap()
}

struct Fixture {
    _dir: tempfile::TempDir,
    clock: Arc<ManualClock>,
    affiliate: Affiliate,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(noon()));
        let database = Arc::new(
            Database::open(&dir.path().join("mascate.db"))
                .await
                .unwrap(),
        );
        migrate(&database, clock.as_ref(), &[MIGRATIONS])
            .await
            .unwrap();
        let affiliate = Affiliate::new(database, clock.clone(), Arc::new(SequentialIds::default()));
        Self {
            _dir: dir,
            clock,
            affiliate,
        }
    }

    fn set_clock(&self, to: Timestamp) {
        self.clock.advance(to - self.clock.now());
    }

    async fn program(&self, platform: AffiliatePlatform, product: &str) -> Program {
        self.affiliate
            .add_program(&NewProgram {
                platform,
                name: String::new(),
                product: product.into(),
            })
            .await
            .unwrap()
    }

    async fn hotmart(&self) -> RecordId {
        self.program(AffiliatePlatform::Hotmart, "Curso de Fotografia")
            .await
            .id
    }

    /// A request already sent, an hour after it was started.
    async fn asked(&self) -> AffiliationRequest {
        let program = self.hotmart().await;
        let request = self
            .affiliate
            .start_affiliation_request(program)
            .await
            .unwrap();
        self.clock.advance(TimeDelta::hours(1));
        self.affiliate.mark_asked(request.id).await.unwrap();
        self.latest(program).await
    }

    async fn latest(&self, program: RecordId) -> AffiliationRequest {
        self.affiliate
            .affiliation_requests(program)
            .await
            .unwrap()
            .pop()
            .unwrap()
    }

    async fn affiliation(&self, program: RecordId) -> ProgramAffiliation {
        self.affiliate
            .affiliations()
            .await
            .unwrap()
            .into_iter()
            .find(|affiliation| affiliation.program == program)
            .unwrap()
    }
}

fn texts(producer_text: &str, message: &str) -> RequestTexts {
    RequestTexts {
        producer_text: producer_text.into(),
        message: message.into(),
        ..RequestTexts::default()
    }
}

struct Src;

impl LinkTagger for Src {
    fn platform(&self) -> AffiliatePlatform {
        AffiliatePlatform::Hotmart
    }

    fn tag(&self, link: &str, tag: &str) -> Result<String, TagRefusal> {
        Ok(format!("{link}?src={tag}"))
    }
}

#[test]
fn a_request_goes_from_preparing_to_asked_to_approved_with_its_dates() {
    block_on(async {
        let fixture = Fixture::new().await;
        let program = fixture.hotmart().await;
        assert!(fixture.affiliation(program).await.awaited);

        let request = fixture
            .affiliate
            .start_affiliation_request(program)
            .await
            .unwrap();
        assert_eq!(request.status, RequestStatus::Preparing);
        assert_eq!((request.attempt, request.asked_at), (1, None));
        fixture
            .affiliate
            .write_affiliation_request(
                request.id,
                &RequestTexts {
                    plan: "- Posts no canal\n".into(),
                    sample_posts: "Post 1".into(),
                    ..texts(" Só aceito perfil ativo. ", " Olá! \n")
                },
            )
            .await
            .unwrap();
        fixture.clock.advance(TimeDelta::hours(1));
        fixture.affiliate.mark_asked(request.id).await.unwrap();

        let asked = fixture.latest(program).await;
        assert_eq!(asked.status, RequestStatus::Asked);
        assert_eq!(
            asked.texts,
            RequestTexts {
                plan: "- Posts no canal".into(),
                sample_posts: "Post 1".into(),
                ..texts("Só aceito perfil ativo.", "Olá!")
            }
        );
        assert_eq!(asked.asked_at, Some(noon() + TimeDelta::hours(1)));
        assert_eq!(asked.answered_at, None);
        assert!(fixture.affiliation(program).await.awaited);

        fixture.clock.advance(TimeDelta::days(2));
        fixture.affiliate.approve_request(request.id).await.unwrap();

        let affiliation = fixture.affiliation(program).await;
        assert!(!affiliation.awaited);
        let approved = affiliation.request.unwrap();
        assert_eq!(approved.status, RequestStatus::Approved);
        assert_eq!(approved.asked_at, asked.asked_at);
        assert_eq!(
            approved.answered_at,
            Some(noon() + TimeDelta::hours(1) + TimeDelta::days(2))
        );
    });
}

#[test]
fn an_answer_needs_the_request_to_be_asked_first() {
    block_on(async {
        let fixture = Fixture::new().await;
        let program = fixture.hotmart().await;
        let request = fixture
            .affiliate
            .start_affiliation_request(program)
            .await
            .unwrap();

        for early in [
            fixture.affiliate.approve_request(request.id).await,
            fixture.affiliate.refuse_request(request.id, "").await,
        ] {
            assert!(matches!(early, Err(AffiliateError::NotAsked)), "{early:?}");
        }
        assert_eq!(fixture.latest(program).await, request);
    });
}

#[test]
fn repeating_a_change_yields_the_same_state() {
    block_on(async {
        let fixture = Fixture::new().await;
        let asked = fixture.asked().await;
        let affiliate = &fixture.affiliate;
        fixture.clock.advance(TimeDelta::hours(1));

        affiliate.mark_asked(asked.id).await.unwrap();
        assert_eq!(fixture.latest(asked.program).await, asked);

        affiliate.refuse_request(asked.id, "").await.unwrap();
        let refused = fixture.latest(asked.program).await;
        assert_eq!(refused.status, RequestStatus::Refused);
        fixture.clock.advance(TimeDelta::hours(1));
        affiliate.refuse_request(asked.id, "").await.unwrap();
        assert_eq!(fixture.latest(asked.program).await, refused);

        // An answer given stays: neither another answer nor asking again.
        for late in [
            affiliate.approve_request(asked.id).await,
            affiliate.mark_asked(asked.id).await,
        ] {
            assert!(
                matches!(late, Err(AffiliateError::RequestAnswered)),
                "{late:?}"
            );
        }
        assert_eq!(fixture.latest(asked.program).await, refused);
        assert!(fixture.affiliation(asked.program).await.awaited);
    });
}

#[test]
fn a_program_has_one_open_attempt_at_a_time() {
    block_on(async {
        let fixture = Fixture::new().await;
        let program = fixture.hotmart().await;
        let affiliate = &fixture.affiliate;
        let first = affiliate.start_affiliation_request(program).await.unwrap();

        // Still in preparation: it is the same attempt.
        assert_eq!(
            affiliate.start_affiliation_request(program).await.unwrap(),
            first
        );
        affiliate.mark_asked(first.id).await.unwrap();
        let second = affiliate.start_affiliation_request(program).await;
        assert!(
            matches!(second, Err(AffiliateError::RequestOpen)),
            "{second:?}"
        );
        assert_eq!(
            affiliate.affiliation_requests(program).await.unwrap().len(),
            1
        );

        affiliate.refuse_request(first.id, "").await.unwrap();
        let refused = fixture.latest(program).await;
        let second = affiliate.start_affiliation_request(program).await.unwrap();
        assert_eq!(
            (second.attempt, second.status),
            (2, RequestStatus::Preparing)
        );
        assert_eq!(
            affiliate.affiliation_requests(program).await.unwrap(),
            [refused, second.clone()]
        );
        assert_eq!(fixture.affiliation(program).await.request, Some(second));
    });
}

#[test]
fn an_approved_program_takes_no_other_request() {
    block_on(async {
        let fixture = Fixture::new().await;
        let asked = fixture.asked().await;
        fixture.affiliate.approve_request(asked.id).await.unwrap();

        let again = fixture
            .affiliate
            .start_affiliation_request(asked.program)
            .await;

        assert!(
            matches!(again, Err(AffiliateError::AlreadyAffiliated)),
            "{again:?}"
        );
    });
}

#[test]
fn already_an_affiliate_is_recorded_once_without_a_request() {
    block_on(async {
        let fixture = Fixture::new().await;
        let program = fixture.hotmart().await;

        fixture.affiliate.confirm_affiliated(program).await.unwrap();
        let confirmed = fixture.latest(program).await;
        fixture.clock.advance(TimeDelta::hours(1));
        fixture.affiliate.confirm_affiliated(program).await.unwrap();

        assert_eq!(confirmed.status, RequestStatus::Approved);
        assert_eq!(confirmed.asked_at, None);
        assert_eq!(confirmed.answered_at, Some(noon()));
        assert_eq!(
            fixture
                .affiliate
                .affiliation_requests(program)
                .await
                .unwrap(),
            [confirmed]
        );
        assert!(!fixture.affiliation(program).await.awaited);
    });
}

#[test]
fn already_an_affiliate_approves_the_open_attempt_and_follows_a_refused_one() {
    block_on(async {
        let fixture = Fixture::new().await;
        let affiliate = &fixture.affiliate;
        let preparing = fixture.hotmart().await;
        affiliate
            .start_affiliation_request(preparing)
            .await
            .unwrap();
        affiliate.confirm_affiliated(preparing).await.unwrap();
        let approved = affiliate.affiliation_requests(preparing).await.unwrap();
        assert_eq!(approved.len(), 1);
        assert_eq!(approved[0].status, RequestStatus::Approved);

        let refused = fixture
            .program(AffiliatePlatform::Eduzz, "Curso de Excel")
            .await
            .id;
        let request = affiliate.start_affiliation_request(refused).await.unwrap();
        affiliate.mark_asked(request.id).await.unwrap();
        affiliate.refuse_request(request.id, "").await.unwrap();
        affiliate.confirm_affiliated(refused).await.unwrap();
        let statuses: Vec<_> = affiliate
            .affiliation_requests(refused)
            .await
            .unwrap()
            .iter()
            .map(|request| (request.attempt, request.status))
            .collect();
        assert_eq!(
            statuses,
            [(1, RequestStatus::Refused), (2, RequestStatus::Approved)]
        );
    });
}

#[test]
fn what_was_sent_stays_as_it_was_sent() {
    block_on(async {
        let fixture = Fixture::new().await;
        let asked = fixture.asked().await;

        let late = fixture
            .affiliate
            .write_affiliation_request(asked.id, &texts("outro texto", "outra mensagem"))
            .await;

        assert!(matches!(late, Err(AffiliateError::RequestSent)), "{late:?}");
        assert_eq!(fixture.latest(asked.program).await, asked);
    });
}

#[test]
fn requirements_are_added_once_marked_and_removed_while_the_request_is_open() {
    block_on(async {
        let fixture = Fixture::new().await;
        let program = fixture.hotmart().await;
        let affiliate = &fixture.affiliate;
        let request = affiliate.start_affiliation_request(program).await.unwrap();
        let add = |kind, text: &str| {
            let typed = [NewRequirement::typed(kind, text)];
            async move { affiliate.add_requirements(request.id, &typed).await }
        };

        add(RequirementKind::Other, " Instagram ativo ")
            .await
            .unwrap();
        fixture.clock.advance(TimeDelta::minutes(1));
        add(RequirementKind::PromotionPlan, "Plano de divulgação")
            .await
            .unwrap();
        // The same text again: the same Requirement, under the new kind.
        add(RequirementKind::Channel, "Instagram ativo")
            .await
            .unwrap();
        let empty = add(RequirementKind::Other, "  ").await;
        assert!(
            matches!(empty, Err(AffiliateError::NoRequirement)),
            "{empty:?}"
        );
        let kept = fixture.latest(program).await.requirements;
        let texts: Vec<_> = kept
            .iter()
            .map(|kept| (kept.kind, kept.text.as_str(), kept.done))
            .collect();
        assert_eq!(
            texts,
            [
                (RequirementKind::Channel, "Instagram ativo", false),
                (RequirementKind::PromotionPlan, "Plano de divulgação", false),
            ]
        );

        affiliate.mark_requirement(kept[0].id, true).await.unwrap();
        affiliate.mark_requirement(kept[0].id, true).await.unwrap();
        affiliate.remove_requirement(kept[1].id).await.unwrap();
        let gone = affiliate.remove_requirement(kept[1].id).await;
        assert!(
            matches!(gone, Err(AffiliateError::NoSuchRequirement)),
            "{gone:?}"
        );
        // Asked, the producer may still want something else.
        affiliate.mark_asked(request.id).await.unwrap();
        add(RequirementKind::Contact, "WhatsApp").await.unwrap();
        let kept = fixture.latest(program).await.requirements;
        let texts: Vec<_> = kept
            .iter()
            .map(|kept| (kept.text.as_str(), kept.done))
            .collect();
        assert_eq!(texts, [("Instagram ativo", true), ("WhatsApp", false)]);

        // Answered, it stays as it was.
        affiliate.refuse_request(request.id, "").await.unwrap();
        for late in [
            add(RequirementKind::Other, "CNPJ").await,
            affiliate.mark_requirement(kept[1].id, true).await,
            affiliate.remove_requirement(kept[1].id).await,
        ] {
            assert!(
                matches!(late, Err(AffiliateError::RequestAnswered)),
                "{late:?}"
            );
        }
        assert_eq!(fixture.latest(program).await.requirements, kept);
    });
}

#[test]
fn a_program_with_a_link_or_a_sale_never_waits_for_approval() {
    block_on(async {
        let fixture = Fixture::new().await;
        let affiliate = &fixture.affiliate;
        // Asked, then the owner created the link anyway.
        let asked = fixture.asked().await;
        affiliate
            .create_link(
                &NewAffiliateLink {
                    program: asked.program,
                    product: "Curso de Fotografia".into(),
                    pasted: "https://go.hotmart.com/X1".into(),
                    channel: RecordId::from_u128(900),
                    tag: "tg".into(),
                    promotion: Promotion::default(),
                },
                &Src,
            )
            .await
            .unwrap();
        assert!(!fixture.affiliation(asked.program).await.awaited);

        affiliate
            .record_manual(ManualCommission {
                platform: AffiliatePlatform::Kiwify,
                program: "Curso de Violão".into(),
                product: "Curso de Violão".into(),
                sold_at: noon(),
                amount: Money::new(30.into(), Currency::Brl),
                status: CommissionStatus::Cancelled,
            })
            .await
            .unwrap();
        let sold = affiliate
            .programs()
            .await
            .unwrap()
            .into_iter()
            .find(|program| program.platform == AffiliatePlatform::Kiwify)
            .unwrap();
        assert!(!fixture.affiliation(sold.id).await.awaited);

        let start = affiliate.start_affiliation_request(sold.id).await;
        assert!(
            matches!(start, Err(AffiliateError::AlreadyAffiliated)),
            "{start:?}"
        );
        // Nothing to record: the sale already says it.
        affiliate.confirm_affiliated(sold.id).await.unwrap();
        assert_eq!(affiliate.affiliation_requests(sold.id).await.unwrap(), []);
    });
}

#[test]
fn platforms_without_an_affiliate_market_have_nothing_to_ask() {
    block_on(async {
        let fixture = Fixture::new().await;
        for platform in AffiliatePlatform::ALL {
            let program = fixture.program(platform, "Fone Bluetooth").await.id;
            let market = platform.has_affiliate_market();
            assert_eq!(
                fixture.affiliation(program).await.awaited,
                market,
                "{}",
                platform.name()
            );
            if !market {
                for refused in [
                    fixture
                        .affiliate
                        .start_affiliation_request(program)
                        .await
                        .map(|_| ()),
                    fixture.affiliate.confirm_affiliated(program).await,
                ] {
                    assert!(
                        matches!(refused, Err(AffiliateError::NoAffiliateMarket)),
                        "{refused:?}"
                    );
                }
            }
        }
    });
}

#[test]
fn an_affiliation_says_how_the_producer_takes_affiliates_and_where() {
    block_on(async {
        let fixture = Fixture::new().await;
        let affiliate = &fixture.affiliate;
        let found = |name: &str, signals| FoundProspect {
            platform: AffiliatePlatform::Hotmart,
            key: name.into(),
            name: name.into(),
            signals,
        };
        let promoted = async |prospect: FoundProspect| {
            let id = affiliate
                .save_prospect(&prospect, SignalOrigin::Market)
                .await
                .unwrap();
            let program = affiliate.promote_prospect(id).await.unwrap().id;
            let affiliation = fixture.affiliation(program).await;
            assert!(affiliation.awaited);
            (
                affiliation.takes,
                affiliation.affiliation_page,
                affiliation.product_page,
            )
        };
        const PRODUCT: &str = "https://hotmart.com/pt-br/marketplace/produtos/curso/X1";
        const AFFILIATION: &str = "https://affiliate.hotmart.com/recruitment?ref=X1";

        assert_eq!(
            promoted(found(
                "Curso A",
                Signals {
                    affiliation: Some(Affiliation::OnRequest),
                    product_page: Some(PRODUCT.into()),
                    affiliation_page: Some(AFFILIATION.into()),
                    ..Signals::default()
                }
            ))
            .await,
            (
                Some(Affiliation::OnRequest),
                Some(AFFILIATION.into()),
                Some(PRODUCT.into())
            )
        );
        assert_eq!(
            promoted(found(
                "Curso B",
                Signals {
                    affiliation: Some(Affiliation::Immediate),
                    product_page: Some(PRODUCT.into()),
                    ..Signals::default()
                }
            ))
            .await,
            (Some(Affiliation::Immediate), None, Some(PRODUCT.into()))
        );
        assert_eq!(
            promoted(found("Curso C", Signals::default())).await,
            (None, None, None)
        );
    });
}

#[test]
fn a_request_or_a_requirement_nobody_made_is_refused() {
    block_on(async {
        let fixture = Fixture::new().await;
        let nobody = RecordId::from_u128(9_999);
        let affiliate = &fixture.affiliate;

        let started = affiliate.start_affiliation_request(nobody).await;
        assert!(matches!(started, Err(AffiliateError::NoSuchProgram)));
        let asked = affiliate.mark_asked(nobody).await;
        assert!(matches!(asked, Err(AffiliateError::NoSuchRequest)));
        let written = affiliate
            .write_affiliation_request(nobody, &RequestTexts::default())
            .await;
        assert!(matches!(written, Err(AffiliateError::NoSuchRequest)));
        let marked = affiliate.mark_requirement(nobody, true).await;
        assert!(matches!(marked, Err(AffiliateError::NoSuchRequirement)));
    });
}

#[test]
fn requirements_read_from_the_producer_keep_the_excerpt_all_or_none_of_them() {
    block_on(async {
        let fixture = Fixture::new().await;
        let program = fixture.hotmart().await;
        let affiliate = &fixture.affiliate;
        let request = affiliate.start_affiliation_request(program).await.unwrap();
        let read = |text: &str, excerpt: &str| NewRequirement {
            excerpt: excerpt.into(),
            ..NewRequirement::typed(RequirementKind::Channel, text)
        };

        let half = affiliate
            .add_requirements(request.id, &[read("Instagram ativo", "x"), read(" ", "y")])
            .await;
        assert!(
            matches!(half, Err(AffiliateError::NoRequirement)),
            "{half:?}"
        );
        assert!(fixture.latest(program).await.requirements.is_empty());

        // Typed first, then read, then typed again: the excerpt stays.
        for again in [
            NewRequirement::typed(RequirementKind::Channel, "Instagram ativo"),
            read("Instagram ativo", " só com Instagram ativo "),
            NewRequirement::typed(RequirementKind::Channel, "Instagram ativo"),
        ] {
            affiliate
                .add_requirements(
                    request.id,
                    &[again, read("Público de fotografia", "público")],
                )
                .await
                .unwrap();
        }
        let kept: Vec<_> = fixture
            .latest(program)
            .await
            .requirements
            .into_iter()
            .map(|kept| (kept.text, kept.excerpt))
            .collect();
        assert_eq!(
            kept,
            [
                (
                    "Instagram ativo".to_owned(),
                    "só com Instagram ativo".to_owned()
                ),
                ("Público de fotografia".to_owned(), "público".to_owned()),
            ]
        );
    });
}

#[test]
fn a_request_without_an_answer_asks_for_a_follow_up_on_the_fifth_day_in_brasilia() {
    block_on(async {
        let fixture = Fixture::new().await;
        let program = fixture.hotmart().await;
        let affiliate = &fixture.affiliate;
        let due = async || fixture.affiliation(program).await.follow_up;
        let request = affiliate.start_affiliation_request(program).await.unwrap();
        fixture.clock.advance(TimeDelta::days(30));
        assert!(!due().await, "not sent yet");

        // 23:30 in Brasília, already the next day in UTC.
        let sent = Utc.with_ymd_and_hms(2027, 2, 2, 2, 30, 0).unwrap();
        fixture.set_clock(sent);
        affiliate.mark_asked(request.id).await.unwrap();
        // The last minute of the fourth day, then the first of the fifth.
        let fifth_day = Utc.with_ymd_and_hms(2027, 2, 6, 3, 0, 0).unwrap();
        fixture.set_clock(fifth_day - TimeDelta::minutes(1));
        assert!(!due().await);
        fixture.set_clock(fifth_day);
        assert!(due().await);

        affiliate.mark_followed_up(request.id).await.unwrap();
        assert!(!due().await);
        let followed = fixture.latest(program).await;
        assert_eq!(followed.followed_up_at, Some(fifth_day));
        assert_eq!(followed.asked_at, Some(sent));
        fixture
            .set_clock(fifth_day + TimeDelta::days(FOLLOW_UP_AFTER_DAYS) - TimeDelta::minutes(1));
        assert!(!due().await);
        fixture.set_clock(fifth_day + TimeDelta::days(FOLLOW_UP_AFTER_DAYS));
        assert!(due().await);
    });
}

#[test]
fn only_a_request_waiting_for_its_answer_is_followed_up() {
    block_on(async {
        let fixture = Fixture::new().await;
        let affiliate = &fixture.affiliate;
        let asked = async |platform| {
            let program = fixture.program(platform, "Curso").await.id;
            let request = affiliate.start_affiliation_request(program).await.unwrap();
            let early = affiliate.mark_followed_up(request.id).await;
            assert!(matches!(early, Err(AffiliateError::NotAsked)), "{early:?}");
            affiliate.mark_asked(request.id).await.unwrap();
            request
        };
        let approved = asked(AffiliatePlatform::Hotmart).await;
        let refused = asked(AffiliatePlatform::Eduzz).await;
        let linked = fixture.asked().await;
        affiliate.approve_request(approved.id).await.unwrap();
        affiliate.refuse_request(refused.id, "").await.unwrap();
        fixture.clock.advance(TimeDelta::days(30));
        assert!(fixture.affiliation(linked.program).await.follow_up);
        affiliate
            .create_link(
                &NewAffiliateLink {
                    program: linked.program,
                    product: "Curso de Fotografia".into(),
                    pasted: "https://go.hotmart.com/X1".into(),
                    channel: RecordId::from_u128(900),
                    tag: "tg".into(),
                    promotion: Promotion::default(),
                },
                &Src,
            )
            .await
            .unwrap();

        for request in [&approved, &refused, &linked] {
            assert!(!fixture.affiliation(request.program).await.follow_up);
        }
        for answered in [approved.id, refused.id] {
            let late = affiliate.mark_followed_up(answered).await;
            assert!(
                matches!(late, Err(AffiliateError::RequestAnswered)),
                "{late:?}"
            );
        }
        let nobody = affiliate.mark_followed_up(RecordId::from_u128(9_999)).await;
        assert!(matches!(nobody, Err(AffiliateError::NoSuchRequest)));
    });
}

#[test]
fn asking_again_starts_from_the_refused_attempt_and_leaves_it_as_it_was() {
    block_on(async {
        let fixture = Fixture::new().await;
        let program = fixture.hotmart().await;
        let affiliate = &fixture.affiliate;
        let first = affiliate.start_affiliation_request(program).await.unwrap();
        let sent = RequestTexts {
            plan: "Posts no canal".into(),
            sample_posts: "Post 1".into(),
            ..texts("Só aceito perfil ativo.", "Olá!")
        };
        affiliate
            .write_affiliation_request(first.id, &sent)
            .await
            .unwrap();
        affiliate
            .add_requirements(
                first.id,
                &[
                    NewRequirement {
                        kind: RequirementKind::Channel,
                        text: "Instagram ativo".into(),
                        excerpt: "perfil ativo".into(),
                    },
                    NewRequirement::typed(RequirementKind::Contact, "WhatsApp"),
                ],
            )
            .await
            .unwrap();
        let added = fixture.latest(program).await.requirements;
        affiliate.mark_requirement(added[0].id, true).await.unwrap();
        affiliate.mark_asked(first.id).await.unwrap();
        fixture.clock.advance(TimeDelta::days(5));
        affiliate.mark_followed_up(first.id).await.unwrap();
        affiliate
            .refuse_request(first.id, " Poucos seguidores \n")
            .await
            .unwrap();
        let refused = fixture.latest(program).await;
        assert_eq!(refused.refusal_reason, "Poucos seguidores");

        fixture.clock.advance(TimeDelta::days(1));
        let second = affiliate.start_affiliation_request(program).await.unwrap();

        assert_eq!(second.texts, sent);
        let of = |request: &AffiliationRequest| -> Vec<_> {
            request
                .requirements
                .iter()
                .map(|kept| {
                    (
                        kept.kind,
                        kept.text.clone(),
                        kept.excerpt.clone(),
                        kept.done,
                    )
                })
                .collect()
        };
        assert_eq!(of(&second), of(&refused));
        assert_eq!(second.refusal_reason, "");
        assert_eq!(
            (second.asked_at, second.followed_up_at, second.answered_at),
            (None, None, None)
        );

        affiliate
            .write_affiliation_request(second.id, &texts("", "Voltei com mais público"))
            .await
            .unwrap();
        affiliate
            .remove_requirement(second.requirements[0].id)
            .await
            .unwrap();
        let affiliation = fixture.affiliation(program).await;
        assert_eq!(affiliation.earlier, [refused]);
        assert_eq!(affiliation.request.unwrap().id, second.id);
    });
}

#[test]
fn giving_up_on_a_refused_product_dismisses_its_prospect_with_the_reason() {
    block_on(async {
        for (said, kept) in [
            (
                "Poucos seguidores",
                "O produtor recusou o pedido de afiliação: Poucos seguidores",
            ),
            ("", "O produtor recusou o pedido de afiliação"),
        ] {
            let fixture = Fixture::new().await;
            let affiliate = &fixture.affiliate;
            let save = async |name: &str| {
                affiliate
                    .save_prospect(
                        &FoundProspect {
                            platform: AffiliatePlatform::Hotmart,
                            key: name.into(),
                            name: name.into(),
                            signals: Signals::default(),
                        },
                        SignalOrigin::Market,
                    )
                    .await
                    .unwrap()
            };
            let prospect = save("Curso A").await;
            let other = save("Curso B").await;
            let program = affiliate.promote_prospect(prospect).await.unwrap().id;
            let nothing = affiliate.dismiss_refused_product(program).await;
            assert!(matches!(nothing, Err(AffiliateError::NoSuchRequest)));
            let request = affiliate.start_affiliation_request(program).await.unwrap();
            affiliate.mark_asked(request.id).await.unwrap();
            let open = affiliate.dismiss_refused_product(program).await;
            assert!(matches!(open, Err(AffiliateError::RequestOpen)), "{open:?}");
            assert_eq!(affiliate.prospect(prospect).await.unwrap().dismissed, None);

            affiliate.refuse_request(request.id, said).await.unwrap();
            affiliate.dismiss_refused_product(program).await.unwrap();
            affiliate.dismiss_refused_product(program).await.unwrap();

            let dismissed = affiliate.prospect(prospect).await.unwrap().dismissed;
            assert_eq!(dismissed.as_deref(), Some(kept));
            let left: Vec<_> = affiliate
                .prospects(None)
                .await
                .unwrap()
                .into_iter()
                .map(|prospect| prospect.id)
                .collect();
            assert_eq!(left, [other]);
        }
    });
}

#[test]
fn giving_up_on_a_program_added_by_hand_has_no_prospect_to_dismiss() {
    block_on(async {
        let fixture = Fixture::new().await;
        let asked = fixture.asked().await;
        fixture
            .affiliate
            .refuse_request(asked.id, "")
            .await
            .unwrap();
        fixture
            .affiliate
            .dismiss_refused_product(asked.program)
            .await
            .unwrap();
        let refused = fixture.latest(asked.program).await;
        assert_eq!(refused.status, RequestStatus::Refused);
    });
}
