//! `toss-ticker map`: 시장 지도(트리맵)의 옵션과 그리기
//!
//! 칸의 넓이는 시가총액, 색은 등락률(오르면 빨강, 내리면 파랑)이다. macOS 기본 터미널도 그릴 수 있게 256색만 쓴다.

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::treemap::{layout, Rect};
use tossinvest_core::symbol::with_commas;
use tossinvest_core::watchlist::{Market, MAX_TOP};

use crate::text::{clip, pad, rpad, short, vis_w};

const DEFAULT_TOP: usize = 50;
const MIN_TOP: usize = 5;
/// 글자 칸의 세로÷가로 비
const CELL: f64 = 2.0;

pub const USAGE: &str = "\
사용법: toss-ticker map [kr|us] [--top N] [--once]

  시가총액이 클수록 칸을 크게, 오르면 빨강, 내리면 파랑으로 칠한 시장 지도입니다.
  오늘 시장이 어디서 움직이는지 한눈에 보여 주고, 끌 때까지(Ctrl-C) 실시간으로 바뀝니다.

  kr         국내 (기본, 코스피·코스닥 합산. 우선주·ETF 제외)
  us         미국 (해외 기업 제외)
  --top N    시가총액 상위 N종목 (5~100, 기본 50)
  --once     한 번만 그리고 끝냄

  현재가는 토스에서 1초마다 다시 받습니다. 웹소켓 구독 한도(100건)는 쓰지 않으므로 watch와 함께 켜 두어도 됩니다.
  토스 키가 없거나 토스 조회가 안 되면 네이버 증권에서 10초마다 받습니다.
  종목 순위와 칸 크기는 네이버 증권의 시가총액 기준이고 10분마다 다시 정합니다.

  NO_COLOR 환경변수나 파이프 출력이면 지도 대신 표를 한 번 출력합니다.

  예: toss-ticker map kr
      toss-ticker map us --top 30";

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub market: Market,
    pub top: usize,
    pub once: bool,
}

pub fn is_cmd(cmd: &str) -> bool {
    matches!(cmd, "map" | "--map")
}

/// args[0]은 "map". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut market = None;
    let mut o = Opts { market: Market::Kr, top: DEFAULT_TOP, once: false };
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let m = match a.to_ascii_lowercase().as_str() {
            "-h" | "--help" => return Ok(None),
            "kr" | "--kr" => Market::Kr,
            "us" | "--us" => Market::Us,
            "--once" => {
                o.once = true;
                continue;
            }
            "--top" | "-n" => {
                let v = it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"))?;
                let n = v.trim_end_matches('개').parse().ok().filter(|n| (MIN_TOP..=MAX_TOP).contains(n));
                o.top = n.ok_or_else(|| anyhow!("--top은 {MIN_TOP}~{MAX_TOP}종목입니다: {v}\n\n{USAGE}"))?;
                continue;
            }
            _ => bail!("알 수 없는 옵션: {a}\n\n{USAGE}"),
        };
        if market.is_some_and(|x| x != m) {
            bail!("kr과 us 중 하나만 적으세요. 둘 다 보려면 창을 두 개 띄우세요\n\n{USAGE}");
        }
        market = Some(m);
    }
    o.market = market.unwrap_or_default();
    Ok(Some(o))
}

/// 지도의 종목 하나
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tile {
    pub code: String,
    pub name: String,
    pub cap: f64,
    pub price: Option<f64>,
    /// 전일 대비 등락률(%)
    pub pct: Option<f64>,
}

pub fn title(m: Market, n: usize) -> String {
    let m = if m == Market::Kr { "국내" } else { "미국" };
    format!("{m} 시장 지도 · 상위 {n}종목")
}

const RST: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
/// 등락률 크기 0~1, 1~2, 2~3, 3% 이상의 256색 번호. 흰 글자가 읽히는 어두운 색만 쓴다
const UP: [u8; 4] = [52, 88, 124, 160];
const DOWN: [u8; 4] = [17, 19, 26, 27];
const FLAT: u8 = 240;

/// 화면에 적는 소수 둘째 자리까지로 본 등락률. 0.00%로 보이는 종목은 보합이다
fn shown(pct: f64) -> f64 {
    (pct * 100.0).round() / 100.0
}

