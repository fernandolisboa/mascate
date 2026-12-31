//! What the app does on its own, with nobody at the screen, and what failed
//! the last time each job ran (#254, ADR 0042). The failures show at the top
//! of Hoje, beside the Connections whose login stopped working, until the
//! job goes through; each one is in the error log too.

use chrono::Utc;
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, EventEmitter, Global, Subscription, Window, div};
use mascate_affiliate::AffiliatePlatform;
use mascate_integrations::{Connection, ConnectionState};
use mascate_kernel::{PlatformError, SalesChannelKind, Timestamp};

use crate::affiliate::AffiliateTab;
use crate::appearance::look;
use crate::attention::{Fold, counted, heading};
use crate::catalog::day_and_time;
use crate::connections::{AppConnections, connection_name};
use crate::controls::Button;
use crate::destination::{self, Destination};
use crate::failures;
use crate::kit::{self, Framed as _};
use crate::parts::Place;
use crate::preferences;
use crate::promotion_channels::PromotionTab;
use crate::settings::SettingsTab;
use crate::work_context::WorkContext;

/// A job the app runs on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Orders,
    Fees,
    MoneyReleases,
    Stock,
    Repricing,
    Questions,
    Reputation,
    Promotions,
    Ads,
    Commissions,
    Clicks,
    Posts,
    BuyerData,
    BuyerDataInBackups,
    Reminders,
    Backup,
    Updates,
}

impl Job {
    /// What did not get done, as the owner reads it in a list.
    fn name(self) -> &'static str {
        match self {
            Job::Orders => "pedidos",
            Job::Fees => "tarifas dos pedidos",
            Job::MoneyReleases => "repasses dos pedidos",
            Job::Stock => "estoque dos anúncios",
            Job::Repricing => "reprecificação automática",
            Job::Questions => "perguntas",
            Job::Reputation => "reputação e avaliações",
            Job::Promotions => "promoções",
            Job::Ads => "Product Ads",
            Job::Commissions => "comissões",
            Job::Clicks => "cliques dos links curtos",
            Job::Posts => "posts agendados",
            Job::BuyerData => "limpeza dos dados de compradores",
            Job::BuyerDataInBackups => "limpeza dos dados de compradores nos Backups",
            Job::Reminders => "lembretes",
            Job::Backup => "Backup diário",
            Job::Updates => "atualização do app",
        }
    }

    /// Where the owner sees what the job left behind, and runs it again.
    fn fix(self) -> Destination {
        match self {
            Job::Orders | Job::Fees | Job::MoneyReleases => Destination::Place(Place::Orders),
            Job::Stock | Job::Repricing => Destination::Place(Place::Listings),
            Job::Questions => Destination::Place(Place::Questions),
            Job::Reputation => Destination::Place(Place::Reputation),
            Job::Promotions => Destination::Place(Place::Promotions),
            Job::Ads => Destination::Place(Place::Sales),
            Job::Commissions | Job::Clicks => Destination::Affiliate(AffiliateTab::Commissions),
            Job::Posts => Destination::Promotion(PromotionTab::Posts),
            Job::BuyerData | Job::Reminders => Destination::Settings(SettingsTab::ErrorLog),
            Job::Backup | Job::BuyerDataInBackups => Destination::Settings(SettingsTab::Backup),
            Job::Updates => Destination::Settings(SettingsTab::Updates),
        }
    }
}

/// Whom a job was dealing with when it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Party {
    Connection(Connection),
    /// An affiliate panel read through the browser, which has no Connection.
    Panel(AffiliatePlatform),
    /// The app itself: its database, its files.
    App,
}

impl From<SalesChannelKind> for Party {
    fn from(kind: SalesChannelKind) -> Self {
        Party::Connection(match kind {
            SalesChannelKind::MercadoLivre => Connection::MercadoLivre,
            SalesChannelKind::Amazon => Connection::Amazon,
            SalesChannelKind::Shopee => Connection::ShopeeSeller,
            SalesChannelKind::Magalu => Connection::Magalu,
        })
    }
}

impl Party {
    pub fn name(self) -> String {
        match self {
            Party::Connection(connection) => connection_name(connection).into(),
            Party::Panel(platform) => format!("Painel de afiliado {}", platform.name()),
            Party::App => "Mascate".into(),
        }
    }

