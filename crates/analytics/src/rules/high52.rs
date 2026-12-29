//! 52주 신고가: 지난 1년 최고가를 종가로 넘은 날 산다
//!
//! 한투 예제는 현재가 API가 주는 52주 최고가와 비교한다. 여기서는 일봉에서 오늘을 뺀 최고가를 구해 비교하므로
//! 과거 날짜에도 같은 규칙을 쓸 수 있다. 매도 신호는 없고 손절·익절로만 판다.

use super::*;

const PARAMS: &[Param] = &[Param::days("days", "최고가를 찾는 거래일", 252, 20, 252)];

pub const STRATEGY: Strategy = Strategy {
    id: "high52",
    name: "52주 신고가",
    kind: "돌파",
    buy: "종가가 전날까지의 최고가를 넘음",
    sell: "매도 신호 없음 (손절·익절로만 매도)",
    params: PARAMS,
    risk: Risk::stop_take(5.0, 15.0),
    need: |p| p.days("days") + 1,
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let days = p.days("days");
    let gap = pct(close_at(cs, 0), highest(&cs[..cs.len() - 1], days));
    verdict(gap > 0.0, false, format!("{days}일 최고가 대비 {gap:+.1}%"))
}
