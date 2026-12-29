//! 연속 상승·하락: 며칠 연속 오르면 사고, 며칠 연속 내리면 판다

use super::*;

const PARAMS: &[Param] =
    &[Param::days("up", "매수할 연속 상승일", 5, 2, 15), Param::days("down", "매도할 연속 하락일", 5, 2, 15)];

pub const STRATEGY: Strategy = Strategy {
    id: "streak",
    name: "연속 상승·하락",
    kind: "추세",
    buy: "종가가 정한 날수만큼 연속으로 오름",
    sell: "종가가 정한 날수만큼 연속으로 내림",
    params: PARAMS,
    risk: Risk::stop(5.0),
    need: |p| p.days("up").max(p.days("down")) + 1,
    judge,
};

fn judge(cs: &[Candle], p: &Params) -> Verdict {
    // 정한 날수까지만 센다. 그보다 길게 이어졌는지는 신호에 영향이 없다
    let run = |days: usize, ok: fn(f64, f64) -> bool| {
        tail(cs, days + 1).windows(2).rev().take_while(|w| ok(w[1].c, w[0].c)).count()
    };
    let (up_max, down_max) = (p.days("up"), p.days("down"));
    let (up, down) = (run(up_max, |a, b| a > b), run(down_max, |a, b| a < b));
    let more = |n, max| if n == max { " 이상" } else { "" };
    let why = match (up, down) {
        (0, 0) => "전날과 같음".to_string(),
        (0, n) => format!("{n}일{} 연속 하락", more(n, down_max)),
        (n, _) => format!("{n}일{} 연속 상승", more(n, up_max)),
    };
    verdict(up == up_max, down == down_max, why)
}
