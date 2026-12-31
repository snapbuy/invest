//! 키움 토큰 발급, 갱신, REST 요청과 응답 해석.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use super::{unix_now, Config, TOKEN_REFRESH_MARGIN};
use tossinvest_core::date::days_from_civil;
use tossinvest_core::http::{read_body, redact, strip_control, ApiError, ErrorKind, Pacer, Provider, Rejected};

const RC_TOKEN_INVALID: i64 = 8005;

#[derive(Clone, PartialEq)]
pub struct Token {
    pub token: String,
    /// 만료 시각 (유닉스 초)
    pub expires_at: u64,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token").field("token", &"***").field("expires_at", &self.expires_at).finish()
    }
}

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

/// `expires_dt`(`YYYYMMDDhhmmss`, 한국시간) → 유닉스 초
pub fn parse_expires_dt(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.len() != 14 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s[r].parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0..4)?, n(4..6)?, n(6..8)?, n(8..10)?, n(10..12)?, n(12..14)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    let kst = days_from_civil(y, mo as u32, d as u32) * 86_400 + h * 3600 + mi * 60 + se;
    u64::try_from(kst - 9 * 3600).ok()
}

/// 토큰 발급 응답 해석
pub(super) fn parse_token_response(v: &Value, now: u64) -> Result<Token> {
    let rc = return_code(v);
    if rc != 0 {
        let msg = return_msg(v);
        if is_wrong_server(msg) {
            bail!("키움 토큰 발급 실패 ({rc}): {msg} (모의투자 키면 KIWOOM_MOCK=1, 실전 키면 KIWOOM_MOCK=0)");
        }
        bail!("키움 토큰 발급 실패 ({rc}): {msg}");
    }
    let token = v["token"].as_str().filter(|t| !t.is_empty()).context("토큰 응답에 token이 없습니다")?;
    // 만료시각을 못 읽으면 보수적으로 6시간짜리로 본다
    let expires_at = v["expires_dt"].as_str().and_then(parse_expires_dt).unwrap_or(now + 6 * 3600);
    Ok(Token { token: token.to_string(), expires_at })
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

/// REST 요청 사이 간격 (키움은 초당 호출 수 제한이 있음)
const REST_GAP: Duration = Duration::from_millis(250);

/// 토큰 관리자. 복제해서 여러 작업이 같이 쓴다 (발급은 한 번에 하나만, 요청 간격도 함께 지킨다).
///
/// [`get`](Self::get)은 만료 [`TOKEN_REFRESH_MARGIN`] 전까지 캐시된 토큰을 주고, 그 뒤엔 새로 받는다.
#[derive(Clone)]
pub struct TokenManager {
    cfg: Config,
    base: String,
    http: reqwest::Client,
    pub(super) cur: Arc<Mutex<Option<Token>>>,
    pacer: Arc<Pacer>,
}

impl TokenManager {
    pub fn new(cfg: Config) -> Self {
        let base = cfg.rest_base();
        Self::with_base(cfg, base)
    }

    /// REST 주소를 직접 정한다 (테스트용 가짜 서버)
    pub fn with_base(cfg: Config, base: &str) -> Self {
        Self::with_base_timeout(cfg, base, tossinvest_core::http::LONG_TIMEOUT)
    }

    /// [`with_base`](Self::with_base)에 요청 시간 제한까지 정한다 (테스트용)
    pub fn with_base_timeout(cfg: Config, base: &str, timeout: Duration) -> Self {
        let http = tossinvest_core::http::client(timeout).expect("reqwest 클라이언트 생성");
        Self {
            cfg,
            base: base.to_string(),
            http,
            cur: Arc::new(Mutex::new(None)),
            pacer: Arc::new(Pacer::new(REST_GAP)),
        }
    }

    /// 토큰을 하나 받아 키를 확인하고 시작한다. `KIWOOM_MOCK`을 정하지 않았으면(`detect_server`)
    /// 실전 서버에서 8030(실전/모의 불일치)이 오면 모의투자 서버로 바꿔서 다시 받는다.
    /// 웹소켓 주소는 돌려받은 관리자의 `config().ws_url()`을 쓸 것
    pub async fn start(cfg: Config) -> Result<Self> {
        let m = Self::new(cfg.clone());
        match m.get().await {
            Ok(_) => Ok(m),
            Err(e) if cfg.detect_server && is_wrong_server(&format!("{e:#}")) => {
                let m = Self::new(Config { mock: !cfg.mock, detect_server: false, ..cfg });
                m.get().await?;
                Ok(m)
            }
            Err(e) => Err(e),
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// 유효한 토큰. 필요하면 발급한다
    pub async fn get(&self) -> Result<Token> {
        let mut cur = self.cur.lock().await;
        if let Some(t) = cur.as_ref().filter(|t| fresh(t, unix_now())) {
            return Ok(t.clone());
        }
        let t = self.issue().await?;
        *cur = Some(t.clone());
        Ok(t)
    }

    /// 지금 가진 토큰 (발급하지 않음)
    pub async fn current(&self) -> Option<Token> {
        self.cur.lock().await.clone()
    }

    /// 서버가 무효라고 한 토큰을 버린다. 그사이 다른 작업이 새로 받았으면 그대로 둔다
    pub async fn invalidate(&self, token: &str) {
        let mut cur = self.cur.lock().await;
        if cur.as_ref().is_some_and(|t| t.token == token) {
            *cur = None;
        }
    }

    async fn issue(&self) -> Result<Token> {
        let resp = self
            .http
            .post(format!("{}/oauth2/token", self.base))
            .header("Content-Type", "application/json;charset=UTF-8")
            .json(&json!({
                "grant_type": "client_credentials",
                "appkey": self.cfg.app_key,
                "secretkey": self.cfg.secret_key,
            }))
            .send()
            .await
            .context("키움 토큰 요청 실패")?;
        let status = resp.status();
        let body = redact(&read_body(resp).await, &[&self.cfg.app_key, &self.cfg.secret_key]);
        if !status.is_success() {
            bail!("키움 토큰 발급 실패: {status} {body}");
        }
        // 성공 응답에는 새 토큰이 들어 있을 수 있으므로 본문을 오류에 넣지 않는다
        let v: Value = serde_json::from_str(&body).with_context(|| {
            format!("키움 토큰 응답 파싱 실패 ({}바이트, 토큰이 있을 수 있어 본문 생략)", body.len())
        })?;
        parse_token_response(&v, unix_now())
    }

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

    /// 지금 토큰을 폐기한다 (프로그램 종료 때 등)
    pub async fn revoke(&self) -> Result<()> {
        let Some(t) = self.cur.lock().await.take() else { return Ok(()) };
        let resp = self
            .http
            .post(format!("{}/oauth2/revoke", self.base))
            .header("Content-Type", "application/json;charset=UTF-8")
            .json(&json!({"appkey": self.cfg.app_key, "secretkey": self.cfg.secret_key, "token": t.token}))
            .send()
            .await
            .context("키움 토큰 폐기 요청 실패")?;
        let status = resp.status();
        let body = redact(&read_body(resp).await, &[&self.cfg.app_key, &self.cfg.secret_key, &t.token]);
        if !status.is_success() {
            bail!("키움 토큰 폐기 실패: {status} {body}");
        }
        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        match return_code(&v) {
            0 => Ok(()),
            rc => bail!("키움 토큰 폐기 실패 ({rc}): {}", return_msg(&v)),
        }
    }
}

pub(super) fn fresh(t: &Token, now: u64) -> bool {
    t.expires_at > now + TOKEN_REFRESH_MARGIN.as_secs()
}

/// 이 토큰을 미리 갱신할 시각까지 남은 시간
pub(super) fn until_refresh(t: &Token, now: u64) -> Duration {
    Duration::from_secs(t.expires_at.saturating_sub(now + TOKEN_REFRESH_MARGIN.as_secs()))
}
