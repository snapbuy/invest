//! 점자 문자로 꺾은선 그리기: 한 칸에 가로 2 × 세로 4 점

/// `values`를 `lo`~`hi` 범위로 폭 `w`칸, 높이 `h`줄에 그린다. 값은 `2 * w`개 이하여야 하고, 반환은
/// [줄][칸] 글자(빈 칸은 공백)와 값마다의 가로 칸
pub fn line(values: &[f64], lo: f64, hi: f64, w: usize, h: usize) -> (Vec<Vec<char>>, Vec<usize>) {
    let (dw, dh) = (w * 2, h * 4);
    let n = values.len();
    let x_of = |i: usize| if n <= 1 { 0 } else { (i * (dw - 1) / (n - 1)).min(dw - 1) };
    let y_of = |p: f64| ((((p - lo) / (hi - lo)) * (dh as f64 - 1.0)).round().max(0.0) as usize).min(dh - 1);
    let mut bits = vec![vec![0u8; w]; h];
    let mut dot = |x: usize, y: usize| {
        let top = dh - 1 - y; // 위에서부터
        const B: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
        bits[top / 4][x / 2] |= B[top % 4][x % 2];
    };
    let pts: Vec<(i64, i64)> = values.iter().enumerate().map(|(i, &v)| (x_of(i) as i64, y_of(v) as i64)).collect();
    if n == 1 {
        dot(pts[0].0 as usize, pts[0].1 as usize);
    }
    for p in pts.windows(2) {
        // 브레젠험 직선
        let ((mut x0, mut y0), (x1, y1)) = (p[0], p[1]);
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let mut err = dx + dy;
        loop {
            dot(x0 as usize, y0 as usize);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }
    let glyph = |b: u8| if b == 0 { ' ' } else { char::from_u32(0x2800 + b as u32).unwrap_or(' ') };
    let cells = bits.iter().map(|row| row.iter().map(|&b| glyph(b)).collect()).collect();
    (cells, (0..n).map(|i| x_of(i) / 2).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_from_corner_to_corner() {
        let (g, xs) = line(&[0.0, 1.0], 0.0, 1.0, 2, 1);
        assert_eq!(g, [['⡠', '⠊']]);
        assert_eq!(xs, [0, 1]);
        assert_eq!(line(&[1.0], 0.0, 1.0, 1, 1).0, [['⠁']]);
        assert!(line(&[], 0.0, 1.0, 2, 1).0[0].iter().all(|c| *c == ' '));
    }
}
