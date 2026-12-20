//! The INVENTARIO tab: the full synced inventory from `AppCore`, as TennoScope's collection page
//! showed it. Its own entity, so the window only hosts it.

use crate::{
    backend::{self, Shared},
    collection::{band_cell, dump_date, magnifier, prose, thousands},
    desktop::*,
    inventory::{self, CATEGORIES, Filters, MIN_PRICE_STEPS, Ownership, PAGE, Sort},
    settings::Access,
    thumbs,
};
use app_core::{CollectionItemView, PricingProgress};
use gpui::{prelude::*, *};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, mpsc},
    time::Duration,
};
use warframe_domain::Category;

/// Asked of the window: open the access panel at Full, the level that syncs the inventory.
pub struct OpenAccess;

/// A stale price table is refreshed this long after start, once the window's own price load has
/// had its chance to fetch today's dump, so the two do not download it twice.
const PRICE_REFRESH_DELAY: Duration = Duration::from_secs(20);

enum Event {
    Prices(Option<String>),
    Progress(PricingProgress),
    Priced(Result<backend::PricingOutcome, backend::PricingError>),
}

/// What the last live pricing pass, or a failed settings save, left to show. Kept as data so a
/// language switch redraws it in the new language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PricingLine {
    Oversize,
    Partial {
        stored: usize,
        asked: usize,
    },
    Unreachable,
    Checked {
        stored: usize,
        no_sellers: usize,
        saved: bool,
    },
    Failed(crate::backend::PricingError),
    SettingNotSaved(String),
}

impl PricingLine {
    pub fn text(&self) -> String {
        match self {
            Self::Oversize => tr!(
                "warframe.market envía respuestas demasiado grandes; no se pudo leer ningún precio",
                "warframe.market sends responses that are too large; no price could be read"
            )
            .to_owned(),
            Self::Partial { stored, asked } => trf!(
                "warframe.market respondió solo por {} de {}; el resto sigue sin precio",
                "warframe.market answered only for {} of {}; the rest still has no price",
                stored,
                asked
            ),
            Self::Unreachable => tr!(
                "No se pudo contactar con warframe.market",
                "Could not reach warframe.market"
            )
            .to_owned(),
            Self::Checked {
                stored,
                no_sellers,
                saved,
            } => {
                let mut line = trf!(
                    "{} precios comprobados en vivo · {} sin vendedores",
                    "{} prices checked live · {} with no sellers",
                    stored,
                    no_sellers
                );
                if !saved {
                    line.push_str(tr!(
                        " · no se pudieron guardar para el próximo inicio",
                        " · could not be saved for the next launch"
                    ));
                }
                line
            }
            Self::Failed(error) => error.text().to_owned(),
            Self::SettingNotSaved(error) => trf!(
                "No se pudo guardar el ajuste · {error}",
                "Could not save the setting · {error}"
            ),
        }
    }
}

pub struct InventoryView {
    dir: PathBuf,
    backend: Shared,
    focus: FocusHandle,
    items: Vec<CollectionItemView>,
    synced: bool,
    total_entries: usize,
    /// The filtered, sorted rows, recomputed when the items or the filters change.
    selection: Vec<usize>,
    filters: Filters,
    page: usize,
    /// Rows per page and cards per row, fitted to the window at each render.
    page_size: usize,
    columns: usize,
    price_date: Option<String>,
    pricing: Option<PricingProgress>,
    pricing_line: Option<PricingLine>,
    loading: bool,
    events: async_channel::Sender<Event>,
    thumbs: HashMap<String, Arc<Image>>,
    asked: HashSet<String>,
    thumb_requests: mpsc::Sender<String>,
}

impl EventEmitter<OpenAccess> for InventoryView {}

