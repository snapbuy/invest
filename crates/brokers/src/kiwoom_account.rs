//! 키움 계좌의 예수금·잔고 조회(연속조회·호출 한도 재시도)와 응답 값 해석. 읽기만 하고 주문은 여기 넣지 않는다

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use crate::account::{Balance, Position};
use crate::kiwoom::{self, Rejected, TokenManager};
use crate::kiwoom_rest::read_page;

pub const KR_ACNT: &str = "/api/dostk/acnt";
pub const US_ACNT: &str = "/api/us/acnt";
/// 연속조회 최대 페이지 (무한 반복 방지)
const MAX_PAGES: usize = 20;

/// 미국 계좌 TR은 내역이 없으면 빈 목록 대신 코드 20으로 거절한다:
/// `[2000](571758:조회내역이 없습니다.)`, `[2000](571758:해당 계좌의미체결내역이 없습니다.)`.
/// 코드 20은 다른 오류에도 쓰일 수 있어 안쪽 번호와 문구까지 맞을 때만 '없음'으로 본다
fn is_no_rows(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Rejected>()
        .is_some_and(|r| r.code == 20 && r.msg.contains("(571758:") && r.msg.contains("내역이 없습니다"))
}

/// '내역 없음' 거절을 빈 `result_list`로 바꾼다. 다른 오류는 그대로 둔다
pub fn no_rows_as_empty(r: Result<Value>) -> Result<Value> {
    match r {
        Err(e) if is_no_rows(&e) => Ok(json!({"result_list": []})),
        r => r,
    }
}

/// TR 한 번 (연속조회면 `list` 배열을 이어 붙임). 호출 한도에 걸리면 조금 쉬었다가 다시
pub async fn query(tokens: &TokenManager, id: &str, path: &str, body: Value, list: &str) -> Result<Value> {
    let mut out: Option<Value> = None;
    let mut next: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let (page, more) = match read_page(tokens, id, path, &body, next.as_deref()).await {
            // 이어받는 중이면 다음 쪽이 없다는 뜻이므로 앞에서 받은 줄을 돌려준다
            Err(e) if is_no_rows(&e) && out.is_some() => (Value::Null, None),
            r => r?,
        };
        match &mut out {
            None => out = Some(page),
            Some(first) => append_rows(first, page, list),
        }
        next = more;
        if next.is_none() || list.is_empty() {
            return out.ok_or_else(|| anyhow!("키움 {id}: 빈 응답"));
        }
    }
    bail!("키움 {id}: {MAX_PAGES}쪽이 넘어 전부 받지 못했습니다")
}

fn append_rows(first: &mut Value, mut page: Value, list: &str) {
    if let Value::Array(rows) = page[list].take() {
        match &mut first[list] {
            Value::Array(all) => all.extend(rows),
            slot => *slot = Value::Array(rows),
        }
    }
}

pub async fn kr_cash(t: &TokenManager) -> Result<Value> {
    query(t, "kt00001", KR_ACNT, json!({"qry_tp": "3"}), "").await
}

pub async fn kr_holdings(t: &TokenManager) -> Result<Value> {
    query(t, "kt00018", KR_ACNT, json!({"qry_tp": "1", "dmst_stex_tp": "KRX"}), "acnt_evlt_remn_indv_tot").await
}

pub async fn us_cash(t: &TokenManager) -> Result<Value> {
    query(t, "ust21110", US_ACNT, json!({}), "result_list").await
}

pub async fn us_holdings(t: &TokenManager) -> Result<Value> {
    query(t, "ust21070", US_ACNT, json!({"stex_tp": "", "stk_cd": ""}), "result_list").await
}

/// 키움 숫자 문자열 ("-00000000196888", "+74100", "1,507.70") → 수. 비었거나 숫자가 아니면 None
pub fn num(v: &Value) -> Option<f64> {
    kiwoom::num(v.as_str()?)
}

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("").trim()
}

/// 국내 "A005930" → "005930"
pub fn kr_code(s: &str) -> &str {
    match s.as_bytes() {
        [b'A' | b'J' | b'Q', rest @ ..] if rest.len() == 6 => &s[1..],
        _ => s,
    }
}

/// 응답의 목록. 목록이 아예 없으면 응답을 읽지 못한 것이라, 0건으로 보지 않고 에러를 낸다
pub fn rows<'a>(v: &'a Value, list: &str) -> Result<&'a [Value]> {
    v[list].as_array().map(Vec::as_slice).ok_or_else(|| anyhow!("응답에 {list} 목록이 없어 읽지 못했습니다"))
}

