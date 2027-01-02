//! GARCH(1,1): 크게 움직인 다음 날도 크게 움직이기 쉽다는 성질로 앞으로의 변동성을 예상한다
//!
//! 내일의 분산 = ω + α × 오늘 등락² + β × 오늘의 분산. 하루 등락의 평균은 0으로 보고, 급등락이 잦으므로 t분포로 추정한다.
//! 국내·미국 11종목의 2016~2026년 일봉으로 20거래일 뒤까지의 변동성을 견줘 보니, 예측 오차(QLIKE)가 최근 20일 변동성을
//! 그대로 쓸 때보다 약 26% 작았다.

use tossinvest_core::candle::Candle;

use crate::anova::ln_gamma;

/// 추정에 필요한 최소 등락 수
pub const MIN_RETURNS: usize = 500;
/// α+β의 상한. 1이면 평소 수준으로 되돌아가지 않는다
const MAX_PERSISTENCE: f64 = 0.9999;
/// t분포 자유도의 하한 (2 이하면 분산이 없음)
const MIN_NU: f64 = 2.05;

#[derive(Clone, Debug, PartialEq)]
pub struct Garch {
    /// 로그수익률 기준
    pub omega: f64,
    pub alpha: f64,
    pub beta: f64,
    /// t분포 자유도
    pub nu: f64,
    /// 날마다의 분산. 그날 등락을 보기 전의 값이라 입력한 등락과 길이가 같다
    pub vars: Vec<f64>,
    /// 마지막 등락 다음 날의 분산
    pub next: f64,
}

/// 종가끼리의 로그수익률 (오래된 봉이 먼저)
pub fn log_returns(cs: &[Candle]) -> Vec<f64> {
    cs.windows(2).filter(|w| w[0].c > 0.0 && w[1].c > 0.0).map(|w| (w[1].c / w[0].c).ln()).collect()
}

/// 첫날의 분산: 처음 75일 등락²의 평균 (앞쪽에 더 큰 가중)
fn first_var(r: &[f64]) -> f64 {
    let (mut sum, mut weight, mut w) = (0.0, 0.0, 1.0);
    for x in r.iter().take(75) {
        sum += w * x * x;
        weight += w;
        w *= 0.94;
    }
    sum / weight
}

/// 최적화 변수 → (ω, α, β, ν). 어떤 값이 와도 허용 범위 안이 된다
fn params(x: &[f64; 4]) -> (f64, f64, f64, f64) {
    let unit = |v: f64| 1.0 / (1.0 + (-v).exp());
    let persistence = MAX_PERSISTENCE * unit(x[1]);
    let alpha = persistence * unit(x[2]);
    (x[0].exp(), alpha, persistence - alpha, MIN_NU + x[3].exp())
}

/// t분포 음의 로그우도
fn loss(r: &[f64], v0: f64, x: &[f64; 4]) -> f64 {
    let (omega, alpha, beta, nu) = params(x);
    let (mut v, mut sum) = (v0, 0.0);
    for e in r {
        let e2 = e * e;
        sum += v.ln() + (nu + 1.0) * (e2 / (v * (nu - 2.0))).ln_1p();
        v = omega + alpha * e2 + beta * v;
    }
    let constant = ln_gamma((nu + 1.0) / 2.0) - ln_gamma(nu / 2.0) - 0.5 * (std::f64::consts::PI * (nu - 2.0)).ln();
    let out = 0.5 * sum - r.len() as f64 * constant;
    if out.is_finite() {
        out
    } else {
        f64::INFINITY
    }
}

/// 넬더–미드 방법으로 f가 가장 작은 곳을 찾는다
fn minimize(f: impl Fn(&[f64; 4]) -> f64, start: [f64; 4], step: f64) -> ([f64; 4], f64) {
    let mut s: Vec<([f64; 4], f64)> = (0..5)
        .map(|i| {
            let mut x = start;
            if i > 0 {
                x[i - 1] += step;
            }
            (x, f(&x))
        })
        .collect();
    for _ in 0..600 {
        s.sort_by(|a, b| a.1.total_cmp(&b.1));
        if s[4].1 - s[0].1 < 1e-7 {
            break;
        }
        let mid: [f64; 4] = std::array::from_fn(|k| s[..4].iter().map(|p| p.0[k]).sum::<f64>() / 4.0);
        let worst = s[4];
        // 가장 나쁜 점을 가운데 너머로 t배 옮긴 점
        let at = |t: f64| {
            let x: [f64; 4] = std::array::from_fn(|k| mid[k] + t * (mid[k] - worst.0[k]));
            (x, f(&x))
        };
        let flip = at(1.0);
        s[4] = if flip.1 < s[0].1 {
            let far = at(2.0);
            if far.1 < flip.1 {
                far
            } else {
                flip
            }
        } else if flip.1 < s[3].1 {
            flip
        } else {
            let near = if flip.1 < worst.1 { at(0.5) } else { at(-0.5) };
            if near.1 < worst.1.min(flip.1) {
                near
            } else {
                let best = s[0].0;
                for p in &mut s[1..] {
                    p.0 = std::array::from_fn(|k| best[k] + 0.5 * (p.0[k] - best[k]));
                    p.1 = f(&p.0);
                }
                continue;
            }
        };
    }
    s.sort_by(|a, b| a.1.total_cmp(&b.1));
    s[0]
}

