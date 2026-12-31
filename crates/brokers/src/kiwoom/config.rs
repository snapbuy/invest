//! 키움 접속 설정: 환경변수의 앱키, 실전·모의투자 서버 주소.

use anyhow::{bail, Context, Result};

pub const REST_BASE: &str = "https://api.kiwoom.com";
pub const MOCK_REST_BASE: &str = "https://mockapi.kiwoom.com";
pub const WS_URL: &str = "wss://api.kiwoom.com:10000/api/dostk/websocket";
pub const MOCK_WS_URL: &str = "wss://mockapi.kiwoom.com:10000/api/dostk/websocket";
/// 미국주식 실시간 (`FE` 체결, `FT` 10호가). 종목은 [`us_item`]으로 만든다
pub const US_WS_URL: &str = "wss://api.kiwoom.com:10000/api/us/websocket";
pub const MOCK_US_WS_URL: &str = "wss://mockapi.kiwoom.com:10000/api/us/websocket";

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

    pub(super) fn real_from(var: impl Fn(&str) -> Option<String>) -> Result<Self> {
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
