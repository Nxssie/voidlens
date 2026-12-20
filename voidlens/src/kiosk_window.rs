//! The Ducat Kiosk overlay window: a transparent, click-through popup over the whole game window
//! with a platinum chip on every priced grid tile, one per basket row and the basket's total.
//!
//! The port of the Tauri `KioskOverlay.tsx` (styles `.kiosk*` in `app/src/App.css`). Warframe
//! scales its HUD with window height and centres it horizontally, so every position is a design
//! pixel of the 1920x1080 calibration (`kiosk_geometry`) times one design pixel's actual size,
//! `s = height / 1080`, and horizontal positions hang off the window's centre.

use crate::{
    kiosk::Event,
    kiosk_geometry,
    kiosk_view::{CellChip, KioskView, MasteryStatus},
    overlay_window::{self, WindowRect},
    theme::{MARK, PLATINUM_MARK, Theme, current, palette},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};
use warframe_domain::KioskMastery;

/// The X11 class the click-through setup looks the window up by.
const CLASS: &str = "voidlens-kiosk";

/// The grid pane's clip edges in design pixels (193 and 983, measured on a live frame): a row
/// sliding out of the pane slides out of the overlay too, instead of painting over the header.
const PANE_TOP: f32 = 193.0;
const PANE_BOTTOM: f32 = 983.0;
/// Digits' baseline sits ~3 design px above a line-height-1 box's bottom edge.
const PAIR_DESCENT: f32 = 3.0;
/// Where the no-live-inventory note sits, in absolute design pixels of the calibration.
const NOTE_LEFT: f32 = 150.0;
const NOTE_TOP: f32 = 154.0;
/// The platinum icon's aspect ratio (163x160), so its box is right before the image decodes.
const MARK_RATIO: f32 = 163.0 / 160.0;
/// A single torn frame or one mid-animation look is not blindness: the chips fade only after
/// this many consecutive unreadable looks, so isolated misses cost nothing and a dialog over
/// the pane still fades them within a few ticks.
const NULL_STREAK_TO_FADE: u32 = 3;

/// What the window draws and where the grid currently sits; the UI-thread half of the Tauri
/// frontend's session, offset and fade bookkeeping, kept free of GPUI so it can be tested.
#[derive(Default)]
pub struct Chips {
    view: Option<KioskView>,
    /// The grid's scroll offset in design pixels: the last settled read's, plus every streamed
    /// delta since.
    offset: i32,
    faded: bool,
    null_streak: u32,
}

impl Chips {
    /// A settled read. Its offset is authoritative: the poller measures and publishes on one
    /// thread, so no delta can have landed between the read and this view. A read from another
    /// visit starts that visit over.
    pub fn adopt(&mut self, view: KioskView) {
        if self.session() != Some(view.session) {
            *self = Self::default();
        }
        self.offset = view.scroll_dy;
        self.faded = false;
        self.null_streak = 0;
        self.view = Some(view);
    }

    /// A look between reads. A measured delta moves the chips with the grid; an unreadable one
    /// fades them once enough land in a row, until the next settled read re-anchors.
    pub fn scroll(&mut self, session: u64, delta: Option<i32>) {
        if self.session() != Some(session) {
            return;
        }
        match delta {
            Some(delta) => {
                self.null_streak = 0;
                self.offset = self.offset.saturating_add(delta);
            }
            None => {
                self.null_streak += 1;
                if self.null_streak >= NULL_STREAK_TO_FADE {
                    self.faded = true;
                }
            }
        }
    }

    pub fn session(&self) -> Option<u64> {
        self.view.as_ref().map(|view| view.session)
    }
}

/// A grid chip's top-right corner in window pixels at grid offset `offset` (design px), or
/// `None` for a slot outside the grid. The corner is the card border stroke's own position.
fn grid_corner(width: f32, height: f32, col: u32, row: u32, offset: i32) -> Option<(f32, f32)> {
    let (right, top) =
        kiosk_geometry::tile_anchor(width as u32, height as u32, col as usize, row as usize)?;
    Some((right, top + offset as f32 * height / 1080.0))
}

/// A basket row's pair: its right edge and the bottom of its box, in window pixels.
fn basket_corner(width: f32, height: f32, index: u32) -> Option<(f32, f32)> {
    let (right, baseline) =
        kiosk_geometry::basket_row_pair(width as u32, height as u32, index as usize)?;
    Some((right, baseline + PAIR_DESCENT * height / 1080.0))
}

/// The TOTAL pair's right edge and the bottom of its box, in window pixels.
fn total_corner(width: f32, height: f32) -> (f32, f32) {
    let (right, baseline) = kiosk_geometry::total_row_pair(width as u32, height as u32);
    (right, baseline + PAIR_DESCENT * height / 1080.0)
}

