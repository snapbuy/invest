//! 요청 본문 만들기와 전송
//!
//! 전송은 [`send`] 하나로 모으고 공통 안전 규칙(`tossinvest_core::order_safety`)을 따른다. 서버가 거절했다고 답한
//! 경우([`Rejected`])만 실패로 단정하고, 그 밖의 오류(타임아웃, 끊김, 5xx, 알 수 없는 응답)는 불명으로 기록한다.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tossinvest_brokers::kiwoom::{Rejected, TokenManager};
use tossinvest_core::http::ApiError;
use tossinvest_core::order_safety::{from_status, from_transport, submit, Action, Intent, Journal, Outcome};

use super::args::{Req, Side};
use crate::api::{kr_code, text};

const KR_ORDR: &str = "/api/dostk/ordr";
const US_ORDR: &str = "/api/us/ordr";

/// 보낼 주문 요청 하나
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    api_id: &'static str,
    path: &'static str,
    pub(super) body: Value,
}

/// `us`는 (거래소, 티커)
pub fn order_call(r: &Req, us: Option<(&str, &str)>, qty: u64) -> Call {
    let price = r.price.as_deref().unwrap_or("");
    let market = r.price.is_none();
    match us {
        None => Call {
            api_id: if r.side == Side::Buy { "kt10000" } else { "kt10001" },
            path: KR_ORDR,
            body: json!({
                "dmst_stex_tp": r.exchange, "stk_cd": r.symbol, "ord_qty": qty.to_string(), "ord_uv": price,
                "trde_tp": if market { "3" } else { "0" }, "cond_uv": "",
            }),
        },
        Some((x, sym)) => {
            let mut body = json!({
                "stex_tp": x, "stk_cd": sym, "ord_qty": qty.to_string(), "ord_uv": price,
                "trde_tp": if market { "03" } else { "00" },
            });
            if r.side == Side::Sell {
                body["stop_pric"] = json!("");
            }
            Call { api_id: if r.side == Side::Buy { "ust20000" } else { "ust20001" }, path: US_ORDR, body }
        }
    }
}

/// 국내 미체결 한 줄 → 잔량 전부 취소 요청
pub fn kr_cancel_call(o: &Value) -> Call {
    let exchange = match (text(o, "sor_yn"), text(o, "stex_tp")) {
        ("Y", _) => "SOR",
        (_, "1") => "KRX",
        (_, "2") => "NXT",
        _ => "SOR",
    };
    Call {
        api_id: "kt10003",
        path: KR_ORDR,
        body: json!({"dmst_stex_tp": exchange, "orig_ord_no": text(o, "ord_no"),
            "stk_cd": kr_code(text(o, "stk_cd")), "cncl_qty": "0"}),
    }
}

pub fn us_cancel_call(o: &Value, exchange: &str) -> Call {
    Call {
        api_id: "ust20003",
        path: US_ORDR,
        body: json!({"orig_ord_no": text(o, "ord_no"), "stex_tp": exchange, "stk_cd": text(o, "stk_cd")}),
    }
}

/// 주문을 기록하고 한 번 보낸 뒤 새 주문번호를 돌려준다. 다시 보내지 않는다
/// (토큰 무효 8005만 예외: 인증에서 막혀 주문이 처리되지 않은 경우라 [`TokenManager`]가 한 번 더 보냄)
pub async fn send(
    t: &TokenManager,
    j: &Journal,
    action: Action,
    symbol: &str,
    summary: String,
    call: &Call,
) -> Result<String> {
    let intent = Intent { action, symbol: symbol.to_string(), account: None, summary, body: call.body.clone() };
    submit(j, &intent, deliver(t, call)).await
}

async fn deliver(t: &TokenManager, call: &Call) -> Outcome {
    // 토큰 갱신이 필요하면 먼저. 여기서 실패하면 주문은 나가지 않은 것
    if let Err(e) = t.get().await {
        return Outcome::NotSent(e);
    }
    match t.request(call.api_id, call.path, &call.body).await {
        Ok(v) => match text(&v, "ord_no") {
            "" => Outcome::Unknown(anyhow!("응답에 주문번호 없음: {}", text(&v, "return_msg"))),
            no => Outcome::Accepted(no.to_string()),
        },
        Err(e) => match (e.downcast_ref::<Rejected>().map(|r| r.msg.contains("1999")), e.downcast_ref::<ApiError>()) {
            // 1999: 서버의 예기치 못한 오류라 처리 여부를 알 수 없음
            (Some(true), _) => Outcome::Unknown(e),
            (Some(false), _) => Outcome::Rejected(e),
            (None, Some(a)) => from_status(a.status, "", e),
            (None, None) => from_transport(e),
        },
    }
}

