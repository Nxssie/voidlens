//! The squad pool: a click-through slip at the right of the game window, shown for a few seconds
//! as a fissure loads, with the best rewards the squad's relics can turn up, their odds and what
//! they fetch. It never takes focus or a click.

use crate::{
    overlay_window::{WindowRect, click_through},
    relic_plan::{self, Pool, Rarity},
    theme::*,
};
use gpui::{prelude::*, *};

const CLASS: &str = "voidlens-pool";
const WIDTH: f32 = 440.;
const TOP: usize = 5;
const LINE: f32 = 26.;
const HEAD: f32 = 58.;

pub struct PoolSlip {
    pool: Pool,
}

fn rarity_color(rarity: Rarity) -> u32 {
    match rarity {
        Rarity::Common if current() == Theme::Tenno => 0x774624,
        Rarity::Uncommon if current() == Theme::Tenno => 0x495568,
        Rarity::Common => 0xd69565,
        Rarity::Uncommon => 0xb8bec8,
        Rarity::Rare => palette().gold,
    }
}

impl Render for PoolSlip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut slip = panel(false)
            .size_full()
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(14.))
            .py(px(10.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(register(
                        tr!("RELIQUIAS DEL ESCUADRÓN", "SQUAD RELICS"),
                        10.,
                        palette().platinum_deep,
                    ))
                    .child(register(
                        trf!(
                            "MEJOR OPCIÓN ≈ {} pl",
                            "BEST PICK ≈ {} pl",
                            relic_plan::plat(self.pool.best_pick)
                        ),
                        10.,
                        palette().gold,
                    )),
            )
            .child(
                div().pb(px(4.)).overflow_hidden().child(register(
                    self.pool
                        .relics
                        .iter()
                        .map(|relic| crate::names::item(relic))
                        .collect::<Vec<_>>()
                        .join(" · "),
                    8.,
                    palette().platinum_deep,
                )),
            );
        for line in self.pool.lines.iter().take(TOP) {
            slip = slip.child(
                div()
                    .h(px(LINE - 2.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(7.))
                            .when(current() == Theme::Orokin, |d| d.rounded_full())
                            .flex_none()
                            .bg(rgb(rarity_color(line.rarity))),
                    )
                    .child(
                        div().flex_1().min_w(px(0.)).overflow_hidden().child(
                            mark(
                                crate::names::item(&line.name).replace(" Blueprint", " BP"),
                                12.,
                                palette().platinum,
                            )
                            .truncate(),
                        ),
                    )
                    .child(div().w(px(36.)).flex_none().child(register(
                        format!("{:.0}%", line.chance),
                        9.,
                        palette().platinum_dim,
                    )))
                    .child(
                        div().w(px(50.)).flex_none().child(register(
                            line.platinum
                                .map_or_else(|| "—".into(), |p| format!("{p} pl")),
                            11.,
                            palette().gold,
                        )),
                    )
                    .child(
                        div().w(px(44.)).flex_none().child(register(
                            line.ducats
                                .map_or_else(|| "—".into(), |d| format!("{d} duc.")),
                            9.,
                            palette().platinum_dim,
                        )),
                    ),
            );
        }
        slip
    }
}

fn placement(game: WindowRect, lines: usize) -> WindowRect {
    let width = (WIDTH as u32).min(game.width);
    let height = (HEAD + LINE * lines as f32 + 12.) as u32;
    WindowRect {
        x: game.x + game.width.saturating_sub(width) as i32 - (game.width as f32 * 0.02) as i32,
        // Below the squad's names and scores at the top right, which run lower with four players.
        y: game.y + (game.height as f32 * 0.45).round() as i32,
        width,
        height,
    }
}

pub fn show(cx: &mut App, game: WindowRect, pool: Pool) -> anyhow::Result<WindowHandle<PoolSlip>> {
    let rect = placement(game, pool.lines.len().min(TOP));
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
        |_, cx| cx.new(|_| PoolSlip { pool }),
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
        log::warn!("No se pudo configurar la ventana del pool de la squad");
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    })
    .detach();
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_slip_sits_at_the_right_below_the_squad_scores() {
        let game = WindowRect {
            x: 1920,
            y: 0,
            width: 2560,
            height: 1440,
        };
        let rect = placement(game, 5);
        assert_eq!(rect.x + rect.width as i32, 1920 + 2560 - 51);
        assert_eq!(rect.y, 648);
        assert_eq!(rect.height, 200);
    }
}
