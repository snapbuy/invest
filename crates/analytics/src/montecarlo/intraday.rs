//! 장중 몬테카를로: 최근 1분봉의 등락으로 앞으로 몇 분~몇 시간의 가격 경로를 만든다
//!
//! 개장 직후와 점심때는 변동성이 크게 다르므로 걸음마다 같은 시간대(앞뒤 15분)의 등락에서만 뽑는다.
//! 체결(틱)을 그대로 뽑지 않는 이유: 체결가는 매수·매도 호가 사이를 오가서 변동성이 실제보다 크게 잡힌다.

use std::collections::BTreeMap;

use tossinvest_core::candle::Candle;
use tossinvest_core::date::{market_offset, session_minutes, unix};

use super::{run_paths, Day, Rng, Sim};

/// 같은 시간대로 볼 앞뒤 폭(분)
const NEAR: i64 = 15;
/// 한 시간대의 표본이 이보다 적으면 거래가 없는 시간으로 본다
const MIN_POOL: usize = 30;
/// 봉 사이가 이보다 벌어지면 장이 끊긴 것으로 보고 등락에 넣지 않음 (국내 마감 동시호가 10분은 이어진 것으로)
const MAX_GAP: i64 = 15;
const DAY_MINUTES: i64 = 1440;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Bar {
    h: f64,
    l: f64,
    c: f64,
}

/// 1분봉 모음. 키는 봉이 시작한 분(유닉스 분)
#[derive(Clone, Debug)]
pub struct Minutes {
    kr: bool,
    bars: BTreeMap<i64, Bar>,
    /// 마지막 체결이 들어간 분
    traded: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// 앞으로 몇 분
    pub minutes: usize,
    pub paths: usize,
    pub target: Option<f64>,
    pub stop: Option<f64>,
    pub seed: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Forecast {
    /// `sigma`는 전체 구간의 로그수익률 표준편차
    pub sim: Sim,
    /// 실제로 계산한 분. 그 전에 거래 시간이 끝나면 요청보다 짧음
    pub minutes: usize,
    /// 지금 거래가 없어 다음 정규장 개장 직후로 계산했는지
    pub next_open: bool,
}

impl Minutes {
    pub fn new(kr: bool) -> Self {
        Minutes { kr, bars: BTreeMap::new(), traded: None }
    }

    /// REST 1분봉을 넣거나 덮어쓴다. 토스 1분봉의 시각은 봉이 끝난 시각이다
    pub fn insert(&mut self, cs: &[Candle]) {
        for c in cs.iter().filter(|c| c.c > 0.0) {
            if let Some(t) = unix(&c.ts) {
                let l = if c.l > 0.0 { c.l.min(c.c) } else { c.c };
                let (at, h) = (t.div_euclid(60) - 1, c.h.max(c.c));
                // 아직 진행 중인 분은 REST 응답보다 실시간 체결가가 더 새것이다
                let c = self.bars.get(&at).filter(|_| self.traded == Some(at)).map_or(c.c, |b| b.c);
                self.bars.insert(at, Bar { h: h.max(c), l: l.min(c), c });
            }
        }
    }

    /// 체결 하나를 그 분의 봉에 반영. 이미 다음 분 체결을 받은 뒤 늦게 온 것은 버린다
    pub fn trade(&mut self, price: f64, secs: i64) -> bool {
        let min = secs.div_euclid(60);
        if !(price.is_finite() && price > 0.0) || self.bars.last_key_value().is_some_and(|(&k, _)| min < k) {
            return false;
        }
        let b = self.bars.entry(min).or_insert(Bar { h: price, l: price, c: price });
        *b = Bar { h: b.h.max(price), l: b.l.min(price), c: price };
        self.traded = Some(min);
        true
    }

    /// 마지막 가격
    pub fn price(&self) -> Option<f64> {
        self.bars.last_key_value().map(|(_, b)| b.c)
    }

    /// 최근 `n`분의 종가 (오래된 것이 먼저, 마지막이 현재가). 거래가 없던 분은 직전 가격, 장이 끊긴 사이는 건너뜀
    pub fn recent(&self, n: usize) -> Vec<f64> {
        let mut out = Vec::new();
        let mut it = self.bars.iter().rev().peekable();
        while let Some((&at, b)) = it.next() {
            out.push(b.c);
            if let Some(&(&prev, p)) = it.peek() {
                if at - prev <= MAX_GAP {
                    out.extend((1..at - prev).map(|_| p.c));
                }
            }
            if out.len() > n {
                break;
            }
        }
        out.truncate(n);
        out.reverse();
        out
    }

