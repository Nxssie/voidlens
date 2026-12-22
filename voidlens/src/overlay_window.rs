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

/// The X11 class the reward overlay is looked up by: the kiosk overlay is the same kind of
/// window from the same process, and the two may be up at once.
const CLASS: &str = "voidlens-reward";

/// Make this process's popup of X11 class `class` click-through and lift it over the game.
pub(crate) fn click_through(
    rect: WindowRect,
    class: &[u8],
) -> Result<(), Box<dyn std::error::Error>> {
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
            let Ok(names) =
                conn.get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64)
            else {
                return false;
            };
            if !names
                .reply()
                .is_ok_and(|r| r.value.split(|&b| b == 0).any(|name| name == class))
            {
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
    // KWin can still place the window as it maps (under the pointer, say). An override-redirect
    // window is the client's to move, so put it back until it stays where it was asked to be.
    // The move may land a moment after the map, so watch for a few frames rather than once.
    let mut pos = conn.translate_coordinates(id, root, 0, 0)?.reply()?;
    for _ in 0..6 {
        if i32::from(pos.dst_x) != rect.x || i32::from(pos.dst_y) != rect.y {
            conn.configure_window(
                id,
                &ConfigureWindowAux::new()
                    .x(rect.x)
                    .y(rect.y)
                    .stack_mode(StackMode::ABOVE),
            )?
            .check()?;
        }
        std::thread::sleep(std::time::Duration::from_millis(16));
        pos = conn.translate_coordinates(id, root, 0, 0)?.reply()?;
    }
    log::info!(
        "overlay {}: pedido en {},{} ({}x{}), quedó en {},{} · X11 {id:#x}, profundidad {}",
        String::from_utf8_lossy(class),
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        pos.dst_x,
        pos.dst_y,
        geometry.depth
    );
    Ok(())
}

use crate::{
    reward_ocr,
    reward_set::{self, SetSlot},
    theme::{self, *},
    watcher::Card,
};
use gpui::{prelude::*, *};

use warframe_domain::MasteryMark;

/// A reading below this may name the wrong item: it is never crowned and says so.
pub const UNCERTAIN: f32 = 0.8;
/// 180 px on a 1080p screen, as in the Tauri overlay.
const OVERLAY_HEIGHT: f32 = 180.0 / 1080.0;
/// The slip's rows need this much even on a 720p game.
const MIN_HEIGHT: u32 = 168;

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

fn compact_cards(width: f32, count: usize) -> bool {
    width / (count.max(1) as f32) < 215.
}

pub struct Overlay {
    cards: Vec<Card>,
    demo: bool,
}
impl Render for Overlay {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let compact = compact_cards(f32::from(window.viewport_size().width), self.cards.len());
        let trusted = |card: &Card| card.confidence >= UNCERTAIN;
        let top_plat = leader(
            self.cards
                .iter()
                .map(|card| card.price.filter(|_| trusted(card))),
        );
        let top_ducat = leader(
            self.cards
                .iter()
                .map(|card| trusted(card).then_some(card.ducats)),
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
                    compact,
                )
            }))
    }
}

fn slip(card: &Card, demo: bool, top_plat: bool, top_ducat: bool, compact: bool) -> Div {
    let uncertain = card.confidence < UNCERTAIN;
    let p = palette();
    let mut marks = div()
        .flex()
        .items_center()
        .flex_wrap()
        .h(px(32.))
        .flex_none()
        .gap(px(2.))
        .min_w_0()
        .overflow_hidden();
    if uncertain {
        marks = marks.child(hallmark(
            trf!(
                "DUDOSA · {} %",
                "UNCERTAIN · {} %",
                (card.confidence * 100.).round() as u32
            ),
            p.oxblood,
            rgb(p.raised),
        ));
    }
    // A read we are unsure of may name the wrong item: it earns neither rule nor the mark's set.
    let mark = card.mastery.as_ref().filter(|_| !uncertain);
    let rule = mark.map_or(Rule::None, rule_for);
    let set = match mark {
        Some(MasteryMark::Unmastered { parts, .. }) if !parts.is_empty() => {
            reward_set::from_mark(parts)
        }
        _ => card.set.clone(),
    };
    // A mark replaces the ownership line, as in the Tauri slip: the set row already says how
    // much is held.
    marks = match (card.mastery.as_ref(), card.owned) {
        (Some(mark), _) => match ledger_word(mark) {
            Some(word) => {
                let (ink, ground) = match rule {
                    Rule::Double => (p.touchstone, rgb(p.platinum)),
                    Rule::Single => (p.platinum, rgb(p.raised)),
                    Rule::None => (p.platinum_deep, rgb(p.plate)),
                };
                marks.child(hallmark(word, ink, ground))
            }
            None => marks.child(register("—", 9., p.platinum_deep)),
        },
        (None, Some(0)) => marks.child(hallmark(
            tr!("NO LA TIENES", "YOU DON'T HAVE IT"),
            p.platinum_deep,
            rgb(p.plate),
        )),
        (None, Some(copies)) => marks.child(hallmark(
            trf!("TIENES ×{copies}", "YOU HAVE ×{copies}"),
            p.platinum,
            rgb(p.raised),
        )),
        (None, None) => marks,
    };
    if demo {
        marks = marks.child(hallmark(
            tr!("PRUEBA", "DEMO"),
            p.platinum_dim,
            rgb(p.raised),
        ));
    }
    let display_name = crate::names::item(&card.name);
    let style = current();
    let name = div()
        .font_family(if style == Theme::Orokin {
            "DejaVu Serif"
        } else {
            "Cantarell"
        })
        .text_size(px(if compact { 12. } else { 14. }))
        .line_height(px(if compact { 14. } else { 17. }))
        .h(px(if compact { 28. } else { 34. }))
        .flex_none()
        .overflow_hidden()
        .font_weight(if style == Theme::Orokin {
            FontWeight::NORMAL
        } else {
            FontWeight::BOLD
        })
        .when(style == Theme::Orokin, |title| {
            title.text_center().text_color(rgb(p.gold))
        })
        .child(if style == Theme::Tenno {
            display_name.to_uppercase()
        } else {
            display_name
        });
    let prices = div()
        .flex()
        .gap(px(4.))
        .flex_none()
        .child(metal(
            Currency::Platinum {
                live: card.live || demo,
            },
            card.price,
            top_plat,
            compact,
        ))
        .child(metal(
            Currency::Ducats,
            Some(card.ducats),
            top_ducat,
            compact,
        ));
    let progress = div()
        .flex()
        .items_center()
        .justify_between()
        .when(style == Theme::Orokin, |row| row.justify_center())
        .child(set_row(&set));
    // Reserve room for two status lines even when only one card has a warning.
    let body = panel(rule != Rule::None)
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .justify_between()
        .px(px(7.))
        .py(px(6.))
        .overflow_hidden()
        .when(rule != Rule::None, |x| {
            x.border_1().border_color(rgb(p.gold))
        })
        .when(rule == Rule::Double, |x| x.border_2())
        .when(style == Theme::Orokin, |x| x.text_center());
    let marks = marks.when(style == Theme::Orokin, |row| row.justify_center());
    match style {
        Theme::Orbiter => body.child(name).child(prices).child(marks).child(progress),
        Theme::Orokin => body.child(name).child(prices).child(progress).child(marks),
        Theme::Tenno => body.child(prices).child(name).child(marks).child(progress),
    }
}

