//! ROE와 PBR의 평균적인 관계: ln(PBR) = a + b × ROE 를 최소제곱으로 맞춘다
//!
//! PBR은 0.3배와 30배가 함께 나오므로 로그로 본다. 그래야 비싼 종목 몇 개가 선을 통째로 끌어올리지 않는다.

/// 선을 그을 만한 가장 적은 종목 수
pub const MIN_POINTS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    a: f64,
    b: f64,
    /// 종목마다 다른 PBR(로그) 중 ROE로 설명되는 비율
    pub r2: f64,
    pub n: usize,
}

impl Fit {
    /// (ROE %, PBR 배) 점들. 점이 적거나 ROE가 모두 같으면 None
    pub fn of(points: &[(f64, f64)]) -> Option<Self> {
        let n = points.len();
        if n < MIN_POINTS {
            return None;
        }
        let mean = |f: fn(&(f64, f64)) -> f64| points.iter().map(f).sum::<f64>() / n as f64;
        let (mx, my) = (mean(|p| p.0), mean(|p| p.1.ln()));
        let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
        for (x, y) in points {
            let (dx, dy) = (x - mx, y.ln() - my);
            xx += dx * dx;
            xy += dx * dy;
            yy += dy * dy;
        }
        if xx <= 0.0 {
            return None;
        }
        let b = xy / xx;
        Some(Self { a: my - b * mx, b, r2: if yy > 0.0 { xy * xy / (xx * yy) } else { 0.0 }, n })
    }

    /// 이 ROE에서 평균적인 PBR
    pub fn pbr(&self, roe: f64) -> f64 {
        (self.a + self.b * roe).exp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_an_exact_line_and_measures_scatter() {
        let line = |x: f64| (0.2 + 0.05 * x).exp();
        let mut pts: Vec<(f64, f64)> = (1..=6).map(|i| (i as f64 * 5.0, line(i as f64 * 5.0))).collect();
        let f = Fit::of(&pts).unwrap();
        assert!((f.pbr(40.0) - line(40.0)).abs() < 1e-9 && (f.r2 - 1.0).abs() < 1e-9 && f.n == 6);
        pts[0].1 *= 10.0;
        assert!(Fit::of(&pts).unwrap().r2 < 0.5);
    }

    #[test]
    fn needs_enough_different_points() {
        assert_eq!(Fit::of(&[(1.0, 1.0); 4]), None);
        assert_eq!(Fit::of(&[(1.0, 1.0); 6]), None);
    }
}
