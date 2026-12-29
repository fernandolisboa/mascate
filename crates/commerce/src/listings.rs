//! Listings (#15): the owner's listings in the Sales Channel, read by a Sync,
//! and the Product each one sells. The Sales Channel is a port the Platform
//! adapters implement (ADR 0013). A listing with variations (colour, size)
//! becomes one Listing per variation, since each sells its own Product.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use chrono::TimeDelta;
use libsql::{Connection, Row, TransactionBehavior, params};
use mascate_inventory::InventoryError;
use mascate_kernel::{
    Clock, IdGenerator, ListingType, Money, PlatformError, RecordId, SalesChannelKind, Timestamp,
    fold, folded_words,
};
use mascate_platform::{Database, Migration, StoredRow, StoredValueError, stored};
use rust_decimal::Decimal;

use crate::repricing::{automated_items, record_price_change, repricing_ways};
use crate::stock_mirror::record_stock_sent;
use crate::{ChannelCategory, ChecklistItem, FeeBasis, OnSalesChannel, PriceChangeReason, SaleFee};

/// Where a listing stands in the Sales Channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListingStatus {
    Active,
    /// Paused by the owner; units coming in do not put it back on sale.
    Paused,
    /// Paused by the channel for lack of stock; it goes back on sale when
    /// units are sent to it.
    OutOfStock,
    /// Ended for good; the channel never sells it again.
    Closed,
    /// Held by the channel for review.
    UnderReview,
    /// Not selling for another reason the channel gives, such as a pending
    /// payment.
    Inactive,
}

impl ListingStatus {
    const ALL: [ListingStatus; 6] = [
        ListingStatus::Active,
        ListingStatus::Paused,
        ListingStatus::OutOfStock,
        ListingStatus::Closed,
        ListingStatus::UnderReview,
        ListingStatus::Inactive,
    ];

    pub(crate) fn code(self) -> &'static str {
        match self {
            ListingStatus::Active => "active",
            ListingStatus::Paused => "paused",
            ListingStatus::OutOfStock => "out_of_stock",
            ListingStatus::Closed => "closed",
            ListingStatus::UnderReview => "under_review",
            ListingStatus::Inactive => "inactive",
        }
    }

    pub(crate) fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.code() == code)
    }
}

/// One variation of a listing that has several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variation {
    /// The channel's id of the variation.
    pub id: String,
    /// What sets it apart, as "Cor: Preto · Tamanho: M".
    pub name: String,
}

/// A listing as the Sales Channel reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelListing {
    /// The channel's id of the listing; its variations share it.
    pub id: String,
    pub variation: Option<Variation>,
    pub title: String,
    pub price: Money,
    pub available_quantity: u32,
    pub status: ListingStatus,
    /// Where the listing opens in the browser.
    pub link: Option<String>,
    /// `None` for a type the app does not work with.
    pub listing_type: Option<ListingType>,
    /// The channel's category id.
    pub category: Option<String>,
    /// The code the owner gave it in the channel.
    pub seller_sku: Option<String>,
}

/// Units for a listing, or for one variation of it, to have available in the
/// Sales Channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelStock {
    /// The channel's id of the variation; `None` for a listing without them.
    pub variation: Option<String>,
    pub available_quantity: u32,
}

/// A Sales Channel the owner sells in, as a Platform's adapter reports it.
/// Calls block on the network, so they run off the UI thread.
pub trait SalesChannel: OnSalesChannel + Send + Sync {
    /// The ids of the owner's active and paused listings.
    fn listing_ids(&self) -> Result<Vec<String>, PlatformError>;

    /// The listings with `ids`, in any status, one per variation. An id the
    /// channel no longer knows is left out.
    fn listings(&self, ids: &[String]) -> Result<Vec<ChannelListing>, PlatformError>;

    /// What the channel keeps of a sale at `price` on `basis`.
    fn sale_fee(&self, basis: &FeeBasis, price: Money) -> Result<SaleFee, PlatformError>;

    /// Changes the price of the listing `id`, every variation of it
    /// included, to `price` in whole cents.
    fn set_price(&self, id: &str, price: Money) -> Result<(), PlatformError>;

    /// Sets the units available of the listing `id` or, when it has
    /// variations, of each variation named in `stock`; the other variations
    /// keep theirs.
    fn set_stock(&self, id: &str, stock: &[ChannelStock]) -> Result<(), PlatformError>;

    /// Takes the listing `id` off sale, every variation of it included.
    fn pause(&self, id: &str) -> Result<(), PlatformError>;

    /// Puts the paused listing `id` back on sale.
    fn activate(&self, id: &str) -> Result<(), PlatformError>;

