//! 기간마다 세로 막대를 세우는 그래프. `eps chart`·`per chart`와 재무 명령의 `chart`가 같이 쓴다

use crate::text::{pad, vis_w};

/// 왼쪽 줄 이름 폭과 기간 하나의 폭
pub const LABEL_W: usize = 13;
pub const COL_W: usize = 11;
const EIGHTHS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const RST: &str = "\x1b[0m";

pub struct Bar {
    pub value: f64,
    /// 막대를 채울 글자. '█'만 한 줄보다 작은 높이를 나눠 그린다
    pub fill: char,
    /// ANSI 색. 빈 문자열이면 색 없음
    pub color: &'static str,
    /// 막대 끝에 적을 글자. 기간마다 막대가 하나일 때만 쓴다
    pub tip: Option<String>,
}

pub fn center(s: &str, w: usize) -> String {
    let left = w.saturating_sub(vis_w(s)) / 2;
    pad(&format!("{}{s}", " ".repeat(left)), w)
}

/// 기간(`groups`)마다 막대들을 나란히 그린다. 양수는 0선 위로, 음수는 아래로 뻗는다.
/// 가장 큰 값과 가장 작은 값(0 포함) 사이가 `height`줄이고, 값이 없는 막대 자리는 비워 둔다
pub fn columns(groups: &[Vec<Option<Bar>>], height: usize) -> String {
    let values = || groups.iter().flatten().flatten().map(|b| b.value);
    let (hi, lo) = (values().fold(0.0, f64::max), -values().fold(0.0, f64::min));
    // 한 줄을 8칸으로 나눈 길이. 0이 아닌 값은 한 칸이라도 그린다
    let len = |v: f64| {
        let n = if hi + lo > 0.0 { (v.abs() / (hi + lo) * (height * 8) as f64).round() as usize } else { 0 };
        n.max(usize::from(v != 0.0))
    };
    let bars = groups.iter().map(Vec::len).max().unwrap_or(1);
    let width = match bars {
        0 | 1 => 5,
        2 => 4,
        3 => 3,
        _ => 2,
    };
    let side = COL_W.saturating_sub(width * bars);
    // 0선에서 `r`번째 줄(0부터)의 한 기간
    let cell = |group: &[Option<Bar>], r: usize, above: bool| {
        let mut out = String::new();
        for b in group {
            let Some(b) = b.as_ref().filter(|b| (b.value >= 0.0) == above) else {
                out += &" ".repeat(width);
                continue;
            };
            let n = len(b.value);
            let end = n.div_ceil(8);
            if let (true, Some(tip)) = (r == end, &b.tip) {
                return center(tip, COL_W);
            }
            if r >= end {
                out += &" ".repeat(width);
                continue;
            }
            let part = (n - r * 8).min(8);
            let c = match b.fill {
                '█' if above => EIGHTHS[part - 1],
                // 아래로 자라는 1/8 글자는 없어 반 칸까지만 나눈다
                '█' if part <= 4 => '▀',
                fill => fill,
            };
            let text = c.to_string().repeat(width);
            out += &if b.color.is_empty() { text } else { format!("{}{text}{RST}", b.color) };
        }
        format!("{}{out}{}", " ".repeat(side / 2), " ".repeat(side - side / 2))
    };
    let mut out = String::new();
    let mut line = |cells: String| {
        // 모두 적자면 0선 위에 그릴 것이 없다
        if !cells.trim().is_empty() {
            out += &format!("{}{}\n", " ".repeat(LABEL_W), cells.trim_end());
        }
    };
    for r in (0..=len(hi).div_ceil(8)).rev() {
        line(groups.iter().map(|g| cell(g, r, true)).collect());
    }
    line("─".repeat(COL_W * groups.len()));
    if lo > 0.0 {
        for r in 0..=len(lo).div_ceil(8) {
            line(groups.iter().map(|g| cell(g, r, false)).collect());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(value: f64, fill: char) -> Option<Bar> {
        Some(Bar { value, fill, color: "", tip: None })
    }

    #[test]
    fn groups_share_one_scale() {
        let t = columns(&[vec![bar(4.0, '█'), bar(-2.0, '▓')], vec![None, bar(2.0, '▓')]], 6);
        let left = " ".repeat(LABEL_W + 1);
        let want = [
            format!("{left}████"),
            format!("{left}████"),
            format!("{left}████{}▓▓▓▓", " ".repeat(11)),
            format!("{left}████{}▓▓▓▓", " ".repeat(11)),
            format!("{}{}", " ".repeat(LABEL_W), "─".repeat(22)),
            format!("{left}    ▓▓▓▓"),
            format!("{left}    ▓▓▓▓"),
        ];
        assert_eq!(t.lines().collect::<Vec<_>>(), want, "{t}");
    }

    #[test]
    fn small_and_zero_values() {
        let t = columns(&[vec![bar(1000.0, '█')], vec![bar(0.1, '█')], vec![bar(0.0, '█')]], 4);
        // 아주 작은 값도 한 칸은 보이고 0은 막대가 없다
        assert_eq!(t.matches('▁').count(), 5, "{t}");
        assert_eq!(columns(&[vec![bar(0.0, '█')]], 4).lines().count(), 1);
    }
}
