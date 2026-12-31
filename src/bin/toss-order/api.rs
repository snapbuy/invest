//! 토스 주문 API 호출: 인증 헤더·계좌 헤더, 401 재시도, 에러 응답을 사람이 읽을 메시지로 바꾸기.
//! 조회(GET)가 429(요청 한도 초과)로 거절되면 잠깐 쉬고 다시 시도한다.
//! 주문·취소처럼 서버 상태를 바꾸는 요청은 [`Api::order`]로만 보낸다: 공통 안전 규칙(`tossinvest_core::order_safety`)대로
//! 기록하고 한 번만 보내며, 응답을 못 받거나 429여도 자동으로 다시 보내지 않는다.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Error, Result};
use reqwest::Method;
use serde_json::Value;
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::toss::API_BASE;
use tossinvest_core::http::{client, read_body, redact, retry_after, strip_control, LONG_TIMEOUT, MAX_429_RETRIES};
use tossinvest_core::order_safety::{from_status, from_transport, submit, Action, Intent, Journal, Outcome};

pub const COND_PATH: &str = "/api/v1/conditional-orders";

pub struct Api {
    pub http: reqwest::Client,
    pub auth: TokenCache,
    base: String,
    /// 주문 기록. 모든 주문·취소는 [`Api::order`]를 거쳐 여기에 남는다
    pub journal: Journal,
    /// 계좌 목록. `/api/v1/accounts` 한도가 초당 1회뿐이라 한 번 받은 것을 실행이 끝날 때까지 다시 쓴다
    accounts: Option<Vec<i64>>,
}

pub fn journal() -> Result<Journal> {
    Journal::from_env("toss-order", "`toss-order list`, `list --closed`, 조건주문은 `list --cond`")
}

/// 요청 하나가 실패한 모습. 주문이면 [`Fail::outcome`]으로 접수됐을 수 있는지 판정한다
enum Fail {
    /// 토큰을 받지 못해 보내지 않음 (401 뒤 재발급 실패 포함: 401은 인증에서 막혀 처리되지 않은 것)
    Auth(Error),
    Transport(Error),
    Status(u16, String, Error),
    /// 성공이라는데 본문을 읽지 못함
    Garbled(Error),
}

impl Fail {
    fn error(self) -> Error {
        match self {
            Fail::Auth(e) | Fail::Transport(e) | Fail::Status(_, _, e) | Fail::Garbled(e) => e,
        }
    }

    fn outcome(self) -> Outcome {
        match self {
            Fail::Auth(e) => Outcome::NotSent(e),
            Fail::Transport(e) => from_transport(e),
            Fail::Status(s, code, e) => from_status(s, &code, e),
            Fail::Garbled(e) => Outcome::Unknown(e),
        }
    }
}

impl Api {
    pub fn new(client_id: String, client_secret: String) -> Result<Self> {
        Self::with_base(API_BASE, TokenCache::new(client_id, client_secret), journal()?, LONG_TIMEOUT)
    }

    /// 주소·기록 위치·시간 제한을 직접 정한다 (테스트용 가짜 서버)
    pub fn with_base(base: &str, auth: TokenCache, journal: Journal, timeout: Duration) -> Result<Self> {
        let http = client(timeout)?;
        Ok(Self { http, auth, base: base.to_string(), journal, accounts: None })
    }

    async fn request(
        &mut self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        account: Option<i64>,
        body: Option<&Value>,
    ) -> Result<Value, Fail> {
        let (mut retried_401, mut waits_429) = (false, 0);
        loop {
            let tok = self.auth.get().await.map_err(Fail::Auth)?;
            let mut req = self.http.request(method.clone(), format!("{}{path}", self.base)).query(query);
            req = req.bearer_auth(&tok);
            if let Some(seq) = account {
                req = req.header("X-Tossinvest-Account", seq.to_string());
            }
            if let Some(b) = body {
                req = req.json(b);
            }
            let resp = req.send().await.with_context(|| format!("{path} 응답을 받지 못함")).map_err(Fail::Transport)?;
            let status = resp.status();
            // 401은 요청이 처리되기 전 인증 단계 실패 → 재시도해도 주문이 중복되지 않음 (clientOrderId도 동일)
            if status.as_u16() == 401 && !retried_401 {
                retried_401 = true;
                self.auth.invalidate();
                continue;
            }
            if status.as_u16() == 429 && method == Method::GET && waits_429 < MAX_429_RETRIES {
                tokio::time::sleep(retry_after(&resp, waits_429)).await;
                waits_429 += 1;
                continue;
            }
            let text = redact(&read_body(resp).await, &[&tok]);
            let v: Value = strip_control(serde_json::from_str(&text).unwrap_or(Value::Null));
            if !status.is_success() {
                let code = v["error"]["code"].as_str().unwrap_or("").to_string();
                return Err(Fail::Status(status.as_u16(), code, status_error(status, &v, &text)));
            }
            if v.is_null() && !text.trim().is_empty() {
                return Err(Fail::Garbled(anyhow!("HTTP {status} 응답을 해석하지 못했습니다: {text}")));
            }
            return Ok(v["result"].clone());
        }
    }