    /// The channel's category `id`, with its name.
    fn category(&self, id: &str) -> Result<ChannelCategory, PlatformError>;

    /// Whether the channel has no pause of its own, as Amazon: `pause` then
    /// takes the listing off sale with zero units, which the channel
    /// reports back as out of stock, and `activate` leaves the units to the
    /// stock send that follows.
    fn pauses_with_zero_stock(&self) -> bool {
        false
    }

    /// Whether the channel takes a new price to apply it later, as Magalu
    /// answering 202: `set_price` succeeding then means only that the
    /// channel took it, and the price waits as sent until a Sync shows it.
    fn applies_price_later(&self) -> bool {
        false
    }
}

/// A listing of the owner's, as last synced, with the Product it sells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub id: RecordId,
    pub channel: SalesChannelKind,
    pub listed: ChannelListing,
    pub product: Option<RecordId>,
    pub synced_at: Timestamp,
    /// A price the channel took to apply later and no Sync showed yet.
    pub sent_price: Option<SentPrice>,
}

/// How long a channel that applies prices later gets before a Sync that
/// still shows the old price flags the new one as not applied.
pub const PRICE_APPLY_WINDOW: TimeDelta = TimeDelta::minutes(15);

/// A price sent to a channel that applies it later (see
/// [`SalesChannel::applies_price_later`]); the Listing's own price stays
/// the one the channel shows until a Sync shows this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentPrice {
    pub price: Money,
    pub sent_at: Timestamp,
    pub state: SentPriceState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SentPriceState {
    /// No Sync since the window ran out: the channel may still apply it.
    Waiting,
    /// A Sync past the window still showed another price.
    NotApplied,
}

/// A Product as the catalog knows it: what a link suggestion compares a
/// listing with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogProduct {
    pub id: RecordId,
    pub sku: String,
    pub name: String,
}

/// Why a Product is suggested for a listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestedBy {
    /// The listing's seller SKU is the Product's SKU.
    SellerSku,
    /// Every word of the Product's name is in the listing's title.
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkSuggestion {
    pub product: RecordId,
    pub by: SuggestedBy,
}

/// A listing still without a Product, and the one the app suggests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingToLink {
    pub listing: Listing,
    pub suggestion: Option<LinkSuggestion>,
}

/// What linking several Listings at once did.
#[derive(Debug, Default)]
pub struct LinkedAll {
    pub linked: usize,
    /// Each one that could not be linked, and why.
    pub failed: Vec<(RecordId, ListingError)>,
}

/// What a Sync of listings did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListingSync {
    /// Listings the channel reported, one per variation.
    pub read: usize,
    pub new: usize,
    /// Listings whose title, price, stock, status or other details changed.
    pub changed: usize,
    /// Listings, or variations, the channel no longer has, now closed.
    pub gone: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum ListingError {
    #[error("no Listing {0}")]
    UnknownListing(RecordId),
    #[error("no draft {0}")]
    UnknownDraft(RecordId),
    #[error("draft {0} is published and no longer changes")]
    Published(RecordId),
    #[error("the draft still lacks what its checklist blocks on")]
    Blocked(Vec<ChecklistItem>),
    #[error("the picture {path} cannot go to the channel: {reason}")]
    Picture { path: PathBuf, reason: String },
    #[error("draft {0} is published, but its description was not sent: {1}")]
    DescriptionNotSent(RecordId, PlatformError),
    #[error("draft {0} is published, but its variations were not sent: {1}")]
    VariationsNotSent(RecordId, PlatformError),
    #[error("the app publishes no variations to {0:?}")]
    NoVariations(SalesChannelKind),
    #[error("the Product {0} is a variation twice")]
    RepeatedVariation(RecordId),
    #[error("the draft's own Product is one of its variations")]
    VariationsWithoutTheDraftProduct,
    #[error("a GTIN has 8, 12, 13 or 14 digits, the last one checking the others")]
    InvalidGtin,
    #[error("draft {0} is a page of its own, not an offer on the channel's catalog")]
    NotACatalogOffer(RecordId),
    #[error("a price is more than zero, in the Listing's currency")]
    InvalidPrice,
    #[error("Automatic Repricing sets the listing's price; turn it off to send one")]
    Repriced,
    #[error("only an active listing can be paused")]
    NotActive,
    #[error("only a paused listing can be reactivated")]
    NotPaused,
    #[error("the listing has no units available to sell")]
    NoStockToSell,
    #[error("an on-order listing takes 1 to 60 days to have the item ready")]
    InvalidAvailability,
    #[error("an on-order listing accepts at least one order")]
    NoOrdersAccepted,
    #[error("the Listing is on {listing:?}, not on {channel:?}")]
    OtherChannel {
        listing: SalesChannelKind,
        channel: SalesChannelKind,
    },
    #[error("a ranking of the Sales Channels has each channel ranked now, once")]
    NotTheRanking,
    #[error(transparent)]
    Stock(#[from] InventoryError),
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error("the Listings hold a value this app cannot read: {0}")]
    Unreadable(String),
    #[error(transparent)]
    Sql(#[from] libsql::Error),
}

impl From<StoredValueError> for ListingError {
    fn from(error: StoredValueError) -> Self {
        match error {
            StoredValueError::Unreadable(text) => ListingError::Unreadable(text),
            StoredValueError::Sql(error) => ListingError::Sql(error),
        }
    }
}

pub(crate) const CREATE_LISTINGS: Migration = Migration {
    version: 2,
    name: "create listings",
    risky: false,
    // The channel ids are optional for the drafts of #16, which exist only in
    // the app until published.
    sql: "CREATE TABLE commerce_listings (
        id                 TEXT PRIMARY KEY,
        product_id         TEXT,
        ml_item_id         TEXT,
        ml_variation_id    TEXT,
        variation_name     TEXT,
        title              TEXT    NOT NULL,
        price              TEXT    NOT NULL,
        currency           TEXT    NOT NULL,
        available_quantity INTEGER NOT NULL,
        status             TEXT    NOT NULL,
        link               TEXT,
        listing_type       TEXT,
        category_id        TEXT,
        seller_sku         TEXT,
        synced_at          TEXT,
        created_at         TEXT    NOT NULL,
        updated_at         TEXT    NOT NULL,
        deleted_at         TEXT
    );
    CREATE UNIQUE INDEX commerce_listings_by_ml_id
        ON commerce_listings (ml_item_id, COALESCE(ml_variation_id, ''))
        WHERE ml_item_id IS NOT NULL AND deleted_at IS NULL;
    CREATE INDEX commerce_listings_by_product ON commerce_listings (product_id);",
};

