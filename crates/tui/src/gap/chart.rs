//! `toss-ticker gap chart`: 종목마다 시가 갭의 확률 분포. 0의 왼쪽(파랑)이 내려서, 오른쪽(빨강)이 올라서 시작할 확률

use tossinvest_analytics::gap::{pct, Dist};
use tossinvest_analytics::histo::nice;
use tossinvest_core::symbol::fmt_price;

use super::{chance, footer, guess, heading, sign, signed, Line, Screen};
use crate::text::{pad, short};

/// 그림 하나의 반쪽(0의 왼쪽이나 오른쪽) 칸 수와 그림 사이 간격
const MIN_HALF: usize = 15;
const MAX_HALF: usize = 24;
const SPACE: usize = 3;
/// 한 줄에 놓는 그림 수의 최대
const MAX_ACROSS: usize = 4;
const HEIGHT: usize = 8;
/// 눈금 숫자 하나에 필요한 칸 수
const TICK_W: f64 = 7.0;
/// 가로축 밖으로 나가도 되는 양쪽 꼬리의 확률
const TAIL: f64 = 0.005;
/// 가로축의 최대 범위(%). 국내 가격제한폭
const LIMIT: f64 = 30.0;
const BLOCKS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// 갭이 `a`~`b`%일 확률
fn mass(d: &Dist, a: f64, b: f64) -> f64 {
    let log = |p: f64| 100.0 * (1.0 + p / 100.0).ln();
    d.below(log(b)) - d.below(log(a))
}

/// 모든 그림이 같이 쓰는 가로축 범위(±%): 양쪽 꼬리만 빼고 모두 보이게
fn span(lines: &[Line]) -> f64 {
    let fits = |r: f64| lines.iter().all(|l| mass(&l.forecast.dist, -r, r) >= 1.0 - 2.0 * TAIL);
    (2..=60).map(|i| i as f64 / 2.0).find(|r| fits(*r)).unwrap_or(LIMIT)
}

/// 폭이 `2 × half + 1`칸인 줄의 `at`번째 칸을 가운데로 글자를 놓는다
fn place(row: &mut [char], at: usize, text: &str) {
    let from = at.saturating_sub(text.chars().count() / 2);
    for (c, t) in row.iter_mut().skip(from).zip(text.chars()) {
        *c = t;
    }
}

/// 종목 하나의 그림. `cells`는 칸마다의 확률, `top`은 모든 그림에서 가장 큰 칸
fn panel(l: &Line, opened: bool, cells: &[f64], top: f64, range: f64, color: bool) -> Vec<String> {
    let col = |c: &'static str| if color { c } else { "" };
    let (bold, dim, rst) = (col("\x1b[1m"), col("\x1b[2m"), col("\x1b[0m"));
    let half = cells.len() / 2;
    let width = 2 * half + 1;
    let f = &l.forecast;
    let paint = |v: f64, t: &str| format!("{}{t}{rst}", col(sign(v)));
    let real = l.open.filter(|_| opened).map(|o| (o / l.prev - 1.0) * 100.0);
    let gap = pct(f.gap);
    let up = chance(f.dist.up());
    let down = paint(-1.0, &format!("내릴 확률 {}%", 100 - up));
    let rise = paint(1.0, &format!("오를 확률 {up}%"));
    let mut out = vec![
        format!("{bold}{}{rst} {dim}{}{rst}", short(&l.name, width - 7), l.code),
        format!("예상 {} ({})", paint(gap, &signed(gap)), fmt_price(guess(l), true)),
        format!("80% 범위 {} ~ {}", signed(pct(f.low)), signed(pct(f.high))),
        format!("{down}  {rise}"),
    ];
    if opened {
        out.push(match real {
            Some(v) => format!("실제 {bold}{}{rst} ▲", paint(v, &signed(v))),
            None => "실제 시가는 아직 없음".into(),
        });
    }
    let height = |m: f64| (m / top * (HEIGHT * 8) as f64).round() as usize;
    for r in (0..HEIGHT).rev() {
        let side = |cells: &[f64]| -> String {
            cells.iter().map(|m| BLOCKS[height(*m).saturating_sub(r * 8).min(8)]).collect()
        };
        out.push(format!("{}│{}", paint(-1.0, &side(&cells[..half])), paint(1.0, &side(&cells[half..]))));
    }
    // 0은 가운데 칸, 그 밖의 값은 그 값이 들어 있는 막대의 칸
    let at = |v: f64| {
        let n = ((v.abs() / range * half as f64).floor() as usize).min(half - 1) + 1;
        match v {
            0.0 => half,
            v if v < 0.0 => half - n,
            _ => half + n,
        }
    };
    let mut axis = vec!['─'; width];
    let mut ticks = vec![' '; width];
    let step = nice(range * TICK_W / half as f64);
    place(&mut axis, half, "┴");
    place(&mut ticks, half, "0");
    for k in (1..).map(|k| k as f64 * step).take_while(|v| *v < range) {
        for v in [-k, k] {
            place(&mut axis, at(v), "┴");
            place(&mut ticks, at(v), &format!("{v:+}"));
        }
    }
    if let Some(v) = real {
        place(&mut axis, at(v), "▲");
    }
    out.push(axis.into_iter().collect());
    out.push(format!("{dim}{}{rst}", ticks.into_iter().collect::<String>()));
    out
}

