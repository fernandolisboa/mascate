//! Affiliation Requests (#243, ADR 0041): the owner asking a producer to
//! take them as an affiliate of a Program, one row per attempt, with what
//! the producer asks, the message and where the attempt stands. No Platform
//! reports that to the app, so the owner marks every step; the app never
//! sends anything.

use std::collections::{HashMap, HashSet};

use libsql::{Connection, TransactionBehavior, params};
use mascate_kernel::{RecordId, Timestamp};
use mascate_platform::{Migration, StoredRow, stored};

use crate::commissions::{Affiliate, AffiliateError};
use crate::prospect_signals::Affiliation;

pub(crate) const CREATE_AFFILIATION_REQUESTS: Migration = Migration {
    version: 10,
    name: "create Affiliation Requests and their Requirements",
    risky: false,
    sql: "CREATE TABLE affiliate_affiliation_requests (
        id            TEXT PRIMARY KEY,
        program_id    TEXT NOT NULL REFERENCES affiliate_programs (id),
        attempt       INTEGER NOT NULL,
        status        TEXT NOT NULL,
        producer_text TEXT NOT NULL,
        message       TEXT NOT NULL,
        asked_at      TEXT,
        answered_at   TEXT,
        created_at    TEXT NOT NULL,
        updated_at    TEXT NOT NULL,
        deleted_at    TEXT
    );
    CREATE UNIQUE INDEX affiliate_affiliation_requests_by_attempt
        ON affiliate_affiliation_requests (program_id, attempt)
        WHERE deleted_at IS NULL;
    CREATE TABLE affiliate_requirements (
        id         TEXT PRIMARY KEY,
        request_id TEXT NOT NULL REFERENCES affiliate_affiliation_requests (id),
        kind       TEXT NOT NULL,
        text       TEXT NOT NULL,
        done       INTEGER NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        deleted_at TEXT
    );
    CREATE UNIQUE INDEX affiliate_requirements_by_text
        ON affiliate_requirements (request_id, text)
        WHERE deleted_at IS NULL;",
};

/// Where an attempt stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RequestStatus {
    /// The owner is gathering what the producer asks.
    Preparing,
    /// The owner asked on the Platform; the producer has not answered.
    Asked,
    Approved,
    Refused,
}

impl RequestStatus {
    const ALL: [RequestStatus; 4] = [
        RequestStatus::Preparing,
        RequestStatus::Asked,
        RequestStatus::Approved,
        RequestStatus::Refused,
    ];

    fn code(self) -> &'static str {
        match self {
            RequestStatus::Preparing => "preparing",
            RequestStatus::Asked => "asked",
            RequestStatus::Approved => "approved",
            RequestStatus::Refused => "refused",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.code() == code)
    }

    /// The attempt still waits for the owner or the producer.
    pub fn is_open(self) -> bool {
        matches!(self, RequestStatus::Preparing | RequestStatus::Asked)
    }
}

/// What a Requirement is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RequirementKind {
    /// A Promotion Channel or its audience.
    Channel,
    Experience,
    /// Results the owner can prove.
    Results,
    PromotionPlan,
    ContentSample,
    Contact,
    Other,
}

impl RequirementKind {
    pub const ALL: [RequirementKind; 7] = [
        RequirementKind::Channel,
        RequirementKind::Experience,
        RequirementKind::Results,
        RequirementKind::PromotionPlan,
        RequirementKind::ContentSample,
        RequirementKind::Contact,
        RequirementKind::Other,
    ];

    fn code(self) -> &'static str {
        match self {
            RequirementKind::Channel => "channel",
            RequirementKind::Experience => "experience",
            RequirementKind::Results => "results",
            RequirementKind::PromotionPlan => "promotion_plan",
            RequirementKind::ContentSample => "content_sample",
            RequirementKind::Contact => "contact",
            RequirementKind::Other => "other",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }

    /// As the owner reads it.
    pub fn name(self) -> &'static str {
        match self {
            RequirementKind::Channel => "Canal ou audiência",
            RequirementKind::Experience => "Experiência",
            RequirementKind::Results => "Resultado",
            RequirementKind::PromotionPlan => "Plano de divulgação",
            RequirementKind::ContentSample => "Amostra de conteúdo",
            RequirementKind::Contact => "Contato",
            RequirementKind::Other => "Outro",
        }
    }
}

