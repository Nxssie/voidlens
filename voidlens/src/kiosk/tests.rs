//! The poller and join tests from the Tauri monitor (`app/src-tauri/src/monitor.rs`), ported.

use super::*;
use local_store::SnapshotMeta;
use std::sync::Mutex as StdMutex;
use warframe_acquisition::MasteryFacts;
use warframe_domain::{
    CatalogItem, Category, InventoryEntry, InventorySnapshot, ItemId, KioskMastery,
};

/// A scripted screen for the kiosk poller: each `pop` is one look, so a test can stage
/// capture loss, occlusions and scrolls without playing the game.
struct ScriptedKiosk {
    looks: StdMutex<Vec<Result<KioskRead, &'static str>>>,
    profiles: StdMutex<Vec<Option<Vec<f32>>>>,
    /// Set as a read begins: the log's close line landing while OCR is still running.
    closes_mid_read: Option<Arc<AtomicBool>>,
    /// When set, `read_kiosk` answers from this per-dy map instead of popping `looks`:
    /// the read at the map's key returns its value, any other dy returns an empty page.
    /// For pinning the poller's phase-retry against content.
    reads_by_dy: Option<StdMutex<std::collections::HashMap<i32, KioskRead>>>,
    /// Every dy a read was requested for, in order; lets a test count what the retry
    /// ladders probe rather than inferring it from outcomes.
    read_log: Option<Arc<StdMutex<Vec<i32>>>>,
}

impl ScriptedKiosk {
    fn new(looks: Vec<Result<KioskRead, &'static str>>) -> Self {
        Self {
            looks: StdMutex::new(looks),
            profiles: StdMutex::new(vec![None]),
            closes_mid_read: None,
            reads_by_dy: None,
            read_log: None,
        }
    }

    fn with_profiles(mut self, profiles: Vec<Option<Vec<f32>>>) -> Self {
        self.profiles = StdMutex::new(profiles);
        self
    }

    fn recorder_reads(mut self, log: &Arc<StdMutex<Vec<i32>>>) -> Self {
        self.read_log = Some(Arc::clone(log));
        self
    }

    fn closing_mid_read(mut self, gone: &Arc<AtomicBool>) -> Self {
        self.closes_mid_read = Some(Arc::clone(gone));
        self
    }

    fn with_reads_by_dy(mut self, reads: Vec<(i32, KioskRead)>) -> Self {
        self.reads_by_dy = Some(StdMutex::new(reads.into_iter().collect()));
        self
    }
}

impl KioskFrameSource for ScriptedKiosk {
    fn read_kiosk(
        &mut self,
        _candidates: &[RewardCatalogEntry],
        dy: i32,
    ) -> Result<KioskRead, &'static str> {
        if let Some(log) = &self.read_log {
            log.lock().expect("read log").push(dy);
        }
        if let Some(gone) = &self.closes_mid_read {
            gone.store(true, Ordering::Release);
        }
        if let Some(reads) = &self.reads_by_dy {
            // A dy-keyed script answers the mapped dy and an empty page otherwise, so a
            // test can stand in for a misphased locator: one dy holds the grid, the
            // neighbours read blank.
            return Ok(reads
                .lock()
                .expect("reads by dy")
                .get(&dy)
                .cloned()
                .unwrap_or_default());
        }
        // An exhausted script is a vanished screen: the read fails instead of a panic
        // inside the poller thread. It is NOT a close; only the log ends a session.
        self.looks
            .lock()
            .expect("looks")
            .pop()
            .unwrap_or(Err("script exhausted"))
    }

    fn strip_profile(&mut self) -> Result<Vec<f32>, &'static str> {
        match self.profiles.lock().expect("profiles").pop() {
            Some(Some(profile)) => Ok(profile),
            Some(None) => Err("strip unavailable"),
            None => Err("profile script exhausted"),
        }
    }
}

#[test]
fn kiosk_capture_falls_through_to_the_candidate_with_content() {
    use reward_capture::{CapturedFrame, FrameBackend, RectOrigin};

    let frame = |x, image: image::DynamicImage| CapturedFrame {
        rect: WindowRect {
            x,
            y: 0,
            width: image.width(),
            height: image.height(),
        },
        image,
        rect_origin: RectOrigin::X11,
        frame_backend: FrameBackend::X11,
    };
    let blank = image::DynamicImage::ImageRgba8(image::RgbaImage::new(1920, 1080));
    let kiosk = image::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/kiosk/kiosk-open.png"
    ))
    .expect("kiosk fixture");
    reward_ocr::clear_latest_matched_rect();

    let (selected, profile) = select_kiosk_strip(vec![frame(0, blank), frame(1920, kiosk)])
        .expect("second monitor contains the kiosk");

    assert_eq!(selected.rect.x, 1920);
    assert!(!profile.is_empty());
    assert_eq!(reward_ocr::latest_matched_rect(), Some(selected.rect));
}

fn scripted_cell(name: &str) -> GridCell {
    GridCell {
        col: 0,
        row: 0,
        name: name.to_owned(),
        score: 0.95,
    }
}

/// A pane profile at 1080p scale: 790 rows (the whole pane, 193 to 983), bands on the
/// grid's pitch, two 11-row text lines per band at +6 and +27, the first band at the
/// calibration position (strip row 150 = absolute 343), which `label_offset` reads as
/// offset zero.
fn label_strip() -> Vec<f32> {
    label_strip_at(0)
}

/// The label strip with its bands moved by `dy` rows, the way a scrolled grid's would be.
fn label_strip_at(dy: i64) -> Vec<f32> {
    let mut rows = vec![2.0_f32; 790];
    let mut top = 150 + dy;
    while top < 790 {
        if top >= 0 {
            for line in [6_i64, 27] {
                for row in 0..11 {
                    let at = top + line + row;
                    if at >= 0 && (at as usize) < 790 {
                        rows[at as usize] = 250.0;
                    }
                }
            }
        }
        top += 222;
    }
    rows
}

fn run_poller_with<S>(
    source: S,
    candidates: Vec<RewardCatalogEntry>,
) -> (
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<StdMutex<Vec<KioskView>>>,
)
where
    S: KioskFrameSource + Send + 'static,
{
    let reanchor = Arc::new(AtomicBool::new(false));
    let gone = Arc::new(AtomicBool::new(false));
    let published: Arc<StdMutex<Vec<KioskView>>> = Arc::new(StdMutex::new(Vec::new()));
    let deltas: Arc<StdMutex<Vec<Option<i32>>>> = Arc::new(StdMutex::new(Vec::new()));
    let sink = Arc::clone(&published);
    let delta_sink = Arc::clone(&deltas);
    let handle = spawn_kiosk_poller_with(
        &reanchor,
        &gone,
        KioskPollerTiming {
            interval: Duration::from_millis(1),
            motion_interval: Duration::from_millis(1),
            lifetime: Duration::from_millis(400),
        },
        Arc::new(candidates),
        |epoch, read| {
            // Price everything so the join keeps the scripted cells visible.
            crate::kiosk_view::build_view(
                epoch,
                &read.cells,
                &read.basket,
                |_| Some(1),
                |_| None,
                MasteryStatus::Off,
            )
        },
        move |view| sink.lock().expect("published").push(view),
        move |delta| delta_sink.lock().expect("deltas").push(delta),
        move || source,
    );
    handle.join().expect("poller thread");
    (reanchor, gone, published)
}

fn run_poller<S>(
    source: S,
) -> (
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<StdMutex<Vec<KioskView>>>,
)
where
    S: KioskFrameSource + Send + 'static,
{
    run_poller_with(source, Vec::new())
}

