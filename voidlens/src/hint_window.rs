//! The loadout hint: a small click-through slip at the top of the game window, naming the mission
//! that is loading, the loadout suggested for it and the one equipped. Closed by the window after
//! a few seconds; it never takes focus or a click.

use crate::{
    loadouts::{Loadouts, Preset},
    mission::{Mission, Reason, Scope, Suggestion},
    nodes::Node,
    overlay_window::{WindowRect, click_through},
    theme::*,
};
use gpui::{prelude::*, *};

const CLASS: &str = "voidlens-hint";
const WIDTH: f32 = 560.;
const HEIGHT: f32 = 74.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// `SUPERVIVENCIA · SolNode72`.
    pub mission: String,
    /// `Config 3 «Focus» · Mirage Prime`, or what to do when there is no suggestion yet.
    pub suggested: String,
    /// The weapons of the suggested loadout.
    pub weapons: String,
    /// Whether the equipped loadout is the suggested one; `None` when it is not known.
    pub matches: Option<bool>,
}

pub struct HintSlip {
    hint: Hint,
}

impl Render for HintSlip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (verdict, color) = match self.hint.matches {
            Some(true) => (tr!("LA LLEVAS", "YOU HAVE IT"), palette().platinum_dim),
            Some(false) => (tr!("NO LA LLEVAS", "YOU DON'T HAVE IT"), palette().gold),
            None => ("", palette().platinum_dim),
        };
        panel(self.hint.matches == Some(false))
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(4.))
            .px(px(16.))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        register(self.hint.mission.clone(), 10., palette().platinum_deep)
                            .min_w_0()
                            .truncate(),
                    )
                    .child(register(verdict, 10., color).flex_none()),
            )
            .child(
                mark(self.hint.suggested.clone(), 16., palette().platinum)
                    .truncate()
                    .when(current() == Theme::Orokin, |x| x.text_center()),
            )
            .when(!self.hint.weapons.is_empty(), |slip| {
                slip.child(
                    register(self.hint.weapons.clone(), 10., palette().platinum_dim)
                        .truncate()
                        .when(current() == Theme::Orokin, |x| x.text_center()),
                )
            })
    }
}

/// What to say as `mission` loads, or nothing: no suggestion yet, or the suggested loadout is the
/// one equipped (silence means the pick was right).
pub fn hint_for(
    mission: &Mission,
    node: Option<&Node>,
    suggestion: Option<Suggestion>,
    loadouts: &Loadouts,
    current: Option<usize>,
) -> Option<Hint> {
    let suggestion = suggestion?;
    let matches = current.map(|slot| slot == suggestion.slot);
    if matches == Some(true) {
        return None;
    }
    let faction = node.and_then(|node| node.faction);
    let scope = Scope::new(&mission.kind, faction.filter(|_| suggestion.by_faction)).describe();
    let preset = loadouts.get(suggestion.slot);
    let reason = match suggestion.reason {
        Reason::Pinned => trf!("fijada para {scope}", "pinned for {scope}"),
        Reason::Learned(1) => trf!(
            "la usaste en 1 misión de {scope}",
            "you used it in 1 mission of {scope}"
        ),
        Reason::Learned(n) => trf!(
            "la usaste en {n} misiones de {scope}",
            "you used it in {n} missions of {scope}"
        ),
    };
    let mut line = vec![crate::mission::kind_name(&mission.kind).to_uppercase()];
    match node {
        Some(node) => line.push(node_name(&node.name)),
        None if !mission.location.is_empty() => line.push(mission.location.clone()),
        None => {}
    }
    if let Some(faction) = faction {
        line.push(faction.name().to_uppercase());
    }
    let weapons = preset.map(Preset::weapons).unwrap_or_default();
    Some(Hint {
        mission: line.join(" · "),
        suggested: preset.map_or_else(
            || trf!("Config {}", "Loadout {}", suggestion.slot),
            Preset::label,
        ),
        weapons: if weapons.is_empty() {
            reason
        } else {
            format!("{weapons} · {reason}")
        },
        matches,
    })
}