/// One thing the producer asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    pub id: RecordId,
    pub kind: RequirementKind,
    pub text: String,
    pub done: bool,
}

/// One attempt at becoming an affiliate of a Program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AffiliationRequest {
    pub id: RecordId,
    pub program: RecordId,
    /// Counted from 1 in the Program.
    pub attempt: u32,
    pub status: RequestStatus,
    /// What the producer published about approving affiliates.
    pub producer_text: String,
    /// In the order the owner typed them.
    pub requirements: Vec<Requirement>,
    /// The message to the producer: once asked, as it was sent.
    pub message: String,
    /// `None` when the owner became an affiliate without asking.
    pub asked_at: Option<Timestamp>,
    pub answered_at: Option<Timestamp>,
}

/// What the app holds about the owner being an affiliate of a Program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramAffiliation {
    pub program: RecordId,
    /// How the producer takes affiliates, when a Prospect of it says.
    pub takes: Option<Affiliation>,
    /// Where the owner becomes an affiliate of it, when a Prospect says.
    pub affiliation_page: Option<String>,
    /// The product's public page, when a Prospect says.
    pub product_page: Option<String>,
    /// The latest attempt.
    pub request: Option<AffiliationRequest>,
    /// The owner still has to become an affiliate: its Platform has an
    /// affiliate market, and the Program has no approved attempt, no live
    /// Affiliate Link and no sale.
    pub awaited: bool,
}

const REQUEST_QUERY: &str = "SELECT id, program_id, attempt, status, producer_text, message,
            asked_at, answered_at
     FROM affiliate_affiliation_requests
     WHERE deleted_at IS NULL AND (?1 IS NULL OR program_id = ?1) AND (?2 IS NULL OR id = ?2)
     ORDER BY program_id, attempt";

/// The live Programs already promoted: with a live Affiliate Link, or with
/// a sale, even one cancelled later.
const PROMOTED_QUERY: &str = "SELECT id FROM affiliate_programs p
     WHERE deleted_at IS NULL AND (?1 IS NULL OR id = ?1)
       AND (EXISTS (SELECT 1 FROM affiliate_links l
                    WHERE l.program_id = p.id AND l.deleted_at IS NULL)
            OR EXISTS (SELECT 1 FROM affiliate_conversions c
                       WHERE c.program_id = p.id AND c.deleted_at IS NULL))";

impl Affiliate {
    /// Where the owner stands with every live Program.
    pub async fn affiliations(&self) -> Result<Vec<ProgramAffiliation>, AffiliateError> {
        let connection = self.database.connection();
        let promoted = promoted_programs(connection, None).await?;
        let mut latest: HashMap<RecordId, AffiliationRequest> = HashMap::new();
        for request in requests_where(connection, None, None).await? {
            // By attempt, so the last one stays.
            latest.insert(request.program, request);
        }
        let prospects = self.prospects(None).await?;
        let programs = self.programs().await?;
        Ok(programs
            .into_iter()
            .map(|program| {
                let mut sources: Vec<_> = prospects
                    .iter()
                    .filter(|prospect| prospect.program == Some(program.id))
                    .collect();
                // The Prospect the owner chose knows better than one that
                // only has the product's name.
                sources.sort_by_key(|prospect| !prospect.chosen);
                let request = latest.remove(&program.id);
                let approved = request
                    .as_ref()
                    .is_some_and(|request| request.status == RequestStatus::Approved);
                ProgramAffiliation {
                    program: program.id,
                    takes: sources
                        .iter()
                        .find_map(|prospect| prospect.signals.affiliation),
                    affiliation_page: sources
                        .iter()
                        .find_map(|prospect| prospect.signals.affiliation_page.clone()),
                    product_page: sources
                        .iter()
                        .find_map(|prospect| prospect.signals.product_page.clone()),
                    awaited: program.platform.has_affiliate_market()
                        && !approved
                        && !promoted.contains(&program.id),
                    request,
                }
            })
            .collect())
    }

