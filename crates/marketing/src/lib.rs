//! Marketing: Listing quality and shop performance, questions, reputation, Promotions, Ads cost
//! and Ad Campaigns, Listing Copy,
//! Promotion Channels with their Promotion Spends and Offer Posts with their Pitch and the Result Promises they are warned of, published through a destination's port
//! now or from the queue at a time the owner confirmed, the Sales Events
//! calendar they are planned around, and the Promoter Profile compared with what a producer asks, which the writer reads and
//! answers with the texts of an Affiliation Request.

mod ad_groups;
mod ads;
mod campaigns;
mod channels;
mod copy;
mod merge;
mod numbers;
mod offer_posts;
mod performance;
mod pitch;
mod plan_practices;
mod producer_asks;
mod profile_match;
mod promises;
mod promoter_profile;
mod promotion_spends;
mod publishing;
mod quality;
mod questions;
mod queue;
mod replies;
mod reputation;
mod request_texts;
mod sales_channels;
mod sales_events;

pub use ad_groups::{
    AdChange, AdChangeKind, AdGroupKind, AdRequest, AdState, AdStatus, ChannelAdGroup, ConfirmedAd,
};
pub use ads::{
    ADS_HISTORY_DAYS, ADS_REFRESH_MINUTES, ADS_SETTLE_DAYS, AdDay, AdMetrics, AdsError, AdsReport,
    AdsSync, AdsSyncState, AdvertisedListing, AdvertisedProducts, CampaignAds, CampaignStatus,
    ChannelAd, ChannelAds, ChannelCampaign, ProductAds, ProductRoas,
};
pub use campaigns::{
    AdCampaigns, BudgetSpend, CampaignChange, CampaignPlan, CampaignProduct, CampaignRequest,
    CampaignStrategy, ChannelAdCampaigns, ConfirmedCampaign, DAILY_BUDGETS_IN_A_MONTH,
    DEFAULT_MAXIMUM_DAILY_BUDGET, LossToAccept, MAX_TARGET_ROAS, MIN_TARGET_ROAS,
    MOST_DAILY_BUDGETS_IN_A_DAY, suggested_target,
};
pub use channels::{
    CHANNEL_NAME_MAX_CHARS, CHANNEL_TAG_MAX_CHARS, ChannelError, ChannelKind, NewPromotionChannel,
    PinterestBoard, PromotionChannel, PromotionChannels, suggested_tag,
};
pub use copy::{
    BriefAttribute, COPY_INSTRUCTIONS, CategoryRules, CopyBrief, CopyChannel, CopyError, CopyField,
    CopyProblem, CopyRequest, CopySettings, CopyShape, CopyWriter, DEFAULT_COPY_MODEL,
    GeneratedCopy, ListingCopy, MODEL_MAX_CHARS, Written, WrittenCopy, check_copy,
};
pub use merge::MERGE;
pub use numbers::typed_people;
pub use offer_posts::{
    DISCLOSURE, DISCLOSURE_WINDOW_DAYS, INSTAGRAM_LIMITS, OfferFacts, OfferPost, OfferPosts,
    OfferPrice, PINTEREST_LIMITS, POST_BEFORE, POST_DISCOUNT, POST_LINK, POST_PITCH, POST_PRICE,
    POST_PRICE_TIME, POST_PRODUCT, POST_VARIABLES, PRICE_NOTICE, PostDraft, PostError, PostImage,
    PostLimits, PostProblem, PostStatus, SentPost, TELEGRAM_LIMITS, check_post, default_template,
    discount, has_disclosure, post_limits, price_time,
};
pub use performance::{
    ChannelPerformance, Comparator, MetricGroup, MetricTarget, MetricUnit, PerformanceMetric,
    PerformanceRating, ShopPerformance,
};
pub use pitch::{
    PITCH_INSTRUCTIONS, PITCH_MAX_CHARS, PitchError, PitchProblem, PitchedDraft, check_pitch,
};
pub use plan_practices::{PlanPractice, PlanStanding, practices_in};
pub use producer_asks::{
    PRODUCER_TEXT_MAX_CHARS, ProducerAsk, READING_INSTRUCTIONS, ReadAsks, ReadError, RequestWriting,
};
pub use profile_match::{Coverage, Doubt, Gap, ProfileAsk, ProfileFact, compare};
pub use promises::{PromiseKind, PromiseSource, ResultPromise, promises_in};
pub use promoter_profile::{
    ADDRESS_MAX_CHARS, AUDIENCE_GOOD_FOR_DAYS, Audience, CHANNEL_POSTS_MAX_CHARS, ChannelFacts,
    NICHES_MAX_CHARS, PROFILE_TEXT_MAX_CHARS, ProfileAbout, ProfileChannel, ProfileError,
    ProfileField, PromoterProfile, PromoterProfiles, grouped,
};
pub use promotion_spends::{
    CampaignLink, ImportedSpends, NewPromotionSpend, PromotionSpend, PromotionSpends,
    ReportedSpend, SavedSpend, SpendError, SpendOrigin, SpendReport,
};
pub use publishing::{
    ConfirmedPost, DestinationCheck, DestinationStanding, PostDestination, PostFate,
    PublishFailure, PublishRequest, PublishedPost,
};
pub use quality::{
    ActionKind, ChannelQuality, IMPACT_DAYS, ListedItem, ListingQuality, QualityAction,
    QualityError, QualityLevel, QualityRow, QualitySource, QualitySync, Rating, Score,
};
pub use questions::{
    AnswerRequest, ChannelAnswer, ChannelQuestion, ChannelQuestions, ConfirmedAnswer, Question,
    QuestionError, QuestionStatus, QuestionSync, Questions, SentAnswer,
};
pub use queue::{
    CHAT_SPACING, DestinationLimit, INSTAGRAM_POSTS_PER_DAY, LATE_AFTER_MINUTES,
    PINTEREST_POSTS_PER_DAY, PRICE_KEEPS_HOURS, PostDestinations, PostQueue, PostTime,
    QUOTA_RECHECK_MINUTES, QueueRound, RATE_LIMIT_WAIT_MINUTES, default_posting_times,
    next_free_time,
};
pub use replies::{
    ANSWER_MAX_CHARS, Contact, DEADLINE_VARIABLE, MAX_DISPATCH_DAYS, NewReplyTemplate,
    PRODUCT_VARIABLE, QuestionSettings, ReplyProblem, ReplyTemplate, ReplyTemplates,
    TEMPLATE_NAME_MAX_CHARS, check_answer, contact_in, contacts_in,
};
pub use reputation::{
    ArrivedReview, ChannelReputation, ChannelReview, GreenAtRisk, LOW_RATING, ListingReviews,
    LowReview, MetricReading, MetricStanding, PRODUCT_ADS_MIN_SALES, ProductReviews,
    REFRESH_MINUTES, Reputation, ReputationColor, ReputationError, ReputationMetric,
    ReputationSource, ReputationStanding, ReputationSync, ReviewedItem, SellerTool,
};
pub use request_texts::{
    BriefAsk, PLAN_MAX_CHARS, POST_MAX_CHARS, ProfileClaim, REQUEST_INSTRUCTIONS,
    REQUEST_MESSAGE_MAX_CHARS, RequestBrief, RequestField, RequestProblem, RequestTextError,
    SAMPLE_POSTS_MAX, TextProblem, WrittenRequest, WrittenTexts, check_request, follow_up_message,
    template_message,
};
pub use sales_events::{
    DateRule, EVENT_NAME_MAX_CHARS, EVENT_NOTES_MAX_CHARS, EventError, MAX_DAYS_AFTER_THANKSGIVING,
    MAX_LEAD_DAYS, NewSalesEvent, SalesEvent, SalesEvents, UpcomingEvent, default_sales_events,
};

