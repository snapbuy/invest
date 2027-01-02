//! `toss-ticker sc`: 시가총액 상위 종목의 ROE(가로)·PBR(세로, 로그) 산점도의 옵션과 그리기
//!
//! 기호 키, 고른 종목의 원과 궤적 모양은 `sml`과 같다.

use std::collections::HashMap;

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::scatter::Fit;
use tossinvest_core::finance::{PastValue, PerShare};
use tossinvest_core::symbol::fmt_price;
use tossinvest_core::watchlist::{Market, MAX_TOP};

use crate::book_box::{BLUE, BOLD, DIM, RED, RST};
use crate::sml::render::{arrow, line_cells, line_char, marker, solid_links, RING, SEL_TRAIL};
use crate::text::{clip_ansi, pad, rpad, short};

const DEFAULT_TOP: usize = 30;
const MIN_TOP: usize = 5;
/// 키로 고를 수 있는 기호(1~9, M을 뺀 A~Z)의 수. 종목이 더 많으면 Tab으로 기호를 다음 종목들에 옮긴다
pub const PAGE: usize = 34;
/// ROE가 이보다 큰 종목은 그리지 않고 선 계산에서도 뺀다. 자사주를 많이 사 순자산이 거의 남지 않은 회사들이다
const MAX_ROE: f64 = 100.0;

pub const USAGE: &str = "\
사용법: toss-ticker sc [kr|us] [-개수 | -watch] [--once]

  시가총액 상위 종목이나 관심종목의 ROE(가로)와 PBR(세로)을 실시간으로 그린 산점도입니다.
  돈을 잘 버는 회사일수록(ROE) 순자산보다 비싸게 거래되는데(PBR), 그 평균적인 관계를 선으로 긋습니다.
  선보다 위(빨강)면 버는 힘에 비해 비싸게, 아래(파랑)면 싸게 거래되는 편입니다.

  kr         국내 (기본, 코스피·코스닥 합산. 우선주·ETF 제외)
  us         미국 (해외 기업 제외)
  -30        시가총액 상위 30종목 (5~100, 기본 30. --top 30, -n 30도 같음)
  -watch     순위 대신 관심종목 (watch kr, watch us의 목록. --watch도 같음)
  --once     한 번만 그리고 끝냄

  종목 고르기: 종목 앞 기호(1~9, A~Z)를 누르면 그 종목의 지난 결산 궤적(3~4년)이 그래프에,
  실시간 호가가 오른쪽에 나옵니다. 같은 기호를 다시 누르거나 Esc를 누르면 해제됩니다.
  종목이 34개를 넘으면 기호 없이 점(•)으로 나오는 종목이 있습니다. Tab을 누르면 기호와 표가 다음 종목들로 넘어갑니다.
  호가는 토스 키가 있고 창 너비가 176칸 이상일 때 나옵니다.

  현재가는 토스에서 1초마다, 토스 키가 없거나 조회가 안 되면 네이버 증권에서 10초마다 받습니다.
  주가가 움직이면 PBR과 점, 선이 함께 바뀝니다. ROE는 실적이 새로 나올 때만 바뀝니다.

  계산:
    ROE = 최근 4분기 주당순이익(EPS) ÷ 주당순자산(BPS), PBR = 현재가 ÷ BPS
    선 = ln(PBR)을 ROE로 설명한 회귀선. 적자, 자본잠식, ROE 100% 초과 종목은 그래프와 선에서 뺍니다.
    ETF와 달러로 결산하지 않는 해외 기업(TSM 등)은 자료가 없어 표에만 나옵니다.
    선 대비 = 지금 PBR ÷ 같은 ROE에서 선이 가리키는 PBR (2.0배면 선의 두 배)
  업종과 성장 전망에 따라 PBR이 크게 달라서, 선 아래라고 저평가된 종목은 아닙니다.

  예: toss-ticker sc kr
      toss-ticker sc us -50
      toss-ticker sc us -watch";

