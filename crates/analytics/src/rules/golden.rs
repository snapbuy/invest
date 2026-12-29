//! 골든크로스: 단기 이동평균이 장기 이동평균을 뚫을 때 사고판다

use super::*;

const PARAMS: &[Param] =
    &[Param::days("short", "단기 이동평균 일수", 5, 2, 60), Param::days("long", "장기 이동평균 일수", 20, 5, 250)];

pub const STRATEGY: Strategy = Strategy {
    id: "golden",
    name: "골든크로스",
    kind: "추세",
    buy: "단기 이동평균이 장기 이동평균을 위로 뚫은 날",
    sell: "단기 이동평균이 장기 이동평균을 아래로 뚫은 날",
    params: PARAMS,
    risk: Risk::stop_take(5.0, 10.0),
    need: |p| p.days("short").max(p.days("long")) + 1,
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    let (a, b) = (p.days("short"), p.days("long"));
    let (short, long) = (a.min(b), a.max(b)); // 거꾸로 적어도 짧은 쪽이 단기
    let gap = |cs: &[Candle]| pct(mean(cs, short), mean(cs, long));
    let (now, prev) = (gap(cs), gap(&cs[..cs.len() - 1]));
    let side = if now > 0.0 { "위" } else { "아래" };
    verdict(prev <= 0.0 && now > 0.0, prev >= 0.0 && now < 0.0, format!("{short}일선이 {long}일선 {side} ({now:+.1}%)"))
}
