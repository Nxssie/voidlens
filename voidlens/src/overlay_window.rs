#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
use x11rb::protocol::{
    shape::{ConnectionExt as _, SK, SO},
    xproto::{ClipOrdering, ConnectionExt as _},
};
use x11rb::{connection::Connection, protocol::xproto::AtomEnum};

fn click_through(rect: WindowRect) -> Result<(), Box<dyn std::error::Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let clients = conn.intern_atom(false, b"_NET_CLIENT_LIST")?.reply()?.atom;
    let pid = conn.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
    let wm_type = conn
        .intern_atom(false, b"_NET_WM_WINDOW_TYPE")?
        .reply()?
        .atom;
    let notification = conn
        .intern_atom(false, b"_NET_WM_WINDOW_TYPE_NOTIFICATION")?
        .reply()?
        .atom;
    let list = conn
        .get_property(false, root, clients, AtomEnum::WINDOW, 0, u32::MAX)?
        .reply()?;
    let id = list
        .value32()
        .ok_or("Sin lista de ventanas X11")?
        .find(|&id| {
            let Ok(kind) = conn.get_property(false, id, wm_type, AtomEnum::ATOM, 0, 1) else {
                return false;
            };
            if kind.reply().ok().and_then(|r| r.value32()?.next()) != Some(notification) {
                return false;
            }
            let Ok(cookie) = conn.get_property(false, id, pid, AtomEnum::CARDINAL, 0, 1) else {
                return false;
            };
            cookie.reply().ok().and_then(|r| r.value32()?.next()) == Some(std::process::id())
        })
        .ok_or("Falta la ventana del prototipo")?;
    let geometry = conn.get_geometry(id)?.reply()?;
    conn.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, id, 0, 0, &[])?
        .check()?;
    let input = conn.shape_get_rectangles(id, SK::INPUT)?.reply()?;
    if !input.rectangles.is_empty() {
        return Err("La ventana aún intercepta clics".into());
    }
    // KWin stacks managed notifications below an active fullscreen game.
    use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConfigureWindowAux, StackMode};
    conn.unmap_window(id)?.check()?;
    conn.change_window_attributes(id, &ChangeWindowAttributesAux::new().override_redirect(1))?
        .check()?;
    conn.configure_window(
        id,
        &ConfigureWindowAux::new()
            .x(rect.x)
            .y(rect.y)
            .stack_mode(StackMode::ABOVE),
    )?
    .check()?;
    conn.map_window(id)?.check()?;
    let pos = conn.translate_coordinates(id, root, 0, 0)?.reply()?;
    eprintln!("posición {},{}", pos.dst_x, pos.dst_y);
    eprintln!(
        "X11 {id:#x} · profundidad {} · región de entrada vacía",
        geometry.depth
    );
    Ok(())
}

use crate::{reward_ocr, watcher::Card};
use gpui::{prelude::*, *};
pub struct Overlay {
    cards: Vec<Card>,
    demo: bool,
}
impl Render for Overlay {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let best = self.cards.iter().filter_map(|c| c.price).max();
        let width = window.bounds().size.width / self.cards.len() as f32;
        let mut row = div().flex().size_full();
        for card in &self.cards {
            let high = best.is_some() && card.price == best;
            let accent = if high { 0xffcf72 } else { 0x9de3d5 };
            let label = if self.demo {
                "PRUEBA"
            } else if card.live {
                "EN LÍNEA"
            } else {
                "REFERENCIA"
            };
            row = row.child(
                div().w(width).px_1().child(
                    div()
                        .bg(rgba(0x0b141df4))
                        .border_t_2()
                        .border_color(rgb(accent))
                        .p_2()
                        .text_color(rgb(0xf2f5f8))
                        .child(div().text_sm().truncate().child(card.name.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_color(rgb(accent))
                                .child(div().text_xl().child(
                                    card.price.map_or_else(|| "—".into(), |p| format!("{p} pl")),
                                ))
                                .child(div().text_xs().child(if card.ducats == 0 {
                                    "— duc.".into()
                                } else {
                                    format!("{} duc.", card.ducats)
                                })),
                        )
                        .child(div().text_xs().text_color(rgb(0xa6b8c5)).child(label)),
                ),
            );
        }
        row
    }
}
fn placement(game: WindowRect, n: usize) -> WindowRect {
    WindowRect {
        x: game.x + reward_ocr::card_block_left(n, game.width, game.height).round() as i32,
        y: game.y + (game.height as f32 * reward_ocr::CARD_BLOCK_BOTTOM).ceil() as i32 + 8,
        width: reward_ocr::card_block_width(n, game.height).round() as u32,
        height: 104,
    }
}
pub fn show(
    cx: &mut App,
    game: WindowRect,
    cards: Vec<Card>,
    demo: bool,
    failed: impl FnOnce(&mut App) + 'static,
) -> anyhow::Result<WindowHandle<Overlay>> {
    let rect = placement(game, cards.len());
    let bounds = Bounds::new(
        point(px(rect.x as f32), px(rect.y as f32)),
        size(px(rect.width as f32), px(rect.height as f32)),
    );
    let handle = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_background: WindowBackgroundAppearance::Transparent,
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            is_resizable: false,
            ..Default::default()
        },
        |_, cx| cx.new(|_| Overlay { cards, demo }),
    )?;
    cx.spawn(async move |cx| {
        for _ in 0..50 {
            if handle.read_with(cx, |_, _| ()).is_err() {
                return;
            }
            if click_through(rect).is_ok() {
                return;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(10))
                .await;
        }
        eprintln!("No se pudo configurar la ventana de recompensas");
        let _ = handle.update(cx, |_, w, _| w.remove_window());
        let _ = cx.update(failed);
    })
    .detach();
    Ok(handle)
}
pub fn refresh(cx: &mut App, handle: WindowHandle<Overlay>, cards: Vec<Card>) -> bool {
    handle
        .update(cx, |view, _, cx| {
            view.cards = cards;
            cx.notify()
        })
        .is_ok()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn centered_on_second_monitor() {
        let r = placement(
            WindowRect {
                x: 1920,
                y: 0,
                width: 2560,
                height: 1440,
            },
            4,
        );
        assert!((r.x + r.width as i32 / 2 - 3200).abs() < 3);
        assert!(r.y > 706 && r.y < 720);
    }
}