#[derive(Debug, PartialEq)]
pub struct Opts {
    pub market: Market,
    pub top: usize,
    /// 순위 대신 관심종목
    pub watch: bool,
    pub once: bool,
}

/// args[0]은 "sc". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let (mut market, mut top) = (None, None);
    let mut o = Opts { market: Market::Kr, top: DEFAULT_TOP, watch: false, once: false };
    let count = |v: &str| {
        let n = v.trim_end_matches('개').parse().ok().filter(|n| (MIN_TOP..=MAX_TOP).contains(n));
        n.ok_or_else(|| anyhow!("종목 수는 {MIN_TOP}~{MAX_TOP}입니다: {v}\n\n{USAGE}"))
    };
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
                top = Some(count(v)?);
                continue;
            }
            "-watch" | "--watch" | "watch" => {
                o.watch = true;
                continue;
            }
            s if s.len() > 1 && s.starts_with('-') && s.as_bytes()[1].is_ascii_digit() => {
                top = Some(count(&s[1..])?);
                continue;
            }
            _ => bail!("알 수 없는 옵션: {a}\n\n{USAGE}"),
        };
        if market.is_some_and(|x| x != m) {
            bail!("kr과 us 중 하나만 적으세요. 둘 다 보려면 창을 두 개 띄우세요\n\n{USAGE}");
        }
        market = Some(m);
    }
    if o.watch && top.is_some() {
        bail!("종목 수와 -watch는 함께 쓸 수 없습니다. 관심종목은 목록 전체가 나옵니다\n\n{USAGE}");
    }
    o.market = market.unwrap_or_default();
    o.top = top.unwrap_or(DEFAULT_TOP);
    Ok(Some(o))
}

/// 종목 하나 (시가총액 순)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub code: String,
    pub name: String,
    pub price: Option<f64>,
    /// 전일 대비 등락률(%)
    pub pct: Option<f64>,
    pub per_share: Option<PerShare>,
}

impl Item {
    fn roe(&self) -> Option<f64> {
        self.per_share?.roe()
    }

    fn pbr(&self) -> Option<f64> {
        self.per_share?.pbr(self.price?)
    }

    /// 그래프의 위치. 그릴 수 없으면 그 까닭
    fn point(&self) -> std::result::Result<(f64, f64), &'static str> {
        let p = self.per_share.ok_or("자료 없음")?;
        let roe = p.roe().ok_or("자본잠식")?;
        let pbr = self.pbr().ok_or("시세 없음")?;
        match roe {
            r if r <= 0.0 => Err("적자"),
            r if r > MAX_ROE => Err("ROE>100%"),
            _ => Ok((roe, pbr)),
        }
    }
}

/// 고른 종목과 그 지난 결산
#[derive(Clone, Copy, Debug)]
pub struct Picked<'a> {
    pub index: usize,
    pub past: &'a [PastValue],
    /// 궤적이 없을 때 보일 말 (불러오는 중, 실패 이유)
    pub note: &'a str,
}

pub fn title(o: &Opts, n: usize) -> String {
    let m = if o.market == Market::Kr { "국내" } else { "미국" };
    let what = if o.watch { "관심종목" } else { "시가총액 상위" };
    format!("ROE·PBR 산점도 · {m} {what} {n}종목")
}

const TABLE_W: usize = 66;
/// 표를 그래프 옆에 둘 때 그래프의 가장 좁은 폭
const MIN_GRAPH_W: usize = 46;
const GAP: usize = 2;
const SEL_RED: &str = "\x1b[1;31m";
const SEL_BLUE: &str = "\x1b[1;34m";

/// 종목 번호 → 기호. 지금 쪽(`page`)에 없는 종목은 점
fn symbol(i: usize, page: usize) -> char {
    if i / PAGE == page {
        marker(i % PAGE)
    } else {
        '•'
    }
}

