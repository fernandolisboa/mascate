//! Where the app can take the owner (#262). A text that names another
//! screen, such as "Configurações › Conexões" or "em Compras", links to it,
//! and a button for a next step goes to the same places.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ElementId, Global, HighlightStyle, InteractiveText, MouseButton, SharedString,
    StyledText, UnderlineStyle, Window, div, px,
};
use mascate_integrations::Connection;
use mascate_kernel::RecordId;

use crate::affiliate::AffiliateTab;
use crate::appearance::look;
use crate::connections::connection_name;
use crate::controls::Button;
use crate::keyboard::{self, TextStop};
use crate::parts::Place;
use crate::promotion_channels::PromotionTab;
use crate::settings::SettingsTab;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    Place(Place),
    Settings(SettingsTab),
    Affiliate(AffiliateTab),
    Promotion(PromotionTab),
    /// Settings › Conexões, with this one's card first.
    Connection(Connection),
    /// Pedidos on the one Order the Platform knows by this id.
    Order(SharedString),
    /// Perguntas with the answer to the one question the channel knows by
    /// this id open.
    Question(SharedString),
    /// Estoque on this Product.
    Product(RecordId),
}

impl Destination {
    /// The screen or tab it lands on, as the navigation names it.
    pub fn name(&self) -> &'static str {
        match *self {
            Destination::Place(place) => place.name(),
            Destination::Settings(tab) => tab.name(),
            Destination::Affiliate(tab) => tab.name(),
            Destination::Promotion(tab) => tab.name(),
            Destination::Connection(connection) => connection_name(connection),
            Destination::Order(_) => Place::Orders.name(),
            Destination::Question(_) => Place::Questions.name(),
            Destination::Product(_) => Place::Stock.name(),
        }
    }
}

type Go = Rc<dyn Fn(Destination, &mut Window, &mut App)>;

struct Navigator(Go);

impl Global for Navigator {}

/// The main window says how it gets to a [`Destination`].
pub fn install(go: impl Fn(Destination, &mut Window, &mut App) + 'static, cx: &mut App) {
    cx.set_global(Navigator(Rc::new(go)));
}

/// Takes the owner to `destination`, once the click that asked is over: the
/// screen it was made on may be the one to read again.
pub fn go(destination: Destination, window: &mut Window, cx: &mut App) {
    let Some(go) = cx
        .try_global::<Navigator>()
        .map(|navigator| navigator.0.clone())
    else {
        return;
    };
    window.defer(cx, move |window, cx| go(destination, window, cx));
}

/// The button for a next step somewhere else.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    destination: Destination,
) -> Button {
    Button::new(id)
        .label(label.into())
        .outline()
        .small()
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            go(destination.clone(), window, cx);
        })
}

/// `text`, with each screen it names linked.
#[track_caller]
pub fn text(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let text: SharedString = text.into();
    let found = mentions(&text);
    if found.is_empty() {
        return text.into_any_element();
    }
    let site = std::panic::Location::caller();
    let id = ElementId::Name(format!("go:{}:{}:{text}", site.file(), site.line()).into());
    let link = HighlightStyle {
        color: Some(look(cx).tokens.accent_text),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            ..UnderlineStyle::default()
        }),
        ..HighlightStyle::default()
    };
    let (ranges, destinations): (Vec<Range<usize>>, Vec<Destination>) = found.into_iter().unzip();
    let styled =
        StyledText::new(text).with_highlights(ranges.iter().map(|range| (range.clone(), link)));
    let layout = styled.layout().clone();
    // `InteractiveText` is here for the hand over a link. The box around it
    // takes the release by itself: a click that waits for the press to be
    // remembered is lost on a quick touchpad tap, and when two rows of a list
    // say the same thing and so share an element id.
    let hovered = InteractiveText::new("text", styled).on_click(ranges.clone(), |_, _, _| {});
    let stops = ranges
        .iter()
        .cloned()
        .zip(destinations.iter().cloned())
        .map(|(range, destination)| TextStop {
            range,
            press: Box::new(move |window, cx| go(destination.clone(), window, cx)),
        })
        .collect();
    div()
        .id(id)
        .child(keyboard::text_stops(hovered, layout.clone(), stops))
        .on_mouse_up(MouseButton::Left, move |event, window, cx| {
            let Ok(at) = layout.index_for_position(event.position) else {
                return;
            };
            if let Some(found) = ranges.iter().position(|range| range.contains(&at)) {
                cx.stop_propagation();
                go(destinations[found].clone(), window, cx);
            }
        })
        .into_any_element()
}

