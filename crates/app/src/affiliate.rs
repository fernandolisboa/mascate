//! Afiliação (#77): the commissions dashboard of the period (#81), every
//! Commission with its Platform, Program, product, sale date, amount and
//! status, filtered by status, reversals and cancelled sales listed apart,
//! and the form to record a Commission by hand for Platforms without an API
//! or a file. The Commissions Sync (#78) reads each connected Platform at
//! start, every hour and on "Sincronizar agora"; the Amazon earnings report
//! comes in by file (#83). The dashboard groups by Promotion Channel too
//! (#101), named from the Marketing, and the clicks on Short Links, read in
//! the same Sync (#159). Below them, the products promoted (#86), their
//! Affiliate Links per Promotion Channel (#99), the Programs' promotion
//! rules (#98) and the Payouts (#79). The rules live in Affiliate (ADR
//! 0030).

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use chrono::Local;
use futures::executor::block_on;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{
    Disableable as _, IndexPath, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, Global, Hsla, SharedString, Subscription, Task, Window, div, px,
};
use mascate_affiliate::{
    Affiliate, AffiliateError, AffiliatePlatform, AffiliateSync, ClicksRead, Commission,
    CommissionFilter, CommissionSource, CommissionStatus, LastSync, ManualCommission, Recorded,
    TagRefusal,
};
use mascate_integrations::{Connection, ConnectionState, Connections};
use mascate_kernel::{ChannelSpend, Currency, Money, PlatformError, RecordId, parse_amount};
use mascate_marketing::PromotionChannel;
use mascate_platform::Flags;

use crate::affiliate_links::{AffiliateLinkCreated, AffiliateLinksSection, ProgramAdded};
use crate::affiliate_panels::{self, AffiliatePanelsSection, PanelRead, Panels};
use crate::amazon_import::{AmazonImportSection, CommissionsImported};
use crate::appearance::{Tokens, look};
use crate::background::{self, Failure, Job, Party};
use crate::catalog::{NO_DATABASE, day, day_and_time};
use crate::commission_dashboard::{Clicks, CommissionDashboard};
use crate::connections::AppConnections;
use crate::destination;
use crate::failures;
use crate::forms::{Outcome, amount_text, channel_report, day_text, input, notice, parse_day};
use crate::kit;
use crate::layout;
use crate::long_list::LongList;
use crate::parts::ScreenParts;
use crate::payouts::{PayoutsChanged, PayoutsSection};
use crate::preferences;
use crate::product_links::{CreateLinkFor, ProductLinksChanged, ProductLinksSection};
use crate::program_joins::{ProgramJoinsSection, ProgramsJoined};
use crate::promotion_channels::{self, ChannelChanges, promotion_channels};
use crate::promotion_rules::PromotionRulesSection;
use crate::promotion_spends;
use crate::restricted::AppFlags;
use crate::sales::day_start;
use crate::short_io;
use crate::shortcuts;
use crate::side_by_side::{joined, side_by_side};
use crate::span::{SpanChanged, SpanPicker};
use crate::work_context::WorkContext;

/// The app's Commissions; absent when the database did not open.
pub struct AppAffiliate(pub Arc<Affiliate>);

impl Global for AppAffiliate {}

pub(crate) fn affiliate(cx: &App) -> Option<Arc<Affiliate>> {
    cx.try_global::<AppAffiliate>().map(|app| app.0.clone())
}

/// Counts the changes to the Commissions, so what depends on them (the
/// income Reminder, the Painel) reads them again.
#[derive(Default)]
pub struct CommissionChanges(pub u64);

impl Global for CommissionChanges {}

/// The Platforms the Commissions Sync reads, each behind its Connection.
/// Each Platform's slice adds its adapter here.
pub struct CommissionSources(pub Vec<(Connection, Arc<dyn CommissionSource>)>);

impl Global for CommissionSources {}

fn sources(cx: &App) -> Vec<(Connection, Arc<dyn CommissionSource>)> {
    cx.try_global::<CommissionSources>()
        .map(|sources| sources.0.clone())
        .unwrap_or_default()
}

/// The Commissions Syncs since the app opened; the screen reads the
/// Commissions again after each.
#[derive(Default)]
pub struct CommissionSyncs {
    pub finished: u64,
    pub running: bool,
}

impl Global for CommissionSyncs {}

/// How often the Commissions Sync runs with the app open or in the tray:
/// Commissions change slowly and Platforms limit requests (ADR 0030).
const SYNC_EVERY: Duration = Duration::from_secs(60 * 60);

/// What one Platform's part of a Sync did.
pub struct SyncOutcome {
    party: Party,
    result: Result<AffiliateSync, Failure>,
}

/// What one Sync did: each connected Platform, then the clicks on Short
/// Links when Short.io is connected.
pub struct SyncRound {
    outcomes: Vec<SyncOutcome>,
    clicks: Option<Result<ClicksRead, AffiliateError>>,
}

impl SyncRound {
    fn read_nothing(&self) -> bool {
        self.outcomes.is_empty() && self.clicks.is_none()
    }
}

/// Syncs the Commissions now and then every hour, for as long as the app
/// runs.
pub fn start_syncing(cx: &mut App) {
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        loop {
            if let Some(round) = cx.update(sync_now) {
                let round = round.await;
                cx.update(|cx| finished(round, cx));
            }
            executor.timer(SYNC_EVERY).await;
        }
    })
    .detach();
}

/// Runs a Sync of every connected Platform off the UI thread, all at once
/// with the affiliate panels, one after the other in the same browser, and
/// the clicks on Short Links (ADR 0042); `None` while one is already running or without
/// the database. A Platform without its Connection is skipped, not failed.
pub fn sync_now(cx: &mut App) -> Option<Task<SyncRound>> {
    let affiliate = affiliate(cx)?;
    if cx.default_global::<CommissionSyncs>().running {
        return None;
    }
    let sources = sources(cx);
    let panels = affiliate_panels::panels(cx);
    let flags = cx.try_global::<AppFlags>().map(|app| app.flags.clone());
    let connections = cx.global::<AppConnections>().0.clone();
    let shortener = short_io::adapter(cx)
        .filter(|_| connections.state(Connection::ShortIo) == ConnectionState::Connected);
    cx.default_global::<CommissionSyncs>().running = true;
    Some(cx.background_executor().spawn(async move {
        let affiliate = &affiliate;
        thread::scope(|scope| {
            let platforms = scope.spawn(|| {
                side_by_side(&sources, |(connection, source)| {
                    source_outcome(affiliate, &connections, *connection, source.as_ref())
                })
            });
            let panels = scope.spawn(|| match (&panels, &flags) {
                (Some(panels), Some(flags)) => block_on(panel_outcomes(affiliate, panels, flags)),
                _ => Vec::new(),
            });
            let clicks = scope.spawn(|| {
                match block_on(affiliate.read_clicks(shortener.as_ref()?.as_ref())) {
                    Err(AffiliateError::Platform(PlatformError::NotConnected)) => None,
                    read => Some(read),
                }
            });
            let mut outcomes: Vec<SyncOutcome> = joined(platforms).into_iter().flatten().collect();
            outcomes.extend(joined(panels));
            SyncRound {
                outcomes,
                clicks: joined(clicks),
            }
        })
    }))
}