pub fn render(s: &Screen, color: bool, width: usize) -> String {
    let col = |c: &'static str| if color { c } else { "" };
    let (dim, rst) = (col("\x1b[2m"), col("\x1b[0m"));
    let across = ((width + SPACE) / (2 * MIN_HALF + 1 + SPACE)).clamp(1, MAX_ACROSS.min(s.lines.len().max(1)));
    let half = (((width + SPACE) / across).saturating_sub(SPACE + 1) / 2).clamp(MIN_HALF, MAX_HALF);
    let range = span(&s.lines);
    let edge = |i: usize| (i as f64 / half as f64 - 1.0) * range;
    let cells: Vec<Vec<f64>> =
        s.lines.iter().map(|l| (0..2 * half).map(|i| mass(&l.forecast.dist, edge(i), edge(i + 1))).collect()).collect();
    let top = cells.iter().flatten().copied().fold(f64::MIN_POSITIVE, f64::max);
    let opened = s.opened.is_some();
    let panels: Vec<Vec<String>> =
        s.lines.iter().zip(&cells).map(|(l, c)| panel(l, opened, c, top, range, color)).collect();
    let mut out = heading(s, color);
    for row in panels.chunks(across) {
        out.push('\n');
        for i in 0..row[0].len() {
            let line: Vec<String> = row.iter().map(|p| pad(&p[i], 2 * half + 1 + SPACE)).collect();
            out += line.concat().trim_end();
            out.push('\n');
        }
    }
    out.push('\n');
    out += &format!(
        "{dim}가로는 전날 종가 대비 시가 갭(%), 파랑은 내려서, 빨강은 올라서 시작. 색칠한 넓이가 확률\n\
         전날 종가와 똑같이 시작하는 날(열에 하나쯤)은 빼고 본 확률입니다{rst}\n"
    );
    out + &footer(s, color)
}

#[cfg(test)]
mod tests {
    use super::super::tests::screen;
    use super::*;
    use crate::text::vis_w;

    #[test]
    fn area_is_the_probability() {
        let s = screen(None, None);
        let t = render(&s, false, 80);
        // 한 줄에 두 종목. 막대 줄의 칸은 모두 0선(│)으로 나뉜다
        let bars: Vec<&str> = t.lines().filter(|l| l.contains('│')).collect();
        assert_eq!(bars.len(), HEIGHT, "{t}");
        let area = |i: usize| -> usize {
            let cells = bars.iter().flat_map(|l| l.split('│').nth(i));
            cells.flat_map(str::chars).filter_map(|c| BLOCKS.iter().position(|b| *b == c)).sum()
        };
        let up = s.lines[0].forecast.dist.up();
        // 첫 그림의 오른쪽 칸에는 둘째 그림의 왼쪽이 붙어 있다. 두 종목의 분포가 같으므로 빼면 된다
        let (left, right) = (area(0) as f64, (area(1) - area(0)) as f64);
        assert!((right / (left + right) - up).abs() < 0.02, "{left} {right} {up}\n{t}");
        let p = chance(up);
        assert!(t.contains(&format!("내릴 확률 {}%  오를 확률 {p}%", 100 - p)) && p > 60, "{t}");
        assert!(!t.contains('▲') && !t.contains('\x1b') && t.contains("000001 제외"), "{t}");
    }

    #[test]
    fn panels_fit_the_width() {
        let s = screen(Some("2027-01-04"), Some(101_000.0));
        for w in [40, 72, 100, 200] {
            let t = render(&s, true, w);
            assert!(t.lines().filter(|l| l.contains(['│', '┴'])).all(|l| vis_w(l) <= w), "{w}\n{t}");
            assert_eq!(t.matches("\x1b[1m삼성전자").count(), 1, "{t}");
        }
        let t = render(&s, false, 100);
        assert!(t.contains("실제 +1.00% ▲") && t.contains("실제 시가는 아직 없음"), "{t}");
        assert_eq!(t.lines().filter(|l| l.contains('┴') && l.contains('▲')).count(), 1, "{t}");
    }
}
