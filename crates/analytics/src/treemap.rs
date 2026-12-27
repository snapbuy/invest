//! 트리맵 배치: 값에 비례하는 넓이의 사각형으로 화면을 빈틈없이 나누기 (squarified, Bruls 외)

/// 글자 칸 단위의 사각형. `x1`·`y1`은 포함하지 않는다
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

impl Rect {
    pub fn w(&self) -> usize {
        self.x1 - self.x0
    }
    pub fn h(&self) -> usize {
        self.y1 - self.y0
    }
    pub fn is_empty(&self) -> bool {
        self.w() == 0 || self.h() == 0
    }
}

/// 한 줄로 놓았을 때 가장 길쭉한 칸의 가로세로 비 (1이 정사각형)
fn worst(row: &[f64], side: f64) -> f64 {
    let sum: f64 = row.iter().sum();
    let thick = sum / side;
    row.iter().map(|a| (a / thick / thick).max(thick * thick / a)).fold(0.0, f64::max)
}

/// `values`(큰 순서, 모두 양수)를 `w`×`h` 글자 칸에 나눈다. 결과는 `values` 순서.
///
/// `cell`은 글자 칸의 세로÷가로 비(보통 2)로, 눈에 정사각형에 가깝게 보이게 한다.
/// 경계를 같은 규칙으로 반올림하므로 겹치거나 비는 곳이 없고, 너무 작은 값은 빈 사각형이 된다.
pub fn layout(values: &[f64], w: usize, h: usize, cell: f64) -> Vec<Rect> {
    let total: f64 = values.iter().sum();
    if w == 0 || h == 0 || total <= 0.0 || !total.is_finite() {
        return vec![Rect::default(); values.len()];
    }
    let (right, bottom) = (w as f64, h as f64 * cell);
    let areas: Vec<f64> = values.iter().map(|v| v / total * right * bottom).collect();
    let snap = |x0: f64, y0: f64, x1: f64, y1: f64| {
        let cx = |x: f64| (x.round() as usize).min(w);
        let cy = |y: f64| ((y / cell).round() as usize).min(h);
        Rect { x0: cx(x0), y0: cy(y0), x1: cx(x1), y1: cy(y1) }
    };
    let (mut x, mut y) = (0.0, 0.0);
    let mut out = Vec::with_capacity(values.len());
    let mut i = 0;
    while i < areas.len() {
        let (rw, rh) = (right - x, bottom - y);
        let side = rw.min(rh).max(f64::MIN_POSITIVE);
        let mut n = 1;
        while i + n < areas.len() && worst(&areas[i..=i + n], side) <= worst(&areas[i..i + n], side) {
            n += 1;
        }
        let row = &areas[i..i + n];
        let last = i + n == areas.len();
        let sum: f64 = row.iter().sum();
        let mut done = 0.0;
        // 짧은 변을 따라 한 줄을 채우고, 남은 자리에서 되풀이한다
        if rw >= rh {
            let x1 = if last { right } else { x + sum / rh };
            for a in row {
                let from = y + rh * done / sum;
                done += a;
                out.push(snap(x, from, x1, y + rh * done / sum));
            }
            x = x1;
        } else {
            let y1 = if last { bottom } else { y + sum / rw };
            for a in row {
                let from = x + rw * done / sum;
                done += a;
                out.push(snap(from, y, x + rw * done / sum, y1));
            }
            y = y1;
        }
        i += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 모든 칸이 정확히 한 사각형에 속하는지
    fn covers(rs: &[Rect], w: usize, h: usize) {
        let mut seen = vec![0; w * h];
        for r in rs {
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    seen[y * w + x] += 1;
                }
            }
        }
        assert!(seen.iter().all(|&n| n == 1), "{w}x{h}: {rs:?}");
    }

    #[test]
    fn tiles_fill_the_screen_without_overlap() {
        let v: Vec<f64> = (1..=100).map(|i| 1000.0 / f64::from(i).powf(1.3)).collect();
        for (w, h) in [(120, 36), (79, 20), (200, 55), (40, 60), (1, 1)] {
            for n in [1, 2, 7, 50, 100] {
                let rs = layout(&v[..n], w, h, 2.0);
                assert_eq!(rs.len(), n);
                covers(&rs, w, h);
            }
        }
    }

    #[test]
    fn area_follows_value_and_shape_is_near_square() {
        let rs = layout(&[6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0], 120, 40, 2.0);
        for (r, v) in rs.iter().zip([6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0]) {
            let want = v / 24.0 * 4800.0;
            assert!(((r.w() * r.h()) as f64 - want).abs() < want * 0.12, "{r:?} {v}");
            let ratio = r.w() as f64 / (r.h() as f64 * 2.0);
            assert!((0.3..3.4).contains(&ratio), "{r:?}");
        }
    }

    #[test]
    fn degenerate_input_gives_empty_tiles() {
        assert!(layout(&[], 10, 10, 2.0).is_empty());
        assert!(layout(&[1.0, 2.0], 0, 10, 2.0).iter().all(Rect::is_empty));
        assert!(layout(&[0.0], 10, 10, 2.0)[0].is_empty());
    }
}
