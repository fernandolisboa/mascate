//! The database each release leaves behind (ADR 0010): one of everything the
//! app saves, which later versions migrate in tests.

use mascate_affiliate::{
    AffiliatePlatform, Affiliation, CommissionStatus, DayClicks, FoundProspect, LinkShortener,
    LinkTagger, MERCADO_LIVRE_SHORT_LINK, ManualCommission, ManualPayout, NewAffiliateLink,
    NewProgram, NewRequirement, Practice, ProductFormat, Promotion, PromotionRules, RequestTexts,
    RequirementKind, Shortened, SignalOrigin, Signals, Standing, Support, TagRefusal,
    prospect_key_of,
};
use mascate_catalog::{
    DemandCategory, DiscoverySettings, FoundOffer, FoundShop, MascateCategoryDraft,
    NewSupplierOffer, ProductSource,
};
use mascate_commerce::{
    Buyer, ChannelCategory, ChannelListing, ChannelOffer, ChannelOrder, ChannelOrderLine,
    ChannelOrders, ChannelPromotion, ChannelPromotions, ChannelStock, FeeBasis, Listing,
    ListingAvailability, ListingStatus, NewPurchaseLine, NewPurchaseOrder, OfferToJoin,
    OnOrderTerms, OnSalesChannel, OrderStatus, PromotionKind, PromotionPlan, PromotionStatus,
    Receiving, SaleFee, SalesChannel, Shipment, ShipmentStatus,
};
use mascate_integrations::Connections;
use mascate_inventory::{HOME_LOCATION, StockAdjustment};
use mascate_kernel::{
    Clock, Currency, ListingType, Money, Percentage, PlatformError, RecordId, Roas,
    SalesChannelKind, Timestamp,
};
use mascate_marketing::{
    AdGroupKind, AdMetrics, AdStatus, Audience, CampaignLink, CampaignStatus, CampaignStrategy,
    ChannelAd, ChannelAdGroup, ChannelAds, ChannelCampaign, ChannelFacts, ChannelKind,
    ChannelQuality, ChannelQuestion, ChannelQuestions, ChannelReputation, ChannelReview, DateRule,
    ListingReviews, MetricReading, NewPromotionChannel, NewPromotionSpend, NewReplyTemplate,
    NewSalesEvent, OfferFacts, OfferPrice, PinterestBoard, PostTime, ProfileAbout, QualityLevel,
    QualitySource, QuestionStatus, ReportedSpend, ReputationColor, ReputationSource, Score,
    SpendReport,
};
use mascate_platform::testing::MemorySecretStore;
use mascate_platform::{
    LayoutId, TextSize, UiTheme, UiThemePreference, save_appearance, save_window_size,
    save_work_context,
};

use super::*;

/// The buyer of the sample's Orders, since 0.7.0.
pub(super) const SAMPLE_BUYER: &str = "COMPRADOR.EXEMPLO";
pub(super) const SAMPLE_SKU: &str = "EXEMPLO-001";
const SAMPLE_ORDERED: u32 = 3;
pub(super) const SAMPLE_RECEIVED: u32 = 2;
pub(super) const SAMPLE_LOST: u32 = 1;
pub(super) const SAMPLE_REORDER_POINT: u32 = 5;
pub(super) const SAMPLE_TAX_PERCENT: u32 = 6;
const SAMPLE_OTHER_TAX_PERCENT: u32 = 7;
pub(super) const SAMPLE_MERGED_SUPPLIER: &str = "Loja do outro computador";

pub(super) fn sample_discovery_settings() -> DiscoverySettings {
    DiscoverySettings {
        listing_type: ListingType::Premium,
        estimated_fee: Percentage::new(17.into()).unwrap(),
        estimated_shipping: Money::new(25.into(), Currency::Brl),
    }
}

