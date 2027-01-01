//! `kiwoom-order status`: 터미널이면 실시간 화면([`live`]), `--once`거나 터미널이 아니면 한 번 출력.
//! 예수금·보유종목·평가손익·당일 실현손익·미체결 (국내 + 미국)
//! `kiwoom-order balance`: 그중 예수금·보유종목·평가손익만
//!
//! 쓰는 TR:
//!   - 국내 `/api/dostk/acnt`: `ka00001` 계좌번호, `kt00001` 예수금, `kt00018` 평가잔고, `ka10075` 미체결,
//!     `ka10074` 당일 실현손익 합계, `ka10072` 종목별
//!   - 미국 `/api/us/acnt`: `ust21110` 외화예수금, `ust21070` 잔고, `ust21050` 미체결, `ust21630` 당일 실현손익
//!
//! 한 조회가 실패해도 나머지는 보여 준다. 실패한 칸은 0이나 '없음'이 아니라 실패 이유를 적는다.
//!
//! 나눈 방식: status/live.rs 실시간 화면의 흐름(live/: input 키, view 화면 문자열), order_event.rs 실시간 주문 알림 해석,
//! revalue.rs 새 현재가로 평가금액·손익 다시 계산, realized.rs 실현손익 합치기, fraction.rs 직접 입력한 소수점 잔고, screen.rs 계좌 화면 문자열.
//! 여기에는 조회와 한 번 출력하는 흐름만 둔다.

mod fraction;
mod live;
mod order_event;
mod realized;
mod revalue;
mod screen;

use std::io::IsTerminal;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tossinvest_brokers::kiwoom::TokenManager;
use tossinvest_tui::book_box::now_hms;

use self::screen::{render, render_fraction};
use crate::api::{
    kr_cash, kr_holdings, kr_open, kr_realized, kr_realized_rows, query, us_cash, us_holdings, us_open, us_realized,
    KR_ACNT,
};
use crate::frac::Side;

/// 조회 결과. 실패한 것은 이유를 그대로 둔다
struct Account {
    number: Result<Value>,
    kr_cash: Result<Value>,
    kr_holdings: Result<Value>,
    us_cash: Result<Value>,
    us_holdings: Result<Value>,
    /// 직접 입력한 소수점 잔고 (`*_holdings`와 같은 모양)
    kr_fraction: Result<Value>,
    us_fraction: Result<Value>,
    /// `balance`는 조회하지 않음
    today: Option<Today>,
}

/// 당일 실현손익과 미체결
struct Today {
    kr_open: Result<Value>,
    kr_realized: Result<Value>,
    kr_realized_rows: Result<Value>,
    us_open: Result<Value>,
    us_realized: Result<Value>,
}

async fn fetch(t: &TokenManager, with_today: bool) -> Account {
    let (kr_fraction, us_fraction) = fraction::fetch(t, None).await;
    Account {
        number: query(t, "ka00001", KR_ACNT, json!({}), "").await,
        kr_cash: kr_cash(t).await,
        kr_holdings: kr_holdings(t).await,
        us_cash: us_cash(t).await,
        us_holdings: us_holdings(t).await,
        kr_fraction,
        us_fraction,
        today: if with_today { Some(fetch_today(t).await) } else { None },
    }
}

async fn fetch_today(t: &TokenManager) -> Today {
    Today {
        kr_open: kr_open(t).await,
        kr_realized: kr_realized(t).await,
        kr_realized_rows: kr_realized_rows(t).await,
        us_open: us_open(t).await,
        us_realized: us_realized(t).await,
    }
}

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub once: bool,
    /// 실시간 화면에서 REST로 전체를 다시 맞추는 간격(초)
    pub interval: u64,
}

pub fn parse(args: &[String]) -> Result<Opts> {
    let mut o = Opts { once: false, interval: 5 };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--once" => o.once = true,
            "--interval" => {
                let v = it.next().context("--interval 뒤에 초를 적으세요 (예: --interval 60)")?;
                o.interval = v.parse().ok().filter(|n| (5..=3600).contains(n)).context("--interval은 5~3600초")?;
            }
            _ => bail!("status가 모르는 인자: {a} (쓸 수 있는 것: --once, --interval 초)"),
        }
    }
    Ok(o)
}

pub async fn status(tokens: &TokenManager, o: &Opts) -> Result<()> {
    if o.once || !std::io::stdout().is_terminal() {
        return show(fetch(tokens, true).await);
    }
    live::run(tokens, std::time::Duration::from_secs(o.interval)).await
}

pub async fn balance(tokens: &TokenManager) -> Result<()> {
    show(fetch(tokens, false).await)
}

/// `kiwoom-order frac`: 직접 입력한 소수점 잔고만
pub async fn show_fraction(t: &TokenManager, side: Option<Side>) -> Result<()> {
    let (kr, us) = fraction::fetch(t, side).await;
    print!("{}", render_fraction(&kr, &us, use_color()));
    Ok(())
}

fn use_color() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn show(a: Account) -> Result<()> {
    print!("{}", render(&a, &now_hms(), use_color()));
    let today_failed =
        a.today.as_ref().is_some_and(|d| [&d.kr_open, &d.kr_realized, &d.kr_realized_rows].iter().any(|r| r.is_err()));
    if a.kr_cash.is_err() || a.kr_holdings.is_err() || today_failed {
        bail!("국내 계좌 조회 일부가 실패했습니다 (위 내용 참고)");
    }
    Ok(())
}

#[cfg(test)]
mod response_tests;