fn bg(pct: Option<f64>) -> u8 {
    let Some(p) = pct.map(shown).filter(|p| *p != 0.0) else { return FLAT };
    let step = (p.abs() as usize).min(3);
    if p > 0.0 {
        UP[step]
    } else {
        DOWN[step]
    }
}

/// 폭 `w`에 들어가는 가장 자세한 등락률. 들어가지 않으면 None (잘린 숫자는 다른 값으로 읽힌다)
fn pct_text(pct: Option<f64>, w: usize) -> Option<String> {
    let p = shown(pct?) + 0.0; // -0.0 방지
    let sign = if p == 0.0 { "" } else { "+" };
    let fmt = |d: usize| if p < 0.0 { format!("{p:.d$}") } else { format!("{sign}{p:.d$}") };
    [format!("{}%", fmt(2)), format!("{}%", fmt(1)), fmt(1)].into_iter().find(|s| s.len() <= w)
}

fn price_text(price: f64, m: Market) -> String {
    let s = if m == Market::Kr { format!("{price:.0}") } else { format!("{price:.2}") };
    with_commas(&s).unwrap_or(s)
}

/// 칸 안에 적을 줄들 (폭 `w`, 최대 `h`줄)
fn label(t: &Tile, m: Market, w: usize, h: usize) -> Vec<String> {
    let main = if m == Market::Us { &t.code } else { &t.name };
    let pct = pct_text(t.pct, w);
    if h == 1 {
        if let Some(p) = pct_text(t.pct, w.saturating_sub(vis_w(main) + 1)) {
            return vec![format!("{main} {p}")];
        }
    }
    let mut out = Vec::new();
    if vis_w(main) <= w {
        out.push(main.clone());
    } else if h >= 3 && w >= 4 {
        // 좁고 긴 칸은 이름을 두 줄로
        // 두 줄에 다 들어가면 "기업은/행"이 아니라 "기업/은행"처럼 길이가 비슷하게 나눈다
        let head = (vis_w(main).div_ceil(2)..=w)
            .map(|n| clip(main, n))
            .find(|head| vis_w(main[head.len()..].trim_start()) <= w)
            .unwrap_or_else(|| clip(main, w));
        out.push(head.clone());
        out.push(short(main[head.len()..].trim_start(), w));
    } else if w >= 4 {
        out.push(short(main, w));
    }
    if m == Market::Us && h >= 5 && vis_w(&t.name) <= w {
        out.push(t.name.clone());
    }
    out.extend(pct.filter(|_| out.len() < h));
    if let Some(p) = t.price.map(|p| price_text(p, m)).filter(|p| h >= 5 && out.len() < h && p.len() <= w) {
        out.push(p);
    }
    out
}

/// 칸 하나의 화면 줄들. 오른쪽과 아래 끝에는 글자를 뒤집어(ESC[7m) 배경색 실선을 그어 이웃 칸과 나눈다
fn tile_rows(t: &Tile, m: Market, r: Rect) -> Vec<String> {
    let (w, h) = (r.w(), r.h());
    let color = bg(t.pct);
    let gap = format!("\x1b[0;7;38;5;{color}m");
    let fill = format!("\x1b[0;1;38;5;231;48;5;{color}m");
    let edge = if w > 1 { "▕" } else { "" };
    let iw = w - vis_w(edge);
    let lines = label(t, m, iw, if h > 2 { h - 1 } else { h });
    let room = if h > 2 { h - 1 } else { h };
    let top = (room - lines.len().min(room)) / 2;
    (0..h)
        .map(|y| {
            let text = y.checked_sub(top).and_then(|i| lines.get(i)).map_or("", String::as_str);
            let left = (iw - vis_w(text)) / 2;
            let right = iw - vis_w(text) - left;
            // 아래 실선은 한 줄짜리 칸에는 넣지 않는다 (글자 자리가 없음)
            if y + 1 == h && h > 1 {
                format!("{gap}{}{fill}{text}{gap}{}{edge}{RST}", "▁".repeat(left), "▁".repeat(right))
            } else {
                format!("{fill}{}{text}{}{gap}{edge}{RST}", " ".repeat(left), " ".repeat(right))
            }
        })
        .collect()
}