    /// Every attempt of `program`, the first one first.
    pub async fn affiliation_requests(
        &self,
        program: RecordId,
    ) -> Result<Vec<AffiliationRequest>, AffiliateError> {
        requests_where(self.database.connection(), Some(program), None).await
    }

    /// Starts preparing a request for `program`: a new attempt, or the one
    /// already in preparation. An asked one waits for its answer first.
    pub async fn start_affiliation_request(
        &self,
        program: RecordId,
    ) -> Result<AffiliationRequest, AffiliateError> {
        self.ensure_affiliate_market(program).await?;
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let latest = requests_where(&transaction, Some(program), None)
            .await?
            .pop();
        match latest.as_ref().map(|latest| latest.status) {
            Some(RequestStatus::Preparing) => {
                return latest.ok_or(AffiliateError::NoSuchRequest);
            }
            Some(RequestStatus::Asked) => return Err(AffiliateError::RequestOpen),
            Some(RequestStatus::Approved) => return Err(AffiliateError::AlreadyAffiliated),
            Some(RequestStatus::Refused) | None => {}
        }
        if is_promoted(&transaction, program).await? {
            return Err(AffiliateError::AlreadyAffiliated);
        }
        let attempt = latest.map_or(1, |latest| latest.attempt + 1);
        let id = self
            .insert_request(&transaction, program, attempt, RequestStatus::Preparing)
            .await?;
        let started = request_of(&transaction, id).await?;
        transaction.commit().await?;
        Ok(started)
    }

    /// "Já sou afiliado": the producer took the owner without a request, or
    /// already answered it. An open attempt becomes approved; without one,
    /// an approved attempt is recorded, unless a link or a sale already
    /// shows it.
    pub async fn confirm_affiliated(&self, program: RecordId) -> Result<(), AffiliateError> {
        self.ensure_affiliate_market(program).await?;
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let latest = requests_where(&transaction, Some(program), None)
            .await?
            .pop();
        match latest {
            Some(latest) if latest.status.is_open() => {
                self.answer(&transaction, latest.id, RequestStatus::Approved)
                    .await?;
            }
            Some(latest) if latest.status == RequestStatus::Approved => {}
            latest => {
                if !is_promoted(&transaction, program).await? {
                    let attempt = latest.map_or(1, |latest| latest.attempt + 1);
                    self.insert_request(&transaction, program, attempt, RequestStatus::Approved)
                        .await?;
                }
            }
        }
        transaction.commit().await?;
        Ok(())
    }

    /// Keeps what the producer published and the message being written.
    /// Once asked, both stay as they were.
    pub async fn write_affiliation_request(
        &self,
        request: RecordId,
        producer_text: &str,
        message: &str,
    ) -> Result<(), AffiliateError> {
        let changed = self
            .database
            .connection()
            .execute(
                "UPDATE affiliate_affiliation_requests
                 SET producer_text = ?1, message = ?2, updated_at = ?3
                 WHERE id = ?4 AND deleted_at IS NULL AND status = ?5
                   AND (producer_text <> ?1 OR message <> ?2)",
                params![
                    producer_text.trim(),
                    message.trim(),
                    stored(self.clock.now()),
                    request.to_string(),
                    RequestStatus::Preparing.code()
                ],
            )
            .await?;
        if changed == 0 {
            let kept = request_of(self.database.connection(), request).await?;
            if kept.status != RequestStatus::Preparing {
                return Err(AffiliateError::RequestSent);
            }
        }
        Ok(())
    }

    /// "Já pedi": the owner sent the request on the Platform.
    pub async fn mark_asked(&self, request: RecordId) -> Result<(), AffiliateError> {
        self.advance(request, RequestStatus::Asked).await
    }

    /// The producer approved the request.
    pub async fn approve_request(&self, request: RecordId) -> Result<(), AffiliateError> {
        self.advance(request, RequestStatus::Approved).await
    }

    /// The producer refused the request.
    pub async fn refuse_request(&self, request: RecordId) -> Result<(), AffiliateError> {
        self.advance(request, RequestStatus::Refused).await
    }

