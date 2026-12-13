//! The ARSENAL tab: the saved loadouts a Full sync read, and which one each mission type is
//! played with. A suggestion is learned from the loadout equipped as each mission loads; pinning
//! one by hand overrides it. Vigía never equips anything: the hint over the game only says which
//! loadout to pick.

use crate::{
    backend::Shared,
    collection::prose,
    loadouts::Preset,
    mission::{self, Reason},
    theme::*,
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

    /// Pin the slot `step` places from the current suggestion, wrapping through the presets.
    fn step(&mut self, kind: &str, step: isize, cx: &mut Context<Self>) {
        let mut backend = self.backend.lock();
        let total = backend.loadouts.presets.len();
        if total == 0 {
            return;
        }
        let from = backend
            .rules
            .suggest(kind)
            .map_or(if step > 0 { 0 } else { 1 }, |s| s.slot);
        let next = (from as isize - 1 + step).rem_euclid(total as isize) as usize + 1;
        backend.rules.pin(kind, Some(next));
        self.status = backend
            .rules
            .save(&self.dir)
            .err()
            .map(|error| format!("No se pudo guardar · {error}"));
        drop(backend);
        cx.notify()
    }

    fn unpin(&mut self, kind: &str, cx: &mut Context<Self>) {
        let mut backend = self.backend.lock();
        backend.rules.pin(kind, None);
        self.status = backend
            .rules
            .save(&self.dir)
            .err()
            .map(|error| format!("No se pudo guardar · {error}"));
        drop(backend);
        cx.notify()
    }
}

fn preset_cell(preset: &Preset, equipped: bool) -> Div {
    let title = if preset.name.trim().is_empty() {
        format!("Config {}", preset.slot)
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
        .bg(rgb(if equipped { RAISED } else { TOUCHSTONE }))
        .child(
            div()
                .flex()
                .justify_between()
                .child(register(
                    format!("CONFIG {}", preset.slot),
                    9.,
                    PLATINUM_DEEP,
                ))
                .when(equipped, |row| {
                    row.child(hallmark("EQUIPADA", TOUCHSTONE, rgb(GOLD)))
                }),
        )
        .child(mark(title, 19., PLATINUM))
        .child(register(
            preset.warframe.clone().unwrap_or_else(|| "—".into()),
            10.,
            PLATINUM_DIM,
        ))
        .child(register(preset.weapons(), 9., PLATINUM_DEEP))
}

impl Render for ArsenalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (loadouts, rules) = {
            let backend = self.backend.lock();
            (backend.loadouts.clone(), backend.rules.clone())
        };
        let mut sheet = div().flex().flex_col().gap(px(18.)).child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(32.))
                .child(mark("ARSENAL", 44., PLATINUM))
                .child(div().max_w(px(380.)).child(prose(
                    "Tus configuraciones guardadas y cuál usas en cada tipo de misión. Al cargar una misión, Vigía te dice cuál toca; nunca la cambia por ti.",
                ))),
        );
        if loadouts.presets.is_empty() {
            return sheet.child(div().py(px(28.)).child(prose(
                "Aún no hay configuraciones. Se leen del inventario al sincronizar con el acceso Completo y Warframe abierto.",
            )));
        }
        let mut grid = div().flex().flex_col().gap(px(1.)).p(px(1.)).bg(rgb(RULE));
        for line in loadouts.presets.chunks(4) {
            let mut row = div().flex().gap(px(1.));
            for preset in line {
                row = row.child(preset_cell(preset, loadouts.current == Some(preset.slot)));
            }
            for _ in line.len()..4 {
                row = row.child(div().flex_1().bg(rgb(TOUCHSTONE)));
            }
            grid = grid.child(row);
        }
        sheet = sheet.child(grid).child(
            div()
                .pt(px(10.))
                .flex()
                .items_end()
                .justify_between()
                .child(mark("POR TIPO DE MISIÓN", 24., PLATINUM))
                .child(div().max_w(px(380.)).child(prose(
                    "Aprendida: la que llevabas en las misiones de ese tipo. Fíjala con las flechas; AUTO vuelve a lo aprendido.",
                ))),
        );
        let mut table = div().flex().flex_col().gap(px(1.)).p(px(1.)).bg(rgb(RULE));
        for kind in rules.kinds() {
            let suggestion = rules.suggest(&kind);
            let (label, reason, color) = match suggestion {
                Some(s) => (
                    loadouts
                        .get(s.slot)
                        .map_or_else(|| format!("Config {}", s.slot), Preset::label),
                    match s.reason {
                        Reason::Pinned => "FIJADA".to_owned(),
                        Reason::Learned(n) => format!("APRENDIDA ×{n}"),
                    },
                    PLATINUM,
                ),
                None => ("Sin datos todavía".into(), String::new(), PLATINUM_DEEP),
            };
            let pinned = matches!(suggestion.map(|s| s.reason), Some(Reason::Pinned));
            let (back, forward, auto) = (kind.clone(), kind.clone(), kind.clone());
            table = table.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .px(px(14.))
                    .py(px(8.))
                    .bg(rgb(TOUCHSTONE))
                    .child(div().w(px(170.)).flex_none().child(register(
                        mission::kind_name(&kind).to_uppercase(),
                        10.,
                        PLATINUM_DIM,
                    )))
                    .child(div().flex_1().min_w(px(0.)).child(mark(label, 14., color)))
                    .child(div().w(px(110.)).flex_none().child(register(
                        reason,
                        9.,
                        if pinned { GOLD } else { PLATINUM_DEEP },
                    )))
                    .child(
                        stamp(SharedString::from(format!("back-{kind}")), "‹")
                            .on_click(cx.listener(move |v, _, _, cx| v.step(&back, -1, cx))),
                    )
                    .child(
                        stamp(SharedString::from(format!("next-{kind}")), "›")
                            .on_click(cx.listener(move |v, _, _, cx| v.step(&forward, 1, cx))),
                    )
                    .child(div().w(px(62.)).flex_none().when(pinned, |cell| {
                        cell.child(
                            stamp(SharedString::from(format!("auto-{kind}")), "AUTO")
                                .on_click(cx.listener(move |v, _, _, cx| v.unpin(&auto, cx))),
                        )
                    })),
            );
        }
        sheet = sheet.child(table);
        if let Some(status) = &self.status {
            sheet = sheet.child(register(status.clone(), 10., OXBLOOD));
        }
        sheet
    }
}
