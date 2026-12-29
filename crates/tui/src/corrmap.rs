//! 상관계수 행렬을 색으로 칠한 히트맵 그리기 (`toss-ticker corl map`). 옵션과 종목 순서는 `covcorl`이 정한다
//!
//! 터미널 배경색을 알 수 없으므로 칸마다 배경과 글자 색을 함께 정한다. 24비트 색을 못 그리는 터미널이 있어 256색만 쓴다.

use std::collections::HashMap;

use crate::text::{clip, pad, rpad};

/// 행 제목: 번호, 종목명, 코드의 표시 폭
const NO_W: usize = 4;
const NAME_W: usize = 17;
const CODE_W: usize = 7;
const HEAD_W: usize = NO_W + NAME_W + CODE_W;
/// 숫자를 적는 칸(" 0.85", "-0.85")과 색만 칠하는 칸의 폭. 글자는 세로가 두 배쯤 길어 2칸이면 정사각형에 가깝다
const WIDE: usize = 5;
const SMALL: usize = 2;
/// 색만 칠할 때 열 번호를 적는 간격
const TICK: usize = 5;

/// 색 단계의 아래 경계(절댓값). 가운데 0.5는 묶음을 나누는 기준(`cluster::MIN_CORR`)과 같다
const STEPS: [f64; 5] = [0.1, 0.3, 0.5, 0.7, 0.9];
const RED: [u8; 5] = [52, 88, 124, 160, 203];
const BLUE: [u8; 5] = [17, 18, 26, 33, 75];
const NEUTRAL: u8 = 236;

/// 값 → 배경색(256색 번호). 0에 가까우면 회색, +는 빨강, -는 파랑이고 `steps`의 뒤 단계일수록 밝다
pub(crate) fn shade(v: f64, steps: &[f64; 5]) -> u8 {
    // 칸에 적는 숫자와 색이 어긋나지 않게(0.0996은 0.10) 같은 자리에서 반올림한다
    let v = (v * 100.0).round() / 100.0;
    match steps.iter().rposition(|&s| v.abs() >= s) {
        None => NEUTRAL,
        Some(k) if v > 0.0 => RED[k],
        Some(k) => BLUE[k],
    }
}

pub(crate) fn paint(text: &str, bg: u8) -> String {
    // 밝은 칸은 검은 글자, 어두운 칸은 흰 글자
    let fg = if matches!(bg, 203 | 33 | 75) { 16 } else { 255 };
    format!("\x1b[48;5;{bg};38;5;{fg}m{text}\x1b[0m")
}

/// 색 단계를 늘어놓은 막대
pub(crate) fn legend(steps: &[f64; 5]) -> String {
    let minus = steps.iter().zip(BLUE).rev().map(|(s, c)| paint(&format!(" -{s:.1} "), c));
    let plus = steps.iter().zip(RED).map(|(s, c)| paint(&format!(" +{s:.1} "), c));
    minus.chain([paint("  0  ", NEUTRAL)]).chain(plus).collect()
}

