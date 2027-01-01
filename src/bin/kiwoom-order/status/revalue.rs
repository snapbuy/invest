//! 새 현재가로 보유종목의 평가금액·손익·수익률과 합계를 다시 계산 (계산만)
//!
//! 키움 손익은 수수료·세금을 뺀 값이라, REST로 받은 줄에서 비용을 거꾸로 구해 새 가격에 맞춰 옮긴다.
//! 늘 REST로 받은 값에서 시작하므로 오차가 쌓이지 않고, 다음 REST 조회 때 키움 값으로 돌아온다.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::{fraction, screen::Market};
use crate::api::{kr_code, num, text};

/// 키움처럼 수익률의 소수 셋째 자리부터 버린다
pub fn percent(pl: f64, buy: f64) -> String {
    let r = pl / buy * 1e4;
    format!("{:.2}", (r + r.signum() * 1e-6).trunc() / 100.0)
}

/// 한 종목의 새 (평가금액, 손익, 매입금액). 줄의 숫자가 서로 맞지 않으면(신용·대주 등) None: REST 값을 그대로 둔다
fn row(r: &Value, m: &Market, price: f64) -> Option<(f64, f64, f64)> {
    let [qty, avg, cur, eval, pl, _] = m.cols.map(|k| num(&r[k]));
    let (qty, cur, eval, pl) = (qty?, cur?.abs(), eval?, pl?);
    let buy = num(&r[m.buy]).or_else(|| Some(avg?.abs() * qty)).filter(|b| *b > 0.0)?;
    if r["typed"] == true {
        // 직접 입력한 소수점 잔고는 비용을 우리가 계산한 것이라 거꾸로 구하지 않는다
        let new = qty * price;
        return Some((new, new - buy - fraction::cost(m.usd, buy, new), buy));
    }
    let cost = eval - buy - pl;
    if eval <= 0.0 || (qty * cur - eval).abs() > eval * 0.001 + 1.0 || cost < -1.0 || cost > (buy + eval) * 0.02 {
        return None;
    }
    let new = qty * price;
    // 국내는 팔 때 드는 비용이 따로 온다. 미국은 합계만 있어 매입·평가금액에 같은 비율로 붙는다고 본다
    let cost = match num(&r["sell_cmsn"]).zip(num(&r["tax"])) {
        Some((fee, tax)) => cost + (fee + tax) * (new / eval - 1.0),
        None => cost * (buy + new) / (buy + eval),
    };
    Some((new, new - buy - cost, buy))
}

