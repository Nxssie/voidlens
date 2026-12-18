use crate::{
    backend::Shared,
    desktop::*,
    rivens::*,
    text_field::{FieldEvent, TextField},
};
use gpui::{prelude::*, *};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::PathBuf,
    sync::{Arc, mpsc},
};

#[path = "riven_card.rs"]
mod riven_card;
#[path = "riven_compare.rs"]
mod riven_compare;

struct Row {
    class: String,
    rank: u32,
    qty: u32,
    used: u32,
    raw: bool,
    single: bool,
    detail: Detail,
}
impl Row {
    fn quote<'a>(&self, market: &'a Market) -> Option<&'a Trade> {
        let rolled = if self.raw {
            false
        } else {
            self.detail.rolls? > 0
        };
        let name = if self.raw {
            None
        } else {
            Some(self.detail.weapon.as_ref()?)
        };
        market.trades.iter().find(|t| {
            t.class == self.class
                && t.rerolled == rolled
                && match (name, &t.compatibility) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                    _ => false,
                }
        })
    }
    fn suggestions(&self) -> Vec<&'static Recipe> {
        let melee = self.class.starts_with("Melee") || self.class.starts_with("Zaw");
        let has = |s: &str| {
            self.detail
                .traits
                .iter()
                .any(|t| t.trim_start_matches(['+', '−', '-']) == s)
        };
        RECIPES
            .iter()
            .filter(|(kind, a, b, _)| {
                (*kind == "Todos"
                    || (!self.class.starts_with("Companion")
                        && (*kind == "Cuerpo a cuerpo") == melee))
                    && has(a)
                    && has(b)
            })
            .collect()
    }
    fn metadata(&self) -> String {
        let d = &self.detail;
        let mut parts = vec![format!("Rango {}/8", self.rank)];
        if let Some(n) = d.rolls {
            parts.push(match n {
                0 => "Sin ciclos".into(),
                1 => "1 ciclo".into(),
                _ => format!("{n} ciclos"),
            });
        }
        if let Some(mr) = d.mastery {
            parts.push(format!("MR {mr}"))
        }
        if let Some(pol) = d.polarity.as_deref() {
            parts.push(
                match pol {
                    "AP_ATTACK" => "Madurai",
                    "AP_DEFENSE" => "Vazarin",
                    "AP_TACTIC" => "Naramon",
                    "AP_ANY" => "Sin polaridad",
                    other => other,
                }
                .to_owned(),
            );
        }
        parts.join("  ·  ")
    }
    fn display_name(&self) -> String {
        let kind = self.kind_spanish();
        match &self.detail.weapon {
            Some(w) => format!("{w} · {kind}"),
            None => format!("{} × {kind}", self.qty),
        }
    }
    fn kind_spanish(&self) -> String {
        match class(&self.class) {
            "Pistol" => "Pistola",
            "Melee" => "Cuerpo a cuerpo",
            "Shotgun" => "Escopeta",
            "Archgun" => "Archcañón",
            s => s,
        }
        .to_owned()
    }
    fn title_name(&self) -> String {
        if let Some(w) = self
            .detail
            .weapon
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return w.to_owned();
        }
        if self.raw {
            "Riven velado".into()
        } else if self.detail.group.is_empty() && self.qty > 1 {
            format!("{} × {}", self.qty, self.kind_spanish())
        } else if self.detail.group.is_empty() {
            self.kind_spanish()
        } else {
            format!("Riven · {}", self.kind_spanish())
        }
    }
    fn cycles_phrase(&self) -> String {
        match self.detail.rolls {
            Some(0) => "Sin ciclos".into(),
            Some(1) => "1 ciclo".into(),
            Some(n) => format!("{n} ciclos"),
            None => "Ciclos —".into(),
        }
    }
    fn polarity_label(&self) -> Option<&str> {
        let pol = self.detail.polarity.as_deref()?.trim();
        if pol.is_empty() {
            return None;
        }
        Some(match pol {
            "AP_ATTACK" => "Madurai",
            "AP_DEFENSE" => "Vazarin",
            "AP_TACTIC" => "Naramon",
            "AP_ANY" => "Sin polaridad",
            other => other,
        })
    }
    fn prime_candidate<'a>(&self, watch: &'a prime_watch::Watch) -> Option<&'a str> {
        if self.raw {
            return None;
        }
        let name = self.detail.weapon.as_deref()?.trim();
        watch.list.iter().find_map(|(frame, weapons)| {
            weapons
                .iter()
                .any(|w| w.eq_ignore_ascii_case(name))
                .then_some(frame.as_str())
        })
    }

    fn matches_query(&self, q: &str, watch: &prime_watch::Watch) -> bool {
        let q = normalize(q);
        if q.is_empty() {
            return true;
        }
        let recipes = self.suggestions();
        let mut hay = format!(
            "{} {} {} {} {} {}",
            self.title_name(),
            self.display_name(),
            self.class,
            self.kind_spanish(),
            self.metadata(),
            self.detail.traits.join(" "),
        );
        if let Some(frame) = self.prime_candidate(watch) {
            hay.push_str(&format!(" posible prime {frame}"));
        }
        hay.push(' ');
        hay.push_str(
            &recipes
                .iter()
                .map(|r| format!("{} {} {} {}", r.0, r.1, r.2, r.3))
                .collect::<Vec<_>>()
                .join(" "),
        );
        if self.raw {
            hay.push_str(" velado");
        }
        if self.used > 0 {
            hay.push_str(" equipado");
        }
        if !recipes.is_empty() {
            hay.push_str(" fusionable fusionables fusion");
        }
        if self.class.starts_with("Melee") || self.class.starts_with("Zaw") {
            hay.push_str(" melee cuerpo a cuerpo");
        }
        if let Some(rolls) = self.detail.rolls {
            hay.push_str(&format!(" {rolls} {}", self.cycles_phrase()));
        }
        if let Some(mr) = self.detail.mastery {
            hay.push_str(&format!(" mr {mr} maestria"));
        }
        normalize(&hay).contains(&q)
    }
}
#[derive(Default)]
struct Stock {
    rows: Vec<Row>,
    splicers: u32,
    transmuters: u32,
    used: u32,
}
fn load(dir: PathBuf, backend: Shared) -> Stock {
    let mut stock = Stock::default();
    let Some(view) = backend.view() else {
        return stock;
    };
    let c = view.collection();
    let mut details = fs::read(dir.join("rivens.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Snapshot>(&b).ok())
        .filter(|s| Some(s.at) == c.snapshot().map(|m| m.observed_at().unix_seconds()))
        .map(|s| s.mods)
        .unwrap_or_default();
    for i in c.items() {
        let qty = i.quantity();
        if i.name() == "Riven Splicer" {
            stock.splicers += qty
        }
        if i.name() == "Riven Transmuter" {
            stock.transmuters += qty
        }
        if !is_riven(i.id()) || qty == 0 {
            continue;
        }
        let used = i.equipped().unwrap_or_default();
        stock.used += used;
        let raw = i.id().contains("/Raw");
        let mut add = |mut detail: Detail, qty, used| {
            detail.image = detail
                .image
                .map(|file| {
                    format!("https://raw.githubusercontent.com/WFCD/warframe-items/master/data/img/{file}")
                })
                .or_else(|| i.image_url().map(str::to_owned));
            stock.rows.push(Row {
                class: i.name().into(),
                rank: i.rank().unwrap_or_default(),
                qty,
                used,
                raw,
                single: i.quantity() == 1,
                detail,
            })
        };
        if !raw && details.iter().filter(|d| d.group == i.id()).count() == qty as usize {
            for d in details.iter_mut().filter(|d| d.group == i.id()) {
                add(std::mem::take(d), 1, used)
            }
        } else {
            add(Detail::default(), qty, used)
        }
    }
    stock
}
#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Owned,
    Market,
    Splice,
    Transmute,
}
pub struct RivensView {
    images: HashMap<String, Arc<Image>>,
    requests: mpsc::Sender<String>,
    requested: HashSet<String>,
    dir: PathBuf,
    backend: Shared,
    stock: Stock,
    market: Option<Market>,
    status: String,
    search: Entity<TextField>,
    mode: Mode,
    watch: prime_watch::Watch,
    checking_watch: bool,
    only_prime_candidates: bool,
    only_splices: bool,
    page: usize,
    generation: u64,
    focus: FocusHandle,
    selected: Option<usize>,
    tier_filter: Option<u8>,
    advice_open: bool,
    guide: Option<advice::Guide>,
    loading_guide: bool,
    tips: Vec<Option<advice::Advice>>,
    /// warframe.market auction demand per weapon (lower case), asked when its advice is opened:
    /// `None` once the market had nothing to say.
    demand: HashMap<String, Option<auctions::Demand>>,
    asking: HashSet<String>,
    /// Overframe's tier list standings (read once a day) and each weapon's most voted builds.
    tiers: Option<overframe::Tiers>,
    loading_tiers: bool,
    builds: HashMap<String, Option<overframe::Meta>>,
    asking_builds: HashSet<String>,
    analysis_open: bool,
    compare: bool,
    compare_idx: Option<usize>,
    stock_loaded: bool,
    owned_sort: (usize, bool),
    market_sort: (usize, bool),
    gallery_scroll: ScrollHandle,
    /// Narrow content shows one panel at a time: the inspector when true, the gallery otherwise.
    narrow_inspector: bool,
}
impl Focusable for RivensView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl RivensView {
    pub fn new(dir: PathBuf, backend: Shared, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new("Buscar arma, clase o atributo", cx));
        cx.subscribe(&search, |v: &mut Self, _, _: &FieldEvent, cx| {
            v.page = 0;
            v.ensure_selection(cx);
            if v.compare {
                v.sync_compare(cx);
            }
            cx.notify()
        })
        .detach();
        let (requests, answers) = crate::thumbs::start(dir.clone());
        cx.spawn(async move |this, cx| {
            while let Ok((url, bytes)) = answers.recv().await {
                if this
                    .update(cx, |v, cx| {
                        if let Some(image) = bytes.and_then(crate::thumbs::image) {
                            v.images.insert(url, image);
                            cx.notify();
                        } else {
                            v.requested.remove(&url);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let watch = prime_watch::cached(&dir);
        Self {
            images: HashMap::new(),
            requested: HashSet::new(),
            requests,
            dir,
            backend,
            search,
            mode: Mode::Owned,
            watch,
            checking_watch: false,
            only_prime_candidates: false,
            only_splices: false,
            page: 0,
            generation: 0,
            stock: Stock::default(),
            market: None,
            status: String::new(),
            focus: cx.focus_handle(),
            selected: None,
            tier_filter: None,
            advice_open: false,
            guide: None,
            loading_guide: false,
            tips: vec![],
            demand: HashMap::new(),
            asking: HashSet::new(),
            tiers: None,
            loading_tiers: false,
            builds: HashMap::new(),
            asking_builds: HashSet::new(),
            analysis_open: false,
            compare: false,
            compare_idx: None,
            stock_loaded: false,
            owned_sort: (2, true),
            market_sort: (0, true),
            gallery_scroll: ScrollHandle::new(),
            narrow_inspector: false,
        }
    }

    /// Give the keyboard to the Rivens view when its tab or page opens.
    pub fn focus_view(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    fn update_tips(&mut self) {
        self.tips = self
            .stock
            .rows
            .iter()
            .map(|row| {
                if row.raw {
                    return None;
                }
                self.guide.as_ref()?.analyze(&row.detail)
            })
            .collect();
    }
    fn tip(&self, i: usize) -> Option<&advice::Advice> {
        self.tips.get(i)?.as_ref()
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.loading_guide {
            self.loading_guide = true;
            let dir = self.dir.clone();
            let task = cx.background_spawn(async move { advice::load(&dir) });
            cx.spawn(async move |this, cx| {
                let guide = task.await;
                let _ = this.update(cx, |v, cx| {
                    v.loading_guide = false;
                    if let Some(guide) = guide {
                        v.guide = Some(guide);
                        v.update_tips();
                        v.ensure_selection(cx);
                        if v.compare {
                            v.sync_compare(cx);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        if !self.checking_watch {
            self.checking_watch = true;
            let dir = self.dir.clone();
            let task = cx.background_spawn(async move { prime_watch::refresh(&dir) });
            cx.spawn(async move |this, cx| {
                let watch = task.await;
                let _ = this.update(cx, |v, cx| {
                    v.checking_watch = false;
                    v.watch = watch;
                    v.ensure_selection(cx);
                    if v.compare {
                        v.sync_compare(cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        self.generation += 1;
        let generation = self.generation;
        let (dir, backend) = (self.dir.clone(), self.backend.clone());
        let inventory = cx.background_spawn(async move { load(dir, backend) });
        let dir = self.dir.clone();
        if self.market.is_none() {
            self.status = "Consultando mercado semanal…".into()
        }
        let prices = cx.background_spawn(async move { market(&dir) });
        cx.spawn(async move |this, cx| {
            let stock = inventory.await;
            let _ = this.update(cx, |v, cx| {
                if v.generation == generation {
                    for url in stock.rows.iter().filter_map(|r| r.detail.image.as_ref()) {
                        if v.requested.insert(url.clone()) {
                            let _ = v.requests.send(url.clone());
                        }
                    }
                    v.stock = stock;
                    v.update_tips();
                    v.stock_loaded = true;
                    v.ensure_selection(cx);
                    if v.compare {
                        v.sync_compare(cx);
                    }
                    cx.notify()
                }
            });
            let result = prices.await;
            let _ = this.update(cx, |v, cx| {
                if v.generation == generation {
                    match result {
                        Ok((m, cached)) => {
                            v.status = format!(
                                "DE · PC · {}{}",
                                m.date,
                                if cached {
                                    " · sin conexión, datos guardados"
                                } else {
                                    ""
                                }
                            );
                            v.market = Some(m)
                        }
                        Err(_) => v.status = "Mercado semanal no disponible".into(),
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).text().trim().to_lowercase()
    }

    fn owned_visible(&self, q: &str) -> Vec<usize> {
        let nq = normalize(q.trim());
        let mut rows: Vec<usize> = self
            .stock
            .rows
            .iter()
            .enumerate()
            .filter(|(i, row)| {
                if let Some(t) = self.tier_filter
                    && self.tip(*i).map(|a| a.tier) != Some(t)
                {
                    return false;
                }
                if self.only_prime_candidates && row.prime_candidate(&self.watch).is_none() {
                    return false;
                }
                if self.only_splices && row.suggestions().is_empty() {
                    return false;
                }
                if nq.is_empty() {
                    return true;
                }
                if row.matches_query(q, &self.watch) {
                    return true;
                }
                self.market
                    .as_ref()
                    .and_then(|m| row.quote(m))
                    .is_some_and(|t| {
                        normalize(&format_number(t.median)).contains(&nq)
                            || format!("{:.0}", t.median).contains(&nq)
                    })
            })
            .map(|(i, _)| i)
            .collect();
        let (key, desc) = self.owned_sort;
        let rows_ref = &self.stock.rows;
        let market = self.market.as_ref();
        rows.sort_by(|&a, &b| {
            let (ra, rb) = (&rows_ref[a], &rows_ref[b]);
            let order = match key {
                3 => compare_opt(
                    self.tip(a).map(|t| t.tier as f64),
                    self.tip(b).map(|t| t.tier as f64),
                    desc,
                ),
                0 => compare_opt(
                    market.and_then(|m| ra.quote(m)).map(|t| t.pop),
                    market.and_then(|m| rb.quote(m)).map(|t| t.pop),
                    desc,
                ),
                1 => compare_opt(
                    market.and_then(|m| ra.quote(m)).map(|t| t.median),
                    market.and_then(|m| rb.quote(m)).map(|t| t.median),
                    desc,
                ),
                _ => {
                    if desc {
                        rb.rank.cmp(&ra.rank)
                    } else {
                        ra.rank.cmp(&rb.rank)
                    }
                }
            };
            order
                .then_with(|| {
                    ra.title_name()
                        .to_lowercase()
                        .cmp(&rb.title_name().to_lowercase())
                })
                .then_with(|| a.cmp(&b))
        });
        rows
    }

    fn ensure_selection(&mut self, cx: &App) {
        let q = self.query(cx);
        let visible = self.owned_visible(&q);
        self.ensure_selected_in(&visible);
        if let Some(position) = visible.iter().position(|&i| Some(i) == self.selected) {
            self.gallery_scroll.scroll_to_item(position);
        }
    }

    fn ensure_selected_in(&mut self, visible: &[usize]) {
        if visible.is_empty() {
            return;
        }
        if self
            .selected
            .is_some_and(|selected| visible.contains(&selected))
        {
            return;
        }
        self.selected = Some(visible[0]);
        // Debug builds only: `VOIDLENS_RIVEN` picks the first riven whose weapon contains it and
        // opens its advice, so the inspector can be captured without pointer input.
        if cfg!(debug_assertions)
            && let Ok(want) = std::env::var("VOIDLENS_RIVEN")
        {
            let want = want.to_lowercase();
            if let Some(&idx) = visible.iter().find(|&&i| {
                self.stock.rows[i]
                    .detail
                    .weapon
                    .as_deref()
                    .is_some_and(|w| w.to_lowercase().contains(&want))
            }) {
                self.selected = Some(idx);
                self.advice_open = true;
            }
        }
    }

    fn active_owned(&self, cx: &App) -> Option<usize> {
        let q = self.query(cx);
        let visible = self.owned_visible(&q);
        self.selected.filter(|idx| visible.contains(idx))
    }

    fn alternates(&self, left: usize) -> Vec<usize> {
        let Some(row) = self.stock.rows.get(left) else {
            return Vec::new();
        };
        self.stock
            .rows
            .iter()
            .enumerate()
            .filter(|(i, other)| *i != left && same_weapon(row, other))
            .map(|(i, _)| i)
            .collect()
    }

    fn sync_compare_after_select(&mut self, left: usize) {
        if !self.compare {
            self.compare_idx = None;
            return;
        }
        let alts = self.alternates(left);
        if alts.is_empty() {
            self.compare = false;
            self.compare_idx = None;
            return;
        }
        if let Some(previous) = self.compare_idx.filter(|idx| alts.contains(idx)) {
            self.compare_idx = Some(previous);
        } else {
            self.compare_idx = Some(alts[0]);
        }
    }

    fn sync_compare(&mut self, cx: &App) {
        if !self.compare {
            self.compare_idx = None;
            return;
        }
        let Some(left) = self.active_owned(cx) else {
            self.compare = false;
            self.compare_idx = None;
            return;
        };
        let alts = self.alternates(left);
        if alts.is_empty() {
            self.compare = false;
            self.compare_idx = None;
            return;
        }
        if let Some(previous) = self.compare_idx.filter(|idx| alts.contains(idx)) {
            self.compare_idx = Some(previous);
        } else {
            self.compare_idx = Some(alts[0]);
        }
    }

    fn toggle_compare(&mut self, cx: &mut Context<Self>) {
        if self.compare {
            self.compare = false;
            self.compare_idx = None;
            cx.notify();
            return;
        }
        let Some(left) = self.active_owned(cx) else {
            return;
        };
        let alts = self.alternates(left);
        if let Some(&right) = alts.first() {
            self.compare = true;
            self.compare_idx = Some(right);
            cx.notify();
        }
    }

    fn toggle_splices(&mut self, cx: &mut Context<Self>) {
        self.only_splices = !self.only_splices;
        self.filters_changed(cx);
    }

    fn filters_changed(&mut self, cx: &mut Context<Self>) {
        self.page = 0;
        self.ensure_selection(cx);
        if self.compare {
            self.sync_compare(cx);
        }
        cx.notify();
    }

    fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.tier_filter = None;
        self.only_prime_candidates = false;
        self.only_splices = false;
        self.search.update(cx, |s, cx| s.clear(cx));
        self.filters_changed(cx);
    }

    fn step_owned(&mut self, delta: i32, cx: &mut Context<Self>) {
        let q = self.query(cx);
        let visible = self.owned_visible(&q);
        if visible.is_empty() {
            return;
        }
        let at = self
            .selected
            .and_then(|selected| visible.iter().position(|&idx| idx == selected));
        let next = match at {
            Some(pos) => {
                ((pos as isize + delta as isize).rem_euclid(visible.len() as isize)) as usize
            }
            None if delta >= 0 => 0,
            None => visible.len() - 1,
        };
        let idx = visible[next];
        self.selected = Some(idx);
        self.gallery_scroll.scroll_to_item(next);
        self.sync_compare_after_select(idx);
        cx.notify();
    }

    fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.compare {
            self.compare = false;
            self.compare_idx = None;
            cx.notify();
            return true;
        }
        if !self.search.read(cx).text().is_empty() {
            self.search.update(cx, |s, cx| s.clear(cx));
            self.page = 0;
            self.ensure_selection(cx);
            cx.notify();
            return true;
        }
        if !self.focus.is_focused(window) {
            window.focus(&self.focus);
            return true;
        }
        false
    }

    fn escape_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key != "escape"
            || key.modifiers.control
            || key.modifiers.alt
            || key.modifiers.platform
        {
            return;
        }
        if self.handle_escape(window, cx) {
            cx.stop_propagation();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return;
        }
        match key.key.as_str() {
            "/" => {
                window.focus(&self.search.focus_handle(cx));
                cx.stop_propagation();
                cx.notify();
            }
            "f" | "F" if self.mode == Mode::Owned => {
                self.toggle_splices(cx);
                cx.stop_propagation();
            }
            "c" | "C" if self.mode == Mode::Owned => {
                self.toggle_compare(cx);
                cx.stop_propagation();
            }
            "up" | "left" if self.mode == Mode::Owned => {
                self.step_owned(-1, cx);
                cx.stop_propagation();
            }
            "down" | "right" if self.mode == Mode::Owned => {
                self.step_owned(1, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.to_lowercase().chars() {
        out.push(match ch {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        });
    }
    out
}

fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "—".into();
    }
    if value.fract().abs() < 0.005 {
        format!("{value:.0}")
    } else {
        let mut out = format!("{value:.2}");
        while out.ends_with('0') {
            out.pop();
        }
        if out.ends_with('.') {
            out.pop();
        }
        out.replace('.', ",")
    }
}

fn compare_opt(a: Option<f64>, b: Option<f64>, desc: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Some(x), Some(y)) => {
            if desc {
                y.total_cmp(&x)
            } else {
                x.total_cmp(&y)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare_f64(a: f64, b: f64, desc: bool) -> std::cmp::Ordering {
    if desc {
        b.total_cmp(&a)
    } else {
        a.total_cmp(&b)
    }
}

fn same_weapon(a: &Row, b: &Row) -> bool {
    match (
        a.detail.weapon.as_deref().map(str::trim),
        b.detail.weapon.as_deref().map(str::trim),
    ) {
        (Some(x), Some(y)) if !x.is_empty() && !y.is_empty() => x.eq_ignore_ascii_case(y),

        _ => false,
    }
}

fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    if words.len() > 1 {
        let mut out: String = words[0].chars().take(2).collect();
        if let Some(ch) = words[1].chars().next() {
            out.push(ch);
        }
        out.to_uppercase()
    } else {
        name.chars().take(3).collect::<String>().to_uppercase()
    }
}

fn strong(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(REGISTER)
        .font_weight(FontWeight::BOLD)
        .text_size(px(size))
        .line_height(px(size * 1.16))
        .text_color(rgb(color))
        .whitespace_nowrap()
        .child(text.into())
}

fn plain(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(REGISTER)
        .text_size(px(size))
        .line_height(px(size * 1.35))
        .text_color(rgb(color))
        .whitespace_nowrap()
        .child(text.into())
}

fn note(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(REGISTER)
        .text_size(px(size))
        .line_height(px(size * 1.45))
        .text_color(rgb(color))
        .whitespace_normal()
        .child(text.into())
}

fn upper(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    let size = size.max(11.);
    div()
        .font_family(REGISTER)
        .font_weight(FontWeight::BOLD)
        .text_size(px(size))
        .line_height(px(size * 1.2))
        .text_color(rgb(color))
        .whitespace_nowrap()
        .child(text.into().to_uppercase())
}

fn alpha(color: u32, opacity: f32) -> Hsla {
    Hsla::from(rgb(color)).opacity(opacity)
}

fn alpha_text(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    let size = size.max(10.);
    div()
        .font_family(REGISTER)
        .font_weight(FontWeight::BOLD)
        .text_size(px(size))
        .line_height(px(size * 1.2))
        .text_color(color)
        .whitespace_nowrap()
        .child(text.into())
}

fn small_label(text: impl Into<SharedString>, color: u32) -> Div {
    upper(text, 11., color)
}

/// A titled band inside the advice: a rule above, the title left, an optional control right.
fn section(title: &str, right: Option<AnyElement>) -> Div {
    let p = palette();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .mt(px(6.))
        .pt(px(8.))
        .border_t_1()
        .border_color(rgb(p.rule))
        .child(small_label(title.to_owned(), p.platinum_deep))
        .children(right)
}

/// Whole months since a `YYYY-MM-DD` date, against the system clock.
fn months_since(date: &str) -> Option<i64> {
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let now = (crate::store::now() as i64) / 2_629_746;
    Some(now - ((year - 1970) * 12 + month - 1))
}

/// A note's reading as chips, in the panel's words. A chip the riven on screen already carries
/// is lit and ticked, so what is missing stands out.
fn reading_chips(r: &glossary::Reading, traits: &[String]) -> Div {
    let p = palette();
    let has = |sign: char, name: &str| {
        traits
            .iter()
            .any(|t| t.strip_prefix(sign).is_some_and(|n| n.trim() == name))
    };
    let chip = |text: String, mine: bool, color: u32| {
        div()
            .px(px(6.))
            .py(px(2.))
            .border_1()
            .border_color(rgb(if mine { p.gold } else { p.rule_control }))
            .bg(if mine {
                alpha(p.gold, 0.12)
            } else {
                Hsla::from(rgb(p.well))
            })
            .child(alpha_text(
                if mine { format!("✓ {text}") } else { text },
                10.5,
                Hsla::from(rgb(if mine { p.gold } else { color })),
            ))
    };
    let matched = r.positives.iter().filter(|n| has('+', n)).count();
    let mut chips = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(4.))
        .mt(px(3.));
    chips = chips.child(alpha_text(
        if r.positives.is_empty() {
            "RIVEN".to_owned()
        } else {
            format!("RIVEN · TIENES {matched} DE {}", r.positives.len())
        },
        10.,
        Hsla::from(rgb(p.platinum_deep)),
    ));
    for &n in &r.splice {
        chips = chips.child(chip(format!("Fusionar {n}"), false, p.gold));
    }
    for &n in &r.positives {
        chips = chips.child(chip(format!("+{n}"), has('+', n), p.platinum));
    }
    for &n in &r.negatives {
        chips = chips.child(chip(format!("−{n}"), has('−', n), p.oxblood));
    }
    chips
}

fn line(cols: [String; 4], heading: bool) -> Div {
    let p = palette();
    let row = div()
        .flex()
        .flex_col()
        .py(px(6.))
        .px(px(10.))
        .border_b_1()
        .border_color(rgb(p.rule))
        .when(heading, |r| r.bg(rgb(p.plate)));
    let mut cells = div().flex().items_center().gap(px(8.));
    for (i, s) in cols.into_iter().enumerate() {
        cells = cells.child(
            mark(
                s,
                if heading { 12. } else { 14. },
                if heading {
                    p.platinum_dim
                } else if i == 0 {
                    p.gold
                } else {
                    p.platinum
                },
            )
            .flex_1()
            .min_w_0(),
        )
    }
    row.child(cells)
}
fn stats(t: Option<&Trade>) -> [String; 2] {
    t.map(|t| [format!("{} pl", t.median), format!("{} / 100", t.pop)])
        .unwrap_or_else(|| ["—".into(), "—".into()])
}
fn class(s: &str) -> &str {
    s.trim_end_matches(" Riven Mod")
}
type Recipe = (&'static str, &'static str, &'static str, &'static str);

fn trade_name(t: &Trade) -> String {
    let kind = match class(&t.class) {
        "Pistol" => "Pistola",
        "Melee" => "Cuerpo a cuerpo",
        "Shotgun" => "Escopeta",
        "Archgun" => "Archcañón",
        s => s,
    };
    t.compatibility
        .as_ref()
        .map(|s| format!("{s} · {kind}"))
        .unwrap_or_else(|| format!("{kind} · velado"))
}

fn art_colors() -> (u32, u32) {
    match current() {
        Theme::Tenno => (0x162426, 0xe8e7df),
        Theme::Orbiter => (0x071922, 0xf5f2e6),
        Theme::Orokin => (0x0b0c18, 0xf8efdf),
    }
}

fn paint_circle(
    window: &mut Window,
    origin: Point<Pixels>,
    cx: f32,
    cy: f32,
    radius: f32,
    color: Hsla,
) {
    let mut path = PathBuilder::stroke(px(1.));
    crate::theme::ellipse(&mut path, cx, cy, radius, radius, 0.);
    path.translate(origin);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn art_backdrop(hero: bool, compact: bool) -> Div {
    let (_, ink) = art_colors();
    let cy = if hero { 0.46 } else { 0.5 };
    div().absolute().inset_0().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if w <= 0. || h <= 0. {
                    return;
                }
                let step = if hero { 34. } else { 30. };
                let grid_color = alpha(ink, 0.045);
                let mut grid = PathBuilder::stroke(px(1.));
                let mut y = step;
                while y < h {
                    grid.move_to(point(px(0.), px(y)));
                    grid.line_to(point(px(w), px(y)));
                    y += step;
                }
                let mut x = step;
                while x < w {
                    grid.move_to(point(px(x), px(0.)));
                    grid.line_to(point(px(x), px(h)));
                    x += step;
                }
                grid.translate(bounds.origin);
                if let Ok(path) = grid.build() {
                    window.paint_path(path, grid_color);
                }
                if !compact {
                    if hero {
                        paint_circle(
                            window,
                            bounds.origin,
                            w * 0.5,
                            h * cy,
                            w * 0.39,
                            alpha(ink, 0.15),
                        );
                        paint_circle(
                            window,
                            bounds.origin,
                            w * 0.5,
                            h * cy,
                            w * 0.26,
                            alpha(ink, 0.09),
                        );
                        paint_circle(
                            window,
                            bounds.origin,
                            w * 0.5,
                            h * cy,
                            w * 0.5,
                            alpha(ink, 0.05),
                        );
                    } else {
                        let r = h.max(120.) * 0.62;
                        paint_circle(window, bounds.origin, w * 0.5, h * cy, r, alpha(ink, 0.17));
                        paint_circle(
                            window,
                            bounds.origin,
                            w * 0.5,
                            h * cy,
                            r * 0.63,
                            alpha(ink, 0.10),
                        );
                    }
                }
            },
        )
        .size_full(),
    )
}

fn corner_mark(color: u32) -> Div {
    div()
        .absolute()
        .top_0()
        .right_0()
        .w(px(9.))
        .h(px(9.))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    let mut path = PathBuilder::fill();
                    path.add_polygon(
                        &[
                            point(bounds.origin.x, bounds.origin.y),
                            point(bounds.origin.x + px(w), bounds.origin.y),
                            point(bounds.origin.x + px(w), bounds.origin.y + px(h)),
                        ],
                        true,
                    );
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(color));
                    }
                },
            )
            .size_full(),
        )
}

/// Gallery tile or inspector hero artwork, with a dark plate and an initials signature
/// fallback while a weapon thumbnail is unavailable.
fn art_panel(
    row: &Row,
    idx: usize,
    image: Option<&Arc<Image>>,
    compact: bool,
    hero: bool,
    fixed_w: Option<f32>,
    fixed_h: Option<f32>,
) -> Div {
    let p = palette();
    let (art_bg, art_ink) = art_colors();
    let mut panel = div()
        .relative()
        .overflow_hidden()
        .bg(rgb(art_bg))
        .border_color(rgb(p.platinum));
    panel = if let Some(w) = fixed_w {
        panel.w(px(w)).flex_none()
    } else {
        panel.w_full()
    };
    panel = if let Some(h) = fixed_h {
        panel.h(px(h)).flex_none()
    } else if hero {
        panel.min_h(px(340.))
    } else {
        panel
    };
    panel = if hero {
        panel.border_1()
    } else if compact {
        panel.border_r_1()
    } else {
        panel.border_b_1()
    };
    panel = panel.child(art_backdrop(hero, compact));
    let number_size = if hero {
        if compact { 9.5 } else { 10.5 }
    } else if compact {
        9.5
    } else {
        10.
    };
    if hero || !compact || !row.single || row.used == 0 {
        panel = panel.child(
            div()
                .absolute()
                .top(px(if compact {
                    4.
                } else if hero {
                    14.
                } else {
                    6.
                }))
                .left(px(if compact {
                    5.
                } else if hero {
                    15.
                } else {
                    8.
                }))
                .child(alpha_text(
                    format!("Nº {:02}", idx + 1),
                    number_size,
                    alpha(art_ink, 0.62),
                )),
        );
    }
    if let Some(image) = image {
        panel = panel.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p(px(if compact {
                    6.
                } else if hero {
                    if compact { 6. } else { 16. }
                } else {
                    12.
                }))
                .child(
                    img(image.clone())
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Contain),
                ),
        );
    } else {
        let name = row.title_name();
        let initial_size = if hero {
            if compact { 38. } else { 92. }
        } else if compact {
            21.
        } else {
            31.
        };
        let mut sig = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .child(
                div()
                    .font_family(REGISTER)
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(initial_size))
                    .line_height(px(initial_size))
                    .text_color(alpha(art_ink, 0.17))
                    .child(initials(&name)),
            );
        if hero && !compact {
            sig = sig.child(alpha_text(
                format!("{} · sin lámina", row.kind_spanish().to_uppercase()),
                9.,
                alpha(art_ink, 0.42),
            ));
        } else if !hero && !compact {
            sig = sig.child(alpha_text(
                row.kind_spanish().to_uppercase(),
                9.,
                alpha(art_ink, 0.42),
            ));
        }
        panel = panel.child(sig);
    }
    if !hero && row.used > 0 && row.single {
        panel = panel.child(
            div()
                .absolute()
                .top(px(if compact { 4. } else { 5. }))
                .right(px(if compact { 4. } else { 5. }))
                .px(px(4.))
                .py(px(2.))
                .bg(rgb(p.gold))
                .child(alpha_text("EQUIPADO", 10., Hsla::from(rgb(p.touchstone)))),
        );
    }
    if hero {
        panel = panel.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .px(px(if compact { 8. } else { 12. }))
                .py(px(if compact { 4. } else { 6. }))
                .bg(alpha(art_bg, 0.78))
                .border_t_1()
                .border_color(alpha(art_ink, 0.16))
                .child(alpha_text(
                    format!("Riven mod · {}", row.kind_spanish()),
                    if compact { 10. } else { 11. },
                    alpha(art_ink, 0.62),
                ))
                .child(alpha_text(
                    format!("R{} / 8", row.rank),
                    if compact { 10. } else { 11. },
                    alpha(art_ink, 0.62),
                )),
        );
    }
    panel
}

fn badge(text: impl Into<SharedString>, kind: u8) -> Div {
    let p = palette();
    let (color, border, bg): (u32, Hsla, Hsla) = match kind {
        0 => (
            p.touchstone,
            Hsla::from(rgb(p.gold)),
            Hsla::from(rgb(p.gold)),
        ),
        1 => (
            p.gold,
            Hsla::from(rgb(p.gold)),
            Hsla::from(rgb(p.gold)).opacity(0.0),
        ),
        2 => (
            p.platinum_deep,
            Hsla::from(rgb(p.rule_control)).opacity(0.45),
            Hsla::from(rgb(p.touchstone)).opacity(0.0),
        ),
        _ => (
            p.platinum_dim,
            Hsla::from(rgb(p.rule)),
            Hsla::from(rgb(p.touchstone)),
        ),
    };
    div()
        .flex_none()
        .px(px(5.))
        .py(px(2.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .child(alpha_text(text, 9., Hsla::from(rgb(color))))
}

fn ticks(pop: Option<f64>, compact: bool) -> Div {
    let p = palette();
    let on = pop
        .map(|value| (value / 10.).round() as i32)
        .unwrap_or(0)
        .clamp(0, 10);
    let mut row = div().flex().gap(px(if compact { 2. } else { 3. }));
    for i in 0..10 {
        row = row.child(
            div()
                .w(px(if compact { 7. } else { 10. }))
                .h(px(if compact { 4. } else { 5. }))
                .bg(rgb(if i < on { p.platinum } else { p.raised })),
        );
    }
    row
}

fn mode_button(
    id: &'static str,
    label: &'static str,
    active: bool,
    compact: bool,
) -> Stateful<Div> {
    let p = palette();
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .px(px(if compact { 8. } else { 11. }))
        .py(px(if compact { 4. } else { 6. }))
        .border_1()
        .border_color(rgb(if active { p.gold } else { p.rule }))
        .when(active, |b| b.bg(alpha(p.gold, 0.08)))
        .when(!active, |b| b.bg(rgb(p.touchstone)))
        .hover(|style| style.border_color(rgb(p.gold)).bg(rgb(p.plate)))
        .child(
            div()
                .font_family(REGISTER)
                .font_weight(FontWeight::BOLD)
                .text_size(px(12.))
                .line_height(px(15.))
                .text_color(rgb(if active { p.gold } else { p.platinum_dim }))
                .child(label),
        )
}

fn chip_button(
    id: &'static str,
    label: impl Into<SharedString>,
    count: Option<String>,
    active: bool,
) -> Stateful<Div> {
    let p = palette();
    let mut chip = div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(7.))
        .px(px(9.))
        .py(px(6.))
        .border_1()
        .border_color(rgb(if active { p.gold } else { p.rule_control }))
        .bg(if active {
            alpha(p.gold, 0.08)
        } else {
            Hsla::from(rgb(p.well))
        })
        .hover(|style| style.border_color(rgb(p.gold)))
        .child(alpha_text(
            label,
            9.5,
            Hsla::from(rgb(if active { p.gold } else { p.platinum })),
        ));
    if let Some(count) = count {
        chip = chip.child(alpha_text(
            count,
            10.,
            Hsla::from(rgb(if active { p.gold } else { p.platinum_deep })),
        ));
    }
    chip
}

fn sort_button(
    id: &'static str,
    label: &'static str,
    active: bool,
    descending: bool,
) -> Stateful<Div> {
    let p = palette();
    let text = if active {
        format!("{label} {}", if descending { "↓" } else { "↑" })
    } else {
        label.to_owned()
    };
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .px(px(8.))
        .py(px(5.))
        .border_1()
        .border_color(rgb(if active { p.gold } else { p.rule }))
        .bg(if active {
            alpha(p.gold, 0.06)
        } else {
            alpha(p.touchstone, 0.0)
        })
        .hover(|style| style.border_color(rgb(p.rule_control)))
        .child(
            div()
                .font_family(REGISTER)
                .font_weight(FontWeight::BOLD)
                .text_size(px(10.5))
                .line_height(px(13.))
                .text_color(rgb(if active { p.gold } else { p.platinum_dim }))
                .child(text),
        )
}

fn nav_button(id: &'static str, label: &'static str, enabled: bool) -> Stateful<Div> {
    let p = palette();
    div()
        .id(id)
        .flex_none()
        .size(px(23.))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(rgb(if enabled { p.rule_control } else { p.rule }))
        .bg(rgb(p.well))
        .when(enabled, |b| {
            b.cursor_pointer()
                .hover(|style| style.border_color(rgb(p.gold)))
        })
        .when(!enabled, |b| b.opacity(0.35))
        .child(
            div()
                .font_family(REGISTER)
                .text_size(px(15.))
                .line_height(px(17.))
                .text_color(rgb(p.platinum))
                .child(label),
        )
}

fn fact(label: &'static str, value: String, first: bool) -> Div {
    let p = palette();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .py(px(5.))
        .when(first, |f| f.pr(px(8.)))
        .when(!first, |f| {
            f.pl(px(8.))
                .border_l_1()
                .border_color(Hsla::from(rgb(p.rule_control)).opacity(0.3))
        })
        .child(small_label(label, p.platinum_deep))
        .child(strong(value, 12.5, p.platinum).truncate())
}

impl RivensView {
    fn visible_market(&self, q: &str) -> Vec<usize> {
        let Some(market) = &self.market else {
            return Vec::new();
        };
        let nq = normalize(q.trim());
        let mut rows: Vec<usize> = market
            .trades
            .iter()
            .enumerate()
            .filter(|(_, trade)| nq.is_empty() || normalize(&trade_name(trade)).contains(&nq))
            .map(|(i, _)| i)
            .collect();
        let (key, desc) = self.market_sort;
        rows.sort_by(|&a, &b| {
            let (ta, tb) = (&market.trades[a], &market.trades[b]);
            let order = match key {
                0 => compare_f64(ta.pop, tb.pop, desc),
                1 => compare_f64(ta.median, tb.median, desc),
                _ => {
                    let order = trade_name(ta)
                        .to_lowercase()
                        .cmp(&trade_name(tb).to_lowercase());
                    if desc { order.reverse() } else { order }
                }
            };
            order
                .then_with(|| trade_name(ta).cmp(&trade_name(tb)))
                .then_with(|| a.cmp(&b))
        });
        rows
    }

    fn render_mode_bar(&self, compact: bool, narrow: bool, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let mut tabs = div()
            .flex()
            .when(narrow, |tabs| tabs.flex_wrap())
            .items_center()
            .gap(px(if compact { 5. } else { 7. }));
        for (i, (m, s)) in [
            (Mode::Owned, "Mis Rivens"),
            (Mode::Market, "Ventas PC"),
            (Mode::Splice, "Guía de fusiones"),
            (Mode::Transmute, "Transmutación"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.mode == m;
            let id = match i {
                0 => "riven-mode-0",
                1 => "riven-mode-1",
                2 => "riven-mode-2",
                _ => "riven-mode-3",
            };
            tabs = tabs.child(mode_button(id, s, active, compact).on_click(cx.listener(
                move |v, _, window, cx| {
                    window.focus(&v.focus);
                    if v.mode == m {
                        return;
                    }
                    v.mode = m;
                    v.page = 0;
                    if m == Mode::Owned {
                        v.ensure_selection(cx);
                        if v.compare {
                            v.sync_compare(cx);
                        }
                    }
                    cx.notify();
                },
            )));
        }
        let hints = if self.mode == Mode::Owned {
            if compact {
                "/ buscar · F fusionables · C comparar · ↑↓ fichas · Esc"
            } else {
                "↑↓←→ fichas · / buscar · F fusionables · C comparar · Esc cerrar"
            }
        } else {
            "/ buscar · Esc limpiar"
        };
        div()
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(if narrow { 4. } else { 10. }))
            .when(narrow, |bar| bar.flex_wrap().py(px(3.)))
            .when(!narrow, |bar| bar.h(px(if compact { 30. } else { 34. })))
            .border_b_1()
            .border_color(rgb(p.rule))
            .child(tabs)
            .when(!narrow, |bar| {
                bar.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(plain(hints, 10.5, p.platinum_deep)),
                )
            })
    }

    fn render_search(&self, width: f32, compact: bool, q: &str, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let has_query = !q.is_empty();
        let mut clear = div()
            .id("riven-search-clear")
            .flex_none()
            .cursor_pointer()
            .px(px(3.))
            .py(px(2.))
            .hover(|style| style.text_color(rgb(p.gold)))
            .child(plain("×", 16., p.platinum_dim));
        if has_query {
            clear = clear.on_click(cx.listener(|v, _, window, cx| {
                window.focus(&v.focus);
                v.clear_filters(cx);
            }));
        }
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .w(px(width))
            .flex_none()
            .child(plain("Buscar /", 11., p.platinum_deep))
            .child(div().flex_1().min_w_0().child(self.search.clone()))
            .when(has_query, |row| row.child(clear))
            .when(!has_query && compact, |row| row.child(div().w(px(0.))))
    }

    fn render_tile(
        &self,
        idx: usize,
        compact: bool,
        tight: bool,
        art_h: f32,
        tile_w: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = palette();
        let row = &self.stock.rows[idx];
        let image = row
            .detail
            .image
            .as_ref()
            .and_then(|url| self.images.get(url));
        let trade = self.market.as_ref().and_then(|m| row.quote(m));
        let selected = self.selected == Some(idx);
        let recipes = row.suggestions();
        let tile_h = if compact {
            if tight { 76. } else { 84. }
        } else {
            art_h + 75.
        };
        let art_w = if compact {
            if tight { 76. } else { 84. }
        } else {
            tile_w
        };
        let art = art_panel(
            row,
            idx,
            image,
            compact,
            false,
            Some(art_w),
            Some(if compact { tile_h } else { art_h }),
        );
        let meta = format!(
            "R{} · {} · MR {}",
            row.rank,
            row.cycles_phrase(),
            row.detail
                .mastery
                .map(|mr| mr.to_string())
                .unwrap_or_else(|| "—".into())
        );
        let price = trade
            .map(|t| format_number(t.median))
            .unwrap_or_else(|| "—".into());
        let mut bottom = div()
            .flex()
            .items_baseline()
            .justify_between()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(3.))
                    .child(strong(price, if compact { 12. } else { 14. }, p.platinum))
                    .when(trade.is_some(), |r| {
                        r.child(plain("pl", 10., p.platinum_deep))
                    }),
            )
            .when(!recipes.is_empty(), |r| {
                r.child(upper(
                    format!(
                        "{} {}",
                        recipes.len(),
                        if recipes.len() == 1 {
                            "fusión"
                        } else {
                            "fusiones"
                        }
                    ),
                    9.5,
                    p.gold,
                ))
            });
        if compact {
            bottom = bottom.mt(px(0.)).pt(px(1.));
        } else {
            bottom = bottom
                .mt(px(3.))
                .pt(px(5.))
                .border_t_1()
                .border_color(Hsla::from(rgb(p.rule_control)).opacity(0.26));
        }
        let info = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .when(compact, |i| {
                i.justify_center().gap(px(1.)).py(px(5.)).px(px(9.))
            })
            .when(!compact, |i| i.gap(px(2.)).py(px(8.)).px(px(11.)))
            .child(
                strong(
                    self.tip(idx).map_or_else(
                        || row.title_name(),
                        |t| format!("{} · {}", advice::TIERS[t.tier as usize], row.title_name()),
                    ),
                    if compact { 14. } else { 16. },
                    p.platinum,
                )
                .truncate(),
            )
            .child(if row.prime_candidate(&self.watch).is_some() {
                upper(
                    format!("Posible Prime · {}", row.kind_spanish()),
                    9.5,
                    p.gold,
                )
                .truncate()
            } else {
                upper(row.kind_spanish(), 9.5, p.platinum_deep).truncate()
            })
            .child(plain(meta, if compact { 10.5 } else { 11.2 }, p.platinum_dim).truncate())
            .child(bottom);
        div()
            .id(SharedString::from(format!("riven-tile-{idx}")))
            .relative()
            .cursor_pointer()
            .min_w_0()
            .flex()
            .when(compact, |t| t.flex_row().h(px(tile_h)))
            .when(!compact, |t| t.flex_col().w(px(tile_w)))
            .bg(rgb(p.touchstone))
            .border_1()
            .border_color(rgb(if selected { p.gold } else { p.rule }))
            .hover(|style| style.border_color(rgb(if selected { p.gold } else { p.rule_control })))
            .when(selected, |t| {
                t.shadow(vec![BoxShadow {
                    color: rgb(p.gold).into(),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                }])
                .child(corner_mark(p.gold))
            })
            .child(art)
            .child(info)
            .on_click(cx.listener(move |v, _, window, cx| {
                window.focus(&v.focus);
                v.selected = Some(idx);
                v.narrow_inspector = true;
                v.page = 0;
                v.sync_compare_after_select(idx);
                cx.notify();
            }))
    }

    fn render_owned_head(&self, compact: bool, tight: bool) -> Div {
        let p = palette();
        let total: u32 = self.stock.rows.iter().map(|r| r.qty).sum();
        let overline = if self.stock_loaded {
            format!(
                "Colección · {} Rivens · {} equipados",
                total, self.stock.used
            )
        } else {
            "Colección · cargando inventario".to_owned()
        };
        let date = self
            .market
            .as_ref()
            .map(|m| m.date.as_str())
            .unwrap_or("sin datos");
        let lead = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(register("◆", 9., p.gold))
                    .child(upper(overline, 10., p.platinum_deep)),
            )
            .child(
                div()
                    .font_family(REGISTER)
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(if tight {
                        27.
                    } else if compact {
                        32.
                    } else {
                        44.
                    }))
                    .line_height(px(if tight {
                        29.
                    } else if compact {
                        34.
                    } else {
                        44.
                    }))
                    .text_color(rgb(p.gold))
                    .child("Rivens"),
            );
        let mut stamp = div()
            .flex_none()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(2.))
            .border_l_1()
            .border_color(rgb(p.rule))
            .pl(px(if compact { 12. } else { 20. }))
            .child(upper(format!("Ventas · PC · {date}"), 10., p.platinum_deep))
            .child(strong(
                "Mediana y popularidad",
                if compact { 11. } else { 12. },
                p.platinum,
            ));
        if !tight {
            stamp = stamp.child(div().max_w(px(250.)).truncate().child(plain(
                self.status.clone(),
                10.,
                p.platinum_deep,
            )));
        }
        let mut head = div()
            .flex_none()
            .w_full()
            .flex()
            .items_end()
            .gap(px(if compact { 18. } else { 40. }))
            .pt(px(if tight {
                4.
            } else if compact {
                8.
            } else {
                16.
            }))
            .pb(px(if tight {
                5.
            } else if compact {
                8.
            } else {
                12.
            }))
            .child(lead);
        if !compact {
            head = head.child(
                div()
                    .max_w(px(440.))
                    .pb(px(2.))
                    .child(note(
                        "La fusión de atributos combina dos atributos del mismo Riven y añade otro aleatorio. Las cifras corresponden al arma base y al rango del mod.",
                        12.5,
                        p.platinum_dim,
                    )),
            );
        }
        head.child(stamp)
    }

    fn render_owned_toolbar(
        &self,
        width: f32,
        compact: bool,
        q: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = palette();
        let search_w = if compact {
            (width * 0.25).clamp(190., 236.)
        } else {
            306.
        };
        let fusionables = self
            .stock
            .rows
            .iter()
            .filter(|r| !r.suggestions().is_empty())
            .count();
        let mut sort_group = div().flex().items_center().gap(px(4.));
        if !compact {
            sort_group = sort_group.child(plain("Ordenar por", 10.5, p.platinum_deep).mr(px(3.)));
        }
        for (key, label) in [
            (0, "Popularidad"),
            (1, "Mediana"),
            (2, "Rango"),
            (3, "Tier"),
        ] {
            let active = self.owned_sort.0 == key;
            let id = match key {
                0 => "riven-order-0",
                1 => "riven-order-1",
                3 => "riven-order-3",
                _ => "riven-order-2",
            };
            sort_group =
                sort_group.child(sort_button(id, label, active, self.owned_sort.1).on_click(
                    cx.listener(move |v, _, window, cx| {
                        window.focus(&v.focus);
                        if v.owned_sort.0 == key {
                            v.owned_sort.1 = !v.owned_sort.1;
                        } else {
                            v.owned_sort = (key, true);
                        }
                        v.ensure_selection(cx);
                        v.page = 0;
                        cx.notify();
                    }),
                ));
        }
        let visible = self.owned_visible(q);
        let shown: u32 = visible.iter().map(|&i| self.stock.rows[i].qty).sum();
        let total: u32 = self.stock.rows.iter().map(|r| r.qty).sum();
        div()
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .gap(px(if compact { 10. } else { 16. }))
            .py(px(if compact { 4. } else { 7. }))
            .border_y_1()
            .border_color(rgb(p.rule))
            .flex_wrap()
            .child(self.render_search(search_w, compact, q, cx))
            .child(
                chip_button(
                    "only-splices",
                    if self.only_splices {
                        "✓ Fusionables"
                    } else {
                        "Fusionables"
                    },
                    Some(fusionables.to_string()),
                    self.only_splices,
                )
                .on_click(cx.listener(|v, _, window, cx| {
                    window.focus(&v.focus);
                    v.toggle_splices(cx);
                })),
            )
            .child(
                chip_button(
                    "prime-watch",
                    if self.only_prime_candidates {
                        "✓ Posible Prime"
                    } else {
                        "Posible Prime"
                    },
                    Some(
                        self.stock
                            .rows
                            .iter()
                            .filter(|r| r.prime_candidate(&self.watch).is_some())
                            .map(|r| r.qty)
                            .sum::<u32>()
                            .to_string(),
                    ),
                    self.only_prime_candidates,
                )
                .on_click(cx.listener(|v, _, window, cx| {
                    window.focus(&v.focus);
                    v.only_prime_candidates = !v.only_prime_candidates;
                    v.filters_changed(cx);
                })),
            )
            .child(sort_group)
            .child(div().flex_1())
            .child(if self.stock_loaded {
                div()
                    .flex_none()
                    .flex()
                    .items_baseline()
                    .gap(px(4.))
                    .child(strong(shown.to_string(), 13., p.platinum))
                    .child(plain(
                        format!(
                            "de {} {}",
                            total,
                            if total == 1 { "Riven" } else { "Rivens" }
                        ),
                        10.5,
                        p.platinum_deep,
                    ))
                    .into_any_element()
            } else {
                div()
                    .flex_none()
                    .child(plain("Leyendo inventario…", 10.5, p.platinum_deep))
                    .into_any_element()
            })
    }

    fn render_compare_chooser(
        &self,
        left: usize,
        right: usize,
        alts: &[usize],
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = palette();
        let row = &self.stock.rows[left];
        let mut chips = div().flex().flex_wrap().items_center().gap(px(5.));
        for &idx in alts {
            let candidate = &self.stock.rows[idx];
            let active = idx == right;
            let label = format!(
                "Copia Nº {:02} · {} · R{}",
                idx + 1,
                candidate.cycles_phrase(),
                candidate.rank
            );
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("compare-copy-{idx}")))
                    .flex_none()
                    .cursor_pointer()
                    .px(px(7.))
                    .py(px(4.))
                    .border_1()
                    .border_color(rgb(if active { p.gold } else { p.rule }))
                    .bg(if active {
                        alpha(p.gold, 0.08)
                    } else {
                        Hsla::from(rgb(p.touchstone))
                    })
                    .hover(|style| style.border_color(rgb(p.gold)))
                    .child(alpha_text(
                        label,
                        10.,
                        Hsla::from(rgb(if active { p.gold } else { p.platinum_dim })),
                    ))
                    .on_click(cx.listener(move |v, _, window, cx| {
                        window.focus(&v.focus);
                        v.compare_idx = Some(idx);
                        cx.notify();
                    })),
            );
        }
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(5.))
            .mb(px(if compact { 7. } else { 10. }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(upper(
                        format!("Otra copia de {}", row.title_name()),
                        10.,
                        p.platinum_deep,
                    ))
                    .when(alts.len() <= 1, |r| {
                        r.child(plain("· única copia", 10., p.platinum_deep))
                    }),
            )
            .child(chips)
    }

    /// With the advice open, ask warframe.market once per weapon and session what its riven
    /// auctions carry. One request, off the window's thread.
    fn ensure_demand(&mut self, cx: &mut Context<Self>) {
        if !self.advice_open {
            return;
        }
        let Some(row) = self.selected.and_then(|i| self.stock.rows.get(i)) else {
            return;
        };
        let Some(weapon) = row.detail.weapon.clone().filter(|_| !row.raw) else {
            return;
        };
        let key = weapon.to_lowercase();
        if self.tiers.is_none() && !self.loading_tiers {
            self.loading_tiers = true;
            let dir = self.dir.clone();
            let task = cx.background_spawn(async move { overframe::tiers(&dir) });
            cx.spawn(async move |this, cx| {
                let tiers = task.await;
                let _ = this.update(cx, |v, cx| {
                    v.tiers = tiers;
                    cx.notify();
                });
            })
            .detach();
        }
        if !self.builds.contains_key(&key) && self.asking_builds.insert(key.clone()) {
            let (name, k) = (weapon.clone(), key.clone());
            let task = cx.background_spawn(async move { overframe::meta(&name, 2).ok() });
            cx.spawn(async move |this, cx| {
                let found = task.await;
                let _ = this.update(cx, |v, cx| {
                    v.asking_builds.remove(&k);
                    v.builds.insert(k, found);
                    cx.notify();
                });
            })
            .detach();
        }
        if self.demand.contains_key(&key) || !self.asking.insert(key.clone()) {
            return;
        }
        let mine: Vec<String> = row
            .detail
            .traits
            .iter()
            .filter_map(|t| t.strip_prefix('+'))
            .map(|t| t.trim().to_owned())
            .collect();
        let task = cx.background_spawn(async move { auctions::fetch(&weapon, &mine).ok() });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |v, cx| {
                v.asking.remove(&key);
                v.demand.insert(key, found);
                cx.notify();
            });
        })
        .detach();
    }

    /// The live market beside the sheet: how many auctions there are, what the dearer ones carry
    /// and what rolls like this one are listed at.
    fn market_block(&self, weapon: &str) -> Div {
        let p = palette();
        let block = div().flex().flex_col().gap(px(4.));
        match self.demand.get(&weapon.to_lowercase()) {
            None => block.child(note("Consultando subastas…", 12., p.platinum_dim)),
            Some(None) => block.child(note(
                "Sin subastas legibles para esta arma ahora mismo.",
                12.,
                p.platinum_dim,
            )),
            Some(Some(d)) if d.listings == 0 => block.child(note(
                "Nadie subasta Rivens de esta arma.",
                12.,
                p.platinum_dim,
            )),
            Some(Some(d)) => {
                let mut b = block.child(note(
                    format!(
                        "{} subastas · mediana {} pl",
                        d.listings,
                        d.median.map_or("—".into(), |m| m.to_string())
                    ),
                    12.,
                    p.platinum,
                ));
                if !d.wanted.is_empty() {
                    b = b.child(note(
                        format!(
                            "En el 25 % más caro: {}",
                            d.wanted
                                .iter()
                                .map(|(n, s)| format!("{n} {s} %"))
                                .collect::<Vec<_>>()
                                .join(" · ")
                        ),
                        12.,
                        p.platinum,
                    ));
                }
                if let Some(curse) = &d.curse {
                    b = b.child(note(
                        format!("Negativo más repetido: −{curse}"),
                        12.,
                        p.platinum_dim,
                    ));
                }
                b.child(note(
                    match d.similar {
                        Some((n, m)) => format!(
                            "Con dos o más positivos como los tuyos: {n} subastas · mediana {m} pl"
                        ),
                        None => "Ninguna subasta comparte dos positivos con tu tirada.".into(),
                    },
                    12.,
                    p.gold,
                ))
            }
        }
    }

    /// The link at the head of the community section: the weapon's page once Overframe answered,
    /// else a web search limited to the site.
    fn overframe_link(&self, weapon: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = palette();
        let url = match self.builds.get(&weapon.to_lowercase()) {
            Some(Some(m)) => m.page.clone(),
            _ => format!(
                "https://duckduckgo.com/?q=site%3Aoverframe.gg+{}+build",
                weapon.replace('&', "%26").replace(' ', "+")
            ),
        };
        div()
            .id("riven-overframe")
            .cursor_pointer()
            .px(px(6.))
            .py(px(2.))
            .border_1()
            .border_color(rgb(p.rule))
            .hover(|x| x.bg(rgb(p.raised)).border_color(rgb(p.gold)))
            .child(alpha_text(
                "Abrir en Overframe ↗",
                10.5,
                Hsla::from(rgb(p.platinum)),
            ))
            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
            .into_any_element()
    }

    /// Overframe's community signal: the weapon's tier list standing and its most voted builds,
    /// with what their authors ask of the riven, set against the riven on screen. Each build
    /// opens on Overframe.
    fn overframe_block(&self, weapon: &str, traits: &[String], cx: &mut Context<Self>) -> Div {
        let p = palette();
        let mut block = div().flex().flex_col().gap(px(6.));
        let meta = self.builds.get(&weapon.to_lowercase());
        let standing = meta
            .and_then(Option::as_ref)
            .and_then(|m| self.tiers.as_ref()?.standings.get(&m.item_id));
        if let Some(s) = standing {
            let [sh, a, ..] = s.shares;
            block = block.child(note(
                format!(
                    "Tier list: puesto {} de {} en {} · S {sh} % · A {a} % · {} votos",
                    s.place, s.of, s.list, s.votes
                ),
                12.,
                p.platinum,
            ));
        } else if self.tiers.is_none() && self.loading_tiers {
            block = block.child(note("Consultando la tier list…", 12., p.platinum_dim));
        }
        let Some(found) = meta else {
            return block.child(note("Consultando builds…", 12., p.platinum_dim));
        };
        let Some(m) = found else {
            return block.child(note(
                "Overframe no tiene builds legibles de esta arma.",
                12.,
                p.platinum_dim,
            ));
        };
        for (i, b) in m.builds.iter().enumerate() {
            let url = b.url.clone();
            let old = months_since(&b.updated).is_some_and(|n| n > 24);
            let mut build = div()
                .id(SharedString::from(format!("overframe-build-{i}")))
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(2.))
                .px(px(8.))
                .py(px(5.))
                .border_l_2()
                .border_color(rgb(if b.reading.is_some() { p.gold } else { p.rule }))
                .hover(|x| x.bg(rgb(p.raised)))
                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(strong(format!("▲ {}", b.score), 11.5, p.platinum_dim))
                        .child(
                            plain(b.title.clone(), 12.5, p.platinum)
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                        .child(plain("↗", 12., p.platinum_dim)),
                )
                .child(note(
                    if old {
                        format!("Actualizada {} · antigua", b.updated)
                    } else {
                        format!("Actualizada {}", b.updated)
                    },
                    11.,
                    if old { p.platinum_dim } else { p.platinum_deep },
                ));
            // Only a note that names attributes is shown: the rest says nothing about the roll.
            if let (Some(r), Some(text)) = (&b.reading, &b.riven) {
                build = build.child(reading_chips(r, traits)).child(
                    div()
                        .mt(px(2.))
                        .pl(px(8.))
                        .border_l_1()
                        .border_color(rgb(p.rule))
                        .child(note(text.clone(), 11., p.platinum_deep)),
                );
            }
            block = block.child(build);
        }
        block
    }

    fn advice_panel(&self, idx: usize, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let tip = self.tip(idx);
        let mut panel = div().flex().flex_col().w_full().gap(px(5.));
        let label = tip.map_or_else(
            || "Potencial y recomendaciones".to_string(),
            |t| {
                format!(
                    "Tier {} · {}",
                    advice::TIERS[t.tier as usize],
                    if t.tier >= 4 {
                        "Conservar"
                    } else if t.tier == 3 {
                        "Revisar"
                    } else {
                        "Volver a tirar"
                    }
                )
            },
        );
        panel = panel.child(
            stamp(
                "riven-goals",
                format!("{} {label}", if self.advice_open { "−" } else { "+" }),
            )
            .on_click(cx.listener(|v, _, _, cx| {
                v.advice_open = !v.advice_open;
                cx.notify();
            })),
        );
        if !self.advice_open {
            return panel;
        }
        // What to aim for first, then what the market and the community say about it.
        panel = panel.child(section("Recomendación", None));
        match tip {
            None => {
                panel = panel.child(note(if self.guide.is_none() && self.loading_guide {"Consultando recomendaciones…"}else if self.guide.is_none(){"Guía no disponible. Vuelve a abrir Rivens para reintentar."}else{"Sin referencia compatible para esta arma o combinación. Las fusiones requieren una evaluación aparte."},12.,p.platinum_dim));
            }
            Some(t) => {
                panel = panel
                    .child(note(t.reason.clone(), 12., p.platinum_dim))
                    .child(small_label("Ejemplos de objetivos", p.platinum_deep));
                for g in &t.goals {
                    panel = panel.child(note(g.clone(), 12.5, p.platinum));
                }
                if t.special {
                    panel = panel.child(note(
                        "Busca −Prob. crítica solo si tu evolución Incarnon premia los golpes no críticos.",
                        12.,
                        p.gold,
                    ));
                }
                if t.tier >= 4 {
                    panel=panel.child(note("Ya tienes una combinación objetivo. Si no encaja en tu configuración, revisa el mercado antes de vender.",12.,p.platinum));
                } else {
                    panel = panel
                        .child(note(t.odds.clone(), 12., p.platinum))
                        .child(note(t.lock.clone(), 12., p.gold));
                    if t.tier == 3 {
                        panel=panel.child(note("Dos o más atributos encajan. Valora conservar la copia o venderla antes de invertir más Kuva.",12.,p.platinum_dim));
                    }
                }
            }
        }
        if let Some(row) = self.stock.rows.get(idx).filter(|row| !row.raw)
            && let Some(weapon) = row.detail.weapon.clone()
        {
            panel = panel
                .child(section("Mercado · warframe.market", None))
                .child(self.market_block(&weapon))
                .child(section(
                    "Comunidad · Overframe (fuente no oficial)",
                    Some(self.overframe_link(&weapon, cx)),
                ))
                .child(self.overframe_block(&weapon, &row.detail.traits, cx));
        }
        if tip.is_none() {
            return panel;
        }
        let source = self
            .guide
            .as_ref()
            .map(|g| g.source.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Rolls & Resources".into());
        panel
            .child(section("Fuentes", None))
            .child(note(format!("{source} · Rolls & Resources (Megrim, Valkyrial, Lia)."), 11., p.platinum_dim))
            .child(note("Void Lens puntúa la combinación del arma base. S exige tres positivos y un negativo preferentes. A admite alternativas. Cálculo para todos los objetivos A y S, sin mínimos numéricos ni fusiones. Se suponen cuatro estructuras equiprobables y atributos uniformes.",11.,p.platinum_deep))
    }

    fn analysis_panel(&self, row: &Row, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let mut panel = div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(6.))
            .py(px(6.))
            .child(
                stamp(
                    "riven-analysis",
                    if self.analysis_open {
                        "− Tirada y Kuva"
                    } else {
                        "+ Tirada y Kuva"
                    },
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.analysis_open = !v.analysis_open;
                    cx.notify();
                })),
            );
        if !self.analysis_open {
            return panel;
        }
        let d = &row.detail;
        if d.analysis.iter().any(Option::is_some) {
            panel = panel.child(small_label(
                "Nota · intervalo al rango actual",
                p.platinum_deep,
            ));
            for (i, tag) in d.traits.iter().enumerate() {
                let stat = d.analysis.get(i).and_then(Option::as_ref);
                panel = panel.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(4.))
                        .child(strong(
                            format!("{}  {}", stat.map_or("—", |a| a.grade.as_str()), tag),
                            12.,
                            p.platinum,
                        ))
                        .child(plain(
                            stat.map_or("—", |a| a.range.as_str()).to_owned(),
                            12.,
                            p.platinum_dim,
                        )),
                );
            }
            panel = panel.child(note("De F a S para el arma base. Una penalización menor recibe mejor nota. La nota mide la tirada, no la utilidad del atributo.",11.,p.platinum_deep));
        } else {
            panel = panel.child(note("Sin notas disponibles. Sincroniza el inventario para actualizar los atributos compatibles.",12.,p.platinum_dim));
        }
        if let Some(done) = d.rolls {
            panel = panel.child(small_label(
                "Kuva para los próximos ciclos",
                p.platinum_deep,
            ));
            for n in [0, 1, 5, 10, 50] {
                let cost = kuva_cost(done, n);
                let mut line = div().flex().w_full();
                for label in if n == 0 {
                    ["Ciclos".into(), "Normal".into(), "Con bloqueo".into()]
                } else {
                    [n.to_string(), cost.to_string(), (cost * 2).to_string()]
                } {
                    line = line.child(div().flex_1().text_center().child(plain(
                        label,
                        12.,
                        if n == 0 { p.platinum_deep } else { p.platinum },
                    )));
                }
                panel = panel.child(line);
            }
            panel = panel.child(note(
                "Bloquear un atributo duplica el coste de cada ciclo.",
                11.,
                p.platinum_dim,
            ));
        } else {
            panel = panel.child(note(
                "Falta el número de ciclos para calcular el coste en Kuva.",
                12.,
                p.platinum_dim,
            ));
        }
        panel
    }

    fn render_inspector(
        &self,
        visible: &[usize],
        workspace_w: f32,
        height: f32,
        compact: bool,
        tight: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = palette();
        let active = self.selected.filter(|idx| visible.contains(idx));
        let alternatives = active.map(|idx| self.alternates(idx)).unwrap_or_default();
        let alts = alternatives.as_slice();
        let right = if self.compare {
            right_index(self, active, alts)
        } else {
            None
        };
        let comparing = right.is_some();
        let gap = if compact { 12. } else { 20. };
        let narrow = workspace_w < 620.;
        let inspector_w = if narrow {
            workspace_w
        } else if compact {
            (workspace_w - gap) * (1. / 1.72)
        } else {
            (workspace_w - gap) * (1.18 / 2.)
        };
        let body_pad_x = if compact { 11. } else { 20. };
        let inner_w = (inspector_w - 2. - body_pad_x * 2.).max(180.);
        let ficha = if comparing {
            match (active, right) {
                (Some(left), Some(right)) => {
                    format!("Compara Nº {:02} ↔ Nº {:02}", left + 1, right + 1)
                }
                _ => "Comparar".into(),
            }
        } else if let Some(idx) = active {
            format!("Nº {:02}", idx + 1)
        } else {
            "Sin ficha".into()
        };
        let can_compare = comparing || !alts.is_empty();
        let compare_label = if comparing {
            "Cerrar comparación · C".to_owned()
        } else if alts.is_empty() {
            "Sin otra copia".to_owned()
        } else if alts.len() == 1 {
            "Comparar · C".to_owned()
        } else {
            format!("Comparar · C ({})", alts.len())
        };
        let mut compare_button = div()
            .id("riven-compare")
            .flex_none()
            .px(px(7.))
            .py(px(4.))
            .border_1()
            .border_color(rgb(if comparing {
                p.gold
            } else if can_compare {
                p.rule_control
            } else {
                p.rule
            }))
            .bg(if comparing {
                alpha(p.gold, 0.08)
            } else {
                Hsla::from(rgb(p.well))
            })
            .when(can_compare, |b| {
                b.cursor_pointer()
                    .hover(|style| style.border_color(rgb(p.gold)))
            })
            .when(!can_compare, |b| b.opacity(0.4))
            .child(alpha_text(
                compare_label,
                10.,
                Hsla::from(rgb(if comparing { p.gold } else { p.platinum_dim })),
            ));
        if can_compare {
            compare_button = compare_button.on_click(cx.listener(|v, _, window, cx| {
                window.focus(&v.focus);
                v.toggle_compare(cx);
            }));
        }
        let nav_enabled = visible.len() > 1;
        let head = div()
            .flex_none()
            .w_full()
            .flex()
            .when(narrow, |head| head.flex_wrap())
            .items_center()
            .gap(px(if compact { 6. } else { 9. }))
            .px(px(if compact { 8. } else { 10. }))
            .py(px(if compact { 5. } else { 6. }))
            .bg(rgb(p.plate))
            .border_b_1()
            .border_color(rgb(p.rule))
            .when(narrow, |head| {
                head.child(
                    stamp("riven-back-gallery", "‹ Galería").on_click(cx.listener(
                        |v, _, window, cx| {
                            window.focus(&v.focus);
                            v.narrow_inspector = false;
                            cx.notify();
                        },
                    )),
                )
            })
            .when(!narrow, |head| {
                head.child(small_label("Inspector", p.platinum_dim))
                    .child(div().w(px(1.)).h(px(11.)).bg(rgb(p.rule)))
            })
            .child(plain(
                ficha,
                if compact { 10.5 } else { 11. },
                p.platinum_deep,
            ))
            .child(div().flex_1())
            .child(compare_button)
            .child(
                nav_button("riven-prev", "‹", nav_enabled).when(nav_enabled, |b| {
                    b.on_click(cx.listener(|v, _, window, cx| {
                        window.focus(&v.focus);
                        v.step_owned(-1, cx);
                    }))
                }),
            )
            .child(
                nav_button("riven-next", "›", nav_enabled).when(nav_enabled, |b| {
                    b.on_click(cx.listener(|v, _, window, cx| {
                        window.focus(&v.focus);
                        v.step_owned(1, cx);
                    }))
                }),
            );

        let body_pad = if compact {
            if tight { 7. } else { 9. }
        } else if height < 600. {
            12.
        } else {
            18.
        };
        let scrolling_body = |id: String, child: Div| -> AnyElement {
            div()
                .id(SharedString::from(id))
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(body_pad_x))
                .pt(px(body_pad))
                .pb(px(if compact { 8. } else { 14. }))
                .child(child)
                .into_any_element()
        };

        let body = if comparing {
            if let (Some(left_idx), Some(right_idx)) = (active, right) {
                let left = &self.stock.rows[left_idx];
                let right_row = &self.stock.rows[right_idx];
                let chooser = self.render_compare_chooser(left_idx, right_idx, alts, compact, cx);
                scrolling_body(
                    format!("riven-insp-cmp-{left_idx}-{right_idx}"),
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .min_w_0()
                        .child(chooser)
                        .child(riven_compare::panel(left, right_row, inner_w)),
                )
            } else {
                self.inspector_empty(compact).into_any_element()
            }
        } else if let Some(idx) = active {
            let row = &self.stock.rows[idx];
            let trade = self.market.as_ref().and_then(|m| row.quote(m));
            let recipes = row.suggestions();
            let stacked = inner_w < 510.;
            let card_width = if stacked {
                inner_w.min(268.)
            } else {
                (inner_w * 0.42).clamp(238., 303.)
            };
            let hero = riven_card::card(row, card_width);

            let overline = format!("Riven mod · {}", row.kind_spanish());
            let mut badges =
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .mt(px(if compact { 5. } else { 9. }));
            if row.used > 0 {
                badges = badges.child(badge(
                    if row.single && row.qty == 1 && row.used == 1 {
                        "Equipado"
                    } else {
                        "Hay copias equipadas"
                    },
                    0,
                ));
            } else {
                badges = badges.child(badge("En la colección", 2));
            }
            if !recipes.is_empty() {
                badges = badges.child(badge(format!("Fusionable · {}", recipes.len()), 1));
            } else {
                badges = badges.child(badge("Sin fusión", 2));
            }
            if row.detail.rolls == Some(0) {
                badges = badges.child(badge("Sin ciclos", 3));
            }
            if row.raw {
                badges = badges.child(badge("Velado", 3));
            } else if row.detail.group.is_empty() {
                badges = badges.child(badge("Sin sincronizar", 3));
            }
            if row.qty > 1 {
                badges = badges.child(badge(format!("×{}", row.qty), 3));
            }

            let facts = div()
                .flex()
                .w_full()
                .mt(px(if compact { 7. } else { 13. }))
                .border_t_1()
                .border_b_1()
                .border_color(rgb(p.rule))
                .child(fact("Rango", format!("R{}/8", row.rank), true))
                .child(fact(
                    "Ciclos",
                    row.detail
                        .rolls
                        .map(|n| if n == 0 { "—".into() } else { n.to_string() })
                        .unwrap_or_else(|| "—".into()),
                    false,
                ))
                .child(fact(
                    "Maestría",
                    row.detail
                        .mastery
                        .map(|mr| format!("MR {mr}"))
                        .unwrap_or_else(|| "—".into()),
                    false,
                ))
                .child(fact(
                    "Polaridad",
                    row.polarity_label().unwrap_or("—").to_owned(),
                    false,
                ));

            let mut attrs = div().mt(px(if compact { 5. } else { 10. })).w_full();
            if row.detail.traits.is_empty() {
                let message = if row.raw {
                    "Velado · revela el mod en el juego para ver sus atributos."
                } else if row.detail.group.is_empty() {
                    "Pendiente de sincronización con el inventario."
                } else {
                    "Sin atributos revelados."
                };
                attrs = attrs.child(note(message, 11., p.platinum_dim));
            } else {
                attrs = attrs
                    .when(compact, |a| a.grid().grid_cols(2).gap(px(2.)))
                    .when(!compact, |a| a.flex().flex_col());
                for (i, tag) in row.detail.traits.iter().enumerate() {
                    let value = row
                        .detail
                        .values
                        .get(i)
                        .and_then(Option::as_deref)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| {
                            if tag.trim_start().starts_with(['−', '-']) {
                                "−"
                            } else {
                                "+"
                            }
                        });
                    let negative =
                        tag.trim_start().starts_with(['−', '-']) || value.starts_with(['−', '-']);
                    let name = tag.trim_start_matches(['+', '−', '-']).trim();
                    let attr = div()
                        .flex()
                        .items_center()
                        .gap(px(if compact { 6. } else { 10. }))
                        .py(px(if compact { 3. } else { 4. }))
                        .border_b_1()
                        .border_color(Hsla::from(rgb(p.rule_control)).opacity(0.18))
                        .child(
                            strong(
                                value.to_owned(),
                                if compact { 11. } else { 13.5 },
                                if negative { p.gold } else { p.platinum },
                            )
                            .w(px(if compact { 70. } else { 86. }))
                            .flex_none()
                            .text_right(),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(plain(
                            name.to_owned(),
                            if compact { 11. } else { 12.5 },
                            p.platinum_dim,
                        )));
                    attrs = attrs.child(attr);
                }
            }
            if !compact {
                let has_values = row
                    .detail
                    .values
                    .iter()
                    .any(|value| value.as_deref().is_some_and(|v| !v.trim().is_empty()));
                attrs = attrs.child(div().mt(px(6.)).child(note(
                    if has_values {
                        "Cifras estimadas al rango del mod."
                    } else if row.raw {
                        "Revela el mod en el juego para estimar sus cifras."
                    } else {
                        "Sin cifras estimables con los datos actuales."
                    },
                    10.5,
                    p.platinum_deep,
                )));
            }

            let mut fusions = div()
                .w_full()
                .mt(px(if compact { 7. } else { 0. }))
                .pt(px(if compact { 7. } else { 10. }))
                .border_t_1()
                .border_color(rgb(p.rule_control));
            let meta = if recipes.is_empty() {
                "Ninguna receta".to_owned()
            } else {
                let recetas = format!(
                    "{} receta{}",
                    recipes.len(),
                    if recipes.len() == 1 { "" } else { "s" }
                );
                if !compact && self.stock.splicers > 0 {
                    format!("{} · {} × Riven Splicer", recetas, self.stock.splicers)
                } else {
                    recetas
                }
            };
            fusions = fusions.child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(10.))
                    .mb(px(if compact { 5. } else { 8. }))
                    .child(small_label("Fusiones disponibles", p.platinum))
                    .child(div().flex_1())
                    .child(upper(meta, 10., p.platinum_deep)),
            );
            if recipes.is_empty() {
                fusions = fusions.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .px(px(if compact { 8. } else { 10. }))
                        .py(px(if compact { 5. } else { 8. }))
                        .bg(rgb(p.touchstone))
                        .border_1()
                        .border_color(rgb(p.rule))
                        .child(strong(
                            "Sin combinación conocida",
                            if compact { 12. } else { 15. },
                            p.platinum_dim,
                        ))
                        .child(note(
                            "Este Riven no coincide con ninguna receta de fusión de la colección.",
                            if compact { 10. } else { 11. },
                            p.platinum_deep,
                        )),
                );
            } else {
                let mut grid = div().flex().flex_col().gap(px(5.)).w_full();
                for &&(_, a, b, result) in &recipes {
                    grid = grid.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .py(px(6.))
                            .px(px(9.))
                            .bg(rgb(p.touchstone))
                            .border_l_2()
                            .border_color(rgb(p.gold))
                            .child(mark(result, 14., p.gold).font_weight(FontWeight::MEDIUM))
                            .child(mark(format!("{a} + {b}"), 13., p.platinum)),
                    );
                }
                fusions = fusions.child(grid);
            }
            if !compact {
                fusions = fusions.child(
                    div().mt(px(6.)).child(note(
                        if recipes.is_empty() {
                            "Revisa la guía de fusiones para ver todos los pares de atributos y sus resultados."
                        } else {
                            "La fusión combina dos atributos de este Riven y añade otro aleatorio. Consume un Riven Splicer y conserva el arma."
                        },
                        10.5,
                        p.platinum_deep,
                    )),
                );
            }

            let pop = trade.map(|t| t.pop);
            let amount = trade
                .map(|t| format_number(t.median))
                .unwrap_or_else(|| "—".into());
            let mut trade_row = div()
                .flex()
                .items_end()
                .flex_wrap()
                .gap(px(if compact { 16. } else { 24. }))
                .w_full()
                .when(compact, |r| {
                    r.mt(px(6.))
                        .pt(px(6.))
                        .border_t_1()
                        .border_color(rgb(p.rule_control))
                })
                .when(!compact, |r| {
                    r.pt(px(10.)).border_t_1().border_color(rgb(p.rule))
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(small_label("Mediana semanal", p.platinum_deep))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(4.))
                                .child(strong(amount, if compact { 18. } else { 27. }, p.platinum))
                                .when(trade.is_some(), |r| {
                                    r.child(small_label("PL", p.platinum_deep))
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(if compact { 2. } else { 4. }))
                        .child(small_label("Popularidad", p.platinum_deep))
                        .child(ticks(pop, compact))
                        .child(plain(
                            match pop {
                                Some(value) => format!("{} / 100", format_number(value)),
                                None => "Sin referencia".into(),
                            },
                            if compact { 10. } else { 10.5 },
                            p.platinum_deep,
                        )),
                );
            if !compact {
                let date = self
                    .market
                    .as_ref()
                    .map(|m| m.date.as_str())
                    .unwrap_or("sin fecha");
                trade_row = trade_row.child(div().flex_1()).child(
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .child(plain("Digital Extremes", 11., p.platinum_deep))
                        .child(plain(format!("PC · {date}"), 10., p.platinum_deep)),
                );
            }

            let idcol = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .when(compact, |c| c.gap(px(0.)))
                .when(!compact, |c| c.justify_between().gap(px(12.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(register("◆", 8., p.gold))
                                .child(upper(overline, 10., p.platinum_deep)),
                        )
                        .child(
                            strong(
                                row.title_name(),
                                if compact { 24. } else { 32. },
                                p.platinum,
                            )
                            .whitespace_normal()
                            .w_full(),
                        )
                        .child(badges)
                        .when_some(row.prime_candidate(&self.watch), |col,frame| col.child(note(format!("Posible Prime · Arma asociada a {frame}. Revisa los anuncios de DE antes de vender. Sin confirmar."),12.,p.gold))),
                )
                .child(div().flex().flex_col().w_full().child(facts).child(attrs))
                .when(!row.raw && row.detail.weapon.is_some(), |c| {
                    c.child(self.advice_panel(idx,cx)).child(self.analysis_panel(row, cx))
                })
                .child(fusions)
                .child(trade_row);

            let dossier = if stacked {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .w_full()
                    .child(div().flex().w_full().justify_center().child(hero))
                    .child(idcol)
            } else {
                div().flex().w_full().gap(px(24.)).child(hero).child(idcol)
            };
            scrolling_body(
                format!("riven-insp-{idx}"),
                div().flex().flex_col().w_full().child(dossier),
            )
        } else {
            self.inspector_empty(compact).into_any_element()
        };

        let footer_left = if self.status.is_empty() {
            "Sincronizado · datos locales".to_owned()
        } else {
            self.status.clone()
        };
        let footer_right = if comparing {
            "C · cerrar comparación · Esc".to_owned()
        } else if let Some(idx) = active {
            let row = &self.stock.rows[idx];
            format!(
                "R{} / 8 · {} · {}",
                row.rank,
                row.cycles_phrase(),
                match (row.used, row.single) {
                    (0, _) => "sin equipar",
                    (_, true) => "equipado",
                    _ => "grupo en uso",
                }
            )
        } else {
            "Disposición y cifras al rango del mod".to_owned()
        };
        let foot = div()
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .px(px(if compact { 8. } else { 12. }))
            .py(px(if compact { 4. } else { 6. }))
            .bg(rgb(p.plate))
            .border_t_1()
            .border_color(rgb(p.rule))
            .child(div().flex_1().min_w_0().truncate().child(upper(
                footer_left,
                10.,
                p.platinum_deep,
            )))
            .child(
                div()
                    .flex_none()
                    .child(upper(footer_right, 10., p.platinum_deep)),
            );
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .border_1()
            .border_color(rgb(p.rule))
            .bg(rgb(p.well))
            .child(head)
            .child(body)
            .child(foot)
    }

    fn inspector_empty(&self, compact: bool) -> Div {
        let p = palette();
        let (title, message) = if !self.stock_loaded {
            ("Cargando Rivens…", "Leyendo el inventario sincronizado.")
        } else if self.stock.rows.is_empty() {
            (
                "Sin Rivens en la colección",
                "Sincroniza con Warframe abierto para ver tus Rivens.",
            )
        } else {
            (
                "Ninguna pieza seleccionada",
                "Ajusta la búsqueda o el filtro para volver a la colección.",
            )
        };
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .px(px(if compact { 24. } else { 40. }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(strong(title, if compact { 16. } else { 18. }, p.platinum))
                    .child(
                        div()
                            .max_w(px(300.))
                            .child(note(message, 12., p.platinum_deep)),
                    ),
            )
    }

    fn render_owned(
        &self,
        width: f32,
        height: f32,
        compact: bool,
        tight: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = palette();
        let q = self.query(cx);
        let visible = self.owned_visible(&q);
        let gap = if compact { 12. } else { 20. };
        // Below this the two panels cannot sit side by side: one is shown at a time.
        let narrow = width < 620.;
        let gallery_w = if narrow {
            width
        } else if compact {
            (width - gap) * (0.72 / 1.72)
        } else {
            (width - gap) * (0.82 / 2.)
        };
        let grid_cols = if compact { 1 } else { 2 };
        let grid_pad = if compact { 8. } else { 10. };
        let tile_w = if compact {
            (gallery_w - grid_pad * 2. - 2.).max(160.)
        } else {
            ((gallery_w - grid_pad * 2. - 10. - 2.) / 2.).max(140.)
        };
        let art_h = if height < 560. { 112. } else { 136. };
        let grid: AnyElement = if visible.is_empty() {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(self.gallery_empty(cx))
                .into_any_element()
        } else {
            div()
                .id("riven-gallery-grid")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .track_scroll(&self.gallery_scroll)
                .p(px(grid_pad))
                .grid()
                .grid_cols(grid_cols)
                .gap(px(if compact { 8. } else { 10. }))
                .children(
                    visible
                        .iter()
                        .map(|&idx| self.render_tile(idx, compact, tight, art_h, tile_w, cx)),
                )
                .into_any_element()
        };
        let fusionables = visible
            .iter()
            .filter(|&&i| !self.stock.rows[i].suggestions().is_empty())
            .count();
        let gallery = div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .flex_none()
            .w(px(gallery_w))
            .border_1()
            .border_color(rgb(p.rule))
            .bg(rgb(p.well))
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(if compact { 9. } else { 12. }))
                    .py(px(if compact { 5. } else { 7. }))
                    .bg(rgb(p.plate))
                    .border_b_1()
                    .border_color(rgb(p.rule))
                    .child(if self.stock_loaded {
                        small_label(
                            format!(
                                "Galería · {} {}",
                                visible.len(),
                                if visible.len() == 1 {
                                    "ficha"
                                } else {
                                    "fichas"
                                }
                            ),
                            p.platinum_dim,
                        )
                    } else {
                        small_label("Galería · cargando…", p.platinum_dim)
                    })
                    .child(div().min_w_0().truncate().child(upper(
                        format!(
                            "{} fusionable{}",
                            fusionables,
                            if fusionables == 1 { "" } else { "s" }
                        ),
                        9.5,
                        p.platinum_deep,
                    )))
                    .when(narrow, |header| {
                        header.child(stamp("riven-open-ficha", "Ficha ›").on_click(cx.listener(
                            |v, _, window, cx| {
                                window.focus(&v.focus);
                                v.narrow_inspector = true;
                                cx.notify();
                            },
                        )))
                    }),
            )
            .when(
                self.tips.iter().any(Option::is_some) || self.tier_filter.is_some(),
                |g| {
                    let mut bar = div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .items_center()
                        .gap(px(3.))
                        .px(px(8.))
                        .py(px(4.))
                        .child(small_label("Tier", p.platinum_deep));
                    for (id, label, t) in [
                        ("tier-all", "Todos", None),
                        ("tier-s", "S", Some(5)),
                        ("tier-a", "A", Some(4)),
                        ("tier-b", "B", Some(3)),
                        ("tier-c", "C", Some(2)),
                        ("tier-d", "D", Some(1)),
                        ("tier-f", "F", Some(0)),
                    ] {
                        bar = bar.child(
                            chip_button(id, label, None, self.tier_filter == t)
                                .px(px(7.))
                                .py(px(3.))
                                .on_click(cx.listener(move |v, _, window, cx| {
                                    window.focus(&v.focus);
                                    v.tier_filter = t;
                                    v.filters_changed(cx);
                                })),
                        );
                    }
                    g.child(bar)
                },
            )
            .when(self.only_prime_candidates, |g| {
                let list = self
                    .watch
                    .list
                    .iter()
                    .map(|(frame, weapons)| format!("{frame}: {}", weapons.join(", ")))
                    .collect::<Vec<_>>()
                    .join(" · ");
                g.child(div().flex_none().px(px(10.)).py(px(6.)).child(note(
                    format!("Candidatas sin confirmar · {}\n{list}", self.watch.status),
                    12.,
                    p.platinum_dim,
                )))
            })
            .child(grid);
        let inspector = self.render_inspector(&visible, width, height, compact, tight, cx);
        let mut row = div()
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .gap(px(gap))
            .pt(px(if tight {
                6.
            } else if compact {
                8.
            } else {
                14.
            }));
        if !narrow || !self.narrow_inspector {
            row = row.child(gallery);
        }
        if !narrow || self.narrow_inspector {
            row = row.child(inspector);
        }
        row
    }

    fn gallery_empty(&self, cx: &mut Context<Self>) -> Div {
        let p = palette();
        if !self.stock_loaded {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .child(strong("Cargando Rivens…", 15., p.platinum))
                .child(note(
                    "Leyendo el inventario sincronizado.",
                    11.5,
                    p.platinum_deep,
                ));
        }
        if self.stock.rows.is_empty() {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .child(strong("Sin Rivens en la colección", 15., p.platinum))
                .child(note(
                    "Abre Warframe y pulsa SINCRONIZAR para leer tus Rivens.",
                    11.5,
                    p.platinum_deep,
                ));
        }
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(9.))
            .child(strong("Sin coincidencias", 15., p.platinum))
            .child(note(
                "Ningún Riven de la colección responde a esa búsqueda y filtro.",
                11.5,
                p.platinum_deep,
            ))
            .child(
                div()
                    .id("riven-clear-filters")
                    .cursor_pointer()
                    .px(px(11.))
                    .py(px(6.))
                    .border_1()
                    .border_color(rgb(p.rule_control))
                    .hover(|style| style.border_color(rgb(p.gold)))
                    .child(upper("Quitar filtros", 10., p.platinum))
                    .on_click(cx.listener(|v, _, window, cx| {
                        window.focus(&v.focus);
                        v.clear_filters(cx);
                    })),
            )
    }

    fn render_other(
        &self,
        _width: f32,
        height: f32,
        compact: bool,
        q: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = palette();
        let mode = self.mode;
        let search_w = if compact { 236. } else { 306. };
        let (heading, info) = match mode {
            Mode::Market => (
                "Ventas semanales".to_owned(),
                "Popularidad relativa al arma más negociada. La mediana agrupa atributos distintos y no predice cuánto tardarás en vender.".to_owned(),
            ),
            Mode::Splice => (
                format!(
                    "Fusión de atributos · Riven Splicer disponibles ({})",
                    self.stock.splicers
                ),
                "Combina dos atributos del mismo Riven. Obtienes el resultado indicado y un atributo aleatorio, negativo si usaste uno negativo.".to_owned(),
            ),
            Mode::Transmute => (
                format!("{} × Riven Transmuter", self.stock.transmuters),
                "Cuatro Rivens revelados y un transmutador dan un Riven velado. Cuatro de la misma clase garantizan esa clase. Revisa los equipados en el juego.".to_owned(),
            ),
            Mode::Owned => (String::new(), String::new()),
        };
        let mut head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .w_full()
            .child(div().flex_1().min_w_0().truncate().child(strong(
                heading,
                if compact { 16. } else { 20. },
                p.platinum,
            )))
            .child(self.render_search(search_w, compact, q, cx));
        if mode == Mode::Market {
            let mut sorts = div().flex().items_center().gap(px(4.));
            if !compact {
                sorts = sorts.child(plain("Ordenar por", 10.5, p.platinum_deep).mr(px(3.)));
            }
            for (key, label) in [(0, "Popularidad"), (1, "Mediana"), (2, "Arma")] {
                let active = self.market_sort.0 == key;
                let id = match key {
                    0 => "market-order-0",
                    1 => "market-order-1",
                    _ => "market-order-2",
                };
                sorts = sorts.child(sort_button(id, label, active, self.market_sort.1).on_click(
                    cx.listener(move |v, _, window, cx| {
                        window.focus(&v.focus);
                        if v.market_sort.0 == key {
                            v.market_sort.1 = !v.market_sort.1;
                        } else {
                            v.market_sort = (key, key != 2);
                        }
                        v.page = 0;
                        cx.notify();
                    }),
                ));
            }
            head = head.child(sorts);
        }
        let meta = match mode {
            Mode::Market => self.status.clone(),
            _ => String::new(),
        };
        let mut sheet = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .pt(px(if compact { 8. } else { 12. }))
            .gap(px(if compact { 7. } else { 10. }))
            .child(head)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(note(info, 11.5, p.platinum_dim)),
                    )
                    .when(!meta.is_empty(), |r| {
                        r.child(div().max_w(px(260.)).truncate().child(plain(
                            meta.clone(),
                            10.,
                            p.platinum_deep,
                        )))
                    }),
            );

        let nq = normalize(q);
        let mut rows: Vec<([String; 4], f64)> = Vec::new();
        let labels: [String; 4];
        let mut market_mode = false;
        match mode {
            Mode::Market => {
                market_mode = true;
                labels = etc_labels(["Arma / clase", "Ciclos", "Mediana", "Popularidad"]);
                let visible = self.visible_market(q);
                if let Some(market) = &self.market {
                    for &i in &visible {
                        let t = &market.trades[i];
                        let [price, pop] = stats(Some(t));
                        rows.push((
                            [
                                trade_name(t),
                                if t.rerolled {
                                    "Con ciclos".into()
                                } else {
                                    "Sin ciclos".into()
                                },
                                price,
                                pop,
                            ],
                            t.pop,
                        ));
                    }
                }
            }
            Mode::Splice => {
                labels = etc_labels([
                    "Resultado fijo",
                    "Combina estos atributos",
                    "Tipo de arma",
                    "En tu colección",
                ]);
                for recipe @ &(kind, a, b, result) in RECIPES {
                    let names = self
                        .stock
                        .rows
                        .iter()
                        .filter(|r| r.suggestions().contains(&recipe))
                        .map(|r| {
                            r.detail
                                .weapon
                                .as_deref()
                                .unwrap_or_else(|| class(&r.class))
                                .to_owned()
                        })
                        .collect::<Vec<_>>();
                    let owned = names.join(", ");
                    if normalize(&format!("{kind} {a} {b} {result} {owned}")).contains(&nq) {
                        rows.push((
                            [
                                result.to_owned(),
                                format!("{a} + {b}"),
                                kind.to_owned(),
                                if owned.is_empty() {
                                    "—".into()
                                } else {
                                    owned
                                },
                            ],
                            names.len() as f64,
                        ));
                    }
                }
                rows.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0[0].cmp(&b.0[0])));
            }
            Mode::Transmute => {
                labels = etc_labels([
                    "Clase",
                    "Con arma identificada",
                    "Lotes teóricos",
                    "Sin identificar",
                ]);
                let mut classes: BTreeMap<String, (u32, u32)> = BTreeMap::new();
                for r in &self.stock.rows {
                    let kind = class(&r.class);
                    if r.raw || !normalize(kind).contains(&nq) {
                        continue;
                    }
                    let (known, unknown) = classes.entry(kind.to_owned()).or_insert((0, 0));
                    if r.detail.weapon.is_some() {
                        *known += r.qty
                    } else {
                        *unknown += r.qty
                    }
                }
                for (kind, (n, u)) in classes {
                    rows.push((
                        [kind, n.to_string(), (n / 4).to_string(), u.to_string()],
                        n as f64,
                    ));
                }
                rows.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0[0].cmp(&b.0[0])));
            }
            Mode::Owned => labels = etc_labels(["", "", "", ""]),
        }
        let step = match mode {
            Mode::Market => 34.,
            Mode::Splice => 44.,
            Mode::Transmute => 34.,
            Mode::Owned => 34.,
        };
        let available = (height - 160.).max(70.);
        let size = ((available / step).floor() as usize).max(2);
        let pages = rows.len().div_ceil(size).max(1);
        let page = self.page.min(pages - 1);
        let mut table = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(rgb(p.rule))
            .bg(rgb(p.well));
        table = table.child(line(labels, true));
        if rows.is_empty() {
            let message = if market_mode && self.market.is_none() && !self.status.is_empty() {
                self.status.clone()
            } else if !self.stock_loaded && !market_mode {
                "Cargando inventario…".to_owned()
            } else if !nq.is_empty() {
                "Sin coincidencias. Pulsa Esc o pulsa × en la búsqueda para limpiar el filtro."
                    .to_owned()
            } else if mode == Mode::Market {
                if self.market.is_some() {
                    "Sin datos de mercado para esta semana.".to_owned()
                } else {
                    "Mercado semanal no disponible".to_owned()
                }
            } else {
                "Sin datos para mostrar.".to_owned()
            };
            table = table.child(div().p(px(18.)).child(note(message, 11.5, p.platinum_dim)));
        } else {
            for (cols, _) in rows.into_iter().skip(page * size).take(size) {
                table = table.child(line(cols, false));
            }
        }
        sheet = sheet.child(
            div()
                .id("riven-other-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .child(table),
        );
        let can_prev = page > 0;
        let can_next = page + 1 < pages;
        let pager = div()
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .pt(px(2.))
            .child(
                stamp("rv-prev", "‹ Anterior")
                    .when(!can_prev, |b| b.opacity(0.4))
                    .when(can_prev, |b| {
                        b.on_click(cx.listener(|v, _, window, cx| {
                            window.focus(&v.focus);
                            v.page = v.page.saturating_sub(1);
                            cx.notify();
                        }))
                    }),
            )
            .child(plain(
                format!("Página {} / {}", page + 1, pages),
                10.5,
                p.platinum_deep,
            ))
            .child(
                stamp("rv-next", "Siguiente ›")
                    .when(!can_next, |b| b.opacity(0.4))
                    .when(can_next, |b| {
                        b.on_click(cx.listener(move |v, _, window, cx| {
                            window.focus(&v.focus);
                            v.page = (v.page + 1).min(pages - 1);
                            cx.notify();
                        }))
                    }),
            );
        sheet.child(pager)
    }
}

