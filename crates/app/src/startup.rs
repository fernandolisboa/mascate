#[cfg(test)]
pub mod sample_database;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::executor::block_on;
use mascate_affiliate::Affiliate;
use mascate_catalog::Catalog;
use mascate_commerce::{
    ChannelRanking, Listings, Orders, Pricing, Promotions, PurchaseOrders, Repricing, StockMirror,
};
use mascate_finance::{SalesVolume, Taxes};
use mascate_inventory::Inventory;
use mascate_kernel::{SalesChannelKind, SystemClock, UuidV7Generator};
use mascate_marketing::{
    AdCampaigns, ListingCopy, ListingQuality, OfferPosts, ProductAds, PromoterProfiles,
    PromotionChannels, PromotionSpends, Questions, ReplyTemplates, Reputation, RequestWriting,
    SalesEvents,
};
use mascate_platform::{
    Appearance, AppliedMerge, BackupSettings, Backups, Database, Flag, Flags, Installation,
    MergeImport, ModuleMerge, ModuleMigrations, OpenError, Opened, Registry, ReleaseChannel,
    Reminder, Reminders, UpdateSettings, Updater, Version, WindowSize, apply_staged_restore,
    default_backup_folder, default_database_path, default_owner_folder, load_appearance,
    load_update_settings, load_window_size, load_work_context, open_and_migrate,
    undo_applied_restore,
};

use crate::failures;
use crate::work_context::WorkContext;

/// Every module's migrations, in dependency order. Modules add theirs here.
pub const MODULE_MIGRATIONS: &[ModuleMigrations] = &[
    mascate_platform::MIGRATIONS,
    mascate_catalog::MIGRATIONS,
    mascate_inventory::MIGRATIONS,
    mascate_commerce::MIGRATIONS,
    mascate_marketing::MIGRATIONS,
    mascate_finance::MIGRATIONS,
    mascate_affiliate::MIGRATIONS,
];

/// How every module's tables come together in a Merge Import (ADR 0032).
/// Modules add theirs here, next to their migrations.
pub const MODULE_MERGES: &[ModuleMerge] = &[
    mascate_platform::MERGE,
    mascate_catalog::MERGE,
    mascate_inventory::MERGE,
    mascate_commerce::MERGE,
    mascate_marketing::MERGE,
    mascate_finance::MERGE,
    mascate_affiliate::MERGE,
];

/// Every module's flags, in the order the settings screen lists them.
const MODULE_FLAGS: &[&[Flag]] = &[
    mascate_marketing::FLAGS,
    mascate_affiliate::FLAGS,
    mascate_commerce::FLAGS,
    mascate_integrations::FLAGS,
];

/// Every module's Reminders, in the order the home screen shows them.
const MODULE_REMINDERS: &[&[Reminder]] = &[
    mascate_finance::REMINDERS,
    mascate_commerce::REMINDERS,
    mascate_affiliate::REMINDERS,
    mascate_marketing::REMINDERS,
    mascate_integrations::REMINDERS,
];

/// The ready database and what is read from it before the first window, or
/// why the database is not ready.
pub type Outcome = Result<Started, Problem>;

