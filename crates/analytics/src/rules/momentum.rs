//! 모멘텀: 많이 오른 종목을 사고, 많이 내린 종목을 판다

use super::*;

const PARAMS: &[Param] = &[
    Param::days("days", "수익률을 재는 거래일", 60, 5, 252),
    Param::num("up", "매수 기준 수익률 %", 30.0, 0.0, 300.0),
    Param::num("down", "매도 기준 하락률 %", 20.0, 0.0, 90.0),
];

pub const STRATEGY: Strategy = Strategy {
    id: "momentum",
    name: "모멘텀",
    kind: "추세",
    buy: "최근 수익률이 매수 기준 이상",
    sell: "최근 하락률이 매도 기준 이상",
    params: PARAMS,
    risk: Risk::stop(10.0),
    need: |p| p.days("days") + 1,
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let days = p.days("days");
    let r = pct(close_at(cs, 0), close_at(cs, days));
    // 기준이 둘 다 0이고 수익률도 0이면 매수로 본다
    let buy = r >= p.get("up");
    verdict(buy, !buy && r <= -p.get("down"), format!("{days}일 수익률 {r:+.1}%"))
}
