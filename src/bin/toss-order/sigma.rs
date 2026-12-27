//! 변동성(표준편차) 기준 익절: `--take-profit sigma` / `take-profit <종목> sigma`
//!
//! 최근 250거래일 일간 종가 수익률(전일 대비)의 표본 표준편차 σ를 구해,
//! 비용(왕복 수수료·세금)을 빼고도 k×σ 만큼 남도록 익절 감시가를 정한다.
//!
//!   감시가 = 매수가(기준가) × (1 + 왕복 비용) × (1 + k×σ)   → 호가 단위로 올림
//!
//! `toss-ticker prob`의 목표 매도가와 같은 식이고, σ는 `toss-ticker histo`의 표준편차와 같은 정의다.
//! 끝난 봉만 쓴다(장중의 오늘 봉은 뺌). 토스 조건주문은 감시가를 절대 가격으로만 받으므로
//! σ는 주문을 등록하는 순간 한 번 계산해 고정한다 (이후 변동성이 바뀌어도 감시가는 그대로).
//!
//! 여기에는 옵션 해석과 σ 조회만 둔다. 주문은 sd.rs(조건주문 하나)와 sdma.rs(시장가 매수 후 매도)가 낸다.

use anyhow::{anyhow, bail, Result};

use crate::{
    api::Api,
    candles::signal_candles,
    cli::{percent, Args},
};

pub use tossinvest_analytics::sigma::{fee_pct, SigmaTp};
use tossinvest_analytics::sigma::{sigma_from_candles, sigma_mult, MIN_RETURNS, SIGMA_DAYS, SIGMA_DAYS_RANGE};

/// σ 산출기간: --days, 없으면 250
pub fn sigma_days(a: &Args) -> Result<usize> {
    let d = a.days.unwrap_or(SIGMA_DAYS);
    if !SIGMA_DAYS_RANGE.contains(&d) {
        bail!("σ 산출기간은 {}~{}거래일로 지정하세요: {d}", SIGMA_DAYS_RANGE.start(), SIGMA_DAYS_RANGE.end());
    }
    Ok(d)
}

/// `sd 30 <종목> ...` / `sdma 30 <종목> ...`: 맨 앞 숫자(4자리 이하)를 σ 산출기간으로 떼어 --days에 넣는다.
/// 국내 종목코드는 6자리라 겹치지 않는다. 종목 하나만 있으면 그대로 둔다.
pub fn take_days_prefix(a: &mut Args) -> Result<()> {
    let is_days =
        a.positional.len() >= 2 && a.positional[0].len() <= 4 && a.positional[0].chars().all(|c| c.is_ascii_digit());
    if is_days {
        if a.days.is_some() {
            bail!("σ 산출기간을 두 번 지정했습니다 ({}와 --days)", a.positional[0]);
        }
        a.days = Some(a.positional.remove(0).parse()?);
    }
    sigma_days(a).map(|_| ())
}

/// --take-profit 값: 고정 수익률(%) 또는 σ 배수
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TpSpec {
    Pct(f64),
    Sigma(f64),
}

/// "3", "3%" → Pct(3). "sigma", "sd", "σ", "1.5sigma", "2sd" → Sigma(k)
pub fn parse_tp(s: &str) -> Result<TpSpec> {
    if let Some(k) = sigma_mult(s)? {
        return Ok(TpSpec::Sigma(k));
    }
    Ok(TpSpec::Pct(percent(s)?))
}

