//! `toss-ticker evt detail`: 크게 움직인 날 그 종목에 무슨 일이 있었는지 보는 화면의 옵션과 표

use anyhow::{bail, Result};
use tossinvest_analytics::evt::Aligned;
use tossinvest_analytics::expected::Expected;
use tossinvest_core::date::day_number;
use tossinvest_core::disclosure::{Article, Disclosure};
use tossinvest_core::flow::FlowDay;
use tossinvest_core::symbol::is_kr;
use tossinvest_core::watchlist;

use crate::beta::{Market, KR, US};
use crate::evt::{as_date, signed};
use crate::text::{clip, pad, short};

const MAX_DATES: usize = 10;
/// 초과수익이 평소 하루 흔들림의 이 배수를 넘으면 유난한 날로 본다
const UNUSUAL: f64 = 2.0;
/// 그 뒤 며칠 동안 이어졌는지 볼 거래일 수
const AFTER: usize = 5;
const SHOWN: usize = 5;
const LINE_W: usize = 100;

pub const USAGE: &str = "사용법: toss-ticker evt detail [종목] [날짜]...

  크게 움직인 날 그 종목에 무슨 일이 있었는지 공시·증권사 리포트·뉴스를 모아 보여 줍니다.
  토스 키 없이 됩니다 (야후 파이낸스, 네이버 증권).

  종목을 생략하면 마지막으로 본 toss-ticker evt의 종목, 날짜까지 생략하면 그 화면의 '크게 움직인 날' 모두

  주가       그날 수익률, 비슷하게 움직이는 종목들의 몫을 뺀 초과수익과 그 뒤 5거래일의 초과수익
  주제       공시·리포트·뉴스 제목에 많이 나온 이야기. 그 일 때문에 움직였다는 증거는 아닙니다
  국내       공시, 증권사 리포트, 외국인·기관 수급. 큰 종목의 뉴스는 최근 며칠 치뿐입니다
  미국       뉴스 (큰 종목은 2년 넘게, 그 밖은 몇 달 치)

  예: toss-ticker evt detail 2025-07-28
      toss-ticker evt detail 005930 2025-07-28 2025-07-08";

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub code: Option<String>,
    /// "YYYY-MM-DD". 비어 있으면 마지막으로 본 화면의 날짜
    pub dates: Vec<String>,
}

pub fn market_of(code: &str) -> &'static Market {
    if is_kr(code) {
        &KR
    } else {
        &US
    }
}

/// args는 "evt detail" 뒤의 인자. 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut o = Opts { code: None, dates: Vec::new() };
    for a in args {
        if matches!(a.to_ascii_lowercase().as_str(), "-h" | "--help") {
            return Ok(None);
        }
        if a.starts_with('-') {
            bail!("알 수 없는 옵션: {a}\n\n{USAGE}");
        }
        for c in watchlist::split_codes(a) {
            if let Some(d) = as_date(&c) {
                if !o.dates.contains(&d) {
                    o.dates.push(d);
                }
            } else if c.len() >= 8 && c.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
                bail!("날짜는 2026-04-30처럼 적어 주세요: {c}");
            } else if !watchlist::valid_code(&c) {
                bail!("알 수 없는 종목코드: {c}\n\n{USAGE}");
            } else if o.code.as_ref().is_some_and(|old| *old != c) {
                bail!("종목은 하나만 적어 주세요\n\n{USAGE}");
            } else {
                o.code = Some(c);
            }
        }
    }
    if let Some(m) = o.code.as_ref().map(|c| (c, market_of(c))).filter(|(c, m)| *c == m.base).map(|x| x.1) {
        bail!("{}는 비교 기준인 시장 자체라 초과수익을 계산할 수 없습니다. 다른 종목을 적어 주세요", m.base_name);
    }
    if o.dates.len() > MAX_DATES {
        bail!("날짜는 한 번에 {MAX_DATES}개까지입니다");
    }
    Ok(Some(o))
}