/// One Platform read by its API; `None` when its Connection is not up.
async fn source_outcome(
    affiliate: &Affiliate,
    connections: &Connections,
    connection: Connection,
    source: &dyn CommissionSource,
) -> Option<SyncOutcome> {
    if connections.state(connection) != ConnectionState::Connected {
        return None;
    }
    let platform = source.platform();
    let result = match affiliate.sync(source).await {
        Err(AffiliateError::Platform(PlatformError::NotConnected)) => return None,
        synced => synced.map_err(|error| why(&error, sync_failure(platform, &error))),
    };
    Some(SyncOutcome {
        party: Party::Connection(connection),
        result,
    })
}

/// `text`, which says what `error` means, with whether the login did it.
fn why(error: &AffiliateError, text: String) -> Failure {
    match error {
        AffiliateError::Platform(refused) => Failure::of(refused, text),
        _ => text.into(),
    }
}

/// Each panel that is on and can be read, read; one waiting for the owner
/// (no browser, a login) is left for its section to show.
async fn panel_outcomes(affiliate: &Affiliate, panels: &Panels, flags: &Flags) -> Vec<SyncOutcome> {
    let on = match panels.on(flags).await {
        Ok(on) => on,
        Err(error) => {
            return vec![SyncOutcome {
                party: Party::App,
                result: Err(failures::technical(
                    "Não consegui ler as funcionalidades restritas para ler os painéis",
                    &error,
                )
                .into()),
            }];
        }
    };
    let mut outcomes = Vec::new();
    for (site, panel) in on {
        if !panel.state().can_read() {
            continue;
        }
        let result = match affiliate.sync(panel.as_ref()).await {
            Err(AffiliateError::Platform(PlatformError::NotConnected)) => continue,
            synced => {
                synced.map_err(|error| why(&error, affiliate_panels::failure_text(site, &error)))
            }
        };
        outcomes.push(SyncOutcome {
            party: Party::Panel(panel.platform()),
            result,
        });
    }
    outcomes
}

/// Keeps what failed for Hoje, and tells the screen and the income Reminder
/// that a Sync ran.
pub fn finished(round: SyncRound, cx: &mut App) {
    if let Some(Err(AffiliateError::Platform(PlatformError::Expired))) = &round.clicks {
        short_io::expired(cx);
    }
    let SyncRound { outcomes, clicks } = round;
    let changed = outcomes.iter().any(|outcome| {
        outcome
            .result
            .as_ref()
            .is_ok_and(AffiliateSync::changed_anything)
    });
    let failed = outcomes
        .into_iter()
        .filter_map(|outcome| Some((outcome.party, outcome.result.err()?)))
        .collect();
    background::ran(Job::Commissions, failed, cx);
    let clicks_failed = clicks.and_then(Result::err).map(|error| {
        let failure = why(&error, short_io::clicks_failure(&error));
        (Party::Connection(Connection::ShortIo), failure)
    });
    background::ran(Job::Clicks, clicks_failed.into_iter().collect(), cx);
    let syncs = cx.default_global::<CommissionSyncs>();
    syncs.running = false;
    syncs.finished += 1;
    if changed {
        cx.update_default_global::<CommissionChanges, _>(|changes, _| changes.0 += 1);
    }
}

/// Why a Platform's part of the Sync failed, as the owner reads it.
fn sync_failure(platform: AffiliatePlatform, error: &AffiliateError) -> String {
    let name = platform.name();
    match error {
        AffiliateError::Platform(PlatformError::Expired) => {
            format!("A {name} não aceitou as chaves: confira cada uma em Configurações › Conexões.")
        }
        AffiliateError::Platform(PlatformError::RateLimited) => format!(
            "A {name} pediu para esperar e continuou pedindo; o próximo Sync tenta de novo."
        ),
        AffiliateError::Platform(PlatformError::Refused(why)) => {
            format!(
                "A {name} recusou a consulta: {}. Confira as permissões das chaves em \
                 Configurações › Conexões.",
                failures::reason(why)
            )
        }
        AffiliateError::Platform(PlatformError::NotFound) => {
            format!("A {name} não encontrou as vendas pedidas.")
        }
        AffiliateError::Platform(PlatformError::Failed(why)) => {
            failures::unreachable(&format!("a {name}"), why)
        }
        error => failure(error),
    }
}

/// What a Sync did on each Platform and with the clicks, for the screen
/// that ran it.
fn round_report(round: &SyncRound) -> Outcome {
    let platforms = round.outcomes.iter().map(|outcome| {
        let line = match &outcome.result {
            Ok(sync) => Ok(synced_text(sync)),
            Err(failure) => Err(failure.text.clone()),
        };
        (outcome.party.name(), line)
    });
    let clicks = round.clicks.iter().map(|read| {
        let line = match read {
            Ok(read) => Ok(short_io::clicks_text(read)),
            Err(error) => Err(short_io::clicks_failure(error)),
        };
        ("Cliques do Short.io".to_owned(), line)
    });
    channel_report(platforms.chain(clicks).collect())
}

/// "2 novas e 1 mudou de status", "nada novo, 1 repasse novo ou mudado".
fn synced_text(sync: &AffiliateSync) -> String {
    let payouts = match sync.payouts.added + sync.payouts.changed {
        0 => String::new(),
        1 => ", 1 repasse novo ou mudado".into(),
        count => format!(", {count} repasses novos ou mudados"),
    };
    format!("{}{payouts}", recorded_text(&sync.recorded))
}

/// "nada novo", "2 novas e 1 mudou de status".
pub(crate) fn recorded_text(recorded: &Recorded) -> String {
    let added = match recorded.added {
        0 => None,
        1 => Some("1 nova".to_owned()),
        count => Some(format!("{count} novas")),
    };
    let changed = match recorded.changed {
        0 => None,
        1 => Some("1 mudou de status".to_owned()),
        count => Some(format!("{count} mudaram de status")),
    };
    match (added, changed) {
        (None, None) => "nada novo".into(),
        (Some(text), None) | (None, Some(text)) => text,
        (Some(added), Some(changed)) => format!("{added} e {changed}"),
    }
}

/// The Reminders Affiliate raises now. A failure raises nothing.
pub(crate) async fn raised_reminders(affiliate: Option<Arc<Affiliate>>) -> Vec<&'static str> {
    let Some(affiliate) = affiliate else {
        return Vec::new();
    };
    affiliate.raised_reminders().await.unwrap_or_else(|error| {
        mascate_platform::log_error!(
            "could not check the Commissions for the income Reminder: {error}"
        );
        Vec::new()
    })
}

/// The statuses the main list shows. Reversals are listed apart, because
/// the money went back to the buyer, and so are cancelled sales, because
/// there never was a Commission.
const LISTED: [CommissionStatus; 3] = [
    CommissionStatus::Pending,
    CommissionStatus::Approved,
    CommissionStatus::Paid,
];

/// One Platform in a form's picker.
#[derive(Clone)]
pub(crate) struct PlatformChoice {
    value: AffiliatePlatform,
    title: SharedString,
}

