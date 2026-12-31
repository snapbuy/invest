//! 키움 실시간 클라이언트: 밖에서 쓰는 핸들([`Realtime`])과 이벤트([`Event`]).
//!
//! - [`message`]: 등록 상태와 등록·수신 메시지 모양 (네트워크 없음)
//! - [`session`]: 연결 하나 (접속, 로그인, 등록 복구, 수신, 토큰 미리 갱신)
//! - [`reconnect`]: 연결 복구 (백오프, 밀려났을 때 멈춤, 쉬기)

use std::collections::BTreeMap;

use tokio::sync::{mpsc, watch};

use super::TokenManager;

pub(super) mod message;
mod reconnect;
pub(super) mod session;

pub use message::us_item;

/// 실시간 데이터 한 건 (`REAL` 메시지의 `data[]` 한 줄)
#[derive(Debug, Clone, PartialEq)]
pub struct RealData {
    /// 실시간 항목 (`0J` 업종지수, `0B` 주식체결 등)
    pub kind: String,
    /// 항목 이름 (`업종지수` 등)
    pub name: String,
    /// 종목·업종 코드
    pub item: String,
    /// FID → 값 (`"10"`: 현재가 등, 부호 포함 문자열 그대로)
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// 로그인과 재등록까지 끝남 (재접속 때마다 옴)
    Connected,
    /// 연결이 끊김. 알아서 다시 접속한다
    Disconnected(String),
    /// 서버가 거절한 요청 등 알려둘 일 (연결은 유지)
    Notice(String),
    Real(RealData),
    /// 같은 키로 다른 곳(다른 프로그램)이 접속해서 서버가 이 연결을 닫음.
    /// 서로 밀어내지 않도록 다시 접속하지 않는다. [`Realtime::reconnect`]로 다시 접속
    Replaced(String),
}

pub(super) enum Cmd {
    Reconnect,
    Register { grp: String, items: Vec<String>, types: Vec<String> },
    Remove { grp: String, items: Vec<String>, types: Vec<String> },
    Shutdown,
}

/// 실시간 클라이언트 핸들. 등록·해제는 연결이 끊긴 사이에도 받아 두었다가 다시 접속하면 반영된다.
/// 핸들을 모두 버리면 백그라운드 작업도 끝난다.
#[derive(Clone)]
pub struct Realtime {
    pub(super) cmd: mpsc::UnboundedSender<Cmd>,
    /// true면 접속하지 않고 쉰다
    pub(super) halt: watch::Sender<bool>,
}

impl Realtime {
    /// 백그라운드 작업을 띄우고 이벤트 수신기를 돌려준다
    pub fn spawn(tokens: TokenManager, url: &str) -> (Self, mpsc::UnboundedReceiver<Event>) {
        Self::start(tokens, url, false)
    }

    /// 접속하지 않고 쉬는 상태로 시작한다. [`reconnect`](Self::reconnect)하면 접속한다
    pub fn spawn_paused(tokens: TokenManager, url: &str) -> (Self, mpsc::UnboundedReceiver<Event>) {
        Self::start(tokens, url, true)
    }

    fn start(tokens: TokenManager, url: &str, halted: bool) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (halt, halt_rx) = watch::channel(halted);
        tokio::spawn(reconnect::run(tokens, url.to_string(), cmd_rx, halt_rx, ev_tx));
        (Self { cmd: cmd_tx, halt }, ev_rx)
    }

    /// 연결을 닫고 [`reconnect`](Self::reconnect)할 때까지 쉰다 (이벤트는 보내지 않음). 등록은 그대로 기억한다.
    /// 접속하던 중이어도 바로 멈춰, 이 뒤에 여는 다른 연결을 늦은 로그인이 끊지 않는다
    pub fn pause(&self) {
        self.halt.send_replace(true);
    }

    /// [`Event::Replaced`]나 [`pause`](Self::pause)로 멈춘 뒤 다시 접속 (연결 중이면 끊고 다시)
    pub fn reconnect(&self) {
        self.halt.send_replace(false);
        let _ = self.cmd.send(Cmd::Reconnect);
    }

    /// 실시간 등록. `grp`는 그룹 번호(4자 이내), `types`는 `0J`·`0B` 같은 실시간 항목
    pub fn register<S: AsRef<str>, T: AsRef<str>>(&self, grp: &str, items: &[S], types: &[T]) {
        let _ = self.cmd.send(Cmd::Register { grp: grp.to_string(), items: owned(items), types: owned(types) });
    }

    /// 이 계좌의 주문·잔고 알림 등록 (국내 `00`·`04`, 미국 `F4`·`F5`). 종목과 관계없어 빈 문자열 하나로 등록한다
    pub fn register_account(&self, grp: &str, types: &[&str]) {
        let _ = self.cmd.send(Cmd::Register { grp: grp.to_string(), items: vec![String::new()], types: owned(types) });
    }

    pub fn remove<S: AsRef<str>, T: AsRef<str>>(&self, grp: &str, items: &[S], types: &[T]) {
        let _ = self.cmd.send(Cmd::Remove { grp: grp.to_string(), items: owned(items), types: owned(types) });
    }

    /// 연결을 닫고 작업을 끝낸다 (토큰 폐기는 [`TokenManager::revoke`])
    pub fn shutdown(&self) {
        let _ = self.cmd.send(Cmd::Shutdown);
    }
}

fn owned<S: AsRef<str>>(v: &[S]) -> Vec<String> {
    v.iter().map(|s| s.as_ref().trim().to_string()).filter(|s| !s.is_empty()).collect()
}