/// 폭 `w`, 높이 `h`칸의 화면. 넓으면 그래프 옆에, 좁으면 아래에 표를 둔다
pub fn render(
    items: &[Item],
    m: Market,
    page: usize,
    sel: Option<Picked>,
    (w, h): (usize, usize),
    color: bool,
) -> String {
    let points: Vec<Option<(f64, f64)>> = items.iter().map(|i| i.point().ok()).collect();
    let shown: Vec<(f64, f64)> = points.iter().flatten().copied().collect();
    let fit = Fit::of(&shown);
    let head = head(items, fit.as_ref(), page, sel, color);
    let h = h.saturating_sub(2);
    let table = table(items, &points, fit.as_ref(), m, page, sel.map(|s| s.index), color);
    let side = w >= MIN_GRAPH_W + GAP + TABLE_W;
    let gw = if side { w - GAP - TABLE_W } else { w };
    let gh = if side { h } else { h.saturating_sub(table.len() + 1).max(18) };
    let graph = graph(items, &points, fit.as_ref(), page, sel, (gw, gh), color);
    if !side {
        return head + &[graph, vec![String::new()], table].concat().join("\n") + "\n";
    }
    let line = |v: &[String], i: usize| v.get(i).cloned().unwrap_or_default();
    let rows: String = (0..graph.len().max(table.len()))
        .map(|i| format!("{}{}\n", pad(&clip_ansi(&line(&graph, i), gw), gw + GAP), line(&table, i)))
        .collect();
    head + &rows
}

fn table(
    items: &[Item],
    points: &[Option<(f64, f64)>],
    fit: Option<&Fit>,
    m: Market,
    page: usize,
    sel: Option<usize>,
    color: bool,
) -> Vec<String> {
    let col = |c: &'static str| if color { c } else { "" };
    let (b, d, r) = (col(BOLD), col(DIM), col(RST));
    let mut out = vec![format!(
        "{b}  {}{}{}{}{}{}{}{r}",
        pad("종목", 15),
        pad("코드", 7),
        rpad("현재가", 10),
        rpad("등락률", 8),
        rpad("ROE", 7),
        rpad("PBR", 7),
        rpad("선 대비", 10)
    )];
    for (i, it) in items.iter().enumerate().skip(page * PAGE).take(PAGE) {
        let picked = sel == Some(i);
        let ratio = points[i].zip(fit).map(|((x, y), f)| y / f.pbr(x));
        let c = ratio.map_or(d, |x| side_color(x >= 1.0, picked, color));
        let price = it.price.map_or("-".into(), |p| match m {
            Market::Kr => fmt_price(p, true),
            Market::Us => format!("${}", fmt_price(p, false)),
        });
        let (pct, pc) = match it.pct.map(|p| (p * 100.0).round() / 100.0) {
            Some(p) => (
                format!("{:+.2}%", p + 0.0),
                if p > 0.0 {
                    col(RED)
                } else if p < 0.0 {
                    col(BLUE)
                } else {
                    ""
                },
            ),
            None => ("-".into(), ""),
        };
        let roe = it.roe().map_or("-".into(), |x| format!("{x:.1}%"));
        let pbr = it.pbr().map_or("-".into(), |x| format!("{x:.2}"));
        let last = match (it.point(), ratio) {
            (Err(why), _) => format!(" {d}{why}{r}"),
            (_, Some(x)) => format!("{c}{}{r}", rpad(&format!("{x:.2}배"), 10)),
            _ => rpad("-", 10),
        };
        let name = pad(&short(&it.name, 14), 15);
        let name = if picked { format!("{b}{name}{r}") } else { name };
        out.push(format!(
            "{c}{} {r}{name}{}{}{pc}{}{r}{}{}{last}",
            symbol(i, page),
            pad(&it.code, 7),
            rpad(&price, 10),
            rpad(&pct, 8),
            rpad(&roe, 7),
            rpad(&pbr, 7),
        ));
    }
    if items.len() > PAGE {
        let (from, to) = (page * PAGE + 1, ((page + 1) * PAGE).min(items.len()));
        out.push(format!("{d}{from}~{to}번째 / {}종목 · Tab 다음 종목들{r}", items.len()));
    }
    out
}

