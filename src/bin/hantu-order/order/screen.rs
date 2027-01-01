//! 매수·매도·취소 확인 화면 (출력만)

use serde_json::Value;
use tossinvest_core::order_safety::{warnings, PreCheck};
use tossinvest_core::value::num;
use tossinvest_tui::book_box::fmt_qty;

use super::args::{Req, Side};
use crate::{status::side_name, text, won};

/// 확인 화면에 보일 주문
pub struct Shown<'a> {
    /// 조회 실패면 None
    pub name: Option<&'a str>,
    /// "시장가" 또는 "지정가 ₩70,000"
    pub how: &'a str,
    pub qty: u64,
    pub last: Option<f64>,
    /// 매수: 주문가능 금액, 매도: 매도가능 수량 (조회 실패면 None)
    pub available: Option<f64>,
}

fn limit(r: &Req) -> Option<f64> {
    r.price.as_deref().and_then(|p| p.parse().ok())
}

/// 주문 방법 한마디 (확인 화면과 주문 기록에 같이 쓴다)
pub fn how(r: &Req) -> String {
    limit(r).map_or("시장가".into(), |p| format!("지정가 {}", won(Some(p))))
}

pub fn print_order(r: &Req, o: &Shown) {
    let Shown { name, how, qty, last, available } = *o;
    let limit = limit(r);
    let est = limit.or(last).map(|p| p * qty as f64);

    let (c, ko, rst) = (r.side.color(), r.side.ko(), "\x1b[0m");
    println!("\n{c}━━━━━━━━ 한국투자증권 실계좌 {ko} 주문 확인 ━━━━━━━━{rst}");
    println!("  종목      {} {} ({})", r.symbol, name.unwrap_or("-"), r.exchange);
    println!("  주문      {c}{ko}{rst} {how} × {}주", fmt_qty(qty as f64));
    println!("  현재가    {}", won(last));
    println!("  예상금액  {}{}", won(est), if limit.is_none() { " (시장가라 달라질 수 있음)" } else { "" });
    match r.side {
        Side::Buy => println!("  주문가능  {}", won(available)),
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
    let unnamed = name.is_none().then(|| "종목 이름을 조회하지 못했습니다. 종목코드를 다시 확인하세요".to_string());
    for w in unnamed.into_iter().chain(warnings(&check)) {
        println!("  \x1b[33m주의: {w}{rst}");
    }
}

/// `o`는 미체결 조회의 한 줄
pub fn print_cancel(o: &Value) {
    println!("\n━━━━━━━━ 한국투자증권 실계좌 주문 취소 확인 ━━━━━━━━");
    println!("  주문번호  {}", text(o, "odno"));
    println!("  종목      {} {}", text(o, "pdno"), text(o, "prdt_name"));
    let price = match num(&o["ord_unpr"]) {
        Some(0.0) => "시장가".into(),
        p => won(p),
    };
    println!("  주문      {} {price}", side_name(o));
    println!("  취소수량  남은 {}주 전부", num(&o["psbl_qty"]).map_or("-".into(), fmt_qty));
}
