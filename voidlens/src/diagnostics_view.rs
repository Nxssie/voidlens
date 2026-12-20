//! DIAGNÓSTICO: what each subsystem says right now, the stages of the last inventory acquisition,
//! and a scrubbed fault report to copy or save.

use crate::{
    backend::{self, Shared},
    collection::{Monitor, PricesState, SyncState, access_name},
    desktop::*,
    ee_log,
    pages::{self, note, prose, section, state_chip},
    report::{self, Row, Stage, State},
    settings::Access,
    watcher::Idle,
};
use gpui::{prelude::*, *};
use std::{path::PathBuf, time::Duration};
use warframe_acquisition::CatalogLoadSource;

/// What the collection window knows and the backend does not: the log follower's word, the
/// overlay, the price dump and the history requests. Handed over each time the page is drawn.
#[derive(Clone, Debug)]
pub struct Signals {
    pub monitor: Monitor,
    pub idle: Idle,
    pub overlay: bool,
    pub prices: PricesState,
    pub sync_line: SyncState,
    pub syncing: bool,
    pub histories: usize,
    pub history_failures: usize,
    pub parts: usize,
    pub copies: u64,
}

impl Default for Signals {
    fn default() -> Self {
        Self {
            monitor: Monitor::PreparingReader,
            idle: Idle::Standby,
            overlay: false,
            prices: PricesState::Empty,
            sync_line: SyncState::LoadingCatalog,
            syncing: false,
            histories: 0,
            history_failures: 0,
            parts: 0,
            copies: 0,
        }
    }
}

/// What the page looks up on the machine itself, off the window's thread.
#[derive(Clone, Debug, Default)]
struct Probe {
    tesseract: bool,
    game_window: bool,
    game_process: bool,
}

enum Outcome {
    Copied,
    Saved(PathBuf),
    SaveFailed(String),
}

impl Outcome {
    fn text(&self) -> String {
        match self {
            Self::Copied => tr!(
                "Informe copiado al portapapeles. Sin rutas personales, direcciones ni secretos.",
                "Report copied to clipboard. No personal paths, addresses or secrets."
            )
            .to_owned(),
            Self::Saved(path) => trf!(
                "Informe guardado en {}",
                "Report saved to {}",
                path.display()
            ),
            Self::SaveFailed(error) => trf!(
                "No se pudo guardar el informe · {error}",
                "Could not save the report · {error}"
            ),
        }
    }

    fn color(&self) -> u32 {
        match self {
            Self::SaveFailed(_) => palette().oxblood,
            _ => palette().platinum,
        }
    }
}

