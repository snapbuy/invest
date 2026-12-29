//! 평균회귀: 짧은 이동평균에서 갑자기 멀어지면 되돌아온다고 보고 반대로 사고판다

use super::*;

const PARAMS: &[Param] = &[
    Param::days("ma", "이동평균 일수", 5, 3, 60),
    Param::num("down", "평균보다 이만큼 낮으면 매수 %", 3.0, 0.5, 50.0),
    Param::num("up", "평균보다 이만큼 높으면 매도 %", 3.0, 0.5, 50.0),
];

pub const STRATEGY: Strategy = Strategy {
    id: "revert",
    name: "평균회귀",
    kind: "역추세",
    buy: "종가가 이동평균보다 기준만큼 낮음",
    sell: "종가가 이동평균보다 기준만큼 높음",
    params: PARAMS,
    risk: Risk::stop(5.0),
    need: |p| p.days("ma"),
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let ma = p.days("ma");
    let gap = pct(close_at(cs, 0), mean(cs, ma));
    verdict(gap <= -p.get("down"), gap >= p.get("up"), format!("{ma}일 평균 대비 {gap:+.1}%"))
}
