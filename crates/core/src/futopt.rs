//! 코스피200 선물·옵션 자료형, 주간·야간 장 구분, 종목 고르기 규칙

use crate::date::{civil, days_from_civil};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    Future,
    Call,
    Put,
}

/// 선물·옵션 한 종목. 주간과 야간의 종목코드는 같다
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contract {
    /// 단축코드 (A01703, B01701800)
    pub code: String,
    pub kind: Kind,
    /// 만기 연월 "202703"
    pub month: String,
    /// 옵션 행사가. 선물은 0
    pub strike: f64,
    /// 종목 목록이 등가격(ATM)으로 표시한 옵션. 전날 기준이라 현재가를 모를 때만 쓴다
    pub atm: bool,
}

/// 호가 한 단계
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Level {
    pub price: f64,
    pub qty: f64,
}

/// 호가창. 1호가부터이고 빈 호가는 넣지 않는다
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Book {
    pub asks: Vec<Level>,
    pub bids: Vec<Level>,
    pub ask_total: Option<f64>,
    pub bid_total: Option<f64>,
    /// 호가 시각 "HH:MM:SS"
    pub time: String,
}

/// 현재가와 그날의 거래. 거래가 없으면 비어 있는 값이 있다
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Quote {
    pub price: Option<f64>,
    /// 기준가 대비 (내리면 음수)
    pub change: Option<f64>,
    pub rate: Option<f64>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub volume: Option<f64>,
    /// 마지막 체결 수량과 시각. 조회로 받은 값에는 없다
    pub last_qty: Option<f64>,
    pub time: String,
    /// 미결제약정
    pub open_interest: Option<f64>,
    /// 옵션의 내재변동성(%)과 델타
    pub iv: Option<f64>,
    pub delta: Option<f64>,
}

// ───────────────────────── 장 구분 ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    Day,
    Night,
}

const DAY: i64 = 86_400;
/// 야간장은 18:00에 열리지만 그 10분 전부터 야간으로 본다
const NIGHT_FROM: i64 = 17 * 60 + 50;
const NIGHT_OPEN: i64 = 18 * 60;
const NIGHT_CLOSE: i64 = 6 * 60;
const DAY_OPEN: i64 = 8 * 60 + 45;
const DAY_CLOSE: i64 = 15 * 60 + 45;

/// 유닉스 초 → 한국 날짜(유닉스 일수), 요일(0 = 일요일), 0시부터 지난 분
fn kst(now: i64) -> (i64, i64, i64) {
    let t = now + 9 * 3600;
    let day = t.div_euclid(DAY);
    (day, (day + 4).rem_euclid(7), t.rem_euclid(DAY) / 60)
}

/// 월~금 저녁에 열려 다음 날 새벽에 닫힌다
fn night(now: i64, from: i64) -> bool {
    let (_, dow, m) = kst(now);
    (m >= from && (1..=5).contains(&dow)) || (m < NIGHT_CLOSE && (2..=6).contains(&dow))
}

impl Session {
    /// 지금 볼 장. 두 장이 모두 닫힌 시간에는 주간
    pub fn at(now: i64) -> Self {
        if night(now, NIGHT_FROM) {
            Session::Night
        } else {
            Session::Day
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Session::Day => "주간",
            Session::Night => "야간",
        }
    }

    pub fn hours(self) -> &'static str {
        match self {
            Session::Day => "08:45~15:45",
            Session::Night => "18:00~06:00",
        }
    }

    /// 거래 시간인지. 휴장일과 개장 시간이 바뀌는 날은 모른다
    pub fn is_open(self, now: i64) -> bool {
        let (_, dow, m) = kst(now);
        match self {
            Session::Day => (1..=5).contains(&dow) && (DAY_OPEN..DAY_CLOSE).contains(&m),
            Session::Night => night(now, NIGHT_OPEN),
        }
    }
}

/// 거래 날짜 (유닉스 일수). 저녁에 여는 야간장은 다음 날 거래로 친다
pub fn trade_day(now: i64) -> i64 {
    let (day, _, m) = kst(now);
    day + i64::from(m >= NIGHT_FROM)
}

// ───────────────────────── 종목 고르기 ─────────────────────────

/// 만기일: 그 달의 둘째 목요일. 휴일이라 앞당겨지는 달은 모른다
fn expiry(month: &str) -> Option<i64> {
    let first = days_from_civil(month.get(..4)?.parse().ok()?, month.get(4..6)?.parse().ok()?, 1);
    let dow = (first + 4).rem_euclid(7);
    Some(first + (4 - dow).rem_euclid(7) + 7)
}

