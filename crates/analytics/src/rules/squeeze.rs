//! 변동성 확장: 잠잠하던 종목이 하루에 크게 오르면 산다
//!
//! 한투 예제는 크게 오른 당일까지 넣어 변동성을 재므로, 오른 날 변동성도 함께 커져 "잠잠하다"는 조건과 부딪힌다.
//! 여기서는 전날까지의 변동성으로 판단한다. 매도는 `backtester`를 따라 내린 날 판다.

use super::*;

const PARAMS: &[Param] = &[
    Param::days("days", "변동성을 재고 비교하는 거래일", 10, 5, 60),
    Param::num("jump", "매수할 하루 상승률 %", 3.0, 0.5, 30.0),
    Param::num("margin", "최저 변동성보다 이만큼까지 높아도 잠잠한 것으로 봄 %", 10.0, 0.0, 200.0),
];

pub const STRATEGY: Strategy = Strategy {
    id: "squeeze",
    name: "변동성 확장",
    kind: "돌파",
    buy: "전날까지 변동성이 최근 최저 수준인데 하루에 크게 오름",
    sell: "전날보다 내림",
    params: PARAMS,
    risk: Risk::stop(5.0),
    need: |p| 2 * p.days("days") + 1,
    judge,
};

/// 마지막 n일 등락률의 표준편차(%)
fn vol(cs: &[Candle], n: usize) -> f64 {
    let r: Vec<f64> = tail(cs, n + 1).windows(2).map(|w| pct(w[1].c, w[0].c)).collect();
    let m = r.iter().sum::<f64>() / n as f64;
    (r.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt()
}

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let days = p.days("days");
    let past = &cs[..cs.len() - 1];
    let now = vol(past, days);
    let low = (0..days).map(|ago| vol(&past[..past.len() - ago], days)).fold(f64::MAX, f64::min);
    let day = change(cs);
    let quiet = now <= low * (1.0 + p.get("margin") / 100.0);
    let state = if quiet { "잠잠함" } else { "최저보다 높음" };
    verdict(quiet && day >= p.get("jump"), day < 0.0, format!("전일 대비 {day:+.1}%, 변동성 {now:.1}% ({state})"))
}
