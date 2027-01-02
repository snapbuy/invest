//! `toss-ticker evt`: 수익률이 유난했던 구간과 이벤트 스터디의 옵션과 화면

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::evt::{
    percent, pooled, relation, strongest, Abnormal, Aligned, Window, ESTIMATION, GAP, MIN_POOLED, MIN_WINDOW, SPAN,
};
use tossinvest_analytics::expected::Expected;
use tossinvest_analytics::volatility::YEAR;
use tossinvest_core::date::{civil, days_from_civil};
use tossinvest_core::disclosure::Disclosure;
use tossinvest_core::symbol::is_kr;
use tossinvest_core::watchlist;

use crate::beta::{Market, KR, US};
use crate::covcorl::as_days;
use crate::text::{pad, rpad, short};
use crate::volatility::period_unit;

const DAYS: std::ops::RangeInclusive<usize> = 60..=10 * YEAR;
const DEFAULT_DAYS: usize = 5 * YEAR;
/// 우연으로 보기 어렵다고 하는 p값의 기준
const LEVEL: f64 = 0.05;
/// 공시일과 크게 움직인 날을 몇 개까지 보일지
const SHOWN_EVENTS: usize = 8;
const SHOWN_JUMPS: usize = 5;
const SHOWN_PEERS: usize = 6;
const TITLE_W: usize = 52;
/// 국내 정규장 마감. 그 뒤의 공시는 다음 거래일 주가에 나타난다
const KR_CLOSE: &str = "15:30";
/// 네이버는 지난 공시의 시각을 대부분 그날 06:50 무렵으로 바꿔 둔다. 날짜는 맞지만 이보다 이른 시각은 믿을 수 없다
const KR_FILING_OPENS: &str = "07:30";

pub const USAGE: &str = "사용법: toss-ticker evt <종목> [-d 일 | -m 월 | -y 년] [-e 날짜]...

  종목 하나의 수익률이 우연으로 보기 어려울 만큼 컸던 구간을 찾고, 그 구간의 이슈를 이벤트 스터디로 검정합니다.
  토스 키 없이 됩니다 (야후 파이낸스 배당 반영 종가, 네이버 증권 공시).

  기간 (기본 5년 = 1260거래일, 60거래일~10년). 끝난 날만 씁니다
    -d, --days N     N거래일. 숫자만 써도 같음 (120 = -d 120)
    -m, --months N   N개월 (한 달 = 21거래일)
    -y, --years N    N년 (1년 = 252거래일)

  이슈
    -e, --event 날짜  직접 아는 이슈 날짜 (2026-04-30). 여러 번 쓸 수 있음.
                      장이 끝난 뒤 나온 소식이면 다음 거래일을 적습니다
    국내 종목은 공시를 자동으로 가져옵니다. 미국 종목은 -e로 적어 주세요

  구간     20거래일 이상의 모든 구간 중 가장 강하게 오르거나 내린 곳
  p값      아무 일이 없어도 이만큼 강한 구간이나 날이 나올 확률. 0.05보다 작으면 우연으로 보기 어렵습니다.
           구간의 p값은 많은 구간을 뒤진 만큼 이미 보정한 값입니다
  시장 몫  찾은 구간의 수익률 중 시장을 따라 움직인 비율 (베타 × 시장 수익률)
  초과수익 비슷하게 움직이는 종목들을 따라 움직인 몫과 평소 추세를 뺀 수익률. 비교할 종목은 시가총액 상위 30종목
           가운데 사건 전 1년의 움직임이 비슷한 몇 개를 저절로 고릅니다. 없으면 시장(SPY, KODEX 200)과 비교합니다

  지난 움직임을 설명할 뿐, 앞으로의 수익률을 알려 주지 않습니다.

  예: toss-ticker evt 005930
      toss-ticker evt NVDA -y 3 -e 2024-02-22 -e 2024-05-23

  크게 움직인 날의 이슈는 화면 끝에서 그날의 번호를 입력하면 나옵니다.
  날짜로 바로 보려면 toss-ticker evt detail 2026-04-30 (자세한 것은 toss-ticker evt detail --help)";

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub code: String,
    pub market: &'static Market,
    pub days: usize,
    /// "YYYY-MM-DD"
    pub events: Vec<String>,
}

