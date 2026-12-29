//! Settings screen, one tab at a time: Connections (#5); selling, with
//! prices and margins (#19), Listing Copy, the order of the Sales Channels,
//! Orders and Finance; the Restricted Features (#7); Backup (#6); Updates
//! (#8); the error log (#252); and Appearance, which picks the layout (#41) and the interface
//! theme (#39). A later setting joins the tab of the work it changes.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::{Icon, IndexPath, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, Entity, Hsla, MouseButton, Pixels, SharedString,
    Subscription, Window, div, px,
};
use mascate_integrations::Connection;
use mascate_platform::{
    Appearance, LayoutId, TextSize, ThemeFamily, ThemeMode, UiTheme, UiThemePreference,
};

use crate::ad_campaigns::AdsSettingsSection;
use crate::appearance::{self, color, look, text_scale};
use crate::backups::BackupSection;
use crate::connections::{ConnectionsSection, connection_name};
use crate::controls::{Button, Select};
use crate::error_log::ErrorLogSection;
use crate::finance::FinanceSection;
use crate::keyboard;
use crate::kit;
use crate::layout;
use crate::listing_copy::CopySettingsSection;
use crate::orders::OrderSettingsSection;
use crate::palette::palette;
use crate::parts::ScreenParts;
use crate::preferences;
use crate::pricing::PricingSection;
use crate::restricted::RestrictedFeaturesSection;
use crate::sales_channels::ChannelRankingSection;
use crate::shortcuts::{self, SHORTCUTS};
use crate::table::scaled;
use crate::updates::UpdatesSection;

fn theme_name(theme: UiTheme) -> &'static str {
    match theme {
        UiTheme::Paper => "Papel",
        UiTheme::Sand => "Areia",
        UiTheme::Graphite => "Grafite",
        UiTheme::Slate => "Ardósia",
        UiTheme::HighContrastLight => "Alto contraste claro",
        UiTheme::HighContrastDark => "Alto contraste escuro",
        UiTheme::BlackGold => "Ouro Negro",
        UiTheme::Brass => "Latão",
        UiTheme::Phosphor => "Fósforo",
        UiTheme::PhosphorLight => "Fósforo Claro",
    }
}

fn theme_kind(theme: UiTheme) -> &'static str {
    match (theme.family(), theme.mode()) {
        (ThemeFamily::Terminal, ThemeMode::Light) => "Terminal, claro",
        (ThemeFamily::Terminal, ThemeMode::Dark) => "Terminal, escuro",
        (_, ThemeMode::Light) => "Claro",
        (_, ThemeMode::Dark) => "Escuro",
    }
}

fn layout_name(layout: LayoutId) -> &'static str {
    match layout {
        LayoutId::Workspace => "Workspace",
        LayoutId::Studio => "Studio",
    }
}

fn layout_description(layout: LayoutId) -> &'static str {
    match layout {
        LayoutId::Workspace => "Barra lateral com os lugares e páginas com espaço.",
        LayoutId::Studio => "Abas no topo, telas compactas e barra de status.",
    }
}

/// One theme in a light or dark picker.
#[derive(Clone)]
struct ThemeChoice {
    value: UiTheme,
    title: SharedString,
}

impl SearchableListItem for ThemeChoice {
    type Value = UiTheme;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &UiTheme {
        &self.value
    }
}

type ThemeSelect = Entity<SelectState<SearchableVec<ThemeChoice>>>;

fn theme_choices(mode: ThemeMode) -> SearchableVec<ThemeChoice> {
    SearchableVec::new(
        UiTheme::of_mode(mode)
            .map(|value| ThemeChoice {
                value,
                title: theme_name(value).into(),
            })
            .collect::<Vec<_>>(),
    )
}

fn text_size_name(size: TextSize) -> &'static str {
    match size {
        TextSize::Standard => "Padrão",
        TextSize::Large => "Grande",
        TextSize::Larger => "Maior",
    }
}

