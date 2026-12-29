//! `toss-ticker anova`·`ancova`: 업종 ETF나 종목의 하루 평균 수익률 비교의 옵션과 표

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::anova::{self, Estimate, FTest, Pair, Source};
use tossinvest_analytics::returns::{common_returns, drop_short, Stock};
use tossinvest_analytics::volatility::YEAR;
use tossinvest_core::candle::Candle;
use tossinvest_core::symbol::is_kr;
use tossinvest_core::watchlist;

use crate::beta::{Market, KR, US};
use crate::covcorl::as_days;
use crate::sml::{DEFAULT_RF_KR, DEFAULT_RF_US};
use crate::text::{clip, pad, rpad};
use crate::volatility::period_unit;

const DAYS: std::ops::RangeInclusive<usize> = 60..=5 * YEAR;
const MAX_CODES: usize = 20;
/// 다르다고 보는 p값의 기준
const LEVEL: f64 = 0.05;
/// 95% 오차범위에 곱하는 값 (60거래일 이상이면 t 분포도 거의 같다)
const Z95: f64 = 1.96;
/// 차이가 뚜렷한 쌍을 몇 개까지 보일지
const SHOWN_PAIRS: usize = 5;

const NAME_W: usize = 20;
const CODE_W: usize = 8;
const NUM_W: usize = 10;

const COMMON: &str =
    "  종목을 생략하면 업종 ETF끼리 비교합니다 (미국 11개, 한국 14개). 토스 키 없이 됩니다 (야후 파이낸스, 배당 반영).
  종목은 2~20개, 국내와 미국은 장 시간이 달라 함께 넣을 수 없습니다.

  기간 (기본 252거래일, 60거래일~5년). 끝난 날만 씁니다
    -d, --days N     N거래일. 숫자만 써도 같음 (120 = -d 120)
    -m, --months N   N개월 (한 달 = 21거래일)
    -y, --years N    N년 (1년 = 252거래일)

  p값     실제로는 차이가 없는데 우연히 이만큼 벌어질 확률. 0.05보다 작으면 다르다고 봅니다.
          크다고 해서 같다는 증거는 아닙니다. 차이를 가려낼 만큼 자료가 많지 않다는 뜻일 때가 많습니다
  판정    같은 날의 수익률끼리 빼서 비교한 검정으로 합니다. 분산분석표의 F는 모든 날과 종목이 서로 무관하고
          변동성도 같다고 보는 교과서 방식이라 참고용입니다
  지난 기간의 비교이며 앞으로 어느 쪽이 더 오를지 알려 주지 않습니다.
";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Anova,
    Ancova,
}

impl Kind {
    pub fn of(cmd: &str) -> Option<Kind> {
        match cmd {
            "anova" | "--anova" => Some(Kind::Anova),
            "ancova" | "--ancova" => Some(Kind::Ancova),
            _ => None,
        }
    }

    pub fn usage(self) -> String {
        let (name, about) = match self {
            Kind::Anova => (
                "anova",
                "  분산분석: 하루 평균 수익률이 서로 다른지, 우연으로 볼 만한 차이인지 검정합니다.\n  \
                 시장의 영향을 뺀 비교는 toss-ticker ancova로 봅니다.",
            ),
            Kind::Ancova => (
                "ancova",
                "  공분산분석: 시장(미국 SPY, 한국 KODEX 200)의 영향을 뺀 뒤 수익률이 서로 다른지 검정합니다.\n\n  \
                 베타    시장이 1% 움직인 날 평균 몇 % 움직였는지. 베타가 서로 같은지도 검정합니다\n  \
                 알파    시장을 따라 움직인 몫을 뺀 수익률 (연 환산, toss-ticker alpha와 같은 젠센 알파)",
            ),
        };
        format!(
            "사용법: toss-ticker {name} [kr|us] [-d 일 | -m 월 | -y 년]\n        \
             toss-ticker {name} <종목1> <종목2> [종목...] [기간]\n\n{about}\n\n{COMMON}\n  \
             예: toss-ticker {name}\n      toss-ticker {name} us -y 3\n      \
             toss-ticker {name} NVDA AMD AVGO\n      toss-ticker {name} 005930 000660 120"
        )
    }
}

