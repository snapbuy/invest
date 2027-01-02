//! 여러 종목의 하루 평균 수익률 비교: 분산분석(ANOVA)과 시장 수익률을 공변량으로 넣은 공분산분석(ANCOVA)
//!
//! 교과서의 F 검정은 모든 관측이 서로 독립이고 분산이 같다고 가정한다. 같은 날의 수익률은 함께 움직이고 종목마다 변동성도
//! 달라 둘 다 맞지 않으므로, 제곱합 표는 그대로 내되 판정은 같은 날끼리 뺀 차이로 하는 검정(호텔링 T²)으로 한다.
//! 이 검정은 종목 사이의 상관과 서로 다른 분산을 그대로 두고 계산한다.
//!
//! 두꺼운 꼬리와 변동성 뭉침이 있는 모의 자료(귀무가설이 참, 5% 기준, 1500번)로 잘못 기각하는 비율을 재 보면 평균과 알파의
//! T² 검정은 4~6%로 맞는다. 베타는 같은 방법이면 30~40%까지 틀려, 시장이 크게 움직인 날의 오차가 더 큰 것을 반영한
//! 표준오차(HC3)로 두 종목씩 비교하고 본페로니로 보정한다(252거래일에서 4~7%, 60거래일에 종목이 많으면 13%까지).

use crate::frontier::solve;

/// F 검정 결과
#[derive(Clone, Copy, Debug)]
pub struct FTest {
    pub f: f64,
    pub df1: f64,
    pub df2: f64,
    pub p: f64,
}

impl FTest {
    fn new(f: f64, df1: f64, df2: f64) -> FTest {
        // P(F > f) = I_{df2/(df2+df1·f)}(df2/2, df1/2)
        FTest { f, df1, df2, p: inc_beta(df2 / 2.0, df1 / 2.0, df2 / (df2 + df1 * f)) }
    }
}

/// 분산분석표의 한 줄
#[derive(Clone, Copy, Debug)]
pub struct Source {
    pub ss: f64,
    pub df: f64,
}

impl Source {
    pub fn mean_square(&self) -> f64 {
        self.ss / self.df
    }

    pub fn test(&self, error: &Source) -> FTest {
        FTest::new(self.mean_square() / error.mean_square(), self.df, error.df)
    }
}

/// 추정값과 표준오차
#[derive(Clone, Copy, Debug)]
pub struct Estimate {
    pub value: f64,
    pub se: f64,
}

/// 두 종목의 차이 (`a` − `b`가 0 이상이 되는 순서). `p`는 여러 쌍을 비교한 만큼 홀름 방법으로 보정한 값
#[derive(Clone, Copy, Debug)]
pub struct Pair {
    pub a: usize,
    pub b: usize,
    pub diff: Estimate,
    pub p: f64,
}

#[derive(Debug)]
pub struct Anova {
    pub means: Vec<Estimate>,
    /// 하루 수익률의 표준편차
    pub sds: Vec<f64>,
    pub between: Source,
    pub within: Source,
    /// 같은 날끼리 비교한 검정
    pub test: FTest,
    /// 차이가 뚜렷한(p가 작은) 순서
    pub pairs: Vec<Pair>,
}

