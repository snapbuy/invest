//! 증권사 연결 진단 (`toss-ticker doctor`): 키 → 토큰 → 시세 → 계좌 → 실시간 포트를 차례로 확인한다
//!
//! 조회만 하고 주문은 보내지 않는다. 웹소켓에는 로그인하지 않고 포트가 열리는지만 본다. 키움과 한국투자증권은
//! 앱키 하나에 연결을 하나만 두므로, 로그인하면 떠 있는 실시간 화면을 끊을 수 있기 때문이다.
//! 결과에는 키, 토큰, 계좌번호, 잔고를 넣지 않는다. 원인은 [`Cause`]로만 알리고 해결 방법은 화면 쪽이 적는다

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Error, Result};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tossinvest_core::http::{kind, toss_denied, ApiError, ErrorKind, Provider};
use tossinvest_core::value::num;

use crate::auth::{credentials_path, load_credentials, TokenCache, TokenRejected};
use crate::kiwoom::{Config, TokenManager};
use crate::{kis, kiwoom_account, kiwoom_rest, toss, ws};

/// 시세 확인에 쓰는 종목 (삼성전자)
const SAMPLE: &str = "005930";
const PORT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// 키가 없거나 한쪽만 있거나 키일 수 없는 글자가 섞임
    BadKeyFormat,
    /// 증권사가 키를 거절함
    WrongKey,
    /// 허용 IP 미등록
    IpNotAllowed,
    /// 허용 IP가 아닌 다른 이유로 막음 (이유는 오류 문구에 있음)
    AccessDenied,
    /// 키의 투자구분(실전/모의)과 서버가 다름
    WrongServer,
    /// 새로 받아도 토큰이 무효
    TokenInvalid,
    /// 토큰을 너무 자주 발급함 (한국투자증권은 1분에 한 번)
    TokenTooSoon,
    RateLimited,
    /// 증권사 서버 오류
    ServerError,
    /// 연결하지 못했거나 시간 초과
    Network,
    /// 실시간(웹소켓) 포트에 연결하지 못함
    PortBlocked,
    Unknown,
}

#[derive(Debug)]
pub enum Status {
    Ok(String),
    /// 문제는 아니지만 확인하지 않은 것과 그 이유
    Skip(String),
    Fail(Cause, Error),
}

#[derive(Debug)]
pub struct Step {
    pub name: &'static str,
    pub status: Status,
}

/// 키 한 벌의 진단 결과
#[derive(Debug)]
pub struct Report {
    pub provider: Provider,
    pub title: &'static str,
    pub steps: Vec<Step>,
}

impl Report {
    fn new(provider: Provider, title: &'static str) -> Self {
        Self { provider, title, steps: Vec::new() }
    }

    /// 결과를 적고 성공했는지 돌려준다
    fn add(&mut self, name: &'static str, r: Result<String>) -> bool {
        let ok = r.is_ok();
        let status = r.map_or_else(|e| Status::Fail(cause(self.provider, &e), e), Status::Ok);
        self.steps.push(Step { name, status });
        ok
    }

    fn keys<T>(&mut self, r: Result<(T, String)>) -> Option<T> {
        let (status, keys) = match r {
            Ok((keys, source)) => (Status::Ok(source), Some(keys)),
            Err(e) => (Status::Fail(Cause::BadKeyFormat, e), None),
        };
        self.steps.push(Step { name: "키", status });
        keys
    }

    fn skip(&mut self, name: &'static str, why: &str) {
        self.steps.push(Step { name, status: Status::Skip(why.into()) });
    }

    async fn port(&mut self, url: &str) {
        let status = match open_port(url).await {
            Ok(at) => Status::Ok(at),
            Err(e) => Status::Fail(Cause::PortBlocked, e),
        };
        self.steps.push(Step { name: "실시간 포트", status });
    }
}

// ───────────────────────── 증권사별 진단 ─────────────────────────

fn env_set(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.trim().is_empty())
}

/// 이 증권사의 키를 하나라도 넣었는지
pub fn configured(p: Provider) -> bool {
    let file = |path: Option<PathBuf>| path.is_some_and(|p| p.exists());
    match p {
        Provider::Toss => env_set("TOSS_CLIENT_ID") || env_set("TOSS_CLIENT_SECRET") || file(credentials_path()),
        Provider::Kiwoom => kiwoom_quote_keys() || kiwoom_real_keys(),
        Provider::Kis => env_set("KIS_APP_KEY") || env_set("KIS_APP_SECRET") || file(kis::credentials_path()),
        Provider::Naver | Provider::Yahoo => false,
    }
}

