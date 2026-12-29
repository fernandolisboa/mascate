//! Where Garimpo reads from: Hotmart's public vitrine and the affiliate
//! markets behind the owner's login, each off behind its flag.

use std::sync::Arc;

use chrono::Utc;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, Window, div, px};
use mascate_affiliate::{
    AffiliateError, AffiliatePlatform, ProspectCategory, ProspectSource, ProspectsRead,
};
use mascate_integrations::{
    AffiliateMarket, HOTMART_CRAWLER, MarketStop, MarketStopped, PanelState,
};
use mascate_kernel::PlatformError;
use mascate_kernel::RecordId;

use super::{Changed, ProspectsScreen};
use crate::affiliate_markets::{MARKET_PLATFORMS, Market, market};
use crate::affiliate_panels::{MarketTexts, panels};
use crate::appearance::look;
use crate::crawlers::{self, crawlers};
use crate::destination;
use crate::failures;
use crate::forms::Outcome;
use crate::kit;
use crate::restricted::AppFlags;

/// The vitrine the app reads, as its failures name it.
pub(super) const VITRINE: &str = "a Hotmart";

/// The market of `platform`, whether its flag is on or not.
fn market_site(platform: AffiliatePlatform, cx: &App) -> Option<MarketTexts> {
    panels(cx)?.market_site(platform).map(|site| site.texts)
}

/// Why reading `platform`'s affiliate market failed, as the owner reads it.
pub fn market_failure(platform: AffiliatePlatform, error: &PlatformError) -> String {
    let name = platform.name();
    match error {
        PlatformError::NotConnected => format!(
            "Falta entrar na {name} uma vez: clique em Entrar na {name} e entre com a sua conta \
             na janela que abrir."
        ),
        PlatformError::Expired => format!(
            "A {name} pediu login. Clique em Entrar na {name}, entre na janela que abrir e \
             garimpe de novo."
        ),
        PlatformError::RateLimited => {
            format!("A {name} recusou a página, então o app parou de ler o mercado.")
        }
        PlatformError::Refused(why) => {
            format!("Não li o mercado da {name}: {}.", failures::reason(why))
        }
        PlatformError::NotFound => format!("O mercado da {name} não abriu essa página."),
        PlatformError::Failed(why) => format!(
            "Não consegui ler o mercado da {name}: {}. Tente de novo em alguns minutos.",
            failures::reason(why)
        ),
    }
}

/// Why `platform`'s market reading stopped, and until when.
pub fn stopped_text(platform: AffiliatePlatform, stopped: MarketStopped) -> String {
    let name = platform.name();
    let until = crawlers::until_text(stopped.until);
    match stopped.why {
        MarketStop::Login => format!(
            "A última leitura caiu no login da {name}, então o app não abre o mercado até \
             {until}, ou até você entrar de novo por Entrar na {name}."
        ),
        MarketStop::Check => format!(
            "A {name} pediu a verificação contra robôs, então o app não abre o mercado até \
             {until}. Se quiser antes, clique em Entrar na {name} e responda você mesmo na \
             janela."
        ),
        MarketStop::Block => format!(
            "A {name} recusou a leitura, então o app não abre o mercado até {until}. Bloqueio \
             é a resposta do site: o app não tenta contornar."
        ),
    }
}

/// What the state of `site`'s reading means for the owner.
pub(super) fn market_state_text(site: &MarketTexts, state: PanelState, browser: &str) -> String {
    let name = site.platform.name();
    match state {
        PanelState::NoBrowser => "Não há Chrome, Edge, Brave nem Vivaldi instalado neste \
                                  computador, e o app lê o mercado por um deles. Instale um e \
                                  abra o app de novo."
            .to_owned(),
        PanelState::NeverLoggedIn => format!(
            "Falta entrar uma vez: clique em Entrar na {name}, entre com a sua conta na janela \
             do {browser} que abrir e feche a janela quando o mercado aparecer. A senha fica só no navegador."
        ),
        PanelState::LoggedOut => format!(
            "A última leitura caiu no login da {name}. Clique em Entrar na {name} e entre de \
             novo na janela."
        ),
        PanelState::Ready => format!(
            "Conectado pelo navegador do Mascate, num perfil só dele. Lê só quando você clica, \
             {}, uma página a cada 5 segundos ou mais, e a mesma página dentro de 1 hora vem da \
             memória. Traz {}; não clica, não pede afiliação e não resolve captcha.",
            site.pages, site.reads
        ),
    }
}

