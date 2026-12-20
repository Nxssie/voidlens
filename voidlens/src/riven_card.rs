use super::{Row, plain, strong};
use gpui::{prelude::*, *};
use std::sync::{Arc, LazyLock};

macro_rules! texture {
    ($file:literal) => {{
        static IMAGE: LazyLock<Arc<Image>> = LazyLock::new(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!(concat!("../assets/game/riven/", $file, ".png")).to_vec(),
            ))
        });
        IMAGE.clone()
    }};
}

fn glyph(polarity: &str) -> Option<Arc<Image>> {
    macro_rules! icon {
        ($name:literal) => {{
            static ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
                let svg = include_str!(concat!("../assets/game/riven/", $name, ".svg"));
                Arc::new(Image::from_bytes(
                    ImageFormat::Svg,
                    svg.replace("fill:#000000", "fill:#ead2ff").into_bytes(),
                ))
            });
            ICON.clone()
        }};
    }
    Some(match polarity {
        "Madurai" => icon!("Madurai"),
        "Vazarin" => icon!("Vazarin"),
        "Naramon" => icon!("Naramon"),
        _ => return None,
    })
}

fn attribute(tag: &str, value: Option<&str>) -> String {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => format!(
            "{v} {}",
            crate::rivens::stat_label(tag.trim_start_matches(['+', '-', '−']).trim())
        ),
        None => crate::rivens::trait_label(tag),
    }
}

// Coordinates follow the 303 × 385 template. Replace its English placeholder
// text while keeping the illustration, crystal frame and inactive rank sockets.
pub(super) fn card(row: &Row, width: f32) -> Div {
    let s = width / 303.;
    let layer = |x: f32, y: f32, w: f32, h: f32| {
        div()
            .absolute()
            .left(px(x * s))
            .top(px(y * s))
            .w(px(w * s))
            .h(px(h * s))
    };
    let ink = 0xe2c4ff;
    let mut copy = layer(39., 200., 230., 115.)
        .overflow_hidden()
        .child(
            img(texture!("SilverBackground"))
                .absolute()
                .size_full()
                .object_fit(ObjectFit::Cover),
        )
        .child(div().absolute().size_full().bg(rgba(0x100b1aaa)));
    let mut lines = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .justify_center()
        .text_center()
        .px(px(3. * s))
        .child(
            strong(crate::names::item(&row.title_name()), 18. * s, ink)
                .truncate()
                .line_height(px(23. * s)),
        );
    if row.raw || row.detail.traits.is_empty() {
        lines = lines.child(plain(
            if row.raw {
                tr!("Velado", "Veiled")
            } else {
                tr!("Sin atributos disponibles", "No attributes available")
            },
            15. * s,
            ink,
        ));
    } else {
        for (i, tag) in row.detail.traits.iter().take(4).enumerate() {
            let text = attribute(tag, row.detail.values.get(i).and_then(Option::as_deref));
            let size = (385. / text.chars().count().max(1) as f32).clamp(13., 16.);
            lines = lines.child(
                plain(text, size * s, ink)
                    .line_height(px(19. * s))
                    .truncate(),
            );
        }
    }
    copy = copy.child(lines);
    let mut polarity = layer(223., 35., 47., 25.)
        .flex()
        .items_center()
        .justify_center()
        .child(img(texture!("RivenTopRightBacker")).absolute().size_full());
    if let Some(icon) = row.polarity_label().and_then(glyph) {
        polarity = polarity.child(img(icon).relative().size(px(19. * s)));
    } else {
        polarity = polarity.child(plain("?", 15. * s, ink).relative());
    }
    let number = |n: Option<u64>| n.map(|v| v.to_string()).unwrap_or_else(|| "—".into());
    let mut card = div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(385. * s))
        .child(img(texture!("RivenModTemplate")).absolute().size_full())
        .child(copy)
        // The tab textures are translucent. Hide the template labels beneath them.
        .child(layer(232., 39., 34., 18.).bg(rgb(0x171121)))
        .child(layer(113., 318., 82., 20.).bg(rgb(0x171121)))
        .child(polarity)
        .child(
            layer(51., 315., 206., 26.)
                .flex()
                .items_center()
                .justify_between()
                .px(px(21. * s))
                .child(
                    img(texture!("RivenLowerTab"))
                        .absolute()
                        .left_0()
                        .top_0()
                        .size_full(),
                )
                .child(plain(format!("MR {}", number(row.detail.mastery)), 15. * s, ink).relative())
                .child(plain(format!("↻ {}", number(row.detail.rolls)), 15. * s, ink).relative()),
        );
    for i in 0..row.rank.min(8) {
        card = card.child(
            layer(104. + 12.5 * i as f32, 360., 12., 12.)
                .child(img(texture!("RankSlotActive")).size_full()),
        );
    }
    card
}

#[cfg(test)]
mod tests {
    use super::{attribute, glyph};
    #[test]
    fn known_polarities_have_art() {
        for pol in ["Madurai", "Vazarin", "Naramon"] {
            assert!(glyph(pol).is_some());
        }
        assert!(glyph("AP_ANY").is_none());
    }
    #[test]
    fn values_are_not_invented_or_double_signed() {
        assert_eq!(attribute("− Cargador", Some("-29 %")), "-29 % Cargador");
        assert_eq!(attribute("+ Daño", None), "+ Daño");
        assert_eq!(attribute("− Infestados", Some("×0,74")), "×0,74 Infestados");
    }
}
