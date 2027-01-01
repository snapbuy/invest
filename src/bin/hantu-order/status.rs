//! `hantu-order status`: 예수금·보유종목·평가손익·오늘 실현손익·미체결 (국내주식). `balance`는 그중 앞의 셋만
//!
//! 한 조회가 실패해도 나머지는 보여 준다. 실패한 칸은 0이나 '없음'이 아니라 실패 이유를 적는다.
//! 화면 문자열은 status/screen.rs가 만들고 여기에는 조회와 출력 흐름만 둔다.

mod screen;

use std::io::IsTerminal;

use anyhow::{bail, Result};
use serde_json::Value;
use tossinvest_core::date::kst_ymd;
use tossinvest_tui::book_box::now_hms;

use crate::{text, Broker};

/// 조회 결과. 실패한 것은 이유를 그대로 둔다
pub struct View {
    /// 가운데를 가린 계좌번호
    pub number: String,
    pub balance: Result<Value>,
    pub buying_power: Result<f64>,
    /// `balance` 명령은 조회하지 않음
    pub today: Option<Today>,
}

pub struct Today {
    pub realized: Result<Value>,
    pub open: Result<Value>,
}

pub async fn fetch(b: &mut Broker, with_today: bool) -> View {
    let (k, a) = (&mut b.kis, &b.account);
    View {
        number: a.masked(),
        balance: k.balance(a).await,
        buying_power: k.buying_power(a, "", "", "01").await,
        today: if with_today {
            Some(Today { realized: k.realized(a, &kst_ymd(0)).await, open: k.open_orders(a).await })
        } else {
            None
        },
    }
}

pub async fn status(b: &mut Broker) -> Result<()> {
    show(fetch(b, true).await)
}

pub async fn balance(b: &mut Broker) -> Result<()> {
    show(fetch(b, false).await)
}

fn show(v: View) -> Result<()> {
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    print!("{}", screen::render(&v, &now_hms(), color));
    let today = v.today.as_ref().is_some_and(|t| t.realized.is_err() || t.open.is_err());
    if v.balance.is_err() || v.buying_power.is_err() || today {
        bail!("계좌 조회 일부가 실패했습니다 (위 내용 참고)");
    }
    Ok(())
}

/// 미체결·주문 내역 한 줄의 방향. 모르면 "-"
pub fn side_name(o: &Value) -> &'static str {
    match text(o, "sll_buy_dvsn_cd") {
        "01" => "매도",
        "02" => "매수",
        _ => "-",
    }
}

#[cfg(test)]
pub fn render(v: &View) -> String {
    screen::render(v, "10:00:00", false)
}
