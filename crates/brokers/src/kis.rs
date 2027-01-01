//! 한국투자증권 Open API: 장내채권(일반채권시장)과 선물·옵션의 호가와 현재가, 국내주식 계좌 조회와 주문 요청
//!
//! 시세는 토스와 키움이 주지 않는 호가만 한국투자증권에서 받는다. 이 파일은 인증·요청과 채권,
//! [`futopt`]는 선물·옵션 조회, [`live`]는 선물·옵션 실시간 호가(웹소켓), [`account`]는 국내주식 계좌 조회를 맡는다.
//! 주문은 [`Kis::post`]로만 나가고, 부르는 쪽(`hantu-order`)이 `order_safety::submit`을 거친다.
//!
//! - 토큰은 하루 동안 쓰고, 발급할 때마다 고객에게 알림톡이 가며 1분에 한 번만 발급된다.
//!   그래서 `~/.config/kis`에 저장해 두고 다시 쓴다
//! - 토큰 만료와 요청 한도 초과도 HTTP 500으로 오므로 상태 코드 대신 본문의 `msg_cd`로 가른다

pub mod account;
pub mod futopt;
pub mod live;

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tossinvest_core::bond::{Bond, BondBook, BondLevel, BondPrice};
use tossinvest_core::file::{atomic_write, Kind};
use tossinvest_core::http::{read_body, redact, strip_control, ApiError, Pacer, Provider};
use tossinvest_core::value::num;

use crate::auth::{load_pair, unix_now, TokenStore};

const BASE: &str = "https://openapi.koreainvestment.com:9443";
const MASTER_BASE: &str = "https://new.real.download.dws.co.kr/common/master";
const BOND: &str = "domestic-bond/v1/quotations";
/// 요청 사이의 최소 간격
const GAP: Duration = Duration::from_millis(120);
/// 요청 한도에 걸렸을 때 한 번 쉬었다 다시 묻기까지
const LIMIT_WAIT: Duration = Duration::from_secs(1);
/// 만료 이만큼 전부터는 새로 발급한다
const TOKEN_MARGIN_SECS: u64 = 600;
/// 종목 목록을 다시 받는 간격
const MASTER_TTL: Duration = Duration::from_secs(20 * 3600);
/// 압축을 푼 종목 목록의 최대 크기 (실제로는 몇 MB)
const MASTER_MAX: u64 = 64 << 20;

const TOKEN_EXPIRED: [&str; 2] = ["EGW00121", "EGW00123"];
const RATE_LIMITED: &str = "EGW00201";

/// `~/.config/kis`
fn config_dir() -> Option<PathBuf> {
    tossinvest_core::home::home_dir().map(|h| h.join(".config/kis"))
}

/// 자격증명 파일 경로
pub(crate) fn credentials_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("credentials"))
}

/// 앱키와 앱시크릿: `KIS_APP_KEY`·`KIS_APP_SECRET`, 없으면 `~/.config/kis/credentials`
pub fn load_keys() -> Result<(String, String)> {
    load_pair("KIS_APP_KEY", "KIS_APP_SECRET", credentials_path())
        .context("한국투자증권 API를 쓰려면 한국투자증권 앱키가 필요합니다 (설정 방법: docs/auth.md의 한국투자증권 키)")
}

/// 한국투자증권이 오류라고 답한 요청
#[derive(Debug)]
pub struct Rejected {
    status: u16,
    code: String,
    msg: String,
}

impl Rejected {
    /// 주문이 처리되지 않은 것이 확실한 거절인지. 인증(EGW001xx)과 요청 한도는 HTTP 500으로 오지만 처리 전에 막힌
    /// 것이고, 그 밖의 5xx와 서버 오류(EGW…)는 처리 도중 났을 수 있다
    pub fn is_certain(&self) -> bool {
        let gateway = self.code.starts_with("EGW");
        match self.status {
            _ if self.code.starts_with("EGW001") || self.code == RATE_LIMITED => true,
            408 | 500.. => false,
            400..=499 => true,
            _ => !gateway,
        }
    }
}

/// 토큰을 받지 못해 요청을 보내지 않았다는 표시 (오류 문맥으로 붙인다)
#[derive(Debug)]
pub struct TokenFailed;

