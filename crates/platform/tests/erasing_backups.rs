//! Data past its time leaves the copies of the database (ADR 0043) through
//! the public interface, with real files: every Backup, in the folders used
//! before too, and the database a restore replaced. What is not due and
//! everything else a copy holds stay, and it still restores.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{TimeDelta, TimeZone, Utc};
use futures::executor::block_on;
use mascate_kernel::testing::{ManualClock, SequentialIds};
use mascate_kernel::{Clock, Timestamp};
use mascate_platform::{
    BackupSettings, Backups, Database, Erasure, MIGRATIONS, Migration, ModuleMigrations,
    RestoreError, migrate, stage_restore_without_backup, stored,
};

const SALES: ModuleMigrations = ModuleMigrations {
    module: "sales",
    migrations: &[Migration {
        version: 1,
        name: "create sales",
        risky: false,
        sql: "CREATE TABLE sales (id TEXT PRIMARY KEY, buyer TEXT, sold_at TEXT NOT NULL,
                  updated_at TEXT NOT NULL);
              CREATE INDEX sales_by_buyer ON sales (buyer);",
    }],
};
const APP: &[ModuleMigrations] = &[MIGRATIONS, SALES];

const BUYERS: Erasure = Erasure {
    table: "sales",
    expired: "buyer NOT LIKE 'erased%' AND sold_at < ?1",
    erase: "buyer = 'erased ' || ?2",
};
const KEEP: TimeDelta = TimeDelta::days(90);

struct Fixture {
    dir: tempfile::TempDir,
    clock: Arc<ManualClock>,
    database: Arc<Database>,
    backups: Backups,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(
            Utc.with_ymd_and_hms(2026, 10, 4, 12, 0, 0).unwrap(),
        ));
        let path = dir.path().join("data").join("mascate.db");
        let database = Arc::new(Database::open(&path).await.unwrap());
        migrate(&database, clock.as_ref(), APP).await.unwrap();
        let backups = Backups::new(
            database.clone(),
            APP,
            dir.path().join("backups"),
            clock.clone(),
            Arc::new(SequentialIds::default()),
        );
        Self {
            dir,
            clock,
            database,
            backups,
        }
    }

    async fn sell(&self, id: &str, buyer: &str) {
        sell(&self.database, id, buyer, self.clock.now()).await;
    }

    async fn back_up(&self) -> PathBuf {
        self.backups.back_up_now().await.unwrap().path
    }

    async fn erase(&self) -> usize {
        self.backups.erase_expired(&BUYERS, KEEP).await.unwrap()
    }

    fn replaced(&self) -> PathBuf {
        self.dir.path().join("data").join("mascate.db.replaced")
    }

    /// The Restore accepts `file`.
    async fn assert_restores(&self, file: &Path) {
        let other = self.dir.path().join("other.db");
        stage_restore_without_backup(&other, APP, file)
            .await
            .unwrap();
    }
}

async fn sell(database: &Database, id: &str, buyer: &str, at: Timestamp) {
    database
        .connection()
        .execute(
            "INSERT INTO sales (id, buyer, sold_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            [id.to_owned(), buyer.to_owned(), stored(at)],
        )
        .await
        .unwrap();
}

/// Each sale in `file` with whether its buyer is still there and when it
/// was last changed. Read from a copy: opening a file may change it.
async fn sales_in(file: &Path) -> Vec<(String, bool, String)> {
    let scratch = tempfile::tempdir().unwrap();
    let copy = scratch.path().join("copy.db");
    std::fs::copy(file, &copy).unwrap();
    let database = Database::open(&copy).await.unwrap();
    let mut rows = database
        .connection()
        .query(
            "SELECT id, buyer NOT LIKE 'erased%', updated_at FROM sales ORDER BY id",
            (),
        )
        .await
        .unwrap();
    let mut sales = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        sales.push((
            row.get(0).unwrap(),
            row.get::<i64>(1).unwrap() != 0,
            row.get(2).unwrap(),
        ));
    }
    sales
}

async fn kept_in(file: &Path) -> Vec<(String, bool)> {
    let sales = sales_in(file).await;
    sales.into_iter().map(|(id, kept, _)| (id, kept)).collect()
}

fn mentions(file: &Path, text: &str) -> bool {
    std::fs::read(file)
        .unwrap()
        .windows(text.len())
        .any(|bytes| bytes == text.as_bytes())
}

fn sale(id: &str, kept: bool) -> (String, bool) {
    (id.into(), kept)
}

