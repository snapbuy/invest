//! sdma 확인 화면 (출력만)

use tossinvest_core::order_safety::{warnings, Action, PreCheck};

use super::{
    account::Before,
    args::{BuyAs, SdmaReq},
};
use crate::{
    price::{fmt_price, take_profit_price},
    sigma::SigmaTp,
};

/// `what`은 매수 방법 설명, `est`는 예상금액
pub fn print_confirm(r: &SdmaReq, s: &SigmaTp, before: &Before, order: &BuyAs, what: &str, est: f64, account: i64) {
    let SdmaReq { symbol, kr, currency, expire, .. } = r;
    let (last, held_before) = (before.last, before.held);
    let est_tp = take_profit_price(last, s.rate(), *kr);

    println!("\n\x1b[35m━━━━━━━━━━ σ 익절 시장가 매수 확인 (sdma) ━━━━━━━━━━\x1b[0m");
    println!("  종목      {symbol}");
    println!("  1) 매수    \x1b[31m{what}\x1b[0m");
    println!("  2) 매도    체결되면 보유수량 전부를 평균단가 {} 매도 조건주문으로 자동 등록", s.label());
    println!("             정수 주식은 감시가 지정가 매도, 소수점 부분은 감시가 도달 시 시장가 매도");
    println!("  현재가    {} {currency} → 이 값에 체결되면 감시가 약 {est_tp} {currency}", fmt_price(last, *kr));
    println!("  예상금액  약 {est:.2} {currency} (시장가라 달라질 수 있음)");
    println!("  매수가능  {} {currency}", before.cash.as_deref().unwrap_or("-"));
    let check = PreCheck {
        action: Action::Buy,
        limit: None,
        last: Some(last),
        est: Some(est),
        cash: before.cash(),
        qty: None,
        sellable: None,
    };
    for w in warnings(&check) {
        println!("  \x1b[33m주의: {w}\x1b[0m");
    }
    if held_before > 0.0 {
        println!("  \x1b[33m주의: 이미 {held_before}주 보유 중입니다. 매도는 기존 보유분까지 합친 전량, 합친 평균단가 기준입니다\x1b[0m");
    }
    if matches!(order, BuyAs::Amount(..)) {
        println!("  \x1b[33m주의: 소수점(금액) 매수는 미국 정규장 중에만 됩니다. 소수점 조건주문은 거절될 수 있으며, 그때는 안내를 따라 직접 파세요\x1b[0m");
    }
    println!("  만료일    {expire} (매도 조건주문)");
    println!("  계좌      accountSeq {account}");
    println!("\x1b[35m━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\x1b[0m");
}