#[test]
fn a_failed_read_is_followed_by_a_good_one() {
    // The first settle read fails, the next publishes: one miss has never meant the screen
    // closed. The script runs dry afterwards, which is just more failed reads. What
    // matters is that the bad read in between did not stop the publish.
    // Pops come off the back: the first settle read fails, the second is the good frame.
    let source = ScriptedKiosk::new(vec![
        Ok(KioskRead {
            cells: vec![scripted_cell("Titania Prime Systems Blueprint")],
            basket: vec![],
        }),
        Err("window gone"),
    ])
    .with_profiles(vec![Some(label_strip()); 8]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert_eq!(published.len(), 1, "the good read after the miss published");
    assert_eq!(
        published[0].cells[0].name,
        "Titania Prime Systems Blueprint"
    );
}

/// The poller does not decide whether the kiosk is there. A pane it cannot read costs that
/// look and nothing else (no close, no cleared view), because EE.log owns presence and
/// says so within ~150ms. (Inferring presence from the reader's failures is what tore the
/// overlay down mid-session all through 2026-08-23.)
#[test]
fn an_unreadable_pane_does_not_end_the_session() {
    let source = ScriptedKiosk::new(vec![]).with_profiles(vec![Some(vec![2.0; 790]); 40]);
    let (_, gone, published) = run_poller(source);
    assert!(!gone.load(Ordering::Acquire), "no labels is not a close");
    assert!(published.lock().expect("published").is_empty());
}

/// A capture that fails outright is the same kind of nothing: the last good view stands
/// and the next look tries again.
#[test]
fn failed_captures_do_not_end_the_session() {
    let source = ScriptedKiosk::new(vec![Err("window gone"), Err("window gone")])
        .with_profiles(vec![Some(label_strip()); 40]);
    let (_, gone, _) = run_poller(source);
    assert!(!gone.load(Ordering::Acquire));
}

/// A close that lands while the reader is inside tesseract must not publish what it was
/// holding. The stop is checked at the top of a tick, but a read costs the better part of a
/// second, so the frame in flight describes a screen that is already gone: publishing it
/// refills the state the teardown just cleared, and the next visit opens on the previous
/// grid's chips until its own first read lands.
#[test]
fn a_close_during_a_read_publishes_nothing() {
    let reanchor = Arc::new(AtomicBool::new(false));
    let gone = Arc::new(AtomicBool::new(false));
    let published: Arc<StdMutex<Vec<KioskView>>> = Arc::new(StdMutex::new(Vec::new()));
    let sink = Arc::clone(&published);
    let source = ScriptedKiosk::new(vec![Ok(KioskRead {
        cells: vec![scripted_cell("Stale by the time it lands")],
        basket: vec![],
    })])
    .with_profiles(vec![Some(label_strip()); 6])
    .closing_mid_read(&gone);
    let handle = spawn_kiosk_poller_with(
        &reanchor,
        &gone,
        KioskPollerTiming {
            interval: Duration::from_millis(1),
            motion_interval: Duration::from_millis(1),
            lifetime: Duration::from_millis(200),
        },
        Arc::new(Vec::new()),
        |epoch, read| {
            crate::kiosk_view::build_view(
                epoch,
                &read.cells,
                &read.basket,
                |_| Some(1),
                |_| None,
                MasteryStatus::Off,
            )
        },
        move |view| sink.lock().expect("published").push(view),
        |_| (),
        move || source,
    );
    handle.join().expect("poller thread");
    assert!(
        published.lock().expect("published").is_empty(),
        "a frame read across the close belongs to a screen that is gone"
    );
}

#[test]
fn a_reanchor_accepts_a_partially_filled_grid() {
    // The player narrowed a filter: the epoch advanced and the next read holds fewer
    // cells. That is not an occlusion, so publish what is there.
    let reanchor = Arc::new(AtomicBool::new(true));
    let gone = Arc::new(AtomicBool::new(false));
    let published: Arc<StdMutex<Vec<KioskView>>> = Arc::new(StdMutex::new(Vec::new()));
    let sink = Arc::clone(&published);
    let source = ScriptedKiosk::new(vec![Ok(KioskRead {
        cells: vec![scripted_cell("Only survivor")],
        basket: vec![],
    })])
    .with_profiles(vec![Some(label_strip()); 6]);
    let handle = spawn_kiosk_poller_with(
        &reanchor,
        &gone,
        KioskPollerTiming {
            interval: Duration::from_millis(1),
            motion_interval: Duration::from_millis(1),
            lifetime: Duration::from_millis(100),
        },
        Arc::new(Vec::new()),
        |epoch, read| {
            crate::kiosk_view::build_view(
                epoch,
                &read.cells,
                &read.basket,
                |_| Some(1),
                |_| None,
                MasteryStatus::Off,
            )
        },
        move |view| sink.lock().expect("published").push(view),
        |_| {},
        move || source,
    );
    handle.join().expect("poller thread");
    let published = published.lock().expect("published");
    assert_eq!(
        published.len(),
        1,
        "the narrowed grid published on the fresh anchor"
    );
    assert_eq!(published[0].cells.len(), 1);
}
/// A sparse pane can resolve the locator's fold one whole pitch off, and the crops
/// then land between label bands: the located read sees nothing, while the
/// dy-independent basket reads fine underneath. Content is the referee: the located
/// read scores no confident match, the neighbouring phases are tried, and whichever
/// reads the grid with conviction wins; the published offset follows it.
#[test]
fn a_misphased_locator_recovers_by_reading_neighbouring_phases() {
    // The strip's true phase is 0, so the locator names dy=0; the grid's text, though,
    // sits one pitch down (the fold misphased), so only dy=+222 reads cells.
    let full_page = KioskRead {
        cells: vec![
            scripted_cell("Recovered row one"),
            scripted_cell("Recovered row two"),
            scripted_cell("Recovered row three"),
            scripted_cell("Recovered row four"),
            scripted_cell("Recovered row five"),
        ],
        basket: vec![],
    };
    // The locator's answer carries its plateau slack, so key the recovery phase on
    // whatever it actually names for this strip rather than assuming 0.
    let anchors = kiosk_geometry::label_anchors(label_strip().len());
    let located = kiosk_scroll::label_offset(
        &label_strip(),
        anchors.strip_top,
        anchors.first_top,
        anchors.pitch,
        anchors.band,
    )
    .expect("the calibration strip locates")
    .dy;
    let source = ScriptedKiosk::new(vec![])
        .with_profiles(vec![Some(label_strip()); 6])
        .with_reads_by_dy(vec![(located + anchors.pitch, full_page)]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert!(
        !published.is_empty(),
        "the poller publishes once the content names the phase"
    );
    assert_eq!(published[0].cells.len(), 5);
    assert_eq!(
        published[0].scroll_dy,
        located + anchors.pitch,
        "the published offset follows the phase the text was found at"
    );
}

/// An animated-but-present pane defeats frame-to-frame correlation without moving
/// the grid: hover-card renders, dialog pulses. Those looks are unmeasurable, not
/// blind: the strip read and the locator can still name the bands. So after a
/// short run the poller reads anyway, anchored on the locator.
#[test]
fn an_unmeasurable_but_present_strip_publishes_after_a_run() {
    // The same locatable strip with a large hover-card block rendered into it: the
    // block's uniform brightness drowns the frame-to-frame correlation (the estimate
    // answers None), exactly as an in-place animation does, while the label bands
    // stay intact for the locator.
    let hover_block = |with: bool| {
        let mut strip = label_strip();
        if with {
            for row in strip.iter_mut().take(500).skip(300) {
                *row = 100.0;
            }
        }
        strip
    };
    // Pops come off the back: alternate absent/block looks, unmeasurable every pair.
    let source = ScriptedKiosk::new(vec![
        Ok(KioskRead {
            cells: vec![scripted_cell("Animated hover row")],
            basket: vec![],
        }),
        Err("script exhausted"),
    ])
    .with_profiles(vec![
        Some(hover_block(false)),
        Some(hover_block(true)),
        Some(hover_block(false)),
        Some(hover_block(true)),
        Some(hover_block(false)),
        Some(hover_block(true)),
    ]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert!(
        !published.is_empty(),
        "an unmeasurable-but-present strip still publishes anchored on the locator"
    );
}

/// A fractionally misphased fold needs the fine ladder: whole-pitch retries cannot
/// reach the text, so step an eighth of a pitch to either side of the winner while
/// nothing reads with conviction.
#[test]
fn a_fractionally_misphased_locator_is_fine_tuned_by_content() {
    let full_page = KioskRead {
        cells: vec![
            scripted_cell("Fine-tuned row one"),
            scripted_cell("Fine-tuned row two"),
            scripted_cell("Fine-tuned row three"),
            scripted_cell("Fine-tuned row four"),
            scripted_cell("Fine-tuned row five"),
        ],
        basket: vec![],
    };
    let weak_page = KioskRead {
        cells: (0..3)
            .map(|i| GridCell {
                col: 0,
                row: 0,
                name: format!("near-miss lookalike {i}"),
                score: 0.70,
            })
            .collect(),
        basket: vec![],
    };
    let anchors = kiosk_geometry::label_anchors(label_strip().len());
    let located = kiosk_scroll::label_offset(
        &label_strip(),
        anchors.strip_top,
        anchors.first_top,
        anchors.pitch,
        anchors.band,
    )
    .expect("the calibration strip locates")
    .dy;
    let step = anchors.pitch / 8;
    let source = ScriptedKiosk::new(vec![])
        .with_profiles(vec![Some(label_strip()); 6])
        .with_reads_by_dy(vec![
            (located, weak_page),
            // Whole-pitch neighbours hold nothing, as they must: they share the
            // misphase. The text lives one fine step away.
            (located - step, full_page),
        ]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert!(
        !published.is_empty(),
        "the fine ladder publishes the read the text was found at"
    );
    assert_eq!(published[0].cells.len(), 5);
    assert_eq!(
        published[0].scroll_dy,
        located - step,
        "the published offset follows the fine-tuned phase"
    );
}

/// One lucky slot (or one confident lookalike) must not certify the phase. One
/// confident cell against several rendered bands is evidence of misphase, and the
/// ladder must run until the page reads.
#[test]
fn a_lone_confident_cell_on_a_full_pane_still_recovers() {
    let full_page = KioskRead {
        cells: vec![
            scripted_cell("Recovered row one"),
            scripted_cell("Recovered row two"),
            scripted_cell("Recovered row three"),
            scripted_cell("Recovered row four"),
            scripted_cell("Recovered row five"),
        ],
        basket: vec![],
    };
    let lone_page = KioskRead {
        cells: vec![GridCell {
            col: 0,
            row: 0,
            name: "lone lookalike-or-lucky-slot".to_owned(),
            score: 0.90,
        }],
        basket: vec![],
    };
    let anchors = kiosk_geometry::label_anchors(label_strip().len());
    let located = kiosk_scroll::label_offset(
        &label_strip(),
        anchors.strip_top,
        anchors.first_top,
        anchors.pitch,
        anchors.band,
    )
    .expect("the calibration strip locates")
    .dy;
    let step = anchors.pitch / 8;
    let source = ScriptedKiosk::new(vec![])
        .with_profiles(vec![Some(label_strip()); 6])
        .with_reads_by_dy(vec![(located, lone_page), (located - step, full_page)]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert!(
        !published.is_empty(),
        "a full pane reading one confident cell must still recover"
    );
    assert_eq!(published[0].cells.len(), 5);
    assert_eq!(
        published[0].scroll_dy,
        located - step,
        "the published offset follows the fine-tuned phase"
    );
}

/// A page mixing one confident cell with lookalikes on a full pane publishes only
/// conviction: the ladder keeps the widest read, but unproven cells must not ride it.
#[test]
fn a_mixed_page_publishes_only_its_confident_cell() {
    let mixed_page = KioskRead {
        cells: vec![
            GridCell {
                col: 0,
                row: 0,
                name: "true cell".to_owned(),
                score: 0.95,
            },
            GridCell {
                col: 1,
                row: 0,
                name: "lookalike one".to_owned(),
                score: 0.70,
            },
            GridCell {
                col: 2,
                row: 0,
                name: "lookalike two".to_owned(),
                score: 0.70,
            },
            GridCell {
                col: 3,
                row: 0,
                name: "lookalike three".to_owned(),
                score: 0.70,
            },
        ],
        basket: vec![],
    };
    let anchors = kiosk_geometry::label_anchors(label_strip().len());
    let located = kiosk_scroll::label_offset(
        &label_strip(),
        anchors.strip_top,
        anchors.first_top,
        anchors.pitch,
        anchors.band,
    )
    .expect("the calibration strip locates")
    .dy;
    let source = ScriptedKiosk::new(vec![])
        .with_profiles(vec![Some(label_strip()); 6])
        .with_reads_by_dy(vec![(located, mixed_page)]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert!(
        !published.is_empty(),
        "the mixed page must publish its confident cell"
    );
    assert_eq!(published[0].cells.len(), 1);
    assert_eq!(published[0].cells[0].name, "true cell");
}

fn basket_page(quantities: &[(usize, &str, u32)]) -> KioskRead {
    KioskRead {
        cells: vec![],
        basket: quantities
            .iter()
            .map(|(index, name, quantity)| BasketRow {
                index: *index,
                name: (*name).to_owned(),
                score: 0.99,
                quantity: *quantity,
            })
            .collect(),
    }
}

/// A quantity above 1 is only trusted after two consecutive identical reads, so
/// phantom digit strings can never reach the total.
#[test]
fn a_flapping_quantity_never_reaches_the_total() {
    let flap_a = basket_page(&[(0usize, "Ninkondi Prime Handle", 720u32)]);
    let flap_b = basket_page(&[(0usize, "Ninkondi Prime Handle", 8040u32)]);
    // Pops come off the back, so this alternates A,B,A,B... per read. Every settle
    // burns up to 13 pops (located + pitch pair + half-pitch pair + ladder) before
    // publishing once.
    let source = ScriptedKiosk::new(vec![
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
        Ok(flap_b.clone()),
        Ok(flap_a.clone()),
    ])
    .with_profiles(vec![Some(label_strip()); 4]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert_eq!(published.len(), 2, "two settles publish: {published:?}");
    assert!(
        published.iter().all(|view| view.total_plat <= 1),
        "no phantom multiplier may reach the total: {published:?}"
    );
}

/// A stable multi-stack is trusted on its second identical sighting: the first
/// publish conservatively shows x1, the next shows the proven count.
#[test]
fn a_stable_quantity_is_adopted_on_repeat() {
    let steady = basket_page(&[(3usize, "Ninkondi Prime Handle", 4u32)]);
    // Settle 1 burns 13 pops finding nothing better than the located read; settle 2
    // spends its single remaining pop on the located read itself.
    let source =
        ScriptedKiosk::new(vec![Ok(steady); 14]).with_profiles(vec![Some(label_strip()); 4]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert_eq!(published.len(), 2, "two settles publish: {published:?}");
    assert_eq!(published[0].total_plat, 1);
    assert_eq!(published[1].total_plat, 4);
}

/// A misphased pane stays misphased the same way until the content moves: once a settle
/// has paid the ladder for a correction, the next settle must not pay it again. The first
/// read tries the corrected phase directly, and the publish cadence keeps its shape.
#[test]
fn a_proven_phase_correction_is_reused_while_it_keeps_reading() {
    let full_page = KioskRead {
        cells: vec![
            scripted_cell("Corrected row one"),
            scripted_cell("Corrected row two"),
            scripted_cell("Corrected row three"),
            scripted_cell("Corrected row four"),
            scripted_cell("Corrected row five"),
        ],
        basket: vec![],
    };
    let weak_page = KioskRead {
        cells: vec![GridCell {
            col: 0,
            row: 0,
            name: "near-miss lookalike".to_owned(),
            score: 0.70,
        }],
        basket: vec![],
    };
    let anchors = kiosk_geometry::label_anchors(label_strip().len());
    let located = kiosk_scroll::label_offset(
        &label_strip(),
        anchors.strip_top,
        anchors.first_top,
        anchors.pitch,
        anchors.band,
    )
    .expect("the calibration strip locates")
    .dy;
    let step = anchors.pitch / 8;
    let asked: Arc<StdMutex<Vec<i32>>> = Arc::new(StdMutex::new(Vec::new()));
    let source = ScriptedKiosk::new(vec![])
        .with_profiles(vec![Some(label_strip()); 4])
        .with_reads_by_dy(vec![(located, weak_page), (located - step, full_page)])
        .recorder_reads(&asked);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert_eq!(published.len(), 2, "two settles, two publishes");
    let asked = asked.lock().expect("read log");
    assert_eq!(
        asked.len(),
        7,
        "first settle pays the ladder ({located}, ±pitch, ±half-pitch, then -step wins and the ladder stops); the second settle reads once: {asked:?}"
    );
    assert_eq!(
        asked[6],
        located - step,
        "the second settle's first read is the corrected phase"
    );
}

/// Two genuine items on an otherwise empty page read with conviction at the right phase;
/// that is a healthy sparse pane, never a misphase. No pitch probes, no fine ladder:
/// every settle is one read.
#[test]
fn a_sparse_confident_read_skips_recovery_probes() {
    let page = KioskRead {
        cells: vec![
            scripted_cell("Sparse item one"),
            scripted_cell("Sparse item two"),
        ],
        basket: vec![],
    };
    let anchors = kiosk_geometry::label_anchors(label_strip().len());
    let located = kiosk_scroll::label_offset(
        &label_strip(),
        anchors.strip_top,
        anchors.first_top,
        anchors.pitch,
        anchors.band,
    )
    .expect("the calibration strip locates")
    .dy;
    let asked: Arc<StdMutex<Vec<i32>>> = Arc::new(StdMutex::new(Vec::new()));
    let source = ScriptedKiosk::new(vec![])
        .with_profiles(vec![Some(label_strip()); 4])
        .with_reads_by_dy(vec![(located, page)])
        .recorder_reads(&asked);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert_eq!(published.len(), 2, "two settles, two publishes");
    assert_eq!(published[0].cells.len(), 2);
    let asked = asked.lock().expect("read log");
    assert_eq!(
        asked.as_slice(),
        &[located, located],
        "each settle is exactly one read, at the located phase: {asked:?}"
    );
}

/// When no probed phase reads with conviction, the page on screen is only lookalikes:
/// names that half-match the crop's partial text. Publishing them puts real-looking
/// prices on the wrong cards, which is strictly worse than showing no chips, so the
/// publish strips the grid cells. The basket still publishes: it does not share the
/// phase, so the misphase never wrongs it.
#[test]
fn an_unproven_page_is_published_without_its_lookalike_cells() {
    let always_weak = |name: &str| GridCell {
        col: 0,
        row: 0,
        name: name.to_owned(),
        score: 0.70,
    };
    let weak_page = KioskRead {
        cells: vec![always_weak("lookalike A"), always_weak("lookalike B")],
        basket: vec![],
    };
    let good_page = KioskRead {
        cells: vec![scripted_cell("True Label")],
        basket: vec![],
    };
    let anchors = kiosk_geometry::label_anchors(label_strip().len());
    let located = kiosk_scroll::label_offset(
        &label_strip(),
        anchors.strip_top,
        anchors.first_top,
        anchors.pitch,
        anchors.band,
    )
    .expect("the calibration strip locates")
    .dy;
    // First settle reads weak everywhere; second settle's correction retry at the same
    // located phase still reads weak, and the surviving ladder rung finds the true page.
    let step = anchors.pitch / 8;
    let source = ScriptedKiosk::new(vec![])
        .with_profiles(vec![Some(label_strip()); 4])
        .with_reads_by_dy(vec![
            (located, weak_page.clone()),
            (located - step, weak_page),
            (located + step, good_page),
        ]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert!(
        published
            .first()
            .is_some_and(|view| view.cells.iter().all(|cell| cell.name == "True Label")),
        "the first publish must already be the proven page: {published:?}"
    );
    assert!(
        published.iter().all(|view| view
            .cells
            .iter()
            .all(|cell| cell.name != "lookalike A" && cell.name != "lookalike B")),
        "no publish may ever contain a lookalike cell"
    );
}

/// The total-failure tail of that contract: when no rung of any tier ever reads a
/// confident cell (a pane too degraded to read at all), the publish still happens: an
/// empty grid keeps the basket's prices visible, but its cell list is empty,
/// never garbage.
#[test]
fn a_never_confident_read_publishes_with_no_cells() {
    let weak_page = KioskRead {
        cells: vec![GridCell {
            col: 0,
            row: 0,
            name: "lookalike C".to_owned(),
            score: 0.70,
        }],
        basket: vec![BasketRow {
            index: 0,
            name: "Ninkondi Prime Handle".to_owned(),
            score: 0.99,
            quantity: 4,
        }],
    };
    let source =
        ScriptedKiosk::new(vec![Ok(weak_page)]).with_profiles(vec![Some(label_strip()); 4]);
    let (_, _, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert!(
        !published.is_empty(),
        "a readable pane with an unreadable grid still publishes its basket"
    );
    assert!(
        published.iter().all(|view| view.cells.is_empty()),
        "no publish may carry the weak cells: {published:?}"
    );
    assert!(
        published.iter().all(|view| view.basket.len() == 1),
        "the basket read is dy-independent and must survive: {published:?}"
    );
}

/// End-to-end against the polluted hover-card fixture: the hover title votes in the
/// fold while the top label row is dimmed out of the profile gate. Recovery must land
/// on a readable phase and keep the chips on their cards.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "needs an optimised build to read within the 400 ms lifetime: cargo test --release"
)]
fn the_polluted_live_frame_publishes_the_readable_phase() {
    let frame = image::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/kiosk/kiosk-hover-polluted.png"
    ))
    .expect("live polluted frame fixture");
    // True labels on the frame, plus fixture decoys a misphased crop produces.
    let candidates: Vec<RewardCatalogEntry> = [
        "Corinth Prime Receiver",
        "Dual Zoren Prime Blueprint",
        "Epitaph Prime Barrel",
        "Equinox Prime Neuroptics Blueprint",
        "Equinox Prime Blueprint",
        "Euphona Prime Barrel",
        "Frost Prime Systems Blueprint",
        "Fulmin Prime Blueprint",
        "Grendel Prime Chassis Blueprint",
        "Guandao Prime Blueprint",
        "Harrow Prime Blueprint",
        "Hydroid Prime Blueprint",
        "Karyst Prime Handle",
        "Kavasa Prime Kubrow Collar Blueprint",
        "Nekros Prime Blueprint",
        "Nekros Prime Neuroptics Blueprint",
        "Lex Prime Blueprint",
        "Corinth Prime Barrel",
        "Grendel Prime Systems",
        "Karyst Prime Blade",
    ]
    .into_iter()
    .map(|name| RewardCatalogEntry {
        name: name.to_owned(),
        ducats: 45,
    })
    .collect();

    // Regression pin: under the glyph-edge profile every band votes equally, so the
    // naked fold answers the readable phase directly at confident reads.
    let strip = {
        let (mut probe, _c) = LiveFrame::new(frame.clone());
        probe.strip_profile().expect("strip")
    };
    let anchors = kiosk_geometry::label_anchors(strip.len());
    let located = kiosk_scroll::label_offset(
        &strip,
        anchors.strip_top,
        anchors.first_top,
        anchors.pitch,
        anchors.band,
    )
    .expect("the polluted fold still answers a phase")
    .dy;
    let naked = crate::kiosk_ocr::read_grid(&frame, &candidates, located);
    let confident = naked
        .iter()
        .filter(|cell| cell.score >= KIOSK_CONFIDENT_SCORE)
        .count();
    assert!(
        confident >= 6,
        "the fold alone must read this pane confidently now: {naked:?}"
    );

    let (source, _chips) = LiveFrame::new(frame);
    let (_, _, published) = run_poller_with(source, candidates);

    let published = published.lock().expect("published");
    let view = published.first().expect("polluted frame must publish");
    eprintln!(
        "published dy={} located={located} cells={} {:?}",
        view.scroll_dy,
        view.cells.len(),
        view.cells
            .iter()
            .map(|cell| (cell.name.as_str(), cell.col, cell.row))
            .collect::<Vec<_>>()
    );
    assert!(
        view.cells.len() >= 10,
        "the corrected phase must read the visible page, got {} cells",
        view.cells.len()
    );
    assert!(
        view.cells
            .iter()
            .any(|cell| cell.name == "Karyst Prime Handle")
            && view
                .cells
                .iter()
                .any(|cell| cell.name == "Frost Prime Systems Blueprint"),
        "the published page must carry the true labels, not lookalikes: {:?}",
        view.cells
    );
    assert!(
        view.cells
            .iter()
            .all(|cell| cell.name != "Corinth Prime Barrel" && cell.name != "Karyst Prime Blade"),
        "a lookalike read must never survive recovery: {:?}",
        view.cells
    );
}

/// A full-width frame read through the production OCR: the strip locates via the
/// row profile, the read comes from `kiosk_ocr` itself. Both live-frame tests share
/// it; only the candidate lists differ.
struct LiveFrame(image::DynamicImage, ChipsState);
impl LiveFrame {
    fn new(frame: image::DynamicImage) -> (Self, ChipsState) {
        let chips: ChipsState = Arc::new(StdMutex::new(None));
        (Self(frame, Arc::clone(&chips)), chips)
    }

    fn masked(&self) -> image::DynamicImage {
        let mut frame = self.0.clone();
        if let Ok(Some(mask)) = self.1.lock().as_deref() {
            crate::kiosk_view::mask_published_chips(&mut frame, &mask.view, mask.mask_dy);
        }
        frame
    }
}
impl KioskFrameSource for LiveFrame {
    fn strip_profile(&mut self) -> Result<Vec<f32>, &'static str> {
        let frame = self.masked();
        let (x, y, w, h) = kiosk_geometry::grid_strip(frame.width(), frame.height());
        Ok(kiosk_scroll::row_profiles(&frame, x, y, w, h))
    }

    fn read_kiosk(
        &mut self,
        candidates: &[RewardCatalogEntry],
        dy: i32,
    ) -> Result<KioskRead, &'static str> {
        let frame = self.masked();
        Ok(KioskRead {
            cells: crate::kiosk_ocr::read_grid(&frame, candidates, dy),
            basket: crate::kiosk_ocr::read_basket(&frame, candidates),
        })
    }
}

fn catalog_entries(names: &[&str]) -> Vec<RewardCatalogEntry> {
    names
        .iter()
        .map(|name| RewardCatalogEntry {
            name: (*name).to_owned(),
            ducats: 45,
        })
        .collect()
}

/// End-to-end against the chips-baked selected fixture: a fully populated kiosk whose
/// first two rows are selected, with the overlay's own chips baked into the capture.
/// The whole loop (mask, fold, read, publish) must converge on the true grid and
/// hold it.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "needs an optimised build to read within the 400 ms lifetime: cargo test --release"
)]
fn the_selected_field_frame_publishes_the_whole_grid_and_stays_stable() {
    let frame = image::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/kiosk/kiosk-selected-chips-baked-1440p.png"
    ))
    .expect("selected field frame fixture");
    let candidates = catalog_entries(&[
        "Afentis Prime Blade",
        "Afuris Prime Receiver",
        "Alternox Prime Blueprint",
        "Banshee Prime Chassis Blueprint",
        "Caliban Prime Neuroptics Blueprint",
        "Dual Kamas Prime Blade",
        "Dual Zoren Prime Blade",
        "Hystrix Prime Receiver",
        "Kestrel Prime Grip",
        "Lavos Prime Systems Blueprint",
        "Ninkondi Prime Handle",
        "Oberon Prime Neuroptics Blueprint",
        "Okina Prime Blueprint",
        "Pangolin Prime Blueprint",
        "Perigale Prime Barrel",
        "Phantasma Prime Barrel",
        "Revenant Prime Blueprint",
        "Scourge Prime Blueprint",
    ]);

    let reanchor = Arc::new(AtomicBool::new(false));
    let gone = Arc::new(AtomicBool::new(false));
    let published: Arc<StdMutex<Vec<KioskView>>> = Arc::new(StdMutex::new(Vec::new()));
    let (source, chips) = LiveFrame::new(frame);
    {
        let sink = Arc::clone(&published);
        let mask_feed = Arc::clone(&chips);
        let handle = spawn_kiosk_poller_with(
            &reanchor,
            &gone,
            KioskPollerTiming {
                interval: Duration::from_millis(1),
                motion_interval: Duration::from_millis(1),
                lifetime: Duration::from_millis(400),
            },
            Arc::new(candidates),
            |epoch, read| {
                crate::kiosk_view::build_view(
                    epoch,
                    &read.cells,
                    &read.basket,
                    |_| Some(1),
                    |_| None,
                    MasteryStatus::Off,
                )
            },
            move |view| {
                // Publish arm mirrors production: the source masks the last view's chips.
                stash_publish(&mask_feed, view.clone());
                sink.lock().expect("published").push(view);
            },
            |_| (),
            move || source,
        );
        handle.join().expect("poller thread");
    }

    let published = published.lock().expect("published");
    let last = published.last().expect("the populated frame must publish");
    let rows: std::collections::BTreeSet<u32> = last.cells.iter().map(|cell| cell.row).collect();
    assert!(
        last.cells.len() >= 14 && rows.contains(&0) && rows.contains(&1) && rows.contains(&2),
        "all three fully rendered rows price: {:?}",
        last.cells
    );
    for name in [
        "Afuris Prime Receiver",
        "Okina Prime Blueprint",
        "Scourge Prime Blueprint",
    ] {
        assert!(
            last.cells.iter().any(|cell| cell.name == name),
            "the unselected rows' true names must publish: {name} in {:?}",
            last.cells
        );
    }
    // The basket shows twelve selected rows; the pane renders them all at 1440p.
    assert_eq!(
        last.basket.len(),
        12,
        "all twelve selected rows price: {:?}",
        last.basket
    );
    // The stub prices every row at 1, so the total is the sum of declared quantities:
    // every row is a single copy, and chip digits must not fabricate stacks.
    assert_eq!(
        last.total_plat, 12,
        "twelve single copies, no phantom multipliers: {:?}",
        last.basket
    );
    // And the visit holds still: publishes never disagree once one has landed.
    let states: Vec<Vec<String>> = published
        .iter()
        .map(|view| view.cells.iter().map(|c| c.name.clone()).collect())
        .collect();
    assert!(
        states.windows(2).all(|pair| pair[0] == pair[1]),
        "settled publishes converge instead of oscillating: {states:?}"
    );
    // The frame is pixel-exact unscrolled, so the published phase must sit within
    // rounding of zero. This is the value that paints the chips onto their cards.
    let dy = published.last().expect("last view").scroll_dy;
    assert!(
        dy.abs() <= 1,
        "the unscrolled field frame publishes no scroll phase: dy={dy}"
    );
}
/// End-to-end against the bright-art link-twins fixture: white-hot art hangs over the
/// labels and sparse-text segmentation lets it eat touching glyphs, swapping the twins.
/// Label slots read as one ordered block, so both twins must publish under their true
/// names at conviction, and the visit must hold still.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "needs an optimised build to read within the 400 ms lifetime: cargo test --release"
)]
fn the_bright_art_frame_reads_both_link_twins() {
    let frame = image::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/kiosk/kiosk-bright-art-link-twins-1440p.png"
    ))
    .expect("bright-art field frame fixture");
    let candidates = catalog_entries(&[
        "Afentis Prime Barrel",
        "Afentis Prime Blade",
        "Afuris Prime Barrel",
        "Afuris Prime Link",
        "Afuris Prime Receiver",
        "Afuris Prime Blueprint",
        "Akarius Prime Barrel",
        "Akarius Prime Link",
        "Akbolto Prime Barrel",
        "Akbolto Prime Link",
        "Akmagnus Prime Blueprint",
        "Aksomati Prime Receiver",
        "Alternox Prime Barrel",
        "Alternox Prime Receiver",
        "Alternox Prime Blueprint",
        "Ash Prime Blueprint",
        "Astilla Prime Blueprint",
        "Banshee Prime Chassis Blueprint",
    ]);

    let reanchor = Arc::new(AtomicBool::new(false));
    let gone = Arc::new(AtomicBool::new(false));
    let published: Arc<StdMutex<Vec<KioskView>>> = Arc::new(StdMutex::new(Vec::new()));
    let (source, chips) = LiveFrame::new(frame);
    {
        let sink = Arc::clone(&published);
        let mask_feed = Arc::clone(&chips);
        let handle = spawn_kiosk_poller_with(
            &reanchor,
            &gone,
            KioskPollerTiming {
                interval: Duration::from_millis(1),
                motion_interval: Duration::from_millis(1),
                lifetime: Duration::from_millis(1500),
            },
            Arc::new(candidates),
            |epoch, read| {
                crate::kiosk_view::build_view(
                    epoch,
                    &read.cells,
                    &read.basket,
                    |_| Some(1),
                    |_| None,
                    MasteryStatus::Off,
                )
            },
            move |view| {
                stash_publish(&mask_feed, view.clone());
                sink.lock().expect("published").push(view);
            },
            |_| (),
            move || source,
        );
        handle.join().expect("poller thread");
    }

    let published = published.lock().expect("published");
    let last = published.last().expect("the bright frame must publish");
    let mut cells: Vec<String> = last
        .cells
        .iter()
        .map(|c| format!("{}:{}:{}", c.col, c.row, c.name))
        .collect();
    cells.sort();
    let expected = [
        "0:0:Afentis Prime Barrel",
        "0:1:Akarius Prime Barrel",
        "0:2:Alternox Prime Barrel",
        "1:0:Afentis Prime Blade",
        "1:1:Akarius Prime Link",
        "1:2:Alternox Prime Receiver",
        "2:0:Afuris Prime Barrel",
        "2:1:Akbolto Prime Barrel",
        "2:2:Alternox Prime Blueprint",
        "3:0:Afuris Prime Link",
        "3:1:Akbolto Prime Link",
        "3:2:Ash Prime Blueprint",
        "4:0:Afuris Prime Receiver",
        "4:1:Akmagnus Prime Blueprint",
        "4:2:Astilla Prime Blueprint",
        "5:0:Afuris Prime Blueprint",
        "5:1:Aksomati Prime Receiver",
        "5:2:Banshee Prime Chassis Blueprint",
    ];
    assert_eq!(
        cells, expected,
        "every rendered label under its true name -- no twin swaps"
    );
    // The twins are the discriminating pair: a sparse-text read collapses one onto the
    // other's name, which would price the wrong item rather than merely miss one.
    for name in ["Afuris Prime Link", "Akbolto Prime Link"] {
        assert_eq!(
            last.cells.iter().filter(|c| c.name == name).count(),
            1,
            "each twin publishes exactly once: {name} in {cells:?}"
        );
    }
    // And the visit holds still: publishes never disagree once one has landed.
    let states: Vec<Vec<String>> = published
        .iter()
        .map(|view| {
            let mut names: Vec<String> = view
                .cells
                .iter()
                .map(|c| format!("{}:{}:{}", c.col, c.row, c.name))
                .collect();
            names.sort();
            names
        })
        .collect();
    assert!(
        states.windows(2).all(|pair| pair[0] == pair[1]),
        "settled publishes converge instead of oscillating: {states:?}"
    );
    // Both twins must read at conviction, not merely above the match floor: the
    // recovery referee counts confident cells.
    let frame = image::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/kiosk/kiosk-bright-art-link-twins-1440p.png"
    ))
    .expect("bright-art field frame fixture");
    let direct = crate::kiosk_ocr::read_grid(
        &frame,
        &catalog_entries(&[
            "Afuris Prime Link",
            "Akbolto Prime Link",
            "Ash Prime Blueprint",
        ]),
        0,
    );
    for (col, row, name) in [(3, 0, "Afuris Prime Link"), (3, 1, "Akbolto Prime Link")] {
        let hit = direct
            .iter()
            .find(|c| c.col == col && c.row == row)
            .unwrap_or_else(|| panic!("twin slot ({col},{row}) must read: {direct:?}"));
        assert_eq!(hit.name, name, "twin slot ({col},{row}) true name");
        assert!(
            hit.score >= 0.85,
            "twin slot ({col},{row}) at conviction: {}",
            hit.score
        );
    }
}