pub fn print_dry_run(c: &Call) -> Result<()> {
    println!(
        "\n[dry-run] 전송하지 않음. 보낼 요청:\nPOST {} (api-id {})\n{}",
        c.path,
        c.api_id,
        serde_json::to_string_pretty(&c.body)?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use tossinvest_brokers::kiwoom::Config;

    use super::{super::args::tests::req, *};
    use crate::{
        mock_http::{MockServer, Reply},
        order_rules::{check_all, Cli, TempDir, TIMEOUT},
    };

    #[test]
    fn bodies_match_kiwoom_spec() {
        let c = order_call(&req(Side::Buy, "005930 10 -p 70000"), None, 10);
        assert_eq!((c.api_id, c.path), ("kt10000", "/api/dostk/ordr"));
        assert_eq!(
            c.body,
            json!({"dmst_stex_tp": "KRX", "stk_cd": "005930", "ord_qty": "10", "ord_uv": "70000", "trde_tp": "0", "cond_uv": ""})
        );
        let c = order_call(&req(Side::Sell, "005930 1 --exchange sor"), None, 1);
        assert_eq!((c.api_id, &c.body["trde_tp"], &c.body["ord_uv"]), ("kt10001", &json!("3"), &json!("")));
        assert_eq!(c.body["dmst_stex_tp"], "SOR");

        let c = order_call(&req(Side::Buy, "nvda 10 -p 213.04"), Some(("ND", "NVDA")), 10);
        assert_eq!((c.api_id, c.path), ("ust20000", "/api/us/ordr"));
        assert_eq!(
            c.body,
            json!({"stex_tp": "ND", "stk_cd": "NVDA", "ord_qty": "10", "ord_uv": "213.04", "trde_tp": "00"})
        );
        let c = order_call(&req(Side::Sell, "NY:IBM all"), Some(("NY", "IBM")), 3);
        assert_eq!(c.api_id, "ust20001");
        assert_eq!(
            c.body,
            json!({"stex_tp": "NY", "stk_cd": "IBM", "ord_qty": "3", "ord_uv": "", "stop_pric": "", "trde_tp": "03"})
        );
    }

    struct Kiwoom;

    impl Cli for Kiwoom {
        const BUY: &'static str = "kt10000";
        const SELL: &'static str = "kt10001";
        const CANCEL: &'static str = "kt10003";

        fn prepare(s: &MockServer) {
            s.on("POST /oauth2/token", [token()]);
        }

        fn accepted() -> (Reply, &'static str) {
            (Reply::json(200, json!({"ord_no": "0000138", "return_code": 0})), "0000138")
        }

        fn rejected() -> Reply {
            Reply::json(200, json!({"return_code": 20, "return_msg": "증거금 부족"}))
        }

        fn own_unclear() -> Vec<(&'static str, Reply)> {
            vec![
                ("return_code가 있는 500", Reply::json(500, json!({"return_code": 1, "return_msg": "x"}))),
                ("1999", Reply::json(200, json!({"return_code": 1, "return_msg": "[1999:예기치 못한 에러]"}))),
            ]
        }

        async fn send(base: &str, j: &Journal, action: Action, symbol: &str, qty: u64) -> Result<String> {
            let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: false, detect_server: false };
            let t = TokenManager::with_base_timeout(cfg, base, TIMEOUT);
            let call = match action {
                Action::Cancel => kr_cancel_call(&json!({"ord_no": "0000138", "stk_cd": symbol, "stex_tp": "1"})),
                Action::Buy => order_call(&req(Side::Buy, &format!("{symbol} 1")), None, qty),
                Action::Sell => order_call(&req(Side::Sell, &format!("{symbol} 1")), None, qty),
            };
            send(&t, j, action, symbol, "테스트".into(), &call).await
        }
    }

    fn token() -> Reply {
        Reply::json(200, json!({"return_code": 0, "token": "tok", "expires_dt": "20991231235959"}))
    }

    #[tokio::test]
    async fn follows_the_shared_order_rules() {
        check_all::<Kiwoom>().await;
    }

    #[tokio::test]
    async fn invalid_token_is_the_only_automatic_resend() {
        let s = MockServer::start().await;
        let d = TempDir::new();
        let j = Journal::at(&d.0, "kiwoom-order", "status");
        s.on("POST /oauth2/token", [token()]);
        s.on("kt10000", [Reply::json(200, json!({"return_code": 8005, "return_msg": "Token"})), Kiwoom::accepted().0]);
        Kiwoom::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap();
        let sent = s.requests("kt10000");
        assert_eq!((sent.len(), sent[0].json()), (2, sent[1].json()));
        assert_eq!(sent[0].header("authorization"), "Bearer tok");
        assert_eq!(j.records().unwrap().len(), 1);
    }
}