#[derive(Clone)]
pub struct Started {
    pub database: Arc<Database>,
    pub appearance: Appearance,
    pub work_context: WorkContext,
    pub window_size: Option<WindowSize>,
    pub flags: Arc<Flags>,
    pub reminders: Arc<Reminders>,
    pub backups: Arc<Backups>,
    pub merge_import: Arc<MergeImport>,
    pub catalog: Arc<Catalog>,
    pub inventory: Arc<Inventory>,
    pub purchase_orders: Arc<PurchaseOrders>,
    pub listings: Arc<Listings>,
    pub pricing: Arc<Pricing>,
    pub stock_mirror: Arc<StockMirror>,
    pub channel_ranking: Arc<ChannelRanking>,
    pub orders: Arc<Orders>,
    pub promotions: Arc<Promotions>,
    pub repricing: Arc<Repricing>,
    pub quality: Arc<ListingQuality>,
    pub listing_copy: Arc<ListingCopy>,
    pub questions: Arc<Questions>,
    pub reputation: Arc<Reputation>,
    pub product_ads: Arc<ProductAds>,
    pub ad_campaigns: Arc<AdCampaigns>,
    pub reply_templates: Arc<ReplyTemplates>,
    pub promotion_channels: Arc<PromotionChannels>,
    pub promotion_spends: Arc<PromotionSpends>,
    pub promoter_profiles: Arc<PromoterProfiles>,
    pub request_writing: Arc<RequestWriting>,
    pub offer_posts: Arc<OfferPosts>,
    pub sales_events: Arc<SalesEvents>,
    pub taxes: Arc<Taxes>,
    pub sales_volume: Arc<SalesVolume>,
    pub affiliate: Arc<Affiliate>,
    pub backup_settings: BackupSettings,
    pub update_settings: UpdateSettings,
    /// What became of a restore staged before the restart, if one was.
    pub restore: Option<Result<(), String>>,
    /// The Merge Import applied before the restart, which the app opens on.
    pub merged: Option<AppliedMerge>,
}

/// Why the database is not ready, for the home screen.
#[derive(Debug, Clone)]
pub struct Problem {
    pub message: String,
    /// The database file, when known: a restore can still replace it.
    pub database_path: Option<PathBuf>,
    /// This version could not migrate the database, which is back as it was
    /// (or, if not, its Backup is named in the message).
    pub failed_to_migrate: bool,
}

impl Problem {
    fn new(message: impl Into<String>, database_path: Option<&Path>) -> Self {
        Self {
            message: message.into(),
            database_path: database_path.map(Path::to_path_buf),
            failed_to_migrate: false,
        }
    }
}

/// Every risky migration this app brings, as JSON for the update manifest
/// the release workflow publishes (ADR 0010).
pub fn risky_migrations_json() -> String {
    let listed: Vec<String> = MODULE_MIGRATIONS
        .iter()
        .flat_map(ModuleMigrations::risky)
        .map(|risky| {
            format!(
                r#"{{"module": {:?}, "version": {}}}"#,
                risky.module, risky.version
            )
        })
        .collect();
    format!("[{}]", listed.join(", "))
}

/// This app's version, as its Releases are tagged.
pub fn this_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the app version is major.minor.patch")
}

/// What finds and installs newer versions of this copy of the app; `None`
/// when the OS reports no data folder to keep downloads in.
pub fn updater() -> Option<Updater> {
    Some(updater_in(default_database_path()?.parent()?))
}

/// [`updater`], with its downloads under `data`.
pub fn updater_in(data: &Path) -> Updater {
    let installation = Installation::detect();
    Updater::new(
        ReleaseChannel::github(
            &format!("Mascate/{}", env!("CARGO_PKG_VERSION")),
            installation.target(),
        ),
        this_version(),
        installation,
        data.join("updates"),
        MODULE_MIGRATIONS,
    )
}

/// Swaps in a staged restore, creates the database on first run, brings its
/// schema up to date (a restored file from an older version included) with
/// a Backup first, and reads the saved appearance and Work Context, before
/// any window opens so the first frame is already in the owner's theme,
/// layout and context.
pub fn prepare() -> Outcome {
    let path = default_database_path()
        .ok_or_else(|| Problem::new("Não encontrei a pasta de dados do usuário.", None))?;
    let backups = default_backup_folder()
        .or_else(|| path.parent().map(|data| data.join("backups")))
        .ok_or_else(|| Problem::new("Não encontrei uma pasta para os Backups.", Some(&path)))?;
    let product_files = default_owner_folder("produtos")
        .or_else(|| path.parent().map(|data| data.join("produtos")))
        .ok_or_else(|| {
            Problem::new(
                "Não encontrei uma pasta para os arquivos dos produtos.",
                Some(&path),
            )
        })?;
    prepare_in(path, backups, product_files)
}