#[derive(Debug)]
pub struct Ancova {
    pub alphas: Vec<Estimate>,
    pub betas: Vec<Estimate>,
    pub market: Source,
    pub between: Source,
    /// 시장 × 종목: 베타가 서로 다른 몫
    pub slopes: Source,
    pub error: Source,
    /// 알파가 모두 같은지 (같은 날끼리 비교)
    pub alpha_test: FTest,
    pub alpha_pairs: Vec<Pair>,
    /// 첫 쌍의 p가 베타가 모두 같은지에 대한 p값이다
    pub beta_pairs: Vec<Pair>,
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// 종목별 수익률(같은 날짜끼리 맞춘 것)의 분산분석. 종목이 2개보다 적거나 날짜가 모자라거나, 완전히 똑같이 움직인 종목이 있으면 None
pub fn anova(series: &[Vec<f64>]) -> Option<Anova> {
    let (k, n) = size(series, 1)?;
    let means: Vec<f64> = series.iter().map(|s| mean(s)).collect();
    let grand = mean(&means);
    let resid: Vec<Vec<f64>> = series.iter().zip(&means).map(|(s, m)| s.iter().map(|x| x - m).collect()).collect();
    let nu = n - 1.0;
    let cov = cross(&resid, 1.0 / nu / n);
    Some(Anova {
        sds: resid.iter().map(|r| (dot(r, r) / nu).sqrt()).collect(),
        between: Source { ss: n * means.iter().map(|m| (m - grand).powi(2)).sum::<f64>(), df: k - 1.0 },
        within: Source { ss: resid.iter().map(|r| dot(r, r)).sum(), df: k * nu },
        test: all_equal(&means, &cov, nu)?,
        pairs: pairs(&means, &cov, nu),
        means: estimates(&means, &cov),
    })
}

/// 시장 수익률을 공변량으로 넣은 공분산분석. `rf`는 하루 무위험수익률(수익률과 같은 단위)로, 알파는 젠센 알파다
pub fn ancova(series: &[Vec<f64>], market: &[f64], rf: f64) -> Option<Ancova> {
    let (k, n) = size(series, 2)?;
    let mm = mean(market);
    let mc: Vec<f64> = market.iter().map(|m| m - mm).collect();
    let sxx = dot(&mc, &mc);
    if market.len() != series[0].len() || sxx <= 0.0 {
        return None;
    }
    let means: Vec<f64> = series.iter().map(|s| mean(s)).collect();
    let grand = mean(&means);
    let betas: Vec<f64> = series.iter().map(|s| dot(s, &mc) / sxx).collect();
    let common = mean(&betas);
    let resid: Vec<Vec<f64>> = series
        .iter()
        .zip(means.iter().zip(&betas))
        .map(|(s, (m, b))| s.iter().zip(&mc).map(|(y, x)| y - m - b * x).collect())
        .collect();
    let excess = mm - rf;
    let alphas: Vec<f64> = means.iter().zip(&betas).map(|(m, b)| m - rf - b * excess).collect();
    let nu = n - 2.0;
    let alpha_cov = cross(&resid, (1.0 / n + excess * excess / sxx) / nu);
    // HC3: 날마다 잔차를 (1 − 지렛값)으로 나눠 그날의 오차 크기로 쓴다
    let pull: Vec<f64> = mc.iter().map(|x| x / sxx / (1.0 - 1.0 / n - x * x / sxx)).collect();
    let weighted: Vec<Vec<f64>> = resid.iter().map(|r| r.iter().zip(&pull).map(|(e, w)| e * w).collect()).collect();
    let beta_cov = cross(&weighted, 1.0);
    Some(Ancova {
        market: Source { ss: k * common * common * sxx, df: 1.0 },
        between: Source { ss: n * means.iter().map(|m| (m - grand).powi(2)).sum::<f64>(), df: k - 1.0 },
        slopes: Source { ss: sxx * betas.iter().map(|b| (b - common).powi(2)).sum::<f64>(), df: k - 1.0 },
        error: Source { ss: resid.iter().map(|r| dot(r, r)).sum(), df: k * nu },
        alpha_test: all_equal(&alphas, &alpha_cov, nu)?,
        alpha_pairs: pairs(&alphas, &alpha_cov, nu),
        beta_pairs: pairs(&betas, &beta_cov, nu),
        alphas: estimates(&alphas, &alpha_cov),
        betas: estimates(&betas, &beta_cov),
    })
}

/// (종목 수, 날짜 수). `used`는 종목마다 추정하는 계수의 수
fn size(series: &[Vec<f64>], used: usize) -> Option<(f64, f64)> {
    let (k, n) = (series.len(), series.first()?.len());
    (k >= 2 && n > used + k && series.iter().all(|s| s.len() == n)).then_some((k as f64, n as f64))
}

/// 잔차끼리의 곱의 합 × `scale`
fn cross(resid: &[Vec<f64>], scale: f64) -> Vec<Vec<f64>> {
    resid.iter().map(|a| resid.iter().map(|b| dot(a, b) * scale).collect()).collect()
}

fn estimates(values: &[f64], cov: &[Vec<f64>]) -> Vec<Estimate> {
    values.iter().enumerate().map(|(i, &value)| Estimate { value, se: cov[i][i].sqrt() }).collect()
}

/// 추정값이 모두 같은지의 호텔링 T² 검정. `cov`는 추정값의 공분산, `nu`는 그 자유도
fn all_equal(values: &[f64], cov: &[Vec<f64>], nu: f64) -> Option<FTest> {
    let q = values.len() - 1;
    // 첫 종목과의 차이. 크기를 1로 맞춰 푼다
    let v = |i: usize, j: usize| cov[i][j] - cov[i][0] - cov[0][j] + cov[0][0];
    let sd: Vec<f64> = (1..=q).map(|i| v(i, i).sqrt()).collect();
    // 똑같이 움직인 종목
    if (1..=q).any(|i| sd[i - 1].is_nan() || sd[i - 1] <= 1e-9 * (cov[i][i] + cov[0][0]).sqrt()) {
        return None;
    }
    let d: Vec<f64> = (1..=q).map(|i| (values[i] - values[0]) / sd[i - 1]).collect();
    let m = (1..=q).map(|i| (1..=q).map(|j| v(i, j) / sd[i - 1] / sd[j - 1]).collect()).collect();
    let x = solve(m, d.iter().map(|&d| [d, 0.0]).collect())?;
    let t2: f64 = d.iter().zip(&x).map(|(d, x)| d * x[0]).sum();
    let (q, rest) = (q as f64, nu - q as f64 + 1.0);
    Some(FTest::new((rest / (nu * q) * t2).max(0.0), q, rest))
}

fn pairs(values: &[f64], cov: &[Vec<f64>], nu: f64) -> Vec<Pair> {
    let mut out = Vec::new();
    for i in 0..values.len() {
        for j in i + 1..values.len() {
            let (a, b) = if values[i] >= values[j] { (i, j) } else { (j, i) };
            let value = values[a] - values[b];
            let se = (cov[a][a] + cov[b][b] - 2.0 * cov[a][b]).max(0.0).sqrt();
            let p = if se > 0.0 { FTest::new((value / se).powi(2), 1.0, nu).p } else { 1.0 };
            out.push(Pair { a, b, diff: Estimate { value, se }, p });
        }
    }
    out.sort_by(|x, y| x.p.total_cmp(&y.p));
    let (count, mut floor) = (out.len(), 0.0_f64);
    for (i, pair) in out.iter_mut().enumerate() {
        floor = floor.max(pair.p * (count - i) as f64).min(1.0);
        pair.p = floor;
    }
    out
}

/// ln Γ(x), x > 0 (란초스 근사)
pub(crate) fn ln_gamma(x: f64) -> f64 {
    const C: [f64; 6] = [
        76.18009172947146,
        -86.50532032941677,
        24.01409824083091,
        -1.231739572450155,
        0.1208650973866179e-2,
        -0.5395239384953e-5,
    ];
    let t = x + 5.5;
    let sum = C.iter().enumerate().fold(1.000000000190015, |s, (i, c)| s + c / (x + 1.0 + i as f64));
    (x + 0.5) * t.ln() - t + (2.5066282746310007 * sum / x).ln()
}

/// 정규화한 불완전 베타 함수 I_x(a, b) (연분수 전개)
fn inc_beta(a: f64, b: f64, x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let front = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (-x).ln_1p()).exp();
    // 연분수는 x가 평균보다 작은 쪽에서 빨리 수렴한다
    if x < (a + 1.0) / (a + b + 2.0) {
        front * fraction(a, b, x) / a
    } else {
        1.0 - front * fraction(b, a, 1.0 - x) / b
    }
}

