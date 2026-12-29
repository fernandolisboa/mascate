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
    let data = default_database_path()?.parent()?.to_path_buf();
    let installation = Installation::detect();
    Some(Updater::new(
        ReleaseChannel::github(
            &format!("Mascate/{}", env!("CARGO_PKG_VERSION")),
            installation.target(),
        ),
        this_version(),
        installation,
        data.join("updates"),
        MODULE_MIGRATIONS,
    ))
}

/// Swaps in a staged restore, creates the database on first run, brings its
/// schema up to date (a restored file from an older version included) with
/// a Backup first, and reads the saved appearance and Work Context, before
/// any window opens so the first frame is already in the owner's theme,
/// layout and context.
pub fn prepare() -> Outcome {
    let path = default_database_path()
        .ok_or_else(|| Problem::new("Não encontrei a pasta de dados do usuário.", None))?;
    let mut restore = match apply_staged_restore(&path) {
        Ok(true) => Some(Ok(())),
        Ok(false) => None,
        // The swap puts the current database back when it fails.
        Err(error) => Some(Err(failures::technical(
            "Não consegui restaurar o Backup escolhido; o banco continua o de antes",
            &error,
        ))),
    };
    let backup_folder = default_backup_folder()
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

#[cfg(test)]
mod tests {
    use mascate_affiliate::{
        AffiliatePlatform, Affiliation, CommissionFilter, CommissionStatus, DayClicks,
        FoundProspect, LinkShortener, LinkTagger, MERCADO_LIVRE_SHORT_LINK, ManualCommission,
        ManualPayout, NewAffiliateLink, NewProgram, NewRequirement, Practice, ProductFormat,
        Promotion, PromotionRules, RequestStatus, RequestTexts, RequirementKind, Shortened,
        SignalKind, SignalOrigin, Signals, Standing, Support, TagRefusal, prospect_key_of,
    };
    use mascate_catalog::{
        DemandCategory, DiscoverySettings, FoundOffer, FoundShop, MascateCategoryDraft,
        NewSupplierOffer, OpportunityFilter, ProductSource,
    };
    use mascate_commerce::{
        Buyer, ChannelCategory, ChannelListing, ChannelOffer, ChannelOrder, ChannelOrderLine,
        ChannelOrders, ChannelPromotion, ChannelPromotions, ChannelStock, FeeBasis, Listing,
        ListingAvailability, ListingStatus, NewPurchaseLine, NewPurchaseOrder, OfferToJoin,
        OnOrderTerms, OnSalesChannel, OrderStatus, PriceChangeReason, PromotionKind, PromotionPlan,
        PromotionStatus, PurchaseOrderStatus, Receiving, SaleFee, SalesChannel, Shipment,
        ShipmentStatus,
    };
    use mascate_integrations::Connections;
    use mascate_inventory::{HOME_LOCATION, LowStock, StockAdjustment};
    use mascate_kernel::{
        ChannelSpend, Clock, Currency, ListingType, Money, Percentage, PlatformError, RecordId,
        Roas, SalesChannelKind, Timestamp,
    };
    use mascate_marketing::{
        AdGroupKind, AdMetrics, AdStatus, Audience, CampaignLink, CampaignStatus, CampaignStrategy,
        ChannelAd, ChannelAdGroup, ChannelAds, ChannelCampaign, ChannelFacts, ChannelKind,
        ChannelQuality, ChannelQuestion, ChannelQuestions, ChannelReputation, ChannelReview,
        CopySettings, DEFAULT_MAXIMUM_DAILY_BUDGET, DateRule, ListedItem, ListingReviews,
        MetricReading, NewPromotionChannel, NewPromotionSpend, NewReplyTemplate, NewSalesEvent,
        OfferFacts, OfferPrice, PinterestBoard, PostStatus, PostTime, ProfileAbout, QualityLevel,
        QualitySource, QuestionStatus, Rating, ReportedSpend, ReputationColor, ReputationSource,
        Score, SpendReport, default_posting_times,
    };
    use mascate_platform::testing::MemorySecretStore;
    use mascate_platform::{
        FollowUp, LayoutId, Side, TextSize, UiTheme, UiThemePreference, save_appearance,
        save_work_context,
    };

    use super::*;

    const SAMPLE_SKU: &str = "EXEMPLO-001";
    const SAMPLE_ORDERED: u32 = 3;
    const SAMPLE_RECEIVED: u32 = 2;
    const SAMPLE_LOST: u32 = 1;
    const SAMPLE_REORDER_POINT: u32 = 5;
    const SAMPLE_TAX_PERCENT: u32 = 6;
    const SAMPLE_OTHER_TAX_PERCENT: u32 = 7;
    const SAMPLE_MERGED_SUPPLIER: &str = "Loja do outro computador";

    fn sample_discovery_settings() -> DiscoverySettings {
        DiscoverySettings {
            listing_type: ListingType::Premium,
            estimated_fee: Percentage::new(17.into()).unwrap(),
            estimated_shipping: Money::new(25.into(), Currency::Brl),
        }
    }

    fn sample_listing() -> ChannelListing {
        ChannelListing {
            id: "MLB4100000001".into(),
            variation: None,
            title: "Produto de exemplo".into(),
            price: Money::new(59.into(), Currency::Brl),
            available_quantity: 1,
            status: ListingStatus::Paused,
            link: Some("https://produto.mercadolivre.com.br/MLB-4100000001-exemplo-_JM".into()),
            listing_type: Some(ListingType::Classic),
            category: Some("MLB1000".into()),
            seller_sku: Some(SAMPLE_SKU.into()),
        }
    }

    /// What 0.5.0 saves: the sample Product listed on Shopee too, its price
    /// then lowered by the owner.
    fn sample_shopee_listing() -> ChannelListing {
        ChannelListing {
            id: "22000000001".into(),
            variation: None,
            title: "Produto de exemplo".into(),
            price: Money::new(64.into(), Currency::Brl),
            available_quantity: 0,
            status: ListingStatus::Paused,
            link: Some("https://shopee.com.br/product/1/22000000001".into()),
            listing_type: None,
            category: Some("100001".into()),
            seller_sku: Some(SAMPLE_SKU.into()),
        }
    }

    fn sample_shopee_price() -> Money {
        Money::new(62.into(), Currency::Brl)
    }

    /// A Sales Channel with its sample listing only.
    #[derive(Clone, Copy)]
    enum SampleChannel {
        MercadoLivre,
        Shopee,
    }

    impl SampleChannel {
        fn listing(self) -> ChannelListing {
            match self {
                SampleChannel::MercadoLivre => sample_listing(),
                SampleChannel::Shopee => sample_shopee_listing(),
            }
        }
    }

    impl OnSalesChannel for SampleChannel {
        fn sales_channel(&self) -> SalesChannelKind {
            match self {
                SampleChannel::MercadoLivre => SalesChannelKind::MercadoLivre,
                SampleChannel::Shopee => SalesChannelKind::Shopee,
            }
        }
    }

    impl SalesChannel for SampleChannel {
        fn listing_ids(&self) -> Result<Vec<String>, PlatformError> {
            Ok(vec![self.listing().id])
        }

        fn listings(&self, _: &[String]) -> Result<Vec<ChannelListing>, PlatformError> {
            Ok(vec![self.listing()])
        }

        fn sale_fee(&self, _: &FeeBasis, _: Money) -> Result<SaleFee, PlatformError> {
            Err(PlatformError::NotFound)
        }

        fn set_price(&self, _: &str, _: Money) -> Result<(), PlatformError> {
            Ok(())
        }

        fn set_stock(&self, _: &str, _: &[ChannelStock]) -> Result<(), PlatformError> {
            Err(PlatformError::NotFound)
        }

        fn pause(&self, _: &str) -> Result<(), PlatformError> {
            Err(PlatformError::NotFound)
        }

        fn activate(&self, _: &str) -> Result<(), PlatformError> {
            Err(PlatformError::NotFound)
        }

        fn category(&self, id: &str) -> Result<ChannelCategory, PlatformError> {
            Ok(ChannelCategory {
                id: id.into(),
                name: "Categoria de exemplo".into(),
            })
        }
    }

    impl ListingAvailability for SampleChannel {
        fn set_availability(&self, _: &str, _: Option<u32>) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    /// What 0.7.0 saves: the sample listing on Mercado Livre sold on order.
    fn sample_on_order_terms() -> OnOrderTerms {
        OnOrderTerms {
            availability_days: 15,
            accepted_orders: 2,
        }
    }

    /// More than the sample's stock on hand, so the sale waits for a
    /// purchase.
    const SAMPLE_SOLD_ON_ORDER: u32 = 2;

    /// What 0.7.0 saves: a sale on the On-Order Listing made at `at`.
    fn sample_order(at: Timestamp) -> ChannelOrder {
        let unit_price = sample_listing().price;
        let total = unit_price.times(SAMPLE_SOLD_ON_ORDER.into());
        ChannelOrder {
            id: "2000000000001".into(),
            pack: None,
            status: OrderStatus::Paid,
            ordered_at: at,
            updated_at: at,
            lines: vec![ChannelOrderLine {
                item: sample_listing().id,
                variation: None,
                title: sample_listing().title,
                variation_name: None,
                quantity: SAMPLE_SOLD_ON_ORDER,
                unit_price,
                sale_fee: None,
                listing_type: sample_listing().listing_type,
            }],
            total,
            paid: Some(total),
            shipping_paid: None,
            refunded: None,
            buyer: Some(Buyer {
                nickname: Some("COMPRADOR.EXEMPLO".into()),
                receiver: None,
            }),
            shipment: Some(Shipment {
                id: "42000000001".into(),
                status: ShipmentStatus::ReadyToShip,
                dispatch_by: Some(at + chrono::TimeDelta::days(16)),
                seller_cost: None,
            }),
            returns: Vec::new(),
        }
    }

    /// Mercado Livre's Orders, as many as given.
    struct SampleOrders(Vec<ChannelOrder>);

    impl OnSalesChannel for SampleOrders {
        fn sales_channel(&self) -> SalesChannelKind {
            SalesChannelKind::MercadoLivre
        }
    }

    impl ChannelOrders for SampleOrders {
        fn orders_changed_since(&self, _: Timestamp) -> Result<Vec<ChannelOrder>, PlatformError> {
            Ok(self.0.clone())
        }
    }

    fn sample_quality() -> ChannelQuality {
        ChannelQuality {
            score: Some(Score {
                points: 48,
                level: QualityLevel::Basic,
            }),
            pending: Vec::new(),
        }
    }

    /// Rates every listing like the sample, on Mercado Livre.
    struct SampleQuality;

    impl QualitySource for SampleQuality {
        fn rated_channel(&self) -> SalesChannelKind {
            SalesChannelKind::MercadoLivre
        }

        fn quality(&self, _: &str) -> Result<Option<ChannelQuality>, PlatformError> {
            Ok(Some(sample_quality()))
        }

        fn visits(&self, _: &str, _: u32) -> Result<Option<u32>, PlatformError> {
            Ok(Some(7))
        }
    }

    fn sample_question() -> ChannelQuestion {
        ChannelQuestion {
            id: "13001000001".into(),
            listing: sample_listing().id,
            text: "Funciona com iPhone?".into(),
            status: QuestionStatus::Unanswered,
            asked_at: chrono::DateTime::parse_from_rfc3339("2026-10-04T08:15:02-03:00")
                .unwrap()
                .with_timezone(&chrono::Utc),
            answer: None,
        }
    }

    /// One buyer waiting for an answer.
    struct SampleQuestions;

    impl ChannelQuestions for SampleQuestions {
        fn unanswered(&self) -> Result<Vec<ChannelQuestion>, PlatformError> {
            Ok(vec![sample_question()])
        }

        fn question(&self, _: &str) -> Result<Option<ChannelQuestion>, PlatformError> {
            Ok(Some(sample_question()))
        }

        fn answer(&self, _: &str, _: &str) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    fn sample_reputation() -> ChannelReputation {
        ChannelReputation {
            color: Some(ReputationColor::Yellow),
            real_color: None,
            protected_until: None,
            period_days: Some(60),
            sales: 12,
            transactions: 12,
            claims: MetricReading::NONE,
            cancellations: MetricReading::NONE,
            delayed_handling: MetricReading::NONE,
        }
    }

    /// A yellow seller with one low Review on every listing.
    struct SampleReputation;

    impl ReputationSource for SampleReputation {
        fn reputation(&self) -> Result<ChannelReputation, PlatformError> {
            Ok(sample_reputation())
        }

        fn reviews(&self, _: &str) -> Result<ListingReviews, PlatformError> {
            Ok(ListingReviews {
                stars: [0, 1, 0, 0, 2],
                low: vec![ChannelReview {
                    id: "52001000002".into(),
                    rating: 2,
                    title: "Parou de carregar".into(),
                    text: String::new(),
                    at: sample_question().asked_at,
                }],
            })
        }
    }

    /// The sample campaign: R$ 10,00 a day for profitability at 4x.
    fn sample_campaign() -> ChannelCampaign {
        ChannelCampaign {
            budget: Some(Money::new(10.into(), Currency::Brl)),
            strategy: Some(CampaignStrategy::Profitability),
            target: Roas::new(4.into()),
            ..ChannelCampaign::named("1", "Campanha de exemplo", CampaignStatus::Active)
        }
    }

    /// One campaign advertising the sample listing, R$ 2,50 a day.
    struct SampleAds;

    impl ChannelAds for SampleAds {
        fn advertised_channel(&self) -> SalesChannelKind {
            SalesChannelKind::MercadoLivre
        }

        fn account(&self) -> Result<Option<String>, PlatformError> {
            Ok(Some("1".into()))
        }

        fn campaigns(&self, _: &str) -> Result<Vec<ChannelCampaign>, PlatformError> {
            Ok(vec![sample_campaign()])
        }

        fn ads_on(&self, _: &str, _: chrono::NaiveDate) -> Result<Vec<ChannelAd>, PlatformError> {
            Ok(vec![ChannelAd {
                listing: sample_listing().id,
                campaign: Some("1".into()),
                metrics: AdMetrics {
                    cost: Money::new(rust_decimal::Decimal::new(250, 2), Currency::Brl),
                    ..AdMetrics::zero(Currency::Brl)
                },
            }])
        }

        fn ad_groups(&self, _: &str) -> Result<Vec<ChannelAdGroup>, PlatformError> {
            Ok(vec![sample_ad_group()])
        }
    }

    /// What 0.6.0 saves: the sample listing's Ad Group in the sample
    /// campaign.
    fn sample_ad_group() -> ChannelAdGroup {
        ChannelAdGroup {
            id: "1".into(),
            kind: AdGroupKind::Item,
            title: None,
            listings: vec![sample_listing().id],
            campaign: Some("1".into()),
            status: AdStatus::Active,
        }
    }

    /// What 0.6.0 saves: a Maximum Daily Budget below the default.
    fn sample_maximum_daily_budget() -> Money {
        Money::new(30.into(), Currency::Brl)
    }

    /// The sample listing with a price discount, and nothing else.
    struct SamplePromotions;

    impl OnSalesChannel for SamplePromotions {
        fn sales_channel(&self) -> SalesChannelKind {
            SalesChannelKind::MercadoLivre
        }
    }

    impl ChannelPromotions for SamplePromotions {
        fn promotions(&self) -> Result<Vec<ChannelPromotion>, PlatformError> {
            Ok(Vec::new())
        }

        fn offers(&self, listing: &str) -> Result<Vec<ChannelOffer>, PlatformError> {
            Ok(vec![ChannelOffer {
                listing: listing.into(),
                kind: PromotionKind::PriceDiscount,
                promotion: None,
                name: "Desconto".into(),
                status: PromotionStatus::Started,
                price: Some(Money::new(55.into(), Currency::Brl)),
                starts: None,
                ends: None,
            }])
        }

        fn create(&self, _: &PromotionPlan) -> Result<ChannelPromotion, PlatformError> {
            Err(PlatformError::NotFound)
        }

        fn change(&self, _: &str, _: &PromotionPlan) -> Result<(), PlatformError> {
            Err(PlatformError::NotFound)
        }

        fn end(&self, _: &str, _: PromotionKind) -> Result<(), PlatformError> {
            Err(PlatformError::NotFound)
        }

        fn join(&self, _: &str, _: &OfferToJoin) -> Result<(), PlatformError> {
            Err(PlatformError::NotFound)
        }

        fn leave(&self, _: &str, _: PromotionKind, _: Option<&str>) -> Result<(), PlatformError> {
            Err(PlatformError::NotFound)
        }
    }

    fn sample_commission() -> ManualCommission {
        ManualCommission {
            platform: AffiliatePlatform::MercadoLivre,
            program: String::new(),
            product: "Produto de exemplo".into(),
            sold_at: chrono::DateTime::parse_from_rfc3339("2026-10-01T10:00:00-03:00")
                .unwrap()
                .with_timezone(&chrono::Utc),
            amount: Money::new(rust_decimal::Decimal::new(1240, 2), Currency::Brl),
            status: CommissionStatus::Approved,
        }
    }

    /// Spelled out, so a change to Mercado Livre's defaults never changes
    /// what the samples stored.
    fn sample_rules() -> PromotionRules {
        let mut rules = PromotionRules::all(Standing::Unknown)
            .with(Practice::PaidSearch, Standing::Forbidden)
            .with(Practice::BoostedPosts, Standing::Allowed);
        rules.brand_keywords = vec!["mercado livre".into()];
        rules
    }

    /// What 0.6.0 saves: a Program added before its first sale.
    fn sample_added_program() -> NewProgram {
        NewProgram {
            platform: AffiliatePlatform::Kiwify,
            name: "Curso guardado".into(),
            product: "Curso guardado".into(),
        }
    }

    /// What 0.10.0 saves: the owner's Promoter Profile.
    fn sample_profile() -> ProfileAbout {
        ProfileAbout {
            introduction: "Divulgo o que uso em casa.".into(),
            niches: vec!["culinária".into(), "casa".into()],
            experience: "Dois anos como afiliado.".into(),
            results: "120 vendas na Hotmart.".into(),
        }
    }

    /// What 0.10.0 saves: what the profile says of the sample's channel.
    fn sample_channel_facts() -> ChannelFacts {
        ChannelFacts {
            address: "https://t.me/exemplo".into(),
            audience: Some(Audience {
                size: 5_200,
                checked_on: september(30),
            }),
            posts: "Achados de cozinha".into(),
        }
    }

    /// What 0.8.0 saves: a Hotmart product as the public vitrine shows it.
    fn sample_vitrine_prospect() -> FoundProspect {
        FoundProspect {
            platform: AffiliatePlatform::Hotmart,
            key: "4321".into(),
            name: "Fotografia com o celular".into(),
            signals: Signals {
                rating: Some(rust_decimal::Decimal::new(47, 1)),
                reviews: Some(120),
                students: Some(3400),
                launched: chrono::NaiveDate::from_ymd_opt(2026, 9, 15),
                product_page: Some(
                    "https://hotmart.com/pt-br/marketplace/produtos/fotografia-com-o-celular/X1234"
                        .into(),
                ),
                ..Signals::default()
            },
        }
    }

    /// What 0.8.0 saves: what the logged-in market adds to the vitrine's
    /// Hotmart product.
    fn sample_market_signals() -> Signals {
        Signals {
            commission: Some(Money::new(
                rust_decimal::Decimal::new(4850, 2),
                Currency::Brl,
            )),
            temperature: Some(35),
            affiliation: Some(Affiliation::Immediate),
            affiliation_page: Some(
                "https://app.hotmart.com/market/details?productUcode=abc-123".into(),
            ),
            ..Signals::default()
        }
    }

    /// What 0.8.0 saves: the signal the owner typed on the Hotmart product.
    const SAMPLE_TYPED_SUPPORT: Support = Support::Good;

    const SAMPLE_REQUEST_MESSAGE: &str = "Olá! Divulgo receitas e quero divulgar o seu kit.";
    const SAMPLE_REQUEST_PLAN: &str = "- Receitas nos Reels com o kit";
    const SAMPLE_REQUIREMENT: &str = "Perfil ativo no Instagram";

    /// What 0.8.0 saves: a Monetizze product read from its market, which
    /// the owner chose to promote.
    fn sample_chosen_prospect() -> FoundProspect {
        FoundProspect {
            platform: AffiliatePlatform::Monetizze,
            key: "98765".into(),
            name: "Kit de temperos artesanais".into(),
            signals: Signals {
                commission_rate: Some(Percentage::new(40.into()).unwrap()),
                bars: Some(60),
                format: Some(ProductFormat::Physical),
                category: Some("Culinária".into()),
                ..Signals::default()
            },
        }
    }

    /// What 0.8.0 saves: a Kiwify product the owner pasted and dismissed.
    fn sample_dismissed_prospect() -> FoundProspect {
        FoundProspect {
            platform: AffiliatePlatform::Kiwify,
            key: prospect_key_of("https://dashboard.kiwify.com.br/marketplace/AbC123?ref=x")
                .unwrap(),
            name: "Planilha de finanças".into(),
            signals: Signals {
                commission_rate: Some(Percentage::new(10.into()).unwrap()),
                ..Signals::default()
            },
        }
    }

    const SAMPLE_DISMISSED_REASON: &str = "Comissão baixa";

    /// What 0.6.0 saves: the Work Context the owner picked.
    const SAMPLE_WORK_CONTEXT: WorkContext = WorkContext::Shopee;

    fn september(day: u32) -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 9, day).unwrap()
    }

    /// What 0.6.0 saves: a Promotion Spend the owner typed on `channel`.
    fn sample_typed_spend(channel: RecordId) -> NewPromotionSpend {
        NewPromotionSpend {
            channel,
            first_day: september(1),
            last_day: september(10),
            amount: Money::new(30.into(), Currency::Brl),
        }
    }

    const SAMPLE_SPEND_CAMPAIGN: &str = "Campanha de setembro";

    /// What 0.6.0 saves: a Google Ads report's day, its campaign linked to
    /// the channel of the typed spend.
    fn sample_reported_spend() -> ReportedSpend {
        ReportedSpend {
            report: SpendReport::GoogleAds,
            campaign: SAMPLE_SPEND_CAMPAIGN.into(),
            day: september(20),
            amount: Money::new(rust_decimal::Decimal::new(1234, 2), Currency::Brl),
        }
    }

    fn sample_channel() -> NewPromotionChannel {
        NewPromotionChannel {
            name: "Canal de exemplo".into(),
            kind: ChannelKind::TelegramChannel,
            default_tag: "exemplo".into(),
            keywords: Vec::new(),
            telegram_chat: Some("@canaldeexemplo".into()),
        }
    }

    /// What 0.5.0 saves: a Pinterest channel with its board picked.
    fn sample_pinterest_channel() -> NewPromotionChannel {
        NewPromotionChannel {
            name: "Pinterest de exemplo".into(),
            kind: ChannelKind::Pinterest,
            default_tag: "pinterest".into(),
            keywords: Vec::new(),
            telegram_chat: None,
        }
    }

    fn sample_board() -> PinterestBoard {
        PinterestBoard {
            id: "987654321012345678".into(),
            name: "Achados da semana".into(),
        }
    }

    fn sample_link(program: RecordId, channel: RecordId) -> NewAffiliateLink {
        NewAffiliateLink {
            program,
            product: "Produto de exemplo".into(),
            pasted: "https://example.com/afiliado/123".into(),
            channel,
            tag: sample_channel().default_tag,
            promotion: Promotion::default(),
        }
    }

    /// Tags the sample Program's links the way the URL taggers do.
    struct SampleTagger;

    impl LinkTagger for SampleTagger {
        fn platform(&self) -> AffiliatePlatform {
            AffiliatePlatform::MercadoLivre
        }

        fn tag(&self, link: &str, tag: &str) -> Result<String, TagRefusal> {
            Ok(format!("{link}?tag={tag}"))
        }
    }

    const SAMPLE_SHORT_LINK: &str = "https://exemplo.short.gy/exemplo1";

    /// Shortens every link to the same sample Short Link.
    struct SampleShortener;

    impl LinkShortener for SampleShortener {
        fn shorten(&self, _: &str, _: &str) -> Result<Shortened, PlatformError> {
            Ok(Shortened {
                url: SAMPLE_SHORT_LINK.into(),
                key: "lnk_exemplo".into(),
            })
        }

        /// Three clicks on the last day asked.
        fn clicks(
            &self,
            _: &str,
            days: std::ops::RangeInclusive<chrono::NaiveDate>,
        ) -> Result<Vec<DayClicks>, PlatformError> {
            Ok(vec![DayClicks {
                day: *days.end(),
                clicks: SAMPLE_CLICKS,
            }])
        }
    }

    const SAMPLE_CLICKS: u64 = 3;

    const SAMPLE_POST_TEMPLATE: &str = "{produto} por {preco}\n{link}";

    fn sample_facts(link: RecordId, tagged: &str) -> OfferFacts {
        OfferFacts {
            link_id: link,
            link: tagged.into(),
            product: "Produto de exemplo".into(),
            platform: "Mercado Livre".into(),
            price: Some(OfferPrice {
                price: Money::new(59.into(), Currency::Brl),
                before: None,
                seen_at: chrono::DateTime::parse_from_rfc3339("2026-10-13T10:00:00-03:00")
                    .unwrap()
                    .with_timezone(&chrono::Utc),
            }),
            image: None,
            price_needs_time: false,
            forbidden_contacts: Vec::new(),
        }
    }

    fn sample_posting_times() -> Vec<chrono::NaiveTime> {
        vec![
            chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
            chrono::NaiveTime::from_hms_opt(19, 30, 0).unwrap(),
        ]
    }

    /// Far enough ahead that writing the sample never finds it past.
    fn sample_scheduled_at() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2099-01-02T12:00:00-03:00")
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    fn sample_event() -> NewSalesEvent {
        NewSalesEvent {
            name: "Aniversário da loja".into(),
            rule: DateRule::Yearly { day: 8, month: 7 },
            lead_days: 10,
            notes: "Cupom de 10% no canal".into(),
        }
    }

    /// The default Sales Event the sample deletes, which never comes back.
    const SAMPLE_DELETED_EVENT: &str = "Cyber Monday";

    fn sample_payout() -> ManualPayout {
        ManualPayout {
            platform: AffiliatePlatform::MercadoLivre,
            paid_at: chrono::DateTime::parse_from_rfc3339("2026-10-10T00:00:00-03:00")
                .unwrap()
                .with_timezone(&chrono::Utc),
            amount: Money::new(rust_decimal::Decimal::new(1200, 2), Currency::Brl),
        }
    }

    fn sample_template() -> NewReplyTemplate {
        NewReplyTemplate {
            name: "Prazo de envio".into(),
            text: "O {produto} sai em até {prazo}.".into(),
        }
    }

    fn sample_category() -> DemandCategory {
        DemandCategory {
            id: "MLB1000".into(),
            name: "Eletrônicos, Áudio e Vídeo".into(),
        }
    }

    /// The Mascate Category of a sample. Samples written before #237 follow
    /// the category instead, and the migration turns it into this.
    fn sample_mascate_category() -> MascateCategoryDraft {
        MascateCategoryDraft {
            name: sample_category().name,
            channel_categories: vec![sample_category()],
            keywords: Vec::new(),
        }
    }

    /// What 0.9.0 saves: a Mascate Category that joins categories of
    /// different branches and narrows them with keywords.
    fn sample_keyword_category() -> MascateCategoryDraft {
        MascateCategoryDraft {
            name: "Café em casa".into(),
            channel_categories: vec![
                DemandCategory {
                    id: "MLB278160".into(),
                    name: "Café em grãos".into(),
                },
                DemandCategory {
                    id: "MLB264903".into(),
                    name: "Moedores de café".into(),
                },
            ],
            keywords: vec!["café".into(), "moedor manual".into()],
        }
    }

    /// What 0.9.0 saves: an offer found by Mercado Livre's own search.
    fn sample_mercado_livre_offer() -> FoundOffer {
        let price = Money::new(rust_decimal::Decimal::new(8990, 2), Currency::Brl);
        FoundOffer {
            id: "MLB33445566".into(),
            title: "Moedor de café manual".into(),
            link: "https://www.mercadolivre.com.br/p/MLB33445566".into(),
            image: None,
            shop: FoundShop {
                id: "98765432".into(),
                name: "Loja do Mercado Livre".into(),
                link: "https://perfil.mercadolivre.com.br/LOJA".into(),
                commission: None,
                rating: None,
            },
            price: Some(price),
            highest_price: Some(price),
            sales: 0,
            commission: None,
            rating: None,
        }
    }

    /// One database per published version, written by the version itself
    /// with [`write_this_versions_sample_database`].
    fn released_databases() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/released-databases")
    }

    /// Run in the release PR: `cargo test -p mascate -- --ignored
    /// write_this_versions_sample_database`, then commit the file.
    #[test]
    #[ignore = "writes the sample database of a release"]
    fn write_this_versions_sample_database() {
        let path = released_databases().join(format!("{}.db", env!("CARGO_PKG_VERSION")));
        let _ = std::fs::remove_file(&path);
        block_on(async {
            let database = open(&path, &std::env::temp_dir()).await.unwrap().database;
            let clock = Arc::new(SystemClock);
            let ids = Arc::new(UuidV7Generator);
            save_appearance(
                &database,
                clock.as_ref(),
                ids.as_ref(),
                Appearance {
                    theme: UiThemePreference::Fixed(UiTheme::BlackGold),
                    layout: LayoutId::Studio,
                    text_size: TextSize::Large,
                },
            )
            .await
            .unwrap();
            save_work_context(
                &database,
                clock.as_ref(),
                ids.as_ref(),
                SAMPLE_WORK_CONTEXT.code(),
            )
            .await
            .unwrap();
            let flags = Flags::new(
                database.clone(),
                Registry::new(MODULE_FLAGS).unwrap(),
                clock.clone(),
                ids.clone(),
            );
            let key = MODULE_FLAGS[0][0].key;
            flags
                .turn_on(flags.request_turn_on(key).unwrap().confirm("sample"))
                .await
                .unwrap();
            let reminders = Reminders::new(
                database.clone(),
                Registry::new(MODULE_REMINDERS).unwrap(),
                clock.clone(),
                ids.clone(),
            );
            reminders.dismiss(MODULE_REMINDERS[0][0].key).await.unwrap();
            let catalog = Catalog::new(
                database.clone(),
                std::env::temp_dir().join("mascate-sample-products"),
                clock.clone(),
                ids.clone(),
            );
            let supplier = catalog.add_supplier("Loja de exemplo").await.unwrap();
            let offer = catalog
                .register_offer(NewSupplierOffer {
                    supplier: supplier.id,
                    link: "https://shopee.com.br/exemplo-i.1.2".into(),
                    title: "Produto de exemplo".into(),
                    price: Money::new(29.into(), Currency::Brl),
                    shipping: Money::zero(Currency::Brl),
                })
                .await
                .unwrap();
            let product = catalog
                .create_product(offer.id, "Produto de exemplo", SAMPLE_SKU)
                .await
                .unwrap();
            let inventory = Arc::new(Inventory::new(database.clone(), clock.clone(), ids.clone()));
            let orders = PurchaseOrders::new(
                database.clone(),
                inventory.clone(),
                clock.clone(),
                ids.clone(),
            );
            let order = orders
                .create(NewPurchaseOrder {
                    supplier: supplier.id,
                    ordered_on: chrono::NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(),
                    freight: Money::new(10.into(), Currency::Brl),
                    lines: vec![NewPurchaseLine {
                        product: product.id,
                        quantity: SAMPLE_ORDERED,
                        unit_price: Money::new(29.into(), Currency::Brl),
                    }],
                })
                .await
                .unwrap();
            orders
                .receive(
                    order.id,
                    HOME_LOCATION,
                    &[Receiving {
                        line: order.lines[0].id,
                        quantity: SAMPLE_RECEIVED,
                    }],
                )
                .await
                .unwrap();
            inventory
                .adjust(
                    product.id,
                    HOME_LOCATION,
                    StockAdjustment::Loss(SAMPLE_LOST),
                    Some("amostra"),
                )
                .await
                .unwrap();
            inventory
                .set_reorder_point(product.id, Some(SAMPLE_REORDER_POINT))
                .await
                .unwrap();
            catalog
                .save_discovery_settings(sample_discovery_settings())
                .await
                .unwrap();
            catalog
                .create_mascate_category(sample_mascate_category())
                .await
                .unwrap();
            catalog
                .create_mascate_category(sample_keyword_category())
                .await
                .unwrap();
            let kept = catalog
                .keep_found_offers(ProductSource::MercadoLivre, &[sample_mercado_livre_offer()])
                .await
                .unwrap();
            assert_eq!(kept.added, 1);
            Taxes::new(database.clone(), clock.clone(), ids.clone())
                .save_rate(Percentage::new(SAMPLE_TAX_PERCENT.into()).unwrap())
                .await
                .unwrap();
            let listings = Listings::new(database.clone(), clock.clone(), ids.clone());
            listings.sync(&SampleChannel::MercadoLivre).await.unwrap();
            let listing = listings.listings().await.unwrap().remove(0);
            listings.link(listing.id, product.id).await.unwrap();
            listings.sync(&SampleChannel::Shopee).await.unwrap();
            let shopee = listing_on(&listings, SalesChannelKind::Shopee)
                .await
                .unwrap();
            listings.link(shopee.id, product.id).await.unwrap();
            listings
                .change_price(shopee.id, sample_shopee_price(), &SampleChannel::Shopee)
                .await
                .unwrap();
            sell_on_order(
                &database,
                &inventory,
                &orders,
                &listings,
                listing.id,
                supplier.id,
            )
            .await;
            ListingQuality::new(database.clone(), clock.clone(), ids.clone())
                .sync(&SampleQuality, &[sample_listing().id])
                .await
                .unwrap();
            Questions::new(database.clone(), clock.clone(), ids.clone())
                .sync(&SampleQuestions)
                .await
                .unwrap();
            ReplyTemplates::new(database.clone(), clock.clone(), ids.clone())
                .create(sample_template())
                .await
                .unwrap();
            Reputation::new(database.clone(), clock.clone(), ids.clone())
                .sync(&SampleReputation, &[sample_listing().id])
                .await
                .unwrap();
            Promotions::new(
                database.clone(),
                inventory.clone(),
                clock.clone(),
                ids.clone(),
            )
            .sync(&SamplePromotions)
            .await
            .unwrap();
            ProductAds::new(database.clone(), clock.clone(), ids.clone())
                .sync(&SampleAds)
                .await
                .unwrap();
            AdCampaigns::new(
                database.clone(),
                clock.clone(),
                ids.clone(),
                SalesChannelKind::MercadoLivre,
            )
            .save_maximum_daily_budget(sample_maximum_daily_budget())
            .await
            .unwrap();
            let affiliate = Affiliate::new(database.clone(), clock.clone(), ids.clone());
            let commission = affiliate.record_manual(sample_commission()).await.unwrap();
            affiliate
                .record_payout(sample_payout(), &[commission.id])
                .await
                .unwrap();
            affiliate
                .set_promotion_rules(commission.program, &sample_rules())
                .await
                .unwrap();
            affiliate
                .add_program(&sample_added_program())
                .await
                .unwrap();
            keep_prospects(&affiliate).await;
            let channels = PromotionChannels::new(database.clone(), clock.clone(), ids.clone());
            let channel = channels.create(&sample_channel()).await.unwrap();
            let channel = channels
                .set_posting_times(channel.id, &sample_posting_times())
                .await
                .unwrap();
            let spends = PromotionSpends::new(database.clone(), clock.clone(), ids.clone());
            spends
                .record(&sample_typed_spend(channel.id))
                .await
                .unwrap();
            spends
                .import(
                    &[sample_reported_spend()],
                    &[CampaignLink {
                        report: SpendReport::GoogleAds,
                        campaign: SAMPLE_SPEND_CAMPAIGN.into(),
                        channel: channel.id,
                    }],
                )
                .await
                .unwrap();
            PromoterProfiles::new(database.clone(), clock.clone(), ids.clone())
                .save(&sample_profile(), &[(channel.id, sample_channel_facts())])
                .await
                .unwrap();
            let pinterest = channels.create(&sample_pinterest_channel()).await.unwrap();
            channels
                .set_pinterest_board(pinterest.id, &sample_board())
                .await
                .unwrap();
            affiliate
                .link_product(commission.program, "Produto de exemplo", product.id)
                .await
                .unwrap();
            let link = affiliate
                .create_link(&sample_link(commission.program, channel.id), &SampleTagger)
                .await
                .unwrap()
                .link;
            flags
                .turn_on(
                    flags
                        .request_turn_on(MERCADO_LIVRE_SHORT_LINK.key)
                        .unwrap()
                        .confirm("sample"),
                )
                .await
                .unwrap();
            affiliate.shorten(link.id, &SampleShortener).await.unwrap();
            affiliate.read_clicks(&SampleShortener).await.unwrap();
            let posts = OfferPosts::new(database.clone(), clock.clone(), ids.clone());
            posts
                .set_template(channel.id, SAMPLE_POST_TEMPLATE)
                .await
                .unwrap();
            let post = posts
                .create(
                    &posts
                        .draft(&sample_facts(link.id, &link.tagged), &channel)
                        .await
                        .unwrap(),
                )
                .await
                .unwrap();
            posts.copied(post.id).await.unwrap();
            let request = posts.prepare(post.id).await.unwrap();
            posts
                .schedule(request.confirm(), PostTime::At(sample_scheduled_at()))
                .await
                .unwrap();
            posts.set_queue_paused(true).await.unwrap();
            let events = SalesEvents::new(database.clone(), clock.clone(), ids.clone());
            events.record_defaults().await.unwrap();
            let deleted = events
                .events(clock.now())
                .await
                .unwrap()
                .into_iter()
                .find(|event| event.name == SAMPLE_DELETED_EVENT)
                .unwrap();
            events.delete(deleted.id).await.unwrap();
            events.create(&sample_event()).await.unwrap();
            let backups = Backups::new(
                database.clone(),
                MODULE_MIGRATIONS,
                std::env::temp_dir().join("mascate-sample-backups"),
                clock,
                ids,
            );
            merge_another_computers_copy(&database, &backups, &catalog).await;
            backups
                .save_settings(&BackupSettings {
                    folder: PathBuf::from(if cfg!(windows) {
                        r"C:\Users\owner\Documents\Mascate\Backups"
                    } else {
                        "/home/owner/Documents/Mascate/Backups"
                    }),
                    keep: 7,
                })
                .await
                .unwrap();
            database
                .connection()
                .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .await
                .unwrap();
        });
    }

    /// What 0.7.0 saves: `listing` marked as on-order and sold after the
    /// mark, with more units than on hand, and the purchase the owner made
    /// for the sale.
    async fn sell_on_order(
        database: &Arc<Database>,
        inventory: &Arc<Inventory>,
        purchases: &PurchaseOrders,
        listings: &Listings,
        listing: RecordId,
        supplier: RecordId,
    ) {
        listings
            .mark_on_order(
                listing,
                sample_on_order_terms(),
                &SampleChannel::MercadoLivre,
            )
            .await
            .unwrap();
        let sales = mascate_commerce::Orders::new(
            database.clone(),
            inventory.clone(),
            Arc::new(SystemClock),
            Arc::new(UuidV7Generator),
        );
        // Only what sells after the first Sync takes stock.
        sales.sync(&SampleOrders(Vec::new())).await.unwrap();
        let synced = sales
            .sync(&SampleOrders(vec![sample_order(SystemClock.now())]))
            .await
            .unwrap();
        assert_eq!(synced.sold_on_order.len(), 1);
        let sale = sales.on_order_sales().await.unwrap().remove(0);
        purchases
            .create_for_order_line(
                sale.line.id,
                NewPurchaseOrder {
                    supplier,
                    ordered_on: chrono::NaiveDate::from_ymd_opt(2026, 10, 28).unwrap(),
                    freight: Money::zero(Currency::Brl),
                    lines: vec![NewPurchaseLine {
                        product: sale.product,
                        quantity: sale.missing,
                        unit_price: Money::new(29.into(), Currency::Brl),
                    }],
                },
            )
            .await
            .unwrap();
    }

    /// What 0.8.0 saves: the Hotmart Prospect read from the vitrine and the
    /// market, with a signal typed by hand; the Monetizze one the owner
    /// chose to promote; the Kiwify one the owner pasted and dismissed.
    async fn keep_prospects(affiliate: &Affiliate) {
        let hotmart = sample_vitrine_prospect();
        affiliate
            .save_prospect(&hotmart, SignalOrigin::Vitrine)
            .await
            .unwrap();
        affiliate
            .save_prospect(
                &FoundProspect {
                    signals: sample_market_signals(),
                    ..hotmart.clone()
                },
                SignalOrigin::Market,
            )
            .await
            .unwrap();
        affiliate
            .save_prospect(
                &FoundProspect {
                    signals: Signals {
                        support: Some(SAMPLE_TYPED_SUPPORT),
                        ..Signals::default()
                    },
                    ..hotmart
                },
                SignalOrigin::Typed,
            )
            .await
            .unwrap();
        let chosen = affiliate
            .save_prospect(&sample_chosen_prospect(), SignalOrigin::Market)
            .await
            .unwrap();
        let program = affiliate.promote_prospect(chosen).await.unwrap();
        ask_for_affiliation(affiliate, program.id).await;
        let dismissed = affiliate
            .save_prospect(&sample_dismissed_prospect(), SignalOrigin::Typed)
            .await
            .unwrap();
        affiliate
            .dismiss_prospect(dismissed, SAMPLE_DISMISSED_REASON)
            .await
            .unwrap();
    }

    /// What 0.10.0 saves: the request the owner sent to the producer of the
    /// chosen Prospect, with what the producer asked for.
    async fn ask_for_affiliation(affiliate: &Affiliate, program: RecordId) {
        let request = affiliate.start_affiliation_request(program).await.unwrap();
        affiliate
            .write_affiliation_request(
                request.id,
                &RequestTexts {
                    producer_text: "Só aprovo quem tem perfil ativo.".into(),
                    message: SAMPLE_REQUEST_MESSAGE.into(),
                    plan: SAMPLE_REQUEST_PLAN.into(),
                    sample_posts: "Post 1\n\nConheça o curso".into(),
                },
            )
            .await
            .unwrap();
        affiliate
            .add_requirements(
                request.id,
                &[NewRequirement {
                    kind: RequirementKind::Channel,
                    text: SAMPLE_REQUIREMENT.into(),
                    excerpt: "quem tem perfil ativo".into(),
                }],
            )
            .await
            .unwrap();
        affiliate.mark_asked(request.id).await.unwrap();
        affiliate.mark_followed_up(request.id).await.unwrap();
    }

    /// The sample's Listing on `channel`, when it has one.
    async fn listing_on(listings: &Listings, channel: SalesChannelKind) -> Option<Listing> {
        listings
            .listings()
            .await
            .unwrap()
            .into_iter()
            .find(|listing| listing.channel == channel)
    }

    /// What 0.4.0 saves: a Merge Import of another computer's copy of the
    /// sample, which brings a Supplier and loses the tax rate both sides
    /// changed, with what is left by hand already seen.
    async fn merge_another_computers_copy(
        database: &Arc<Database>,
        backups: &Backups,
        catalog: &Catalog,
    ) {
        let other = std::env::temp_dir().join("mascate-outro-computador.db");
        let _ = std::fs::remove_file(&other);
        database
            .connection()
            .execute("VACUUM INTO ?1", [other.to_str().unwrap()])
            .await
            .unwrap();
        {
            let other = open(&other, &std::env::temp_dir()).await.unwrap().database;
            Catalog::new(
                other.clone(),
                std::env::temp_dir().join("mascate-outro-computador-produtos"),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            )
            .add_supplier(SAMPLE_MERGED_SUPPLIER)
            .await
            .unwrap();
            Taxes::new(
                other.clone(),
                Arc::new(SystemClock),
                Arc::new(UuidV7Generator),
            )
            .save_rate(Percentage::new(SAMPLE_OTHER_TAX_PERCENT.into()).unwrap())
            .await
            .unwrap();
            other
                .connection()
                .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .await
                .unwrap();
        }
        // Changed here after the other computer did: this rate stays.
        Taxes::new(
            database.clone(),
            Arc::new(SystemClock),
            Arc::new(UuidV7Generator),
        )
        .save_rate(Percentage::new(SAMPLE_TAX_PERCENT.into()).unwrap())
        .await
        .unwrap();
        let merge_import = MergeImport::new(
            database.clone(),
            MODULE_MIGRATIONS,
            MODULE_MERGES,
            Arc::new(SystemClock),
            Arc::new(UuidV7Generator),
        );
        let connections = Connections::new(Arc::new(MemorySecretStore::default()));
        crate::merge_import::merge(&other, &merge_import, backups, catalog, &connections)
            .await
            .unwrap()
            .expect("the other computer brings a Supplier");
        merge_import.open_unopened().await.unwrap();
    }

    /// Every published version's database migrates to this one, after a
    /// Backup, and keeps what the owner saved.
    #[test]
    fn every_released_database_migrates_to_this_version() {
        let mut samples: Vec<PathBuf> = std::fs::read_dir(released_databases())
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "db"))
            .collect();
        samples.sort();
        assert!(!samples.is_empty());
        for sample in samples {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("mascate.db");
            std::fs::copy(&sample, &path).unwrap();
            let backups_folder = dir.path().join("backups");
            block_on(async {
                // The sample's own Backup folder belongs to the machine that made it.
                {
                    let database = Arc::new(Database::open(&path).await.unwrap());
                    Backups::new(
                        database,
                        MODULE_MIGRATIONS,
                        backups_folder.clone(),
                        Arc::new(SystemClock),
                        Arc::new(UuidV7Generator),
                    )
                    .save_settings(&BackupSettings {
                        folder: backups_folder.clone(),
                        keep: 7,
                    })
                    .await
                    .unwrap();
                }

                let opened = open(&path, &backups_folder).await.unwrap();

                let name = sample.display();
                let released = sample.file_stem().unwrap().to_str().unwrap();
                if Version::parse(released) < Some(this_version()) {
                    assert!(opened.backup_before_migrating.is_some(), "{name}");
                }
                let database = opened.database;
                // The text size arrived in 0.10.0: older samples open at
                // the standard one.
                let since_0_10_0 = Version::parse(released) >= Version::parse("0.10.0");
                assert_eq!(
                    load_appearance(&database).await.unwrap(),
                    Appearance {
                        theme: UiThemePreference::Fixed(UiTheme::BlackGold),
                        layout: LayoutId::Studio,
                        text_size: if since_0_10_0 {
                            TextSize::Large
                        } else {
                            TextSize::Standard
                        },
                    },
                    "{name}"
                );
                // The Work Context arrived in 0.6.0: older samples open in
                // All.
                let since_0_6_0 = Version::parse(released) >= Version::parse("0.6.0");
                assert_eq!(
                    load_work_context(&database).await.unwrap().as_deref(),
                    since_0_6_0.then_some(SAMPLE_WORK_CONTEXT.code()),
                    "{name}"
                );
                let flags = Flags::new(
                    database.clone(),
                    Registry::new(MODULE_FLAGS).unwrap(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                assert!(flags.is_on(&MODULE_FLAGS[0][0]).await.unwrap(), "{name}");
                // Read just after the sample's dismissal: a dismissal only
                // lasts the Reminder's days, so the wall clock would undo it.
                let dismissed_at = {
                    let mut rows = database
                        .connection()
                        .query(
                            "SELECT MAX(created_at) FROM platform_reminder_dismissals
                             WHERE reminder = ?1",
                            [MODULE_REMINDERS[0][0].key],
                        )
                        .await
                        .unwrap();
                    let row = rows.next().await.unwrap().expect("one row");
                    mascate_platform::read_stored(&row.get::<String>(0).unwrap())
                        .expect("a dismissal time")
                };
                let reminders = Reminders::new(
                    database.clone(),
                    Registry::new(MODULE_REMINDERS).unwrap(),
                    Arc::new(mascate_kernel::testing::ManualClock::at(
                        dismissed_at + chrono::TimeDelta::hours(1),
                    )),
                    Arc::new(UuidV7Generator),
                );
                let showing = reminders.showing(&[]).await.unwrap();
                assert!(
                    showing
                        .iter()
                        .all(|reminder| reminder.key != MODULE_REMINDERS[0][0].key),
                    "{name}"
                );
                assert_eq!(
                    load_update_settings(&database).await.unwrap(),
                    UpdateSettings::default(),
                    "{name}"
                );
                let catalog = Catalog::new(
                    database.clone(),
                    dir.path().join("produtos"),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let products = catalog.products().await.unwrap();
                // The catalog arrived in 0.2.0; older samples have none.
                let inventory = Arc::new(Inventory::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                ));
                let orders = PurchaseOrders::new(
                    database.clone(),
                    inventory.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let taxes = Taxes::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let listings = Listings::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                // Listings arrived in 0.2.0, like the catalog.
                if Version::parse(released) >= Version::parse("0.2.0") {
                    let listing = listing_on(&listings, SalesChannelKind::MercadoLivre)
                        .await
                        .unwrap_or_else(|| panic!("{name}"));
                    assert_eq!(listing.listed, sample_listing(), "{name}");
                    let product = products
                        .iter()
                        .find(|product| product.sku.as_str() == SAMPLE_SKU)
                        .unwrap_or_else(|| panic!("{name}"));
                    assert_eq!(listing.product, Some(product.id), "{name}");
                }
                listings.sync(&SampleChannel::MercadoLivre).await.unwrap();
                // Sales Channels besides Mercado Livre and the price history
                // arrived in 0.5.0: the Shopee listing keeps its Product and
                // the price the owner approved.
                let since_0_5_0 = Version::parse(released) >= Version::parse("0.5.0");
                let shopee = listing_on(&listings, SalesChannelKind::Shopee).await;
                if since_0_5_0 {
                    let shopee = shopee.unwrap_or_else(|| panic!("{name}"));
                    let product = products
                        .iter()
                        .find(|product| product.sku.as_str() == SAMPLE_SKU)
                        .unwrap_or_else(|| panic!("{name}"));
                    assert_eq!(shopee.product, Some(product.id), "{name}");
                    assert_eq!(shopee.listed.price, sample_shopee_price(), "{name}");
                    let history = Repricing::new(
                        database.clone(),
                        inventory.clone(),
                        Arc::new(SystemClock),
                        Arc::new(UuidV7Generator),
                    )
                    .price_history(shopee.id)
                    .await
                    .unwrap();
                    assert_eq!(history.len(), 1, "{name}");
                    assert_eq!(history[0].reason, PriceChangeReason::Approved, "{name}");
                    assert_eq!(history[0].old, sample_shopee_listing().price, "{name}");
                    assert_eq!(history[0].new, sample_shopee_price(), "{name}");
                } else {
                    assert!(shopee.is_none(), "{name}");
                }
                assert_eq!(
                    listings.listings().await.unwrap().len(),
                    1 + usize::from(since_0_5_0),
                    "{name}"
                );
                // On-Order Listings arrived in 0.7.0: the Mercado Livre
                // listing keeps its mark; older samples sell from stock.
                let since_0_7_0 = Version::parse(released) >= Version::parse("0.7.0");
                let on_order = listings.on_order().await.unwrap();
                if since_0_7_0 {
                    let listing = listing_on(&listings, SalesChannelKind::MercadoLivre)
                        .await
                        .unwrap_or_else(|| panic!("{name}"));
                    assert_eq!(on_order.len(), 1, "{name}");
                    assert_eq!(on_order[0].listing, listing.id, "{name}");
                    assert_eq!(on_order[0].terms, sample_on_order_terms(), "{name}");
                } else {
                    assert!(on_order.is_empty(), "{name}");
                }
                // Purchase Orders bought for a sale on order arrived in
                // 0.7.0 too: the sample's sale still waits for the units the
                // stock lacks, with the purchase made for it.
                let sales = mascate_commerce::Orders::new(
                    database.clone(),
                    inventory.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let on_order_sales = sales.on_order_sales().await.unwrap();
                let bought_for_sale = orders
                    .purchase_orders()
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|order| order.order_line.is_some());
                if since_0_7_0 {
                    assert_eq!(on_order_sales.len(), 1, "{name}");
                    let sale = &on_order_sales[0];
                    assert_eq!(sale.line.sold.quantity, SAMPLE_SOLD_ON_ORDER, "{name}");
                    let on_hand = SAMPLE_RECEIVED - SAMPLE_LOST;
                    assert_eq!(sale.missing, SAMPLE_SOLD_ON_ORDER - on_hand, "{name}");
                    let bought = bought_for_sale.unwrap_or_else(|| panic!("{name}"));
                    assert_eq!(bought.order_line, Some(sale.line.id), "{name}");
                    assert_eq!(bought.units(), sale.missing, "{name}");
                    assert_eq!(sale.purchase, Some(bought.id), "{name}");
                } else {
                    assert!(on_order_sales.is_empty(), "{name}");
                    assert!(bought_for_sale.is_none(), "{name}");
                }
                // The catalog, Purchase Orders, stock, its adjustments,
                // Reorder Points, discovery settings and the tax rate arrived
                // in 0.2.0; older samples have none.
                if Version::parse(released) >= Version::parse("0.2.0") {
                    assert_eq!(
                        catalog.discovery_settings().await.unwrap(),
                        sample_discovery_settings(),
                        "{name}"
                    );
                    let categories: Vec<MascateCategoryDraft> = catalog
                        .mascate_categories()
                        .await
                        .unwrap()
                        .into_iter()
                        .map(|category| MascateCategoryDraft {
                            name: category.name,
                            channel_categories: category.channel_categories,
                            keywords: category.keywords,
                        })
                        .collect();
                    // Keywords, and categories that join more than one of
                    // the Sales Channel, arrived in 0.9.0, like the offers
                    // Mercado Livre's own search finds.
                    let since_0_9_0 = Version::parse(released) >= Version::parse("0.9.0");
                    let mut expected = vec![sample_mascate_category()];
                    if since_0_9_0 {
                        expected.insert(0, sample_keyword_category());
                    }
                    assert_eq!(categories, expected, "{name}");
                    let found = catalog
                        .with_kept(
                            ProductSource::MercadoLivre,
                            vec![sample_mercado_livre_offer()],
                        )
                        .await
                        .unwrap()
                        .remove(0);
                    assert_eq!(found.up_to_date(), since_0_9_0, "{name}");
                    assert_eq!(found.kept.is_some(), since_0_9_0, "{name}");
                    assert_eq!(
                        taxes.rate().await.unwrap(),
                        Percentage::new(SAMPLE_TAX_PERCENT.into()).unwrap(),
                        "{name}"
                    );
                    let product = products
                        .iter()
                        .find(|product| product.sku.as_str() == SAMPLE_SKU)
                        .unwrap_or_else(|| panic!("{name}"));
                    let purchase_orders = orders.purchase_orders().await.unwrap();
                    assert_eq!(
                        purchase_orders.len(),
                        1 + usize::from(since_0_7_0),
                        "{name}"
                    );
                    let restock = purchase_orders
                        .iter()
                        .find(|order| order.order_line.is_none())
                        .unwrap_or_else(|| panic!("{name}"));
                    assert_eq!(
                        restock.status(),
                        PurchaseOrderStatus::PartlyReceived,
                        "{name}"
                    );
                    let stock = inventory.stock().await.unwrap();
                    let on_hand = i64::from(SAMPLE_RECEIVED - SAMPLE_LOST);
                    assert_eq!(stock.products[0].valuation.quantity(), on_hand, "{name}");
                    assert_eq!(stock.products[0].product, product.id, "{name}");
                    assert_eq!(
                        inventory.low_stock().await.unwrap(),
                        [LowStock {
                            product: product.id,
                            quantity: on_hand,
                            reorder_point: SAMPLE_REORDER_POINT,
                        }],
                        "{name}"
                    );
                }
                catalog.add_supplier("Loja nova").await.unwrap();
                assert!(!inventory.locations().await.unwrap().is_empty(), "{name}");
                let any_product = RecordId::from_u128(1);
                inventory
                    .set_reorder_point(any_product, Some(0))
                    .await
                    .unwrap();
                assert!(
                    inventory
                        .low_stock()
                        .await
                        .unwrap()
                        .iter()
                        .any(|low| low.product == any_product),
                    "{name}"
                );
                orders.purchase_orders().await.unwrap();
                // Target margins arrived in 0.2.0; every older database starts
                // with the default and takes a Product's own.
                let pricing = Pricing::new(
                    database.clone(),
                    inventory.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                assert_eq!(
                    pricing.default_target_margin().await.unwrap(),
                    Percentage::new(20.into()).unwrap(),
                    "{name}"
                );
                pricing
                    .set_target_margin(any_product, Some(Percentage::new(30.into()).unwrap()))
                    .await
                    .unwrap();
                assert!(
                    pricing.target_margin(any_product).await.unwrap().own,
                    "{name}"
                );
                catalog
                    .opportunities(&OpportunityFilter::default(), taxes.rate().await.unwrap())
                    .await
                    .unwrap();
                catalog
                    .create_mascate_category(MascateCategoryDraft {
                        name: "Café".into(),
                        channel_categories: vec![DemandCategory {
                            id: "MLB278161".into(),
                            name: "Café".into(),
                        }],
                        keywords: vec!["moído".into()],
                    })
                    .await
                    .unwrap();
                // Listing Quality arrived after 0.2.0: older samples start
                // without it, and it is read in the next Sync.
                let quality = ListingQuality::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let listed = |channel| ListedItem {
                    channel,
                    listing: sample_listing().id,
                    title: sample_listing().title,
                    link: None,
                    units_sold: 0,
                };
                let ml = listed(SalesChannelKind::MercadoLivre);
                // The rows from before Sales Channels in Marketing (#136)
                // stay as they were, on Mercado Livre.
                if Version::parse(released) >= Version::parse("0.2.0") {
                    let kept = quality.panel(std::slice::from_ref(&ml)).await.unwrap();
                    assert_eq!(kept[0].rating, Rating::Rated(sample_quality()), "{name}");
                    assert_eq!(kept[0].visits, Some(7), "{name}");
                    let elsewhere = quality
                        .panel(&[listed(SalesChannelKind::Shopee)])
                        .await
                        .unwrap();
                    assert_eq!(elsewhere[0].rating, Rating::NotChecked, "{name}");
                }
                quality
                    .sync(&SampleQuality, &[sample_listing().id])
                    .await
                    .unwrap();
                let panel = quality.panel(&[ml]).await.unwrap();
                assert_eq!(panel[0].rating, Rating::Rated(sample_quality()), "{name}");
                // Questions and reply templates arrived after 0.2.0 as well.
                let questions = Questions::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                questions.sync(&SampleQuestions).await.unwrap();
                let inbox = questions.inbox().await.unwrap();
                assert_eq!(inbox.len(), 1, "{name}");
                assert_eq!(inbox[0].asked, sample_question(), "{name}");
                let templates = ReplyTemplates::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                // A sample written after 0.2.0 already has the template.
                if templates.templates().await.unwrap().is_empty() {
                    templates.create(sample_template()).await.unwrap();
                }
                assert_eq!(templates.templates().await.unwrap().len(), 1, "{name}");
                // The Reputation and the Reviews arrived after 0.2.0 too.
                let reputation = Reputation::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                reputation
                    .sync(&SampleReputation, &[sample_listing().id])
                    .await
                    .unwrap();
                let standing = reputation.standing().await.unwrap().unwrap();
                assert_eq!(standing.reputation, sample_reputation(), "{name}");
                assert_eq!(reputation.low_reviews().await.unwrap().len(), 1, "{name}");
                // Promotions arrived after 0.2.0 as well: the minimum margin
                // starts at its default and the next Sync reads them.
                let promotions = Promotions::new(
                    database.clone(),
                    inventory.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                assert_eq!(
                    promotions.minimum_margin().await.unwrap(),
                    Percentage::new(10.into()).unwrap(),
                    "{name}"
                );
                // Their Sync cursor became Mercado Livre's (ADR 0033).
                if Version::parse(released) >= Version::parse("0.2.0") {
                    let ml = SalesChannelKind::MercadoLivre;
                    assert!(promotions.last_sync(ml).await.unwrap().is_some(), "{name}");
                    let offers = promotions.offers().await.unwrap();
                    assert!(offers.iter().all(|offer| offer.channel == ml), "{name}");
                }
                promotions.sync(&SamplePromotions).await.unwrap();
                let offers = promotions.offers().await.unwrap();
                assert_eq!(offers.len(), 1, "{name}");
                assert_eq!(offers[0].channel, SalesChannelKind::MercadoLivre, "{name}");
                assert_eq!(offers[0].listed.listing, sample_listing().id, "{name}");
                // Product Ads arrived after 0.2.0 too, read in the next Sync.
                let ads = ProductAds::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let campaigns = AdCampaigns::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                    SalesChannelKind::MercadoLivre,
                );
                // Ad Groups and each campaign's budget, strategy and Target
                // ROAS arrived in 0.6.0, kept by its ads Sync; older samples
                // read them in the next one.
                let ad_groups = campaigns.ad_groups().await.unwrap();
                if since_0_6_0 {
                    assert_eq!(
                        campaigns.campaigns().await.unwrap(),
                        [sample_campaign()],
                        "{name}"
                    );
                    assert_eq!(ad_groups, [sample_ad_group()], "{name}");
                } else {
                    assert!(ad_groups.is_empty(), "{name}");
                }
                ads.sync(&SampleAds).await.unwrap();
                let costs = ads.costs().await.unwrap();
                assert!(!costs.is_empty(), "{name}");
                assert!(
                    costs.iter().all(|day| day.listing == sample_listing().id
                        && day.channel == SalesChannelKind::MercadoLivre),
                    "{name}"
                );
                // Each channel's ads Sync arrived in 0.6.0: the one kept
                // before was Mercado Livre's.
                assert!(
                    ads.last_sync(SalesChannelKind::MercadoLivre)
                        .await
                        .unwrap()
                        .is_some(),
                    "{name}"
                );
                assert_eq!(
                    ads.last_sync(SalesChannelKind::Shopee).await.unwrap(),
                    None,
                    "{name}"
                );
                assert_eq!(
                    campaigns.campaigns().await.unwrap(),
                    [sample_campaign()],
                    "{name}"
                );
                assert_eq!(
                    campaigns.ad_groups().await.unwrap(),
                    [sample_ad_group()],
                    "{name}"
                );
                // The Maximum Daily Budget arrived in 0.6.0 too: older
                // samples start at R$ 50,00.
                assert_eq!(
                    campaigns.maximum_daily_budget().await.unwrap(),
                    if since_0_6_0 {
                        sample_maximum_daily_budget()
                    } else {
                        DEFAULT_MAXIMUM_DAILY_BUDGET
                    },
                    "{name}"
                );
                // Category names and the sales volume limit arrived after
                // 0.2.0 too: the next listing Sync names the categories.
                let listings = Listings::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                listings.sync(&SampleChannel::MercadoLivre).await.unwrap();
                assert_eq!(
                    listings
                        .category_names(SalesChannelKind::MercadoLivre)
                        .await
                        .unwrap()["MLB1000"],
                    "Categoria de exemplo",
                    "{name}"
                );
                let volume = SalesVolume::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let limit = Money::new(90_000.into(), Currency::Brl);
                volume.save_limit(limit).await.unwrap();
                assert_eq!(volume.limit().await.unwrap(), limit, "{name}");
                // The Listing Copy model arrived after 0.2.0: the default
                // until the owner picks another.
                let copy = ListingCopy::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                assert_eq!(
                    copy.settings().await.unwrap(),
                    CopySettings::default(),
                    "{name}"
                );
                copy.save_settings(CopySettings {
                    model: "claude-opus-5-6".into(),
                })
                .await
                .unwrap();
                assert_eq!(
                    copy.settings().await.unwrap().model,
                    "claude-opus-5-6",
                    "{name}"
                );
                // Commissions arrived after 0.2.0: a sample written after
                // it already has the manual one.
                let affiliate = Affiliate::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let everything = CommissionFilter::default();
                if affiliate.commissions(&everything).await.unwrap().is_empty() {
                    affiliate.record_manual(sample_commission()).await.unwrap();
                }
                let commissions = affiliate.commissions(&everything).await.unwrap();
                assert_eq!(commissions.len(), 1, "{name}");
                assert_eq!(commissions[0].amount, sample_commission().amount, "{name}");
                assert!(commissions[0].manual, "{name}");
                // Payouts arrived after 0.2.0 too.
                let ever = chrono::DateTime::<chrono::Utc>::MIN_UTC
                    ..chrono::DateTime::<chrono::Utc>::MAX_UTC;
                if affiliate.payouts(ever.clone()).await.unwrap().is_empty() {
                    affiliate
                        .record_payout(sample_payout(), &[commissions[0].id])
                        .await
                        .unwrap();
                }
                let payouts = affiliate.payouts(ever).await.unwrap();
                assert_eq!(payouts.len(), 1, "{name}");
                assert_eq!(payouts[0].covers.len(), 1, "{name}");
                assert_eq!(
                    payouts[0].difference(),
                    Money::new(rust_decimal::Decimal::new(-40, 2), Currency::Brl),
                    "{name}"
                );
                // Promotion rules arrived after 0.2.0: an older sample's
                // Program reads its Platform's defaults.
                let program = affiliate.program(commissions[0].program).await.unwrap();
                if program.rules == PromotionRules::defaults(program.platform) {
                    affiliate
                        .set_promotion_rules(program.id, &sample_rules())
                        .await
                        .unwrap();
                }
                assert_eq!(
                    affiliate.program(program.id).await.unwrap().rules,
                    sample_rules(),
                    "{name}"
                );
                // Programs added before their first sale arrived in 0.6.0:
                // the sample's waits for a sale, and the first sale of an
                // added one waits for the owner.
                assert!(!program.provisional, "{name}");
                let added_before: Vec<_> = affiliate
                    .programs()
                    .await
                    .unwrap()
                    .into_iter()
                    .filter(|program| program.provisional)
                    .collect();
                // Prospects arrived in 0.8.0: the one the owner chose added
                // its Program before its first sale too.
                let since_0_8_0 = Version::parse(released) >= Version::parse("0.8.0");
                if since_0_6_0 {
                    assert_eq!(added_before.len(), 1 + usize::from(since_0_8_0), "{name}");
                    let added = added_before
                        .iter()
                        .find(|program| program.platform == sample_added_program().platform)
                        .expect(released);
                    assert_eq!(
                        added.product.as_deref(),
                        Some(sample_added_program().product.as_str()),
                        "{name}"
                    );
                } else {
                    assert!(added_before.is_empty(), "{name}");
                }
                // Each Prospect signal keeps where it came from, the chosen
                // one keeps its Program, the dismissed one stays out, and
                // reading the vitrine again changes nothing.
                let prospects = affiliate.prospects(None).await.unwrap();
                if since_0_8_0 {
                    assert_eq!(prospects.len(), 2, "{name}");
                    let vitrine = sample_vitrine_prospect();
                    let read = prospects
                        .iter()
                        .find(|prospect| prospect.platform == vitrine.platform)
                        .expect(released);
                    assert_eq!(read.key, vitrine.key, "{name}");
                    let market = sample_market_signals();
                    assert_eq!(
                        read.signals,
                        Signals {
                            commission: market.commission,
                            temperature: market.temperature,
                            affiliation: market.affiliation,
                            affiliation_page: market.affiliation_page,
                            support: Some(SAMPLE_TYPED_SUPPORT),
                            ..vitrine.signals.clone()
                        },
                        "{name}"
                    );
                    for (kind, origin) in [
                        (SignalKind::Rating, SignalOrigin::Vitrine),
                        (SignalKind::Temperature, SignalOrigin::Market),
                        (SignalKind::Support, SignalOrigin::Typed),
                    ] {
                        assert_eq!(
                            read.reading(kind).map(|reading| reading.origin),
                            Some(origin),
                            "{name}"
                        );
                    }
                    assert!(read.program.is_none() && !read.chosen, "{name}");
                    affiliate
                        .save_prospect(&vitrine, SignalOrigin::Vitrine)
                        .await
                        .unwrap();
                    assert_eq!(affiliate.prospect(read.id).await.unwrap(), *read, "{name}");
                    let chosen = prospects
                        .iter()
                        .find(|prospect| prospect.key == sample_chosen_prospect().key)
                        .expect(released);
                    assert!(chosen.chosen, "{name}");
                    let program = affiliate.program(chosen.program.unwrap()).await.unwrap();
                    assert!(program.provisional, "{name}");
                    assert_eq!(program.platform, AffiliatePlatform::Monetizze, "{name}");
                    assert_eq!(
                        program.product.as_deref(),
                        Some(sample_chosen_prospect().name.as_str()),
                        "{name}"
                    );
                    // Affiliation Requests arrived in 0.10.0: an older sample
                    // has none and takes its first one.
                    let requests = affiliate.affiliation_requests(program.id).await.unwrap();
                    let since_0_10_0 = Version::parse(released) >= Version::parse("0.10.0");
                    assert_eq!(requests.len(), usize::from(since_0_10_0), "{name}");
                    if requests.is_empty() {
                        ask_for_affiliation(&affiliate, program.id).await;
                    }
                    let requests = affiliate.affiliation_requests(program.id).await.unwrap();
                    assert_eq!(requests.len(), 1, "{name}");
                    assert_eq!(requests[0].status, RequestStatus::Asked, "{name}");
                    assert!(requests[0].followed_up_at.is_some(), "{name}");
                    assert_eq!(requests[0].texts.message, SAMPLE_REQUEST_MESSAGE, "{name}");
                    assert_eq!(requests[0].texts.plan, SAMPLE_REQUEST_PLAN, "{name}");
                    assert_eq!(
                        requests[0].requirements[0].text, SAMPLE_REQUIREMENT,
                        "{name}"
                    );
                } else {
                    assert!(prospects.is_empty(), "{name}");
                }
                // The sample's sale and link are past the approval.
                let promoted = affiliate
                    .affiliations()
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|affiliation| affiliation.program == commissions[0].program)
                    .expect(released);
                assert!(!promoted.awaited, "{name}");
                assert_eq!(
                    affiliate.dismissed_prospects(None).await.unwrap(),
                    u64::from(since_0_8_0),
                    "{name}"
                );
                assert!(affiliate.joins().await.unwrap().is_empty(), "{name}");
                let added = affiliate
                    .add_program(&NewProgram {
                        platform: AffiliatePlatform::Hotmart,
                        name: "Curso de exemplo".into(),
                        product: "Curso de exemplo".into(),
                    })
                    .await
                    .unwrap();
                assert!(added.provisional, "{name}");
                let sold = affiliate
                    .record_manual(ManualCommission {
                        platform: AffiliatePlatform::Hotmart,
                        ..sample_commission()
                    })
                    .await
                    .unwrap();
                let joins = affiliate.joins().await.unwrap();
                assert_eq!(joins.len(), 1, "{name}");
                affiliate
                    .confirm_join(added.id, joins[0].sold.id)
                    .await
                    .unwrap();
                assert_eq!(
                    affiliate.commission(sold.id).await.unwrap().program,
                    added.id,
                    "{name}"
                );
                // Promotion Channels and Affiliate Links arrived after
                // 0.2.0 too.
                let channels = PromotionChannels::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                if channels.channels().await.unwrap().is_empty() {
                    channels.create(&sample_channel()).await.unwrap();
                }
                let (pinterest, kept): (Vec<_>, Vec<_>) = channels
                    .channels()
                    .await
                    .unwrap()
                    .into_iter()
                    .partition(|channel| channel.kind == ChannelKind::Pinterest);
                // Pinterest channels arrived in 0.5.0, with the board the
                // owner picked.
                if since_0_5_0 {
                    assert_eq!(pinterest.len(), 1, "{name}");
                    assert_eq!(
                        pinterest[0].default_tag,
                        sample_pinterest_channel().default_tag,
                        "{name}"
                    );
                    assert_eq!(pinterest[0].pinterest_board, Some(sample_board()), "{name}");
                } else {
                    assert!(pinterest.is_empty(), "{name}");
                }
                assert_eq!(kept.len(), 1, "{name}");
                assert_eq!(kept[0].default_tag, "exemplo", "{name}");
                assert_eq!(kept[0].kind, ChannelKind::TelegramChannel, "{name}");
                // The board arrived with Pinterest; older channels have none.
                assert_eq!(kept[0].pinterest_board, None, "{name}");
                // The Promoter Profile arrived in 0.10.0: an older sample has
                // it empty and takes it.
                let profiles = PromoterProfiles::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                if Version::parse(released) < Version::parse("0.10.0") {
                    assert_eq!(
                        profiles.profile().await.unwrap().about,
                        ProfileAbout::default(),
                        "{name}"
                    );
                    profiles
                        .save(&sample_profile(), &[(kept[0].id, sample_channel_facts())])
                        .await
                        .unwrap();
                }
                let profile = profiles.profile().await.unwrap();
                assert_eq!(profile.about, sample_profile(), "{name}");
                let facts: Vec<_> = profile
                    .channels
                    .iter()
                    .filter(|channel| channel.channel == kept[0].id)
                    .map(|channel| channel.facts.clone())
                    .collect();
                assert_eq!(facts, [sample_channel_facts()], "{name}");
                // Promotion Spends arrived in 0.6.0: the sample's channel
                // has a typed one and a report's day, whose campaign stays
                // linked; it then keeps another of each, the report's day
                // once.
                let spends = PromotionSpends::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let saved_spends = spends.spends(kept[0].id).await.unwrap();
                if since_0_6_0 {
                    assert_eq!(saved_spends.len(), 2, "{name}");
                    assert_eq!(
                        spends.spent(september(1)..=september(30)).await.unwrap(),
                        vec![ChannelSpend {
                            channel: kept[0].id,
                            amount: Money::new(rust_decimal::Decimal::new(4234, 2), Currency::Brl),
                        }],
                        "{name}"
                    );
                    assert_eq!(
                        spends
                            .import(&[sample_reported_spend()], &[])
                            .await
                            .unwrap()
                            .unchanged,
                        1,
                        "{name}"
                    );
                } else {
                    assert!(saved_spends.is_empty(), "{name}");
                }
                let october = |day| chrono::NaiveDate::from_ymd_opt(2026, 10, day).unwrap();
                let reais = |cents| Money::new(rust_decimal::Decimal::new(cents, 2), Currency::Brl);
                spends
                    .record(&NewPromotionSpend {
                        channel: kept[0].id,
                        first_day: october(1),
                        last_day: october(10),
                        amount: reais(5000),
                    })
                    .await
                    .unwrap();
                let reported = [ReportedSpend {
                    report: SpendReport::MetaAds,
                    campaign: "Exemplo".into(),
                    day: october(11),
                    amount: reais(2000),
                }];
                let link = CampaignLink {
                    report: SpendReport::MetaAds,
                    campaign: "Exemplo".into(),
                    channel: kept[0].id,
                };
                spends.import(&reported, &[link]).await.unwrap();
                assert_eq!(
                    spends.import(&reported, &[]).await.unwrap().unchanged,
                    1,
                    "{name}"
                );
                assert_eq!(
                    spends.spent(october(1)..=october(31)).await.unwrap(),
                    vec![ChannelSpend {
                        channel: kept[0].id,
                        amount: reais(7000),
                    }],
                    "{name}"
                );
                let created = affiliate
                    .create_link(&sample_link(program.id, kept[0].id), &SampleTagger)
                    .await
                    .unwrap();
                assert_eq!(
                    created.link.tagged, "https://example.com/afiliado/123?tag=exemplo",
                    "{name}"
                );
                assert_eq!(affiliate.links().await.unwrap().len(), 1, "{name}");
                // Short Links and their clicks arrived in 0.5.0; the sample's
                // Program is on Mercado Livre, whose terms forbid a shortener.
                assert_eq!(
                    created.link.short.as_deref(),
                    since_0_5_0.then_some(SAMPLE_SHORT_LINK),
                    "{name}"
                );
                let ever = chrono::DateTime::<chrono::Utc>::MIN_UTC
                    ..chrono::DateTime::<chrono::Utc>::MAX_UTC;
                let saved: Vec<u64> = affiliate
                    .link_clicks(ever.clone())
                    .await
                    .unwrap()
                    .iter()
                    .map(|link| link.clicks)
                    .collect();
                let saved_clicks = if since_0_5_0 { SAMPLE_CLICKS } else { 0 };
                assert_eq!(
                    saved,
                    if since_0_5_0 {
                        vec![SAMPLE_CLICKS]
                    } else {
                        vec![]
                    },
                    "{name}"
                );
                flags
                    .turn_on(
                        flags
                            .request_turn_on(MERCADO_LIVRE_SHORT_LINK.key)
                            .unwrap()
                            .confirm("sample"),
                    )
                    .await
                    .unwrap();
                let shortened = affiliate
                    .shorten(created.link.id, &SampleShortener)
                    .await
                    .unwrap();
                assert_eq!(
                    shortened.link.short.as_deref(),
                    Some(SAMPLE_SHORT_LINK),
                    "{name}"
                );
                affiliate.read_clicks(&SampleShortener).await.unwrap();
                let clicks = affiliate.link_clicks(ever).await.unwrap();
                assert_eq!(clicks.len(), 1, "{name}");
                // The read adds today's clicks; a sample written today
                // already has them.
                let read_today = clicks[0].clicks - saved_clicks;
                assert!(
                    read_today == SAMPLE_CLICKS || since_0_5_0 && read_today == 0,
                    "{name}"
                );
                // Offer Posts arrived after 0.2.0 too.
                let posts = OfferPosts::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                if posts.posts().await.unwrap().is_empty() {
                    posts
                        .set_template(kept[0].id, SAMPLE_POST_TEMPLATE)
                        .await
                        .unwrap();
                    let draft = posts
                        .draft(
                            &sample_facts(created.link.id, &created.link.tagged),
                            &kept[0],
                        )
                        .await
                        .unwrap();
                    posts.create(&draft).await.unwrap();
                }
                let kept_posts = posts.posts().await.unwrap();
                assert_eq!(kept_posts.len(), 1, "{name}");
                assert_eq!(kept_posts[0].sent, None, "{name}");
                // The queue, posting times, Product links and Sales Events
                // arrived in 0.3.0; older samples start with the defaults.
                let since_0_3_0 = Version::parse(released) >= Version::parse("0.3.0");
                if since_0_3_0 {
                    assert_eq!(kept_posts[0].status, PostStatus::Scheduled, "{name}");
                    assert_eq!(
                        kept_posts[0].scheduled_at,
                        Some(sample_scheduled_at()),
                        "{name}"
                    );
                    assert!(posts.queue_paused().await.unwrap(), "{name}");
                    assert_eq!(kept[0].posting_times, sample_posting_times(), "{name}");
                    let product = products
                        .iter()
                        .find(|product| product.sku.as_str() == SAMPLE_SKU)
                        .unwrap_or_else(|| panic!("{name}"));
                    assert_eq!(
                        affiliate
                            .linked_product(program.id, "Produto de exemplo")
                            .await
                            .unwrap(),
                        Some(product.id),
                        "{name}"
                    );
                } else {
                    assert_eq!(kept_posts[0].status, PostStatus::Draft, "{name}");
                    assert!(!posts.queue_paused().await.unwrap(), "{name}");
                    assert_eq!(kept[0].posting_times, default_posting_times(), "{name}");
                }
                let events = SalesEvents::new(
                    database.clone(),
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                assert_eq!(
                    events.record_defaults().await.unwrap(),
                    !since_0_3_0,
                    "{name}"
                );
                let calendar = events.events(chrono::Utc::now()).await.unwrap();
                assert_eq!(
                    calendar
                        .iter()
                        .any(|event| event.name == SAMPLE_DELETED_EVENT),
                    !since_0_3_0,
                    "{name}"
                );
                let own = calendar
                    .iter()
                    .find(|event| event.name == sample_event().name);
                if since_0_3_0 {
                    let own = own.unwrap_or_else(|| panic!("{name}"));
                    assert_eq!(own.rule, sample_event().rule, "{name}");
                    assert_eq!(own.lead_days, sample_event().lead_days, "{name}");
                    assert_eq!(own.notes, sample_event().notes, "{name}");
                } else {
                    assert!(own.is_none(), "{name}");
                }
                assert_eq!(
                    kept_posts[0].draft.text,
                    "Produto de exemplo por R$ 59,00\n\
                     https://example.com/afiliado/123?tag=exemplo\n\n#publi · link de afiliado",
                    "{name}"
                );
                assert_eq!(
                    posts.template(&kept[0]).await.unwrap(),
                    SAMPLE_POST_TEMPLATE,
                    "{name}"
                );
                // Merge Imports arrived in 0.4.0: older samples have none.
                let merge_import = MergeImport::new(
                    database.clone(),
                    MODULE_MIGRATIONS,
                    MODULE_MERGES,
                    Arc::new(SystemClock),
                    Arc::new(UuidV7Generator),
                );
                let merges = merge_import.merges().await.unwrap();
                let merged_supplier = catalog
                    .suppliers()
                    .await
                    .unwrap()
                    .into_iter()
                    .any(|supplier| supplier.name == SAMPLE_MERGED_SUPPLIER);
                if Version::parse(released) >= Version::parse("0.4.0") {
                    assert_eq!(merges.len(), 1, "{name}");
                    let report = &merges[0].report;
                    let suppliers = report
                        .records
                        .iter()
                        .find(|records| records.noun == "Fornecedor")
                        .unwrap_or_else(|| panic!("{name}: {report:#?}"));
                    assert_eq!(suppliers.new, 1, "{name}");
                    let tax = report
                        .records
                        .iter()
                        .find(|records| records.noun == "Alíquota de imposto")
                        .unwrap_or_else(|| panic!("{name}: {report:#?}"));
                    assert_eq!(tax.conflicts.len(), 1, "{name}");
                    assert_eq!(tax.conflicts[0].winner, Side::Here, "{name}");
                    assert!(tax.conflicts[0].there.changed_at.is_some(), "{name}");
                    assert!(!merges[0].follow_ups.is_empty(), "{name}");
                    assert!(
                        merges[0]
                            .follow_ups
                            .iter()
                            .all(|follow_up| matches!(follow_up, FollowUp::ConnectHere { .. })),
                        "{name}"
                    );
                    assert!(merged_supplier, "{name}");
                } else {
                    assert!(merges.is_empty(), "{name}");
                    assert!(!merged_supplier, "{name}");
                }
                assert_eq!(merge_import.open_unopened().await.unwrap(), None, "{name}");
            });
        }
    }

    #[test]
    fn the_risky_migrations_list_is_json_of_every_risky_one() {
        let expected: Vec<String> = MODULE_MIGRATIONS
            .iter()
            .flat_map(|module| {
                module
                    .migrations
                    .iter()
                    .filter(|migration| migration.risky)
                    .map(|migration| format!("{}:{}", module.module, migration.version))
            })
            .collect();
        let json = risky_migrations_json();
        assert!(json.starts_with('[') && json.ends_with(']'), "{json}");
        for risky in &expected {
            let (module, version) = risky.split_once(':').unwrap();
            assert!(
                json.contains(&format!(
                    r#"{{"module": "{module}", "version": {version}}}"#
                )),
                "{json}"
            );
        }
        if expected.is_empty() {
            assert_eq!(json, "[]");
        }
    }

    #[test]
    fn this_version_reads_as_a_release_version() {
        assert_eq!(this_version().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn every_module_declares_flags_and_reminders_under_distinct_keys() {
        assert!(Registry::new(MODULE_FLAGS).is_ok());
        assert!(Registry::new(MODULE_REMINDERS).is_ok());
    }
}