    /// Whether its failures show in `context`: a Platform's in its own and
    /// in All, and what serves every Platform always.
    fn shows_in(self, context: WorkContext) -> bool {
        let connection = match self {
            Party::Connection(connection) => connection,
            Party::Panel(platform) => return context.shows_platform(platform),
            Party::App => return true,
        };
        match connection {
            Connection::MercadoLivre => context.shows_channel(SalesChannelKind::MercadoLivre),
            Connection::Amazon => context.shows_channel(SalesChannelKind::Amazon),
            Connection::ShopeeSeller => context.shows_channel(SalesChannelKind::Shopee),
            Connection::Magalu => context.shows_channel(SalesChannelKind::Magalu),
            Connection::ShopeeAffiliates => context.shows_platform(AffiliatePlatform::Shopee),
            Connection::Hotmart => context.shows_platform(AffiliatePlatform::Hotmart),
            Connection::Monetizze => context.shows_platform(AffiliatePlatform::Monetizze),
            Connection::Kiwify => context.shows_platform(AffiliatePlatform::Kiwify),
            Connection::Eduzz => context.shows_platform(AffiliatePlatform::Eduzz),
            Connection::Anthropic
            | Connection::Telegram
            | Connection::Pinterest
            | Connection::Instagram
            | Connection::ShortIo => true,
        }
    }
}

/// Why a job failed, as the owner reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub text: String,
    /// The Platform refused the login: only connecting again helps.
    pub reconnect: bool,
}

