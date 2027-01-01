//! 모의 서버로 계좌 화면, 주문 응답, `resolve` 전 조회를 확인한다. 주문 규칙은 `rule_tests.rs`

use serde_json::{json, Value};
use tossinvest_core::order_safety::{Action, Journal, Record, State};

use crate::{
    lookup::lookup,
    mock_http::{MockServer, Reply},
    order::{order_call, parse, send, Side},
    order_rules::{TempDir, COMMAND_TIMEOUT},
    responses::{check, check_all},
    rule_tests::{broker, ok},
    status::{fetch, render},
};

const TOKEN: &str = "POST /oauth2/tokenP";
const ORDERS: &str = "TTTC0081R";
/// 2026-12-10T10:00:00+09:00
const SENT: i64 = 1_796_864_400;

async fn server() -> MockServer {
    let s = MockServer::start().await;
    s.on(TOKEN, [Reply::json(200, json!({"access_token": "tok", "expires_in": 86400}))]);
    s
}

// ───────────────────────── 응답 형식 ─────────────────────────

#[tokio::test]
async fn status_screen_when_responses_change() {
    let names = ["balance", "buying-power", "period-profit", "open-orders"];
    check_all("kis", &names, "kis/status", async |v| {
        let s = server().await;
        for (tr, name) in ["TTTC8434R", "TTTC8908R", "TTTC8715R", "TTTC0084R"].iter().zip(names) {
            s.on(tr, [Reply::json(200, v[name].clone())]);
        }
        render(&fetch(&mut broker(&s.base, COMMAND_TIMEOUT), true).await)
    })
    .await;
}

#[tokio::test]
async fn order_result_when_the_response_changes() {
    check("kis/order-cash", "kis/order-cash", async |v| {
        let s = server().await;
        s.on("TTTC0012U", [Reply::json(200, v.clone())]);
        let mut b = broker(&s.base, COMMAND_TIMEOUT);
        let args = ["005930", "3", "-p", "70000"].map(String::from);
        let call = order_call(&parse(Side::Buy, &args).unwrap(), &b.account, 3);
        let dir = TempDir::new();
        let j = Journal::at(&dir.0, "hantu-order", "status");
        let r = send(&mut b, &j, Action::Buy, "005930", "테스트".into(), &call).await;
        r.map_or_else(|e| format!("{e:#}"), |no| format!("주문번호 {no}"))
    })
    .await;
}

#[tokio::test]
async fn failed_parts_say_why_and_the_rest_is_shown() {
    let s = server().await;
    s.on("TTTC8908R", [ok(json!({"output": {"nrcvb_buy_amt": "5000"}}))]);
    let out = render(&fetch(&mut broker(&s.base, COMMAND_TIMEOUT), true).await);
    for want in ["잔고 조회 실패", "₩5,000", "오늘 실현손익 조회 실패", "미체결 조회 실패", "1234****-90"]
    {
        assert!(out.contains(want), "{want}: {out}");
    }
}

// ───────────────────────── resolve 전 조회 ─────────────────────────

fn unclear(action: Action, body: Value) -> Record {
    let (summary, note) = ("테스트".to_string(), String::new());
    let account = Some(1_234_567_890);
    Record {
        no: 1,
        at: SENT as u64,
        state: State::Unknown,
        action,
        symbol: "005930".into(),
        account,
        summary,
        body,
        note,
    }
}

fn row(no: &str, tm: &str, side: &str, qty: &str, orig: &str) -> Value {
    json!({"odno": no, "pdno": "005930", "ord_tmd": tm, "sll_buy_dvsn_cd": side, "ord_qty": qty, "ord_unpr": "70000",
        "tot_ccld_qty": "0", "rmn_qty": qty, "orgn_odno": orig})
}

#[tokio::test]
async fn lookup_reads_that_day_and_compares_terms() {
    let s = server().await;
    let rows = json!({"output1": [
        row("0000138", "100002", "02", "3", ""),
        row("0000139", "100003", "02", "4", ""),
        row("0000140", "100004", "01", "3", ""),
        row("0000141", "100005", "02", "3", "0000138"),
        row("0000142", "", "02", "", ""),
    ]});
    s.on(ORDERS, [ok(rows), ok(json!({}))]);
    let mut b = broker(&s.base, COMMAND_TIMEOUT);
    let r = unclear(Action::Buy, json!({"ORD_QTY": "3", "ORD_UNPR": "70000"}));
    let found = lookup(&mut b, &r, SENT + 5 * 86_400).await.unwrap();
    let got: Vec<_> = found.candidates.iter().map(|c| (c.id.as_str(), c.at.map(|a| a - SENT), c.same)).collect();
    assert_eq!(
        got,
        [
            ("0000138", Some(2), Some(true)),
            ("0000139", Some(3), Some(false)),
            ("0000141", Some(5), Some(false)),
            ("0000142", None, None)
        ]
    );
    let q = &s.requests(ORDERS)[0].query;
    for want in ["INQR_STRT_DT=20261210", "INQR_END_DT=20261210", "SLL_BUY_DVSN_CD=02", "EXCG_ID_DVSN_CD=ALL"] {
        assert!(q.contains(want), "{want}: {q}");
    }
    assert!(lookup(&mut b, &r, SENT).await.is_err(), "목록이 없으면 주문이 없다고 하지 않음");

    // 다른 계좌의 기록이나 너무 오래된 기록은 '없다'고 하지 않고 조회하지 않는다
    assert!(lookup(&mut b, &Record { account: Some(1), ..r.clone() }, SENT).await.is_err());
    assert!(lookup(&mut b, &r, SENT + 100 * 86_400).await.is_err());
    assert_eq!(s.count(ORDERS), 2);
}

#[tokio::test]
async fn cancel_lookup_shows_the_original_order_and_its_cancel() {
    let s = server().await;
    let rows = [("0000138", ""), ("0000141", "0000138"), ("0000142", "")].map(|(n, o)| row(n, "100002", "02", "3", o));
    s.on(ORDERS, [ok(json!({"output1": rows}))]);
    let r = unclear(Action::Cancel, json!({"ORGN_ODNO": "138"}));
    let found = lookup(&mut broker(&s.base, COMMAND_TIMEOUT), &r, SENT).await.unwrap();
    assert_eq!(found.candidates.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["0000138", "0000141"]);
}