/// Every shortcut: its keys and what they do.
fn shortcut_list(cx: &App) -> Div {
    let t = look(cx).tokens;
    let line = |keys: String, what: String| {
        h_flex()
            .gap_3()
            .items_start()
            .child(div().flex_none().w(scaled(140.)).font_medium().child(keys))
            .child(div().min_w_0().text_color(t.text2).child(what))
    };
    v_flex()
        .gap_1()
        .text_sm()
        .child(line(
            "Tab, Shift+Tab".into(),
            "Andar pelo menu, pelas abas, pelas linhas e pelos botões".into(),
        ))
        .child(line(
            "Enter, Espaço".into(),
            "Abrir o que está marcado".into(),
        ))
        .children(
            SHORTCUTS
                .into_iter()
                .map(|(keys, command)| line(shortcuts::label(keys), command.name())),
        )
}

/// The narrowest window where every tab fits at its usual size.
const ROOMY_TABS: Pixels = px(1040.);
/// The narrowest window where every tab fits at the smallest size with its
/// whole name.
const TIGHT_TABS: Pixels = px(940.);

/// A part of the settings, with its own heading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Connections,
    Pricing,
    Ads,
    Copy,
    Channels,
    Orders,
    Finance,
    Restricted,
    Backup,
    Updates,
    ErrorLog,
    Appearance,
}

impl Section {
    fn heading(self) -> &'static str {
        match self {
            Section::Connections => "Conexões",
            Section::Pricing => "Preços e margens",
            Section::Ads => "Product Ads",
            Section::Copy => "Textos com IA",
            Section::Channels => "Canais de venda",
            Section::Orders => "Pedidos",
            Section::Finance => "Finanças",
            Section::Restricted => "Funcionalidades restritas",
            Section::Backup => "Backup",
            Section::Updates => "Atualizações",
            Section::ErrorLog => "Registro de erros",
            Section::Appearance => "Aparência",
        }
    }
}

/// A tab of the screen: the sections that change the same kind of work.
/// Texts elsewhere point at a section as "Configurações › tab › section",
/// or "Configurações › tab" when the tab holds one section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Connections,
    Selling,
    Restricted,
    Backup,
    Updates,
    ErrorLog,
    Appearance,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 7] = [
        SettingsTab::Connections,
        SettingsTab::Selling,
        SettingsTab::Restricted,
        SettingsTab::Backup,
        SettingsTab::Updates,
        SettingsTab::ErrorLog,
        SettingsTab::Appearance,
    ];

    pub fn name(self) -> &'static str {
        match self {
            SettingsTab::Selling => "Vendas",
            tab => tab.sections()[0].heading(),
        }
    }

    /// Its name where the whole one leaves no room for the other tabs.
    fn short_name(self) -> &'static str {
        match self {
            SettingsTab::Restricted => "Restritas",
            SettingsTab::ErrorLog => "Erros",
            tab => tab.name(),
        }
    }

    /// What each of its sections is headed.
    pub fn headings(self) -> impl Iterator<Item = &'static str> {
        self.sections().iter().map(|section| section.heading())
    }

    fn sections(self) -> &'static [Section] {
        match self {
            SettingsTab::Connections => &[Section::Connections],
            SettingsTab::Selling => &[
                Section::Pricing,
                Section::Ads,
                Section::Copy,
                Section::Channels,
                Section::Orders,
                Section::Finance,
            ],
            SettingsTab::Restricted => &[Section::Restricted],
            SettingsTab::Backup => &[Section::Backup],
            SettingsTab::Updates => &[Section::Updates],
            SettingsTab::ErrorLog => &[Section::ErrorLog],
            SettingsTab::Appearance => &[Section::Appearance],
        }
    }

    /// Whether the tab heads each section: one with a single section is
    /// named by the tab already.
    fn heads_sections(self) -> bool {
        self.sections().len() > 1
    }
}