impl std::fmt::Display for TokenFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("토큰을 받지 못해 요청을 보내지 않음")
    }
}

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "한국투자증권: {} [{}]", self.msg, self.code)
    }
}

impl std::error::Error for Rejected {}

/// 한국투자증권이 거절한 오류면 그 코드 (`EGW00103` 등)
pub(crate) fn reject_code(e: &anyhow::Error) -> Option<&str> {
    e.downcast_ref::<Rejected>().map(|r| r.code.as_str())
}

pub struct Kis {
    http: reqwest::Client,
    base: String,
    key: String,
    secret: String,
    store: Option<TokenStore>,
    token: Option<(String, u64)>,
    pacer: Pacer,
}

impl Kis {
    pub fn new(http: reqwest::Client, (key, secret): (String, String)) -> Self {
        let store = config_dir().map(TokenStore::new);
        Self { http, base: BASE.into(), key, secret, store, token: None, pacer: Pacer::new(GAP) }
    }

    /// 서버 주소와 요청 시간 제한을 정하고, 토큰을 파일에 저장하지 않으며, 요청 사이를 쉬지 않는다 (테스트용)
    pub fn with_base(keys: (String, String), base: &str, timeout: Duration) -> Self {
        let http = tossinvest_core::http::client(timeout).expect("reqwest 클라이언트 생성");
        Self { base: base.into(), store: None, pacer: Pacer::new(Duration::ZERO), ..Self::new(http, keys) }
    }

    /// 같은 키와 토큰을 쓰는 다른 손잡이
    fn twin(&self) -> Self {
        Self {
            http: self.http.clone(),
            base: self.base.clone(),
            key: self.key.clone(),
            secret: self.secret.clone(),
            store: self.store.clone(),
            token: self.token.clone(),
            pacer: Pacer::new(GAP),
        }
    }

    /// 채권 호가 5단계
    pub async fn book(&mut self, code: &str) -> Result<BondBook> {
        let v = self.get(&format!("{BOND}/inquire-asking-price"), "FHKBJ773401C0", "B", code).await?;
        Ok(parse_book(output(&v)))
    }

    /// 채권 현재가
    pub async fn price(&mut self, code: &str) -> Result<BondPrice> {
        let v = self.get(&format!("{BOND}/inquire-price"), "FHKBJ773400C0", "B", code).await?;
        Ok(parse_price(output(&v)))
    }

    /// 국내 주식 현재가 (KRX). 0이거나 없으면 None
    pub async fn stock_price(&mut self, code: &str) -> Result<Option<f64>> {
        let v = self.get("domestic-stock/v1/quotations/inquire-price", "FHKST01010100", "J", code).await?;
        Ok(positive(&output(&v)["stck_prpr"]))
    }

    /// `market`은 시장 분류 코드 (J 주식, B 채권, F·CM 주간·야간 선물, O·EU 주간·야간 옵션)
    async fn get(&mut self, path: &str, tr_id: &str, market: &str, code: &str) -> Result<Value> {
        let params = [("FID_COND_MRKT_DIV_CODE", market), ("FID_INPUT_ISCD", code)];
        self.query(path, tr_id, &params, false).await.map(|(v, _)| v)
    }

    /// 조회 한 번. 토큰 만료와 요청 한도는 한 번씩 다시 묻는다. `next`면 이어지는 쪽을 달라는 요청이고,
    /// 뒤에 더 있으면 두 번째 값이 true
    async fn query(&mut self, path: &str, tr_id: &str, params: &[(&str, &str)], next: bool) -> Result<(Value, bool)> {
        let (mut renewed, mut waited) = (false, false);
        loop {
            let token = self.token().await?;
            let e = match self.request(path, tr_id, params, next, &token).await {
                Ok(v) => return Ok(v),
                Err(e) => e,
            };
            match e.downcast_ref::<Rejected>() {
                Some(r) if TOKEN_EXPIRED.contains(&r.code.as_str()) && !renewed => {
                    renewed = true;
                    self.renew(&token).await?;
                }
                Some(r) if r.code == RATE_LIMITED && !waited => {
                    waited = true;
                    tokio::time::sleep(LIMIT_WAIT).await;
                }
                _ => return Err(e),
            }
        }
    }