/// 로그수익률(오래된 것이 먼저)에 맞춘 모형. [`MIN_RETURNS`]보다 적거나 거의 움직이지 않았으면 None
pub fn fit(returns: &[f64]) -> Option<Garch> {
    if returns.len() < MIN_RETURNS {
        return None;
    }
    // 등락이 0인 날이 절반을 넘으면(오래 거래 정지된 종목 등) 추정이 뜻이 없다
    let moved = returns.iter().filter(|r| **r != 0.0).count();
    let scale = (returns.iter().map(|r| r * r).sum::<f64>() / returns.len() as f64).sqrt();
    if moved * 2 < returns.len() || !scale.is_finite() {
        return None;
    }
    // 분산이 1 근처가 되게 맞춰 두면 종목이 달라도 같은 출발점을 쓸 수 있다
    let r: Vec<f64> = returns.iter().map(|x| x / scale).collect();
    let v0 = first_var(&r).max(1e-3);
    let f = |x: &[f64; 4]| loss(&r, v0, x);
    let logit = |p: f64| (p / (1.0 - p)).ln();
    let mut start = ([0.0; 4], f64::INFINITY);
    for persistence in [0.7, 0.9, 0.97, 0.99] {
        for alpha in [0.03, 0.08, 0.15] {
            let x = [
                f64::ln(1.0 - persistence),
                logit(persistence / MAX_PERSISTENCE),
                logit(alpha / persistence),
                f64::ln(6.0 - MIN_NU),
            ];
            let y = f(&x);
            if y < start.1 {
                start = (x, y);
            }
        }
    }
    // 한 번 멈춘 곳에서 다시 넓게 시작해, 일찍 쪼그라들어 멈춘 경우를 피한다
    let (x, _) = minimize(f, start.0, 0.5);
    let (x, y) = minimize(f, x, 0.3);
    if !y.is_finite() {
        return None;
    }
    let (omega, alpha, beta, nu) = params(&x);
    let mut v = v0;
    let mut vars = Vec::with_capacity(r.len());
    for e in &r {
        vars.push(v * scale * scale);
        v = omega + alpha * e * e + beta * v;
    }
    Some(Garch { omega: omega * scale * scale, alpha, beta, nu, vars, next: v * scale * scale })
}

impl Garch {
    /// 하루 등락 `e`를 겪은 뒤 다음 날의 분산
    pub fn step(&self, var: f64, e: f64) -> f64 {
        self.omega + self.alpha * e * e + self.beta * var
    }

    /// 앞으로 `days`거래일 동안 하루 변동성의 예상 (로그수익률 표준편차. 날마다의 분산을 평균한 값)
    pub fn ahead(&self, days: usize) -> f64 {
        let (mut v, mut sum) = (self.next, 0.0);
        for _ in 0..days {
            sum += v;
            v = self.omega + (self.alpha + self.beta) * v;
        }
        (sum / days.max(1) as f64).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::montecarlo::Rng;

    /// 정해진 계수로 만든 등락
    fn made(n: usize, seed: u64, omega: f64, alpha: f64, beta: f64) -> Vec<f64> {
        let mut rng = Rng(seed);
        let mut v = omega / (1.0 - alpha - beta);
        (0..n)
            .map(|_| {
                let e = v.sqrt() * rng.normal();
                v = omega + alpha * e * e + beta * v;
                e
            })
            .collect()
    }

    #[test]
    fn recovers_known_parameters() {
        let g = fit(&made(8000, 5, 4e-6, 0.08, 0.90)).unwrap();
        assert!((g.alpha - 0.08).abs() < 0.02 && (g.beta - 0.90).abs() < 0.03, "{} {}", g.alpha, g.beta);
        // 오래 지나면 평소 변동성 √(ω/(1-α-β)) = 1.41%로 되돌아간다
        assert!((g.ahead(5000) - 0.01414).abs() < 0.0015, "{}", g.ahead(5000));
        assert!(g.nu > 15.0, "정규분포로 만든 등락: {}", g.nu);
    }

    #[test]
    fn matches_python_arch() {
        // tests/garch_returns.txt: t분포로 만든 등락 1500개. 기댓값은 파이썬 arch 9의 GARCH(1,1), 평균 0, t분포
        let r: Vec<f64> =
            include_str!("../tests/garch_returns.txt").lines().map(|l| l.trim().parse::<f64>().unwrap()).collect();
        let g = fit(&r).unwrap();
        let want: Vec<f64> =
            include_str!("../tests/garch_expected.txt").split_whitespace().map(|x| x.parse().unwrap()).collect();
        let got = [g.alpha, g.beta, g.nu, g.next.sqrt(), g.ahead(20)];
        for ((g, w), tol) in got.iter().zip(&want).zip([0.03, 0.03, 0.05, 0.01, 0.01]) {
            assert!((g / w - 1.0).abs() < tol, "{got:?}\n{want:?}");
        }
    }

    #[test]
    fn forecast_rises_after_a_shock_and_fades() {
        let mut r = made(1000, 7, 4e-6, 0.08, 0.90);
        let calm = fit(&r).unwrap().ahead(20);
        r.extend([0.06, -0.07, 0.05]);
        let g = fit(&r).unwrap();
        assert!(g.ahead(20) > calm * 1.5, "{} {calm}", g.ahead(20));
        assert!(g.ahead(20) < g.ahead(1) && g.ahead(250) < g.ahead(20));
        assert!((g.step(g.vars[999], r[999]) - g.vars[1000]).abs() < 1e-12);
        assert_eq!(g.vars.len(), r.len());
    }

    #[test]
    fn rejects_short_or_flat_history() {
        let r = made(MIN_RETURNS, 1, 4e-6, 0.08, 0.90);
        assert!(fit(&r).is_some() && fit(&r[1..]).is_none());
        assert!(fit(&[0.0; 800]).is_none());
        let halted: Vec<f64> = r.iter().copied().chain([0.0; 600]).collect();
        assert!(fit(&halted).is_none());
    }
}