enum Currency {
    Platinum { live: bool },
    Ducats,
}

/// Keep each currency in the same column even when a price is missing or tied.
fn metal(currency: Currency, value: Option<u32>, leader: bool, compact: bool) -> Div {
    let p = palette();
    let (icon, label, ink) = match currency {
        Currency::Platinum { live } => (
            PLATINUM_MARK.clone(),
            tr!("PLATINO", "PLATINUM"),
            if live { p.platinum } else { p.platinum_dim },
        ),
        Currency::Ducats => (DUCAT_MARK.clone(), tr!("DUCADOS", "DUCATS"), p.gold),
    };
    let text = value
        .filter(|n| *n > 0)
        .map_or_else(|| "—".into(), |n| n.to_string());
    let caption = if leader {
        trf!("MÁS {label}", "MOST {label}")
    } else {
        label.to_owned()
    };
    let size = if compact { 18. } else { 26. };
    let figure = div()
        .flex()
        .items_center()
        .gap(px(3.))
        .justify_center()
        .child(
            img(icon)
                .size(px(if compact { 15. } else { 20. }))
                .flex_none()
                .object_fit(ObjectFit::Contain),
        )
        .child(mark(text, size, ink));
    let caption = register(
        caption,
        if compact { 9. } else { 11. },
        if leader { p.touchstone } else { p.platinum_dim },
    )
    .py(px(2.))
    .text_center()
    .when(leader, |x| x.bg(rgb(ink)));
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .when(current() == Theme::Tenno, |x| x.flex_col_reverse())
        .child(figure)
        .child(caption)
}

/// The set behind the reward: solid is held, faint is not, and the tick marks this card's slot.
fn set_row(set: &[SetSlot]) -> Div {
    div()
        .flex_none()
        .flex()
        .items_end()
        .gap(px(2.))
        .children(set.iter().map(|slot| {
            // Solid is held, faint is not. A pair draws its second copy over the first; a third
            // overlapping shape stops reading as a quantity, so more say ×n.
            let copies = slot.uses.clamp(1, 2);
            let glyphs = div().flex().items_end().children((0..copies).map(|copy| {
                let opacity = if copy < slot.held { 1. } else { 0.4 };
                div()
                    .when(copy > 0, |d| d.ml(px(-12.)))
                    .child(theme::glyph(slot.glyph, 20., opacity))
            }));
            let glyphs = if slot.uses > 2 {
                glyphs.child(register(
                    format!("×{}", slot.uses),
                    8.,
                    palette().platinum_deep,
                ))
            } else {
                glyphs
            };
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .child(glyphs)
                .child(
                    div()
                        .w(px(14.))
                        .h(px(2.))
                        .when(slot.this, |tick| tick.bg(rgb(palette().platinum))),
                )
        }))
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
            app_id: Some(CLASS.into()),
            ..Default::default()
        },
        |_, cx| cx.new(|_| Overlay { cards, demo }),
    )?;
    cx.spawn(async move |cx| {
        for _ in 0..50 {
            if handle.read_with(cx, |_, _| ()).is_err() {
                return;
            }
            if click_through(rect, CLASS.as_bytes()).is_ok() {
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
    fn prices_use_the_space_per_reward_at_each_resolution() {
        for cards in 1..=4 {
            assert!(compact_cards(
                reward_ocr::card_block_width(cards, 720),
                cards
            ));
            assert!(!compact_cards(
                reward_ocr::card_block_width(cards, 1080),
                cards
            ));
        }
    }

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