pub(crate) const ADD_CATEGORY_NAMES: Migration = Migration {
    version: 10,
    name: "add the names of the channel's categories",
    risky: false,
    sql: "CREATE TABLE commerce_channel_categories (
        id             TEXT PRIMARY KEY,
        ml_category_id TEXT NOT NULL,
        name           TEXT NOT NULL,
        created_at     TEXT NOT NULL,
        updated_at     TEXT NOT NULL,
        deleted_at     TEXT
    );
    CREATE UNIQUE INDEX commerce_channel_categories_by_ml_id
        ON commerce_channel_categories (ml_category_id) WHERE deleted_at IS NULL;",
};

pub(crate) const ADD_SENT_PRICES: Migration = Migration {
    version: 14,
    name: "add the price sent to a channel that applies it later",
    risky: false,
    sql: "ALTER TABLE commerce_listings ADD COLUMN sent_price TEXT;
    ALTER TABLE commerce_listings ADD COLUMN price_sent_at TEXT;",
};

const LISTING_COLUMNS: &str = "id, channel_item_id, channel_variation_id, variation_name, title,
     price, currency, available_quantity, status, link, listing_type, category_id, seller_sku,
     product_id, synced_at, sales_channel, sent_price, price_sent_at
     FROM commerce_listings WHERE deleted_at IS NULL AND channel_item_id IS NOT NULL";

/// The owner's Listings in the Sales Channel.
pub struct Listings {
    pub(crate) database: Arc<Database>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) ids: Arc<dyn IdGenerator>,
}

impl Listings {
    pub fn new(database: Arc<Database>, clock: Arc<dyn Clock>, ids: Arc<dyn IdGenerator>) -> Self {
        Self {
            database,
            clock,
            ids,
        }
    }