#[derive(Debug, PartialEq)]
pub enum Target {
    /// 업종 ETF
    Sectors(Vec<&'static Market>),
    /// 적은 종목과 그 시장
    Codes(&'static Market, Vec<String>),
}

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub kind: Kind,
    pub target: Target,
    pub days: usize,
}

/// args[0]은 "anova"나 "ancova". 도움말이면 Ok(None)
pub fn parse_args(kind: Kind, args: &[String]) -> Result<Option<Opts>> {
    let usage = kind.usage();
    let mut market: Option<&'static Market> = None;
    let mut codes: Vec<String> = Vec::new();
    let mut days = None;
    let mut set_days = |text: &str, n: Option<usize>| -> Result<()> {
        let n = n
            .filter(|d| DAYS.contains(d))
            .ok_or_else(|| anyhow!("기간은 {}거래일부터 5년({}거래일)까지입니다: {text}", DAYS.start(), DAYS.end()))?;
        if days.replace(n).is_some() {
            bail!("기간은 하나만 지정하세요: {text}");
        }
        Ok(())
    };
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.to_ascii_lowercase().as_str() {
            "-h" | "--help" => return Ok(None),
            m @ ("kr" | "us") => {
                if market.replace(if m == "kr" { &KR } else { &US }).is_some() {
                    bail!("시장은 하나만 적으세요. 생략하면 둘 다 봅니다\n\n{usage}");
                }
            }
            o if o.starts_with('-') => {
                let (unit, _) = period_unit(o).ok_or_else(|| anyhow!("알 수 없는 옵션: {a}\n\n{usage}"))?;
                let v = it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{usage}"))?;
                let n: usize = v.parse().map_err(|_| anyhow!("기간은 숫자로 적어 주세요 (예: -m 6): {v}"))?;
                set_days(&format!("{a} {v}"), n.checked_mul(unit))?;
            }
            _ => {
                for c in watchlist::split_codes(a) {
                    if let Some(n) = as_days(&c) {
                        set_days(&c, Some(n))?;
                    } else if !watchlist::valid_code(&c) {
                        bail!("알 수 없는 종목코드: {c}\n\n{usage}");
                    } else if !codes.contains(&c) {
                        codes.push(c);
                    }
                }
            }
        }
    }
    let target = match (codes.first(), market) {
        (None, Some(m)) => Target::Sectors(vec![m]),
        (None, None) => Target::Sectors(vec![&US, &KR]),
        (Some(_), Some(_)) => bail!("kr·us는 업종 비교에만 씁니다. 종목을 적을 때는 빼 주세요\n\n{usage}"),
        (Some(first), None) => {
            let kr = is_kr(first);
            if codes.iter().any(|c| is_kr(c) != kr) {
                bail!("국내와 미국 종목은 장 시간이 달라 함께 비교할 수 없습니다. 따로 실행해 주세요");
            }
            if !(2..=MAX_CODES).contains(&codes.len()) {
                bail!("비교할 종목을 2~{MAX_CODES}개 적어 주세요\n\n{usage}");
            }
            Target::Codes(if kr { &KR } else { &US }, codes)
        }
    };
    Ok(Some(Opts { kind, target, days: days.unwrap_or(YEAR) }))
}

/// 표 하나에 들어가는 자료
pub struct Input<'a> {
    pub kind: Kind,
    pub market: &'static Market,
    /// 비교 대상을 부르는 말: "업종" 또는 "종목"
    pub noun: &'static str,
    /// (이름, 코드, 일봉)
    pub items: Vec<(String, String, &'a [Candle])>,
    /// 시장 ETF의 일봉. ANCOVA에만 쓴다
    pub base: Option<&'a [Candle]>,
    pub days: usize,
    /// 받지 못한 종목과 이유
    pub skipped: Vec<(String, String)>,
}

struct Paint {
    bold: &'static str,
    dim: &'static str,
    rst: &'static str,
}

