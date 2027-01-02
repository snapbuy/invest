//! `toss-ticker gap`: 간밤 미국장으로 본 한국 시가 갭의 옵션과 표. `gap chart`의 그림은 [`chart`]

pub mod chart;

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::gap::{pct, Forecast, Night};
use tossinvest_core::price::{floor_price, tick};
use tossinvest_core::symbol::{fmt_price, is_kr};
use tossinvest_core::watchlist::{self, MAX_TOP};

use crate::sml::render::r2_color;
use crate::text::{pad, rpad, short};

/// 종목을 적지 않았을 때의 시가총액 상위 종목 수
const DEFAULT_TOP: usize = 10;
/// `gap chart`에서 그릴 상위 종목 수
const CHART_TOP: usize = 2;

pub const USAGE: &str = "\
사용법: toss-ticker gap                     KODEX 200과 국내 시가총액 상위 10종목
        toss-ticker gap --top N             KODEX 200과 상위 N종목 (1~100, 네이버 증권 순위)
        toss-ticker gap <종목1> [종목2...]   적은 국내 종목만
        toss-ticker gap chart [종목...]     내려서·올라서 시작할 확률을 분포 그림으로 (기본 KODEX 200과 상위 2종목)

  간밤 미국장을 보고 한국 종목의 다음 시가가 전날 종가보다 얼마나 벌어져 시작할지(시가 갭) 예상합니다.
  한국 장이 열리기 전 아침에 보는 화면입니다. 토스 키 없이 됩니다 (야후 파이낸스 기준).

  예상에 쓰는 값: S&P 500, 미국 반도체지수, VIX, 미국에 상장된 한국 ETF(EWY)의 등락과 그 종목의 전날 등락.
  미국장을 따라가는 정도는 종목마다 지난 기록으로 구하고 날마다 조금씩 고칩니다 (칼만 필터).
  한국이 쉬는 동안 미국장이 여러 번 열렸으면 모두 합칩니다. 미국장이 열려 있으면 지금까지의 등락으로 예상합니다.
  한국 장이 시작되면 그날의 예상과 실제 시가를 견줘 보여 줍니다 (야후 자료라 20분쯤 늦게 바뀝니다).

  표:
    예상 갭    전날 종가에서 시가까지의 예상 등락률
    80% 범위   실제 갭이 들어갈 것으로 보는 범위. 다섯 번에 한 번은 벗어납니다
    설명력     최근 2년쯤(500거래일) 갭의 변동 중 그날 전 자료로 한 예상이 맞힌 몫. 1이면 완벽, 0 이하면 쓸모없음
    오를 확률  전날 종가보다 높게 시작할 확률. 나머지가 내릴 확률입니다 (똑같이 시작하는 날은 빼고 계산)
    방향       그 기간에 오를지 내릴지를 맞힌 비율

  그림(chart): 가로는 시가 갭(%), 0의 왼쪽 파랑이 내려서, 오른쪽 빨강이 올라서 시작할 확률입니다. 넓이가 확률이고,
  넓게 퍼질수록 예상이 불확실합니다. 장이 시작되면 실제 갭을 ▲로 표시합니다.

  시가가 나온 뒤 더 오를지 내릴지는 같은 방법으로 맞히지 못했습니다. 매매 신호가 아니라 참고용입니다.
  그 종목만의 소식(공시·실적)과 배당락은 반영하지 않습니다.

  예: toss-ticker gap
      toss-ticker gap 005930 000660
      toss-ticker gap --top 30
      toss-ticker gap chart 005930";

#[derive(Debug, PartialEq)]
pub enum Target {
    Top(usize),
    Codes(Vec<String>),
}

#[derive(Debug, PartialEq)]
pub struct Opts {
    /// 표 대신 확률 분포 그림
    pub chart: bool,
    pub target: Target,
}

