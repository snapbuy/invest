//! 키움 REST 요청(연속조회, 토큰 무효 때 한 번 더)과 응답 코드·거절 해석.

use anyhow::{bail, Context, Result};
use serde_json::Value;
use tossinvest_core::http::{read_body, redact, strip_control, ApiError, ErrorKind, Provider, Rejected};

use super::TokenManager;

/// 토큰 무효 (만료·폐기)
const RC_TOKEN_INVALID: i64 = 8005;

/// 키움 응답의 `return_code` (숫자 또는 문자열). 없으면 0(정상)으로 본다
pub(super) fn return_code(v: &Value) -> i64 {
    match &v["return_code"] {
        Value::Number(n) => n.as_i64().unwrap_or(-1),
        Value::String(s) => s.trim().parse().unwrap_or(-1),
        _ => 0,
    }
}

/// 토큰 무효 응답인지. 실제 서버는 `return_code: 3`과 함께 진짜 코드를 메시지에 넣어 준다:
/// REST는 `인증에 실패했습니다[8005:Token이 유효하지 않습니다]`, 웹소켓은 `[CODE=8005, MESSAGE=...]`
pub(super) fn token_invalid(v: &Value) -> bool {
    let (rc, msg) = (return_code(v), return_msg(v));
    rc == RC_TOKEN_INVALID || (rc != 0 && (msg.contains("[8005:") || msg.contains("CODE=8005")))
}

pub(super) fn return_msg(v: &Value) -> &str {
    v["return_msg"].as_str().unwrap_or("").trim()
}

/// 서버가 토큰 무효(8005)로 막은 요청을, 새 토큰을 받지 못해 다시 보내지 않았다는 표시.
/// 인증에서 막혔으므로 주문이어도 처리되지 않은 것이 확실하다
#[derive(Debug, Clone, Copy)]
pub struct ReissueFailed;

impl std::fmt::Display for ReissueFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("토큰이 무효라 새로 발급받으려 했지만 실패했습니다")
    }
}

/// `return_code`가 0이 아닌 응답 → 거절 오류. 실패 종류는 키움 코드와 문구로 정한다
pub fn rejected(api_id: &str, code: i64, msg: &str) -> Rejected {
    // 초당 한도는 return_code가 5라, 문구 안쪽 번호로 본다: `[1700:허용된 요청 개수를 초과하였습니다]`
    let limited = ["[1700:", "[1701:", "[1702:"].iter().any(|c| msg.contains(c))
        || (msg.contains("허용된") && msg.contains("초과"));
    let kind = match code {
        RC_TOKEN_INVALID => ErrorKind::Unauthorized,
        _ if limited => ErrorKind::RateLimited,
        _ => ErrorKind::Other,
    };
    Rejected { provider: Provider::Kiwoom, path: api_id.into(), code, msg: msg.into(), kind }
}

/// 8030: 키의 투자구분(실전/모의)과 접속한 서버가 다름
pub fn is_wrong_server(msg: &str) -> bool {
    msg.contains("8030")
}

impl TokenManager {
    /// REST TR 한 번 호출 (`api-id` 헤더 + JSON 본문). `return_code`가 0이 아니면 오류.
    /// 토큰 무효(8005)면 토큰을 버리고 한 번 더 시도한다. 그 밖의 재시도는 하지 않으므로 주문에도 쓴다
    /// (조회는 한도 초과 때 다시 시도하는 [`crate::kiwoom_rest::read`]를 쓸 것)
    pub async fn request(&self, api_id: &str, path: &str, body: &Value) -> Result<Value> {
        Ok(self.request_page(api_id, path, body, None).await?.0)
    }

    /// 연속조회: `next`가 있으면 `cont-yn: Y`·`next-key`를 붙여 다음 페이지를 받는다.
    /// 응답 헤더가 `cont-yn: Y`면 다음 페이지 키를 함께 돌려준다
    pub async fn request_page(
        &self,
        api_id: &str,
        path: &str,
        body: &Value,
        next: Option<&str>,
    ) -> Result<(Value, Option<String>)> {
        for attempt in 0..2 {
            let t = match self.get().await {
                Err(e) if attempt > 0 => return Err(e.context(ReissueFailed)),
                t => t?,
            };
            let mut req = self
                .http
                .post(format!("{}{path}", self.base))
                .header("Content-Type", "application/json;charset=UTF-8")
                .header("authorization", format!("Bearer {}", t.token))
                .header("api-id", api_id);
            if let Some(k) = next {
                req = req.header("cont-yn", "Y").header("next-key", k);
            }
            self.pacer.wait().await;
            let sent = req.json(body).send().await;
            self.pacer.done();
            let resp = sent.with_context(|| format!("키움 {api_id} 요청 실패"))?;
            let status = resp.status();
            let header =
                |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::trim).map(String::from);
            let more = header("cont-yn").is_some_and(|v| v.eq_ignore_ascii_case("Y"));
            let next_key = header("next-key").filter(|k| more && !k.is_empty());
            let text = redact(&read_body(resp).await, &[&self.cfg.app_key, &self.cfg.secret_key, &t.token]);
            let v = strip_control(serde_json::from_str(&text).unwrap_or(Value::Null));
            let rc = return_code(&v);
            if token_invalid(&v) && attempt == 0 {
                self.invalidate(&t.token).await;
                continue;
            }
            // 5xx는 처리 도중 오류일 수 있어 '거절'로 보지 않는다
            if rc != 0 && !status.is_server_error() {
                return Err(rejected(api_id, rc, return_msg(&v)).into());
            }
            if !status.is_success() {
                let (provider, status, path) = (Provider::Kiwoom, status.as_u16(), api_id.to_string());
                return Err(ApiError { provider, status, path, body: text, retry_after: None }.into());
            }
            if v.is_null() {
                bail!("키움 {api_id} 실패: {status} {text}");
            }
            return Ok((v, next_key));
        }
        bail!("키움 {api_id} 실패: 토큰 재발급 후에도 무효")
    }
}