/// "2026-04-30"이나 "20260430" → "2026-04-30". 달력에 없는 날이면 None
pub(crate) fn as_date(s: &str) -> Option<String> {
    let digits: String = match s.as_bytes() {
        b if b.len() == 10 && b[4] == b'-' && b[7] == b'-' => s.replace('-', ""),
        b if b.len() == 8 => s.to_string(),
        _ => return None,
    };
    if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (y, m, d): (i64, u32, u32) = (digits[..4].parse().ok()?, digits[4..6].parse().ok()?, digits[6..].parse().ok()?);
    if !(1..=12).contains(&m) || civil(days_from_civil(y, m, d)) != (y, m, d) {
        return None;
    }
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// args는 "evt" 뒤의 인자. 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut code: Option<String> = None;
    let mut days = None;
    let mut events: Vec<String> = Vec::new();
    let mut set_days = |text: &str, n: Option<usize>| -> Result<()> {
        let n = n
            .filter(|d| DAYS.contains(d))
            .ok_or_else(|| anyhow!("기간은 {}거래일부터 10년({}거래일)까지입니다: {text}", DAYS.start(), DAYS.end()))?;
        if days.replace(n).is_some() {
            bail!("기간은 하나만 지정하세요: {text}");
        }
        Ok(())
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.to_ascii_lowercase().as_str() {
            "-h" | "--help" => return Ok(None),
            "-e" | "--event" => {
                let v = it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다 (예: -e 2026-04-30)\n\n{USAGE}"))?;
                let d = as_date(v).ok_or_else(|| anyhow!("날짜는 2026-04-30처럼 적어 주세요: {v}"))?;
                if !events.contains(&d) {
                    events.push(d);
                }
            }
            o if o.starts_with('-') => {
                let (unit, _) = period_unit(o).ok_or_else(|| anyhow!("알 수 없는 옵션: {a}\n\n{USAGE}"))?;
                let v = it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"))?;
                let n: usize = v.parse().map_err(|_| anyhow!("기간은 숫자로 적어 주세요 (예: -m 6): {v}"))?;
                set_days(&format!("{a} {v}"), n.checked_mul(unit))?;
            }
            _ => {
                for c in watchlist::split_codes(a) {
                    if let Some(n) = as_days(&c) {
                        set_days(&c, Some(n))?;
                    } else if !watchlist::valid_code(&c) {
                        bail!("알 수 없는 종목코드: {c}\n\n{USAGE}");
                    } else if code.as_ref().is_some_and(|old| *old != c) {
                        bail!("종목은 하나만 적어 주세요\n\n{USAGE}");
                    } else {
                        code = Some(c);
                    }
                }
            }
        }
    }
    let code = code.ok_or_else(|| anyhow!("종목을 적어 주세요\n\n{USAGE}"))?;
    let market = if is_kr(&code) { &KR } else { &US };
    if code == market.base {
        bail!("{}는 비교 기준인 시장 자체라 시장 몫을 뺄 수 없습니다. 다른 종목을 적어 주세요", market.base_name);
    }
    events.sort();
    Ok(Some(Opts { code, market, days: days.unwrap_or(DEFAULT_DAYS), events }))
}

/// 화면 하나에 들어가는 자료
pub struct Input<'a> {
    pub name: &'a str,
    pub opts: &'a Opts,
    /// 찾을 기간보다 앞의 자료까지 있으면 그 기간 초반의 사건도 검정할 수 있다
    pub data: &'a Aligned,
    /// 국내 공시나 받지 못한 이유. 미국이면 None
    pub disclosures: Option<Result<Vec<Disclosure>, String>>,
}

struct Paint {
    bold: &'static str,
    dim: &'static str,
    rst: &'static str,
}

/// 장중에 나왔는지 장이 끝난 뒤에 나왔는지 알 수 없는 공시인지
fn untimed(d: &Disclosure) -> bool {
    d.at.get(11..16).is_none_or(|t| t < KR_FILING_OPENS)
}