impl SearchableListItem for PlatformChoice {
    type Value = AffiliatePlatform;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &AffiliatePlatform {
        &self.value
    }
}

pub(crate) type PlatformSelect = Entity<SelectState<SearchableVec<PlatformChoice>>>;

/// Platforms without an API or a file come first: they are why the forms
/// exist.
const FORM_PLATFORMS: [AffiliatePlatform; 9] = [
    AffiliatePlatform::MercadoLivre,
    AffiliatePlatform::Magalu,
    AffiliatePlatform::Amazon,
    AffiliatePlatform::Shopee,
    AffiliatePlatform::Hotmart,
    AffiliatePlatform::Kiwify,
    AffiliatePlatform::Monetizze,
    AffiliatePlatform::Eduzz,
    AffiliatePlatform::Other,
];

/// A picker of the Platforms, the first one picked.
pub(crate) fn platform_select<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
) -> PlatformSelect {
    let choices = SearchableVec::new(
        FORM_PLATFORMS
            .map(|value| PlatformChoice {
                value,
                title: value.name().into(),
            })
            .to_vec(),
    );
    cx.new(|cx| SelectState::new(choices, Some(IndexPath::new(0)), window, cx))
}

/// The Platform a form records for: the Work Context's, fixed, or the one
/// picked in All.
pub(crate) fn form_platform(select: &PlatformSelect, cx: &App) -> Option<AffiliatePlatform> {
    preferences::work_context(cx)
        .affiliate_platform()
        .or_else(|| select.read(cx).selected_value().copied())
}

/// A form's Platform field: the picker in All, the Work Context's Platform,
/// fixed, in one.
pub(crate) fn platform_field(select: &PlatformSelect, cx: &App) -> AnyElement {
    match preferences::work_context(cx).affiliate_platform() {
        Some(platform) => {
            let t = look(cx).tokens;
            div()
                .h(px(24.))
                .flex()
                .items_center()
                .child(kit::tag(platform.name(), t.accent_text, cx))
                .into_any_element()
        }
        None => Select::new(select).small().into_any_element(),
    }
}

/// A tab of the screen (#264).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AffiliateTab {
    #[default]
    Commissions,
    Links,
    Programs,
    Payouts,
}

impl AffiliateTab {
    pub const ALL: [AffiliateTab; 4] = [
        AffiliateTab::Commissions,
        AffiliateTab::Links,
        AffiliateTab::Programs,
        AffiliateTab::Payouts,
    ];

    pub fn name(self) -> &'static str {
        match self {
            AffiliateTab::Commissions => "Comissões",
            AffiliateTab::Links => "Links e produtos",
            AffiliateTab::Programs => "Programas",
            AffiliateTab::Payouts => "Repasses",
        }
    }

    /// The headings a text may name instead of the tab.
    pub fn headings(self) -> &'static [&'static str] {
        match self {
            AffiliateTab::Links => &["Links de afiliado", "Produtos divulgados"],
            _ => &[],
        }
    }
}

/// What one read of the screen brings.
struct Snapshot {
    commissions: Vec<Commission>,
    clicks: Clicks,
    synced: Vec<(AffiliatePlatform, Option<LastSync>)>,
    /// The Promotion Channels' names, from the Marketing.
    channels: Result<Vec<PromotionChannel>, String>,
    /// What each channel spent in the period, from the Marketing (#196).
    spends: Result<Vec<ChannelSpend>, String>,
}

pub struct AffiliateScreen {
    tab: AffiliateTab,
    /// Whether the form for a new Commission is open.
    writing: bool,
    span: Entity<SpanPicker>,
    /// `None` lists every status of [`LISTED`].
    status: Option<CommissionStatus>,
    /// The period's Commissions, of every status.
    commissions: Vec<Commission>,
    dashboard: Entity<CommissionDashboard>,
    /// Each Platform the Sync reads, with its last Sync that went through.
    synced: Vec<(AffiliatePlatform, Option<LastSync>)>,
    /// What the last Sync this screen started brought.
    sync_outcome: Option<Outcome>,
    platform: PlatformSelect,
    program: Entity<InputState>,
    product: Entity<InputState>,
    sold_on: Entity<InputState>,
    amount: Entity<InputState>,
    currency: Currency,
    form_status: CommissionStatus,
    /// The Commission the form is editing, if any.
    editing: Option<RecordId>,
    /// The Commission asking to confirm its deletion.
    deleting: Option<RecordId>,
    busy: bool,
    listed_list: LongList,
    reversed_list: LongList,
    cancelled_list: LongList,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    /// Whether a read has landed: until then nothing is known to be empty.
    loaded: bool,
    form: Option<Outcome>,
    outcome: Option<Outcome>,
    import: Entity<AmazonImportSection>,
    payouts: Entity<PayoutsSection>,
    links: Entity<ProductLinksSection>,
    pub(crate) affiliate_links: Entity<AffiliateLinksSection>,
    joins: Entity<ProgramJoinsSection>,
    rules: Entity<PromotionRulesSection>,
    panels: Entity<AffiliatePanelsSection>,
    _subscriptions: Vec<Subscription>,
}

