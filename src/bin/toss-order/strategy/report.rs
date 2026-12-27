//! 신호·백테스트 결과를 화면 문자열로 만들기 (조회·전송 없음)

use tossinvest_analytics::strategy::{Backtest, MaCross, Signal, Trade};
use tossinvest_brokers::candles::Candle;
use tossinvest_core::symbol::is_kr;
use tossinvest_tui::bollinger::Band;

use super::args::Kind;
use crate::price::fmt_price;

fn date(ts: &str) -> &str {
    ts.get(..10).unwrap_or(ts)
}

fn pct(x: f64) -> String {
    format!("{:+.1}%", x * 100.0)
}

pub fn signal_report(symbol: &str, fast: usize, slow: usize, m: &MaCross, last: &Candle) -> String {
    let kr = is_kr(symbol);
    let p = |v: f64| if kr { format!("{v:.0}") } else { format!("{v:.2}") };
    let (word, why) = match m.signal {
        Signal::Buy => ("\x1b[31m매수\x1b[0m", "골든크로스: 단기선이 장기선을 위로 뚫음".to_string()),
        Signal::Sell => ("\x1b[34m매도\x1b[0m", "데드크로스: 단기선이 장기선을 아래로 뚫음".to_string()),
        Signal::Hold => (
            "관망",
            format!(
                "교차 없음, 단기선이 장기선 {}",
                if m.fast_above() { "위 (상승 추세)" } else { "아래 (하락 추세)" }
            ),
        ),
    };
    format!(
        "이동평균 교차 ({fast}일 / {slow}일) · {symbol} · 기준 {} 종가 {}\n  {fast}일선  {}  (전일 {})\n  {slow}일선  {}  (전일 {})\n  신호    {word} ({why})",
        date(&last.ts),
        fmt_price(last.c, kr),
        p(m.fast_now),
        p(m.fast_prev),
        p(m.slow_now),
        p(m.slow_prev),
    )
}

pub fn bol_report(symbol: &str, period: usize, k: f64, b: &Band, limit: &str, last: &Candle) -> String {
    let kr = is_kr(symbol);
    let p = |v: f64| if kr { format!("{v:.0}") } else { format!("{v:.2}") };
    let gap = limit.parse::<f64>().map(|l| pct(l / last.c - 1.0)).unwrap_or_default();
    format!(
        "볼린저 하단 매수·홀딩 ({period}일, {k}σ) · {symbol} · 기준 {} 종가 {}\n  상단    {}\n  중심    {}\n  하단    {}\n  매수가  \x1b[31m{limit}\x1b[0m (기준 종가 대비 {gap}, 호가 단위로 내림) · 매도 없이 홀딩",
        date(&last.ts),
        fmt_price(last.c, kr),
        p(b.upper),
        p(b.mid),
        p(b.lower),
    )
}

