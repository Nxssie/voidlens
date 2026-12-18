//! AJUSTES: the access level (through the collection's own access panel), ducats, the price floor
//! of the sellable value, where `EE.log` is, and updates.

use crate::{
    backend::Shared,
    desktop::*,
    ee_log,
    pages::{self, note, prose, section, setting, switch},
    settings::{MAX_PRICE_FLOOR, Settings},
    updater::{self, Phase, UpdateChanged, Updater},
};
use gpui::{prelude::*, *};
use std::path::PathBuf;

pub enum SettingsEvent {
    /// The player asked to change the access level: the collection opens its panel.
    OpenAccess,
    /// A choice the collection draws with changed.
    Changed,
}

pub struct SettingsView {
    dir: PathBuf,
    backend: Shared,
    updater: Entity<Updater>,
    /// The `EE.log` path being typed, saved only when confirmed.
    draft: String,
    field: FocusHandle,
    saved_note: Option<(String, u32)>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        dir: PathBuf,
        backend: Shared,
        updater: Entity<Updater>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&updater, |_, _, _: &UpdateChanged, cx| cx.notify())
            .detach();
        let draft = backend
            .lock()
            .settings
            .ee_log
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        Self {
            dir,
            backend,
            updater,
            draft,
            field: cx.focus_handle(),
            saved_note: None,
        }
    }

    fn settings(&self) -> Settings {
        self.backend.lock().settings.clone()
    }

    /// Change one choice, save the file and tell the collection.
    fn update(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        let result = {
            let mut backend = self.backend.lock();
            change(&mut backend.settings);
            backend.settings.save(&self.dir)
        };
        if let Err(error) = result {
            self.saved_note = Some((
                format!("No se pudo guardar el ajuste · {error}"),
                palette().oxblood,
            ));
        }
        cx.emit(SettingsEvent::Changed);
        cx.notify();
    }

    fn save_path(&mut self, cx: &mut Context<Self>) {
        let typed = self.draft.trim().to_owned();
        let path = (!typed.is_empty()).then(|| PathBuf::from(&typed));
        let exists = path.as_ref().is_some_and(|p| p.is_file());
        self.update(cx, |s| s.ee_log = path.clone());
        if self
            .saved_note
            .as_ref()
            .is_none_or(|(_, c)| *c != palette().oxblood)
        {
            self.saved_note = Some(match (&path, exists) {
                (None, _) => (
                    "Ruta borrada: se usará la detección automática al reiniciar Void Lens.".into(),
                    palette().platinum,
                ),
                (Some(_), true) => (
                    "Ruta guardada. Se aplica al reiniciar Void Lens.".into(),
                    palette().platinum,
                ),
                (Some(_), false) => (
                    "Ruta guardada, pero ese archivo no existe todavía. Se aplica al reiniciar Void Lens."
                        .into(),
                    palette().gold,
                ),
            });
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        cx.stop_propagation();
        match key.key.as_str() {
            "v" if key.modifiers.control => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.draft
                        .push_str(text.lines().next().unwrap_or_default().trim());
                }
            }
            "u" if key.modifiers.control => self.draft.clear(),
            "backspace" => {
                self.draft.pop();
            }
            "enter" => return self.save_path(cx),
            "escape" => {
                self.draft = self
                    .settings()
                    .ee_log
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            }
            _ if key.modifiers.control || key.modifiers.alt || key.modifiers.platform => return,
            _ => match &key.key_char {
                Some(text) if self.draft.len() < 1024 => self.draft.push_str(text),
                _ => return,
            },
        }
        cx.notify();
    }

    fn theme_picker(&self, selected: Theme, narrow: bool, cx: &mut Context<Self>) -> Div {
        let options = [
            (Theme::Orbiter, "Orbiter"),
            (Theme::Orokin, "Orokin"),
            (Theme::Tenno, "Tenno"),
        ];
        div()
            .flex()
            .when(narrow, |row| row.flex_wrap().gap(px(6.)))
            .when(!narrow, |row| row.gap(px(8.)))
            .children(options.map(|(choice, label)| {
                let active = selected == choice;
                let text = if active {
                    format!("◆ {label}")
                } else {
                    label.to_owned()
                };
                stamp(label, text)
                    .when(active, |button| {
                        button
                            .border_color(rgb(palette().gold))
                            .text_color(rgb(palette().gold))
                    })
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !active {
                            apply(choice);
                            view.update(cx, |settings| settings.theme = choice);
                            cx.refresh_windows();
                        }
                    }))
            }))
    }

    fn path_field(&self, narrow: bool, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let focused = self.field.is_focused(window);
        let placeholder = ee_log::detected().display().to_string();
        div()
            .id("ee-log-field")
            .track_focus(&self.field)
            .on_key_down(cx.listener(Self::key))
            .on_click(cx.listener(|v, _, window, cx| {
                window.focus(&v.field);
                cx.notify()
            }))
            .when(narrow, |field| field.w_full())
            .when(!narrow, |field| field.flex_1())
            .min_w_0()
            .h(px(38.))
            .flex()
            .items_center()
            .px(px(12.))
            .bg(rgb(palette().well))
            .border_1()
            .border_color(rgb(if focused {
                palette().platinum_dim
            } else {
                palette().rule_control
            }))
            .cursor_text()
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(px(12.))
                    .font_family(REGISTER)
                    .whitespace_nowrap()
                    .child(if self.draft.is_empty() {
                        div()
                            .text_color(rgb(palette().platinum_deep))
                            .child(format!("Automática · {placeholder}"))
                    } else {
                        div()
                            .text_color(rgb(palette().platinum))
                            .child(self.draft.clone())
                    })
                    .when(focused, |text| {
                        text.child(
                            div()
                                .flex_none()
                                .w(px(1.))
                                .h(px(15.))
                                .bg(rgb(palette().platinum)),
                        )
                    }),
            )
    }

    fn updates(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let phase = self.updater.read(cx).phase.clone();
        let (text, color) = match &phase {
            Phase::Idle => (
                "Sin comprobar en esta sesión.".to_owned(),
                palette().platinum_deep,
            ),
            Phase::Checking => (
                "Consultando las versiones publicadas…".to_owned(),
                palette().platinum_dim,
            ),
            Phase::NoReleases => (
                "Sin versiones publicadas.".to_owned(),
                palette().platinum_dim,
            ),
            Phase::UpToDate(version) => (
                format!("Void Lens está al día. Última versión publicada: {version}."),
                palette().platinum,
            ),
            Phase::Incomplete(version, _) => (
                format!(
                    "La versión {version} no trae {} con su suma SHA-256: no se puede instalar desde aquí.",
                    updater::ASSET
                ),
                palette().gold,
            ),
            Phase::Offered(offer) => (
                format!(
                    "Hay una versión nueva: {}{}. Se descarga solo si lo pides.",
                    offer.version,
                    if offer.size > 0 {
                        format!(" · {:.1} MB", offer.size as f64 / 1_048_576.)
                    } else {
                        String::new()
                    }
                ),
                palette().gold,
            ),
            Phase::Installing(offer) => (
                format!("Descargando y verificando {}…", offer.version),
                palette().gold,
            ),
            Phase::Installed(version) => (
                format!("Void Lens {version} instalado y verificado. Reinicia para usarlo."),
                palette().gold,
            ),
            Phase::Failed(error) => (
                format!("No se pudo actualizar · {error}"),
                palette().oxblood,
            ),
        };
        let page = match &phase {
            Phase::Offered(offer) | Phase::Installing(offer) => Some(offer.page.clone()),
            Phase::Incomplete(_, page) => Some(page.clone()),
            _ => None,
        }
        .filter(|page| !page.is_empty());
        let updater = self.updater.clone();
        let mut actions = div()
            .flex()
            .when(narrow, |row| row.flex_wrap())
            .items_center()
            .gap(px(10.));
        if !matches!(phase, Phase::Checking | Phase::Installing(_)) {
            let updater = updater.clone();
            actions = actions.child(
                stamp("check-now", "COMPROBAR AHORA")
                    .on_click(move |_, _, cx| updater.update(cx, |u, cx| u.check(cx))),
            );
        }
        if let Phase::Offered(offer) = &phase {
            let updater = updater.clone();
            actions = actions.child(
                stamp("install", format!("DESCARGAR E INSTALAR {}", offer.version))
                    .on_click(move |_, _, cx| updater.update(cx, |u, cx| u.install(cx))),
            );
        }
        if matches!(phase, Phase::Installed(_)) {
            let updater = updater.clone();
            actions = actions.child(
                stamp("restart", "REINICIAR VOID LENS")
                    .on_click(move |_, _, cx| updater.update(cx, |u, cx| u.restart(cx))),
            );
        }
        let page = page.unwrap_or_else(|| updater::RELEASES_PAGE.to_owned());
        actions = actions
            .child(stamp("releases", "VER VERSIONES").on_click(move |_, _, cx| cx.open_url(&page)));
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(16.))
            .py(px(12.))
            .bg(rgb(palette().plate))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(register(
                        format!("VERSIÓN {}", updater::CURRENT),
                        9.,
                        palette().platinum,
                    ))
                    .child(register(
                        format!("· RELEASES {}*", updater::TAG_PREFIX),
                        9.,
                        palette().platinum_deep,
                    )),
            )
            .child(note(text, color))
            .child(actions)
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let narrow = compact(width);
        let settings = self.settings();
        let floor = settings.floor();
        let (path, source) = ee_log::resolved();
        let access = settings.access;
        let stepper = div()
            .flex()
            .when(narrow, |row| row.flex_wrap())
            .items_center()
            .border_1()
            .border_color(rgb(palette().rule_control))
            .bg(rgb(palette().well))
            .child(
                div()
                    .id("floor-down")
                    .cursor_pointer()
                    .px(px(12.))
                    .py(px(7.))
                    .hover(|s| s.bg(rgb(palette().raised)))
                    .child(register("−", 11., palette().platinum))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.update(cx, |s| s.price_floor = floor.saturating_sub(1))
                    })),
            )
            .child(div().w(px(92.)).flex().justify_center().child(register(
                if floor == 0 {
                    "SIN SUELO".to_owned()
                } else {
                    format!("{floor} PL")
                },
                9.,
                if floor == 0 {
                    palette().platinum_deep
                } else {
                    palette().platinum
                },
            )))
            .child(
                div()
                    .id("floor-up")
                    .cursor_pointer()
                    .px(px(12.))
                    .py(px(7.))
                    .hover(|s| s.bg(rgb(palette().raised)))
                    .child(register("+", 11., palette().platinum))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.update(cx, |s| s.price_floor = (floor + 1).min(MAX_PRICE_FLOOR))
                    })),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(pages::head(
                width,
                "AJUSTES",
                "Se guardan en settings.json, junto a la colección, en esta máquina. Nada sale de ella.",
            ))
            .child(setting(
                width,
                "TEMA",
                "El tema se aplica al instante a la ventana principal y a los overlays del juego.",
                self.theme_picker(settings.theme, narrow, cx),
            ))
            .child(
                section("I", "ACCESO A WARFRAME").child(setting(
                    width,
                    "NIVEL DE ACCESO",
                    match access {
                        Some(access) => format!("{} · {}", access.name(), access.boundary()),
                        None => "Sin confirmar: Void Lens no observa el juego hasta que elijas un nivel."
                            .to_owned(),
                    },
                    stamp("change-access", "CAMBIAR ACCESO").on_click(
                        cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::OpenAccess)),
                    ),
                )),
            )
            .child(
                section("II", "TASACIÓN")
                    .child(setting(
                        width,
                        "OCULTAR DUCADOS",
                        "Quita las cifras en ducados del registro cuando solo te importa el platino.",
                        switch("hide-ducats", settings.hide_ducats).on_click(cx.listener(
                            |v, _, _, cx| v.update(cx, |s| s.hide_ducats = !s.hide_ducats),
                        )),
                    ))
                    .child(setting(
                        width,
                        "POOL DE LA SQUAD",
                        "Al cargar una fisura, enseña sobre el juego las cinco mejores recompensas de las reliquias de la squad, con su probabilidad y su valor.",
                        switch("squad-pool", settings.squad_pool).on_click(cx.listener(
                            |v, _, _, cx| v.update(cx, |s| s.squad_pool = !s.squad_pool),
                        )),
                    ))
                    .child(setting(
                        width,
                        "SUELO DE PRECIO",
                        format!(
                            "El valor de los duplicados deja fuera las piezas que se cotizan por debajo de este precio: lo que nadie compra suelto no es vendible. Hasta {MAX_PRICE_FLOOR} pl."
                        ),
                        stepper,
                    )),
            )
            .child(
                section("III", "REGISTRO DEL JUEGO")
                    .child(prose(
                        "Void Lens busca EE.log en las rutas habituales de Steam. Si tu Warframe está en otra biblioteca o en otro lanzador, escribe aquí la ruta completa. La variable VOIDLENS_EE_LOG, si existe, tiene prioridad.",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(10.))
                            .child(self.path_field(narrow, window, cx))
                            .child(
                                stamp("save-path", "GUARDAR RUTA")
                                    .on_click(cx.listener(|v, _, _, cx| v.save_path(cx))),
                            )
                            .child(stamp("detect-path", "USAR DETECCIÓN").on_click(
                                cx.listener(|v, _, _, cx| {
                                    v.draft.clear();
                                    v.save_path(cx)
                                }),
                            )),
                    )
                    .child(note(
                        format!(
                            "En uso ahora: {} ({}) · {}",
                            path.display(),
                            source.label(),
                            if path.is_file() {
                                "encontrado"
                            } else {
                                "no existe"
                            }
                        ),
                        if path.is_file() { palette().platinum_dim } else { palette().gold },
                    ))
                    .when_some(self.saved_note.clone(), |section, (text, color)| {
                        section.child(note(text, color))
                    }),
            )
            .child(
                section("IV", "ACTUALIZACIONES")
                    .child(setting(
                        width,
                        "COMPROBAR AL ABRIR",
                        "Consulta las versiones publicadas de Void Lens en GitHub una vez por sesión. Nunca descarga sin preguntar.",
                        switch("auto-update", settings.check_updates).on_click(cx.listener(
                            |v, _, _, cx| v.update(cx, |s| s.check_updates = !s.check_updates),
                        )),
                    ))
                    .child(self.updates(narrow, cx)),
            )
    }
}