/// A node as `Outer Terminus (Pluto)`, in the active language.
fn node_name(name: &str) -> String {
    match name.split_once(" (") {
        Some((node, rest)) => match rest.strip_suffix(')') {
            Some(planet) => format!(
                "{} ({})",
                crate::names::node(node),
                crate::names::planet(planet)
            ),
            None => crate::names::node(name),
        },
        None => crate::names::node(name),
    }
}

fn placement(game: WindowRect) -> WindowRect {
    let width = (WIDTH as u32).min(game.width);
    WindowRect {
        x: game.x + (game.width.saturating_sub(width) / 2) as i32,
        y: game.y + (game.height as f32 * 0.06).round() as i32,
        width,
        height: HEIGHT as u32,
    }
}

pub fn show(cx: &mut App, game: WindowRect, hint: Hint) -> anyhow::Result<WindowHandle<HintSlip>> {
    let rect = placement(game);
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
        |_, cx| cx.new(|_| HintSlip { hint }),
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
        log::warn!("No se pudo configurar la ventana de la sugerencia de configuración");
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    })
    .detach();
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loadouts() -> Loadouts {
        Loadouts {
            presets: vec![
                Preset {
                    slot: 1,
                    name: "Support".into(),
                    warframe: Some("Wisp Prime".into()),
                    ..Preset::default()
                },
                Preset {
                    slot: 3,
                    name: "Focus".into(),
                    warframe: Some("Mirage Prime".into()),
                    primary: Some("Amprex".into()),
                    ..Preset::default()
                },
            ],
            current: Some(1),
        }
    }

    #[::core::prelude::v1::test]
    fn a_hint_names_the_suggestion_only_when_it_is_not_worn() {
        let survival = Mission {
            kind: "MT_SURVIVAL".into(),
            location: "SolNode72".into(),
        };
        let pluto = Node {
            name: "Outer Terminus (Pluto)".into(),
            faction: Some(crate::nodes::Faction::Corpus),
            kind: Some("MT_SURVIVAL"),
        };
        let learned = Some(Suggestion {
            slot: 3,
            reason: Reason::Learned(4),
            by_faction: true,
        });
        let hint = hint_for(&survival, Some(&pluto), learned, &loadouts(), Some(1)).unwrap();
        assert_eq!(
            hint.mission,
            "SUPERVIVENCIA · Outer Terminus (Pluto) · CORPUS"
        );
        assert_eq!(hint.suggested, "Config 3 «Focus» · Mirage Prime");
        assert_eq!(
            hint.weapons,
            "Amprex · la usaste en 4 misiones de Supervivencia contra Corpus"
        );
        assert_eq!(hint.matches, Some(false));
        assert_eq!(
            hint_for(&survival, Some(&pluto), learned, &loadouts(), Some(3)),
            None
        );
        assert_eq!(hint_for(&survival, None, None, &loadouts(), Some(1)), None);
        let unknown = hint_for(
            &survival,
            None,
            Some(Suggestion {
                slot: 1,
                reason: Reason::Pinned,
                by_faction: false,
            }),
            &loadouts(),
            None,
        )
        .unwrap();
        assert_eq!(unknown.mission, "SUPERVIVENCIA · SolNode72");
        assert_eq!(unknown.matches, None);
        assert_eq!(unknown.weapons, "fijada para Supervivencia");
    }

    #[::core::prelude::v1::test]
    fn the_slip_sits_centred_near_the_top() {
        let rect = placement(WindowRect {
            x: 1920,
            y: 0,
            width: 2560,
            height: 1440,
        });
        assert_eq!(rect.x + rect.width as i32 / 2, 1920 + 1280);
        assert_eq!(rect.y, 86);
        let narrow = placement(WindowRect {
            x: 0,
            y: 0,
            width: 400,
            height: 300,
        });
        assert_eq!(narrow.width, 400);
        assert_eq!(narrow.x, 0);
    }
}
