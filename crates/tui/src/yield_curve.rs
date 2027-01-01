//! `hantu-ticker bond [종목...] yc`: 국고채 수익률 곡선과 그 위의 종목 위치
//!
//! 가로축은 만기까지 남은 기간의 제곱근이라 1~5년 구간이 눌리지 않는다. 곡선의 점 사이는 남은 기간에 대해
//! 직선으로 잇고, 종목의 차이도 같은 선에서 잰다.

use anyhow::{bail, Result};
use tossinvest_core::bond::{curve_at, Bond};

use crate::bond::{date, left};
use crate::book_box::{BLUE, BOLD, DIM, RED, RST};
use crate::braille;
use crate::sml::render::{marker, nice_step};
use crate::text::{clip, pad, rpad, vis_w};

const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[1;33m";
/// 가로축에 적을 만기 (년)
const TICKS: [u32; 8] = [1, 2, 3, 5, 10, 20, 30, 50];
const MAX_W: usize = 110;
const NAME_W: usize = 30;

/// 곡선의 점이나 표시할 종목 하나
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Point {
    pub bond: Bond,
    /// 발행 만기 (년). 곡선의 점이 아니면 0
    pub tenor: u32,
    /// 만기까지 남은 햇수. 만기를 모르거나 영구채면 0
    pub years: f64,
    /// 수익률 (%)
    pub yld: Option<f64>,
    /// 체결 수익률이 없어 매도·매수 호가의 가운데로 채웠는지
    pub quoted: bool,
    pub error: Option<String>,
}

impl Point {
    /// 그래프에 놓을 수 있으면 (남은 기간, 수익률)
    fn xy(&self) -> Option<(f64, f64)> {
        self.yld.filter(|_| self.years > 0.0).map(|y| (self.years, y))
    }
}

/// `curve`는 남은 기간 순, `marks`는 적은 순서. 그릴 점이 둘보다 적으면 Err
pub fn render(
    curve: &[Point],
    marks: &[Point],
    today: &str,
    time: &str,
    (cols, rows): (usize, usize),
) -> Result<String> {
    let line: Vec<(f64, f64)> = curve.iter().filter_map(Point::xy).collect();
    if line.len() < 2 {
        bail!("수익률을 받은 국고채가 {}개뿐이라 곡선을 그릴 수 없습니다", line.len());
    }
    let mut out = format!("{BOLD}국고채 수익률 곡선{RST} {DIM}· {} {time} · 장내 일반채권시장{RST}\n\n", date(today));
    // 그래프 밖: 제목 2줄, 축 2줄, 표
    let table = curve.len() + marks.len() + 11;
    out += &graph(&line, marks, cols.min(MAX_W), rows.saturating_sub(table).clamp(12, 24));
    if !marks.is_empty() {
        out += &mark_table(&line, marks, today);
    }
    out += &curve_table(curve, today);
    Ok(out)
}

fn graph(line: &[(f64, f64)], marks: &[Point], cols: usize, h: usize) -> String {
    let all: Vec<(f64, f64)> = line.iter().copied().chain(marks.iter().filter_map(Point::xy)).collect();
    let range = |v: &mut dyn Iterator<Item = f64>| v.fold((f64::MAX, f64::MIN), |(a, z), x| (a.min(x), z.max(x)));
    let (ymin, ymax) = range(&mut all.iter().map(|p| p.1));
    let pad_y = ((ymax - ymin) * 0.08).max(0.05);
    let (lo, hi) = (ymin - pad_y, ymax + pad_y);
    let (xmin, xmax) = range(&mut all.iter().map(|p| p.0.sqrt()));

    let step = nice_step(hi - lo, (h / 3).max(2));
    let decimals = if (step * 10.0).fract() > 1e-6 { 2 } else { 1 };
    let ticks: Vec<f64> = ((lo / step).ceil() as i64..).map(|k| k as f64 * step).take_while(|y| *y <= hi).collect();
    let label = |y: f64| format!("{y:.decimals$}%");
    let lw = ticks.iter().map(|y| label(*y).len()).max().unwrap_or(0);
    let w = cols.saturating_sub(lw + 4).max(30);
    let col = |x: f64| ((x - xmin) / (xmax - xmin) * (w - 1) as f64).round() as usize;
    // 점자 선과 같은 줄에 놓이도록 한 줄을 네 점으로 세어 고른다
    let row = |y: f64| h - 1 - (((y - lo) / (hi - lo)) * (h * 4 - 1) as f64).round() as usize / 4;

    let mut grid = vec![vec![(' ', ""); w]; h];
    for y in &ticks {
        grid[row(*y)].fill(('┈', DIM));
    }
    // 곡선이 차지하는 칸마다 값 두 개 (점자 한 칸의 가로 점 수)
    let (a, z) = (line[0].0, line[line.len() - 1].0);
    let (ca, cz) = (col(a.sqrt()), col(z.sqrt()));
    let n = (cz - ca + 1) * 2;
    let values: Vec<f64> = (0..n)
        .filter_map(|i| {
            let x = a.sqrt() + (z.sqrt() - a.sqrt()) * i as f64 / (n - 1) as f64;
            curve_at(line, (x * x).clamp(a, z))
        })
        .collect();
    for (r, cells) in braille::line(&values, lo, hi, cz - ca + 1, h).0.iter().enumerate() {
        for (c, ch) in cells.iter().enumerate().filter(|(_, ch)| **ch != ' ') {
            grid[r][ca + c] = (*ch, GREEN);
        }
    }
    for p in line {
        grid[row(p.1)][col(p.0.sqrt())] = ('●', GREEN);
    }
    // 같은 자리에 겹친 종목은 옆 칸으로 비킨다
    let mut taken = Vec::new();
    for (i, (x, y)) in marks.iter().enumerate().filter_map(|(i, m)| Some((i, m.xy()?))) {
        let (c, r) = (col(x.sqrt()), row(y));
        let near = [0isize, 1, -1, 2, -2, 3, -3, 4, -4, 5].iter().filter_map(|d| c.checked_add_signed(*d));
        let c = near.into_iter().find(|c| *c < w && !taken.contains(&(*c, r))).unwrap_or(c);
        grid[r][c] = (marker(i), YELLOW);
        taken.push((c, r));
    }

    let mut out = String::new();
    for (r, cells) in grid.iter().enumerate() {
        let text = ticks.iter().find(|y| row(**y) == r).map_or(String::new(), |y| label(*y));
        out += &format!("{DIM}{} ┤{RST}", rpad(&text, lw));
        for (ch, color) in cells {
            out += &if color.is_empty() { ch.to_string() } else { format!("{color}{ch}{RST}") };
        }
        out.push('\n');
    }
    let mut axis = vec!['─'; w];
    let mut names = String::new();
    for t in TICKS {
        let x = f64::from(t).sqrt();
        // 1년물은 만기가 1년에서 몇 주 벗어나므로 조금 밖이어도 끝에 적는다
        if x < xmin - 0.13 || x > xmax + 0.13 {
            continue;
        }
        let c = col(x.clamp(xmin, xmax));
        axis[c] = '┴';
        let text = format!("{t}년");
        let start = c.saturating_sub(1).min(w.saturating_sub(vis_w(&text)));
        if names.is_empty() || start > vis_w(&names) {
            names = pad(&names, start) + &text;
        }
    }
    let axis: String = axis.into_iter().collect();
    out + &format!("{DIM}{} └{axis}\n{}  {names}{RST}\n\n", " ".repeat(lw), " ".repeat(lw))
}

fn yield_text(p: &Point) -> String {
    p.yld.map_or("-".into(), |y| format!("{y:.3}%{}", if p.quoted { "*" } else { "" }))
}

fn term(b: &Bond, today: &str) -> String {
    if b.matures.is_empty() {
        return "만기 모름".into();
    }
    left(today, &b.matures).trim_end_matches(" 남음").to_string()
}

fn mark_table(line: &[(f64, f64)], marks: &[Point], today: &str) -> String {
    let mut out = format!(
        "{BOLD}   {}{}{}{}{}{RST}\n",
        pad("종목", NAME_W),
        rpad("남은 기간", 11),
        rpad("수익률", 10),
        rpad("국고채 곡선", 13),
        rpad("차이", 11)
    );
    let mut notes: Vec<String> = Vec::new();
    for (i, m) in marks.iter().enumerate() {
        let name = if m.bond.name.is_empty() { &m.bond.code } else { &m.bond.name };
        let base = m.xy().and_then(|(x, _)| curve_at(line, x));
        let diff = m.yld.zip(base).map(|(y, b)| y - b);
        let gap = diff.map_or("-".into(), |d| format!("{d:+.3}%p"));
        let color = match diff {
            Some(d) if d >= 0.0005 => RED,
            Some(d) if d <= -0.0005 => BLUE,
            _ => "",
        };
        out += &format!(
            "{YELLOW}{}{RST}  {}{}{}{}{color}{}{RST}\n",
            marker(i),
            pad(&clip(name, NAME_W - 1), NAME_W),
            rpad(&term(&m.bond, today), 11),
            rpad(&yield_text(m), 10),
            rpad(&base.map_or("-".into(), |b| format!("{b:.3}%")), 13),
            rpad(&gap, 11),
        );
        let why = match (&m.error, m.yld) {
            (Some(e), _) => Some(format!("받지 못했습니다: {e}")),
            (_, None) => Some("체결도 양쪽 호가도 없어 수익률이 없습니다".into()),
            _ if m.years <= 0.0 => Some("만기가 없거나 알 수 없어 그래프에 놓지 못했습니다".into()),
            _ if base.is_none() => Some("남은 기간이 곡선 밖이라 비교할 국고채 수익률이 없습니다".into()),
            _ if m.bond.name.contains("물가") => {
                Some("물가연동채의 수익률은 물가 상승분을 뺀 값이라 곡선과의 차이가 금리 차이가 아닙니다".into())
            }
            _ => None,
        };
        notes.extend(why.map(|w| format!("{}  {w}", marker(i))));
    }
    for n in notes {
        out += &format!("{DIM}{n}{RST}\n");
    }
    out.push('\n');
    out
}

fn curve_table(curve: &[Point], today: &str) -> String {
    let mut out = format!(
        "{BOLD}   {}{}{}{}{RST}\n",
        pad("곡선의 국고채", NAME_W),
        rpad("만기", 7),
        rpad("남은 기간", 11),
        rpad("수익률", 10)
    );
    for p in curve {
        out += &format!(
            "{GREEN}●{RST}  {}{}{}{}\n",
            pad(&clip(&p.bond.name, NAME_W - 1), NAME_W),
            rpad(&format!("{}년", p.tenor), 7),
            rpad(&term(&p.bond, today), 11),
            rpad(&yield_text(p), 10),
        );
    }
    let at = |t: u32| curve.iter().find(|p| p.tenor == t).and_then(|p| p.yld);
    if let Some((long, short)) = at(10).zip(at(3)) {
        out += &format!("\n10년 − 3년 {BOLD}{:+.3}%p{RST}\n", long - short);
    }
    if curve.iter().any(|p| p.yld.is_none()) {
        out += &format!("{DIM}수익률이 없는 국고채는 빼고 곡선을 이었습니다{RST}\n");
    }
    out += &format!("{DIM}수익률은 마지막 체결 기준이라 거래가 뜸한 종목은 지금 금리와 다를 수 있습니다{RST}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(tenor: u32, years: f64, yld: Option<f64>) -> Point {
        let matures = format!("{}0101", 2027 + years as u32);
        Point {
            bond: Bond { code: "KR103501GG97".into(), name: format!("채권{tenor}"), matures, ..Default::default() },
            tenor,
            years,
            yld,
            ..Default::default()
        }
    }

    fn curve() -> Vec<Point> {
        vec![p(1, 1.0, Some(2.5)), p(3, 3.0, Some(3.0)), p(10, 10.0, Some(3.35)), p(30, 30.0, Some(3.2))]
    }

    fn draw(curve: &[Point], marks: &[Point], size: (usize, usize)) -> String {
        let s = render(curve, marks, "20270101", "10:00:00", size).unwrap();
        ["\x1b[31m", "\x1b[34m", GREEN, YELLOW, DIM, BOLD, RST].iter().fold(s, |s, c| s.replace(c, ""))
    }

    #[test]
    fn mark_sits_above_the_curve_with_its_spread() {
        let t = draw(&curve(), &[p(0, 2.0, Some(3.5))], (100, 45));
        assert!(t.contains("2.750%") && t.contains("+0.750%p") && t.contains("10년 − 3년 +0.350%p"), "{t}");
        let graph: Vec<&str> = t.lines().filter(|l| l.contains('┤')).collect();
        assert_eq!(graph.iter().map(|l| l.matches('●').count()).sum::<usize>(), 4, "{t}");
        let first = |c: char| graph.iter().position(|l| l.split('┤').nth(1).unwrap().contains(c)).unwrap();
        assert!(first('1') < first('●'), "{t}");
        assert!(t.contains("1년") && t.contains("30년") && !t.contains("50년"), "{t}");
    }

    #[test]
    fn lines_fit_the_window() {
        let marks: Vec<Point> = (0..10).map(|_| p(0, 30.0, Some(3.2))).collect();
        for cols in [80, 200] {
            let t = draw(&curve(), &marks, (cols, 24));
            let graph: Vec<&str> = t.lines().filter(|l| l.contains('┤')).collect();
            assert!(graph.iter().all(|l| vis_w(l) < cols), "{t}");
        }
    }

    #[test]
    fn missing_values_are_explained_not_drawn() {
        let mut c = curve();
        c[1].yld = None;
        let mut perpetual = p(0, 0.0, Some(5.0));
        perpetual.bond.matures = "99991231".into();
        let marks = [p(0, 2.0, None), perpetual, p(0, 40.0, Some(3.3))];
        let t = draw(&c, &marks, (100, 45));
        for want in ["양쪽 호가도 없어", "영구채", "그래프에 놓지 못했습니다", "곡선 밖이라", "빼고 곡선을"]
        {
            assert!(t.contains(want), "{want}\n{t}");
        }
        assert!(render(&c[..2], &[], "20270101", "", (100, 45)).is_err());
    }
}
