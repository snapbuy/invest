//! `toss-ticker wt`: 변동성에 맞춘 목표 비중의 옵션과 표

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::weight::{Weight, BAND, LOSS_LIMIT};
use tossinvest_core::watchlist;

use crate::text::{pad, rpad, short};

/// 종목을 생략했을 때: S&P 500, 나스닥 100, 코스피 200 ETF
const DEFAULT_SYMBOLS: [&str; 3] = ["SPY", "QQQ", "069500"];
const LIMITS: std::ops::RangeInclusive<f64> = 1.0..=50.0;

pub const USAGE: &str = "\
사용법: toss-ticker wt [종목...] [-l 손실한도%]

  오래 보유하면서 변동성이 커지면 줄이고 작아지면 늘리는 전략의 목표 비중을 보여 줍니다. 주문은 하지 않습니다.
  종목을 생략하면 지수 ETF 셋(SPY, QQQ, KODEX 200)입니다.

  목표 비중   그 종목 하나와 현금만 가질 때 종목에 둘 비율. 20거래일 동안 3σ만큼 빠져도
              투자금 손실이 한도 안팎이 되는 값이고 100%를 넘지 않습니다
  유지 범위   지금 비중이 이 안이면 그대로 두고, 벗어나면 목표 비중에 맞춥니다 (목표 ±10%p)
  변동성      최근 20거래일 등락의 표준편차를 1년치로 환산한 값. 끝난 봉만 쓰므로 장중에는 바뀌지 않습니다

  -l, --limit N   손실 한도(투자금의 %, 1~50, 기본 15). 줄이면 비중도 줄어듭니다

  과거 지수에서 최대 낙폭은 줄었지만 수익률은 100% 보유보다 낮았습니다. 한도를 넘는 손실도 날 수 있습니다.

  예: toss-ticker wt
      toss-ticker wt 005930 NVDA
      toss-ticker wt SPY -l 10";

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub symbols: Vec<String>,
    /// 손실 한도 (투자금의 %)
    pub limit: f64,
}

pub fn is_cmd(cmd: &str) -> bool {
    matches!(cmd, "wt" | "--wt")
}

/// args[0]은 "wt". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut symbols: Vec<String> = Vec::new();
    let mut limit = LOSS_LIMIT;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "-l" | "--limit" => {
                let v = it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"))?;
                limit =
                    v.trim_end_matches('%').parse().ok().filter(|n| LIMITS.contains(n)).ok_or_else(|| {
                        anyhow!("손실 한도는 {}~{}% 숫자여야 합니다: {v}", LIMITS.start(), LIMITS.end())
                    })?;
            }
            _ => {
                for c in watchlist::split_codes(a) {
                    if c.starts_with('-') || !watchlist::valid_code(&c) {
                        bail!("알 수 없는 종목코드·옵션: {c}\n\n{USAGE}");
                    }
                    if !symbols.contains(&c) {
                        symbols.push(c);
                    }
                }
            }
        }
    }
    if symbols.is_empty() {
        symbols = DEFAULT_SYMBOLS.map(String::from).to_vec();
    }
    Ok(Some(Opts { symbols, limit }))
}

pub struct Line {
    pub code: String,
    pub name: String,
    pub weight: Result<Weight, String>,
}

pub fn render(lines: &[Line], limit: f64, color: bool) -> String {
    let (bold, dim, rst) = if color { ("\x1b[1m", "\x1b[2m", "\x1b[0m") } else { ("", "", "") };
    let mut out = format!(
        "변동성 목표 비중 (20거래일 손실 한도 {limit}%)\n{} {} {} {} {}  기준일\n{}\n",
        pad("종목", 8),
        pad("종목명", 20),
        rpad("변동성", 8),
        rpad("목표 비중", 10),
        rpad("유지 범위", 12),
        "-".repeat(74)
    );
    for l in lines {
        out += &format!("{} {} ", pad(&l.code, 8), pad(&short(&l.name, 20), 20));
        match &l.weight {
            Ok(w) => {
                let (lo, hi) = w.keep();
                let keep = if lo == hi { format!("{lo:.0}%") } else { format!("{lo:.0}~{hi:.0}%") };
                out += &format!(
                    "{} {bold}{}{rst} {}  {}\n",
                    rpad(&format!("{:.1}%", w.vol), 8),
                    rpad(&format!("{:.0}%", w.target), 10),
                    rpad(&keep, 12),
                    w.at.get(..10).unwrap_or(&w.at)
                );
            }
            Err(e) => out += &format!("{}  ({e})\n", rpad("-", 8)),
        }
    }
    out += &format!(
        "\n{dim}지금 비중이 유지 범위를 벗어났을 때만 목표에 맞춥니다 (±{BAND:.0}%p). 나머지는 현금입니다.\n\
         비중은 그 종목 하나와 현금만 가질 때의 값입니다. 여러 종목의 비중을 그대로 더하지 마세요.\n\
         낙폭을 줄이는 규칙이며 수익을 높이지는 않습니다. 한도를 넘는 손실도 날 수 있습니다.{rst}\n"
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn args() {
        assert!(is_cmd("wt") && !is_cmd("WT"));
        for (args, symbols, limit) in [
            ("wt", &["SPY", "QQQ", "069500"][..], 15.0),
            ("wt nvda,005930 NVDA", &["NVDA", "005930"], 15.0),
            ("wt SPY -l 10", &["SPY"], 10.0),
            ("wt --limit 7.5% SPY", &["SPY"], 7.5),
        ] {
            let symbols = symbols.iter().map(|s| s.to_string()).collect();
            assert_eq!(parse(args).unwrap(), Some(Opts { symbols, limit }), "{args}");
        }
        assert_eq!(parse("wt SPY --help").unwrap(), None);
        for bad in ["wt -l", "wt -l 0", "wt -l 51", "wt -l nan", "wt -l x", "wt -x"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn table() {
        let line = |code: &str, vol, target| Line {
            code: code.into(),
            name: "이름".into(),
            weight: Ok(Weight { vol, target, at: "2026-12-24T00:00:00.000+09:00".into() }),
        };
        let lines = [
            line("SPY", 21.0, 84.5),
            line("KO", 12.0, 100.0),
            Line { code: "NEW".into(), name: String::new(), weight: Err("일봉 부족".into()) },
        ];
        let s = render(&lines, 15.0, false);
        let row = |c: &str| s.lines().find(|l| l.starts_with(c)).unwrap().to_string();
        for part in ["21.0%", " 84%", "74~94%", "2026-12-24"] {
            assert!(row("SPY").contains(part), "{part}\n{s}");
        }
        assert_eq!(row("KO").matches("100%").count(), 2, "{s}");
        assert!(row("NEW").contains("(일봉 부족)") && !s.contains('\x1b'), "{s}");
        assert!(render(&lines, 15.0, true).contains("\x1b[1m"));
    }
}
