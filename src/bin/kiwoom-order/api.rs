//! 키움 미체결·주문 내역·실현손익 조회와 금액 표기. 예수금·잔고 조회와 값 해석은 `tossinvest_brokers::kiwoom_account`

use anyhow::Result;
use serde_json::{json, Value};
use tossinvest_brokers::kiwoom::TokenManager;
pub use tossinvest_brokers::kiwoom_account::{
    holding_rows, kr_cash, kr_code, kr_holdings, no_rows_as_empty, num, query, rows, text, us_cash, us_holdings,
    KR_ACNT, US_ACNT,
};
use tossinvest_core::date::kst_ymd;
use tossinvest_tui::book_box::fmt_num;

pub async fn kr_open(t: &TokenManager) -> Result<Value> {
    let body = json!({"all_stk_tp": "0", "trde_tp": "0", "stk_cd": "", "stex_tp": "0"});
    query(t, "ka10075", KR_ACNT, body, "oso").await
}

pub async fn us_open(t: &TokenManager) -> Result<Value> {
    let body = json!({"ord_dt": "", "slby_tp": "0", "stex_tp": "", "stk_cd": ""});
    no_rows_as_empty(query(t, "ust21050", US_ACNT, body, "result_list").await)
}

/// 국내 하루치 주문·체결 내역 (취소·거부 포함). `side`: 0 전체, 1 매도, 2 매수. `date`가 비면 오늘
pub async fn kr_orders(t: &TokenManager, date: &str, side: &str, symbol: &str) -> Result<Value> {
    let body = json!({"ord_dt": date, "qry_tp": "1", "stk_bond_tp": "1", "sell_tp": side, "stk_cd": symbol,
        "fr_ord_no": "", "dmst_stex_tp": "%"});
    query(t, "kt00007", KR_ACNT, body, "acnt_ord_cntr_prps_dtl").await
}

/// 미국 당일 주문·체결 내역
pub async fn us_orders(t: &TokenManager, side: &str, exchange: &str, symbol: &str) -> Result<Value> {
    let body = json!({"slby_tp": side, "stex_tp": exchange, "stk_cd": symbol});
    no_rows_as_empty(query(t, "ust21510", US_ACNT, body, "result_list").await)
}

/// 국내 당일 실현손익 합계 (수수료·세금 뺀 값)
pub async fn kr_realized(t: &TokenManager) -> Result<Value> {
    let today = kst_ymd(0);
    query(t, "ka10074", KR_ACNT, json!({"strt_dt": today, "end_dt": today}), "dt_rlzt_pl").await
}

/// 국내 당일 실현손익 매도 체결별 (전 종목)
pub async fn kr_realized_rows(t: &TokenManager) -> Result<Value> {
    query(t, "ka10072", KR_ACNT, json!({"stk_cd": "", "strt_dt": kst_ymd(0)}), "dt_stk_div_rlzt_pl").await
}

/// 미국 당일 실현손익 (달러, 합계와 체결별)
pub async fn us_realized(t: &TokenManager) -> Result<Value> {
    let body = json!({"stex_tp": "", "stk_cd": "", "fc_krw_tp": "0"});
    no_rows_as_empty(query(t, "ust21630", US_ACNT, body, "result_list").await)
}

pub fn money(v: Option<f64>, usd: bool) -> String {
    let Some(v) = v else { return "-".into() };
    let body = fmt_num(v.abs(), if usd { 2 } else { 0 });
    let sign = if v < 0.0 && body.bytes().any(|b| (b'1'..=b'9').contains(&b)) { "-" } else { "" };
    format!("{sign}{}{body}", if usd { "$" } else { "₩" })
}
