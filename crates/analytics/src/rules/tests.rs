use super::{engine::Next, *};

fn bar(i: usize, o: f64, h: f64, l: f64, c: f64) -> Candle {
    Candle { ts: format!("d{i:04}"), o, h, l, c, v: 1.0 }
}

/// 종가 목록 → 봉. 시가는 전날 종가, 고가·저가는 몸통에서 0.5%씩 밖
fn bars(closes: &[f64]) -> Vec<Candle> {
    (0..closes.len())
        .map(|i| {
            let (o, c) = (closes[i.saturating_sub(1)], closes[i]);
            bar(i, o, o.max(c) * 1.005, o.min(c) * 0.995, c)
        })
        .collect()
}

/// 신호가 두루 나오도록 크게 흔들리는 가짜 가격
fn noisy(n: usize) -> Vec<Candle> {
    let (mut seed, mut p) = (7_u64, 100.0);
    let closes: Vec<f64> = (0..n)
        .map(|i| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let r = (seed >> 33) as f64 / (1_u64 << 31) as f64 - 0.5;
            // 잠잠한 때와 흔들리는 때를 번갈아
            let size = if (i / 25) % 2 == 0 { 0.02 } else { 0.12 };
            p *= 1.0 + r * size + (i as f64 / 60.0).sin() * 0.008;
            p
        })
        .collect();
    bars(&closes)
}

fn signal(id: &str, closes: &[f64]) -> Signal {
    let s = find(id).unwrap();
    s.check(&bars(closes), &s.defaults()).unwrap().signal
}

/// 같은 값 n개 뒤에 몇 개
fn flat_then(n: usize, rest: &[f64]) -> Vec<f64> {
    [vec![100.0; n], rest.to_vec()].concat()
}

#[test]
fn every_strategy_is_well_formed() {
    for (i, s) in ALL.iter().enumerate() {
        assert!(ALL[..i].iter().all(|o| o.id != s.id), "{} 이름이 겹침", s.id);
        assert!(s.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()), "{}", s.id);
        let d = s.defaults();
        let keys: Vec<&str> = s.all_params().map(|p| p.key).collect();
        for (j, p) in s.all_params().enumerate() {
            assert!(!keys[..j].contains(&p.key), "{} {} 겹침", s.id, p.key);
            assert!((p.min..=p.max).contains(&d.get(p.key)), "{} {} 기본값이 범위 밖", s.id, p.key);
        }
    }
}

#[test]
fn every_strategy_sees_only_the_bars_it_asks_for() {
    let cs = noisy(1500);
    for s in ALL {
        // 가장 작은 값과 큰 값에서도 need()가 충분해야 한다 (모자라면 여기서 panic)
        for pick in [(|p: &Param| p.min) as fn(&Param) -> f64, |p| p.max, |p| p.default] {
            let changes: Vec<_> = s.params.iter().map(|p| (p.key.to_string(), pick(p))).collect();
            let p = s.with(&changes).unwrap();
            let need = (s.need)(&p);
            assert!(s.check(&cs[..need - 1], &p).is_none(), "{}", s.id);
            for end in (need..cs.len()).step_by(97) {
                // need()보다 앞의 봉은 결과에 영향을 주지 않는다
                assert_eq!(s.check(&cs[..end], &p), s.check(&cs[end - need..end], &p), "{} {end}", s.id);
            }
        }
        let p = s.defaults();
        let seen: Vec<Signal> = (260..cs.len()).map(|e| s.check(&cs[..e], &p).unwrap().signal).collect();
        assert!(seen.contains(&Signal::Buy), "{}: 매수 신호가 한 번도 없음", s.id);
        assert!(seen.contains(&Signal::Sell) || s.id == "high52", "{}: 매도 신호가 한 번도 없음", s.id);
    }
}

