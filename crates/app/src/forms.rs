//! Form pieces the screens share: text fields, pickers of records and the
//! outcome of the last action.

use chrono::{Datelike as _, NaiveDate};
use gpui_kit::component::input::InputState;
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::SelectState;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Entity, SharedString, Window, div, rems};
use mascate_kernel::{Money, Percentage, RecordId};

use crate::controls::Select;
use crate::kit;
use crate::table::scaled;

/// One line of a picker of records.
#[derive(Clone)]
pub struct Choice {
    pub id: RecordId,
    pub title: SharedString,
    /// Set by [`refill`]: the list measures one line and gives them all its
    /// height, so one long title makes every line of the list tall.
    tall: bool,
}

/// Past this many characters a title may not fit one line of a picker, in the
/// narrowest window with the biggest text.
const ONE_LINE_CHARS: usize = 60;
/// A Platform's longest title, about 150 characters with the SKU, takes this
/// many lines with the biggest text.
const TITLE_LINES: usize = 3;
const LINE_REMS: f32 = 1.25;

impl Choice {
    pub fn new(id: RecordId, title: impl Into<SharedString>) -> Self {
        Self {
            id,
            title: title.into(),
            tall: false,
        }
    }

    fn is_long(&self) -> bool {
        self.title.chars().count() > ONE_LINE_CHARS
    }
}

/// `title` wrapped, inside a picker that keeps its own texts on one line.
fn wrapped(title: SharedString) -> Div {
    div()
        .whitespace_normal()
        .line_clamp(TITLE_LINES)
        .text_ellipsis()
        .child(title)
}

impl SearchableListItem for Choice {
    type Value = RecordId;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &RecordId {
        &self.id
    }

    fn display_title(&self) -> Option<AnyElement> {
        self.is_long()
            .then(|| wrapped(self.title.clone()).into_any_element())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        if !self.tall {
            return self.title.clone().into_any_element();
        }
        div()
            .h(rems(LINE_REMS * TITLE_LINES as f32))
            .line_height(rems(LINE_REMS))
            .flex()
            .flex_col()
            .justify_center()
            .child(wrapped(self.title.clone()))
            .into_any_element()
    }
}

pub type Picker = Entity<SelectState<SearchableVec<Choice>>>;

pub fn input<V: 'static>(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

pub fn picker<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Picker {
    cx.new(|cx| {
        SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx)
            .searchable(true)
    })
}

/// A picker of records, such as Products and listings, whose names are long:
/// closed, it grows to show the whole one picked.
pub fn record_select(picker: &Picker) -> Select<SearchableVec<Choice>> {
    Select::new(picker).grows_from(scaled(24.))
}

/// The room a [`record_select`] takes in a wrapping line: what is beside it
/// goes under it before a name is cut.
pub fn record_slot() -> Div {
    div()
        .flex_basis(scaled(640.))
        .flex_grow(1.)
        .min_w_0()
        .max_w(scaled(720.))
}

/// Puts `choices` in a picker, keeping what was picked if it is still there.
pub fn refill(picker: &Picker, mut choices: Vec<Choice>, window: &mut Window, cx: &mut App) {
    let tall = choices.iter().any(Choice::is_long);
    for choice in &mut choices {
        choice.tall = tall;
    }
    picker.update(cx, |select, cx| {
        let picked = select.selected_value().copied();
        select.set_items(SearchableVec::new(choices), window, cx);
        match picked {
            Some(picked) => select.set_selected_value(&picked, window, cx),
            None => select.set_selected_index(None, window, cx),
        }
    });
}

/// The outcome of the last action.
pub enum Outcome {
    Done(SharedString),
    Failed(SharedString),
}

pub fn notice(outcome: &Outcome, cx: &App) -> AnyElement {
    match outcome {
        Outcome::Done(text) => kit::success_notice(text.clone(), cx).into_any_element(),
        Outcome::Failed(text) => kit::error_notice(text.clone(), cx).into_any_element(),
    }
}

/// What a Sync did on one channel, under the channel's name, or why not.
pub(crate) type ChannelLine = (String, Result<String, String>);

/// What a Sync the owner ran did, channel by channel (#254), one line each,
/// in red when any of them failed. The same failure on the same channel
/// says so once.
pub(crate) fn channel_report(lines: Vec<ChannelLine>) -> Outcome {
    let failed = lines.iter().any(|(_, line)| line.is_err());
    let mut shown: Vec<String> = Vec::new();
    for (name, Ok(text) | Err(text)) in lines {
        let line = format!("{name}: {text}");
        if !shown.contains(&line) {
            shown.push(line);
        }
    }
    let text = shown.join("\n");
    if failed {
        Outcome::Failed(text.into())
    } else {
        Outcome::Done(text.into())
    }
}

/// "1 venda", "3 vendas".
pub(crate) fn count(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{count} {many}"),
    }
}

/// "14", "12,5": a rate as the owner types it.
pub fn percent_text(rate: Percentage) -> String {
    rate.percent().normalize().to_string().replace('.', ",")
}

/// A day as the owner types it: `01/10/2026`, `1/10/26` or `2026-10-01`.
pub fn parse_day(text: &str) -> Option<NaiveDate> {
    let text = text.trim();
    ["%d/%m/%Y", "%Y-%m-%d"]
        .iter()
        .find_map(|format| NaiveDate::parse_from_str(text, format).ok())
        .filter(|date| date.year() >= 2000)
        .or_else(|| NaiveDate::parse_from_str(text, "%d/%m/%y").ok())
}

/// "05/10/2026": a day as the owner types it back.
pub fn day_text(day: NaiveDate) -> String {
    day.format("%d/%m/%Y").to_string()
}

/// "20,00": an amount as the owner types it.
pub fn amount_text(amount: Money) -> String {
    format!("{:.2}", amount.rounded().amount()).replace('.', ",")
}

#[cfg(test)]
mod tests {
    use mascate_kernel::{IdGenerator as _, UuidV7Generator};

    use super::*;

    #[test]
    fn reads_days_as_brazilians_type_them() {
        let first_of_october = NaiveDate::from_ymd_opt(2026, 10, 1);
        assert_eq!(parse_day("01/10/2026"), first_of_october);
        assert_eq!(parse_day(" 1/10/2026 "), first_of_october);
        assert_eq!(parse_day("1/10/26"), first_of_october);
        assert_eq!(parse_day("2026-10-01"), first_of_october);
        assert_eq!(parse_day("31/02/2026"), None);
        assert_eq!(parse_day("10/2026"), None);
        assert_eq!(day_text(first_of_october.unwrap()), "01/10/2026");
    }

    #[test]
    fn a_picked_title_past_one_line_is_shown_wrapped() {
        let picked = |title: &str| Choice::new(UuidV7Generator.next_id(), title.to_owned());

        assert!(picked("CAF-001 · Café em grãos").display_title().is_none());
        assert!(
            picked(&"garrafa térmica ".repeat(8))
                .display_title()
                .is_some()
        );
    }
}