/// 히트맵과 범례. `corr`는 `codes`와 같은 순서. 폭이 모자라면 숫자를 빼고, 그래도 넘으면 열을 나눠 이어 그린다.
/// 색을 못 쓰면(파이프, NO_COLOR) 숫자를 늘 적는다
pub fn render(
    codes: &[&str],
    names: &HashMap<String, String>,
    corr: &[Vec<Option<f64>>],
    width: usize,
    color: bool,
) -> String {
    let col = |c: &'static str| if color { c } else { "" };
    let (b, d, r) = (col("\x1b[1m"), col("\x1b[2m"), col("\x1b[0m"));
    let room = width.saturating_sub(HEAD_W);
    let wide = !color || codes.len() * WIDE <= room;
    let cell_w = if wide { WIDE } else { SMALL };
    let fit = (room / cell_w).max(1);
    // 열 번호가 5칸마다 있으므로 나눌 때도 그 배수에서 끊는다
    let per = if wide || fit < TICK { fit } else { fit / TICK * TICK };
    let idx: Vec<usize> = (0..codes.len()).collect();
    let blocks: Vec<String> = idx
        .chunks(per)
        .map(|js| {
            let nums: String = if wide {
                js.iter().map(|j| rpad(&(j + 1).to_string(), WIDE)).collect()
            } else {
                let ticks = js.iter().filter(|&j| (j + 1) % TICK == 0);
                ticks.map(|j| rpad(&(j + 1).to_string(), TICK * SMALL)).collect()
            };
            let mut out = format!("{b}{}{}{}{nums}{r}\n", pad("", NO_W), pad("종목", NAME_W), pad("코드", CODE_W));
            for (i, code) in codes.iter().enumerate() {
                let name = clip(names.get(*code).map_or("", |s| s.trim()), NAME_W - 1);
                let no = rpad(&(i + 1).to_string(), NO_W - 1);
                out += &format!("{d}{no}{r} {}{}", pad(&name, NAME_W), pad(code, CODE_W));
                for &j in js {
                    out += &match corr[i][j] {
                        // 자기 자신은 늘 1이라 칠하지 않는다
                        _ if i == j => format!("{d}{}{r}", rpad("·", cell_w)),
                        None => rpad("-", cell_w),
                        Some(v) => {
                            let text = if wide { rpad(&format!("{v:.2}"), WIDE) } else { " ".repeat(SMALL) };
                            if color {
                                paint(&text, shade(v, &STEPS))
                            } else {
                                text
                            }
                        }
                    };
                }
                out.push('\n');
            }
            out
        })
        .collect();
    let mut out = blocks.join("\n");
    if color {
        out += &format!("\n반대로 {} 같이 움직임\n", legend(&STEPS));
        if !wide {
            let need = HEAD_W + codes.len() * WIDE;
            out += &format!("{d}창 폭이 {need}칸 이상이면 칸마다 숫자도 적습니다 (지금 {width}칸){r}\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::vis_w;

    fn square(n: usize, v: f64) -> Vec<Vec<Option<f64>>> {
        (0..n).map(|i| (0..n).map(|j| Some(if i == j { 1.0 } else { v })).collect()).collect()
    }

    #[test]
    fn shade_follows_sign_and_strength() {
        assert_eq!([0.0, 0.094, -0.094].map(|v| shade(v, &STEPS)), [NEUTRAL; 3]);
        assert_eq!([0.0996, 0.49, 0.5, 0.89, 1.0].map(|v| shade(v, &STEPS)), [52, 88, 124, 160, 203]);
        assert_eq!([-0.1, -0.3, -0.5, -0.7, -0.95].map(|v| shade(v, &STEPS)), BLUE);
    }

    #[test]
    fn numbers_when_wide_and_colors_only_when_narrow() {
        let names = HashMap::from([("005930".to_string(), "삼성전자".to_string())]);
        let codes = ["005930", "NVDA", "KO"];
        let full = HEAD_W + 3 * WIDE;
        let t = render(&codes, &names, &square(3, -0.72), full, true);
        assert!(t.contains("삼성전자") && t.contains("\x1b[48;5;33;38;5;16m-0.72\x1b[0m"), "{t}");
        assert!(!t.contains("1.00") && !t.contains("창 폭"), "{t}");
        // 한 칸만 모자라도 숫자를 빼고 색만 칠한다
        let t = render(&codes, &names, &square(3, -0.72), full - 1, true);
        assert!(
            !t.contains("0.72") && t.contains("\x1b[48;5;33;38;5;16m  \x1b[0m") && t.contains("창 폭이 43칸"),
            "{t}"
        );
        // 색이 없으면 좁아도 숫자로, 범례 없이
        let t = render(&codes, &names, &square(3, -0.72), full - 1, false);
        assert!(t.contains("-0.72") && !t.contains('\x1b') && !t.contains("같이 움직임"), "{t}");
    }

    #[test]
    fn narrow_map_splits_columns_and_numbers_them() {
        let codes: Vec<String> = (0..23).map(|i| format!("T{i}")).collect();
        let codes: Vec<&str> = codes.iter().map(String::as_str).collect();
        let width = HEAD_W + 12 * SMALL;
        let t = render(&codes, &HashMap::new(), &square(23, 0.4), width, true);
        let heads: Vec<&str> = t.lines().filter(|l| l.contains("종목")).collect();
        assert_eq!(heads.len(), 3, "{t}"); // 10 + 10 + 3
        assert!(heads[0].ends_with("5        10\x1b[0m") && heads[1].ends_with("15        20\x1b[0m"), "{heads:?}");
        let rows = t.lines().filter(|l| l.contains("48;5;88") && !l.contains("반대로"));
        assert!(rows.clone().count() == 69 && rows.clone().all(|l| vis_w(l) <= width), "{t}");
        // 변동이 없는 종목은 값이 없다
        let mut c = square(2, 0.4);
        c[0][1] = None;
        assert!(render(&codes[..2], &HashMap::new(), &c, 200, true).contains("    -\n"));
    }
}