impl Focusable for InventoryView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl InventoryView {
    pub fn new(dir: PathBuf, backend: Shared, cx: &mut Context<Self>) -> Self {
        let (events, events_rx) = async_channel::unbounded();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events_rx.recv().await {
                if this.update(cx, |v, cx| v.on_event(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (thumb_requests, answers) = thumbs::start(dir.clone());
        cx.spawn(async move |this, cx| {
            while let Ok((url, bytes)) = answers.recv().await {
                let stored = this.update(cx, |v, cx| {
                    if let Some(image) = bytes.and_then(thumbs::image) {
                        v.thumbs.insert(url, image);
                        cx.notify();
                    }
                });
                if stored.is_err() {
                    break;
                }
            }
        })
        .detach();
        {
            let (dir, backend, events) = (dir.clone(), backend.clone(), events.clone());
            std::thread::spawn(move || {
                let current = backend::install_cached_prices(&dir, &backend);
                let _ = events.send_blocking(Event::Prices(backend::price_date(&backend)));
                if !current {
                    std::thread::sleep(PRICE_REFRESH_DELAY);
                    let date = backend::refresh_prices(&dir, &backend);
                    let _ = events.send_blocking(Event::Prices(date));
                }
            });
        }
        let mut view = Self {
            dir,
            backend,
            focus: cx.focus_handle(),
            items: Vec::new(),
            synced: false,
            total_entries: 0,
            selection: Vec::new(),
            filters: Filters::default(),
            page: 0,
            page_size: PAGE,
            columns: 3,
            price_date: None,
            pricing: None,
            pricing_line: None,
            loading: false,
            events,
            thumbs: HashMap::new(),
            asked: HashSet::new(),
            thumb_requests,
        };
        view.refresh(cx);
        view
    }

    /// Rows held in the inventory, for the tab's count.
    /// The pass under way, if one is, and what the last one came to.
    pub fn pricing_state(&self) -> (Option<PricingProgress>, Option<&PricingLine>) {
        (self.pricing, self.pricing_line.as_ref())
    }

    /// What the last read holds, for the INVENTARIO register beside the Prime collection.
    pub fn items(&self) -> &[CollectionItemView] {
        &self.items
    }

    /// Re-read the collection from the core, off the window's thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let backend = self.backend.clone();
        let read = cx.background_spawn(async move { backend.view() });
        cx.spawn(async move |this, cx| {
            let view = read.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                if let Some(view) = view {
                    let collection = view.collection();
                    v.synced = collection.snapshot().is_some();
                    v.total_entries = collection.total_entries();
                    v.items = collection.items().to_vec();
                    if v.pricing.is_none() {
                        v.pricing = collection.pricing();
                    }
                    v.reselect();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Prices(date) => {
                self.price_date = date;
                self.refresh(cx);
            }
            Event::Progress(progress) => {
                self.pricing = Some(progress);
                self.refresh(cx);
            }
            Event::Priced(outcome) => {
                self.pricing = None;
                self.pricing_line = Some(match outcome {
                    Ok(outcome) => pricing_line(&outcome),
                    Err(error) => PricingLine::Failed(error),
                });
                self.price_date = backend::price_date(&self.backend);
                self.refresh(cx);
            }
        }
        cx.notify()
    }

    fn access(&self) -> Option<Access> {
        self.backend.lock().settings.access
    }

    fn hide_ducats(&self) -> bool {
        self.backend.lock().settings.hide_ducats
    }

    /// Ownership filters need an inventory read now, at Full access; a saved snapshot below it
    /// is valued but not vouched for.
    fn verified(&self) -> bool {
        self.access() == Some(Access::Full)
    }

    fn equip_known(&self) -> bool {
        self.verified() && inventory::has_equip_data(&self.items)
    }

    /// The filters as they apply now: a filter whose control is hidden stops filtering.
    fn effective(&self) -> Filters {
        let mut filters = self.filters.clone();
        if !self.verified() {
            filters.ownership = Ownership::All;
            filters.spare = false;
        }
        if !self.equip_known() {
            filters.unequipped = false;
        }
        if self.hide_ducats() && filters.sort == Sort::Ducats {
            filters.sort = Sort::Platinum;
        }
        filters
    }

    fn reselect(&mut self) {
        self.selection = inventory::select(&self.items, &self.effective());
        self.page = self
            .page
            .min(inventory::pages(self.selection.len(), self.page_size).saturating_sub(1));
    }

    fn set_filters(&mut self, change: impl FnOnce(&mut Filters), cx: &mut Context<Self>) {
        change(&mut self.filters);
        self.page = 0;
        self.reselect();
        cx.notify()
    }

    fn toggle_ducats(&mut self, cx: &mut Context<Self>) {
        {
            let mut backend = self.backend.lock();
            backend.settings.hide_ducats = !backend.settings.hide_ducats;
            if let Err(error) = backend.settings.save(&self.dir) {
                self.pricing_line = Some(PricingLine::SettingNotSaved(error.to_string()));
            }
        }
        self.reselect();
        cx.notify()
    }

    /// Cards across from the width, rows from the height left under the filters.
    fn fit_page(&mut self, viewport: Size<Pixels>) {
        let viewport_width = f32::from(viewport.width);
        let narrow = compact(viewport_width);
        let width = content_width(viewport_width);
        // Masthead, title, figures, filters and pager; a card with its tags stands 86 px.
        let height = f32::from(viewport.height) - if narrow { 440. } else { 640. };
        let columns = if narrow {
            if width >= 620. {
                ((width / 440.).floor() as usize).clamp(2, 4)
            } else {
                1
            }
        } else {
            ((width / 500.).floor() as usize).clamp(2, 6)
        };
        let rows = if narrow {
            ((height.max(0.) / 86.).floor() as usize).clamp(2, 20)
        } else {
            ((height.max(0.) / 86.).floor() as usize).clamp(3, 20)
        };
        if (columns, columns * rows) != (self.columns, self.page_size) {
            let first = self.page * self.page_size;
            self.columns = columns;
            self.page_size = columns * rows;
            self.page = first / self.page_size;
        }
    }

    fn shown(&self) -> &[usize] {
        let start = (self.page * self.page_size).min(self.selection.len());
        let end = (start + self.page_size).min(self.selection.len());
        &self.selection[start..end]
    }

    /// The rows on this page warframe.market can be asked about.
    fn priceable_ids(&self) -> Vec<String> {
        self.shown()
            .iter()
            .map(|&i| &self.items[i])
            .filter(|item| item.priceable())
            .map(|item| item.id().to_owned())
            .collect()
    }

    fn price_live(&mut self, cx: &mut Context<Self>) {
        let ids = self.priceable_ids();
        self.price_ids(ids, cx)
    }

    /// Ask warframe.market about these items, one pass at a time. The INVENTARIO register uses
    /// it for the rows on its page.
    pub fn price_ids(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if self.pricing.is_some() || ids.is_empty() {
            return;
        }
        self.pricing = Some(PricingProgress {
            done: 0,
            total: ids.len(),
        });
        self.pricing_line = None;
        let (dir, backend, events) = (self.dir.clone(), self.backend.clone(), self.events.clone());
        std::thread::spawn(move || {
            let progress = events.clone();
            let outcome = backend::price_live(&dir, &backend, &ids, move |at| {
                let _ = progress.send_blocking(Event::Progress(at));
            });
            let _ = events.send_blocking(Event::Priced(outcome));
        });
        cx.notify()
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return;
        }
        let query = &mut self.filters.query;
        match key.key.as_str() {
            "left" => self.page = self.page.saturating_sub(1),
            "right" => {
                self.page =
                    (self.page + 1).min(inventory::pages(self.selection.len(), self.page_size) - 1)
            }
            "escape" => query.clear(),
            "backspace" => {
                query.pop();
            }
            "space" if query.len() < 40 => query.push(' '),
            k if k.chars().count() == 1 && query.len() < 40 => query.push_str(&k.to_lowercase()),
            _ => return,
        }
        cx.stop_propagation();
        if !matches!(key.key.as_str(), "left" | "right") {
            self.page = 0;
            self.reselect();
        }
        cx.notify()
    }

    fn request_thumbs(&mut self) {
        let urls = self
            .shown()
            .iter()
            .filter_map(|&i| self.items[i].image_url().map(str::to_owned))
            .collect::<Vec<_>>();
        for url in urls {
            if self.asked.insert(url.clone()) {
                let _ = self.thumb_requests.send(url);
            }
        }
    }
}

fn pricing_line(outcome: &backend::PricingOutcome) -> PricingLine {
    let warm = outcome.warm;
    if warm.oversize > 0 {
        return PricingLine::Oversize;
    }
    if warm.unavailable > 0 {
        return if warm.stored > 0 {
            PricingLine::Partial {
                stored: warm.stored,
                asked: outcome.asked,
            }
        } else {
            PricingLine::Unreachable
        };
    }
    PricingLine::Checked {
        stored: warm.stored,
        no_sellers: warm.no_sellers,
        saved: outcome.saved,
    }
}

/// One button of a tally: pressed, it reads in platinum on the raised plate.
fn tally_button(id: impl Into<ElementId>, label: impl IntoElement, pressed: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.))
        .px(px(10.))
        .py(px(7.))
        .cursor_pointer()
        .bg(rgb(if pressed {
            palette().raised
        } else {
            palette().touchstone
        }))
        .border_l_1()
        .border_color(rgb(palette().rule))
        .when(pressed, |button| {
            button.border_b_2().border_color(rgb(palette().platinum))
        })
        .hover(|style| style.bg(rgb(palette().plate)))
        .child(label)
}

fn tally_label(text: impl Into<SharedString>, pressed: bool) -> Div {
    register(
        text,
        8.,
        if pressed {
            palette().platinum
        } else {
            palette().platinum_deep
        },
    )
}

fn tally(children: impl IntoIterator<Item = impl IntoElement>) -> Div {
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .border_1()
        .border_l_0()
        .border_color(rgb(palette().rule_control))
        .children(children)
}

fn metal(image: Arc<Image>, width: f32, height: f32, opacity: f32) -> Img {
    img(image)
        .flex_none()
        .w(px(width))
        .h(px(height))
        .object_fit(ObjectFit::Contain)
        .opacity(opacity)
}

/// A stamp that cannot be pressed right now.
fn spent_stamp(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(14.))
        .py(px(9.))
        .bg(rgb(palette().plate))
        .border_1()
        .border_color(rgb(palette().rule))
        .child(register(text, 9., palette().platinum_deep))
}

