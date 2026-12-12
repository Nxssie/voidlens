//! Whether to sell a spare copy now or hold it for a better price.
//!
//! warframe.market publishes, per item, one closed-trade summary per day for the last 90 days
//! (`GET /v1/items/{slug}/statistics`). Against that history a price is placed by percentile, the
//! short-term trend is the last week against the month before it, and liquidity is the trades a
//! day. Vault status weighs in because it is what moves Prime prices most: a part only vaulted
//! relics drop tends to recover from a dip, while one back in rotation stays cheap.
//!
//! This is advice from history, not a forecast. An unvault announcement moves a price overnight
//! and nothing here can see it coming.

use std::{io::Read, time::Duration};

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

use crate::{CatalogFetch, MARKET_MIN_GAP, RequestPacer};

const STATISTICS_URL: &str = "https://api.warframe.market/v1/items/";
/// One item's statistics are a few tens of KiB; anything near this is not a statistics body.
const MAX_STATISTICS_BYTES: u64 = 4 * 1024 * 1024;
const USER_AGENT: &str = concat!(
    "TennoScope/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/Deftera186/tennoscope)"
);

/// Fewer days than this and a percentile means little.
const MIN_DAYS: usize = 14;
/// At or above this percentile of its own history a price counts as high.
const HIGH_PERCENTILE: u8 = 75;
/// At or below this percentile a price counts as low.
const LOW_PERCENTILE: u8 = 35;
/// A week-on-month move this large, in percent, counts as a trend.
const TREND_PERCENT: i32 = 10;
/// Below this many trades a day an item is slow to sell, and waiting for a peak may never pay.
const LIQUID_TRADES_PER_DAY: f32 = 1.0;
/// Holding for a good day must promise at least this much more per copy to be worth the wait.
const MIN_HOLD_GAIN: u32 = 2;

/// One day of closed trades.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DailyClose {
    pub median: f64,
    pub volume: u32,
}

/// An item's daily closes, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PriceHistory {
    days: Vec<DailyClose>,
}

#[derive(Deserialize)]
struct StatisticsResponse {
    payload: StatisticsPayload,
}

#[derive(Deserialize)]
struct StatisticsPayload {
    statistics_closed: StatisticsClosed,
}

#[derive(Deserialize)]
struct StatisticsClosed {
    #[serde(rename = "90days", default)]
    ninety_days: Vec<StatisticsDay>,
}

#[derive(Deserialize)]
struct StatisticsDay {
    datetime: String,
    #[serde(default)]
    median: Option<f64>,
    #[serde(default)]
    volume: u32,
    #[serde(default)]
    mod_rank: Option<u32>,
    #[serde(default)]
    subtype: Option<String>,
}

impl PriceHistory {
    pub fn from_days(days: Vec<DailyClose>) -> Self {
        Self { days }
    }

    /// Read a `/v1/items/{slug}/statistics` body. Ranked items keep their unranked days and relics
    /// their intact ones, which is what a spare copy is sold as.
    pub fn from_statistics(body: &[u8]) -> Option<Self> {
        let response = serde_json::from_slice::<StatisticsResponse>(body).ok()?;
        let mut days = response
            .payload
            .statistics_closed
            .ninety_days
            .into_iter()
            .filter(|day| day.mod_rank.unwrap_or(0) == 0)
            .filter(|day| {
                day.subtype
                    .as_deref()
                    .is_none_or(|subtype| subtype == "intact")
            })
            .filter_map(|day| {
                let median = day.median.filter(|median| *median > 0.0)?;
                Some((
                    day.datetime,
                    DailyClose {
                        median,
                        volume: day.volume,
                    },
                ))
            })
            .collect::<Vec<_>>();
        days.sort_by(|left, right| left.0.cmp(&right.0));
        Some(Self {
            days: days.into_iter().map(|(_, day)| day).collect(),
        })
    }

    pub fn len(&self) -> usize {
        self.days.len()
    }

    pub fn is_empty(&self) -> bool {
        self.days.is_empty()
    }

