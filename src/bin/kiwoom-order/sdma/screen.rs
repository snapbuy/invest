//! sdma 확인 화면 (출력만)

use anyhow::Result;
use tossinvest_analytics::sigma::{SigmaTp, SDMA_BUFFER_PCT};
use tossinvest_brokers::kiwoom_rest::Quote;
use tossinvest_core::price::take_profit_price;
use tossinvest_tui::book_box::fmt_qty;

use super::{account::Held, args::SdmaReq};
use crate::api::money;

/// 호가 문자열에 통화 표시를 붙인다
pub fn unit(p: &str, usd: bool) -> String {
    if usd {
        format!("${p}")
    } else {
        money(p.parse().ok(), false)
    }
}

/// 확인 화면에 보일 주문
pub struct Shown<'a> {
    pub q: &'a Quote,
    pub s: &'a SigmaTp,
    /// 현재가
    pub last: f64,
    pub qty: u64,
    /// 매수 전 보유분
    pub before: Held,
    /// 미수 없이 살 수 있는 (금액, 수량)
    pub limit: &'a Result<(f64, u64)>,
}

pub fn print_confirm(r: &SdmaReq, o: &Shown) {
    let Shown { q, s, last, qty, before, limit } = *o;
    let us = q.us.as_ref().map(|(x, s)| (x.as_str(), s.as_str()));
    let usd = us.is_some();
    let symbol = us.map_or(r.symbol.as_str(), |(_, s)| s);
    let est = last * qty as f64;
    let est_tp = take_profit_price(last, s.rate(), !usd);

    println!("\n\x1b[35m━━━━━━ 키움 실계좌 σ 익절 시장가 매수 확인 (sdma) ━━━━━━\x1b[0m");
    println!("  종목      {symbol} {} ({})", q.name, us.map_or(r.exchange.as_str(), |(x, _)| x));
    let note = if r.qty.is_none() {
        format!(" (현금으로 살 수 있는 만큼, 여유 {SDMA_BUFFER_PCT}%+비용 남김)")
    } else {
        String::new()
    };
    println!("  1) 매수    \x1b[31m시장가 {}주\x1b[0m{note}", fmt_qty(qty as f64));
    println!("  2) 매도    체결되면 매도가능수량 전부를 평균단가 {} \x1b[34m지정가 매도\x1b[0m", s.label());
    println!("  현재가    {} → 이 값에 체결되면 매도가 약 {}", money(Some(last), usd), unit(&est_tp, usd));
    println!("  예상금액  {} (시장가라 달라질 수 있음)", money(Some(est), usd));
    println!("  주문가능  {} (미수 없이)", limit.as_ref().map_or("-".into(), |l| money(Some(l.0), usd)));
    let warn = |m: &str| println!("  \x1b[33m주의: {m}\x1b[0m");
    warn("매도 지정가는 오늘만 유효합니다. 오늘 안 팔리면 다음 거래일에 다시 내야 합니다 (키움 API에 조건주문이 없음)");
    if before.sellable > 0.0 {
        warn(&format!(
            "이미 {}주 보유 중입니다. 매도는 기존 보유분까지 합친 전량, 합친 평균단가 기준입니다",
            fmt_qty(before.sellable)
        ));
    }
    match limit {
        Ok((cash, _)) if est > *cash => warn("예상금액이 미수 없이 살 수 있는 금액보다 큽니다"),
        Err(_) => warn("주문가능금액을 조회하지 못했습니다"),
        _ => {}
    }
    if q.upper.is_some_and(|u| est_tp.parse::<f64>().is_ok_and(|p| p > u)) {
        warn("매도가가 오늘 상한가보다 높아 매도 주문이 거절될 수 있습니다");
    }
}
