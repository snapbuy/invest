//! `toss-ticker map`: 시장 지도(트리맵)의 옵션과 그리기
//!
//! 칸의 넓이는 시가총액, 색은 등락률(오르면 빨강, 내리면 파랑)이다. macOS 기본 터미널도 그릴 수 있게 256색만 쓴다.

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::treemap::layout;
use tossinvest_core::symbol::with_commas;
use tossinvest_core::watchlist::{Market, MAX_TOP};

use crate::text::{clip, pad, rpad, short, vis_w};

const DEFAULT_TOP: usize = 30;
const MIN_TOP: usize = 5;
/// 숫자 없이 `--picks`만 쓰거나 미국 지도일 때의 추천 종목 수. 국내 지도는 `--picks`를 써야 나온다
const DEFAULT_PICKS: usize = 10;
const MAX_PICKS: usize = 30;
/// 추천 종목 칸의 최소 폭 ("의견 4.33/5"와 실선이 들어가는 폭)
const PICK_W: usize = 13;
/// 글자 칸의 세로÷가로 비
const CELL: f64 = 2.0;

pub const USAGE: &str = "\
사용법: toss-ticker map [kr|us] [--top N] [--picks [N]] [--once]

  시가총액이 클수록 칸을 크게, 오르면 빨강, 내리면 파랑으로 칠한 시장 지도입니다.
  오늘 시장이 어디서 움직이는지 한눈에 보여 주고, 끌 때까지(Ctrl-C) 실시간으로 바뀝니다.

  kr         국내 (기본, 코스피·코스닥 합산. 우선주·ETF 제외)
  us         미국 (해외 기업 제외)
  --top N    시가총액 상위 N종목 (5~100, 기본 30)
  --picks N  지도 아래에 증권사 추천 N종목을 더함 (0~30, 숫자를 생략하면 10, 0이면 끔)
             쓰지 않으면 국내는 0, 미국은 10
  --once     한 번만 그리고 끝냄

  증권사 추천은 watch pick과 같은 기준이고(추천 순, 관심종목은 바꾸지 않음) 1시간마다 다시 받습니다.
  시가총액이 작은 종목도 읽히게 같은 크기로 그립니다. 지도 안의 추천 종목에는 ★가 붙습니다.
  여력은 현재가에서 평균 목표가까지 남은 폭입니다.

  현재가는 토스에서 1초마다 다시 받습니다. 웹소켓 구독 한도(100건)는 쓰지 않으므로 watch와 함께 켜 두어도 됩니다.
  토스 키가 없거나 토스 조회가 안 되면 네이버 증권에서 10초마다 받습니다.
  종목 순위와 칸 크기는 네이버 증권의 시가총액 기준이고 10분마다 다시 정합니다.

  NO_COLOR 환경변수나 파이프 출력이면 지도 대신 표를 한 번 출력합니다.

  예: toss-ticker map kr
      toss-ticker map kr --picks
      toss-ticker map us --top 50";

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub market: Market,
    pub top: usize,
    pub picks: usize,
    pub once: bool,
}

pub fn is_cmd(cmd: &str) -> bool {
    matches!(cmd, "map" | "--map")
}