#[test]
fn params_are_checked() {
    let s = find("golden").unwrap();
    let set = |k: &str, v: f64| s.with(&[(k.to_string(), v)]);
    let p = set("short", 10.0).unwrap();
    assert_eq!((p.days("short"), p.days("long"), p.risk().stop), (10, 20, 5.0));
    assert_eq!(set("stop", 0.0).unwrap().risk().stop, 0.0);
    assert!(set("nope", 1.0).unwrap_err().contains("short, long, stop, take, trail"));
    for (k, v) in [("short", 1.0), ("short", 5.5), ("short", f64::NAN), ("stop", -1.0)] {
        assert!(set(k, v).is_err(), "{k}={v}");
    }
    assert!(find("GOLDEN").is_none());
}

#[test]
fn rules_match_their_descriptions() {
    use Signal::*;
    let up: Vec<f64> = (0..70).map(|i| 100.0 + i as f64).collect();
    let down: Vec<f64> = (0..70).map(|i| 170.0 - i as f64).collect();
    for (id, closes, want) in [
        ("golden", flat_then(25, &[110.0]), Buy),
        ("golden", flat_then(25, &[110.0, 111.0]), Hold), // 뚫은 날 하루만
        ("golden", flat_then(25, &[90.0]), Sell),
        ("momentum", up.clone(), Buy),
        ("momentum", down.clone(), Sell),
        ("momentum", flat_then(61, &[]), Hold),
        ("trend", up.clone(), Buy),
        ("trend", [up.clone(), vec![168.0]].concat(), Hold), // 추세 위지만 내린 날
        ("trend", down.clone(), Sell),
        ("streak", flat_then(3, &[101.0, 102.0, 103.0, 104.0]), Hold),
        ("streak", flat_then(3, &[101.0, 102.0, 103.0, 104.0, 105.0]), Buy),
        ("streak", flat_then(3, &[99.0, 98.0, 97.0, 96.0, 95.0]), Sell),
        ("high52", flat_then(252, &[101.0]), Buy),
        ("high52", flat_then(252, &[100.2]), Hold), // 고가(100.5)를 종가로 넘지 못함
        ("breakout", flat_then(25, &[103.0]), Buy),
        ("breakout", flat_then(25, &[103.0, 99.0]), Sell),
        ("breakout", flat_then(25, &[96.0]), Hold), // 돌파한 적이 없으면 내려도 매도가 아님
        ("squeeze", flat_then(25, &[103.5]), Buy),
        ("squeeze", flat_then(25, &[102.0]), Hold),
        ("squeeze", flat_then(25, &[99.0]), Sell),
        ("close", vec![100.0, 105.0], Buy),
        ("close", vec![100.0, 95.0], Sell),
        ("disparity", flat_then(20, &[85.0]), Buy),
        ("disparity", flat_then(20, &[115.0]), Sell),
        ("revert", flat_then(5, &[95.0]), Buy),
        ("revert", flat_then(5, &[105.0]), Sell),
        ("combo", flat_then(125, &[102.0]), Buy),
        ("combo", flat_then(125, &[98.0]), Hold), // 여유 폭 안
        ("combo", flat_then(125, &[95.0]), Sell),
    ] {
        assert_eq!(signal(id, &closes), want, "{id} {:?}", &closes[closes.len() - 3..]);
    }
    // 가격이 멈춘 날에는 종가 위치를 잴 수 없다
    let s = find("close").unwrap();
    assert_eq!(s.check(&[bar(0, 5.0, 5.0, 5.0, 5.0)], &s.defaults()).unwrap().signal, Hold);
}

fn run(id: &str, set: &[(&str, f64)], cs: &[Candle], days: usize, fee: f64) -> engine::Run {
    let s = find(id).unwrap();
    let set: Vec<_> = set.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    engine::run(s, &s.with(&set).unwrap(), cs, days, fee).unwrap()
}

