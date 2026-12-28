//! 사용자가 직접 입력한 키움 소수점 잔고: 파일 읽기·쓰기와 현재가 붙이기.
//! 키움 REST에는 소수점 잔고 TR이 없어 `kiwoom-order frac`으로 적어 둔 값을 쓴다
//!
//! 파일은 `~/.config/kiwoom/fraction`, 한 줄에 `종목 수량 평균매입가 거래소 입력날짜 이름` (국내는 거래소 자리에 `KR`)

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use tossinvest_core::file::{atomic_write, Kind};

use crate::account::Position;
use crate::kiwoom::{is_kr_code, TokenManager};
use crate::kiwoom_rest::quote;

const HEADER: &str = "# 키움 소수점 잔고 (kiwoom-order frac으로 입력): 종목 수량 평균매입가 거래소 입력날짜 이름";

#[derive(Clone, Debug, PartialEq)]
pub struct Fraction {
    pub symbol: String,
    pub qty: f64,
    /// 평균 매입가 (국내 원, 미국 달러)
    pub avg: f64,
    /// 미국 거래소 (`ND`·`NY`·`NA`). 국내는 None
    pub exchange: Option<String>,
    /// 입력한 날짜 (YYYY-MM-DD)
    pub date: String,
    pub name: String,
}

impl Fraction {
    pub fn usd(&self) -> bool {
        self.exchange.is_some()
    }

    fn line(&self) -> String {
        let x = self.exchange.as_deref().unwrap_or("KR");
        format!("{} {} {} {x} {} {}", self.symbol, self.qty, self.avg, self.date, self.name)
    }

    fn parse(line: &str) -> Option<Self> {
        let mut it = line.split_whitespace();
        let symbol = it.next()?.to_string();
        let (qty, avg) = (amount(it.next()?)?, amount(it.next()?)?);
        let exchange = Some(it.next()?).filter(|x| *x != "KR").map(String::from);
        if is_kr_code(&symbol) != exchange.is_none() {
            return None;
        }
        let date = it.next()?.to_string();
        let name = it.collect::<Vec<_>>().join(" ");
        Some(Self { symbol, qty, avg, exchange, date, name })
    }
}

/// 0보다 큰 수. 앱 화면에서 옮겨 적기 쉽게 쉼표와 앞의 `$`·`₩`는 떼어 낸다
pub fn amount(s: &str) -> Option<f64> {
    let s = s.trim_start_matches(['$', '₩']).replace(',', "");
    let plain = s.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    s.parse().ok().filter(|v: &f64| plain && v.is_finite() && *v > 0.0)
}

pub fn path() -> Result<PathBuf> {
    let home = tossinvest_core::home::home_dir().context("HOME을 알 수 없어 소수점 잔고 파일을 찾지 못합니다")?;
    Ok(home.join(".config/kiwoom/fraction"))
}

/// 파일이 없으면 빈 목록. 읽지 못하는 줄이 있으면 조용히 빼지 않고 에러
pub fn load(path: &Path) -> Result<Vec<Fraction>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("{} 읽기 실패", path.display())),
    };
    let lines = text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.trim().starts_with('#'));
    lines
        .map(|(i, l)| {
            Fraction::parse(l).ok_or_else(|| anyhow!("{} {}번째 줄을 읽지 못했습니다: {l}", path.display(), i + 1))
        })
        .collect()
}

fn save(path: &Path, list: &[Fraction]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("{} 만들기 실패", dir.display()))?;
    }
    let lines: String = list.iter().map(|f| f.line() + "\n").collect();
    atomic_write(path, format!("{HEADER}\n{lines}"), Kind::Secret)
}

/// 넣거나 바꾼다. 돌려주는 것은 바뀌기 전 값
pub fn set(path: &Path, new: Fraction) -> Result<Option<Fraction>> {
    let mut list = load(path)?;
    let old = match list.iter_mut().find(|f| f.symbol == new.symbol) {
        Some(f) => Some(std::mem::replace(f, new)),
        None => {
            list.push(new);
            None
        }
    };
    save(path, &list)?;
    Ok(old)
}