pub fn render(input: Input, color: bool) -> Result<String> {
    let Input { kind, market, noun, items, base, days, mut skipped } = input;
    let col = |c: &'static str| if color { c } else { "" };
    let c = Paint { bold: col("\x1b[1m"), dim: col("\x1b[2m"), rst: col("\x1b[0m") };
    let stocks: Vec<Stock> = items.iter().map(|(_, code, cs)| (code.clone(), cs.to_vec())).collect();
    let (kept, short) = drop_short(&stocks, days);
    skipped.extend(short);
    let why: String = skipped.iter().map(|(code, w)| format!("{}{code} 제외: {w}{}\n", c.dim, c.rst)).collect();
    if kept.len() < 2 {
        bail!("비교할 수 있는 {noun}이 2개보다 적습니다\n{}", why.trim_end());
    }
    let mut all: Vec<&[Candle]> = kept.iter().map(|(_, cs)| cs.as_slice()).collect();
    all.extend(base);
    let mut r = common_returns(&all, days)
        .filter(|r| r.series[0].len() >= *DAYS.start())
        .ok_or_else(|| anyhow!("함께 거래한 날이 {}거래일보다 적습니다\n{}", DAYS.start(), why.trim_end()))?;
    let base_returns = base.and_then(|_| r.series.pop());
    let name = |i: usize| {
        let code = &kept[i].0;
        items.iter().find(|x| x.1 == *code).map_or(code.as_str(), |x| x.0.as_str())
    };
    let labels: Vec<(&str, &str)> = (0..kept.len()).map(|i| (name(i), kept[i].0.as_str())).collect();
    let n = r.series[0].len();
    let title = |what: &str| {
        format!(
            "{}{} {noun} {what}{}  {}{} ~ {} · {n}거래일{}\n",
            c.bold, market.name, c.rst, c.dim, r.from, r.to, c.rst
        )
    };
    let same = || anyhow!("완전히 똑같이 움직인 종목이 있어 비교할 수 없습니다. 하나만 남기고 다시 해 보세요");
    let mut out = match kind {
        Kind::Anova => {
            let a = anova::anova(&r.series).ok_or_else(same)?;
            title("평균 수익률 비교 (ANOVA)") + &anova_body(&a, &labels, noun, &c)
        }
        Kind::Ancova => {
            let m =
                base_returns.ok_or_else(|| anyhow!("{} 시장 기준({}) 일봉이 없습니다", market.name, market.base))?;
            let rf = if market == &KR { DEFAULT_RF_KR } else { DEFAULT_RF_US };
            let a = anova::ancova(&r.series, &m, rf / YEAR as f64).ok_or_else(same)?;
            title(&format!("시장 영향을 뺀 수익률 비교 (ANCOVA, {} 기준)", market.base_name))
                + &ancova_body(&a, &labels, noun, &c)
        }
    };
    if n < days {
        out += &format!("{}함께 거래한 날이 {n}거래일뿐입니다 (요청 {days}거래일){}\n", c.dim, c.rst);
    }
    Ok(out + &why)
}

/// 추정값이 큰 순서
fn order(v: &[Estimate]) -> Vec<usize> {
    let mut o: Vec<usize> = (0..v.len()).collect();
    o.sort_by(|&i, &j| v[j].value.total_cmp(&v[i].value));
    o
}

/// 하루 %를 연 %로 (252거래일을 곱한 단순 환산)
fn yearly(v: f64) -> f64 {
    v * YEAR as f64
}

/// 표시할 자리로 반올림. -0.00으로 보이지 않게 한다
fn rounded(v: f64, scale: f64) -> f64 {
    (v * scale).round() / scale + 0.0
}

fn head(noun: &str, cols: &[&str], c: &Paint) -> String {
    let cols: String = cols.iter().map(|h| rpad(h, NUM_W)).collect();
    format!("{}{}{}{cols}{}\n", c.bold, pad(noun, NAME_W), pad("코드", CODE_W), c.rst)
}

fn row((name, code): (&str, &str), cells: &[String]) -> String {
    let cells: String = cells.iter().map(|s| rpad(s, NUM_W)).collect();
    format!("{}{}{cells}\n", pad(&clip(name, NAME_W - 1), NAME_W), pad(code, CODE_W))
}