fn kiwoom_quote_keys() -> bool {
    ["KIWOOM_APP_KEY", "KIWOOM_APPKEY", "KIWOOM_SECRET_KEY", "KIWOOM_SECRETKEY"].iter().any(|k| env_set(k))
}

fn kiwoom_real_keys() -> bool {
    env_set("KIWOOM_REAL_APP_KEY") || env_set("KIWOOM_REAL_SECRET_KEY")
}

/// 키를 어디서 읽었는지. 한쪽만 환경변수면 예전 값과 섞였을 수 있어 따로 적는다
fn source(id: &str, secret: &str, file: Option<PathBuf>) -> String {
    let file = file.map(|p| p.display().to_string()).unwrap_or_default();
    // `load_pair`와 같은 기준: 빈 값만 없는 것으로 본다
    let set = |k: &str| std::env::var(k).is_ok_and(|v| !v.is_empty());
    match (set(id), set(secret)) {
        (true, true) => "환경변수".into(),
        (false, false) => file,
        (true, false) => format!("{id}는 환경변수, {secret}은 {file}"),
        (false, true) => format!("{id}는 {file}, {secret}은 환경변수"),
    }
}

/// 공백이나 한글이 섞였으면 붙여 넣다 잘못된 것이거나 설명서의 예시 문구다
fn plausible(id: &str, secret: &str) -> Result<()> {
    if [id, secret].iter().any(|s| !s.bytes().all(|b| b.is_ascii_graphic())) {
        bail!("키에 공백이나 한글처럼 키에 쓰이지 않는 글자가 있습니다");
    }
    Ok(())
}

pub async fn toss(http: &reqwest::Client) -> Report {
    let mut r = Report::new(Provider::Toss, "토스증권 (toss-ticker, toss-order, toss-mcp)");
    let keys = load_credentials().and_then(|(id, secret)| {
        plausible(&id, &secret)?;
        Ok(((id, secret), source("TOSS_CLIENT_ID", "TOSS_CLIENT_SECRET", credentials_path())))
    });
    if let Some((id, secret)) = r.keys(keys) {
        let mut auth = TokenCache::new(id, secret);
        let token = auth.get().await.map(|_| "정상".into());
        if r.add("토큰", token) {
            r.add("시세", toss_price(http, &mut auth).await);
            r.add("계좌", toss_accounts(http, &mut auth).await);
        }
    }
    r.port(ws::WS_URL).await;
    r
}

async fn toss_price(http: &reqwest::Client, auth: &mut TokenCache) -> Result<String> {
    let v = toss::api_get(http, auth, "/api/v1/prices", &[("symbols", SAMPLE)]).await?;
    shown(num(&v[0]["lastPrice"]))
}

async fn toss_accounts(http: &reqwest::Client, auth: &mut TokenCache) -> Result<String> {
    let v = toss::api_get(http, auth, "/api/v1/accounts", &[]).await?;
    match v.as_array().map_or(0, Vec::len) {
        0 => bail!("이 키로 조회되는 계좌가 없습니다"),
        n => Ok(format!("{n}개 조회됨")),
    }
}

fn shown(price: Option<f64>) -> Result<String> {
    let p = price.filter(|p| *p > 0.0).context("응답에 현재가가 없습니다")?;
    Ok(format!("삼성전자 {p}원"))
}

/// 키움은 시세용 키와 실계좌 키를 따로 쓸 수 있어 두 벌로 확인한다.
/// 같은 키의 다른 프로그램이 토큰을 함께 쓸 수 있으므로 받은 토큰을 폐기하지 않는다
pub async fn kiwoom() -> Vec<Report> {
    let mut quote = Report::new(Provider::Kiwoom, "키움증권 시세 (kiwoom-ticker)");
    let mut tokens = None;
    if kiwoom_quote_keys() {
        let keys = Config::from_env().and_then(|c| {
            plausible(&c.app_key, &c.secret_key)?;
            Ok((c, "환경변수".into()))
        });
        if let Some(cfg) = quote.keys(keys) {
            let (r, t) = split(TokenManager::start(cfg).await);
            quote.add("토큰", r);
            if let Some(t) = &t {
                quote.add("시세", kiwoom_price(t).await);
                quote.port(t.config().ws_url()).await;
            }
            tokens = t;
        }
    } else {
        quote.skip("키", "KIWOOM_APP_KEY가 없습니다. kiwoom-ticker를 쓰지 않으면 괜찮습니다");
    }

    let mut account = Report::new(Provider::Kiwoom, "키움증권 실계좌 (kiwoom-order, tt mon account)");
    let own = kiwoom_real_keys();
    let keys = Config::real_from_env().and_then(|c| {
        plausible(&c.app_key, &c.secret_key)?;
        Ok((c, if own { "환경변수" } else { "환경변수 (KIWOOM_REAL_*이 없어 시세용 키 사용)" }.into()))
    });
    if let Some(cfg) = account.keys(keys) {
        // 같은 키면 토큰을 다시 받지 않는다
        let same = |t: &TokenManager| {
            let c = t.config();
            !c.mock && c.app_key == cfg.app_key && c.secret_key == cfg.secret_key
        };
        let (r, t) = split(match tokens.filter(same) {
            Some(t) => Ok(t),
            None => TokenManager::start(cfg).await,
        });
        match r {
            // 시세만 보려고 모의투자 키를 넣은 것은 문제가 아니다
            Err(e) if !own && cause(Provider::Kiwoom, &e) == Cause::WrongServer => {
                account.skip("토큰", "모의투자 키라 실계좌는 볼 수 없습니다. 시세만 쓰면 괜찮습니다")
            }
            r => drop(account.add("토큰", r)),
        }
        if let Some(t) = &t {
            // 예수금 응답이 오는지만 보고 금액은 버린다
            account.add("계좌", kiwoom_account::kr_cash(t).await.map(|_| "조회됨".into()));
            account.port(t.config().ws_url()).await;
        }
    }
    vec![quote, account]
}

