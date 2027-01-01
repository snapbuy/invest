//! 요청 본문 만들기와 전송
//!
//! TR (`/uapi/domestic-stock/v1/trading`): `TTTC0012U` 현금 매수 · `TTTC0011U` 현금 매도 · `TTTC0013U` 정정취소.
//!
//! 전송은 [`send`] 하나로 모으고 공통 안전 규칙(`tossinvest_core::order_safety`)을 따른다. 처리되지 않은 것이 확실한
//! 거절([`Rejected::is_certain`])만 실패로 단정하고, 그 밖의 오류는 불명으로 기록한다.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tossinvest_brokers::kis::{account::Account, output, Kis, Rejected, TokenFailed};
use tossinvest_core::http::ApiError;
use tossinvest_core::order_safety::{from_status, from_transport, submit, Action, Intent, Journal, Outcome};

use super::args::{Req, Side};
use crate::{text, Broker};

/// 보낼 주문 요청 하나
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    tr_id: &'static str,
    path: &'static str,
    pub(super) body: Value,
}

pub fn order_call(r: &Req, a: &Account, qty: u64) -> Call {
    let sell = r.side == Side::Sell;
    Call {
        tr_id: if sell { "TTTC0011U" } else { "TTTC0012U" },
        path: "domestic-stock/v1/trading/order-cash",
        body: json!({
            "CANO": a.cano, "ACNT_PRDT_CD": a.product, "PDNO": r.symbol, "ORD_DVSN": r.ord_dvsn(),
            "ORD_QTY": qty.to_string(), "ORD_UNPR": r.price.as_deref().unwrap_or("0"),
            "EXCG_ID_DVSN_CD": r.exchange, "SLL_TYPE": if sell { "01" } else { "" }, "CNDT_PRIC": "",
        }),
    }
}

/// 미체결 한 줄 → 잔량 전부 취소 요청
pub fn cancel_call(o: &Value, a: &Account) -> Call {
    let or = |k: &str, default: &'static str| match text(o, k) {
        "" => default.to_string(),
        s => s.to_string(),
    };
    Call {
        tr_id: "TTTC0013U",
        path: "domestic-stock/v1/trading/order-rvsecncl",
        body: json!({
            "CANO": a.cano, "ACNT_PRDT_CD": a.product, "KRX_FWDG_ORD_ORGNO": text(o, "ord_gno_brno"),
            "ORGN_ODNO": text(o, "odno"), "ORD_DVSN": or("ord_dvsn_cd", "00"), "RVSE_CNCL_DVSN_CD": "02",
            "ORD_QTY": "0", "ORD_UNPR": "0", "QTY_ALL_ORD_YN": "Y", "EXCG_ID_DVSN_CD": or("excg_id_dvsn_cd", "KRX"),
        }),
    }
}

/// 주문을 기록하고 한 번 보낸 뒤 새 주문번호를 돌려준다. 다시 보내지 않는다
/// (토큰 무효만 예외: 인증에서 막혀 주문이 처리되지 않은 경우라 [`Kis::post`]가 한 번 더 보냄)
pub async fn send(
    b: &mut Broker,
    j: &Journal,
    action: Action,
    symbol: &str,
    summary: String,
    call: &Call,
) -> Result<String> {
    let account = Some(b.account.id());
    let intent = Intent { action, symbol: symbol.to_string(), account, summary, body: call.body.clone() };
    submit(j, &intent, deliver(&mut b.kis, call)).await
}

async fn deliver(kis: &mut Kis, call: &Call) -> Outcome {
    match kis.post(call.path, call.tr_id, &call.body).await {
        // 주문은 ODNO, 정정취소는 odno로 온다는 설명이 있어 둘 다 본다
        Ok(v) => match ["ODNO", "odno"].map(|k| text(output(&v), k)).into_iter().find(|n| !n.is_empty()) {
            Some(no) => Outcome::Accepted(no.to_string()),
            None => Outcome::Unknown(anyhow!("응답에 주문번호 없음: {}", text(&v, "msg1"))),
        },
        Err(e) if e.is::<TokenFailed>() => Outcome::NotSent(e),
        Err(e) => match (e.downcast_ref::<Rejected>().map(Rejected::is_certain), e.downcast_ref::<ApiError>()) {
            (Some(true), _) => Outcome::Rejected(e),
            (Some(false), _) => Outcome::Unknown(e),
            (None, Some(a)) => from_status(a.status, "", e),
            (None, None) => from_transport(e),
        },
    }
}

/// 보낼 요청을 출력한다. 화면을 남에게 보여 줄 수 있어 계좌번호는 가린다
pub fn print_dry_run(c: &Call, a: &Account) -> Result<()> {
    println!("\n[dry-run] 전송하지 않음. 보낼 요청 (계좌번호는 가림):\n{}", shown(c, a)?);
    Ok(())
}

fn shown(c: &Call, a: &Account) -> Result<String> {
    let mut body = c.body.clone();
    body["CANO"] = json!(format!("{}****", &a.cano[..4]));
    Ok(format!("POST /uapi/{} (tr_id {})\n{}", c.path, c.tr_id, serde_json::to_string_pretty(&body)?))
}

#[cfg(test)]
mod tests {
    use super::{super::args::tests::req, *};

    fn account() -> Account {
        Account::parse("12345678-01").unwrap()
    }

    #[test]
    fn bodies_match_kis_spec() {
        let c = order_call(&req(Side::Buy, "005930 10 -p 70000"), &account(), 10);
        assert_eq!((c.tr_id, c.path), ("TTTC0012U", "domestic-stock/v1/trading/order-cash"));
        assert_eq!(
            c.body,
            json!({"CANO": "12345678", "ACNT_PRDT_CD": "01", "PDNO": "005930", "ORD_DVSN": "00", "ORD_QTY": "10",
                "ORD_UNPR": "70000", "EXCG_ID_DVSN_CD": "KRX", "SLL_TYPE": "", "CNDT_PRIC": ""})
        );
        let c = order_call(&req(Side::Sell, "005930 all --exchange sor"), &account(), 3);
        assert_eq!((c.tr_id, &c.body["ORD_DVSN"], &c.body["ORD_UNPR"]), ("TTTC0011U", &json!("01"), &json!("0")));
        assert_eq!((&c.body["EXCG_ID_DVSN_CD"], &c.body["SLL_TYPE"]), (&json!("SOR"), &json!("01")));
        assert!(!shown(&c, &account()).unwrap().contains("12345678"));
    }

    #[test]
    fn cancel_points_at_the_original_order() {
        let o = json!({"ord_gno_brno": "06010", "odno": "0000138", "ord_dvsn_cd": "01", "excg_id_dvsn_cd": "NXT"});
        assert_eq!(
            cancel_call(&o, &account()).body,
            json!({"CANO": "12345678", "ACNT_PRDT_CD": "01", "KRX_FWDG_ORD_ORGNO": "06010", "ORGN_ODNO": "0000138",
                "ORD_DVSN": "01", "RVSE_CNCL_DVSN_CD": "02", "ORD_QTY": "0", "ORD_UNPR": "0", "QTY_ALL_ORD_YN": "Y",
                "EXCG_ID_DVSN_CD": "NXT"})
        );
    }
}
