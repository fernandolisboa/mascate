//! What the app is made of: an adapter per Platform, and every module within
//! reach of the screens. `main` runs it on the owner's machine; the screen
//! tests run it on a sample database.

use std::sync::Arc;

use gpui_kit::{App, SharedString};
use mascate_affiliate::{CommissionSource, LinkTagger};
use mascate_integrations::{
    AMAZON_LINKS, Amazon, Anthropic, Connection, Connections, Crawler, EDUZZ_LINKS, Eduzz,
    HOTMART_LINKS, Hotmart, Instagram, KIWIFY_LINKS, Kiwify, MONETIZZE_LINKS, Magalu, MercadoLivre,
    Monetizze, Pinterest, ShopeeAffiliates, ShopeeSeller, ShortIo, Telegram,
};
use mascate_kernel::SystemClock;
use mascate_platform::{Build, Environment, SecretStore};

use crate::ads::{AppAdCampaigns, AppProductAds};
use crate::affiliate::{AppAffiliate, CommissionSources};
use crate::affiliate_links::LinkTaggers;
use crate::backups::AppBackups;
use crate::catalog::AppCatalog;
use crate::connections::AppConnections;
use crate::crawlers::{AppCrawlers, CrawledSite};
use crate::finance::AppSalesVolume;
use crate::instagram::AppInstagram;
use crate::listing_copy::AppListingCopy;
use crate::listings::AppListings;
use crate::magalu::AppMagalu;
use crate::mercado_livre::AppMercadoLivre;
use crate::offer_posts::AppOfferPosts;
use crate::orders::AppOrders;
use crate::pinterest::AppPinterest;
use crate::pricing::{AppPricing, AppTaxes};
use crate::promoter_profile::AppPromoterProfiles;
use crate::promotion_channels::AppPromotionChannels;
use crate::promotion_spends::AppPromotionSpends;
use crate::promotions::AppPromotions;
use crate::purchases::AppPurchaseOrders;
use crate::quality::AppQuality;
use crate::questions::AppQuestions;
use crate::reminders::AppReminders;
use crate::repricing::AppRepricing;
use crate::reputation::AppReputation;
use crate::request_writing::AppRequestWriting;
use crate::restricted::AppFlags;
use crate::sales_channels::{AppChannelRanking, ChannelPorts, ChannelRepricing, SalesChannels};
use crate::sales_events::AppSalesEvents;
use crate::shopee::AppShopee;
use crate::shopee_seller::AppShopeeSeller;
use crate::short_io::AppShortIo;
use crate::startup::Started;
use crate::stock::AppInventory;
use crate::stock_mirror::AppStockMirror;
use crate::telegram::AppTelegram;
use crate::{
    amazon, crawlers, eduzz, hotmart, instagram, kiwify, listing_copy, magalu, mercado_livre,
    monetizze, pinterest, shopee, shopee_seller, short_io, telegram,
};

/// One adapter per Platform, all on the same secret store.
pub struct Adapters {
    connections: Arc<Connections>,
    shopee: Arc<ShopeeAffiliates>,
    hotmart: Arc<Hotmart>,
    monetizze: Arc<Monetizze>,
    kiwify: Arc<Kiwify>,
    eduzz: Arc<Eduzz>,
    telegram: Arc<Telegram>,
    amazon: Arc<Amazon>,
    shopee_seller: Arc<ShopeeSeller>,
    magalu: Arc<Magalu>,
    pinterest: Arc<Pinterest>,
    instagram: Arc<Instagram>,
    short_io: Arc<ShortIo>,
    anthropic: Arc<Anthropic>,
    mercado_livre: Arc<MercadoLivre>,
    crawlers: AppCrawlers,
}

