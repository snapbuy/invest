//! 키움증권 REST API: 토큰 관리([`TokenManager`])와 실시간 웹소켓 클라이언트([`Realtime`])
//!
//! 자격증명은 환경변수에서 읽는다 ([`Config::from_env`]):
//!   - `KIWOOM_APP_KEY` (또는 `KIWOOM_APPKEY`)
//!   - `KIWOOM_SECRET_KEY` (또는 `KIWOOM_SECRETKEY`)
//!   - `KIWOOM_MOCK=1`이면 모의투자 서버(`mockapi.kiwoom.com`)
//!   - 실계좌 조회(`kiwoom-order`)는 [`Config::real_from_env`]: 항상 실전 서버
//!
//! 실시간 흐름: 접속 → `{"trnm":"LOGIN","token":..}` → 응답 확인 → `REG` 재등록 → 수신.
//! 서버가 보내는 `PING`은 받은 그대로 돌려보낸다. 연결이 끊기면(오류·close·무수신) 지수 백오프로
//! 다시 접속하고, 등록해 둔 종목을 모두 다시 `REG`한다 (서버는 끊기면 등록을 잊는다).
//! 토큰은 만료 [`TOKEN_REFRESH_MARGIN`] 전에 미리 다시 받고, 로그인이 8005(토큰 무효)로 실패하면
//! 버리고 새로 받는다.
//!
//! ```no_run
//! # async fn demo() -> anyhow::Result<()> {
//! use tossinvest_brokers::kiwoom::{Config, Event, Realtime, TokenManager};
//! let _ = rustls::crypto::ring::default_provider().install_default();
//! let cfg = Config::from_env()?;
//! let tokens = TokenManager::new(cfg.clone());
//! let (rt, mut rx) = Realtime::spawn(tokens, cfg.ws_url());
//! rt.register("1", &["001", "101"], &["0J"]); // 코스피·코스닥 업종지수
//! while let Some(ev) = rx.recv().await {
//!     if let Event::Real(r) = ev {
//!         println!("{} {} {:?}", r.kind, r.item, r.values.get("10"));
//!     }
//! }
//! # Ok(()) }
//! ```

use anyhow::{bail, Context, Result};
use serde_json::Value;

pub use crate::auth::unix_now;
pub use tossinvest_core::http::Rejected;

pub const REST_BASE: &str = "https://api.kiwoom.com";
pub const MOCK_REST_BASE: &str = "https://mockapi.kiwoom.com";
pub const WS_URL: &str = "wss://api.kiwoom.com:10000/api/dostk/websocket";
pub const MOCK_WS_URL: &str = "wss://mockapi.kiwoom.com:10000/api/dostk/websocket";
/// 미국주식 실시간 (`FE` 체결, `FT` 10호가). 종목은 [`us_item`]으로 만든다
pub const US_WS_URL: &str = "wss://api.kiwoom.com:10000/api/us/websocket";
pub const MOCK_US_WS_URL: &str = "wss://mockapi.kiwoom.com:10000/api/us/websocket";

/// 만료 이만큼 전에 토큰을 새로 받는다
pub const TOKEN_REFRESH_MARGIN: std::time::Duration = std::time::Duration::from_secs(10 * 60);
// ───────────────────────── 설정 ─────────────────────────