fn platinum(value: Option<u32>) -> String {
    value.map_or_else(|| "—".to_owned(), |value| format!("{value}p"))
}

pub struct KioskWindow {
    chips: Chips,
}

impl KioskWindow {
    fn plate(s: f32) -> Div {
        div()
            .absolute()
            .flex()
            .flex_none()
            .px(px(5. * s))
            .py(px(2. * s))
            .when(current() == Theme::Orbiter, |chip| chip.rounded(px(4. * s)))
            .bg(Hsla::from(rgb(palette().touchstone)).opacity(0.94))
            .border_1()
            .border_color(rgb(if current() == Theme::Orbiter {
                palette().rule_control
            } else {
                palette().gold
            }))
            .font_family(MARK)
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(palette().platinum))
            .whitespace_nowrap()
    }

    fn mark(height: f32) -> Img {
        img(PLATINUM_MARK.clone())
            .flex_none()
            .h(px(height))
            .w(px(height * MARK_RATIO))
            .object_fit(ObjectFit::Contain)
    }

    fn text(content: impl Into<SharedString>, size: f32) -> Div {
        div()
            .text_size(px(size))
            .line_height(px(size))
            .child(content.into())
    }

    /// An unmastered part in place of its price chip. Installed fonts decide its real width, so
    /// the strip is measured and detail drops until it fits the room left of the game's owned
    /// badge: first the icon, then the fraction. The word and the price never drop.
    fn strip(cell: &CellChip, mastery: KioskMastery, s: f32, window: &Window) -> Div {
        let room = kiosk_geometry::strip_mask_width_1080(mastery.held) * s;
        let measure = |text: &str, size: f32| -> f32 {
            let font = Font {
                weight: FontWeight::BOLD,
                ..font(MARK)
            };
            let run = TextRun {
                len: text.len(),
                font,
                color: rgb(palette().platinum).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            f32::from(
                window
                    .text_system()
                    .shape_line(text.to_owned().into(), px(size), &[run], None)
                    .width,
            )
        };
        let price = platinum(cell.platinum);
        let fraction = format!("{}/{}", mastery.held, mastery.uses);
        let unmastered = tr!("SIN DOMINAR", "UNMASTERED");
        let gap = 5. * s;
        // Padding and the hairline on both sides.
        let mut width =
            10. * s + 2. + measure(unmastered, 10. * s) + gap + measure(&price, 15. * s);
        let fraction_width = measure(&fraction, 11. * s) + gap;
        let mark_width = 14. * s * MARK_RATIO + gap;
        let show_fraction = mastery.uses >= 2;
        if show_fraction {
            width += fraction_width;
        }
        let show_mark = width + mark_width <= room;
        let show_fraction = show_fraction && width <= room;
        Self::plate(s)
            .max_w(px(room))
            .overflow_hidden()
            .items_end()
            .gap(px(gap))
            .child(Self::text(unmastered, 10. * s))
            .when(show_fraction, |strip| {
                strip.child(Self::text(fraction, 11. * s).text_color(rgb(palette().platinum_dim)))
            })
            .when(show_mark, |strip| strip.child(Self::mark(14. * s)))
            .child(Self::text(price, 15. * s))
    }
}

