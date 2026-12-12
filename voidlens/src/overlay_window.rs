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

use crate::{
    reward_ocr,
    reward_set::{Glyph, SetSlot},
    watcher::Card,
};
use gpui::{prelude::*, *};
use std::sync::{Arc, LazyLock};

// The assay-slip palette of the Tauri overlay (app/src/index.css).
const TOUCHSTONE: u32 = 0x0b0c0e;
const PLATE: u32 = 0x131417;
const RAISED: u32 = 0x1a1c20;
const RULE: u32 = 0x2a2d33;
const PLATINUM: u32 = 0xe8ebef;
const PLATINUM_DIM: u32 = 0x9aa1ab;
const PLATINUM_DEEP: u32 = 0x868d97;
const GOLD: u32 = 0xd8b04a;
const GOLD_DIM: u32 = 0xa8863a;
const OXBLOOD: u32 = 0xdd6f60;
const REGISTER: &str = "DejaVu Sans Mono";

/// A reading below this may name the wrong item: it is never crowned and says so.
pub const UNCERTAIN: f32 = 0.8;
/// 180 px on a 1080p screen, as in the Tauri overlay.
const OVERLAY_HEIGHT: f32 = 180.0 / 1080.0;
/// The slip's rows need this much even on a 720p game.
const MIN_HEIGHT: u32 = 168;

fn png(bytes: &'static [u8]) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
}

// The game's own currency icons, bundled so the overlay never waits on the network for them.
static PLATINUM_MARK: LazyLock<Arc<Image>> =
    LazyLock::new(|| png(include_bytes!("../../../app/src/assets/platinum.png")));
static DUCAT_MARK: LazyLock<Arc<Image>> =
    LazyLock::new(|| png(include_bytes!("../../../app/src/assets/ducats.png")));

