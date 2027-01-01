//! `toss-ticker per <종목...>` / `eps <종목...>`: 종목별 PER·EPS를 한 줄씩 출력
//!
//! 토스 Open API에는 재무 지표가 없어서 EPS는 네이버 증권에서 받는다 (`tossinvest-brokers`의 `public::naver`, watch 표와 같은 출처).
//! PER = 현재가 ÷ EPS. 현재가는 토스(GET /api/v1/prices)에서 받고, 토스 자격증명이 없거나
//! 조회에 실패하면 네이버 현재가를 쓴다. EPS가 0 이하(적자)면 PER은 "-".
//! 추정PER·추정EPS는 네이버 컨센서스 기준이라 국내 종목만 나온다.
//! 업종 평균은 네이버 업종 분류로 묶은 종목들의 값이고, 셈은 `tossinvest_core::finance::Industry`가 한다.

use anyhow::{bail, Result};
use tossinvest_core::finance::{per, Industry, Snapshot};
use tossinvest_core::symbol::fmt_price;
use tossinvest_core::symbol::is_kr;
use tossinvest_core::watchlist;

use crate::text::{pad, rpad, short};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Per,
    Eps,
}

impl Kind {
    /// "per" / "eps" (앞에 -- 붙여도 됨) → Kind
    /// 소문자만 명령. 대문자는 종목 티커로 본다 (EPS는 미국 ETF)
    pub fn of(cmd: &str) -> Option<Kind> {
        match cmd.strip_prefix("--").unwrap_or(cmd) {
            "per" => Some(Kind::Per),
            "eps" => Some(Kind::Eps),
            _ => None,
        }
    }
}

pub const USAGE: &str = "\
사용법: toss-ticker per <종목...>
        toss-ticker eps <종목...>
        toss-ticker per chart <종목...>
        toss-ticker eps chart <종목...>

  per: 현재가·EPS·PER·업종평균·추정PER을 종목마다 한 줄로 출력합니다.
  eps: 현재가·EPS·업종평균·추정EPS를 종목마다 한 줄로 출력합니다.
  per chart, eps chart: 분기·연간 PER·EPS 변화를 막대그래프와 상승·하락률로 보여 줍니다.
    상승·하락률은 직전 분기, 1년 전 같은 분기, 전년 대비입니다.
    PER은 기간 끝 주가 ÷ 그때까지 4분기 EPS이고, 지금 PER도 함께 나옵니다. 적자인 기간은 막대가 없습니다.
    국내는 네이버 증권 기준이고 다음 추정치(░)가 붙습니다. 해외는 야후 파이낸스 기준이고,
    EPS는 순이익 ÷ 기말 주식수로 계산해 회사가 발표한 값과 조금 다를 수 있습니다.

  EPS는 네이버 증권 기준(최근 4분기), PER = 현재가 ÷ EPS (적자면 -).
  현재가는 토스 기준이고, 토스 자격증명이 없으면 네이버 현재가를 씁니다.
  추정PER·추정EPS(컨센서스)는 국내 종목만 나옵니다.
  업종평균은 네이버 증권의 같은 업종 종목으로 냅니다. 미국 종목의 EPS는 야후 파이낸스 기준입니다.
    PER은 흑자 종목의 시가총액 합 ÷ 순이익 합, EPS는 적자까지 넣은 단순 평균입니다.
    큰 회사 몇 곳이 평균을 끌고 가는 업종이 많아 표 아래에 중간값도 나옵니다.

  종목: 국내 6자리 코드(005930) 또는 해외 티커(AAPL). 쉼표나 공백으로 여러 개.

  예: toss-ticker per 005930 NVDA
      toss-ticker eps AAPL,TSLA
      toss-ticker eps chart 005930 NVDA
      toss-ticker per chart 005930";

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub kind: Kind,
    /// `per chart`·`eps chart`: 표 대신 추이 그래프
    pub chart: bool,
    pub symbols: Vec<String>,
}

/// args[0]은 "per"/"eps". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let Some(kind) = args.first().and_then(|a| Kind::of(a)) else {
        bail!("{USAGE}");
    };
    let mut symbols = Vec::new();
    // 소문자 chart만 하위 명령. CHART는 종목으로 본다
    let chart = args.get(1).is_some_and(|a| a == "chart");
    for a in &args[1 + usize::from(chart)..] {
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
    if symbols.is_empty() {
        return Ok(None);
    }
    Ok(Some(Opts { kind, chart, symbols }))
}

