//! 추세 필터: 이동평균 위에서 오르면 사고, 아래에서 내리면 판다

use super::*;

const PARAMS: &[Param] = &[Param::days("ma", "추세를 보는 이동평균 일수", 60, 5, 250)];

pub const STRATEGY: Strategy = Strategy {
    id: "trend",
    name: "추세 필터",
    kind: "추세",
    buy: "종가가 이동평균 위이고 전날보다 오름",
    sell: "종가가 이동평균 아래이고 전날보다 내림",
    params: PARAMS,
    risk: Risk::stop_take(5.0, 10.0),
    need: |p| p.days("ma"),
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let ma = p.days("ma");
    let (gap, day) = (pct(close_at(cs, 0), mean(cs, ma)), change(cs));
    verdict(gap > 0.0 && day > 0.0, gap < 0.0 && day < 0.0, format!("{ma}일선 대비 {gap:+.1}%, 전일 대비 {day:+.1}%"))
}
