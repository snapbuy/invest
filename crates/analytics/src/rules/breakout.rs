//! 돌파와 돌파 실패: 전고점을 넘으면 사고, 넘은 뒤 며칠 안에 밀리면 판다
//!
//! 한투 `strategy_builder`에는 매도(돌파 실패)만 있어, 매수는 같은 저장소 `backtester`의 전고점 돌파를 쓴다.

use super::*;

const PARAMS: &[Param] = &[
    Param::days("days", "전고점을 찾는 거래일", 20, 5, 120),
    Param::days("within", "돌파 뒤 지켜보는 거래일", 3, 1, 10),
    Param::num("fail", "돌파 뒤 고점에서 이만큼 내리면 실패 %", 3.0, 0.5, 30.0),
];

pub const STRATEGY: Strategy = Strategy {
    id: "breakout",
    name: "돌파와 돌파 실패",
    kind: "돌파",
    buy: "종가가 전고점을 넘음",
    sell: "전고점을 넘은 뒤 며칠 안에 고점에서 기준만큼 내림",
    params: PARAMS,
    risk: Risk::stop(3.0),
    need: |p| p.days("days") + p.days("within"),
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let (days, within) = (p.days("days"), p.days("within"));
    let close = close_at(cs, 0);
    let gap = pct(close, highest(&cs[..cs.len() - 1], days));
    // 며칠 전 전고점을 최근 며칠 사이에 넘었는지
    let old = highest(&cs[..cs.len() - within], days);
    let recent = highest(cs, within);
    let drop = pct(close, recent);
    let failed = recent > old && drop <= -p.get("fail");
    let why = if failed {
        format!("돌파 뒤 고점에서 {drop:.1}%")
    } else {
        format!("{days}일 전고점 대비 {gap:+.1}%")
    };
    verdict(gap > 0.0, failed, why)
}
