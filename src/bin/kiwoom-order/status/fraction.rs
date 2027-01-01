//! 직접 입력한 소수점 잔고를 키움 잔고 응답과 같은 모양으로 바꾼다. 그래서 화면·실시간 재평가·종목 등록 코드를 그대로 쓴다.
//! 손익은 지금 모두 판다고 보고 살 때와 팔 때의 비용([`cost`])을 뺀 추정값이다

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tossinvest_brokers::kiwoom::TokenManager;
use tossinvest_brokers::kiwoom_fraction::{load, path, priced, Fraction};

use super::{
    revalue::percent,
    screen::{Market, KR, US},
};
use crate::frac::Side;

// 키움 소수점 거래 비용 (2027-01-01 확인). 바뀌면 여기와 docs/kiwoom-order.md의 frac 절을 함께 고친다
/// 국내 수수료: 온라인 일반 주식과 같음 (언론 보도)
const KR_FEE: f64 = 0.015 / 100.0;
/// 국내 매도 세금: 코스피 거래세 0.05% + 농어촌특별세 0.15%, 코스닥 거래세 0.20%. 소수점도 일반 주식과 같다
const KR_TAX: f64 = 0.20 / 100.0;
/// 미국 수수료와 주문당 최소 수수료(달러): 키움 '해외주식 소수점매매 유의사항' (download.kiwoom.com/web/treaty58.pdf)
const US_FEE: f64 = 0.1 / 100.0;
const US_MIN_FEE: f64 = 0.01;
/// 미국 매도 때 SEC 수수료: 100만 달러당 20.60달러 (SEC Fee Rate Advisory 2026-2)
const US_SEC: f64 = 20.60 / 1e6;

/// `buy`에 사서 `eval`에 모두 팔 때 드는 수수료와 세금. 미국 양도소득세는 넣지 않는다.
/// 여러 번 나눠 샀어도 최소 수수료는 한 번만 친다 (주문 횟수를 모른다)
pub fn cost(usd: bool, buy: f64, eval: f64) -> f64 {
    if usd {
        (buy * US_FEE).max(US_MIN_FEE) + (eval * US_FEE).max(US_MIN_FEE) + eval * US_SEC
    } else {
        (buy + eval) * KR_FEE + eval * KR_TAX
    }
}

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
    let (mut buy_sum, mut eval_sum, mut pl_sum) = (0.0, Some(0.0), 0.0);
    let mut rows = Vec::new();
    for (f, last) in list {
        let buy = f.qty * f.avg;
        buy_sum += buy;
        let [qty, avg, cur, eval, pl, rate] = m.cols;
        let mut r = json!({"typed": true, "stk_cd": f.symbol, "stex_tp": f.exchange, "date": f.date});
        r[m.name] = json!(f.name);
        r[qty] = json!(f.qty.to_string());
        r[avg] = json!(f.avg.to_string());
        r[m.buy] = money(buy);
        match last {
            Ok(p) => {
                let e = f.qty * p;
                let net = e - buy - cost(m.usd, buy, e);
                eval_sum = eval_sum.map(|s| s + e);
                pl_sum += net;
                r[cur] = json!(p.to_string());
                r[eval] = money(e);
                r[pl] = money(net);
                r[rate] = json!(percent(net, buy));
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
        out[m.totals[2]] = money(pl_sum);
        out[m.totals[3]] = json!(percent(pl_sum, buy_sum));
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
        // 살 때 0.04 + 팔 때 0.05 + SEC 0.00103
        assert_eq!(got(&v), [40.0, 50.0, 9.909, 24.77]);
        let v = revalue(&v, &US, &HashMap::from([("NVDA".to_string(), 120.0)]));
        // 살 때 0.04 + 팔 때 0.03 + SEC 0.0006
        assert_eq!(got(&v), [40.0, 30.0, -10.0706, -25.17]);
        assert_eq!(num(&v["result_list"][0]["pl_rt"]), Some(-25.17));
    }

    #[test]
    fn costs_follow_each_market() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} {b}");
        // 수수료 30원 + 세금 200원
        near(cost(false, 100_000.0, 100_000.0), 230.0);
        near(cost(true, 100.0, 100.0), 0.2 + 0.00206);
        // 10달러가 안 되면 최소 수수료 0.01달러씩
        near(cost(true, 0.5, 0.4), 0.02 + 0.4 * US_SEC);
        // 아주 작은 금액은 비용 비율이 커도 실시간 시세를 따라간다
        let small = Fraction { qty: 0.001, ..nvda() };
        let v = as_holdings(&[(small, Ok(200.0))], &US);
        let v = revalue(&v, &US, &HashMap::from([("NVDA".to_string(), 400.0)]));
        assert_eq!(US.totals.map(|k| num(&v[k])), [Some(0.16), Some(0.4), Some(0.22), Some(137.49)]);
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
