//! The app platform module: where the data lives, how its schema evolves,
//! how it is backed up and restored, how the app updates itself, where
//! secrets are kept, how the app's own interface looks, which Work Context
//! it follows, and the flags and Reminders every module declares.

mod appearance;
mod backups;
mod database;
mod error_log;
mod flags;
mod http;
mod in_flight;
mod merging;
mod migrations;
mod opening;
mod registry;
mod releases;
mod reminders;
mod secrets;
mod single_instance;
mod single_row;
mod stored_row;
mod stored_time;
mod system_secrets;
mod updates;
mod window_size;
mod work_context;

#[cfg(feature = "test-support")]
pub mod testing;

pub use appearance::{
    Appearance, LayoutId, TextSize, ThemeFamily, ThemeMode, UiTheme, UiThemePreference,
    UnknownLayout, UnknownUiTheme, UnknownUiThemePreference, load_appearance, save_appearance,
};
pub use backups::{
    Backup, BackupError, BackupSettings, Backups, DEFAULT_KEEP, Erasure, ErasureError, MAX_KEEP,
    RestoreError, apply_staged_restore, default_backup_folder, stage_restore_without_backup,
    undo_applied_restore,
};
pub use database::{
    Connection, Database, DatabaseError, default_database_path, default_owner_folder,
};
pub use error_log::{ErrorLog, error_log_file, report_error, start_error_log};
pub use flags::{
    ConfirmedTurnOn, Flag, FlagChange, FlagError, FlagKind, FlagStatus, Flags, Phase,
    TurnOnRequest, system_user,
};
pub use http::{crawling_agent, http_agent, slow_http_agent};
pub use in_flight::{InFlight, Sending};
pub use merging::{
    AppliedMerge, Condition, ConflictSide, FollowUp, KeyPart, LeftOut, LeftOutReason,
    MergeConflict, MergeError, MergeGap, MergeImport, MergeReport, ModuleMerge, RecognisedBy,
    RecordsReport, Reference, Side, TableMerge, UniqueKey, merge_gaps,
};
pub use migrations::{
    AppliedMigration, Migration, MigrationError, MigrationId, ModuleMigrations, migrate,
};
pub use opening::{OpenError, Opened, open_and_migrate};
pub use registry::{DuplicateKey, Registered, Registry};
pub use releases::{
    Installer, MANIFEST_NAME, RELEASES_PAGE, Release, ReleaseChannel, ReleaseError, Target, Version,
};
pub use reminders::{Reminder, ReminderError, ReminderShows, ReminderTopic, Reminders};
pub use secrets::{
    Build, Environment, Secret, SecretStore, SecretStoreError, process_environment,
    secret_store_for,
};
pub use single_instance::{Claim, Instance, claim_instance};
pub use single_row::{load as load_single_row, save as save_single_row};
pub use stored_row::{StoredRow, StoredValueError};
pub use stored_time::{read_stored, stored};
pub use system_secrets::SystemSecretStore;
pub use updates::{
    Finish, Installation, UpdateError, UpdateSettings, Updater, load_update_settings,
    run_installer_after_exit, save_update_settings,
};
pub use window_size::{WindowSize, load_window_size, save_window_size};
pub use work_context::{load_work_context, save_work_context};

/// This module's own tables.
pub const MIGRATIONS: ModuleMigrations = ModuleMigrations {
    module: "platform",
    migrations: &[
        appearance::CREATE_APPEARANCE,
        flags::CREATE_FLAG_CHANGES,
        reminders::CREATE_REMINDER_DISMISSALS,
        backups::CREATE_BACKUP_SETTINGS,
        updates::CREATE_UPDATE_SETTINGS,
        merging::CREATE_MERGES,
        work_context::CREATE_WORK_CONTEXT,
        window_size::CREATE_WINDOW_SIZE,
        appearance::ADD_TEXT_SIZE,
        backups::CREATE_PAST_BACKUP_FOLDERS,
    ],
};

/// How this module's tables come together in a Merge Import (ADR 0032).
pub const MERGE: ModuleMerge = ModuleMerge {
    module: "platform",
    tables: &[
        TableMerge::new("platform_appearance", "Aparência", RecognisedBy::SingleRow),
        TableMerge::new("platform_flag_changes", "Mudança de flag", RecognisedBy::Id)
            .label(&["flag"]),
        TableMerge::new(
            "platform_reminder_dismissals",
            "Lembrete dispensado",
            RecognisedBy::Id,
        )
        .label(&["reminder"]),
        // The Backup folder is a path on this machine's disk.
        TableMerge::new(
            "platform_backup_settings",
            "Opções de Backup",
            RecognisedBy::ThisMachine,
        ),
        TableMerge::new(
            "platform_past_backup_folders",
            "Pasta de Backup anterior",
            RecognisedBy::ThisMachine,
        ),
        TableMerge::new(
            "platform_update_settings",
            "Opções de atualização",
            RecognisedBy::SingleRow,
        ),
        // The merges this machine applied, with their reports.
        TableMerge::new("platform_merges", "Mesclagem", RecognisedBy::ThisMachine),
        // What the owner is working on at this computer right now.
        TableMerge::new(
            "platform_work_context",
            "Contexto de trabalho",
            RecognisedBy::ThisMachine,
        ),
        // It fits this machine's screen.
        TableMerge::new(
            "platform_window_size",
            "Tamanho da janela",
            RecognisedBy::ThisMachine,
        ),
    ],
};