/// Where a "Garimpar" read, as its result names it.
pub struct ReadFrom {
    /// "a vitrine da Hotmart", to start a sentence.
    pub the: String,
    /// "da vitrine".
    pub of: String,
    /// "nos mais vendidos", without a category.
    pub everything: &'static str,
}

/// The Hotmart vitrine, as a read names it.
pub fn vitrine_read() -> ReadFrom {
    ReadFrom {
        the: "a vitrine da Hotmart".into(),
        of: "da vitrine".into(),
        everything: "nos mais vendidos",
    }
}

/// `site`'s market, as a read names it.
pub fn market_read(site: &MarketTexts) -> ReadFrom {
    ReadFrom {
        the: format!("{} da {}", site.called, site.platform.name()),
        of: format!("d{}", site.called),
        everything: site.everything,
    }
}

/// What one "Garimpar" from `from` in `category` (everything without one)
/// did.
pub fn read_text(
    from: &ReadFrom,
    category: Option<&ProspectCategory>,
    read: ProspectsRead,
) -> String {
    let place = category.map_or(from.everything.to_owned(), |c| format!("em {}", c.name));
    if read.found == 0 {
        return format!(
            "{} não mostrou nenhum produto {place}.",
            capitalized(&from.the)
        );
    }
    let found = match read.found {
        1 => "1 produto".to_owned(),
        count => format!("{count} produtos"),
    };
    let added = match read.added {
        0 => "nenhum novo; os que já estavam foram atualizados".to_owned(),
        1 => "1 novo no garimpo".to_owned(),
        count => format!("{count} novos no garimpo"),
    };
    let dismissed = match read.dismissed {
        0 => String::new(),
        1 => " 1 que você descartou continua de fora.".to_owned(),
        count => format!(" {count} que você descartou continuam de fora."),
    };
    format!("Li {found} {} {place}: {added}.{dismissed}", from.of)
}

/// What "Onde garimpar" says in every Platform's list, given the
/// Platforms whose market the app reads now.
pub fn where_to_look_text(read: &[AffiliatePlatform]) -> String {
    let names: Vec<String> = read
        .iter()
        .map(|platform| format!("da {}", platform.name()))
        .collect();
    let choose = "escolha uma plataforma acima para ver o passo a passo dela.";
    match names.as_slice() {
        [] => format!(
            "O Mascate ainda não lê os mercados sozinho. Abra o de cada plataforma e traga os \
             números em Cadastrar à mão; {choose}"
        ),
        [one] => format!(
            "O Mascate lê sozinho só o mercado {one}, pelo cartão acima. Abra o de cada outra \
             plataforma e traga os números em Cadastrar à mão; {choose}"
        ),
        [many @ .., last] => format!(
            "O Mascate lê sozinho os mercados {} e {last}, pelos cartões acima. Abra o de cada \
             outra plataforma e traga os números em Cadastrar à mão; {choose}",
            many.join(", ")
        ),
    }
}

pub(super) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

