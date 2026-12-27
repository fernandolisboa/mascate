//! Affiliation Requests (#243, ADR 0041): the owner asking a producer to
//! take them as an affiliate of a Program, one row per attempt, with what
//! the producer asks, the message and where the attempt stands. No Platform
//! reports that to the app, so the owner marks every step; the app never
//! sends anything.

use std::collections::{HashMap, HashSet};

use libsql::{Connection, TransactionBehavior, params};
use mascate_kernel::{RecordId, Timestamp, channel_day};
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

pub(crate) const KEEP_WRITTEN_REQUEST_TEXTS: Migration = Migration {
    version: 11,
    name: "keep the promotion plan and sample posts of a request, and where a Requirement came from",
    risky: false,
    sql: "ALTER TABLE affiliate_affiliation_requests ADD COLUMN plan TEXT NOT NULL DEFAULT '';
    ALTER TABLE affiliate_affiliation_requests
        ADD COLUMN sample_posts TEXT NOT NULL DEFAULT '';
    ALTER TABLE affiliate_requirements ADD COLUMN excerpt TEXT NOT NULL DEFAULT '';",
};

pub(crate) const FOLLOW_UP_AND_REFUSAL_REASON: Migration = Migration {
    version: 12,
    name: "keep when the owner followed up a request and why the producer refused it",
    risky: false,
    sql: "ALTER TABLE affiliate_affiliation_requests ADD COLUMN followed_up_at TEXT;
    ALTER TABLE affiliate_affiliation_requests
        ADD COLUMN refusal_reason TEXT NOT NULL DEFAULT '';",
};

/// How many days a request waits for its answer before the owner follows it
/// up. No Platform publishes one, so it is the app's choice (ADR 0041).
pub const FOLLOW_UP_AFTER_DAYS: i64 = 5;

/// Why a Prospect leaves Garimpo when the producer gave no reason.
const REFUSED_WITHOUT_REASON: &str = "O produtor recusou o pedido de afiliação";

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
    /// The words of the producer it was read from; empty when the owner
    /// typed it.
    pub excerpt: String,
    pub done: bool,
}

/// A Requirement the owner confirms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRequirement {
    pub kind: RequirementKind,
    pub text: String,
    /// The words of the producer it was read from, if it was.
    pub excerpt: String,
}

impl NewRequirement {
    /// One the owner typed.
    pub fn typed(kind: RequirementKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            excerpt: String::new(),
        }
    }
}

/// The texts of a request: once asked, as they were sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestTexts {
    /// What the producer published about approving affiliates.
    pub producer_text: String,
    /// The message to the producer.
    pub message: String,
    /// How the owner will promote the product.
    pub plan: String,
    /// Posts that show the producer how the owner writes.
    pub sample_posts: String,
}

impl RequestTexts {
    fn trimmed(&self) -> Self {
        let trimmed = |text: &str| text.trim().to_owned();
        Self {
            producer_text: trimmed(&self.producer_text),
            message: trimmed(&self.message),
            plan: trimmed(&self.plan),
            sample_posts: trimmed(&self.sample_posts),
        }
    }
}

/// One attempt at becoming an affiliate of a Program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AffiliationRequest {
    pub id: RecordId,
    pub program: RecordId,
    /// Counted from 1 in the Program.
    pub attempt: u32,
    pub status: RequestStatus,
    pub texts: RequestTexts,
    /// In the order the owner added them.
    pub requirements: Vec<Requirement>,
    /// `None` when the owner became an affiliate without asking.
    pub asked_at: Option<Timestamp>,
    /// The last time the owner followed it up with the producer.
    pub followed_up_at: Option<Timestamp>,
    pub answered_at: Option<Timestamp>,
    /// Why the producer refused; empty when they did not say.
    pub refusal_reason: String,
}

impl AffiliationRequest {
    /// Whether, at `now`, the producer has left it without an answer for
    /// [`FOLLOW_UP_AFTER_DAYS`] days in Brasília, since it was sent or last
    /// followed up.
    fn needs_follow_up(&self, now: Timestamp) -> bool {
        self.status == RequestStatus::Asked
            && self.followed_up_at.or(self.asked_at).is_some_and(|since| {
                (channel_day(now) - channel_day(since)).num_days() >= FOLLOW_UP_AFTER_DAYS
            })
    }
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
    /// The attempts before it, the first one first.
    pub earlier: Vec<AffiliationRequest>,
    /// The owner still has to become an affiliate: its Platform has an
    /// affiliate market, and the Program has no approved attempt, no live
    /// Affiliate Link and no sale.
    pub awaited: bool,
    /// It is time to ask the producer for an answer.
    pub follow_up: bool,
}

