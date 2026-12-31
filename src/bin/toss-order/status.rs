//! `toss-order status`: 주문 상태 실시간 모니터 + 계좌 잔고 + 미체결 취소
//!
//! - 실시간: 웹소켓 `personal:order:{accountSeq}` 채널(접수·체결·취소·정정 이벤트). 로컬 허브를 거쳐
//!   다른 toss 프로그램과 연결 하나를 같이 쓴다(계정당 웹소켓 2개 제한).
//! - REST: 미체결 주문(`/orders?status=OPEN`), 보유종목(`/holdings`), 매수가능 금액(`/buying-power` KRW·USD).
//!   시작할 때, 재연결할 때(끊긴 동안 이벤트는 다시 오지 않음), `--interval`초(기본 30)마다 다시 받는다.
//!   체결·취소 이벤트가 오면 1.5초 뒤 잔고를 다시 받는다.
//! - 취소: 미체결 주문 번호를 입력하고 Enter → 확인 화면에서 `y`를 눌러야 취소 요청을 보낸다.
//!   `a` + Enter는 보이는 미체결 전부. 표준입력이 터미널이 아니면 키 입력을 받지 않는다(조회만).
//! - 표준출력이 터미널이 아니거나 `--once`면 한 번 출력하고 끝낸다.
//!
//! 나눈 방식: board.rs 상태와 이벤트 반영, sync.rs REST 조회, input.rs 키 입력, render.rs 화면 문자열.
//! 여기에는 이 넷을 잇는 실행 흐름과 취소 전송만 둔다.

mod board;
mod input;
mod render;
mod sync;

use std::{
    io::{IsTerminal, Write},
    time::Duration,
};

use anyhow::Result;
use serde_json::{json, Value};
use tokio::time::{interval, sleep_until, Instant};
use tossinvest_brokers::live::{Event, Live};
use tossinvest_core::symbol::normalize_code;
use tossinvest_tui::{
    book_box::{draw, now_hms, term_size},
    keys::{read_keys, recv_key},
};

use self::{
    board::{Applied, Board},
    input::{press, Key},
    render::render,
    sync::{sync_all, sync_balance, sync_orders},
};
use crate::{api::Api, cli::Args};

const BALANCE_DELAY: Duration = Duration::from_millis(1500);

/// 계좌 주문 채널 구독 선언
fn order_declaration(account: i64) -> String {
    json!([{"id": "order-status"}, {"type": "personal:order", "codes": [account.to_string()]}]).to_string()
}

/// 고른 주문들에 취소 요청. 결과 요약을 돌려준다
async fn cancel_orders(api: &mut Api, account: i64, orders: &[Value]) -> String {
    let mut ok = 0;
    let mut errs = Vec::new();
    for o in orders {
        let Some(id) = o["orderId"].as_str() else { continue };
        let Ok(id) = crate::cli::check_id(id) else {
            errs.push(format!("{id}: 주문ID 형식 오류"));
            continue;
        };
        match crate::order::send_cancel(api, account, o, id).await {
            Ok(_) => ok += 1,
            Err(e) => errs.push(format!("{id}: {e:#}")),
        }
    }
    let mut s = format!("취소 요청 {ok}건 접수 (체결 여부는 이벤트로 표시됩니다)");
    if !errs.is_empty() {
        s += &format!(" · 실패 {}건: {}", errs.len(), errs.join(" / "));
    }
    s
}

