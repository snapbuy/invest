//! 웹소켓 연결 하나: 접속 → 로그인 → 등록 복구 → 수신. 끝난 이유([`End`])만 돌려주고 다시 접속하지 않는다.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::time::{timeout, Instant};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use super::message::{parse_real, requests, reregister_requests, subs_add, subs_remove, Subs};
use super::{Cmd, Event, TokenManager};
use crate::kiwoom::request::{return_code, return_msg, token_invalid};
use crate::kiwoom::token::{until_refresh, Token};
use crate::kiwoom::unix_now;

/// 이 시간 동안 아무것도(REAL·PING 포함) 오지 않으면 끊긴 것으로 보고 다시 접속
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(in crate::kiwoom) const LOGIN_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) enum End {
    Shutdown,
    Dropped(String),
    /// 다른 접속에 밀려남 (서버 `SYSTEM` 알림이나 close 사유 "Bye")
    Replaced(String),
}

/// 서버가 닫은 이유가 "다른 접속에 밀려남"인가: 직전에 `SYSTEM` 알림이 왔거나 close 사유가 "Bye"
pub(in crate::kiwoom) fn replaced_reason(close_reason: &str, system: Option<&str>) -> Option<String> {
    match system {
        Some(m) => Some(m.to_string()),
        None if close_reason.trim().eq_ignore_ascii_case("bye") => {
            Some("서버가 연결을 닫음(Bye): 같은 키로 다른 프로그램이 접속한 것으로 보임".into())
        }
        None => None,
    }
}

pub(super) async fn session(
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