/// End-to-end against the sixteen-row fixture: sixteen basket rows under a live
/// overlay whose own chips are baked into the frame. The whole loop must price all
/// sixteen rows, converge the game's own 3 X stack marker through the quantity
/// streaks, and hold still. The lifetime covers three settles so the streaks can
/// confirm: the first publish reads pre-mask, the rest masked.
#[test]
fn the_sixteen_row_visit_publishes_all_rows_and_holds_still() {
    let frame = image::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/kiosk/kiosk-basket-16-dev.png"
    ))
    .expect("sixteen-row field frame fixture");
    let candidates = catalog_entries(&[
        "Afuris Prime Link",
        "Akbronco Prime Link",
        "Aksomati Prime Barrel",
        "Alternox Prime Barrel",
        "Atlas Prime Chassis Blueprint",
        "Braton Prime Receiver",
        "Fragor Prime Handle",
        "Fulmin Prime Receiver",
        "Hystrix Prime Receiver",
        "Khora Prime Neuroptics Blueprint",
        "Kompressa Prime Barrel",
        "Kronen Prime Blade",
        "Nagantaka Prime Blueprint",
        "Nekros Prime Systems Blueprint",
        "Panthera Prime Barrel",
        "Styanax Prime Neuroptics Blueprint",
        "Tiberon Prime Barrel",
        "Titania Prime Systems Blueprint",
        "Trumna Prime Barrel",
        "Trumna Prime Receiver",
        "Vadarya Prime Blueprint",
        "Venato Prime Blade",
        "Wisp Prime Chassis Blueprint",
    ]);

    let reanchor = Arc::new(AtomicBool::new(false));
    let gone = Arc::new(AtomicBool::new(false));
    let published: Arc<StdMutex<Vec<KioskView>>> = Arc::new(StdMutex::new(Vec::new()));
    let (source, chips) = LiveFrame::new(frame);
    {
        let sink = Arc::clone(&published);
        let mask_feed = Arc::clone(&chips);
        let handle = spawn_kiosk_poller_with(
            &reanchor,
            &gone,
            KioskPollerTiming {
                interval: Duration::from_millis(1),
                motion_interval: Duration::from_millis(1),
                lifetime: Duration::from_millis(4000),
            },
            Arc::new(candidates),
            |epoch, read| {
                crate::kiosk_view::build_view(
                    epoch,
                    &read.cells,
                    &read.basket,
                    |_| Some(1),
                    |_| None,
                    MasteryStatus::Off,
                )
            },
            move |view| {
                // Publish arm mirrors production: the source masks the last view's chips.
                stash_publish(&mask_feed, view.clone());
                sink.lock().expect("published").push(view);
            },
            |_| (),
            move || source,
        );
        handle.join().expect("poller thread");
    }

    let published = published.lock().expect("published");
    assert!(!published.is_empty(), "the sixteen-row frame must publish");
    // The quantity streaks confirm a stack on its second identical read, so the
    // first publish legitimately totals fifteen singles plus one unconfirmed
    // stack (16); every later publish must show the confirmed total (18). Either
    // way no other total is reachable: the full-charset quantity lane finds no
    // digit+X in chip prices, ducat counts, or name initials. Counting publishes
    // is scheduling, but these values are not: same pixels, same reads.
    for (n, view) in published.iter().enumerate() {
        assert_eq!(
            view.basket.len(),
            16,
            "all sixteen basket rows price: {:?}",
            view.basket
        );
        let want = if n == 0 { 16 } else { 18 };
        assert_eq!(
            view.total_plat, want,
            "publish {n}: fifteen singles plus the stack: {:?}",
            view.basket
        );
    }
    let last = published.last().expect("last view");
    let stacked = last
        .basket
        .iter()
        .find(|row| row.name == "Braton Prime Receiver")
        .expect("the stacked row publishes");
    assert!(
        stacked.platinum == Some(1),
        "the stacked row carries the unit price: {stacked:?}"
    );
    let names_of = |view: &KioskView| {
        view.basket
            .iter()
            .map(|row| row.name.clone())
            .collect::<Vec<_>>()
    };
    let tail: Vec<Vec<String>> = published.iter().rev().take(2).map(names_of).collect();
    assert!(
        tail.windows(2).all(|pair| pair[0] == pair[1]),
        "settled publishes converge instead of oscillating: {tail:?}"
    );
}