/// args[0]은 "map". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut market = None;
    let mut o = Opts { market: Market::Kr, top: DEFAULT_TOP, picks: 0, once: false };
    let mut picks = None;
    let mut it = args.iter().skip(1).peekable();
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
            "--picks" => {
                // 숫자로 시작하지 않으면 다음 옵션이다 (map --picks us)
                picks = Some(match it.next_if(|v| v.starts_with(|c: char| c.is_ascii_digit())) {
                    None => DEFAULT_PICKS,
                    Some(v) => {
                        let n = v.trim_end_matches('개').parse().ok().filter(|n| *n <= MAX_PICKS);
                        n.ok_or_else(|| anyhow!("--picks는 0~{MAX_PICKS}종목입니다: {v}\n\n{USAGE}"))?
                    }
                });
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
    o.picks = picks.unwrap_or(if o.market == Market::Kr { 0 } else { DEFAULT_PICKS });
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
    /// 증권사 추천 종목이면 이름 앞에 ★
    pub pick: bool,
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
    let name = if m == Market::Us { &t.code } else { &t.name };
    let main = &format!("{}{name}", if t.pick { "★" } else { "" });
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
fn tile_rows(pct: Option<f64>, (w, h): (usize, usize), label: impl Fn(usize, usize) -> Vec<String>) -> Vec<String> {
    let color = bg(pct);
    let gap = format!("\x1b[0;7;38;5;{color}m");
    let fill = format!("\x1b[0;1;38;5;231;48;5;{color}m");
    let edge = if w > 1 { "▕" } else { "" };
    let iw = w - vis_w(edge);
    let room = if h > 2 { h - 1 } else { h };
    let lines = label(iw, room);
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

/// 증권사 추천 종목 하나. 시가총액과 상관없이 같은 크기의 칸으로 그린다
#[derive(Clone, Debug, PartialEq)]
pub struct PickTile {
    pub tile: Tile,
    /// "매수 3곳", "의견 4.33/5"
    pub basis: String,
    /// 목표가까지 남은 비율(%)
    pub upside: Option<f64>,
}

/// 지도 아래 추천 종목 줄. `note`는 추천 기준이나 조회 상태
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickBar {
    pub note: String,
    pub tiles: Vec<PickTile>,
}

fn pick_label(p: &PickTile, m: Market, w: usize, h: usize) -> Vec<String> {
    let name = if m == Market::Us { &p.tile.code } else { &p.tile.name };
    let upside = p.upside.map(|u| format!("여력 {u:+.0}%"));
    // 자리가 모자라면 추천 근거부터 뺀다
    let basis = (h >= 4).then(|| p.basis.clone());
    let rest = [pct_text(p.tile.pct, w), upside, basis].into_iter().flatten().filter(|s| vis_w(s) <= w);
    std::iter::once(short(name, w)).chain(rest).take(h).collect()
}

/// 추천 종목 줄 (제목 한 줄 + 칸들). `room`줄 안에 다 들어가지 않으면 추천 순서로 앞의 것만 그린다
fn pick_rows(bar: &PickBar, m: Market, w: usize, room: usize) -> Vec<String> {
    let th = if room >= 13 { 5 } else { 4 };
    let n = bar.tiles.len();
    let most = (w / PICK_W).max(1);
    let lines = n.div_ceil(most).min(room.saturating_sub(1) / th);
    let per = if lines == 0 { 0 } else { n.div_ceil(lines).min(most) };
    let left_out = n.saturating_sub(per * lines);
    let mut head = format!("{BOLD}★ 증권사 추천{RST} {DIM}{}", bar.note);
    if left_out > 0 {
        head += &format!(" · 자리가 모자라 {left_out}종목 생략");
    }
    let mut out = vec![head + RST];
    for row in bar.tiles.chunks(per.max(1)).take(lines) {
        let mut text = vec![String::new(); th];
        for (i, p) in row.iter().enumerate() {
            let size = (w * (i + 1) / per - w * i / per, th);
            for (line, s) in text.iter_mut().zip(tile_rows(p.tile.pct, size, |w, h| pick_label(p, m, w, h))) {
                *line += &s;
            }
        }
        out.extend(text);
    }
    out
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
/// `tiles`는 시가총액이 큰 순서, `picks`는 추천 순서 (None이면 추천 줄을 그리지 않음)
pub fn render(
    title: &str,
    status: &str,
    tiles: &[Tile],
    picks: Option<&PickBar>,
    m: Market,
    (cols, rows): (usize, usize),
) -> String {
    let w = cols.saturating_sub(1).max(1); // 마지막 칸까지 쓰면 줄바꿈하는 터미널이 있다
    let body = rows.saturating_sub(3).max(1);
    // 추천 줄은 화면의 절반을 넘지 않게
    let bar = picks.filter(|_| body > 4).map(|p| pick_rows(p, m, w, body / 2)).unwrap_or_default();
    let h = body - bar.len();
    let caps: Vec<f64> = tiles.iter().map(|t| t.cap).collect();
    let rects = layout(&caps, w, h, CELL);
    let mut lines: Vec<Vec<(usize, String)>> = vec![Vec::new(); h];
    let mut hidden = 0;
    for (t, r) in tiles.iter().zip(&rects) {
        if r.is_empty() {
            hidden += 1;
            continue;
        }
        for (y, s) in (r.y0..).zip(tile_rows(t.pct, (r.w(), r.h()), |w, h| label(t, m, w, h))) {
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
    for l in bar {
        out += &l;
        out.push('\n');
    }
    out + &legend() + "\n"
}

/// 색을 쓸 수 없을 때의 표
pub fn table(title: &str, status: &str, tiles: &[Tile], m: Market) -> String {
    let name_w = tiles.iter().map(|t| vis_w(&t.name) + usize::from(t.pick)).max().unwrap_or(0).max(4);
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
            pad(&format!("{}{}", if t.pick { "★" } else { "" }, t.name), name_w),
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
        Tile { code: "005930".into(), name: name.into(), cap, price: Some(183_900.0), pct: Some(pct), pick: false }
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
        assert_eq!(get("map"), Opts { market: Market::Kr, top: 30, picks: 0, once: false });
        assert_eq!((get("map kr").picks, get("map us").picks), (0, 10));
        assert_eq!((get("map kr --picks").picks, get("map kr --picks 20").picks), (10, 20));
        assert_eq!(get("map --picks us --once"), Opts { market: Market::Us, top: 30, picks: 10, once: true });
        assert_eq!(get("map us --top 50 --picks 0 --once"), Opts { market: Market::Us, top: 50, picks: 0, once: true });
        assert_eq!(get("map --us").market, Market::Us);
        assert_eq!(parse_args(&a("map --help")).unwrap(), None);
        for bad in ["map us kr", "map --top", "map --top 4", "map --top 101", "map 005930", "map --picks 31"] {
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
            let s = render("제목", "상태", &tiles, None, Market::Kr, size);
            let lines: Vec<&str> = s.lines().collect();
            assert_eq!(lines.len(), size.1);
            assert!(lines[2..lines.len() - 1].iter().all(|l| vis_w(l) == size.0 - 1), "{size:?}");
        }
        assert!(plain(&render("제목", "", &tiles, None, Market::Kr, (30, 10))).contains("안 보이는"));
    }

    #[test]
    fn picks_get_equal_tiles_below_the_map() {
        let tiles: Vec<Tile> = (1..=30).map(|i| tile("삼성전자", 100.0 / f64::from(i), 1.0)).collect();
        let pick = |i: usize| PickTile {
            tile: tile(&format!("추천{i}호"), 0.0, 1.0),
            basis: "매수 3곳".into(),
            upside: Some(42.4),
        };
        for n in [0, 1, 7, 10, 30] {
            let bar = PickBar { note: "기준".into(), tiles: (1..=n).map(pick).collect() };
            for size in [(140, 42), (120, 40), (80, 24), (60, 14), (30, 10), (20, 5)] {
                let s = render("제목", "상태", &tiles, Some(&bar), Market::Kr, size);
                assert_eq!(s.lines().count(), size.1, "{n} {size:?}");
                let shown = (1..=n).filter(|i| s.contains(&format!("추천{i}호"))).count();
                if shown < n && size.1 > 7 {
                    assert!(s.contains(&format!("모자라 {}종목 생략", n - shown)), "{n} {size:?} {shown}");
                }
                if size.0 >= 80 && n <= 10 {
                    assert_eq!(shown, n, "{size:?}");
                }
            }
        }
        let l = pick_label(&pick(1), Market::Kr, 12, 4);
        assert_eq!(l, ["추천1호", "+1.00%", "여력 +42%", "매수 3곳"]);
        assert_eq!(pick_label(&pick(1), Market::Kr, 12, 3).len(), 3);
    }

    #[test]
    fn recommended_stock_is_marked_in_the_map() {
        let t = Tile { pick: true, ..tile("기아", 1.0, 1.5) };
        assert_eq!(label(&t, Market::Kr, 11, 2), ["★기아", "+1.50%"]);
        assert!(table("제목", "", &[t], Market::Kr).contains("★기아"));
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