fn anova_body(a: &anova::Anova, labels: &[(&str, &str)], noun: &str, c: &Paint) -> String {
    let mut out = head(noun, &["하루 평균", "연 환산", "±오차", "하루 σ"], c);
    for i in order(&a.means) {
        let m = a.means[i];
        out += &row(
            labels[i],
            &[
                format!("{:+.3}%", rounded(m.value, 1000.0)),
                format!("{:+.1}%", rounded(yearly(m.value), 10.0)),
                format!("{:.1}", yearly(m.se) * Z95),
                format!("{:.2}%", a.sds[i]),
            ],
        );
    }
    out += &verdict("평균 수익률", noun, &a.test, &a.pairs, labels, c);
    out + &table(&[(noun, a.between)], ("오차", a.within), c)
}

fn ancova_body(a: &anova::Ancova, labels: &[(&str, &str)], noun: &str, c: &Paint) -> String {
    let mut out = head(noun, &["알파(연)", "±오차", "베타", "±오차"], c);
    for i in order(&a.alphas) {
        let (al, b) = (a.alphas[i], a.betas[i]);
        out += &row(
            labels[i],
            &[
                format!("{:+.1}%", rounded(yearly(al.value), 10.0)),
                format!("{:.1}", yearly(al.se) * Z95),
                format!("{:.2}", rounded(b.value, 100.0)),
                format!("{:.2}", b.se * Z95),
            ],
        );
    }
    out += &verdict("알파", noun, &a.alpha_test, &a.alpha_pairs, labels, c);
    // 첫 쌍의 보정한 p값이 모두 같은지에 대한 p값이다
    if let Some(p) = a.beta_pairs.first() {
        let differs = p.p < LEVEL;
        let text = if differs {
            "베타는 서로 다릅니다"
        } else {
            "베타가 서로 다르다는 근거는 없습니다"
        };
        out += &format!("{}{text}{}  {}(두 {noun}씩 비교, {}){}\n", c.bold, c.rst, c.dim, p_text(p.p), c.rst);
        if differs {
            out += &pair_lines(&a.beta_pairs, labels, &|d| format!("{:+.2} ±{:.2}", d.value, d.se * Z95), c);
        }
    }
    let slopes = format!("시장×{noun}");
    out + &table(&[("시장", a.market), (noun, a.between), (&slopes, a.slopes)], ("오차", a.error), c)
}

fn p_text(p: f64) -> String {
    if p < 0.001 {
        "p < 0.001".into()
    } else {
        format!("p = {p:.3}")
    }
}

fn yearly_diff(d: Estimate) -> String {
    format!("연 {:+.1}%p ±{:.1}", yearly(d.value), yearly(d.se) * Z95)
}

/// 모두 같은지에 대한 판정과 뚜렷한 쌍. 근거가 없으면 가장 많이 벌어진 쌍의 오차범위를 보인다
fn verdict(what: &str, noun: &str, t: &FTest, pairs: &[Pair], labels: &[(&str, &str)], c: &Paint) -> String {
    let differs = t.p < LEVEL;
    let text = if differs {
        format!("{what}이 모두 같지는 않습니다")
    } else {
        format!("{what}이 서로 다르다는 근거는 없습니다")
    };
    // 받침이 없는 말
    let text = text.replace("알파이", "알파가");
    let mut out = format!(
        "\n{}{text}{}  {}(같은 날끼리 비교, F({}, {}) = {:.2}, {}){}\n",
        c.bold,
        c.rst,
        c.dim,
        t.df1,
        t.df2,
        t.f,
        p_text(t.p),
        c.rst
    );
    if differs {
        let lines = pair_lines(pairs, labels, &yearly_diff, c);
        return out
            + &if lines.is_empty() {
                format!("  {}다만 어느 두 {noun}이 다른지까지는 가려내지 못했습니다{}\n", c.dim, c.rst)
            } else {
                lines
            };
    }
    // 쌍이 여럿이면 가장 큰 차이의 오차범위가 0을 벗어나도 놀랄 일이 아니다
    let (lead, note) = match pairs.len() {
        1 => ("", ""),
        _ => ("가장 많이 벌어진 ", " (여러 쌍 중 가장 큰 차이라 우연히 커 보일 수 있습니다)"),
    };
    if let Some(p) = pairs.iter().max_by(|x, y| x.diff.value.total_cmp(&y.diff.value)) {
        out += &format!(
            "  {}{lead}{} − {}: {}{note}{}\n",
            c.dim,
            labels[p.a].0,
            labels[p.b].0,
            yearly_diff(p.diff),
            c.rst
        );
    }
    out
}