pub struct SettingsScreen {
    tab: SettingsTab,
    connections: Entity<ConnectionsSection>,
    pricing: Entity<PricingSection>,
    ads: Entity<AdsSettingsSection>,
    copy: Entity<CopySettingsSection>,
    channels: Entity<ChannelRankingSection>,
    orders: Entity<OrderSettingsSection>,
    finance: Entity<FinanceSection>,
    restricted: Entity<RestrictedFeaturesSection>,
    backup: Entity<BackupSection>,
    updates: Entity<UpdatesSection>,
    error_log: Entity<ErrorLogSection>,
    /// The light and dark slots of "follow the system", kept while a fixed
    /// theme is on so following again restores them.
    follow_pair: (UiTheme, UiTheme),
    light_theme: ThemeSelect,
    dark_theme: ThemeSelect,
    /// Numbers the appearance saves, so only the newest one's outcome shows.
    saves: u64,
    /// Why the last appearance change was not saved.
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let follow_pair = preferences::appearance(cx).theme.follow_pair();
        let (light, dark) = follow_pair;
        let mut select = |mode, theme: UiTheme| {
            let at = UiTheme::of_mode(mode).position(|t| t == theme).unwrap_or(0);
            cx.new(|cx| SelectState::new(theme_choices(mode), Some(IndexPath::new(at)), window, cx))
        };
        let light_theme = select(ThemeMode::Light, light);
        let dark_theme = select(ThemeMode::Dark, dark);
        let subscriptions = [&light_theme, &dark_theme].map(|select| {
            cx.subscribe_in(
                select,
                window,
                move |this, _, event: &SelectEvent<SearchableVec<ThemeChoice>>, window, cx| {
                    let SelectEvent::Confirm(Some(theme)) = event else {
                        return;
                    };
                    let (light, dark) = this.following().follow_pair_with(*theme);
                    this.set_theme(UiThemePreference::FollowSystem { light, dark }, window, cx);
                },
            )
        });
        let connections = cx.new(|cx| ConnectionsSection::new(window, cx));
        // Opening a Connection's guide shows it alone on the screen.
        let subscriptions = subscriptions
            .into_iter()
            .chain([cx.observe(&connections, |_, _, cx| cx.notify())])
            .collect();
        Self {
            tab: SettingsTab::Connections,
            connections,
            pricing: cx.new(|cx| PricingSection::new(window, cx)),
            ads: cx.new(|cx| AdsSettingsSection::new(window, cx)),
            copy: cx.new(|cx| CopySettingsSection::new(window, cx)),
            channels: cx.new(ChannelRankingSection::new),
            orders: cx.new(|cx| OrderSettingsSection::new(window, cx)),
            finance: cx.new(|cx| FinanceSection::new(window, cx)),
            restricted: cx.new(RestrictedFeaturesSection::new),
            backup: cx.new(|cx| BackupSection::new(window, cx)),
            updates: cx.new(UpdatesSection::new),
            error_log: cx.new(|_| ErrorLogSection::default()),
            follow_pair,
            light_theme,
            dark_theme,
            saves: 0,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn step_tab(&mut self, by: isize, cx: &mut Context<Self>) {
        self.open(shortcuts::stepped(&SettingsTab::ALL, self.tab, by), cx);
    }

    /// Shows `tab`, asked from another screen.
    pub fn open(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.connections.update(cx, |connections, cx| {
            connections.close_guide(cx);
            connections.in_order(cx);
        });
        self.backup.update(cx, BackupSection::close_report);
        cx.notify();
    }

    /// Shows Conexões with `connection` first.
    pub fn open_connection(&mut self, connection: Connection, cx: &mut Context<Self>) {
        self.open(SettingsTab::Connections, cx);
        self.connections
            .update(cx, |connections, cx| connections.show_first(connection, cx));
    }

    /// "Follow the system" with the pair this screen keeps.
    fn following(&self) -> UiThemePreference {
        let (light, dark) = self.follow_pair;
        UiThemePreference::FollowSystem { light, dark }
    }

    fn set_theme(
        &mut self,
        preference: UiThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = preferences::appearance(cx);
        if preference == saved.theme {
            return;
        }
        self.save(
            Appearance {
                theme: preference,
                ..saved
            },
            cx,
        );
        appearance::follow(preference, appearance::system_mode(window), cx);
        // The pickers show the pair "follow the system" would use now.
        self.follow_pair = match preference {
            UiThemePreference::FollowSystem { light, dark } => (light, dark),
            UiThemePreference::Fixed(theme) => self.following().follow_pair_with(theme),
        };
        let (light, dark) = self.follow_pair;
        for (select, theme) in [
            (self.light_theme.clone(), light),
            (self.dark_theme.clone(), dark),
        ] {
            select.update(cx, |select, cx| {
                select.set_selected_value(&theme, window, cx)
            });
        }
    }

    fn set_layout(&mut self, layout: LayoutId, cx: &mut Context<Self>) {
        let saved = preferences::appearance(cx);
        if layout == saved.layout {
            return;
        }
        self.save(Appearance { layout, ..saved }, cx);
        layout::show(layout, cx);
    }

    /// Writes the app at `size`, as picked here or by a shortcut.
    pub fn set_text_size(&mut self, size: TextSize, cx: &mut Context<Self>) {
        let saved = preferences::appearance(cx);
        if size == saved.text_size {
            return;
        }
        self.save(
            Appearance {
                text_size: size,
                ..saved
            },
            cx,
        );
        appearance::resize_text(size, cx);
    }

    fn text_size_choice(&self, cx: &mut Context<Self>) -> Div {
        let chosen = preferences::appearance(cx).text_size;
        h_flex()
            .flex_wrap()
            .gap_2()
            .children(TextSize::ALL.into_iter().map(|size| {
                Button::new(("text-size", size as usize))
                    .label(text_size_name(size))
                    .small()
                    .map(|button| {
                        if size == chosen {
                            button.primary()
                        } else {
                            button.outline()
                        }
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_text_size(size, cx)))
            }))
    }

    fn save(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        self.error = None;
        self.saves += 1;
        let save = self.saves;
        let saving = preferences::set_appearance(appearance, cx);
        cx.spawn(async move |this, cx| {
            let error = saving.await.err();
            let _ = this.update(cx, |this, cx| {
                if this.saves == save {
                    this.error = error.map(SharedString::from);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn render_appearance(&self, cx: &mut Context<Self>) -> AnyElement {
        let saved = preferences::appearance(cx);
        let layouts: Vec<AnyElement> = LayoutId::ALL
            .into_iter()
            .map(|layout| self.layout_card(layout, layout == saved.layout, cx))
            .collect();
        let fixed = match saved.theme {
            UiThemePreference::Fixed(theme) => Some(theme),
            UiThemePreference::FollowSystem { .. } => None,
        };
        let cards: Vec<AnyElement> = UiTheme::ALL
            .into_iter()
            .map(|theme| self.theme_card(theme, fixed == Some(theme), cx))
            .collect();
        let t = look(cx).tokens;
        let following = fixed.is_none();

        let option = |id: &'static str, on: bool, title: &'static str, hint: &'static str| {
            // Wraps the follow row's pickers under its text when the window
            // (or a monospace theme font) leaves no room beside it.
            h_flex()
                .id(id)
                .flex_wrap()
                .gap_3()
                .p_3()
                .rounded(t.radius_lg)
                .border(t.border_width)
                .border_color(if on { t.accent_edge } else { t.frame })
                .bg(if on { t.selected } else { t.surface })
                .child(kit::radio(on, cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(240.))
                        .child(div().font_medium().child(title))
                        .child(div().text_xs().text_color(t.text2).child(hint)),
                )
        };

        let follow = keyboard::stop(
            option(
                "theme-follow",
                following,
                "Seguir o sistema",
                "Muda entre um tema claro e um escuro junto com o Windows ou o Linux.",
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.set_theme(this.following(), window, cx);
            }))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    // Opening a picker is not a click on the row: from a fixed
                    // theme it would switch to following the system at once.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().text_sm().text_color(t.text2).child("Claro"))
                    .child(
                        div()
                            .w(scaled(240.))
                            .child(Select::new(&self.light_theme).small()),
                    )
                    .child(div().text_sm().text_color(t.text2).child("Escuro"))
                    .child(
                        div()
                            .w(scaled(240.))
                            .child(Select::new(&self.dark_theme).small()),
                    ),
            ),
        );

        let always = keyboard::stop(
            option(
                "theme-fixed",
                !following,
                "Sempre o mesmo tema",
                "Escolha um dos temas abaixo.",
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                let current = look(cx).theme;
                this.set_theme(UiThemePreference::Fixed(current), window, cx);
            })),
        );

        v_flex()
            .gap_3()
            .child(kit::section_heading("Layout"))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_3()
                    .children(layouts),
            )
            .child(div().h_2())
            .child(kit::section_heading("Tamanho do texto"))
            .child(self.text_size_choice(cx))
            .child(div().h_2())
            .child(kit::section_heading("Tema"))
            .child(follow)
            .child(always)
            .child(h_flex().flex_wrap().gap_3().children(cards))
            .child(div().h_2())
            .child(kit::section_heading("Atalhos do teclado"))
            .child(shortcut_list(cx))
            .into_any_element()
    }

