//! The VARZIA side of the RELIQUIAS tab: the relics on sale for Aya now with the parts the player
//! lacks, the rotation that follows, and every set she has sold before.

use crate::{
    backend::Shared,
    collection::{dump_date, prose},
    desktop::*,
    relic_plan::Table,
    relics_view::{cell, rarity_color},
    varzia::{self, Card, Holdings, Past, Rotation, Schedule},
};
use gpui::{prelude::*, *};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use warframe_domain::Category;

/// How long a refresh leaves the network alone after the last try, so an offline player does not
/// wait for a timeout on every inventory update.
const RETRY: Duration = Duration::from_secs(10 * 60);

/// Everything the view draws, worked out off the window's thread.
pub struct Board {
    pub current: Option<(Rotation, Vec<Card>)>,
    pub next: Option<Rotation>,
    pub past: Vec<(Past, Vec<Card>)>,
    pub aya: u32,
    /// Whether there is an inventory to compare with; without one every part would read as lacking.
    pub known: bool,
    pub now: String,
}

/// The distinct parts the player lacks across these relics.
pub fn lacking(cards: &[Card]) -> usize {
    cards
        .iter()
        .flat_map(|card| &card.lines)
        .filter(|line| line.lacking)
        .map(|line| line.name.as_str())
        .collect::<HashSet<_>>()
        .len()
}

pub fn board(dir: &Path, backend: &Shared, schedule: &Schedule) -> Option<Board> {
    let table = Table::load(dir)?;
    let items = backend
        .view()
        .map(|view| view.collection().items().to_vec())
        .unwrap_or_default();
    let mut holdings = Holdings::default();
    let mut relics: HashMap<String, u32> = HashMap::new();
    for item in items.iter().filter(|item| item.quantity() > 0) {
        if item.category() != Category::Relic {
            holdings
                .items
                .insert(item.name().to_owned(), item.quantity());
        } else if let Some(relic) = table.get(item.id()) {
            *relics.entry(relic.name.clone()).or_default() += item.quantity();
        }
    }
    holdings.relics = relics;
    let mastery = backend.lock().core.mastery_view().ok();
    let mark = |name: &str| mastery.as_ref()?.reward_mark(name);
    let now = varzia::now();
    Some(Board {
        current: schedule.current(&now).map(|rotation| {
            let relics = schedule.relics(rotation, &table);
            (rotation.clone(), varzia::cards(relics, &holdings, mark))
        }),
        next: schedule.next(&now).cloned(),
        past: schedule
            .past(&now)
            .into_iter()
            .map(|past| {
                let relics = varzia::set_relics(&past.frames, &table);
                let cards = varzia::cards(relics, &holdings, mark);
                (past, cards)
            })
            .collect(),
        aya: holdings.items.get("Aya").copied().unwrap_or(0),
        known: !holdings.items.is_empty(),
        now,
    })
}

pub struct VarziaView {
    dir: PathBuf,
    backend: Shared,
    board: Option<Board>,
    /// The past set whose relics are open.
    open: Option<usize>,
    loading: bool,
    loaded: bool,
    asked: Option<Instant>,
}