impl AffiliateScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let platform = platform_select(window, cx);
        let sold_on = input("dd/mm/aaaa", window, cx);
        sold_on.update(cx, |field, cx| field.set_value(today(), window, cx));
        let payouts = cx.new(|cx| PayoutsSection::new(window, cx));
        let span = cx.new(|cx| SpanPicker::new(window, cx));
        let import = cx.new(|_| AmazonImportSection::default());
        let links = cx.new(|cx| ProductLinksSection::new(window, cx));
        let affiliate_links = cx.new(|cx| AffiliateLinksSection::new(window, cx));
        let joins = cx.new(|cx| ProgramJoinsSection::new(window, cx));
        let rules = cx.new(|cx| PromotionRulesSection::new(window, cx));
        let panels = cx.new(|_| AffiliatePanelsSection::default());
        let subscriptions = vec![
            // A Sync in the background brings Commissions this screen has not read.
            cx.observe_global_in::<CommissionSyncs>(window, Self::refresh),
            // A channel renamed or deleted in Divulgação names the dashboard's
            // groups.
            cx.observe_global_in::<ChannelChanges>(window, Self::read_commissions),
            // A Payout recorded or deleted changes what is paid, here and on
            // the Painel.
            cx.subscribe_in(
                &payouts,
                window,
                |this, _, _: &PayoutsChanged, window, cx| {
                    cx.update_default_global::<CommissionChanges, _>(|changes, _| changes.0 += 1);
                    this.read_commissions(window, cx)
                },
            ),
            cx.subscribe_in(&span, window, |this, _, _: &SpanChanged, window, cx| {
                this.refresh(window, cx)
            }),
            // A first read brings its Program and its products along.
            cx.subscribe_in(&panels, window, |this, _, _: &PanelRead, window, cx| {
                cx.update_default_global::<CommissionChanges, _>(|changes, _| changes.0 += 1);
                this.refresh(window, cx)
            }),
            cx.subscribe_in(
                &import,
                window,
                |this, _, _: &CommissionsImported, window, cx| {
                    cx.update_default_global::<CommissionChanges, _>(|changes, _| changes.0 += 1);
                    this.refresh(window, cx)
                },
            ),
            // A link moves Commissions between Products on the sheet and the
            // Painel.
            cx.subscribe(&links, |_, _, _: &ProductLinksChanged, cx| {
                cx.update_default_global::<CommissionChanges, _>(|changes, _| changes.0 += 1);
            }),
            // The sales carrying the new link's marking join its channel.
            cx.subscribe_in(
                &affiliate_links,
                window,
                |this, _, _: &AffiliateLinkCreated, window, cx| this.read_commissions(window, cx),
            ),
            cx.subscribe_in(
                &affiliate_links,
                window,
                |this, _, _: &ProgramAdded, window, cx| {
                    this.rules.update(cx, |rules, cx| rules.refresh(window, cx))
                },
            ),
            // A sale joined to a Program added by hand changes its Program
            // everywhere.
            cx.subscribe_in(&joins, window, |this, _, _: &ProgramsJoined, window, cx| {
                cx.update_default_global::<CommissionChanges, _>(|changes, _| changes.0 += 1);
                this.refresh(window, cx)
            }),
            cx.subscribe_in(
                &links,
                window,
                |this, _, wanted: &CreateLinkFor, window, cx| {
                    let product = Some(wanted.product.clone());
                    this.affiliate_links.update(cx, |links, cx| {
                        links.open(wanted.program, product, window, cx)
                    });
                },
            ),
        ];
        let mut screen = Self {
            tab: AffiliateTab::default(),
            writing: false,
            span,
            status: None,
            commissions: Vec::new(),
            dashboard: cx.new(|_| CommissionDashboard::default()),
            synced: Vec::new(),
            sync_outcome: None,
            platform,
            program: input("Igual à plataforma", window, cx),
            product: input("Fone Bluetooth", window, cx),
            sold_on,
            amount: input("12,40", window, cx),
            currency: Currency::Brl,
            form_status: CommissionStatus::Pending,
            editing: None,
            deleting: None,
            busy: false,
            listed_list: LongList::new("commissions"),
            reversed_list: LongList::new("reversed-commissions"),
            cancelled_list: LongList::new("cancelled-commissions"),
            reads: 0,
            loaded: false,
            form: None,
            outcome: None,
            import,
            payouts,
            links,
            affiliate_links,
            joins,
            rules,
            panels,
            _subscriptions: subscriptions,
        };
        screen.refresh(window, cx);
        screen
    }

    pub fn step_tab(&mut self, by: isize, cx: &mut Context<Self>) {
        self.open(shortcuts::stepped(&AffiliateTab::ALL, self.tab, by), cx);
    }

    pub fn open(&mut self, tab: AffiliateTab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }

    /// Reads the Commissions and the Payouts again, as when the screen
    /// comes into view.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_commissions(window, cx);
        let paid = self.span.read(cx).during();
        self.payouts
            .update(cx, |payouts, cx| payouts.refresh(paid, window, cx));
        self.links.update(cx, |links, cx| links.refresh(window, cx));
        self.affiliate_links
            .update(cx, |links, cx| links.refresh(window, cx));
        self.joins.update(cx, |joins, cx| joins.refresh(window, cx));
        self.rules.update(cx, |rules, cx| rules.refresh(window, cx));
        self.panels
            .update(cx, |panels, cx| panels.refresh(window, cx));
    }

    /// Follows a new Work Context: the form stops editing a Commission of a
    /// Platform it does not show, each section closes what it had open on
    /// one without sending it, and everything is read again for the
    /// context.
    pub fn follow_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let context = preferences::work_context(cx);
        let editing = self.editing.and_then(|id| {
            self.commissions
                .iter()
                .find(|commission| commission.id == id)
        });
        if editing.is_some_and(|commission| !context.shows_platform(commission.platform)) {
            self.clear_form(window, cx);
            self.form = None;
        }
        self.deleting = None;
        self.payouts.update(cx, PayoutsSection::follow_context);
        self.links.update(cx, ProductLinksSection::follow_context);
        self.affiliate_links
            .update(cx, AffiliateLinksSection::follow_context);
        self.rules.update(cx, PromotionRulesSection::follow_context);
        self.joins.update(cx, ProgramJoinsSection::follow_context);
        self.panels.update(cx, |_, cx| cx.notify());
        if !context.shows_platform(AffiliatePlatform::Amazon) {
            self.import.update(cx, AmazonImportSection::cancel);
        }
        self.refresh(window, cx);
    }

    fn read_commissions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx, |_| async { Ok(None) }, |_, _: (), _, _| {});
    }

    /// Runs `change` off the UI thread, then reads the Commissions of the
    /// period again and hands what the change returned to `then`.
    fn run<T, F, Fut>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: F,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: FnOnce(Arc<Affiliate>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Option<T>, AffiliateError>> + Send,
    {
        let Some(affiliate) = affiliate(cx) else {
            return;
        };
        let channels = promotion_channels(cx);
        let spending = promotion_spends::promotion_spends(cx);
        let sold = self.span.read(cx).during();
        let days = self.span.read(cx).days();
        let mut platforms: Vec<AffiliatePlatform> = sources(cx)
            .iter()
            .map(|(_, source)| source.platform())
            .collect();
        let panels = affiliate_panels::panels(cx);
        let flags = cx.try_global::<AppFlags>().map(|app| app.flags.clone());
        self.reads += 1;
        let read = self.reads;
        self.busy = true;
        let working = cx.background_executor().spawn(async move {
            let changed = change(affiliate.clone()).await;
            let snapshot = async {
                let commissions = affiliate
                    .commissions(&CommissionFilter {
                        statuses: Vec::new(),
                        sold: sold.clone(),
                    })
                    .await?;
                if let (Some(panels), Some(flags)) = (panels, flags) {
                    // A panel's flag that cannot be read leaves it out of
                    // the line; its section says why.
                    for (_, panel) in panels.on(&flags).await.unwrap_or_default() {
                        platforms.push(panel.platform());
                    }
                }
                let mut synced = Vec::new();
                for platform in platforms {
                    synced.push((platform, affiliate.last_sync(platform).await?));
                }
                let clicks = Clicks {
                    links: affiliate.link_clicks(sold.clone()).await?,
                    affiliate_links: affiliate.links().await?,
                    read_at: affiliate.clicks_read_at().await?,
                };
                let channels = match channels {
                    Some(channels) => channels
                        .channels()
                        .await
                        .map_err(|error| promotion_channels::failure(&error)),
                    None => Ok(Vec::new()),
                };
                let spends = match spending {
                    Some(spending) => spending
                        .spent(days)
                        .await
                        .map_err(|error| promotion_spends::failure(&error)),
                    None => Ok(Vec::new()),
                };
                Ok::<_, AffiliateError>(Snapshot {
                    commissions,
                    clicks,
                    synced,
                    channels,
                    spends,
                })
            }
            .await;
            (changed, snapshot)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (changed, snapshot) = working.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.reads == read {
                    this.loaded = true;
                    this.busy = false;
                    match snapshot {
                        Ok(mut snapshot) => {
                            let context = preferences::work_context(cx);
                            // A Platform's part of each spend weighs it
                            // against the Commissions of every Platform.
                            let spends = match &snapshot.spends {
                                Ok(spends) => context.spends_in(
                                    spends,
                                    &snapshot.commissions,
                                    &snapshot.clicks.affiliate_links,
                                ),
                                Err(error) => {
                                    this.outcome = Some(Outcome::Failed(error.clone().into()));
                                    Vec::new()
                                }
                            };
                            snapshot
                                .commissions
                                .retain(|commission| context.shows_platform(commission.platform));
                            let channels = match snapshot.channels {
                                Ok(channels) => Some(channels),
                                Err(error) => {
                                    this.outcome = Some(Outcome::Failed(error.into()));
                                    None
                                }
                            };
                            this.dashboard.update(cx, |dashboard, cx| {
                                dashboard.show(
                                    snapshot.commissions.clone(),
                                    spends,
                                    channels,
                                    snapshot.clicks.in_context(context),
                                    cx,
                                )
                            });
                            this.commissions = snapshot.commissions;
                            this.synced = snapshot.synced;
                        }
                        Err(error) => this.outcome = Some(Outcome::Failed(failure(&error).into())),
                    }
                }
                match changed {
                    Ok(Some(value)) => {
                        cx.update_default_global::<CommissionChanges, _>(|changes, _| {
                            changes.0 += 1
                        });
                        then(this, value, window, cx);
                    }
                    Ok(None) => {}
                    Err(error) => this.form = Some(Outcome::Failed(failure(&error).into())),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(round) = sync_now(cx) else {
            return;
        };
        self.sync_outcome = None;
        cx.spawn(async move |this, cx| {
            let round = round.await;
            let _ = this.update(cx, |this, cx| {
                this.sync_outcome = Some(if round.read_nothing() {
                    Outcome::Failed(
                        "Nenhuma plataforma de afiliado está conectada; conecte em \
                         Configurações › Conexões."
                            .into(),
                    )
                } else {
                    round_report(&round)
                });
                // Reads the Commissions again, through the screen's observer.
                finished(round, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn sync_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = cx
            .try_global::<CommissionSyncs>()
            .is_some_and(|syncs| syncs.running);
        Button::new("sync-commissions")
            .label("Sincronizar agora")
            .icon(IconName::RefreshCw)
            .primary()
            .small()
            .loading(running)
            .disabled(running)
            .on_click(cx.listener(|this, _, _, cx| this.sync(cx)))
            .into_any_element()
    }

    /// When each Platform was last read. It names up to seven of them, so it
    /// takes the width of the screen instead of sitting by the button.
    fn synced_when(&self, cx: &App) -> AnyElement {
        let context = preferences::work_context(cx);
        let when = self
            .synced
            .iter()
            .filter(|(platform, _)| context.shows_platform(*platform))
            .map(|(platform, last)| match last {
                Some(last) => format!(
                    "{} sincronizada em {}",
                    platform.name(),
                    day_and_time(last.finished_at)
                ),
                None => format!("{} ainda não sincronizada", platform.name()),
            })
            .collect::<Vec<_>>()
            .join(" · ");
        div()
            .text_xs()
            .text_color(look(cx).tokens.text2)
            .child(format!("{when} · de novo a cada hora"))
            .into_any_element()
    }

    /// Why a Platform was not read in the last Sync, one notice each; the
    /// report of a Sync the owner ran already says it.
    fn sync_failures(&self, cx: &App) -> Vec<AnyElement> {
        if self.sync_outcome.is_some() {
            return Vec::new();
        }
        let context = preferences::work_context(cx);
        background::texts(&[Job::Commissions, Job::Clicks], context, cx)
            .into_iter()
            .map(|why| kit::error_notice(why, cx).into_any_element())
            .collect()
    }

    fn pick_status(&mut self, status: Option<CommissionStatus>, cx: &mut Context<Self>) {
        self.status = status;
        cx.notify();
    }

    /// The period's Commissions in `statuses`, latest sale first.
    fn of_status(&self, statuses: &[CommissionStatus]) -> Vec<usize> {
        (0..self.commissions.len())
            .filter(|at| statuses.contains(&self.commissions[*at].status))
            .collect()
    }

    /// The Commissions at `places`, drawn in `list`.
    fn render_commissions(
        &self,
        list: &LongList,
        places: Vec<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ids = places.iter().map(|at| self.commissions[*at].id).collect();
        list.rows(ids, px(12.), cx, move |this, row, cx| {
            let commission = &this.commissions[places[row]];
            let edited = this.editing == Some(commission.id);
            let card = this.render_commission(commission, cx);
            if !edited {
                return card;
            }
            v_flex()
                .gap_2()
                .child(card)
                .child(this.render_form(cx))
                .into_any_element()
        })
        .into_any_element()
    }

    /// The Commission the form describes, or why it cannot be one yet.
    fn written(&self, cx: &App) -> Result<ManualCommission, &'static str> {
        let platform = form_platform(&self.platform, cx).ok_or("Escolha a plataforma.")?;
        let product = self.product.read(cx).value().trim().to_owned();
        if product.is_empty() {
            return Err("Digite o produto da venda.");
        }
        let sold_on = parse_day(&self.sold_on.read(cx).value())
            .ok_or("Digite a data da venda como 01/10/2026.")?;
        let amount = parse_amount(&self.amount.read(cx).value())
            .filter(|amount| !amount.is_sign_negative())
            .ok_or("Digite a comissão como 12,40.")?;
        Ok(ManualCommission {
            platform,
            program: self.program.read(cx).value().trim().to_owned(),
            product,
            sold_at: day_start(sold_on),
            amount: Money::new(amount, self.currency),
            status: self.form_status,
        })
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let manual = match self.written(cx) {
            Ok(manual) => manual,
            Err(why) => {
                self.form = Some(Outcome::Failed(why.into()));
                cx.notify();
                return;
            }
        };
        self.form = None;
        self.outcome = None;
        let editing = self.editing;
        self.run(
            window,
            cx,
            move |affiliate| async move {
                match editing {
                    Some(id) => affiliate.edit_manual(id, manual).await.map(Some),
                    None => affiliate.record_manual(manual).await.map(Some),
                }
            },
            move |this, _: Commission, window, cx| {
                this.clear_form(window, cx);
                this.writing = false;
                this.form = Some(Outcome::Done(
                    match editing {
                        Some(_) => "Comissão atualizada.",
                        None => "Comissão lançada.",
                    }
                    .into(),
                ));
            },
        );
    }

    fn clear_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.form_status = CommissionStatus::Pending;
        self.sold_on
            .update(cx, |field, cx| field.set_value(today(), window, cx));
        for field in [&self.program, &self.product, &self.amount] {
            field.update(cx, |field, cx| field.set_value("", window, cx));
        }
    }

    /// Opens the form empty, for a new Commission.
    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_form(window, cx);
        self.writing = true;
        self.deleting = None;
        self.form = None;
        cx.notify();
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_form(window, cx);
        self.writing = false;
        self.form = None;
        cx.notify();
    }

    /// Loads a manual Commission into the form to change it.
    fn edit(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(commission) = self
            .commissions
            .iter()
            .find(|commission| commission.id == id)
            .cloned()
        else {
            return;
        };
        self.deleting = None;
        self.form = None;
        self.outcome = None;
        self.editing = Some(id);
        self.writing = false;
        self.currency = commission.amount.currency();
        self.form_status = commission.status;
        self.platform.update(cx, |select, cx| {
            select.set_selected_value(&commission.platform, window, cx)
        });
        let program = if commission.program_name == commission.platform.name() {
            String::new()
        } else {
            commission.program_name.clone()
        };
        let sold_on = day_text(commission.sold_at.with_timezone(&Local).date_naive());
        let amount = amount_text(commission.amount);
        for (field, value) in [
            (&self.program, program),
            (&self.product, commission.product.clone()),
            (&self.sold_on, sold_on),
            (&self.amount, amount),
        ] {
            field.update(cx, |field, cx| field.set_value(value, window, cx));
        }
        cx.notify();
    }

    fn delete(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        self.outcome = None;
        self.run(
            window,
            cx,
            move |affiliate| async move { affiliate.delete_manual(id).await.map(Some) },
            move |this, (), window, cx| {
                this.deleting = None;
                if this.editing == Some(id) {
                    this.clear_form(window, cx);
                }
                this.outcome = Some(Outcome::Done("Comissão excluída.".into()));
            },
        );
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> AnyElement {
        let chip = |id: (&'static str, usize), label: &'static str, on: bool| {
            let button = Button::new(id).label(label).small();
            if on { button.primary() } else { button.ghost() }
        };
        let statuses =
            [None]
                .into_iter()
                .chain(LISTED.map(Some))
                .enumerate()
                .map(|(index, status)| {
                    chip(
                        ("status", index),
                        status_filter_name(status),
                        self.status == status,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_status(status, cx)))
                });
        h_flex().gap_1().children(statuses).into_any_element()
    }

    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let field = |label: &'static str, input: AnyElement| {
            v_flex()
                .gap_1()
                .child(div().text_sm().font_medium().child(label))
                .child(input)
        };
        let currency = |value: Currency| {
            let button = Button::new(("commission-currency", value as usize))
                .label(value.symbol())
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.currency = value;
                    cx.notify();
                }));
            if self.currency == value {
                button.primary()
            } else {
                button.outline()
            }
        };
        let status = |value: CommissionStatus| {
            let button = Button::new(("commission-status", value as usize))
                .label(value.name())
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.form_status = value;
                    cx.notify();
                }));
            if self.form_status == value {
                button.primary()
            } else {
                button.outline()
            }
        };
        v_flex()
            .gap_3()
            .p_4()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(if self.editing.is_some() {
                t.accent_edge
            } else {
                t.frame
            })
            .bg(t.surface)
            .child(kit::section_heading(if self.editing.is_some() {
                "Editar comissão"
            } else {
                "Lançar comissão"
            }))
            .child(div().text_sm().text_color(t.text2).child(
                "Para plataformas sem API nem arquivo, como Mercado Livre e Magalu. Só as \
                 comissões lançadas à mão podem ser editadas.",
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_end()
                    .child(
                        div()
                            .w(px(180.))
                            .child(field("Plataforma", platform_field(&self.platform, cx))),
                    )
                    .child(div().w(px(200.)).child(field(
                        "Programa",
                        Input::new(&self.program).small().into_any_element(),
                    )))
                    .child(div().w(px(260.)).child(field(
                        "Produto",
                        Input::new(&self.product).small().into_any_element(),
                    ))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_end()
                    .child(div().w(px(130.)).child(field(
                        "Data da venda",
                        Input::new(&self.sold_on).small().into_any_element(),
                    )))
                    .child(div().w(px(130.)).child(field(
                        "Comissão",
                        Input::new(&self.amount).small().into_any_element(),
                    )))
                    .child(field(
                        "Moeda",
                        h_flex()
                            .gap_1()
                            .child(currency(Currency::Brl))
                            .child(currency(Currency::Usd))
                            .into_any_element(),
                    ))
                    .child(field(
                        "Status",
                        h_flex()
                            .gap_1()
                            .children(CommissionStatus::ALL.map(status))
                            .into_any_element(),
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("save-commission")
                            .label(if self.editing.is_some() {
                                "Salvar alterações"
                            } else {
                                "Lançar comissão"
                            })
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("stop-editing-commission")
                            .label(if self.editing.is_some() {
                                "Descartar alterações"
                            } else {
                                "Cancelar"
                            })
                            .ghost()
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_form(window, cx)),
                            ),
                    ),
            )
            .children(self.form.as_ref().map(|outcome| notice(outcome, cx)))
            .into_any_element()
    }

    /// The period's Commissions in `status`, listed apart under its own
    /// heading; nothing without one.
    fn render_apart(
        &self,
        status: CommissionStatus,
        list: &LongList,
        why: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let apart = self.of_status(&[status]);
        if apart.is_empty() {
            return None;
        }
        let t = look(cx).tokens;
        let heading = format!("{} ({})", status_filter_name(Some(status)), apart.len());
        let rows = self.render_commissions(list, apart, cx);
        Some(
            v_flex()
                .gap_3()
                .child(kit::section_heading(heading))
                .child(
                    div()
                        .text_sm()
                        .text_color(t.text2)
                        .child(destination::text(why, cx)),
                )
                .child(rows)
                .into_any_element(),
        )
    }

    fn render_commission(&self, commission: &Commission, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let id = commission.id;
        let reversed = commission.status == CommissionStatus::Reversed;
        let mut facts = vec![
            format!("venda em {}", day(commission.sold_at)),
            format!(
                "{} desde {}",
                commission.status.name(),
                day(commission.status_since)
            ),
        ];
        if !commission.platform_status.is_empty() {
            facts.push(format!("na plataforma: {}", commission.platform_status));
        }
        if let Some(tracking) = &commission.tracking {
            facts.push(format!("marcação {tracking}"));
        }
        if commission.payout.is_some() {
            facts.push("coberta por um repasse".into());
        }
        // Infoproduct Programs are the product itself: naming both repeats it.
        let program = if commission.program_name == commission.platform.name()
            || commission.program_name == commission.product
        {
            String::new()
        } else {
            format!("{} · ", commission.program_name)
        };
        // One a Payout covers changes only after that Payout is deleted.
        let actions = (commission.manual && commission.payout.is_none()).then(|| {
            let button = |name: &'static str, label: &'static str| {
                Button::new(SharedString::from(format!("{name}-{id}")))
                    .label(label)
                    .ghost()
                    .small()
                    .disabled(self.busy)
            };
            if self.deleting == Some(id) {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_sm().child("Excluir esta comissão?"))
                    .child(
                        button("confirm-delete-commission", "Excluir")
                            .danger()
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.delete(id, window, cx)),
                            ),
                    )
                    .child(button("keep-commission", "Voltar").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.deleting = None;
                            cx.notify();
                        },
                    )))
            } else {
                h_flex()
                    .gap_1()
                    .child(button("edit-commission", "Editar").on_click(
                        cx.listener(move |this, _, window, cx| this.edit(id, window, cx)),
                    ))
                    .child(button("delete-commission", "Excluir").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.deleting = Some(id);
                            cx.notify();
                        },
                    )))
            }
        });
        h_flex()
            .gap_3()
            .items_center()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(if reversed {
                t.danger
            } else if self.editing == Some(id) {
                t.accent_edge
            } else {
                t.frame
            })
            .bg(t.surface)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(kit::tag(commission.platform.name(), t.accent_text, cx))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_medium()
                                    .child(format!("{program}{}", commission.product)),
                            )
                            .child(kit::tag(
                                commission.status.name(),
                                status_ink(commission.status, &t),
                                cx,
                            ))
                            .when(commission.manual, |row| {
                                row.child(kit::tag("à mão", t.text2, cx))
                            }),
                    )
                    .child(div().text_xs().text_color(t.text2).child(facts.join(" · "))),
            )
            .children(actions)
            .child(
                div()
                    .font_semibold()
                    .whitespace_nowrap()
                    .when(reversed, |amount| {
                        amount.text_color(t.danger).line_through()
                    })
                    .child(commission.amount.to_pt_br()),
            )
            .into_any_element()
    }
}

