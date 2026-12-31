use super::{realtime::message::*, realtime::session::*, realtime::*, request::*, token::*, *};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tossinvest_core::http::ErrorKind;

#[test]
fn wrong_server_error_gets_hint() {
    let v = json!({"return_code": 2, "return_msg": "입력 값 오류입니다[8030:투자구분(실전/모의)이 달라서 Appkey를 사용할수가 없습니다]"});
    let e = format!("{:#}", parse_token_response(&v, 0).unwrap_err());
    assert!(is_wrong_server(&e) && e.contains("KIWOOM_MOCK=1"), "{e}");
}

#[test]
fn invalid_token_is_found_in_code_or_message() {
    let v = |rc: i64, m: &str| json!({"return_code": rc, "return_msg": m});
    assert!(token_invalid(&v(8005, "")));
    assert!(token_invalid(&v(3, "인증에 실패했습니다[8005:Token이 유효하지 않습니다]")));
    assert!(token_invalid(&v(3, "인증에 실패했습니다. [CODE=8005, MESSAGE=Token이 유효하지 않습니다]")));
    assert!(!token_invalid(&v(3, "인증에 실패했습니다[8030:투자구분이 달라서]")));
    assert!(!token_invalid(&v(20, "[2000](주문번호 8005: 증거금 부족)")));
    assert!(!token_invalid(&v(0, "[8005:]")));
}

#[test]
fn real_config_never_uses_mock_server() {
    let cfg =
        |vars: &[(&str, &str)]| Config::real_from(|n| vars.iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string()));
    let base = [("KIWOOM_APP_KEY", "a"), ("KIWOOM_SECRET_KEY", "s"), ("KIWOOM_MOCK", "1")];
    let c = cfg(&base).unwrap();
    assert_eq!((c.app_key.as_str(), c.rest_base(), c.detect_server), ("a", REST_BASE, false));
    // 실전 키가 따로 있으면 그쪽 먼저
    let both = [&base[..], &[("KIWOOM_REAL_APP_KEY", " ra "), ("KIWOOM_REAL_SECRET_KEY", "rs")]].concat();
    let c = cfg(&both).unwrap();
    assert_eq!((c.app_key.as_str(), c.secret_key.as_str()), ("ra", "rs"));
    // 한쪽만 있으면 모의 키와 섞지 않고 오류
    let half = [&base[..], &[("KIWOOM_REAL_APP_KEY", "ra")]].concat();
    assert!(cfg(&half).unwrap_err().to_string().contains("KIWOOM_REAL_SECRET_KEY"));
    assert!(cfg(&[]).is_err());
}

#[test]
fn rejections_are_classified() {
    let kind = |code, msg: &str| tossinvest_core::http::kind(&rejected("ka10001", code, msg).into());
    assert_eq!(kind(5, "[1700:허용된 요청 개수를 초과하였습니다]"), ErrorKind::RateLimited);
    assert_eq!(kind(8005, "Token이 유효하지 않습니다"), ErrorKind::Unauthorized);
    assert_eq!(kind(3, "주문번호 1700"), ErrorKind::Other);
    assert_eq!(kind(3, "주문가능금액을 초과"), ErrorKind::Other);
}

#[test]
fn account_events_register_one_empty_item_and_survive_reconnect() {
    let (cmd, mut rx) = mpsc::unbounded_channel();
    Realtime { cmd, halt: watch::channel(false).0 }.register_account("1", &["00", "04"]);
    let Some(Cmd::Register { grp, items, types }) = rx.try_recv().ok() else { panic!("등록 명령이 없음") };
    let sent: Value = serde_json::from_str(&requests("REG", &grp, &items, &types)[0]).unwrap();
    assert_eq!(sent["data"], json!([{"item": [""], "type": ["00", "04"]}]));
    let mut subs = Subs::new();
    subs_add(&mut subs, &grp, &items, &types);
    assert_eq!(reregister_requests(&subs).len(), 2, "재접속 때도 항목마다 다시 등록");
}

#[test]
fn domestic_hours_use_the_domestic_feed() {
    let at = |s: &str| us_first(tossinvest_core::date::unix(s).unwrap() as u64);
    // 2026-12-28은 월요일
    assert!(at("2026-12-28T07:59:59+09:00") && !at("2026-12-28T08:00:00+09:00"));
    assert!(!at("2026-12-28T19:59:59+09:00") && at("2026-12-28T20:00:00+09:00"));
    assert!(at("2026-12-27T10:00:00+09:00"), "일요일");
}

