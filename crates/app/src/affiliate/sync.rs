//! The rounds that bring Commissions from every affiliate Platform, by API or
//! from its panel, and what each one tells the owner.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use futures::executor::block_on;
use gpui_kit::prelude::*;
use gpui_kit::{App, Global, Task};
use mascate_affiliate::{
    Affiliate, AffiliateError, AffiliatePlatform, AffiliateSync, ClicksRead, CommissionSource,
};
use mascate_integrations::{Connection, ConnectionState, Connections};
use mascate_kernel::PlatformError;
use mascate_platform::Flags;

use super::{CommissionChanges, affiliate, failure, recorded_text};
use crate::affiliate_panels::{self, Panels};
use crate::background::{self, Failure, Job, Party};
use crate::connections::AppConnections;
use crate::failures;
use crate::forms::{Outcome, channel_report};
use crate::restricted::AppFlags;
use crate::short_io;
use crate::side_by_side::{joined, side_by_side};

/// The Platforms the Commissions Sync reads, each behind its Connection.
/// Each Platform's slice adds its adapter here.
pub struct CommissionSources(pub Vec<(Connection, Arc<dyn CommissionSource>)>);

impl Global for CommissionSources {}

pub(super) fn sources(cx: &App) -> Vec<(Connection, Arc<dyn CommissionSource>)> {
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
    pub(super) fn read_nothing(&self) -> bool {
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
pub(super) fn why(error: &AffiliateError, text: String) -> Failure {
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
pub(super) fn round_report(round: &SyncRound) -> Outcome {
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

#[cfg(test)]
mod tests {
    use mascate_affiliate::Recorded;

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