/// A publish re-anchors the mask's chased offset; streamed deltas accumulate between
/// publishes so the mask tracks what the next frame contains.
#[test]
fn the_chip_mask_rides_streamed_deltas_and_rebases_on_publish() {
    let chips: ChipsState = Arc::new(StdMutex::new(None));
    // Scrolling with nothing published touches nothing.
    track_scroll_delta(&chips, Some(40));
    assert!(chips.lock().expect("chips").is_none());

    let publish = |dy| KioskView {
        cells: vec![],
        basket: vec![],
        scroll_dy: dy,
        ..KioskView::default()
    };
    stash_publish(&chips, publish(35));
    assert_eq!(chips.lock().expect("chips").as_ref().unwrap().mask_dy, 35);
    track_scroll_delta(&chips, Some(37));
    track_scroll_delta(&chips, Some(3));
    track_scroll_delta(&chips, None); // a faded look moves nothing
    assert_eq!(chips.lock().expect("chips").as_ref().unwrap().mask_dy, 75);
    stash_publish(&chips, publish(-12));
    assert_eq!(chips.lock().expect("chips").as_ref().unwrap().mask_dy, -12);
}

/// Shift the pane's own content down inside the fixture, the way the game draws a
/// scroll under the clipped pane, and hand the loop the result.
fn scrolled_fixture(path: &str, dy: i64) -> image::DynamicImage {
    use image::GenericImage;
    let base = image::open(path).expect("kiosk fixture");
    let mut canvas = base.clone();
    let (x, y, w, h) = kiosk_geometry::grid_strip(base.width(), base.height());
    let dy = u32::try_from(dy).expect("test shifts down");
    // Anything pasted past the pane's clip edge leaves the strip and the label crops,
    // so only fitting rows are copied.
    let fits = h.min(base.height().saturating_sub(y + dy));
    let cut = base.crop_imm(x, y, w, fits);
    canvas
        .copy_from(&cut, x, y + dy)
        .expect("paste shifted pane");
    canvas
}