fn fraction(a: f64, b: f64, x: f64) -> f64 {
    let safe = |v: f64| if v.abs() < 1e-300 { 1e-300 } else { v };
    let mut c = 1.0;
    let mut d = 1.0 / safe(1.0 - (a + b) * x / (a + 1.0));
    let mut h = d;
    for m in 1..10_000 {
        let m = m as f64;
        let even = m * (b - m) * x / ((a + 2.0 * m - 1.0) * (a + 2.0 * m));
        let odd = -(a + m) * (a + b + m) * x / ((a + 2.0 * m) * (a + 2.0 * m + 1.0));
        let mut step = 1.0;
        for term in [even, odd] {
            d = 1.0 / safe(1.0 + term * d);
            c = safe(1.0 + term / c);
            step = c * d;
            h *= step;
        }
        if (step - 1.0).abs() < 1e-14 {
            break;
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() <= 1e-8 * b.abs().max(1.0), "{a} != {b}");
    }

    const MARKET: [f64; 12] = [1.2, -0.8, 0.5, -1.6, 2.1, 0.3, -0.4, 0.9, -2.2, 1.4, 0.1, -0.7];

    fn sample() -> Vec<Vec<f64>> {
        vec![
            vec![1.9, -0.6, 0.4, -2.1, 2.8, 0.9, -0.2, 1.1, -2.9, 1.6, 0.6, -1.0],
            vec![0.4, -0.3, 0.6, -0.5, 0.8, -0.2, -0.1, 0.7, -0.9, 0.3, 0.2, -0.4],
            vec![2.6, -1.9, 1.5, -3.1, 3.9, 0.2, -1.3, 1.4, -4.6, 3.3, -0.4, -0.9],
        ]
    }

    fn check(pair: &Pair, (a, b): (usize, usize), diff: f64, se: f64, p: f64) {
        assert_eq!((pair.a, pair.b), (a, b));
        close(pair.diff.value, diff);
        close(pair.diff.se, se);
        assert!((pair.p / p - 1.0).abs() < 1e-6, "{} != {p}", pair.p);
    }

    /// scipy.stats.f.sf와 비교
    #[test]
    fn f_distribution_matches_scipy() {
        for (f, df1, df2, p) in [
            (1.5, 3.0, 20.0, 0.24505201159396733),
            (0.8, 10.0, 241.0, 0.6288542972800617),
            (6.0, 1.0, 7500.0, 0.014328589322032324),
            (30.0, 13.0, 60.0, 2.119795900208543e-21),
            (1.0001, 2.0, 25000.0, 0.3678573712251971),
        ] {
            let got = FTest::new(f, df1, df2).p;
            assert!((got / p - 1.0).abs() < 1e-7, "F({df1}, {df2}) = {f}: {got} != {p}");
        }
        assert_eq!(FTest::new(0.0, 3.0, 20.0).p, 1.0);
    }

    /// statsmodels의 anova_lm(y ~ C(g)), test_mvmean(같은 날 차이), 쌍마다 ttest_1samp + holm
    #[test]
    fn anova_matches_statsmodels() {
        let r = anova(&sample()).unwrap();
        close(r.between.ss, 0.190555555556);
        close(r.within.ss, 107.468333333333);
        assert_eq!((r.between.df, r.within.df), (2.0, 33.0));
        let f = r.between.test(&r.within);
        close(f.f, 0.0292566802624);
        close(f.p, 0.971192313734);
        close(r.test.f, 0.5578296744794202);
        close(r.test.p, 0.5892829226895876);
        assert_eq!((r.test.df1, r.test.df2), (2.0, 10.0));
        // 셋 다 1로 보정된다
        assert!(r.pairs.len() == 3 && r.pairs.iter().all(|p| p.p == 1.0));
        let last = r.pairs.iter().find(|p| (p.a, p.b) == (2, 1)).unwrap();
        close(last.diff.value, 0.008333333333333323);
        close(last.diff.se, 0.6152676595834474);
    }

    /// statsmodels의 anova_lm(y ~ m * C(g)), 다변량 회귀의 절편 검정, 종목·쌍마다 OLS(베타는 HC3) + holm
    #[test]
    fn ancova_matches_statsmodels() {
        let r = ancova(&sample(), &MARKET, 0.01).unwrap();
        for (got, ss, df) in [
            (r.market, 80.4487222853, 1.0),
            (r.between, 0.190555555556, 2.0),
            (r.slopes, 23.7970419454, 2.0),
            (r.error, 3.22256910261, 30.0),
        ] {
            close(got.ss, ss);
            assert_eq!(got.df, df);
        }
        close(r.slopes.test(&r.error).f, 110.767408802);
        close(r.alpha_test.f, 0.4911409046432859);
        close(r.alpha_test.p, 0.6274181449604616);
        let expected = [
            (0.12510223, 0.08399281556716404, 1.29231352, 0.06086917016712665),
            (0.0182109, 0.06506107768149491, 0.38451344, 0.03956601140296547),
            (-0.06644832, 0.12500311585590296, 2.0255585, 0.08801658957651387),
        ];
        for ((a, b), (alpha, alpha_se, beta, beta_se)) in r.alphas.iter().zip(&r.betas).zip(expected) {
            close(a.value, alpha);
            close(a.se, alpha_se);
            close(b.value, beta);
            close(b.se, beta_se);
        }
        check(&r.beta_pairs[2], (2, 0), 0.7332449829609993, 0.12042697398619544, 0.00011743188317152975);
        let first = r.beta_pairs.iter().find(|p| p.a == 2 && p.b == 1).unwrap();
        check(first, (2, 1), 1.6410450586898895, 0.10576526718407883, 7.57559714195248e-08);
    }

    #[test]
    fn unusable_input_is_none() {
        let s = sample();
        assert!(anova(&s[..1]).is_none() && anova(&[]).is_none());
        // 똑같이 움직인 종목, 날짜보다 많은 종목, 변하지 않는 시장
        assert!(anova(&[s[0].clone(), s[1].clone(), s[0].clone()]).is_none());
        assert!(anova(&[vec![1.0, 2.0], vec![2.0, 1.0]]).is_none());
        assert!(ancova(&s, &[0.5; 12], 0.0).is_none());
        // 시장 ETF 자신을 넣어도 된다 (베타 1, 알파 0)
        let r = ancova(&[MARKET.to_vec(), s[1].clone()], &MARKET, 0.0).unwrap();
        assert!((r.betas[0].value - 1.0).abs() < 1e-12 && r.alphas[0].value.abs() < 1e-12);
    }
}