    /// Reads the owner's active and paused listings, and the ones synced
    /// before that are no longer either, so a listing paused, closed or held
    /// for review in the channel shows it here. Each listing is kept by the
    /// channel and its id, so a second Sync with the same answers changes
    /// nothing, and a Sync of one channel never touches another's Listings;
    /// the Product a Listing is linked to always stays. The name of each
    /// category is asked once, the first time a listing is in it.
    pub async fn sync(&self, channel: &dyn SalesChannel) -> Result<ListingSync, ListingError> {
        let on = channel.sales_channel();
        let mut wanted = channel.listing_ids()?;
        let mut seen: HashSet<String> = wanted.iter().cloned().collect();
        for id in self.open_channel_ids(on).await? {
            if seen.insert(id.clone()) {
                wanted.push(id);
            }
        }
        let reported = if wanted.is_empty() {
            Vec::new()
        } else {
            channel.listings(&wanted)?
        };
        let mut fresh: BTreeMap<(String, Option<String>), ChannelListing> = BTreeMap::new();
        for listing in reported {
            fresh.insert(key_of(&listing), listing);
        }
        let named = self.category_names(on).await?;
        let mut categories: Vec<ChannelCategory> = Vec::new();
        for id in fresh
            .values()
            .filter_map(|listing| listing.category.as_ref())
        {
            if named.contains_key(id) || categories.iter().any(|found| &found.id == id) {
                continue;
            }
            match channel.category(id) {
                Ok(category) => categories.push(category),
                // A category the channel no longer has stays without a name.
                Err(PlatformError::NotFound) => {}
                Err(error) => return Err(error.into()),
            }
        }

        let now = self.clock.now();
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let known = read(&transaction, "AND sales_channel = ?1", params![on.code()]).await?;
        let automated = automated_items(&transaction, on).await?;
        let mut report = ListingSync {
            read: fresh.len(),
            ..ListingSync::default()
        };
        for listing in &known {
            let key = key_of(&listing.listed);
            let reported = fresh
                .remove(&key)
                .map(|reported| owner_pause_stands(reported, &listing.listed));
            let sent_shown = matches!(
                (&listing.sent_price, &reported),
                (Some(sent), Some(reported)) if reported.price == sent.price
            );
            if sent_shown {
                transaction
                    .execute(
                        "UPDATE commerce_listings SET sent_price = NULL, price_sent_at = NULL
                         WHERE id = ?1",
                        params![listing.id.to_string()],
                    )
                    .await?;
            }
            match reported {
                Some(reported) if reported == listing.listed => {
                    transaction
                        .execute(
                            "UPDATE commerce_listings SET synced_at = ?1 WHERE id = ?2",
                            params![stored(now), listing.id.to_string()],
                        )
                        .await?;
                }
                Some(reported) => {
                    report.changed += 1;
                    // A sent price the channel now shows went into the
                    // history when it was sent.
                    if !sent_shown {
                        self.note_price_seen(&transaction, listing, &reported, &automated, now)
                            .await?;
                    }
                    write_reported(&transaction, listing.id, &reported, now).await?;
                }
                // Asked for, but the channel no longer has it: deleted, or a
                // variation taken off the listing.
                None if seen.contains(&key.0) && listing.listed.status != ListingStatus::Closed => {
                    report.gone += 1;
                    transaction
                        .execute(
                            "UPDATE commerce_listings SET status = ?1, synced_at = ?2,
                                 updated_at = ?2
                             WHERE id = ?3",
                            params![
                                ListingStatus::Closed.code(),
                                stored(now),
                                listing.id.to_string()
                            ],
                        )
                        .await?;
                }
                None => {}
            }
        }
        for reported in fresh.into_values() {
            report.new += 1;
            transaction
                .execute(
                    "INSERT INTO commerce_listings
                         (id, sales_channel, channel_item_id, channel_variation_id,
                          variation_name, title, price, currency, available_quantity, status,
                          link, listing_type, category_id, seller_sku, synced_at, created_at,
                          updated_at)
                     VALUES (?1, ?15, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                             ?14, ?14)",
                    params![
                        self.ids.next_id().to_string(),
                        reported.id.clone(),
                        reported.variation.as_ref().map(|v| v.id.clone()),
                        reported.variation.as_ref().map(|v| v.name.clone()),
                        reported.title.clone(),
                        reported.price.amount().to_string(),
                        reported.price.currency().code(),
                        reported.available_quantity,
                        reported.status.code(),
                        reported.link.clone(),
                        reported.listing_type.map(ListingType::code),
                        reported.category.clone(),
                        reported.seller_sku.clone(),
                        stored(now),
                        on.code()
                    ],
                )
                .await?;
        }
        for category in &categories {
            transaction
                .execute(
                    "INSERT INTO commerce_channel_categories
                         (id, sales_channel, channel_category_id, name, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                     ON CONFLICT (sales_channel, channel_category_id) WHERE deleted_at IS NULL
                     DO NOTHING",
                    params![
                        self.ids.next_id().to_string(),
                        on.code(),
                        category.id.clone(),
                        category.name.clone(),
                        stored(now)
                    ],
                )
                .await?;
        }
        transaction.commit().await?;
        Ok(report)
    }

    /// The name of each category of `channel` a listing was synced in, by
    /// the channel's id.
    pub async fn category_names(
        &self,
        channel: SalesChannelKind,
    ) -> Result<BTreeMap<String, String>, ListingError> {
        let mut rows = self
            .database
            .connection()
            .query(
                "SELECT channel_category_id, name FROM commerce_channel_categories
                 WHERE deleted_at IS NULL AND sales_channel = ?1",
                params![channel.code()],
            )
            .await?;
        let mut names = BTreeMap::new();
        while let Some(row) = rows.next().await? {
            names.insert(row.get(0)?, row.get(1)?);
        }
        Ok(names)
    }

    /// When the listings were last synced; `None` before the first Sync.
    pub async fn last_sync(&self) -> Result<Option<Timestamp>, ListingError> {
        let mut rows = self
            .database
            .connection()
            .query(
                "SELECT MAX(synced_at) FROM commerce_listings WHERE deleted_at IS NULL",
                (),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(row.optional_time_at(0)?),
            None => Ok(None),
        }
    }

    /// Every Listing of every channel, by title.
    pub async fn listings(&self) -> Result<Vec<Listing>, ListingError> {
        read(self.database.connection(), "", ()).await
    }

    pub async fn listing(&self, id: RecordId) -> Result<Listing, ListingError> {
        read(
            self.database.connection(),
            "AND id = ?1",
            params![id.to_string()],
        )
        .await?
        .pop()
        .ok_or(ListingError::UnknownListing(id))
    }

    /// The Listings still without a Product, apart from closed ones, each
    /// with the Product the app suggests among `products`: the one whose SKU
    /// is the listing's seller SKU or, failing that, the one whose name is
    /// in the title. Two Products that fit as well suggest neither.
    pub async fn to_link(
        &self,
        products: &[CatalogProduct],
    ) -> Result<Vec<ListingToLink>, ListingError> {
        Ok(self
            .listings()
            .await?
            .into_iter()
            .filter(|listing| {
                listing.product.is_none() && listing.listed.status != ListingStatus::Closed
            })
            .map(|listing| ListingToLink {
                suggestion: suggest(&listing.listed, products),
                listing,
            })
            .collect())
    }

    /// Links a Listing to the Product it sells, replacing any earlier link.
    /// The caller knows the Product exists: the catalog owns Products.
    pub async fn link(
        &self,
        listing: RecordId,
        product: RecordId,
    ) -> Result<Listing, ListingError> {
        self.set_product(listing, Some(product)).await
    }

    /// Links each `(listing, product)` pair; one that fails does not stop
    /// the others.
    pub async fn link_all(&self, links: &[(RecordId, RecordId)]) -> LinkedAll {
        let mut all = LinkedAll::default();
        for &(listing, product) in links {
            match self.link(listing, product).await {
                Ok(_) => all.linked += 1,
                Err(error) => all.failed.push((listing, error)),
            }
        }
        all
    }

    /// Takes a Listing back to the ones still to link.
    pub async fn unlink(&self, listing: RecordId) -> Result<Listing, ListingError> {
        self.set_product(listing, None).await
    }

    /// Sends `price`, rounded to cents, to the channel as the price of the
    /// Listing and of every variation of the same listing, which share it
    /// (ADR 0014), and keeps it once the channel takes it, in the price
    /// history too. A channel that applies prices later keeps its price
    /// until a Sync shows the new one, which waits as the Listing's sent
    /// price meanwhile. Returns those Listings. Only the owner's own action
    /// calls this, and never on a listing under Automatic Repricing, which
    /// is refused before the channel is asked.
    pub async fn change_price(
        &self,
        listing: RecordId,
        price: Money,
        channel: &dyn SalesChannel,
    ) -> Result<Vec<Listing>, ListingError> {
        let asked = self.listing_on(listing, channel.sales_channel()).await?;
        let price = price.rounded();
        if price.currency() != asked.listed.price.currency() || price.amount() <= Decimal::ZERO {
            return Err(ListingError::InvalidPrice);
        }
        if repricing_ways(self.database.connection(), asked.channel)
            .await?
            .iter()
            .any(|(item, _)| *item == asked.listed.id)
        {
            return Err(ListingError::Repriced);
        }
        self.send_price(&asked, price, channel, PriceChangeReason::Approved)
            .await
    }

    /// Sends `price`, in whole cents, to the channel for `listing` and its
    /// variations, and keeps it and each change in the price history with
    /// `reason`.
    pub(crate) async fn send_price(
        &self,
        listing: &Listing,
        price: Money,
        channel: &dyn SalesChannel,
        reason: PriceChangeReason,
    ) -> Result<Vec<Listing>, ListingError> {
        let on = channel.sales_channel();
        let item = &listing.listed.id;
        let before = self.sharing_price(on, item).await?;
        channel.set_price(item, price)?;
        let sql = if channel.applies_price_later() {
            "UPDATE commerce_listings SET sent_price = ?1, price_sent_at = ?2, updated_at = ?2
             WHERE sales_channel = ?3 AND channel_item_id = ?4 AND deleted_at IS NULL"
        } else {
            "UPDATE commerce_listings SET price = ?1, sent_price = NULL, price_sent_at = NULL,
                 updated_at = ?2
             WHERE sales_channel = ?3 AND channel_item_id = ?4 AND deleted_at IS NULL"
        };
        let now = self.clock.now();
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        transaction
            .execute(
                sql,
                params![
                    price.amount().to_string(),
                    stored(now),
                    on.code(),
                    item.clone()
                ],
            )
            .await?;
        for sibling in before
            .iter()
            .filter(|sibling| sibling.listed.price != price)
        {
            record_price_change(
                &transaction,
                self.ids.next_id(),
                sibling.id,
                (sibling.listed.price, price),
                reason,
                now,
            )
            .await?;
        }
        transaction.commit().await?;
        self.sharing_price(on, item).await
    }

    /// Keeps in the price history a price a Sync found changed in the
    /// channel: by the channel's own automation on a listing it reprices,
    /// else in the channel.
    async fn note_price_seen(
        &self,
        on: &Connection,
        listing: &Listing,
        reported: &ChannelListing,
        automated: &HashSet<String>,
        now: Timestamp,
    ) -> Result<(), ListingError> {
        if reported.price == listing.listed.price {
            return Ok(());
        }
        let reason = if automated.contains(&listing.listed.id) {
            PriceChangeReason::ChannelAutomation
        } else {
            PriceChangeReason::InChannel
        };
        record_price_change(
            on,
            self.ids.next_id(),
            listing.id,
            (listing.listed.price, reported.price),
            reason,
            now,
        )
        .await?;
        Ok(())
    }

    /// The Listing `id`, when it is on `channel`.
    pub(crate) async fn listing_on(
        &self,
        id: RecordId,
        channel: SalesChannelKind,
    ) -> Result<Listing, ListingError> {
        let listing = self.listing(id).await?;
        if listing.channel != channel {
            return Err(ListingError::OtherChannel {
                listing: listing.channel,
                channel,
            });
        }
        Ok(listing)
    }

    /// Pauses the channel listing of an active Listing, every variation of
    /// it included, and returns its Listings. Only the owner's own action
    /// calls this.
    pub async fn pause(
        &self,
        listing: RecordId,
        channel: &dyn SalesChannel,
    ) -> Result<Vec<Listing>, ListingError> {
        let listed = self
            .listing_on(listing, channel.sales_channel())
            .await?
            .listed;
        if listed.status != ListingStatus::Active {
            return Err(ListingError::NotActive);
        }
        channel.pause(&listed.id)?;
        let on = channel.sales_channel();
        if channel.pauses_with_zero_stock() {
            self.paused_with_zero_stock(on, &listed.id).await?;
        }
        self.set_status(on, &listed.id, ListingStatus::Paused).await
    }

    /// Keeps the zero units a channel without a pause shows now as the
    /// stock last sent, so the send after a reactivation puts the share
    /// back.
    async fn paused_with_zero_stock(
        &self,
        channel: SalesChannelKind,
        id: &str,
    ) -> Result<(), ListingError> {
        let now = self.clock.now();
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let listings = read(
            &transaction,
            "AND sales_channel = ?1 AND channel_item_id = ?2",
            params![channel.code(), id.to_owned()],
        )
        .await?;
        for listing in listings {
            record_stock_sent(&transaction, listing.id, 0, now, self.ids.next_id()).await?;
        }
        transaction.commit().await?;
        Ok(())
    }

    /// Puts the channel listing of a paused Listing back on sale, every
    /// variation of it included, and returns its Listings. The channel sells
    /// only units it has, so a listing without any stays paused; on a
    /// channel without a pause, the units come with the stock send that
    /// follows.
    pub async fn reactivate(
        &self,
        listing: RecordId,
        channel: &dyn SalesChannel,
    ) -> Result<Vec<Listing>, ListingError> {
        let listed = self
            .listing_on(listing, channel.sales_channel())
            .await?
            .listed;
        if listed.status != ListingStatus::Paused {
            return Err(ListingError::NotPaused);
        }
        let on = channel.sales_channel();
        if !channel.pauses_with_zero_stock()
            && self
                .sharing_price(on, &listed.id)
                .await?
                .iter()
                .all(|listing| listing.listed.available_quantity == 0)
        {
            return Err(ListingError::NoStockToSell);
        }
        channel.activate(&listed.id)?;
        self.set_status(on, &listed.id, ListingStatus::Active).await
    }

    pub(crate) async fn set_status(
        &self,
        channel: SalesChannelKind,
        id: &str,
        status: ListingStatus,
    ) -> Result<Vec<Listing>, ListingError> {
        self.database
            .connection()
            .execute(
                "UPDATE commerce_listings SET status = ?1, updated_at = ?2
                 WHERE sales_channel = ?3 AND channel_item_id = ?4 AND deleted_at IS NULL",
                params![
                    status.code(),
                    stored(self.clock.now()),
                    channel.code(),
                    id.to_owned()
                ],
            )
            .await?;
        self.sharing_price(channel, id).await
    }

    /// Writes what `channel` reports now over its Listings it matches, as a
    /// Sync would, leaving every other Listing as it is.
    pub(crate) async fn take_reported(
        &self,
        channel: SalesChannelKind,
        reported: Vec<ChannelListing>,
    ) -> Result<(), ListingError> {
        let now = self.clock.now();
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let known = read(
            &transaction,
            "AND sales_channel = ?1",
            params![channel.code()],
        )
        .await?;
        let automated = automated_items(&transaction, channel).await?;
        for reported in reported {
            if let Some(listing) = known
                .iter()
                .find(|listing| key_of(&listing.listed) == key_of(&reported))
                && listing.listed != reported
            {
                self.note_price_seen(&transaction, listing, &reported, &automated, now)
                    .await?;
                write_reported(&transaction, listing.id, &reported, now).await?;
            }
        }
        transaction.commit().await?;
        Ok(())
    }

    /// The Listings of `channel`'s listing `id`: one, or one per variation.
    pub(crate) async fn sharing_price(
        &self,
        channel: SalesChannelKind,
        id: &str,
    ) -> Result<Vec<Listing>, ListingError> {
        read(
            self.database.connection(),
            "AND sales_channel = ?1 AND channel_item_id = ?2",
            params![channel.code(), id.to_owned()],
        )
        .await
    }

    async fn set_product(
        &self,
        listing: RecordId,
        product: Option<RecordId>,
    ) -> Result<Listing, ListingError> {
        let now = stored(self.clock.now());
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let changed = transaction
            .execute(
                "UPDATE commerce_listings SET product_id = ?1, updated_at = ?2
                 WHERE id = ?3 AND deleted_at IS NULL",
                params![
                    product.map(|id| id.to_string()),
                    now.clone(),
                    listing.to_string()
                ],
            )
            .await?;
        if changed == 0 {
            return Err(ListingError::UnknownListing(listing));
        }
        // Stock sent for another Product says nothing about this one.
        transaction
            .execute(
                "UPDATE commerce_listing_stock SET stock_sent = NULL, stock_sent_at = NULL,
                     stock_failure = NULL, stock_failure_detail = NULL,
                     stock_failed_at = NULL, updated_at = ?1
                 WHERE listing_id = ?2",
                params![now, listing.to_string()],
            )
            .await?;
        transaction.commit().await?;
        self.listing(listing).await
    }

    /// The channel ids of `channel`'s Listings a Sync still reads: every
    /// one not closed.
    async fn open_channel_ids(
        &self,
        channel: SalesChannelKind,
    ) -> Result<Vec<String>, ListingError> {
        let mut rows = self
            .database
            .connection()
            .query(
                "SELECT DISTINCT channel_item_id FROM commerce_listings
                 WHERE deleted_at IS NULL AND channel_item_id IS NOT NULL AND status <> ?1
                     AND sales_channel = ?2
                 ORDER BY channel_item_id",
                params![ListingStatus::Closed.code(), channel.code()],
            )
            .await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(row.get(0)?);
        }
        Ok(ids)
    }
}