fn status_filter_name(status: Option<CommissionStatus>) -> &'static str {
    match status {
        None => "Todas",
        Some(CommissionStatus::Pending) => "Pendentes",
        Some(CommissionStatus::Approved) => "Aprovadas",
        Some(CommissionStatus::Paid) => "Pagas",
        Some(CommissionStatus::Reversed) => "Estornadas",
        Some(CommissionStatus::Cancelled) => "Canceladas",
    }
}

fn status_ink(status: CommissionStatus, t: &Tokens) -> Hsla {
    match status {
        CommissionStatus::Pending => t.text2,
        CommissionStatus::Approved => t.accent_text,
        CommissionStatus::Paid => t.success,
        CommissionStatus::Reversed => t.danger,
        CommissionStatus::Cancelled => t.text2,
    }
}

fn today() -> String {
    Local::now().format("%d/%m/%Y").to_string()
}

/// "1 comissão", "3 comissões".
fn commissions_text(count: usize) -> String {
    match count {
        1 => "1 comissão".into(),
        count => format!("{count} comissões"),
    }
}

/// Why an action on the Commissions failed, as the owner reads it.
fn tag_refusal(refusal: &TagRefusal) -> String {
    match refusal {
        TagRefusal::NotALink => {
            "Cole o link inteiro, começando com https://, como a plataforma mostra.".into()
        }
        TagRefusal::ForeignDomain(platform) => format!(
            "Esse link não é da {}: cole o link de afiliado que ela dá na sua área de \
             afiliado. O app só marca links da própria plataforma.",
            platform.name()
        ),
        TagRefusal::BadTag(AffiliatePlatform::Amazon) => {
            "O tracking id da Amazon termina em -20, como aparece no painel do Associados \
             (por exemplo, mascate-tg-20)."
                .into()
        }
        TagRefusal::BadTag(AffiliatePlatform::Shopee) => {
            "Na Shopee, a marcação vai num subId, que aceita só letras e números (até 20), sem _ \
             nem -. Troque a marcação deste canal em Divulgação › Canais, por exemplo canaltelegram."
                .into()
        }
        TagRefusal::BadTag(platform) => {
            format!("A {} não aceita essa marcação.", platform.name())
        }
        TagRefusal::Platform(error) => platform_failure(error),
    }
}

