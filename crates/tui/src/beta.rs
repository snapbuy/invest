//! `toss-ticker beta`: 업종별 베타의 업종 목록, 옵션, 표

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::sml::Beta;
use tossinvest_analytics::volatility::YEAR;

use crate::corrmap::{legend, paint, shade};
use crate::sml::render::r2_color;
use crate::text::{pad, rpad};
use crate::volatility::period_unit;

const DAYS: std::ops::RangeInclusive<usize> = 20..=5 * YEAR;

/// 히트맵의 기본 열: (이름, 거래일)
const PERIODS: [(&str, usize); 5] = [("1개월", 21), ("3개월", 63), ("6개월", 126), ("1년", YEAR), ("3년", 3 * YEAR)];
/// 기간을 고르지 않았을 때 히트맵 줄 순서를 정하는 열 (1년)
const SORT_BY: usize = 3;
/// 히트맵 색 단계의 아래 경계(절댓값). 1.0부터 시장보다 크게 움직인 업종이다
const STEPS: [f64; 5] = [0.1, 0.4, 0.7, 1.0, 1.4];
const CELL_W: usize = 8;

pub const USAGE: &str = "\
사용법: toss-ticker beta [kr|us] [-d 일 | -m 월 | -y 년]
        toss-ticker beta map [kr|us] [-d 일 | -m 월 | -y 년]

  업종 ETF가 시장 ETF에 비해 얼마나 크게 움직였는지 베타가 큰 순서로 보여 줍니다.
  시장을 생략하면 미국(SPY 기준)과 한국(KODEX 200 기준)을 모두 봅니다. 토스 키 없이 됩니다 (야후 파이낸스 기준).

  베타   1.5면 시장이 1% 움직인 날 평균 1.5%쯤 같은 방향으로 움직였다는 뜻. 음수면 반대 방향
  R²     업종의 등락 중 시장으로 설명되는 비율. 낮으면 시장과 따로 움직인 것이라 베타가 작아도 안전한 것은 아닙니다

  기간 (기본 252거래일, 20거래일~5년). 끝난 날만 쓰므로 장중에는 바뀌지 않습니다
    -d, --days N     N거래일. 숫자만 써도 같음 (beta 60 = beta -d 60)
    -m, --months N   N개월 (한 달 = 21거래일)
    -y, --years N    N년 (1년 = 252거래일)

  map    업종마다 1개월·3개월·6개월·1년·3년 베타를 한 줄에 놓은 히트맵. 1년 베타가 큰 순서입니다
         기간을 고르면 그 열이 맨 앞에 오고, 그 기간의 베타가 큰 순서가 됩니다
         같은 방향이면 빨강, 반대면 파랑이고 크게 움직일수록 밝습니다. 0에 가까우면 회색

  종목 하나의 베타는 toss-ticker sml NVDA처럼 봅니다.

  예: toss-ticker beta
      toss-ticker beta us
      toss-ticker beta kr 60
      toss-ticker beta -y 3
      toss-ticker beta map us
      toss-ticker beta map -d 60";

/// 시장 하나와 업종 ETF. 코드는 야후 심볼에서 `suffix`를 뺀 것
#[derive(Debug, PartialEq)]
pub struct Market {
    pub name: &'static str,
    pub base: &'static str,
    pub base_name: &'static str,
    suffix: &'static str,
    /// (업종, ETF)
    pub sectors: &'static [(&'static str, &'static str)],
}

impl Market {
    pub fn symbol(&self, code: &str) -> String {
        format!("{code}{}", self.suffix)
    }
}

pub static US: Market = Market {
    name: "미국",
    base: "SPY",
    base_name: "SPY",
    suffix: "",
    sectors: &[
        ("기술", "XLK"),
        ("커뮤니케이션", "XLC"),
        ("경기소비재", "XLY"),
        ("금융", "XLF"),
        ("산업재", "XLI"),
        ("소재", "XLB"),
        ("에너지", "XLE"),
        ("헬스케어", "XLV"),
        ("필수소비재", "XLP"),
        ("유틸리티", "XLU"),
        ("부동산", "XLRE"),
    ],
};

