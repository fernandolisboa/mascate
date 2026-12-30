//! Every screen and tab, drawn from a sample database in the window the app
//! first opens, so that a text that no longer fits fails here instead of in
//! front of the owner.

mod actions;
mod drawing;
mod forms;
mod keyboard;

use std::sync::{Arc, LazyLock};

use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, HeadlessAppContext, Pixels, Size, WindowBounds,
    WindowOptions, point, px, size,
};
use mascate_integrations::Connection;
use mascate_platform::testing::{FakeHttpServer, MemorySecretStore};
use mascate_platform::{
    Appearance, Build, Database, Environment, LayoutId, Secret, SecretStore as _, TextSize,
    UiTheme, UiThemePreference,
};
use tempfile::TempDir;

use self::drawing::{Letters, Painted, Reader};
use crate::affiliate::AffiliateTab;
use crate::brand::Assets;
use crate::composition::{self, Adapters};
use crate::destination::{self, Destination};
use crate::parts::Place;
use crate::preferences::Preferences;
use crate::promotion_channels::PromotionTab;
use crate::settings::SettingsTab;
use crate::shell::Shell;
use crate::startup::{self, sample_database::write_sample};
use crate::work_context::WorkContext;
use crate::{appearance, layout, updates, window_size};

/// The database of an owner who used every part of the app, written once.
static SAMPLE: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sample.db");
    write_sample(&path);
    std::fs::read(path).unwrap()
});

/// The app on the sample database, in one window nobody sees.
struct Running {
    app: HeadlessAppContext,
    window: AnyWindowHandle,
    reader: Reader,
    database: Arc<Database>,
    _platforms: FakeHttpServer,
    _folder: TempDir,
}

impl Running {
    /// Opens it at `height`, or as the first run does.
    fn open(layout: LayoutId, text_size: TextSize, window_size: Size<Pixels>) -> Self {
        Self::open_on(Some(&SAMPLE), layout, text_size, window_size)
    }

    /// The same, on a database holding `contents`, or on a new one.
    fn open_on(
        contents: Option<&[u8]>,
        layout: LayoutId,
        text_size: TextSize,
        window_size: Size<Pixels>,
    ) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let database = folder.path().join("mascate.db");
        if let Some(contents) = contents {
            std::fs::write(&database, contents).unwrap();
        }
        let started = startup::prepare_in(
            database,
            folder.path().join("backups"),
            folder.path().join("produtos"),
        )
        .unwrap();
        let database = started.database.clone();
        let reader = Reader::default();
        let renderer = reader.clone();
        let mut app =
            HeadlessAppContext::with_platform(Arc::new(Letters), Arc::new(Assets), move || {
                Ok(Some(renderer.renderer()))
            });
        let platforms = FakeHttpServer::start();
        let adapters = Adapters::new(Build::Development, &every_address(&platforms), connected());
        let window = app.update(|cx| {
            gpui_kit::init(cx);
            // The theme with the widest letters.
            let look = Appearance {
                theme: UiThemePreference::Fixed(UiTheme::BlackGold),
                layout,
                text_size,
            };
            cx.set_global(Preferences::new(
                Some(started.database.clone()),
                look,
                WorkContext::default(),
                None,
            ));
            adapters.install(cx);
            composition::install(&started, &adapters, "owner".into(), cx);
            updates::init(
                Arc::new(startup::updater_in(folder.path())),
                Some(started.database.clone()),
                started.update_settings,
                false,
                cx,
            );
            appearance::init(look.theme, look.text_size, cx);
            layout::show(layout, cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    window_size,
                ))),
                ..WindowOptions::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Shell::new(None, window, cx))
            })
            .unwrap()
            .0
        });
        app.run_until_parked();
        Self {
            app,
            window,
            reader,
            database,
            _platforms: platforms,
            _folder: folder,
        }
    }

    fn show(&mut self, destination: &Destination) -> Painted {
        let window = self.window;
        self.app
            .update_window(window, |_, window, cx| {
                destination::go(destination.clone(), window, cx);
            })
            .unwrap();
        self.draw()
    }

    fn draw(&mut self) -> Painted {
        let window = self.window;
        // What the screen reads arrives in the background, and what it
        // measures is right only from the second frame on.
        for _ in 0..3 {
            self.app.run_until_parked();
            self.app
                .update_window(window, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                })
                .unwrap();
        }
        self.app.capture_screenshot(window).unwrap();
        self.reader.painted()
    }
}