fn side_color(above: bool, picked: bool, color: bool) -> &'static str {
    match (color, above, picked) {
        (false, ..) => "",
        (_, true, false) => RED,
        (_, false, false) => BLUE,
        (_, true, true) => SEL_RED,
        (_, false, true) => SEL_BLUE,
    }
}

/// 그래프 위의 두 줄: 선 설명과 고른 종목의 지난 결산
fn head(items: &[Item], fit: Option<&Fit>, page: usize, sel: Option<Picked>, color: bool) -> String {
    let (b, d, r) = if color { (BOLD, DIM, RST) } else { ("", "", "") };
    let line = match fit {
        Some(f) => format!(
            "{b}선: 같은 ROE에서 평균적인 PBR{r}  {d}{}종목, ROE로 설명되는 PBR 차이 {:.0}%{}{r}",
            f.n,
            f.r2 * 100.0,
            if f.r2 < 0.3 { " (느슨한 관계)" } else { "" }
        ),
        None => format!("{d}그릴 수 있는 종목이 적어 선을 긋지 않습니다{r}"),
    };
    let Some(s) = sel else { return format!("{line}\n\n") };
    let past = s.past.iter().map(|p| {
        let roe = if p.roe > 0.0 { format!("ROE {:.0}%", p.roe) } else { "적자".into() };
        format!("{} {roe} PBR {:.1}", year(p), p.pbr)
    });
    let text =
        if s.past.is_empty() { s.note.to_string() } else { past.collect::<Vec<_>>().join(" → ") + " → 지금" };
    let name = items.get(s.index).map_or("", |i| &i.name);
    format!("{line}\n{b}{} {name}{r}  {text}\n", symbol(s.index, page))
}

/// PBR 눈금: 1·2·5 × 10ⁿ
fn tick(k: i32) -> f64 {
    [1.0, 2.0, 5.0][k.rem_euclid(3) as usize] * 10f64.powi(k.div_euclid(3))
}