impl Render for KioskWindow {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        let s = height / 1080.;
        let root = div().size_full().relative();
        let Some(view) = self.chips.view.as_ref() else {
            return root;
        };
        let offset = self.chips.offset;
        // Only this run's live inventory backs a strip; without it the tile stays priced, since
        // a strip would brand every part on screen unmastered.
        let mastery_live = view.mastery_status == MasteryStatus::Live;
        let pane_top = PANE_TOP * s;
        // Only the grid scrolls, inside the pane's own clip; the basket pane is fixed in the
        // game, so its chips stay put.
        let grid = div()
            .absolute()
            .left_0()
            .top(px(pane_top))
            .w(px(width))
            .h(px((PANE_BOTTOM - PANE_TOP) * s))
            .overflow_hidden()
            .children(view.cells.iter().filter_map(|cell| {
                let (right, top) = grid_corner(width, height, cell.col, cell.row, offset)?;
                let chip = match cell.mastery.filter(|_| mastery_live) {
                    Some(mastery) => Self::strip(cell, mastery, s, window),
                    None => Self::plate(s)
                        .items_center()
                        .gap(px(3. * s))
                        .child(Self::mark(12. * s))
                        .child(Self::text(platinum(cell.platinum), 17. * s)),
                };
                Some(chip.right(px(width - right)).top(px(top - pane_top)))
            }));
        let pair = |value: Option<u32>, right: f32, bottom: f32, mark: f32| {
            Self::plate(s)
                .items_end()
                .gap(px(3. * s))
                .right(px(width - right))
                .bottom(px(height - bottom))
                .child(Self::mark(mark * s))
                .child(Self::text(platinum(value), 15. * s))
        };
        let basket = view.basket.iter().filter_map(|row| {
            let (right, bottom) = basket_corner(width, height, row.index)?;
            Some(pair(row.platinum, right, bottom, 18.))
        });
        let total = (!view.basket.is_empty()).then(|| {
            let (right, bottom) = total_corner(width, height);
            pair(
                Some(view.total_plat.min(u64::from(u32::MAX)) as u32),
                right,
                bottom,
                19.,
            )
        });
        // The note fades with the chips: an overlay whose numbers have gone unreadable has no
        // standing to claim anything is missing.
        let note = (view.mastery_status == MasteryStatus::Unavailable).then(|| {
            Self::plate(s)
                .left(px(NOTE_LEFT * s))
                .top(px(NOTE_TOP * s))
                .child(Self::text(
                    tr!(
                        "DOMINIO: SIN INVENTARIO EN VIVO",
                        "MASTERY: NO LIVE INVENTORY"
                    ),
                    10. * s,
                ))
        });
        root.child(
            div()
                .absolute()
                .size_full()
                .when(self.chips.faded, |layer| layer.opacity(0.))
                .child(grid)
                .children(note)
                .children(basket)
                .children(total),
        )
    }
}

/// The kiosk overlay as the collection window owns it: at most one window, retired with the visit.
#[derive(Default)]
pub struct Controller {
    window: Option<(WindowRect, WindowHandle<KioskWindow>)>,
    /// The visit whose window could not be made click-through. It is not reopened for that
    /// visit: every retry would put a window that takes clicks over the game for a moment.
    refused: Rc<Cell<Option<u64>>>,
}

impl Controller {
    pub fn is_up(&self) -> bool {
        self.window.is_some()
    }