const REQUEST_QUERY: &str = "SELECT id, program_id, attempt, status, producer_text, message,
            plan, sample_posts, asked_at, followed_up_at, answered_at, refusal_reason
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
        let mut attempts: HashMap<RecordId, Vec<AffiliationRequest>> = HashMap::new();
        for request in requests_where(connection, None, None).await? {
            attempts.entry(request.program).or_default().push(request);
        }
        let now = self.clock.now();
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
                let mut earlier = attempts.remove(&program.id).unwrap_or_default();
                let request = earlier.pop();
                let approved = request
                    .as_ref()
                    .is_some_and(|request| request.status == RequestStatus::Approved);
                let awaited = program.platform.has_affiliate_market()
                    && !approved
                    && !promoted.contains(&program.id);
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
                    follow_up: awaited
                        && request
                            .as_ref()
                            .is_some_and(|request| request.needs_follow_up(now)),
                    awaited,
                    request,
                    earlier,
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
    /// After a refusal it starts from the texts and Requirements of the
    /// refused attempt, which stays as it was.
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
        let attempt = latest.as_ref().map_or(1, |latest| latest.attempt + 1);
        let id = self
            .insert_request(&transaction, program, attempt, RequestStatus::Preparing)
            .await?;
        if let Some(refused) = &latest {
            self.copy_attempt(&transaction, refused, id).await?;
        }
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
                self.answer(&transaction, latest.id, RequestStatus::Approved, "")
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

    /// Keeps the texts while the owner writes them. Once asked, they stay as
    /// they were.
    pub async fn write_affiliation_request(
        &self,
        request: RecordId,
        texts: &RequestTexts,
    ) -> Result<(), AffiliateError> {
        let texts = texts.trimmed();
        let changed = self
            .database
            .connection()
            .execute(
                "UPDATE affiliate_affiliation_requests
                 SET producer_text = ?1, message = ?2, plan = ?3, sample_posts = ?4,
                     updated_at = ?5
                 WHERE id = ?6 AND deleted_at IS NULL AND status = ?7
                   AND (producer_text <> ?1 OR message <> ?2 OR plan <> ?3
                        OR sample_posts <> ?4)",
                params![
                    texts.producer_text,
                    texts.message,
                    texts.plan,
                    texts.sample_posts,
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

    /// The producer refused the request, for `reason` when they said one.
    pub async fn refuse_request(
        &self,
        request: RecordId,
        reason: &str,
    ) -> Result<(), AffiliateError> {
        self.advance_with(request, RequestStatus::Refused, reason.trim())
            .await
    }

    /// "Já cobrei": the owner asked the producer for an answer, and the days
    /// without one count again from now.
    pub async fn mark_followed_up(&self, request: RecordId) -> Result<(), AffiliateError> {
        let changed = self
            .database
            .connection()
            .execute(
                "UPDATE affiliate_affiliation_requests
                 SET followed_up_at = ?1, updated_at = ?1
                 WHERE id = ?2 AND deleted_at IS NULL AND status = ?3",
                params![
                    stored(self.clock.now()),
                    request.to_string(),
                    RequestStatus::Asked.code()
                ],
            )
            .await?;
        if changed == 0 {
            let kept = request_of(self.database.connection(), request).await?;
            return Err(match kept.status {
                RequestStatus::Preparing => AffiliateError::NotAsked,
                _ => AffiliateError::RequestAnswered,
            });
        }
        Ok(())
    }

    /// "Procurar outro": the owner gives up on `program` after its last
    /// attempt was refused, so every Prospect of its product is dismissed
    /// with the producer's reason. A Program added by hand has none.
    pub async fn dismiss_refused_product(&self, program: RecordId) -> Result<(), AffiliateError> {
        let latest = self
            .affiliation_requests(program)
            .await?
            .pop()
            .ok_or(AffiliateError::NoSuchRequest)?;
        match latest.status {
            RequestStatus::Refused => {}
            RequestStatus::Preparing | RequestStatus::Asked => {
                return Err(AffiliateError::RequestOpen);
            }
            RequestStatus::Approved => return Err(AffiliateError::AlreadyAffiliated),
        }
        let reason = match latest.refusal_reason.as_str() {
            "" => REFUSED_WITHOUT_REASON.to_owned(),
            said => format!("{REFUSED_WITHOUT_REASON}: {said}"),
        };
        for prospect in self.prospects(None).await? {
            if prospect.program == Some(program) {
                self.dismiss_prospect(prospect.id, &reason).await?;
            }
        }
        Ok(())
    }

    /// Adds what the producer asks to an open request, all or nothing. The
    /// same text again is the same Requirement, with the kind given last and
    /// the excerpt it was read from, if any.
    pub async fn add_requirements(
        &self,
        request: RecordId,
        requirements: &[NewRequirement],
    ) -> Result<(), AffiliateError> {
        if requirements
            .iter()
            .any(|requirement| requirement.text.trim().is_empty())
        {
            return Err(AffiliateError::NoRequirement);
        }
        let connection = self.database.connect_for_transaction().await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        ensure_open(&request_of(&transaction, request).await?)?;
        for requirement in requirements {
            transaction
                .execute(
                    "INSERT INTO affiliate_requirements
                         (id, request_id, kind, text, excerpt, done, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?6)
                     ON CONFLICT (request_id, text) WHERE deleted_at IS NULL
                     DO UPDATE SET kind = excluded.kind,
                         excerpt = CASE excluded.excerpt WHEN '' THEN excerpt
                                   ELSE excluded.excerpt END,
                         updated_at = excluded.updated_at
                     WHERE kind <> excluded.kind
                        OR excluded.excerpt NOT IN ('', excerpt)",
                    params![
                        self.ids.next_id().to_string(),
                        request.to_string(),
                        requirement.kind.code(),
                        requirement.text.trim(),
                        requirement.excerpt.trim(),
                        stored(self.clock.now())
                    ],
                )
                .await?;
        }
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
        self.advance_with(request, to, "").await
    }

    /// [`Self::advance`], with why the producer refused.
    async fn advance_with(
        &self,
        request: RecordId,
        to: RequestStatus,
        refusal_reason: &str,
    ) -> Result<(), AffiliateError> {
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
                self.answer(&transaction, request, to, refusal_reason)
                    .await?;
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
        refusal_reason: &str,
    ) -> Result<(), AffiliateError> {
        on.execute(
            "UPDATE affiliate_affiliation_requests
             SET status = ?1, answered_at = ?2, refusal_reason = ?3, updated_at = ?2
             WHERE id = ?4",
            params![
                answer.code(),
                stored(self.clock.now()),
                refusal_reason,
                request.to_string()
            ],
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

    /// Copies the texts and Requirements of `from` into the new attempt `to`.
    async fn copy_attempt(
        &self,
        on: &Connection,
        from: &AffiliationRequest,
        to: RecordId,
    ) -> Result<(), AffiliateError> {
        on.execute(
            "UPDATE affiliate_affiliation_requests
             SET producer_text = ?1, message = ?2, plan = ?3, sample_posts = ?4
             WHERE id = ?5",
            params![
                from.texts.producer_text.as_str(),
                from.texts.message.as_str(),
                from.texts.plan.as_str(),
                from.texts.sample_posts.as_str(),
                to.to_string()
            ],
        )
        .await?;
        for requirement in &from.requirements {
            on.execute(
                "INSERT INTO affiliate_requirements
                     (id, request_id, kind, text, excerpt, done, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    self.ids.next_id().to_string(),
                    to.to_string(),
                    requirement.kind.code(),
                    requirement.text.as_str(),
                    requirement.excerpt.as_str(),
                    requirement.done,
                    stored(self.clock.now())
                ],
            )
            .await?;
        }
        Ok(())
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
            texts: RequestTexts {
                producer_text: row.get(4)?,
                message: row.get(5)?,
                plan: row.get(6)?,
                sample_posts: row.get(7)?,
            },
            requirements: Vec::new(),
            asked_at: row.optional_time_at(8)?,
            followed_up_at: row.optional_time_at(9)?,
            answered_at: row.optional_time_at(10)?,
            refusal_reason: row.get(11)?,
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
            "SELECT id, kind, text, excerpt, done FROM affiliate_requirements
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
            excerpt: row.get(3)?,
            done: row.get(4)?,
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