/// Every Platform at `server`, which knows nothing the app asks for.
fn every_address(server: &FakeHttpServer) -> Environment {
    let url = server.url().to_owned();
    Box::new(move |name| name.ends_with("_URL").then(|| url.clone()))
}

/// Every Connection with its credentials.
fn connected() -> Arc<MemorySecretStore> {
    let secrets = MemorySecretStore::default();
    for connection in Connection::ALL {
        for credential in connection.credentials() {
            secrets
                .write(credential.name, &Secret::new("sample".to_owned()))
                .unwrap();
        }
    }
    Arc::new(secrets)
}

/// Every screen, and every tab of those that have them, with something the
/// sample has there: a screen drawn before its data, or empty, fails.
fn every_screen() -> Vec<(Destination, &'static str)> {
    Place::every()
        .flat_map(|place| match place {
            Place::Affiliate => AffiliateTab::ALL.map(Destination::Affiliate).to_vec(),
            Place::Promotion => PromotionTab::ALL.map(Destination::Promotion).to_vec(),
            Place::Settings => SettingsTab::ALL.map(Destination::Settings).to_vec(),
            place => vec![Destination::Place(place)],
        })
        .map(|screen| {
            let shows = from_the_sample(&screen);
            (screen, shows)
        })
        .collect()
}

fn from_the_sample(screen: &Destination) -> &'static str {
    match screen {
        Destination::Place(place) => match place {
            Place::Today => "“Funciona com iPhone?”",
            Place::Opportunities => "Café em casa",
            Place::Offers => "Moedor de café manual",
            Place::Prospects => "Kit de temperos artesanais",
            Place::Products | Place::Stock | Place::Listings => "EXEMPLO-001",
            Place::Purchases => "2 de 3 recebidas",
            Place::Quality => "48/100",
            Place::Promotions => "Produto de exemplo · MLB4100000001",
            Place::Questions => "Prazo de envio",
            Place::Reputation => "Cancelamentos",
            Place::Orders | Place::Sales => "2× Produto de exemplo",
            Place::Dashboard => "Capital em estoque",
            Place::GuidedFlow => "Curso guardado",
            Place::Affiliate | Place::Promotion | Place::Settings => {
                unreachable!("drawn tab by tab")
            }
        },
        Destination::Affiliate(tab) => match tab {
            AffiliateTab::Commissions => "Cliques nos links curtos",
            AffiliateTab::Links => "ligado a Produto de exemplo",
            AffiliateTab::Programs => "1 proibida · 4 não",
            AffiliateTab::Payouts => "Repasse da Shopee",
        },
        Destination::Promotion(tab) => match tab {
            PromotionTab::Posts => "Agendados (1)",
            PromotionTab::Calendar => "Dia do Consumidor",
            PromotionTab::Channels => "Pinterest de exemplo",
            PromotionTab::Spends => "Lançar gasto",
            PromotionTab::Profile => "culinária, casa",
        },
        Destination::Settings(tab) => match tab {
            SettingsTab::Connections => "Salva. Cole para trocar.",
            SettingsTab::Selling => "Preços e margens",
            SettingsTab::Restricted => "Link da Shopee em busca paga",
            SettingsTab::Backup => "mascate-outro-computador.db",
            SettingsTab::Updates => "Procurar versão nova",
            SettingsTab::ErrorLog => "Abrir o registro de erros",
            SettingsTab::Appearance => "Tamanho do texto",
        },
        Destination::Connection(_)
        | Destination::Order(_)
        | Destination::Question(_)
        | Destination::Product(_) => {
            unreachable!("a place on a screen, not a screen")
        }
    }
}