/// What `reported` says of a Listing known as `known`. The owner's pause
/// of a listing without units reads back as out of stock: always on a
/// channel that pauses with zero units, and on Mercado Livre, whose
/// sub-status `out_of_stock` stays alongside the pause. It stays the
/// owner's, so the Stock Mirror never puts it back on sale.
fn owner_pause_stands(mut reported: ChannelListing, known: &ChannelListing) -> ChannelListing {
    if known.status == ListingStatus::Paused && reported.status == ListingStatus::OutOfStock {
        reported.status = ListingStatus::Paused;
    }
    reported
}

fn key_of(listing: &ChannelListing) -> (String, Option<String>) {
    (
        listing.id.clone(),
        listing
            .variation
            .as_ref()
            .map(|variation| variation.id.clone()),
    )
}

/// Writes what the channel reported over a Listing; its Product stays.
async fn write_reported(
    on: &Connection,
    id: RecordId,
    reported: &ChannelListing,
    now: Timestamp,
) -> Result<(), ListingError> {
    on.execute(
        "UPDATE commerce_listings
         SET variation_name = ?1, title = ?2, price = ?3, currency = ?4,
             available_quantity = ?5, status = ?6, link = ?7, listing_type = ?8,
             category_id = ?9, seller_sku = ?10, synced_at = ?11, updated_at = ?11
         WHERE id = ?12",
        params![
            reported.variation.as_ref().map(|v| v.name.clone()),
            reported.title.clone(),
            reported.price.amount().to_string(),
            reported.price.currency().code(),
            reported.available_quantity,
            reported.status.code(),
            reported.link.clone(),
            reported.listing_type.map(ListingType::code),
            reported.category.clone(),
            reported.seller_sku.clone(),
            stored(now),
            id.to_string()
        ],
    )
    .await?;
    Ok(())
}

