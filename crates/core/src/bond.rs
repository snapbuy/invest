//! 장내채권 자료형과 종목 고르기 규칙

use crate::date::days_from_civil;

/// 채권 종목. 날짜는 "20260910"
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bond {
    /// 표준코드 12자리 (KR…)
    pub code: String,
    pub name: String,
    /// 거래가 시작된 날. 국고채는 표에 적힌 발행일보다 몇 달 앞서기도 한다
    pub listed: String,
    pub issued: String,
    pub matures: String,
}

/// 호가 한 단계. 가격은 액면 1만원 기준
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BondLevel {
    pub price: f64,
    pub qty: f64,
    /// 그 가격에 거래했을 때의 수익률 (%)
    pub yld: Option<f64>,
}

/// 호가창. 1호가부터이고 빈 호가는 넣지 않는다
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BondBook {
    pub asks: Vec<BondLevel>,
    pub bids: Vec<BondLevel>,
    pub ask_total: Option<f64>,
    pub bid_total: Option<f64>,
    /// 호가 시각 "HH:MM:SS"
    pub time: String,
}

/// 현재가. 거래가 없으면 비어 있는 값이 있다
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BondPrice {
    pub name: String,
    pub price: Option<f64>,
    pub prev_close: Option<f64>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub yld: Option<f64>,
    pub volume: Option<f64>,
}

/// 표준코드 모양인지: `KR` + 영문·숫자 10자리
pub fn is_bond_code(s: &str) -> bool {
    s.len() == 12 && s.starts_with("KR") && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// "20260910" → 유닉스 일수
fn day(s: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<u32>().ok();
    let (y, m, d) = (n(0..4)?, n(4..6)?, n(6..8)?);
    (s.len() == 8 && (1..=12).contains(&m) && (1..=31).contains(&d)).then(|| days_from_civil(y.into(), m, d))
}

/// 두 날짜 사이의 햇수
pub fn years_between(from: &str, to: &str) -> Option<f64> {
    Some((day(to)? - day(from)?) as f64 / 365.25)
}

/// 국고채의 원금이나 이자만 떼어 파는 채권
fn is_strip(b: &Bond) -> bool {
    ["원금", "이자", "스트립"].iter().any(|w| b.name.contains(w))
}

/// `today`에 거래되는 보통 국고채. 물가연동채와 스트립채, 만기가 지났거나 아직 상장 전인 것은 아니다
fn is_plain_treasury(b: &Bond, today: &str) -> bool {
    b.name.starts_with("국고")
        && !b.name.contains("물가")
        && !is_strip(b)
        && b.matures.as_str() > today
        && b.listed.as_str() <= today
}

/// 만기별로 가장 최근에 발행한 국고채. 맞는 종목이 없는 만기는 건너뛴다
pub fn latest_treasuries(all: &[Bond], tenors: &[u32], today: &str) -> Vec<Bond> {
    let plain = |b: &&Bond| is_plain_treasury(b, today);
    tenors
        .iter()
        .filter_map(|t| {
            let near =
                |b: &&Bond| years_between(&b.issued, &b.matures).is_some_and(|y| (y - f64::from(*t)).abs() < 0.3);
            all.iter().filter(plain).filter(near).max_by(|a, b| a.issued.cmp(&b.issued)).cloned()
        })
        .collect()
}

/// 남은 기간이 1년에 가장 가까운 국고채. 1년물은 따로 발행하지 않아 예전에 발행한 것을 쓴다. 석 달 넘게 차이 나면 None
pub fn one_year_treasury(all: &[Bond], today: &str) -> Option<Bond> {
    let off = |b: &Bond| years_between(today, &b.matures).map(|y| (y - 1.0).abs());
    all.iter()
        .filter(|b| is_plain_treasury(b, today))
        .filter_map(|b| Some((off(b).filter(|d| *d <= 0.25)?, b)))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, b)| b.clone())
}

/// 남은 기간(년) 순으로 놓인 (남은 기간, 수익률) 사이를 직선으로 이은 값. 양 끝을 벗어나면 None
pub fn curve_at(points: &[(f64, f64)], years: f64) -> Option<f64> {
    if let Some(p) = points.iter().find(|p| p.0 == years) {
        return Some(p.1);
    }
    let w = points.windows(2).find(|w| w[0].0 < years && years < w[1].0)?;
    Some(w[0].1 + (w[1].1 - w[0].1) * (years - w[0].0) / (w[1].0 - w[0].0))
}

