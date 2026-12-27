//! 매수·매도·취소 확인 화면 (출력만)

use serde_json::Value;
use tossinvest_core::order_safety::{warnings, PreCheck};
use tossinvest_tui::book_box::fmt_qty;

use super::args::{Req, Side};
use crate::api::{kr_code, money, num, text};

/// 확인 화면에 보일 주문
pub struct Shown<'a> {
    pub symbol: &'a str,
    pub name: &'a str,
    /// 미국 거래소 (국내면 None)
    pub us_exchange: Option<&'a str>,
    /// "시장가" 또는 "지정가 ₩70,000"
    pub how: &'a str,
    pub qty: u64,
    pub last: Option<f64>,
    /// 매수: 주문가능 금액, 매도: 매도가능 수량 (조회 실패면 None)
    pub available: Option<f64>,
}

fn limit(r: &Req) -> Option<f64> {
    r.price.as_deref().and_then(|p| p.parse::<f64>().ok())
}

/// 주문 방법 한마디 (확인 화면과 주문 기록에 같이 쓴다)
pub fn how(r: &Req, usd: bool) -> String {
    limit(r).map_or("시장가".into(), |p| format!("지정가 {}", money_exact(r.price.as_deref(), p, usd)))
}

pub fn print_order(r: &Req, o: &Shown) {
    let Shown { symbol, how, qty, last, available, .. } = *o;
    let (limit, usd) = (limit(r), o.us_exchange.is_some());
    let est = limit.or(last).map(|p| p * qty as f64);

    let (c, ko, rst) = (r.side.color(), r.side.ko(), "\x1b[0m");
    println!("\n{c}━━━━━━━━ 키움 실계좌 {ko} 주문 확인 ━━━━━━━━{rst}");
    println!("  종목      {symbol} {} ({})", o.name, o.us_exchange.unwrap_or(&r.exchange));
    println!("  주문      {c}{ko}{rst} {how} × {}주", fmt_qty(qty as f64));
    println!("  현재가    {}", money(last, usd));
    println!("  예상금액  {}{}", money(est, usd), if limit.is_none() { " (시장가라 달라질 수 있음)" } else { "" });
    match r.side {
        Side::Buy => println!("  주문가능  {}", money(available, usd)),
        Side::Sell => println!("  매도가능  {}", available.map_or("-".into(), |h| format!("{}주", fmt_qty(h)))),
    }
    let check = PreCheck {
        action: r.side.action(),
        limit,
        last,
        est,
        cash: available,
        qty: Some(qty as f64),
        sellable: available,
    };
    for w in warnings(&check) {
        println!("  \x1b[33m주의: {w}{rst}");
    }
}

/// `o`는 미체결 조회의 한 줄
pub fn print_cancel(o: &Value, is_us: bool) {
    let (name, side, price, left) = if is_us {
        ("frgn_stk_nm", "slby_tp_nm", "ord_uv", "ord_remnq")
    } else {
        ("stk_nm", "io_tp_nm", "ord_pric", "oso_qty")
    };
    println!("\n━━━━━━━━ 키움 실계좌 주문 취소 확인 ━━━━━━━━");
    println!("  주문번호  {}", text(o, "ord_no"));
    println!("  종목      {} {}", kr_code(text(o, "stk_cd")), text(o, name));
    let price = num(&o[price]).filter(|p| *p != 0.0).map_or("시장가".into(), |p| money(Some(p.abs()), is_us));
    println!("  주문      {} {price}", text(o, side).trim_start_matches(['+', '-']));
    println!("  취소수량  남은 {}주 전부", num(&o[left]).map_or("-".into(), fmt_qty));
}

/// 확인 화면의 지정가: 반올림하지 않고 입력한 자릿수 그대로 (미국 1달러 미만은 소수 넷째 자리까지 씀)
fn money_exact(input: Option<&str>, p: f64, usd: bool) -> String {
    match input {
        Some(s) if usd => format!("${s}"),
        _ => money(Some(p), usd),
    }
}
