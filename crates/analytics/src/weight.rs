//! 변동성에 맞춘 목표 비중: 앞으로 20거래일에 3σ만큼 빠져도 투자금 손실이 한도 안팎에 머무는 비중
//!
//! 수익률이 정규분포라면 3σ보다 크게 빠질 일은 0.13%지만 실제 꼬리는 더 두꺼워, 흔히 쓰는 1% 기준(2.33σ) 대신 3σ로 잡았다.
//! 2015~2026년 지수 4개(S&P 500·QQQ·코스피·KODEX 200) 평균으로 한도 15%면 연 10.8%에 최대 낙폭 -29%,
//! 100% 보유는 연 12.8%에 -42%였다. 낙폭을 줄이는 규칙이지 수익을 높이는 규칙이 아니다.

use tossinvest_core::candle::Candle;

use crate::sigma::daily_sigma;
use crate::volatility::{WINDOW, YEAR};

/// 손실 한도 기본값 (투자금의 %)
pub const LOSS_LIMIT: f64 = 15.0;
/// 견딜 하락의 크기 (σ 배수)
pub const SIGMAS: f64 = 3.0;
/// 지금 비중이 목표와 이만큼(%p) 넘게 벌어졌을 때만 조정한다
pub const BAND: f64 = 10.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Weight {
    /// 최근 20거래일 변동성 (연 환산 %)
    pub vol: f64,
    /// 목표 비중 (%, 최대 100)
    pub target: f64,
    /// 마지막 봉의 시각
    pub at: String,
}

impl Weight {
    /// 지금 비중이 이 범위 안이면 그대로 둔다 (%). 목표가 100%면 모자란 만큼 채운다
    pub fn keep(&self) -> (f64, f64) {
        if self.target >= 100.0 {
            return (100.0, 100.0);
        }
        ((self.target - BAND).max(0.0), (self.target + BAND).min(100.0))
    }
}

/// 연 변동성(%)에서 목표 비중(%)
pub fn target(vol: f64, loss_limit: f64) -> f64 {
    let drop = SIGMAS * vol * (WINDOW as f64 / YEAR as f64).sqrt();
    (loss_limit / drop * 100.0).min(100.0)
}

/// 끝난 일봉(오래된 봉이 먼저)에서 목표 비중. 봉이 21개보다 적거나 변동이 없으면 None
pub fn from_candles(cs: &[Candle], loss_limit: f64) -> Option<Weight> {
    let s = daily_sigma(cs, WINDOW)?;
    let vol = s.std * (YEAR as f64).sqrt();
    Some(Weight { vol, target: target(vol, loss_limit), at: s.to })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_falls_as_volatility_rises() {
        assert!((target(21.0, 15.0) - 84.5).abs() < 0.1);
        assert!((target(42.0, 15.0) - 42.3).abs() < 0.1);
        assert!((target(42.0, 10.0) - 28.2).abs() < 0.1);
        assert_eq!(target(10.0, 15.0), 100.0);
    }

    #[test]
    fn keep_range_stays_within_0_and_100() {
        let keep = |target| Weight { vol: 20.0, target, at: String::new() }.keep();
        assert_eq!(keep(60.0), (50.0, 70.0));
        assert_eq!(keep(95.0), (85.0, 100.0));
        assert_eq!(keep(4.0), (0.0, 14.0));
        assert_eq!(keep(100.0), (100.0, 100.0));
    }

    #[test]
    fn uses_last_20_returns() {
        // 앞은 크게, 마지막 20번은 ±1%로 흔들린다: 표본 표준편차 = sqrt(20/19)%
        let mut closes = vec![100.0, 150.0, 90.0];
        for i in 0..20 {
            closes.push(closes[closes.len() - 1] * if i % 2 == 0 { 1.01 } else { 0.99 });
        }
        let cs: Vec<Candle> = closes
            .iter()
            .enumerate()
            .map(|(i, &c)| Candle { ts: format!("d{i}"), o: c, h: c, l: c, c, v: 0.0 })
            .collect();
        let w = from_candles(&cs, LOSS_LIMIT).unwrap();
        assert!((w.vol - (20.0f64 / 19.0 * 252.0).sqrt()).abs() < 1e-9, "{w:?}");
        assert_eq!(w.at, "d22");
        assert_eq!(from_candles(&cs[..20], LOSS_LIMIT), None);
    }
}