use mascate_platform::{
    Flag, FlagKind, ModuleMigrations, Phase, Reminder, ReminderShows, ReminderTopic,
};

/// Answering a buyer's question on Mercado Livre without the owner
/// confirming the answer first.
pub const AUTO_ANSWER_QUESTIONS: Flag = Flag {
    key: "marketing.auto_answer_questions",
    name: "Resposta automática de perguntas no Mercado Livre",
    kind: FlagKind::ProductChoice,
    phase: Phase::One,
    reason: "Os termos do Mercado Livre permitem, mas você decidiu que toda resposta a \
             comprador só sai depois da sua confirmação.",
    risk: "Uma resposta errada ou fora de contexto chega ao comprador sem revisão e fica \
           pública no anúncio.",
};

/// This module's flags.
pub const FLAGS: &[Flag] = &[AUTO_ANSWER_QUESTIONS];

/// This module's own tables.
pub const MIGRATIONS: ModuleMigrations = ModuleMigrations {
    module: "marketing",
    migrations: &[
        quality::CREATE_LISTING_QUALITY,
        questions::CREATE_QUESTIONS,
        reputation::CREATE_REPUTATION,
        ads::CREATE_PRODUCT_ADS,
        copy::CREATE_COPY_SETTINGS,
        channels::CREATE_PROMOTION_CHANNELS,
        offer_posts::CREATE_OFFER_POSTS,
        publishing::PUBLISH_OFFER_POSTS,
        queue::SCHEDULE_OFFER_POSTS,
        sales_events::CREATE_SALES_EVENTS,
        sales_channels::ADD_SALES_CHANNELS,
        channels::ADD_PINTEREST_BOARDS,
        campaigns::MANAGE_AD_CAMPAIGNS,
        ad_groups::KEEP_AD_GROUPS,
        ads::SYNC_ADS_BY_CHANNEL,
        promotion_spends::CREATE_PROMOTION_SPENDS,
        promoter_profile::CREATE_PROMOTER_PROFILE,
    ],
};

pub const AD_DISCLOSURE: Reminder = Reminder {
    key: "marketing.ad_disclosure",
    topic: ReminderTopic::Legal,
    title: "Identifique a publicidade nos posts de afiliado",
    text: "Um post sem #publi saiu nos últimos 30 dias. Post com link de afiliado é \
           publicidade, e o CONAR pede que ela seja identificada: deixe \"#publi · link de \
           afiliado\" no fim, como o app sugere. O app continua funcionando do mesmo jeito.",
    reappears_after_days: 30,
    shows: ReminderShows::WhenRaised,
};

/// This module's Reminders.
pub const REMINDERS: &[Reminder] = &[AD_DISCLOSURE];
