//! Main window styling.
pub use crate::theme::{DUCAT_MARK, PLATINUM_MARK, Rule, cartouche, glyph, ledger_word, rule_for};
pub use crate::theme::{Theme, apply, current, palette};
use gpui::{prelude::*, *};
use std::sync::{Arc, LazyLock};

/// Space taken by the navigation rail. Compact windows use a horizontal tab strip.
pub fn navigation_width(viewport: f32) -> f32 {
    if viewport >= 1300. {
        176.
    } else if viewport >= 1100. {
        144.
    } else {
        0.
    }
}

/// Below this window width the app lays out for a small window docked beside the game: tighter
/// margins, smaller titles, no introductory prose.
pub const COMPACT_WIDTH: f32 = 760.;

pub fn compact(viewport: f32) -> bool {
    viewport < COMPACT_WIDTH
}

/// The sheet's horizontal margin on each side of a page.
pub fn page_padding(viewport: f32) -> f32 {
    if compact(viewport) { 12. } else { 32. }
}

/// The width a page's content has: the window, less the navigation rail and both margins.
pub fn content_width(viewport: f32) -> f32 {
    (viewport - navigation_width(viewport) - 2. * page_padding(viewport)).max(300.)
}

/// Scroll a pane from the keyboard: Page Up/Down by most of its height, Home/End to its ends.
/// False when the key is none of those, so the caller can handle it otherwise.
pub fn key_scroll(handle: &ScrollHandle, key: &str) -> bool {
    let page = f32::from(handle.bounds().size.height) * 0.85;
    let max = f32::from(handle.max_offset().height).max(0.);
    // The offset runs from 0 at the top down to -max at the bottom.
    let top = -f32::from(handle.offset().y);
    let target = match key {
        "pagedown" => top + page,
        "pageup" => top - page,
        "home" => 0.,
        "end" => max,
        _ => return false,
    };
    let mut offset = handle.offset();
    offset.y = px(-target.clamp(0., max));
    handle.set_offset(offset);
    true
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

/// The size a register call asks for, as drawn. Small labels were written at 8–10 px for a
/// 1080p window; they read at 11–12 px everywhere, and larger text grows a step with them.
pub fn scaled(size: f32) -> f32 {
    if size < 12. {
        (size + 2.).max(11.)
    } else {
        size + 1.
    }
}

pub fn register(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    let size = scaled(size);
    div()
        .font_family(REGISTER)
        .text_size(px(size))
        .line_height(px(size + 4.))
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
    action_stamp(id, text, true)
}

pub fn action_stamp(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    enabled: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(12.))
        .py(px(8.))
        .bg(rgb(palette().plate))
        .border_1()
        .border_color(rgb(palette().rule_control))
        .font_family(REGISTER)
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(palette().platinum))
        .whitespace_nowrap()
        .child(text.into())
        .when(!enabled, |b| b.opacity(0.5).cursor_default())
        .when(enabled, |b| {
            b.cursor_pointer().hover(|style| {
                style
                    .bg(rgb(palette().raised))
                    .border_color(rgb(palette().gold))
            })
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