type Grid = Vec<Vec<(char, &'static str)>>;

fn graph(
    items: &[Item],
    points: &[Option<(f64, f64)>],
    fit: Option<&Fit>,
    page: usize,
    sel: Option<Picked>,
    (w, h): (usize, usize),
    color: bool,
) -> Vec<String> {
    let (d, r, y) = if color { (DIM, RST, SEL_TRAIL) } else { ("", "", "") };
    let now = sel.and_then(|s| points.get(s.index).copied().flatten());
    // 지금 위치를 그릴 수 없으면 궤적도 이을 곳이 없다
    let past: Vec<&PastValue> = sel
        .filter(|_| now.is_some())
        .map_or(vec![], |s| s.past.iter().filter(|p| p.roe > 0.0 && p.roe <= MAX_ROE && p.pbr > 0.0).collect());
    let all: Vec<(f64, f64)> = points.iter().flatten().copied().chain(past.iter().map(|p| (p.roe, p.pbr))).collect();
    if all.is_empty() {
        return vec![format!("{d}ROE·PBR 자료를 불러오는 중입니다...{r}")];
    }

    // 축의 끝을 눈금에 맞춰, 주가가 조금 움직일 때마다 그래프가 흔들리지 않게 한다
    let (lo, hi) = all.iter().fold((f64::MAX, f64::MIN), |(a, z), p| (a.min(p.1), z.max(p.1)));
    let first = (-12..).take_while(|k| tick(*k) <= lo).last().unwrap_or(-12);
    let last = (first + 1..40).find(|k| tick(*k) >= hi).unwrap_or(40);
    let (ylo, yhi) = (tick(first).ln(), tick(last).ln());
    let xmax = (all.iter().map(|p| p.0).fold(0.0, f64::max) / 10.0).ceil().max(1.0) * 10.0;

    const LW: usize = 4;
    let (pw, ph) = (w.saturating_sub(LW + 2).max(20), h.saturating_sub(5).max(8));
    let cell = |t: f64, n: usize| (t * (n - 1) as f64).round().clamp(0.0, (n - 1) as f64) as usize;
    let at = |roe: f64, pbr: f64| (cell(roe / xmax, pw), cell((yhi - pbr.ln()) / (yhi - ylo), ph));
    let mut grid: Grid = vec![vec![(' ', ""); pw]; ph];
    let mut labels: HashMap<usize, String> = HashMap::new();
    for t in (first..=last).map(tick) {
        let row = at(0.0, t).1;
        labels.insert(row, format!("{t}"));
        if t.log10().fract() == 0.0 {
            grid[row].fill(('┈', DIM));
        }
    }

    if let Some(f) = fit {
        let inside = |x: usize| {
            let roe = xmax * x as f64 / (pw - 1) as f64;
            (ylo..=yhi).contains(&f.pbr(roe).ln()).then(|| at(roe, f.pbr(roe)))
        };
        draw_line(&mut grid, &(0..pw).filter_map(inside).collect::<Vec<_>>(), FIT_LINE);
    }

    let mut cells: Vec<(usize, usize)> = past.iter().map(|p| at(p.roe, p.pbr)).collect();
    if let Some((x, v)) = now {
        cells.push(at(x, v));
        draw_trail(&mut grid, &cells);
    }
    // 종목 기호 (겹치면 옆 칸으로). 고른 종목은 제자리에 놓이게, 기호가 점에 밀리지 않게 차례로 그린다
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let picked = sel.map(|s| s.index);
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|i| (Some(*i) != picked, i / PAGE != page));
    for i in order {
        let Some((roe, pbr)) = points[i] else { continue };
        let (x, row) = at(roe, pbr);
        let free = [0isize, 1, -1, 2, -2, 3, -3]
            .iter()
            .filter_map(|dx| x.checked_add_signed(*dx))
            .find(|&x| x < pw && !taken.contains(&(x, row)));
        let x = free.unwrap_or(x);
        taken.push((x, row));
        let above = fit.is_none_or(|f| pbr >= f.pbr(roe));
        grid[row][x] = (symbol(i, page), side_color(above, Some(i) == picked, true));
    }
    if now.is_some() {
        decorate(&mut grid, &cells, &past, &taken);
    }

    let mut out = vec![format!("{d}PBR(배, 로그 눈금){r}")];
    for (i, row) in grid.iter().enumerate() {
        let mut line = format!("{d}{} ┤{r}", rpad(labels.get(&i).map_or("", |s| s), LW));
        for &(ch, c) in row {
            if color && !c.is_empty() {
                line += &format!("{c}{ch}{RST}");
            } else {
                line.push(ch);
            }
        }
        out.push(line);
    }
    out.push(format!("{d}{} └{}{r}", " ".repeat(LW), "─".repeat(pw)));
    let step = if xmax > 50.0 && pw < 80 { 20 } else { 10 };
    let mut axis = String::new();
    for x in (0..=xmax as usize).step_by(step) {
        let (lab, c) = (format!("{x}%"), at(x as f64, 1.0).0);
        let start = c.saturating_sub(lab.len() / 2).min(pw.saturating_sub(lab.len()));
        axis = format!("{axis:<start$}{lab}");
    }
    out.push(format!("{d}{}{axis}{r}", " ".repeat(LW + 2)));
    out.push(format!("{d}{}{r}", rpad("ROE (최근 4분기)", LW + 2 + pw)));
    let (red, blue) = if color { (RED, BLUE) } else { ("", "") };
    out.push(format!("{red}●{r} 선 위(비쌈)  {blue}●{r} 선 아래(쌈)  {y}─{r} 결산 궤적"));
    out
}

/// 회귀선. 궤적([`SEL_TRAIL`])과 문자열이 달라야 칸을 구별한다
const FIT_LINE: &str = "\x1b[32m";

fn year(p: &PastValue) -> String {
    format!("{}.{}", &p.month[2..4], &p.month[5..])
}

