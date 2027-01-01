//! `hantu-ticker bond [종목...] yc`: 국고채 수익률 곡선과 그 위의 종목 위치
//!
//! 가로축은 만기까지 남은 기간의 제곱근이라 1~5년 구간이 눌리지 않는다. 곡선의 점 사이는 남은 기간에 대해
//! 직선으로 잇고, 종목의 차이도 같은 선에서 잰다.

use tossinvest_core::bond::{curve_at, Bond, TreasuryYield};

use crate::bond::left;
use crate::book_box::{BLUE, BOLD, DIM, RED, RST};
use crate::braille;
use crate::sml::render::{marker, nice_step};
use crate::text::{clip, pad, rpad, vis_w};

const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[1;33m";
/// 가로축에 적을 만기 (년)
const TICKS: [u32; 8] = [1, 2, 3, 5, 10, 20, 30, 50];
const MAX_W: usize = 110;
const NAME_W: usize = 33;

/// 수익률을 어디서 얻었는지
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    /// 체결
    Trade,
    /// 매도·매수 1호가의 가운데
    Quote,
    /// 체결도 호가도 없어 마지막 가격으로 계산
    LastPrice,
}

/// 곡선 위에 표시할 종목 하나
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mark {
    pub bond: Bond,
    /// 지표물이면 그 만기 (년)
    pub index: Option<u32>,
    /// 만기까지 남은 햇수. 만기를 모르거나 영구채면 None
    pub years: Option<f64>,
    /// 수익률 (%)
    pub yld: Option<(f64, Source)>,
    pub error: Option<String>,
}

impl Mark {
    /// 그래프에 놓을 (남은 기간, 수익률). 수익률이 없으면 곡선 위 그 만기 자리
    fn xy(&self, curve: &[TreasuryYield]) -> Option<(f64, f64)> {
        let x = self.years.filter(|y| *y > 0.0)?;
        Some((x, self.yld.map(|y| y.0).or_else(|| curve_at(curve, x))?))
    }
}

/// `curve`는 만기가 짧은 순으로 둘 이상, `marks`는 적은 순서. `status`는 실시간 화면의 윗줄에 덧붙일 글자
pub fn render(
    curve: &[TreasuryYield],
    marks: &[Mark],
    today: &str,
    status: Option<&str>,
    (cols, rows): (usize, usize),
) -> String {
    let time = curve.iter().map(|p| p.time.as_str()).max().unwrap_or("");
    let time = time.get(..19).map_or(String::new(), |t| format!(" {DIM}· {} 기준{RST}", t.replace('T', " ")));
    let status = status.map_or(String::new(), |s| format!(" {DIM}· {s}{RST}"));
    let mut tables = if marks.is_empty() { String::new() } else { mark_table(curve, marks, today) };
    tables += &curve_table(curve);
    // 그래프 밖: 제목 2줄, 축 3줄, 표
    let h = rows.saturating_sub(tables.lines().count() + 5).clamp(8, 24);
    format!("{BOLD}국고채 수익률 곡선{RST}{time}{status}\n\n{}{tables}", graph(curve, marks, cols.min(MAX_W), h))
}

fn graph(curve: &[TreasuryYield], marks: &[Mark], cols: usize, h: usize) -> String {
    let line: Vec<(f64, f64)> = curve.iter().map(|p| (f64::from(p.tenor), p.yld)).collect();
    let all: Vec<(f64, f64)> = line.iter().copied().chain(marks.iter().filter_map(|m| m.xy(curve))).collect();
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
            curve_at(curve, (x * x).clamp(a, z))
        })
        .collect();
    for (r, cells) in braille::line(&values, lo, hi, cz - ca + 1, h).0.iter().enumerate() {
        for (c, ch) in cells.iter().enumerate().filter(|(_, ch)| **ch != ' ') {
            grid[r][ca + c] = (*ch, GREEN);
        }
    }
    for p in &line {
        grid[row(p.1)][col(p.0.sqrt())] = ('●', GREEN);
    }
    // 같은 자리에 겹친 종목은 옆 칸으로 비킨다
    let mut taken = Vec::new();
    for (i, (x, y)) in marks.iter().enumerate().filter_map(|(i, m)| Some((i, m.xy(curve)?))) {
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
        if x < xmin || x > xmax {
            continue;
        }
        let c = col(x);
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

fn term(m: &Mark, today: &str) -> String {
    if m.bond.matures.is_empty() {
        return "만기 모름".into();
    }
    left(today, &m.bond.matures).trim_end_matches(" 남음").to_string()
}

/// 오르면 빨강, 내리면 파랑
fn diff_color(d: Option<f64>) -> &'static str {
    match d {
        Some(d) if d >= 0.0005 => RED,
        Some(d) if d <= -0.0005 => BLUE,
        _ => "",
    }
}