/// 로그인 응답을 주지 않는 서버: 접속하던 중에 쉬어도 연결이 바로 닫히고, 다시 접속하면 등록을 복구한다
#[tokio::test]
async fn paused_client_stays_off_until_reconnect() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let server = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("ws://{}/", server.local_addr().unwrap());
    let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: false, detect_server: false };
    let tokens = TokenManager::new(cfg);
    *tokens.cur.lock().await = Some(Token { token: "t".into(), expires_at: u64::MAX / 2 });
    let (rt, mut ev) = Realtime::spawn_paused(tokens, &url);
    rt.register("1", &["005930"], &["0B"]);
    let quiet = Duration::from_millis(200);
    assert!(timeout(quiet, server.accept()).await.is_err(), "쉬는 동안에는 접속하지 않음");

    rt.reconnect();
    let mut ws = tokio_tungstenite::accept_async(server.accept().await.unwrap().0).await.unwrap();
    assert!(ws.next().await.unwrap().unwrap().to_text().unwrap().contains("LOGIN"));
    rt.pause();
    assert!(!matches!(timeout(LOGIN_TIMEOUT / 2, ws.next()).await.unwrap(), Some(Ok(Message::Text(_)))));
    assert!(timeout(quiet, server.accept()).await.is_err());

    rt.reconnect();
    let mut ws = tokio_tungstenite::accept_async(server.accept().await.unwrap().0).await.unwrap();
    ws.next().await.unwrap().unwrap();
    ws.send(Message::Text(r#"{"trnm":"LOGIN","return_code":0}"#.into())).await.unwrap();
    assert!(ws.next().await.unwrap().unwrap().to_text().unwrap().contains("005930"));
    assert!(matches!(ev.recv().await, Some(Event::Connected)), "쉬는 것은 끊김으로 알리지 않음");
    drop(rt);
    assert!(timeout(LOGIN_TIMEOUT / 2, ev.recv()).await.unwrap().is_none(), "핸들을 버리면 작업이 끝남");
}

#[test]
fn expires_dt_is_kst() {
    // 2024-11-07 08:37:13 KST = 2024-11-06 23:37:13 UTC
    assert_eq!(parse_expires_dt("20241107083713"), Some(1_730_936_233));
    assert_eq!(parse_expires_dt("19700101090000"), Some(0));
    assert_eq!(parse_expires_dt("2024110708371"), None);
    assert_eq!(parse_expires_dt("2024131708371x"), None);
    assert_eq!(parse_expires_dt("20241307083713"), None);
}

#[test]
fn token_response() {
    let v = json!({"expires_dt": "20241107083713", "token_type": "bearer", "token": "abc", "return_code": 0, "return_msg": "정상"});
    assert_eq!(parse_token_response(&v, 0).unwrap(), Token { token: "abc".into(), expires_at: 1_730_936_233 });
    let bad = json!({"return_code": 3, "return_msg": "앱키 오류"});
    assert!(parse_token_response(&bad, 0).unwrap_err().to_string().contains("앱키 오류"));
    // 만료시각이 없으면 6시간으로
    let no_exp = json!({"token": "x", "return_code": "0"});
    assert_eq!(parse_token_response(&no_exp, 100).unwrap().expires_at, 100 + 6 * 3600);
}

#[test]
fn refresh_timing() {
    let t = Token { token: "x".into(), expires_at: 10_000 };
    let m = TOKEN_REFRESH_MARGIN.as_secs();
    assert!(fresh(&t, 10_000 - m - 1));
    assert!(!fresh(&t, 10_000 - m));
    assert_eq!(until_refresh(&t, 10_000 - m - 5), Duration::from_secs(5));
    assert_eq!(until_refresh(&t, 20_000), Duration::ZERO);
}

#[tokio::test]
async fn invalidate_only_drops_the_matching_token() {
    let m = TokenManager::new(Config { app_key: "k".into(), secret_key: "s".into(), mock: true, detect_server: false });
    *m.cur.lock().await = Some(Token { token: "new".into(), expires_at: unix_now() + 3600 });
    m.invalidate("old").await;
    assert_eq!(m.get().await.unwrap().token, "new", "다른 작업이 받은 새 토큰은 유지, 네트워크 안 탐");
    m.invalidate("new").await;
    assert!(m.current().await.is_none());
}

#[test]
fn subscriptions_survive_reconnect() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut subs = Subs::new();
    subs_add(&mut subs, "1", &s(&["001", "101"]), &s(&["0J"]));
    subs_add(&mut subs, "2", &s(&["005930"]), &s(&["0B", "0D"]));
    subs_remove(&mut subs, "2", &s(&["005930"]), &s(&["0D"]));
    let msgs: Vec<Value> = reregister_requests(&subs).iter().map(|m| serde_json::from_str(m).unwrap()).collect();
    assert_eq!(
        msgs,
        vec![
            json!({"trnm": "REG", "grp_no": "1", "refresh": "1", "data": [{"item": ["001", "101"], "type": ["0J"]}]}),
            json!({"trnm": "REG", "grp_no": "2", "refresh": "1", "data": [{"item": ["005930"], "type": ["0B"]}]}),
        ]
    );
    subs_remove(&mut subs, "2", &s(&["005930"]), &s(&["0B"]));
    assert!(!subs.contains_key("2"));
}

