//! `toss-ticker stg`: 매매 전략의 목록, 지금 신호, 백테스트 비교의 옵션과 표
//!
//! 전략 이름·설명·바꿀 수 있는 값은 모두 [`tossinvest_analytics::rules::ALL`]에서 읽는다.
//! 전략을 더하거나 고쳐도 이 파일은 바꾸지 않는다.

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::rules::engine::{self, Next, Run};
use tossinvest_analytics::rules::{find, Params, Signal, Strategy, Verdict, ALL};
use tossinvest_analytics::strategy::{DEFAULT_BACKTEST_DAYS, DEFAULT_FEE_PCT};
use tossinvest_core::candle::Candle;
use tossinvest_core::symbol::is_kr;
use tossinvest_core::watchlist;

use crate::text::{pad, rpad};

const DAYS: std::ops::RangeInclusive<usize> = 20..=2500;
/// 전략 하나를 볼 때 보여 줄 최근 매매 수
const TRADES: usize = 10;

pub const USAGE: &str = "\
사용법: toss-ticker stg                                전략 목록
        toss-ticker stg <전략>                         그 전략의 규칙과 바꿀 수 있는 값
        toss-ticker stg [전략...] <종목...>            지금 신호 (전략을 생략하면 전부)
        toss-ticker stg bt [전략...] <종목...>         과거 성과를 그냥 보유와 비교

  한국투자증권 Open API 예제의 매매 전략 10개와 이를 묶은 조합 전략 1개입니다. 신호만 보여 주고 주문은 하지 않습니다.
  끝난 일봉만 쓰므로 장중에는 바뀌지 않습니다. 전략 이름은 소문자, 종목은 대문자로 적습니다.

  신호     마지막 일봉만 보고 규칙의 매수·매도 조건이 맞는지
  할 일    규칙대로 해 왔다면 다음 거래일 시가에 할 일. 이미 보유 중이면 매수 신호가 나도 '보유 유지'입니다

  -d, --days N       과거 거래일 수 (20~2500, 기본 500)
  -f, --fee N        매수·매도마다 빼는 비용 % (0~5, 기본 0.1)
  -p, --param K=V    전략의 값을 이번에만 바꾸기. 전략을 하나만 적었을 때 쓰고 여러 번 적을 수 있습니다

  예: toss-ticker stg 005930 NVDA
      toss-ticker stg golden trend 005930
      toss-ticker stg bt 005930 -d 1000
      toss-ticker stg bt golden NVDA -p short=10 -p long=60 -p stop=0";

pub struct Opts {
    pub mode: Mode,
    pub picks: Vec<Pick>,
    pub symbols: Vec<String>,
    pub days: usize,
    /// 매수·매도마다 붙는 비용 비율(소수)
    pub fee: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// 종목 없이 전략 설명만
    List,
    Signal,
    Backtest,
}

/// 고른 전략과 쓸 값
pub struct Pick {
    pub strategy: &'static Strategy,
    pub params: Params,
}

impl Opts {
    /// 받아야 할 끝난 일봉 수
    pub fn candles(&self) -> usize {
        self.days + self.picks.iter().map(|p| (p.strategy.need)(&p.params)).max().unwrap_or(0)
    }
}

pub fn is_cmd(cmd: &str) -> bool {
    matches!(cmd, "stg" | "--stg")
}

/// `short=10` → ("short", 10)
fn param(s: &str) -> Result<(String, f64)> {
    let (k, v) = s.split_once('=').ok_or_else(|| anyhow!("-p는 이름=값으로 적습니다 (예: -p short=10): {s}"))?;
    let v = v.trim_end_matches('%').parse().map_err(|_| anyhow!("-p 값은 숫자여야 합니다: {s}"))?;
    Ok((k.to_string(), v))
}