    async fn request(
        &self,
        path: &str,
        tr_id: &str,
        params: &[(&str, &str)],
        next: bool,
        token: &str,
    ) -> Result<(Value, bool)> {
        let req = self.http.get(format!("{}/uapi/{path}", self.base)).query(params);
        let resp = self.send(req.header("tr_cont", if next { "N" } else { "" }), tr_id, token).await?;
        let more = resp.headers().get("tr_cont").is_some_and(|c| matches!(c.as_bytes(), b"F" | b"M"));
        Ok((self.check(path, resp, &[token]).await?, more))
    }

    async fn send(&self, req: reqwest::RequestBuilder, tr_id: &str, token: &str) -> Result<reqwest::Response> {
        self.pacer.wait().await;
        req.bearer_auth(token)
            .header("appkey", &self.key)
            .header("appsecret", &self.secret)
            .header("tr_id", tr_id)
            .header("custtype", "P")
            .send()
            .await
            .map_err(|e| anyhow::Error::from(e.without_url()).context("한국투자증권 요청 실패"))
    }

    /// 주문처럼 두 번 처리되면 안 되는 요청. **한 번만 보낸다.** 토큰 무효로 막혀 처리되지 않은 것이 확실할 때만
    /// 새 토큰으로 한 번 더 보낸다. 토큰을 받지 못하면 오류에 [`TokenFailed`]가 붙는다
    pub async fn post(&mut self, path: &str, tr_id: &str, body: &Value) -> Result<Value> {
        let token = self.token().await.context(TokenFailed)?;
        match self.post_once(path, tr_id, body, &token).await {
            Err(e) if reject_code(&e).is_some_and(|c| TOKEN_EXPIRED.contains(&c)) => {
                let token = self.renew(&token).await.context(TokenFailed)?;
                self.post_once(path, tr_id, body, &token).await
            }
            r => r,
        }
    }

    async fn post_once(&self, path: &str, tr_id: &str, body: &Value, token: &str) -> Result<Value> {
        let req = self.http.post(format!("{}/uapi/{path}", self.base)).json(body);
        let resp = self.send(req, tr_id, token).await?;
        self.check(path, resp, &[token]).await
    }

    /// 응답 본문. 거절이면 [`Rejected`], JSON이 아니면 [`ApiError`]
    async fn check(&self, path: &str, resp: reqwest::Response, secrets: &[&str]) -> Result<Value> {
        let status = resp.status();
        let body = redact(&read_body(resp).await, &[secrets, &[self.key.as_str(), self.secret.as_str()]].concat());
        let v = strip_control(serde_json::from_str(&body).unwrap_or_default());
        // 조회는 msg_cd·msg1, 토큰 발급은 error_code·error_description으로 거절한다
        let text = |a: &str, b: &str| v[a].as_str().or(v[b].as_str()).unwrap_or("").trim().to_string();
        let (code, msg) = (text("msg_cd", "error_code"), text("msg1", "error_description"));
        let refused = v["rt_cd"].as_str().is_some_and(|c| c != "0");
        if refused || (!status.is_success() && !code.is_empty()) {
            return Err(Rejected { status: status.as_u16(), code, msg }.into());
        }
        if !status.is_success() {
            let (provider, status, path) = (Provider::Kis, status.as_u16(), path.to_string());
            return Err(ApiError { provider, status, path, body, retry_after: None }.into());
        }
        if !v.is_object() {
            bail!("한국투자증권 응답을 읽지 못했습니다 ({path})");
        }
        Ok(v)
    }

    /// 키가 맞는지 먼저 확인한다 (저장된 토큰이 없으면 발급)
    pub async fn login(&mut self) -> Result<()> {
        self.token().await.map(drop)
    }

    async fn token(&mut self) -> Result<String> {
        match &self.token {
            Some((t, until)) if unix_now() + TOKEN_MARGIN_SECS < *until => Ok(t.clone()),
            _ => self.renew("").await,
        }
    }