/// `gap` 뒤의 인자들. 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let (mut top, mut codes) = (None, Vec::new());
    let chart = args.first().is_some_and(|a| a == "chart");
    let mut it = args[usize::from(chart)..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "--top" => {
                let v = it.next().ok_or_else(|| anyhow!("--top 값이 필요합니다\n\n{USAGE}"))?;
                let n = v.parse().ok().filter(|n| (1..=MAX_TOP).contains(n));
                top = Some(n.ok_or_else(|| anyhow!("--top은 1~{MAX_TOP}종목입니다: {v}\n\n{USAGE}"))?);
            }
            s if s.starts_with('-') => bail!("알 수 없는 옵션: {s}\n\n{USAGE}"),
            s => {
                for c in watchlist::split_codes(s) {
                    if !is_kr(&c) {
                        bail!("국내 종목만 됩니다 (6자리 숫자): {c}\n\n{USAGE}");
                    }
                    if !codes.contains(&c) {
                        codes.push(c);
                    }
                }
            }
        }
    }
    let target = match (top, codes.is_empty()) {
        (Some(_), false) => bail!("종목과 --top은 함께 쓸 수 없습니다\n\n{USAGE}"),
        (None, false) => Target::Codes(codes),
        (n, true) => Target::Top(n.unwrap_or(if chart { CHART_TOP } else { DEFAULT_TOP })),
    };
    Ok(Some(Opts { chart, target }))
}

pub struct Line {
    pub name: String,
    pub code: String,
    /// 직전 종가
    pub prev: f64,
    /// 그날 시가 (아직 모르면 None)
    pub open: Option<f64>,
    pub forecast: Forecast,
}

pub struct Screen {
    /// 이미 열린 장의 예상과 실제를 견주면 그 날짜, 다음 시가 예상이면 None
    pub opened: Option<String>,
    /// 직전 한국 거래일
    pub prev_date: String,
    pub night: Night,
    /// 마지막 미국장이 아직 진행 중
    pub running: bool,
    pub lines: Vec<Line>,
    /// (종목코드, 빠진 이유)
    pub skipped: Vec<(String, String)>,
}

const RED: &str = "\x1b[31m";
const BLUE: &str = "\x1b[34m";

/// -0.00으로 보이지 않게 반올림한 등락률
fn signed(v: f64) -> String {
    format!("{:+.2}%", (v * 100.0).round() / 100.0 + 0.0)
}

fn sign(v: f64) -> &'static str {
    if v < 0.0 {
        BLUE
    } else {
        RED
    }
}

/// 확률 → 정수 %. 지난 기록으로 0%나 100%라고 말할 수는 없다
fn chance(p: f64) -> u32 {
    (p * 100.0).round().clamp(1.0, 99.0) as u32
}

/// 예상 시가를 가장 가까운 호가로
fn guess(l: &Line) -> f64 {
    let p = l.prev * (1.0 + pct(l.forecast.gap) / 100.0);
    floor_price(p + tick(p, true) / 2.0, true)
}

/// 제목과 그 사이 미국장
fn heading(s: &Screen, color: bool) -> String {
    let col = |c: &'static str| if color { c } else { "" };
    let (bold, dim, rst) = (col("\x1b[1m"), col("\x1b[2m"), col("\x1b[0m"));
    let mmdd = |d: &str| d.get(5..).unwrap_or(d).to_string();
    let title = match &s.opened {
        Some(d) => format!("{bold}{d} 시가 갭: 예상과 실제{rst}"),
        None => format!("{bold}다음 거래일 시가 갭 예상{rst}"),
    };
    let mut out = format!("{title}  {dim}{} 종가 대비{rst}\n", s.prev_date);
    if s.night.dates.is_empty() {
        out += "미국장: 그 사이 새로 열린 장이 없습니다\n";
    } else {
        let dates: Vec<String> = s.night.dates.iter().map(|d| mmdd(d)).collect();
        let many = if dates.len() > 1 { format!(" {}번 합계", dates.len()) } else { String::new() };
        let moves: Vec<String> = ["S&P 500", "반도체지수", "VIX", "한국 ETF(EWY)"]
            .iter()
            .zip(s.night.moves.map(pct))
            .map(|(n, v)| format!("{n} {}{}{rst}", col(sign(v)), signed(v)))
            .collect();
        out += &format!("미국장 {}{many}: {}\n", dates.join(", "), moves.join(" · "));
        if s.running {
            out +=
                &format!("{bold}미국장이 아직 열려 있습니다.{rst} 지금까지의 등락으로 한 예상이라 마감까지 바뀝니다\n");
        }
    }
    out
}