/// 상승·하락 종목 수와 시가총액으로 가중한 평균 등락률
fn summary(tiles: &[Tile], color: bool) -> String {
    let (red, blue, rst) = if color { ("\x1b[31m", "\x1b[34m", RST) } else { ("", "", "") };
    let pcts: Vec<(f64, f64)> = tiles.iter().filter_map(|t| Some((t.cap, shown(t.pct?)))).collect();
    let count = |f: fn(f64) -> bool| pcts.iter().filter(|x| f(x.1)).count();
    let mut s = format!(
        "{red}상승 {}{rst} · {blue}하락 {}{rst} · 보합 {}",
        count(|p| p > 0.0),
        count(|p| p < 0.0),
        count(|p| p == 0.0)
    );
    // 어제 시가총액으로 가중해야 합계의 등락률과 같다
    let before: f64 = pcts.iter().map(|(c, p)| c / (1.0 + p / 100.0)).sum();
    let now: f64 = pcts.iter().map(|x| x.0).sum();
    if before > 0.0 {
        let p = shown((now / before - 1.0) * 100.0) + 0.0;
        let col = if p > 0.0 {
            red
        } else if p < 0.0 {
            blue
        } else {
            ""
        };
        s += &format!(" · 시총 가중 평균 {col}{}{rst}", pct_text(Some(p), usize::MAX).unwrap_or_default());
    }
    s
}

fn legend() -> String {
    let sw = |c: u8, s: &str| format!("\x1b[38;5;231;48;5;{c}m {s} {RST}");
    let down = [(27, "-3%↓"), (26, "-2"), (19, "-1"), (17, "-0")];
    let up = [(52, "+0"), (88, "+1"), (124, "+2"), (160, "+3%↑")];
    let row = |v: &[(u8, &str)]| v.iter().map(|(c, s)| sw(*c, s)).collect::<String>();
    format!("{}{}{}", row(&down), sw(FLAT, "0"), row(&up))
}

/// 지도 한 화면 (`cols`×`rows` 이내). `status`는 제목 옆의 시세 상태.
/// `tiles`는 시가총액이 큰 순서
pub fn render(title: &str, status: &str, tiles: &[Tile], m: Market, (cols, rows): (usize, usize)) -> String {
    let w = cols.saturating_sub(1).max(1); // 마지막 칸까지 쓰면 줄바꿈하는 터미널이 있다
    let h = rows.saturating_sub(3).max(1);
    let caps: Vec<f64> = tiles.iter().map(|t| t.cap).collect();
    let rects = layout(&caps, w, h, CELL);
    let mut lines: Vec<Vec<(usize, String)>> = vec![Vec::new(); h];
    let mut hidden = 0;
    for (t, r) in tiles.iter().zip(&rects) {
        if r.is_empty() {
            hidden += 1;
            continue;
        }
        for (y, s) in (r.y0..).zip(tile_rows(t, m, *r)) {
            lines[y].push((r.x0, s));
        }
    }
    let mut out = format!("{BOLD}{title}{RST}  {DIM}{status}{RST}\n{}", summary(tiles, true));
    if hidden > 0 {
        out += &format!(" {DIM}· 칸이 너무 작아 안 보이는 {hidden}종목 (창을 키우면 보임){RST}");
    }
    out.push('\n');
    for mut l in lines {
        l.sort_by_key(|x| x.0);
        out.extend(l.into_iter().map(|x| x.1));
        out.push('\n');
    }
    out + &legend() + "\n"
}

