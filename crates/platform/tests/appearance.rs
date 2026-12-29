use chrono::{TimeDelta, TimeZone, Utc};
use futures::executor::block_on;
use mascate_kernel::testing::{ManualClock, SequentialIds};
use mascate_platform::{
    Appearance, Database, LayoutId, MIGRATIONS, TextSize, UiTheme, UiThemePreference,
    load_appearance, migrate, save_appearance,
};

fn clock() -> ManualClock {
    ManualClock::at(Utc.with_ymd_and_hms(2026, 10, 3, 12, 0, 0).unwrap())
}

async fn fresh(dir: &tempfile::TempDir, clock: &ManualClock) -> Database {
    let database = Database::open(&dir.path().join("mascate.db"))
        .await
        .unwrap();
    migrate(&database, clock, &[MIGRATIONS]).await.unwrap();
    database
}

#[test]
fn a_new_database_follows_the_system_in_the_workspace_layout() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let database = fresh(&dir, &clock()).await;

        let appearance = load_appearance(&database).await.unwrap();

        assert_eq!(appearance, Appearance::default());
        assert_eq!(appearance.theme, UiThemePreference::default());
        assert_eq!(appearance.layout, LayoutId::Workspace);
        assert_eq!(appearance.text_size, TextSize::Standard);
    });
}

#[test]
fn the_saved_appearance_survives_reopening_the_database() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let (clock, ids) = (clock(), SequentialIds::default());
        let chosen = Appearance {
            theme: UiThemePreference::Fixed(UiTheme::BlackGold),
            layout: LayoutId::Studio,
            text_size: TextSize::Larger,
        };
        {
            let database = fresh(&dir, &clock).await;
            save_appearance(&database, &clock, &ids, chosen)
                .await
                .unwrap();
        }

        let database = fresh(&dir, &clock).await;
        assert_eq!(load_appearance(&database).await.unwrap(), chosen);
    });
}

#[test]
fn saving_again_replaces_the_previous_choice() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let (clock, ids) = (clock(), SequentialIds::default());
        let database = fresh(&dir, &clock).await;
        let first = Appearance {
            theme: UiThemePreference::Fixed(UiTheme::Phosphor),
            layout: LayoutId::Studio,
            text_size: TextSize::Large,
        };
        let second = Appearance {
            theme: UiThemePreference::FollowSystem {
                light: UiTheme::Brass,
                dark: UiTheme::BlackGold,
            },
            layout: LayoutId::Workspace,
            text_size: TextSize::Standard,
        };

        save_appearance(&database, &clock, &ids, first)
            .await
            .unwrap();
        clock.advance(TimeDelta::minutes(1));
        save_appearance(&database, &clock, &ids, second)
            .await
            .unwrap();

        assert_eq!(load_appearance(&database).await.unwrap(), second);
    });
}

#[test]
fn a_text_size_from_a_newer_version_reads_as_the_standard_one() {
    assert_eq!(TextSize::from_code_or_default("huge"), TextSize::Standard);
    for size in TextSize::ALL {
        assert_eq!(TextSize::from_code_or_default(size.code()), size);
    }
}

#[test]
fn text_sizes_step_up_and_down_and_stop_at_the_ends() {
    assert_eq!(TextSize::Standard.up(), TextSize::Large);
    assert_eq!(TextSize::Large.up(), TextSize::Larger);
    assert_eq!(TextSize::Larger.up(), TextSize::Larger);
    assert_eq!(TextSize::Larger.down(), TextSize::Large);
    assert_eq!(TextSize::Standard.down(), TextSize::Standard);
}