pub struct Line {
    pub code: String,
    pub name: String,
    pub price: Option<f64>,
    pub snap: Snapshot,
    /// ETF처럼 업종이 없거나 조회에 실패하면 None
    pub industry: Option<Industry>,
    pub err: Option<String>,
}

fn dash() -> String {
    "-".into()
}

pub fn render(lines: &[Line], kind: Kind, color: bool) -> String {
    let (blue, rst) = if color { ("\x1b[34m", "\x1b[0m") } else { ("", "") };
    let cols: &[&str] = match kind {
        Kind::Per => &["현재가", "EPS", "PER", "업종평균", "추정PER"],
        Kind::Eps => &["현재가", "EPS", "업종평균", "추정EPS"],
    };
    let mut out = format!("{} {}", pad("종목", 8), pad("종목명", 20));
    for c in cols {
        out += &format!(" {}", rpad(c, 12));
    }
    out += "\n";
    out += &"-".repeat(29 + 13 * cols.len());
    out += "\n";
    for l in lines {
        let krw = is_kr(&l.code);
        let opt_money = |v: Option<f64>| v.map(|p| money(p, krw)).unwrap_or_else(dash);
        let ratio = |v: Option<f64>| v.map(|r| format!("{r:.2}배")).unwrap_or_else(dash);
        // 적자 EPS는 파란색
        let eps_cell = |v: Option<f64>| {
            let s = rpad(&opt_money(v), 12);
            match v {
                Some(e) if e < 0.0 => format!("{blue}{s}{rst}"),
                _ => s,
            }
        };
        let s = &l.snap;
        let industry = l.industry.as_ref();
        let cells = match kind {
            Kind::Per => vec![
                rpad(&opt_money(l.price), 12),
                eps_cell(s.eps),
                rpad(&ratio(per(l.price, s.eps)), 12),
                rpad(&ratio(industry.and_then(|i| i.per)), 12),
                rpad(&ratio(per(l.price, s.cns_eps)), 12),
            ],
            Kind::Eps => vec![
                rpad(&opt_money(l.price), 12),
                eps_cell(s.eps),
                eps_cell(industry.and_then(|i| i.eps)),
                eps_cell(s.cns_eps),
            ],
        };
        out += &format!("{} {}", pad(&l.code, 8), pad(&short(&l.name, 20), 20));
        for c in cells {
            out += &format!(" {c}");
        }
        if let Some(e) = &l.err {
            out += &format!("  ({e})");
        }
        out += "\n";
    }
    out + &industry_notes(lines, kind)
}

fn money(p: f64, krw: bool) -> String {
    let sign = if p < 0.0 { "-" } else { "" };
    let unit = if krw { "" } else { "$" };
    format!("{sign}{unit}{}", fmt_price(p.abs(), krw))
}

