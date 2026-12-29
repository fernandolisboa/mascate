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

mod form;
mod sync;

use std::sync::Arc;

use chrono::Local;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{
    Disableable as _, IndexPath, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, Global, Hsla, SharedString, Subscription, Window, div, px,
};
use mascate_affiliate::{
    Affiliate, AffiliateError, AffiliatePlatform, Commission, CommissionFilter, CommissionStatus,
    LastSync, Recorded, TagRefusal,
};
use mascate_kernel::{ChannelSpend, Currency, PlatformError, RecordId};
use mascate_marketing::PromotionChannel;

use crate::affiliate_links::{AffiliateLinkCreated, AffiliateLinksSection, ProgramAdded};
use crate::affiliate_panels::{self, AffiliatePanelsSection, PanelRead};
use crate::amazon_import::{AmazonImportSection, CommissionsImported};
use crate::appearance::{Tokens, look};
use crate::background::{self, Job};
use crate::catalog::{NO_DATABASE, day, day_and_time};
use crate::commission_dashboard::{Clicks, CommissionDashboard};
use crate::destination;
use crate::failures;
use crate::forms::{Outcome, input, notice};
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
use crate::shortcuts;
use crate::span::{SpanChanged, SpanPicker};
use crate::work_context::WorkContext;

pub use sync::{CommissionSources, CommissionSyncs, start_syncing};
use sync::{finished, round_report, sources, sync_now};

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