/// 하루치 자료. 받지 못한 것은 이유를 담는다
pub struct Day {
    /// `data.dates`에서 몇 번째 날인지
    pub index: usize,
    /// 국내 종목만
    pub disclosures: Option<Result<Vec<Disclosure>, String>>,
    pub reports: Option<Result<Vec<Article>, String>>,
    pub flow: Option<FlowDay>,
    pub news: Result<Vec<Article>, String>,
}

/// 제목에서 찾을 말과 주제. 앞의 것이 먼저다
const TOPICS: [(&str, &[&str]); 9] = [
    ("실적", &["실적", "영업이익", "매출", "어닝", "review", "preview", "잠정", "가이던스", "분기"]),
    ("수주·계약", &["수주", "공급계약", "계약체결", "계약 체결", "공급 계약"]),
    ("인수·합병·투자", &["인수", "합병", "출자증권", "지분", "분할", "주식교환"]),
    ("배당·자사주", &["배당", "자기주식", "자사주", "주주환원"]),
    ("증자·사채", &["유상증자", "전환사채", "신주인수권"]),
    ("소송·규제·관세", &["소송", "과징금", "벌금", "규제", "반독점", "관세", "제재", "수출 통제", "수출통제"]),
    ("신제품·기술", &["출시", "신제품", "공개", "특허", "승인"]),
    ("목표가·의견", &["목표주가", "목표가", "투자의견", "상향", "하향"]),
    ("사고·노사", &["중대재해", "사고", "리콜", "해킹", "파업", "노조"]),
];

/// 제목들에 나온 주제와 횟수. 많이 나온 순서
fn topics<'a>(titles: impl Iterator<Item = &'a str>) -> Vec<(&'static str, usize)> {
    let mut count = [0; TOPICS.len()];
    for t in titles {
        let t = t.to_lowercase();
        for (n, (_, words)) in count.iter_mut().zip(TOPICS) {
            *n += usize::from(words.iter().any(|w| t.contains(w)));
        }
    }
    let mut v: Vec<_> = TOPICS.iter().map(|t| t.0).zip(count).filter(|t| t.1 > 0).collect();
    v.sort_by_key(|t| std::cmp::Reverse(t.1));
    v
}

/// 그 종목을 직접 다룬 기사를 앞에. 시황 기사와 이름이 나오지 않는 기사는 뒤로 보내고, 제목이 같으면 하나만 남긴다
pub fn rank_news(news: Vec<Article>, name: &str, code: &str) -> Vec<Article> {
    let names: Vec<String> = [name, code].iter().filter(|n| !n.is_empty()).map(|n| n.to_lowercase()).collect();
    let has = |s: &str| names.iter().any(|n| s.to_lowercase().contains(n.as_str()));
    // "[단독] …"과 "단독] …"처럼 기호만 다른 제목도 같은 기사다
    let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let score = |a: &Article| {
        let wrap = ["증시", "s&p 500", "나스닥", "월가", "월스트리트", "코스피", "코스닥"];
        let wrap = wrap.iter().any(|w| a.title.to_lowercase().contains(w));
        2 * i32::from(has(&a.title)) + i32::from(has(&a.body)) - 2 * i32::from(wrap)
    };
    let mut out: Vec<Article> = Vec::new();
    for a in news {
        if !out.iter().any(|b| letters(&b.title) == letters(&a.title)) {
            out.push(a);
        }
    }
    // 점수가 같으면 먼저 나온 기사가 앞이다
    out.sort_by(|a, b| score(b).cmp(&score(a)).then(a.at.cmp(&b.at)));
    out
}

fn weekday(date: &str) -> &'static str {
    let names = ["일", "월", "화", "수", "목", "금", "토"];
    day_number(date).map_or("", |n| names[(n + 4).rem_euclid(7) as usize])
}

/// 1_234_567주 → "+123만주"
fn shares(v: f64) -> String {
    match v.abs() {
        a if a >= 1e4 => format!("{:+.0}만주", v / 1e4),
        _ => format!("{v:+.0}주"),
    }
}

