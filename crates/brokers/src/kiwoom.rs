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
//! 모듈: [`config`] 설정과 주소, [`token`] 토큰 발급·갱신·폐기, [`request`] REST 요청과 응답 코드,
//! [`realtime`] 실시간(메시지, 연결 하나, 연결 복구), [`seat`] 웹소켓 자리 잠금, [`symbol`] 종목코드.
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

mod config;
mod realtime;
mod request;
mod seat;
mod symbol;
mod token;

pub use crate::auth::unix_now;
pub use config::{Config, MOCK_REST_BASE, MOCK_US_WS_URL, MOCK_WS_URL, REST_BASE, US_WS_URL, WS_URL};
pub use realtime::{us_item, Event, RealData, Realtime};
pub use request::{is_wrong_server, rejected, ReissueFailed};
pub use seat::{
    hold_ticker_lock, status_running, take_status_seat, ticker_running, try_index_lock, us_first, StatusSeat,
};
pub use symbol::{is_kr_code, is_no_symbol, num, split_us, us_snapshot_found, US_EXCHANGES};
pub use token::{parse_expires_dt, Token, TokenManager, TOKEN_REFRESH_MARGIN};
pub use tossinvest_core::http::Rejected;

#[cfg(test)]
mod tests;