    pub fn close(&mut self, cx: &mut App) {
        if let Some((_, handle)) = self.window.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    /// Apply one kiosk event; the returned line, if any, is the reader status to show. `None`
    /// leaves the status alone, except after a close, where the reader's idle line returns.
    pub fn on_event(&mut self, event: Event, cx: &mut App) -> Option<String> {
        match event {
            Event::Opened => Some(tr!("Quiosco de ducados abierto", "Ducat kiosk opened").into()),
            Event::Closed => {
                self.close(cx);
                self.refused.set(None);
                None
            }
            Event::Scroll(session, delta) => {
                if let Some((_, handle)) = self.window
                    && handle
                        .update(cx, |overlay, _, cx| {
                            overlay.chips.scroll(session, delta);
                            cx.notify()
                        })
                        .is_err()
                {
                    self.window = None;
                }
                None
            }
            Event::View(rect, view) => {
                if self.refused.get() == Some(view.session) {
                    return Some(
                        tr!(
                            "No se pudo activar el paso de clics en X11",
                            "Could not enable click-through on X11"
                        )
                        .into(),
                    );
                }
                let line = trf!(
                    "Quiosco · {} fichas · total {} pl",
                    "Kiosk · {} chips · total {} pl",
                    view.cells.len(),
                    view.total_plat
                );
                // A game window that moved or resized needs a window of its new size.
                if let Some((current, handle)) = self.window
                    && current == rect
                {
                    if handle
                        .update(cx, |overlay, _, cx| {
                            overlay.chips.adopt(view);
                            cx.notify()
                        })
                        .is_err()
                    {
                        self.window = None;
                        return Some(
                            tr!("Se cerró la ventana del quiosco", "The kiosk window closed")
                                .into(),
                        );
                    }
                    return Some(line);
                }
                self.close(cx);
                match self.open(rect, view, cx) {
                    Ok(()) => Some(line),
                    Err(error) => Some(trf!(
                        "Overlay del quiosco no disponible · {error}",
                        "Kiosk overlay unavailable · {error}"
                    )),
                }
            }
        }
    }

    fn open(&mut self, rect: WindowRect, view: KioskView, cx: &mut App) -> anyhow::Result<()> {
        let bounds = Bounds::new(
            point(px(rect.x as f32), px(rect.y as f32)),
            size(px(rect.width as f32), px(rect.height as f32)),
        );
        let session = view.session;
        let mut chips = Chips::default();
        chips.adopt(view);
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
            |_, cx| cx.new(|_| KioskWindow { chips }),
        )?;
        self.window = Some((rect, handle));
        let refused = self.refused.clone();
        cx.spawn(async move |cx| {
            for _ in 0..50 {
                if handle.read_with(cx, |_, _| ()).is_err() {
                    return;
                }
                if overlay_window::click_through(rect, CLASS.as_bytes()).is_ok() {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(10))
                    .await;
            }
            // A window that still takes clicks would block the kiosk: take it down rather than
            // leave the game unusable under it.
            eprintln!("No se pudo configurar la ventana del quiosco");
            refused.set(Some(session));
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kiosk_view::BasketChip;

    fn view(session: u64, scroll_dy: i32) -> KioskView {
        KioskView {
            session,
            epoch: 1,
            scroll_dy,
            cells: vec![CellChip {
                col: 0,
                row: 0,
                name: "Titania Prime Systems Blueprint".into(),
                platinum: Some(12),
                mastery: None,
            }],
            basket: vec![BasketChip {
                index: 0,
                name: "Titania Prime Systems Blueprint".into(),
                platinum: Some(12),
            }],
            total_plat: 12,
            mastery_status: MasteryStatus::Off,
        }
    }

    #[::core::prelude::v1::test]
    fn deltas_ride_the_settled_offset_and_the_next_read_re_anchors() {
        let mut chips = Chips::default();
        chips.adopt(view(1, -40));
        chips.scroll(1, Some(-10));
        chips.scroll(1, Some(-5));
        assert_eq!(chips.offset, -55);
        chips.adopt(view(1, -60));
        assert_eq!(chips.offset, -60, "a settled read is authoritative");
    }

    #[::core::prelude::v1::test]
    fn unreadable_looks_fade_only_after_a_streak_and_a_read_unfades() {
        let mut chips = Chips::default();
        chips.adopt(view(1, 0));
        chips.scroll(1, None);
        chips.scroll(1, None);
        assert!(!chips.faded, "two misses are noise");
        chips.scroll(1, Some(3));
        chips.scroll(1, None);
        chips.scroll(1, None);
        assert!(!chips.faded, "a measured look restarts the streak");
        chips.scroll(1, None);
        assert!(chips.faded);
        chips.adopt(view(1, 0));
        assert!(!chips.faded);
    }

    #[::core::prelude::v1::test]
    fn another_visits_messages_cannot_move_this_one() {
        let mut chips = Chips::default();
        chips.adopt(view(2, 10));
        chips.scroll(1, Some(50));
        chips.scroll(1, None);
        chips.scroll(1, None);
        chips.scroll(1, None);
        assert_eq!(chips.offset, 10);
        assert!(!chips.faded);
        chips.scroll(2, None);
        chips.scroll(2, None);
        chips.adopt(view(3, 0));
        chips.scroll(3, None);
        assert!(!chips.faded, "a new visit does not inherit the old streak");
    }

    #[::core::prelude::v1::test]
    fn chips_sit_on_the_calibrated_anchors() {
        // At the calibration size every anchor is the measured design pixel.
        assert_eq!(grid_corner(1920., 1080., 0, 0, 0), Some((264., 199.)));
        assert_eq!(grid_corner(1920., 1080., 5, 2, 0), Some((1302., 643.)));
        assert_eq!(grid_corner(1920., 1080., 0, 1, -30), Some((264., 391.)));
        assert_eq!(grid_corner(1920., 1080., 6, 0, 0), None);
        let (right, bottom) = basket_corner(1920., 1080., 0).unwrap();
        assert_eq!((right, bottom), (1750., 246.));
        assert_eq!(total_corner(1920., 1080.), (1700., 878.));
        assert!(basket_corner(1920., 1080., 16).is_none());
    }

    #[::core::prelude::v1::test]
    fn anchors_scale_with_height_and_hang_off_the_centre() {
        // 1440p: one design pixel is 4/3 of a pixel.
        let (right, top) = grid_corner(2560., 1440., 0, 0, 0).unwrap();
        assert_eq!(right, (1280_f32 + (264. - 960.) * 4. / 3.).floor());
        assert!((top - 199. * 4. / 3.).abs() < 0.01);
        // An ultrawide keeps the HUD centred: the same offset from the centre as at 16:9.
        let (wide, _) = grid_corner(2560., 1080., 0, 0, 0).unwrap();
        assert_eq!(wide - 1280., 264. - 960.);
    }

    #[::core::prelude::v1::test]
    fn a_missing_price_reads_as_a_dash() {
        assert_eq!(platinum(None), "—");
        assert_eq!(platinum(Some(25)), "25p");
    }
}
