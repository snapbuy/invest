//! 재무 자료형: 현금흐름표, 종목 정보, EPS. 받아 오기는 `tossinvest-brokers`의 `public`에서 한다

use std::collections::BTreeMap;

/// 한 기간의 현금흐름 (원 통화 그대로). 야후에 없는 칸은 None
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flow {
    pub operating: Option<f64>,
    pub investing: Option<f64>,
    pub financing: Option<f64>,
    /// 설비투자 (나간 돈이라 음수)
    pub capex: Option<f64>,
    pub free: Option<f64>,
    pub net_income: Option<f64>,
    pub dividends: Option<f64>,
    pub buyback: Option<f64>,
    pub revenue: Option<f64>,
    pub depreciation: Option<f64>,
    pub operating_income: Option<f64>,
}

impl Flow {
    /// 현금흐름 항목이 하나라도 있는지 (순이익만 있는 기간은 현금흐름 표에 넣지 않음)
    pub fn has_cash(&self) -> bool {
        self.operating.or(self.investing).or(self.financing).or(self.free).is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Statement {
    pub currency: String,
    /// (기간 끝 날짜, 값) 오래된 순
    pub annual: Vec<(String, Flow)>,
    pub quarterly: Vec<(String, Flow)>,
    /// 최근 4분기 합
    pub trailing: Option<(String, Flow)>,
}

impl Statement {
    /// 최근 4분기 합. 막 결산한 회사는 마지막 연도와 같아서 None
    pub fn newer_trailing(&self) -> Option<&(String, Flow)> {
        self.trailing.as_ref().filter(|(d, _)| self.annual.last().is_none_or(|(last, _)| d > last))
    }
}

/// 네이버에서 받는 종목 정보
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub name: String,
    /// (시가총액, 통화)
    pub cap: Option<(f64, String)>,
    /// 은행·보험·증권
    pub financial: bool,
    pub kosdaq: bool,
    /// 지금 PER (현재가 ÷ 최근 4분기 EPS). 적자면 없거나 0 이하
    pub per: Option<f64>,
}

/// `per`·`eps` 명령에 쓰는 한 종목의 네이버 지표
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub name: String,
    /// 네이버 현재가 (토스 현재가를 못 받을 때 씀)
    pub price: Option<f64>,
    pub eps: Option<f64>,
    /// 추정 EPS (국내 컨센서스, 해외는 없음)
    pub cns_eps: Option<f64>,
    /// 네이버 업종 코드. ETF 등 업종이 없으면 None
    pub industry: Option<String>,
}

/// 종목의 업종
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sector {
    Industry(String),
    /// ETF·ETN. 여러 종목을 담고 있어 한 업종으로 보지 않는다
    Fund,
    /// 업종 정보가 없거나 조회하지 못함
    Unknown,
}

/// 업종 평균을 낼 때 쓰는 한 종목. EPS와 주가는 같은 통화
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peer {
    pub price: f64,
    pub cap: f64,
    pub eps: f64,
}

/// 한 업종의 PER·EPS 평균과 중간값
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Industry {
    pub name: String,
    /// 시가총액 합 ÷ 순이익 합. 적자 종목은 뺀다
    pub per: Option<f64>,
    pub per_median: Option<f64>,
    /// PER을 낸 흑자 종목 수
    pub per_count: usize,
    /// 적자까지 넣은 단순 평균
    pub eps: Option<f64>,
    pub eps_median: Option<f64>,
    pub eps_count: usize,
}

impl Industry {
    /// EPS가 주가보다 큰 종목(이익이든 손실이든)은 뺀다. 대개 주식을 여러 번 합쳐 주식 수가 맞지 않는 자료이고,
    /// 하나만 섞여도 평균이 통째로 틀어진다 (EPS가 -210만 달러로 오는 종목도 있다)
    pub fn of(name: String, peers: &[Peer]) -> Self {
        let sane: Vec<&Peer> =
            peers.iter().filter(|p| p.price > 0.0 && p.cap > 0.0 && p.eps.abs() <= p.price).collect();
        let profit: Vec<&Peer> = sane.iter().copied().filter(|p| p.eps > 0.0).collect();
        let cap: f64 = profit.iter().map(|p| p.cap).sum();
        let income: f64 = profit.iter().map(|p| p.cap * p.eps / p.price).sum();
        let eps: Vec<f64> = sane.iter().map(|p| p.eps).collect();
        Self {
            name,
            per: (income > 0.0).then_some(cap / income),
            per_median: median(profit.iter().map(|p| p.price / p.eps).collect()),
            per_count: profit.len(),
            eps: (!eps.is_empty()).then(|| eps.iter().sum::<f64>() / eps.len() as f64),
            eps_count: eps.len(),
            eps_median: median(eps),
        }
    }
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    (n > 0).then(|| (v[(n - 1) / 2] + v[n / 2]) / 2.0)
}

/// 주당 순이익(최근 4분기)과 주당 순자산
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PerShare {
    pub eps: f64,
    pub bps: f64,
}

impl PerShare {
    /// 자기자본이익률(%). 자본잠식이면 뜻이 없어 None
    pub fn roe(&self) -> Option<f64> {
        (self.bps > 0.0).then_some(self.eps / self.bps * 100.0)
    }

    pub fn pbr(&self, price: f64) -> Option<f64> {
        (self.bps > 0.0 && price > 0.0).then_some(price / self.bps)
    }
}