    /// 저장된 토큰을 쓰고, 없거나 만료됐거나 `bad`(서버가 거절한 토큰)와 같으면 새로 발급해 저장한다
    async fn renew(&mut self, bad: &str) -> Result<String> {
        self.token = None;
        // 여러 창이 함께 떠도 하나만 발급하도록 저장할 때까지 잠근다. 잠금을 기다리는 일은 블로킹 스레드에서 한다
        let locked = match self.store.clone() {
            Some(s) => {
                let key = self.key.clone();
                Some(tokio::task::spawn_blocking(move || s.lock().map(|f| (f, s.read(&key), s))).await??)
            }
            None => None,
        };
        if let Some((_, Some(t), _)) = &locked {
            if t.token != bad && unix_now() + TOKEN_MARGIN_SECS < t.expires_at {
                self.token = Some((t.token.clone(), t.expires_at));
                return Ok(t.token.clone());
            }
        }
        let body = json!({"grant_type": "client_credentials", "appkey": self.key, "appsecret": self.secret});
        let resp = self
            .http
            .post(format!("{}/oauth2/tokenP", self.base))
            .json(&body)
            .send()
            .await
            .context("한국투자증권 토큰 요청 실패")?;
        let v = self.check("oauth2/tokenP", resp, &[]).await.context("한국투자증권 토큰 발급 실패")?;
        let token = v["access_token"].as_str().context("한국투자증권 토큰 응답에 access_token이 없습니다")?.to_string();
        let (now, ttl) = (unix_now(), num(&v["expires_in"]).map_or(86_400, |s| s as u64));
        if let Some((_lock, _, store)) = &locked {
            if let Err(e) = store.write(&self.key, &token, ttl, now) {
                eprintln!("경고: 한국투자증권 토큰을 저장하지 못해 다음 실행 때 다시 발급합니다 ({e:#})");
            }
        }
        self.token = Some((token.clone(), now + ttl));
        Ok(token)
    }
}

impl Kis {
    /// 웹소켓 접속키. 조회용 토큰과 따로 발급되고 저장하지 않는다
    async fn approval(&self) -> Result<String> {
        let body = json!({"grant_type": "client_credentials", "appkey": self.key, "secretkey": self.secret});
        let resp = self
            .http
            .post(format!("{}/oauth2/Approval", self.base))
            .json(&body)
            .send()
            .await
            .context("한국투자증권 웹소켓 접속키 요청 실패")?;
        let v = self.check("oauth2/Approval", resp, &[]).await.context("한국투자증권 웹소켓 접속키 발급 실패")?;
        Ok(v["approval_key"].as_str().context("한국투자증권 응답에 approval_key가 없습니다")?.to_string())
    }
}

/// `output`은 객체이거나 한 칸짜리 배열
pub fn output(v: &Value) -> &Value {
    let o = &v["output"];
    o.get(0).unwrap_or(o)
}

/// 0은 값이 없다는 뜻
fn positive(v: &Value) -> Option<f64> {
    num(v).filter(|x| *x > 0.0)
}

/// "093015" → "09:30:15"
fn hms(v: &Value) -> String {
    let s = v.as_str().unwrap_or("");
    match (s.get(..2), s.get(2..4), s.get(4..6)) {
        (Some(h), Some(m), Some(sec)) if s != "000000" => format!("{h}:{m}:{sec}"),
        _ => String::new(),
    }
}

pub(crate) fn parse_book(o: &Value) -> BondBook {
    let side = |price: &str, qty: &str, yld: &str| -> Vec<BondLevel> {
        (1..=5)
            .filter_map(|i| {
                Some(BondLevel {
                    price: positive(&o[format!("{price}{i}")])?,
                    qty: num(&o[format!("{qty}{i}")]).unwrap_or(0.0),
                    yld: num(&o[format!("{yld}{i}")]).filter(|y| *y != 0.0),
                })
            })
            .collect()
    };
    BondBook {
        asks: side("bond_askp", "askp_rsqn", "seln_ernn_rate"),
        bids: side("bond_bidp", "bidp_rsqn", "shnu_ernn_rate"),
        ask_total: num(&o["total_askp_rsqn"]),
        bid_total: num(&o["total_bidp_rsqn"]),
        time: hms(&o["aspr_acpt_hour"]),
    }
}

