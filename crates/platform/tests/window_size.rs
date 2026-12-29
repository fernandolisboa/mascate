use chrono::{TimeDelta, TimeZone, Utc};
use futures::executor::block_on;
use mascate_kernel::testing::{ManualClock, SequentialIds};
use mascate_platform::{
    Database, MIGRATIONS, WindowSize, load_window_size, migrate, save_window_size,
};

fn clock() -> ManualClock {
    ManualClock::at(Utc.with_ymd_and_hms(2026, 12, 29, 12, 0, 0).unwrap())
}

async fn fresh(dir: &tempfile::TempDir, clock: &ManualClock) -> Database {
    let database = Database::open(&dir.path().join("mascate.db"))
        .await
        .unwrap();
    migrate(&database, clock, &[MIGRATIONS]).await.unwrap();
    database
}

const LEFT_WIDE: WindowSize = WindowSize {
    width: 1440,
    height: 900,
    maximized: false,
};

#[test]
fn a_new_database_has_no_window_size_saved() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let database = fresh(&dir, &clock()).await;

        assert_eq!(load_window_size(&database).await.unwrap(), None);
    });
}

#[test]
fn the_window_size_survives_reopening_the_database() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let (clock, ids) = (clock(), SequentialIds::default());
        {
            let database = fresh(&dir, &clock).await;
            save_window_size(&database, &clock, &ids, LEFT_WIDE)
                .await
                .unwrap();
        }

        let database = fresh(&dir, &clock).await;
        assert_eq!(load_window_size(&database).await.unwrap(), Some(LEFT_WIDE));
    });
}

#[test]
fn saving_again_replaces_the_previous_size() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let (clock, ids) = (clock(), SequentialIds::default());
        let database = fresh(&dir, &clock).await;
        let maximized = WindowSize {
            maximized: true,
            ..LEFT_WIDE
        };

        save_window_size(&database, &clock, &ids, LEFT_WIDE)
            .await
            .unwrap();
        clock.advance(TimeDelta::minutes(1));
        save_window_size(&database, &clock, &ids, maximized)
            .await
            .unwrap();

        assert_eq!(load_window_size(&database).await.unwrap(), Some(maximized));
    });
}

#[test]
fn a_database_waiting_for_its_migrations_reads_as_nothing_saved() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(&dir.path().join("mascate.db"))
            .await
            .unwrap();

        assert_eq!(load_window_size(&database).await.unwrap(), None);
    });
}
