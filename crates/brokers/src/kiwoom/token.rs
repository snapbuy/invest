//! 키움 토큰: 발급, 만료 전 갱신, 무효 처리, 폐기.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tossinvest_core::date::days_from_civil;
use tossinvest_core::http::{read_body, redact, Pacer};

use super::request::{is_wrong_server, return_code, return_msg};
use super::{unix_now, Config};

/// 만료 이만큼 전에 토큰을 새로 받는다
pub const TOKEN_REFRESH_MARGIN: Duration = Duration::from_secs(10 * 60);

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

/// REST 요청 사이 간격 (키움은 초당 호출 수 제한이 있음)
const REST_GAP: Duration = Duration::from_millis(250);

/// 토큰 관리자. 복제해서 여러 작업이 같이 쓴다 (발급은 한 번에 하나만, 요청 간격도 함께 지킨다).
///
/// [`get`](Self::get)은 만료 [`TOKEN_REFRESH_MARGIN`] 전까지 캐시된 토큰을 주고, 그 뒤엔 새로 받는다.
#[derive(Clone)]
pub struct TokenManager {
    pub(super) cfg: Config,
    pub(super) base: String,
    pub(super) http: reqwest::Client,
    pub(super) cur: Arc<Mutex<Option<Token>>>,
    pub(super) pacer: Arc<Pacer>,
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
