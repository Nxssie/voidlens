//! Main window styling. In-game overlays retain their high-contrast palette.
pub use crate::theme::{DUCAT_MARK, PLATINUM_MARK, Rule, cartouche, glyph, ledger_word, rule_for};
use gpui::{prelude::*, *};
pub const TOUCHSTONE: u32 = 0x0b161f;
pub const PLATE: u32 = 0x10232d;
pub const RAISED: u32 = 0x1b3640;
pub const WELL: u32 = 0x071119;
pub const RULE: u32 = 0x29404a;
pub const RULE_CONTROL: u32 = 0x59737d;
pub const PLATINUM: u32 = 0xe5efee;
pub const PLATINUM_DIM: u32 = 0xb6cbd0;
pub const PLATINUM_DEEP: u32 = 0x96aeb7;
pub const GOLD: u32 = 0xe4c78c;
pub const GOLD_DIM: u32 = 0xb59c6c;
pub const OXBLOOD: u32 = 0xef9286;
pub const REGISTER: &str = "Cantarell";
pub const MARK: &str = REGISTER;

pub fn register(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(REGISTER)
        .text_size(px(size.max(10.)))
        .line_height(px(size.max(10.) + 3.))
        .text_color(rgb(color))
        .whitespace_nowrap()
        .child(text.into())
}
pub fn mark(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(MARK)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(size))
        .line_height(px(size * 1.14))
        .text_color(rgb(color))
        .child(text.into())
}
pub fn title(text: impl Into<SharedString>, size: f32) -> Div {
    div()
        .font_family("DejaVu Serif")
        .text_size(px(size))
        .line_height(px(size * 1.25))
        .text_color(rgb(GOLD))
        .child(text.into())
}
pub fn hallmark(text: impl Into<SharedString>, color: u32, ground: impl Into<Hsla>) -> Div {
    register(text, 10., color)
        .px(px(4.))
        .py(px(1.))
        .bg(ground.into())
}
pub fn stamp(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .px(px(10.))
        .py(px(10.))
        .bg(rgb(PLATE))
        .border_1()
        .border_color(rgb(RULE))
        .font_family(REGISTER)
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(PLATINUM))
        .whitespace_nowrap()
        .child(text.into())
        .hover(|style| {
            style
                .bg(rgb(GOLD))
                .border_color(rgb(GOLD))
                .text_color(rgb(TOUCHSTONE))
        })
}

/// The same orbital motif at title-bar and portrait scale.
pub fn orbit(size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let r = size / 2.;
            let at = |x: f32, y: f32| point(px(r + x * r), px(r + y * r));
            let mut path = PathBuilder::stroke(px(0.85));
            crate::theme::ellipse(&mut path, r, r, r * 0.81, r * 0.81, 0.);
            path.add_polygon(
                &[at(0., -0.98), at(0.98, 0.), at(0., 0.98), at(-0.98, 0.)],
                true,
            );
            for sign in [-1., 1.] {
                path.move_to(at(-1., sign * 0.46));
                path.curve_to(at(1., sign * 0.46), at(0., -sign * 0.67));
            }
            path.translate(bounds.origin);
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(GOLD));
            }
        },
    )
    .size(px(size))
    .flex_none()
}