/// 이름에 `word`가 들어간 만기 전 종목, 만기가 가까운 순. 띄어쓰기와 대소문자는 보지 않는다.
/// 이름이 `word`와 똑같거나 국고채 번호(`26-5`)가 `word`인 종목이 있으면 그 하나만.
/// 같은 번호의 외평채와 스트립채(국고채원금·국고채이자)는 번호만으로는 고르지 않는다
pub fn search<'a>(all: &'a [Bond], word: &str, today: &str) -> Vec<&'a Bond> {
    let flat = |s: &str| s.split_whitespace().collect::<String>().to_uppercase();
    let word = flat(word);
    let alive = || all.iter().filter(|b| b.matures.as_str() > today);
    let number = format!("({word})");
    let numbered = |b: &&Bond| {
        let treasury = ["국고", "물가"].iter().any(|w| b.name.starts_with(w)) && !is_strip(b);
        treasury && flat(&b.name).ends_with(&number)
    };
    if let Some(b) = alive().find(|b| flat(&b.name) == word).or_else(|| alive().find(numbered)) {
        return vec![b];
    }
    let mut found: Vec<&Bond> = alive().filter(|b| flat(&b.name).contains(&word)).collect();
    found.sort_by(|a, b| (&a.matures, &a.name).cmp(&(&b.matures, &b.name)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bond(name: &str, issued: &str, matures: &str) -> Bond {
        Bond {
            code: "KR103501GG90".into(),
            name: name.into(),
            listed: issued.into(),
            issued: issued.into(),
            matures: matures.into(),
        }
    }

    #[test]
    fn treasuries_pick_the_newest_plain_bond_of_each_tenor() {
        let all = [
            bond("국고03000-3512(25-11)", "20251210", "20351210"),
            bond("국고03250-3606(26-5)", "20260610", "20360610"),
            bond("국고01000-3606(물가26-6)", "20260710", "20360710"),
            bond("국고채권원금03250-3606", "20260810", "20360810"),
            bond("국고03000-2906(26-4)", "20260610", "20290610"),
            bond("국고03000-2706(24-4)", "20240610", "20270610"),
            bond("회사채10년", "20260901", "20360901"),
            bond("국고03000-3701(27-1)", "20270110", "20370110"), // 아직 발행 전
        ];
        let got = latest_treasuries(&all, &[3, 10, 30], "20261229");
        let names: Vec<_> = got.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["국고03000-2906(26-4)", "국고03250-3606(26-5)"]);
    }

    #[test]
    fn a_treasury_already_trading_counts_before_its_issue_date() {
        let mut b = bond("국고03250-3606(26-5)", "20260610", "20360610");
        b.listed = "20260428".into();
        let n = |today| latest_treasuries(std::slice::from_ref(&b), &[10], today).len();
        assert_eq!((n("20260427"), n("20260501")), (0, 1));
    }

    #[test]
    fn one_year_point_uses_an_old_bond_near_maturity() {
        let all = [
            bond("국고01500-2712(22-13)", "20221210", "20271210"),
            bond("국고02000-2803(25-1)", "20250310", "20280310"),
            bond("국고채원금01500-2712", "20221229", "20271229"),
        ];
        assert_eq!(one_year_treasury(&all, "20261229").unwrap().name, all[0].name);
        assert_eq!(one_year_treasury(&all, "20251229"), None);
    }

    #[test]
    fn curve_is_straight_between_points() {
        let c = [(1.0, 3.0), (3.0, 4.0), (10.0, 3.3)];
        assert_eq!(curve_at(&c, 2.0), Some(3.5));
        assert_eq!((curve_at(&c, 1.0), curve_at(&c, 10.0)), (Some(3.0), Some(3.3)));
        assert_eq!((curve_at(&c, 0.9), curve_at(&c, 10.1), curve_at(&[], 1.0)), (None, None, None));
    }

    #[test]
    fn search_ignores_spacing_and_matured_bonds() {
        let all = [
            bond("삼성전자 2", "20250101", "20300101"),
            bond("삼성전자 1", "20250101", "20280101"),
            bond("삼성전자 0", "20200101", "20230101"),
            bond("외평채권03250-2705(26-5)", "20260510", "20270510"),
            bond("국고채원금03390-2906(26-5)", "20260611", "20290610"),
            bond("국고03500-2906(26-5)", "20260610", "20290610"),
            bond("어느회사26-51", "20260610", "20290610"),
        ];
        let names = |w| search(&all, w, "20261229").iter().map(|b| b.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names("삼성 전자"), ["삼성전자 1", "삼성전자 2"]);
        assert_eq!(names("삼성전자2"), ["삼성전자 2"]);
        assert_eq!(names("26-5"), ["국고03500-2906(26-5)"], "번호가 같은 국고채만");
        assert_eq!(names("원금").len(), 1);
        assert!(names("없음").is_empty());
    }

    #[test]
    fn codes_and_dates() {
        assert!(is_bond_code("KR2033022D33"));
        assert!(!is_bond_code("005930") && !is_bond_code("KR2033022d33") && !is_bond_code("국고국고"));
        assert!((years_between("20260610", "20360610").unwrap() - 10.0).abs() < 0.01);
        assert_eq!(years_between("", "20360610"), None);
        assert_eq!(years_between("20261310", "20360610"), None);
    }
}