fn split(r: Result<TokenManager>) -> (Result<String>, Option<TokenManager>) {
    match r {
        Ok(t) => (Ok(if t.config().mock { "정상, 모의투자 서버" } else { "정상, 실전 서버" }.into()), Some(t)),
        Err(e) => (Err(e), None),
    }
}

async fn kiwoom_price(t: &TokenManager) -> Result<String> {
    shown(kiwoom_rest::quote(t, SAMPLE).await?.last)
}

pub async fn kis(http: &reqwest::Client) -> Report {
    let mut r = Report::new(Provider::Kis, "한국투자증권 (hantu-ticker, hantu-order)");
    let keys = kis::load_keys().and_then(|(key, secret)| {
        plausible(&key, &secret)?;
        Ok(((key, secret), source("KIS_APP_KEY", "KIS_APP_SECRET", kis::credentials_path())))
    });
    if let Some(keys) = r.keys(keys) {
        let mut k = kis::Kis::new(http.clone(), keys);
        let token = k.login().await.map(|_| "정상".into());
        if r.add("토큰", token) {
            r.add("시세", k.stock_price(SAMPLE).await.and_then(shown));
            match kis::account::Account::load() {
                // 주문가능금액 응답이 오는지만 보고 금액은 버린다
                Ok(Some(a)) => drop(r.add("계좌", k.buying_power(&a, "", "", "01").await.map(|_| "조회됨".into()))),
                Ok(None) => r.skip("계좌", "KIS_ACCOUNT가 없습니다. hantu-order를 쓰지 않으면 괜찮습니다"),
                Err(e) => drop(r.add("계좌", Err(e))),
            }
        }
    }
    r.port(kis::live::URL).await;
    r
}

// ───────────────────────── 원인 ─────────────────────────

fn cause(p: Provider, e: &Error) -> Cause {
    if let Some(t) = e.downcast_ref::<TokenRejected>() {
        return match t.status.as_u16() {
            400 | 401 => Cause::WrongKey,
            403 => toss_403(&t.body),
            429 => Cause::RateLimited,
            500.. => Cause::ServerError,
            _ => Cause::Unknown,
        };
    }
    let known = match p {
        Provider::Kis => kis::reject_code(e).and_then(kis_cause),
        Provider::Kiwoom => kiwoom_cause(&format!("{e:#}")),
        _ => None,
    };
    if let Some(c) = known {
        return c;
    }
    match kind(e) {
        ErrorKind::Unauthorized => Cause::TokenInvalid,
        ErrorKind::Forbidden if p == Provider::Toss => {
            toss_403(e.downcast_ref::<ApiError>().map_or("", |a| a.body.as_str()))
        }
        ErrorKind::RateLimited => Cause::RateLimited,
        ErrorKind::Unavailable => Cause::ServerError,
        ErrorKind::Timeout | ErrorKind::Network => Cause::Network,
        _ if e.downcast_ref::<ApiError>().is_some_and(|a| a.status >= 500) => Cause::ServerError,
        _ => Cause::Unknown,
    }
}

fn toss_403(body: &str) -> Cause {
    toss_denied(body).map_or(Cause::IpNotAllowed, |_| Cause::AccessDenied)
}

fn kis_cause(code: &str) -> Option<Cause> {
    Some(match code {
        "EGW00103" | "EGW00105" => Cause::WrongKey,
        "EGW00121" | "EGW00123" => Cause::TokenInvalid,
        "EGW00133" => Cause::TokenTooSoon,
        "EGW00201" => Cause::RateLimited,
        _ => return None,
    })
}

