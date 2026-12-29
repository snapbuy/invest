//! 매매 전략 모음 (네트워크·화면·주문 없음). 전략 하나가 `rules/` 아래 파일 하나다
//!
//! 규칙과 기본값은 한국투자증권 Open API 예제(github.com/koreainvestment/open-trading-api의
//! `strategy_builder`, `backtester`)에 실린 10개 전략을 참고해 새로 썼고, `combo`는 그 조건을 묶은 것이다.
//! 예제와 다르게 한 곳은 각 전략 파일의 머리말에 적었다.
//!
//! ## 고치기
//! - 숫자(기간, 기준 %)만 바꾸기: 그 전략 파일의 `PARAMS`와 `risk`. 한 번만 바꿔 보려면 `tt stg bt golden 005930 -p short=10`.
//! - 매수·매도 조건 바꾸기: 그 전략 파일의 `judge()`. 신호 표와 백테스트가 같은 함수를 부르므로 함께 바뀐다.
//! - 전략 추가: 파일을 하나 만들어 [`Strategy`] 상수를 채우고, 아래 `mod` 줄과 [`ALL`]에 한 줄씩 더한다.
//!   목록·도움말·신호 표·백테스트에는 저절로 나온다.
//! - 사고파는 방식(다음 날 시가 체결, 손절·익절, 비용): [`engine`].
//!
//! 고친 뒤 `cargo test -p tossinvest-analytics rules`를 돌린다. 모든 전략에 같은 검사(미래 봉을 보지 않는지,
//! `need()`가 충분한지 등)를 한다.

pub mod engine;

mod breakout;
mod close;
mod combo;
mod disparity;
mod golden;
mod high52;
mod momentum;
mod revert;
mod squeeze;
mod streak;
mod trend;

use tossinvest_core::candle::Candle;

pub use crate::strategy::Signal;

/// 등록된 전략. 화면에는 이 순서로 나온다
pub const ALL: [&Strategy; 11] = [
    &golden::STRATEGY,
    &momentum::STRATEGY,
    &trend::STRATEGY,
    &streak::STRATEGY,
    &high52::STRATEGY,
    &breakout::STRATEGY,
    &squeeze::STRATEGY,
    &close::STRATEGY,
    &disparity::STRATEGY,
    &revert::STRATEGY,
    &combo::STRATEGY,
];

/// 전략 하나의 설명, 기본값, 규칙
pub struct Strategy {
    /// 명령에 쓰는 이름 (영문 소문자와 숫자)
    pub id: &'static str,
    pub name: &'static str,
    /// 추세, 돌파, 역추세처럼 성격을 나타내는 말
    pub kind: &'static str,
    pub buy: &'static str,
    pub sell: &'static str,
    pub params: &'static [Param],
    pub risk: Risk,
    /// 판단에 필요한 봉 수
    pub need: fn(&Params) -> usize,
    /// 마지막 봉의 종가까지 보고 내리는 판단. 봉은 `need()`개 이상이고 오래된 것이 먼저다.
    /// 보유 여부는 모른다 (손절·익절과 중복 매수 방지는 [`engine`]이 한다)
    pub judge: fn(&[Candle], &Params) -> Verdict,
}

/// 바꿀 수 있는 숫자 하나
pub struct Param {
    pub key: &'static str,
    pub label: &'static str,
    pub default: f64,
    pub min: f64,
    pub max: f64,
    /// 기간처럼 정수만 받는 값
    pub int: bool,
}

impl Param {
    const fn days(key: &'static str, label: &'static str, default: usize, min: usize, max: usize) -> Param {
        Param { key, label, default: default as f64, min: min as f64, max: max as f64, int: true }
    }

    const fn num(key: &'static str, label: &'static str, default: f64, min: f64, max: f64) -> Param {
        Param { key, label, default, min, max, int: false }
    }
}

/// 산 가격 대비 청산 기준(%). 0이면 쓰지 않는다
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Risk {
    pub stop: f64,
    pub take: f64,
    /// 산 뒤 가장 높았던 종가에서 이만큼 내리면 판다
    pub trail: f64,
}

impl Risk {
    const NONE: Risk = Risk { stop: 0.0, take: 0.0, trail: 0.0 };

    const fn stop(pct: f64) -> Risk {
        Risk { stop: pct, ..Risk::NONE }
    }

    const fn stop_take(stop: f64, take: f64) -> Risk {
        Risk { stop, take, trail: 0.0 }
    }
}