/// 색을 쓸 수 없을 때의 표
pub fn table(title: &str, status: &str, tiles: &[Tile], m: Market) -> String {
    let name_w = tiles.iter().map(|t| vis_w(&t.name)).max().unwrap_or(0).max(4);
    let mut out = format!("{title}  {status}\n{}\n\n", summary(tiles, false));
    out += &format!(
        "{} {} {} {} {}\n",
        rpad("순위", 4),
        pad("코드", 6),
        pad("종목", name_w),
        rpad("현재가", 12),
        rpad("등락률", 8)
    );
    for (i, t) in tiles.iter().enumerate() {
        let price = t.price.map_or("-".into(), |p| price_text(p, m));
        let pct = pct_text(t.pct, usize::MAX).unwrap_or("-".into());
        out += &format!(
            "{:>4} {} {} {} {}\n",
            i + 1,
            pad(&t.code, 6),
            pad(&t.name, name_w),
            rpad(&price, 12),
            rpad(&pct, 8)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> Vec<String> {
        s.split(' ').map(String::from).collect()
    }

    fn tile(name: &str, cap: f64, pct: f64) -> Tile {
        Tile { code: "005930".into(), name: name.into(), cap, price: Some(183_900.0), pct: Some(pct) }
    }

    fn plain(s: &str) -> String {
        s.split('\x1b')
            .enumerate()
            .map(|(i, p)| if i == 0 { p } else { p.split_once('m').map_or("", |x| x.1) })
            .collect()
    }

    #[test]
    fn parses_market_and_options() {
        let get = |s: &str| parse_args(&a(s)).unwrap().unwrap();
        assert_eq!(get("map"), Opts { market: Market::Kr, top: 50, once: false });
        assert_eq!(get("map us --top 30 --once"), Opts { market: Market::Us, top: 30, once: true });
        assert_eq!(get("map --us").market, Market::Us);
        assert_eq!(parse_args(&a("map --help")).unwrap(), None);
        for bad in ["map us kr", "map --top", "map --top 4", "map --top 101", "map 005930"] {
            assert!(parse_args(&a(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn color_follows_the_shown_change() {
        assert_eq!((bg(Some(0.5)), bg(Some(1.0)), bg(Some(29.9))), (52, 88, 160));
        assert_eq!((bg(Some(-0.5)), bg(Some(-2.99)), bg(Some(-3.0))), (17, 26, 27));
        // 0.00%로 적히는 등락은 보합색
        assert_eq!((bg(Some(0.004)), bg(Some(-0.004)), bg(None)), (FLAT, FLAT, FLAT));
    }

    #[test]
    fn change_is_never_cut_into_another_number() {
        assert_eq!(pct_text(Some(12.34), 7).unwrap(), "+12.34%");
        assert_eq!(pct_text(Some(12.34), 6).unwrap(), "+12.3%");
        assert_eq!(pct_text(Some(-12.34), 5).unwrap(), "-12.3");
        assert_eq!(pct_text(Some(12.34), 4), None);
        assert_eq!(pct_text(Some(-0.001), 9).unwrap(), "0.00%");
    }

    #[test]
    fn label_wraps_long_names_and_fits() {
        let t = tile("삼성바이오로직스", 1.0, 1.5);
        assert_eq!(label(&t, Market::Kr, 9, 4), ["삼성바이", "오로직스", "+1.50%"]);
        assert_eq!(label(&tile("기업은행", 1.0, 1.5), Market::Kr, 7, 3), ["기업", "은행", "+1.50%"]);
        assert_eq!(label(&t, Market::Kr, 9, 2), ["삼성바이…", "+1.50%"]);
        assert_eq!(label(&tile("기아", 1.0, 1.5), Market::Kr, 11, 1), ["기아 +1.50%"]);
        assert_eq!(label(&t, Market::Kr, 20, 6), ["삼성바이오로직스", "+1.50%", "183,900"]);
        for w in 1..24 {
            for h in 1..8 {
                for m in [Market::Kr, Market::Us] {
                    let l = label(&t, m, w, h);
                    assert!(l.len() <= h && l.iter().all(|s| vis_w(s) <= w), "{w}x{h} {l:?}");
                }
            }
        }
    }

    #[test]
    fn every_line_fits_the_terminal() {
        let tiles: Vec<Tile> =
            (1..=100).map(|i| tile("한화에어로스페이스", 1000.0 / f64::from(i), f64::from(i) - 50.0)).collect();
        for size in [(120, 40), (80, 24), (200, 60), (30, 10)] {
            let s = render("제목", "상태", &tiles, Market::Kr, size);
            let lines: Vec<&str> = s.lines().collect();
            assert_eq!(lines.len(), size.1);
            assert!(lines[2..lines.len() - 1].iter().all(|l| vis_w(l) == size.0 - 1), "{size:?}");
        }
        assert!(plain(&render("제목", "", &tiles, Market::Kr, (30, 10))).contains("안 보이는"));
    }

    #[test]
    fn summary_weights_by_previous_cap() {
        // 어제 100 → 오늘 110, 어제 100 → 오늘 90: 합계는 그대로
        let s = summary(&[tile("a", 110.0, 10.0), tile("b", 90.0, -10.0)], false);
        assert_eq!(s, "상승 1 · 하락 1 · 보합 0 · 시총 가중 평균 0.00%");
    }

    #[test]
    fn table_works_without_color() {
        let s = table("제목", "상태", &[tile("삼성전자", 1.0, -1.7)], Market::Kr);
        assert!(!s.contains('\x1b') && s.contains("183,900") && s.contains("-1.70%"), "{s}");
    }
}
