//! 시장 변동성: 이동 변동성(연 환산)과 과거 분포에서의 위치

use tossinvest_core::candle::Candle;

use crate::sigma::daily_sigma;

/// 1년 거래일 수. 연 환산과 과거 범위에 쓴다
pub const YEAR: usize = 252;
/// 변동성을 구하는 거래일 수의 기본값 (약 한 달)
pub const WINDOW: usize = 20;
/// 지수의 단계를 나누는 과거 범위 (3년). 1년만 보면 그 해 내내 흔들린 시장이 평온하다고 나온다
pub const HISTORY: usize = 3 * YEAR;
/// 이보다 적은 과거로는 단계를 나누지 않는다
pub const MIN_HISTORY: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Calm,
    Caution,
    Alert,
}

/// 주의·불안이 시작되는 값
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zones {
    pub caution: f64,
    pub alert: f64,
}

/// VIX에서 흔히 쓰는 기준
pub const VIX: Zones = Zones { caution: 20.0, alert: 30.0 };

impl Zones {
    pub fn level(&self, v: f64) -> Level {
        if v >= self.alert {
            Level::Alert
        } else if v >= self.caution {
            Level::Caution
        } else {
            Level::Calm
        }
    }

    /// 과거 값의 상위 25%부터 주의, 상위 10%부터 불안
    pub fn from_history(values: &[f64]) -> Option<Self> {
        if values.len() < MIN_HISTORY {
            return None;
        }
        let mut v = values.to_vec();
        v.sort_by(f64::total_cmp);
        let at = |p: f64| v[(p * (v.len() - 1) as f64).round() as usize];
        Some(Self { caution: at(0.75), alert: at(0.90) })
    }
}

/// 날짜별 최근 `window`거래일 변동성(연 환산 %). 오래된 날이 먼저이고, 봉이 모자란 앞쪽은 뺀다
pub fn rolling(cs: &[Candle], window: usize) -> Vec<(String, f64)> {
    cs.windows(window + 1)
        .filter_map(|w| daily_sigma(w, window))
        .map(|s| (s.to, s.std * (YEAR as f64).sqrt()))
        .collect()
}

/// `values` 가운데 `x`보다 낮은 값의 비율(%)
pub fn rank(values: &[f64], x: f64) -> f64 {
    values.iter().filter(|&&v| v < x).count() as f64 / values.len().max(1) as f64 * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candles(closes: &[f64]) -> Vec<Candle> {
        closes.iter().enumerate().map(|(i, &c)| Candle { ts: format!("d{i}"), o: c, h: c, l: c, c, v: 0.0 }).collect()
    }

    #[test]
    fn rolling_is_annualized_and_dated_by_last_day() {
        // +1%, -1%를 번갈아 20번: 표본 표준편차 = sqrt(20/19)%
        let mut closes = vec![100.0];
        for i in 0..21 {
            closes.push(closes[i] * if i % 2 == 0 { 1.01 } else { 0.99 });
        }
        let r = rolling(&candles(&closes), WINDOW);
        assert_eq!(r.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["d20", "d21"]);
        assert!((r[0].1 - (20.0f64 / 19.0 * 252.0).sqrt()).abs() < 1e-9, "{r:?}");
        assert!(rolling(&candles(&closes[..20]), WINDOW).is_empty());
        assert_eq!(rolling(&candles(&closes), 10).len(), 12);
    }

    #[test]
    fn zones_split_history() {
        let v: Vec<f64> = (0..=100).rev().map(f64::from).collect();
        let z = Zones::from_history(&v).unwrap();
        assert_eq!(z, Zones { caution: 75.0, alert: 90.0 });
        assert_eq!([74.9, 75.0, 90.0].map(|x| z.level(x)), [Level::Calm, Level::Caution, Level::Alert]);
        assert_eq!(Zones::from_history(&v[..59]), None);
    }

    #[test]
    fn rank_counts_lower_values() {
        assert_eq!(rank(&[1.0, 2.0, 3.0, 4.0], 3.0), 50.0);
        assert_eq!((rank(&[1.0], 0.5), rank(&[], 1.0)), (0.0, 0.0));
    }
}