    /// Adds what the producer asks to an open request. The same text again
    /// is the same Requirement, with the `kind` given last.
    pub async fn add_requirement(
        &self,
        request: RecordId,
        kind: RequirementKind,
        text: &str,
    ) -> Result<(), AffiliateError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(AffiliateError::NoRequirement);
        }
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        ensure_open(&request_of(&transaction, request).await?)?;
        transaction
            .execute(
                "INSERT INTO affiliate_requirements
                     (id, request_id, kind, text, done, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5)
                 ON CONFLICT (request_id, text) WHERE deleted_at IS NULL
                 DO UPDATE SET kind = excluded.kind, updated_at = excluded.updated_at
                 WHERE kind <> excluded.kind",
                params![
                    self.ids.next_id().to_string(),
                    request.to_string(),
                    kind.code(),
                    text,
                    stored(self.clock.now())
                ],
            )
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Marks a Requirement of an open request as done, or not.
    pub async fn mark_requirement(
        &self,
        requirement: RecordId,
        done: bool,
    ) -> Result<(), AffiliateError> {
        self.change_requirement(
            requirement,
            "UPDATE affiliate_requirements SET done = ?3, updated_at = ?2
             WHERE id = ?1 AND done <> ?3",
            done,
        )
        .await
    }

    /// Takes a Requirement out of an open request.
    pub async fn remove_requirement(&self, requirement: RecordId) -> Result<(), AffiliateError> {
        self.change_requirement(
            requirement,
            "UPDATE affiliate_requirements SET deleted_at = ?2, updated_at = ?2
             WHERE id = ?1 AND ?3",
            true,
        )
        .await
    }

    /// Runs `update` (`?1` the Requirement, `?2` now, `?3` `value`) while
    /// its request is open.
    async fn change_requirement(
        &self,
        requirement: RecordId,
        update: &str,
        value: bool,
    ) -> Result<(), AffiliateError> {
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = transaction
            .query(
                "SELECT request_id FROM affiliate_requirements
                 WHERE id = ?1 AND deleted_at IS NULL",
                params![requirement.to_string()],
            )
            .await?;
        let request = match rows.next().await? {
            Some(row) => row.id_at(0)?,
            None => return Err(AffiliateError::NoSuchRequirement),
        };
        drop(rows);
        ensure_open(&request_of(&transaction, request).await?)?;
        transaction
            .execute(
                update,
                params![
                    requirement.to_string(),
                    stored(self.clock.now()),
                    i64::from(value)
                ],
            )
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Moves `request` to `to`, one step at a time: asked after preparing,
    /// answered after asked. Already there, nothing changes.
    async fn advance(&self, request: RecordId, to: RequestStatus) -> Result<(), AffiliateError> {
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let kept = request_of(&transaction, request).await?;
        match (kept.status, to) {
            (from, to) if from == to => return Ok(()),
            (RequestStatus::Preparing, RequestStatus::Asked) => {
                transaction
                    .execute(
                        "UPDATE affiliate_affiliation_requests
                         SET status = ?1, asked_at = ?2, updated_at = ?2 WHERE id = ?3",
                        params![to.code(), stored(self.clock.now()), request.to_string()],
                    )
                    .await?;
            }
            (RequestStatus::Asked, RequestStatus::Approved | RequestStatus::Refused) => {
                self.answer(&transaction, request, to).await?;
            }
            (RequestStatus::Preparing, _) => return Err(AffiliateError::NotAsked),
            (RequestStatus::Asked | RequestStatus::Approved | RequestStatus::Refused, _) => {
                return Err(AffiliateError::RequestAnswered);
            }
        }
        transaction.commit().await?;
        Ok(())
    }

    async fn answer(
        &self,
        on: &Connection,
        request: RecordId,
        answer: RequestStatus,
    ) -> Result<(), AffiliateError> {
        on.execute(
            "UPDATE affiliate_affiliation_requests
             SET status = ?1, answered_at = ?2, updated_at = ?2 WHERE id = ?3",
            params![answer.code(), stored(self.clock.now()), request.to_string()],
        )
        .await?;
        Ok(())
    }

    /// Records an attempt that starts at `status`: in preparation, or
    /// approved without having been asked.
    async fn insert_request(
        &self,
        on: &Connection,
        program: RecordId,
        attempt: u32,
        status: RequestStatus,
    ) -> Result<RecordId, AffiliateError> {
        let id = self.ids.next_id();
        let now = stored(self.clock.now());
        on.execute(
            "INSERT INTO affiliate_affiliation_requests
                 (id, program_id, attempt, status, producer_text, message, answered_at,
                  created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, '', '', ?5, ?6, ?6)",
            params![
                id.to_string(),
                program.to_string(),
                attempt,
                status.code(),
                (!status.is_open()).then(|| now.clone()),
                now.clone()
            ],
        )
        .await?;
        Ok(id)
    }

    async fn ensure_affiliate_market(&self, program: RecordId) -> Result<(), AffiliateError> {
        if self.program(program).await?.platform.has_affiliate_market() {
            Ok(())
        } else {
            Err(AffiliateError::NoAffiliateMarket)
        }
    }
}

