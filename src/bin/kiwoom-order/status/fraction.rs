//! 직접 입력한 소수점 잔고를 키움 잔고 응답과 같은 모양으로 바꾼다. 그래서 화면·실시간 재평가·종목 등록 코드를 그대로 쓴다.
//! 손익은 (현재가 − 평균매입가) × 수량이고 수수료·세금은 빼지 않는다

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tossinvest_brokers::kiwoom::TokenManager;
use tossinvest_brokers::kiwoom_fraction::{load, path, priced, Fraction};

use super::{
    revalue::percent,
    screen::{Market, KR, US},
};
use crate::frac::Side;

/// (국내, 미국). 입력한 종목이 없으면 빈 목록. `side`가 있으면 그쪽만 조회한다
pub async fn fetch(t: &TokenManager, side: Option<Side>) -> (Result<Value>, Result<Value>) {
    match path().and_then(|p| load(&p)) {
        Ok(mut list) => {
            list.retain(|f| side.is_none_or(|s| s.has(f)));
            let (us, kr): (Vec<_>, Vec<_>) = priced(t, list).await.into_iter().partition(|(f, _)| f.usd());
            (Ok(as_holdings(&kr, &KR)), Ok(as_holdings(&us, &US)))
        }
        Err(e) => (Err(anyhow!("{e:#}")), Err(e)),
    }
}

pub fn as_holdings(list: &[(Fraction, Result<f64>)], m: &Market) -> Value {
    let digits = if m.usd { 4 } else { 0 };
    let money = |x: f64| json!(format!("{x:.digits$}"));
    let (mut buy_sum, mut eval_sum) = (0.0, Some(0.0));
    let mut rows = Vec::new();
    for (f, last) in list {
        let buy = f.qty * f.avg;
        buy_sum += buy;
        let [qty, avg, cur, eval, pl, rate] = m.cols;
        let mut r = json!({"stk_cd": f.symbol, "stex_tp": f.exchange, "date": f.date});
        r[m.name] = json!(f.name);
        r[qty] = json!(f.qty.to_string());
        r[avg] = json!(f.avg.to_string());
        r[m.buy] = money(buy);
        match last {
            Ok(p) => {
                let e = f.qty * p;
                eval_sum = eval_sum.map(|s| s + e);
                r[cur] = json!(p.to_string());
                r[eval] = money(e);
                r[pl] = money(e - buy);
                r[rate] = json!(percent(e - buy, buy));
            }
            // 모르는 값은 비워 두고 합계도 내지 않는다
            Err(e) => {
                eval_sum = None;
                r["error"] = json!(format!("{e:#}"));
            }
        }
        rows.push(r);
    }
    let mut out = json!({});
    out[m.totals[0]] = money(buy_sum);
    if let Some(e) = eval_sum.filter(|_| buy_sum > 0.0) {
        out[m.totals[1]] = money(e);
        out[m.totals[2]] = money(e - buy_sum);
        out[m.totals[3]] = json!(percent(e - buy_sum, buy_sum));
    }
    out[m.rows] = json!(rows);
    out
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashMap;

    use super::super::revalue::revalue;
    use super::*;
    use crate::api::num;

    pub fn nvda() -> Fraction {
        Fraction {
            symbol: "NVDA".into(),
            qty: 0.25,
            avg: 160.0,
            exchange: Some("ND".into()),
            date: "2026-12-28".into(),
            name: "엔비디아".into(),
        }
    }

    #[test]
    fn values_and_live_price_follow_the_input() {
        let v = as_holdings(&[(nvda(), Ok(200.0))], &US);
        let got = |v: &Value| US.totals.map(|k| num(&v[k]).unwrap());
        assert_eq!(got(&v), [40.0, 50.0, 10.0, 25.0]);
        // 1달러가 안 되는 작은 금액도 실시간 시세로 다시 계산된다
        let v = revalue(&v, &US, &HashMap::from([("NVDA".to_string(), 120.0)]));
        assert_eq!(got(&v), [40.0, 30.0, -10.0, -25.0]);
        assert_eq!(num(&v["result_list"][0]["pl_rt"]), Some(-25.0));
    }

    #[test]
    fn unknown_price_leaves_totals_empty() {
        let mut tsla = nvda();
        tsla.symbol = "TSLA".into();
        let v = as_holdings(&[(nvda(), Ok(200.0)), (tsla, Err(anyhow!("시간 초과")))], &US);
        assert_eq!(US.totals.map(|k| num(&v[k])), [Some(80.0), None, None, None]);
        assert_eq!(v["result_list"][1]["error"], "시간 초과");
        assert!(as_holdings(&[], &KR)[KR.rows].as_array().unwrap().is_empty());
    }
}
