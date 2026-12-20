//! The pieces the support pages (Diagnóstico, Ajustes, Acerca de) are set from, in the register's
//! vocabulary from `theme.rs`: a display mark over prose, gold section rules, struck state chips.

use crate::{
    desktop::{self as theme, *},
    report::State,
};
use gpui::{prelude::*, *};

/// The page's mark and its standfirst, as the register's own head. A narrow window keeps only
/// the mark, smaller and over the page.
pub fn head(width: f32, title: &'static str, aside: impl Into<SharedString>) -> Div {
    let narrow = compact(width);
    div()
        .flex()
        .when(narrow, |head| head.flex_col().items_start())
        .when(!narrow, |head| {
            head.flex_row().items_end().justify_between()
        })
        .gap(px(if narrow { 8. } else { 32. }))
        .child(mark(
            title,
            if narrow { 26. } else { 44. },
            palette().platinum,
        ))
        .when(!narrow, |head| {
            head.child(div().max_w(px(380.)).child(prose(aside)))
        })
}

pub fn prose(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(19.))
        .text_color(rgb(palette().platinum_dim))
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
        .border_color(rgb(palette().rule))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(register(index, 9., palette().platinum_deep))
                .child(register(title, 9., palette().gold)),
        )
}

/// One labelled setting: what it is and why on the left, its control on the right. A narrow
/// window stacks the control under its label.
pub fn setting(
    width: f32,
    label: &'static str,
    about: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    let narrow = compact(width);
    div()
        .flex()
        .when(narrow, |row| row.flex_col().items_start())
        .when(!narrow, |row| row.items_center().justify_between())
        .gap(px(if narrow { 10. } else { 24. }))
        .py(px(12.))
        .px(px(if narrow { 12. } else { 16. }))
        .bg(rgb(palette().plate))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .min_w_0()
                .when(!narrow, |column| column.flex_1())
                .child(register(label, 9., palette().platinum))
                .child(note(about, palette().platinum_deep)),
        )
        .child(
            div()
                .flex_none()
                .when(narrow, |cell| cell.w_full())
                .child(control),
        )
}

/// A two-position switch struck as hallmarks: the live side on platinum.
pub fn switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let side = |text: &'static str, lit: bool| {
        div()
            .px(px(10.))
            .py(px(7.))
            .when(lit, |side| side.bg(rgb(palette().platinum)))
            .child(register(
                text,
                9.,
                if lit {
                    palette().touchstone
                } else {
                    palette().platinum_deep
                },
            ))
    };
    div()
        .id(id)
        .flex()
        .cursor_pointer()
        .border_1()
        .border_color(rgb(palette().rule_control))
        .bg(rgb(palette().well))
        .child(side(tr!("NO", "NO"), !on))
        .child(side(tr!("SÍ", "YES"), on))
}

pub fn state_color(state: State) -> u32 {
    match state {
        State::Ready => palette().platinum,
        State::Idle => palette().platinum_deep,
        State::Off => palette().rule_control,
        State::Degraded => palette().gold,
        State::Failed => palette().oxblood,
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
