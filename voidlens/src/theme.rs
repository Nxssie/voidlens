//! High-contrast overlay styling and shared artwork.
use crate::reward_set::Glyph;
use gpui::{prelude::*, *};
use std::sync::{Arc, LazyLock};

pub use crate::settings::Theme;
use std::cell::Cell;
// GPUI renders all windows on the app thread. Only the choice is mutable,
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
            rule: 0x3a5260,
            rule_control: 0x68848b,
            platinum: 0xf5f2e6,
            platinum_dim: 0xc7d4da,
            platinum_deep: 0xb9cbd3,
            gold: 0xf2d48e,
            gold_dim: 0xb59c6c,
            oxblood: 0xef9286,
        },
        Theme::Orokin => &Palette {
            touchstone: 0x080b16,
            plate: 0x121725,
            raised: 0x23293b,
            well: 0x060914,
            rule: 0x464456,
            rule_control: 0x887857,
            platinum: 0xf8efdf,
            platinum_dim: 0xdccfb7,
            platinum_deep: 0xc6beb4,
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
            platinum_deep: 0x3c4c48,
            gold: 0x9c2d18,
            gold_dim: 0x923620,
            oxblood: 0x94251c,
        },
    }
}

/// A quiet backing keeps text readable over both the bright rewards screen and dark missions.
pub fn panel(emphasis: bool) -> Div {
    let p = palette();
    let edge = if emphasis { p.gold } else { p.rule_control };
    let sheet = div()
        .text_color(rgb(p.platinum))
        .bg(Hsla::from(rgb(p.touchstone)).opacity(0.96));
    match current() {
        Theme::Orbiter => sheet
            .border_l_2()
            .border_color(rgb(edge))
            .bg(linear_gradient(
                110.,
                linear_color_stop(Hsla::from(rgb(p.plate)).opacity(0.98), 0.),
                linear_color_stop(Hsla::from(rgb(p.well)).opacity(0.94), 1.),
            )),
        Theme::Orokin => sheet.border_y_1().border_color(rgb(edge)),
        Theme::Tenno => {
            sheet
                .border_t_2()
                .border_color(rgb(if emphasis { p.gold } else { p.platinum }))
        }
    }
}

/// Marks and figures: a grotesque set bold in caps.
pub const MARK: &str = "DejaVu Sans";

fn png(bytes: &'static [u8]) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
}

// The game's own currency icons. Bundled, so the chrome that says which metal a figure is in never
// waits on the network.
pub static PLATINUM_MARK: LazyLock<Arc<Image>> =
    LazyLock::new(|| png(include_bytes!("../assets/game/platinum.png")));
pub static DUCAT_MARK: LazyLock<Arc<Image>> =
    LazyLock::new(|| png(include_bytes!("../assets/game/ducats.png")));

macro_rules! parts {
    ($($file:literal),* $(,)?) => {
        [$(($file, include_bytes!(concat!("../assets/game/parts/", $file)) as &'static [u8])),*]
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

/// Compact labels for the smallest supported reward cards.
pub fn register(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family("Cantarell")
        .text_size(px(size))
        .line_height(px(size + 3.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .whitespace_nowrap()
        .child(text.into())
}

/// A short overlay headline.
pub fn mark(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(if current() == Theme::Orokin {
            "DejaVu Serif"
        } else {
            MARK
        })
        .text_size(px(size))
        .line_height(px(size + 2.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .child(text.into())
}

/// A single status flag.
pub fn hallmark(text: impl Into<SharedString>, color: u32, ground: impl Into<Hsla>) -> Div {
    div()
        .flex_none()
        .px(px(3.))
        .py(px(2.))
        .bg(ground.into())
        .child(register(text, 8., color))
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

pub(crate) fn ellipse(path: &mut PathBuilder, cx: f32, cy: f32, rx: f32, ry: f32, rotation: f32) {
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
    let color = Hsla::from(rgb(palette().platinum)).opacity(opacity);
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = f32::from(bounds.size.width) / 24.;
            let at = |x: f32, y: f32| point(px(x * scale), px(y * scale));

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
        Mastered => tr!("DOMINADO", "MASTERED").into(),
        Built { rank, max_rank } => trf!(
            "CONSTRUIDO · R{rank}/{max_rank}",
            "BUILT · R{rank}/{max_rank}"
        ),
        InFoundry => tr!("EN LA FUNDICIÓN", "IN THE FOUNDRY").into(),
        Unmastered {
            completes: true, ..
        } => tr!("COMPLETA EL SET", "COMPLETE THE SET").into(),
        Unmastered {
            subject: Some(subject),
            ..
        } => trf!(
            "SIN DOMINAR · {}",
            "UNMASTERED · {}",
            subject.to_uppercase()
        ),
        Unmastered { .. } => tr!("SIN DOMINAR", "UNMASTERED").into(),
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

    #[::core::prelude::v1::test]
    fn text_keeps_contrast_on_hover_and_selection() {
        fn luminance(rgb: u32) -> f64 {
            let channel = |shift: u32| {
                let v = ((rgb >> shift) & 255) as f64 / 255.;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        }
        let previous = current();
        for theme in [Theme::Tenno, Theme::Orbiter, Theme::Orokin] {
            apply(theme);
            let p = palette();
            for text in [p.platinum, p.platinum_dim, p.platinum_deep, p.gold] {
                for bg in [p.touchstone, p.plate, p.raised] {
                    let (a, b) = (luminance(text), luminance(bg));
                    assert!(
                        (a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5,
                        "{text:06x} on {bg:06x}"
                    );
                }
            }
        }
        apply(previous);
    }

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
