//! 토스 응답 형식이 바뀌면 `toss-order status` 화면이 어떻게 되는지 (`tests/fixtures/toss/status.txt`)

use super::{board::Board, render::render, sync::sync_all};
use crate::{
    http_tests::{client, token, TOKEN},
    mock_http::{MockServer, Reply},
    responses::check_all,
};

const NAMES: [&str; 3] = ["holdings", "buying-power", "orders"];

#[tokio::test]
async fn status_screen_when_a_response_changes() {
    let s = MockServer::start().await;
    s.on(TOKEN, [token("tok-1")]);
    let mut c = client(&s);
    // 요청이 수백 번이라 느린 컴퓨터에서도 시간 초과가 섞이지 않게 넉넉히 둔다
    c.api.http = tossinvest_core::http::client(tossinvest_core::http::LONG_TIMEOUT).unwrap();
    let c = tokio::sync::Mutex::new(c);
    check_all("toss", &NAMES, "toss/status", async |v| {
        for name in NAMES {
            s.on(&format!("GET /api/v1/{name}"), [Reply::json(200, v[name].clone())]);
        }
        let mut b = Board { account: 7, ..Default::default() };
        sync_all(&mut c.lock().await.api, &mut b).await;
        b.synced_at = "15:00:00".into();
        // 첫 줄은 지금 시각이 들어가는 제목
        render(&b, false, true).split_once('\n').unwrap().1.to_string()
    })
    .await;
}