pub static KR: Market = Market {
    name: "한국",
    base: "069500",
    base_name: "KODEX 200",
    suffix: ".KS",
    sectors: &[
        ("반도체", "091160"),
        ("IT", "266370"),
        ("증권", "102970"),
        ("건설", "117700"),
        ("2차전지", "305720"),
        ("자동차", "091180"),
        ("철강", "117680"),
        ("에너지화학", "117460"),
        ("바이오", "244580"),
        ("보험", "140700"),
        ("헬스케어", "266420"),
        ("운송", "140710"),
        ("은행", "091170"),
        ("필수소비재", "266410"),
    ],
};

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub markets: Vec<&'static Market>,
    /// 수익률 개수(거래일). 히트맵이면 가장 긴 열의 기간
    pub days: usize,
    /// 있으면 표 대신 업종 × 기간 히트맵
    pub map: Option<Columns>,
}

/// 히트맵의 열
#[derive(Debug, PartialEq)]
pub struct Columns {
    /// (이름, 거래일)
    pub periods: Vec<(String, usize)>,
    /// 줄 순서를 정하는 열
    sort_by: usize,
}

impl Columns {
    /// 고른 기간이 있으면 맨 앞 열로 놓고 그 열로 정렬한다. 기본 열과 같은 기간이면 그 열을 옮긴다
    fn new(picked: Option<(String, usize)>) -> Self {
        let sort_by = if picked.is_some() { 0 } else { SORT_BY };
        let skip = picked.as_ref().map(|p| p.1);
        let rest = PERIODS.iter().filter(|p| Some(p.1) != skip).map(|&(name, n)| (name.to_string(), n));
        Self { periods: picked.into_iter().chain(rest).collect(), sort_by }
    }
}

pub fn is_cmd(cmd: &str) -> bool {
    matches!(cmd, "beta" | "--beta")
}

/// args[0]은 "beta". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut market = None;
    let mut period = None;
    let mut map = false;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let (v, (unit, name)) = match a.to_ascii_lowercase().as_str() {
            "-h" | "--help" => return Ok(None),
            "map" => {
                map = true;
                continue;
            }
            m @ ("kr" | "us") => {
                if market.replace(if m == "kr" { &KR } else { &US }).is_some() {
                    bail!("시장은 하나만 적으세요. 생략하면 둘 다 봅니다\n\n{USAGE}");
                }
                continue;
            }
            n if n.bytes().all(|b| b.is_ascii_digit()) => (a, (1, "일")),
            o => match period_unit(o) {
                Some(unit) => (it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"))?, unit),
                None => bail!("알 수 없는 옵션: {a} (종목의 베타는 toss-ticker sml {a})\n\n{USAGE}"),
            },
        };
        let n: usize = v.parse().map_err(|_| anyhow!("기간은 숫자로 적어 주세요 (예: -m 6): {v}"))?;
        let picked = n
            .checked_mul(unit)
            .filter(|d| DAYS.contains(d))
            .ok_or_else(|| anyhow!("기간은 {}거래일부터 5년({}거래일)까지입니다", DAYS.start(), DAYS.end()))?;
        if period.replace((format!("{n}{name}"), picked)).is_some() {
            bail!("기간은 하나만 지정하세요\n\n{USAGE}");
        }
    }
    let (days, map) = if map {
        let columns = Columns::new(period);
        (columns.periods.iter().map(|p| p.1).max().unwrap_or(YEAR), Some(columns))
    } else {
        (period.map_or(YEAR, |p| p.1), None)
    };
    let markets = market.map_or_else(|| vec![&US, &KR], |m| vec![m]);
    Ok(Some(Opts { markets, days, map }))
}

pub struct Line {
    pub sector: &'static str,
    pub code: &'static str,
    pub beta: Result<Beta, String>,
}

/// 시장 하나의 표 (베타 큰 순, 계산하지 못한 업종은 맨 아래). `period`는 첫·마지막 수익률의 날짜
pub fn render(m: &Market, mut lines: Vec<Line>, days: usize, period: (&str, &str), color: bool) -> String {
    let col = |c: &'static str| if color { c } else { "" };
    let (bold, dim, rst) = (col("\x1b[1m"), col("\x1b[2m"), col("\x1b[0m"));
    let key = |l: &Line| l.beta.as_ref().map_or(f64::NEG_INFINITY, |b| b.beta);
    lines.sort_by(|a, b| key(b).total_cmp(&key(a)));
    let mut out = format!(
        "{bold}{} 업종 베타{rst} ({} 기준)  {dim}{} ~ {} · {days}거래일{rst}\n{} {} {} {}\n{}\n",
        m.name,
        m.base_name,
        period.0,
        period.1,
        pad("업종", 14),
        pad("ETF", 8),
        rpad("베타", 6),
        rpad("R²", 6),
        "-".repeat(37)
    );
    for l in &lines {
        out += &format!("{} {} ", pad(l.sector, 14), pad(l.code, 8));
        match &l.beta {
            Ok(b) => {
                let rc = col(r2_color(b.r2));
                let end = if rc.is_empty() { "" } else { rst };
                let beta = rounded(b.beta);
                let short = if b.days < days { format!("  ({}거래일)", b.days) } else { String::new() };
                out += &format!("{bold}{beta:>6.2}{rst} {rc}{:>6.2}{end}{short}\n", b.r2);
            }
            Err(e) => out += &format!("{:>6}  ({e})\n", "-"),
        }
    }
    out
}