pub(crate) fn parse_price(o: &Value) -> BondPrice {
    BondPrice {
        name: o["hts_kor_isnm"].as_str().unwrap_or("").trim().into(),
        price: positive(&o["bond_prpr"]),
        prev_close: positive(&o["bond_prdy_clpr"]),
        open: positive(&o["bond_oprc"]),
        high: positive(&o["bond_hgpr"]),
        low: positive(&o["bond_lwpr"]),
        yld: num(&o["ernn_rate"]).filter(|y| *y != 0.0),
        volume: num(&o["acml_vol"]),
    }
}

// ───────────────────────── 종목 목록 ─────────────────────────

/// 상장 채권 전체 (`~/.cache/tossinvest/kis-bonds.mst`)
pub async fn fetch_bonds(http: &reqwest::Client) -> Result<Vec<Bond>> {
    master(http, "bond_code", "kis-bonds.mst", "채권 종목 목록", parse_master).await
}

/// 종목 목록 파일. 하루에 한 번만 받고 `~/.cache/tossinvest`에 둔다. 새로 받지 못하면 옛 목록을 쓴다.
/// 키 없이 받는 공개 파일이다
async fn master<T>(
    http: &reqwest::Client,
    file: &str,
    cache: &str,
    label: &str,
    parse: fn(&[u8]) -> Vec<T>,
) -> Result<Vec<T>> {
    let cache = tossinvest_core::home::home_dir().map(|h| h.join(".cache/tossinvest").join(cache));
    let saved = cache.as_ref().and_then(|p| std::fs::read(p).ok());
    let age = cache.as_ref().and_then(|p| p.metadata().ok()?.modified().ok()?.elapsed().ok());
    if let Some(raw) = saved.as_ref().filter(|_| age.is_some_and(|a| a < MASTER_TTL)) {
        return Ok(parse(raw));
    }
    let got = async {
        let failed = || format!("{label}을 받지 못했습니다");
        let resp = http.get(format!("{MASTER_BASE}/{file}.mst.zip")).send().await.with_context(failed)?;
        if !resp.status().is_success() {
            bail!("{}: HTTP {}", failed(), resp.status());
        }
        let raw =
            unzip(&resp.bytes().await.with_context(failed)?).with_context(|| format!("{label}을 읽지 못했습니다"))?;
        let items = parse(&raw);
        if items.is_empty() {
            bail!("{label}의 형식이 바뀌어 읽지 못했습니다");
        }
        anyhow::Ok((raw, items))
    }
    .await;
    match (got, saved) {
        (Ok((raw, items)), _) => {
            if let Some(p) = cache {
                let _ = p.parent().map(std::fs::create_dir_all);
                let _ = atomic_write(&p, raw, Kind::Cache);
            }
            Ok(items)
        }
        (Err(_), Some(old)) => Ok(parse(&old)),
        (Err(e), None) => Err(e),
    }
}

/// zip의 첫 파일을 푼다 (파일 하나만 든 zip이라 목차는 보지 않음)
fn unzip(zip: &[u8]) -> Result<Vec<u8>> {
    let u16_at = |i: usize| Some(usize::from(u16::from_le_bytes([*zip.get(i)?, *zip.get(i + 1)?])));
    let start = || Some(30 + u16_at(26)? + u16_at(28)?);
    let body = start().and_then(|s| zip.get(s..)).filter(|_| zip.starts_with(b"PK\x03\x04") && u16_at(8) == Some(8));
    let body = body.context("zip 파일이 아닙니다")?;
    let mut raw = Vec::new();
    flate2::read::DeflateDecoder::new(body).take(MASTER_MAX).read_to_end(&mut raw).context("압축을 풀지 못했습니다")?;
    Ok(raw)
}

