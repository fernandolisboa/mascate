// Release builds on Windows run without a console window behind the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod ad_campaigns;
mod ad_groups;
mod ads;
mod affiliate;
mod affiliate_links;
mod affiliate_markets;
mod affiliate_panels;
mod affiliation_alerts;
mod affiliation_step;
mod amazon;
mod amazon_import;
mod appearance;
mod attention;
mod background;
mod backups;
mod brand;
mod catalog;
mod commission_dashboard;
mod composition;
mod connections;
mod controls;
mod crawler_search;
mod crawlers;
mod credential_guides;
mod dashboard;
mod destination;
mod drafts;
mod eduzz;
mod error_log;
mod event_alerts;
mod failures;
mod finance;
mod forms;
mod found_offers;
mod guided_flow;
mod home;
mod hotmart;
mod instagram;
mod keyboard;
mod kit;
mod kiwify;
mod layout;
mod list_filter;
mod listing_copy;
mod listings;
mod long_list;
mod low_stock;
mod magalu;
mod mascate_categories;
mod mercado_livre;
mod merge_import;
mod monetizze;
mod notification;
mod offer_posts;
mod offers;
mod on_order_risk;
mod opportunities;
mod order_alerts;
mod ordered_saves;
mod orders;
mod palette;
mod parts;
mod payouts;
mod pinterest;
mod post_destinations;
mod post_queue;
mod preferences;
mod pricing;
mod product_links;
mod products;
mod program_joins;
mod promoter_profile;
mod promotion_channels;
mod promotion_rules;
mod promotion_spends;
mod promotions;
mod prospects;
mod purchases;
mod quality;
mod question_alerts;
mod questions;
mod reminders;
mod repricing;
mod reputation;
mod reputation_alerts;
mod request_writing;
mod resell_or_promote;
mod restricted;
mod result_promises;
mod sales;
mod sales_channels;
mod sales_events;
#[cfg(test)]
mod screen_tests;
mod settings;
mod shell;
mod shopee;
mod shopee_search;
mod shopee_seller;
mod short_io;
mod shortcuts;
mod side_by_side;
mod span;
mod startup;
mod stock;
mod stock_mirror;
mod table;
mod telegram;
#[cfg(test)]
mod testing;
mod title_bar;
mod tray;
mod updates;
mod window_size;
mod work_context;

use std::sync::Arc;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui_kit::*;
use mascate_integrations::{installed_browser, system_answer};
use mascate_platform::{
    Build, Claim, Finish, Instance, SystemSecretStore, claim_instance, default_database_path,
    log_error, process_environment, run_installer_after_exit, secret_store_for, start_error_log,
    system_user,
};

use crate::affiliate_panels::{AppAffiliatePanels, MarketSite, PanelSite, Panels};
use crate::backups::UnopenedDatabase;
use crate::composition::Adapters;
use crate::preferences::Preferences;
use crate::shell::Shell;
use crate::tray::TrayCommand;

