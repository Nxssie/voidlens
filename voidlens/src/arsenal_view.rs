//! The ARSENAL tab: the saved loadouts a Full sync read, and which one each mission type is
//! played with. A suggestion is learned from the loadout equipped as each mission loads; pinning
//! one by hand overrides it. Void Lens never equips anything: the hint over the game only says which
//! loadout to pick.

use crate::{
    backend::Shared,
    collection::prose,
    desktop::*,
    loadouts::Preset,
    mission::{self, Reason, Scope},
    nodes::Faction,
};
use gpui::{prelude::*, *};
use std::path::PathBuf;

pub struct ArsenalView {
    dir: PathBuf,
    backend: Shared,
    status: Option<String>,
}

impl ArsenalView {
    pub fn new(dir: PathBuf, backend: Shared) -> Self {
        Self {
            dir,
            backend,
            status: None,
        }
    }

    pub fn count(&self) -> usize {
        self.backend.lock().loadouts.presets.len()
    }

    /// Change the rules and save them, then redraw.
    fn change(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut crate::backend::Backend),
    ) {
        let mut backend = self.backend.lock();
        change(&mut backend);
        self.status = backend
            .rules
            .save(&self.dir)
            .err()
            .map(|error| trf!("No se pudo guardar · {error}", "Could not save · {error}"));
        drop(backend);
        cx.notify()
    }

    /// Pin the slot `step` places from the row's current suggestion, wrapping through the presets.
    fn step(&mut self, key: &str, step: isize, cx: &mut Context<Self>) {
        let Some(scope) = Scope::from_key(key) else {
            return;
        };
        self.change(cx, |backend| {
            let total = backend.loadouts.presets.len();
            if total == 0 {
                return;
            }
            let from = backend
                .rules
                .suggest(scope)
                .map_or(if step > 0 { 0 } else { 1 }, |s| s.slot);
            let next = (from as isize - 1 + step).rem_euclid(total as isize) as usize + 1;
            backend.rules.pin(scope, Some(next));
        });
    }

    fn unpin(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(scope) = Scope::from_key(key) else {
            return;
        };
        self.change(cx, |backend| backend.rules.pin(scope, None));
    }

    /// Give a type a rule against the next faction it has none for, starting from the type's own
    /// suggestion.
    fn add_faction(&mut self, kind: &str, cx: &mut Context<Self>) {
        self.change(cx, |backend| {
            let Some(faction) = Faction::ALL.into_iter().find(|faction| {
                backend
                    .rules
                    .rule(Scope::new(kind, Some(*faction)))
                    .is_none()
            }) else {
                return;
            };
            let slot = backend
                .rules
                .suggest(Scope::new(kind, None))
                .map_or(1, |s| s.slot);
            backend
                .rules
                .pin(Scope::new(kind, Some(faction)), Some(slot));
        });
    }
}

fn preset_cell(preset: &Preset, equipped: bool) -> Div {
    let title = if preset.name.trim().is_empty() {
        trf!("Config {}", "Loadout {}", preset.slot)
    } else {
        preset.name.trim().to_owned()
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(14.))
        .bg(rgb(if equipped {
            palette().raised
        } else {
            palette().touchstone
        }))
        .child(
            div()
                .flex()
                .justify_between()
                .child(register(
                    trf!("CONFIG {}", "LOADOUT {}", preset.slot),
                    9.,
                    palette().platinum_deep,
                ))
                .when(equipped, |row| {
                    row.child(hallmark(
                        tr!("EQUIPADA", "EQUIPPED"),
                        palette().touchstone,
                        rgb(palette().gold),
                    ))
                }),
        )
        .child(mark(title, 19., palette().platinum))
        .child(mark(
            preset
                .warframe
                .as_deref()
                .map_or_else(|| "—".to_owned(), crate::names::item),
            14.,
            palette().platinum_dim,
        ))
        .child(mark(preset.weapons(), 13., palette().platinum_deep))
}