pub struct DiagnosticsView {
    dir: PathBuf,
    backend: Shared,
    signals: Signals,
    probe: Option<Probe>,
    probing: bool,
    outcome: Option<Outcome>,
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
            None => tr!(
                "Sin nivel de acceso confirmado",
                "No access level confirmed"
            ),
            Some(_) => tr!(
                "Apagado · el acceso Compañero no lee el juego",
                "Off · Companion access does not read the game"
            ),
        };
        let row = |label, state, message: String| Row {
            label,
            state,
            message,
        };
        let mut rows = Vec::new();

        let (path, source) = ee_log::resolved();
        rows.push(if !watches {
            row(
                tr!("Lector de EE.log", "EE.log reader"),
                State::Off,
                off_reason.into(),
            )
        } else if s.idle == Idle::ListeningLog {
            row(
                tr!("Lector de EE.log", "EE.log reader"),
                State::Ready,
                trf!(
                    "Escuchando {} ({})",
                    "Listening to {} ({})",
                    path.display(),
                    source.label()
                ),
            )
        } else if path.is_file() {
            row(
                tr!("Lector de EE.log", "EE.log reader"),
                State::Idle,
                trf!(
                    "{} · {} ({})",
                    "{} · {} ({})",
                    s.idle.text(),
                    path.display(),
                    source.label()
                ),
            )
        } else {
            row(
                tr!("Lector de EE.log", "EE.log reader"),
                State::Degraded,
                trf!(
                    "No se encuentra {} ({}). Indica la ruta en Ajustes.",
                    "{} ({}) not found. Set the path in Settings.",
                    path.display(),
                    source.label()
                ),
            )
        });

        let probe = self.probe.clone();
        rows.push(if !watches {
            row(
                tr!("Captura de recompensas", "Reward capture"),
                State::Off,
                off_reason.into(),
            )
        } else if std::env::var_os("DISPLAY").is_none() {
            row(
                tr!("Captura de recompensas", "Reward capture"),
                State::Failed,
                tr!(
                    "Sin servidor X11 (DISPLAY): la captura y el overlay lo necesitan",
                    "No X11 server (DISPLAY): capture and the overlay need it"
                )
                .into(),
            )
        } else if let Some(probe) = probe {
            if !probe.tesseract {
                row(
                    tr!("Captura de recompensas", "Reward capture"),
                    State::Failed,
                    tr!(
                        "No se encuentra tesseract en el PATH: el OCR no puede leer las tarjetas",
                        "tesseract not found in PATH: OCR cannot read the cards"
                    )
                    .into(),
                )
            } else if s.monitor.overlay_problem() {
                row(
                    tr!("Captura de recompensas", "Reward capture"),
                    State::Degraded,
                    s.monitor.text(),
                )
            } else if s.overlay {
                row(
                    tr!("Captura de recompensas", "Reward capture"),
                    State::Ready,
                    tr!(
                        "Leyendo una pantalla de recompensas",
                        "Reading a reward screen"
                    )
                    .into(),
                )
            } else if probe.game_window {
                row(
                    tr!("Captura de recompensas", "Reward capture"),
                    State::Ready,
                    tr!(
                        "Ventana de Warframe localizada · tesseract disponible",
                        "Warframe window found · tesseract available"
                    )
                    .into(),
                )
            } else {
                row(
                    tr!("Captura de recompensas", "Reward capture"),
                    State::Idle,
                    tr!(
                        "tesseract disponible · sin ventana de Warframe visible",
                        "tesseract available · no visible Warframe window"
                    )
                    .into(),
                )
            }
        } else {
            row(
                tr!("Captura de recompensas", "Reward capture"),
                State::Idle,
                tr!(
                    "Comprobando tesseract y la ventana del juego…",
                    "Checking tesseract and the game window…"
                )
                .into(),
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
                tr!("Catálogo de objetos", "Item catalog"),
                if source == CatalogLoadSource::StaleCache {
                    State::Degraded
                } else {
                    State::Ready
                },
                trf!(
                    "{} · descargado {}",
                    "{} · downloaded {}",
                    match source {
                        CatalogLoadSource::Network => {
                            tr!("Recién descargado de WFCD", "Freshly downloaded from WFCD")
                        }
                        CatalogLoadSource::FreshCache => {
                            tr!("Copia local del día", "Today's local copy")
                        }
                        CatalogLoadSource::StaleCache => {
                            tr!(
                                "Copia local caducada: sin red",
                                "Stale local copy: no network"
                            )
                        }
                    },
                    report::utc_civil(Duration::from_secs(fetched))
                ),
            ),
            None if matches!(&s.sync_line, SyncState::LoadingCatalog) => row(
                tr!("Catálogo de objetos", "Item catalog"),
                State::Idle,
                tr!("Cargando el catálogo de WFCD…", "Loading the WFCD catalog…").into(),
            ),
            None => row(
                tr!("Catálogo de objetos", "Item catalog"),
                State::Failed,
                s.sync_line.text(),
            ),
        });

        rows.push(match &s.prices {
            PricesState::Dated(date) => row(
                tr!("Precios de la colección", "Collection prices"),
                State::Ready,
                trf!(
                    "Resumen diario de warframe.market del {}",
                    "Daily warframe.market summary from {}",
                    crate::collection::dump_date(date)
                ),
            ),
            PricesState::Empty | PricesState::Loading => row(
                tr!("Precios de la colección", "Collection prices"),
                State::Idle,
                tr!(
                    "Cargando el resumen de precios…",
                    "Loading the price summary…"
                )
                .into(),
            ),
            PricesState::Error(error) => row(
                tr!("Precios de la colección", "Collection prices"),
                State::Failed,
                error.clone(),
            ),
        });

        rows.push(match (s.histories, s.history_failures) {
            (0, 0) => row(
                tr!("Mercado", "Market"),
                State::Idle,
                tr!(
                    "Sin consultas de historial todavía",
                    "No price-history lookups yet"
                )
                .into(),
            ),
            (0, failed) => row(
                tr!("Mercado", "Market"),
                State::Failed,
                trf!(
                    "{failed} consultas de historial fallidas: warframe.market no responde",
                    "{failed} price-history lookups failed: warframe.market is not responding"
                ),
            ),
            (ok, 0) => row(
                tr!("Mercado", "Market"),
                State::Ready,
                trf!(
                    "{ok} historiales de precio cargados",
                    "{ok} price histories loaded"
                ),
            ),
            (ok, failed) => row(
                tr!("Mercado", "Market"),
                State::Degraded,
                trf!(
                    "{ok} historiales cargados · {failed} fallidos",
                    "{ok} histories loaded · {failed} failed"
                ),
            ),
        });

        rows.push(if access != Some(Access::Full) {
            row(
                tr!("Sincronización", "Sync"),
                State::Off,
                tr!("Necesita el acceso Completo", "Requires Full access").into(),
            )
        } else if s.syncing {
            row(
                tr!("Sincronización", "Sync"),
                State::Idle,
                tr!("Sincronizando…", "Syncing…").into(),
            )
        } else if matches!(&s.sync_line, SyncState::Failed(_)) {
            row(
                tr!("Sincronización", "Sync"),
                State::Failed,
                s.sync_line.text(),
            )
        } else if matches!(&s.sync_line, SyncState::Synced { .. }) {
            row(
                tr!("Sincronización", "Sync"),
                State::Ready,
                s.sync_line.text(),
            )
        } else {
            let waiting = if self.probe.as_ref().is_some_and(|p| p.game_process) {
                tr!(
                    "Warframe abierto · sincroniza en cuanto la sesión esté lista",
                    "Warframe running · syncs as soon as the session is ready"
                )
            } else {
                tr!(
                    "Esperando a que se abra Warframe",
                    "Waiting for Warframe to open"
                )
            };
            row(tr!("Sincronización", "Sync"), State::Idle, waiting.into())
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
            tr!("Inventario", "Inventory"),
            state,
            inventory_line(s.parts, s.copies, last.as_deref()),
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
            access: access_name(settings.access).into(),
            settings: vec![
                trf!(
                    "EE.log: {} ({})",
                    "EE.log: {} ({})",
                    path.display(),
                    source.label()
                ),
                trf!(
                    "Ocultar ducados: {}",
                    "Hide ducats: {}",
                    yes(settings.hide_ducats)
                ),
                trf!(
                    "Suelo de precio: {} pl",
                    "Price floor: {} pl",
                    settings.floor()
                ),
                trf!(
                    "Comprobar actualizaciones: {}",
                    "Check for updates: {}",
                    yes(settings.check_updates)
                ),
            ],
            log_tail: crate::logging::error_tail(&self.dir),
        };
        report::assemble(&meta, &self.rows(), &self.stages())
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.report_text()));
        self.outcome = Some(Outcome::Copied);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        match report::save(&self.dir, &self.report_text()) {
            Ok(path) => {
                self.outcome = Some(Outcome::Saved(path.clone()));
                self.saved = Some(path);
            }
            Err(error) => self.outcome = Some(Outcome::SaveFailed(error.to_string())),
        }
        cx.notify();
    }
}