/// args[0]은 "stg". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let (mut strategies, mut symbols): (Vec<&'static Strategy>, Vec<String>) = (Vec::new(), Vec::new());
    let (mut backtest, mut days, mut fee, mut changes) = (false, None, None, Vec::new());
    let mut it = args.iter().skip(1).enumerate();
    while let Some((i, a)) = it.next() {
        let mut value = || it.next().map(|(_, v)| v).ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"));
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "bt" if i == 0 => backtest = true,
            "-d" | "--days" => {
                let v = value()?;
                days = Some(
                    v.parse()
                        .ok()
                        .filter(|n| DAYS.contains(n))
                        .ok_or_else(|| anyhow!("거래일 수는 {}~{} 정수여야 합니다: {v}", DAYS.start(), DAYS.end()))?,
                );
            }
            "-f" | "--fee" => {
                let v = value()?;
                let f: Option<f64> = v.trim_end_matches('%').parse().ok();
                fee = Some(
                    f.filter(|n| (0.0..=5.0).contains(n)).ok_or_else(|| anyhow!("비용은 0~5% 숫자여야 합니다: {v}"))?,
                );
            }
            "-p" | "--param" => changes.push(param(value()?)?),
            _ => {
                if let Some(s) = find(a) {
                    if !strategies.iter().any(|o| o.id == s.id) {
                        strategies.push(s);
                    }
                    continue;
                }
                for c in watchlist::split_codes(a) {
                    if c.starts_with('-') || !watchlist::valid_code(&c) {
                        bail!("알 수 없는 전략·종목코드·옵션: {c}\n\n{USAGE}");
                    }
                    if !symbols.contains(&c) {
                        symbols.push(c);
                    }
                }
            }
        }
    }
    if !changes.is_empty() && strategies.len() != 1 {
        bail!("-p는 전략을 하나만 적었을 때 씁니다 (예: toss-ticker stg golden 005930 -p short=10)");
    }
    if backtest && symbols.is_empty() {
        bail!("백테스트할 종목이 필요합니다\n\n{USAGE}");
    }
    if strategies.is_empty() {
        strategies = ALL.to_vec();
    }
    let picks = strategies
        .into_iter()
        .map(|strategy| Ok(Pick { strategy, params: strategy.with(&changes).map_err(|e| anyhow!(e))? }))
        .collect::<Result<_>>()?;
    let mode = match (backtest, symbols.is_empty()) {
        (true, _) => Mode::Backtest,
        (_, true) => Mode::List,
        _ => Mode::Signal,
    };
    let (days, fee) = (days.unwrap_or(DEFAULT_BACKTEST_DAYS), fee.unwrap_or(DEFAULT_FEE_PCT) / 100.0);
    Ok(Some(Opts { mode, picks, symbols, days, fee }))
}

/// 전략 하나의 결과
pub struct Row<'a> {
    pub pick: &'a Pick,
    /// 마지막 봉의 판단과 돌려 본 결과. 봉이 모자라면 None
    pub result: Option<(Verdict, Run)>,
}

/// 종목 하나의 결과
pub struct Report<'a> {
    pub code: String,
    pub name: String,
    pub body: Result<Body<'a>, String>,
}

pub struct Body<'a> {
    /// 마지막으로 쓴 봉의 시각과 종가
    pub at: String,
    pub close: f64,
    /// 실제로 돌려 본 거래일 수. 상장한 지 짧으면 요청보다 적다
    pub days: usize,
    pub rows: Vec<Row<'a>>,
}

impl<'a> Body<'a> {
    /// 끝난 일봉으로 고른 전략을 모두 돌린다. 비교가 되도록 기간은 모든 전략이 같고,
    /// 봉이 모자라 최소 기간도 못 채우는 전략은 결과 없이 둔다
    pub fn new(cs: &[Candle], o: &'a Opts) -> Result<Body<'a>, String> {
        let last = cs.last().ok_or("끝난 일봉이 없습니다")?;
        let room = |p: &Pick| cs.len().saturating_sub((p.strategy.need)(&p.params));
        let days = o.picks.iter().map(room).filter(|n| n >= DAYS.start()).min().unwrap_or(0).min(o.days);
        let result = |pick: &'a Pick| {
            let (s, p) = (pick.strategy, &pick.params);
            Row { pick, result: s.check(cs, p).zip(engine::run(s, p, cs, days, o.fee)) }
        };
        Ok(Body { at: last.ts.clone(), close: last.c, days, rows: o.picks.iter().map(result).collect() })
    }
}