    /// A layout as a sketch of where things go, its name and one line.
    fn layout_card(&self, layout: LayoutId, chosen: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let block = |color: Hsla| div().rounded(t.radius).bg(color);
        let sketch = match layout {
            LayoutId::Workspace => h_flex()
                .size_full()
                .gap_1p5()
                .child(
                    v_flex()
                        .w(px(34.))
                        .h_full()
                        .gap_1()
                        .p_1()
                        .bg(t.surface)
                        .child(block(t.accent).w_full().h(px(5.)))
                        .child(block(t.border_strong).w_full().h(px(5.)))
                        .child(block(t.border_strong).w_full().h(px(5.))),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .h_full()
                        .gap_1()
                        .py_1()
                        .child(block(t.border_strong).w(px(60.)).h(px(6.)))
                        .child(div().grid().grid_cols(3).gap_1().children((0..6).map(|ix| {
                            block(if ix == 2 { t.accent } else { t.sunken })
                                .h(px(18.))
                                .border(t.border_width)
                                .border_color(t.border)
                        }))),
                )
                .into_any_element(),
            LayoutId::Studio => v_flex()
                .size_full()
                .gap_1()
                .child(
                    h_flex()
                        .gap_1()
                        .p_1()
                        .bg(t.surface)
                        .child(block(t.accent).w(px(14.)).h(px(5.)))
                        .children((0..4).map(|_| block(t.border_strong).w(px(18.)).h(px(5.)))),
                )
                .child(v_flex().flex_1().px_1().gap_1().children((0..3).map(|ix| {
                    h_flex()
                        .gap_1()
                        .child(block(t.text2).w(px(10.)).h(px(6.)))
                        .child(
                            block(if ix == 1 { t.accent } else { t.border_strong })
                                .flex_1()
                                .h(px(6.)),
                        )
                })))
                .child(block(t.surface).w_full().h(px(6.)))
                .into_any_element(),
        };
        keyboard::stop(
            v_flex()
                .id(("layout-card", layout as usize))
                .w(scaled(260.))
                .overflow_hidden()
                .rounded(t.radius_lg)
                .border(t.border_width)
                .border_color(if chosen { t.accent } else { t.frame })
                .when(chosen, |card| card.border_2())
                .bg(t.surface)
                .hover(|card| card.border_color(t.accent_edge))
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.set_layout(layout, cx)),
                )
                .child(div().h(px(84.)).p_2().bg(t.app).child(sketch))
                .child(
                    v_flex()
                        .px_2p5()
                        .py_2()
                        .gap_0p5()
                        .border_t_1()
                        .border_color(t.border)
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(kit::radio(chosen, cx))
                                .child(div().text_sm().font_medium().child(layout_name(layout))),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.text2)
                                .child(layout_description(layout)),
                        ),
                ),
        )
        .into_any_element()
    }

    /// A theme in its own colors: a small preview, its name and kind, and
    /// the contrast level its text meets.
    fn theme_card(&self, theme: UiTheme, chosen: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let p = palette(theme);
        let radius = px(f32::from(p.radius));
        let bar = |width: f32, ink: Hsla| div().h(px(5.)).w(px(width)).rounded(radius).bg(ink);
        let preview = h_flex()
            .h(px(70.))
            .bg(color(p.app))
            .child(
                v_flex()
                    .w(px(40.))
                    .h_full()
                    .gap_1()
                    .p_2()
                    .bg(color(p.surface))
                    .border_r_1()
                    .border_color(color(p.border))
                    .child(bar(22., color(p.text3)))
                    .child(bar(22., color(p.accent)))
                    .child(bar(22., color(p.text3))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .gap_1()
                    .p_2()
                    .child(bar(46., color(p.text)))
                    .child(bar(80., color(p.text2)))
                    .child(bar(60., color(p.text3)))
                    .child(
                        h_flex()
                            .gap_1p5()
                            .mt_1()
                            .child(
                                div()
                                    .h(px(12.))
                                    .w(px(36.))
                                    .rounded(radius)
                                    .bg(color(p.accent))
                                    .border_1()
                                    .border_color(color(p.accent_edge)),
                            )
                            .child(
                                div()
                                    .h(px(12.))
                                    .w(px(28.))
                                    .rounded(radius)
                                    .bg(color(p.success_bg))
                                    .border_1()
                                    .border_color(color(p.success)),
                            ),
                    ),
            );
        let level = if theme.family() == ThemeFamily::HighContrast {
            "AAA"
        } else {
            "AA"
        };
        keyboard::stop(
            v_flex()
                .id(("theme-card", theme as usize))
                .w(scaled(186.))
                .overflow_hidden()
                .rounded(t.radius_lg)
                .border(t.border_width)
                .border_color(if chosen { t.accent } else { t.frame })
                .when(chosen, |card| card.border_2())
                .bg(t.surface)
                .hover(|card| card.border_color(t.accent_edge))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.set_theme(UiThemePreference::Fixed(theme), window, cx)
                }))
                .child(preview)
                .child(
                    v_flex()
                        .px_2p5()
                        .py_2()
                        .border_t_1()
                        .border_color(t.border)
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(theme_name(theme)),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_between()
                                .child(div().text_xs().text_color(t.text2).child(theme_kind(theme)))
                                .child(
                                    h_flex()
                                        .gap_0p5()
                                        .text_xs()
                                        .text_color(t.success)
                                        .child(Icon::new(IconName::Check).size(px(12.)))
                                        .child(level),
                                ),
                        ),
                ),
        )
        .into_any_element()
    }
}