/// 공시가 주가에 처음 나타날 수 있는 거래일. 시각을 모르면 그날로 보고, 다음 거래일까지 함께 검정한다
fn trading_day(dates: &[String], d: &Disclosure) -> usize {
    let (date, time) = (d.at.get(..10).unwrap_or(""), d.at.get(11..16).unwrap_or(""));
    if time < KR_CLOSE {
        dates.partition_point(|x| x.as_str() < date)
    } else {
        dates.partition_point(|x| x.as_str() <= date)
    }
}

/// 분기 실적 공시인지. 매달 내는 판매 실적과 고쳐 낸 공시는 뺀다
fn is_earnings(title: &str) -> bool {
    title.starts_with("연결재무제표기준영업(잠정)실적")
}

fn p_text(p: f64) -> String {
    if p < 0.001 {
        "p < 0.001".into()
    } else {
        format!("p = {p:.3}")
    }
}

pub(crate) fn signed(log: f64) -> String {
    format!("{:+.1}%", (percent(log) * 10.0).round() / 10.0 + 0.0)
}

/// 구간 수익률에서 시장 몫이 차지하는 비율. 두 몫을 더하면 100%가 되게 로그 수익률로 나눈다
fn share_text(share: f64, total: f64) -> String {
    let pct = (share / total * 100.0).round() + 0.0;
    let note = match pct {
        p if p < 0.0 => " (시장과 반대로 움직임)",
        p if p > 100.0 => " (시장을 따라간 것보다 덜 움직임)",
        _ => "",
    };
    format!("{pct:.0}%{note}")
}

fn window_line(label: &str, dates: &[String], w: &Window, c: &Paint) -> String {
    let verdict = if w.p < LEVEL {
        format!("{}우연으로 보기 어렵습니다{}", c.bold, c.rst)
    } else {
        "우연히 나올 수 있는 정도입니다".to_string()
    };
    format!(
        "  {}{} ~ {}  {}{}  {}{}{}  {verdict}\n",
        pad(label, 12),
        dates[w.from],
        dates[w.to - 1],
        rpad(&format!("{}거래일", w.to - w.from), 10),
        rpad(&signed(w.total), 10),
        c.dim,
        pad(&p_text(w.p), 10),
        c.rst
    )
}

fn event_line(date: &str, a: &Abnormal, p: bool, title: &str, c: &Paint) -> String {
    let p = if p { format!("  {}", pad(&p_text(a.p), 9)) } else { String::new() };
    let (on, off) = if !p.is_empty() && a.p < LEVEL { (c.bold, c.rst) } else { ("", "") };
    let title = if title.is_empty() { String::new() } else { format!("  {}{}{}", c.dim, short(title, TITLE_W), c.rst) };
    format!("  {on}{date}{}{p}{off}{title}\n", rpad(&signed(a.total), 9))
}

/// 하루에 낸 공시 제목들 → "첫 제목 외 2건"
fn titles(ds: &[&Disclosure]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    // 실적은 다른 공시에 묻히지 않게 맨 앞에 둔다
    for d in ds.iter().filter(|d| is_earnings(&d.title)).chain(ds) {
        if !unique.contains(&d.title.as_str()) {
            unique.push(&d.title);
        }
    }
    match unique.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [first, rest @ ..] => {
            let tail = format!(" 외 {}건", rest.len());
            short(first, TITLE_W - crate::text::vis_w(&tail)) + &tail
        }
    }
}

/// 크게 움직인 날의 공시. 장이 끝난 뒤에 나왔을 수 있는 전 거래일의 공시도 찾는다
fn jump_titles<'a>(on: &dyn Fn(usize) -> Vec<&'a Disclosure>, dates: &[String], i: usize) -> String {
    let today = on(i);
    let mut before = i.checked_sub(1).map_or(Vec::new(), on);
    // 쉬는 날에 나온 공시는 전 거래일 장이 열리기 전에 이미 알려졌다
    before.retain(|d| untimed(d) && d.at.get(..10) == Some(dates[i - 1].as_str()));
    let earnings = |ds: &[&Disclosure]| ds.iter().any(|d| is_earnings(&d.title));
    if before.is_empty() || (!today.is_empty() && (earnings(&today) || !earnings(&before))) {
        titles(&today)
    } else {
        format!("전날 {}", titles(&before))
    }
}