impl InventoryView {
    fn band(&self, narrow: bool) -> Div {
        let totals = inventory::totals(&self.items, 0);
        let verified = self.verified();
        let mut cells = vec![
            band_cell(
                thousands(self.total_entries as u64),
                palette().platinum,
                None,
                if verified {
                    tr!("OBJETOS REGISTRADOS", "ITEMS RECORDED")
                } else {
                    tr!("ENTRADAS GUARDADAS", "SAVED ENTRIES")
                },
                trf!(
                    "{} en tu poder",
                    "{} in your possession",
                    thousands(totals.owned as u64)
                ),
                true,
            ),
            band_cell(
                thousands(totals.mastered as u64),
                palette().gold,
                None,
                tr!("DOMINADOS", "MASTERED"),
                match (totals.mastered * 100).checked_div(totals.mastery_eligible) {
                    Some(percent) => trf!(
                        "{percent} % del equipo que da maestría",
                        "{percent}% of mastery-granting equipment"
                    ),
                    None => tr!(
                        "Nada que dominar en el registro",
                        "Nothing to master in the record"
                    )
                    .into(),
                },
                false,
            ),
            band_cell(
                thousands(totals.missing as u64),
                palette().platinum,
                None,
                tr!("TE FALTAN", "MISSING"),
                tr!(
                    "Según los datos conocidos de la colección",
                    "According to the collection's known data"
                )
                .into(),
                narrow,
            ),
            band_cell(
                thousands(totals.worth),
                palette().platinum,
                Some((PLATINUM_MARK.clone(), 23.)),
                tr!("VALOR DE LA COLECCIÓN", "COLLECTION VALUE"),
                trf!(
                    "{} vendibles: solo las copias que el mercado compra en un mes",
                    "{} sellable: only the copies the market buys in a month",
                    thousands(totals.sellable)
                ),
                false,
            ),
        ];
        if !self.hide_ducats() {
            cells.push(band_cell(
                thousands(totals.ducats),
                palette().gold,
                Some((DUCAT_MARK.clone(), 18.)),
                tr!("DUCADOS EN JUEGO", "DUCATS IN GAME"),
                tr!(
                    "Lo que tienes, a los precios de Baro Ki'Teer",
                    "What you have, at Baro Ki'Teer's prices"
                )
                .into(),
                false,
            ));
        }
        let band = div()
            .flex()
            .min_w_0()
            .border_t_1()
            .border_b_1()
            .border_color(rgb(palette().rule));
        if narrow {
            // A window docked beside the game folds the figures into two rows of two.
            let mut rows = Vec::new();
            let mut iter = cells.into_iter();
            while let Some(first) = iter.next() {
                let mut row = div().flex().min_w_0().when(!rows.is_empty(), |row| {
                    row.border_t_1().border_color(rgb(palette().rule))
                });
                row = row.child(first);
                if let Some(second) = iter.next() {
                    row = row.child(second);
                }
                rows.push(row);
            }
            band.flex_col().overflow_hidden().children(rows)
        } else {
            band.flex_row().overflow_hidden().children(cells)
        }
    }