fn path_of(cells: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut path: Vec<(usize, usize)> = cells.first().copied().into_iter().collect();
    for c in cells.windows(2) {
        path.extend(line_cells(c[0], c[1]).into_iter().skip(1));
    }
    path
}

fn draw_line(grid: &mut Grid, cells: &[(usize, usize)], style: &'static str) {
    for ((x, y), links) in solid_links(&path_of(cells)) {
        grid[y][x] = (line_char(links), style);
    }
}

/// 고른 종목의 결산 위치들을 잇고, 지금 위치 바로 앞 칸에 화살표
fn draw_trail(grid: &mut Grid, cells: &[(usize, usize)]) {
    draw_line(grid, cells, SEL_TRAIL);
    let cur = *cells.last().expect("지금 위치");
    let prev = cells.iter().rev().find(|c| **c != cur);
    if let (Some(&(x, y)), Some(p)) = (path_of(cells).iter().rfind(|c| **c != cur), prev) {
        let (dx, dy) = (cur.0 as isize - p.0 as isize, cur.1 as isize - p.1 as isize);
        let (dx, dy) = match (dx.abs(), dy.abs()) {
            (a, b) if b * 3 < a => (dx, 0),
            (a, b) if a * 3 < b => (0, dy),
            _ => (dx, dy),
        };
        grid[y][x] = (arrow(dx, dy), SEL_TRAIL);
    }
}

