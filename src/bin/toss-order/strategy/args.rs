//! 전략 이름·기간·비용 인자 해석과, 매수 신호에서 낼 주문 본문 (네트워크 없음)

use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use tossinvest_analytics::strategy::{
    check_periods, DEFAULT_BOL_MULT, DEFAULT_BOL_PERIOD, DEFAULT_FAST, DEFAULT_FEE_PCT, DEFAULT_SLOW,
};
use tossinvest_tui::bollinger::{as_period, MAX_PERIOD};

use crate::{
    api::client_order_id,
    cli::{expire_date, today_kst, Args, USAGE},
    cond::build_oto,
    order::build_order,
};

/// 한 번에 받을 일봉 최대 개수 (백테스트 --days 상한)
pub const MAX_DAYS: usize = 1000;

const STRATEGIES: &str = "ma-cross, bol";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// 이동평균 교차
    MaCross { fast: usize, slow: usize },
    /// 볼린저 밴드 하단에 지정가 매수 후 홀딩 (매도 없음)
    Bol { period: usize, k: f64 },
}

/// 전략 종류와, 전략 이름·기간을 뗀 나머지 인자
#[derive(Clone)]
pub struct Strat {
    pub kind: Kind,
    pub args: Args,
}

impl Strat {
    /// 매수 신호에서 낼 주문을 인증 전에 만들어 입력 오류를 바로 드러낸다
    pub fn check_buy(&self) -> Result<()> {
        match self.kind {
            Kind::MaCross { .. } => build_strategy_buy(&self.args).map(|_| ()),
            // 실제 가격은 일봉을 받아야 정해지므로 자리만 채워 검증한다
            Kind::Bol { .. } => build_order("BUY", &bol_buy_args(&self.args, "1")?, &client_order_id()).map(|_| ()),
        }
    }
}

/// `[ma-cross] <종목> ...` 또는 `bol [기간] <종목> ...` (`bol30`도 가능). 전략 이름을 생략하면 ma-cross
pub fn strategy_args(a: &Args) -> Result<Strat> {
    let mut args = a.clone();
    let name = args.positional.first().map(|s| s.to_lowercase()).unwrap_or_default();
    // "bol" → Some(""), "bol30" → Some("30")
    let bol = name.strip_prefix("bol").filter(|r| r.is_empty() || as_period(r).is_some());
    if bol.is_some() || name == "ma-cross" {
        args.positional.remove(0);
    }
    let kind = if let Some(suffix) = bol {
        if args.fast.is_some() || args.slow.is_some() {
            bail!("--fast·--slow는 ma-cross 전용입니다 (bol 기간은 `bol 30 <종목>`처럼 적으세요)");
        }
        let mut period = as_period(suffix);
        if let Some(n) = args.positional.first().and_then(|s| as_period(s)) {
            if period.is_some() {
                bail!("기간을 두 번 지정했습니다: {n}");
            }
            args.positional.remove(0);
            period = Some(n);
        }
        let (period, k) = (period.unwrap_or(DEFAULT_BOL_PERIOD), args.mult.unwrap_or(DEFAULT_BOL_MULT));
        if !(2..=MAX_PERIOD).contains(&period) {
            bail!("볼린저 밴드 기간은 2~{MAX_PERIOD}일이어야 합니다 (받은 값: {period})");
        }
        if !(k > 0.0 && k <= 10.0) {
            bail!("표준편차 배수는 0보다 크고 10 이하여야 합니다: {k}");
        }
        Kind::Bol { period, k }
    } else {
        if args.mult.is_some() {
            bail!("-k(--mult)는 bol 전략 전용입니다");
        }
        let (fast, slow) = periods(&args)?;
        Kind::MaCross { fast, slow }
    };
    if args.positional.is_empty() {
        bail!("종목이 필요합니다 (전략: {STRATEGIES})\n\n{USAGE}");
    }
    Ok(Strat { kind, args })
}

fn periods(a: &Args) -> Result<(usize, usize)> {
    let (fast, slow) = (a.fast.unwrap_or(DEFAULT_FAST), a.slow.unwrap_or(DEFAULT_SLOW));
    check_periods(fast, slow).map_err(|e| anyhow!(e))?;
    if slow > MAX_DAYS / 2 {
        bail!("--slow는 {}일 이하로 지정하세요", MAX_DAYS / 2);
    }
    Ok((fast, slow))
}

/// --fee "0.1" / "0.1%" → 0.001
pub fn fee_rate(a: &Args) -> Result<f64> {
    let Some(s) = &a.fee else { return Ok(DEFAULT_FEE_PCT / 100.0) };
    let r: f64 = s.trim().trim_end_matches('%').parse().map_err(|_| anyhow!("--fee는 % 숫자 (예: 0.1): {s}"))?;
    if !(0.0..=5.0).contains(&r) {
        bail!("--fee는 0~5% 사이로 지정하세요: {s}");
    }
    Ok(r / 100.0)
}