/// 잔고(`kt00018`·`ust21070`)의 종목 줄. 목록이 없어도 총평가금액이 0이면 보유 종목이 없는 것으로 본다
pub fn holding_rows(v: &Value, us: bool) -> Result<&[Value]> {
    match rows(v, if us { "result_list" } else { "acnt_evlt_remn_indv_tot" }) {
        Err(_) if num(&v["tot_evlt_amt"]) == Some(0.0) => Ok(&[]),
        r => r,
    }
}

/// 국내(`kt00018`)·미국(`ust21070`) 잔고 → 보유 종목. 수량이 0이거나 코드가 없는 줄은 빼고, 금액을 모르면 에러
pub fn parse_positions(v: &Value, us: bool) -> Result<Vec<Position>> {
    let [name, qty, price] =
        if us { ["frgn_stk_nm", "poss_qty", "now_pric"] } else { ["stk_nm", "rmnd_qty", "cur_prc"] };
    let mut out = Vec::new();
    for r in holding_rows(v, us)? {
        let symbol = if us { text(r, "stk_cd") } else { kr_code(text(r, "stk_cd")) }.to_string();
        let n = num(&r[qty]);
        if symbol.is_empty() || n == Some(0.0) {
            continue;
        }
        let value = num(&r["evlt_amt"]).or_else(|| Some(n? * num(&r[price])?.abs()));
        let value = value.ok_or_else(|| anyhow!("키움 {symbol} 평가금액을 읽지 못했습니다"))?;
        let name = Some(text(r, name)).filter(|s| !s.is_empty()).unwrap_or(&symbol).to_string();
        out.push(Position { symbol, name, usd: us, value });
    }
    Ok(out)
}

/// 원화 예수금. 이미 체결된 매매 대금까지 반영한 D+2 추정예수금을 쓴다 (잔고에는 체결이 바로 반영되므로)
pub(crate) fn krw_cash(v: &Value) -> Option<f64> {
    num(&v["d2_entra"]).or_else(|| num(&v["entr"]))
}

/// 달러 예수금. 달러 줄이 없으면 0
pub(crate) fn usd_cash(v: &Value) -> Option<f64> {
    let rows = v["result_list"].as_array()?;
    match rows.iter().find(|r| text(r, "crnc_code") == "USD") {
        Some(r) => num(&r["fc_entra"]),
        None => Some(0.0),
    }
}

/// 신용으로 산 종목이 있는지
pub(crate) fn has_credit(v: &Value) -> bool {
    let rows = v["acnt_evlt_remn_indv_tot"].as_array().into_iter().flatten();
    rows.into_iter().any(|r| !matches!(text(r, "crd_tp"), "" | "00"))
}