/// 네이버 뉴스 검색에서 그 기간만 보는 주소
fn search_url(name: &str, from: &str, to: &str) -> String {
    let query: String = name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect();
    let dot = |d: &str| d.replace('-', ".");
    format!("https://search.naver.com/search.naver?where=news&query={query}&pd=3&ds={}&de={}", dot(from), dot(to))
}

struct Paint {
    bold: &'static str,
    dim: &'static str,
    rst: &'static str,
}

fn article_lines(list: &[Article], c: &Paint) -> String {
    let mut out = String::new();
    for a in list.iter().take(SHOWN) {
        // "2025-07-28T08:40" → "07-28 08:40"
        let when = a.at.get(5..).unwrap_or("").replace('T', " ");
        let title = format!("{}  {}", pad(&a.source, 14), a.title);
        out += &format!("  {}{when}{}  {}\n", c.dim, c.rst, short(&title, LINE_W));
        if !a.body.is_empty() {
            // 본문은 두 줄까지
            let first = clip(&a.body, LINE_W);
            let rest = a.body[first.len()..].trim_start();
            for line in [first.as_str(), &short(rest, LINE_W)].iter().filter(|l| !l.is_empty()) {
                out += &format!("      {}{line}{}\n", c.dim, c.rst);
            }
        }
    }
    if list.len() > SHOWN {
        out += &format!("  {}외 {}건{}\n", c.dim, list.len() - SHOWN, c.rst);
    }
    out
}

pub struct Input<'a> {
    pub name: &'a str,
    pub code: &'a str,
    pub data: &'a Aligned,
    pub days: Vec<Day>,
}

pub fn render(input: &Input, color: bool) -> String {
    let col = |s: &'static str| if color { s } else { "" };
    let c = Paint { bold: col("\x1b[1m"), dim: col("\x1b[2m"), rst: col("\x1b[0m") };
    let expected = Expected::new(input.data);
    let days: Vec<String> = input.days.iter().map(|d| one(input, &expected, d, &c)).collect();
    format!(
        "{}\n{}제목으로 묶은 주제와 이슈는 움직인 이유의 후보입니다. 같은 날 나온 소식이라도 그 때문에 움직였다는 증거는 아닙니다.{}\n",
        days.join("\n"),
        c.dim,
        c.rst
    )
}

