// First, so every module sees `tr!` and `trf!`.
#[macro_use]
mod i18n;
mod about_view;
mod arsenal_view;
mod backend;
mod builds;
mod catalog;
mod chart;
use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowOptions, px, size,
};
mod codex;
mod collection;
mod desktop;
mod diagnostics_view;
mod ee_log;
mod frame;
mod hint_window;
mod instance;
mod inventory;
mod inventory_view;
mod kiosk;
mod kiosk_window;
mod loadouts;
mod logging;
mod market;
mod market_view;
mod mission;
mod names;
mod nodes;
mod overlay_window;
mod pages;
mod pool_window;
mod relic_plan;
mod relics_view;
mod report;
mod reward_capture;
mod reward_set;
mod rivens;
mod rivens_view;
mod settings;
mod settings_view;
mod store;
mod text_field;
mod theme;
mod thumbs;
mod updater;
mod varzia;
mod varzia_view;
mod watcher;

// Share the same matcher, translations and log grammar as the legacy UI.
#[path = "shared/reward_locale.rs"]
mod reward_locale;
#[allow(dead_code, clippy::collapsible_if)]
#[path = "shared/reward_log.rs"]
mod reward_log;
#[allow(dead_code, clippy::manual_is_multiple_of)]
#[path = "shared/reward_ocr.rs"]
mod reward_ocr;

// The Ducat Kiosk's pure pieces: geometry, the EE.log open/close machine, the per-slot reader,
// the scroll tracker and the chip view. Session and poller orchestration live in `kiosk`.
#[path = "shared/kiosk_geometry.rs"]
mod kiosk_geometry;
#[path = "shared/kiosk_log.rs"]
mod kiosk_log;
#[allow(dead_code, clippy::collapsible_if)]
#[path = "shared/kiosk_ocr.rs"]
mod kiosk_ocr;
#[path = "shared/kiosk_scroll.rs"]
mod kiosk_scroll;
#[allow(dead_code)]
#[path = "shared/kiosk_view.rs"]
mod kiosk_view;

mod reward_source {
    use warframe_acquisition::RewardCatalogEntry;
    #[derive(Clone, Copy)]
    pub struct CardCandidates<'a> {
        pub pool: &'a [RewardCatalogEntry],
        pub catalog: &'a [RewardCatalogEntry],
    }
    pub trait VisualRewardSource {
        fn choices(
            &mut self,
            candidates: CardCandidates<'_>,
        ) -> Result<Vec<(String, f32)>, &'static str>;
    }
}

const WINDOW_TITLE: &str = "Void Lens";

fn main() -> anyhow::Result<()> {
    // GPUI chooses the platform at startup. Keep Wayland enabled for other processes.
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_some() {
        use std::os::unix::process::CommandExt;
        return Err(std::process::Command::new(std::env::current_exe()?)
            .args(std::env::args_os().skip(1))
            .env_remove("WAYLAND_DISPLAY")
            .exec()
            .into());
    }
    let dir = store::data_dir()?;
    store::init(&dir)?;
    if store::command(&dir)? {
        return Ok(());
    }
    logging::init(&dir);
    let knocks = match instance::claim(&dir) {
        Ok(instance::Claim::First(instance)) => Some(instance.serve()),
        Ok(instance::Claim::Handed) => {
            log::info!("Void Lens ya estaba abierto: se trae al frente su ventana");
            return Ok(());
        }
        // Without the lock Void Lens still runs; it only loses the guard against a second copy.
        Err(error) => {
            log::warn!("No se pudo comprobar si Void Lens ya estaba abierto: {error}");
            None
        }
    };
    let backend = backend::Shared::open(&dir)?;
    Application::new().run(move |cx: &mut App| {
        desktop::apply(backend.lock().settings.theme);
        names::activate(dir.clone(), backend.lock().settings.language, cx);
        let bounds = Bounds::centered(None, size(px(1110.), px(744.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    app_id: Some("voidlens".into()),
                    window_min_size: Some(size(px(380.), px(420.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some(WINDOW_TITLE.into()),
                        ..Default::default()
                    }),
                    // Void Lens draws its own title strip and border; see `frame`.
                    window_decorations: Some(WindowDecorations::Client),
                    window_background: WindowBackgroundAppearance::Transparent,
                    ..Default::default()
                },
                |window, cx| {
                    // GPUI 0.2.2 only sets WM_NAME (type STRING) when the window is created, so
                    // X11 window managers decode the UTF-8 title as Latin-1 ("VigÃ­a"). Setting it
                    // again also writes _NET_WM_NAME (UTF8_STRING), which is the property they read.
                    window.set_window_title(WINDOW_TITLE);
                    let content =
                        cx.new(|cx| collection::Collection::start(dir, backend, window, cx));
                    cx.new(|_| frame::Frame::new(WINDOW_TITLE, content))
                },
            )
            .expect("No se pudo abrir la colección");
        if let Some(knocks) = knocks {
            cx.spawn(async move |cx| {
                while knocks.recv().await.is_ok() {
                    let _ = window.update(cx, |_, window, _| window.activate_window());
                }
            })
            .detach();
        }
    });
    Ok(())
}

/// Exercise the same OCR and market worker without creating either GPUI window.
fn check_replay(dir: &std::path::Path) -> anyhow::Result<()> {
    use std::time::{Duration, Instant};
    let (tx, rx) = async_channel::unbounded();
    let demo = watcher::start(
        dir.into(),
        warframe_acquisition::RequestPacer::new(),
        tx,
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        None,
    );
    demo.send(())?;
    let deadline = Instant::now() + Duration::from_secs(42);
    let mut last = String::new();
    let mut id = None;
    let mut live = 0;
    while Instant::now() < deadline {
        match rx.try_recv() {
            Ok(watcher::Message::Show(g, _, cards, true)) => {
                if id.is_none() {
                    anyhow::ensure!(cards.len() == 4, "Número de tarjetas inesperado");
                    for card in &cards {
                        println!(
                            "{} · {} pl · {} duc. · {:.0} % · {} copias · set {}",
                            card.name,
                            card.price.map_or_else(|| "—".to_owned(), |p| p.to_string()),
                            card.ducats,
                            card.confidence * 100.,
                            card.owned.map_or_else(|| "?".to_owned(), |n| n.to_string()),
                            card.set
                                .iter()
                                .map(|slot| format!(
                                    "{}{}",
                                    slot.part,
                                    if slot.this { "*" } else { "" }
                                ))
                                .collect::<Vec<_>>()
                                .join("/")
                        );
                    }
                    id = Some(g);
                }
                live = cards.iter().filter(|c| c.live).count();
            }
            Ok(watcher::Message::Status(s)) => last = s,
            Ok(watcher::Message::Hide(g)) if Some(g) == id => {
                println!("{live}/4 ofertas en vivo · cierre confirmado");
                return Ok(());
            }
            _ => std::thread::sleep(Duration::from_millis(40)),
        }
    }
    anyhow::bail!("No se completó el ensayo. Último estado: {last}")
}