const SETTINGS: &str = "Configurações › ";
/// The words before a screen's name that send the owner there.
const SENDING: [&str; 5] = ["em ", "Em ", "no ", "na ", "tela "];

/// Each place `text` names, in order: where in it and where to.
pub fn mentions(text: &str) -> Vec<(Range<usize>, Destination)> {
    let mut found: Vec<(Range<usize>, Destination)> = Vec::new();
    for (start, _) in text.match_indices(SETTINGS) {
        let rest = &text[start + SETTINGS.len()..];
        let Some(tab) = SettingsTab::ALL
            .into_iter()
            .find(|tab| names(rest, tab.name()))
        else {
            continue;
        };
        let mut end = start + SETTINGS.len() + tab.name().len();
        let mut destination = Destination::Settings(tab);
        if let Some(under) = text[end..].strip_prefix(" › ") {
            if tab == SettingsTab::Connections {
                if let Some(connection) = Connection::ALL
                    .into_iter()
                    .find(|connection| names(under, connection_name(*connection)))
                {
                    end += " › ".len() + connection_name(connection).len();
                    destination = Destination::Connection(connection);
                }
            } else if let Some(heading) = tab.headings().find(|heading| names(under, heading)) {
                end += " › ".len() + heading.len();
            }
        }
        found.push((start..end, destination));
    }
    for word in SENDING {
        for (start, _) in text.match_indices(word) {
            if text[..start].ends_with(char::is_alphanumeric) {
                continue;
            }
            let at = start + word.len();
            let rest = &text[at..];
            let Some(place) = Place::every()
                .filter(|place| *place != Place::Settings)
                .find(|place| names(rest, place.name()))
            else {
                continue;
            };
            let mut end = at + place.name().len();
            let mut destination = Destination::Place(place);
            if let Some(under) = text[end..].strip_prefix(" › ")
                && let Some((named, tab)) = tab_of(place, under)
            {
                end += " › ".len() + named.len();
                destination = tab;
            }
            // "Produtos > Meus produtos" is a menu on a Platform's site.
            let elsewhere = text[end..].starts_with(" >");
            let taken = found.iter().any(|(range, _)| range.contains(&at));
            if !elsewhere && !taken {
                found.push((at..end, destination));
            }
        }
    }
    found.sort_by_key(|(range, _)| range.start);
    found
}

/// The tab of `place` that `under` starts by naming, or one of its headings,
/// and the name as written.
fn tab_of(place: Place, under: &str) -> Option<(&'static str, Destination)> {
    let written = |tab: &'static str, headings: &[&'static str]| {
        headings
            .iter()
            .copied()
            .chain([tab])
            .find(|name| names(under, name))
    };
    match place {
        Place::Affiliate => AffiliateTab::ALL.into_iter().find_map(|tab| {
            Some((
                written(tab.name(), tab.headings())?,
                Destination::Affiliate(tab),
            ))
        }),
        Place::Promotion => PromotionTab::ALL.into_iter().find_map(|tab| {
            Some((
                written(tab.name(), tab.headings())?,
                Destination::Promotion(tab),
            ))
        }),
        _ => None,
    }
}

/// Whether `text` starts with `name` as a whole word.
fn names(text: &str, name: &str) -> bool {
    text.strip_prefix(name)
        .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
}

#[cfg(test)]
mod tests {
    use mascate_affiliate::{RuleWarning, SHOPEE_PAID_SEARCH};
    use mascate_catalog::KeptOffers;
    use mascate_marketing::{ChannelKind, PostError};

    use super::*;
    use crate::affiliate_links::warning_text;
    use crate::found_offers::kept_text;
    use crate::offer_posts::post_failure;
    use crate::promotion_channels::kind_note;