    /// 현지 시각으로 0시부터 몇 분인지
    fn of_day(&self, min: i64) -> i64 {
        (min + market_offset(self.kr, min * 60) / 60).rem_euclid(DAY_MINUTES)
    }

    /// 시간대(0~1439분) 순서로 정렬한 1분 등락
    fn moves(&self) -> Vec<(i64, Day)> {
        let mut out = Vec::new();
        for ((&a, p), (&b, x)) in self.bars.iter().zip(self.bars.iter().skip(1)) {
            if b - a > MAX_GAP {
                continue;
            }
            // 체결이 없던 분은 봉이 없다. 빼면 변동성이 부풀려지므로 등락 0으로 넣는다
            out.extend((a + 1..b).map(|m| (self.of_day(m), Day { h: 0.0, l: 0.0, c: 0.0 })));
            let c = (x.c / p.c).ln();
            out.push((self.of_day(b), Day { h: (x.h / p.c).ln().max(c), l: (x.l / p.c).ln().min(c), c }));
        }
        out.sort_by_key(|m| m.0);
        out
    }

    /// 마지막 가격에서 시작해 `now`(유닉스 초)부터의 경로를 만든다. 표본이 모자라면 None
    pub fn simulate(&self, now: i64, p: &Params) -> Option<Forecast> {
        let (&last, _) = self.bars.last_key_value()?;
        let moves = self.moves();
        let (open, close) = session_minutes(self.kr);
        // 개장·마감을 넘어 섞지 않는다: 개장 전의 조용한 등락이 개장 직후에 섞이면 변동성이 작아짐
        let part = |t: i64| {
            if t < open {
                (0, open)
            } else if t < close {
                (open, close)
            } else {
                (close, DAY_MINUTES)
            }
        };
        let pool = |t: i64| {
            let (from, to) = part(t);
            let i = moves.partition_point(|m| m.0 < (t - NEAR).max(from));
            let j = moves.partition_point(|m| m.0 < (t + NEAR + 1).min(to));
            (j - i >= MIN_POOL).then_some((i, j))
        };
        let from_now = |now_min: i64| -> Vec<(usize, usize)> {
            (0..p.minutes as i64).map_while(|k| pool(self.of_day(now_min + k))).collect()
        };
        let now_min = now.div_euclid(60);
        // 최근 봉이 없으면 휴장일이거나 거래정지
        let mut pools = if now_min - last <= MAX_GAP { from_now(now_min) } else { Vec::new() };
        let next_open = pools.is_empty();
        if next_open {
            pools = (open..close).take(p.minutes).map_while(pool).collect();
        }
        if pools.is_empty() || p.paths == 0 {
            return None;
        }
        // 오르내림을 반반으로 뒤집어 추세를 0으로 만든다. 평균을 빼면 급등한 1분 하나 때문에 나머지가 모두 하락이 된다
        let steps: Vec<&[(i64, Day)]> = pools.iter().map(|&(i, j)| &moves[i..j]).collect();
        let var: f64 = steps.iter().map(|s| s.iter().map(|m| m.1.c.powi(2)).sum::<f64>() / s.len() as f64).sum();
        let mut rng = Rng(p.seed);
        let r = run_paths(steps.len(), p.paths, p.target, p.stop, |k| {
            let d = steps[k][rng.index(steps[k].len())].1;
            if rng.uniform() < 0.5 {
                d
            } else {
                Day { h: -d.l, l: -d.h, c: -d.c }
            }
        });
        let sim = Sim {
            bands: r.bands,
            finals: r.finals,
            drawdowns: r.drawdowns,
            touch: r.touch,
            samples: moves.len(),
            sigma: var.sqrt(),
            mu: 0.0,
            ahead: None,
        };
        Some(Forecast { sim, minutes: steps.len(), next_open })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-21(월)~25(금) 국내 정규장. 09시대는 매분 ±0.2%, 그 뒤는 ±0.05%
    fn week() -> Minutes {
        let mut m = Minutes::new(true);
        let mut c = 70_000.0;
        for day in 21..=25 {
            let open = unix(&format!("2026-12-{day}T09:00:00+09:00")).unwrap();
            for i in 0..390 {
                let step = if i < 60 { 0.002 } else { 0.0005 };
                c *= if (i / 2 + day) % 2 == 0 { 1.0 + step } else { 1.0 / (1.0 + step) };
                assert!(m.trade(c, open + i * 60));
            }
        }
        m
    }

    fn at(hm: &str) -> i64 {
        unix(&format!("2026-12-25T{hm}:00+09:00")).unwrap()
    }

    fn params(minutes: usize) -> Params {
        Params { minutes, paths: 5000, target: None, stop: None, seed: 1 }
    }

    /// 금요일 `hm`까지만 남긴 자료
    fn until(hm: &str) -> Minutes {
        let mut m = week();
        m.bars.split_off(&(at(hm) / 60 + 1));
        m
    }

    #[test]
    fn rest_bar_time_is_its_end() {
        let mut m = Minutes::new(true);
        // 10:00~10:01 봉은 10:01로 온다
        let c = Candle { ts: "2026-12-25T10:01:00+09:00".into(), o: 100.0, h: 102.0, l: 99.0, c: 101.0, v: 1.0 };
        m.insert(&[c]);
        assert_eq!(m.bars.len(), 1);
        assert_eq!(m.price(), Some(101.0));
        assert!(m.trade(103.0, at("10:00") + 50));
        assert_eq!(m.bars[&(at("10:00") / 60)], Bar { h: 103.0, l: 99.0, c: 103.0 });
        // 체결을 받은 분은 늦은 REST 값이 현재가를 되돌리지 않음
        m.insert(&[Candle { ts: "2026-12-25T10:01:00+09:00".into(), o: 100.0, h: 102.0, l: 98.0, c: 101.0, v: 1.0 }]);
        assert_eq!(m.bars[&(at("10:00") / 60)], Bar { h: 103.0, l: 98.0, c: 103.0 });
        assert!(m.trade(104.0, at("10:02")));
        assert!(!m.trade(90.0, at("10:01")), "늦게 온 체결");
        assert!(!m.trade(0.0, at("10:03")));
        assert_eq!(m.recent(10), [103.0, 103.0, 104.0], "거래 없던 분은 직전 가격");
    }

    #[test]
    fn volatility_follows_time_of_day() {
        let sigma = |hm: &str| until(hm).simulate(at(hm), &params(20)).unwrap().sim.sigma;
        let (morning, noon) = (sigma("09:15"), sigma("12:00"));
        assert!((morning / (0.002 * 20f64.sqrt()) - 1.0).abs() < 0.03, "{morning}");
        assert!((noon / (0.0005 * 20f64.sqrt()) - 1.0).abs() < 0.03, "{noon}");
    }

    #[test]
    fn stops_at_close_and_uses_next_open_when_closed() {
        let f = until("15:20").simulate(at("15:20"), &params(60)).unwrap();
        assert_eq!((f.minutes, f.next_open), (10, false));
        for now in [at("16:00"), at("12:00") + 2 * 86_400] {
            let f = week().simulate(now, &params(60)).unwrap();
            assert_eq!((f.minutes, f.next_open), (60, true));
        }
        assert!(Minutes::new(true).simulate(0, &params(10)).is_none());
    }

    #[test]
    fn no_drift_and_new_trade_changes_start_price() {
        let mut m = until("12:00");
        let f = m.simulate(at("12:00"), &params(60)).unwrap();
        assert!((f.sim.bands[60][2] - 1.0).abs() < 0.001);
        assert_eq!(f, m.simulate(at("12:00"), &params(60)).unwrap(), "시드가 같으면 같은 결과");
        m.trade(71_234.0, at("12:00") + 5);
        assert_eq!(m.price(), Some(71_234.0));
    }

    #[test]
    fn one_jump_does_not_tilt_the_median() {
        let mut m = until("12:00");
        m.trade(m.price().unwrap() * 1.15, at("12:01"));
        let b = m.simulate(at("12:01"), &params(30)).unwrap().sim.bands[30];
        assert!((b[2] - 1.0).abs() < 0.002, "{b:?}");
    }

    #[test]
    fn missing_minutes_count_as_no_change() {
        let mut m = Minutes::new(true);
        m.trade(100.0, at("10:00"));
        m.trade(101.0, at("10:05"));
        m.trade(102.0, at("10:30")); // 15분 넘게 벌어짐
        let c: Vec<f64> = m.moves().iter().map(|x| x.1.c).collect();
        assert_eq!(c.len(), 5);
        assert!(c[..4].iter().all(|&x| x == 0.0) && c[4] > 0.0);
    }
}