fn ensure_open(request: &AffiliationRequest) -> Result<(), AffiliateError> {
    if request.status.is_open() {
        Ok(())
    } else {
        Err(AffiliateError::RequestAnswered)
    }
}

async fn request_of(
    on: &Connection,
    request: RecordId,
) -> Result<AffiliationRequest, AffiliateError> {
    requests_where(on, None, Some(request))
        .await?
        .pop()
        .ok_or(AffiliateError::NoSuchRequest)
}

/// The live requests of `program`, or of every one, and only `only` when
/// given: by Program, the first attempt first.
async fn requests_where(
    on: &Connection,
    program: Option<RecordId>,
    only: Option<RecordId>,
) -> Result<Vec<AffiliationRequest>, AffiliateError> {
    let mut rows = on
        .query(
            REQUEST_QUERY,
            params![
                program.map(|id| id.to_string()),
                only.map(|id| id.to_string())
            ],
        )
        .await?;
    let mut requests = Vec::new();
    while let Some(row) = rows.next().await? {
        let status: String = row.get(3)?;
        requests.push(AffiliationRequest {
            id: row.id_at(0)?,
            program: row.id_at(1)?,
            attempt: row.get(2)?,
            status: RequestStatus::from_code(&status).ok_or(AffiliateError::Unreadable(status))?,
            producer_text: row.get(4)?,
            requirements: Vec::new(),
            message: row.get(5)?,
            asked_at: row.optional_time_at(6)?,
            answered_at: row.optional_time_at(7)?,
        });
    }
    for request in &mut requests {
        request.requirements = requirements_of(on, request.id).await?;
    }
    Ok(requests)
}

async fn requirements_of(
    on: &Connection,
    request: RecordId,
) -> Result<Vec<Requirement>, AffiliateError> {
    let mut rows = on
        .query(
            "SELECT id, kind, text, done FROM affiliate_requirements
             WHERE request_id = ?1 AND deleted_at IS NULL
             ORDER BY created_at, id",
            params![request.to_string()],
        )
        .await?;
    let mut requirements = Vec::new();
    while let Some(row) = rows.next().await? {
        let kind: String = row.get(1)?;
        requirements.push(Requirement {
            id: row.id_at(0)?,
            kind: RequirementKind::from_code(&kind).ok_or(AffiliateError::Unreadable(kind))?,
            text: row.get(2)?,
            done: row.get(3)?,
        });
    }
    Ok(requirements)
}

async fn promoted_programs(
    on: &Connection,
    only: Option<RecordId>,
) -> Result<HashSet<RecordId>, AffiliateError> {
    let mut rows = on
        .query(PROMOTED_QUERY, params![only.map(|id| id.to_string())])
        .await?;
    let mut promoted = HashSet::new();
    while let Some(row) = rows.next().await? {
        promoted.insert(row.id_at(0)?);
    }
    Ok(promoted)
}

async fn is_promoted(on: &Connection, program: RecordId) -> Result<bool, AffiliateError> {
    Ok(!promoted_programs(on, Some(program)).await?.is_empty())
}
