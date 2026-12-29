//! 전략을 과거 봉에 돌려 보기. 백테스트와 "규칙대로 했다면 지금 보유 중인지"가 이 결과를 함께 쓴다
//!
//! 사고파는 방식은 모든 전략이 같다.
//! - 종가로 판단하고 **다음 봉 시가**에 전액 사거나 전량 판다 (그날 종가를 보고 그 가격에 사는 일을 막는다).
//! - 한 번에 한 번만 산다. 보유 중의 매수 신호와 보유하지 않을 때의 매도 신호는 무시한다. 공매도는 없다.
//! - 손절·익절도 종가로 판단해 다음 봉 시가에 판다. 그래서 급락하면 정한 비율보다 더 잃을 수 있다.

use tossinvest_core::candle::Candle;

use super::{pct, Params, Signal, Strategy};
use crate::strategy::{hold_result, Backtest, Trade};

/// 마지막 봉이 끝난 뒤의 상태와 다음 봉 시가에 할 일
#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    /// 보유하지 않음, 계속 기다림
    Wait,
    Buy,
    /// 보유 유지
    Keep,
    /// 매도. 전략 신호가 아니라 손절·익절 때문이면 그 이유
    Sell(Option<&'static str>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub backtest: Backtest,
    pub next: Next,
}

struct Position {
    at: usize,
    price: f64,
    /// 산 뒤 가장 높았던 종가 (산 가격부터)
    peak: f64,
}

/// 손절·익절에 걸렸으면 이유
fn risk_exit(p: &Params, pos: &Position, close: f64) -> Option<&'static str> {
    let r = p.risk();
    let gain = pct(close, pos.price);
    if r.stop > 0.0 && gain <= -r.stop {
        Some("손절")
    } else if r.take > 0.0 && gain >= r.take {
        Some("익절")
    } else if r.trail > 0.0 && pct(close, pos.peak) <= -r.trail {
        Some("고점 대비 하락")
    } else {
        None
    }
}

fn decide(s: &Strategy, p: &Params, seen: &[Candle], pos: Option<&Position>) -> Next {
    let signal = s.check(seen, p).map_or(Signal::Hold, |v| v.signal);
    let Some(pos) = pos else {
        return if signal == Signal::Buy { Next::Buy } else { Next::Wait };
    };
    match (risk_exit(p, pos, seen[seen.len() - 1].c), signal) {
        (Some(why), _) => Next::Sell(Some(why)),
        (None, Signal::Sell) => Next::Sell(None),
        _ => Next::Keep,
    }
}

/// 마지막 `days`개 봉에서 사고판 결과. 그 앞의 봉은 지표 계산에만 쓴다.
/// `fee`는 매수·매도마다 붙는 비용 비율(소수). 봉이 `days + need`개보다 적으면 None
pub fn run(s: &Strategy, p: &Params, cs: &[Candle], days: usize, fee: f64) -> Option<Run> {
    let start = cs.len().checked_sub(days)?;
    if days == 0 || start < (s.need)(p).max(1) || cs.iter().any(|c| !(c.o > 0.0 && c.c > 0.0)) {
        return None;
    }
    let (mut cash, mut value, mut top, mut mdd) = (1.0_f64, 1.0_f64, 1.0_f64, 0.0_f64);
    let mut pos: Option<Position> = None;
    let mut trades = Vec::new();
    let trade = |pos: &Position, exit_at: usize, exit: f64, open: bool| {
        let sell_fee = if open { 1.0 } else { 1.0 - fee };
        Trade {
            entry_ts: cs[pos.at].ts.clone(),
            entry: pos.price,
            exit_ts: cs[exit_at].ts.clone(),
            exit,
            ret: (1.0 - fee) * exit / pos.price * sell_fee - 1.0,
            open,
        }
    };
    let mut next = decide(s, p, &cs[..start], None);
    for (i, c) in cs.iter().enumerate().skip(start) {
        match next {
            Next::Buy => {
                cash *= 1.0 - fee;
                pos = Some(Position { at: i, price: c.o, peak: c.o });
            }
            Next::Sell(_) => {
                if let Some(held) = pos.take() {
                    cash *= c.o / held.price * (1.0 - fee);
                    trades.push(trade(&held, i, c.o, false));
                }
            }
            Next::Wait | Next::Keep => {}
        }
        value = cash;
        if let Some(held) = &mut pos {
            held.peak = held.peak.max(c.c);
            value *= c.c / held.price;
        }
        top = top.max(value);
        mdd = mdd.max(1.0 - value / top);
        next = decide(s, p, &cs[..=i], pos.as_ref());
    }
    let last = cs.len() - 1;
    if let Some(held) = &pos {
        trades.push(trade(held, last, cs[last].c, true));
    }
    let (buy_hold, buy_hold_mdd) = hold_result(&cs[start..])?;
    let backtest = Backtest {
        trades,
        total: value - 1.0,
        buy_hold,
        mdd,
        buy_hold_mdd,
        from: cs[start].ts.clone(),
        to: cs[last].ts.clone(),
    };
    Some(Run { backtest, next })
}