impl Adapters {
    /// `environment` names, in a development build, a local stand-in for a
    /// Platform's address.
    pub fn new(build: Build, environment: &Environment, secrets: Arc<dyn SecretStore>) -> Self {
        let connections = Arc::new(Connections::new(secrets.clone()));
        let user_agent = format!("Mascate/{}", env!("CARGO_PKG_VERSION"));
        let shopee = Arc::new(ShopeeAffiliates::new(
            &shopee::api_url(build, environment),
            &user_agent,
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let (hotmart_api, hotmart_auth) = hotmart::urls(build, environment);
        let hotmart = Arc::new(Hotmart::new(
            &hotmart_api,
            &hotmart_auth,
            &user_agent,
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let monetizze = Arc::new(Monetizze::new(
            &monetizze::api_url(build, environment),
            &user_agent,
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let kiwify = Arc::new(Kiwify::new(
            &kiwify::api_url(build, environment),
            &user_agent,
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let eduzz = Arc::new(Eduzz::new(
            &eduzz::api_url(build, environment),
            &user_agent,
            secrets.clone(),
        ));
        let telegram = Arc::new(Telegram::new(
            &telegram::api_url(build, environment),
            &user_agent,
            secrets.clone(),
        ));
        let (amazon_api, amazon_auth) = amazon::urls(build, environment);
        let amazon = Arc::new(Amazon::new(
            &amazon_api,
            &amazon_auth,
            &user_agent,
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let shopee_seller = Arc::new(ShopeeSeller::new(
            &shopee_seller::api_url(build, environment),
            &user_agent,
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let (magalu_api, magalu_id) = magalu::urls(build, environment);
        let magalu = Arc::new(Magalu::new(
            &magalu_api,
            &magalu_id,
            &user_agent,
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let (pinterest_api, pinterest_login) = pinterest::urls(build, environment);
        let pinterest = Arc::new(Pinterest::new(
            &pinterest_api,
            &pinterest_login,
            &user_agent,
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let instagram = Arc::new(Instagram::new(
            &instagram::api_url(build, environment),
            &user_agent,
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let short_io = Arc::new(ShortIo::new(
            &short_io::api_url(build, environment),
            &short_io::statistics_url(build, environment),
            &user_agent,
            secrets.clone(),
        ));
        let anthropic = Arc::new(Anthropic::new(
            &listing_copy::api_url(build, environment),
            &user_agent,
            secrets.clone(),
        ));
        let mercado_livre = Arc::new(
            MercadoLivre::new(
                &mercado_livre::api_url(build, environment),
                &user_agent,
                secrets,
                Arc::new(SystemClock),
            )
            .with_payments_api(&mercado_livre::payments_api_url(build, environment))
            .with_authorization_page(&mercado_livre::authorization_page(build, environment)),
        );
        // The engine exists from the start so its memory and breakers outlive
        // each screen; no crawler is built until its flag is on.
        let crawlers = AppCrawlers {
            engine: Arc::new(Crawler::new(&user_agent, Arc::new(SystemClock))),
            sites: CrawledSite::all(build, environment),
            hotmart_vitrine: crawlers::hotmart_vitrine(build, environment),
        };
        Self {
            connections,
            shopee,
            hotmart,
            monetizze,
            kiwify,
            eduzz,
            telegram,
            amazon,
            shopee_seller,
            magalu,
            pinterest,
            instagram,
            short_io,
            anthropic,
            mercado_livre,
            crawlers,
        }
    }

    /// Puts what works without the database within reach of the screens.
    pub fn install(&self, cx: &mut App) {
        cx.set_global(AppConnections(self.connections.clone()));
        cx.set_global(SalesChannels(vec![
            ChannelPorts {
                connection: Connection::MercadoLivre,
                listings: self.mercado_livre.clone(),
                orders: Some(self.mercado_livre.clone()),
                billing: Some(self.mercado_livre.clone()),
                payments: Some(self.mercado_livre.clone()),
                labels: Some(self.mercado_livre.clone()),
                shipments: None,
                publisher: Some(self.mercado_livre.clone()),
                // Mercado Livre reprices the listing itself within the
                // limits.
                repricing: Some(ChannelRepricing::Automation(self.mercado_livre.clone())),
                quality: Some(self.mercado_livre.clone()),
                promotions: Some(self.mercado_livre.clone()),
                // Product Ads.
                ads: Some(self.mercado_livre.clone()),
                // On-Order Listings' days to be ready.
                availability: Some(self.mercado_livre.clone()),
            },
            // The owner sends Amazon's Orders by a carrier of their
            // own and confirms each shipment here: no label to download.
            ChannelPorts {
                connection: Connection::Amazon,
                listings: self.amazon.clone(),
                orders: Some(self.amazon.clone()),
                billing: Some(self.amazon.clone()),
                payments: None,
                labels: None,
                shipments: Some(self.amazon.clone()),
                // A draft goes up as an offer on an ASIN found by the
                // GTIN.
                publisher: Some(self.amazon.clone()),
                // The app follows the featured offer after each Sync.
                repricing: Some(ChannelRepricing::FeaturedOffer(self.amazon.clone())),
                // The listing's issues; Amazon gives no score.
                quality: Some(self.amazon.clone()),
                // Amazon offers sellers no Promotion by its API, and its
                // Ads API is apart from SP-API (ADR 0036).
                promotions: None,
                ads: None,
                availability: None,
            },
            // Shopee prints the label once the shipment is arranged, and
            // the label arranges it: no shipment to confirm.
            ChannelPorts {
                connection: Connection::ShopeeSeller,
                listings: self.shopee_seller.clone(),
                orders: Some(self.shopee_seller.clone()),
                billing: Some(self.shopee_seller.clone()),
                payments: Some(self.shopee_seller.clone()),
                labels: Some(self.shopee_seller.clone()),
                shipments: None,
                // A draft goes up with its pictures, then its models.
                publisher: Some(self.shopee_seller.clone()),
                // Shopee and Magalu tell no competitor's price.
                repricing: None,
                // The listings with issues and the shop's performance.
                quality: Some(self.shopee_seller.clone()),
                // The owner's discounts.
                promotions: Some(self.shopee_seller.clone()),
                // Shopee Ads, read once Shopee grants the permission.
                ads: Some(self.shopee_seller.clone()),
                availability: None,
            },
            // The owner sends the NF-e and ships in Magalu's panel:
            // nothing to print or confirm here. Publishing is out of the
            // epic.
            ChannelPorts {
                connection: Connection::Magalu,
                listings: self.magalu.clone(),
                orders: Some(self.magalu.clone()),
                billing: Some(self.magalu.clone()),
                payments: None,
                labels: None,
                shipments: None,
                publisher: None,
                repricing: None,
                // Magalu's API tells no listing quality and offers
                // sellers no Promotion, and Magalu Ads has no public API.
                quality: None,
                promotions: None,
                ads: None,
                availability: None,
            },
        ]));
        cx.set_global(AppShopeeSeller(self.shopee_seller.clone()));
        cx.set_global(AppMagalu(self.magalu.clone()));
        cx.set_global(AppMercadoLivre(self.mercado_livre.clone()));
        cx.set_global(AppShopee(self.shopee.clone()));
        cx.set_global(AppTelegram(self.telegram.clone()));
        cx.set_global(AppPinterest(self.pinterest.clone()));
        cx.set_global(AppInstagram(self.instagram.clone()));
        cx.set_global(AppShortIo(self.short_io.clone()));
    }
}

/// Puts what the ready database holds within reach of the screens.
pub fn install(started: &Started, adapters: &Adapters, user: SharedString, cx: &mut App) {
    cx.set_global(AppFlags {
        flags: started.flags.clone(),
        user,
    });
    cx.set_global(AppReminders(started.reminders.clone()));
    cx.set_global(AppAffiliate(started.affiliate.clone()));
    cx.set_global(CommissionSources(vec![
        (
            Connection::Hotmart,
            adapters.hotmart.clone() as Arc<dyn CommissionSource>,
        ),
        (
            Connection::ShopeeAffiliates,
            adapters.shopee.clone() as Arc<dyn CommissionSource>,
        ),
        (
            Connection::Monetizze,
            adapters.monetizze.clone() as Arc<dyn CommissionSource>,
        ),
        (
            Connection::Kiwify,
            adapters.kiwify.clone() as Arc<dyn CommissionSource>,
        ),
        (
            Connection::Eduzz,
            adapters.eduzz.clone() as Arc<dyn CommissionSource>,
        ),
    ]));
    cx.set_global(LinkTaggers(
        [
            HOTMART_LINKS,
            KIWIFY_LINKS,
            MONETIZZE_LINKS,
            EDUZZ_LINKS,
            AMAZON_LINKS,
        ]
        .into_iter()
        .map(|tagger| Arc::new(tagger) as Arc<dyn LinkTagger>)
        .chain([adapters.shopee.clone() as Arc<dyn LinkTagger>])
        .collect(),
    ));
    cx.set_global(AppPromotionChannels(started.promotion_channels.clone()));
    cx.set_global(AppPromoterProfiles(started.promoter_profiles.clone()));
    cx.set_global(AppPromotionSpends(started.promotion_spends.clone()));
    cx.set_global(AppOfferPosts(started.offer_posts.clone()));
    cx.set_global(AppSalesEvents(started.sales_events.clone()));
    cx.set_global(AppCatalog(started.catalog.clone()));
    cx.set_global(adapters.crawlers.clone());
    cx.set_global(AppTaxes(started.taxes.clone()));
    cx.set_global(AppSalesVolume(started.sales_volume.clone()));
    cx.set_global(AppPricing(started.pricing.clone()));
    cx.set_global(AppInventory(started.inventory.clone()));
    cx.set_global(AppPurchaseOrders(started.purchase_orders.clone()));
    cx.set_global(AppListings(started.listings.clone()));
    cx.set_global(AppStockMirror(started.stock_mirror.clone()));
    cx.set_global(AppChannelRanking(started.channel_ranking.clone()));
    cx.set_global(AppOrders(started.orders.clone()));
    cx.set_global(AppQuality(started.quality.clone()));
    cx.set_global(AppListingCopy {
        copy: started.listing_copy.clone(),
        writer: adapters.anthropic.clone(),
    });
    cx.set_global(AppRequestWriting(started.request_writing.clone()));
    cx.set_global(AppQuestions {
        questions: started.questions.clone(),
        templates: started.reply_templates.clone(),
    });
    cx.set_global(AppReputation(started.reputation.clone()));
    cx.set_global(AppPromotions(started.promotions.clone()));
    cx.set_global(AppRepricing(started.repricing.clone()));
    cx.set_global(AppProductAds(started.product_ads.clone()));
    cx.set_global(AppAdCampaigns(started.ad_campaigns.clone()));
    cx.set_global(AppBackups {
        backups: started.backups.clone(),
        merge_import: started.merge_import.clone(),
        settings: started.backup_settings.clone(),
        restore: started.restore.clone(),
        merged: started.merged.clone(),
    });
}
