//! 배당 자료형과 연도별 합계. 받아 오기는 `tossinvest-brokers`의 `public::dividend`에서 한다

/// 배당 한 번. 금액은 1주당, 액면분할을 반영한 세전 값
#[derive(Debug, Clone, PartialEq)]
pub struct Payment {
    /// 배당락일 "YYYY-MM-DD"
    pub date: String,
    pub amount: f64,
}

/// 회사가 알린 일정과 배당성향. 자료가 없는 칸은 None
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Schedule {
    pub ex_date: Option<String>,
    pub pay_date: Option<String>,
    /// 배당 ÷ 순이익 (0.25 = 25%)
    pub payout_ratio: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dividends {
    pub currency: String,
    pub price: Option<f64>,
    /// 자료를 받은 현지 날짜
    pub today: String,
    /// 오래된 순
    pub payments: Vec<Payment>,
    /// (연도, 그해 마지막 종가) 오래된 순. 첫해는 상장한 해일 수 있다
    pub closes: Vec<(i32, f64)>,
    /// 조회에 실패하면 None
    pub schedule: Option<Schedule>,
}

/// 배당락일이 속한 해의 합계
#[derive(Debug, Clone, PartialEq)]
pub struct Year {
    pub year: i32,
    pub total: f64,
    pub count: usize,
    /// 합계 ÷ 그해 마지막 종가 (%). 배당이 없던 해는 None
    pub yield_pct: Option<f64>,
    /// 아직 끝나지 않은 해
    pub partial: bool,
    /// 전년 대비 비교할 값. 끝나지 않은 해는 작년의 같은 횟수까지만 더한다
    pub base: Option<f64>,
}

fn year_of(date: &str) -> i32 {
    date.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0)
}

impl Dividends {
    /// 배당을 처음 준 해부터 올해까지. 사이에 배당이 없던 해는 0으로 넣고, 올해는 배당이 있어야 넣는다
    pub fn years(&self) -> Vec<Year> {
        let Some(first) = self.payments.first().map(|p| year_of(&p.date)) else { return Vec::new() };
        let this = year_of(&self.today);
        let paid =
            |y: i32| -> Vec<f64> { self.payments.iter().filter(|p| year_of(&p.date) == y).map(|p| p.amount).collect() };
        // 자료가 시작된 해는 중간에 상장했을 수 있어 비교 기준으로 쓰지 않는다
        let start = self.closes.first().map_or(first, |c| c.0);
        (first..=this)
            .filter_map(|year| {
                let (list, partial) = (paid(year), year == this);
                if partial && list.is_empty() {
                    return None;
                }
                let before = paid(year - 1);
                let n = if partial { list.len() } else { before.len() };
                let sum = |l: &[f64]| l.iter().fold(0.0, |a, b| a + b); // 빈 목록의 sum()은 -0.0이다
                let (base, total) = (sum(&before[..n.min(before.len())]), sum(&list));
                let close = self.closes.iter().find(|c| c.0 == year).map(|c| c.1).filter(|c| *c > 0.0);
                Some(Year {
                    year,
                    total,
                    count: list.len(),
                    yield_pct: close.filter(|_| total > 0.0).map(|c| total / c * 100.0),
                    partial,
                    base: (year - 1 > start && base > 0.0).then_some(base),
                })
            })
            .collect()
    }

    /// 최근 1년(배당락일 기준) 합계와 횟수
    pub fn last_year(&self) -> (f64, usize) {
        let from = format!("{:04}{}", year_of(&self.today) - 1, self.today.get(4..).unwrap_or(""));
        let list = self.payments.iter().filter(|p| p.date > from && p.date <= self.today);
        list.fold((0.0, 0), |(sum, n), p| (sum + p.amount, n + 1))
    }
}

/// 끝난 해 기준 합계가 연속으로 늘어난 햇수
pub fn growth_streak(years: &[Year]) -> usize {
    // 분할을 되돌린 소수의 반올림 차이는 증가로 보지 않는다
    let grew = |y: &&Year| y.base.is_some_and(|b| y.total > b * 1.001);
    years.iter().rev().filter(|y| !y.partial).take_while(grew).count()
}

/// 끝난 해 기준 최근 `n`년 연평균 증가율(%)
pub fn yearly_growth(years: &[Year], n: usize) -> Option<f64> {
    let done: Vec<&Year> = years.iter().filter(|y| !y.partial).collect();
    let last = done.last()?;
    let from = done.iter().find(|y| y.year == last.year - n as i32)?;
    // 첫해는 중간에 상장했거나 배당을 시작한 해일 수 있어 기준으로 쓰지 않는다
    if from.year == done[0].year || from.total <= 0.0 || last.total <= 0.0 {
        return None;
    }
    Some(((last.total / from.total).powf(1.0 / n as f64) - 1.0) * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(list: &[(&str, f64)], from: i32) -> Dividends {
        Dividends {
            today: "2026-12-27".into(),
            payments: list.iter().map(|(d, a)| Payment { date: d.to_string(), amount: *a }).collect(),
            closes: (from..=2026).map(|y| (y, 100.0)).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn partial_year_compares_the_same_number_of_payments() {
        let d = sample(
            &[
                ("2024-12-27", 4.0),
                ("2025-03-28", 1.0),
                ("2025-12-29", 5.0),
                ("2026-03-30", 2.0), // 작년 첫 배당 1.0과 비교
            ],
            2020,
        );
        let y = d.years();
        assert_eq!(y.iter().map(|y| y.year).collect::<Vec<_>>(), [2024, 2025, 2026]);
        assert_eq!((y[0].base, y[1].base, y[2].base), (None, Some(4.0), Some(1.0)));
        assert_eq!((y[1].total, y[1].count, y[1].yield_pct, y[1].partial), (6.0, 2, Some(6.0), false));
        assert!(y[2].partial);
        assert_eq!(d.last_year(), (7.0, 2));
        assert_eq!(growth_streak(&y), 1);
    }

    #[test]
    fn gap_year_is_zero_and_listing_year_is_not_a_base() {
        // 결산배당 기준일이 12월에서 이듬해 2월로 바뀐 회사
        let d = sample(&[("2021-12-29", 53.0), ("2022-12-28", 60.0), ("2024-02-28", 61.0), ("2025-03-07", 68.0)], 2021);
        let y = d.years();
        assert_eq!(y.iter().map(|y| y.total).collect::<Vec<_>>(), [53.0, 60.0, 0.0, 61.0, 68.0]);
        assert_eq!(y.iter().map(|y| y.base).collect::<Vec<_>>(), [None, None, Some(60.0), None, Some(61.0)]);
        assert_eq!(growth_streak(&y), 1);
        assert_eq!(yearly_growth(&y, 1).unwrap().round(), 11.0);
        assert_eq!((yearly_growth(&y, 2), yearly_growth(&y, 4), yearly_growth(&y, 9)), (None, None, None));
        assert!(Dividends::default().years().is_empty());
    }
}