/// 지난 결산 때의 ROE(%)와 PBR(배)
#[derive(Debug, Clone, PartialEq)]
pub struct PastValue {
    /// "YYYY-MM"
    pub month: String,
    pub roe: f64,
    pub pbr: f64,
}

/// 한 연도·분기의 EPS 또는 PER
#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    /// "YYYY-MM"
    pub month: String,
    /// PER은 적자면 0 이하
    pub value: f64,
    /// 아직 발표 전인 컨센서스 추정치
    pub estimate: bool,
}

/// EPS·PER 추이 (오래된 순)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct History {
    pub currency: String,
    pub quarterly: Vec<Point>,
    pub annual: Vec<Point>,
}

/// `ns`·`cs` 명령에 쓰는 한 종목의 주식 수
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShareCount {
    pub name: String,
    /// 발행주식수 (이 종목으로 상장된 주식 수)
    pub issued: Option<f64>,
    pub float: Option<FloatShares>,
}

/// 유통주식수 (대주주 등이 묶어 둔 주식을 뺀 수). 우선주나 클래스주가 있는 회사는 모두 합친 회사 전체 기준이다
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloatShares {
    pub floating: f64,
    /// 회사 전체 주식수 (자사주 제외)
    pub total: f64,
    /// 이 종목 말고도 우선주·클래스주가 있음
    pub multi_class: bool,
}

impl FloatShares {
    /// `outstanding`은 이 종목만, `total`은 회사 전체. 유통 수와 전체 수의 단위가 다르면 None:
    /// ADR은 유통만 본주로 세어 전체보다 많고, BRK.B는 유통만 A주로 세어 0.1%도 안 된다
    pub fn new(floating: f64, outstanding: f64, total: f64) -> Option<Self> {
        let ratio = floating / total;
        // 비상장 클래스가 조금 있거나 두 수의 기준일이 다른 정도(1%)는 한 종목으로 본다
        (0.01..=1.0).contains(&ratio).then_some(Self { floating, total, multi_class: total > outstanding * 1.01 })
    }

    pub fn ratio(&self) -> f64 {
        self.floating / self.total
    }
}

/// 한 기간의 항목들 (야후 항목 이름 → 원 통화 금액)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Period {
    pub date: String,
    /// "2025-12" 또는 "최근4분기"
    pub label: String,
    /// 아직 발표 전인 컨센서스 추정치
    pub estimate: bool,
    pub values: BTreeMap<String, f64>,
}

impl Period {
    pub fn get(&self, name: &str) -> Option<f64> {
        self.values.get(name).copied()
    }

    /// `names` 항목을 다른 기간의 값으로 채운다
    pub fn fill_from(&mut self, other: &Period, names: &[&str]) {
        for n in names {
            if let Some(v) = other.get(n) {
                self.values.insert(n.to_string(), v);
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Items {
    pub currency: String,
    /// 오래된 순, 최근 4년
    pub annual: Vec<Period>,
    /// 오래된 순, 최근 5분기
    pub quarterly: Vec<Period>,
    /// 최근 4분기 합. 마지막 연도보다 새로울 때만
    pub trailing: Option<Period>,
}

/// PER = 현재가 ÷ EPS. EPS가 0 이하(적자)면 의미가 없어 None
pub fn per(price: Option<f64>, eps: Option<f64>) -> Option<f64> {
    let (p, e) = (price?, eps?);
    (e > 0.0).then_some(p / e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn industry_average_skips_losses_and_broken_eps() {
        let p = |price, cap, eps| Peer { price, cap, eps };
        // PER 10배(시총 900), 30배(시총 300), 적자, 주식 수가 안 맞는 두 종목
        let peers = [
            p(100.0, 900.0, 10.0),
            p(30.0, 300.0, 1.0),
            p(20.0, 50.0, -5.0),
            p(8.0, 160.0, 33711.0),
            p(1.0, 9.0, -2e6),
        ];
        let i = Industry::of("반도체".into(), &peers);
        assert_eq!((i.per, i.per_median, i.per_count), (Some(12.0), Some(20.0), 2));
        assert_eq!((i.eps, i.eps_median, i.eps_count), (Some(2.0), Some(1.0), 3));
        let none = Industry::of(String::new(), &[p(20.0, 50.0, -5.0)]);
        assert_eq!((none.per, none.per_median, none.eps), (None, None, Some(-5.0)));
        assert_eq!(Industry::of(String::new(), &[]).eps, None);
    }

    #[test]
    fn per_from_price_and_eps() {
        assert!((per(Some(174800.0), Some(31809.0)).unwrap() - 5.495).abs() < 0.01);
        assert_eq!(per(Some(100.0), Some(-3.0)), None);
        assert_eq!(per(None, Some(3.0)), None);
    }

    #[test]
    fn float_needs_the_same_unit_as_total() {
        // 삼성전자: 보통주 57.1억, 우선주까지 65.1억
        let f = FloatShares::new(5_154_964_333.0, 5_709_556_199.0, 6_511_927_402.0).unwrap();
        assert!(f.multi_class && (f.ratio() - 0.7916).abs() < 1e-3);
        assert!(!FloatShares::new(565_145_692.0, 705_173_324.0, 705_173_324.0).unwrap().multi_class);
        // TSM(ADR), BRK.B
        assert_eq!(FloatShares::new(37_842_996_515.0, 5_186_472_994.0, 5_186_472_994.0), None);
        assert_eq!(FloatShares::new(1_229_166.0, 1_403_805_594.0, 2_124_519_233.0), None);
    }
}