/// 일봉을 받아 σ 익절 수익률 계산 (끝난 봉만)
pub async fn fetch_sigma(api: &mut Api, symbol: &str, k: f64, fee: f64, days: usize) -> Result<SigmaTp> {
    let cs = signal_candles(api, symbol, days + 1, false).await?;
    let min = MIN_RETURNS.min(days);
    sigma_from_candles(&cs, k, fee, days).ok_or_else(|| {
        anyhow!("{symbol}: 일봉이 {}개뿐이라 표준편차를 계산할 수 없습니다 (수익률 {min}개 이상 필요)", cs.len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cond::build_oto;
    use tossinvest_brokers::candles::Candle;

    #[test]
    fn parse_tp_forms() {
        assert_eq!(parse_tp("3%").unwrap(), TpSpec::Pct(3.0));
        assert_eq!(parse_tp("2.5").unwrap(), TpSpec::Pct(2.5));
        for s in ["sigma", "SIGMA", "sd", "σ", "std", "1sigma", "1x sd"] {
            assert_eq!(parse_tp(s).unwrap(), TpSpec::Sigma(1.0), "{s}");
        }
        assert_eq!(parse_tp("1.5sigma").unwrap(), TpSpec::Sigma(1.5));
        assert_eq!(parse_tp("2σ").unwrap(), TpSpec::Sigma(2.0));
        for bad in ["0sigma", "-1sd", "abcsd", "11sigma", "abc", "0"] {
            assert!(parse_tp(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn fee_defaults_and_override() {
        assert_eq!(fee_pct(None, true).unwrap(), 0.23);
        assert_eq!(fee_pct(None, false).unwrap(), 0.2);
        assert_eq!(fee_pct(Some("0.1%"), true).unwrap(), 0.1);
        assert!(fee_pct(Some("9"), true).is_err());
    }

    fn candles(closes: &[f64]) -> Vec<Candle> {
        closes
            .iter()
            .enumerate()
            .map(|(i, &c)| Candle {
                ts: format!("2026-01-{:02}T00:00:00+09:00", i % 28 + 1),
                o: c,
                h: c,
                l: c,
                c,
                v: 0.0,
            })
            .collect()
    }

    #[test]
    fn sigma_uses_last_250_returns() {
        // +1%, -1% 를 번갈아: 수익률 표준편차 ≈ 1%
        let mut closes = vec![100.0];
        for i in 0..400 {
            let last = *closes.last().unwrap();
            closes.push(if i % 2 == 0 { last * 1.01 } else { last * 0.99 });
        }
        // 앞쪽에 큰 변동을 넣어도 최근 250개만 쓰면 영향 없음
        closes[1] = 200.0;
        let s = sigma_from_candles(&candles(&closes), 1.0, 0.23, SIGMA_DAYS).unwrap();
        assert_eq!(s.n, SIGMA_DAYS);
        assert!((s.std - 1.0).abs() < 0.01, "{}", s.std);
        // (1.0023)(1+σ) - 1
        assert!((s.rate() - ((1.0023 * (1.0 + s.std / 100.0)) - 1.0) * 100.0).abs() < 1e-12);
        let s2 = sigma_from_candles(&candles(&closes), 2.0, 0.0, SIGMA_DAYS).unwrap();
        assert!((s2.rate() - 2.0 * s2.std).abs() < 1e-12);
        assert!(s.label().contains("250일 σ") && s2.label().contains("2×σ"), "{} / {}", s.label(), s2.label());
    }

    #[test]
    fn oto_body_uses_sigma_target() {
        let a = crate::cli::tests::args("005930 10 -p 70000 --take-profit sigma");
        let s = SigmaTp { k: 1.0, std: 2.0, n: 250, from: "a".into(), to: "b".into(), fee: 0.23 };
        // 70000 × 1.0023 × 1.02 = 71563.... → 100원 단위 올림 71600
        let (b, summary) = build_oto(&a, "cid", "2027-01-09", Some(&s)).unwrap();
        assert_eq!(b["second"]["triggerPrice"], "71600");
        assert_eq!(b["second"]["orderPrice"], "71600");
        assert_eq!(b["first"]["orderPrice"], "70000");
        assert!(summary.contains("250일 σ 2.00% + 비용 0.23%"), "{summary}");
        // σ를 아직 모르면 검증만 하고 감시가는 비워 둔다
        let (b, _) = build_oto(&a, "cid", "2027-01-09", None).unwrap();
        assert_eq!(b["second"]["triggerPrice"], "?");
        // 지정가 없는 σ 익절은 인증 전에 거부
        assert!(build_oto(&crate::cli::tests::args("005930 10 --tp sd"), "cid", "2027-01-09", None).is_err());
    }

    #[test]
    fn sigma_period_can_be_shortened() {
        let mut closes = vec![100.0];
        for i in 0..300 {
            let last = *closes.last().unwrap();
            // 최근 30일만 ±3%, 그 전은 ±1%
            let r = if i >= 270 { 0.03 } else { 0.01 };
            closes.push(if i % 2 == 0 { last * (1.0 + r) } else { last * (1.0 - r) });
        }
        let s30 = sigma_from_candles(&candles(&closes), 1.0, 0.0, 30).unwrap();
        assert_eq!(s30.n, 30);
        assert!((s30.std - 3.0).abs() < 0.1, "{}", s30.std);
        assert!(s30.label().contains("30일 σ"), "{}", s30.label());
        // 30일이면 수익률 30개만 있어도 됨
        assert!(sigma_from_candles(&candles(&closes[..31]), 1.0, 0.0, 30).is_some());
        assert!(sigma_from_candles(&candles(&closes[..30]), 1.0, 0.0, 30).is_none());
    }

    #[test]
    fn days_prefix() {
        let t = |s: &str| {
            let mut a = crate::cli::tests::args(s);
            take_days_prefix(&mut a).map(|_| (a.days, a.positional))
        };
        assert_eq!(t("30 005930").unwrap(), (Some(30), vec!["005930".to_string()]));
        assert_eq!(t("120 aapl 3").unwrap(), (Some(120), vec!["aapl".to_string(), "3".to_string()]));
        assert_eq!(t("005930 10").unwrap(), (None, vec!["005930".to_string(), "10".to_string()]));
        assert_eq!(t("005930").unwrap(), (None, vec!["005930".to_string()]));
        assert_eq!(t("005930 --days 60").unwrap().0, Some(60));
        assert!(t("5 005930").is_err()); // 10거래일 미만
        assert!(t("30 005930 --days 60").is_err()); // 두 번 지정
        assert!(t("005930 --days 2000").is_err());
    }

    #[test]
    fn sigma_needs_enough_history() {
        let closes: Vec<f64> = (0..MIN_RETURNS).map(|i| 100.0 + (i % 3) as f64).collect();
        assert!(sigma_from_candles(&candles(&closes), 1.0, 0.2, SIGMA_DAYS).is_none()); // 수익률 59개
        let closes: Vec<f64> = (0..=MIN_RETURNS).map(|i| 100.0 + (i % 3) as f64).collect();
        assert_eq!(sigma_from_candles(&candles(&closes), 1.0, 0.2, SIGMA_DAYS).unwrap().n, MIN_RETURNS);
        assert!(sigma_from_candles(&candles(&[100.0; 100]), 1.0, 0.2, SIGMA_DAYS).is_none());
        // 변동 0
    }
}
