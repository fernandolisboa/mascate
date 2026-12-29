//! Finding a row in a long list (#260): what the owner types, accents and
//! case aside, and the situation they pick, such as "A despachar". Each
//! list says which situations its rows can be in.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Entity, Subscription, Window, div};
use mascate_kernel::folded_words;

use crate::appearance::look;
use crate::keyboard;
use crate::table::scaled;

/// A situation a row of a list can be in; a row can be in several.
pub trait Situation: Copy + PartialEq + 'static {
    /// Every one, in the order the filter shows them.
    const ALL: &'static [Self];

    /// How it reads over its rows: "A despachar".
    fn name(self) -> &'static str;
}

/// What a row is found by, ready to compare.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Findable(String);

impl Findable {
    /// A row found by any of `texts`.
    pub fn by<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        let words: Vec<String> = texts.into_iter().flat_map(folded_words).collect();
        Self(words.join(" "))
    }

    /// Whether every one of `words` is somewhere in the row, whole or not:
    /// "caf inox" finds "Moedor de café manual inox".
    fn has(&self, words: &[String]) -> bool {
        words.iter().all(|word| self.0.contains(word.as_str()))
    }
}

/// The rows a [`ListFilter`] leaves, and how many each situation would.
#[derive(Debug, PartialEq, Eq)]
pub struct Sifted<S> {
    /// Where the rows left are in the list.
    pub rows: Vec<usize>,
    /// How many the search finds, in any situation.
    found: usize,
    /// How many of those are in each situation.
    counts: Vec<(S, usize)>,
}

/// The rows among `among` that `words` find and that are in `situation`,
/// when one is picked.
fn sift<S: Situation>(
    words: &[String],
    situation: Option<S>,
    among: impl IntoIterator<Item = usize>,
    findable: &[Findable],
    is: impl Fn(usize, S) -> bool,
) -> Sifted<S> {
    let mut rows: Vec<usize> = among
        .into_iter()
        .filter(|row| findable.get(*row).is_none_or(|text| text.has(words)))
        .collect();
    let found = rows.len();
    let counts = S::ALL
        .iter()
        .map(|&situation| {
            let count = rows.iter().filter(|row| is(**row, situation)).count();
            (situation, count)
        })
        .collect();
    if let Some(situation) = situation {
        rows.retain(|row| is(*row, situation));
    }
    Sifted {
        rows,
        found,
        counts,
    }
}

/// The search and the situation picked over one list of the view `V`.
pub struct ListFilter<V, S> {
    typed: Entity<InputState>,
    /// The field was asked for and may be off screen.
    wanted: keyboard::Wanted,
    words: Vec<String>,
    situation: Option<S>,
    /// Where `V` keeps this filter.
    of: fn(&mut V) -> &mut Self,
    _typing: Subscription,
}