/// 다르다고 볼 수 있는 쌍 (여러 번 비교한 만큼 보정한 p값 기준). 차이가 큰 순서
fn pair_lines(pairs: &[Pair], labels: &[(&str, &str)], diff: &dyn Fn(Estimate) -> String, c: &Paint) -> String {
    let mut clear: Vec<&Pair> = pairs.iter().filter(|p| p.p < LEVEL).collect();
    clear.sort_by(|x, y| y.diff.value.total_cmp(&x.diff.value));
    let mut out: String = clear
        .iter()
        .take(SHOWN_PAIRS)
        .map(|p| {
            format!("  {} − {}: {}  {}({}){}\n", labels[p.a].0, labels[p.b].0, diff(p.diff), c.dim, p_text(p.p), c.rst)
        })
        .collect();
    if clear.len() > SHOWN_PAIRS {
        out += &format!("  {}서로 다른 {}쌍 중 차이가 큰 {SHOWN_PAIRS}쌍만 표시{}\n", c.dim, clear.len(), c.rst);
    }
    out
}

/// 교과서 방식의 분산분석표
fn table(rows: &[(&str, Source)], (error_name, error): (&str, Source), c: &Paint) -> String {
    let line = |name: &str, cells: &[String]| {
        let cells: String = cells.iter().map(|s| rpad(s, NUM_W)).collect();
        format!("{}{}\n", pad(name, 12), cells)
    };
    let heads = ["제곱합", "자유도", "평균제곱", "F", "p값"].map(String::from);
    let mut out = format!(
        "\n{}분산분석표{} {}(모든 날과 종목이 서로 무관하다고 보는 교과서 방식, 참고용){}\n",
        c.bold, c.rst, c.dim, c.rst
    );
    out += &line("요인", &heads);
    let base = |s: &Source| vec![format!("{:.1}", s.ss), format!("{}", s.df), format!("{:.3}", s.mean_square())];
    for (name, s) in rows {
        let t = s.test(&error);
        let p = if t.p < 0.001 { "<0.001".into() } else { format!("{:.3}", t.p) };
        out += &line(name, &[base(s), vec![format!("{:.2}", t.f), p]].concat());
    }
    out + &line(error_name, &base(&error))
}