macro_rules! parts {
    ($($file:literal),* $(,)?) => {
        [$(($file, include_bytes!(concat!("../../../app/src/assets/parts/", $file)) as &'static [u8])),*]
    };
}
static PART_ART: LazyLock<Vec<(&'static str, Arc<Image>)>> = LazyLock::new(|| {
    parts![
        "GenericArchwingHarnessPrime.png",
        "GenericArchwingSystemsPrime.png",
        "GenericArchwingWingsPrime.png",
        "GenericGunPrimeBarrel.png",
        "GenericGunPrimeReceiver.png",
        "GenericGunPrimeStock.png",
        "GenericWarframePrimeChassis.png",
        "GenericWarframePrimeHelmet.png",
        "GenericWarframePrimeSystem.png",
        "GenericWeaponPrimeBlade.png",
        "GenericWeaponPrimeGuard.png",
        "GenericWeaponPrimeHilt.png",
    ]
    .into_iter()
    .map(|(file, bytes)| (file, png(bytes)))
    .collect()
});

fn part_art(file: &str) -> Option<Arc<Image>> {
    PART_ART
        .iter()
        .find(|(name, _)| *name == file)
        .map(|(_, image)| image.clone())
}

/// The card that wins a metal outright. A tie crowns nobody: four 15-ducat drops have no leader.
fn leader(values: impl IntoIterator<Item = Option<u32>>) -> Option<usize> {
    let values = values.into_iter().collect::<Vec<_>>();
    let (index, best) = values
        .iter()
        .enumerate()
        .filter_map(|(index, value)| value.filter(|v| *v > 0).map(|v| (index, v)))
        .max_by_key(|(_, value)| *value)?;
    let ties = values.iter().filter(|value| **value == Some(best)).count();
    (ties == 1).then_some(index)
}

pub struct Overlay {
    cards: Vec<Card>,
    demo: bool,
}
impl Render for Overlay {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let trusted = |card: &Card| card.confidence >= UNCERTAIN;
        let top_plat = leader(
            self.cards
                .iter()
                .map(|card| card.price.filter(|_| trusted(card))),
        );
        let top_ducat = leader(
            self.cards
                .iter()
                .map(|card| Some(card.ducats).filter(|_| trusted(card))),
        );
        div()
            .flex()
            .size_full()
            .gap(px(2.))
            .children(self.cards.iter().enumerate().map(|(index, card)| {
                slip(
                    card,
                    self.demo,
                    top_plat == Some(index),
                    top_ducat == Some(index),
                )
            }))
    }
}

fn register(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(REGISTER)
        .text_size(px(size))
        .line_height(px(size + 2.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .whitespace_nowrap()
        .child(text.into())
}

/// A struck mark: a chip with a dark lip along its top edge, as the Tauri hallmarks.
fn hallmark(text: impl Into<SharedString>, color: u32, ground: Hsla) -> Div {
    div()
        .flex_none()
        .px(px(5.))
        .pt(px(2.))
        .pb(px(3.))
        .bg(ground)
        .border_t_1()
        .border_color(rgba(0x0000006b))
        .child(register(text, 8., color))
}

fn slip(card: &Card, demo: bool, top_plat: bool, top_ducat: bool) -> Div {
    let uncertain = card.confidence < UNCERTAIN;
    let mut marks = div()
        .flex()
        .items_end()
        .gap(px(4.))
        .min_w_0()
        .overflow_hidden();
    if uncertain {
        marks = marks.child(hallmark(
            format!("DUDOSA · {} %", (card.confidence * 100.).round() as u32),
            OXBLOOD,
            rgba(0xdd6f602e).into(),
        ));
    }
    marks = match card.owned {
        Some(0) => marks.child(hallmark("NO LA TIENES", PLATINUM_DEEP, rgb(PLATE).into())),
        Some(copies) => marks.child(hallmark(
            format!("TIENES ×{copies}"),
            PLATINUM,
            rgb(RAISED).into(),
        )),
        None => marks,
    };
    if demo {
        marks = marks.child(hallmark("PRUEBA", PLATINUM_DIM, rgb(RAISED).into()));
    }
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .gap(px(5.))
        .px(px(10.))
        .py(px(8.))
        .bg(rgb(TOUCHSTONE))
        .border_1()
        .border_color(rgba(0xe8ebef29))
        .overflow_hidden()
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(15.))
                .max_h(px(30.))
                .overflow_hidden()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(PLATINUM))
                .child(card.name.to_uppercase()),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .pt(px(5.))
                .border_t_1()
                .border_color(rgb(RULE))
                .child(metal(
                    card.price,
                    if card.live || demo {
                        PLATINUM
                    } else {
                        PLATINUM_DIM
                    },
                    PLATINUM_MARK.clone(),
                    px(23.),
                    "PLATINO",
                    PLATINUM_DEEP,
                    top_plat.then_some(("MÁS PLATINO", PLATINUM)),
                ))
                .child(metal(
                    Some(card.ducats),
                    GOLD,
                    DUCAT_MARK.clone(),
                    px(18.),
                    "DUCADOS",
                    GOLD_DIM,
                    top_ducat.then_some(("MÁS DUCADOS", GOLD)),
                )),
        )
        .child(div().flex_grow())
        .child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(6.))
                .child(marks)
                .child(set_row(&card.set)),
        )
}