struct Paint(bool);

impl Paint {
    fn wrap(&self, code: &str, s: &str) -> String {
        if self.0 {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
    /// 오름·매수 빨강, 내림·매도 파랑
    fn sign(&self, up: bool, s: &str) -> String {
        self.wrap(if up { "31" } else { "34" }, s)
    }
    fn dim(&self, s: &str) -> String {
        self.wrap("2", s)
    }
    fn bold(&self, s: &str) -> String {
        self.wrap("1", s)
    }
}

fn day(ts: &str) -> &str {
    ts.get(..10).unwrap_or(ts)
}

fn pct(x: f64) -> String {
    let x = (x * 1000.0).round() / 10.0;
    if x == 0.0 {
        return "0.0%".into(); // +0.0%, -0.0% 대신
    }
    format!("{x:+.1}%")
}

fn title(code: &str, name: &str) -> String {
    if name.is_empty() {
        code.to_string()
    } else {
        format!("{name}({code})")
    }
}

/// 기본값과 다른 값만 `short=10` 꼴로
fn changed(p: &Pick) -> String {
    let base = p.strategy.defaults();
    let diff: Vec<String> =
        p.params.iter().filter(|(k, v)| base.get(k) != *v).map(|(k, v)| format!("{k}={v}")).collect();
    diff.join(" ")
}

/// 전략 목록. 하나면 규칙과 값까지
pub fn render_list(picks: &[Pick], color: bool) -> String {
    let c = Paint(color);
    if let [p] = picks {
        let s = p.strategy;
        let mut out = format!(
            "{} {}\n  매수  {}\n  매도  {}\n\n  바꿀 수 있는 값 (-p 이름=값)\n",
            c.bold(&format!("{} ({})", s.name, s.id)),
            s.kind,
            s.buy,
            s.sell
        );
        for d in s.all_params() {
            out += &format!("    {} {}  {}\n", pad(d.key, 8), rpad(&p.params.get(d.key).to_string(), 6), d.label);
        }
        return out + &format!("\n  예: toss-ticker stg bt {} 005930\n", s.id);
    }
    let mut out = format!("{} {} {} 매수 조건\n{}\n", pad("전략", 10), pad("이름", 18), pad("성격", 8), "-".repeat(80));
    for p in picks {
        let s = p.strategy;
        out += &format!("{} {} {} {}\n", pad(s.id, 10), pad(s.name, 18), pad(s.kind, 8), s.buy);
    }
    out + &c.dim(
        "\n규칙과 값: toss-ticker stg golden   지금 신호: toss-ticker stg 005930   과거 성과: toss-ticker stg bt 005930\n",
    )
}

fn head(r: &Report, c: &Paint) -> Result<String, String> {
    let t = c.bold(&title(&r.code, &r.name));
    match &r.body {
        Ok(Body { at, close, .. }) => {
            let price = if is_kr(&r.code) { format!("{close:.0}") } else { format!("{close:.2}") };
            Ok(format!("{t}  기준 {} 종가 {price}\n", day(at)))
        }
        Err(e) => Err(format!("{t}  ({e})\n")),
    }
}

/// 지금 신호 표
pub fn render_signals(reports: &[Report], o: &Opts, color: bool) -> String {
    let c = Paint(color);
    let mut out = String::new();
    for r in reports {
        match head(r, &c) {
            Ok(h) => out += &h,
            Err(e) => {
                out += &(e + "\n");
                continue;
            }
        }
        out += &format!("{} {} {} 근거\n{}\n", pad("전략", 18), pad("신호", 5), pad("할 일", 38), "-".repeat(96));
        for row in r.body.iter().flat_map(|b| &b.rows) {
            out += &format!("{} ", pad(row.pick.strategy.name, 18));
            let Some((v, run)) = &row.result else {
                out += "- (일봉 부족)\n";
                continue;
            };
            let signal = match v.signal {
                Signal::Buy => c.sign(true, "매수"),
                Signal::Sell => c.sign(false, "매도"),
                Signal::Hold => c.dim("없음"),
            };
            let held = run.backtest.trades.last().filter(|t| t.open);
            let since = held.map(|t| format!("{} 매수, {}", day(&t.entry_ts), pct(t.ret))).unwrap_or_default();
            let todo = match run.next {
                Next::Wait => c.dim("대기"),
                Next::Buy => c.sign(true, "매수"),
                Next::Keep => format!("보유 유지 ({since})"),
                Next::Sell(None) => format!("{} ({since})", c.sign(false, "매도")),
                Next::Sell(Some(why)) => format!("{} ({since})", c.sign(false, why)),
            };
            out += &format!("{} {} {}\n", pad(&signal, 5), pad(&todo, 38), v.why);
        }
        out.push('\n');
    }
    out + &c.dim(&format!(
        "할 일은 최근 {}거래일(상장이 짧으면 그만큼) 동안 규칙대로 사고팔았다고 보고 다음 거래일 시가에 할 일입니다. 실제 보유와는 무관합니다.\n\
         신호는 수익을 보장하지 않습니다. 쓰기 전에 toss-ticker stg bt로 과거 성과를 보세요. 주문은 하지 않습니다.\n",
        o.days
    ))
}

/// 백테스트 비교 표. 전략이 하나면 매매 내역까지
pub fn render_backtest(reports: &[Report], o: &Opts, color: bool) -> String {
    let c = Paint(color);
    let mut out = String::new();
    for r in reports {
        match head(r, &c) {
            Ok(h) => out += &h,
            Err(e) => {
                out += &(e + "\n");
                continue;
            }
        }
        let mut rows: Vec<&Row> = r.body.iter().flat_map(|b| &b.rows).collect();
        let total = |r: &Row| r.result.as_ref().map_or(f64::MIN, |(_, run)| run.backtest.total);
        rows.sort_by(|a, b| total(b).total_cmp(&total(a)));
        let line = |name: &str, total: f64, mdd: f64, rest: &str| {
            let t = c.sign(total >= 0.0, &pct(total));
            format!("{} {} {}{rest}\n", pad(name, 18), rpad(&t, 10), rpad(&pct(-mdd), 10))
        };
        if let Some((_, run)) = rows.iter().find_map(|r| r.result.as_ref()) {
            let b = &run.backtest;
            out += &format!("{} ~ {} ({}거래일)\n", day(&b.from), day(&b.to), r.body.as_ref().map_or(0, |b| b.days));
            out += &format!(
                "{} {} {} {} {}\n{}\n",
                pad("전략", 18),
                rpad("수익률", 10),
                rpad("최대 낙폭", 10),
                rpad("매매", 6),
                rpad("이익 매매", 10),
                "-".repeat(60)
            );
            out += &line("그냥 보유", b.buy_hold, b.buy_hold_mdd, "");
        }
        for row in &rows {
            let name = row.pick.strategy.name;
            let Some((_, run)) = &row.result else {
                out += &format!("{} (일봉 부족)\n", pad(name, 18));
                continue;
            };
            let b = &run.backtest;
            let closed: Vec<_> = b.trades.iter().filter(|t| !t.open).collect();
            let wins = closed.iter().filter(|t| t.ret > 0.0).count();
            let win = if closed.is_empty() { "-".into() } else { format!("{wins}/{}", closed.len()) };
            let open = if closed.len() < b.trades.len() { "  보유 중" } else { "" };
            let count = format!("{}회", b.trades.len());
            out += &line(name, b.total, b.mdd, &format!(" {} {}{open}", rpad(&count, 6), rpad(&win, 10)));
        }
        if let [Row { result: Some((_, run)), pick }] = rows[..] {
            let set = changed(pick);
            if !set.is_empty() {
                out += &format!("바꾼 값: {set}\n");
            }
            let trades = &run.backtest.trades;
            if !trades.is_empty() {
                out += &format!("\n최근 매매 {}회\n", trades.len().min(TRADES));
            }
            let price = |x: f64| if is_kr(&r.code) { format!("{x:.0}") } else { format!("{x:.2}") };
            for t in trades.iter().skip(trades.len().saturating_sub(TRADES)) {
                let exit = if t.open { "보유 중, 종가" } else { "매도" };
                out += &format!(
                    "  {} 매수 {} → {} {exit} {}  {}\n",
                    day(&t.entry_ts),
                    rpad(&price(t.entry), 9),
                    day(&t.exit_ts),
                    rpad(&price(t.exit), 9),
                    c.sign(t.ret >= 0.0, &pct(t.ret))
                );
            }
        }
        out.push('\n');
    }
    out + &c.dim(&format!(
        "종가로 판단해 다음 거래일 시가에 전액 사고판 결과이고, 매매마다 비용 {}%를 뺐습니다. 배당과 세금은 넣지 않았습니다.\n\
         여러 전략 중 과거 성적이 가장 좋은 것을 고르면 운이 좋았던 것을 고르기 쉽습니다. 과거 성과는 앞날을 보장하지 않습니다.\n",
        (o.fee * 1e6).round() / 1e4
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::vis_w;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    fn opts(s: &str) -> Opts {
        parse(s).unwrap().unwrap()
    }

    #[test]
    fn args() {
        assert!(is_cmd("stg") && !is_cmd("STG"));
        for (args, mode, strategies, symbols, days) in [
            ("stg", Mode::List, ALL.len(), &[][..], 500),
            ("stg golden", Mode::List, 1, &[], 500),
            ("stg nvda,005930 NVDA", Mode::Signal, ALL.len(), &["NVDA", "005930"], 500),
            ("stg golden trend golden 005930 -d 100", Mode::Signal, 2, &["005930"], 100),
            ("stg bt combo NVDA", Mode::Backtest, 1, &["NVDA"], 500),
            ("stg BT GOLDEN", Mode::Signal, ALL.len(), &["BT", "GOLDEN"], 500), // 대문자는 종목
        ] {
            let o = opts(args);
            assert_eq!((o.mode, o.picks.len(), o.days), (mode, strategies, days), "{args}");
            assert_eq!(o.symbols, symbols, "{args}");
        }
        let o = opts("stg bt golden NVDA -p short=10 -p stop=0% -f 0.25%");
        assert_eq!((o.picks[0].params.days("short"), o.picks[0].params.risk().stop, o.fee), (10, 0.0, 0.0025));
        assert_eq!((o.candles(), changed(&o.picks[0]).as_str()), (521, "short=10 stop=0"));
        assert!(parse("stg NVDA --help").unwrap().is_none());
        for bad in [
            "stg bt",
            "stg bt golden",
            "stg NVDA -p short=10",
            "stg golden trend NVDA -p stop=1",
            "stg golden NVDA -p short",
            "stg golden NVDA -p nope=1",
            "stg golden NVDA -p short=0",
            "stg NVDA -d 5",
            "stg NVDA -f 9",
            "stg NVDA -d",
            "stg -x",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn list_shows_every_strategy_and_its_values() {
        let s = render_list(&opts("stg").picks, false);
        assert!(ALL.iter().all(|x| s.contains(x.id) && s.contains(x.name)) && !s.contains('\x1b'), "{s}");
        for x in ALL {
            let s = render_list(&opts(&format!("stg {}", x.id)).picks, false);
            assert!(x.all_params().all(|p| s.contains(p.key) && s.contains(p.label)), "{s}");
        }
    }

    /// 오르다가 마지막에 급락하는 60봉
    fn candles() -> Vec<Candle> {
        let close = |i: usize| if i < 58 { 100.0 + i as f64 } else { 120.0 };
        (0..60)
            .map(|i| {
                let (a, b) = (close(i.max(1) - 1), close(i));
                Candle {
                    ts: format!("2026-{:02}-{:02}T00:00", i / 28 + 1, i % 28 + 1),
                    o: a,
                    h: a.max(b),
                    l: a.min(b),
                    c: b,
                    v: 1.0,
                }
            })
            .collect()
    }

    /// 앞의 n봉까지 본 결과
    fn report<'a>(o: &'a Opts, code: &str, n: usize) -> Report<'a> {
        let cs = candles();
        Report { code: code.into(), name: "이름".into(), body: Body::new(&cs[..n], o) }
    }

    #[test]
    fn signal_table() {
        let o = opts("stg streak golden high52 005930 -d 30");
        let failed = Report { code: "NEW".into(), name: String::new(), body: Err("일봉 조회 실패".into()) };
        let s = render_signals(&[report(&o, "005930", 59), failed], &o, false);
        let row = |n: &str| s.lines().find(|l| l.starts_with(n)).unwrap().to_string();
        assert!(s.contains("이름(005930)  기준 2026-03-03 종가 120\n") && s.contains("NEW  (일봉 조회 실패)"), "{s}");
        // 157에서 120으로 내려 손절. 신호와 할 일은 다를 수 있다
        assert!(row("연속 상승").contains("없음  손절 (2026-02-02 매수"), "{s}");
        assert!(row("52주 신고가").contains("일봉 부족") && !s.contains('\x1b'), "{s}");
        // 색을 넣어도 열이 그대로
        let colored = render_signals(&[report(&o, "005930", 59)], &o, true);
        let line = colored.lines().find(|l| l.starts_with("연속 상승")).unwrap();
        assert!(line.contains("\x1b[34m손절\x1b[0m") && vis_w(line) == vis_w(&row("연속 상승")), "{colored}");
    }

    #[test]
    fn short_history_uses_the_same_shorter_period_for_all() {
        // 45봉이면 streak(6봉 필요)는 39일, golden(21봉 필요)은 24일까지 된다. high52(253봉)는 빠진다
        let o = opts("stg bt streak golden high52 NVDA -d 100");
        let b = Body::new(&candles()[..45], &o).unwrap();
        assert_eq!(b.days, 24);
        assert_eq!(b.rows.iter().map(|r| r.result.is_some()).collect::<Vec<_>>(), [true, true, false]);
        assert!(render_backtest(&[report(&o, "NVDA", 45)], &o, false).contains("(24거래일)"));
        assert!(Body::new(&[], &o).is_err());
        let few = render_backtest(&[report(&o, "NVDA", 5)], &o, false);
        assert_eq!(few.matches("일봉 부족").count(), 3, "{few}");
    }

    #[test]
    fn backtest_table() {
        let o = opts("stg bt streak close high52 NVDA -d 30");
        let s = render_backtest(&[report(&o, "NVDA", 60)], &o, false);
        let at = |n: &str| s.lines().position(|l| l.starts_with(n)).unwrap();
        // 보유가 맨 위, 계산 못 한 전략이 맨 아래
        assert!(at("그냥 보유") < at("연속 상승") && at("강한 종가") < at("52주 신고가"), "{s}");
        assert!(s.contains("(30거래일)") && s.contains("비용 0.1%") && !s.contains("최근 매매"), "{s}");
        let o = opts("stg bt streak NVDA -d 30 -p stop=0");
        let s = render_backtest(&[report(&o, "NVDA", 60)], &o, false);
        assert!(
            s.contains("바꾼 값: stop=0\n") && s.contains("최근 매매 1회") && s.contains("보유 중, 종가    120.00"),
            "{s}"
        );
    }
}