/// Why a call to a Platform the caller does not name failed.
fn platform_failure(error: &PlatformError) -> String {
    match error {
        PlatformError::NotConnected => {
            "Conecte a conta da plataforma em Configurações › Conexões.".into()
        }
        PlatformError::Expired => "A plataforma não aceita mais o login; reconecte a conta em \
                                   Configurações › Conexões."
            .into(),
        PlatformError::RateLimited => {
            "A plataforma pediu para esperar. Tente de novo daqui a alguns minutos.".into()
        }
        PlatformError::Refused(why) => {
            format!("A plataforma recusou o pedido: {}.", failures::reason(why))
        }
        PlatformError::NotFound => "A plataforma não encontrou o que foi pedido.".into(),
        PlatformError::Failed(why) => failures::unreachable("a plataforma", why),
    }
}

pub(crate) fn failure(error: &AffiliateError) -> String {
    match error {
        AffiliateError::NotFound => "Essa comissão mudou; a lista foi atualizada.".into(),
        AffiliateError::NotManual => {
            "Só comissões lançadas à mão podem ser editadas ou excluídas; as outras seguem a \
             plataforma."
                .into()
        }
        AffiliateError::Covered => {
            "Esta comissão está num repasse: exclua o repasse antes de mudá-la.".into()
        }
        AffiliateError::NoSuchPayout => "Esse repasse mudou; a lista foi atualizada.".into(),
        AffiliateError::NotManualPayout => {
            "Só repasses registrados à mão podem ser excluídos; os outros seguem a plataforma."
                .into()
        }
        AffiliateError::NoPayoutAmount => "Digite o valor do repasse, maior que zero.".into(),
        AffiliateError::NotPayable => {
            "Uma das comissões escolhidas já não está aprovada ou entrou em outro repasse; \
             proponha de novo."
                .into()
        }
        AffiliateError::NotCoverable => {
            "As comissões deste repasse já foram conferidas; a lista foi atualizada.".into()
        }
        AffiliateError::NoProduct => "Digite o produto.".into(),
        AffiliateError::NoSuchProgram => "Esse programa mudou; a lista foi atualizada.".into(),
        AffiliateError::NotJoinable => {
            "Essa venda já foi respondida ou mudou; a lista foi atualizada.".into()
        }
        AffiliateError::NoSuchLink => "Esse link mudou; a lista foi atualizada.".into(),
        AffiliateError::BadTag => "A marcação tem letras minúsculas, números, _ e -, até 40 \
                                   caracteres."
            .into(),
        AffiliateError::TagTaken(tag) => format!(
            "Outro canal já usa a marcação {tag} nesta plataforma, e as vendas dela iriam \
             para ele. Use outra marcação neste canal."
        ),
        AffiliateError::WrongTagger => "O app ainda não sabe marcar links desta plataforma.".into(),
        AffiliateError::Tag(refusal) => tag_refusal(refusal),
        AffiliateError::Negative => "A comissão não pode ser negativa.".into(),
        AffiliateError::Restricted(flag) => format!(
            "{} Para usar mesmo assim, ligue \"{}\" em Configurações › Funcionalidades \
             restritas.",
            flag.reason, flag.name
        ),
        AffiliateError::Flag(error) => {
            failures::technical("Não consegui ler as funcionalidades restritas", error)
        }
        AffiliateError::NoSuchProspect => "Esse produto mudou; a lista foi atualizada.".into(),
        AffiliateError::NoProspectKey => "Cole o endereço da página do produto.".into(),
        AffiliateError::ImpossibleSignal(kind) => {
            format!(
                "Confira {}: esse valor não existe na plataforma.",
                kind.name()
            )
        }
        AffiliateError::NoReason => "Diga por que o produto não serve antes de descartar.".into(),
        AffiliateError::NoSuchRequest | AffiliateError::NoSuchRequirement => {
            "Esse pedido de afiliação mudou; o passo foi atualizado.".into()
        }
        AffiliateError::NoRequirement => "Escreva o que o produtor pede.".into(),
        AffiliateError::NoAffiliateMarket => {
            "Nesta plataforma nenhum produtor precisa aprovar você.".into()
        }
        AffiliateError::AlreadyAffiliated => "Você já é afiliado deste produto.".into(),
        AffiliateError::RequestOpen => {
            "Já existe um pedido esperando a resposta do produtor.".into()
        }
        AffiliateError::NotAsked => {
            "Marque \"Já pedi\" antes de marcar a resposta do produtor.".into()
        }
        AffiliateError::RequestSent => {
            "O pedido já foi enviado: o texto e a mensagem ficam como estavam.".into()
        }
        AffiliateError::RequestAnswered => "O produtor já respondeu este pedido.".into(),
        AffiliateError::Platform(error) => platform_failure(error),
        AffiliateError::Unreadable(_) | AffiliateError::Sql(_) => {
            failures::technical("Não consegui ler ou gravar as comissões no banco", error)
        }
    }
}