impl Render for ArsenalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (loadouts, rules) = {
            let backend = self.backend.lock();
            (backend.loadouts.clone(), backend.rules.clone())
        };
        let width = f32::from(window.viewport_size().width);
        let narrow = compact(width);
        let content = content_width(width);
        let columns = if content < 620. {
            1
        } else {
            ((content / 265.).floor() as usize).clamp(2, 4)
        };
        let mut sheet = div().flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .when(narrow, |head| head.flex_col().items_start())
                .when(!narrow, |head| head.flex_row().items_end().justify_between())
                .gap(px(if narrow { 6. } else { 32. }))
                .child(title(tr!("Arsenal", "Arsenal"), if narrow { 22. } else { 30. }))
                .when(!narrow, |head| {
                    head.child(div().max_w(px(380.)).child(prose(tr!(
                        "Al elegir un nodo verás la configuración sugerida. El cambio se hace en el juego.",
                        "When you pick a node you will see the suggested loadout. The change is made in the game."
                    ))))
                }),
        );
        if loadouts.presets.is_empty() {
            return sheet.child(div().py(px(28.)).child(prose(tr!(
                "Aún no hay configuraciones. Se leen del inventario al sincronizar con el acceso Completo y Warframe abierto.",
                "There are no loadouts yet. They are read from the inventory when syncing with Full access and Warframe open."
            ))));
        }
        let mut grid = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(1.))
            .bg(rgb(palette().rule));
        for line in loadouts.presets.chunks(columns) {
            let mut row = div().flex().gap(px(1.));
            for preset in line {
                row = row.child(preset_cell(preset, loadouts.current == Some(preset.slot)));
            }
            for _ in line.len()..columns {
                row = row.child(div().flex_1().bg(rgb(palette().touchstone)));
            }
            grid = grid.child(row);
        }
        sheet = sheet.child(grid).child(
            div()
                .pt(px(10.))
                .flex()
                .when(narrow, |head| head.flex_col().items_start())
                .when(!narrow, |head| head.flex_row().items_end().justify_between())
                .gap(px(if narrow { 6. } else { 0. }))
                .child(mark(
                    tr!("Configuración por misión", "Loadout per mission"),
                    if narrow { 18. } else { 21. },
                    palette().platinum,
                ))
                .when(!narrow, |head| {
                    head.child(div().max_w(px(380.)).child(prose(tr!(
                        "Usa las flechas para fijar una configuración. La facción tiene prioridad. AUTO recupera la sugerencia guardada.",
                        "Use the arrows to pin a loadout. Faction takes priority. AUTO restores the saved suggestion."
                    ))))
                }),
        );
        let mut table = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(1.))
            .bg(rgb(palette().rule));
        for key in rules.scopes() {
            let Some(scope) = Scope::from_key(&key) else {
                continue;
            };
            let suggestion = rules.rule(scope);
            let (label, reason, color) = match suggestion {
                Some(s) => (
                    loadouts
                        .get(s.slot)
                        .map_or_else(|| trf!("Config {}", "Loadout {}", s.slot), Preset::label),
                    match s.reason {
                        Reason::Pinned => tr!("FIJADA", "PINNED").to_owned(),
                        Reason::Learned(n) => trf!("APRENDIDA ×{n}", "LEARNED ×{n}"),
                    },
                    palette().platinum,
                ),
                None => (
                    tr!("Sin datos todavía", "No data yet").to_owned(),
                    String::new(),
                    palette().platinum_deep,
                ),
            };
            let pinned = matches!(suggestion.map(|s| s.reason), Some(Reason::Pinned));
            let (back, forward, auto, add) = (key.clone(), key.clone(), key.clone(), key.clone());
            let heading = match scope.faction {
                Some(faction) => div().pl(px(16.)).child(register(
                    trf!("CONTRA {}", "AGAINST {}", faction.name().to_uppercase()),
                    9.,
                    palette().platinum_deep,
                )),
                None => div().child(register(
                    mission::kind_name(scope.kind).to_uppercase(),
                    10.,
                    palette().platinum_dim,
                )),
            };
            let label_cell = div()
                .min_w(px(0.))
                .when(!narrow, |cell| cell.flex_1())
                .child(mark(label, 14., color));
            let reason_cell = div().child(register(
                reason,
                9.,
                if pinned {
                    palette().gold
                } else {
                    palette().platinum_deep
                },
            ));
            let back_stamp = stamp(SharedString::from(format!("back-{key}")), "‹")
                .on_click(cx.listener(move |v, _, _, cx| v.step(&back, -1, cx)));
            let next_stamp = stamp(SharedString::from(format!("next-{key}")), "›")
                .on_click(cx.listener(move |v, _, _, cx| v.step(&forward, 1, cx)));
            let auto_cell = div()
                .when(!narrow, |cell| cell.w(px(62.)).flex_none())
                .when(pinned, |cell| {
                    cell.child(
                        stamp(
                            SharedString::from(format!("auto-{key}")),
                            tr!("AUTO", "AUTO"),
                        )
                        .on_click(cx.listener(move |v, _, _, cx| v.unpin(&auto, cx))),
                    )
                });
            let add_cell = div()
                .when(!narrow, |cell| cell.w(px(104.)).flex_none())
                .when(scope.faction.is_none(), |cell| {
                    cell.child(
                        stamp(
                            SharedString::from(format!("add-{key}")),
                            tr!("+ FACCIÓN", "+ FACTION"),
                        )
                        .on_click(cx.listener(move |v, _, _, cx| v.add_faction(&add, cx))),
                    )
                });
            let row = div().px(px(14.)).py(px(8.)).bg(rgb(palette().touchstone));
            table = table.child(if narrow {
                row.flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex_1().min_w(px(0.)).child(heading))
                            .child(reason_cell),
                    )
                    .child(label_cell)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(back_stamp)
                            .child(next_stamp)
                            .child(auto_cell)
                            .child(add_cell),
                    )
            } else {
                row.flex()
                    .items_center()
                    .gap(px(14.))
                    .child(div().w(px(170.)).flex_none().child(heading))
                    .child(label_cell)
                    .child(div().w(px(110.)).flex_none().child(reason_cell))
                    .child(back_stamp)
                    .child(next_stamp)
                    .child(auto_cell)
                    .child(add_cell)
            });
        }
        sheet = sheet.child(table);
        if let Some(status) = &self.status {
            sheet = sheet.child(register(status.clone(), 10., palette().oxblood));
        }
        sheet
    }
}