#[test]
fn what_expired_leaves_every_backup_without_a_trace_and_the_rest_stays() {
    block_on(async {
        let f = Fixture::new().await;
        // Enough of them to fill pages the erasing then frees.
        for n in 0..200 {
            f.sell(&format!("old-{n:03}"), &format!("Ana Souza {n}"))
                .await;
        }
        let first = f.back_up().await;
        f.clock.advance(TimeDelta::days(60));
        f.sell("recent", "Bruno Lima").await;
        let second = f.back_up().await;
        assert_eq!(f.erase().await, 0);

        f.clock.advance(TimeDelta::days(31));
        let changed_before = sales_in(&second).await;
        assert_eq!(f.erase().await, 2);

        for file in [&first, &second] {
            assert!(!mentions(file, "Ana Souza"));
            f.assert_restores(file).await;
        }
        assert_eq!(kept_in(&first).await.len(), 200);
        let after = sales_in(&second).await;
        assert_eq!(after.len(), 201);
        assert_eq!(after.iter().filter(|(_, kept, _)| *kept).count(), 1);
        assert!(mentions(&second, "Bruno Lima"));
        // A Merge Import takes the newer change: the erasing is none.
        let times = |sales: Vec<(String, bool, String)>| -> Vec<String> {
            sales.into_iter().map(|(_, _, at)| at).collect()
        };
        assert_eq!(times(after), times(changed_before));
        assert_eq!(f.backups.list().await.unwrap().len(), 2);
    });
}

#[test]
fn a_clean_backup_is_not_written_again() {
    block_on(async {
        let f = Fixture::new().await;
        f.sell("1", "Ana Souza").await;
        let backup = f.back_up().await;
        f.clock.advance(TimeDelta::days(91));
        assert_eq!(f.erase().await, 1);
        let bytes = std::fs::read(&backup).unwrap();
        let written = std::fs::metadata(&backup).unwrap().modified().unwrap();

        assert_eq!(f.erase().await, 0);
        f.clock.advance(TimeDelta::days(1));
        assert_eq!(f.erase().await, 0);

        assert_eq!(std::fs::read(&backup).unwrap(), bytes);
        assert_eq!(
            std::fs::metadata(&backup).unwrap().modified().unwrap(),
            written
        );
    });
}

#[test]
fn what_expires_later_in_the_day_goes_with_the_first_call_of_the_day() {
    block_on(async {
        let f = Fixture::new().await;
        // 12:00 and, the day after, 12:00 again.
        f.sell("today", "Ana Souza").await;
        f.clock.advance(TimeDelta::days(1));
        f.sell("tomorrow", "Bruno Lima").await;
        let backup = f.back_up().await;

        f.clock.advance(TimeDelta::days(89) - TimeDelta::hours(11));
        assert_eq!(f.erase().await, 1);
        assert_eq!(
            kept_in(&backup).await,
            [sale("today", false), sale("tomorrow", true)]
        );
        f.clock.advance(TimeDelta::hours(22));
        assert_eq!(f.erase().await, 0);

        f.clock.advance(TimeDelta::hours(1));
        assert_eq!(f.erase().await, 1);
        assert_eq!(
            kept_in(&backup).await,
            [sale("today", false), sale("tomorrow", false)]
        );
    });
}

#[test]
fn keeping_the_data_for_less_time_cleans_again_on_the_same_day() {
    block_on(async {
        let f = Fixture::new().await;
        f.sell("1", "Ana Souza").await;
        let backup = f.back_up().await;
        f.clock.advance(TimeDelta::days(10));
        assert_eq!(f.erase().await, 0);

        let erased = f.backups.erase_expired(&BUYERS, TimeDelta::days(7)).await;

        assert_eq!(erased.unwrap(), 1);
        assert!(!mentions(&backup, "Ana Souza"));
    });
}

#[test]
fn a_backup_from_before_the_table_existed_stays_as_it_was() {
    block_on(async {
        let f = Fixture::new().await;
        let older = f
            .dir
            .path()
            .join("backups")
            .join("mascate-20260101-120000.000Z.db");
        {
            let database = Database::open(&older).await.unwrap();
            migrate(&database, f.clock.as_ref(), &[MIGRATIONS])
                .await
                .unwrap();
        }
        let before = std::fs::read(&older).unwrap();

        assert_eq!(f.erase().await, 0);

        assert_eq!(std::fs::read(&older).unwrap(), before);
    });
}