/// The 1080p calibration fixture scrolled a third of a row: the fold must name +74, the
/// reads must find the same labels at the shifted bands, and the published phase (the
/// value that paints chips onto cards) must be that +74 and nothing else. At 1080p the
/// strip and design units coincide, so this is the deterministic identity case.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "needs an optimised build to read within the 400 ms lifetime: cargo test --release"
)]
fn a_scrolled_1080p_grid_prices_the_shifted_bands_at_the_true_phase() {
    let frame = scrolled_fixture(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/kiosk/kiosk-open.png"
        ),
        74,
    );
    let candidates = catalog_entries(&[
        "Titania Prime Systems Blueprint",
        "Tiberon Prime Barrel",
        "Atlas Prime Chassis Blueprint",
    ]);
    let (source, _chips) = LiveFrame::new(frame);
    let (_, _, published) = run_poller_with(source, candidates);
    let published = published.lock().expect("published");
    let view = published.last().expect("a scrolled grid still publishes");
    for (name, row) in [
        ("Titania Prime Systems Blueprint", 0u32),
        ("Tiberon Prime Barrel", 1),
        ("Atlas Prime Chassis Blueprint", 2),
    ] {
        assert!(
            view.cells
                .iter()
                .any(|cell| cell.col == 0 && cell.row == row && cell.name == name),
            "row {row} must be {name} after a 74px scroll: {:?}",
            view.cells
        );
    }
    assert!(
        (view.scroll_dy - 74).abs() <= 1,
        "the publish names the scroll phase: dy={}",
        view.scroll_dy
    );
}

