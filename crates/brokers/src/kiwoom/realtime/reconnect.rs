//! 연결 복구: 끊기면 지수 백오프로 다시 접속하고, 다른 프로그램에 밀려나면 요청이 올 때까지 쉰다.

use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::message::{subs_add, subs_remove, Subs};
use super::session::{session, End};
use super::{Cmd, Event, TokenManager};

const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// 이만큼 버틴 연결 뒤의 재접속은 백오프를 처음부터
const STABLE_AFTER: Duration = Duration::from_secs(60);

pub(super) async fn run(
    tokens: TokenManager,
    url: String,
    mut cmd_rx: mpsc::UnboundedReceiver<Cmd>,
    mut halt: watch::Receiver<bool>,
    ev: mpsc::UnboundedSender<Event>,
) {
    let mut subs = Subs::new();
    let mut backoff = BACKOFF_MIN;
    loop {
        if *halt.borrow_and_update() {
            if !wait_reconnect(&mut subs, &mut cmd_rx).await {
                return;
            }
            backoff = BACKOFF_MIN;
            continue;
        }
        let started = Instant::now();
        let end = tokio::select! {
            r = session(&tokens, &url, &mut subs, &mut cmd_rx, &ev) => r,
            _ = halted(&mut halt) => continue, // 연결을 버린다
        };
        let reason = match end {
            Ok(End::Shutdown) => return,
            Ok(End::Dropped(r)) => r,
            Ok(End::Replaced(r)) => {
                // 다시 접속하면 상대를 밀어내고, 상대도 다시 밀어내 서로 끊기를 반복한다. 요청이 올 때까지 쉰다
                if ev.send(Event::Replaced(r)).is_err() {
                    return;
                }
                if !wait_reconnect(&mut subs, &mut cmd_rx).await {
                    return;
                }
                backoff = BACKOFF_MIN;
                continue;
            }
            Err(e) => format!("{e:#}"),
        };
        if ev.send(Event::Disconnected(reason)).is_err() {
            return; // 받는 쪽이 없음
        }
        if started.elapsed() >= STABLE_AFTER {
            backoff = BACKOFF_MIN;
        }
        // 기다리는 동안 들어온 등록·해제는 상태에만 반영 (다음 접속 때 한꺼번에 보냄)
        let wake = Instant::now() + backoff;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(wake) => break,
                _ = halted(&mut halt) => break,
                c = cmd_rx.recv() => match c {
                    None | Some(Cmd::Shutdown) => return,
                    Some(Cmd::Reconnect) => break,
                    Some(Cmd::Register { grp, items, types }) => subs_add(&mut subs, &grp, &items, &types),
                    Some(Cmd::Remove { grp, items, types }) => subs_remove(&mut subs, &grp, &items, &types),
                },
            }
        }
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

/// 쉬라는 요청을 기다린다. 핸들이 모두 버려졌으면 끝나지 않는다 (종료는 `cmd` 채널이 알린다)
async fn halted(halt: &mut watch::Receiver<bool>) {
    if halt.wait_for(|h| *h).await.is_err() {
        std::future::pending().await
    }
}

/// 다시 접속하라는 요청까지 쉰다. 그동안 등록·해제는 상태에만 반영한다. 끝내야 하면 false
async fn wait_reconnect(subs: &mut Subs, cmd_rx: &mut mpsc::UnboundedReceiver<Cmd>) -> bool {
    loop {
        match cmd_rx.recv().await {
            None | Some(Cmd::Shutdown) => return false,
            Some(Cmd::Reconnect) => return true,
            Some(Cmd::Register { grp, items, types }) => subs_add(subs, &grp, &items, &types),
            Some(Cmd::Remove { grp, items, types }) => subs_remove(subs, &grp, &items, &types),
        }
    }
}