#[derive(Clone)]
pub struct Config {
    pub app_key: String,
    pub secret_key: String,
    /// 모의투자 서버 사용
    pub mock: bool,
    /// `KIWOOM_MOCK`이 없어서 서버를 정하지 않음: [`TokenManager::start`]가 키에 맞는 서버를 찾는다
    pub detect_server: bool,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config").field("app_key", &"***").field("secret_key", &"***").field("mock", &self.mock).finish()
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let var = |names: &[&str]| names.iter().find_map(|n| std::env::var(n).ok().filter(|s| !s.trim().is_empty()));
        let app_key = var(&["KIWOOM_APP_KEY", "KIWOOM_APPKEY"]).context("KIWOOM_APP_KEY 환경변수가 없습니다")?;
        let secret_key =
            var(&["KIWOOM_SECRET_KEY", "KIWOOM_SECRETKEY"]).context("KIWOOM_SECRET_KEY 환경변수가 없습니다")?;
        let mock_var = var(&["KIWOOM_MOCK"]);
        let mock = mock_var.as_deref().is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "on"));
        Ok(Self {
            app_key: app_key.trim().to_string(),
            secret_key: secret_key.trim().to_string(),
            mock,
            detect_server: mock_var.is_none(),
        })
    }

    /// 실계좌 전용 설정 (`kiwoom-order`). `KIWOOM_MOCK`과 관계없이 항상 실전 서버만 쓴다.
    ///
    /// 시세용 `KIWOOM_APP_KEY`가 모의투자 키여도 같이 둘 수 있게 `KIWOOM_REAL_APP_KEY`·
    /// `KIWOOM_REAL_SECRET_KEY`를 먼저 보고, 둘 다 없을 때만 기본 키를 쓴다
    pub fn real_from_env() -> Result<Self> {
        Self::real_from(|n| std::env::var(n).ok())
    }

    fn real_from(var: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let get = |n: &str| var(n).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let (app_key, secret_key) = match (get("KIWOOM_REAL_APP_KEY"), get("KIWOOM_REAL_SECRET_KEY")) {
            (Some(a), Some(s)) => (a, s),
            // 한쪽만 있을 때 다른 키와 섞어 쓰지 않는다
            (Some(_), None) => bail!("KIWOOM_REAL_SECRET_KEY 환경변수가 없습니다"),
            (None, Some(_)) => bail!("KIWOOM_REAL_APP_KEY 환경변수가 없습니다"),
            (None, None) => (
                get("KIWOOM_APP_KEY")
                    .or_else(|| get("KIWOOM_APPKEY"))
                    .context("KIWOOM_REAL_APP_KEY(실전투자 앱키) 환경변수가 없습니다")?,
                get("KIWOOM_SECRET_KEY")
                    .or_else(|| get("KIWOOM_SECRETKEY"))
                    .context("KIWOOM_REAL_SECRET_KEY(실전투자 시크릿키) 환경변수가 없습니다")?,
            ),
        };
        Ok(Self { app_key, secret_key, mock: false, detect_server: false })
    }

    pub fn rest_base(&self) -> &'static str {
        if self.mock {
            MOCK_REST_BASE
        } else {
            REST_BASE
        }
    }

    /// 미국주식 실시간 웹소켓 주소
    pub fn us_ws_url(&self) -> &'static str {
        if self.mock {
            MOCK_US_WS_URL
        } else {
            US_WS_URL
        }
    }

    pub fn ws_url(&self) -> &'static str {
        if self.mock {
            MOCK_WS_URL
        } else {
            WS_URL
        }
    }
}

// ───────────────────────── 웹소켓 자리 ─────────────────────────
//
// 키움은 앱키당 웹소켓을 하나만 둔다. 같은 키로 두 번째 접속이 오면 서버가 먼저 붙은 쪽을 닫는다.
// 주소가 다른 국내와 미국도 서로 끊으므로, 둘 다 볼 때는 한쪽만 접속한다 ([`us_first`], [`Realtime::pause`]).
// 그래서 kiwoom-ticker가 실행 중이면 다른 프로그램(toss-ticker sml kr의 지수 상자)은 접속하지 않는다:
//   - `ws.lock`: kiwoom-ticker가 실행 내내 잡는다 ([`hold_ticker_lock`]).
//     다른 프로그램은 [`ticker_running`]으로 잠깐 확인만 하고 잡지 않는다.
//   - `status.lock`: 실시간 `kiwoom-order status` 창 하나만 잡는다. 앱키가 kiwoom-ticker와 같으면 `ws.lock`도 잡아
//     kiwoom-ticker와 같은 우선순위를 갖는다 ([`take_status_seat`]).
//   - `index.lock`: 지수 상자를 키움으로 받는 프로그램 하나만 잡는다 (sml kr 창 두 개가 서로 밀어내지 않게).
// 위치: `$KIWOOM_LOCK_DIR`, 없으면 `~/.config/kiwoom`.

/// 국내·미국을 함께 볼 때 실시간을 미국에 쓸 시각인지. 평일 08:00~20:00(한국 시간, 넥스트레이드 포함 거래 시간)은
/// 국내, 나머지는 미국. `now`는 유닉스 초
pub fn us_first(now: u64) -> bool {
    let kst = now as i64 + 9 * 3600;
    let weekday = (kst.div_euclid(86_400) + 4).rem_euclid(7); // 0 = 일요일
    !((1..=5).contains(&weekday) && (8 * 3600..20 * 3600).contains(&kst.rem_euclid(86_400)))
}

fn lock_path(name: &str) -> Option<std::path::PathBuf> {
    let dir = match std::env::var_os("KIWOOM_LOCK_DIR") {
        Some(d) => std::path::PathBuf::from(d),
        None => tossinvest_core::home::home_dir()?.join(".config/kiwoom"),
    };
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(name))
}

fn open_lock(name: &str) -> Option<std::fs::File> {
    tossinvest_core::file::open_lock(&lock_path(name)?).ok()
}

