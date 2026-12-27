//! The Promoter Profile (#244, ADR 0041 decision 3): what the owner tells
//! producers about themselves, filled in once: an introduction, niches,
//! experience, results they can prove and, for each Promotion Channel, its
//! public address, its audience with the day it was checked and what they
//! post there. Everything is optional, and nothing here is ever made up.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{NaiveDate, TimeDelta};
use libsql::{Connection, TransactionBehavior, Value, params};
use mascate_kernel::{Clock, IdGenerator, Record, RecordId, channel_day};
use mascate_platform::{
    Database, Migration, StoredRow, StoredValueError, load_single_row, save_single_row, stored,
};

use crate::channels::{ChannelError, ChannelKind, live_channels, tidy_keywords};

pub(crate) const CREATE_PROMOTER_PROFILE: Migration = Migration {
    version: 17,
    name: "create the Promoter Profile and what it says of each Promotion Channel",
    risky: false,
    sql: "CREATE TABLE marketing_promoter_profile (
        id           TEXT PRIMARY KEY,
        introduction TEXT NOT NULL,
        niches       TEXT NOT NULL,
        experience   TEXT NOT NULL,
        results      TEXT NOT NULL,
        created_at   TEXT NOT NULL,
        updated_at   TEXT NOT NULL,
        deleted_at   TEXT
    );
    CREATE TABLE marketing_profile_channels (
        id                  TEXT PRIMARY KEY,
        channel_id          TEXT NOT NULL,
        address             TEXT NOT NULL,
        audience            INTEGER,
        audience_checked_on TEXT,
        posts               TEXT NOT NULL,
        created_at          TEXT NOT NULL,
        updated_at          TEXT NOT NULL,
        deleted_at          TEXT
    );
    CREATE UNIQUE INDEX marketing_profile_channels_by_channel
        ON marketing_profile_channels (channel_id)
        WHERE deleted_at IS NULL;",
};

const PROFILE_TABLE: &str = "marketing_promoter_profile";
const PROFILE_COLUMNS: &[&str] = &["introduction", "niches", "experience", "results"];

/// The longest introduction, experience or results, in characters.
pub const PROFILE_TEXT_MAX_CHARS: usize = 2_000;

/// The longest list of niches, in characters.
pub const NICHES_MAX_CHARS: usize = 500;

/// The longest public address of a channel, in characters.
pub const ADDRESS_MAX_CHARS: usize = 200;

/// The longest description of what a channel posts, in characters.
pub const CHANNEL_POSTS_MAX_CHARS: usize = 500;

/// How many days an audience number is good for before the owner is asked
/// to check it again.
pub const AUDIENCE_GOOD_FOR_DAYS: i64 = 90;

/// What the owner tells producers about themselves. An empty field is one
/// they did not fill in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileAbout {
    pub introduction: String,
    pub niches: Vec<String>,
    pub experience: String,
    /// Only results the owner can prove.
    pub results: String,
}

/// How many people a channel reaches, as the owner read it on `checked_on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Audience {
    pub size: u32,
    /// A day on Brasília's calendar.
    pub checked_on: NaiveDate,
}

impl Audience {
    /// Whether the number is too old on `today` to be told to a producer
    /// without looking again.
    pub fn is_old(&self, today: NaiveDate) -> bool {
        today - self.checked_on > TimeDelta::days(AUDIENCE_GOOD_FOR_DAYS)
    }

    /// "5.200".
    pub fn size_text(&self) -> String {
        grouped(self.size)
    }
}

/// "5.200": a count of people as the owner reads it.
pub fn grouped(number: u32) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push('.');
        }
        text.push(digit);
    }
    text
}

/// What the profile says of a Promotion Channel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelFacts {
    /// Where anyone finds the channel: a link or an @name. Empty when not
    /// filled in.
    pub address: String,
    pub audience: Option<Audience>,
    /// What the owner posts there. Empty when not filled in.
    pub posts: String,
}