/// 고른 종목의 원, 결산 위치의 ∘와 연도. 종목 기호는 덮지 않는다
fn decorate(grid: &mut Grid, cells: &[(usize, usize)], past: &[&PastValue], taken: &[(usize, usize)]) {
    let (cur, before) = cells.split_last().expect("지금 위치");
    for (dx, dy, ch) in RING {
        let (Some(x), Some(y)) = (cur.0.checked_add_signed(dx), cur.1.checked_add_signed(dy)) else { continue };
        let Some(c) = grid.get_mut(y).and_then(|r| r.get_mut(x)) else { continue };
        if !taken.contains(&(x, y)) && c.1 != SEL_TRAIL {
            *c = (ch, SEL_TRAIL);
        }
    }
    for (&(x, y), p) in before.iter().zip(past) {
        if !taken.contains(&(x, y)) && (x, y) != *cur {
            grid[y][x] = ('∘', SEL_TRAIL);
        }
        let text = year(p);
        let n = text.len();
        let spots = [(x + 2, y), (x.wrapping_sub(n + 1), y), (x, y.wrapping_sub(1)), (x, y + 1)];
        let blank = |&(sx, sy): &(usize, usize)| {
            let cells = grid.get(sy).and_then(|r| r.get(sx..sx.checked_add(n)?));
            cells.is_some_and(|c| c.iter().all(|c| matches!(c.0, ' ' | '┈')))
        };
        if let Some((sx, sy)) = spots.iter().copied().find(blank) {
            for (k, ch) in text.chars().enumerate() {
                grid[sy][sx + k] = (ch, SEL_TRAIL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::vis_w;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split(' ').map(String::from).collect::<Vec<_>>())
    }

    fn item(code: &str, price: f64, eps: f64, bps: f64) -> Item {
        let per_share = Some(PerShare { eps, bps });
        Item { code: code.into(), name: format!("종목{code}"), price: Some(price), pct: Some(1.234), per_share }
    }

    /// ROE 5·10·…·30%에 PBR 1·2·…·6배, 그다음 적자, ROE 150%, 자료 없음
    fn items() -> Vec<Item> {
        let mut v: Vec<Item> =
            (1..=6).map(|i| item(&format!("00000{i}"), 100.0 * i as f64, 5.0 * i as f64, 100.0)).collect();
        v.push(item("000007", 100.0, -5.0, 100.0));
        v.push(item("000008", 100.0, 15.0, 10.0));
        v.push(Item { per_share: None, ..item("000009", 100.0, 0.0, 0.0) });
        v
    }

    fn past() -> Vec<PastValue> {
        let p = |m: &str, roe, pbr| PastValue { month: m.into(), roe, pbr };
        vec![p("2023-12", -3.0, 0.9), p("2024-12", 25.0, 0.6), p("2025-12", 5.0, 5.5)]
    }

    #[test]
    fn parses_options() {
        let opts = |market, top, watch, once| Some(Opts { market, top, watch, once });
        assert_eq!(parse("sc").unwrap(), opts(Market::Kr, 30, false, false));
        assert_eq!(parse("sc us -50 --once").unwrap(), opts(Market::Us, 50, false, true));
        assert_eq!(parse("sc --top 34").unwrap(), opts(Market::Kr, 34, false, false));
        for w in ["-watch", "--watch", "watch"] {
            assert_eq!(parse(&format!("sc us {w}")).unwrap(), opts(Market::Us, 30, true, false));
        }
        assert_eq!(parse("sc --help").unwrap(), None);
        for bad in ["sc kr us", "sc -101", "sc -4", "sc --top", "sc 005930", "sc -watch -30"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn stocks_that_cannot_be_drawn_say_why() {
        let s = render(&items(), Market::Kr, 0, None, (130, 40), false);
        for want in ["6종목, ROE로 설명되는", "적자", "ROE>100%", "자료 없음", "+1.23%", "600"] {
            assert!(s.contains(want), "{want}\n{s}");
        }
        assert!(!s.contains('\x1b'));
        assert!(render(&items()[6..], Market::Kr, 0, None, (130, 40), false).contains("불러오는 중"));
    }

    #[test]
    fn price_moves_the_point_up() {
        let row = |v: &[Item]| {
            let s = render(v, Market::Kr, 0, None, (130, 40), false);
            s.lines().skip(2).position(|l| l.chars().take(60).any(|c| c == '3')).unwrap()
        };
        let (mut v, before) = (items(), row(&items()));
        v[2].price = Some(480.0);
        assert!(row(&v) < before);
    }

    #[test]
    fn picked_stock_gets_ring_and_trail() {
        let past = past();
        let pick = |past| Some(Picked { index: 2, past, note: "불러오는 중" });
        for color in [false, true] {
            for w in [60, 114, 130, 180] {
                let s = render(&items(), Market::Kr, 0, pick(&past), (w, 40), color);
                assert!(s.contains('╭') && s.contains('∘') && s.contains("24.12"), "{s}");
                assert!(s.contains("23.12 적자 PBR 0.9 → 24.12 ROE 25% PBR 0.6"), "{s}");
                // 표가 아래로 가는 좁은 창에서는 출력할 때 자른다
                assert!(w < 114 || s.lines().all(|l| vis_w(l) <= w), "{w}\n{s}");
            }
        }
        let s = render(&items(), Market::Kr, 0, pick(&[]), (130, 40), false);
        assert!(s.contains("불러오는 중") && !s.contains('∘'), "{s}");
        // 그릴 수 없는 종목을 골라도 지난 값은 글로 보인다
        let s = render(&items(), Market::Kr, 0, Some(Picked { index: 6, past: &past, note: "" }), (130, 40), false);
        assert!(!s.contains('∘') && s.contains("24.12 ROE 25%"), "{s}");
    }

    #[test]
    fn tab_moves_symbols_to_the_next_stocks() {
        let many: Vec<Item> =
            (0..40).map(|i| item(&format!("{i:06}"), 100.0 + i as f64 * 9.0, 2.0 * i as f64 + 1.0, 100.0)).collect();
        let s = |page| render(&many, Market::Kr, page, None, (130, 44), false);
        assert!(s(0).contains("1~34번째 / 40종목") && s(0).contains("1 종목000000") && s(0).contains('•'));
        assert!(s(1).contains("35~40번째 / 40종목") && s(1).contains("1 종목000034") && !s(1).contains("종목000000"));
        assert!(!render(&items(), Market::Kr, 0, None, (130, 44), false).contains("Tab"));
    }
}
