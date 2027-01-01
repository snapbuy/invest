//! 계좌 쏠림: 돈이 몇 종목·업종·함께 움직이는 묶음에 몰려 있는지

use tossinvest_core::finance::Sector;

/// 종목 하나의 비중 한도 기본값 (계좌의 %)
pub const STOCK_LIMIT: f64 = 25.0;
/// 한 업종이나 함께 움직이는 묶음의 비중 한도 기본값 (계좌의 %)
pub const GROUP_LIMIT: f64 = 40.0;

/// 업종 하나에 든 종목들 (번호는 입력 순서)
#[derive(Clone, Debug, PartialEq)]
pub struct Slice {
    pub sector: Sector,
    pub value: f64,
    pub members: Vec<usize>,
}

/// 같은 업종끼리 더하기. 금액이 큰 업종이 먼저고, 업종을 모르는 종목은 한 줄로 모아 맨 뒤에 둔다
pub fn by_sector(holdings: &[(f64, Sector)]) -> Vec<Slice> {
    let mut out: Vec<Slice> = Vec::new();
    for (i, (value, sector)) in holdings.iter().enumerate() {
        match out.iter_mut().find(|s| s.sector == *sector) {
            Some(s) => {
                s.value += value;
                s.members.push(i);
            }
            None => out.push(Slice { sector: sector.clone(), value: *value, members: vec![i] }),
        }
    }
    out.sort_by(|a, b| {
        (a.sector == Sector::Unknown).cmp(&(b.sector == Sector::Unknown)).then(b.value.total_cmp(&a.value))
    });
    out
}

/// 금액을 똑같이 나눈 몇 개와 같은지 (비중 제곱합의 역수). 10종목이어도 하나가 90%면 1.2개
pub fn effective_count(values: &[f64]) -> Option<f64> {
    let sum: f64 = values.iter().sum();
    let squares: f64 = values.iter().map(|v| v * v).sum();
    (sum > 0.0).then_some(sum * sum / squares)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sectors_are_summed_and_unknown_goes_last() {
        let chips = Sector::Industry("반도체".into());
        let car = Sector::Industry("자동차".into());
        let h = [
            (10.0, Sector::Unknown),
            (20.0, chips.clone()),
            (30.0, car.clone()),
            (25.0, chips.clone()),
            (90.0, Sector::Unknown),
            (5.0, Sector::Fund),
        ];
        let got: Vec<_> = by_sector(&h).into_iter().map(|s| (s.sector, s.value, s.members)).collect();
        assert_eq!(
            got,
            [
                (chips, 45.0, vec![1, 3]),
                (car, 30.0, vec![2]),
                (Sector::Fund, 5.0, vec![5]),
                (Sector::Unknown, 100.0, vec![0, 4])
            ]
        );
    }

    #[test]
    fn effective_count_falls_when_one_dominates() {
        assert_eq!(effective_count(&[5.0; 4]), Some(4.0));
        let mut one = vec![1.0; 9];
        one.push(81.0);
        assert!((effective_count(&one).unwrap() - 1.233).abs() < 0.001);
        assert_eq!(effective_count(&[]), None);
    }
}