    fn latest_median(&self) -> Option<f64> {
        self.days.last().map(|day| day.median)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SellVerdict {
    SellNow,
    Hold,
    Neutral,
}

/// Why the verdict came out as it did, for the card to say in words.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SellReason {
    /// The price sits high in its own 90 days.
    HighForItsHistory,
    /// Average now, but falling: waiting is more likely to cost than pay.
    Falling,
    /// Average or better and slow to sell: a peak may never find a buyer.
    SlowToSell,
    /// Low in its own history, and only vaulted relics drop it, so supply is not coming back.
    LowAndVaulted,
    /// Low in its own history.
    LowForItsHistory,
    /// Below its high and rising.
    Rising,
    /// Nothing unusual about today's price.
    Typical,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SellAdvice {
    pub verdict: SellVerdict,
    pub reason: SellReason,
    /// The price judged: the live sell price when there is one, else the last day's median.
    pub current: u32,
    /// The median of the daily medians.
    pub typical: u32,
    /// The 75th percentile of the daily medians: a good day's price, the target when holding.
    pub good: u32,
    /// Share of days, 0–100, whose median was at or below `current`.
    pub percentile: u8,
    /// Last 7 days' mean against the 23 days before them, in percent.
    pub trend_percent: i32,
    /// Mean trades a day over the last 30 days.
    pub daily_volume: f32,
    /// `Some(true)` when only vaulted relics drop the item.
    pub vaulted: Option<bool>,
    /// The daily medians, oldest first, rounded, for a sparkline.
    pub history: Vec<u32>,
}

/// Judge `current` (or the last close, when no live price is known) against `history`.
pub fn advise(
    history: &PriceHistory,
    current: Option<u32>,
    vaulted: Option<bool>,
) -> Option<SellAdvice> {
    if history.len() < MIN_DAYS {
        return None;
    }
    let current = current
        .filter(|price| *price > 0)
        .or_else(|| history.latest_median().map(|median| median.round() as u32))?;
    let mut medians = history
        .days
        .iter()
        .map(|day| day.median)
        .collect::<Vec<_>>();
    medians.sort_by(f64::total_cmp);
    let typical = quantile(&medians, 0.5).round() as u32;
    let good = quantile(&medians, 0.75).round() as u32;
    let at_or_below = medians
        .iter()
        .filter(|median| **median <= f64::from(current))
        .count();
    let percentile = ((at_or_below * 100) / medians.len()) as u8;

    let recent = tail(&history.days, 30);
    let (before, last_week) = recent.split_at(recent.len().saturating_sub(7));
    let trend_percent = match (mean_median(last_week), mean_median(before)) {
        (Some(now), Some(then)) if then > 0.0 => ((now / then - 1.0) * 100.0).round() as i32,
        _ => 0,
    };
    let daily_volume =
        recent.iter().map(|day| day.volume as f32).sum::<f32>() / recent.len().max(1) as f32;
    let liquid = daily_volume >= LIQUID_TRADES_PER_DAY;

    // Ties count toward the displayed percentile. A constant market therefore
    // scores 100% even though the seller would receive no premium.
    let (verdict, reason) = if percentile >= HIGH_PERCENTILE && current > typical {
        (SellVerdict::SellNow, SellReason::HighForItsHistory)
    } else if percentile >= 50 && !liquid {
        (SellVerdict::SellNow, SellReason::SlowToSell)
    } else if percentile >= 50 && trend_percent <= -TREND_PERCENT {
        (SellVerdict::SellNow, SellReason::Falling)
    } else if percentile <= LOW_PERCENTILE && vaulted == Some(true) {
        (SellVerdict::Hold, SellReason::LowAndVaulted)
    } else if percentile <= LOW_PERCENTILE && liquid {
        (SellVerdict::Hold, SellReason::LowForItsHistory)
    } else if trend_percent >= TREND_PERCENT {
        (SellVerdict::Hold, SellReason::Rising)
    } else {
        (SellVerdict::Neutral, SellReason::Typical)
    };
    // On a 5-platinum part the best day is one platinum away: not worth holding a copy for.
    let (verdict, reason) =
        if verdict == SellVerdict::Hold && good.saturating_sub(current) < MIN_HOLD_GAIN {
            (SellVerdict::Neutral, SellReason::Typical)
        } else {
            (verdict, reason)
        };

    Some(SellAdvice {
        verdict,
        reason,
        current,
        typical,
        good,
        percentile,
        trend_percent,
        daily_volume,
        vaulted,
        history: history
            .days
            .iter()
            .map(|day| day.median.round() as u32)
            .collect(),
    })
}

fn tail(days: &[DailyClose], count: usize) -> &[DailyClose] {
    &days[days.len().saturating_sub(count)..]
}

fn mean_median(days: &[DailyClose]) -> Option<f64> {
    (!days.is_empty()).then(|| days.iter().map(|day| day.median).sum::<f64>() / days.len() as f64)
}

/// Linear-interpolated quantile of an ascending, non-empty slice.
fn quantile(sorted: &[f64], q: f64) -> f64 {
    let position = q * (sorted.len() - 1) as f64;
    let low = position.floor() as usize;
    let high = position.ceil() as usize;
    let weight = position - low as f64;
    sorted[low] * (1.0 - weight) + sorted[high] * weight
}

/// Fetches statistics, sharing the market's request pacing with every other caller.
pub struct PriceHistoryHttp {
    client: Client,
    pacer: RequestPacer,
}

impl PriceHistoryHttp {
    pub fn new(pacer: RequestPacer) -> Result<Self, CatalogFetch> {
        Ok(Self {
            client: Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(20))
                .build()
                .map_err(|_| CatalogFetch::Unavailable)?,
            pacer,
        })
    }

    /// The 90-day history for a market slug. `Ok(None)` when the market has no such item.
    pub fn fetch(&self, slug: &str) -> Result<Option<PriceHistory>, CatalogFetch> {
        self.pacer.take_slot(MARKET_MIN_GAP);
        let response = self
            .client
            .get(format!("{STATISTICS_URL}{slug}/statistics"))
            .send()
            .map_err(|_| CatalogFetch::Unavailable)?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(CatalogFetch::Unavailable);
        }
        let mut body = Vec::new();
        response
            .take(MAX_STATISTICS_BYTES + 1)
            .read_to_end(&mut body)
            .map_err(|_| CatalogFetch::Unavailable)?;
        if body.len() as u64 > MAX_STATISTICS_BYTES {
            return Err(CatalogFetch::TooLarge);
        }
        Ok(PriceHistory::from_statistics(&body))
    }
}

