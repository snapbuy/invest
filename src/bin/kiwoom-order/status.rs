//! `kiwoom-order status`: 예수금·보유종목·평가손익·당일 실현손익·미체결 (국내 + 미국)
//! `kiwoom-order balance`: 그중 예수금·보유종목·평가손익만
//!
//! 쓰는 TR:
//!   - 국내 `/api/dostk/acnt`: `ka00001` 계좌번호, `kt00001` 예수금, `kt00018` 평가잔고, `ka10075` 미체결,
//!     `ka10074` 당일 실현손익 합계, `ka10072` 종목별
//!   - 미국 `/api/us/acnt`: `ust21110` 외화예수금, `ust21070` 잔고, `ust21050` 미체결, `ust21630` 당일 실현손익
//!
//! 한 조회가 실패해도 나머지는 보여 준다. 실패한 칸은 0이나 '없음'이 아니라 실패 이유를 적는다.
//!
//! 나눈 방식: status/realized.rs 실현손익 합치기, status/screen.rs 화면 문자열. 여기에는 조회와 실행 흐름만 둔다.

mod realized;
mod screen;

use std::io::IsTerminal;

use anyhow::{bail, Result};
use serde_json::{json, Value};
use tossinvest_brokers::kiwoom::TokenManager;
use tossinvest_tui::book_box::now_hms;

use self::screen::render;
use crate::api::{
    kr_cash, kr_holdings, kr_open, kr_realized, kr_realized_rows, query, us_cash, us_holdings, us_open, us_realized,
    KR_ACNT,
};

/// 조회 결과. 실패한 것은 이유를 그대로 둔다
struct Account {
    number: Result<Value>,
    kr_cash: Result<Value>,
    kr_holdings: Result<Value>,
    us_cash: Result<Value>,
    us_holdings: Result<Value>,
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
    Account {
        number: query(t, "ka00001", KR_ACNT, json!({}), "").await,
        kr_cash: kr_cash(t).await,
        kr_holdings: kr_holdings(t).await,
        us_cash: us_cash(t).await,
        us_holdings: us_holdings(t).await,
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

pub async fn status(tokens: &TokenManager) -> Result<()> {
    show(fetch(tokens, true).await)
}

pub async fn balance(tokens: &TokenManager) -> Result<()> {
    show(fetch(tokens, false).await)
}

fn show(a: Account) -> Result<()> {
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    print!("{}", render(&a, &now_hms(), color));
    let today_failed =
        a.today.as_ref().is_some_and(|d| [&d.kr_open, &d.kr_realized, &d.kr_realized_rows].iter().any(|r| r.is_err()));
    if a.kr_cash.is_err() || a.kr_holdings.is_err() || today_failed {
        bail!("국내 계좌 조회 일부가 실패했습니다 (위 내용 참고)");
    }
    Ok(())
}
