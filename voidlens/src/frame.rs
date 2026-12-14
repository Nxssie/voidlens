//! The main window's own frame: a title strip in the app's register with move, minimise, maximise
//! and close, a hairline border with a soft shadow, and resize handles along the edges. The window
//! manager's decorations are asked off; without a compositor GPUI falls back to them, and then
//! this frame steps aside and only the content is drawn.

use crate::desktop::*;
use gpui::{prelude::*, *};

/// The band around the window that takes resize drags and holds the shadow.
const EDGE: f32 = 8.;
const STRIP: f32 = 34.;
const BUTTON: f32 = 46.;
/// Corner rounding while the window floats; a side tiled against the screen stays square.
const RADIUS: f32 = 10.;

pub struct Frame {
    title: SharedString,
    content: AnyView,
}

impl Frame {
    pub fn new(title: impl Into<SharedString>, content: impl Into<AnyView>) -> Self {
        Self {
            title: title.into(),
            content: content.into(),
        }
    }
}

/// Which edge or corner a point on the window falls on, if any. Corners take a wider square so
/// they are easy to grab.
fn resize_edge(pos: Point<Pixels>, edge: Pixels, size: Size<Pixels>) -> Option<ResizeEdge> {
    let corner = edge * 2.;
    let (left, right) = (pos.x < edge, pos.x > size.width - edge);
    let (top, bottom) = (pos.y < edge, pos.y > size.height - edge);
    let (near_left, near_right) = (pos.x < corner, pos.x > size.width - corner);
    let (near_top, near_bottom) = (pos.y < corner, pos.y > size.height - corner);
    Some(match () {
        _ if (top && near_left) || (left && near_top) => ResizeEdge::TopLeft,
        _ if (top && near_right) || (right && near_top) => ResizeEdge::TopRight,
        _ if (bottom && near_left) || (left && near_bottom) => ResizeEdge::BottomLeft,
        _ if (bottom && near_right) || (right && near_bottom) => ResizeEdge::BottomRight,
        _ if top => ResizeEdge::Top,
        _ if bottom => ResizeEdge::Bottom,
        _ if left => ResizeEdge::Left,
        _ if right => ResizeEdge::Right,
        _ => return None,
    })
}

fn cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

#[derive(Clone, Copy)]
enum Control {
    Minimize,
    Zoom,
    Close,
}