#[test]
fn large_registrations_are_split() {
    let items: Vec<String> = (0..250).map(|i| format!("{i:06}")).collect();
    let msgs = requests("REG", "1", &items, &["0B".to_string()]);
    assert_eq!(msgs.len(), 3);
    let rm = requests("REMOVE", "1", &items[..1], &["0B".to_string()]);
    let us: Value =
        serde_json::from_str(&requests("REG", "2", &[us_item("ND", "NVDA")], &["FT".to_string()])[0]).unwrap();
    assert_eq!(us["data"][0]["item"], json!([{"jmcode": "NVDA", "stex_tp": "ND"}]));
    assert!(!rm[0].contains("refresh"));
}

#[test]
fn real_messages() {
    let v = json!({"trnm": "REAL", "data": [
        {"type": "0J", "name": "업종지수", "item": "001", "values": {"10": "-2450.12", "11": "-12.30", "20": "101500"}}
    ]});
    let r = parse_real(&v);
    assert_eq!(r.len(), 1);
    assert_eq!((r[0].kind.as_str(), r[0].item.as_str()), ("0J", "001"));
    assert_eq!(r[0].values["10"], "-2450.12");
    assert!(parse_real(&json!({"trnm": "REAL"})).is_empty());
}

/// 가짜 키움 서버: 로그인 확인 → PING 에코 확인 → REG 확인 → REAL 전송 → 첫 연결은 끊음.
/// 재접속 때 같은 등록이 다시 오는지 본다.
#[tokio::test]
async fn reconnects_and_reregisters_against_fake_server() {
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        for round in 0..2 {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(sock).await.unwrap();
            let login: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(login, json!({"trnm": "LOGIN", "token": "tok"}));
            ws.send(Message::Text(json!({"trnm": "LOGIN", "return_code": 0, "return_msg": ""}).to_string().into()))
                .await
                .unwrap();
            let ping = json!({"trnm": "PING", "n": round}).to_string();
            ws.send(Message::Text(ping.clone().into())).await.unwrap();
            // PING 에코와 REG가 온다 (순서는 상관없음)
            for _ in 0..2 {
                let m = ws.next().await.unwrap().unwrap().to_text().unwrap().to_string();
                let v: Value = serde_json::from_str(&m).unwrap();
                if v["trnm"] == "PING" {
                    assert_eq!(m, ping, "PING은 받은 그대로 돌려보낸다");
                }
                seen_tx.send(v["trnm"].as_str().unwrap().to_string()).unwrap();
                if v["trnm"] == "REG" {
                    seen_tx.send(v["data"][0]["item"].to_string()).unwrap();
                }
            }
            let real = json!({"trnm": "REAL", "data": [{"type": "0J", "name": "업종지수", "item": "001", "values": {"10": format!("{round}")}}]});
            ws.send(Message::Text(real.to_string().into())).await.unwrap();
            if round == 0 {
                drop(ws); // 강제로 끊음
            } else {
                let _ = ws.next().await; // 클라이언트가 닫을 때까지
            }
        }
    });

    let m = TokenManager::new(Config { app_key: "k".into(), secret_key: "s".into(), mock: true, detect_server: false });
    *m.cur.lock().await = Some(Token { token: "tok".into(), expires_at: unix_now() + 3600 });
    let (rt, mut rx) = Realtime::spawn(m, &url);
    rt.register("1", &["001", "101"], &["0J"]);

    let mut reals = Vec::new();
    let mut connects = 0;
    while reals.len() < 2 {
        match timeout(Duration::from_secs(10), rx.recv()).await.expect("시간 초과").unwrap() {
            Event::Connected => connects += 1,
            Event::Real(r) => reals.push(r.values["10"].clone()),
            Event::Disconnected(_) | Event::Notice(_) | Event::Replaced(_) => {}
        }
    }
    rt.shutdown();
    assert_eq!(reals, ["0", "1"]);
    assert_eq!(connects, 2);
    let mut seen = Vec::new();
    while let Ok(s) = seen_rx.try_recv() {
        seen.push(s);
    }
    assert_eq!(seen.iter().filter(|s| *s == "PING").count(), 2);
    assert_eq!(seen.iter().filter(|s| *s == r#"["001","101"]"#).count(), 2, "재접속 때 다시 등록: {seen:?}");
}

/// 서버가 "Bye"로 닫으면(같은 키로 다른 접속) 다시 접속하지 않고 멈췄다가, reconnect()로만 다시 접속
#[tokio::test]
async fn stops_when_replaced_until_reconnect() {
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;
    use tokio_tungstenite::tungstenite::protocol::{frame::coding::CloseCode, CloseFrame};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (acc_tx, mut acc_rx) = mpsc::unbounded_channel::<u32>();
    tokio::spawn(async move {
        for round in 0..2u32 {
            let (sock, _) = listener.accept().await.unwrap();
            acc_tx.send(round).unwrap();
            let mut ws = accept_async(sock).await.unwrap();
            let _login = ws.next().await;
            ws.send(Message::Text(json!({"trnm": "LOGIN", "return_code": 0}).to_string().into())).await.unwrap();
            if round == 0 {
                let sys = json!({"trnm": "SYSTEM", "code": "R10001", "message": "동일한 App key로 접속이 되었습니다"});
                ws.send(Message::Text(sys.to_string().into())).await.unwrap();
                let bye = CloseFrame { code: CloseCode::Normal, reason: "Bye".into() };
                ws.send(Message::Close(Some(bye))).await.unwrap();
                let _ = ws.next().await;
            } else {
                let _ = ws.next().await;
            }
        }
    });

    let m = TokenManager::new(Config { app_key: "k".into(), secret_key: "s".into(), mock: true, detect_server: false });
    *m.cur.lock().await = Some(Token { token: "tok".into(), expires_at: unix_now() + 3600 });
    let (rt, mut rx) = Realtime::spawn(m, &url);

    assert!(matches!(timeout(Duration::from_secs(10), rx.recv()).await.expect("시간 초과").unwrap(), Event::Connected));
    assert!(
        matches!(timeout(Duration::from_secs(10), rx.recv()).await.expect("시간 초과").unwrap(), Event::Notice(n) if n.contains("R10001"))
    );
    match timeout(Duration::from_secs(10), rx.recv()).await.expect("시간 초과").unwrap() {
        Event::Replaced(r) => assert!(r.contains("동일한 App key"), "{r}"),
        e => panic!("Replaced가 와야 함: {e:?}"),
    }
    // 멈춘 동안은 다시 접속하지 않는다
    assert!(timeout(Duration::from_millis(1500), rx.recv()).await.is_err());
    assert_eq!(acc_rx.try_recv(), Ok(0));
    assert!(acc_rx.try_recv().is_err());
    rt.reconnect();
    assert!(matches!(timeout(Duration::from_secs(10), rx.recv()).await.expect("시간 초과").unwrap(), Event::Connected));
    rt.shutdown();
    assert!(replaced_reason("Bye", None).is_some());
    assert!(replaced_reason("", None).is_none());
}

/// 서버가 키·토큰을 응답에 그대로 돌려줘도 오류 메시지에는 나오지 않는다
#[tokio::test]
async fn errors_never_show_keys_or_tokens() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _ = rustls::crypto::ring::default_provider().install_default();
    let rejected = json!({"return_code": 3, "return_msg": "APPKEY-123 SECRET-456"}).to_string();
    let cases = [
        // 발급이 거절된 응답에는 아직 토큰이 없으므로 키만 돌려준다
        ("400 Bad Request", "APPKEY-123 SECRET-456".to_string()),
        ("200 OK", "APPKEY-123 SECRET-456 TOKEN-789".to_string()), // JSON이 아닌 성공 응답
        ("200 OK", rejected),
    ];
    for (status, body) in cases {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let reply = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let _ = s.read(&mut [0u8; 8192]).await;
                let _ = s.write_all(reply.as_bytes()).await;
            }
        });
        let cfg =
            Config { app_key: "APPKEY-123".into(), secret_key: "SECRET-456".into(), mock: false, detect_server: false };
        let m = TokenManager::with_base(cfg, &base);
        let mut errs = vec![m.get().await.unwrap_err()];
        let tok = Token { token: "TOKEN-789".into(), expires_at: unix_now() + 3600 };
        *m.cur.lock().await = Some(tok);
        errs.push(m.request("ka10001", "/x", &json!({})).await.unwrap_err());
        // 폐기는 해석 못 한 200 응답을 성공으로 볼 수 있어 오류일 때만 확인
        errs.extend(m.revoke().await.err());
        for e in errs {
            let s = format!("{e:#} {e:?}");
            for secret in ["APPKEY-123", "SECRET-456", "TOKEN-789"] {
                assert!(!s.contains(secret), "{status}: {s}");
            }
        }
    }
}

#[test]
fn config_debug_hides_secrets() {
    let c = Config { app_key: "APPKEY123".into(), secret_key: "SECRET456".into(), mock: false, detect_server: false };
    let s = format!("{c:?}");
    assert!(!s.contains("APPKEY123") && !s.contains("SECRET456"));
}
