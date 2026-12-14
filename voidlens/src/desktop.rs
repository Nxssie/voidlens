//! Main window styling. In-game overlays retain their high-contrast palette.
pub use crate::settings::Theme;
pub use crate::theme::{DUCAT_MARK, PLATINUM_MARK, Rule, cartouche, glyph, ledger_word, rule_for};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    sync::{Arc, LazyLock},
};

// GPUI renders every desktop view on the app thread. Only the choice is mutable,
// so drawing a row never needs to take the backend lock.
thread_local! { static ACTIVE:Cell<Theme>=Cell::default(); }
pub fn apply(choice: Theme) {
    ACTIVE.set(choice)
}
pub fn current() -> Theme {
    ACTIVE.get()
}

pub struct Palette {
    pub touchstone: u32,
    pub plate: u32,
    pub raised: u32,
    pub well: u32,
    pub rule: u32,
    pub rule_control: u32,
    pub platinum: u32,
    pub platinum_dim: u32,
    pub platinum_deep: u32,
    pub gold: u32,
    pub gold_dim: u32,
    pub oxblood: u32,
}
pub fn palette() -> &'static Palette {
    match current() {
        Theme::Orbiter => &Palette {
            touchstone: 0x091520,
            plate: 0x10232d,
            raised: 0x1b3640,
            well: 0x071119,
            rule: 0x304551,
            rule_control: 0x68848b,
            platinum: 0xf5f2e6,
            platinum_dim: 0xc7d4da,
            platinum_deep: 0xa9bec8,
            gold: 0xf2d48e,
            gold_dim: 0xb59c6c,
            oxblood: 0xef9286,
        },
        Theme::Orokin => &Palette {
            touchstone: 0x080b16,
            plate: 0x121725,
            raised: 0x23293b,
            well: 0x060914,
            rule: 0x393746,
            rule_control: 0x887857,
            platinum: 0xf8efdf,
            platinum_dim: 0xdccfb7,
            platinum_deep: 0xb5afaa,
            gold: 0xf3d494,
            gold_dim: 0xc4a56a,
            oxblood: 0xf09c8f,
        },
        Theme::Tenno => &Palette {
            touchstone: 0xe8e7df,
            plate: 0xdedfd7,
            raised: 0xc8cfc9,
            well: 0xf5f4ed,
            rule: 0xb5bcb4,
            rule_control: 0x637471,
            platinum: 0x162426,
            platinum_dim: 0x30413e,
            platinum_deep: 0x475853,
            gold: 0xa8321c,
            gold_dim: 0x923620,
            oxblood: 0x94251c,
        },
    }
}

pub fn backdrop() -> Div {
    static ORBITER: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Jpeg,
            include_bytes!("../assets/orbiter.jpeg").to_vec(),
        ))
    });
    static OROKIN: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Jpeg,
            include_bytes!("../assets/orokin.jpeg").to_vec(),
        ))
    });
    let layer = div().absolute().inset_0().overflow_hidden();
    let (image, start, end) = match current() {
        Theme::Orbiter => (&ORBITER, 0x04101afa, 0x04101a85),
        Theme::Orokin => (&OROKIN, 0x070b16ae, 0x070b16de),
        Theme::Tenno => return layer,
    };
    layer
        .child(
            img(Arc::clone(image))
                .size_full()
                .object_fit(ObjectFit::Cover),
        )
        .child(div().absolute().inset_0().bg(linear_gradient(
            90.,
            linear_color_stop(rgba(start), 0.),
            linear_color_stop(rgba(end), 1.),
        )))
}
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
        .font_family(if current() == Theme::Orokin {
            "DejaVu Serif"
        } else {
            MARK
        })
        .font_weight(if current() == Theme::Tenno {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        })
        .text_size(px(size))
        .line_height(px(size * 1.25))
        .text_color(rgb(palette().gold))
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
        .bg(rgb(palette().plate))
        .border_1()
        .border_color(rgb(palette().rule))
        .font_family(REGISTER)
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(palette().platinum))
        .whitespace_nowrap()
        .child(text.into())
        .hover(|style| {
            style
                .bg(rgb(palette().gold))
                .border_color(rgb(palette().gold))
                .text_color(rgb(palette().touchstone))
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
                window.paint_path(path, rgb(palette().gold));
            }
        },
    )
    .size(px(size))
    .flex_none()
}