fn main() {
    // The release workflow reads this to write the update manifest.
    if std::env::args().nth(1).as_deref() == Some("--risky-migrations") {
        println!("{}", startup::risky_migrations_json());
        return;
    }
    // Before anything touches the database: only one app runs on it.
    let Some((_instance, mut shows)) = claim_this_run() else {
        return;
    };
    let updater = startup::updater().map(Arc::new);
    // A silent update left for this start: its installer runs once the app
    // has exited, and opens the new version.
    if let Some(Finish::RunInstaller(installer)) =
        updater.as_ref().and_then(|updater| updater.take_staged())
    {
        match run_installer_after_exit(&installer) {
            Ok(()) => return,
            Err(error) => log_error!("could not run the staged update: {error}"),
        }
    }
    let startup = startup::prepare();
    let secrets = secret_store_for(
        Build::CURRENT,
        Arc::new(SystemSecretStore::default()),
        process_environment(),
    );
    let adapters = Adapters::new(Build::CURRENT, &process_environment(), secrets);
    // The owner's default browser, or Chrome or Edge when it cannot be
    // driven, opens nothing until a panel whose flag is on reads, on a
    // profile of its own beside the database.
    let affiliate_panels = default_database_path()
        .and_then(|database| database.parent().map(std::path::Path::to_path_buf))
        .map(|data| {
            let browser = installed_browser(&*process_environment(), &system_answer);
            let profile = affiliate_panels::profile_folder(data.clone(), browser.as_deref());
            AppAffiliatePanels(Arc::new(Panels {
                browser: Arc::new(mascate_integrations::BrowserSession::new(browser, profile)),
                sites: PanelSite::all(Build::CURRENT, &process_environment()),
                markets: MarketSite::all(Build::CURRENT, &process_environment(), Some(data)),
            }))
        });
    let user: SharedString = system_user(&process_environment())
        .unwrap_or_else(|| "usuário do sistema".into())
        .into();
    let (started, saved, problem) = match startup {
        Ok(started) => {
            let saved = started.appearance;
            (Some(started), saved, None)
        }
        Err(problem) => {
            log_error!("{}", problem.message);
            (None, Default::default(), Some(problem))
        }
    };
    let problem_text = problem
        .as_ref()
        .map(|problem| SharedString::from(problem.message.clone()));

    // gpui-kit's default icon set and the logo; without them icons draw nothing.
    gpui_kit::application()
        .with_assets(brand::Assets)
        .run(move |cx| {
            // Windows shows system notifications only for an app with an
            // identity; the installer's identifier is that identity.
            cx.set_app_identity("app.mascate.desktop", "Mascate");
            gpui_kit::init(cx);
            cx.set_global(Preferences::new(
                started.as_ref().map(|started| started.database.clone()),
                saved,
                started
                    .as_ref()
                    .map(|started| started.work_context)
                    .unwrap_or_default(),
                started.as_ref().and_then(|started| started.window_size),
            ));
            adapters.install(cx);
            if let Some(started) = &started {
                composition::install(started, &adapters, user, cx);
                if let Some(affiliate_panels) = affiliate_panels {
                    cx.set_global(affiliate_panels);
                }
                backups::start_daily(cx);
                orders::start_polling(cx);
                post_queue::start(cx);
                affiliate::start_syncing(cx);
            } else if let Some(path) = problem
                .as_ref()
                .and_then(|problem| problem.database_path.clone())
            {
                cx.set_global(UnopenedDatabase(path));
            }
            if let Some(updater) = &updater {
                let failed_to_migrate = problem
                    .as_ref()
                    .is_some_and(|problem| problem.failed_to_migrate);
                updates::init(
                    updater.clone(),
                    started.as_ref().map(|started| started.database.clone()),
                    started
                        .as_ref()
                        .map(|started| started.update_settings)
                        .unwrap_or_default(),
                    failed_to_migrate,
                    cx,
                );
                if failed_to_migrate {
                    updates::go_back(cx);
                } else {
                    updates::start_checking(cx);
                }
            }
            appearance::init(saved.theme, saved.text_size, cx);
            layout::show(saved.layout, cx);

            match tray::start() {
                Ok((tray, mut commands)) => {
                    // Closing the window only hides the app; "Sair" in the tray quits.
                    cx.set_quit_mode(QuitMode::Explicit);
                    cx.set_global(tray);
                    let problem = problem_text.clone();
                    cx.spawn(async move |cx| {
                        while let Some(command) = commands.next().await {
                            cx.update(|cx| match command {
                                TrayCommand::Open => show_home(problem.clone(), cx),
                                TrayCommand::Quit => cx.quit(),
                            });
                        }
                    })
                    .detach();
                }
                // Without a tray there would be no way back to a closed window.
                Err(error) => {
                    log_error!("tray unavailable, closing the window will quit: {error}");
                    cx.set_quit_mode(QuitMode::LastWindowClosed);
                }
            }

            // Opening the app again brings this one's window forward instead.
            let problem = problem_text.clone();
            cx.spawn(async move |cx| {
                while shows.next().await.is_some() {
                    cx.update(|cx| show_home(problem.clone(), cx));
                }
            })
            .detach();

            // Clicking a notification (a new Order, low stock) brings the window back
            // on what it is about.
            let problem = problem_text.clone();
            cx.on_system_notification_response(move |response, cx| {
                show_home(problem.clone(), cx);
                let Some(about) = notification::destination(&response.tag) else {
                    return;
                };
                if let Some(window) = cx.windows().into_iter().next() {
                    let _ = window.update(cx, |_, window, cx| destination::go(about, window, cx));
                }
            });

            show_home(problem_text, cx);
        });
}

/// Makes this the one app running on the database, keeping its error log, and
/// says when a later start asks for the window. `None` when another one runs
/// already, which was asked to come forward instead.
fn claim_this_run() -> Option<(Option<Instance>, UnboundedReceiver<()>)> {
    let (show, shows) = unbounded();
    let data = default_database_path().and_then(|database| Some(database.parent()?.to_path_buf()));
    let Some(data) = data else {
        // `startup::prepare` tells the owner there is no data folder.
        return Some((None, shows));
    };
    start_error_log(&data);
    match claim_instance(&data) {
        Ok(Claim::First(instance)) => {
            let asked = move || {
                let _ = show.unbounded_send(());
            };
            if let Err(error) = instance.on_show(&data, asked) {
                log_error!("opening the app again will not bring this window: {error}");
            }
            Some((Some(instance), shows))
        }
        Ok(Claim::Running { shown }) => {
            if !shown {
                log_error!("Mascate already runs but did not answer; close it and open again");
            }
            None
        }
        // Not being able to tell is no reason to keep the owner out.
        Err(error) => {
            log_error!("could not make sure only one Mascate runs: {error}");
            Some((None, shows))
        }
    }
}

/// Brings the home window to the front, opening it if it was closed.
fn show_home(problem: Option<SharedString>, cx: &mut App) {
    if cx.windows().is_empty() {
        open_home(problem, cx);
    }
    // A window opened for a second start needs bringing forward too: Windows
    // does not give the foreground to a process in the background.
    if let Some(window) = cx.windows().into_iter().next() {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        cx.activate(true);
    }
}

fn open_home(problem: Option<SharedString>, cx: &mut App) {
    let options = WindowOptions {
        // Mascate draws the title bar in the interface theme (`title_bar`);
        // the system keeps the title for the taskbar.
        titlebar: Some(TitlebarOptions {
            title: Some("Mascate".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        app_owns_titlebar_drag: true,
        window_bounds: Some(window_size::opening(cx)),
        window_min_size: Some(window_size::LEAST),
        app_id: Some("mascate".into()),
        ..Default::default()
    };
    if let Err(error) = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| Shell::new(problem, window, cx))
    }) {
        log_error!("could not open the window: {error}");
        cx.quit();
    }
}
