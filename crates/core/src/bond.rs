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

/// 국고채 지표금리 한 점
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TreasuryYield {
    /// 만기 (년)
    pub tenor: u32,
    /// 수익률 (%)
    pub yld: f64,
    /// 전 거래일과의 차이 (%p)
    pub change: Option<f64>,
    /// 기준 시각 "2026-12-31T18:41:36+09:00"
    pub time: String,
}

/// 만기가 짧은 순으로 놓인 금리 사이를 직선으로 이은 값. 양 끝을 벗어나면 None
pub fn curve_at(curve: &[TreasuryYield], years: f64) -> Option<f64> {
    let x = |p: &TreasuryYield| f64::from(p.tenor);
    if let Some(p) = curve.iter().find(|p| x(p) == years) {
        return Some(p.yld);
    }
    let w = curve.windows(2).find(|w| x(&w[0]) < years && years < x(&w[1]))?;
    Some(w[0].yld + (w[1].yld - w[0].yld) * (years - x(&w[0])) / (x(&w[1]) - x(&w[0])))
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

/// 보통 국고채의 이름에 적힌 연 이자율(%). `국고03250-3606(26-5)`이면 3.25.
/// 물가연동채, 스트립채와 다른 채권은 None
fn treasury_coupon(b: &Bond) -> Option<f64> {
    let digits = b.name.strip_prefix("국고")?.split('-').next()?;
    let plain = digits.len() == 5 && digits.bytes().all(|c| c.is_ascii_digit()) && !b.name.contains("물가");
    plain.then(|| digits.parse::<f64>().ok().map(|n| n / 1000.0))?
}

/// 국고채를 `price`(액면 1만원, 지난 이자 포함)에 사서 만기까지 들고 있을 때의 수익률(%).
/// 이자는 만기일에서 거꾸로 여섯 달마다 받고, 첫 이자까지의 기간은 단리로 할인한다 (국내 채권시장 관행).
/// 이름으로 이자율을 알 수 없는 채권은 None
pub fn treasury_yield(b: &Bond, price: f64, today: &str) -> Option<f64> {
    let half = treasury_coupon(b)? / 2.0 * 100.0;
    let now = day(today)?;
    let end = day(&b.matures)?;
    let (y, m, d) = crate::date::civil(end);
    // 만기에서 여섯 달씩 k번 거슬러 간 날
    let back = |k: i64| {
        let months = y * 12 + i64::from(m) - 1 - 6 * k;
        let (y, m) = (months.div_euclid(12), months.rem_euclid(12) as u32 + 1);
        days_from_civil(y, m, d.min(28)) + i64::from(d - d.min(28))
    };
    if end <= now || price <= 0.0 {
        return None;
    }
    let n = (1..).find(|k| back(*k) <= now)?; // 남은 이자 횟수
    let first = (back(n - 1) - now) as f64 / (back(n - 1) - back(n)) as f64;
    let value = |r: f64| {
        let later: f64 = (0..n).map(|i| half / (1.0 + r).powi(i as i32)).sum();
        (later + 10_000.0 / (1.0 + r).powi(n as i32 - 1)) / (1.0 + r * first)
    };
    // 반년 수익률 -20%~50%에서 이분법
    let (mut lo, mut hi) = (-0.2, 0.5);
    if !(value(hi)..=value(lo)).contains(&price) {
        return None;
    }
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        if value(mid) > price {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(lo * 200.0)
}

/// 만기별로 가장 최근에 발행한 국고채. 물가연동채와 원금·이자만 떼어 파는 스트립채는 뺀다.
/// `today`까지 만기가 지난 것도 빼며, 맞는 종목이 없는 만기는 건너뛴다
pub fn latest_treasuries(all: &[Bond], tenors: &[u32], today: &str) -> Vec<Bond> {
    let plain = |b: &&Bond| {
        b.name.starts_with("국고")
            && !b.name.contains("물가")
            && !is_strip(b)
            && b.matures.as_str() > today
            && b.listed.as_str() <= today
    };
    tenors
        .iter()
        .filter_map(|t| {
            let near =
                |b: &&Bond| years_between(&b.issued, &b.matures).is_some_and(|y| (y - f64::from(*t)).abs() < 0.3);
            all.iter().filter(plain).filter(near).max_by(|a, b| a.issued.cmp(&b.issued)).cloned()
        })
        .collect()
}

/// 새로 발행하는 국고채의 만기 (년)
const TREASURY_TENORS: [u32; 7] = [2, 3, 5, 10, 20, 30, 50];

/// 지표물: 만기마다 가장 최근에 나온 국고채와 그 만기(년)
pub fn index_treasuries(all: &[Bond], today: &str) -> Vec<(u32, Bond)> {
    TREASURY_TENORS.iter().filter_map(|t| Some((*t, latest_treasuries(all, &[*t], today).pop()?))).collect()
}

/// 지표물 전체를 뜻하는 말인지 (대문자로 바꾼 뒤)
pub fn is_index_word(word: &str) -> bool {
    matches!(word, "IDX" | "지표" | "지표물")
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
    fn yield_follows_price_and_coupon() {
        let b = bond("국고03250-3606(26-5)", "20260610", "20360610");
        let at = |p, today| treasury_yield(&b, p, today).unwrap();
        // 발행일에 액면으로 사면 표면이율
        assert!((at(10_000.0, "20260610") - 3.25).abs() < 1e-6);
        // 이자일에 만기까지 1년: 162.5/1.02 + 10162.5/1.02²
        assert!((at(9927.1914, "20350610") - 4.0).abs() < 1e-5);
        // 석 달이 지나면 지난 이자만큼 값이 올라야 같은 수익률 (단리)
        let held = 10_000.0 * 1.01625 / (1.0 + 0.01625 * 91.0 / 183.0);
        assert!((at(held, "20260910") - 3.25).abs() < 1e-4);
        assert!(at(9_500.0, "20270101") > at(10_500.0, "20270101"));
        for name in ["삼성전자1", "국고채원금03250-3606(26-5)", "국고01000-3606(물가26-6)"] {
            assert_eq!(treasury_yield(&bond(name, "20260610", "20360610"), 10_000.0, "20270101"), None, "{name}");
        }
        assert_eq!(treasury_yield(&b, 10_000.0, "20360610"), None, "만기가 지남");
    }

    #[test]
    fn curve_is_straight_between_points() {
        let p = |tenor, yld| TreasuryYield { tenor, yld, ..Default::default() };
        let c = [p(1, 3.0), p(3, 4.0), p(10, 3.3)];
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
