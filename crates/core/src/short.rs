//! 공매도 자료: 국내는 날마다의 공매도 거래, 미국은 한 달에 두 번 나오는 공매도 잔고

/// 국내 종목의 하루 공매도 거래
#[derive(Debug, Clone, PartialEq)]
pub struct ShortDay {
    /// "2026-12-28"
    pub date: String,
    /// 공매도로 팔린 주식 수
    pub volume: f64,
    /// 공매도 거래대금 (원)
    pub amount: Option<f64>,
    /// 그날 전체 거래량 가운데 공매도 비율 (0.032 = 3.2%). 분모가 없으면 None
    pub rate: Option<f64>,
}

/// 최근 `n`일 공매도 비중의 (평균, 실제로 쓴 날 수). `days`는 최신이 먼저
pub fn average_rate(days: &[ShortDay], n: usize) -> Option<(f64, usize)> {
    let rates: Vec<f64> = days.iter().take(n).filter_map(|d| d.rate).collect();
    (!rates.is_empty()).then(|| (rates.iter().sum::<f64>() / rates.len() as f64, rates.len()))
}

/// 미국 종목의 공매도 잔고 (빌려 팔고 아직 갚지 않은 주식)
#[derive(Debug, Clone, PartialEq)]
pub struct ShortInterest {
    /// 잔고를 센 날
    pub date: String,
    pub shares: f64,
    /// 앞서 센 날의 잔고
    pub prior: Option<f64>,
    /// 유통주식수 대비 비율 (0.016 = 1.6%)
    pub of_float: Option<f64>,
    /// 잔고 ÷ 하루 평균 거래량
    pub days_to_cover: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn average_skips_days_without_a_rate() {
        let day = |rate| ShortDay { date: String::new(), volume: 1.0, amount: None, rate };
        let days = [day(Some(0.02)), day(None), day(Some(0.04)), day(Some(0.9))];
        let (avg, n) = average_rate(&days, 3).unwrap();
        assert!((avg - 0.03).abs() < 1e-12 && n == 2);
        assert_eq!(average_rate(&days[1..2], 5), None);
    }
}
