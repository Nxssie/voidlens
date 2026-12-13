//! TennoScope's "assay register" design, shared by the collection window and the reward overlay.
//!
//! The vocabulary is the Tauri app's (`app/src/index.css`, `app/src/App.css`): a basalt touchstone
//! ground under engraved hairlines, two metals for the two currencies, condensed caps for marks and
//! tracked monospace for every label, house-shaped hallmark cartouches, radius 0, no glow.

use crate::reward_set::Glyph;
use gpui::{prelude::*, *};
use std::sync::{Arc, LazyLock};

pub const TOUCHSTONE: u32 = 0x0b0c0e;
pub const PLATE: u32 = 0x131417;
pub const RAISED: u32 = 0x1a1c20;
pub const WELL: u32 = 0x0e0f12;
pub const RULE: u32 = 0x2a2d33;
pub const RULE_CONTROL: u32 = 0x6b7079;
pub const PLATINUM: u32 = 0xe8ebef;
pub const PLATINUM_DIM: u32 = 0x9aa1ab;
pub const PLATINUM_DEEP: u32 = 0x868d97;
pub const GOLD: u32 = 0xd8b04a;
pub const GOLD_DIM: u32 = 0xa8863a;
pub const OXBLOOD: u32 = 0xdd6f60;

/// Every label: tracked monospace.
pub const REGISTER: &str = "DejaVu Sans Mono";
/// Marks and figures: a grotesque set bold in caps.
pub const MARK: &str = "DejaVu Sans";

fn png(bytes: &'static [u8]) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
}

// The game's own currency icons. Bundled, so the chrome that says which metal a figure is in never
// waits on the network.
pub static PLATINUM_MARK: LazyLock<Arc<Image>> =
    LazyLock::new(|| png(include_bytes!("../../../app/src/assets/platinum.png")));
pub static DUCAT_MARK: LazyLock<Arc<Image>> =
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

pub fn part_art(file: &str) -> Option<Arc<Image>> {
    PART_ART
        .iter()
        .find(|(name, _)| *name == file)
        .map(|(_, image)| image.clone())
}

