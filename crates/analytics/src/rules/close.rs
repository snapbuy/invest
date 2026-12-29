//! 강한 종가: 하루 가격 범위의 위쪽에서 마감하면 사고, 아래쪽에서 마감하면 판다
//!
//! 한투 `strategy_builder`에는 매도가 없어 `backtester`의 기준(20% 미만)을 쓴다.

use super::*;

const PARAMS: &[Param] = &[
    Param::num("high", "매수할 종가 위치 % (저가 0, 고가 100)", 80.0, 50.0, 100.0),
    Param::num("low", "매도할 종가 위치 %", 20.0, 0.0, 49.0),
];

pub const STRATEGY: Strategy = Strategy {
    id: "close",
    name: "강한 종가",
    kind: "추세",
    buy: "종가가 그날 고가 가까이에서 끝남",
    sell: "종가가 그날 저가 가까이에서 끝남",
    params: PARAMS,
    risk: Risk::stop(5.0),
    need: |_| 1,
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let c = &cs[cs.len() - 1];
    if c.h <= c.l {
        return verdict(false, false, "하루 동안 가격이 움직이지 않음".into());
    }
    let at = (c.c - c.l) / (c.h - c.l) * 100.0;
    verdict(at >= p.get("high"), at < p.get("low"), format!("하루 범위의 {at:.0}% 위치에서 마감"))
}