impl Render for AffiliateScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut parts = ScreenParts::new("Afiliação");
        if affiliate(cx).is_none() {
            parts
                .notices
                .push(kit::error_notice(NO_DATABASE, cx).into_any_element());
            return layout::screen(parts, cx);
        }
        let context = preferences::work_context(cx);
        // The period and the Sync are about the money, not the links or the
        // rules.
        if matches!(self.tab, AffiliateTab::Commissions | AffiliateTab::Payouts) {
            parts.actions.push(self.span.clone().into_any_element());
            if self
                .synced
                .iter()
                .any(|(platform, _)| context.shows_platform(*platform))
            {
                parts.actions.push(self.sync_button(cx));
                parts.notices.push(self.synced_when(cx));
            }
            parts.notices.extend(self.sync_failures(cx));
            parts.notices.extend(
                self.sync_outcome
                    .as_ref()
                    .map(|outcome| notice(outcome, cx)),
            );
        }
        parts
            .notices
            .extend(self.outcome.as_ref().map(|outcome| notice(outcome, cx)));
        let screen = cx.entity();
        parts.content.push(
            kit::tab_bar(
                "affiliate-tabs",
                AffiliateTab::ALL.map(AffiliateTab::name),
                AffiliateTab::ALL
                    .iter()
                    .position(|tab| *tab == self.tab)
                    .unwrap_or(0),
                move |index, _, cx| {
                    screen.update(cx, |this, cx| {
                        if let Some(tab) = AffiliateTab::ALL.get(index) {
                            this.open(*tab, cx);
                        }
                    })
                },
                cx,
            )
            .into_any_element(),
        );
        match self.tab {
            AffiliateTab::Commissions => self.push_commissions(&mut parts, context, cx),
            AffiliateTab::Links => {
                parts.content.push(self.links.clone().into_any_element());
                parts
                    .content
                    .push(self.affiliate_links.clone().into_any_element());
            }
            AffiliateTab::Programs => parts.content.push(self.rules.clone().into_any_element()),
            AffiliateTab::Payouts => parts.content.push(self.payouts.clone().into_any_element()),
        }
        layout::screen(parts, cx)
    }
}

