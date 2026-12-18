//! DIAGNÓSTICO: what each subsystem says right now, the stages of the last inventory acquisition,
//! and a scrubbed fault report to copy or save.

use crate::{
    backend::{self, Shared},
    desktop::*,
    ee_log,
    pages::{self, note, prose, section, state_chip},
    report::{self, Row, Stage, State},
    settings::Access,
};
use gpui::{prelude::*, *};
use std::{path::PathBuf, time::Duration};
use warframe_acquisition::CatalogLoadSource;

/// What the collection window knows and the backend does not: the log follower's word, the
/// overlay, the price dump and the history requests. Handed over each time the page is drawn.
#[derive(Clone, Debug, Default)]
pub struct Signals {
    pub monitor: String,
    pub idle: String,
    pub overlay: bool,
    pub prices: String,
    pub sync_line: String,
    pub syncing: bool,
    pub histories: usize,
    pub history_failures: usize,
    pub parts: usize,
    pub copies: u64,
}

/// What the page looks up on the machine itself, off the window's thread.
#[derive(Clone, Debug, Default)]
struct Probe {
    tesseract: bool,
    game_window: bool,
    game_process: bool,
}

pub struct DiagnosticsView {
    dir: PathBuf,
    backend: Shared,
    signals: Signals,
    probe: Option<Probe>,
    probing: bool,
    outcome: Option<(String, u32)>,
    saved: Option<PathBuf>,
}