/// 한 줄은 107바이트 고정폭 CP949: 구분 4, 표준코드 12, 종목명 40, 유형 2, 상장일 8, 발행일 8, 상환일 8, 나머지는 쓰지 않는다.
/// 한글이 두 바이트라 글자로 바꾸기 전에 바이트로 자른다.
/// 종목이 아닌 줄(당월물·전월물 이름표)은 건너뛰고, 구분만 달리해 두 번 나오는 종목은 하나만 남긴다
fn parse_master(raw: &[u8]) -> Vec<Bond> {
    let line = |l: &[u8]| {
        let cut = |a: usize, b: usize| Some(encoding_rs::EUC_KR.decode(l.get(a..b)?).0.trim().to_string());
        let b = Bond {
            code: cut(4, 16)?,
            name: cut(16, 56)?,
            listed: cut(58, 66)?,
            issued: cut(66, 74)?,
            matures: cut(74, 82)?,
        };
        let date = |s: &str| s.len() == 8 && s.bytes().all(|x| x.is_ascii_digit());
        (tossinvest_core::bond::is_bond_code(&b.code) && date(&b.matures)).then_some(b)
    };
    let mut seen = std::collections::HashSet::new();
    raw.split(|b| *b == b'\n').filter_map(line).filter(|b| seen.insert(b.code.clone())).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mock_http::{MockServer, Reply};
    use std::io::Write;

    pub(crate) const TOKEN: &str = "POST /oauth2/tokenP";
    pub(crate) const BOOK: &str = "GET /uapi/domestic-bond/v1/quotations/inquire-asking-price";

    pub(crate) fn kis(s: &MockServer, name: &str) -> Kis {
        let dir = std::env::temp_dir().join(format!("kis-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let http = tossinvest_core::http::client(Duration::from_secs(5)).unwrap();
        let mut k = Kis::new(http, ("app-key-1234".into(), "app-secret-1234".into()));
        (k.base, k.store) = (s.base.clone(), Some(TokenStore::new(dir)));
        k
    }

    pub(crate) fn issued(token: &str) -> Reply {
        Reply::json(200, json!({"access_token": token, "expires_in": 86400}))
    }

    fn book() -> Reply {
        Reply::json(
            200,
            json!({"rt_cd": "0", "msg_cd": "MCA00000", "msg1": "정상처리", "output": {
                "aspr_acpt_hour": "101530",
                "bond_askp1": "10020.0", "askp_rsqn1": "5000", "seln_ernn_rate1": "3.650",
                "bond_askp2": "0", "askp_rsqn2": "0", "seln_ernn_rate2": "0",
                "bond_bidp1": "10010.5", "bidp_rsqn1": "300", "shnu_ernn_rate1": "3.670",
                "total_askp_rsqn": "5000", "total_bidp_rsqn": "300"}}),
        )
    }

    fn rejected(code: &str) -> Reply {
        Reply::json(500, json!({"rt_cd": "1", "msg_cd": code, "msg1": "거절"}))
    }

    #[tokio::test]
    async fn token_is_issued_once_and_shared_through_the_file() {
        let s = MockServer::start().await;
        s.on(TOKEN, [issued("tok-1")]).on(BOOK, [book(), book(), book()]);
        let mut a = kis(&s, "share");
        let b = a.book("KR2033022D33").await.unwrap();
        assert_eq!(b.asks, [BondLevel { price: 10020.0, qty: 5000.0, yld: Some(3.65) }], "0인 호가는 뺀다");
        assert_eq!((b.bids[0].price, b.time.as_str()), (10010.5, "10:15:30"));
        a.book("KR2033022D33").await.unwrap();
        // 다시 실행한 프로그램
        a.token = None;
        a.book("KR2033022D33").await.unwrap();
        assert_eq!(s.count(TOKEN), 1);
        let r = &s.requests(BOOK)[0];
        assert_eq!(
            [r.header("tr_id"), r.header("authorization"), r.header("appkey")],
            ["FHKBJ773401C0", "Bearer tok-1", "app-key-1234"]
        );
    }

    #[tokio::test]
    async fn expired_token_is_replaced_once() {
        let s = MockServer::start().await;
        s.on(TOKEN, [issued("old"), issued("new")]).on(BOOK, [rejected("EGW00123"), book()]);
        let mut k = kis(&s, "expired");
        k.book("KR2033022D33").await.unwrap();
        assert_eq!(s.requests(BOOK)[1].header("authorization"), "Bearer new");

        // 새 토큰도 거절되면 더 발급하지 않는다 (발급마다 알림톡이 간다)
        let s = MockServer::start().await;
        s.on(TOKEN, [issued("a"), issued("b"), issued("c")]).on(BOOK, [rejected("EGW00123"), rejected("EGW00123")]);
        assert!(kis(&s, "expired2").book("KR2033022D33").await.is_err());
        assert_eq!(s.count(TOKEN), 2);
    }

    #[tokio::test]
    async fn rate_limit_is_retried_and_other_errors_are_not() {
        let s = MockServer::start().await;
        s.on(TOKEN, [issued("t")]).on(BOOK, [rejected(RATE_LIMITED), book(), rejected("OPSQ0001")]);
        let mut k = kis(&s, "limit");
        k.book("KR2033022D33").await.unwrap();
        let e = k.book("KR2033022D33").await.unwrap_err().to_string();
        assert!(e.contains("거절") && e.contains("OPSQ0001"), "{e}");
        assert_eq!(s.count(BOOK), 3);
    }

    #[tokio::test]
    async fn token_errors_hide_the_keys() {
        let s = MockServer::start().await;
        let body = json!({"error_code": "EGW00103", "error_description": "유효하지 않은 app-secret-1234"});
        s.on(TOKEN, [Reply::json(403, body)]);
        let e = format!("{:#}", kis(&s, "bad").book("KR2033022D33").await.unwrap_err());
        assert!(e.contains("EGW00103") && !e.contains("app-secret-1234"), "{e}");
        let e = kis(&s, "bad2").login().await.unwrap_err();
        assert_eq!(reject_code(&e), Some("EGW00103"));
    }

    #[test]
    fn price_leaves_missing_values_empty() {
        let v = json!({"output": [{"hts_kor_isnm": "국고 ", "bond_prpr": "10012.0", "bond_oprc": "0", "ernn_rate": "3.6"}]});
        let p = parse_price(output(&v));
        assert_eq!((p.name.as_str(), p.price, p.open, p.yld), ("국고", Some(10012.0), None, Some(3.6)));
    }

    /// 실제 파일(2026-12-29)에서 옮긴 줄. 이름은 40바이트, 상환일 뒤는 공백 24개와 Y/N
    fn master_line(head: &str, name: &str, tail: &str) -> Vec<u8> {
        let mut l = head.as_bytes().to_vec();
        l.extend(&*encoding_rs::EUC_KR.encode(name).0);
        l.resize(56, b' ');
        l.extend(tail.as_bytes());
        l.resize(106, b' ');
        l.extend(if tail.is_empty() { b" \n" } else { b"N\n" });
        l
    }

    #[test]
    fn master_is_unzipped_and_cut_by_bytes() {
        let raw = [
            master_line("F902KR103501GG97", "국고03250-3606(26-5)", "13202604282026061020360610"),
            master_line("F9MML11         ", "서울도철등당월물", ""),
            master_line("F902KRC035LP5695", "국고채원금01200-5609(26-8)", "11202609032026090320560910"),
            master_line("C0GAKRC035LP5695", "국고채원금01200-5609(26-8)", "11202609032026090320560910"),
        ]
        .concat();
        assert_eq!(raw.len(), 4 * 108);
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&raw).unwrap();
        let mut zip = b"PK\x03\x04".to_vec();
        zip.extend([20, 0, 0, 0, 8, 0]);
        zip.extend([0; 16]);
        zip.extend([5, 0, 0, 0]);
        zip.extend(b"a.mst");
        zip.extend(z.finish().unwrap());
        let got = parse_master(&unzip(&zip).unwrap());
        let want = Bond {
            code: "KR103501GG97".into(),
            name: "국고03250-3606(26-5)".into(),
            listed: "20260428".into(),
            issued: "20260610".into(),
            matures: "20360610".into(),
        };
        assert_eq!(got.len(), 2, "이름표와 겹친 종목은 뺀다: {got:?}");
        assert_eq!(got[0], want);
        assert!(unzip(b"<html>").is_err());
        assert!(unzip(b"PK").is_err());
    }
}