pub fn render(input: &Input, color: bool) -> Result<String> {
    Ok(screen(input, color)?.0)
}

/// 화면과, 구간 안에서 크게 움직인 날짜들 (`evt detail`이 이어서 본다)
pub fn screen(input: &Input, color: bool) -> Result<(String, Vec<String>)> {
    let Input { name, opts, data, disclosures } = input;
    let col = |s: &'static str| if color { s } else { "" };
    let c = Paint { bold: col("\x1b[1m"), dim: col("\x1b[2m"), rst: col("\x1b[0m") };
    let (stock, market, dates) = (&data.stock, &data.market, &data.dates);
    let n = stock.len().min(opts.days);
    if n < *DAYS.start() {
        bail!("{} 일봉이 {n}거래일뿐이라 구간을 찾을 수 없습니다 ({}거래일 이상 필요)", opts.code, DAYS.start());
    }
    let begin = stock.len() - n;
    let still = || anyhow!("{} 주가가 거의 움직이지 않아 구간을 찾을 수 없습니다", opts.code);
    let all = relation(&stock[begin..], &market[begin..]).ok_or_else(still)?;
    let rest: Vec<f64> = (begin..stock.len()).map(|i| stock[i] - all.beta * market[i]).collect();
    let shift = |w: Window| Window { from: w.from + begin, to: w.to + begin, ..w };
    let w = shift(strongest(&stock[begin..]).ok_or_else(still)?);
    let own = shift(strongest(&rest).ok_or_else(still)?);

    let label = if name.is_empty() || *name == opts.code { opts.code.clone() } else { format!("{name} {}", opts.code) };
    let mut out = format!(
        "{}{label}{}  {}{} ~ {} · {n}거래일{}\n",
        c.bold,
        c.rst,
        c.dim,
        dates[begin],
        dates[dates.len() - 1],
        c.rst
    );
    if n < opts.days {
        out += &format!("{}자료가 {n}거래일뿐입니다 (요청 {}거래일){}\n", c.dim, opts.days, c.rst);
    }
    out += &format!("\n{}가장 강한 구간{}\n", c.bold, c.rst);
    out += &window_line("수익률", dates, &w, &c);
    out += &window_line("시장 제외", dates, &own, &c);

    let year = stock.len() - n.min(YEAR);
    let recent = relation(&stock[year..], &market[year..]);
    let inside = relation(&stock[w.from..w.to], &market[w.from..w.to]);
    let corr =
        |r: Option<_>| r.map_or("-".to_string(), |r: tossinvest_analytics::evt::Relation| format!("{:.2}", r.corr));
    out += &format!("\n{}시장과의 관계{} {}({}){}\n", c.bold, c.rst, c.dim, opts.market.base_name, c.rst);
    out += &format!("  상관계수    {:.2} {}(95% 범위 {:.2}~{:.2}){}", all.corr, c.dim, all.low, all.high, c.rst);
    if n > YEAR {
        out += &format!(" · 최근 1년 {}", corr(recent));
    }
    out += &format!(" · 위 구간 안 {} · 베타 {:.2}\n", corr(inside), all.beta);
    let share = all.beta * market[w.from..w.to].iter().sum::<f64>();
    out += &format!(
        "  시장 몫     {}{}{}  {}위 구간 {} 중 시장을 따라 움직인 몫 {}, 나머지 {}{}\n",
        c.bold,
        share_text(share, w.total),
        c.rst,
        c.dim,
        signed(w.total),
        signed(share),
        signed(w.total - share),
        c.rst
    );

    let expected = Expected::new(data);
    out += &compared_line(data, &expected.compared(w.from, w.to), opts.market.base_name, &c);
    if !opts.events.is_empty() {
        out += &format!("\n{}직접 적은 이슈{} {}(그날과 다음 거래일의 초과수익){}\n", c.bold, c.rst, c.dim, c.rst);
        for d in &opts.events {
            let i = dates.partition_point(|x| x < d);
            let Some(day) = dates.get(i) else {
                out += &format!("  {d}  아직 주가 자료가 없습니다\n");
                continue;
            };
            out += &match expected.abnormal(i, SPAN) {
                Some(a) => {
                    let moved =
                        if day == d { String::new() } else { format!("{d} 휴장, 다음 거래일로 계산") };
                    event_line(day, &a, true, &moved, &c)
                }
                None if i + SPAN > stock.len() => format!("  {d}  다음 거래일이 끝나야 계산할 수 있습니다\n"),
                None => format!("  {d}  앞선 {}거래일의 자료가 없어 계산할 수 없습니다\n", ESTIMATION + GAP),
            };
        }
    }

    let found: Vec<(usize, &Disclosure)> = match disclosures {
        Some(Ok(ds)) => ds.iter().map(|d| (trading_day(dates, d), d)).filter(|(i, _)| *i < dates.len()).collect(),
        _ => Vec::new(),
    };
    let on = |i: usize| -> Vec<&Disclosure> { found.iter().filter(|(j, _)| *j == i).map(|(_, d)| *d).collect() };
    match disclosures {
        Some(Ok(_)) => out += &disclosed(data, &expected, &w, &found, begin, &on, &c),
        Some(Err(e)) => out += &format!("\n공시를 받지 못했습니다: {e}\n"),
        None => {}
    }

    let mut jumps: Vec<(usize, Abnormal)> =
        (w.from..w.to).filter_map(|i| Some((i, expected.abnormal(i, 1)?))).collect();
    let mut shown = Vec::new();
    if !jumps.is_empty() {
        jumps.sort_by(|a, b| b.1.z.abs().total_cmp(&a.1.z.abs()));
        out += &format!(
            "\n{}구간 안에서 크게 움직인 날{} {}(하루 초과수익. 이슈는 toss-ticker evt detail 날짜){}\n",
            c.bold, c.rst, c.dim, c.rst
        );
        let lines = out.len();
        for (i, a) in jumps.iter().take(SHOWN_JUMPS) {
            shown.push(dates[*i].clone());
            let line = event_line(&dates[*i], a, false, &jump_titles(&on, dates, *i), &c);
            out += &format!("  {}{}", shown.len(), line);
        }
        if out[lines..].contains("전날 ") {
            out += &format!(
                "  {}전날 = 전 거래일의 공시. 나온 시각을 알 수 없어 장이 끝난 뒤였을 수 있습니다{}\n",
                c.dim, c.rst
            );
        }
    }
    Ok((out, shown))
}