impl<V: 'static, S: Situation> ListFilter<V, S> {
    /// `hint` says what the search looks at.
    pub fn new(
        hint: &'static str,
        of: fn(&mut V) -> &mut Self,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let typed = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let typing = cx.subscribe(&typed, move |view, typed, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                of(view).words = folded_words(&typed.read(cx).value());
                cx.notify();
            }
        });
        Self {
            typed,
            wanted: keyboard::Wanted::default(),
            words: Vec::new(),
            situation: None,
            of,
            _typing: typing,
        }
    }

    /// Takes the keyboard to the search field.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<V>) {
        self.typed.update(cx, |typed, cx| typed.focus(window, cx));
        self.wanted.ask();
        cx.notify();
    }

    /// Shows every row in `situation`, whatever was typed before.
    pub fn show_only(&mut self, situation: S, window: &mut Window, cx: &mut Context<V>) {
        self.set(Some(situation), window, cx);
    }

    /// Shows every row `text` finds.
    pub fn search_for(&mut self, text: &str, window: &mut Window, cx: &mut Context<V>) {
        self.set(None, window, cx);
        self.words = folded_words(text);
        self.typed
            .update(cx, |typed, cx| typed.set_value(text.to_owned(), window, cx));
    }

    fn set(&mut self, situation: Option<S>, window: &mut Window, cx: &mut Context<V>) {
        self.situation = situation;
        self.words.clear();
        self.typed
            .update(cx, |typed, cx| typed.set_value("", window, cx));
        cx.notify();
    }

    /// The rows among `among` it leaves; `findable` and `is` answer for the
    /// row at each place of the list.
    pub fn sift(
        &self,
        among: impl IntoIterator<Item = usize>,
        findable: &[Findable],
        is: impl Fn(usize, S) -> bool,
    ) -> Sifted<S> {
        sift(&self.words, self.situation, among, findable, is)
    }

    /// The search field, and "Todos" and a chip for each situation with
    /// rows in it, each with how many the search finds there.
    pub fn bar(&self, sifted: &Sifted<S>, cx: &mut Context<V>) -> AnyElement {
        let t = look(cx).tokens;
        let of = self.of;
        let chip = |at: usize, name: &str, count: usize, value: Option<S>| {
            let button = Button::new(("situation", at))
                .label(format!("{name} ({count})"))
                .small();
            if self.situation == value {
                button.primary()
            } else {
                button.outline()
            }
            .on_click(cx.listener(move |view, _, _, cx| {
                of(view).situation = value;
                cx.notify();
            }))
        };
        let situations = sifted
            .counts
            .iter()
            .enumerate()
            .filter(|(_, (situation, count))| *count > 0 || self.situation == Some(*situation))
            .map(|(at, (situation, count))| {
                chip(at + 1, situation.name(), *count, Some(*situation))
            });
        h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(
                self.wanted.show(
                    div().w(scaled(280.)).child(
                        Input::new(&self.typed)
                            .small()
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).small().text_color(t.text2)),
                    ),
                ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(chip(0, "Todos", sifted.found, None))
                    .children(situations),
            )
            .into_any_element()
    }

    /// What a list says when the filter leaves none of its rows: `none`,
    /// such as "Nenhum pedido", and the way back to all of them.
    pub fn nothing_left(&self, none: &str, cx: &mut Context<V>) -> AnyElement {
        let t = look(cx).tokens;
        let of = self.of;
        h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .text_sm()
                    .text_color(t.text2)
                    .child(format!("{none} com essa busca e esse filtro.")),
            )
            .child(
                Button::new("clear-filter")
                    .label("Limpar")
                    .outline()
                    .small()
                    .on_click(
                        cx.listener(move |view, _, window, cx| of(view).set(None, window, cx)),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Light {
        On,
        Broken,
    }

    impl Situation for Light {
        const ALL: &'static [Self] = &[Light::On, Light::Broken];

        fn name(self) -> &'static str {
            match self {
                Light::On => "Acesas",
                Light::Broken => "Quebradas",
            }
        }
    }

    /// Lamps by name; the even ones are on and the first is broken too.
    fn lamps() -> Vec<Findable> {
        [
            ["Luminária de mesa", "SKU-001"],
            ["Luminária de chão", "SKU-002"],
            ["Abajur de mesa", "SKU-010"],
        ]
        .map(Findable::by)
        .to_vec()
    }

    fn is(lamp: usize, light: Light) -> bool {
        match light {
            Light::On => lamp.is_multiple_of(2),
            Light::Broken => lamp == 0,
        }
    }

    fn found(typed: &str, picked: Option<Light>) -> Sifted<Light> {
        sift(&folded_words(typed), picked, 0..3, &lamps(), is)
    }

    #[test]
    fn a_search_takes_accents_case_and_order_aside() {
        assert_eq!(found("luminaria", None).rows, [0, 1]);
        assert_eq!(found("MESA lumi", None).rows, [0]);
        assert_eq!(found("chao", None).rows, [1]);
        assert_eq!(found("ventilador", None).rows, [0; 0]);
    }

    #[test]
    fn a_code_is_found_whole_or_by_a_part_of_it() {
        assert_eq!(found("sku-002", None).rows, [1]);
        assert_eq!(found("01", None).rows, [0, 2]);
    }

    #[test]
    fn nothing_typed_and_nothing_picked_leaves_every_row() {
        assert_eq!(found("  ", None).rows, [0, 1, 2]);
    }

    #[test]
    fn each_situation_counts_the_rows_the_search_finds_whichever_is_picked() {
        let sifted = found("mesa", Some(Light::Broken));

        assert_eq!(sifted.rows, [0]);
        assert_eq!(sifted.found, 2);
        assert_eq!(sifted.counts, [(Light::On, 2), (Light::Broken, 1)]);
    }

    #[test]
    fn a_row_left_out_of_the_list_is_not_counted() {
        let sifted = sift(&[], None, [1, 2], &lamps(), is);

        assert_eq!(sifted.rows, [1, 2]);
        assert_eq!(sifted.counts, [(Light::On, 1), (Light::Broken, 0)]);
    }
}