async fn read(
    on: &Connection,
    filter: &str,
    params: impl libsql::params::IntoParams,
) -> Result<Vec<Listing>, ListingError> {
    let mut rows = on
        .query(
            &format!(
                "SELECT {LISTING_COLUMNS} {filter}
                 ORDER BY title COLLATE NOCASE, variation_name COLLATE NOCASE, sales_channel,
                     channel_item_id"
            ),
            params,
        )
        .await?;
    let mut listings = Vec::new();
    while let Some(row) = rows.next().await? {
        listings.push(listing_from(&row)?);
    }
    Ok(listings)
}

fn listing_from(row: &Row) -> Result<Listing, ListingError> {
    let variation = match (row.get::<Option<String>>(2)?, row.get::<Option<String>>(3)?) {
        (Some(id), name) => Some(Variation {
            id,
            name: name.unwrap_or_default(),
        }),
        (None, _) => None,
    };
    let status: String = row.get(8)?;
    let listing_type: Option<String> = row.get(10)?;
    let currency = row.currency_at(6)?;
    let synced_at = row.time_at(14)?;
    let sent_price = match row.get::<Option<String>>(16)? {
        Some(_) => {
            let sent_at = row.time_at(17)?;
            Some(SentPrice {
                price: Money::new(row.decimal_at(16)?, currency),
                sent_at,
                state: if synced_at >= sent_at + PRICE_APPLY_WINDOW {
                    SentPriceState::NotApplied
                } else {
                    SentPriceState::Waiting
                },
            })
        }
        None => None,
    };
    Ok(Listing {
        id: row.id_at(0)?,
        channel: row.sales_channel_at(15)?,
        listed: ChannelListing {
            id: row.get(1)?,
            variation,
            title: row.get(4)?,
            price: Money::new(row.decimal_at(5)?, currency),
            available_quantity: row.get(7)?,
            status: ListingStatus::from_code(&status).ok_or(ListingError::Unreadable(status))?,
            link: row.get(9)?,
            listing_type: listing_type.and_then(|code| ListingType::from_code(&code)),
            category: row.get(11)?,
            seller_sku: row.get(12)?,
        },
        product: row.optional_id_at(13)?,
        synced_at,
        sent_price,
    })
}