/// kiwoom-ticker 시작 때 부름: 프로세스가 끝날 때까지 `ws.lock`을 잡는다.
/// 다른 프로그램이 확인하느라 잠깐 잡고 있을 수 있어서 별도 스레드에서 기다려 잡는다
pub fn hold_ticker_lock() {
    let Some(f) = open_lock("ws.lock") else { return };
    std::thread::spawn(move || {
        if f.lock().is_ok() {
            loop {
                std::thread::park(); // 잠금을 쥔 채로 프로세스 끝까지
            }
        }
    });
}

/// kiwoom-ticker가 실행 중인지 (`ws.lock`이 잡혀 있는지). 확인한 뒤 곧바로 놓는다
pub fn ticker_running() -> bool {
    let Some(f) = open_lock("ws.lock") else { return false };
    match f.try_lock() {
        Ok(()) => {
            let _ = f.unlock();
            false
        }
        Err(_) => true,
    }
}

/// 지수 상자용 자리 (`index.lock`). 얻으면 파일을 쥐고 있는 동안 내 차지, 다른 프로세스가 쥐고 있으면 None
pub fn try_index_lock() -> Option<std::fs::File> {
    let f = open_lock("index.lock")?;
    f.try_lock().ok()?;
    Some(f)
}

/// `kiwoom-order status` 실시간 연결 자리. 버리면 놓는다
pub struct StatusSeat {
    _locks: Vec<std::fs::File>,
}

/// 실시간 계좌 창의 자리를 얻는다. 누가 이미 연결을 쓰고 있으면 그 이름을 돌려준다.
/// `shares_ticker_key`: kiwoom-ticker와 같은 앱키를 쓰는지 (다른 키면 서로 끊지 않으므로 따지지 않는다).
/// 잠금 파일을 만들 수 없는 곳에서는 잠금 없이 자리를 준다
pub fn take_status_seat(shares_ticker_key: bool) -> std::result::Result<StatusSeat, &'static str> {
    let mut locks = Vec::new();
    let wanted =
        [("status.lock", "다른 kiwoom-order status 창", true), ("ws.lock", "kiwoom-ticker", shares_ticker_key)];
    for (name, who, needed) in wanted {
        let Some(f) = needed.then(|| open_lock(name)).flatten() else { continue };
        if f.try_lock().is_err() {
            return Err(who);
        }
        locks.push(f);
    }
    Ok(StatusSeat { _locks: locks })
}

/// 실시간 `kiwoom-order status` 창이 떠 있는지. 같은 키의 토큰을 쓰고 있을 수 있어 폐기 전에 확인한다
pub fn status_running() -> bool {
    open_lock("status.lock").is_some_and(|f| f.try_lock().is_err())
}

// ───────────────────────── 종목·값 ─────────────────────────

/// 미국주식 거래소 (나스닥 → 뉴욕 → 아멕스 순서로 찾는다)
pub const US_EXCHANGES: [&str; 3] = ["ND", "NY", "NA"];

/// 국내 종목코드 (6자리, 뒤에 _NX/_AL)
pub fn is_kr_code(code: &str) -> bool {
    let (base, suffix) = code.split_once('_').map_or((code, ""), |(b, x)| (b, x));
    base.len() == 6
        && base.bytes().next().is_some_and(|b| b.is_ascii_digit())
        && base.bytes().all(|b| b.is_ascii_alphanumeric())
        && ["", "NX", "AL"].contains(&suffix)
}

/// "NVDA" → (None, "NVDA"), "NY:IBM" → (Some("NY"), "IBM")
pub fn split_us(arg: &str) -> Option<(Option<&str>, &str)> {
    let (exch, sym) = match arg.split_once(':') {
        Some((x, s)) if US_EXCHANGES.contains(&x) => (Some(x), s),
        Some(_) => return None,
        None => (None, arg),
    };
    let ok = !sym.is_empty()
        && sym.len() <= 12
        && sym.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && sym.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    ok.then_some((exch, sym))
}

/// `usa20101` 응답에 종목이 들어 있나 (없는 거래소로 물으면 빈 값이 온다)
pub fn us_snapshot_found(v: &Value) -> bool {
    let has = |k: &str| v[k].as_str().is_some_and(|s| !s.trim().is_empty());
    has("stk_nm") || v["cur_prc"].as_str().and_then(num).is_some_and(|p| p != 0.0)
}

/// 1903: 종목 정보 없음 (그 거래소에 없는 종목)
pub fn is_no_symbol(msg: &str) -> bool {
    msg.contains("1903")
}

pub use tossinvest_core::value::parse_num as num;

mod realtime;
mod token;

pub use realtime::{us_item, Event, RealData, Realtime};
pub use token::{is_wrong_server, parse_expires_dt, rejected, ReissueFailed, Token, TokenManager};

#[cfg(test)]
mod tests;