impl Failure {
    /// `text`, which says what `error` means.
    pub fn of(error: &PlatformError, text: String) -> Self {
        Self {
            text,
            reconnect: *error == PlatformError::Expired,
        }
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self {
            text,
            reconnect: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    job: Job,
    party: Party,
    failure: Failure,
    /// When the job started failing with this party.
    since: Timestamp,
}

/// What failed the last time each job ran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackgroundFailures(Vec<Entry>);

impl Global for BackgroundFailures {}

impl BackgroundFailures {
    /// Takes `failures` as all that is wrong with `job` now: whoever is not
    /// among them went through, or is no longer asked.
    fn ran(&mut self, job: Job, failures: Vec<(Party, Failure)>, now: Timestamp) {
        let (before, mut kept): (Vec<Entry>, Vec<Entry>) =
            self.0.drain(..).partition(|entry| entry.job == job);
        for (party, failure) in failures {
            let since = before
                .iter()
                .find(|entry| entry.party == party)
                .map_or(now, |entry| entry.since);
            let entry = Entry {
                job,
                party,
                failure,
                since,
            };
            if !kept.contains(&entry) {
                kept.push(entry);
            }
        }
        self.0 = kept;
    }

    /// Takes `failure` as all that is wrong with `job` on `party` now, and
    /// leaves what is wrong with it elsewhere.
    fn answered(&mut self, job: Job, party: Party, failure: Option<Failure>, now: Timestamp) {
        let elsewhere = self
            .0
            .iter()
            .filter(|entry| entry.job == job && entry.party != party)
            .map(|entry| (entry.party, entry.failure.clone()));
        let failures = elsewhere
            .chain(failure.map(|failure| (party, failure)))
            .collect();
        self.ran(job, failures, now);
    }

    fn refuses_login(&self, connection: Connection) -> bool {
        self.0
            .iter()
            .any(|entry| entry.party == Party::Connection(connection) && entry.failure.reconnect)
    }
}

fn current(cx: &App) -> BackgroundFailures {
    cx.try_global::<BackgroundFailures>()
        .cloned()
        .unwrap_or_default()
}

/// Keeps what failed in a run of `job`, on its own or on the owner's click,
/// in place of what failed before, and writes it to the error log.
pub fn ran(job: Job, failures: Vec<(Party, Failure)>, cx: &mut App) {
    for (party, failure) in &failures {
        failures::note(&format!("{} ({})", job.name(), party.name()), &failure.text);
    }
    let before = current(cx);
    let mut now = before.clone();
    now.ran(job, failures, Utc::now());
    if now != before {
        cx.set_global(now);
    }
}

/// Keeps how `job` went with `party` while the same run still waits for
/// others.
pub fn answered(job: Job, party: Party, failure: Option<Failure>, cx: &mut App) {
    let before = current(cx);
    let mut now = before.clone();
    now.answered(job, party, failure, Utc::now());
    if now != before {
        cx.set_global(now);
    }
}

/// Forgets what failed on `connection`: the owner changed its keys, and the
/// next run says how it goes with them.
pub fn connection_changed(connection: Connection, cx: &mut App) {
    let mut now = current(cx);
    now.0
        .retain(|entry| entry.party != Party::Connection(connection));
    cx.set_global(now);
}

/// Has Hoje read the Connections again, after an adapter found one expired.
pub fn connections_expired(cx: &mut App) {
    cx.set_global(current(cx));
}

/// Whether the Platform refused the login of `connection` the last time a
/// job used it, though its keys are all saved.
pub fn refuses_login(connection: Connection, cx: &App) -> bool {
    cx.try_global::<BackgroundFailures>()
        .is_some_and(|failures| failures.refuses_login(connection))
}

/// Why any of `jobs` failed the last time, on what `context` shows, one
/// text each.
pub fn texts(jobs: &[Job], context: WorkContext, cx: &App) -> Vec<String> {
    let mut texts: Vec<String> = Vec::new();
    for entry in current(cx).0 {
        if jobs.contains(&entry.job)
            && entry.party.shows_in(context)
            && !texts.contains(&entry.failure.text)
        {
            texts.push(entry.failure.text);
        }
    }
    texts
}

/// One thing wrong, with every job it stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Trouble {
    party: Party,
    text: String,
    jobs: Vec<Job>,
    since: Option<Timestamp>,
    fix: Destination,
    reconnect: bool,
}

impl Trouble {
    /// "Não atualizou: pedidos, perguntas · desde 29/12 14:32".
    fn stopped(&self) -> Option<String> {
        let since = self.since?;
        let jobs: Vec<&str> = self.jobs.iter().map(|job| job.name()).collect();
        Some(format!(
            "Não atualizou: {} · desde {}",
            jobs.join(", "),
            day_and_time(since)
        ))
    }
}

/// What is wrong on what `context` shows: the logins to redo first, then
/// each failure once, however many jobs it stopped. `states` are the
/// Connections' as the app reads them.
fn troubles(
    failures: &BackgroundFailures,
    states: &[(Connection, ConnectionState)],
    context: WorkContext,
) -> Vec<Trouble> {
    let mut found: Vec<Trouble> = Vec::new();
    for entry in &failures.0 {
        if !entry.party.shows_in(context) {
            continue;
        }
        match found
            .iter_mut()
            .find(|trouble| trouble.party == entry.party && trouble.text == entry.failure.text)
        {
            Some(trouble) => {
                if !trouble.jobs.contains(&entry.job) {
                    trouble.jobs.push(entry.job);
                }
                trouble.since = trouble.since.min(Some(entry.since));
            }
            None => found.push(Trouble {
                party: entry.party,
                text: entry.failure.text.clone(),
                jobs: vec![entry.job],
                since: Some(entry.since),
                fix: match (entry.failure.reconnect, entry.party) {
                    (true, Party::Connection(_)) => Destination::Settings(SettingsTab::Connections),
                    _ => entry.job.fix(),
                },
                reconnect: entry.failure.reconnect,
            }),
        }
    }
    let unreadable = states
        .iter()
        .find_map(|(_, state)| match state {
            ConnectionState::Failed { reason } => Some(reason),
            _ => None,
        })
        .map(|reason| Trouble {
            party: Party::App,
            text: failures::technical(
                "Não consegui ler o cofre do sistema, onde ficam as chaves, então nenhuma conta \
                 sincroniza",
                reason,
            ),
            jobs: Vec::new(),
            since: None,
            fix: Destination::Settings(SettingsTab::Connections),
            reconnect: false,
        });
    let expired = states.iter().filter_map(|(connection, state)| {
        let party = Party::Connection(*connection);
        let shows = *state == ConnectionState::Expired
            && party.shows_in(context)
            && !failures.refuses_login(*connection);
        shows.then(|| Trouble {
            party,
            text: "O login ou a chave não vale mais, e o app parou de usar esta conta. Conecte de \
                   novo em Configurações › Conexões."
                .into(),
            jobs: Vec::new(),
            since: None,
            fix: Destination::Settings(SettingsTab::Connections),
            reconnect: true,
        })
    });
    let mut all: Vec<Trouble> = unreadable.into_iter().chain(expired).chain(found).collect();
    all.sort_by_key(|trouble| !trouble.reconnect);
    all
}

/// The failures at the top of Hoje.
pub struct BackgroundFailuresArea {
    /// The Connections that expired or could not be read.
    states: Vec<(Connection, ConnectionState)>,
    /// Numbers each read, so a slow one never lands over a newer one.
    reads: u64,
    fold: Fold,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Destination> for BackgroundFailuresArea {}

impl BackgroundFailuresArea {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe_global::<BackgroundFailures>(Self::refresh)];
        let mut area = Self {
            states: Vec::new(),
            reads: 0,
            fold: Fold::default(),
            _subscriptions: subscriptions,
        };
        area.refresh(cx);
        area
    }