/// The same scroll one resolution up: the published phase must cross from strip px
/// into design px. The drag stays moderate on purpose: the emulation cannot
/// synthesize content entering the pane, and its leftover sliver dilutes the fold's
/// contrast.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "needs an optimised build to read within the 400 ms lifetime: cargo test --release"
)]
fn the_scrolled_field_frame_publishes_the_phase_in_design_pixels() {
    let frame = scrolled_fixture(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/kiosk/kiosk-selected-chips-baked-1440p.png"
        ),
        44,
    );
    let candidates = catalog_entries(&[
        "Afentis Prime Blade",
        "Afuris Prime Receiver",
        "Alternox Prime Blueprint",
        "Banshee Prime Chassis Blueprint",
        "Caliban Prime Neuroptics Blueprint",
        "Dual Kamas Prime Blade",
        "Dual Zoren Prime Blade",
        "Hystrix Prime Receiver",
        "Kestrel Prime Grip",
        "Lavos Prime Systems Blueprint",
        "Ninkondi Prime Handle",
        "Oberon Prime Neuroptics Blueprint",
        "Okina Prime Blueprint",
        "Pangolin Prime Blueprint",
        "Perigale Prime Barrel",
        "Phantasma Prime Barrel",
        "Revenant Prime Blueprint",
        "Scourge Prime Blueprint",
    ]);
    let (source, _chips) = LiveFrame::new(frame);
    let (_, _, published) = run_poller_with(source, candidates);
    let published = published.lock().expect("published");
    let view = published
        .last()
        .expect("a scrolled field frame still publishes");
    assert!(
        view.cells
            .iter()
            .any(|cell| cell.col == 0 && cell.row == 0 && cell.name == "Afentis Prime Blade"),
        "the shifted pane's top row reads its true owner: {:?}",
        view.cells
    );
    assert!(
        (view.scroll_dy - 33).abs() <= 2,
        "strip px cross into design px at 1440p: dy={} (want ~33)",
        view.scroll_dy
    );
    // The basket column lies outside the shifted pane copy: rows and single-copy
    // quantities must survive the frame content sliding under them.
    assert_eq!(view.basket.len(), 12, "basket rows: {:?}", view.basket);
    assert_eq!(view.total_plat, 12, "no phantom stacks: {:?}", view.basket);
}