/// 업종마다 한 줄: 종목 수와 중간값. 같은 업종은 종목을 묶는다
fn industry_notes(lines: &[Line], kind: Kind) -> String {
    let mut groups: Vec<(bool, &Industry, Vec<&str>)> = Vec::new();
    for l in lines {
        let Some(i) = &l.industry else { continue };
        let kr = is_kr(&l.code);
        match groups.iter_mut().find(|(k, g, _)| *k == kr && *g == i) {
            Some((_, _, codes)) => codes.push(&l.code),
            None => groups.push((kr, i, vec![&l.code])),
        }
    }
    if groups.is_empty() {
        return String::new();
    }
    let mut out = match kind {
        Kind::Per => "\n업종평균 = 흑자 종목의 시가총액 합 ÷ 순이익 합\n".to_string(),
        Kind::Eps => "\n업종평균 = 적자까지 넣은 EPS 단순 평균\n".to_string(),
    };
    for (kr, i, codes) in groups {
        let (count, mid) = match kind {
            Kind::Per => (format!("흑자 {}종목", i.per_count), i.per_median.map(|m| format!("{m:.2}배"))),
            Kind::Eps => (format!("{}종목", i.eps_count), i.eps_median.map(|m| money(m, kr))),
        };
        out += &format!("  {} ({}): {count}, 중간값 {}\n", i.name, codes.join(", "), mid.unwrap_or_else(dash));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn kind_from_command() {
        assert_eq!(Kind::of("per"), Some(Kind::Per));
        assert_eq!(Kind::of("--eps"), Some(Kind::Eps));
        assert_eq!(Kind::of("PER"), None);
        assert_eq!(Kind::of("pers"), None);
    }

    #[test]
    fn args_parse_symbols() {
        let o = parse_args(&a(&["per", "005930,nvda", "NVDA"])).unwrap().unwrap();
        assert_eq!(o, Opts { kind: Kind::Per, chart: false, symbols: a(&["005930", "NVDA"]) });
        let o = parse_args(&a(&["eps", "chart", "nvda"])).unwrap().unwrap();
        assert_eq!(o, Opts { kind: Kind::Eps, chart: true, symbols: a(&["NVDA"]) });
        assert!(!parse_args(&a(&["eps", "CHART"])).unwrap().unwrap().chart);
        assert!(parse_args(&a(&["eps", "chart"])).unwrap().is_none());
        assert!(parse_args(&a(&["eps"])).unwrap().is_none());
        assert!(parse_args(&a(&["eps", "--help"])).unwrap().is_none());
        assert!(parse_args(&a(&["per", "-x"])).is_err());
    }

    fn snap(eps: Option<f64>, cns: Option<f64>) -> Snapshot {
        Snapshot { eps, cns_eps: cns, ..Default::default() }
    }

    #[test]
    fn render_per_and_eps() {
        let kr = Line {
            code: "005930".into(),
            name: "삼성전자".into(),
            price: Some(177800.0),
            snap: snap(Some(31809.0), Some(45308.0)),
            industry: None,
            err: None,
        };
        let us = Line {
            code: "NVDA".into(),
            name: "엔비디아".into(),
            price: Some(137.91),
            snap: snap(Some(9.38), None),
            industry: None,
            err: None,
        };
        let loss = Line {
            code: "RIVN".into(),
            name: String::new(),
            price: Some(12.0),
            snap: snap(Some(-3.1), None),
            industry: None,
            err: None,
        };
        let t = render(&[kr, us, loss], Kind::Per, true);
        let line = |c: &str| t.lines().find(|l| l.starts_with(c)).unwrap().to_string();
        assert!(t.lines().next().unwrap().contains("추정PER"), "{t}");
        assert!(line("005930").contains("5.59배") && line("005930").contains("3.92배"), "{t}");
        assert!(line("NVDA").contains("$137.91") && line("NVDA").contains("14.70배"), "{t}");
        assert!(
            line("RIVN").contains("\x1b[34m") && line("RIVN").contains("-$3.10") && !line("RIVN").contains('배'),
            "{t}"
        );

        let l = Line {
            code: "005930".into(),
            name: String::new(),
            price: Some(177800.0),
            snap: snap(Some(31809.0), Some(45308.0)),
            industry: None,
            err: None,
        };
        let t = render(&[l], Kind::Eps, false);
        assert!(t.contains("추정EPS") && t.contains("31,809") && t.contains("45,308") && !t.contains("PER"), "{t}");
        assert!(!t.contains('\x1b'));
    }

    #[test]
    fn industry_column_and_notes() {
        let semi = Industry {
            name: "반도체".into(),
            per: Some(16.29),
            per_median: Some(37.5),
            per_count: 50,
            eps: Some(-1.25),
            eps_median: Some(0.31),
            eps_count: 80,
        };
        let line = |code: &str, industry: Option<Industry>| Line {
            code: code.into(),
            name: String::new(),
            price: Some(100.0),
            snap: snap(Some(5.0), None),
            industry,
            err: None,
        };
        let lines = [line("NVDA", Some(semi.clone())), line("AVGO", Some(semi)), line("SPY", None)];
        let t = render(&lines, Kind::Per, false);
        assert!(t.lines().nth(2).unwrap().contains("20.00배") && t.lines().nth(2).unwrap().contains("16.29배"), "{t}");
        assert!(t.contains("반도체 (NVDA, AVGO): 흑자 50종목, 중간값 37.50배"), "{t}");
        let t = render(&lines, Kind::Eps, false);
        assert!(t.contains("-$1.25") && t.contains("반도체 (NVDA, AVGO): 80종목, 중간값 $0.31"), "{t}");
        assert!(!render(&lines[2..], Kind::Per, false).contains("중간값"));
    }
}
