//! 증권사 응답 형식이 바뀌거나 오류가 오면 조회 결과가 어떻게 되는지 (`tests/fixtures`)

use std::fmt::Debug;
use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};
use tossinvest_core::http::{client, kind};

use crate::kiwoom::{Config, TokenManager};
use crate::mock_http::{MockServer, Reply};
use crate::responses::{check, check_errors};
use crate::{account, candles, flow, kis, kiwoom_account, kiwoom_rest, public, short, toss};

fn rows<T: Debug>(rows: Vec<T>) -> String {
    rows.iter().map(|r| format!("{r:?}\n")).collect()
}

fn result<T>(r: Result<T>, show: impl Fn(T) -> String) -> String {
    match r {
        Ok(v) => show(v),
        Err(e) => format!("오류 {:?}: {e:#}", kind(&e)),
    }
}

// ───────────────────────── 토스 ─────────────────────────

#[tokio::test]
async fn toss_responses() {
    check("toss/holdings", "toss/positions", async |v| result(account::parse_positions(&v["result"]), rows)).await;
    check("toss/candles", "toss/candles", async |v| rows(candles::parse_candles(&v["result"]))).await;
    check("toss/investor-trading", "toss/investor-trading", async |v| rows(flow::parse_days(&v["result"]))).await;
    check("toss/short-selling", "toss/short-selling", async |v| rows(short::parse_days(&v["result"]))).await;
    check("toss/exchange-rate", "toss/exchange-rate", async |v| {
        format!("{:?}", public::quotes::parse_fx(&v["result"]))
    })
    .await;
}

#[tokio::test]
async fn toss_errors() {
    check_errors("toss/errors", "toss/errors-read", async |c| {
        let s = MockServer::start().await;
        s.on("GET /api/v1/prices", [Reply::text(c.status, &c.body)]);
        let http = client(Duration::from_secs(5)).unwrap();
        result(toss::get_once(&http, &s.base, "t", "/api/v1/prices", &[], None).await, |v| format!("성공: {v}"))
    })
    .await;
}

// ───────────────────────── 키움 ─────────────────────────

async fn kiwoom(tr: &str, reply: Reply) -> (MockServer, TokenManager) {
    let s = MockServer::start().await;
    s.on("POST /oauth2/token", [Reply::json(200, json!({"return_code": 0, "token": "t"}))]).on(tr, [reply]);
    let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: false, detect_server: false };
    let t = TokenManager::with_base(cfg, &s.base);
    (s, t)
}

#[tokio::test]
async fn kiwoom_responses() {
    check("kiwoom/kt00018", "kiwoom/kt00018", async |v| {
        let credit = kiwoom_account::has_credit(v);
        result(kiwoom_account::parse_positions(v, false), |p| rows(p) + &format!("신용 {credit}"))
    })
    .await;
    check("kiwoom/ust21070", "kiwoom/ust21070", async |v| result(kiwoom_account::parse_positions(v, true), rows)).await;
    check("kiwoom/kt00001", "kiwoom/kt00001", async |v| format!("{:?}", kiwoom_account::krw_cash(v))).await;
    check("kiwoom/ust21110", "kiwoom/ust21110", async |v| format!("{:?}", kiwoom_account::usd_cash(v))).await;
    let candles = |v: &Value, list: &str| rows(kiwoom_rest::kiwoom_candles(&v[list]));
    check("kiwoom/ka10081", "kiwoom/ka10081", async |v| candles(v, "stk_dt_pole_chart_qry")).await;
    check("kiwoom/usa06012", "kiwoom/usa06012", async |v| candles(v, "result_list")).await;
    for (tr, symbol) in [("ka10001", "005930"), ("usa20101", "ND:AAPL")] {
        check(&format!("kiwoom/{tr}"), &format!("kiwoom/{tr}"), async |v| {
            let (_s, t) = kiwoom(tr, Reply::json(200, v.clone())).await;
            result(kiwoom_rest::quote(&t, symbol).await, |q| format!("{q:?}"))
        })
        .await;
    }
}

#[tokio::test]
async fn kiwoom_errors() {
    check_errors("kiwoom/errors", "kiwoom/errors", async |c| {
        let (_s, t) = kiwoom("kt00001", Reply::text(c.status, &c.body)).await;
        result(t.request("kt00001", kiwoom_account::KR_ACNT, &json!({})).await, |v| format!("성공: {v}"))
    })
    .await;
}

// ───────────────────────── 한국투자증권 ─────────────────────────

#[tokio::test]
async fn kis_responses() {
    use kis::futopt;
    use tossinvest_core::futopt::Kind;
    check("kis/bond-asking-price", "kis/bond-asking-price", async |v| format!("{:?}", kis::parse_book(kis::output(v))))
        .await;
    check("kis/bond-price", "kis/bond-price", async |v| format!("{:?}", kis::parse_price(kis::output(v)))).await;
    check("kis/futopt-asking-price", "kis/futopt-asking-price", async |v| {
        format!("{:?}", futopt::parse_book(futopt::one(&v["output2"])))
    })
    .await;
    check("kis/futopt-price", "kis/futopt-price", async |v| {
        format!("{:?}", futopt::parse_quote(futopt::one(&v["output1"]), Kind::Call))
    })
    .await;
}

#[tokio::test]
async fn kis_errors() {
    use kis::tests::{issued, BOOK, TOKEN};
    check_errors("kis/errors", "kis/errors", async |c| {
        let s = MockServer::start().await;
        s.on(TOKEN, [issued("t")]).on(BOOK, [Reply::text(c.status, &c.body)]);
        let dir = format!("errors-{}", c.name.replace(' ', "-"));
        result(kis::tests::kis(&s, &dir).book("KR2033022D33").await, |b| format!("성공: {b:?}"))
    })
    .await;
}