impl ChannelFacts {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The facts trimmed, if each has a form the profile takes on `today`.
    fn checked(&self, today: NaiveDate) -> Result<ChannelFacts, ProfileError> {
        let address = self.address.trim();
        if address.chars().count() > ADDRESS_MAX_CHARS || address.contains(char::is_whitespace) {
            return Err(ProfileError::BadAddress);
        }
        if self
            .audience
            .is_some_and(|audience| audience.checked_on > today)
        {
            return Err(ProfileError::CheckedInTheFuture);
        }
        Ok(ChannelFacts {
            address: address.to_owned(),
            audience: self.audience,
            posts: within(&self.posts, ProfileField::Posts)?,
        })
    }
}

/// A live Promotion Channel with what the profile says of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileChannel {
    pub channel: RecordId,
    pub name: String,
    pub kind: ChannelKind,
    pub facts: ChannelFacts,
}

/// The Promoter Profile: every live Promotion Channel is in it, by name,
/// with empty facts until the owner fills them in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromoterProfile {
    pub about: ProfileAbout,
    pub channels: Vec<ProfileChannel>,
}

impl PromoterProfile {
    /// The profile as a producer can be told on `today`: an audience number
    /// too old to trust is left out.
    pub(crate) fn current(&self, today: NaiveDate) -> Self {
        let mut current = self.clone();
        for channel in &mut current.channels {
            channel.facts.audience = channel.facts.audience.filter(|kept| !kept.is_old(today));
        }
        current
    }
}

/// A text of the profile with a longest size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileField {
    Introduction,
    Niches,
    Experience,
    Results,
    Posts,
}

impl ProfileField {
    pub fn max_chars(self) -> usize {
        match self {
            ProfileField::Introduction | ProfileField::Experience | ProfileField::Results => {
                PROFILE_TEXT_MAX_CHARS
            }
            ProfileField::Niches => NICHES_MAX_CHARS,
            ProfileField::Posts => CHANNEL_POSTS_MAX_CHARS,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("{0:?} takes up to {max} characters", max = .0.max_chars())]
    TooLong(ProfileField),
    #[error(
        "an address is a link or an @name, without spaces, up to {ADDRESS_MAX_CHARS} characters"
    )]
    BadAddress,
    #[error("an audience cannot have been checked after today")]
    CheckedInTheFuture,
    #[error("no such Promotion Channel")]
    NoSuchChannel,
    #[error("the profile holds a value this app cannot read: {0}")]
    Unreadable(String),
    #[error(transparent)]
    Sql(#[from] libsql::Error),
}

impl From<StoredValueError> for ProfileError {
    fn from(error: StoredValueError) -> Self {
        match error {
            StoredValueError::Unreadable(text) => ProfileError::Unreadable(text),
            StoredValueError::Sql(error) => ProfileError::Sql(error),
        }
    }
}

/// `text` trimmed, if it fits `field`.
fn within(text: &str, field: ProfileField) -> Result<String, ProfileError> {
    let text = text.trim();
    if text.chars().count() > field.max_chars() {
        return Err(ProfileError::TooLong(field));
    }
    Ok(text.to_owned())
}

/// The owner's Promoter Profile.
pub struct PromoterProfiles {
    database: Arc<Database>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdGenerator>,
}

impl PromoterProfiles {
    pub fn new(database: Arc<Database>, clock: Arc<dyn Clock>, ids: Arc<dyn IdGenerator>) -> Self {
        Self {
            database,
            clock,
            ids,
        }
    }

    /// The profile; empty before the owner fills anything in.
    pub async fn profile(&self) -> Result<PromoterProfile, ProfileError> {
        read_profile(self.database.connection()).await
    }