fn etc_labels(labels: [&str; 4]) -> [String; 4] {
    labels.map(str::to_owned)
}

fn right_index(view: &RivensView, active: Option<usize>, alts: &[usize]) -> Option<usize> {
    let left = active?;
    let right = view.compare_idx?;
    (right != left && alts.contains(&right)).then_some(right)
}

impl Render for RivensView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_demand(cx);
        let p = palette();
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);
        let sidebar = navigation_width(vw);
        let width = content_width(vw);
        // Only to choose the tight layout: the view itself fills the pane the sheet gives it.
        let height = (vh - if sidebar > 0. { 106. } else { 140. }).max(340.);
        let compact = width < 1262.;
        let tight = height < 470. || vh < 700.;

        let q = self.query(cx);
        if self.mode == Mode::Owned {
            let visible = self.owned_visible(&q);
            self.ensure_selected_in(&visible);
            if self.compare {
                self.sync_compare(cx);
            }
        }

        let mut root = div()
            .id("rivens-view")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .capture_key_down(cx.listener(Self::escape_key))
            .w(px(width))
            .max_w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(p.touchstone))
            .text_color(rgb(p.platinum))
            .font_family(REGISTER);
        root = root.child(self.render_mode_bar(compact, width < 620., cx));
        if self.mode == Mode::Owned {
            root = root
                .child(self.render_owned_head(compact, tight))
                .child(self.render_owned_toolbar(width, compact, &q, cx));
            if self
                .stock
                .rows
                .iter()
                .any(|r| !r.raw && r.detail.group.is_empty())
            {
                root = root.child(
                    div()
                        .flex_none()
                        .w_full()
                        .px(px(10.))
                        .py(px(4.))
                        .bg(alpha(p.gold, 0.08))
                        .border_b_1()
                        .border_color(rgb(p.rule))
                        .child(note(
                            "Inventario antiguo · Pulsa SINCRONIZAR con Warframe abierto para ver armas y atributos individuales.",
                            11.,
                            p.platinum_dim,
                        )),
                );
            }
            root = root.child(self.render_owned(width, height, compact, tight, cx));
        } else {
            root = root.child(self.render_other(width, height, compact, &q, cx));
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::{Detail, Market, Row, Trade};
    fn rifle() -> Row {
        Row {
            class: "Rifle Riven Mod".into(),
            qty: 1,
            used: 0,
            rank: 8,
            raw: false,
            single: true,
            detail: Detail::default(),
        }
    }
    #[test]
    fn prime_watch_matches_known_base_weapons_only() {
        let mut r = rifle();
        assert_eq!(r.prime_candidate(&Default::default()), None);
        r.detail.weapon = Some("Harmony Prime".into());
        assert_eq!(r.prime_candidate(&Default::default()), None);
        r.detail.weapon = Some(" harmony ".into());
        assert_eq!(r.prime_candidate(&Default::default()), Some("Jade"));
        assert!(
            r.matches_query("jade", &Default::default())
                && r.matches_query("posible prime", &Default::default())
        );
        r.raw = true;
        assert_eq!(r.prime_candidate(&Default::default()), None);
    }
    #[test]
    fn same_riven_can_offer_three_splices() {
        let mut r = rifle();
        r.detail.traits = vec!["+Calor".into(), "+Frío".into(), "−Toxina".into()];
        assert_eq!(
            r.suggestions().iter().map(|r| r.3).collect::<Vec<_>>(),
            ["Gas", "Viral", "Explosión"]
        );
        assert!(r.matches_query("viral", &Default::default()));
        r.detail.traits = vec!["+Daño".into(), "−Zoom".into()];
        assert_eq!(
            r.suggestions(),
            [&("A distancia", "Daño", "Zoom", "Daño a puntos débiles")]
        );
        r.class = "Zaw Riven Mod".into();
        assert!(r.suggestions().is_empty());
    }
    #[test]
    fn comparison_needs_an_identified_weapon() {
        let mut a = rifle();
        let mut b = rifle();
        a.raw = true;
        b.raw = true;
        assert!(!super::same_weapon(&a, &b));
        a.raw = false;
        b.raw = false;
        a.detail.weapon = Some("Phenmor".into());
        b.detail.weapon = Some("PHENMOR".into());
        assert!(super::same_weapon(&a, &b));
        b.detail.weapon = Some("Vulkar".into());
        assert!(!super::same_weapon(&a, &b));
    }
    #[test]
    fn no_class_price_for_unidentified_or_different_rolls() {
        let mut r = rifle();
        let mut market = Market {
            date: String::new(),
            trades: vec![Trade {
                class: r.class.clone(),
                compatibility: None,
                rerolled: false,
                pop: 11.,
                median: 9.,
            }],
        };
        assert!(r.quote(&market).is_none());
        r.raw = true;
        assert_eq!(r.quote(&market).unwrap().median, 9.);
        r.raw = false;
        r.detail.weapon = Some("Paris".into());
        r.detail.rolls = Some(2);
        market.trades[0].compatibility = Some("PARIS".into());
        assert!(r.quote(&market).is_none());
        market.trades[0].rerolled = true;
        assert!(r.quote(&market).is_some());
    }
}