pub fn footer(color: bool) -> String {
    let (dim, rst) = if color { ("\x1b[2m", "\x1b[0m") } else { ("", "") };
    format!(
        "{dim}±는 95% 오차범위입니다. 근거가 없다는 말이 같다는 뜻은 아니며, 앞으로의 수익률을 예측하지 않습니다.{rst}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<Opts>> {
        let args: Vec<String> = s.split_whitespace().map(String::from).collect();
        parse_args(Kind::of(&args[0]).unwrap(), &args)
    }

    fn codes(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn args() {
        assert!(Kind::of("ANOVA").is_none());
        for (args, target, days) in [
            ("anova", Target::Sectors(vec![&US, &KR]), 252),
            ("ancova us -y 3", Target::Sectors(vec![&US]), 756),
            ("anova KR 120", Target::Sectors(vec![&KR]), 120),
            ("anova nvda,AMD nvda -m 6", Target::Codes(&US, codes(&["NVDA", "AMD"])), 126),
            ("ancova 005930 000660 120", Target::Codes(&KR, codes(&["005930", "000660"])), 120),
        ] {
            let o = parse(args).unwrap().unwrap();
            assert_eq!((o.target, o.days), (target, days), "{args}");
        }
        assert_eq!(parse("ancova NVDA --help").unwrap(), None);
        for bad in [
            "anova NVDA",
            "anova NVDA 005930",
            "anova us NVDA AMD",
            "anova kr us",
            "anova 59",
            "anova -y 6",
            "anova 60 -d 90",
            "anova -d",
            "anova -x",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    /// 재현되는 의사 난수 (선형 합동, -1~1)
    fn noise(series: usize, days: usize) -> Vec<Vec<f64>> {
        let mut x = 12345u64;
        let mut next = || {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) as f64 / (1u64 << 30) as f64 - 1.0
        };
        (0..series).map(|_| (0..days).map(|_| next()).collect()).collect()
    }

    fn candles(rets: impl Iterator<Item = f64>) -> Vec<Candle> {
        let mut p = 100.0;
        std::iter::once(0.0)
            .chain(rets)
            .enumerate()
            .map(|(i, r)| {
                p *= 1.0 + r / 100.0;
                let ts = format!("{:04}-{:02}-{:02}", 2024 + i / 336, 1 + i % 336 / 28, 1 + i % 28);
                Candle { ts, o: p, h: p, l: p, c: p, v: 0.0 }
            })
            .collect()
    }

    /// 시장을 beta배로 따라가고 하루 drift%씩 더 오른 종목
    fn show(kind: Kind, specs: &[(f64, f64)], color: bool) -> Result<String> {
        let z = noise(specs.len() + 1, 252);
        let market = &z[specs.len()];
        let made: Vec<Vec<Candle>> = specs
            .iter()
            .zip(&z)
            .map(|((beta, drift), e)| candles(e.iter().zip(market).map(move |(e, m)| beta * m + 0.3 * e + drift)))
            .collect();
        let base = candles(market.iter().copied());
        let young = candles(z[0].iter().take(100).copied());
        let mut items: Vec<(String, String, &[Candle])> =
            made.iter().enumerate().map(|(i, cs)| (format!("종목{i}"), format!("S{i}"), cs.as_slice())).collect();
        items.push(("신규".into(), "NEW".into(), &young));
        let base = (kind == Kind::Ancova).then_some(base.as_slice());
        let skipped = vec![("BAD".to_string(), "조회 실패".to_string())];
        render(Input { kind, market: &US, noun: "종목", items, base, days: 252, skipped }, color)
    }

    #[test]
    fn anova_screen() {
        let s = show(Kind::Anova, &[(1.0, 0.0), (1.0, 0.5), (1.0, 0.0)], false).unwrap();
        let rows: Vec<&str> = s.lines().collect();
        assert!(rows[0].contains("ANOVA") && rows[0].ends_with("252거래일"), "{s}");
        assert!(rows[2].starts_with("종목1"), "{s}");
        assert!(s.contains("평균 수익률이 모두 같지는 않습니다") && s.contains("  종목1 − 종목"), "{s}");
        assert!(s.contains("NEW 제외") && s.contains("BAD 제외: 조회 실패") && !s.contains('\x1b'), "{s}");
        let s = show(Kind::Anova, &[(1.0, 0.0), (1.0, 0.0), (1.0, 0.0)], true).unwrap();
        assert!(s.contains("평균 수익률이 서로 다르다는 근거는 없습니다") && s.contains("가장 많이 벌어진"), "{s}");
        assert!(show(Kind::Anova, &[(1.0, 0.0)], false).is_err());
    }

    #[test]
    fn ancova_screen_separates_beta_from_alpha() {
        let s = show(Kind::Ancova, &[(2.0, 0.0), (1.0, 0.0), (0.5, 0.0)], false).unwrap();
        assert!(s.contains("알파가 서로 다르다는 근거는 없습니다"), "{s}");
        assert!(s.contains("베타는 서로 다릅니다") && s.contains("종목0 − 종목2: +1.49"), "{s}");
        assert!(s.contains("시장×종목"), "{s}");
        let s = show(Kind::Ancova, &[(1.0, 0.3), (1.0, 0.0)], false).unwrap();
        assert!(s.contains("알파가 모두 같지는 않습니다") && s.contains("베타가 서로 다르다는 근거는 없습니다"), "{s}");
    }
}