    /// Keeps `about` and the facts of `channels`, all or nothing. A channel
    /// left out keeps what it had.
    pub async fn save(
        &self,
        about: &ProfileAbout,
        channels: &[(RecordId, ChannelFacts)],
    ) -> Result<PromoterProfile, ProfileError> {
        let about = ProfileAbout {
            introduction: within(&about.introduction, ProfileField::Introduction)?,
            niches: tidy_keywords(&about.niches),
            experience: within(&about.experience, ProfileField::Experience)?,
            results: within(&about.results, ProfileField::Results)?,
        };
        let niches = within(&about.niches.join("\n"), ProfileField::Niches)?;
        let now = self.clock.now();
        let channels = channels
            .iter()
            .map(|(channel, facts)| Ok((*channel, facts.checked(channel_day(now))?)))
            .collect::<Result<Vec<_>, ProfileError>>()?;

        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let before = read_profile(&transaction).await?;
        // A row that did not change keeps its date, which a Merge Import
        // compares.
        if before.about != about {
            save_single_row(
                &transaction,
                self.clock.as_ref(),
                self.ids.as_ref(),
                PROFILE_TABLE,
                PROFILE_COLUMNS,
                [about.introduction, niches, about.experience, about.results]
                    .map(Value::Text)
                    .into(),
            )
            .await?;
        }
        for (channel, facts) in channels {
            let kept = before
                .channels
                .iter()
                .find(|kept| kept.channel == channel)
                .ok_or(ProfileError::NoSuchChannel)?;
            if kept.facts != facts {
                self.save_channel(&transaction, channel, facts).await?;
            }
        }
        let saved = read_profile(&transaction).await?;
        transaction.commit().await?;
        Ok(saved)
    }

    async fn save_channel(
        &self,
        on: &Connection,
        channel: RecordId,
        facts: ChannelFacts,
    ) -> Result<(), ProfileError> {
        let record = Record::new(self.ids.as_ref(), self.clock.as_ref());
        on.execute(
            "INSERT INTO marketing_profile_channels
                 (id, channel_id, address, audience, audience_checked_on, posts, created_at,
                  updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
             ON CONFLICT (channel_id) WHERE deleted_at IS NULL DO UPDATE SET
                 address = excluded.address, audience = excluded.audience,
                 audience_checked_on = excluded.audience_checked_on, posts = excluded.posts,
                 updated_at = excluded.updated_at",
            params![
                record.id.to_string(),
                channel.to_string(),
                facts.address,
                facts.audience.map(|audience| i64::from(audience.size)),
                facts
                    .audience
                    .map(|audience| audience.checked_on.to_string()),
                facts.posts,
                stored(record.created_at)
            ],
        )
        .await?;
        Ok(())
    }
}

async fn read_profile(on: &Connection) -> Result<PromoterProfile, ProfileError> {
    let about = match load_single_row(on, PROFILE_TABLE, PROFILE_COLUMNS).await? {
        Some(row) => ProfileAbout {
            introduction: row.get(0)?,
            niches: row
                .get::<String>(1)?
                .lines()
                .filter(|niche| !niche.is_empty())
                .map(str::to_owned)
                .collect(),
            experience: row.get(2)?,
            results: row.get(3)?,
        },
        None => ProfileAbout::default(),
    };
    let mut rows = on
        .query(
            "SELECT channel_id, address, audience, audience_checked_on, posts
             FROM marketing_profile_channels WHERE deleted_at IS NULL",
            (),
        )
        .await?;
    let mut facts = HashMap::new();
    while let Some(row) = rows.next().await? {
        facts.insert(row.id_at(0)?, facts_from(&row)?);
    }
    let channels = live_channels(on)
        .await
        .map_err(|error| match error {
            ChannelError::Sql(error) => ProfileError::Sql(error),
            other => ProfileError::Unreadable(other.to_string()),
        })?
        .into_iter()
        .map(|channel| ProfileChannel {
            facts: facts.remove(&channel.id).unwrap_or_default(),
            channel: channel.id,
            name: channel.name,
            kind: channel.kind,
        })
        .collect();
    Ok(PromoterProfile { about, channels })
}

fn facts_from(row: &libsql::Row) -> Result<ChannelFacts, ProfileError> {
    let audience = match (row.get::<Option<i64>>(2)?, row.get::<Option<String>>(3)?) {
        (Some(size), Some(day)) => Some(Audience {
            size: u32::try_from(size).map_err(|_| ProfileError::Unreadable(size.to_string()))?,
            checked_on: day.parse().map_err(|_| ProfileError::Unreadable(day))?,
        }),
        _ => None,
    };
    Ok(ChannelFacts {
        address: row.get(1)?,
        audience,
        posts: row.get(4)?,
    })
}