impl VarziaView {
    /// Nothing is read or downloaded until the player opens it.
    pub fn new(dir: PathBuf, backend: Shared) -> Self {
        Self {
            dir,
            backend,
            board: None,
            open: None,
            loading: false,
            loaded: false,
            asked: None,
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let online = self.asked.is_none_or(|at| at.elapsed() >= RETRY);
        if online {
            self.asked = Some(Instant::now());
        }
        let (dir, backend) = (self.dir.clone(), self.backend.clone());
        let read = cx.background_spawn(async move {
            let schedule = if online {
                varzia::load(&dir)
            } else {
                varzia::cached(&dir)
            }?;
            board(&dir, &backend, &schedule)
        });
        cx.spawn(async move |this, cx| {
            let board = read.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                v.loaded = true;
                if board.is_some() {
                    v.board = board;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify()
    }
}

/// `29 OCT 2026`, from the feed's timestamp.
fn day(date: &str) -> String {
    let date = date.get(..10).unwrap_or(date);
    format!("{} {}", dump_date(date), date.get(..4).unwrap_or_default())
}

fn span(start: &str, end: &str) -> String {
    format!("{} – {}", day(start), day(end))
}

fn lacking_label(count: usize) -> String {
    match count {
        0 => tr!("NO TE FALTA NADA", "NOTHING MISSING").to_owned(),
        1 => tr!("TE FALTA 1 PIEZA", "1 PART MISSING").to_owned(),
        _ => trf!("TE FALTAN {count} PIEZAS", "{count} PARTS MISSING"),
    }
}

fn relic_card(card: &Card, known: bool, narrow: bool) -> Div {
    let mut sheet = div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .p(px(12.))
        .bg(rgb(palette().touchstone))
        .border_1()
        .border_color(rgb(palette().rule))
        .when(narrow, |card| card.w_full())
        .when(!narrow, |card| card.flex_1().min_w(px(330.)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .pb(px(4.))
                .child(mark(
                    crate::names::item(&card.name),
                    15.,
                    palette().platinum,
                ))
                .child(div().flex_1())
                .when(card.held > 0, |head| {
                    head.child(register(
                        trf!("TIENES {}", "YOU HAVE {}", card.held),
                        8.,
                        palette().platinum_deep,
                    ))
                }),
        );
    for line in &card.lines {
        let lacking = known && line.lacking;
        sheet = sheet.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .size(px(8.))
                        .flex_none()
                        .bg(rgb(rarity_color(line.rarity))),
                )
                .child(
                    mark(
                        crate::names::item(&line.name),
                        12.,
                        if lacking || !known {
                            palette().platinum
                        } else {
                            palette().platinum_deep
                        },
                    )
                    .flex_1()
                    .min_w_0()
                    .truncate(),
                )
                .when(lacking, |row| {
                    row.child(register(tr!("TE FALTA", "MISSING"), 8., palette().gold))
                })
                .child(cell(
                    48.,
                    register(
                        crate::i18n::decimal(format!("{:.0}%", line.chance)),
                        8.,
                        palette().platinum_dim,
                    )
                    .text_right(),
                )),
        );
    }
    sheet
}

fn relic_cards(cards: &[Card], known: bool, narrow: bool) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .children(cards.iter().map(|card| relic_card(card, known, narrow)))
}

fn section(text: &'static str) -> Div {
    register(text, 9., palette().platinum_deep)
}

impl VarziaView {
    fn past_row(
        &self,
        index: usize,
        past: &Past,
        cards: &[Card],
        known: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.open == Some(index);
        let count = lacking(cards);
        let (start, end) = &past.runs[0];
        let line = div()
            .id(("varzia-past", index))
            .flex()
            .when(narrow, |row| row.flex_wrap())
            .items_center()
            .gap(px(14.))
            .px(px(14.))
            .py(px(9.))
            .cursor_pointer()
            .bg(rgb(if open {
                palette().raised
            } else {
                palette().touchstone
            }))
            .hover(|style| style.bg(rgb(palette().raised)))
            .child(
                mark(past.frames.join(" + "), 14., palette().platinum)
                    .flex_1()
                    .min_w_0(),
            )
            .when(known && !cards.is_empty(), |row| {
                row.child(register(
                    lacking_label(count),
                    8.,
                    if count > 0 {
                        palette().gold
                    } else {
                        palette().platinum_deep
                    },
                ))
            })
            .child(register(span(start, end), 9., palette().platinum_dim))
            .child(cell(
                56.,
                register(
                    match past.runs.len() {
                        1 => tr!("1 VEZ", "ONCE").to_owned(),
                        times => trf!("{times} VECES", "{times} TIMES"),
                    },
                    8.,
                    palette().platinum_deep,
                ),
            ))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.open = (v.open != Some(index)).then_some(index);
                cx.notify()
            }));
        let mut block = div().flex().flex_col().child(line);
        if open {
            let mut detail = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .bg(rgb(palette().well));
            if past.runs.len() > 1 {
                let earlier = past.runs[1..]
                    .iter()
                    .map(|(start, end)| span(start, end))
                    .collect::<Vec<_>>()
                    .join("  ·  ");
                detail = detail.child(register(
                    trf!("ANTES: {earlier}", "BEFORE: {earlier}"),
                    8.,
                    palette().platinum_deep,
                ));
            }
            block = block.child(detail.child(if cards.is_empty() {
                prose(tr!(
                    "La tabla de reliquias no identifica las de esta rotación.",
                    "The relic table does not identify this rotation's relics."
                ))
            } else {
                relic_cards(cards, known, narrow)
            }));
        }
        block
    }
}