    fn linked(text: &str) -> Vec<(&str, Destination)> {
        mentions(text)
            .into_iter()
            .map(|(range, destination)| (&text[range], destination))
            .collect()
    }

    #[test]
    fn a_settings_path_links_to_its_tab() {
        assert_eq!(
            linked("Cole a chave em Configurações › Conexões."),
            [(
                "Configurações › Conexões",
                Destination::Settings(SettingsTab::Connections)
            )]
        );
        assert_eq!(
            linked("Mude em Configurações › Vendas › Product Ads antes."),
            [(
                "Configurações › Vendas › Product Ads",
                Destination::Settings(SettingsTab::Selling)
            )]
        );
        assert_eq!(
            linked("Ligue em Configurações › Funcionalidades restritas, e volte."),
            [(
                "Configurações › Funcionalidades restritas",
                Destination::Settings(SettingsTab::Restricted)
            )]
        );
    }

    #[test]
    fn a_path_to_a_connection_links_to_its_card() {
        assert_eq!(
            linked("Cole o token em Configurações › Conexões › Telegram para conferir."),
            [(
                "Configurações › Conexões › Telegram",
                Destination::Connection(Connection::Telegram)
            )]
        );
    }

    #[test]
    fn a_screen_named_in_a_sentence_links_to_it() {
        assert_eq!(
            linked("Registre a compra em Compras e receba-a."),
            [("Compras", Destination::Place(Place::Purchases))]
        );
        assert_eq!(
            linked("Em Ofertas, registre uma oferta; o aviso fica na tela Hoje."),
            [
                ("Ofertas", Destination::Place(Place::Offers)),
                ("Hoje", Destination::Place(Place::Today)),
            ]
        );
        assert_eq!(
            linked("Abra no Passo a passo."),
            [("Passo a passo", Destination::Place(Place::GuidedFlow))]
        );
    }

    #[test]
    fn a_tab_or_a_section_of_one_links_to_the_tab() {
        assert_eq!(
            linked("Crie um em Divulgação › Canais e volte."),
            [(
                "Divulgação › Canais",
                Destination::Promotion(PromotionTab::Channels)
            )]
        );
        assert_eq!(
            linked("Use Encurtar num link em Afiliação › Links de afiliado."),
            [(
                "Afiliação › Links de afiliado",
                Destination::Affiliate(AffiliateTab::Links)
            )]
        );
        assert_eq!(
            linked("Lance o gasto em Divulgação › Gastos."),
            [(
                "Divulgação › Gastos",
                Destination::Promotion(PromotionTab::Spends)
            )]
        );
    }

    #[test]
    fn what_posts_and_spends_ask_for_links_to_its_tab() {
        let channels = Destination::Promotion(PromotionTab::Channels);
        for error in [
            PostError::NoChat,
            PostError::NoBoard,
            PostError::NoPostingTimes,
        ] {
            let said = post_failure(&error);
            assert_eq!(linked(&said), [("Divulgação › Canais", channels.clone())]);
        }
        assert_eq!(
            linked(kind_note(ChannelKind::PaidSocial)),
            [(
                "Divulgação › Gastos",
                Destination::Promotion(PromotionTab::Spends)
            )]
        );
    }

    #[test]
    fn what_links_and_kept_offers_point_at_links_to_it() {
        let warning = warning_text(&RuleWarning::Restricted(SHOPEE_PAID_SEARCH));
        assert_eq!(
            linked(&warning)[0],
            (
                "Configurações › Funcionalidades restritas",
                Destination::Settings(SettingsTab::Restricted)
            )
        );
        let kept = kept_text(&KeptOffers {
            added: 1,
            unchanged: 0,
            skipped: 0,
        });
        assert_eq!(
            linked(&kept),
            [("Oportunidades", Destination::Place(Place::Opportunities))]
        );
    }

    #[test]
    fn what_is_on_a_platform_s_own_site_stays_text() {
        assert_eq!(linked("fica em Produtos > Minhas afiliações."), []);
        assert_eq!(
            linked("Em Configurações › Informações da conta, copie o ID."),
            []
        );
        assert_eq!(linked("Sem Estoque, nada feito. Vendas em alta."), []);
        assert_eq!(linked("Os Pedidosx e o item Compras."), []);
    }
}