impl DiagnosticsView {
    pub fn new(dir: PathBuf, backend: Shared, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            dir,
            backend,
            signals: Signals::default(),
            probe: None,
            probing: false,
            outcome: None,
            saved: None,
        };
        view.reprobe(cx);
        view
    }

    pub fn set_signals(&mut self, signals: Signals) {
        self.signals = signals;
    }

    fn reprobe(&mut self, cx: &mut Context<Self>) {
        if self.probing {
            return;
        }
        self.probing = true;
        let task = cx.background_spawn(async move {
            Probe {
                tesseract: on_path("tesseract"),
                game_window: crate::reward_capture::game_rect().is_some(),
                game_process: backend::game_pid().is_some(),
            }
        });
        cx.spawn(async move |this, cx| {
            let probe = task.await;
            let _ = this.update(cx, |view, cx| {
                view.probe = Some(probe);
                view.probing = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn access(&self) -> Option<Access> {
        self.backend.lock().settings.access
    }

    fn rows(&self) -> Vec<Row> {
        let s = &self.signals;
        let access = self.access();
        let watches = access.is_some_and(Access::watches_game);
        let off_reason = match access {
            None => "Sin nivel de acceso confirmado",
            Some(_) => "Apagado · el acceso Compañero no lee el juego",
        };
        let row = |label, state, message: String| Row {
            label,
            state,
            message,
        };
        let mut rows = Vec::new();

        let (path, source) = ee_log::resolved();
        rows.push(if !watches {
            row("Lector de EE.log", State::Off, off_reason.into())
        } else if s.idle.starts_with("Escuchando") {
            row(
                "Lector de EE.log",
                State::Ready,
                format!("Escuchando {} ({})", path.display(), source.label()),
            )
        } else if path.is_file() {
            row(
                "Lector de EE.log",
                State::Idle,
                format!("{} · {} ({})", s.idle, path.display(), source.label()),
            )
        } else {
            row(
                "Lector de EE.log",
                State::Degraded,
                format!(
                    "No se encuentra {} ({}). Indica la ruta en Ajustes.",
                    path.display(),
                    source.label()
                ),
            )
        });

        let probe = self.probe.clone();
        rows.push(if !watches {
            row("Captura de recompensas", State::Off, off_reason.into())
        } else if std::env::var_os("DISPLAY").is_none() {
            row(
                "Captura de recompensas",
                State::Failed,
                "Sin servidor X11 (DISPLAY): la captura y el overlay lo necesitan".into(),
            )
        } else if let Some(probe) = probe {
            if !probe.tesseract {
                row(
                    "Captura de recompensas",
                    State::Failed,
                    "No se encuentra tesseract en el PATH: el OCR no puede leer las tarjetas"
                        .into(),
                )
            } else if s.monitor.contains("Overlay no disponible")
                || s.monitor.contains("paso de clics")
            {
                row("Captura de recompensas", State::Degraded, s.monitor.clone())
            } else if s.overlay {
                row(
                    "Captura de recompensas",
                    State::Ready,
                    "Leyendo una pantalla de recompensas".into(),
                )
            } else if probe.game_window {
                row(
                    "Captura de recompensas",
                    State::Ready,
                    "Ventana de Warframe localizada · tesseract disponible".into(),
                )
            } else {
                row(
                    "Captura de recompensas",
                    State::Idle,
                    "tesseract disponible · sin ventana de Warframe visible".into(),
                )
            }
        } else {
            row(
                "Captura de recompensas",
                State::Idle,
                "Comprobando tesseract y la ventana del juego…".into(),
            )
        });

        let items = self
            .backend
            .lock()
            .items
            .as_ref()
            .map(|(_, source, fetched)| (*source, *fetched));
        rows.push(match items {
            Some((source, fetched)) => row(
                "Catálogo de objetos",
                if source == CatalogLoadSource::StaleCache {
                    State::Degraded
                } else {
                    State::Ready
                },
                format!(
                    "{} · descargado {}",
                    match source {
                        CatalogLoadSource::Network => "Recién descargado de WFCD",
                        CatalogLoadSource::FreshCache => "Copia local del día",
                        CatalogLoadSource::StaleCache => "Copia local caducada: sin red",
                    },
                    report::utc_civil(Duration::from_secs(fetched))
                ),
            ),
            None if s.sync_line.starts_with("Cargando") => row(
                "Catálogo de objetos",
                State::Idle,
                "Cargando el catálogo de WFCD…".into(),
            ),
            None => row("Catálogo de objetos", State::Failed, s.sync_line.clone()),
        });

        rows.push(if s.prices.starts_with("PRECIOS DEL") {
            row(
                "Precios de la colección",
                State::Ready,
                format!(
                    "Resumen diario de warframe.market del {}",
                    s.prices.trim_start_matches("PRECIOS DEL ")
                ),
            )
        } else if s.prices.is_empty() || s.prices.starts_with("Cargando") {
            row(
                "Precios de la colección",
                State::Idle,
                "Cargando el resumen de precios…".into(),
            )
        } else {
            row("Precios de la colección", State::Failed, s.prices.clone())
        });

        rows.push(match (s.histories, s.history_failures) {
            (0, 0) => row(
                "Mercado",
                State::Idle,
                "Sin consultas de historial todavía".into(),
            ),
            (0, failed) => row(
                "Mercado",
                State::Failed,
                format!("{failed} consultas de historial fallidas: warframe.market no responde"),
            ),
            (ok, 0) => row(
                "Mercado",
                State::Ready,
                format!("{ok} historiales de precio cargados"),
            ),
            (ok, failed) => row(
                "Mercado",
                State::Degraded,
                format!("{ok} historiales cargados · {failed} fallidos"),
            ),
        });

        rows.push(if access != Some(Access::Full) {
            row(
                "Sincronización",
                State::Off,
                "Necesita el acceso Completo".into(),
            )
        } else if s.syncing {
            row("Sincronización", State::Idle, "Sincronizando…".into())
        } else if s.sync_line.contains("fallida") {
            row("Sincronización", State::Failed, s.sync_line.clone())
        } else if s.sync_line.starts_with("Inventario sincronizado") {
            row("Sincronización", State::Ready, s.sync_line.clone())
        } else {
            let waiting = if self.probe.as_ref().is_some_and(|p| p.game_process) {
                "Warframe abierto · sincroniza en cuanto la sesión esté lista"
            } else {
                "Esperando a que se abra Warframe"
            };
            row("Sincronización", State::Idle, waiting.into())
        });

        let health = self.health();
        let reader = health.get("game_reader");
        let last = reader
            .and_then(|r| r.get("last_success"))
            .and_then(|v| v.as_str())
            .and_then(|v| v.parse::<u64>().ok())
            .map(|at| report::utc_civil(Duration::from_secs(at)));
        let core_state = reader
            .and_then(|r| r.get("state"))
            .and_then(|v| v.as_str())
            .map(State::from_core);
        let state = match core_state {
            Some(fault @ (State::Failed | State::Degraded)) if access == Some(Access::Full) => {
                fault
            }
            _ if last.is_some() || s.parts > 0 => State::Ready,
            _ => State::Idle,
        };
        rows.push(row(
            "Inventario",
            state,
            format!(
                "{} piezas Prime registradas · {} copias · última sincronización: {}",
                s.parts,
                s.copies,
                last.unwrap_or_else(|| "nunca".into())
            ),
        ));
        rows
    }

    fn health(&self) -> serde_json::Value {
        serde_json::to_value(self.backend.lock().core.health()).unwrap_or_default()
    }

    fn stages(&self) -> Vec<Stage> {
        report::stages(&self.health())
    }

    fn report_text(&self) -> String {
        let settings = self.backend.lock().settings.clone();
        let (path, source) = ee_log::resolved();
        let meta = report::Meta {
            version: crate::updater::CURRENT.into(),
            timestamp: report::utc_civil(report::now()),
            access: settings.access.map_or("sin confirmar", Access::name).into(),
            settings: vec![
                format!("EE.log: {} ({})", path.display(), source.label()),
                format!("Ocultar ducados: {}", yes(settings.hide_ducats)),
                format!("Suelo de precio: {} pl", settings.floor()),
                format!("Comprobar actualizaciones: {}", yes(settings.check_updates)),
            ],
            log_tail: crate::logging::error_tail(&self.dir),
        };
        report::assemble(&meta, &self.rows(), &self.stages())
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.report_text()));
        self.outcome = Some((
            "Informe copiado al portapapeles. Sin rutas personales, direcciones ni secretos."
                .into(),
            palette().platinum,
        ));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        match report::save(&self.dir, &self.report_text()) {
            Ok(path) => {
                self.outcome = Some((
                    format!("Informe guardado en {}", path.display()),
                    palette().platinum,
                ));
                self.saved = Some(path);
            }
            Err(error) => {
                self.outcome = Some((
                    format!("No se pudo guardar el informe · {error}"),
                    palette().oxblood,
                ))
            }
        }
        cx.notify();
    }
}

fn yes(on: bool) -> &'static str {
    if on { "sí" } else { "no" }
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            std::fs::metadata(dir.join(program)).is_ok_and(|meta| {
                meta.is_file()
                    && std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0
            })
        })
    })
}