/// 키움은 진짜 코드를 `인증에 실패했습니다[8001:…]`처럼 문구 안에 넣거나 `return_code`로 준다
fn kiwoom_cause(msg: &str) -> Option<Cause> {
    let has = |codes: &[&str]| codes.iter().any(|c| msg.contains(&format!("[{c}:")) || msg.contains(&format!("({c})")));
    let table: [(&[&str], Cause); 4] = [
        (&["8001", "8002"], Cause::WrongKey),
        (&["8005"], Cause::TokenInvalid),
        (&["8010", "8050"], Cause::IpNotAllowed),
        (&["8030", "8031"], Cause::WrongServer),
    ];
    table.into_iter().find_map(|(codes, c)| has(codes).then_some(c))
}

/// 주소의 포트에 TCP로 연결되는지. 연결만 하고 바로 끊는다
async fn open_port(url: &str) -> Result<String> {
    let u = reqwest::Url::parse(url)?;
    let (host, port) = (u.host_str().context("주소에 서버 이름이 없습니다")?, u.port_or_known_default().unwrap_or(443));
    match timeout(PORT_TIMEOUT, TcpStream::connect((host, port))).await {
        Ok(Ok(_)) => Ok(format!("{host}:{port} 연결됨")),
        Ok(Err(e)) => Err(anyhow!("{host}:{port} 연결 실패: {e}")),
        Err(_) => Err(anyhow!("{host}:{port} 연결 시간 초과 ({}초)", PORT_TIMEOUT.as_secs())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock_http::{MockServer, Reply};
    use serde_json::json;

    #[tokio::test]
    async fn toss_token_failures_are_told_apart() {
        let s = MockServer::start().await;
        for (reply, want) in [
            (Reply::json(401, json!({"error": "invalid_client"})), Cause::WrongKey),
            (Reply::json(403, json!({"error": "access_denied"})), Cause::IpNotAllowed),
            (Reply::json(403, json!({"error": {"code": "edge-blocked"}})), Cause::AccessDenied),
            (Reply::json(503, json!({})), Cause::ServerError),
            (Reply::disconnect(), Cause::Network),
        ] {
            s.on("POST /oauth2/token", [reply]);
            let mut auth = TokenCache::with_store("cid".into(), "secret".into(), None)
                .with_token_url(format!("{}/oauth2/token", s.base));
            let e = auth.get().await.unwrap_err();
            assert_eq!(cause(Provider::Toss, &e), want, "{e:#}");
        }
        for (body, want) in [
            ("", Cause::IpNotAllowed),
            (r#"{"error":{"code":"ip-not-allowed"}}"#, Cause::IpNotAllowed),
            (r#"{"error":{"code":"forbidden","message":"권한 없음"}}"#, Cause::AccessDenied),
        ] {
            let e = Error::from(ApiError::toss(403, "/api/v1/accounts", body)).context("계좌 조회");
            assert_eq!(cause(Provider::Toss, &e), want, "{body}");
        }
    }

    #[tokio::test]
    async fn kiwoom_token_failures_are_told_apart() {
        let s = MockServer::start().await;
        for (msg, want) in [
            ("인증에 실패했습니다[8001:App Key와 Secret Key 검증에 실패했습니다]", Cause::WrongKey),
            ("인증에 실패했습니다[8030:투자구분이 달라서 사용할 수 없습니다]", Cause::WrongServer),
            ("인증에 실패했습니다[8050:지정단말기 인증에 실패했습니다]", Cause::IpNotAllowed),
            ("알 수 없는 오류", Cause::Unknown),
        ] {
            s.on("POST /oauth2/token", [Reply::json(200, json!({"return_code": 3, "return_msg": msg}))]);
            let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: false, detect_server: false };
            let e = TokenManager::with_base(cfg, &s.base).get().await.unwrap_err();
            assert_eq!(cause(Provider::Kiwoom, &e), want, "{e:#}");
        }
    }

    #[test]
    fn keys_with_placeholder_text_are_refused_without_echoing_them() {
        assert!(plausible("abc-123_=", "s3cret/+").is_ok());
        for bad in ["발급받은 비밀 키", "secret ", "sec\nret"] {
            let e = plausible("abc", bad).unwrap_err().to_string();
            assert!(!e.contains(bad), "{e}");
        }
    }

    #[tokio::test]
    async fn port_check_connects_or_explains() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        assert!(open_port(&format!("wss://{at}/ws")).await.unwrap().contains("연결됨"));
        drop(l);
        assert!(open_port(&format!("wss://{at}/ws")).await.unwrap_err().to_string().contains("연결 실패"));
    }
}
