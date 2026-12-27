//! 주문가능·보유 조회와, 매수 뒤 체결·잔고 확인 (조회만)

use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use serde_json::{json, Value};
use tossinvest_analytics::sigma::SDMA_FILL_WAIT;
use tossinvest_brokers::kiwoom::TokenManager;
use tossinvest_brokers::kiwoom_rest::Quote;

use crate::api::{kr_code, kr_holdings, kr_orders, num, query, text, us_holdings, us_orders, KR_ACNT};
use crate::order::same_no;

/// 미수 없이 살 수 있는 (금액, 수량). 증거금률이 낮은 종목에서 빌려 사지 않도록 '미수불가' 값만 쓴다
pub async fn cash_limit(t: &TokenManager, q: &Quote, symbol: &str, price: &str) -> Result<(f64, u64)> {
    let (v, amt, qty) = match &q.us {
        None => {
            let body = json!({"stk_cd": symbol, "uv": price});
            (query(t, "kt00011", KR_ACNT, body, "").await?, "min_ord_alow_amt", "min_ord_alowq")
        }
        Some((x, sym)) => {
            let body = json!({"stex_tp": x, "stk_cd": sym, "uv": price});
            (query(t, "ust31490", "/api/us/ordr", body, "").await?, "min_ord_alowa", "min_ord_alowq")
        }
    };
    match (num(&v[amt]), num(&v[qty])) {
        (Some(a), Some(n)) => Ok((a, n.max(0.0) as u64)),
        _ => bail!("응답에 미수불가 주문가능금액·수량이 없습니다"),
    }
}

/// 현금 보유분 (신용 제외)
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Held {
    /// 매도가능수량
    pub sellable: f64,
    /// 평균단가 (모르면 None)
    pub avg: Option<f64>,
}

fn held(v: &Value, us: bool, symbol: &str) -> Held {
    let (list, qty, avg) = if us {
        ("result_list", "sell_alowq", "frgn_stk_book_uv")
    } else {
        ("acnt_evlt_remn_indv_tot", "trde_able_qty", "pur_pric")
    };
    let row = v[list].as_array().into_iter().flatten().find(|r| {
        if us {
            text(r, "stk_cd") == symbol
        } else {
            kr_code(text(r, "stk_cd")) == symbol && matches!(text(r, "crd_tp"), "" | "00")
        }
    });
    row.map_or(Held::default(), |r| Held {
        sellable: num(&r[qty]).unwrap_or(0.0),
        avg: num(&r[avg]).map(f64::abs).filter(|p| *p > 0.0),
    })
}

pub async fn fetch_held(t: &TokenManager, us: bool, symbol: &str) -> Result<Held> {
    let v = if us { us_holdings(t).await? } else { kr_holdings(t).await? };
    Ok(held(&v, us, symbol))
}

/// 주문 하나의 (체결수량, 취소·거부로 끝났는지). 목록에 아직 없으면 (0, false)
pub fn fill_state(v: &Value, us: bool, no: &str) -> (f64, bool) {
    // 미국 응답 예시는 목록 이름이 result_lsit으로 적혀 있어 둘 다 본다
    let lists: &[&str] = if us { &["result_list", "result_lsit"] } else { &["acnt_ord_cntr_prps_dtl"] };
    let mut filled: f64 = 0.0;
    let mut dead = false;
    for r in lists.iter().filter_map(|l| v[*l].as_array()).flatten().filter(|r| same_no(text(r, "ord_no"), no)) {
        filled = filled.max(num(&r["cntr_qty"]).unwrap_or(0.0).abs());
        dead |= ["acpt_tp", "mdfy_cncl", "ord_stat"]
            .iter()
            .any(|k| ["취소", "거부", "거절"].iter().any(|w| text(r, k).contains(w)));
    }
    (filled, dead)
}

async fn fetch_fill(t: &TokenManager, us: Option<(&str, &str)>, symbol: &str, no: &str) -> Result<(f64, bool)> {
    let v = match us {
        None => kr_orders(t, "", "2", symbol).await?,
        Some((x, sym)) => us_orders(t, "2", x, sym).await?,
    };
    Ok(fill_state(&v, us.is_some(), no))
}

/// 체결·잔고를 기다리는 시간 (테스트에서 줄임)
pub struct Wait {
    pub fill: Duration,
    /// 체결 뒤 잔고에 반영되기를 기다리는 시간
    pub balance: Duration,
    pub gap: Duration,
}

pub const WAIT: Wait = Wait { fill: SDMA_FILL_WAIT, balance: Duration::from_secs(15), gap: Duration::from_secs(1) };

/// 매수 주문이 끝날 때까지 기다리며 체결수량을 조회한다. 확인하지 못하면 0
pub async fn wait_filled(
    t: &TokenManager,
    us: Option<(&str, &str)>,
    symbol: &str,
    no: &str,
    qty: u64,
    wait: &Wait,
) -> f64 {
    let started = Instant::now();
    let mut filled = 0.0;
    while started.elapsed() < wait.fill {
        tokio::time::sleep(wait.gap).await;
        // 조회 실패는 넘어간다: 마지막에 잔고로 다시 확인한다
        if let Ok((n, dead)) = fetch_fill(t, us, symbol, no).await {
            filled = n;
            if dead || n >= qty as f64 {
                break;
            }
        }
    }
    filled
}

/// 잔고가 `need`주 이상이 될 때까지 기다린다. (마지막으로 본 잔고, 마지막 조회 오류)
pub async fn wait_balance(
    t: &TokenManager,
    usd: bool,
    symbol: &str,
    before: Held,
    need: f64,
    wait: &Wait,
) -> (Held, Option<anyhow::Error>) {
    let started = Instant::now();
    let mut now = before;
    let err = loop {
        let err = match fetch_held(t, usd, symbol).await {
            Ok(h) => {
                now = h;
                None
            }
            Err(e) => Some(e),
        };
        if now.sellable >= need || started.elapsed() >= wait.balance {
            break err;
        }
        tokio::time::sleep(wait.gap).await;
    };
    (now, err)
}