/// 만기가 지나지 않은 월물, 가까운 순
pub fn months(all: &[Contract], option: bool, day: i64) -> Vec<String> {
    let mut v: Vec<String> = all
        .iter()
        .filter(|c| (c.kind != Kind::Future) == option && expiry(&c.month).is_some_and(|e| e >= day))
        .map(|c| c.month.clone())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// 월물을 적는 방법
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonthWord {
    /// "202703", "2703"
    Exact(i64, u32),
    /// "3", "3월": 다음에 오는 그 달
    Next(u32),
}

/// 월물이 아니면 None. 네 자리는 앞 두 자리가 24~49(연도)일 때만 월물로 본다
pub fn month_word(w: &str) -> Option<MonthWord> {
    let n: i64 = w.strip_suffix('월').unwrap_or(w).parse().ok()?;
    let (y, m) = match w.len() {
        6 if (2024..2050).contains(&(n / 100)) => (n / 100, n % 100),
        4 if (24..50).contains(&(n / 100)) => (2000 + n / 100, n % 100),
        _ => (0, n),
    };
    let m = u32::try_from(m).ok().filter(|m| (1..=12).contains(m))?;
    Some(if y > 0 { MonthWord::Exact(y, m) } else { MonthWord::Next(m) })
}

/// `months`(가까운 순)에서 그 월물
pub fn find_month(months: &[String], w: MonthWord) -> Option<&String> {
    months.iter().find(|m| match w {
        MonthWord::Exact(y, n) => **m == format!("{y:04}{n:02}"),
        MonthWord::Next(n) => m.ends_with(&format!("{n:02}")),
    })
}

/// 콜과 풋이 모두 있는 행사가, 낮은 순
pub fn strikes(all: &[Contract], month: &str) -> Vec<f64> {
    let of = |k: Kind| all.iter().filter(move |c| c.kind == k && c.month == month);
    let puts: std::collections::HashSet<u64> = of(Kind::Put).map(|c| c.strike.to_bits()).collect();
    let mut v: Vec<f64> = of(Kind::Call).map(|c| c.strike).filter(|s| puts.contains(&s.to_bits())).collect();
    v.sort_by(f64::total_cmp);
    v.dedup();
    v
}

/// `price`에 가장 가까운 행사가
pub fn nearest(strikes: &[f64], price: f64) -> Option<f64> {
    strikes.iter().copied().min_by(|a, b| (a - price).abs().total_cmp(&(b - price).abs()))
}

/// 적은 숫자의 행사가. 종목코드처럼 소수를 뺀 807은 807.5로 본다
pub fn find_strike(strikes: &[f64], want: f64) -> Option<f64> {
    let exact = strikes.iter().find(|s| (**s - want).abs() < 0.001);
    exact.or_else(|| strikes.iter().find(|s| want.fract() == 0.0 && s.trunc() == want)).copied()
}

/// 유닉스 일수 → "20270114"
pub fn day_name(day: i64) -> String {
    let (y, m, d) = civil(day);
    format!("{y:04}{m:02}{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 한국 시각 → 유닉스 초
    fn at(y: i64, mo: u32, d: u32, h: i64, mi: i64) -> i64 {
        days_from_civil(y, mo, d) * DAY + (h - 9) * 3600 + mi * 60
    }

    fn c(kind: Kind, month: &str, strike: f64) -> Contract {
        Contract { kind, month: month.into(), strike, ..Default::default() }
    }

    #[test]
    fn sessions_follow_the_clock() {
        // 2027-01-04는 월요일
        for (now, want, open) in [
            (at(2027, 1, 4, 3, 0), Session::Day, false), // 일요일 밤에는 야간장이 없다
            (at(2027, 1, 4, 8, 44), Session::Day, false),
            (at(2027, 1, 4, 8, 45), Session::Day, true),
            (at(2027, 1, 4, 15, 45), Session::Day, false),
            (at(2027, 1, 4, 17, 50), Session::Night, false),
            (at(2027, 1, 4, 18, 0), Session::Night, true),
            (at(2027, 1, 5, 5, 59), Session::Night, true),
            (at(2027, 1, 5, 6, 0), Session::Day, false),
            (at(2027, 1, 9, 5, 0), Session::Night, true), // 금요일 밤 → 토요일 새벽
            (at(2027, 1, 9, 19, 0), Session::Day, false),
        ] {
            assert_eq!((Session::at(now), Session::at(now).is_open(now)), (want, open), "{now}");
        }
    }

    #[test]
    fn expired_months_drop_out_from_the_night_before() {
        assert_eq!(expiry("202701").map(day_name).as_deref(), Some("20270114"));
        assert_eq!(expiry("202704").map(day_name).as_deref(), Some("20270408"), "1일이 목요일인 달");
        let all = [c(Kind::Future, "202706", 0.0), c(Kind::Future, "202703", 0.0), c(Kind::Call, "202701", 800.0)];
        let day = |h| months(&all, false, trade_day(at(2027, 3, 11, h, 0)));
        assert_eq!(day(10), ["202703", "202706"], "만기일 주간에는 아직 거래한다");
        assert_eq!(day(19), ["202706"], "만기일 저녁의 야간장은 다음 월물");
        assert_eq!(months(&all, true, 0), ["202701"]);
    }

    #[test]
    fn month_words() {
        let ms = ["202703".to_string(), "202706".into(), "202803".into()];
        let go = |w| month_word(w).and_then(|w| find_month(&ms, w)).map(String::as_str);
        assert_eq!(
            [go("3"), go("6월"), go("2803"), go("202706")],
            [Some("202703"), Some("202706"), Some("202803"), Some("202706")]
        );
        assert_eq!(go("12"), None);
        for strike in ["800", "1205", "802.5", "13", "0", "2713", "월", "-3"] {
            assert_eq!(month_word(strike), None, "{strike}");
        }
    }

    #[test]
    fn strikes_need_both_sides() {
        let all = [
            c(Kind::Call, "202701", 807.5),
            c(Kind::Call, "202701", 805.0),
            c(Kind::Call, "202701", 810.0),
            c(Kind::Put, "202701", 805.0),
            c(Kind::Put, "202701", 807.5),
            c(Kind::Put, "202702", 810.0),
        ];
        let s = strikes(&all, "202701");
        assert_eq!(s, [805.0, 807.5]);
        assert_eq!((nearest(&s, 806.9), nearest(&[], 1.0)), (Some(807.5), None));
        assert_eq!(
            [find_strike(&s, 807.0), find_strike(&s, 805.0), find_strike(&s, 806.0)],
            [Some(807.5), Some(805.0), None]
        );
    }
}
