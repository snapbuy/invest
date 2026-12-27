//! 당일 실현손익: 매도 체결별 줄을 종목별로 합치기 (계산만)

use serde_json::Value;

use crate::api::{kr_code, num, text};

/// 당일 실현손익 한 종목 (같은 종목의 매도 체결을 합친 것)
#[derive(Debug, PartialEq)]
pub struct Realized {
    pub code: String,
    pub name: String,
    pub qty: f64,
    pub pl: f64,
    /// 판 수량의 매입금액 (매입가를 모르면 None)
    pub cost: Option<f64>,
}

/// 매입금액 대비 손익률 %
pub fn rate(pl: f64, cost: Option<f64>) -> Option<f64> {
    cost.filter(|c| *c > 0.0).map(|c| pl / c * 100.0)
}

/// 매도 체결별 줄을 종목별로 합친다. 손익을 읽을 수 없는 줄이 있으면 틀린 합계 대신 None
pub fn by_symbol(rows: &Value, qty_key: &str, pl_key: &str) -> Option<Vec<Realized>> {
    let mut out: Vec<Realized> = Vec::new();
    for r in rows.as_array().into_iter().flatten() {
        let (qty, pl) = (num(&r[qty_key])?.abs(), num(&r[pl_key])?);
        let cost = num(&r["buy_uv"]).or_else(|| num(&r["avg_buy_uv"])).map(|p| p.abs() * qty);
        let code = kr_code(text(r, "stk_cd"));
        match out.iter_mut().find(|x| x.code == code) {
            Some(x) => {
                x.qty += qty;
                x.pl += pl;
                x.cost = x.cost.zip(cost).map(|(a, b)| a + b);
            }
            None => {
                let name = text(r, "stk_nm").to_string();
                out.push(Realized { code: code.to_string(), name, qty, pl, cost });
            }
        }
    }
    Some(out)
}
