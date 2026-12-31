//! Every published version's database opens in this one.

use chrono::{TimeDelta, Utc};
use mascate_affiliate::{
    AffiliatePlatform, CommissionFilter, MERCADO_LIVRE_SHORT_LINK, ManualCommission, NewProgram,
    PromotionRules, RequestStatus, SignalKind, SignalOrigin, Signals,
};
use mascate_catalog::{DemandCategory, MascateCategoryDraft, OpportunityFilter, ProductSource};
use mascate_commerce::{PriceChangeReason, PurchaseOrderStatus};
use mascate_inventory::LowStock;
use mascate_kernel::testing::ManualClock;
use mascate_kernel::{ChannelSpend, Currency, Money, Percentage, RecordId, SalesChannelKind};
use mascate_marketing::{
    CampaignLink, ChannelKind, CopySettings, DEFAULT_MAXIMUM_DAILY_BUDGET, ListedItem,
    NewPromotionSpend, PostStatus, ProfileAbout, Rating, ReportedSpend, SpendReport,
    default_posting_times,
};
use mascate_platform::{
    FollowUp, LayoutId, Side, TextSize, UiTheme, UiThemePreference, migrate,
    stage_restore_without_backup,
};

use super::sample_database::*;
use super::*;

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
            // So did the window's size: older samples open at the first
            // one.
            assert_eq!(
                load_window_size(&database).await.unwrap(),
                since_0_10_0.then_some(SAMPLE_WINDOW_SIZE),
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
            let ever =
                chrono::DateTime::<chrono::Utc>::MIN_UTC..chrono::DateTime::<chrono::Utc>::MAX_UTC;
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
            let ever =
                chrono::DateTime::<chrono::Utc>::MIN_UTC..chrono::DateTime::<chrono::Utc>::MAX_UTC;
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

/// A Backup of any published version loses the buyer data past its time
/// (ADR 0043), whatever its tables looked like then, and still restores.
#[test]
fn the_backups_of_every_released_version_lose_their_expired_buyer_data() {
    let holds_buyer = |file: &Path| {
        std::fs::read(file)
            .unwrap()
            .windows(SAMPLE_BUYER.len())
            .any(|bytes| bytes == SAMPLE_BUYER.as_bytes())
    };
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("backups");
    std::fs::create_dir(&folder).unwrap();
    let mut backups_taken = Vec::new();
    for sample in std::fs::read_dir(released_databases()).unwrap() {
        let sample = sample.unwrap().path();
        if sample
            .extension()
            .is_some_and(|extension| extension == "db")
        {
            let minute = backups_taken.len();
            let backup = folder.join(format!("mascate-20260101-12{minute:02}00.000Z.db"));
            std::fs::copy(&sample, &backup).unwrap();
            backups_taken.push(backup);
        }
    }
    let with_buyer = backups_taken
        .iter()
        .filter(|file| holds_buyer(file))
        .count();
    assert!(with_buyer > 0);
    // Long after the newest sample's sales.
    let clock = Arc::new(ManualClock::at(Utc::now() + TimeDelta::days(400)));
    block_on(async {
        let path = dir.path().join("mascate.db");
        let database = Arc::new(Database::open(&path).await.unwrap());
        migrate(&database, clock.as_ref(), MODULE_MIGRATIONS)
            .await
            .unwrap();
        let ids = Arc::new(UuidV7Generator);
        let inventory = Arc::new(Inventory::new(database.clone(), clock.clone(), ids.clone()));
        let orders = Orders::new(database.clone(), inventory, clock.clone(), ids.clone());
        let backups = Backups::new(database, MODULE_MIGRATIONS, folder, clock, ids);

        let erased = orders.erase_expired_buyer_data_in(&backups).await.unwrap();

        assert_eq!(erased, with_buyer);
        let other = dir.path().join("other.db");
        for backup in &backups_taken {
            let name = backup.display();
            assert!(!holds_buyer(backup), "{name}");
            stage_restore_without_backup(&other, MODULE_MIGRATIONS, backup)
                .await
                .unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    });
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