/// 뺀 값을 돌려준다. 없던 종목이면 None
pub fn remove(path: &Path, symbol: &str) -> Result<Option<Fraction>> {
    let mut list = load(path)?;
    let Some(i) = list.iter().position(|f| f.symbol == symbol) else { return Ok(None) };
    let old = list.remove(i);
    save(path, &list)?;
    Ok(Some(old))
}

/// 종목마다 키움 현재가를 붙인다
pub async fn priced(t: &TokenManager, list: Vec<Fraction>) -> Vec<(Fraction, Result<f64>)> {
    let mut out = Vec::new();
    for f in list {
        let symbol = match &f.exchange {
            Some(x) => format!("{x}:{}", f.symbol),
            None => f.symbol.clone(),
        };
        let last = quote(t, &symbol).await.and_then(|q| q.last.ok_or_else(|| anyhow!("현재가가 없습니다")));
        out.push((f, last));
    }
    out
}

/// 현재가를 붙인 목록 → 보유 종목과, 현재가를 몰라 빠진 종목의 이름
pub fn positions(list: Vec<(Fraction, Result<f64>)>) -> (Vec<Position>, Vec<String>) {
    let (mut out, mut missing) = (Vec::new(), Vec::new());
    for (f, last) in list {
        match last {
            Ok(p) => out.push(Position { usd: f.usd(), value: f.qty * p, symbol: f.symbol, name: f.name }),
            Err(_) => missing.push(format!("키움 소수점 {}", f.symbol)),
        }
    }
    (out, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(symbol: &str, qty: f64, exchange: Option<&str>) -> Fraction {
        Fraction {
            symbol: symbol.into(),
            qty,
            avg: 180.5,
            exchange: exchange.map(Into::into),
            date: "2026-12-28".into(),
            name: "이름 둘".into(),
        }
    }

    #[test]
    fn set_replace_and_remove_round_trip() {
        let dir = std::env::temp_dir().join(format!("kiwoom-fraction-{}", std::process::id()));
        let p = dir.join("sub/fraction");
        assert!(load(&p).unwrap().is_empty());
        assert_eq!(set(&p, f("NVDA", 0.123456, Some("ND"))).unwrap(), None);
        assert_eq!(set(&p, f("005930", 0.5, None)).unwrap(), None);
        assert_eq!(set(&p, f("NVDA", 1.5, Some("ND"))).unwrap(), Some(f("NVDA", 0.123456, Some("ND"))));
        assert_eq!(load(&p).unwrap(), [f("NVDA", 1.5, Some("ND")), f("005930", 0.5, None)]);
        assert_eq!(remove(&p, "TSLA").unwrap(), None);
        assert_eq!(remove(&p, "NVDA").unwrap(), Some(f("NVDA", 1.5, Some("ND"))));
        assert_eq!(load(&p).unwrap(), [f("005930", 0.5, None)]);
        // 망가진 줄이 있으면 읽지도 덮어쓰지도 않는다
        let broken = "005930 0.5 100 KR 2026-12-28 삼성전자\nNVDA 0.1\n";
        std::fs::write(&p, broken).unwrap();
        assert!(format!("{:#}", load(&p).unwrap_err()).contains("2번째 줄"));
        assert!(set(&p, f("TSLA", 1.0, Some("ND"))).is_err() && remove(&p, "005930").is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), broken);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn amounts_accept_app_notation_only() {
        assert_eq!(
            (amount("0.123456"), amount("$1,234.5"), amount("₩70,000")),
            (Some(0.123456), Some(1234.5), Some(70000.0))
        );
        for bad in ["", "0", "-1", "nan", "inf", "1e3", "1.2.3", "0.5주"] {
            assert_eq!(amount(bad), None, "{bad}");
        }
    }

    #[test]
    fn unpriced_stock_is_reported() {
        let (p, missing) =
            positions(vec![(f("NVDA", 0.5, Some("ND")), Ok(200.0)), (f("005930", 0.5, None), Err(anyhow!("x")))]);
        assert_eq!((p.len(), p[0].usd, p[0].value), (1, true, 100.0));
        assert_eq!(missing, ["키움 소수점 005930"]);
    }
}