/// 초과수익을 구할 때 견준 종목
fn compared_line(data: &Aligned, peers: &[usize], market: &str, c: &Paint) -> String {
    let names: Vec<&str> = peers.iter().take(SHOWN_PEERS).map(|i| data.peers[*i].name.as_str()).collect();
    let more = if peers.len() > SHOWN_PEERS { format!(" 외 {}개", peers.len() - SHOWN_PEERS) } else { String::new() };
    let list =
        if names.is_empty() { format!("{market} (비슷하게 움직인 종목이 없음)") } else { names.join(", ") };
    format!(
        "\n{}비교한 종목{} {}(초과수익 = 이 종목들을 따라 움직인 몫과 평소 추세를 뺀 수익률){}\n  {list}{more}\n",
        c.bold, c.rst, c.dim, c.rst
    )
}

/// 구간 안의 공시일별 검정과 실적 공시를 모은 검정
fn disclosed<'a>(
    data: &Aligned,
    expected: &Expected,
    w: &Window,
    found: &[(usize, &'a Disclosure)],
    begin: usize,
    on: &dyn Fn(usize) -> Vec<&'a Disclosure>,
    c: &Paint,
) -> String {
    let dates = &data.dates;
    let distinct = |keep: &dyn Fn(usize, &Disclosure) -> bool| {
        let mut v: Vec<usize> = found.iter().filter(|(i, d)| keep(*i, d)).map(|(i, _)| *i).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let mut out =
        format!("\n{}구간 안의 공시{} {}(공시일과 다음 거래일의 초과수익, 큰 순서){}\n", c.bold, c.rst, c.dim, c.rst);
    let days = distinct(&|i, _| (w.from..w.to).contains(&i));
    let mut tested: Vec<(usize, Abnormal)> =
        days.iter().filter_map(|i| Some((*i, expected.abnormal(*i, SPAN)?))).collect();
    if tested.is_empty() {
        out += if days.is_empty() {
            "  이 구간에는 공시가 없습니다\n"
        } else {
            "  앞선 자료가 모자라 계산할 수 없습니다\n"
        };
    } else {
        tested.sort_by(|a, b| b.1.z.abs().total_cmp(&a.1.z.abs()));
        for (i, a) in tested.iter().take(SHOWN_EVENTS) {
            out += &event_line(&dates[*i], a, true, &titles(&on(*i)), c);
        }
        let hits = tested.iter().filter(|(_, a)| a.p < LEVEL).count();
        out += &format!(
            "  {}공시일 {}일 중 p < 0.05는 {hits}일 (아무 영향이 없어도 {:.1}일쯤 나옵니다){}\n",
            c.dim,
            tested.len(),
            tested.len() as f64 * LEVEL,
            c.rst
        );
    }
    let earnings = distinct(&|i, d| i >= begin && is_earnings(&d.title));
    out += &format!("\n{}잠정실적 공시 전체{} {}(찾은 기간의 모든 분기){}\n", c.bold, c.rst, c.dim, c.rst);
    match pooled(expected, &earnings, begin, dates.len()) {
        Some(p) => {
            let verdict = if p.p < LEVEL {
                "평소보다 크게 움직입니다"
            } else {
                "평소보다 크게 움직인다는 근거는 없습니다"
            };
            out += &format!(
                "  {}번 평균 {:.1}% 움직임 (평소 {:.1}%), 오름 {} · 내림 {}  {}{}{}  {}{verdict}{}\n",
                p.count,
                percent(p.size),
                percent(p.usual),
                p.ups,
                p.count - p.ups,
                c.dim,
                p_text(p.p),
                c.rst,
                c.bold,
                c.rst
            );
        }
        None => out += &format!("  계산할 수 있는 실적 공시가 {MIN_POOLED}번보다 적습니다\n"),
    }
    out
}

/// "크게 움직인 날"의 번호를 묻는 줄에 적은 답
#[derive(Debug, PartialEq)]
pub enum Pick {
    /// 고른 날짜 (적은 순서)
    Dates(Vec<String>),
    Quit,
    Unknown,
}

/// `dates`는 화면에 보인 순서. "2"나 "1 3"처럼 적는다
pub fn pick(answer: &str, dates: &[String]) -> Pick {
    let answer = answer.trim();
    if answer.is_empty() || answer.eq_ignore_ascii_case("q") {
        return Pick::Quit;
    }
    let mut picked: Vec<String> = Vec::new();
    for word in answer.split([' ', ',']).filter(|w| !w.is_empty()) {
        let number = word.trim_end_matches('.').parse::<usize>().ok();
        let Some(date) = number.and_then(|n| dates.get(n.checked_sub(1)?)) else { return Pick::Unknown };
        if !picked.contains(date) {
            picked.push(date.clone());
        }
    }
    if picked.is_empty() {
        Pick::Unknown
    } else {
        Pick::Dates(picked)
    }
}

/// 번호를 묻는 줄. 상세 화면을 본 뒤(`again`)에는 목록이 밀려 올라가 있으므로 날짜를 다시 적는다
pub fn prompt(dates: &[String], again: bool) -> String {
    let list = if again {
        let rows: Vec<String> = dates.iter().enumerate().map(|(i, d)| format!("{} {d}", i + 1)).collect();
        format!("크게 움직인 날  {}\n", rows.join("  "))
    } else {
        String::new()
    };
    let range = if dates.len() > 1 { format!("1~{}", dates.len()) } else { "1".to_string() };
    format!("\n{list}이슈를 볼 날의 번호 ({range}, 끝내려면 Enter): ")
}

pub fn footer(us_without_events: bool, color: bool) -> String {
    let (dim, rst) = if color { ("\x1b[2m", "\x1b[0m") } else { ("", "") };
    let hint = if us_without_events {
        "미국 종목은 이슈 날짜를 -e 2026-04-30처럼 적으면 검정합니다.\n"
    } else {
        ""
    };
    format!(
        "\n{dim}{hint}구간은 {MIN_WINDOW}거래일 이상에서 찾고, p값은 여러 구간을 뒤진 만큼 보정한 값입니다.\n\
         지난 움직임을 설명할 뿐, 앞으로의 수익률을 예측하지 않습니다.{rst}\n"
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
        let o = parse("005930").unwrap().unwrap();
        assert_eq!((o.code.as_str(), o.market, o.days, o.events.len()), ("005930", &KR, 1260, 0));
        let o = parse("nvda -y 3 -e 2024-05-23 --event 20240222 -e 2024-02-22").unwrap().unwrap();
        assert_eq!((o.code.as_str(), o.market, o.days), ("NVDA", &US, 756));
        assert_eq!(o.events, ["2024-02-22", "2024-05-23"]);
        assert_eq!(parse("120 NVDA").unwrap().unwrap().days, 120);
        assert!(parse("NVDA --help").unwrap().is_none());
        for bad in [
            "",
            "NVDA AMD",
            "NVDA 59",
            "NVDA -y 11",
            "NVDA 120 -m 6",
            "NVDA -e",
            "NVDA -e 2026-02-30",
            "NVDA -e 어제",
            "NVDA -x",
            "SPY",
            "069500",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    fn disclosure(at: &str, title: &str) -> Disclosure {
        Disclosure { at: at.into(), title: title.into() }
    }

    /// 700거래일. 400~439번째 날에 오르고, 410번째 날에 크게 뛴다
    fn data() -> Aligned {
        let wave = |i: usize, k: usize| if (i * k + i / 3).is_multiple_of(2) { 0.006 } else { -0.006 };
        let market: Vec<f64> = (0..700).map(|i| wave(i, 7)).collect();
        let mut stock: Vec<f64> = (0..700).map(|i| market[i] + wave(i, 4) * 0.5).collect();
        stock[400..440].iter_mut().for_each(|v| *v += 0.02);
        stock[410] += 0.08;
        let day = |i: i64| {
            let (y, m, d) = civil(days_from_civil(2024, 1, 1) + i);
            format!("{y:04}-{m:02}-{d:02}")
        };
        Aligned { dates: (0..700).map(day).collect(), stock, market, peers: vec![] }
    }

    #[test]
    fn screen_shows_window_and_events() {
        let d = data();
        let opts = Opts { code: "005930".into(), market: &KR, days: 400, events: vec![d.dates[410].clone()] };
        let at = |i: usize, time: &str| format!("{}T{time}:00", d.dates[i]);
        // 409번째 날 장 마감 뒤의 공시는 410번째 날의 일이다
        let ds = vec![
            disclosure(&at(430, "08:00"), "기업설명회(IR) 개최"),
            disclosure(&at(409, "16:10"), "현금 배당 결정"),
            disclosure(&at(409, "16:00"), "연결재무제표기준영업(잠정)실적(공정공시)"),
        ];
        let input = Input { name: "삼성전자", opts: &opts, data: &d, disclosures: Some(Ok(ds)) };
        let s = render(&input, false).unwrap();
        assert!(s.starts_with("삼성전자 005930  ") && s.contains("400거래일"), "{s}");
        assert!(s.contains("우연으로 보기 어렵습니다"), "{s}");
        let row = s.lines().find(|l| l.contains("(잠정)실적(공정공시) 외 1건")).unwrap();
        assert!(row.contains(&d.dates[410]) && row.contains("p = 0.004"), "{s}");
        assert!(s.contains("공시일 2일 중") && s.contains("5번보다 적습니다"), "{s}");
        assert_eq!(s.matches(&d.dates[410]).count(), 3, "{s}"); // 직접 적은 이슈, 공시, 크게 움직인 날
        assert!(!s.contains('\x1b') && render(&input, true).unwrap().contains('\x1b'));
    }

    #[test]
    fn untimed_disclosure_is_shown_on_the_next_days_jump() {
        let d = data();
        let opts = Opts { code: "005930".into(), market: &KR, days: 400, events: vec![] };
        let show = |list: &[(usize, &str, &str)]| {
            let one = |(i, time, title): &(usize, &str, &str)| disclosure(&format!("{}T{time}:24", d.dates[*i]), title);
            let ds = Some(Ok(list.iter().map(one).collect()));
            let s = render(&Input { name: "", opts: &opts, data: &d, disclosures: ds }, false).unwrap();
            let (events, jumps) = s.split_once("크게 움직인 날").unwrap();
            let row = |part: &str| part.lines().find(|l| l.contains(&d.dates[410])).unwrap_or("").to_string();
            (events.contains(&d.dates[409]), row(jumps))
        };
        let earnings = "연결재무제표기준영업(잠정)실적(공정공시)";
        // 시각을 모르면 그날과 다음 거래일을 검정하고, 다음 날의 움직임에도 적는다
        let (tested_on_day, jump) = show(&[(409, "06:50", earnings), (410, "06:51", "기업설명회(IR) 개최")]);
        assert!(tested_on_day && jump.contains("전날 연결재무제표기준영업"), "{jump}");
        let (_, jump) = show(&[(409, "06:50", "기업설명회(IR) 개최"), (410, "06:51", earnings)]);
        assert!(jump.contains(earnings) && !jump.contains("전날"), "{jump}");
        // 장중에 나온 것을 아는 공시는 다음 날의 일이 아니다
        assert!(!show(&[(409, "10:00", earnings)]).1.contains("실적"));
    }

    #[test]
    fn numbers_on_jumps_pick_the_same_dates() {
        let d = data();
        let opts = Opts { code: "005930".into(), market: &KR, days: 400, events: vec![] };
        let (s, dates) = screen(&Input { name: "", opts: &opts, data: &d, disclosures: None }, false).unwrap();
        assert!(!dates.is_empty());
        for (i, date) in dates.iter().enumerate() {
            let n = i + 1;
            assert!(s.contains(&format!("\n  {n}  {date}")), "{s}");
            assert_eq!(pick(&format!("{n}\n"), &dates), Pick::Dates(vec![date.clone()]));
        }
        let dates = ["2026-01-05".to_string(), "2026-02-03".to_string()];
        let both = vec![dates[1].clone(), dates[0].clone()];
        assert_eq!(pick("2, 1 2.", &dates), Pick::Dates(both));
        for quit in ["\n", "q\n", "Q"] {
            assert_eq!(pick(quit, &dates), Pick::Quit);
        }
        for wrong in ["0", "3", "1 3", "-1", "a", ","] {
            assert_eq!(pick(wrong, &dates), Pick::Unknown, "{wrong}");
        }
        assert!(!prompt(&dates, false).contains("2026") && prompt(&dates, true).contains("2 2026-02-03"));
        assert!(prompt(&dates, false).contains("1~2") && prompt(&dates[..1], false).contains("(1,"));
    }

    #[test]
    fn market_share_of_window() {
        assert_eq!(share_text(0.3, 0.4), "75%");
        assert_eq!(share_text(-0.3, -0.4), "75%");
        assert_eq!(share_text(-0.0001, 0.4), "0%");
        assert_eq!(share_text(-0.1, 0.4), "-25% (시장과 반대로 움직임)");
        assert_eq!(share_text(0.6, 0.4), "150% (시장을 따라간 것보다 덜 움직임)");
    }

    #[test]
    fn explains_what_cannot_be_tested() {
        let d = data();
        let events = vec![d.dates[100].clone(), d.dates[699].clone(), "2030-01-02".to_string()];
        let opts = Opts { code: "005930".into(), market: &KR, days: 400, events };
        let input = Input { name: "", opts: &opts, data: &d, disclosures: Some(Err("시간 초과".into())) };
        let s = render(&input, false).unwrap();
        for part in ["앞선 260거래일", "다음 거래일이 끝나야", "아직 주가 자료가", "공시를 받지 못했습니다: 시간 초과"]
        {
            assert!(s.contains(part), "{part}\n{s}");
        }
        let few = Aligned {
            dates: d.dates[..59].into(),
            stock: d.stock[..59].into(),
            market: d.market[..59].into(),
            peers: vec![],
        };
        assert!(render(&Input { data: &few, disclosures: None, ..input }, false).is_err());
    }
}