fn metal(
    value: Option<u32>,
    color: u32,
    mark: Arc<Image>,
    mark_width: Pixels,
    label: &'static str,
    label_color: u32,
    crown: Option<(&'static str, u32)>,
) -> Div {
    let (figure, color) = match value.filter(|value| *value > 0) {
        Some(value) => (value.to_string(), color),
        None => ("—".to_owned(), PLATINUM_DEEP),
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .text_size(px(28.))
                .line_height(px(27.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .child(figure),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(
                    img(mark)
                        .flex_none()
                        .w(mark_width)
                        .h(px(23.))
                        .object_fit(ObjectFit::Contain),
                )
                .child(register(label, 9., label_color)),
        )
        // The crown row is reserved either way, so the figures stay level across the cards.
        .child(
            div()
                .h(px(16.))
                .flex()
                .children(crown.map(|(text, ground)| {
                    div()
                        .px(px(5.))
                        .pt(px(2.))
                        .pb(px(3.))
                        .bg(rgb(ground))
                        .child(register(text, 8., TOUCHSTONE))
                })),
        )
}

/// The set behind the reward: solid is held, faint is not, and the tick marks this card's slot.
fn set_row(set: &[SetSlot]) -> Div {
    div()
        .flex_none()
        .flex()
        .items_end()
        .gap(px(2.))
        .children(set.iter().map(|slot| {
            let opacity = if slot.held > 0 { 1. } else { 0.4 };
            let glyph = match slot.glyph {
                Glyph::Art(file) => part_art(file).map(|art| {
                    img(art)
                        .size(px(20.))
                        .object_fit(ObjectFit::Contain)
                        .opacity(opacity)
                        .into_any_element()
                }),
                _ => None,
            }
            .unwrap_or_else(|| drawn_glyph(slot.glyph, opacity).into_any_element());
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .child(glyph)
                .child(
                    div()
                        .w(px(14.))
                        .h(px(2.))
                        .when(slot.this, |tick| tick.bg(rgb(PLATINUM))),
                )
        }))
}

/// The two shapes the game gives no art for, drawn as in the Tauri set row: a dog-eared sheet for
/// the blueprint and a plain lozenge for a part without bundled art.
fn drawn_glyph(glyph: Glyph, opacity: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = f32::from(bounds.size.width) / 24.;
            let at = |x: f32, y: f32| point(px(x * scale), px(y * scale));
            let color = Hsla::from(rgb(PLATINUM)).opacity(opacity);
            if glyph == Glyph::Blueprint {
                let mut sheet = PathBuilder::stroke(px(1.5));
                sheet.move_to(at(4., 1.));
                for (x, y) in [(15., 1.), (20., 6.), (20., 23.), (4., 23.), (4., 1.)] {
                    sheet.line_to(at(x, y));
                }
                sheet.move_to(at(15., 1.));
                sheet.line_to(at(15., 6.));
                sheet.line_to(at(20., 6.));
                sheet.translate(bounds.origin);
                if let Ok(path) = sheet.build() {
                    window.paint_path(path, color);
                }
                let mut square = PathBuilder::fill();
                square.add_polygon(&[at(7., 19.), at(7., 10.), at(15., 19.)], true);
                square.translate(bounds.origin);
                if let Ok(path) = square.build() {
                    window.paint_path(path, color);
                }
            } else {
                let mut lozenge = PathBuilder::fill();
                lozenge.add_polygon(
                    &[at(12., 2.), at(22., 12.), at(12., 22.), at(2., 12.)],
                    true,
                );
                lozenge.translate(bounds.origin);
                if let Ok(path) = lozenge.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size(px(20.))
}

fn placement(game: WindowRect, n: usize) -> WindowRect {
    WindowRect {
        x: game.x + reward_ocr::card_block_left(n, game.width, game.height).round() as i32,
        y: game.y + (game.height as f32 * reward_ocr::CARD_BLOCK_BOTTOM).ceil() as i32 + 8,
        width: reward_ocr::card_block_width(n, game.height).round() as u32,
        height: ((game.height as f32 * OVERLAY_HEIGHT).round() as u32).max(MIN_HEIGHT),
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
        assert_eq!(r.height, 240);
    }

    #[::core::prelude::v1::test]
    fn only_an_outright_winner_is_crowned() {
        assert_eq!(leader([Some(12), Some(40), None, Some(7)]), Some(1));
        assert_eq!(leader([Some(15), Some(15), Some(15)]), None);
        assert_eq!(leader([None, Some(0), None]), None);
        assert_eq!(leader([Some(45), Some(15), Some(45), Some(100)]), Some(3));
    }
}