pub(super) fn sample_listing() -> ChannelListing {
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
pub(super) fn sample_shopee_listing() -> ChannelListing {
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

pub(super) fn sample_shopee_price() -> Money {
    Money::new(62.into(), Currency::Brl)
}

/// A Sales Channel with its sample listing only.
#[derive(Clone, Copy)]
pub(super) enum SampleChannel {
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
pub(super) fn sample_on_order_terms() -> OnOrderTerms {
    OnOrderTerms {
        availability_days: 15,
        accepted_orders: 2,
    }
}

/// More than the sample's stock on hand, so the sale waits for a
/// purchase.
pub(super) const SAMPLE_SOLD_ON_ORDER: u32 = 2;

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
            nickname: Some(SAMPLE_BUYER.into()),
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

pub(super) fn sample_quality() -> ChannelQuality {
    ChannelQuality {
        score: Some(Score {
            points: 48,
            level: QualityLevel::Basic,
        }),
        pending: Vec::new(),
    }
}

/// Rates every listing like the sample, on Mercado Livre.
pub(super) struct SampleQuality;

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

pub(super) fn sample_question() -> ChannelQuestion {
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
pub(super) struct SampleQuestions;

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

pub(super) fn sample_reputation() -> ChannelReputation {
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
pub(super) struct SampleReputation;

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
pub(super) fn sample_campaign() -> ChannelCampaign {
    ChannelCampaign {
        budget: Some(Money::new(10.into(), Currency::Brl)),
        strategy: Some(CampaignStrategy::Profitability),
        target: Roas::new(4.into()),
        ..ChannelCampaign::named("1", "Campanha de exemplo", CampaignStatus::Active)
    }
}

/// One campaign advertising the sample listing, R$ 2,50 a day.
pub(super) struct SampleAds;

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
pub(super) fn sample_ad_group() -> ChannelAdGroup {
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
pub(super) fn sample_maximum_daily_budget() -> Money {
    Money::new(30.into(), Currency::Brl)
}

/// The sample listing with a price discount, and nothing else.
pub(super) struct SamplePromotions;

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

pub(super) fn sample_commission() -> ManualCommission {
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
pub(super) fn sample_rules() -> PromotionRules {
    let mut rules = PromotionRules::all(Standing::Unknown)
        .with(Practice::PaidSearch, Standing::Forbidden)
        .with(Practice::BoostedPosts, Standing::Allowed);
    rules.brand_keywords = vec!["mercado livre".into()];
    rules
}

/// What 0.6.0 saves: a Program added before its first sale.
pub(super) fn sample_added_program() -> NewProgram {
    NewProgram {
        platform: AffiliatePlatform::Kiwify,
        name: "Curso guardado".into(),
        product: "Curso guardado".into(),
    }
}

/// What 0.10.0 saves: the window as the owner left it.
pub(super) const SAMPLE_WINDOW_SIZE: WindowSize = WindowSize {
    width: 1280,
    height: 800,
    maximized: true,
};

/// What 0.10.0 saves: the owner's Promoter Profile.
pub(super) fn sample_profile() -> ProfileAbout {
    ProfileAbout {
        introduction: "Divulgo o que uso em casa.".into(),
        niches: vec!["culinária".into(), "casa".into()],
        experience: "Dois anos como afiliado.".into(),
        results: "120 vendas na Hotmart.".into(),
    }
}

/// What 0.10.0 saves: what the profile says of the sample's channel.
pub(super) fn sample_channel_facts() -> ChannelFacts {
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
pub(super) fn sample_vitrine_prospect() -> FoundProspect {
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
pub(super) fn sample_market_signals() -> Signals {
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
pub(super) const SAMPLE_TYPED_SUPPORT: Support = Support::Good;

pub(super) const SAMPLE_REQUEST_MESSAGE: &str = "Olá! Divulgo receitas e quero divulgar o seu kit.";
pub(super) const SAMPLE_REQUEST_PLAN: &str = "- Receitas nos Reels com o kit";
pub(super) const SAMPLE_REQUIREMENT: &str = "Perfil ativo no Instagram";

/// What 0.8.0 saves: a Monetizze product read from its market, which
/// the owner chose to promote.
pub(super) fn sample_chosen_prospect() -> FoundProspect {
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
        key: prospect_key_of("https://dashboard.kiwify.com.br/marketplace/AbC123?ref=x").unwrap(),
        name: "Planilha de finanças".into(),
        signals: Signals {
            commission_rate: Some(Percentage::new(10.into()).unwrap()),
            ..Signals::default()
        },
    }
}

const SAMPLE_DISMISSED_REASON: &str = "Comissão baixa";

/// What 0.6.0 saves: the Work Context the owner picked.
pub(super) const SAMPLE_WORK_CONTEXT: WorkContext = WorkContext::Shopee;

pub(super) fn september(day: u32) -> chrono::NaiveDate {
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
pub(super) fn sample_reported_spend() -> ReportedSpend {
    ReportedSpend {
        report: SpendReport::GoogleAds,
        campaign: SAMPLE_SPEND_CAMPAIGN.into(),
        day: september(20),
        amount: Money::new(rust_decimal::Decimal::new(1234, 2), Currency::Brl),
    }
}

pub(super) fn sample_channel() -> NewPromotionChannel {
    NewPromotionChannel {
        name: "Canal de exemplo".into(),
        kind: ChannelKind::TelegramChannel,
        default_tag: "exemplo".into(),
        keywords: Vec::new(),
        telegram_chat: Some("@canaldeexemplo".into()),
    }
}

/// What 0.5.0 saves: a Pinterest channel with its board picked.
pub(super) fn sample_pinterest_channel() -> NewPromotionChannel {
    NewPromotionChannel {
        name: "Pinterest de exemplo".into(),
        kind: ChannelKind::Pinterest,
        default_tag: "pinterest".into(),
        keywords: Vec::new(),
        telegram_chat: None,
    }
}

pub(super) fn sample_board() -> PinterestBoard {
    PinterestBoard {
        id: "987654321012345678".into(),
        name: "Achados da semana".into(),
    }
}

pub(super) fn sample_link(program: RecordId, channel: RecordId) -> NewAffiliateLink {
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
pub(super) struct SampleTagger;

impl LinkTagger for SampleTagger {
    fn platform(&self) -> AffiliatePlatform {
        AffiliatePlatform::MercadoLivre
    }

    fn tag(&self, link: &str, tag: &str) -> Result<String, TagRefusal> {
        Ok(format!("{link}?tag={tag}"))
    }
}

pub(super) const SAMPLE_SHORT_LINK: &str = "https://exemplo.short.gy/exemplo1";

/// Shortens every link to the same sample Short Link.
pub(super) struct SampleShortener;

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

pub(super) const SAMPLE_CLICKS: u64 = 3;

pub(super) const SAMPLE_POST_TEMPLATE: &str = "{produto} por {preco}\n{link}";

pub(super) fn sample_facts(link: RecordId, tagged: &str) -> OfferFacts {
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

pub(super) fn sample_posting_times() -> Vec<chrono::NaiveTime> {
    vec![
        chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
        chrono::NaiveTime::from_hms_opt(19, 30, 0).unwrap(),
    ]
}

/// Far enough ahead that writing the sample never finds it past.
pub(super) fn sample_scheduled_at() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339("2099-01-02T12:00:00-03:00")
        .unwrap()
        .with_timezone(&chrono::Utc)
}

pub(super) fn sample_event() -> NewSalesEvent {
    NewSalesEvent {
        name: "Aniversário da loja".into(),
        rule: DateRule::Yearly { day: 8, month: 7 },
        lead_days: 10,
        notes: "Cupom de 10% no canal".into(),
    }
}

/// The default Sales Event the sample deletes, which never comes back.
pub(super) const SAMPLE_DELETED_EVENT: &str = "Cyber Monday";

pub(super) fn sample_payout() -> ManualPayout {
    ManualPayout {
        platform: AffiliatePlatform::MercadoLivre,
        paid_at: chrono::DateTime::parse_from_rfc3339("2026-10-10T00:00:00-03:00")
            .unwrap()
            .with_timezone(&chrono::Utc),
        amount: Money::new(rust_decimal::Decimal::new(1200, 2), Currency::Brl),
    }
}

pub(super) fn sample_template() -> NewReplyTemplate {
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
pub(super) fn sample_mascate_category() -> MascateCategoryDraft {
    MascateCategoryDraft {
        name: sample_category().name,
        channel_categories: vec![sample_category()],
        keywords: Vec::new(),
    }
}

/// What 0.9.0 saves: a Mascate Category that joins categories of
/// different branches and narrows them with keywords.
pub(super) fn sample_keyword_category() -> MascateCategoryDraft {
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
pub(super) fn sample_mercado_livre_offer() -> FoundOffer {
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
pub(super) fn released_databases() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/released-databases")
}

/// Run in the release PR: `cargo test -p mascate -- --ignored
/// write_this_versions_sample_database`, then commit the file.
#[test]
#[ignore = "writes the sample database of a release"]
fn write_this_versions_sample_database() {
    let path = released_databases().join(format!("{}.db", env!("CARGO_PKG_VERSION")));
    let _ = std::fs::remove_file(&path);
    write_sample(&path);
}

/// Saves one of everything the app keeps in a new database at `path`.
pub fn write_sample(path: &Path) {
    let scratch = tempfile::tempdir().unwrap();
    let scratch = scratch.path();
    block_on(async {
        let database = open(path, scratch).await.unwrap().database;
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
        save_window_size(&database, clock.as_ref(), ids.as_ref(), SAMPLE_WINDOW_SIZE)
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
            scratch.join("produtos"),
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
            scratch.join("backups"),
            clock,
            ids,
        );
        merge_another_computers_copy(&database, &backups, &catalog, scratch).await;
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
pub(super) async fn ask_for_affiliation(affiliate: &Affiliate, program: RecordId) {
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
pub(super) async fn listing_on(listings: &Listings, channel: SalesChannelKind) -> Option<Listing> {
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
    scratch: &Path,
) {
    let other = scratch.join("mascate-outro-computador.db");
    database
        .connection()
        .execute("VACUUM INTO ?1", [other.to_str().unwrap()])
        .await
        .unwrap();
    {
        let other = open(&other, scratch).await.unwrap().database;
        Catalog::new(
            other.clone(),
            scratch.join("produtos-do-outro"),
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
