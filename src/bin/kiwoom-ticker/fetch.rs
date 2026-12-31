//! 호가 화면에 쓸 REST 조회: 종목명·기준가·현재 호가, 미국주식 거래소 찾기

use serde_json::{json, Value};
use tokio::sync::mpsc;
use tossinvest_brokers::kiwoom::{is_kr_code, is_no_symbol, split_us, us_snapshot_found, TokenManager, US_EXCHANGES};
use tossinvest_brokers::kiwoom_rest::{read, short_err};

pub enum Rest {
    Info(String, Value),
    Snapshot(String, Value),
    /// 미국주식: 찾은 거래소와 10호가 응답 (종목명·현재가 포함)
    Us(String, String, Value),
    Error(String),
}

/// 종목명·기준가와 현재 호가를 차례로 받아 보낸다 (실패해도 실시간은 계속). `codes`는 (화면 종목, 조회할 이름).
/// 미국주식은 거래소를 모르면 나스닥·뉴욕·아멕스 순서로 물어 찾는다
pub async fn fetch_quotes(tokens: TokenManager, codes: Vec<(String, String)>, tx: mpsc::UnboundedSender<Rest>) {
    for (arg, query) in codes {
        if is_kr_code(&arg) {
            let body = json!({ "stk_cd": arg });
            match read(&tokens, "ka10001", "/api/dostk/stkinfo", &body).await {
                Ok(v) => drop(tx.send(Rest::Info(arg.clone(), v))),
                Err(e) => drop(tx.send(Rest::Error(format!("{arg} 기본정보: {e:#}")))),
            }
            match read(&tokens, "ka10004", "/api/dostk/mrkcond", &body).await {
                Ok(v) => drop(tx.send(Rest::Snapshot(arg.clone(), v))),
                Err(e) => drop(tx.send(Rest::Error(format!("{arg} 호가: {e:#}")))),
            }
            continue;
        }
        let Some((fixed, sym)) = split_us(&query) else { continue };
        let tries: Vec<&str> = fixed.map_or(US_EXCHANGES.to_vec(), |x| vec![x]);
        // 거래소마다 결과: Some(Ok) 찾음, Some(Err(msg)) 오류, None 없음(1903 등)
        let mut tried = Vec::new();
        let mut found = false;
        for x in tries {
            let body = json!({ "stex_tp": x, "stk_cd": sym });
            match read(&tokens, "usa20101", "/api/us/mrkcond", &body).await {
                Ok(v) if us_snapshot_found(&v) || fixed.is_some() => {
                    let _ = tx.send(Rest::Us(arg.clone(), x.to_string(), v));
                    found = true;
                    break;
                }
                Ok(_) => tried.push((x, None)),
                Err(e) => {
                    let msg = format!("{e:#}");
                    tried.push((x, (!is_no_symbol(&msg)).then_some(msg)));
                }
            }
        }
        if found {
            continue;
        }
        // 호가 조회는 못 했어도 '없음'이 아닌 거래소가 있으면 거기로 실시간은 등록해 본다
        if let Some((x, _)) = tried.iter().find(|(_, e)| e.is_some()) {
            let _ = tx.send(Rest::Us(arg.clone(), x.to_string(), Value::Null));
        }
        let why = tried
            .iter()
            .map(|(x, e)| match e {
                Some(msg) => format!("{x} {}", short_err(msg)),
                None => format!("{x} 없음"),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = tx.send(Rest::Error(format!("{sym} 미국 호가 조회 실패: {why}")));
    }
}
