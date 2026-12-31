//! 키움 응답 형식이 바뀌면 `kiwoom-order status` 화면이 어떻게 되는지 (`tests/fixtures/kiwoom/status.txt`)

use super::screen::{render, tests::account};
use crate::responses::check_all;

const TRS: [&str; 10] =
    ["ka00001", "kt00001", "kt00018", "ka10075", "ka10074", "ka10072", "ust21110", "ust21070", "ust21050", "ust21630"];

#[tokio::test]
async fn status_screen_when_a_response_changes() {
    check_all("kiwoom", &TRS, "kiwoom/status", async |v| render(&account(|tr| v[tr].clone()), "15:00:00", false)).await;
}