    pub async fn get(&mut self, path: &str, query: &[(&str, &str)], account: Option<i64>) -> Result<Value> {
        self.request(Method::GET, path, query, account, None).await.map_err(Fail::error)
    }

    /// 주문·취소를 기록하고 한 번 보낸다. 접수되면 주문ID (응답에 ID가 없는 취소는 빈 문자열)
    pub async fn order(&mut self, method: Method, path: &str, intent: &Intent) -> Result<String> {
        let journal = self.journal.clone();
        submit(&journal, intent, async {
            let body = (method != Method::DELETE).then_some(&intent.body);
            match self.request(method, path, &[], intent.account, body).await {
                Ok(v) => match v["orderId"].as_str().or(v["conditionalOrderId"].as_str()) {
                    Some(id) if !id.is_empty() => Outcome::Accepted(id.to_string()),
                    _ if intent.action == Action::Cancel => Outcome::Accepted(String::new()),
                    _ => Outcome::Unknown(anyhow!("응답에 주문ID가 없습니다: {v}")),
                },
                Err(f) => f.outcome(),
            }
        })
        .await
    }

    pub async fn account(&mut self, wanted: Option<i64>) -> Result<i64> {
        let seqs = match &self.accounts {
            Some(s) => s.clone(),
            None => {
                let list = self.get("/api/v1/accounts", &[], None).await?;
                let seqs: Vec<i64> =
                    list.as_array().into_iter().flatten().filter_map(|a| a["accountSeq"].as_i64()).collect();
                self.accounts = Some(seqs.clone());
                seqs
            }
        };
        match wanted {
            Some(w) if seqs.contains(&w) => Ok(w),
            Some(w) => bail!("accountSeq {w} 계좌가 없습니다 (있는 계좌: {seqs:?})"),
            None => seqs.first().copied().ok_or_else(|| anyhow!("주문 가능한 계좌가 없습니다")),
        }
    }
}

/// 응답의 목록. 목록이 아예 없으면 응답을 읽지 못한 것이라, 0건으로 보지 않고 에러를 낸다
pub fn rows<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>> {
    v[key].as_array().ok_or_else(|| anyhow!("응답에 {key} 목록이 없어 읽지 못했습니다"))
}

/// 에러 응답 → 사람이 읽을 메시지
fn status_error(status: reqwest::StatusCode, v: &Value, text: &str) -> Error {
    let e = &v["error"];
    let code = e["code"].as_str().unwrap_or("");
    let msg = e["message"].as_str().unwrap_or("");
    let mut out = format!("HTTP {status}");
    if !code.is_empty() {
        out += &format!(" [{code}]");
    }
    if !msg.is_empty() {
        out += &format!(" {msg}");
    }
    if code.is_empty() && msg.is_empty() {
        out += &format!(" {text}");
    }
    if let Some(d) = e.get("data").filter(|d| !d.is_null()) {
        out += &format!("\n  상세: {d}");
    }
    if let Some(r) = e["requestId"].as_str() {
        out += &format!("\n  requestId: {r}");
    }
    if status.as_u16() == 403 && matches!(code, "" | "ip-not-allowed") {
        out += "\n  허용 IP 미등록일 수 있음 (WTS > Open API > 허용 IP 관리)";
    }
    if code == "confirm-high-value-required" {
        out += "\n  1억원 이상 주문입니다. 금액을 확인했다면 --high-value를 붙여 다시 실행하세요.";
    }
    anyhow!(out)
}

pub fn client_order_id() -> String {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("cli-{}-{}-{}", t.as_secs(), t.subsec_nanos(), std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn account_reuses_the_first_list() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut api = Api::new("id".into(), "secret".into()).unwrap();
        // 이미 받은 목록이 있으면 네트워크(토큰 발급 포함) 없이 답한다
        api.accounts = Some(vec![7, 8]);
        assert_eq!(api.account(None).await.unwrap(), 7);
        assert_eq!(api.account(Some(8)).await.unwrap(), 8);
        assert!(api.account(Some(9)).await.is_err());
    }
}
