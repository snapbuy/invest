//! buy·sell·cancel 인자 검증 (네트워크 없음)

use anyhow::{anyhow, bail, Result};
use tossinvest_brokers::kiwoom::{is_kr_code, split_us};
use tossinvest_core::order_safety::Action;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    pub fn ko(self) -> &'static str {
        match self {
            Side::Buy => "매수",
            Side::Sell => "매도",
        }
    }

    pub fn action(self) -> Action {
        match self {
            Side::Buy => Action::Buy,
            Side::Sell => Action::Sell,
        }
    }

    pub fn color(self) -> &'static str {
        match self {
            Side::Buy => "\x1b[31m",
            Side::Sell => "\x1b[34m",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Qty {
    Shares(u64),
    /// 매도가능수량 전부
    All,
}

#[derive(Debug, Clone)]
pub struct Req {
    pub side: Side,
    /// 국내 6자리 코드 또는 미국 티커 (`NY:IBM`처럼 거래소를 붙일 수 있음)
    pub symbol: String,
    pub qty: Qty,
    /// None이면 시장가
    pub price: Option<String>,
    /// 국내 거래소 (KRX·NXT·SOR)
    pub exchange: String,
    pub dry_run: bool,
}

#[derive(Debug, Clone)]
pub struct CancelReq {
    pub ord_no: String,
    pub symbol: Option<String>,
    pub dry_run: bool,
}

pub fn check_symbol(s: &str) -> Result<String> {
    let s = s.trim().to_uppercase();
    if s.contains('_') || (!is_kr_code(&s) && split_us(&s).is_none()) {
        bail!("종목은 국내 6자리 코드(005930) 또는 미국 티커(NVDA, NY:IBM)입니다: {s}");
    }
    Ok(s)
}

/// `--exchange` 값 (없으면 KRX)
pub fn check_exchange(x: Option<String>, kr: bool) -> Result<String> {
    match x {
        Some(_) if !kr => bail!("--exchange는 국내 주식 전용입니다 (미국은 NY:IBM처럼 종목 앞에 붙이세요)"),
        Some(x) if !["KRX", "NXT", "SOR"].contains(&x.as_str()) => bail!("--exchange는 KRX, NXT, SOR 중 하나: {x}"),
        x => Ok(x.unwrap_or_else(|| "KRX".into())),
    }
}

fn check_price(p: &str, kr: bool) -> Result<String> {
    let mut parts = p.split('.');
    let digits = |x: Option<&str>| x.is_some_and(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()));
    let ok = digits(parts.next()) && (!p.contains('.') || digits(parts.next())) && parts.next().is_none();
    if !ok || p.len() > 12 || p.parse::<f64>().unwrap_or(0.0) <= 0.0 {
        bail!("가격은 0보다 큰 숫자여야 합니다: {p}");
    }
    if kr && p.contains('.') {
        bail!("국내 주식 가격은 원 단위 정수여야 합니다: {p}");
    }
    Ok(p.to_string())
}

pub fn parse(side: Side, args: &[String]) -> Result<Req> {
    let (mut pos, mut price, mut exchange, mut dry_run) = (Vec::new(), None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| anyhow!("{a} 값이 필요합니다"));
        match a.as_str() {
            "-p" | "--price" => price = Some(val()?),
            "--exchange" => exchange = Some(val()?.to_uppercase()),
            "--dry-run" => dry_run = true,
            f if f.starts_with('-') => bail!("알 수 없는 옵션 또는 값: {f}"),
            p => pos.push(p),
        }
    }
    let [symbol, qty] = pos[..] else {
        bail!(
            "종목과 수량이 필요합니다: kiwoom-order {} <종목> <수량> [-p 가격]",
            match side {
                Side::Buy => "buy",
                Side::Sell => "sell",
            }
        );
    };
    let symbol = check_symbol(symbol)?;
    let kr = is_kr_code(&symbol);
    let qty = match qty {
        q if q.eq_ignore_ascii_case("all") && side == Side::Sell => Qty::All,
        q if q.eq_ignore_ascii_case("all") => bail!("all은 매도에만 쓸 수 있습니다. 매수는 수량을 지정하세요"),
        q => match q.parse::<u64>() {
            Ok(n) if n > 0 && q.bytes().all(|b| b.is_ascii_digit()) => Qty::Shares(n),
            _ => bail!("수량은 1 이상의 정수여야 합니다 (소수점 주문은 지원하지 않음): {q}"),
        },
    };
    let price = price.map(|p| check_price(&p, kr)).transpose()?;
    let exchange = check_exchange(exchange, kr)?;
    Ok(Req { side, symbol, qty, price, exchange, dry_run })
}

pub fn parse_cancel(args: &[String]) -> Result<CancelReq> {
    let (mut pos, mut dry_run) = (Vec::new(), false);
    for a in args {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            f if f.starts_with('-') => bail!("알 수 없는 옵션: {f}"),
            p => pos.push(p),
        }
    }
    let (no, symbol) = match pos[..] {
        [no] => (no, None),
        [no, s] => (no, Some(check_symbol(s)?)),
        _ => bail!("취소할 주문번호가 필요합니다: kiwoom-order cancel <주문번호> [종목]"),
    };
    if no.is_empty() || no.len() > 9 || !no.bytes().all(|b| b.is_ascii_digit()) {
        bail!("주문번호는 숫자입니다 (status로 확인): {no}");
    }
    Ok(CancelReq { ord_no: no.to_string(), symbol, dry_run })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    pub fn req(side: Side, s: &str) -> Req {
        parse(side, &v(s)).unwrap()
    }

    #[test]
    fn bad_input_is_rejected() {
        for bad in [
            "005930",
            "005930 0",
            "005930 1.5",
            "005930 +5",
            "005930 -5",
            "005930 all",
            "005930 1 2",
            "005930 1 -p 70000.5",
            "005930 1 -p 0",
            "005930 1 -p 7e4",
            "NVDA 1 -p 1.2.3",
            "NVDA 1 -p .5",
            "NVDA 1 --exchange NXT",
            "005930 1 --exchange XX",
            "005930_NX 1",
            "005930 1 -p",
            "005930 1 --yes",
        ] {
            assert!(parse(Side::Buy, &v(bad)).is_err(), "{bad}");
        }
        assert_eq!(req(Side::Sell, "005930 ALL").qty, Qty::All);
        assert!(parse_cancel(&v("12a")).is_err() && parse_cancel(&[]).is_err());
    }
}