/// The three window controls, drawn as strokes in the register's colours rather than icons.
fn control(kind: Control, zoomed: bool, corner: Pixels) -> impl IntoElement {
    let glyph = match kind {
        Control::Minimize => div().w(px(10.)).h(px(1.)).bg(rgb(palette().platinum_dim)),
        Control::Zoom if zoomed => div()
            .size(px(9.))
            .border_1()
            .border_color(rgb(palette().platinum_dim))
            .shadow(vec![BoxShadow {
                color: rgb(palette().platinum_dim).into(),
                blur_radius: px(0.),
                spread_radius: px(0.),
                offset: point(px(2.), px(-2.)),
            }]),
        Control::Zoom => div()
            .size(px(10.))
            .border_1()
            .border_color(rgb(palette().platinum_dim)),
        Control::Close => div()
            .text_size(px(15.))
            .line_height(px(15.))
            .font_family(REGISTER)
            .text_color(rgb(palette().platinum_dim))
            .child("×"),
    };
    let id = match kind {
        Control::Minimize => "frame-minimize",
        Control::Zoom => "frame-zoom",
        Control::Close => "frame-close",
    };
    div()
        .id(id)
        .w(px(BUTTON))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorStyle::Arrow)
        // The close button sits in the rounded corner, so its hover fill follows it.
        .when(matches!(kind, Control::Close), |div| div.rounded_tr(corner))
        .hover(move |style| match kind {
            Control::Close => style.bg(rgb(palette().oxblood)),
            _ => style.bg(rgb(palette().raised)),
        })
        // The strip under the buttons starts a move on press; a control keeps its own press.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, _| match kind {
            Control::Minimize => window.minimize_window(),
            Control::Zoom => window.zoom_window(),
            Control::Close => window.remove_window(),
        })
        .child(glyph)
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Decorations::Client { tiling } = window.window_decorations() else {
            return div().id("frame").size_full().child(self.content.clone());
        };
        let edge = px(EDGE);
        let floating = !tiling.is_tiled();
        window.set_client_inset(if floating { edge } else { px(0.) });
        let zoomed = window.is_maximized();
        let round = |square: bool| {
            if square || !floating {
                px(0.)
            } else {
                px(RADIUS)
            }
        };
        let (top_left, top_right) = (
            round(tiling.top || tiling.left),
            round(tiling.top || tiling.right),
        );
        let (bottom_left, bottom_right) = (
            round(tiling.bottom || tiling.left),
            round(tiling.bottom || tiling.right),
        );

        let strip = div()
            .id("frame-strip")
            .h(px(STRIP))
            .flex_none()
            .flex()
            .items_center()
            .bg(rgb(palette().touchstone))
            .rounded_tl(top_left)
            .rounded_tr(top_right)
            .border_b_1()
            .border_color(rgb(palette().rule))
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                if event.click_count == 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            .on_mouse_down(MouseButton::Right, |event, window, _| {
                window.show_window_menu(event.position);
            })
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pl(px(16.))
                    .child(orbit(23.))
                    .child(title(self.title.to_uppercase(), 14.)),
            )
            .child(control(Control::Minimize, zoomed, top_right))
            .child(control(Control::Zoom, zoomed, top_right))
            .child(control(Control::Close, zoomed, top_right));

        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(palette().touchstone))
            .rounded_tl(top_left)
            .rounded_tr(top_right)
            .rounded_bl(bottom_left)
            .rounded_br(bottom_right)
            .cursor(CursorStyle::Arrow)
            // Inside the frame the pointer belongs to the content, not to the resize band.
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .when(!tiling.top, |div| div.border_t_1())
            .when(!tiling.bottom, |div| div.border_b_1())
            .when(!tiling.left, |div| div.border_l_1())
            .when(!tiling.right, |div| div.border_r_1())
            .border_color(rgb(palette().rule_control))
            .when(floating, |div| {
                div.shadow(vec![BoxShadow {
                    color: hsla(0., 0., 0., 0.45),
                    blur_radius: edge / 2.,
                    spread_radius: px(0.),
                    offset: point(px(0.), px(0.)),
                }])
            })
            .child(strip)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    // Clipping is square, so the content stops short of the rounded bottom
                    // corners and the body's own fill draws them.
                    .mb(bottom_left.max(bottom_right))
                    .child(self.content.clone()),
            );

        div()
            .id("frame")
            .size_full()
            .bg(transparent_black())
            .when(!tiling.top, |div| div.pt(edge))
            .when(!tiling.bottom, |div| div.pb(edge))
            .when(!tiling.left, |div| div.pl(edge))
            .when(!tiling.right, |div| div.pr(edge))
            .child(
                canvas(
                    |_, window, _| {
                        window.insert_hitbox(
                            Bounds::new(point(px(0.), px(0.)), window.viewport_size()),
                            HitboxBehavior::Normal,
                        )
                    },
                    move |_, hitbox, window, _| {
                        if !floating {
                            return;
                        }
                        let mouse = window.mouse_position();
                        if let Some(side) = resize_edge(mouse, edge, window.viewport_size()) {
                            window.set_cursor_style(cursor(side), &hitbox);
                        }
                    },
                )
                .size_full()
                .absolute()
                .top_0()
                .left_0(),
            )
            .on_mouse_move(|_, window, _| window.refresh())
            .on_mouse_down(MouseButton::Left, move |event, window, _| {
                if !floating {
                    return;
                }
                if let Some(side) = resize_edge(event.position, edge, window.viewport_size()) {
                    window.start_window_resize(side);
                }
            })
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn edges_and_wide_corners_pick_the_right_resize() {
        let size = size(px(1000.), px(600.));
        let edge = px(EDGE);
        let at = |x: f32, y: f32| resize_edge(point(px(x), px(y)), edge, size);
        assert_eq!(at(500., 300.), None);
        assert_eq!(at(500., 2.), Some(ResizeEdge::Top));
        assert_eq!(at(998., 300.), Some(ResizeEdge::Right));
        assert_eq!(at(500., 598.), Some(ResizeEdge::Bottom));
        assert_eq!(at(2., 300.), Some(ResizeEdge::Left));
        // A corner reaches twice as far along each side.
        assert_eq!(at(12., 2.), Some(ResizeEdge::TopLeft));
        assert_eq!(at(998., 12.), Some(ResizeEdge::TopRight));
        assert_eq!(at(2., 590.), Some(ResizeEdge::BottomLeft));
        assert_eq!(at(990., 598.), Some(ResizeEdge::BottomRight));
    }
}
