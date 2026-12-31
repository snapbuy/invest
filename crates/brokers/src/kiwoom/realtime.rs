//! 키움 실시간 웹소켓 연결, 구독 복구와 재접속 처리.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch};
use tokio::time::{timeout, Instant};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::token::{return_code, return_msg, token_invalid, until_refresh, Token, TokenManager};
use super::unix_now;
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const LOGIN_TIMEOUT: Duration = Duration::from_secs(10);
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
const STABLE_AFTER: Duration = Duration::from_secs(60);
const ITEMS_PER_REQUEST: usize = 100;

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

/// 등록 상태: 그룹 → 실시간 항목 → 종목들. 재접속 때 이걸 다시 보낸다
pub(super) type Subs = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

pub(super) fn subs_add(subs: &mut Subs, grp: &str, items: &[String], types: &[String]) {
    let g = subs.entry(grp.to_string()).or_default();
    for t in types {
        g.entry(t.clone()).or_default().extend(items.iter().cloned());
    }
}

pub(super) fn subs_remove(subs: &mut Subs, grp: &str, items: &[String], types: &[String]) {
    let Some(g) = subs.get_mut(grp) else { return };
    for t in types {
        if let Some(set) = g.get_mut(t) {
            for i in items {
                set.remove(i);
            }
        }
    }
    g.retain(|_, set| !set.is_empty());
    if g.is_empty() {
        subs.remove(grp);
    }
}

/// 미국주식 실시간 등록 종목 (`{"jmcode":"NVDA","stex_tp":"ND"}`). [`Realtime::register`]에 문자열로 넘긴다.
/// 거래소: `ND` 나스닥, `NY` 뉴욕, `NA` 아멕스
pub fn us_item(stex_tp: &str, code: &str) -> String {
    json!({"jmcode": code, "stex_tp": stex_tp}).to_string()
}

/// 등록 종목 문자열 → REG 메시지의 item 값. JSON 객체 문자열([`us_item`])은 객체로 보낸다
pub(super) fn item_value(s: &str) -> Value {
    if s.starts_with('{') {
        if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(s) {
            return v;
        }
    }
    Value::String(s.to_string())
}

/// REG/REMOVE 메시지들 (종목이 많으면 나눠서)
pub(super) fn requests(trnm: &str, grp: &str, items: &[String], types: &[String]) -> Vec<String> {
    items
        .chunks(ITEMS_PER_REQUEST)
        .map(|chunk| {
            let chunk: Vec<Value> = chunk.iter().map(|s| item_value(s)).collect();
            let mut m = json!({"trnm": trnm, "grp_no": grp, "data": [{"item": chunk, "type": types}]});
            if trnm == "REG" {
                m["refresh"] = json!("1"); // 기존 등록 유지
            }
            m.to_string()
        })
        .collect()
}

/// 지금 등록 상태 전체를 다시 등록하는 메시지들
pub(super) fn reregister_requests(subs: &Subs) -> Vec<String> {
    let mut out = Vec::new();
    for (grp, by_type) in subs {
        for (t, items) in by_type {
            let items: Vec<String> = items.iter().cloned().collect();
            out.extend(requests("REG", grp, &items, std::slice::from_ref(t)));
        }
    }
    out
}