/// 금리 차이
fn diff_cell(d: Option<f64>, w: usize) -> String {
    let color = diff_color(d);
    let text = match d {
        Some(_) if color.is_empty() => "0.000%p".into(),
        Some(d) => format!("{d:+.3}%p"),
        None => "-".into(),
    };
    format!("{color}{}{RST}", rpad(&text, w))
}

fn mark_table(curve: &[TreasuryYield], marks: &[Mark], today: &str) -> String {
    let mut out = format!(
        "{BOLD}   {}{}{}{}{}{RST}\n",
        pad("종목", NAME_W),
        rpad("남은 기간", 11),
        rpad("수익률", 10),
        rpad("국고채 곡선", 13),
        rpad("차이", 11)
    );
    // 같은 안내는 번호를 모아 한 번만 적는다
    let mut notes: Vec<(String, String)> = Vec::new();
    for (i, m) in marks.iter().enumerate() {
        let name = if m.bond.name.is_empty() { &m.bond.code } else { &m.bond.name };
        let name = m.index.map_or(name.clone(), |t| format!("{name} {t}년 지표"));
        let base = m.years.and_then(|x| curve_at(curve, x));
        let yld = m.yld.map_or("-".into(), |(y, s)| format!("{y:.3}%{}", if s == Source::Trade { "" } else { "*" }));
        out += &format!(
            "{YELLOW}{}{RST}  {}{}{}{}{}\n",
            marker(i),
            pad(&clip(&name, NAME_W - 1), NAME_W),
            rpad(&term(m, today), 11),
            rpad(&yld, 10),
            rpad(&base.map_or("-".into(), |b| format!("{b:.3}%")), 13),
            diff_cell(m.yld.zip(base).map(|((y, _), b)| y - b), 11),
        );
        let mut why = Vec::new();
        match (&m.error, m.yld) {
            (Some(e), None) => why.push(format!("수익률을 받지 못했습니다: {e}")),
            (Some(e), _) => why.push(format!("갱신 실패, 앞서 받은 수익률입니다: {e}")),
            (_, None) if base.is_some() => {
                why.push("체결도 호가도 없어 수익률이 없습니다. 그래프에는 곡선 위 만기 자리만 표시했습니다".into())
            }
            (_, None) => why.push("체결도 호가도 없어 수익률이 없습니다".into()),
            (_, Some((_, Source::Quote))) => why.push("* 체결 수익률이 없어 매도·매수 1호가의 가운데를 씁니다".into()),
            (_, Some((_, Source::LastPrice))) => why
                .push("* 체결도 호가도 없어 마지막 가격으로 계산했습니다. 오래된 가격이면 지금 금리와 다릅니다".into()),
            _ => {}
        }
        if m.years.is_none() {
            why.push("만기가 없거나 알 수 없어 그래프에 놓지 못했습니다".into());
        } else if base.is_none() {
            why.push("남은 기간이 곡선 밖이라 비교할 국고채 금리가 없습니다".into());
        }
        if m.bond.name.contains("물가") {
            why.push("물가연동채의 수익률은 물가 상승분을 뺀 값이라 곡선과 바로 비교할 수 없습니다".into());
        }
        for w in why {
            match notes.iter_mut().find(|(text, _)| *text == w) {
                Some((_, who)) => *who += &format!(",{}", marker(i)),
                None => notes.push((w, marker(i).to_string())),
            }
        }
    }
    for (text, who) in notes {
        out += &format!("{DIM}{who}  {text}{RST}\n");
    }
    out + "\n"
}