fn inventory_line(parts: usize, copies: u64, last: Option<&str>) -> String {
    let last = last.unwrap_or_else(|| tr!("nunca", "never"));
    trf!(
        "{parts} piezas Prime registradas · {copies} copias · última sincronización: {last}",
        "{parts} Prime parts recorded · {copies} copies · last sync: {last}"
    )
}

fn yes(on: bool) -> &'static str {
    if on {
        tr!("sí", "yes")
    } else {
        tr!("no", "no")
    }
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
                        Some(Access::Full) => tr!(
                            "Aún no se ha intentado ninguna adquisición en esta sesión.",
                            "No acquisition has been attempted yet this session."
                        ),
                        _ => tr!(
                            "La adquisición del inventario solo existe con el acceso Completo.",
                            "Inventory acquisition only exists with Full access."
                        ),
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
                tr!("DIAGNÓSTICO", "DIAGNOSTICS"),
                if faults == 0 {
                    tr!(
                        "Lo que cada parte de Void Lens dice ahora mismo. Ningún subsistema informa de fallos.",
                        "What each part of Void Lens says right now. No subsystem reports failures."
                    )
                    .to_owned()
                } else {
                    trf!(
                        "Lo que cada parte de Void Lens dice ahora mismo. {faults} con incidencias: el informe de abajo las recoge.",
                        "What each part of Void Lens says right now. {faults} with issues: the report below collects them."
                    )
                },
            ))
            .child(
                section("I", tr!("SUBSISTEMAS", "SUBSYSTEMS"))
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
                                        tr!("COMPROBANDO…", "CHECKING…")
                                    } else {
                                        tr!("↻ COMPROBAR DE NUEVO", "↻ CHECK AGAIN")
                                    },
                                )
                                .on_click(cx.listener(|v, _, _, cx| v.reprobe(cx))),
                            )
                            .child(note(
                                tr!(
                                    "Busca tesseract, la ventana y el proceso de Warframe. No lee nada del juego.",
                                    "Checks tesseract, the window and the Warframe process. Reads nothing from the game."
                                ),
                                palette().platinum_deep,
                            )),
                    ),
            )
            .child(section("II", tr!("ÚLTIMA ADQUISICIÓN", "LAST ACQUISITION")).child(stage_table))
            .child(
                section("III", tr!("INFORME DE FALLOS", "FAULT REPORT"))
                    .child(prose(tr!(
                        "Un resumen en texto de esta página para adjuntar a una incidencia. Quita tu carpeta personal, tu usuario, direcciones IP y de correo, el ID de cuenta y el nonce. No incluye EE.log.",
                        "A plain-text summary of this page to attach to an issue. It removes your home folder, user name, IP and email addresses, account ID and nonce. It does not include EE.log."
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                stamp("copy-report", tr!("COPIAR INFORME", "COPY REPORT"))
                                    .on_click(cx.listener(|v, _, _, cx| v.copy(cx))),
                            )
                            .child(
                                stamp(
                                    "save-report",
                                    tr!("GUARDAR EN ARCHIVO", "SAVE TO FILE"),
                                )
                                .on_click(cx.listener(|v, _, _, cx| v.save(cx))),
                            )
                            .when_some(self.saved.clone(), |row, path| {
                                row.child(
                                    stamp("reveal-report", tr!("ABRIR CARPETA", "OPEN FOLDER"))
                                        .on_click(move |_, _, cx| cx.reveal_path(&path)),
                                )
                            })
                            .child(
                                stamp("issues", tr!("ABRIR INCIDENCIAS", "OPEN ISSUES")).on_click(
                                    |_, _, cx| {
                                        cx.open_url(&format!(
                                            "https://github.com/{}/issues",
                                            crate::updater::REPOSITORY
                                        ))
                                    },
                                ),
                            ),
                    )
                    .when_some(self.outcome.as_ref(), |section, outcome| {
                        section.child(note(outcome.text(), outcome.color()))
                    }),
            )
    }
}