fn one(input: &Input, expected: &Expected, d: &Day, c: &Paint) -> String {
    let Input { name, code, data, .. } = input;
    let market = market_of(code);
    let (i, date) = (d.index, data.dates[d.index].as_str());
    let label = if name.is_empty() || name == code { code.to_string() } else { format!("{name} {code}") };
    let mut out = format!("{}{label}  {date} ({}){}\n", c.bold, weekday(date), c.rst);

    out += &format!("  주가  {} · {} {}", signed(data.stock[i]), market.base_name, signed(data.market[i]));
    match expected.abnormal(i, 1) {
        Some(a) => {
            let verdict = if a.z.abs() >= UNUSUAL {
                "유난히 크게 움직였습니다"
            } else {
                "평소에도 나오는 정도입니다"
            };
            out += &format!(
                " · 초과수익 {}{}{} {}(평소 하루 흔들림의 {:.1}배){}  {verdict}\n",
                c.bold,
                signed(a.total),
                c.rst,
                c.dim,
                a.z.abs(),
                c.rst
            );
            let peers: Vec<&str> =
                expected.compared(i, i + 1).iter().take(SHOWN).map(|p| data.peers[*p].name.as_str()).collect();
            let peers = if peers.is_empty() { market.base_name.to_string() } else { peers.join(", ") };
            out += &format!("  비교  {peers}\n");
            out += &match expected.abnormal(i + 1, AFTER) {
                Some(after) => {
                    let text = if after.z.abs() < UNUSUAL {
                        "그 뒤로 뚜렷한 움직임은 없었습니다"
                    } else if (after.total > 0.0) == (a.total > 0.0) {
                        "같은 방향으로 더 움직였습니다"
                    } else {
                        "반대로 되돌렸습니다"
                    };
                    format!("  이후  {AFTER}거래일 초과수익 {}  {text}\n", signed(after.total))
                }
                None => format!("  이후  {AFTER}거래일이 아직 지나지 않았습니다\n"),
            };
        }
        None => out += "\n  앞선 1년 자료가 모자라 초과수익은 계산할 수 없습니다\n",
    }
    if let Some(f) = &d.flow {
        out += &format!("  수급  외국인 {} · 기관 {}", shares(f.foreigner), shares(f.institution));
        out += &f.individual.map_or(String::new(), |v| format!(" · 개인 {}", shares(v)));
        out.push('\n');
    }

    let empty: &[Article] = &[];
    let reports = d.reports.as_ref().and_then(|r| r.as_deref().ok()).unwrap_or(empty);
    let news = d.news.as_deref().unwrap_or(empty);
    let disclosures = d.disclosures.as_ref().and_then(|r| r.as_deref().ok()).unwrap_or(&[]);
    let titles = disclosures.iter().map(|x| &x.title).chain(reports.iter().chain(news).map(|x| &x.title));
    let found = topics(titles.map(String::as_str));
    if !found.is_empty() {
        let list: Vec<String> = found.iter().take(4).map(|(t, n)| format!("{t} {n}건")).collect();
        out += &format!("  주제  {}{}{}\n", c.bold, list.join(" · "), c.rst);
    }

    let section = |title: &str, note: &str| format!("\n {}{title}{} {}{note}{}\n", c.bold, c.rst, c.dim, c.rst);
    let failed = |e: &str| format!("  받지 못했습니다: {e}\n");
    match &d.disclosures {
        Some(Ok(v)) => {
            out += &section("공시", "(직전 거래일부터 그날까지)");
            if v.is_empty() {
                out += "  없음\n";
            }
            for x in v.iter().take(2 * SHOWN) {
                out += &format!("  {}{}{}  {}\n", c.dim, x.at.get(5..10).unwrap_or(""), c.rst, short(&x.title, LINE_W));
            }
            if v.len() > 2 * SHOWN {
                out += &format!("  {}외 {}건{}\n", c.dim, v.len() - 2 * SHOWN, c.rst);
            }
        }
        Some(Err(e)) => out += &(section("공시", "") + &failed(e)),
        None => {}
    }
    match &d.reports {
        Some(Ok(v)) => {
            out += &section("증권사 리포트", "(그날부터 7일)");
            out += &if v.is_empty() { "  없음\n".to_string() } else { article_lines(v, c) };
        }
        Some(Err(e)) => out += &(section("증권사 리포트", "") + &failed(e)),
        None => {}
    }
    out += &section("뉴스", "(직전 장 마감 뒤부터, 한국 시간)");
    out += &match &d.news {
        Ok(v) if v.is_empty() => {
            "  네이버 증권에 없습니다 (오래된 뉴스는 빠져 있을 때가 많습니다). 아래 주소에서 찾아보세요\n".to_string()
        }
        Ok(v) => article_lines(v, c),
        Err(e) => failed(e),
    };
    let next = data.dates.get(i + 1).map_or(date, String::as_str);
    let query = if name.is_empty() { code } else { name };
    out + &format!("  {}더 찾아보기 {}{}\n", c.dim, search_url(query, date, next), c.rst)
}