/// End-to-end against the dim evening fixture: a still, focused, fully populated
/// kiosk whose capture never reaches the full-white calibration. The locator must
/// fold it, and the recovery ladder must land a phase that reads the visible page.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "needs an optimised build to read within the 400 ms lifetime: cargo test --release"
)]
fn the_dim_evening_field_frame_publishes_its_grid() {
    let frame = image::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/kiosk/kiosk-dim-evening.png"
    ))
    .expect("field frame fixture");
    let candidates = catalog_entries(&[
        "Afentis Prime Blade",
        "Afuris Prime Receiver",
        "Alternox Prime Blueprint",
        "Banshee Prime Chassis Blueprint",
        "Galiban Prime Neuroptics Blueprint",
        "Dual Kamas Prime Blade",
        "Dual Zoren Prime Blade",
        "Hystrix Prime Receiver",
        "Kestrel Prime Grip",
        "Lavos Prime Systems Blueprint",
        "Ninkondi Prime Handle",
        "Oberon Prime Neuroptics Blueprint",
        "Okina Prime Blueprint",
        "Pangolin Prime Blueprint",
        "Perigale Prime Barrel",
        "Phantasma Prime Barrel",
        "Revenant Prime Blueprint",
        "Scourge Prime Blueprint",
    ]);

    let (source, _chips) = LiveFrame::new(frame);
    let (_, _, published) = run_poller_with(source, candidates);

    let published = published.lock().expect("published");
    let view = published.first().expect("the populated frame must publish");
    assert!(
        view.cells.len() >= 14,
        "the visible page holds 18 labelled cards, got {} cells: {:?}",
        view.cells.len(),
        view.cells
    );
    assert!(
        view.cells
            .iter()
            .any(|cell| cell.name == "Afuris Prime Receiver")
            && view
                .cells
                .iter()
                .any(|cell| cell.name == "Kestrel Prime Grip"),
        "the published page must carry the frame's true labels: {:?}",
        view.cells
    );
}

/// Motion streams frame-to-frame deltas, not offsets against some anchor, and the
/// settled read publishes the grid's self-located offset, so the chips land on the rows
/// wherever the scroll stopped. (2026-08-23: a stop at -142 read the gaps and died.)
#[test]
fn motion_streams_deltas_and_the_settle_publishes_the_located_offset() {
    let source = ScriptedKiosk::new(vec![Ok(KioskRead {
        cells: vec![scripted_cell("Scrolled row")],
        basket: vec![],
    })])
    // Pops come off the back: the first look is the unscrolled strip, then the scroll.
    .with_profiles(vec![
        Some(label_strip_at(-30)),
        Some(label_strip_at(-30)),
        Some(label_strip_at(-30)),
        Some(label_strip_at(-30)),
        Some(label_strip()),
    ]);
    let (_, gone, published) = run_poller(source);
    let published = published.lock().expect("published");
    assert_eq!(published.len(), 1);
    // The view carries the label phase. These synthetic bands are flat blocks, so the
    // locator's containment plateau is at its widest: any offset that still lands row
    // 0's crop over the anchor band's whole text (within 8 rows above its top) is right.
    let drift = (published[0].scroll_dy - -30).rem_euclid(222);
    assert!(
        drift == 0 || drift + 8 >= 222,
        "the view carries the label-located phase: {}",
        published[0].scroll_dy
    );
    // Whether the script's exhaustion later closed the session is beside the point.
    let _ = gone.load(Ordering::Acquire);
}

const KIOSK_TWIN_DUMP: &str = r#"{
    "Khora Prime Neuroptics Blueprint": [{"order_type":"sell","median":29.0,"volume":4}]
}"#;

fn kiosk_twin_table() -> Arc<PriceTable> {
    Arc::new(
        PriceTable::from_dump_json(KIOSK_TWIN_DUMP.as_bytes(), "2026-09-27")
            .expect("fixture parses"),
    )
}

#[test]
fn a_built_component_label_falls_back_to_its_blueprint_twin() {
    let table = kiosk_twin_table();
    let cache = MarketPriceCache::new();
    assert_eq!(
        kiosk_unit_price(Some(&table), &cache, "Khora Prime Neuroptics"),
        Some(29),
        "the kiosk never shows an untradeable built part: the twin is the item on screen"
    );
}

