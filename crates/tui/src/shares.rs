//! `toss-ticker ns <종목...>` / `cs <종목...>`: 종목별 발행주식수·유통주식수를 한 줄씩 출력
//!
//! 발행주식수는 네이버 증권, 유통주식수는 야후 파이낸스에서 받는다 (조회는 `tossinvest-brokers`의 `public`).
//! 토스 자격증명은 필요 없다.

use anyhow::{bail, Result};
use tossinvest_core::finance::ShareCount;
use tossinvest_core::symbol::with_commas;
use tossinvest_core::watchlist;

use crate::text::{pad, rpad, short};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// 발행주식수 (number of shares)
    Issued,
    /// 유통주식수 (circulating shares)
    Floating,
}

impl Kind {
    /// 소문자만 명령. 대문자는 종목 티커로 본다
    pub fn of(cmd: &str) -> Option<Kind> {
        match cmd.strip_prefix("--").unwrap_or(cmd) {
            "ns" => Some(Kind::Issued),
            "cs" => Some(Kind::Floating),
            _ => None,
        }
    }
}

pub const USAGE: &str = "\
사용법: toss-ticker ns <종목...>
        toss-ticker cs <종목...>

  ns: 발행주식수(상장된 주식 수)를 종목마다 한 줄로 출력합니다.
  cs: 유통주식수와 유통비율(유통 ÷ 회사 전체)을 종목마다 한 줄로 출력합니다.

  발행주식수는 그 종목만 셉니다. 삼성전자(005930)에 우선주(005935)는 들어가지 않습니다.
  미국 종목은 회사가 사들여 보관 중인 자사주를 뺀 수입니다.
  유통주식수는 대주주·임원 등이 묶어 둔 주식을 뺀, 시장에서 사고팔 수 있는 주식의 추정치입니다.
  우선주나 클래스주가 있는 회사(삼성전자, GOOGL 등)는 모두 합친 회사 전체 기준이고 줄 끝에 표시합니다.
  ETF는 유통주식수가 없습니다. TSM 같은 ADR과 BRK.B는 야후 자료의 단위가 맞지 않아 -로 둡니다.
  자료: 발행은 네이버 증권, 유통은 야후 파이낸스. 토스 자격증명 없이 됩니다.

  종목: 국내 6자리 코드(005930) 또는 해외 티커(AAPL). 쉼표나 공백으로 여러 개.

  예: toss-ticker ns 005930 NVDA
      toss-ticker cs AAPL,TSLA";

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub kind: Kind,
    pub symbols: Vec<String>,
}

/// args[0]은 "ns"/"cs". 도움말이거나 종목이 없으면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let Some(kind) = args.first().and_then(|a| Kind::of(a)) else {
        bail!("{USAGE}");
    };
    let mut symbols = Vec::new();
    for a in &args[1..] {
        if a == "-h" || a == "--help" {
            return Ok(None);
        }
        for c in watchlist::split_codes(a) {
            if c.starts_with('-') || !watchlist::valid_code(&c) {
                bail!("알 수 없는 종목코드·옵션: {c}\n\n{USAGE}");
            }
            if !symbols.contains(&c) {
                symbols.push(c);
            }
        }
    }
    Ok((!symbols.is_empty()).then_some(Opts { kind, symbols }))
}

pub struct Line {
    pub code: String,
    pub count: ShareCount,
    pub err: Option<String>,
}

fn count(v: Option<f64>) -> String {
    v.and_then(|n| with_commas(&format!("{n:.0}"))).unwrap_or_else(|| "-".into())
}

/// 자릿수를 세지 않고 읽도록 줄인 수: 58.46억주, 6,967만주
fn brief(v: Option<f64>) -> String {
    let Some(n) = v else { return "-".into() };
    let commas = |s: String| with_commas(&s).unwrap_or(s);
    if n >= 1e8 {
        commas(format!("{:.2}", n / 1e8)) + "억주"
    } else if n >= 1e4 {
        commas(format!("{:.0}", n / 1e4)) + "만주"
    } else {
        commas(format!("{n:.0}")) + "주"
    }
}

pub fn render(lines: &[Line], kind: Kind) -> String {
    let cols: &[(&str, usize)] = match kind {
        Kind::Issued => &[("발행주식수", 16), ("약", 12)],
        Kind::Floating => &[("유통주식수", 16), ("약", 12), ("유통비율", 9), ("회사 전체", 16)],
    };
    let mut out = format!("{} {}", pad("종목", 8), pad("종목명", 20));
    for (c, w) in cols {
        out += &format!(" {}", rpad(c, *w));
    }
    out += "\n";
    out += &"-".repeat(29 + cols.iter().map(|(_, w)| w + 1).sum::<usize>());
    out += "\n";
    for l in lines {
        let s = &l.count;
        let cells = match kind {
            Kind::Issued => vec![count(s.issued), brief(s.issued)],
            Kind::Floating => vec![
                count(s.float.map(|f| f.floating)),
                brief(s.float.map(|f| f.floating)),
                s.float.map_or("-".into(), |f| format!("{:.1}%", f.ratio() * 100.0)),
                count(s.float.map(|f| f.total)),
            ],
        };
        out += &format!("{} {}", pad(&l.code, 8), pad(&short(&s.name, 20), 20));
        for (c, (_, w)) in cells.iter().zip(cols) {
            out += &format!(" {}", rpad(c, *w));
        }
        if let Some(e) = &l.err {
            out += &format!("  ({e})");
        } else if kind == Kind::Floating && s.float.is_some_and(|f| f.multi_class) {
            out += "  (우선주·클래스주 포함)";
        }
        out += "\n";
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tossinvest_core::finance::FloatShares;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn args_pick_command_and_symbols() {
        let o = parse_args(&a(&["ns", "005930,nvda", "NVDA"])).unwrap().unwrap();
        assert_eq!(o, Opts { kind: Kind::Issued, symbols: a(&["005930", "NVDA"]) });
        assert_eq!(parse_args(&a(&["cs", "AAPL"])).unwrap().unwrap().kind, Kind::Floating);
        assert_eq!(Kind::of("CS"), None);
        assert!(parse_args(&a(&["cs"])).unwrap().is_none());
        assert!(parse_args(&a(&["ns", "--help"])).unwrap().is_none());
        assert!(parse_args(&a(&["ns", "-x"])).is_err());
    }

    #[test]
    fn brief_units() {
        assert_eq!(brief(Some(5846278608.0)), "58.46억주");
        assert_eq!(brief(Some(145.32e10)), "14,532.00억주");
        assert_eq!(brief(Some(69670083.0)), "6,967만주");
        assert_eq!(brief(Some(5000.0)), "5,000주");
        assert_eq!(brief(None), "-");
    }

    #[test]
    fn render_issued_and_floating() {
        let line = |issued, float| Line {
            code: "005930".into(),
            count: ShareCount { name: "삼성전자".into(), issued, float },
            err: None,
        };
        let t = render(&[line(Some(5846278608.0), None)], Kind::Issued);
        assert!(t.contains("5,846,278,608") && t.contains("58.46억주") && !t.contains("유통"), "{t}");
        let t = render(&[line(None, FloatShares::new(755.0, 1000.0, 1000.0))], Kind::Floating);
        assert!(t.contains("75.5%") && t.contains("1,000") && !t.contains("포함"), "{t}");
        let t = render(&[line(None, FloatShares::new(755.0, 800.0, 1000.0))], Kind::Floating);
        assert!(t.contains("우선주·클래스주 포함"), "{t}");
    }
}
