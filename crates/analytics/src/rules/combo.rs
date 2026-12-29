//! 조합: 긴 추세가 위일 때만 전고점 돌파를 사고, 추세가 꺾이면 판다
//!
//! 한투 예제의 추세 필터(`trend`)로 거르고 돌파(`breakout`)로 들어간다. 짧은 손절·익절은 쓰지 않는다.

use super::*;

const PARAMS: &[Param] = &[
    Param::days("ma", "추세를 보는 이동평균 일수", 120, 20, 250),
    Param::days("days", "전고점을 찾는 거래일", 20, 5, 120),
    Param::num("band", "이동평균보다 이만큼 낮아져야 매도 %", 3.0, 0.0, 30.0),
];

pub const STRATEGY: Strategy = Strategy {
    id: "combo",
    name: "추세와 돌파 조합",
    kind: "추세",
    buy: "종가가 긴 이동평균 위에서 전고점을 넘음",
    sell: "종가가 긴 이동평균보다 기준만큼 낮아짐",
    params: PARAMS,
    risk: Risk::NONE,
    need: |p| p.days("ma").max(p.days("days") + 1),
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let (ma, days) = (p.days("ma"), p.days("days"));
    let gap = pct(close_at(cs, 0), mean(cs, ma));
    let top = pct(close_at(cs, 0), highest(&cs[..cs.len() - 1], days));
    verdict(
        gap > 0.0 && top > 0.0,
        gap < -p.get("band"),
        format!("{ma}일선 대비 {gap:+.1}%, {days}일 전고점 대비 {top:+.1}%"),
    )
}