/// A tracked monospace label, the register's voice.
pub fn register(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(REGISTER)
        .text_size(px(size))
        .line_height(px(size + 3.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .whitespace_nowrap()
        .child(text.into())
}

/// A mark struck at display scale: bold caps.
pub fn mark(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(MARK)
        .text_size(px(size))
        .line_height(px((size * 0.96).round()))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .child(text.into())
}

/// A struck hallmark chip: a dark lip along the top edge, as `.hallmark` in the Tauri app.
pub fn hallmark(text: impl Into<SharedString>, color: u32, ground: impl Into<Hsla>) -> Div {
    div()
        .flex_none()
        .px(px(5.))
        .pt(px(2.))
        .pb(px(3.))
        .bg(ground.into())
        .border_t_1()
        .border_color(rgba(0x0000006b))
        .child(register(text, 8., color))
}

/// A refresh stamp: an outlined control with a struck lip, mono caps. It inverts onto platinum
/// under the pointer, as `.stamp:hover` does.
pub fn stamp(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .px(px(14.))
        .py(px(9.))
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(RULE_CONTROL))
        .font_family(REGISTER)
        .text_size(px(9.))
        .line_height(px(12.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(PLATINUM))
        .whitespace_nowrap()
        .child(text.into())
        .hover(|style| {
            style
                .bg(rgb(PLATINUM))
                .border_color(rgb(PLATINUM))
                .text_color(rgb(TOUCHSTONE))
        })
}

/// The house-shaped platinum standard mark, drawn behind its content: a rectangle whose lower
/// third closes to a point, `polygon(0 0, 100% 0, 100% 68%, 50% 100%, 0 68%)`.
pub fn cartouche(fill: impl Into<Hsla>) -> impl IntoElement {
    let fill = fill.into();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (w, h) = (bounds.size.width, bounds.size.height);
            let mut shape = PathBuilder::fill();
            shape.add_polygon(
                &[
                    point(px(0.), px(0.)),
                    point(w, px(0.)),
                    point(w, h * 0.68),
                    point(w / 2., h),
                    point(px(0.), h * 0.68),
                ],
                true,
            );
            shape.translate(bounds.origin);
            if let Ok(path) = shape.build() {
                window.paint_path(path, fill);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Guilloché: interfering curves, the engine-turned ground of a security print, kept at 5%.
pub fn guilloche() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            const TILE: f32 = 240.;
            let color = Hsla::from(rgb(PLATINUM)).opacity(0.05);
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let mut tile_y = 0.;
            while tile_y < height {
                let mut tile_x = 0.;
                while tile_x < width {
                    let (cx, cy) = (tile_x + 120., tile_y + 120.);
                    let mut path = PathBuilder::stroke(px(0.6));
                    for radius in [104., 86., 68., 50.] {
                        ellipse(&mut path, cx, cy, radius, radius, 0.);
                    }
                    ellipse(&mut path, cx, cy, 104., 40., 0.);
                    ellipse(&mut path, cx, cy, 40., 104., 0.);
                    for degrees in [30., -30., 75.] {
                        ellipse(&mut path, cx, cy, 96., 62., f32::to_radians(degrees));
                    }
                    path.translate(bounds.origin);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color);
                    }
                    tile_x += TILE;
                }
                tile_y += TILE;
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn ellipse(path: &mut PathBuilder, cx: f32, cy: f32, rx: f32, ry: f32, rotation: f32) {
    const STEPS: usize = 72;
    let (sin, cos) = rotation.sin_cos();
    for step in 0..=STEPS {
        let angle = step as f32 * std::f32::consts::TAU / STEPS as f32;
        let (x, y) = (rx * angle.cos(), ry * angle.sin());
        let at = point(px(cx + x * cos - y * sin), px(cy + x * sin + y * cos));
        if step == 0 {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
}

/// A part's art: the game's silhouette where it is bundled, else the Tauri set row's drawn
/// shapes, a dog-eared sheet for a blueprint and a plain lozenge for anything else.
pub fn glyph(glyph: Glyph, size: f32, opacity: f32) -> AnyElement {
    if let Glyph::Art(file) = glyph
        && let Some(art) = part_art(file)
    {
        return img(art)
            .flex_none()
            .size(px(size))
            .object_fit(ObjectFit::Contain)
            .opacity(opacity)
            .into_any_element();
    }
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
    .flex_none()
    .size(px(size))
    .into_any_element()
}

/// The word a mastery mark states, as the Tauri ledger wrote it. `None` for the struck dash.
pub fn ledger_word(mark: &warframe_domain::MasteryMark) -> Option<String> {
    use warframe_domain::MasteryMark::*;
    Some(match mark {
        Mastered => "DOMINADO".into(),
        Built { rank, max_rank } => format!("CONSTRUIDO · R{rank}/{max_rank}"),
        InFoundry => "EN LA FUNDICIÓN".into(),
        Unmastered {
            completes: true, ..
        } => "COMPLETA EL SET".into(),
        Unmastered {
            subject: Some(subject),
            ..
        } => format!("SIN DOMINAR · {}", subject.to_uppercase()),
        Unmastered { .. } => "SIN DOMINAR".into(),
        Unknown => return None,
    })
}

/// A part an unmastered, unbuilt item still lacks rules the slip; the last one double-rules it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    None,
    Single,
    Double,
}

pub fn rule_for(mark: &warframe_domain::MasteryMark) -> Rule {
    match mark {
        warframe_domain::MasteryMark::Unmastered {
            missing: true,
            completes,
            ..
        } => {
            if *completes {
                Rule::Double
            } else {
                Rule::Single
            }
        }
        _ => Rule::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use warframe_domain::MasteryMark;

    fn unmastered(subject: Option<&str>, missing: bool, completes: bool) -> MasteryMark {
        MasteryMark::Unmastered {
            subject: subject.map(str::to_owned),
            parts: Vec::new(),
            missing,
            completes,
        }
    }

    #[::core::prelude::v1::test]
    fn the_ledger_states_each_mark_and_its_rule() {
        assert_eq!(ledger_word(&MasteryMark::Mastered).unwrap(), "DOMINADO");
        assert_eq!(
            ledger_word(&MasteryMark::Built {
                rank: 12,
                max_rank: 30
            })
            .unwrap(),
            "CONSTRUIDO · R12/30"
        );
        assert_eq!(
            ledger_word(&unmastered(Some("Aklex"), true, false)).unwrap(),
            "SIN DOMINAR · AKLEX"
        );
        assert_eq!(
            ledger_word(&unmastered(None, true, true)).unwrap(),
            "COMPLETA EL SET"
        );
        assert_eq!(ledger_word(&MasteryMark::Unknown), None);
        assert_eq!(rule_for(&unmastered(None, true, true)), Rule::Double);
        assert_eq!(rule_for(&unmastered(None, true, false)), Rule::Single);
        assert_eq!(rule_for(&unmastered(None, false, false)), Rule::None);
        assert_eq!(rule_for(&MasteryMark::Mastered), Rule::None);
    }
}