pub fn backtest_report(symbol: &str, kind: Kind, fee: f64, days: usize, bt: &Backtest) -> String {
    let kr = is_kr(symbol);
    let closed: Vec<&Trade> = bt.trades.iter().filter(|t| !t.open).collect();
    let wins = closed.iter().filter(|t| t.ret > 0.0).count();
    let (title, rule) = match kind {
        Kind::MaCross { fast, slow } => {
            (format!("이동평균 교차 백테스트 ({fast}일 / {slow}일)"), "신호 다음 날 시가에 전액 매수·전량 매도")
        }
        Kind::Bol { period, k } => (
            format!("볼린저 하단 매수·홀딩 백테스트 ({period}일, {k}σ)"),
            "전날까지의 밴드 하단에 지정가, 저가가 처음 닿은 날 전액 매수 후 매도 없이 보유",
        ),
    };
    let mut out =
        format!("{title} · {symbol} · {} ~ {} (일봉 {days}개 중 신호 가능 구간)\n", date(&bt.from), date(&bt.to));
    out += &format!("  가정: {rule}, 매매마다 비용 {:.2}%\n", fee * 100.0);
    out += &format!(
        "  전략      수익률 {:>8}   최대낙폭 {:>7}   매매 {}회 (이익 {} / 손실 {}{})\n",
        pct(bt.total),
        pct(-bt.mdd),
        bt.trades.len(),
        wins,
        closed.len() - wins,
        if bt.trades.iter().any(|t| t.open) { ", 1회 보유 중" } else { "" }
    );
    out += &format!("  그냥 보유 수익률 {:>8}   최대낙폭 {:>7}\n", pct(bt.buy_hold), pct(-bt.buy_hold_mdd));
    if bt.trades.is_empty() && matches!(kind, Kind::Bol { .. }) {
        out += "  이 기간에는 하단에 닿은 날이 없어 매수하지 못했습니다.\n";
    }
    if !bt.trades.is_empty() {
        out += "  매매 내역\n";
        for t in &bt.trades {
            let exit = if t.open {
                format!("보유 중 ({} 종가 {})", date(&t.exit_ts), fmt_price(t.exit, kr))
            } else {
                format!("{} 매도 {}", date(&t.exit_ts), fmt_price(t.exit, kr))
            };
            out += &format!("    {} 매수 {} → {exit}  {}\n", date(&t.entry_ts), fmt_price(t.entry, kr), pct(t.ret));
        }
    }
    out += "  과거 성과는 앞으로의 수익을 보장하지 않습니다. 세금·호가 공백은 비용(--fee)으로만 대략 반영합니다.";
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn candle(ts: &str, c: f64) -> Candle {
        Candle { ts: ts.into(), o: c, h: c, l: c, c, v: 0.0 }
    }

    #[test]
    fn signal_report_lines() {
        let m = MaCross { fast_now: 101.0, slow_now: 100.0, fast_prev: 99.0, slow_prev: 100.0, signal: Signal::Buy };
        let r = signal_report("005930", 20, 60, &m, &candle("2026-12-14T00:00:00+09:00", 70_000.0));
        assert!(r.contains("기준 2026-12-14 종가 70000"), "{r}");
        assert!(r.contains("20일선  101  (전일 99)"), "{r}");
        assert!(r.contains("골든크로스"), "{r}");
        let m = MaCross { signal: Signal::Hold, ..m };
        let r = signal_report("AAPL", 20, 60, &m, &candle("2026-12-12T00:00:00-05:00", 190.5));
        assert!(r.contains("관망") && r.contains("상승 추세") && r.contains("101.00"), "{r}");
    }

    #[test]
    fn backtest_report_lists_trades() {
        let bt = Backtest {
            trades: vec![
                Trade {
                    entry_ts: "2026-01-02T00:00:00+09:00".into(),
                    entry: 100.0,
                    exit_ts: "2026-02-02T00:00:00+09:00".into(),
                    exit: 110.0,
                    ret: 0.098,
                    open: false,
                },
                Trade {
                    entry_ts: "2026-03-02T00:00:00+09:00".into(),
                    entry: 120.0,
                    exit_ts: "2026-04-01T00:00:00+09:00".into(),
                    exit: 118.0,
                    ret: -0.018,
                    open: true,
                },
            ],
            total: 0.078,
            buy_hold: 0.18,
            mdd: 0.05,
            buy_hold_mdd: 0.2,
            from: "2025-12-01T00:00:00+09:00".into(),
            to: "2026-04-01T00:00:00+09:00".into(),
        };
        let r = backtest_report("005930", Kind::MaCross { fast: 20, slow: 60 }, 0.001, 500, &bt);
        assert!(r.contains("2025-12-01 ~ 2026-04-01"), "{r}");
        assert!(r.contains("매매 2회 (이익 1 / 손실 0, 1회 보유 중)"), "{r}");
        assert!(r.contains("2026-01-02 매수 100 → 2026-02-02 매도 110  +9.8%"), "{r}");
        assert!(r.contains("보유 중 (2026-04-01 종가 118)"), "{r}");
        assert!(r.contains("+18.0%") && r.contains("-20.0%"), "{r}");
    }
}