    fn controls(&self, cx: &mut Context<Self>, narrow: bool) -> Div {
        let filters = self.effective();
        let search = div()
            .id("inventory-filter")
            .flex_1()
            .min_w_0()
            .when(narrow, |search| search.w_full().flex_none())
            .h(px(38.))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .bg(rgb(palette().well))
            .border_1()
            .border_color(rgb(palette().rule_control))
            .cursor_pointer()
            .child(magnifier())
            .child(if filters.query.is_empty() {
                register(
                    tr!("ESCRIBE PARA BUSCAR POR NOMBRE…", "TYPE TO SEARCH BY NAME…"),
                    9.,
                    palette().platinum_deep,
                )
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(palette().platinum))
                            .child(filters.query.clone()),
                    )
                    .child(register(
                        tr!("ESC PARA LIMPIAR ×", "ESC TO CLEAR ×"),
                        8.,
                        palette().platinum_deep,
                    ))
            })
            .on_click(cx.listener(|v, _, window, cx| {
                window.focus(&v.focus);
                cx.notify()
            }));

        let hide_ducats = self.hide_ducats();
        let sorts = tally(
            Sort::ALL
                .into_iter()
                .filter(|sort| !(hide_ducats && *sort == Sort::Ducats))
                .map(|sort| {
                    let pressed = filters.sort == sort;
                    let mut label = div().flex().items_center().gap(px(5.));
                    match sort {
                        Sort::Platinum => {
                            label = label.child(metal(PLATINUM_MARK.clone(), 12., 11., 1.))
                        }
                        Sort::Ducats => label = label.child(metal(DUCAT_MARK.clone(), 9., 11., 1.)),
                        _ => {}
                    }
                    tally_button(
                        ElementId::Name(format!("sort-{}", sort.label()).into()),
                        label.child(tally_label(sort.label(), pressed)),
                        pressed,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| v.set_filters(|f| f.sort = sort, cx)))
                }),
        );

        let ducat_switch = div()
            .id("ducat-switch")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .h(px(38.))
            .border_1()
            .border_color(rgb(palette().rule_control))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(palette().plate)))
            .child(metal(DUCAT_MARK.clone(), 10., 13., 1.))
            .child(register(tr!("DUCADOS", "DUCATS"), 8., palette().platinum))
            .child(
                div()
                    .w(px(28.))
                    .h(px(14.))
                    .p(px(2.))
                    .flex()
                    .when(!hide_ducats, |track| track.justify_end())
                    .border_1()
                    .border_color(rgb(palette().rule_control))
                    .bg(rgb(palette().well))
                    .child(div().w(px(10.)).h_full().bg(rgb(if hide_ducats {
                        palette().platinum_deep
                    } else {
                        palette().gold
                    }))),
            )
            .on_click(cx.listener(|v, _, _, cx| v.toggle_ducats(cx)));

        let shields =
            std::iter::once((None, "✳", "TODAS", tr!("TODAS", "ALL")))
                .chain(
                    CATEGORIES
                        .iter()
                        .map(|(c, t, key)| (Some(*c), *t, *key, inventory::category_label(*c))),
                )
                .map(|(category, tally, key, label)| {
                    let active = filters.category == category;
                    div()
                        .id(ElementId::Name(format!("category-{key}").into()))
                        .relative()
                        .cursor_pointer()
                        .px(px(10.))
                        .pt(px(8.))
                        .pb(px(14.))
                        .when(active, |shield| {
                            shield.child(cartouche(rgb(palette().raised)))
                        })
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(register(
                                    tally,
                                    8.,
                                    if active {
                                        palette().gold
                                    } else {
                                        palette().rule_control
                                    },
                                ))
                                .child(register(
                                    label,
                                    8.,
                                    if active {
                                        palette().platinum
                                    } else {
                                        palette().platinum_deep
                                    },
                                )),
                        )
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.set_filters(|f| f.category = category, cx)
                        }))
                });

        let verified = self.verified();
        let mut filter_row = div().flex().flex_wrap().items_center().gap(px(12.));
        if verified {
            filter_row = filter_row.child(tally(Ownership::ALL.map(|ownership| {
                let pressed = filters.ownership == ownership;
                tally_button(
                    ElementId::Name(format!("own-{}", ownership.label()).into()),
                    tally_label(ownership.label(), pressed),
                    pressed,
                )
                .on_click(
                    cx.listener(move |v, _, _, cx| v.set_filters(|f| f.ownership = ownership, cx)),
                )
            })));
        }
        let mut toggles = Vec::new();
        if verified {
            toggles.push(
                tally_button(
                    "spare",
                    tally_label(tr!("CON DUPLICADOS", "WITH DUPLICATES"), filters.spare),
                    filters.spare,
                )
                .on_click(cx.listener(|v, _, _, cx| v.set_filters(|f| f.spare = !f.spare, cx))),
            );
        }
        if self.equip_known() {
            toggles.push(
                tally_button(
                    "unequipped",
                    tally_label(tr!("SIN EQUIPAR", "UNEQUIPPED"), filters.unequipped),
                    filters.unequipped,
                )
                .on_click(
                    cx.listener(|v, _, _, cx| v.set_filters(|f| f.unequipped = !f.unequipped, cx)),
                ),
            );
        }
        toggles.push(
            tally_button(
                "unranked",
                tally_label(tr!("SIN RANGO", "UNRANKED"), filters.unranked),
                filters.unranked,
            )
            .on_click(cx.listener(|v, _, _, cx| v.set_filters(|f| f.unranked = !f.unranked, cx))),
        );
        filter_row = filter_row.child(tally(toggles)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(register(
                    tr!("PRECIO MÍN.", "MIN PRICE"),
                    8.,
                    palette().platinum_deep,
                ))
                .child(tally(MIN_PRICE_STEPS.map(|step| {
                    let pressed = filters.min_price == step;
                    let label = if step == 0 {
                        div().child(tally_label(tr!("CUALQUIERA", "ANY"), pressed))
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(metal(PLATINUM_MARK.clone(), 11., 10., 1.))
                            .child(tally_label(format!("{step}+"), pressed))
                    };
                    tally_button(("min-price", step as usize), label, pressed).on_click(
                        cx.listener(move |v, _, _, cx| v.set_filters(|f| f.min_price = step, cx)),
                    )
                }))),
        );

        let count = self.selection.len();
        let first = if count == 0 {
            0
        } else {
            self.page * self.page_size + 1
        };
        let last = (self.page * self.page_size + self.page_size).min(count);
        let priceable = self.priceable_ids().len();
        let separator = || div().w(px(1.)).h(px(12.)).bg(rgb(palette().rule));
        let mut status = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .min_w_0()
            .child(register(
                match &self.price_date {
                    Some(date) => trf!(
                        "PRECIOS DEL RESUMEN DEL {}",
                        "DUMP PRICES FROM {}",
                        dump_date(date)
                    ),
                    None => tr!("SIN RESUMEN DE PRECIOS TODAVÍA", "NO PRICE DUMP YET").to_owned(),
                },
                9.,
                palette().platinum_deep,
            ))
            .child(separator())
            .child(register(
                trf!(
                    "{first}–{last} DE {}",
                    "{first}–{last} OF {}",
                    thousands(count as u64)
                ),
                9.,
                palette().platinum_deep,
            ));
        if let Some(at) = self.pricing {
            status = status.child(separator()).child(register(
                trf!(
                    "TASANDO EN VIVO · {} DE {}",
                    "PRICING LIVE · {} OF {}",
                    at.done,
                    at.total
                ),
                9.,
                palette().gold,
            ));
        } else if let Some(line) = &self.pricing_line {
            status = status.child(separator()).child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(rgb(palette().platinum_dim))
                    .child(line.text()),
            );
        }
        let price_stamp = if self.pricing.is_some() {
            spent_stamp(tr!("TASANDO…", "PRICING…")).into_any_element()
        } else if priceable == 0 {
            spent_stamp(tr!("TASAR ESTOS 0", "PRICE THESE 0")).into_any_element()
        } else {
            stamp(
                "price-live",
                trf!("TASAR ESTOS {priceable}", "PRICE THESE {priceable}"),
            )
            .on_click(cx.listener(|v, _, _, cx| v.price_live(cx)))
            .into_any_element()
        };
        // The bar's bottom rule doubles as the gauge: a pass fills it with platinum from the left.
        let fraction = self
            .pricing
            .map_or(0., |at| at.done as f32 / at.total.max(1) as f32);
        let gauge = div().h(px(1.)).w_full().bg(rgb(palette().rule)).child(
            div()
                .h_full()
                .w(relative(fraction))
                .bg(rgb(palette().platinum)),
        );

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .when(narrow, |row| row.flex_wrap().w_full())
                    .items_center()
                    .gap(px(12.))
                    .child(search)
                    .child(
                        div()
                            .flex()
                            .when(narrow, |row| row.flex_1().min_w_0().flex_wrap())
                            .items_center()
                            .gap(px(8.))
                            .child(register(tr!("ORDEN", "SORT"), 8., palette().platinum_deep))
                            .child(sorts),
                    )
                    .child(ducat_switch),
            )
            .child(div().flex().flex_wrap().children(shields))
            .child(filter_row)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(14.))
                            .child(status)
                            .child(price_stamp),
                    )
                    .child(gauge),
            )
    }

    fn entry(&self, index: usize) -> Div {
        let item = &self.items[index];
        let verified = self.verified();
        let held = item.quantity() > 0;
        let well = match item.image_url().and_then(|url| self.thumbs.get(url)) {
            Some(image) => img(image.clone())
                .size(px(50.))
                .object_fit(ObjectFit::Contain)
                .when(!held, |img| img.grayscale(true).opacity(0.55))
                .into_any_element(),
            None => register(
                inventory::category_name(item.category())
                    .chars()
                    .take(2)
                    .collect::<String>(),
                10.,
                palette().rule_control,
            )
            .into_any_element(),
        };
        let mut marks = div().flex().items_center().gap(px(4.)).overflow_hidden();
        if verified {
            marks = marks.child(if held {
                hallmark(
                    trf!("TIENES ×{}", "YOU HAVE ×{}", item.quantity()),
                    palette().platinum,
                    rgb(palette().raised),
                )
            } else {
                hallmark(
                    tr!("TE FALTA", "MISSING"),
                    palette().platinum_deep,
                    rgb(palette().plate),
                )
            });
            if let Some(equipped) = item.equipped().filter(|n| *n > 0) {
                marks = marks.child(hallmark(
                    trf!("EQUIPADO ×{equipped}", "EQUIPPED ×{equipped}"),
                    palette().platinum_dim,
                    rgb(palette().plate),
                ));
            }
        }
        if let Some(rank) = inventory::rank_label(item) {
            let maxed = inventory::at_max_rank(item) == Some(true);
            marks = marks.child(hallmark(
                rank,
                if maxed {
                    palette().gold
                } else {
                    palette().platinum_dim
                },
                rgb(palette().raised),
            ));
        }
        if verified && item.mastered() {
            marks = marks.child(hallmark(
                tr!("DOMINADO", "MASTERED"),
                palette().gold,
                rgb(palette().raised),
            ));
        }

        let mut values = div().flex().items_center().gap(px(10.)).h(px(18.));
        if let Some(price) = item.platinum() {
            let figure = match item.platinum_ceiling() {
                Some(ceiling) => format!("{price}–{ceiling}"),
                None => price.to_string(),
            };
            let mut reading = div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(metal(PLATINUM_MARK.clone(), 16., 15., 1.))
                .child(mark(figure, 14., palette().platinum));
            if verified && item.quantity() > 1 && item.platinum_ceiling().is_none() {
                reading = reading.child(register(
                    trf!(
                        "· {} TOTAL",
                        "· {} TOTAL",
                        thousands(inventory::stack_value(item).unwrap_or(0))
                    ),
                    8.,
                    palette().platinum_deep,
                ));
            }
            if item.live() {
                reading = reading.child(register(tr!("EN VIVO", "LIVE"), 8., palette().gold));
            }
            values = values.child(reading);
        }
        if !self.hide_ducats() {
            if let Some(ducats) = item.ducats() {
                let mut reading = div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(metal(DUCAT_MARK.clone(), 11., 15., 1.))
                    .child(mark(ducats.to_string(), 14., palette().gold));
                if verified && item.quantity() > 1 {
                    reading = reading.child(register(
                        trf!(
                            "· {} TOTAL",
                            "· {} TOTAL",
                            thousands(u64::from(ducats) * u64::from(item.quantity()))
                        ),
                        8.,
                        palette().platinum_deep,
                    ));
                }
                values = values.child(reading);
            } else if item.category() == Category::PrimePart {
                values = values.child(register(
                    tr!("SIN VALOR EN DUCADOS", "NO DUCAT VALUE"),
                    8.,
                    palette().platinum_deep,
                ));
            }
        }

        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(84.))
            .px(px(10.))
            .bg(rgb(palette().touchstone))
            .child(
                div()
                    .flex_none()
                    .size(px(56.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(palette().well))
                    .border_1()
                    .border_color(rgb(palette().rule))
                    .child(well),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(register(
                        inventory::category_name(item.category()),
                        8.,
                        palette().platinum_deep,
                    ))
                    .child(
                        mark(
                            crate::names::item(item.name()).to_uppercase(),
                            13.,
                            if held || !verified {
                                palette().platinum
                            } else {
                                palette().platinum_dim
                            },
                        )
                        .truncate(),
                    )
                    .child(marks)
                    .child(values),
            )
    }

    /// No inventory read yet: say why, and what would read one.
    fn unsynced(&self, cx: &mut Context<Self>) -> Div {
        let full = self.access() == Some(Access::Full);
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .py(px(28.))
            .max_w(px(640.))
            .child(register(
                tr!("SIN INVENTARIO SINCRONIZADO", "NO SYNCED INVENTORY"),
                9.,
                palette().gold,
            ))
            .child(prose(tr!(
                "El inventario completo (warframes, armas, compañeros, piezas, reliquias, recursos, planos, mods y arcanos) llega al sincronizar con el juego abierto. Solo el acceso Completo lo hace: lee de la memoria del juego, sin escribir nada, el ID de cuenta y un nonce, y pide el inventario a mobile.warframe.com.",
                "The full inventory (warframes, weapons, companions, parts, relics, resources, blueprints, mods and arcanes) arrives when syncing with the game open. Only Full access does it: it reads the account ID and a nonce from the game's memory without writing anything, and requests the inventory from mobile.warframe.com."
            )))
            .child(if full {
                prose(tr!(
                    "El acceso Completo está en vigor. Abre Warframe y pulsa SINCRONIZAR en la cabecera, o espera a que Void Lens lo detecte.",
                    "Full access is active. Open Warframe and press SYNC in the header, or wait for Void Lens to detect it."
                ))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .child(
                        stamp(
                            "choose-full",
                            tr!("ELEGIR EL ACCESO COMPLETO", "CHOOSE FULL ACCESS"),
                        )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenAccess))),
                    )
                    .into_any_element()
            })
    }
}