#[test]
fn engine_trades_at_the_next_open() {
    // 105로 마감한 날 매수 신호 → 다음 봉 시가 106에 매수, 99로 마감한 날 매도 신호 → 다음 봉 시가 98에 매도
    let cs = [
        bar(0, 100.0, 101.0, 99.0, 100.0),
        bar(1, 100.0, 105.0, 100.0, 105.0),
        bar(2, 106.0, 111.0, 101.0, 106.0),
        bar(3, 106.0, 106.0, 105.9, 105.9),
        bar(4, 98.0, 99.0, 97.0, 98.0),
    ];
    let r = run("close", &[("stop", 0.0)], &cs, 4, 0.01);
    let t = &r.backtest.trades;
    assert_eq!((t.len(), t[0].entry, t[0].exit, t[0].open), (1, 106.0, 98.0, false));
    assert_eq!((t[0].entry_ts.as_str(), t[0].exit_ts.as_str()), ("d0002", "d0004"));
    let want = 0.99 * 98.0 / 106.0 * 0.99 - 1.0;
    assert!((t[0].ret - want).abs() < 1e-12 && (r.backtest.total - want).abs() < 1e-12);
    assert!((r.backtest.mdd + want).abs() < 1e-12);
    // 그냥 보유는 검사 구간 첫 시가(100)부터 마지막 종가(98)까지
    assert!((r.backtest.buy_hold + 0.02).abs() < 1e-12);
    assert_eq!(r.next, Next::Wait);

    // 중간에서 끊으면 그 시점의 할 일이 나온다
    let next = |n: usize| run("close", &[("stop", 0.0)], &cs[..n], n - 1, 0.0).next;
    assert_eq!((next(2), next(3), next(4)), (Next::Buy, Next::Keep, Next::Sell(None)));
}

#[test]
fn engine_exits_on_stop_take_and_trail() {
    let up = flat_then(25, &[110.0, 111.0, 125.0]);
    let sell = |set: &[(&str, f64)], closes: &[f64]| run("golden", set, &bars(closes), 5, 0.0).next;
    // 110에 매수(시가 = 전날 종가)
    assert_eq!(sell(&[], &up), Next::Sell(Some("익절")));
    assert_eq!(sell(&[("take", 0.0)], &up), Next::Keep);
    assert_eq!(sell(&[], &flat_then(25, &[110.0, 111.0, 104.0])), Next::Sell(Some("손절")));
    let back = flat_then(25, &[110.0, 125.0, 115.0]);
    assert_eq!(sell(&[("take", 0.0), ("trail", 5.0)], &back), Next::Sell(Some("고점 대비 하락")));
    assert_eq!(sell(&[("take", 0.0)], &back), Next::Keep);
}

#[test]
fn engine_never_looks_ahead_and_needs_enough_bars() {
    let cs = noisy(700);
    for s in ALL {
        let p = s.defaults();
        let full = engine::run(s, &p, &cs, 400, 0.001).unwrap().backtest;
        // 뒤 100봉을 다른 값으로 바꿔도 그 전에 끝난 매매는 같다
        let mut other = cs.clone();
        for c in &mut other[600..] {
            *c = bar(0, c.o * 3.0, c.h * 3.0, c.l * 3.0, c.c * 3.0);
            c.ts = "x".into();
        }
        let changed = engine::run(s, &p, &other, 400, 0.001).unwrap().backtest;
        let before = |b: &crate::strategy::Backtest| {
            b.trades.iter().filter(|t| !t.open && t.exit_ts.as_str() < "d0600").cloned().collect::<Vec<_>>()
        };
        assert_eq!(before(&full), before(&changed), "{}", s.id);
        let need = (s.need)(&p);
        assert!(engine::run(s, &p, &cs[..need + 9], 10, 0.0).is_none(), "{}", s.id);
        assert!(engine::run(s, &p, &cs[..need + 10], 10, 0.0).is_some(), "{}", s.id);
        assert!(engine::run(s, &p, &cs, 0, 0.0).is_none());
    }
}