/// 빠진 종목과 주의할 점
fn footer(s: &Screen, color: bool) -> String {
    let (dim, rst) = if color { ("\x1b[2m", "\x1b[0m") } else { ("", "") };
    let mut out = String::new();
    for (code, why) in &s.skipped {
        out += &format!("{dim}{code} 제외: {why}{rst}\n");
    }
    if s.opened.is_some() {
        out += &format!("{dim}다음 시가 예상은 이 날짜 이후의 미국장이 열리면 나옵니다{rst}\n");
    }
    out + &format!(
        "{dim}시가 이후의 방향은 맞히지 못하는 참고용 값입니다. 그 종목만의 소식과 배당락은 반영하지 않습니다{rst}\n"
    )
}

pub fn render(s: &Screen, color: bool) -> String {
    let col = |c: &'static str| if color { c } else { "" };
    let (bold, dim, rst) = (col("\x1b[1m"), col("\x1b[2m"), col("\x1b[0m"));
    let mut out = heading(s, color);
    let opened = s.opened.is_some();
    let price = if opened { "실제 시가" } else { "예상 시가" };
    out += &format!(
        "\n{bold}{}{}{}{}{}{}{}{}{}{}{rst}\n",
        pad("종목", 18),
        pad("코드", 7),
        rpad("전날 종가", 11),
        rpad(price, 11),
        rpad("예상 갭", 9),
        rpad("80% 범위", 18),
        rpad("오를 확률", 11),
        if opened { rpad("실제 갭", 9) } else { String::new() },
        rpad("설명력", 8),
        rpad("방향", 6),
    );
    let (mut inside, mut known) = (0, 0);
    for l in &s.lines {
        let f = &l.forecast;
        let (gap, low, high) = (pct(f.gap), pct(f.low), pct(f.high));
        let cell = |v: f64, w: usize| format!("{}{}{rst}", col(sign(v)), rpad(&signed(v), w));
        let up = chance(f.dist.up());
        let chance_cell = format!("{}{}{rst}", col(if up < 50 { BLUE } else { RED }), rpad(&format!("{up}%"), 11));
        let shown = if opened { l.open } else { Some(guess(l)) };
        let r2 = (f.r2 * 100.0).round() / 100.0 + 0.0;
        let rc = col(r2_color(r2));
        out += &format!(
            "{}{}{}{}{}{}{}{}{rc}{}{}{}",
            pad(&short(&l.name, 17), 18),
            pad(&l.code, 7),
            rpad(&fmt_price(l.prev, true), 11),
            rpad(&shown.map_or("-".into(), |p| fmt_price(p, true)), 11),
            cell(gap, 9),
            rpad(&format!("{} ~ {}", signed(low), signed(high)), 18),
            chance_cell,
            match l.open.filter(|_| opened) {
                Some(o) => cell((o / l.prev - 1.0) * 100.0, 9),
                None if opened => rpad("-", 9),
                None => String::new(),
            },
            rpad(&format!("{r2:.2}"), 8),
            if rc.is_empty() { "" } else { rst },
            rpad(&format!("{:.0}%", f.hit * 100.0), 6),
        );
        if let Some(o) = l.open.filter(|_| opened) {
            let real = (o / l.prev - 1.0) * 100.0;
            known += 1;
            if (low..=high).contains(&real) {
                inside += 1;
            } else {
                out += &format!("  {dim}범위 밖{rst}");
            }
        }
        out.push('\n');
    }
    out.push('\n');
    if opened {
        out += &format!("{dim}{known}종목 중 {inside}종목이 80% 범위에 들었습니다{rst}\n");
    }
    out += &format!(
        "{dim}설명력은 1이면 완벽, 0 이하면 쓸모없음. 방향은 오를지 내릴지 맞힌 비율 (최근 500거래일까지)\n\
         확률 분포 그림은 toss-ticker gap chart{rst}\n"
    );
    out + &footer(s, color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tossinvest_analytics::gap::Dist;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn args() {
        let target = |s: &str| parse(s).unwrap().unwrap().target;
        assert_eq!(target(""), Target::Top(DEFAULT_TOP));
        assert_eq!(target("--top 30"), Target::Top(30));
        assert_eq!(target("005930,000660 005930"), Target::Codes(vec!["005930".into(), "000660".into()]));
        assert!(!parse("").unwrap().unwrap().chart && parse("chart").unwrap().unwrap().chart);
        assert_eq!((target("chart"), target("chart 005930")), (Target::Top(2), Target::Codes(vec!["005930".into()])));
        assert!(parse("005930 --help").unwrap().is_none());
        for bad in ["NVDA", "--top", "--top 0", "--top 101", "--top 5 005930", "005930 chart", "-x"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    pub(super) fn screen(opened: Option<&str>, open: Option<f64>) -> Screen {
        // 중앙값 1, 표준편차 약 1.2의 종 모양
        let dist = Dist::new((1..200).map(|i| 1.0 + 0.66 * (i as f64 / (200 - i) as f64).ln()).collect());
        let forecast = Forecast { gap: 1.0, low: -0.5, high: 2.5, r2: 0.43, hit: 0.72, tested: 500, dist };
        let line = |name: &str, open| Line {
            name: name.into(),
            code: "005930".into(),
            prev: 100_000.0,
            open,
            forecast: forecast.clone(),
        };
        Screen {
            opened: opened.map(String::from),
            prev_date: "2026-12-30".into(),
            night: Night { dates: vec!["2026-12-30".into(), "2026-12-31".into()], moves: [1.0, -2.0, 0.0, 1.5] },
            running: false,
            lines: vec![line("삼성전자", open), line("이름이아주아주아주긴회사", None)],
            skipped: vec![("000001".into(), "일봉이 모자람".into())],
        }
    }

    #[test]
    fn next_open() {
        let mut s = screen(None, None);
        let t = render(&s, false);
        for want in [
            "다음 거래일 시가 갭 예상  2026-12-30 종가 대비",
            "미국장 12-30, 12-31 2번 합계: S&P 500 +1.01% · 반도체지수 -1.98% · VIX +0.00%",
            "101,000",
            "-0.50% ~ +2.53%        81%    0.43",
            "000001 제외: 일봉이 모자람",
        ] {
            assert!(t.contains(want), "{want}\n{t}");
        }
        assert!(!t.contains("실제") && !t.contains("열려 있습니다") && !t.contains('\x1b'), "{t}");
        // 이름이 길어도 열이 맞는다
        let rows: Vec<&str> = t.lines().filter(|l| l.contains("005930")).collect();
        assert_eq!(crate::text::vis_w(rows[0]), crate::text::vis_w(rows[1]), "{t}");
        s.running = true;
        assert!(render(&s, true).contains("아직 열려 있습니다"));
        s.night = Night { dates: vec![], moves: [0.0; 4] };
        assert!(render(&s, false).contains("새로 열린 장이 없습니다"));
    }

    #[test]
    fn opened_day_compares_with_the_real_open() {
        let t = render(&screen(Some("2027-01-04"), Some(105_000.0)), false);
        for want in ["2027-01-04 시가 갭: 예상과 실제", "105,000", "+5.00%", "범위 밖", "1종목 중 0종목이 80%"]
        {
            assert!(t.contains(want), "{want}\n{t}");
        }
        let t = render(&screen(Some("2027-01-04"), Some(101_000.0)), false);
        assert!(!t.contains("범위 밖") && t.contains("1종목 중 1종목"), "{t}");
    }
}
