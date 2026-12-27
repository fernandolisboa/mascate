//! The Promoter Profile through the Marketing module's public interface
//! with a real temporary database: empty until filled in, saved whole, and
//! following the live Promotion Channels.

use std::sync::Arc;

use chrono::{NaiveDate, TimeDelta, TimeZone, Utc};
use futures::executor::block_on;
use mascate_kernel::RecordId;
use mascate_kernel::testing::{ManualClock, SequentialIds};
use mascate_marketing::{
    Audience, ChannelFacts, ChannelKind, MIGRATIONS, NewPromotionChannel, ProfileAbout,
    ProfileError, ProfileField, PromoterProfile, PromoterProfiles, PromotionChannel,
    PromotionChannels,
};
use mascate_platform::{Database, ModuleMigrations, migrate};

struct Fixture {
    _dir: tempfile::TempDir,
    channels: PromotionChannels,
    profiles: PromoterProfiles,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // 23:30 of the 26th in Brasília.
        let clock = Arc::new(ManualClock::at(
            Utc.with_ymd_and_hms(2026, 12, 27, 2, 30, 0).unwrap(),
        ));
        let database = Arc::new(
            Database::open(&dir.path().join("mascate.db"))
                .await
                .unwrap(),
        );
        migrate(&database, clock.as_ref(), &[MIGRATIONS])
            .await
            .unwrap();
        let ids = Arc::new(SequentialIds::default());
        Self {
            _dir: dir,
            channels: PromotionChannels::new(database.clone(), clock.clone(), ids.clone()),
            profiles: PromoterProfiles::new(database, clock, ids),
        }
    }

    async fn channel(&self, name: &str, kind: ChannelKind) -> PromotionChannel {
        self.channels
            .create(&NewPromotionChannel {
                name: name.into(),
                kind,
                default_tag: name.to_lowercase(),
                keywords: Vec::new(),
                telegram_chat: None,
            })
            .await
            .unwrap()
    }
}

fn day(month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, month, day).unwrap()
}

fn about() -> ProfileAbout {
    ProfileAbout {
        introduction: "Divulgo o que uso em casa.".into(),
        niches: vec!["culinária".into(), "casa".into()],
        experience: "Dois anos como afiliado.".into(),
        results: "120 vendas na Hotmart.".into(),
    }
}

fn facts(size: u32) -> ChannelFacts {
    ChannelFacts {
        address: "@achados".into(),
        audience: Some(Audience {
            size,
            checked_on: day(12, 26),
        }),
        posts: "Receitas fáceis".into(),
    }
}

#[test]
fn the_profile_starts_empty_with_every_channel_in_it() {
    block_on(async {
        let f = Fixture::new().await;
        assert_eq!(
            f.profiles.profile().await.unwrap(),
            PromoterProfile::default()
        );
        let instagram = f.channel("Achados", ChannelKind::Instagram).await;
        let profile = f.profiles.profile().await.unwrap();
        assert_eq!(profile.about, ProfileAbout::default());
        assert_eq!(profile.channels.len(), 1);
        assert_eq!(profile.channels[0].channel, instagram.id);
        assert_eq!(profile.channels[0].name, "Achados");
        assert!(profile.channels[0].facts.is_empty());
    });
}

#[test]
fn what_the_owner_fills_in_is_kept_trimmed_and_can_be_emptied() {
    block_on(async {
        let f = Fixture::new().await;
        let instagram = f.channel("Achados", ChannelKind::Instagram).await;
        let telegram = f.channel("Ofertas", ChannelKind::TelegramChannel).await;
        let typed = ProfileAbout {
            introduction: "  Divulgo o que uso em casa.\n".into(),
            niches: vec![
                " culinária ".into(),
                "".into(),
                "Culinaria".into(),
                "casa".into(),
            ],
            ..about()
        };
        let saved = f
            .profiles
            .save(
                &typed,
                &[(
                    instagram.id,
                    ChannelFacts {
                        address: " @achados ".into(),
                        posts: " Receitas fáceis ".into(),
                        ..facts(5_200)
                    },
                )],
            )
            .await
            .unwrap();
        assert_eq!(saved.about, about());
        assert_eq!(saved.channels[0].facts, facts(5_200));
        assert!(saved.channels[1].facts.is_empty());
        assert_eq!(f.profiles.profile().await.unwrap(), saved);

        // A channel left out keeps its facts; one sent is replaced.
        let saved = f
            .profiles
            .save(&about(), &[(telegram.id, facts(300))])
            .await
            .unwrap();
        assert_eq!(saved.channels[0].facts, facts(5_200));
        assert_eq!(saved.channels[1].facts, facts(300));
        let saved = f
            .profiles
            .save(
                &ProfileAbout::default(),
                &[
                    (instagram.id, ChannelFacts::default()),
                    (telegram.id, ChannelFacts::default()),
                ],
            )
            .await
            .unwrap();
        assert_eq!(saved.about, ProfileAbout::default());
        assert!(saved.channels.iter().all(|kept| kept.facts.is_empty()));
    });
}