    pub fn waiting_in(&self, context: WorkContext, cx: &App) -> usize {
        troubles(&current(cx), &self.states, context).len()
    }

    pub fn is_empty_in(&self, context: WorkContext, cx: &App) -> bool {
        self.waiting_in(context, cx) == 0
    }

    /// Reads the Connections again, as when the home screen comes into view.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(connections) = cx.try_global::<AppConnections>().map(|app| app.0.clone()) else {
            return;
        };
        self.reads += 1;
        let read = self.reads;
        let reading = cx.background_executor().spawn(async move {
            Connection::ALL
                .into_iter()
                .map(|connection| (connection, connections.state(connection)))
                .filter(|(_, state)| {
                    matches!(
                        state,
                        ConnectionState::Expired | ConnectionState::Failed { .. }
                    )
                })
                .collect()
        });
        cx.spawn(async move |this, cx| {
            let states = reading.await;
            let _ = this.update(cx, |this, cx| {
                if this.reads == read {
                    this.states = states;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn render_trouble(&self, index: usize, trouble: Trouble, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let fix = trouble.fix.clone();
        let tag = if trouble.reconnect {
            "Reconectar"
        } else {
            "Falhou"
        };
        h_flex()
            .gap_3()
            .items_center()
            .p_3()
            .framed(&t)
            .child(kit::tag(tag, t.danger, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .text_sm()
                    .child(div().font_medium().child(trouble.party.name()))
                    .child(div().child(destination::text(trouble.text.clone(), cx)))
                    .children(
                        trouble
                            .stopped()
                            .map(|stopped| div().text_xs().text_color(t.text2).child(stopped)),
                    ),
            )
            .child(
                Button::new(("open-fix", index))
                    .label(format!("Abrir {}", fix.name()))
                    .outline()
                    .small()
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(fix.clone()))),
            )
            .into_any_element()
    }
}

impl Render for BackgroundFailuresArea {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let troubles = troubles(&current(cx), &self.states, preferences::work_context(cx));
        if troubles.is_empty() {
            return div().into_any_element();
        }
        let count = troubles.len();
        let rows: Vec<AnyElement> = troubles
            .into_iter()
            .take(self.fold.shown(count))
            .enumerate()
            .map(|(index, trouble)| self.render_trouble(index, trouble, cx))
            .collect();
        v_flex()
            .gap_2()
            .child(heading(
                "O que não funcionou em segundo plano",
                counted([(count, ["falha", "falhas"])]),
                None,
                cx,
            ))
            .children(rows)
            .children(self.fold.button(
                "more-failures",
                count,
                |area: &mut Self| &mut area.fold,
                cx,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    const AMAZON: Party = Party::Connection(Connection::Amazon);
    const MERCADO_LIVRE: Party = Party::Connection(Connection::MercadoLivre);

    fn at(minute: i64) -> Timestamp {
        Timestamp::UNIX_EPOCH + TimeDelta::minutes(minute)
    }

    fn failed(text: &str) -> Failure {
        text.to_owned().into()
    }

    fn refused() -> Failure {
        Failure::of(&PlatformError::Expired, "Reconecte a conta.".into())
    }

    fn in_all(
        failures: &BackgroundFailures,
        states: &[(Connection, ConnectionState)],
    ) -> Vec<Trouble> {
        troubles(failures, states, WorkContext::All)
    }

    #[test]
    fn a_failure_shows_until_its_job_goes_through() {
        let mut failures = BackgroundFailures::default();
        failures.ran(
            Job::Questions,
            vec![(MERCADO_LIVRE, failed("fora do ar"))],
            at(0),
        );
        failures.ran(Job::Orders, vec![(AMAZON, failed("fora do ar"))], at(0));

        failures.ran(Job::Questions, Vec::new(), at(5));

        let shown = in_all(&failures, &[]);
        assert_eq!(shown.len(), 1);
        assert_eq!(
            (shown[0].party, &shown[0].jobs[..]),
            (AMAZON, &[Job::Orders][..])
        );
    }

    #[test]
    fn an_answer_changes_only_what_it_is_about() {
        let mut failures = BackgroundFailures::default();
        failures.ran(Job::Orders, vec![(AMAZON, failed("fora do ar"))], at(0));
        failures.ran(Job::Stock, vec![(MERCADO_LIVRE, failed("antigo"))], at(0));

        failures.answered(Job::Orders, MERCADO_LIVRE, Some(refused()), at(5));
        assert_eq!(in_all(&failures, &[]).len(), 3);

        failures.answered(Job::Orders, MERCADO_LIVRE, None, at(6));
        let left: Vec<(Party, Vec<Job>)> = in_all(&failures, &[])
            .into_iter()
            .map(|trouble| (trouble.party, trouble.jobs))
            .collect();
        assert_eq!(
            left,
            [
                (MERCADO_LIVRE, vec![Job::Stock]),
                (AMAZON, vec![Job::Orders])
            ]
        );
    }

    #[test]
    fn a_job_that_keeps_failing_says_since_when() {
        let mut failures = BackgroundFailures::default();
        failures.ran(Job::Orders, vec![(AMAZON, failed("fora do ar"))], at(0));
        failures.ran(Job::Orders, vec![(AMAZON, failed("limite de uso"))], at(5));

        let shown = in_all(&failures, &[]);
        assert_eq!(shown[0].text, "limite de uso");
        assert_eq!(shown[0].since, Some(at(0)));
    }

    #[test]
    fn one_reason_shows_once_with_every_job_it_stopped() {
        let mut failures = BackgroundFailures::default();
        failures.ran(Job::Fees, vec![(AMAZON, failed("fora do ar"))], at(5));
        failures.ran(
            Job::Orders,
            vec![
                (AMAZON, failed("fora do ar")),
                (MERCADO_LIVRE, failed("fora do ar")),
            ],
            at(0),
        );

        let shown = in_all(&failures, &[]);
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].jobs, [Job::Fees, Job::Orders]);
        assert_eq!(shown[0].since, Some(at(0)));
        assert_eq!(shown[1].party, MERCADO_LIVRE);
    }

    #[test]
    fn a_refused_login_comes_first_and_leads_to_the_connections() {
        let mut failures = BackgroundFailures::default();
        failures.ran(
            Job::Orders,
            vec![(MERCADO_LIVRE, failed("fora do ar")), (AMAZON, refused())],
            at(0),
        );

        let shown = in_all(
            &failures,
            &[
                (Connection::Telegram, ConnectionState::Expired),
                // Already told by the job that was refused.
                (Connection::Amazon, ConnectionState::Expired),
            ],
        );

        let parties: Vec<Party> = shown.iter().map(|trouble| trouble.party).collect();
        assert_eq!(
            parties,
            [
                Party::Connection(Connection::Telegram),
                AMAZON,
                MERCADO_LIVRE
            ]
        );
        assert_eq!(
            shown[1].fix,
            Destination::Settings(SettingsTab::Connections)
        );
        assert_eq!(shown[2].fix, Destination::Place(Place::Orders));
        assert!(failures.refuses_login(Connection::Amazon));
        assert!(!failures.refuses_login(Connection::MercadoLivre));
    }

    #[test]
    fn a_vault_nobody_can_read_shows_once() {
        let locked = ConnectionState::Failed {
            reason: "locked collection".into(),
        };
        let shown = in_all(
            &BackgroundFailures::default(),
            &[
                (Connection::Amazon, locked.clone()),
                (Connection::Hotmart, locked),
            ],
        );

        assert_eq!(shown.len(), 1);
        assert!(!shown[0].text.contains("locked"), "{}", shown[0].text);
    }

    #[test]
    fn a_context_shows_its_platforms_failures_and_the_apps_own() {
        let mut failures = BackgroundFailures::default();
        failures.ran(
            Job::Commissions,
            vec![
                (Party::Connection(Connection::Hotmart), failed("a")),
                (Party::Panel(AffiliatePlatform::MercadoLivre), failed("b")),
            ],
            at(0),
        );
        failures.ran(Job::Orders, vec![(AMAZON, failed("c"))], at(0));
        failures.ran(Job::Backup, vec![(Party::App, failed("d"))], at(0));

        let texts = |context| -> Vec<String> {
            troubles(&failures, &[], context)
                .into_iter()
                .map(|trouble| trouble.text)
                .collect()
        };
        assert_eq!(texts(WorkContext::All), ["a", "b", "c", "d"]);
        assert_eq!(texts(WorkContext::Amazon), ["c", "d"]);
        assert_eq!(texts(WorkContext::Hotmart), ["a", "d"]);
        assert_eq!(texts(WorkContext::MercadoLivre), ["b", "d"]);
    }
}