impl ProspectsScreen {
    /// Reads the readers' flags again: on, each reader is built; off, it is
    /// dropped and nothing opens for it.
    pub(super) fn read_flags(&mut self, cx: &mut Context<Self>) {
        let Some(app) = cx.try_global::<AppFlags>() else {
            return;
        };
        let flags = app.flags.clone();
        let vitrine = crawlers(cx)
            .map(|crawlers| (crawlers.hotmart_vitrine.clone(), crawlers.engine.clone()));
        let panels = panels(cx);
        self.flag_reads += 1;
        let reading = self.flag_reads;
        let working = cx.background_executor().spawn(async move {
            let vitrine = match vitrine {
                Some((vitrine, engine)) => crawlers::vitrine_if_on(&flags, &vitrine, engine)
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            let markets = match panels {
                Some(panels) => panels
                    .markets_on(&flags)
                    .await
                    .map(|on| on.into_iter().map(|(_, market)| market).collect())
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            (vitrine, markets)
        });
        cx.spawn(async move |this, cx| {
            let (vitrine, markets) = working.await;
            let _ = this.update(cx, |this, cx| {
                if this.flag_reads == reading {
                    this.vitrine = vitrine;
                    this.markets = markets;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Whether the vitrine's card shows: in the Platform's own list, or in
    /// every Platform's.
    pub(super) fn shows_vitrine(&self, cx: &App) -> bool {
        matches!(self.platform(cx), None | Some(AffiliatePlatform::Hotmart))
    }

    /// "Garimpar": reads the vitrine's chosen category once and keeps what
    /// it shows.
    fn garimpar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.vitrine.clone() else {
            return;
        };
        if source.blocked_until().is_some() {
            cx.notify();
            return;
        }
        let category = self.category.clone();
        self.outcome = None;
        self.run(window, cx, move |affiliate| async move {
            let read = affiliate
                .read_prospects(source.as_ref(), category.as_ref())
                .await?;
            Ok(Changed::Read(read_text(
                &vitrine_read(),
                category.as_ref(),
                read,
            )))
        });
    }

    /// The reader of `platform`'s logged-in market, while its flag is on.
    pub(super) fn market(&self, platform: AffiliatePlatform) -> Option<Arc<dyn AffiliateMarket>> {
        self.markets
            .iter()
            .find(|market| market.platform() == platform)
            .cloned()
    }

    /// "Garimpar no mercado": reads `platform`'s market listing, in the
    /// chosen category when the market has it, a few pages at most, and
    /// keeps what it shows.
    fn garimpar_market(
        &mut self,
        platform: AffiliatePlatform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(market), Some(site)) = (self.market(platform), market_site(platform, cx)) else {
            return;
        };
        if market.stopped().is_some() {
            cx.notify();
            return;
        }
        let category = self.category.clone().filter(|category| {
            market
                .categories()
                .unwrap_or_default()
                .iter()
                .any(|known| known.id == category.id)
        });
        let from = market_read(&site);
        self.outcome = None;
        self.run(window, cx, move |affiliate| async move {
            match affiliate
                .read_prospects(market.as_ref(), category.as_ref())
                .await
            {
                Ok(read) => Ok(Changed::Read(read_text(&from, category.as_ref(), read))),
                Err(AffiliateError::Platform(error)) => {
                    Ok(Changed::Failed(market_failure(platform, &error)))
                }
                Err(error) => Err(error),
            }
        });
    }

    /// Reads the page of `prospect` in its Platform's market.
    pub(super) fn read_in_market(
        &mut self,
        prospect: RecordId,
        platform: AffiliatePlatform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(market), Some(site)) = (self.market(platform), market_site(platform, cx)) else {
            return;
        };
        if market.stopped().is_some() {
            cx.notify();
            return;
        }
        let called = site.called;
        self.outcome = None;
        self.run(window, cx, move |affiliate| async move {
            match affiliate
                .read_prospect_details(market.as_ref(), prospect)
                .await
            {
                Ok(read) => Ok(Changed::Read(format!(
                    "{}: {called} trouxe os números da página do produto para a nota.",
                    read.name
                ))),
                Err(AffiliateError::Platform(error)) => {
                    Ok(Changed::Failed(market_failure(platform, &error)))
                }
                Err(error) => Err(error),
            }
        });
    }

    /// "Entrar na Hotmart": opens `platform`'s market in the browser's
    /// window for the owner to log in, or answer a robot check, by hand.
    fn log_in_market(
        &mut self,
        platform: AffiliatePlatform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(market) = self.market(platform) else {
            return;
        };
        self.outcome = None;
        self.busy = true;
        let opening = cx
            .background_executor()
            .spawn(async move { market.open_login() });
        cx.spawn_in(window, async move |this, cx| {
            let opened = opening.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let name = platform.name();
                this.outcome = Some(match opened {
                    Ok(()) => Outcome::Done(
                        format!(
                            "Janela aberta no mercado da {name}. Entre com a sua conta, confira \
                             que o mercado aparece e feche a janela; depois, Garimpar no mercado."
                        )
                        .into(),
                    ),
                    Err(error) => Outcome::Failed(market_failure(platform, &error).into()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Reads the product page of `prospect` from the vitrine.
    pub(super) fn read_page(
        &mut self,
        prospect: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = self.vitrine.clone() else {
            return;
        };
        if source.blocked_until().is_some() {
            cx.notify();
            return;
        }
        self.outcome = None;
        self.run(window, cx, move |affiliate| async move {
            let read = affiliate
                .read_prospect_details(source.as_ref(), prospect)
                .await?;
            Ok(Changed::Read(format!(
                "{}: a página do produto trouxe alunos, garantia e o perfil do produtor para a \
                 nota.",
                read.name
            )))
        });
    }

    pub(super) fn render_market(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = look(cx).tokens;
        let card = v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface);
        match self.platform(cx).and_then(market) {
            Some(Market {
                platform,
                url,
                steps,
                affiliating,
                ..
            }) => card
                .child(
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .items_center()
                        .child(
                            div()
                                .font_medium()
                                .child(format!("Onde garimpar na {}", platform.name())),
                        )
                        .child(kit::external_link(
                            "open-market",
                            format!("Abrir o mercado de afiliação da {}", platform.name()),
                            url,
                            cx,
                        )),
                )
                .child(div().text_xs().text_color(t.text2).child(
                    if self.market(platform).is_some() {
                        "O Mascate lê esse mercado pelo cartão acima; o que ele não ler, traga \
                         para cá:"
                    } else {
                        "O Mascate ainda não lê esse mercado sozinho. Passe por ele e traga os \
                         números para cá:"
                    },
                ))
                .children(
                    steps
                        .iter()
                        .chain([&affiliating])
                        .enumerate()
                        .map(|(index, step)| {
                            h_flex()
                                .gap_2()
                                .items_start()
                                .text_sm()
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(18.))
                                        .text_color(t.accent_text)
                                        .child(format!("{}.", index + 1)),
                                )
                                .child(div().min_w_0().flex_1().child(*step))
                        }),
                )
                .into_any_element(),
            None => card
                .child(div().font_medium().child("Onde garimpar"))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text2)
                        .child(where_to_look_text(&self.markets_read())),
                )
                .child(
                    h_flex().flex_wrap().gap_3().children(
                        MARKET_PLATFORMS
                            .iter()
                            .filter_map(|platform| market(*platform))
                            .map(|market| {
                                kit::external_link(
                                    SharedString::from(format!(
                                        "open-market-{}",
                                        market.platform.name()
                                    )),
                                    format!("Mercado da {}", market.platform.name()),
                                    market.url,
                                    cx,
                                )
                            }),
                    ),
                )
                .into_any_element(),
        }
    }

    /// The categories of `source` to pick from, the first chip, named
    /// `everything`, for none.
    fn render_categories(
        &self,
        source: &dyn ProspectSource,
        everything: &str,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chip = |index: usize, label: String, category: Option<ProspectCategory>| {
            let on = self.category.as_ref().map(|c| &c.id) == category.as_ref().map(|c| &c.id);
            Button::new(("prospect-category", index))
                .label(label)
                .small()
                .map(|b| if on { b.primary() } else { b.ghost() })
                .disabled(off)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.category = category.clone();
                    cx.notify();
                }))
        };
        h_flex()
            .flex_wrap()
            .gap_1()
            .child(chip(0, everything.to_owned(), None))
            .children(
                source
                    .categories()
                    .unwrap_or_default()
                    .into_iter()
                    .enumerate()
                    .map(|(index, category)| {
                        chip(index + 1, category.name.clone(), Some(category))
                    }),
            )
            .into_any_element()
    }

    /// The Platforms whose market the app reads now, in the Work
    /// Context's order.
    fn markets_read(&self) -> Vec<AffiliatePlatform> {
        MARKET_PLATFORMS
            .into_iter()
            .filter(|platform| self.market(*platform).is_some())
            .collect()
    }

    /// The logged-in market of each Platform the list shows: in a
    /// Platform's own list, whether its flag is on or not; in every
    /// Platform's, only those that are on.
    pub(super) fn render_logged_markets(&self, cx: &mut Context<Self>) -> Vec<(bool, AnyElement)> {
        let Some(panels) = panels(cx) else {
            return Vec::new();
        };
        let shown = self.platform(cx);
        panels
            .markets
            .iter()
            .enumerate()
            .map(|(index, site)| (index, site.texts))
            .filter(|(_, site)| match shown {
                Some(platform) => platform == site.platform,
                None => self.market(site.platform).is_some(),
            })
            .map(|(index, site)| {
                (
                    self.market(site.platform).is_some(),
                    self.render_logged_market(index, &site, cx),
                )
            })
            .collect()
    }

    /// A Platform's logged-in affiliate market: while its flag is on, its
    /// Connection, "Entrar na …", "Garimpar no mercado" and its stop; else
    /// what the flag does and why it is off.
    fn render_logged_market(
        &self,
        index: usize,
        site: &MarketTexts,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = look(cx).tokens;
        let platform = site.platform;
        let name = platform.name();
        let card = v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface);
        let title = format!("Garimpar {} da {name}", site.called_in());
        let Some(market) = self.market(platform) else {
            return card
                .child(div().font_medium().child(title))
                .child(div().text_sm().child(destination::text(
                    format!(
                        "Ligando \"{}\" em Configurações › Funcionalidades restritas, o Mascate lê \
                     {} da {name}, com o seu login, quando você clica: {}.",
                        site.flag.name, site.called, site.reads
                    ),
                    cx,
                )))
                .child(div().text_xs().text_color(t.text2).child(format!(
                    "Fica desligado porque: {} {}",
                    site.flag.reason, site.flag.risk
                )))
                .into_any_element();
        };
        let state = market.state();
        let browser = panels(cx)
            .and_then(|panels| panels.browser.name())
            .unwrap_or("navegador");
        let stopped = market.stopped();
        let can_open = state != PanelState::NoBrowser;
        let can_read = matches!(state, PanelState::Ready | PanelState::LoggedOut);
        let off = self.busy || stopped.is_some() || !can_read;
        let (label, ink) = match state {
            PanelState::NoBrowser => ("sem navegador", t.danger),
            PanelState::NeverLoggedIn => ("falta entrar", t.danger),
            PanelState::LoggedOut => ("entre de novo", t.danger),
            PanelState::Ready => ("conectado", t.success),
        };
        let has_categories = market
            .categories()
            .is_ok_and(|categories| !categories.is_empty());
        // The vitrine's card shows the same Platform's categories already.
        let vitrine_picks = self.shows_vitrine(cx)
            && self
                .vitrine
                .as_ref()
                .is_some_and(|vitrine| vitrine.platform() == platform);
        card.child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .items_center()
                .child(div().font_medium().child(title))
                .child(kit::tag(label, ink, cx))
                .child(kit::tag("Leitura ligada", t.danger, cx)),
        )
        .child(
            div()
                .text_xs()
                .text_color(t.text2)
                .child(market_state_text(site, state, browser)),
        )
        .children(stopped.map(|stopped| kit::error_notice(stopped_text(platform, stopped), cx)))
        .when(has_categories && !vitrine_picks && can_read, |card| {
            card.child(self.render_categories(market.as_ref(), "Todas", off, cx))
        })
        .when(has_categories && vitrine_picks && can_read, |card| {
            card.child(
                div()
                    .text_xs()
                    .text_color(t.text2)
                    .child("Lê a categoria escolhida acima, na vitrine."),
            )
        })
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .when(can_open, |row| {
                    row.child(
                        Button::new(("log-in-market", index))
                            .label(format!("Entrar na {name}"))
                            .icon(IconName::ExternalLink)
                            .outline()
                            .small()
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.log_in_market(platform, window, cx)
                            })),
                    )
                })
                .when(can_read, |row| {
                    row.child(
                        Button::new(("garimpar-market", index))
                            .label("Garimpar no mercado")
                            .primary()
                            .small()
                            .loading(self.busy)
                            .disabled(off)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.garimpar_market(platform, window, cx)
                            })),
                    )
                }),
        )
        .into_any_element()
    }

    /// The Hotmart vitrine: its categories and "Garimpar" while its flag is
    /// on, else what the flag does and why it is off.
    pub(super) fn render_vitrine(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.shows_vitrine(cx) {
            return None;
        }
        let t = look(cx).tokens;
        let card = v_flex()
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border(t.border_width)
            .border_color(t.frame)
            .bg(t.surface);
        let Some(source) = self.vitrine.clone() else {
            return Some(
                card.child(div().font_medium().child("Garimpar na vitrine da Hotmart"))
                    .child(div().text_sm().child(destination::text(format!(
                        "Ligando \"{}\" em Configurações › Funcionalidades restritas, o Mascate \
                         lê a vitrine pública da Hotmart quando você clica em Garimpar: nota, \
                         avaliações, quando o produto entrou, aulas, horas, certificado e o \
                         produtor, e dá a nota de cada um.",
                        HOTMART_CRAWLER.name
                    ), cx)))
                    .child(div().text_xs().text_color(t.text2).child(format!(
                        "Fica desligado porque: {} {}",
                        HOTMART_CRAWLER.reason, HOTMART_CRAWLER.risk
                    )))
                    .into_any_element(),
            );
        };
        let blocked = source.blocked_until().filter(|until| *until > Utc::now());
        let off = self.busy || blocked.is_some();
        Some(
            card.child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(div().font_medium().child("Garimpar na vitrine da Hotmart"))
                    .child(kit::tag("Crawler ligado", t.danger, cx)),
            )
            .child(div().text_xs().text_color(t.text2).child(
                "Lê a vitrine pública só quando você clica, devagar. Comissão e temperatura só o \
                 mercado de afiliação mostra.",
            ))
            .children(
                blocked.map(|until| kit::error_notice(crawlers::blocked_text(VITRINE, until), cx)),
            )
            .child(self.render_categories(source.as_ref(), "Mais vendidos", off, cx))
            .child(
                h_flex().child(
                    Button::new("garimpar")
                        .label("Garimpar")
                        .primary()
                        .small()
                        .loading(self.busy)
                        .disabled(off)
                        .on_click(cx.listener(|this, _, window, cx| this.garimpar(window, cx))),
                ),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use mascate_platform::{Build, Environment};

    use super::*;
    use crate::affiliate_panels::MarketSite;

    #[test]
    fn a_read_of_the_vitrine_says_what_it_found_and_what_stays_out() {
        let cooking = ProspectCategory {
            id: "culinaria-e-gastronomia".into(),
            name: "Culinária e gastronomia".into(),
        };
        let read = |found, added, dismissed| ProspectsRead {
            found,
            added,
            dismissed,
        };

        assert_eq!(
            read_text(&vitrine_read(), Some(&cooking), read(24, 5, 2)),
            "Li 24 produtos da vitrine em Culinária e gastronomia: 5 novos no garimpo. 2 que \
             você descartou continuam de fora."
        );
        assert_eq!(
            read_text(&vitrine_read(), None, read(1, 0, 0)),
            "Li 1 produto da vitrine nos mais vendidos: nenhum novo; os que já estavam foram \
             atualizados."
        );
        assert_eq!(
            read_text(&vitrine_read(), None, read(3, 1, 1)),
            "Li 3 produtos da vitrine nos mais vendidos: 1 novo no garimpo. 1 que você \
             descartou continua de fora."
        );
        assert_eq!(
            read_text(&vitrine_read(), Some(&cooking), read(0, 0, 0)),
            "A vitrine da Hotmart não mostrou nenhum produto em Culinária e gastronomia."
        );
    }

    fn texts(platform: AffiliatePlatform) -> MarketTexts {
        MarketSite::all(
            Build::Release,
            &(Box::new(|_: &str| None) as Environment),
            None,
        )
        .into_iter()
        .map(|site| site.texts)
        .find(|texts| texts.platform == platform)
        .unwrap()
    }

    #[test]
    fn a_read_of_a_market_names_the_market_and_where_it_looked() {
        let read = ProspectsRead {
            found: 12,
            added: 3,
            dismissed: 0,
        };
        let hotmart = market_read(&texts(AffiliatePlatform::Hotmart));
        let kiwify = market_read(&texts(AffiliatePlatform::Kiwify));
        assert_eq!(
            read_text(&hotmart, None, read),
            "Li 12 produtos do mercado de afiliação em todas as categorias: 3 novos no garimpo."
        );
        assert_eq!(
            read_text(&hotmart, None, ProspectsRead::default()),
            "O mercado de afiliação da Hotmart não mostrou nenhum produto em todas as categorias."
        );
        assert_eq!(
            read_text(&kiwify, None, read),
            "Li 12 produtos do marketplace na primeira página: 3 novos no garimpo."
        );
        assert_eq!(
            read_text(&kiwify, None, ProspectsRead::default()),
            "O marketplace da Kiwify não mostrou nenhum produto na primeira página."
        );
        assert_eq!(
            texts(AffiliatePlatform::Kiwify).called_in(),
            "no marketplace"
        );
        assert_eq!(texts(AffiliatePlatform::Eduzz).called_in(), "na Vitrine");
        let eduzz = market_read(&texts(AffiliatePlatform::Eduzz));
        assert_eq!(
            read_text(&eduzz, None, read),
            "Li 12 produtos da Vitrine na primeira página: 3 novos no garimpo."
        );
        assert_eq!(
            read_text(&eduzz, None, ProspectsRead::default()),
            "A Vitrine da Eduzz não mostrou nenhum produto na primeira página."
        );
        let monetizze = market_read(&texts(AffiliatePlatform::Monetizze));
        assert_eq!(
            texts(AffiliatePlatform::Monetizze).called_in(),
            "na Vitrine de afiliação"
        );
        assert_eq!(
            read_text(&monetizze, None, read),
            "Li 12 produtos da Vitrine de afiliação na primeira página: 3 novos no garimpo."
        );
        assert_eq!(
            read_text(&monetizze, None, ProspectsRead::default()),
            "A Vitrine de afiliação da Monetizze não mostrou nenhum produto na primeira página."
        );
    }

    #[test]
    fn each_market_says_why_it_stopped_and_what_the_owner_can_do_by_its_own_name() {
        let until = Utc::now() + chrono::TimeDelta::hours(24);
        for platform in MARKET_PLATFORMS {
            let name = platform.name();
            let stopped = |why| stopped_text(platform, MarketStopped { why, until });
            assert!(
                stopped(MarketStop::Login)
                    .contains(&format!("entrar de novo por Entrar na {name}"))
            );
            assert!(stopped(MarketStop::Check).contains("responda você mesmo"));
            assert!(stopped(MarketStop::Block).contains("o app não tenta contornar"));
            assert!(stopped(MarketStop::Block).contains(&crawlers::until_text(until)));
            assert!(
                market_failure(platform, &PlatformError::NotConnected)
                    .contains(&format!("Entrar na {name}"))
            );
            assert!(market_failure(platform, &PlatformError::Expired).contains("pediu login"));
            let site = texts(platform);
            assert!(market_state_text(&site, PanelState::Ready, "Chrome").contains(site.reads));
            assert!(market_state_text(&site, PanelState::Ready, "Chrome").contains(site.pages));
        }
    }

    #[test]
    fn where_to_look_names_every_market_the_app_reads() {
        assert!(where_to_look_text(&[]).starts_with("O Mascate ainda não lê os mercados"));
        assert!(
            where_to_look_text(&[AffiliatePlatform::Kiwify])
                .starts_with("O Mascate lê sozinho só o mercado da Kiwify, pelo cartão acima.")
        );
        assert!(
            where_to_look_text(&[AffiliatePlatform::Hotmart, AffiliatePlatform::Kiwify])
                .starts_with(
                    "O Mascate lê sozinho os mercados da Hotmart e da Kiwify, pelos cartões acima."
                )
        );
    }
}