/// 날짜를 거래일로. 휴장이면 다음 거래일. 자료가 없는 미래면 오류
pub fn index_of(data: &Aligned, date: &str) -> Result<usize> {
    let i = data.dates.partition_point(|d| d.as_str() < date);
    if i >= data.dates.len() {
        bail!("{date}의 주가 자료가 아직 없습니다 (마지막 자료 {})", data.dates.last().map_or("", String::as_str));
    }
    if i == 0 && data.dates[0] != date {
        bail!("{date}의 주가 자료가 없습니다 (첫 자료 {})", data.dates[0]);
    }
    Ok(i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    fn article(at: &str, title: &str, body: &str) -> Article {
        Article { at: at.into(), source: "가증권".into(), title: title.into(), body: body.into() }
    }

    #[test]
    fn args() {
        let o = parse("2025-07-28").unwrap().unwrap();
        assert_eq!((o.code, o.dates), (None, vec!["2025-07-28".to_string()]));
        let o = parse("nvda 20240205,2024-02-22 2024-02-05").unwrap().unwrap();
        assert_eq!((o.code.as_deref(), o.dates.len()), (Some("NVDA"), 2));
        let o = parse("005930").unwrap().unwrap();
        assert!(o.code.as_deref() == Some("005930") && o.dates.is_empty());
        assert!(parse("").unwrap().is_some() && parse("--help").unwrap().is_none());
        for bad in ["NVDA AMD", "2025-02-30", "20251399", "-x", "SPY 2025-07-28"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn counts_topics_once_per_title() {
        let t = topics(["2분기 실적 Review", "단일판매ㆍ공급계약체결", "실적 발표, 목표가 상향", "날씨"].into_iter());
        assert_eq!(t, [("실적", 2), ("수주·계약", 1), ("목표가·의견", 1)]);
    }

    #[test]
    fn news_about_the_stock_comes_first() {
        let v = vec![
            article("2024-02-06T05:00", "미국 증시 하락 마감", "엔비디아는 올랐다"),
            article("2024-02-05T23:00", "금리 전망", ""),
            article("2024-02-05T22:00", "골드만, 엔비디아 목표가 상향", ""),
            article("2024-02-05T21:00", "[골드만], 엔비디아 목표가 상향", ""),
        ];
        let got = rank_news(v, "엔비디아", "NVDA");
        let titles: Vec<&str> = got.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["골드만, 엔비디아 목표가 상향", "금리 전망", "미국 증시 하락 마감"]);
    }

    #[test]
    fn screen() {
        let wave = |i: usize, k: usize| if (i * k + i / 3).is_multiple_of(2) { 0.006 } else { -0.006 };
        let market: Vec<f64> = (0..300).map(|i| wave(i, 7)).collect();
        let mut stock: Vec<f64> = (0..300).map(|i| market[i] + wave(i, 4) * 0.5).collect();
        stock[280] += 0.08;
        let date = |i: i64| tossinvest_core::date::ymd((day_number("2024-10-21").unwrap() + i) * 86_400);
        let data = Aligned { dates: (0..300).map(date).collect(), stock, market, peers: vec![] };
        let day = |index, news| Day {
            index,
            disclosures: Some(Ok(vec![Disclosure {
                at: date(280), title: "단일판매ㆍ공급계약체결".into()
            }])),
            reports: Some(Ok(vec![article("2025-07-29", "대형 수주", "22.8조원 계약")])),
            flow: Some(FlowDay { foreigner: 9_848_180.0, institution: -900.0, ..Default::default() }),
            news,
        };
        let days = vec![day(280, Ok(vec![])), day(299, Err("시간 초과".into()))];
        let s = render(&Input { name: "삼성전자", code: "005930", data: &data, days }, false);
        for part in [
            "삼성전자 005930  2025-07-28 (월)",
            "유난히 크게 움직였습니다",
            "외국인 +985만주 · 기관 -900주",
            "주제  수주·계약 2건",
            "22.8조원 계약",
            "네이버 증권에 없습니다",
            "받지 못했습니다: 시간 초과",
            "query=%EC%82%BC%EC%84%B1%EC%A0%84%EC%9E%90&pd=3&ds=2025.07.28&de=2025.07.29",
            "5거래일이 아직 지나지 않았습니다",
        ] {
            assert!(s.contains(part), "{part}\n{s}");
        }
        assert_eq!(index_of(&data, "2025-07-28").unwrap(), 280);
        assert!(index_of(&data, "2030-01-01").is_err() && index_of(&data, "2020-01-01").is_err());
    }
}