#[cfg(test)]
mod tests {
    use super::{DailyClose, PriceHistory, SellReason, SellVerdict, advise};

    fn history(medians: &[f64], volume: u32) -> PriceHistory {
        PriceHistory::from_days(
            medians
                .iter()
                .map(|median| DailyClose {
                    median: *median,
                    volume,
                })
                .collect(),
        )
    }

    /// Ninety days cycling 10..=19, so 10 is the bottom and 19 the top.
    fn cycling(volume: u32) -> PriceHistory {
        let medians = (0..90)
            .map(|day| 10.0 + (day % 10) as f64)
            .collect::<Vec<_>>();
        history(&medians, volume)
    }

    #[test]
    fn a_flat_price_is_not_a_premium() {
        let advice = advise(&history(&[5.0; 90], 20), Some(5), None).unwrap();
        assert_eq!(advice.verdict, SellVerdict::Neutral);
        assert_eq!(advice.reason, SellReason::Typical);
    }

    #[test]
    fn a_price_high_in_its_history_says_sell() {
        let advice = advise(&cycling(20), Some(19), None).unwrap();
        assert_eq!(advice.verdict, SellVerdict::SellNow);
        assert_eq!(advice.reason, SellReason::HighForItsHistory);
        assert_eq!(advice.percentile, 100);
        assert_eq!(advice.typical, 15);
    }

    #[test]
    fn a_low_price_on_a_liquid_item_says_hold_for_a_good_day() {
        let advice = advise(&cycling(20), Some(11), Some(false)).unwrap();
        assert_eq!(advice.verdict, SellVerdict::Hold);
        assert_eq!(advice.reason, SellReason::LowForItsHistory);
        assert_eq!(advice.good, 17);
    }

    #[test]
    fn vaulted_and_low_says_hold_even_when_slow() {
        let advice = advise(&cycling(0), Some(11), Some(true)).unwrap();
        assert_eq!(advice.verdict, SellVerdict::Hold);
        assert_eq!(advice.reason, SellReason::LowAndVaulted);
    }