fn suggest(listing: &ChannelListing, products: &[CatalogProduct]) -> Option<LinkSuggestion> {
    if let Some(seller_sku) = listing.seller_sku.as_deref().map(sku_key)
        && !seller_sku.is_empty()
    {
        let by_sku: Vec<_> = products
            .iter()
            .filter(|product| sku_key(&product.sku) == seller_sku)
            .collect();
        if let [product] = by_sku[..] {
            return Some(LinkSuggestion {
                product: product.id,
                by: SuggestedBy::SellerSku,
            });
        }
    }
    let mut title: HashSet<String> = folded_words(&listing.title).into_iter().collect();
    if let Some(variation) = &listing.variation {
        title.extend(folded_words(&variation.name));
    }
    let mut best: Option<(usize, RecordId)> = None;
    let mut tied = false;
    for product in products {
        let words: HashSet<String> = folded_words(&product.name).into_iter().collect();
        if words.is_empty() || !words.is_subset(&title) {
            continue;
        }
        match best {
            Some((most, _)) if words.len() < most => {}
            Some((most, _)) if words.len() == most => tied = true,
            _ => {
                best = Some((words.len(), product.id));
                tied = false;
            }
        }
    }
    best.filter(|_| !tied).map(|(_, product)| LinkSuggestion {
        product,
        by: SuggestedBy::Title,
    })
}

/// A SKU's letters and digits only, so "fon-ouv 001" and "FON-OUV-001" are
/// the same code.
fn sku_key(sku: &str) -> String {
    sku.chars().filter_map(fold).collect()
}