/// 예수금과 국내·미국 잔고. 해외주식을 신청하지 않은 계좌도 있으므로 일부만 실패하면 나머지를 쓰고 `missing`에 적는다.
/// 두 잔고를 모두 받지 못하면 에러. 소수점 잔고는 키움 REST가 주지 않아 들어가지 않는다
pub async fn fetch_balance(t: &TokenManager) -> Result<Balance> {
    let mut b = Balance { accounts: 1, ..Default::default() };
    let kr = kr_holdings(t).await.and_then(|v| Ok((parse_positions(&v, false)?, has_credit(&v))));
    let us = no_rows_as_empty(us_holdings(t).await).and_then(|v| parse_positions(&v, true));
    if let (Err(e), Err(_)) = (&kr, &us) {
        bail!("키움 잔고 조회 실패: {e:#}");
    }
    match kr {
        Ok((list, credit)) => {
            b.positions.extend(list);
            if credit {
                b.missing.push("키움 신용융자금(빚)".into());
            }
        }
        Err(_) => b.missing.push("키움 국내 종목".into()),
    }
    match us {
        Ok(list) => b.positions.extend(list),
        Err(_) => b.missing.push("키움 미국 종목".into()),
    }
    match kr_cash(t).await.ok().and_then(|v| krw_cash(&v)) {
        Some(x) => b.krw = x,
        None => b.missing.push("키움 원화 현금".into()),
    }
    match no_rows_as_empty(us_cash(t).await).ok().and_then(|v| usd_cash(&v)) {
        Some(x) => b.usd = x,
        None => b.missing.push("키움 달러 현금".into()),
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kiwoom::Config;
    use crate::mock_http::{MockServer, Reply};

    #[test]
    fn pages_are_joined() {
        let mut first = json!({"oso": [{"ord_no": "1"}], "x": "keep"});
        append_rows(&mut first, json!({"oso": [{"ord_no": "2"}]}), "oso");
        assert_eq!(first["oso"].as_array().unwrap().len(), 2);
        append_rows(&mut first, json!({}), "oso");
        assert_eq!((first["oso"].as_array().unwrap().len(), first["x"].as_str()), (2, Some("keep")));
    }

    #[test]
    fn only_no_rows_rejection_becomes_empty() {
        let rejected = |code, msg: &str| -> Result<Value> { Err(kiwoom::rejected("ust21050", code, msg).into()) };
        // 실계좌에서 받은 문구 그대로
        for msg in ["[2000](571758:조회내역이 없습니다.)", "[2000](571758:해당 계좌의미체결내역이 없습니다.)"]
        {
            assert_eq!(no_rows_as_empty(rejected(20, msg)).unwrap(), json!({"result_list": []}));
            assert!(no_rows_as_empty(rejected(1, msg)).is_err());
        }
        for msg in ["해외주식 미신청", "[2000](571758:조회할 수 없습니다.)", "[2000](500000:계좌내역이 없습니다.)"]
        {
            assert!(no_rows_as_empty(rejected(20, msg)).is_err(), "{msg}");
        }
        assert!(no_rows_as_empty(Err(anyhow!("시간 초과"))).is_err());
    }

    fn ok(mut v: Value) -> Reply {
        v["return_code"] = json!(0);
        Reply::json(200, v)
    }

    async fn server() -> (MockServer, TokenManager) {
        let s = MockServer::start().await;
        s.on("POST /oauth2/token", [ok(json!({"token": "t", "expires_dt": "20991231235959"}))])
            .on(
                "kt00018",
                [ok(json!({"acnt_evlt_remn_indv_tot": [
                    {"stk_cd": "A005930", "stk_nm": "삼성전자", "rmnd_qty": "000000000000003", "cur_prc": "-000000059000",
                     "evlt_amt": "000000000177000", "crd_tp": "00"},
                    {"stk_cd": "A000660", "stk_nm": "다판종목", "rmnd_qty": "000000000000000"}]}))],
            )
            .on(
                "ust21070",
                [ok(json!({"result_list": [{"stk_cd": "AAPL", "frgn_stk_nm": "애플", "poss_qty": "2",
                    "now_pric": "275.2400"}, {"stk_cd": "", "poss_qty": "1"}]}))],
            )
            .on("kt00001", [ok(json!({"entr": "000000100000", "d2_entra": "-00000000012550"}))])
            .on("ust21110", [ok(json!({"result_list": [{"crnc_code": "GBP", "fc_entra": "1.00"},
                {"crnc_code": "USD", "fc_entra": "18.5"}]}))]);
        let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: false, detect_server: false };
        let t = TokenManager::with_base(cfg, &s.base);
        (s, t)
    }

    #[tokio::test]
    async fn balance_joins_both_markets() {
        let (_s, t) = server().await;
        let b = fetch_balance(&t).await.unwrap();
        let p =
            |symbol: &str, name: &str, usd, value| Position { symbol: symbol.into(), name: name.into(), usd, value };
        assert_eq!(b.positions, [p("005930", "삼성전자", false, 177_000.0), p("AAPL", "애플", true, 550.48)]);
        assert_eq!((b.accounts, b.krw, b.usd, b.missing.len()), (1, -12_550.0, 18.5, 0));
    }

    #[tokio::test]
    async fn failed_market_is_reported_not_hidden() {
        let no = |msg: &str| Reply::json(200, json!({"return_code": 20, "return_msg": msg}));
        let (s, t) = server().await;
        s.on("ust21070", [no("해외주식 미신청")]).on("ust21110", [no("[2000](571758:조회내역이 없습니다.)")]);
        let b = fetch_balance(&t).await.unwrap();
        assert_eq!((b.positions.len(), b.usd, b.missing), (1, 0.0, vec!["키움 미국 종목".to_string()]));
        s.on("kt00018", [no("오류")]);
        assert!(fetch_balance(&t).await.is_err());
    }

    #[test]
    fn credit_is_noticed() {
        let v = |c: &str| json!({"acnt_evlt_remn_indv_tot": [{"crd_tp": "00"}, {"crd_tp": c}]});
        assert!(has_credit(&v("03")) && !has_credit(&v("")));
    }
}
