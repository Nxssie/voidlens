//! The pieces the support pages (Diagnóstico, Ajustes, Acerca de) are set from, in the register's
//! vocabulary from `theme.rs`: a display mark over prose, gold section rules, struck state chips.

use crate::{
    desktop::{self as theme, *},
    report::State,
};
use gpui::{prelude::*, *};

/// The page's mark and its standfirst, as the register's own head.
pub fn head(title: &'static str, aside: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_end()
        .justify_between()
        .gap(px(32.))
        .child(mark(title, 44., PLATINUM))
        .child(div().max_w(px(380.)).child(prose(aside)))
}

pub fn prose(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(19.))
        .text_color(rgb(PLATINUM_DIM))
        .child(text.into())
}

/// A small note under a control.
pub fn note(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_size(px(11.))
        .line_height(px(15.))
        .text_color(rgb(color))
        .child(text.into())
}

/// A numbered clause: a gold register heading over a rule, then its body.
pub fn section(index: &'static str, title: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .pt(px(16.))
        .border_t_1()
        .border_color(rgb(RULE))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(register(index, 9., PLATINUM_DEEP))
                .child(register(title, 9., GOLD)),
        )
}

/// One labelled setting: what it is and why on the left, its control on the right.
pub fn setting(
    label: &'static str,
    about: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(24.))
        .py(px(12.))
        .px(px(16.))
        .bg(rgb(PLATE))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .min_w_0()
                .flex_1()
                .child(register(label, 9., PLATINUM))
                .child(note(about, PLATINUM_DEEP)),
        )
        .child(div().flex_none().child(control))
}

/// A two-position switch struck as hallmarks: the live side on platinum.
pub fn switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let side = |text: &'static str, lit: bool| {
        div()
            .px(px(10.))
            .py(px(7.))
            .when(lit, |side| side.bg(rgb(PLATINUM)))
            .child(register(
                text,
                9.,
                if lit { TOUCHSTONE } else { PLATINUM_DEEP },
            ))
    };
    div()
        .id(id)
        .flex()
        .cursor_pointer()
        .border_1()
        .border_color(rgb(RULE_CONTROL))
        .bg(rgb(WELL))
        .child(side("NO", !on))
        .child(side("SÍ", on))
}

pub fn state_color(state: State) -> u32 {
    match state {
        State::Ready => PLATINUM,
        State::Idle => PLATINUM_DEEP,
        State::Off => RULE_CONTROL,
        State::Degraded => GOLD,
        State::Failed => OXBLOOD,
    }
}

/// A subsystem's state: a struck square in its colour and the word.
pub fn state_chip(state: State) -> Div {
    div()
        .flex()
        .flex_none()
        .w(px(118.))
        .items_center()
        .gap(px(8.))
        .child(div().flex_none().size(px(9.)).bg(rgb(state_color(state))))
        .child(theme::register(state.word(), 9., state_color(state)))
}
