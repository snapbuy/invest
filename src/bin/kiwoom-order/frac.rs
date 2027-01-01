//! `kiwoom-order frac`: 키움 API가 주지 않는 소수점 잔고를 직접 입력·수정·삭제. 주문은 내지 않는다

use anyhow::{anyhow, bail, Result};
use tossinvest_brokers::kiwoom::{is_kr_code, TokenManager};
use tossinvest_brokers::kiwoom_fraction::{amount, load, path, remove, set, Fraction};
use tossinvest_brokers::kiwoom_rest::quote;
use tossinvest_core::date::kst_ymd;
use tossinvest_tui::book_box::fmt_qty;

use crate::{api::money, order::check_symbol, status};

const USAGE: &str = "\
사용법:
  kiwoom-order frac                          입력해 둔 소수점 잔고와 수익률 (국내, 미국 순서)
  kiwoom-order frac kr                       국내만 (us는 미국만)
  kiwoom-order frac <종목> <수량> <평균매입가>   입력 (이미 있으면 바꿈). 예: kiwoom-order frac NVDA 0.1234 180.5
  kiwoom-order frac rm <종목>                 삭제";

/// 한쪽 시장만 볼 때
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Kr,
    Us,
}

impl Side {
    pub fn has(self, f: &Fraction) -> bool {
        f.usd() == (self == Side::Us)
    }
}

#[derive(Debug, PartialEq)]
pub enum Req {
    List(Option<Side>),
    Set { symbol: String, qty: f64, avg: f64 },
    Remove(String),
}

pub fn parse(args: &[String]) -> Result<Req> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let number = |s: &str, what: &str| amount(s).ok_or_else(|| anyhow!("{what}는 0보다 큰 숫자여야 합니다: {s}"));
    match args[..] {
        [] => Ok(Req::List(None)),
        [s] if s.eq_ignore_ascii_case("kr") => Ok(Req::List(Some(Side::Kr))),
        [s] if s.eq_ignore_ascii_case("us") => Ok(Req::List(Some(Side::Us))),
        ["rm", s] => {
            let s = check_symbol(s)?;
            Ok(Req::Remove(s.split_once(':').map_or(s.as_str(), |(_, s)| s).to_string()))
        }
        [s, qty, avg] => {
            Ok(Req::Set {
                symbol: check_symbol(s)?, qty: number(qty, "수량(주)")?, avg: number(avg, "평균매입가")?
            })
        }
        _ => bail!("인자가 맞지 않습니다\n{USAGE}"),
    }
}

/// 로그인 없이 끝나는 일이면 처리하고 true
pub fn offline(r: &Req) -> Result<bool> {
    let path = path()?;
    match r {
        Req::Remove(s) => match remove(&path, s)? {
            Some(f) => println!("삭제: {}", describe(&f)),
            None => bail!("입력해 둔 소수점 잔고에 {s}가 없습니다"),
        },
        Req::List(side) => {
            let list = load(&path)?;
            if list.iter().any(|f| side.is_none_or(|s| s.has(f))) {
                return Ok(false);
            }
            match side {
                Some(s) if !list.is_empty() => {
                    let (this, other) = if *s == Side::Us { ("미국", "국내") } else { ("국내", "미국") };
                    println!("입력해 둔 {this} 소수점 잔고가 없습니다. {other} 종목은 {}개 있습니다.", list.len());
                }
                _ => println!("입력해 둔 소수점 잔고가 없습니다.\n{USAGE}"),
            }
        }
        Req::Set { .. } => return Ok(false),
    }
    Ok(true)
}

pub async fn frac(t: &TokenManager, r: &Req) -> Result<()> {
    if let Req::Set { symbol, qty, avg } = r {
        // 오타를 막고 이름과 거래소를 얻기 위해 종목부터 확인한다
        let q = quote(t, symbol).await?;
        let (exchange, symbol) = match q.us {
            Some((x, s)) => (Some(x), s),
            None => (None, symbol.clone()),
        };
        let d = kst_ymd(0);
        let date = format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..]);
        let new = Fraction { symbol, qty: *qty, avg: *avg, exchange, date, name: q.name };
        println!("저장: {}", describe(&new));
        if let Some(old) = set(&path()?, new)? {
            println!("이전: {}", describe(&old));
        }
    }
    let side = if let Req::List(side) = r { *side } else { None };
    status::show_fraction(t, side).await
}

fn describe(f: &Fraction) -> String {
    let avg = money(Some(f.avg), !is_kr_code(&f.symbol));
    format!("{} {} {}주, 평균매입가 {avg} ({} 입력)", f.symbol, f.name, fmt_qty(f.qty), f.date)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Req> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn parses_list_set_and_remove() {
        assert_eq!(p("").unwrap(), Req::List(None));
        assert_eq!(p("kr").unwrap(), Req::List(Some(Side::Kr)));
        assert_eq!(p("US").unwrap(), Req::List(Some(Side::Us)));
        assert_eq!(p("nvda 0.1234 $1,180.5").unwrap(), Req::Set { symbol: "NVDA".into(), qty: 0.1234, avg: 1180.5 });
        assert_eq!(p("rm ny:ibm").unwrap(), Req::Remove("IBM".into()));
        // RM도 실제 티커라 인자가 셋이면 입력으로 본다
        assert_eq!(p("RM 1.5 20").unwrap(), Req::Set { symbol: "RM".into(), qty: 1.5, avg: 20.0 });
        for bad in ["NVDA", "NVDA 0.1", "NVDA 0 180", "NVDA 0.1 -3", "삼성전자 0.1 70000", "rm", "NVDA 1 2 3"] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }
}