/// What is wrong with `painted`: `shows` missing, or a text cut or over
/// another one.
fn wrong_in(painted: &Painted, shows: &str, tall: bool) -> Vec<String> {
    let mut wrong = Vec::new();
    if !painted.lines().iter().any(|line| line.contains(shows)) {
        wrong.push(format!("{shows:?} is missing from {:#?}", painted.lines()));
    }
    // A window as tall as its content scrolls nowhere, so nothing may be
    // cut at its foot either.
    let cut = if tall {
        painted.cut()
    } else {
        painted.cut_at_the_side()
    };
    wrong.extend(cut.into_iter().map(|text| format!("{text:?} is cut")));
    wrong.extend(
        painted
            .overlapping()
            .into_iter()
            .map(|(one, other)| format!("{one:?} and {other:?} are over one another")),
    );
    wrong
}

/// Draws every screen in both layouts, in a window of `window_size` with
/// the text at `text_size`, and fails with every text that is missing, cut
/// or over another one.
#[track_caller]
fn check_every_screen(window_size: Size<Pixels>, text_size: TextSize, tall: bool) {
    let mut wrong = Vec::new();
    for layout in [LayoutId::Workspace, LayoutId::Studio] {
        let mut app = Running::open(layout, text_size, window_size);
        for (screen, shows) in every_screen() {
            let painted = app.show(&screen);
            wrong.extend(
                wrong_in(&painted, shows, tall)
                    .into_iter()
                    .map(|what| format!("{layout:?}, {screen:?}: {what}")),
            );
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Taller than any screen of the sample.
const TALL: Pixels = px(12_000.);

#[test]
fn every_screen_fits_the_window_of_the_first_run() {
    check_every_screen(window_size::FIRST, TextSize::Standard, false);
}

#[test]
fn every_screen_fits_from_top_to_bottom() {
    let window = size(window_size::FIRST.width, TALL);
    check_every_screen(window, TextSize::Standard, true);
}

#[test]
fn every_screen_fits_the_smallest_window_from_top_to_bottom() {
    let window = size(window_size::LEAST.width, TALL);
    check_every_screen(window, TextSize::Standard, true);
}

#[test]
fn every_screen_fits_the_biggest_text_from_top_to_bottom() {
    let window = size(window_size::FIRST.width, TALL);
    check_every_screen(window, TextSize::Larger, true);
}

#[test]
fn every_screen_fits_the_biggest_text_in_the_smallest_window() {
    let window = size(window_size::LEAST.width, TALL);
    check_every_screen(window, TextSize::Larger, true);
}

/// Product names and listing titles as long as a Platform allows: every
/// screen shows them to the end, instead of cutting them with "…".
#[test]
fn long_names_wrap_instead_of_being_cut() {
    const MORE: &str =
        " com parede dupla a vácuo, tampa rosqueável, alça de silicone e infusor, 1 litro";
    let window = size(window_size::FIRST.width, TALL);
    let mut cut = Vec::new();
    for layout in [LayoutId::Workspace, LayoutId::Studio] {
        let mut app = Running::open(layout, TextSize::Standard, window);
        for (table, column) in [
            ("catalog_products", "name"),
            ("catalog_supplier_offers", "title"),
            ("commerce_listings", "title"),
            ("commerce_order_lines", "title"),
            ("affiliate_programs", "name"),
            ("affiliate_prospects", "name"),
        ] {
            let sql = format!("UPDATE {table} SET {column} = {column} || ?1");
            futures::executor::block_on(app.database.connection().execute(&sql, [MORE])).unwrap();
        }
        for (screen, _) in every_screen() {
            let painted = app.show(&screen);
            let overlaps = painted.overlapping();
            cut.extend(
                overlaps
                    .into_iter()
                    .map(|pair| format!("{layout:?}, {screen:?}: {pair:?} are over one another")),
            );
            cut.extend(
                painted
                    .cut()
                    .into_iter()
                    .map(|line| format!("{layout:?}, {screen:?}: {line:?} is cut")),
            );
            cut.extend(
                painted
                    .lines()
                    .into_iter()
                    // A button that asks for more, as "Exportar…", ends so too.
                    .filter(|line| {
                        let of_a_name = ["exemplo", "parede", "tampa", "silicone", "infusor"];
                        line.ends_with('…') && of_a_name.iter().any(|word| line.contains(word))
                    })
                    .map(|line| format!("{layout:?}, {screen:?}: {line:?}")),
            );
        }
    }
    assert!(cut.is_empty(), "{}", cut.join("\n"));
}