/// 만기를 가로로 늘어놓은 세 줄. 실시간 화면이 창 높이에 들어가게 낮게 만든다
fn curve_table(curve: &[TreasuryYield]) -> String {
    const LABEL: usize = 8;
    const COL: usize = 7;
    let row = |label: &str, cell: &dyn Fn(&TreasuryYield) -> String| {
        format!("{}{}\n", pad(label, LABEL), curve.iter().map(cell).collect::<String>())
    };
    let mut out = format!("{BOLD}{}{RST}\n", row("만기", &|p| rpad(&format!("{}년", p.tenor), COL)).trim_end());
    out += &row("금리 %", &|p| rpad(&format!("{:.3}", p.yld), COL));
    out += &row("전일 %p", &|p| {
        let text = p.change.map_or("-".into(), |c| if c.abs() < 0.0005 { "0.000".into() } else { format!("{c:+.3}") });
        format!("{}{}{RST}", diff_color(p.change), rpad(&text, COL))
    });
    out.push('\n');
    let at = |t: u32| curve.iter().find(|p| p.tenor == t).map(|p| p.yld);
    if let Some((long, short)) = at(10).zip(at(3)) {
        out += &format!("10년 − 3년 {BOLD}{:+.3}%p{RST} {DIM}· {RST}", long - short);
    }
    out + &format!("{DIM}곡선 자료: 네이버 증권 (레피니티브){RST}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve() -> Vec<TreasuryYield> {
        [(1, 2.5), (3, 3.0), (10, 3.35), (30, 3.2)]
            .map(|(tenor, yld)| TreasuryYield {
                tenor,
                yld,
                change: Some(-0.016),
                time: "2026-12-31T18:41:36+09:00".into(),
            })
            .to_vec()
    }

    fn mark(years: f64, yld: Option<f64>) -> Mark {
        let matures = format!("{}0101", 2027 + years as u32);
        Mark {
            bond: Bond { code: "KR103501GG97".into(), name: "채권".into(), matures, ..Default::default() },
            index: None,
            years: Some(years),
            yld: yld.map(|y| (y, Source::Trade)),
            error: None,
        }
    }

    fn draw(marks: &[Mark], size: (usize, usize)) -> String {
        let s = render(&curve(), marks, "20270101", Some("2초마다 갱신"), size);
        [RED, BLUE, GREEN, YELLOW, DIM, BOLD, RST].iter().fold(s, |s, c| s.replace(c, ""))
    }

    fn rows(t: &str) -> Vec<&str> {
        t.lines().filter_map(|l| l.split_once('┤')).map(|(_, r)| r).collect()
    }

    #[test]
    fn mark_sits_above_the_curve_with_its_spread() {
        let t = draw(&[Mark { index: Some(2), ..mark(2.0, Some(3.5)) }], (100, 45));
        assert!(t.contains("채권 2년 지표"), "{t}");
        for want in ["2.750%", "+0.750%p", "10년 − 3년 +0.350%p", "-0.016", "2026-12-31 18:41:36 기준", "2초마다"]
        {
            assert!(t.contains(want), "{want}\n{t}");
        }
        let g = rows(&t);
        assert_eq!(g.iter().map(|l| l.matches('●').count()).sum::<usize>(), 4, "{t}");
        let first = |c: char| g.iter().position(|l| l.contains(c)).unwrap();
        assert!(first('1') < first('●'), "{t}");
        assert!(t.contains(" 30년") && !t.contains("50년"), "{t}");
    }

    #[test]
    fn graph_fits_the_window_even_with_overlapping_marks() {
        let marks = vec![mark(30.0, Some(3.2)); 10];
        for cols in [80, 200] {
            let t = draw(&marks, (cols, 24));
            assert!(t.lines().filter(|l| l.contains('┤')).all(|l| vis_w(l) < cols), "{t}");
        }
        // 종목 하나면 흔한 24줄 창에 다 들어간다
        let t = draw(&marks[..1], (80, 24));
        assert!(t.lines().count() <= 24, "{t}");
    }

    #[test]
    fn missing_values_are_explained() {
        let mut perpetual = mark(1.0, Some(5.0));
        perpetual.bond.matures = "99991231".into();
        perpetual.years = None;
        let mut old = mark(5.0, Some(3.3));
        old.yld = Some((3.3, Source::LastPrice));
        let t = draw(&[mark(2.0, None), perpetual, mark(0.4, Some(3.3)), old.clone(), old], (100, 45));
        assert_eq!(t.matches("마지막 가격으로").count(), 1, "{t}");
        assert!(t.contains("\n4,5  * "), "{t}");
        for want in ["곡선 위 만기 자리만", "영구채", "놓지 못했습니다", "곡선 밖이라", "3.300%*"]
        {
            assert!(t.contains(want), "{want}\n{t}");
        }
        // 수익률이 없는 종목은 곡선에, 영구채는 어디에도 놓지 않는다
        let g = rows(&t).concat();
        assert!(g.contains('1') && !g.contains('2') && g.contains('3') && g.contains('4'), "{t}");
    }
}
