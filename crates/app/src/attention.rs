//! What the areas of Hoje share (#260): each says how much waits for the
//! owner, shows the first few and leads to the rest.

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, div};

use crate::appearance::look;
use crate::controls::Button;
use crate::kit;

/// How many of its rows an area shows before the owner asks for the rest.
pub const SHOWN: usize = 3;

/// "2 atrasados · 1 devolução": each count above zero, as the pair of
/// words says it for one and for more.
pub fn counted<'a>(counts: impl IntoIterator<Item = (usize, [&'a str; 2])>) -> String {
    let parts: Vec<String> = counts
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, [one, more])| format!("{count} {}", if count == 1 { one } else { more }))
        .collect();
    parts.join(" · ")
}

/// The heading of an area, with how much waits there beside it and what
/// leads to all of it at the end.
pub fn heading(
    title: &'static str,
    summary: String,
    action: Option<Button>,
    cx: &App,
) -> impl IntoElement {
    let t = look(cx).tokens;
    h_flex()
        .gap_2()
        .items_center()
        .justify_between()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .gap_x_3()
                .items_baseline()
                .child(kit::section_heading(title))
                .when(!summary.is_empty(), |heading| {
                    heading.child(div().text_sm().text_color(t.text2).child(summary))
                }),
        )
        .children(action)
}

/// The rows of an area whose rest is on no other screen: the first ones,
/// or all of them once the owner asks.
#[derive(Default)]
pub struct Fold {
    open: bool,
}

impl Fold {
    pub fn shown(&self, rows: usize) -> usize {
        if self.open { rows } else { rows.min(SHOWN) }
    }

    /// "Mostrar mais 4" or "Mostrar menos", when there are more `rows` than
    /// fit; `of` is where the view keeps this fold.
    pub fn button<V: 'static>(
        &self,
        id: impl Into<ElementId>,
        rows: usize,
        of: fn(&mut V) -> &mut Self,
        cx: &mut Context<V>,
    ) -> Option<AnyElement> {
        let label = self.label(rows)?;
        Some(
            h_flex()
                .child(
                    Button::new(id)
                        .label(label)
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let fold = of(view);
                            fold.open = !fold.open;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    fn label(&self, rows: usize) -> Option<String> {
        let more = rows.checked_sub(SHOWN).filter(|more| *more > 0)?;
        Some(if self.open {
            "Mostrar menos".into()
        } else {
            format!("Mostrar mais {more}")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_says_each_count_above_zero_in_the_singular_or_the_plural() {
        let late = ["atrasado", "atrasados"];
        let back = ["devolução", "devoluções"];

        assert_eq!(counted([(2, late), (1, back)]), "2 atrasados · 1 devolução");
        assert_eq!(counted([(0, late), (3, back)]), "3 devoluções");
        assert_eq!(counted([(0, late), (0, back)]), "");
    }

    #[test]
    fn a_fold_shows_the_first_rows_and_all_of_them_once_open() {
        let mut fold = Fold::default();
        assert_eq!((fold.shown(3), fold.label(3)), (3, None));
        assert_eq!(
            (fold.shown(7), fold.label(7)),
            (3, Some("Mostrar mais 4".into()))
        );

        fold.open = true;
        assert_eq!(
            (fold.shown(7), fold.label(7)),
            (7, Some("Mostrar menos".into()))
        );
        // Solved down to what fits, it has nothing left to fold.
        assert_eq!((fold.shown(2), fold.label(2)), (2, None));
    }
}
