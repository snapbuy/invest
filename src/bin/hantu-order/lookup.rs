//! `resolve` 전에 보여 줄 한국투자증권 주문 내역 조회 (읽기 전용). 비교와 표시는 [`tossinvest_core::order_lookup`]
//!
//! `TTTC0081R`로 주문한 날의 전체 주문(체결·취소·거부 포함)을 본다.

use anyhow::{bail, Result};
use serde_json::Value;
use tossinvest_brokers::kis::account::rows;
use tossinvest_core::date::ymd;
use tossinvest_core::order_lookup::{Candidate, Lookup};
use tossinvest_core::order_safety::{Action, Record};
use tossinvest_core::value::num;

use crate::{order::same_no, status::side_name, text, Broker};

const DAY: i64 = 86_400;
const KST: i64 = 9 * 3600;
/// `TTTC0081R`은 최근 3개월만 준다
const LIMIT: i64 = 85 * DAY;

pub async fn lookup(b: &mut Broker, r: &Record, now: i64) -> Result<Lookup> {
    let sent = r.at as i64;
    if r.account != Some(b.account.id()) {
        bail!("이 기록은 지금 설정한 KIS_ACCOUNT가 아닌 다른 계좌의 주문입니다. 그 계좌로 바꿔서 다시 조회하세요");
    }
    if now - sent > LIMIT {
        bail!("석 달 가까이 지난 주문이라 조회할 수 없습니다. 한국투자증권 앱에서 확인하세요");
    }
    // 취소는 원래 주문의 방향을 모르므로 전체에서 찾는다
    let side = match r.action {
        Action::Sell => "01",
        Action::Buy => "02",
        Action::Cancel => "00",
    };
    let date = ymd(sent + KST).replace('-', "");
    let v = b.kis.orders(&b.account, &date, side, &r.symbol).await?;
    let candidates = rows(&v, "output1")?.iter().filter(|o| wanted(o, r)).map(|o| candidate(o, r)).collect();
    Ok(Lookup { candidates, gaps: Vec::new() })
}

fn wanted(o: &Value, r: &Record) -> bool {
    if r.action == Action::Cancel {
        let orig = text(&r.body, "ORGN_ODNO");
        return !orig.is_empty() && (same_no(text(o, "odno"), orig) || same_no(text(o, "orgn_odno"), orig));
    }
    let code = text(o, "pdno");
    (code.is_empty() || code == r.symbol) && (side_name(o) == "-" || side_name(o) == r.action.ko())
}

/// 주문 시각 "130543" → 하루 중 초
fn time_of_day(o: &Value) -> Option<i64> {
    let t = text(o, "ord_tmd");
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    let (h, m, s) = (n(0, 2)?, n(2, 4)?, n(4, 6)?);
    (h < 24 && m < 60 && s < 60).then_some(h * 3600 + m * 60 + s)
}

fn candidate(o: &Value, r: &Record) -> Candidate {
    let at = time_of_day(o).map(|t| (r.at as i64 + KST).div_euclid(DAY) * DAY - KST + t);
    let equal = |a: &Value, b: &Value| num(a).zip(num(b)).map(|(a, b)| (a - b).abs() < 1e-9);
    let (qty, price) = (equal(&o["ord_qty"], &r.body["ORD_QTY"]), equal(&o["ord_unpr"], &r.body["ORD_UNPR"]));
    // 정정·취소 줄은 원주문번호가 있다. 새로 낸 주문이 아니다
    let amend = !text(o, "orgn_odno").trim_matches('0').is_empty();
    let same = match (qty, price) {
        _ if amend => Some(false),
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    };
    let f = |k: &str| num(&o[k]).map_or("-".to_string(), |n| n.to_string());
    let clock =
        time_of_day(o).map_or("시각 모름".into(), |s| format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60));
    let mut state = Vec::new();
    if amend {
        state.push(format!("정정·취소 (원주문 {})", text(o, "orgn_odno")));
    }
    if text(o, "cncl_yn") == "Y" {
        state.push("취소됨".into());
    }
    if num(&o["rjct_qty"]).is_some_and(|q| q > 0.0) {
        state.push("거부됨".into());
    }
    let line = format!(
        "{clock}  {}  {}주 × {}  체결 {}주  남은 {}주  {}  주문번호 {}",
        side_name(o),
        f("ord_qty"),
        if num(&o["ord_unpr"]) == Some(0.0) { "시장가".into() } else { f("ord_unpr") },
        f("tot_ccld_qty"),
        f("rmn_qty"),
        state.join(" "),
        text(o, "odno"),
    );
    Candidate { id: text(o, "odno").into(), at, same, line }
}
