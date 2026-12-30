//! The stock buttons and fields, each brought into sight when the keyboard
//! reaches it (#270). Screens use these in place of gpui-kit's own; they look
//! and work the same.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{self, ButtonVariant, ButtonVariants};
use gpui_kit::component::input::{self, IndentInline, InputState, OutdentInline, TextareaState};
use gpui_kit::component::searchable_list::{SearchableListDelegate, SearchableListItem};
use gpui_kit::component::select::{self, SelectState};
use gpui_kit::component::{Disableable, Sizable, Size, checkbox, tab};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, ElementId, Entity, Focusable, Rems, SharedString, Window, div};

use crate::keyboard;

/// A stock control pressed by a click, which keeps its focus under its id.
#[derive(IntoElement)]
pub struct Pressed<C: RenderOnce + 'static> {
    id: ElementId,
    stock: C,
}

impl<C: RenderOnce + 'static> RenderOnce for Pressed<C> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // The state the control itself reads: it keeps no other way to its
        // focus.
        let focus = window
            .use_keyed_state(self.id, cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        keyboard::followed(focus, self.stock.render(window, cx))
    }
}

/// A stock control whose `state` holds its focus.
#[derive(IntoElement)]
pub struct Held<S: Focusable, C: RenderOnce + 'static> {
    state: Entity<S>,
    stock: C,
}

impl<S: Focusable, C: RenderOnce + 'static> RenderOnce for Held<S, C> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = self.state.focus_handle(cx);
        keyboard::followed(focus, self.stock.render(window, cx))
    }
}

/// The tabs of a screen, which keep a focus each.
#[derive(IntoElement)]
pub struct TabBar {
    id: ElementId,
    stock: tab::TabBar,
}

impl TabBar {
    /// `bar` as gpui-kit draws it, told apart by `id`.
    pub fn new(id: impl Into<ElementId>, bar: impl FnOnce(tab::TabBar) -> tab::TabBar) -> Self {
        let id = id.into();
        Self {
            stock: bar(tab::TabBar::new(id.clone())),
            id,
        }
    }
}

impl Sizable for TabBar {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.stock = self.stock.with_size(size);
        self
    }
}

impl RenderOnce for TabBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(self.id, cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let bar = div().track_focus(&focus).child(self.stock);
        keyboard::followed(focus, bar)
    }
}

impl<C: Sizable + RenderOnce> Sizable for Pressed<C> {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.stock = self.stock.with_size(size);
        self
    }
}

impl<C: Disableable + RenderOnce> Disableable for Pressed<C> {
    fn disabled(mut self, disabled: bool) -> Self {
        self.stock = self.stock.disabled(disabled);
        self
    }
}

impl<S: Focusable, C: Sizable + RenderOnce> Sizable for Held<S, C> {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.stock = self.stock.with_size(size);
        self
    }
}

pub type Button = Pressed<button::Button>;

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self {
            stock: button::Button::new(id.clone()),
            id,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.stock = self.stock.label(label);
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.stock = self.stock.icon(icon);
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.stock = self.stock.tooltip(tooltip);
        self
    }

    pub fn outline(mut self) -> Self {
        self.stock = self.stock.outline();
        self
    }

    /// Shows that what it asked for is under way.
    pub fn loading(mut self, loading: bool) -> Self {
        self.stock = self.stock.loading(loading);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.stock = self.stock.on_click(handler);
        self
    }
}

impl ButtonVariants for Button {
    fn with_variant(mut self, variant: ButtonVariant) -> Self {
        self.stock = self.stock.with_variant(variant);
        self
    }
}

pub type Checkbox = Pressed<checkbox::Checkbox>;

impl Checkbox {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self {
            stock: checkbox::Checkbox::new(id.clone()),
            id,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.stock = self.stock.label(label.into());
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.stock = self.stock.checked(checked);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.stock = self.stock.on_click(handler);
        self
    }
}

pub type Input = Held<InputState, input::Input>;

impl Input {
    pub fn new(state: &Entity<InputState>) -> Self {
        Self {
            state: state.clone(),
            stock: input::Input::new(state),
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.stock = self.stock.disabled(disabled);
        self
    }

    pub fn prefix(mut self, prefix: impl IntoElement) -> Self {
        self.stock = self.stock.prefix(prefix);
        self
    }

    /// Offers to empty it with one click.
    pub fn cleanable(mut self, cleanable: bool) -> Self {
        self.stock = self.stock.cleanable(cleanable);
        self
    }

    /// Offers to show a hidden value.
    pub fn mask_toggle(mut self) -> Self {
        self.stock = self.stock.mask_toggle();
        self
    }
}

/// A field Tab and Shift+Tab leave as they do every other one. gpui-kit's
/// own holds the keyboard: many lines write a tab, and a number goes from
/// itself back to itself, for being its own frame too.
#[derive(IntoElement)]
pub struct LeftByTab<C: RenderOnce + 'static> {
    id: ElementId,
    stock: C,
}

impl<C: RenderOnce> LeftByTab<C> {
    fn new<S: 'static>(state: &Entity<S>, stock: C) -> Self {
        Self {
            id: ("left-by-tab", state.entity_id()).into(),
            stock,
        }
    }
}

impl<C: Sizable + RenderOnce> Sizable for LeftByTab<C> {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.stock = self.stock.with_size(size);
        self
    }
}

impl<C: RenderOnce + 'static> RenderOnce for LeftByTab<C> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // No stop itself: only where to go back from.
        let before = window
            .use_keyed_state(self.id, cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let stock = self.stock.render(window, cx);
        div()
            .track_focus(&before)
            .capture_action(|_: &IndentInline, window, cx| {
                cx.stop_propagation();
                window.focus_next(cx);
            })
            .capture_action(move |_: &OutdentInline, window, cx| {
                cx.stop_propagation();
                before.focus(window, cx);
                window.focus_prev(cx);
            })
            .child(stock)
    }
}

pub type Textarea = Held<TextareaState, LeftByTab<input::Textarea>>;

impl Textarea {
    pub fn new(state: &Entity<TextareaState>) -> Self {
        Self {
            state: state.clone(),
            stock: LeftByTab::new(state, input::Textarea::new(state)),
        }
    }
}

pub type NumberInput = Held<InputState, LeftByTab<input::NumberInput>>;

impl NumberInput {
    pub fn new(state: &Entity<InputState>) -> Self {
        Self {
            state: state.clone(),
            stock: LeftByTab::new(state, input::NumberInput::new(state)),
        }
    }
}

pub type Select<D> = Held<SelectState<D>, select::Select<D>>;

impl<D> Select<D>
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    pub fn new(state: &Entity<SelectState<D>>) -> Self {
        Self {
            state: state.clone(),
            stock: select::Select::new(state),
        }
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.stock = self.stock.placeholder(text);
        self
    }

    pub fn search_placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.stock = self.stock.search_placeholder(text);
        self
    }

    /// Lets the closed control grow past `least` with what it shows.
    pub fn grows_from(mut self, least: Rems) -> Self {
        self.stock = self.stock.h_auto().min_h(least);
        self
    }

    /// What it says with nothing to pick from.
    pub fn empty<E: IntoElement + 'static>(
        mut self,
        say: impl Fn(&mut Window, &App) -> E + 'static,
    ) -> Self {
        self.stock = self.stock.empty(say);
        self
    }
}
