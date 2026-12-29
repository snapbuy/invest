//! 이격도: 이동평균보다 많이 내려가면 사고, 많이 올라가면 판다

use super::*;

const PARAMS: &[Param] = &[
    Param::days("ma", "이동평균 일수", 20, 5, 250),
    Param::num("low", "매수 이격도 (이동평균과 같으면 100)", 90.0, 50.0, 99.9),
    Param::num("high", "매도 이격도", 110.0, 100.1, 200.0),
];

pub const STRATEGY: Strategy = Strategy {
    id: "disparity",
    name: "이격도",
    kind: "역추세",
    buy: "이격도가 매수 기준보다 낮음",
    sell: "이격도가 매도 기준보다 높음",
    params: PARAMS,
    risk: Risk::NONE,
    need: |p| p.days("ma"),
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let ma = p.days("ma");
    let d = close_at(cs, 0) / mean(cs, ma) * 100.0;
    verdict(d < p.get("low"), d > p.get("high"), format!("{ma}일 이격도 {d:.1}"))
}
