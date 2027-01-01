//! buy·sell·cancel 인자 검증 (네트워크 없음)

use anyhow::{anyhow, bail, Result};
use tossinvest_brokers::kiwoom::is_kr_code;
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
    /// 국내 6자리 코드
    pub symbol: String,
    pub qty: Qty,
    /// None이면 시장가
    pub price: Option<String>,
    /// 거래소 (KRX·NXT·SOR)
    pub exchange: String,
    pub dry_run: bool,
}

impl Req {
    /// 주문구분: 00 지정가, 01 시장가
    pub fn ord_dvsn(&self) -> &'static str {
        if self.price.is_some() {
            "00"
        } else {
            "01"
        }
    }
}

#[derive(Debug, Clone)]
pub struct CancelReq {
    pub ord_no: String,
    pub dry_run: bool,
}

fn check_symbol(s: &str) -> Result<String> {
    let s = s.trim().to_uppercase();
    if s.contains('_') || !is_kr_code(&s) {
        bail!("종목은 국내 6자리 코드(005930)입니다. 해외주식은 지원하지 않습니다: {s}");
    }
    Ok(s)
}

fn check_price(p: &str) -> Result<String> {
    if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) || p.bytes().all(|b| b == b'0') {
        bail!("가격은 0보다 큰 원 단위 정수여야 합니다: {p}");
    }
    Ok(p.trim_start_matches('0').to_string())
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
            "종목과 수량이 필요합니다: hantu-order {} <종목> <수량> [-p 가격]",
            match side {
                Side::Buy => "buy",
                Side::Sell => "sell",
            }
        );
    };
    let symbol = check_symbol(symbol)?;
    let qty = match qty {
        q if q.eq_ignore_ascii_case("all") && side == Side::Sell => Qty::All,
        q if q.eq_ignore_ascii_case("all") => bail!("all은 매도에만 쓸 수 있습니다. 매수는 수량을 지정하세요"),
        q => match q.parse::<u64>() {
            Ok(n) if n > 0 && q.bytes().all(|b| b.is_ascii_digit()) => Qty::Shares(n),
            _ => bail!("수량은 1 이상의 정수여야 합니다 (소수점 주문은 지원하지 않음): {q}"),
        },
    };
    let price = price.map(|p| check_price(&p)).transpose()?;
    let exchange = exchange.unwrap_or_else(|| "KRX".into());
    if !["KRX", "NXT", "SOR"].contains(&exchange.as_str()) {
        bail!("--exchange는 KRX, NXT, SOR 중 하나: {exchange}");
    }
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
    let [no] = pos[..] else {
        bail!("취소할 주문번호 하나가 필요합니다: hantu-order cancel <주문번호>")
    };
    if no.is_empty() || no.len() > 10 || !no.bytes().all(|b| b.is_ascii_digit()) {
        bail!("주문번호는 숫자입니다 (status로 확인): {no}");
    }
    Ok(CancelReq { ord_no: no.to_string(), dry_run })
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
            "NVDA 1",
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