/// 이동평균 교차가 매수 신호에서 낼 주문
pub fn build_strategy_buy(a: &Args) -> Result<(Value, String)> {
    if a.take_profit.is_some() {
        build_oto(a, &client_order_id(), &expire_date(a.expire.as_deref(), today_kst())?, None)
    } else {
        build_order("BUY", a, &client_order_id())
    }
}

/// 볼린저 하단 매수 주문의 인자: 수량은 사용자가, 지정가는 전략이 정한다
pub fn bol_buy_args(a: &Args, price: &str) -> Result<Args> {
    if a.price.is_some() {
        bail!("bol 전략은 밴드 하단을 지정가로 쓰므로 -p를 받지 않습니다");
    }
    if a.amount.is_some() {
        bail!("bol 전략은 지정가 주문이라 --amount 대신 수량(주)을 지정하세요");
    }
    if a.take_profit.is_some() {
        bail!("bol 전략은 매도 없이 홀딩하므로 --take-profit을 받지 않습니다");
    }
    Ok(Args { price: Some(price.to_string()), ..a.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{parse, tests::args};

    #[test]
    fn strategy_args_strip_optional_name() {
        assert_eq!(strategy_args(&args("ma-cross 005930 10")).unwrap().args.positional, ["005930", "10"]);
        assert_eq!(strategy_args(&args("MA-CROSS aapl")).unwrap().args.positional, ["aapl"]);
        assert_eq!(strategy_args(&args("005930")).unwrap().args.positional, ["005930"]);
        assert!(strategy_args(&args("ma-cross")).is_err());
        assert!(strategy_args(&args("")).is_err());
    }

    #[test]
    fn bol_args_take_optional_period() {
        let s = |x: &str| strategy_args(&args(x));
        for (x, period, k, rest) in [
            ("bol 005930 10", 30, 2.0, vec!["005930", "10"]),
            ("bol 60 aapl 3", 60, 2.0, vec!["aapl", "3"]),
            ("BOL20 nvda -k 2.5", 20, 2.5, vec!["nvda"]),
        ] {
            let r = s(x).unwrap();
            assert_eq!(r.kind, Kind::Bol { period, k }, "{x}");
            assert_eq!(r.args.positional, rest, "{x}");
        }
        for bad in
            ["bol", "bol 30", "bol 1 aapl", "bol 501 aapl", "bol20 30 aapl", "bol aapl --fast 5", "bol aapl -k 0"]
        {
            assert!(s(bad).is_err(), "{bad}");
        }
        assert!(s("aapl -k 2").is_err()); // -k는 bol 전용
        assert_eq!(s("bolt 3").unwrap().args.positional, ["bolt", "3"]); // bol로 시작하는 티커
    }

    #[test]
    fn strategy_periods_and_fee() {
        assert_eq!(periods(&args("x")).unwrap(), (DEFAULT_FAST, DEFAULT_SLOW));
        assert_eq!(periods(&args("x --fast 5 --slow 20")).unwrap(), (5, 20));
        assert!(periods(&args("x --fast 60 --slow 20")).is_err());
        assert!(periods(&args("x --fast 5 --slow 900")).is_err());
        assert!(parse(&["--fast".into(), "abc".into()]).is_err());
        assert!((fee_rate(&args("x")).unwrap() - DEFAULT_FEE_PCT / 100.0).abs() < 1e-12);
        assert!((fee_rate(&args("x --fee 0.25%")).unwrap() - 0.0025).abs() < 1e-12);
        assert_eq!(fee_rate(&args("x --fee 0")).unwrap(), 0.0);
        assert!(fee_rate(&args("x --fee 10")).is_err());
        assert!(fee_rate(&args("x --fee abc")).is_err());
    }

    #[test]
    fn strategy_buy_order_is_validated_before_auth() {
        let s = |x: &str| build_strategy_buy(&strategy_args(&args(x)).unwrap().args);
        let (b, _) = s("ma-cross 005930 10").unwrap();
        assert_eq!(
            (b["side"].as_str(), b["orderType"].as_str(), b["quantity"].as_str()),
            (Some("BUY"), Some("MARKET"), Some("10"))
        );
        let (b, _) = s("aapl --amount 100").unwrap();
        assert_eq!(b["orderAmount"], "100");
        let (b, _) = s("aapl 3 -p 190 --take-profit 5%").unwrap();
        assert_eq!(b["type"], "OTO");
        // 수량이 없거나, 지정가 없이 익절을 걸면 인증 전에 거부
        assert!(s("ma-cross 005930").is_err());
        assert!(s("aapl 3 --take-profit 5%").is_err());
    }
}