#[test]
fn a_profile_with_a_bad_field_saves_nothing() {
    block_on(async {
        let f = Fixture::new().await;
        let instagram = f.channel("Achados", ChannelKind::Instagram).await.id;
        let long = |chars: usize| "a".repeat(chars);
        for (typed, field) in [
            (
                ProfileAbout {
                    introduction: long(2_001),
                    ..about()
                },
                ProfileField::Introduction,
            ),
            (
                ProfileAbout {
                    niches: vec![long(501)],
                    ..about()
                },
                ProfileField::Niches,
            ),
            (
                ProfileAbout {
                    experience: long(2_001),
                    ..about()
                },
                ProfileField::Experience,
            ),
            (
                ProfileAbout {
                    results: long(2_001),
                    ..about()
                },
                ProfileField::Results,
            ),
        ] {
            assert!(matches!(
                f.profiles.save(&typed, &[]).await,
                Err(ProfileError::TooLong(refused)) if refused == field
            ));
        }
        let refused = async |channel: RecordId, facts: ChannelFacts| {
            f.profiles
                .save(&about(), &[(channel, facts)])
                .await
                .unwrap_err()
        };
        for address in ["meu perfil", &long(201)] {
            let facts = ChannelFacts {
                address: address.into(),
                ..facts(1)
            };
            assert!(matches!(
                refused(instagram, facts).await,
                ProfileError::BadAddress
            ));
        }
        let posts = ChannelFacts {
            posts: long(501),
            ..facts(1)
        };
        assert!(matches!(
            refused(instagram, posts).await,
            ProfileError::TooLong(ProfileField::Posts)
        ));
        // Already the 27th in UTC, still the 26th for the owner.
        let tomorrow = ChannelFacts {
            audience: Some(Audience {
                size: 1,
                checked_on: day(12, 27),
            }),
            ..facts(1)
        };
        assert!(matches!(
            refused(instagram, tomorrow).await,
            ProfileError::CheckedInTheFuture
        ));
        assert!(matches!(
            refused(RecordId::from_u128(99), facts(1)).await,
            ProfileError::NoSuchChannel
        ));
        let kept = f.profiles.profile().await.unwrap();
        assert_eq!(kept.about, ProfileAbout::default());
        assert!(kept.channels[0].facts.is_empty());

        // The longest of each fits.
        f.profiles
            .save(
                &ProfileAbout {
                    introduction: long(2_000),
                    niches: vec![long(500)],
                    experience: long(2_000),
                    results: long(2_000),
                },
                &[(
                    instagram,
                    ChannelFacts {
                        address: long(200),
                        posts: long(500),
                        ..facts(u32::MAX)
                    },
                )],
            )
            .await
            .unwrap();
    });
}

#[test]
fn a_deleted_channel_leaves_the_profile() {
    block_on(async {
        let f = Fixture::new().await;
        let instagram = f.channel("Achados", ChannelKind::Instagram).await.id;
        f.profiles
            .save(&about(), &[(instagram, facts(5_200))])
            .await
            .unwrap();
        f.channels.delete(instagram).await.unwrap();
        assert!(f.profiles.profile().await.unwrap().channels.is_empty());
        assert!(matches!(
            f.profiles.save(&about(), &[(instagram, facts(1))]).await,
            Err(ProfileError::NoSuchChannel)
        ));
    });
}

#[test]
fn an_audience_is_old_only_after_ninety_days() {
    let audience = Audience {
        size: 10,
        checked_on: day(9, 1),
    };
    let after = |days| day(9, 1) + TimeDelta::days(days);
    assert!(!audience.is_old(after(0)));
    assert!(!audience.is_old(after(90)));
    assert!(audience.is_old(after(91)));
}

/// A database from before the profile (v16) gains it empty, its channels
/// as they were.
#[test]
fn a_database_from_before_the_profile_gains_it_empty() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(
            Utc.with_ymd_and_hms(2026, 12, 27, 12, 0, 0).unwrap(),
        ));
        let database = Arc::new(
            Database::open(&dir.path().join("mascate.db"))
                .await
                .unwrap(),
        );
        let before = MIGRATIONS
            .migrations
            .iter()
            .position(|migration| migration.version == 17)
            .unwrap();
        let v16 = ModuleMigrations {
            module: MIGRATIONS.module,
            migrations: &MIGRATIONS.migrations[..before],
        };
        migrate(&database, clock.as_ref(), &[v16]).await.unwrap();
        let ids = Arc::new(SequentialIds::default());
        let channels = PromotionChannels::new(database.clone(), clock.clone(), ids.clone());
        let kept = channels
            .create(&NewPromotionChannel {
                name: "Achados".into(),
                kind: ChannelKind::Instagram,
                default_tag: "achados".into(),
                keywords: Vec::new(),
                telegram_chat: None,
            })
            .await
            .unwrap();

        migrate(&database, clock.as_ref(), &[MIGRATIONS])
            .await
            .unwrap();
        assert_eq!(channels.channels().await.unwrap(), vec![kept.clone()]);
        let profiles = PromoterProfiles::new(database, clock, ids);
        let profile = profiles.profile().await.unwrap();
        assert_eq!(profile.about, ProfileAbout::default());
        assert!(profile.channels[0].facts.is_empty());
        let saved = profiles
            .save(&about(), &[(kept.id, facts(5_200))])
            .await
            .unwrap();
        assert_eq!(saved.channels[0].facts, facts(5_200));
    });
}