impl Render for SettingsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(title) = self.backup.read(cx).report_title() {
            // Back from the report, the Backup it came from.
            self.tab = SettingsTab::Backup;
            let mut parts = ScreenParts::new(title);
            let backup = self.backup.clone();
            parts.actions.push(
                Button::new("back-to-backup")
                    .label("Configurações")
                    .icon(IconName::ArrowLeft)
                    .ghost()
                    .small()
                    .on_click(move |_, _, cx| backup.update(cx, BackupSection::close_report))
                    .into_any_element(),
            );
            parts.content.push(self.backup.clone().into_any_element());
            return layout::screen(parts, cx);
        }
        if let Some(connection) = self.connections.read(cx).open_guide() {
            let mut parts = ScreenParts::new(format!(
                "Como conseguir as chaves: {}",
                connection_name(connection)
            ));
            let connections = self.connections.clone();
            parts.actions.push(
                Button::new("back-to-settings")
                    .label("Configurações")
                    .icon(IconName::ArrowLeft)
                    .ghost()
                    .small()
                    .on_click(move |_, _, cx| {
                        connections.update(cx, |connections, cx| connections.close_guide(cx))
                    })
                    .into_any_element(),
            );
            parts
                .content
                .push(self.connections.clone().into_any_element());
            return layout::screen(parts, cx);
        }
        let mut parts = ScreenParts::new("Configurações");
        parts.notices.extend(
            self.error
                .clone()
                .map(|error| kit::error_notice(error, cx).into_any_element()),
        );
        let selected = SettingsTab::ALL
            .iter()
            .position(|tab| *tab == self.tab)
            .unwrap_or(0);
        let screen = cx.entity();
        // How wide the window is for the size of the text in it.
        let room = window.viewport_size().width / text_scale(look(cx).text_size);
        parts.content.push(
            kit::tab_bar(
                "settings-tabs",
                SettingsTab::ALL.map(if room < TIGHT_TABS {
                    SettingsTab::short_name
                } else {
                    SettingsTab::name
                }),
                selected,
                move |index, _, cx| {
                    screen.update(cx, |this, cx| {
                        if let Some(tab) = SettingsTab::ALL.get(index) {
                            this.tab = *tab;
                            cx.notify();
                        }
                    })
                },
                cx,
            )
            .when(room < ROOMY_TABS, |tabs| tabs.xsmall())
            .into_any_element(),
        );
        let heads = self.tab.heads_sections();
        for section in self.tab.sections() {
            let body = match section {
                Section::Connections => self.connections.clone().into_any_element(),
                Section::Pricing => self.pricing.clone().into_any_element(),
                Section::Ads => self.ads.clone().into_any_element(),
                Section::Copy => self.copy.clone().into_any_element(),
                Section::Channels => self.channels.clone().into_any_element(),
                Section::Orders => self.orders.clone().into_any_element(),
                Section::Finance => self.finance.clone().into_any_element(),
                Section::Restricted => self.restricted.clone().into_any_element(),
                Section::Backup => self.backup.clone().into_any_element(),
                Section::Updates => self.updates.clone().into_any_element(),
                Section::ErrorLog => self.error_log.clone().into_any_element(),
                Section::Appearance => self.render_appearance(cx),
            };
            parts.content.push(
                v_flex()
                    .gap_3()
                    .when(heads, |column| {
                        column.child(div().text_xl().font_semibold().child(section.heading()))
                    })
                    .child(body)
                    .into_any_element(),
            );
        }
        layout::screen(parts, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_SECTION: [Section; 12] = [
        Section::Connections,
        Section::Pricing,
        Section::Ads,
        Section::Copy,
        Section::Channels,
        Section::Orders,
        Section::Finance,
        Section::Restricted,
        Section::Backup,
        Section::Updates,
        Section::ErrorLog,
        Section::Appearance,
    ];

    #[test]
    fn every_section_sits_in_one_tab() {
        for section in EVERY_SECTION {
            let tabs = SettingsTab::ALL
                .iter()
                .filter(|tab| tab.sections().contains(&section))
                .count();
            assert_eq!(tabs, 1, "{}", section.heading());
        }
    }

    #[test]
    fn a_tab_of_one_section_is_named_after_it_and_skips_its_heading() {
        for tab in SettingsTab::ALL {
            match tab.sections() {
                [only] => {
                    assert_eq!(tab.name(), only.heading());
                    assert!(!tab.heads_sections(), "{}", tab.name());
                }
                _ => assert!(tab.heads_sections(), "{}", tab.name()),
            }
        }
    }

    #[test]
    fn selling_settings_share_the_vendas_tab() {
        assert_eq!(SettingsTab::Selling.name(), "Vendas");
        assert_eq!(
            SettingsTab::Selling.sections(),
            [
                Section::Pricing,
                Section::Ads,
                Section::Copy,
                Section::Channels,
                Section::Orders,
                Section::Finance,
            ]
        );
        assert_eq!(SettingsTab::ALL[0], SettingsTab::Connections, "opens first");
    }
}