/// 손절·익절은 모든 전략이 같은 이름으로 받는다. 기본값은 전략마다 [`Strategy::risk`]에 있다
const RISK_PARAMS: [Param; 3] = [
    Param::num("stop", "손절 %, 0이면 안 함", 0.0, 0.0, 90.0),
    Param::num("take", "익절 %, 0이면 안 함", 0.0, 0.0, 1000.0),
    Param::num("trail", "최고 종가 대비 하락 매도 %, 0이면 안 함", 0.0, 0.0, 90.0),
];

/// 전략 하나에 쓸 숫자들
#[derive(Clone, Debug, PartialEq)]
pub struct Params(Vec<(&'static str, f64)>);

impl Params {
    /// 등록하지 않은 이름이면 전략 코드의 오타이므로 멈춘다 (전략마다 테스트가 확인한다)
    pub fn get(&self, key: &str) -> f64 {
        self.0.iter().find(|(k, _)| *k == key).unwrap_or_else(|| panic!("PARAMS에 없는 값: {key}")).1
    }

    pub fn days(&self, key: &str) -> usize {
        self.get(key) as usize
    }

    pub fn risk(&self) -> Risk {
        Risk { stop: self.get("stop"), take: self.get("take"), trail: self.get("trail") }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&'static str, f64)> + '_ {
        self.0.iter().copied()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub signal: Signal,
    /// 왜 그런지 한 줄 (지표 값 포함)
    pub why: String,
}

/// 매수 조건과 매도 조건을 신호로. 둘 다 맞으면 매도가 먼저다
fn verdict(buy: bool, sell: bool, why: String) -> Verdict {
    let signal = if sell {
        Signal::Sell
    } else if buy {
        Signal::Buy
    } else {
        Signal::Hold
    };
    Verdict { signal, why }
}

pub fn find(id: &str) -> Option<&'static Strategy> {
    ALL.into_iter().find(|s| s.id == id)
}

impl Strategy {
    /// 전략 고유 값 다음에 손절·익절. 기본값은 [`Self::defaults`]에 있다
    pub fn all_params(&self) -> impl Iterator<Item = &'static Param> {
        self.params.iter().chain(&RISK_PARAMS)
    }

    pub fn defaults(&self) -> Params {
        let own = self.params.iter().map(|p| (p.key, p.default));
        let r = self.risk;
        Params(own.chain([("stop", r.stop), ("take", r.take), ("trail", r.trail)]).collect())
    }

    /// 기본값에서 몇 개만 바꾼 값
    pub fn with(&self, changes: &[(String, f64)]) -> Result<Params, String> {
        let mut out = self.defaults();
        for (key, v) in changes {
            let p = self.all_params().find(|p| p.key == key).ok_or_else(|| {
                let keys: Vec<&str> = self.all_params().map(|p| p.key).collect();
                format!("{}에 없는 값: {key} (바꿀 수 있는 값: {})", self.id, keys.join(", "))
            })?;
            if !(p.min..=p.max).contains(v) || (p.int && v.fract() != 0.0) {
                let int = if p.int { " 정수" } else { "" };
                return Err(format!("{key}({})는 {}~{}{int}여야 합니다: {v}", p.label, p.min, p.max));
            }
            if let Some(slot) = out.0.iter_mut().find(|(k, _)| k == key) {
                slot.1 = *v;
            }
        }
        Ok(out)
    }

    /// 마지막 봉의 판단. 봉이 모자라면 None
    pub fn check(&self, cs: &[Candle], p: &Params) -> Option<Verdict> {
        (cs.len() >= (self.need)(p)).then(|| (self.judge)(cs, p))
    }
}

// ───────────────────────── 전략들이 함께 쓰는 계산 ─────────────────────────

fn tail(cs: &[Candle], n: usize) -> &[Candle] {
    &cs[cs.len() - n..]
}

/// 끝에서 `ago`봉 전의 종가 (0이면 마지막)
fn close_at(cs: &[Candle], ago: usize) -> f64 {
    cs[cs.len() - 1 - ago].c
}

/// 마지막 n개 종가의 평균
fn mean(cs: &[Candle], n: usize) -> f64 {
    tail(cs, n).iter().map(|c| c.c).sum::<f64>() / n as f64
}

/// 마지막 n개 봉의 최고가
fn highest(cs: &[Candle], n: usize) -> f64 {
    tail(cs, n).iter().fold(f64::MIN, |m, c| m.max(c.h))
}

/// a가 b보다 몇 % 높은지
fn pct(a: f64, b: f64) -> f64 {
    (a / b - 1.0) * 100.0
}

/// 전날 종가 대비 등락률(%)
fn change(cs: &[Candle]) -> f64 {
    pct(close_at(cs, 0), close_at(cs, 1))
}

#[cfg(test)]
mod tests;