/// 히트맵 한 줄. `betas`는 [`Columns::periods`] 순서이고, 거래일이 모자란 기간은 None
pub struct Row {
    pub sector: &'static str,
    pub code: &'static str,
    pub betas: Result<Vec<Option<f64>>, String>,
}

/// 시장 하나의 히트맵 (`columns`가 정한 열의 베타가 큰 순). `date`는 마지막 거래일
pub fn render_map(m: &Market, columns: &Columns, mut rows: Vec<Row>, date: &str, color: bool) -> String {
    let col = |c: &'static str| if color { c } else { "" };
    let (bold, dim, rst) = (col("\x1b[1m"), col("\x1b[2m"), col("\x1b[0m"));
    let key = |r: &Row| r.betas.as_ref().ok().and_then(|b| b[columns.sort_by]).unwrap_or(f64::NEG_INFINITY);
    rows.sort_by(|a, b| key(b).total_cmp(&key(a)));
    let heads: String = columns.periods.iter().map(|(name, _)| rpad(name, CELL_W - 1) + " ").collect();
    let mut out = format!(
        "{bold}{} 업종 베타 히트맵{rst} ({} 기준)  {dim}{date}까지{rst}\n{bold}{} {} {}{rst}\n",
        m.name,
        m.base_name,
        pad("업종", 14),
        pad("ETF", 8),
        heads.trim_end(),
    );
    for r in &rows {
        out += &format!("{} {} ", pad(r.sector, 14), pad(r.code, 8));
        match &r.betas {
            Ok(betas) => {
                for b in betas {
                    let Some(b) = b else {
                        out += &(rpad("-", CELL_W - 1) + " ");
                        continue;
                    };
                    let text = format!("{:>w$.2} ", rounded(*b), w = CELL_W - 1);
                    out += &if color { paint(&text, shade(*b, &STEPS)) } else { text };
                }
            }
            Err(e) => out += &format!("  ({e})"),
        }
        out.truncate(out.trim_end().len());
        out.push('\n');
    }
    out
}

pub fn map_footer(color: bool) -> String {
    let bar = if color { format!("반대로 {} 같은 방향으로 크게\n", legend(&STEPS)) } else { String::new() };
    let (dim, rst) = if color { ("\x1b[2m", "\x1b[0m") } else { ("", "") };
    format!(
        "{bar}{dim}1.0이면 시장만큼 움직였다는 뜻입니다. 1개월은 21거래일뿐이라 며칠의 급등락에도 크게 바뀝니다.\n\
         회색이라고 안전한 업종은 아닙니다. 시장과 따로 움직인 정도(R²)는 toss-ticker beta에서 봅니다.{rst}\n"
    )
}

/// 소수 둘째 자리로 반올림. -0.00으로 보이지 않게 한다
fn rounded(b: f64) -> f64 {
    (b * 100.0).round() / 100.0 + 0.0
}