impl Render for VarziaView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = compact(f32::from(window.viewport_size().width));
        let sheet = div().flex().flex_col().gap(px(12.));
        let Some(board) = &self.board else {
            let note = if self.loading || !self.loaded {
                tr!("Consultando a Varzia…", "Asking Varzia…")
            } else {
                tr!(
                    "No se pudo leer la rotación de Varzia. Vuelve a intentarlo en unos minutos.",
                    "Varzia's rotation could not be read. Try again in a few minutes."
                )
            };
            return sheet.child(div().py(px(28.)).child(prose(note)));
        };
        let mut sheet = sheet;
        if let Some((rotation, cards)) = &board.current {
            let days = varzia::days_between(&board.now, &rotation.end).unwrap_or(0);
            sheet = sheet
                .child(section(tr!("AHORA POR AYA", "NOW FOR AYA")))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(if narrow { 12. } else { 28. }))
                        .child(mark(rotation.offer.label(), 20., palette().platinum))
                        .child(register(
                            match days {
                                0 => tr!("TERMINA HOY", "ENDS TODAY").to_owned(),
                                1 => tr!("TERMINA MAÑANA", "ENDS TOMORROW").to_owned(),
                                _ => trf!(
                                    "HASTA EL {} · {days} DÍAS",
                                    "UNTIL {} · {days} DAYS",
                                    day(&rotation.end)
                                ),
                            },
                            10.,
                            palette().platinum_dim,
                        ))
                        .when(board.known, |line| {
                            line.child(register(
                                trf!("TIENES {} AYA", "YOU HAVE {} AYA", board.aya),
                                10.,
                                palette().platinum_dim,
                            ))
                            .when(!cards.is_empty(), |line| {
                                line.child(register(
                                    lacking_label(lacking(cards)),
                                    10.,
                                    palette().gold,
                                ))
                            })
                        }),
                )
                .child(if cards.is_empty() {
                    prose(tr!(
                        "Aún no se conocen las reliquias de esta rotación.",
                        "This rotation's relics are not known yet."
                    ))
                } else {
                    relic_cards(cards, board.known, narrow)
                });
        } else {
            sheet = sheet.child(prose(tr!(
                "No hay ninguna rotación en curso en el calendario guardado.",
                "The saved schedule has no rotation under way."
            )));
        }
        if !board.known {
            sheet = sheet.child(prose(tr!(
                "Sin inventario no se puede saber qué piezas te faltan.",
                "Without an inventory there is no telling which parts you lack."
            )));
        }
        if let Some(next) = &board.next {
            sheet = sheet.child(register(
                trf!(
                    "DESPUÉS · {} · {}",
                    "NEXT · {} · {}",
                    next.offer.label(),
                    span(&next.start, &next.end)
                ),
                9.,
                palette().platinum_dim,
            ));
        }
        let mut history = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(1.))
            .bg(rgb(palette().rule));
        for (index, (past, cards)) in board.past.iter().enumerate() {
            history = history.child(self.past_row(index, past, cards, board.known, narrow, cx));
        }
        sheet
            .child(section(tr!("ROTACIONES ANTERIORES", "PAST ROTATIONS")).mt(px(10.)))
            .child(history)
    }
}
