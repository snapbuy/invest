//! 투자자별 수급 자료형: 하루 동안 외국인·기관·개인이 산 것에서 판 것을 뺀 순매수

/// 하루 순매수. 종목은 주식 수, 시장(코스피·코스닥)은 억원
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlowDay {
    /// "2026-12-29"
    pub date: String,
    pub foreigner: f64,
    pub institution: f64,
    /// 장중에는 없을 수 있음
    pub individual: Option<f64>,
    /// 외국인 보유율 (0.455 = 45.5%)
    pub foreign_rate: Option<f64>,
    /// 기관 안의 구분별 순매수 (이름, 값). 자료가 없으면 빈 목록
    pub detail: Vec<(&'static str, f64)>,
    /// 아직 바뀔 수 있는 그날 값
    pub interim: bool,
}

/// 가장 최근 날부터 같은 방향으로 이어진 날 수. 순매수면 양수, 순매도면 음수. 값은 최신이 먼저
pub fn streak(values: impl IntoIterator<Item = f64>) -> i32 {
    let mut n = 0;
    for v in values {
        match v {
            v if v > 0.0 && n >= 0 => n += 1,
            v if v < 0.0 && n <= 0 => n -= 1,
            _ => break,
        }
    }
    n
}

/// 기관 구분별 합계. 순서는 처음 나온 순서
pub fn detail_sums(days: &[FlowDay]) -> Vec<(&'static str, f64)> {
    let mut sums: Vec<(&'static str, f64)> = Vec::new();
    for (name, v) in days.iter().flat_map(|d| &d.detail) {
        match sums.iter_mut().find(|(n, _)| n == name) {
            Some((_, sum)) => *sum += v,
            None => sums.push((name, *v)),
        }
    }
    sums
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streak_stops_at_the_other_side_or_zero() {
        assert_eq!(streak([3.0, 1.0, -2.0, 5.0]), 2);
        assert_eq!(streak([-3.0, -1.0, -2.0]), -3);
        assert_eq!(streak([-3.0, 0.0, -2.0]), -1);
        assert_eq!(streak([0.0, 1.0]), 0);
        assert_eq!(streak([]), 0);
    }

    #[test]
    fn details_add_up_by_name() {
        let day = |detail| FlowDay { detail, ..Default::default() };
        let days = [day(vec![("연기금", 3.0), ("보험", -1.0)]), day(vec![]), day(vec![("연기금", -1.0)])];
        assert_eq!(detail_sums(&days), [("연기금", 2.0), ("보험", -1.0)]);
    }
}