pub(super) fn parse_real(v: &Value) -> Vec<RealData> {
    let Some(rows) = v["data"].as_array() else { return Vec::new() };
    rows.iter()
        .map(|r| RealData {
            kind: r["type"].as_str().unwrap_or("").to_string(),
            name: r["name"].as_str().unwrap_or("").to_string(),
            // 미국주식은 객체로 올 수도 있다 ({"jmcode": ..})
            item: match &r["item"] {
                Value::String(s) => s.clone(),
                Value::Object(o) => o.get("jmcode").and_then(Value::as_str).unwrap_or("").to_string(),
                _ => String::new(),
            },
            values: r["values"]
                .as_object()
                .map(|o| {
                    o.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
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
        tokio::spawn(run(tokens, url.to_string(), cmd_rx, halt_rx, ev_tx));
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

pub(super) enum End {
    Shutdown,
    Dropped(String),
    /// 다른 접속에 밀려남 (서버 `SYSTEM` 알림이나 close 사유 "Bye")
    Replaced(String),
}

/// 서버가 닫은 이유가 "다른 접속에 밀려남"인가: 직전에 `SYSTEM` 알림이 왔거나 close 사유가 "Bye"
pub(super) fn replaced_reason(close_reason: &str, system: Option<&str>) -> Option<String> {
    match system {
        Some(m) => Some(m.to_string()),
        None if close_reason.trim().eq_ignore_ascii_case("bye") => {
            Some("서버가 연결을 닫음(Bye): 같은 키로 다른 프로그램이 접속한 것으로 보임".into())
        }
        None => None,
    }
}

async fn run(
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

async fn session(
    tokens: &TokenManager,
    url: &str,
    subs: &mut Subs,
    cmd_rx: &mut mpsc::UnboundedReceiver<Cmd>,
    ev: &mpsc::UnboundedSender<Event>,
) -> Result<End> {
    let token = tokens.get().await?;
    let (mut ws, _) = timeout(CONNECT_TIMEOUT, connect_async(url))
        .await
        .map_err(|_| anyhow!("웹소켓 접속 시간 초과"))?
        .context("웹소켓 접속 실패")?;

    // 로그인
    ws.send(Message::Text(json!({"trnm": "LOGIN", "token": token.token}).to_string().into())).await?;
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    loop {
        let msg = timeout(deadline.saturating_duration_since(Instant::now()), ws.next())
            .await
            .map_err(|_| anyhow!("로그인 응답 시간 초과"))?;
        let txt = match msg {
            Some(Ok(Message::Text(t))) => t,
            Some(Ok(Message::Close(f))) => bail!("로그인 중 연결 닫힘: {f:?}"),
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e).context("로그인 중 수신 오류"),
            None => bail!("로그인 중 연결 끊김"),
        };
        let v: Value = serde_json::from_str(txt.as_str()).unwrap_or(Value::Null);
        match v["trnm"].as_str().unwrap_or("") {
            "PING" => ws.send(Message::Text(txt)).await?,
            "LOGIN" => {
                let rc = return_code(&v);
                if rc == 0 {
                    break;
                }
                if token_invalid(&v) {
                    tokens.invalidate(&token.token).await;
                }
                bail!("로그인 실패 ({rc}): {}", return_msg(&v));
            }
            _ => {}
        }
    }

    // 끊기기 전 등록을 모두 복구
    for m in reregister_requests(subs) {
        ws.send(Message::Text(m.into())).await?;
    }
    let _ = ev.send(Event::Connected);

    // 토큰 미리 갱신 (갱신은 따로 돌려 수신이 멈추지 않게)
    let mut refresh_at = Instant::now() + until_refresh(&token, unix_now());
    let mut refreshing: Option<tokio::task::JoinHandle<Result<Token>>> = None;
    // 서버 SYSTEM 알림 (보통 연결을 닫기 직전에 옴)
    let mut system: Option<String> = None;

    loop {
        tokio::select! {
            msg = timeout(IDLE_TIMEOUT, ws.next()) => {
                let txt = match msg {
                    Err(_) => return Ok(End::Dropped(format!("{}초 동안 수신 없음", IDLE_TIMEOUT.as_secs()))),
                    Ok(None) => return Ok(End::Dropped("연결 끊김".into())),
                    Ok(Some(Err(e))) => return Ok(End::Dropped(format!("수신 오류: {e}"))),
                    Ok(Some(Ok(Message::Close(f)))) => {
                        let why = f.as_ref().map(|f| f.reason.to_string()).unwrap_or_default();
                        return Ok(match replaced_reason(&why, system.as_deref()) {
                            Some(r) => End::Replaced(r),
                            None => End::Dropped(format!("서버가 연결을 닫음: {f:?}")),
                        });
                    }
                    Ok(Some(Ok(Message::Text(t)))) => t,
                    Ok(Some(Ok(_))) => continue, // 프로토콜 Ping/Pong은 tungstenite가 처리
                };
                let v: Value = match serde_json::from_str(txt.as_str()) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                match v["trnm"].as_str().unwrap_or("") {
                    "REAL" => {
                        for r in parse_real(&v) {
                            if ev.send(Event::Real(r)).is_err() {
                                let _ = ws.close(None).await;
                                return Ok(End::Shutdown);
                            }
                        }
                    }
                    "PING" => ws.send(Message::Text(txt)).await.context("PING 응답 실패")?,
                    "SYSTEM" => {
                        let code = v["code"].as_str().unwrap_or("");
                        let msg = v["message"].as_str().map(str::trim).filter(|m| !m.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| return_msg(&v).to_string());
                        let m = if code.is_empty() { msg } else { format!("[{code}] {msg}") };
                        let _ = ev.send(Event::Notice(format!("서버 알림: {m}")));
                        system = Some(m);
                    }
                    trnm => {
                        let rc = return_code(&v);
                        if token_invalid(&v) {
                            tokens.invalidate(&token.token).await;
                            return Ok(End::Dropped(format!("토큰 무효 ({trnm}): {}", return_msg(&v))));
                        }
                        if rc != 0 {
                            let _ = ev.send(Event::Notice(format!("{trnm} 실패 ({rc}): {}", return_msg(&v))));
                        }
                    }
                }
            }
            c = cmd_rx.recv() => match c {
                None | Some(Cmd::Shutdown) => {
                    let _ = ws.close(None).await;
                    return Ok(End::Shutdown);
                }
                Some(Cmd::Reconnect) => {
                    let _ = ws.close(None).await;
                    return Ok(End::Dropped("다시 접속 요청".into()));
                }
                Some(Cmd::Register { grp, items, types }) => {
                    subs_add(subs, &grp, &items, &types);
                    for m in requests("REG", &grp, &items, &types) {
                        ws.send(Message::Text(m.into())).await?;
                    }
                }
                Some(Cmd::Remove { grp, items, types }) => {
                    subs_remove(subs, &grp, &items, &types);
                    for m in requests("REMOVE", &grp, &items, &types) {
                        ws.send(Message::Text(m.into())).await?;
                    }
                }
            },
            _ = tokio::time::sleep_until(refresh_at), if refreshing.is_none() => {
                let t = tokens.clone();
                refreshing = Some(tokio::spawn(async move { t.get().await }));
            }
            r = async { refreshing.as_mut().unwrap().await }, if refreshing.is_some() => {
                refreshing = None;
                refresh_at = match r {
                    // 연결은 그대로 두고, 다음 재접속부터 새 토큰을 쓴다
                    Ok(Ok(t)) => Instant::now() + until_refresh(&t, unix_now()).max(Duration::from_secs(30)),
                    Ok(Err(e)) => {
                        let _ = ev.send(Event::Notice(format!("토큰 갱신 실패, 30초 뒤 다시: {e:#}")));
                        Instant::now() + Duration::from_secs(30)
                    }
                    Err(e) => {
                        let _ = ev.send(Event::Notice(format!("토큰 갱신 작업 실패: {e}")));
                        Instant::now() + Duration::from_secs(30)
                    }
                };
            }
        }
    }
}