pub fn footer(color: bool) -> String {
    let (dim, rst) = if color { ("\x1b[2m", "\x1b[0m") } else { ("", "") };
    format!(
        "{dim}베타 1.5는 시장이 1% 움직인 날 평균 1.5%쯤 움직였다는 뜻입니다.\n\
         R²가 낮은 업종은 시장과 따로 움직인 것이라, 베타가 작아도 안전하다는 뜻은 아닙니다.{rst}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn args() {
        // BETA는 미국 종목코드다
        assert!(is_cmd("beta") && !is_cmd("BETA"));
        for (args, markets, days) in [
            ("beta", vec![&US, &KR], 252),
            ("beta us", vec![&US], 252),
            ("beta KR 60", vec![&KR], 60),
            ("beta -y 3", vec![&US, &KR], 756),
            ("beta -m 6 us", vec![&US], 126),
        ] {
            assert_eq!(parse(args).unwrap(), Some(Opts { markets, days, map: None }), "{args}");
        }
        for (args, days, sort_by, names) in [
            ("beta map kr", 756, SORT_BY, &["1개월", "3개월", "6개월", "1년", "3년"][..]),
            ("beta map kr -d 60", 756, 0, &["60일", "1개월", "3개월", "6개월", "1년", "3년"]),
            ("beta map 1000 kr", 1000, 0, &["1000일", "1개월", "3개월", "6개월", "1년", "3년"]),
            // 기본 열과 같은 기간은 겹치지 않게 앞으로 옮긴다
            ("beta -m 6 map kr", 756, 0, &["6개월", "1개월", "3개월", "1년", "3년"]),
        ] {
            let o = parse(args).unwrap().unwrap();
            let c = o.map.unwrap();
            assert_eq!((o.days, c.sort_by, o.markets), (days, sort_by, vec![&KR]), "{args}");
            assert_eq!(c.periods.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), names, "{args}");
        }
        assert!(parse("beta map -d 19").is_err());
        assert_eq!(parse("beta kr --help").unwrap(), None);
        for bad in ["beta -d", "beta 19", "beta -y 6", "beta -m x", "beta 60 90", "beta kr us", "beta NVDA", "beta -x"]
        {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!((US.symbol("XLK"), KR.symbol(KR.base)), ("XLK".into(), "069500.KS".into()));
    }

    #[test]
    fn map_colors_by_beta_and_sorts_by_one_year() {
        let row = |sector, betas| Row { sector, code: "X", betas: Ok(Vec::from(betas)) };
        let rows = || {
            vec![
                Row { sector: "실패", code: "X", betas: Err("조회 실패".into()) },
                row("에너지", [Some(2.0), Some(-0.5), Some(0.0), Some(-0.15), Some(0.42)]),
                row("신규", [Some(1.0), Some(1.0), None, None, None]),
                row("기술", [Some(1.9), Some(1.8), Some(1.7), Some(1.8), Some(1.53)]),
            ]
        };
        let s = render_map(&US, &Columns::new(None), rows(), "2026-12-28", false);
        let lines: Vec<&str> = s.lines().skip(2).collect();
        assert!(lines[0].starts_with("기술") && lines[1].starts_with("에너지"), "{s}");
        assert!(lines.iter().any(|l| l.starts_with("신규") && l.matches(" -").count() == 3), "{s}");
        assert!(lines.iter().any(|l| l.ends_with("(조회 실패)")) && !s.contains('\x1b'), "{s}");
        // 고른 기간(첫 열)으로 정렬
        let s = render_map(&US, &Columns::new(Some(("3년".into(), 756))), rows(), "", false);
        assert!(s.lines().nth(2).unwrap().starts_with("에너지"), "{s}");
        let s = render_map(&US, &Columns::new(None), rows(), "", true);
        // 1.80은 가장 밝은 빨강, -0.50은 파랑, 0은 회색
        for cell in ["48;5;203;38;5;16m   1.80 ", "48;5;18;38;5;255m  -0.50 ", "48;5;236;38;5;255m   0.00 "] {
            assert!(s.contains(cell), "{cell}\n{s:?}");
        }
        assert!(map_footer(true).contains("+1.4") && !map_footer(false).contains('\x1b'));
    }

    #[test]
    fn table_is_sorted_by_beta() {
        let line = |sector, beta, r2, days| Line { sector, code: "X", beta: Ok(Beta { beta, r2, days }) };
        let lines = || {
            vec![
                Line { sector: "실패", code: "X", beta: Err("조회 실패".into()) },
                line("에너지", -0.15, 0.01, 252),
                line("필수소비재", -0.001, 0.0, 252),
                line("기술", 1.8, 0.78, 252),
                line("신규", 1.0, 0.35, 100),
            ]
        };
        let s = render(&US, lines(), 252, ("2025-12-26", "2026-12-28"), false);
        let rows: Vec<&str> = s.lines().skip(3).collect();
        let order: Vec<&str> = rows.iter().map(|r| r.split_whitespace().next().unwrap()).collect();
        assert_eq!(order, ["기술", "신규", "필수소비재", "에너지", "실패"], "{s}");
        assert!(rows[0].ends_with("  1.80   0.78") && rows[1].ends_with("(100거래일)"), "{s}");
        assert!(rows[2].contains("  0.00") && !rows[2].contains("-0.00") && rows[4].ends_with("(조회 실패)"), "{s}");
        assert!(!s.contains('\x1b'));
        let s = render(&US, lines(), 252, ("", ""), true);
        assert!(s.contains("\x1b[31m  0.78\x1b[0m") && s.contains("\x1b[32m  0.35\x1b[0m"), "{s:?}");
    }
}