#[test]
fn backups_in_the_folders_used_before_are_cleaned_too() {
    block_on(async {
        let f = Fixture::new().await;
        f.sell("1", "Ana Souza").await;
        let mut taken = vec![f.back_up().await];
        for name in ["usb", "cloud"] {
            f.backups
                .save_settings(&BackupSettings {
                    folder: f.dir.path().join(name),
                    keep: 3,
                })
                .await
                .unwrap();
            taken.push(f.back_up().await);
        }
        let unplugged = f.dir.path().join("usb");
        let away = f.dir.path().join("away");
        std::fs::rename(&unplugged, &away).unwrap();
        f.clock.advance(TimeDelta::days(91));

        // The unplugged disk is no failure, and its turn comes.
        assert_eq!(f.erase().await, 2);
        std::fs::rename(&away, &unplugged).unwrap();
        assert_eq!(f.erase().await, 1);

        for file in &taken {
            assert!(!mentions(file, "Ana Souza"), "{}", file.display());
        }
    });
}

#[test]
fn the_database_a_restore_replaced_loses_it_with_its_journal() {
    block_on(async {
        let f = Fixture::new().await;
        let replaced = f.replaced();
        let wal = |path: &Path| PathBuf::from(format!("{}-wal", path.display()));
        // Copied while open, so the sales are only in the journal, as when
        // the app was cut short.
        let live = f.dir.path().join("live.db");
        let database = Database::open(&live).await.unwrap();
        migrate(&database, f.clock.as_ref(), APP).await.unwrap();
        sell(&database, "old", "Ana Souza", f.clock.now()).await;
        let later = f.clock.now() + TimeDelta::days(60);
        sell(&database, "recent", "Bruno Lima", later).await;
        std::fs::copy(&live, &replaced).unwrap();
        std::fs::copy(wal(&live), wal(&replaced)).unwrap();
        assert!(mentions(&wal(&replaced), "Ana Souza"));
        f.clock.advance(TimeDelta::days(91));

        assert_eq!(f.erase().await, 1);

        assert!(!wal(&replaced).exists());
        assert!(!mentions(&replaced, "Ana Souza"));
        assert_eq!(
            kept_in(&replaced).await,
            [sale("old", false), sale("recent", true)]
        );
        f.assert_restores(&replaced).await;
    });
}

#[test]
fn a_damaged_backup_is_reported_left_alone_and_stops_no_other() {
    block_on(async {
        let f = Fixture::new().await;
        for n in 0..200 {
            f.sell(&format!("{n:03}"), &format!("Ana Souza {n}")).await;
        }
        let good = f.back_up().await;
        f.clock.advance(TimeDelta::hours(1));
        // Newer than the good one, so it comes first.
        let damaged = f.back_up().await;
        let whole = std::fs::read(&damaged).unwrap();
        let mut bytes = whole.clone();
        let at = bytes.len() - 4096;
        bytes[at..].fill(0xA5);
        std::fs::write(&damaged, &bytes).unwrap();
        f.clock.advance(TimeDelta::days(91));

        let failed = f.backups.erase_expired(&BUYERS, KEEP).await.unwrap_err();

        assert_eq!(failed.path, damaged);
        assert!(
            matches!(failed.cause, RestoreError::Damaged { .. }),
            "{failed:?}"
        );
        assert_eq!(std::fs::read(&damaged).unwrap(), bytes);
        assert!(!mentions(&good, "Ana Souza"));
        let folder = std::fs::read_dir(damaged.parent().unwrap()).unwrap();
        assert_eq!(folder.count(), 2, "no unfinished copy stays");

        // Tried again on the next call.
        std::fs::write(&damaged, &whole).unwrap();
        assert_eq!(f.erase().await, 1);
        assert!(!mentions(&damaged, "Ana Souza"));
    });
}

#[test]
fn unfinished_copies_go_once_old_and_other_files_stay() {
    block_on(async {
        let f = Fixture::new().await;
        let folder = f.dir.path().join("backups");
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str, age_hours: u64| {
            let path = folder.join(name);
            std::fs::write(&path, "Ana Souza").unwrap();
            let written = SystemTime::now() - Duration::from_secs(age_hours * 60 * 60);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(written)
                .unwrap();
            path
        };
        let unfinished = file(".mascate-0190.tmp", 25);
        let being_written = file(".mascate-0191.tmp", 0);
        let theirs = file("notes.tmp", 25);

        assert_eq!(f.erase().await, 0);

        assert!(!unfinished.exists());
        assert!(being_written.exists());
        assert!(theirs.exists());
    });
}

#[test]
fn what_the_app_erases_leaves_no_trace_in_its_database() {
    block_on(async {
        let f = Fixture::new().await;
        f.sell("1", "Ana Souza da Silva").await;
        let on = f.database.connection();

        on.execute("UPDATE sales SET buyer = NULL", ())
            .await
            .unwrap();

        on.query("PRAGMA wal_checkpoint(TRUNCATE)", ())
            .await
            .unwrap()
            .next()
            .await
            .unwrap();
        assert!(!mentions(f.database.path(), "Ana Souza"));
    });
}