impl Render for InventoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit_page(window.viewport_size());
        self.request_thumbs();
        let narrow = compact(f32::from(window.viewport_size().width));
        let verified = self.verified();
        let (title, aside) = if verified || self.items.is_empty() {
            (
                tr!("INVENTARIO", "INVENTORY"),
                tr!(
                    "Todo lo que guarda tu cuenta: equipo, piezas, reliquias, recursos, mods y arcanos. Solo lectura del juego, guardado en local.",
                    "Everything your account holds: gear, parts, relics, resources, mods and arcanes. Read only from the game, stored locally."
                ),
            )
        } else {
            (
                tr!("INVENTARIO GUARDADO", "SAVED INVENTORY"),
                tr!(
                    "La última lectura sigue disponible para consultar y tasar. Sin el acceso Completo no se puede confirmar lo que tienes ahora.",
                    "The last read is still available to browse and price. Without Full access, what you have now cannot be confirmed."
                ),
            )
        };
        let mut sheet = div()
            .id("inventory")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                div()
                    .flex()
                    .when(narrow, |head| head.flex_col().items_start())
                    .when(!narrow, |head| {
                        head.flex_row().items_end().justify_between()
                    })
                    .gap(px(if narrow { 6. } else { 32. }))
                    .child(mark(
                        title,
                        if narrow { 26. } else { 44. },
                        palette().platinum,
                    ))
                    .when(!narrow, |head| {
                        head.child(div().max_w(px(360.)).child(prose(aside)))
                    }),
            );
        if self.items.is_empty() {
            return sheet.child(if self.loading && !self.synced {
                div().py(px(28.)).child(prose(tr!(
                    "Leyendo el inventario guardado…",
                    "Reading the saved inventory…"
                )))
            } else {
                self.unsynced(cx)
            });
        }
        sheet = sheet
            .child(self.band(narrow))
            .child(self.controls(cx, narrow));
        let shown = self.shown().to_vec();
        if shown.is_empty() {
            return sheet.child(div().py(px(28.)).child(prose(tr!(
                "Sin coincidencias. Prueba otra búsqueda o quita un filtro.",
                "No matches. Try another search or remove a filter."
            ))));
        }
        let mut grid = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(1.))
            .bg(rgb(palette().rule));
        for line in shown.chunks(self.columns) {
            let mut row = div().flex().gap(px(1.));
            for &index in line {
                row = row.child(self.entry(index));
            }
            for _ in line.len()..self.columns {
                row = row.child(div().flex_1().bg(rgb(palette().touchstone)));
            }
            grid = grid.child(row);
        }
        let pages = inventory::pages(self.selection.len(), self.page_size);
        sheet.child(grid).child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(
                    stamp("inventory-prev", tr!("← ANTERIOR", "← PREVIOUS")).on_click(cx.listener(
                        |v, _, _, cx| {
                            v.page = v.page.saturating_sub(1);
                            cx.notify()
                        },
                    )),
                )
                .child(register(
                    trf!("PÁGINA {} / {pages}", "PAGE {} / {pages}", self.page + 1),
                    9.,
                    palette().platinum_deep,
                ))
                .child(
                    stamp("inventory-next", tr!("SIGUIENTE →", "NEXT →")).on_click(cx.listener(
                        move |v, _, _, cx| {
                            v.page = (v.page + 1).min(pages - 1);
                            cx.notify()
                        },
                    )),
                ),
        )
    }
}