pub fn revalue(v: &Value, m: &Market, prices: &HashMap<String, f64>) -> Value {
    let mut out = v.clone();
    let digits = if m.usd { 4 } else { 0 };
    let money = |x: f64| json!(format!("{x:.digits$}"));
    let [_, _, cur_key, eval_key, pl_key, rate_key] = m.cols;
    let (mut d_eval, mut d_pl) = (0.0, 0.0);
    for r in out.get_mut(m.rows).and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(&price) = prices.get(kr_code(text(r, "stk_cd"))) else { continue };
        let Some((eval, pl, buy)) = row(r, m, price) else { continue };
        d_eval += eval - num(&r[eval_key]).unwrap_or(0.0);
        d_pl += pl - num(&r[pl_key]).unwrap_or(0.0);
        r[cur_key] = json!(price.to_string());
        r[eval_key] = money(eval);
        r[pl_key] = money(pl);
        r[rate_key] = json!(percent(pl, buy));
    }
    let [buy, eval, pl, _] = m.totals.map(|k| num(&v[k]));
    if let (Some(buy), Some(eval), Some(pl), true) = (buy, eval, pl, d_eval != 0.0) {
        out[m.totals[1]] = money(eval + d_eval);
        out[m.totals[2]] = money(pl + d_pl);
        if buy > 0.0 {
            out[m.totals[3]] = json!(percent(pl + d_pl, buy));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::screen::{KR, US};
    use super::*;

    /// 키움 REST API 문서의 응답 예시 값 (손익·수익률이 이 계산식과 맞는지 함께 확인)
    fn kr() -> Value {
        json!({"tot_pur_amt": "000000000373500", "tot_evlt_amt": "000000000177000", "tot_evlt_pl": "-00000000196888",
            "tot_prft_rt": "-52.71", "acnt_evlt_remn_indv_tot": [{"stk_cd": "A005930", "rmnd_qty": "000000000000003",
            "pur_pric": "000000000124500", "cur_prc": "000000059000", "pur_amt": "000000000373500",
            "evlt_amt": "000000000177000", "sell_cmsn": "000000000000020", "tax": "000000000000318",
            "evltv_prft": "-00000000196888", "prft_rt": "-52.71"}]})
    }

    fn us() -> Value {
        json!({"tot_prch_amt": "111453.3212", "tot_evlt_amt": "108719.8000", "tot_pl_amt": "-3283.9512",
            "tot_pl_rt": "-2.94", "result_list": [{"stk_cd": "AAPL", "poss_qty": "000000000395",
            "frgn_stk_book_uv": "282.1603", "now_pric": "275.2400", "evlt_amt": "108719.8000",
            "frgn_stk_book_amt": "111453.3212", "pl_amt": "-3283.9512", "pl_rt": "-2.94"}]})
    }

    fn at(code: &str, p: f64) -> HashMap<String, f64> {
        HashMap::from([(code.to_string(), p)])
    }

    #[test]
    fn same_price_gives_the_brokers_own_numbers() {
        let v = revalue(&kr(), &KR, &at("005930", 59000.0));
        let r = &v["acnt_evlt_remn_indv_tot"][0];
        assert_eq!((num(&r["evltv_prft"]), text(r, "prft_rt")), (Some(-196888.0), "-52.71"));
        let v = revalue(&us(), &US, &at("AAPL", 275.24));
        let r = &v["result_list"][0];
        assert_eq!((num(&r["pl_amt"]), text(r, "pl_rt")), (Some(-3283.9512), "-2.94"));
    }

    #[test]
    fn new_price_moves_row_and_totals_net_of_costs() {
        let v = revalue(&kr(), &KR, &at("005930", 118000.0));
        let r = &v["acnt_evlt_remn_indv_tot"][0];
        // 354,000 - 373,500 - 매입수수료 50 - (매도수수료 20 + 세금 318) × 2
        assert_eq!((num(&r["evlt_amt"]), num(&r["evltv_prft"])), (Some(354000.0), Some(-20226.0)));
        assert_eq!(text(r, "prft_rt"), "-5.41");
        assert_eq!((num(&v["tot_evlt_amt"]), num(&v["tot_evlt_pl"])), (Some(354000.0), Some(-20226.0)));
        assert_eq!(text(&v, "tot_prft_rt"), "-5.41");
        let v = revalue(&us(), &US, &at("AAPL", 300.0));
        assert_eq!(num(&v["tot_evlt_amt"]), Some(118500.0));
        // 비용률은 문서 예시에서 매입·평가금액의 0.25%씩
        let want = 118500.0 - 111453.3212 - 0.0025 * (118500.0 + 111453.3212);
        assert!((num(&v["tot_pl_amt"]).unwrap() - want).abs() < 0.1, "{v}");
    }

    #[test]
    fn rows_that_do_not_add_up_keep_the_brokers_numbers() {
        // 대주(공매도)처럼 가격이 오르면 손해인 줄, 빈 값, 시세가 없는 종목
        let mut short = kr();
        short["acnt_evlt_remn_indv_tot"][0]["evltv_prft"] = json!("196000");
        let mut blank = kr();
        blank["acnt_evlt_remn_indv_tot"][0]["evltv_prft"] = json!("");
        for v in [short, blank] {
            assert_eq!(revalue(&v, &KR, &at("005930", 60000.0)), v);
        }
        assert_eq!(revalue(&kr(), &KR, &at("000660", 1.0)), kr());
        assert_eq!(revalue(&json!({}), &KR, &at("005930", 1.0)), json!({}));
    }
}