    #[test]
    fn an_average_price_that_is_slow_to_sell_says_sell() {
        let advice = advise(&cycling(0), Some(15), None).unwrap();
        assert_eq!(advice.verdict, SellVerdict::SellNow);
        assert_eq!(advice.reason, SellReason::SlowToSell);
    }

    #[test]
    fn an_average_price_that_is_falling_says_sell() {
        // Half the quarter at 30, then 20, and the last week down to 14: 20 is the median day.
        let mut medians = vec![30.0; 45];
        medians.extend([20.0; 38]);
        medians.extend([14.0; 7]);
        let advice = advise(&history(&medians, 20), Some(20), None).unwrap();
        assert_eq!(advice.verdict, SellVerdict::SellNow);
        assert_eq!(advice.reason, SellReason::Falling);
        assert!(advice.trend_percent <= -10);
    }

    #[test]
    fn a_hold_worth_less_than_two_platinum_is_neutral() {
        // A quarter of days at 4, the rest at 5: 4 is low, but a good day is only 5.
        let medians = (0..90)
            .map(|day| if day % 4 == 0 { 4.0 } else { 5.0 })
            .collect::<Vec<_>>();
        let advice = advise(&history(&medians, 20), Some(4), None).unwrap();
        assert_eq!(advice.verdict, SellVerdict::Neutral);
    }

    #[test]
    fn a_typical_price_is_neutral() {
        // Two months cycling 10..=19, then a flat month at 14: no trend, 14 sits mid-history.
        let mut medians = (0..60)
            .map(|day| 10.0 + (day % 10) as f64)
            .collect::<Vec<_>>();
        medians.extend([14.0; 30]);
        let advice = advise(&history(&medians, 20), Some(14), None).unwrap();
        assert_eq!(advice.verdict, SellVerdict::Neutral);
        assert_eq!(advice.trend_percent, 0);
    }

    #[test]
    fn without_a_live_price_the_last_close_is_judged() {
        let advice = advise(&cycling(20), None, None).unwrap();
        assert_eq!(advice.current, 19);
    }

    #[test]
    fn too_little_history_gives_no_advice() {
        assert!(advise(&history(&[10.0; 10], 5), Some(10), None).is_none());
    }

    #[test]
    fn statistics_keep_unranked_intact_days_in_date_order() {
        let body = r#"{"payload":{"statistics_closed":{"48hours":[],"90days":[
            {"datetime":"2026-12-02T00:00:00.000+00:00","median":12,"volume":3},
            {"datetime":"2026-12-01T00:00:00.000+00:00","median":10,"volume":4},
            {"datetime":"2026-12-01T00:00:00.000+00:00","median":99,"volume":1,"mod_rank":10},
            {"datetime":"2026-12-01T00:00:00.000+00:00","median":50,"volume":1,"subtype":"radiant"},
            {"datetime":"2026-12-01T00:00:00.000+00:00","median":11,"volume":2,"subtype":"intact"}
        ]}}}"#;
        let history = PriceHistory::from_statistics(body.as_bytes()).unwrap();
        assert_eq!(history.len(), 3);
        assert_eq!(history.days.last().unwrap().median, 12.0);
    }
}

#[cfg(test)]
mod live {
    /// Live: one real item's history and the advice on it. Needs the network.
    #[test]
    #[ignore = "needs warframe.market"]
    fn a_real_item_gets_advice() {
        let http = super::PriceHistoryHttp::new(crate::RequestPacer::new()).unwrap();
        for slug in [
            "quassus_prime_handle",
            "nagantaka_prime_barrel",
            "ash_prime_systems",
        ] {
            let history = http.fetch(slug).unwrap().unwrap();
            let advice = super::advise(&history, None, None).unwrap();
            eprintln!(
                "{slug}: {:?}/{:?} now={} typical={} good={} p={} trend={}% vol={:.1}/d days={}",
                advice.verdict,
                advice.reason,
                advice.current,
                advice.typical,
                advice.good,
                advice.percentile,
                advice.trend_percent,
                advice.daily_volume,
                history.len()
            );
        }
    }
}