pub async fn status(api: &mut Api, a: &Args) -> Result<()> {
    let account = api.account(a.account).await?;
    let mut b = Board { account, symbol: a.positional.first().map(|s| normalize_code(s)), ..Default::default() };
    let tty = std::io::stdout().is_terminal();
    let color = tty && std::env::var_os("NO_COLOR").is_none();
    sync_orders(api, &mut b).await?;
    sync_balance(api, &mut b).await?;
    if a.once || !tty {
        print!("{}", render(&b, color, false));
        return Ok(());
    }
    let every = Duration::from_secs(a.interval.unwrap_or(30).clamp(5, 3600));

    let (_raw_guard, mut key_rx) = match read_keys() {
        Some((g, rx)) => (Some(g), Some(rx)),
        None => (None, None),
    };
    let interactive = key_rx.is_some();
    print!("\x1b[?25l\x1b[2J");
    let _cursor = CursorGuard;

    let mut live = Live::new(order_declaration(account))
        .waiting_text("실시간 연결됨 · 주문 이벤트 대기 중")
        .fallback(format!(" ({}초마다 REST 갱신)", every.as_secs()));
    let mut sub_note = String::new();
    let mut balance_due: Option<Instant> = None;
    let mut resync = interval(every);
    resync.tick().await;
    let mut frame = interval(Duration::from_millis(200));
    let mut sec = interval(Duration::from_secs(1));
    let mut dirty = true;
    let mut size = term_size();
    b.status = "웹소켓 연결 중".into();

    loop {
        if let Some(r) = live.ensure(&mut api.auth).await {
            if r.is_ok() {
                // 끊긴 동안의 이벤트는 다시 오지 않으므로 REST로 맞춘다
                sync_all(api, &mut b).await;
            }
            dirty = true;
        }

        tokio::select! {
            _ = frame.tick() => {
                if dirty {
                    b.status = match live.status() {
                        "실시간" => "실시간 연결됨".to_string(),
                        s => s.to_string(),
                    };
                    if !sub_note.is_empty() {
                        b.status += &format!(" · {sub_note}");
                    }
                    draw(&render(&b, color, interactive), size);
                    dirty = false;
                }
            }
            _ = sec.tick() => {
                let new = term_size();
                if new != size {
                    size = new;
                    print!("\x1b[2J");
                }
                dirty = true;
            }
            _ = resync.tick() => {
                sync_all(api, &mut b).await;
                dirty = true;
            }
            _ = sleep_until(balance_due.unwrap_or_else(far_future)), if balance_due.is_some() => {
                balance_due = None;
                if let Err(e) = sync_balance(api, &mut b).await {
                    b.notice = format!("잔고 조회 실패: {e:#}");
                }
                dirty = true;
            }
            k = recv_key(&mut key_rx) => {
                let Some(k) = k else { key_rx = None; continue };
                dirty = true;
                match press(&mut b, k) {
                    Key::Redraw => {}
                    Key::Cancel(orders) => {
                        let msg = cancel_orders(api, account, &orders).await;
                        let _ = sync_orders(api, &mut b).await;
                        b.notice = msg;
                    }
                    Key::Refresh => {
                        sync_all(api, &mut b).await;
                        b.notice = format!("새로고침 {}", now_hms());
                    }
                    Key::Quit => return Ok(()),
                }
            }
            ev = live.next() => {
                match ev {
                    Event::Message { topic, data } if topic.starts_with("personal:order") => {
                        match b.apply(&data, &now_hms()) {
                            Applied::BalanceChanged { filled } => {
                                if filled {
                                    print!("\x07"); // 체결 알림음
                                }
                                balance_due = Some(Instant::now() + BALANCE_DELAY);
                            }
                            Applied::NeedResync => {
                                let _ = sync_orders(api, &mut b).await;
                            }
                            _ => {}
                        }
                    }
                    Event::Rejected(rej) => {
                        sub_note = format!("실시간 구독 거부: {} — {}초마다 REST로만 갱신", Value::Array(rej), every.as_secs());
                    }
                    Event::Idle => continue,
                    _ => {}
                }
                dirty = true;
            }
        }
    }
}

/// 끝날 때(Ctrl-C로 future가 버려져도) 커서를 다시 보이게
struct CursorGuard;

impl Drop for CursorGuard {
    fn drop(&mut self) {
        let mut out = std::io::stdout();
        let _ = writeln!(out, "\x1b[?25h");
        let _ = out.flush();
    }
}

fn far_future() -> Instant {
    Instant::now() + Duration::from_secs(86_400)
}

#[cfg(test)]
mod response_tests;

#[cfg(test)]
mod tests {
    use super::*;

    pub fn order(id: &str, sym: &str, status: &str, filled: &str, at: &str) -> Value {
        json!({
            "orderId": id, "symbol": sym, "side": "BUY", "orderType": "LIMIT", "timeInForce": "DAY",
            "status": status, "price": "190", "quantity": "10", "currency": "USD", "orderedAt": at,
            "execution": {"filledQuantity": filled, "averageFilledPrice": if filled == "0" { Value::Null } else { json!("189.9") }}
        })
    }

    pub fn ev(event: &str, o: Value) -> Value {
        json!({"event": event, "accountSeq": "3", "order": o})
    }
}