/// [`prepare`], with the database, the Backups and the Products' files
/// where they are told to be.
pub fn prepare_in(path: PathBuf, backup_folder: PathBuf, product_files: PathBuf) -> Outcome {
    let mut restore = match apply_staged_restore(&path) {
        Ok(true) => Some(Ok(())),
        Ok(false) => None,
        // The swap puts the current database back when it fails.
        Err(error) => Some(Err(failures::technical(
            "Não consegui restaurar o Backup escolhido; o banco continua o de antes",
            &error,
        ))),
    };
    block_on(async {
        let opened = match open(&path, &backup_folder).await {
            Err(error) if matches!(restore, Some(Ok(()))) => {
                undo_applied_restore(&path).map_err(|undo| {
                    failures::note("the restored file did not open", &error);
                    Problem::new(
                        failures::technical(
                            "O arquivo restaurado não abriu, e não consegui pôr o banco de \
                             antes de volta",
                            undo,
                        ),
                        Some(&path),
                    )
                })?;
                failures::note("the restored file did not open", &error);
                restore = Some(Err(
                    "O arquivo restaurado não abriu nesta versão do app, então o banco de antes \
                     voltou. Escolha outro Backup para restaurar."
                        .into(),
                ));
                open(&path, &backup_folder).await
            }
            opened => opened,
        }
        .map_err(|error| not_opened(error, &path))?;
        let database = opened.database;
        let ready = async {
            let appearance = load_appearance(&database).await.unwrap_or_else(|error| {
                // A look that cannot be read is no reason to give up the database.
                mascate_platform::log_error!("could not read the saved appearance: {error}");
                Appearance::default()
            });
            let work_context = load_work_context(&database).await.unwrap_or_else(|error| {
                // Nor is a context that cannot be read: the app opens in All.
                mascate_platform::log_error!("could not read the saved Work Context: {error}");
                None
            });
            let work_context = WorkContext::from_code_or_default(work_context.as_deref());
            let window_size = load_window_size(&database).await.unwrap_or_else(|error| {
                // Nor is a size: the window opens at the first one.
                mascate_platform::log_error!("could not read the saved window size: {error}");
                None
            });
            let flags = Flags::new(
                database.clone(),
                Registry::new(MODULE_FLAGS)?,
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let reminders = Reminders::new(
                database.clone(),
                Registry::new(MODULE_REMINDERS)?,
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let backups = Backups::new(
                database.clone(),
                MODULE_MIGRATIONS,
                backup_folder,
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let merge_import = MergeImport::new(
                database.clone(),
                MODULE_MIGRATIONS,
                MODULE_MERGES,
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let catalog = Catalog::new(
                database.clone(),
                product_files,
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let inventory = Arc::new(Inventory::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            ));
            let purchase_orders = PurchaseOrders::new(
                database.clone(),
                inventory.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let listings = Listings::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let pricing = Pricing::new(
                database.clone(),
                inventory.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let stock_mirror = StockMirror::new(
                database.clone(),
                inventory.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let channel_ranking = ChannelRanking::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let orders = Orders::new(
                database.clone(),
                inventory.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let promotions = Promotions::new(
                database.clone(),
                inventory.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let repricing = Repricing::new(
                database.clone(),
                inventory.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let quality = ListingQuality::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let listing_copy = ListingCopy::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let questions = Questions::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let reputation = Reputation::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let product_ads = ProductAds::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let ad_campaigns = AdCampaigns::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
                SalesChannelKind::MercadoLivre,
            );
            let reply_templates = ReplyTemplates::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let promotion_channels = PromotionChannels::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let promotion_spends = PromotionSpends::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let request_writing = RequestWriting::new(database.clone(), Arc::new(SystemClock));
            let promoter_profiles = PromoterProfiles::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let offer_posts = OfferPosts::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            offer_posts.settle_interrupted().await?;
            let sales_events = SalesEvents::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            sales_events.record_defaults().await?;
            let taxes = Taxes::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let sales_volume = SalesVolume::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let affiliate = Affiliate::new(
                database.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            );
            let backup_settings = backups.settings().await?;
            let update_settings = load_update_settings(&database).await?;
            let merged = merge_import.open_unopened().await.unwrap_or_else(|error| {
                // A report that cannot be read is no reason to give up the database.
                mascate_platform::log_error!("could not read the last Merge Import: {error}");
                None
            });
            Ok::<_, Box<dyn std::error::Error>>(Started {
                database: database.clone(),
                appearance,
                work_context,
                window_size,
                flags: Arc::new(flags),
                reminders: Arc::new(reminders),
                backups: Arc::new(backups),
                merge_import: Arc::new(merge_import),
                catalog: Arc::new(catalog),
                inventory,
                purchase_orders: Arc::new(purchase_orders),
                listings: Arc::new(listings),
                pricing: Arc::new(pricing),
                stock_mirror: Arc::new(stock_mirror),
                channel_ranking: Arc::new(channel_ranking),
                orders: Arc::new(orders),
                promotions: Arc::new(promotions),
                repricing: Arc::new(repricing),
                quality: Arc::new(quality),
                listing_copy: Arc::new(listing_copy),
                questions: Arc::new(questions),
                reputation: Arc::new(reputation),
                product_ads: Arc::new(product_ads),
                ad_campaigns: Arc::new(ad_campaigns),
                reply_templates: Arc::new(reply_templates),
                promotion_channels: Arc::new(promotion_channels),
                promotion_spends: Arc::new(promotion_spends),
                promoter_profiles: Arc::new(promoter_profiles),
                request_writing: Arc::new(request_writing),
                offer_posts: Arc::new(offer_posts),
                sales_events: Arc::new(sales_events),
                taxes: Arc::new(taxes),
                sales_volume: Arc::new(sales_volume),
                affiliate: Arc::new(affiliate),
                backup_settings,
                update_settings,
                restore,
                merged,
            })
        };
        ready.await.map_err(|error| {
            Problem::new(
                failures::technical(
                    &format!("Não consegui preparar o banco em {}", path.display()),
                    error,
                ),
                Some(&path),
            )
        })
    })
}

async fn open(path: &Path, backup_folder: &Path) -> Result<Opened, OpenError> {
    open_and_migrate(
        path,
        MODULE_MIGRATIONS,
        backup_folder.to_path_buf(),
        Arc::new(SystemClock),
        Arc::new(UuidV7Generator),
    )
    .await
}

fn not_opened(error: OpenError, path: &Path) -> Problem {
    let failed_to_migrate = matches!(
        error,
        OpenError::PutBack { .. } | OpenError::NotPutBack { .. }
    );
    let message = match error {
        OpenError::PutBack { error, backup } => {
            failures::note("could not migrate the database", error);
            format!(
                "Esta versão não conseguiu migrar o banco, que voltou exatamente como estava, a \
                 partir do Backup {}. O detalhe técnico está no registro de erros.",
                backup.path.display()
            )
        }
        OpenError::NotPutBack {
            error,
            backup,
            put_back,
        } => {
            failures::note("could not migrate the database", error);
            failures::note("could not put the Backup back", put_back);
            format!(
                "Esta versão não conseguiu migrar o banco nem pôr de volta o Backup feito \
                 antes. Restaure {} em Configurações › Backup.",
                backup.path.display()
            )
        }
        OpenError::NoBackupBeforeMigrating(error) => failures::technical(
            "Não consegui fazer o Backup antes de migrar o banco, então não mexi nele. Confira a pasta de Backups",
            &error,
        ),
        error => failures::technical(
            &format!("Não consegui preparar o banco em {}", path.display()),
            error,
        ),
    };
    Problem {
        message,
        database_path: Some(path.to_path_buf()),
        failed_to_migrate,
    }
}