#[test]
fn kiosk_pricing_keeps_the_exact_join_first() {
    let table = kiosk_twin_table();
    let cache = MarketPriceCache::new();
    assert_eq!(
        kiosk_unit_price(Some(&table), &cache, "Khora Prime Neuroptics Blueprint"),
        Some(29),
        "the twin the dump prices directly"
    );
    assert_eq!(
        kiosk_unit_price(Some(&table), &cache, "Nobody Prime Nothing"),
        None,
        "no twin invented for a name nobody sells"
    );
    assert_eq!(
        kiosk_unit_price(Some(&table), &cache, "Trumna Prime Barrel"),
        None,
        "a built part with no blueprint twin stays a dash"
    );
    assert_eq!(
        kiosk_unit_price(None, &cache, "Khora Prime Neuroptics Blueprint"),
        None,
        "a blueprint name never falls back the other way"
    );
}

#[test]
fn a_live_price_for_the_exact_name_beats_the_blueprint_twin() {
    let table = kiosk_twin_table();
    let cache = MarketPriceCache::new();
    cache.insert("Khora Prime Neuroptics", 7);
    assert_eq!(
        kiosk_unit_price(Some(&table), &cache, "Khora Prime Neuroptics"),
        Some(7),
        "the fallback only fires where the exact join is silent"
    );
}

/// The smallest catalogue that still exercises every mark the ledger can return: a
/// blueprint, a blade two builds need, and a handle.
const GUANDAO_JSON: &str = r#"[{"uniqueName": "/Lotus/Weapons/Tenno/Melee/Polearms/GuandaoPrime",
  "name": "Guandao Prime", "category": "Melee", "type": "Melee", "masterable": true,
  "tradable": false, "masteryReq": 12, "maxLevelCap": 30, "components": [
  {"uniqueName": "/Lotus/Types/Recipes/Weapons/GuandaoPrimeBlueprint", "name": "Blueprint",
   "itemCount": 1, "tradable": true, "ducats": 45, "imageName": "blueprint.png"},
  {"uniqueName": "/Lotus/Types/Recipes/Weapons/WeaponParts/GuandaoPrimeBlade", "name": "Blade",
   "itemCount": 2, "tradable": true, "ducats": 15, "imageName": "GenericWeaponPrimeBlade.png"},
  {"uniqueName": "/Lotus/Types/Recipes/Weapons/WeaponParts/GuandaoPrimeHandle", "name": "Handle",
   "itemCount": 1, "tradable": true, "ducats": 100, "imageName": "GenericWeaponPrimeHandle.png"}]}]"#;

fn guandao_catalog() -> CatalogIndex {
    CatalogIndex::from_wfcd_json(GUANDAO_JSON.as_bytes()).expect("Guandao catalogue parses")
}

/// A backend whose core holds the Guandao recipes, at Full access; each test sets the facts
/// a strip is built on. The directory comes back too, because the store lives in it.
fn mastery_backend() -> (tempfile::TempDir, Shared) {
    let directory = tempfile::tempdir().expect("temporary backend");
    let shared = Shared::open(directory.path()).expect("backend opens");
    {
        let mut backend = shared.lock();
        backend.settings.access = Some(Access::Full);
        backend
            .core
            .set_mastery_catalog(Arc::new(guandao_catalog()));
    }
    (directory, shared)
}

/// One collection row that is not a Guandao part: it makes the evidence saved, as for a
/// player who ran Full and dropped to Overlay, without deciding the mark itself.
fn unrelated_holding() -> InventoryEntry {
    InventoryEntry::new(
        CatalogItem::new(
            ItemId::new("/Lotus/Weapons/PC/Recon/Rail").expect("item id"),
            "Cobra Prime",
            Category::Weapon,
        )
        .expect("catalog item"),
        2,
    )
}

fn unpriced() -> KioskPrices {
    KioskPrices {
        table: None,
        live: MarketPriceCache::new(),
        missing: None,
    }
}

/// A saved collection proves what is mastered, never what is missing, so it backs no strip.
/// `Unavailable` tells the window why, and a tile with no price is dropped from the payload.
/// Below Full access the overlay says nothing about mastery at all.
#[test]
fn kiosk_mastery_strips_appear_only_from_live_facts_and_only_at_full_access() {
    let (_directory, shared) = mastery_backend();
    let frame = KioskRead {
        cells: vec![scripted_cell("Guandao Prime Blade")],
        basket: Vec::new(),
    };
    let prices = unpriced();
    shared
        .lock()
        .core
        .apply_inventory_snapshot(
            InventorySnapshot::coherent(vec![unrelated_holding()]).expect("collection"),
            SnapshotMeta::fake("saved").expect("meta"),
        )
        .expect("snapshot applies");

    let saved = kiosk_join(&prices, Some(&shared), 7, &frame);
    assert_eq!(saved.mastery_status, MasteryStatus::Unavailable);
    assert!(
        saved.cells.is_empty(),
        "a saved collection cannot say what the blade is still missing"
    );

    shared
        .lock()
        .core
        .set_mastery_facts(MasteryFacts::default());
    let live = kiosk_join(&prices, Some(&shared), 7, &frame);
    assert_eq!(live.mastery_status, MasteryStatus::Live);
    let chip = live.cells.first().expect("the strip keeps the tile");
    assert_eq!(
        (chip.platinum, chip.mastery),
        (None, Some(KioskMastery { held: 0, uses: 2 })),
        "the blade needs two, and the strip is the only reason this tile survives"
    );

    shared.lock().settings.access = Some(Access::Overlay);
    let off = kiosk_join(&prices, Some(&shared), 7, &frame);
    assert_eq!(off.mastery_status, MasteryStatus::Off);
    assert!(
        off.cells.is_empty(),
        "a player who chose not to share the inventory is not told it is missing"
    );
    assert_eq!(
        kiosk_join(&prices, None, 7, &frame).mastery_status,
        MasteryStatus::Off
    );
}

/// A label neither the table nor the live cache can price is handed to the live lookup, once
/// per join; a priced one never is.
#[test]
fn unpriced_labels_are_queued_for_a_live_lookup() {
    let (tx, rx) = mpsc::channel();
    let prices = KioskPrices {
        table: Some(kiosk_twin_table()),
        live: MarketPriceCache::new(),
        missing: Some(tx),
    };
    assert_eq!(prices.price("Khora Prime Neuroptics"), Some(29));
    assert_eq!(prices.price("Nobody Prime Nothing"), None);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["Nobody Prime Nothing"]);
    prices.live.insert("Nobody Prime Nothing", 3);
    assert_eq!(prices.price("Nobody Prime Nothing"), Some(3));
    assert!(rx.try_recv().is_err());
}

/// The full catalogue outranks the relic table's entries once it has loaded, and is computed
/// once per loaded catalogue.
#[test]
fn candidates_prefer_the_full_catalogue_over_the_relic_entries() {
    let (directory, shared) = mastery_backend();
    let sources = Sources::new(
        directory.path().into(),
        RequestPacer::new(),
        Some(shared.clone()),
    );
    assert!(
        sources.candidates().is_empty(),
        "nothing loaded reads nothing"
    );
    sources.offer_relic_entries(&[RewardCatalogEntry {
        name: "Forma Blueprint".into(),
        ducats: 0,
    }]);
    assert_eq!(sources.candidates().len(), 1);
    shared.lock().items = Some((
        Arc::new(guandao_catalog()),
        warframe_acquisition::CatalogLoadSource::FreshCache,
        0,
    ));
    let first = sources.candidates();
    assert!(
        first
            .iter()
            .any(|entry| entry.name == "Guandao Prime Blade")
    );
    assert!(Arc::ptr_eq(&first, &sources.candidates()));
}

/// The adopted tail is read from the end of the file: an open marker near the end is found, one
/// beyond the scan window is not.
#[test]
fn the_attach_tail_is_the_end_of_the_log() {
    let directory = tempfile::tempdir().expect("temporary log");
    let path = directory.path().join("EE.log");
    std::fs::write(&path, b"0123456789").expect("log written");
    assert_eq!(log_tail(&path, 4), b"6789");
    assert_eq!(log_tail(&path, 64), b"0123456789");
    assert!(log_tail(&directory.path().join("missing"), 4).is_empty());
}