impl AffiliateScreen {
    fn push_commissions(
        &self,
        parts: &mut ScreenParts,
        context: WorkContext,
        cx: &mut Context<Self>,
    ) {
        let t = look(cx).tokens;
        let open = self.writing || self.editing.is_some();
        parts.actions.push(
            Button::new("write-commission")
                .label("Lançar comissão")
                .outline()
                .small()
                .disabled(self.writing)
                .on_click(cx.listener(|this, _, window, cx| this.write(window, cx)))
                .into_any_element(),
        );
        if self.writing {
            parts.content.push(self.render_form(cx));
        } else if !open {
            parts
                .notices
                .extend(self.form.as_ref().map(|outcome| notice(outcome, cx)));
        }
        parts.content.push(self.joins.clone().into_any_element());
        parts
            .content
            .push(self.dashboard.clone().into_any_element());
        let listed = self.of_status(&self.status.map_or(LISTED.to_vec(), |status| vec![status]));
        let count = listed.len();
        let listed = self.render_commissions(&self.listed_list, listed, cx);
        parts.content.push(
            v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_4()
                        .items_center()
                        .child(kit::section_heading(commissions_text(count)))
                        .child(self.render_filters(cx)),
                )
                .when(!self.loaded, |list| list.child(kit::reading("as comissões", cx)))
                .when(self.loaded && count == 0, |list| {
                    list.child(div().text_sm().text_color(t.text2).child(destination::text(
                        "Nenhuma comissão neste período. As da Hotmart, da Kiwify, da Eduzz, \
                         da Monetizze e da Shopee chegam sozinhas com a conexão em Configurações › Conexões; as da \
                         Amazon, pelo relatório importado abaixo; lance à mão as de plataformas \
                         sem API nem arquivo.", cx)))
                })
                .child(listed)
                .into_any_element(),
        );
        parts.content.extend(self.render_apart(
            CommissionStatus::Reversed,
            &self.reversed_list,
            "O dinheiro voltou ao comprador (reembolso, chargeback, fraude): ficam fora do \
             ganho.",
            cx,
        ));
        parts.content.extend(self.render_apart(
            CommissionStatus::Cancelled,
            &self.cancelled_list,
            "Vendas que não se concretizaram, como um boleto vencido: nunca houve comissão, \
             então não contam como estorno nem entram nos totais.",
            cx,
        ));
        parts.content.push(self.panels.clone().into_any_element());
        if context.shows_platform(AffiliatePlatform::Amazon) {
            parts.content.push(self.import.clone().into_any_element());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::now;

    #[test]
    fn a_sync_says_what_each_platform_brought_and_which_failed() {
        let recorded = Recorded {
            added: 2,
            changed: 1,
            unchanged: 0,
        };
        let round = SyncRound {
            outcomes: vec![
                SyncOutcome {
                    party: Party::Connection(Connection::Hotmart),
                    result: Ok(AffiliateSync {
                        platform: AffiliatePlatform::Hotmart,
                        window: now()..now(),
                        recorded,
                        payouts: Recorded::default(),
                    }),
                },
                SyncOutcome {
                    party: Party::Connection(Connection::Kiwify),
                    result: Err("A Kiwify pediu para esperar.".to_owned().into()),
                },
            ],
            clicks: Some(Ok(ClicksRead::default())),
        };

        let Outcome::Failed(text) = round_report(&round) else {
            panic!("a failure reads as a success");
        };
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            [
                "Hotmart: 2 novas e 1 mudou de status",
                "Kiwify: A Kiwify pediu para esperar.",
                "Cliques do Short.io: nada novo",
            ]
        );
    }
}