fn line(label: &'static str, state: State, message: String, narrow: bool) -> Div {
    let name = register(label.to_uppercase(), 9., palette().platinum);
    let message = div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(rgb(palette().platinum_dim))
        .child(message);
    if narrow {
        return div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(12.))
            .py(px(11.))
            .bg(rgb(palette().plate))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(name)
                    .child(state_chip(state)),
            )
            .child(div().min_w_0().child(message));
    }
    div()
        .flex()
        .items_center()
        .gap(px(18.))
        .px(px(16.))
        .py(px(11.))
        .bg(rgb(palette().plate))
        .child(div().flex_none().w(px(190.)).child(name))
        .child(state_chip(state))
        .child(div().flex_1().min_w_0().child(message))
}

impl Render for DiagnosticsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vw = f32::from(window.viewport_size().width);
        let narrow = compact(vw);
        let rows = self.rows();
        let stages = self.stages();
        let faults = rows
            .iter()
            .filter(|r| matches!(r.state, State::Failed | State::Degraded))
            .count();
        let mut table = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(1.))
            .bg(rgb(palette().rule));
        for row in rows {
            table = table.child(line(row.label, row.state, row.message, narrow));
        }
        let mut stage_table = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(1.))
            .bg(rgb(palette().rule));
        if stages.is_empty() {
            stage_table = stage_table.child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .bg(rgb(palette().plate))
                    .child(prose(match self.access() {
                        Some(Access::Full) => {
                            "Aún no se ha intentado ninguna adquisición en esta sesión."
                        }
                        _ => "La adquisición del inventario solo existe con el acceso Completo.",
                    })),
            );
        }
        for stage in stages {
            stage_table = stage_table.child(line(stage.name, stage.state, stage.message, narrow));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(pages::head(
                vw,
                "DIAGNÓSTICO",
                if faults == 0 {
                    "Lo que cada parte de Void Lens dice ahora mismo. Ningún subsistema informa de fallos."
                        .to_owned()
                } else {
                    format!(
                        "Lo que cada parte de Void Lens dice ahora mismo. {faults} con incidencias: el informe de abajo las recoge."
                    )
                },
            ))
            .child(
                section("I", "SUBSISTEMAS")
                    .child(table)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                stamp(
                                    "probe",
                                    if self.probing {
                                        "COMPROBANDO…"
                                    } else {
                                        "↻ COMPROBAR DE NUEVO"
                                    },
                                )
                                .on_click(cx.listener(|v, _, _, cx| v.reprobe(cx))),
                            )
                            .child(note(
                                "Busca tesseract, la ventana y el proceso de Warframe. No lee nada del juego.",
                                palette().platinum_deep,
                            )),
                    ),
            )
            .child(section("II", "ÚLTIMA ADQUISICIÓN").child(stage_table))
            .child(
                section("III", "INFORME DE FALLOS")
                    .child(prose(
                        "Un resumen en texto de esta página para adjuntar a una incidencia. Quita tu carpeta personal, tu usuario, direcciones IP y de correo, el ID de cuenta y el nonce. No incluye EE.log.",
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                stamp("copy-report", "COPIAR INFORME")
                                    .on_click(cx.listener(|v, _, _, cx| v.copy(cx))),
                            )
                            .child(
                                stamp("save-report", "GUARDAR EN ARCHIVO")
                                    .on_click(cx.listener(|v, _, _, cx| v.save(cx))),
                            )
                            .when_some(self.saved.clone(), |row, path| {
                                row.child(stamp("reveal-report", "ABRIR CARPETA").on_click(
                                    move |_, _, cx| cx.reveal_path(&path),
                                ))
                            })
                            .child(stamp("issues", "ABRIR INCIDENCIAS").on_click(
                                |_, _, cx| {
                                    cx.open_url(&format!(
                                        "https://github.com/{}/issues",
                                        crate::updater::REPOSITORY
                                    ))
                                },
                            )),
                    )
                    .when_some(self.outcome.clone(), |section, (text, color)| {
                        section.child(note(text, color))
                    }),
            )
    }
}
