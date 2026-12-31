//! 토스 응답 형식이 바뀌거나 오류가 오면 조회와 주문이 어떻게 되는지 (`tests/fixtures/toss`)

use reqwest::Method;
use serde_json::json;
use tossinvest_core::order_safety::{Action, Intent};

use crate::{
    cond::cond_line,
    http_tests::{client, token, TOKEN},
    mock_http::{MockServer, Reply},
    responses::{check, check_errors},
};

/// 주문 응답 하나를 받은 결과와 주문 기록에 남은 판정
async fn order(reply: Reply) -> String {
    let s = MockServer::start().await;
    s.on(TOKEN, [token("tok-1")]).on("POST /api/v1/orders", [reply]);
    let mut c = client(&s);
    let (action, symbol, summary) = (Action::Buy, "005930".into(), "테스트".into());
    let intent = Intent { action, symbol, account: Some(7), summary, body: json!({"clientOrderId": "cid-1"}) };
    let r = c.api.order(Method::POST, "/api/v1/orders", &intent).await;
    let state = c.api.journal.records().unwrap()[0].state;
    match r {
        Ok(id) => format!("기록 {state:?}\n주문번호 {id}"),
        Err(e) => format!("기록 {state:?}\n{e:#}"),
    }
}

#[tokio::test]
async fn accounts_when_the_response_changes() {
    check("toss/accounts", "toss/accounts", async |v| {
        let s = MockServer::start().await;
        s.on(TOKEN, [token("tok-1")]).on("GET /api/v1/accounts", [Reply::json(200, v.clone())]);
        match client(&s).api.account(None).await {
            Ok(seq) => format!("accountSeq {seq}"),
            Err(e) => format!("오류: {e:#}"),
        }
    })
    .await;
}

#[tokio::test]
async fn order_result_when_the_response_changes() {
    check("toss/order-created", "toss/order-created", async |v| order(Reply::json(200, v.clone())).await).await;
}

#[tokio::test]
async fn conditional_order_line_when_the_response_changes() {
    check("toss/conditional-orders", "toss/conditional-orders", async |v| {
        let rows = v["result"]["conditionalOrders"].as_array().into_iter().flatten();
        rows.map(|o| cond_line(o) + "\n").collect()
    })
    .await;
}

#[tokio::test]
async fn order_errors() {
    check_errors("toss/errors", "toss/errors-order", async |c| order(Reply::text(c.status, &c.body)).await).await;
}

#[tokio::test]
async fn query_errors() {
    check_errors("toss/errors", "toss/errors-query", async |c| {
        let s = MockServer::start().await;
        s.on(TOKEN, [token("tok-1")]).on("GET /api/v1/holdings", [Reply::text(c.status, &c.body)]);
        match client(&s).api.get("/api/v1/holdings", &[], Some(7)).await {
            Ok(v) => format!("성공: {v}"),
            Err(e) => format!("오류: {e:#}"),
        }
    })
    .await;
}
