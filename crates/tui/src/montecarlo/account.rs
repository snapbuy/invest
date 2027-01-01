//! `toss-ticker mon account`: 계좌 전체 몬테카를로의 옵션과 화면

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::montecarlo::account::{History, Reach, Sim, TAIL};
use tossinvest_analytics::montecarlo::{quantile, tail_mean, Drift};
use tossinvest_core::symbol::{fmt_price, with_commas};

use super::render::{checkpoints, fan};
use super::{count, parse_drift, pct, View, DEFAULT_DAYS, DEFAULT_HOLD, DEFAULT_PATHS, MAX_DAYS, MAX_HOLD, MAX_PATHS};
use super::{BLUE, MIN_DAYS, RED};
use crate::text::{clip, pad, rpad, vis_w};

/// `-s`를 적지 않았을 때 확률을 보일 손실 폭(%)
const LOSSES: [f64; 3] = [5.0, 10.0, 20.0];
/// 종목별 표에 따로 보일 최대 종목 수
const MAX_ROWS: usize = 15;
const NAME_W: usize = 20;

pub const USAGE: &str = "\
사용법: toss-ticker mon account [옵션]          (짧게 mon acc)

  내 토스·키움 계좌를 합친 몬테카를로 시뮬레이션. 보유 종목과 환율의 과거 하루를 통째로 다시 뽑아 함께 움직이게 하고,
  앞으로 계좌 금액의 범위와 크게 줄어들 확률, 어느 종목에서 많이 잃는지 보여 줍니다. 조회만 하고 주문은 하지 않습니다.

  옵션:
    -d, --hold N       앞으로 몇 거래일 (1~250, 기본 20 ≈ 한 달)
    -n, --days N       과거 몇 거래일의 등락을 쓸지 (60~2000, 기본 250 ≈ 1년)
    -s, --stop PCT     이만큼(%) 이상 줄어들 확률 (기본 5, 10, 20을 모두 표시)
    -t, --target PCT   이만큼(%) 이상 늘어날 확률도 표시
    -p, --paths N      경로 수 (1000~100000, 기본 10000)
    --drift PCT|hist   종목마다 1년에 몇 % 오르는 추세를 넣을지 (기본 0 = 추세 없음). hist면 과거 기간의 평균 추세 그대로
    --no-cash          현금을 빼고 보유 종목만
    --toss             토스 계좌만
    --kiwoom           키움 계좌만 (일봉과 현재 환율은 토스에서 받으므로 토스 키도 필요)
    --account N        토스 계좌 하나만 (accountSeq)
    --seed N           난수 시드 (기본 1)

  키움은 실전투자 키(KIWOOM_REAL_APP_KEY·KIWOOM_REAL_SECRET_KEY)가 있을 때만 합칩니다. 키움 API가 주지 않는
  소수점 잔고는 kiwoom-order frac으로 입력해 둔 만큼만 들어갑니다.
  지금 가진 수량을 그대로 들고 있다고 보고 원화로 계산합니다. 매매비용과 세금은 빼지 않습니다.
  최근의 변동성이 이어진다는 가정의 참고치이지 예측이 아닙니다.

  예: toss-ticker mon account
      toss-ticker mon account -d 60 -s 15
      toss-ticker mon account --no-cash";

/// `mon` 뒤에 계좌를 뜻하는 말이 있는지 (소문자만. 대문자는 종목)
pub fn wanted(args: &[String]) -> bool {
    args.iter().skip(1).any(|a| is_word(a))
}

fn is_word(a: &str) -> bool {
    matches!(a, "account" | "acc")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Opts {
    pub days: usize,
    pub hold: usize,
    pub paths: usize,
    pub drift: Drift,
    /// 줄어들 확률을 볼 손실 폭(%)
    pub losses: Vec<f64>,
    pub target: Option<f64>,
    pub cash: bool,
    pub toss: bool,
    pub kiwoom: bool,
    /// 토스 계좌 하나만
    pub account: Option<i64>,
    pub seed: u64,
}

impl Opts {
    /// 확률을 셀 계좌 금액 (지금의 배수): 손실 폭들, 그다음 목표
    pub fn levels(&self) -> Vec<f64> {
        self.losses.iter().map(|l| 1.0 - l / 100.0).chain(self.target.map(|t| 1.0 + t / 100.0)).collect()
    }
}

/// args[0]은 "mon". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut o = Opts {
        days: DEFAULT_DAYS,
        hold: DEFAULT_HOLD,
        paths: DEFAULT_PATHS,
        drift: Drift::Annual(0.0),
        losses: LOSSES.to_vec(),
        target: None,
        cash: true,
        toss: true,
        kiwoom: true,
        account: None,
        seed: 1,
    };
    let (mut only_toss, mut only_kiwoom) = (false, false);
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"));
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "-d" | "--hold" => o.hold = count(value()?, "--hold", 1, MAX_HOLD)?,
            "-n" | "--days" => o.days = count(value()?, "--days", MIN_DAYS, MAX_DAYS)?,
            "-p" | "--paths" => o.paths = count(value()?, "--paths", 1000, MAX_PATHS)?,
            "-s" | "--stop" => o.losses = vec![pct(value()?, "--stop", 0.0, 100.0)?],
            "-t" | "--target" => o.target = Some(pct(value()?, "--target", 0.0, 1000.0)?),
            "--drift" => o.drift = parse_drift(value()?)?,
            "--no-cash" => o.cash = false,
            "--toss" => only_toss = true,
            "--kiwoom" => only_kiwoom = true,
            "--account" => {
                let v = value()?;
                o.account = Some(v.parse().map_err(|_| anyhow!("--account는 숫자(accountSeq)입니다: {v}"))?);
            }
            "--seed" => {
                let v = value()?;
                o.seed = v.parse().map_err(|_| anyhow!("--seed는 0 이상의 정수입니다: {v}"))?;
            }
            w if is_word(w) => {}
            s if s.starts_with('-') => bail!("mon account에서 쓸 수 없는 옵션: {s}\n\n{USAGE}"),
            s => bail!("mon account는 보유 종목 전체를 계산하므로 종목을 적지 않습니다: {s}\n\n{USAGE}"),
        }
    }
    only_toss |= o.account.is_some();
    if only_toss && only_kiwoom {
        bail!("--kiwoom은 --toss나 --account(토스 계좌)와 함께 쓸 수 없습니다");
    }
    (o.toss, o.kiwoom) = (!only_kiwoom, !only_toss);
    Ok(Some(o))
}

/// 시뮬레이션 밖의 화면 내용
pub struct Info {
    /// 합친 계좌 수
    pub toss: usize,
    pub kiwoom: usize,
    /// 종목 이름. [`History`]의 보유 종목 순서
    pub names: Vec<String>,
    /// 원화로 바꾼 현금
    pub krw_cash: f64,
    pub usd_cash: f64,
    /// 계산에 쓴 원/달러 환율
    pub rate: Option<f64>,
    /// 알려야 할 것 (빠진 종목, 짧아진 기간 등)
    pub notes: Vec<String>,
}

/// 합친 계좌를 부르는 말
pub(crate) fn whose(toss: usize, kiwoom: usize) -> String {
    match (toss, kiwoom) {
        (0, _) => "내 키움 계좌".to_string(),
        (1, 0) => "내 토스 계좌".to_string(),
        (n, 0) => format!("내 토스 계좌 {n}개"),
        (1, _) => "내 토스·키움 계좌".to_string(),
        (n, _) => format!("내 토스 계좌 {n}개와 키움 계좌"),
    }
}

pub(crate) fn won(x: f64) -> String {
    format!("{}원", fmt_price(x, true))
}

/// 부호 붙인 원. 반올림해서 0이면 부호 없음
fn signed_won(x: f64) -> String {
    if x.round() > 0.0 {
        format!("+{}", won(x))
    } else {
        won(x)
    }
}

pub fn render(h: &History, sim: &Sim, info: &Info, o: &Opts, v: &View) -> String {
    let (dim, bold, rst) = if v.color { ("\x1b[2m", "\x1b[1m", "\x1b[0m") } else { ("", "", "") };
    let total = h.total();
    // 색은 폭을 맞춘 뒤에 입힌다
    let paint = |text: String, x: f64| match x {
        x if !v.color || x == 0.0 => text,
        x if x > 0.0 => format!("{RED}{text}{rst}"),
        _ => format!("{BLUE}{text}{rst}"),
    };
    let rate = |m: f64| {
        let x = ((m - 1.0) * 1000.0).round() / 10.0;
        (if x == 0.0 { "0.0%".to_string() } else { format!("{x:+.1}%") }, x)
    };
    let paths = sim.finals.len();
    let count = |n: usize| with_commas(&n.to_string()).unwrap_or_default();

    let whose = whose(info.toss, info.kiwoom);
    let mut out = format!("{bold}{whose}{rst} · 앞으로 {}거래일 몬테카를로 시뮬레이션\n", o.hold);
    let mut parts = vec![format!("종목 {}개", info.names.len())];
    let cash = info.krw_cash + info.usd_cash;
    if cash != 0.0 {
        parts.push(format!("현금 {}", won(cash)));
    }
    if let Some(r) = info.rate {
        parts.push(format!("환율 {}원", fmt_price(r, false)));
    }
    out += &format!("지금 {bold}{}{rst}  {dim}{}{rst}\n", won(total), parts.join(" · "));
    let drift = match o.drift {
        Drift::Annual(0.0) => "추세 없음".to_string(),
        Drift::Annual(p) => format!("종목마다 추세 연 {p:+}%"),
        Drift::History => "과거 평균 추세".to_string(),
    };
    out += &format!(
        "{dim}경로 {}개 · 과거 {}거래일({}~{})의 하루를 통째로 다시 뽑음 · {drift}{rst}\n\n",
        count(paths),
        h.samples(),
        h.from,
        h.to
    );
    out += &fan(&h.past_totals(), &sim.bands, &format!("{}거래일 뒤", o.hold), "지금", v);
    out += &format!("  {dim}· 지금 보유 그대로였다면  ● 지금  ━ 중앙값  ▒ 경로의 50%  ░ 경로의 90%{rst}\n\n");

    // 날짜별 금액
    let days = checkpoints(o.hold);
    let widest = days.iter().flat_map(|&d| sim.bands[d]).map(|m| vis_w(&won(m * total))).max().unwrap_or(0);
    let w = (widest + 12).max(22);
    let head: String = days.iter().map(|d| rpad(&format!("{d}거래일 뒤"), w)).collect();
    out += &format!("{dim}{}{head}{rst}\n", pad("계좌 금액", NAME_W));
    for (k, name) in [(4, "상위 5%"), (3, "상위 25%"), (2, "중앙값"), (1, "하위 25%"), (0, "하위 5%")] {
        out += &pad(name, NAME_W);
        for &d in &days {
            let m = sim.bands[d][k];
            let (text, x) = rate(m);
            out += &format!("{}{}", rpad(&won(m * total), w - 9), paint(rpad(&text, 9), x));
        }
        out.push('\n');
    }

    // 크게 줄어들 확률
    let end = format!("{}거래일 뒤", o.hold);
    out += &format!("\n{dim}{}{}{}{rst}\n", pad("확률", 38), rpad(&end, 12), rpad("도중 한 번이라도", 20));
    let share = |n: usize| format!("{:.1}%", n as f64 / paths as f64 * 100.0);
    let row = |name: String, r: &Reach| {
        format!("{}{bold}{}{rst}{}\n", pad(&name, 38), rpad(&share(r.end), 12), rpad(&share(r.ever), 20))
    };
    for (l, r) in o.losses.iter().zip(&sim.reach) {
        out += &row(format!("{l}% 이상 줄어듦 ({})", signed_won(-l / 100.0 * total)), r);
    }
    if let (Some(t), Some(r)) = (o.target, sim.reach.last()) {
        out += &row(format!("{t}% 이상 늘어남 ({})", signed_won(t / 100.0 * total)), r);
    }

    // 요약
    let line = |name: &str, m: f64, note: &str| {
        let (text, x) = rate(m);
        let amount = rpad(&signed_won((m - 1.0) * total), 16);
        format!("{}{}  {dim}{note}{rst}\n", pad(name, NAME_W), paint(format!("{}{amount}", rpad(&text, 8)), x))
    };
    let edge = quantile(&sim.finals, TAIL);
    out += &format!("\n{dim}{end}{rst}\n");
    out += &line("나쁜 5%의 경계", edge, "20번 중 1번은 이보다 나쁨 (95% VaR)");
    out += &line("나쁜 5%의 평균", tail_mean(&sim.finals, TAIL), "그 경우들의 평균 (CVaR)");
    if let Some(u) = sim.unrelated {
        out += &line("서로 무관하다면", u, "종목이 따로 움직일 때의 나쁜 5% 경계 (비교용)");
    }
    let dd = |q: f64| quantile(&sim.drawdowns, q);
    let note = format!("고점 대비, 중앙값. 나쁜 5%는 -{:.1}% 이상", dd(0.95) * 100.0);
    out += &line("도중 최대 낙폭", 1.0 - dd(0.5), &note);

    // 어느 종목에서 잃는지
    let mut rows: Vec<(String, f64, f64)> =
        info.names.iter().zip(h.stock_values()).zip(&sim.tail_change).map(|((n, v), c)| (n.clone(), v, *c)).collect();
    rows.sort_by(|a, b| a.2.total_cmp(&b.2));
    if rows.len() > MAX_ROWS {
        let rest = rows.split_off(MAX_ROWS - 1);
        let sum = |f: fn(&(String, f64, f64)) -> f64| rest.iter().map(f).sum::<f64>();
        rows.push((format!("나머지 {}종목", rest.len()), sum(|r| r.1), sum(|r| r.2)));
    }
    if info.usd_cash != 0.0 {
        rows.push(("달러 현금 (환율)".into(), info.usd_cash, sim.tail_change[info.names.len()]));
    }
    if info.krw_cash != 0.0 {
        rows.push(("원화 현금".into(), info.krw_cash, 0.0));
    }
    let lost: f64 = sim.tail_change.iter().sum();
    let cols = |a: &str, b: &str, c: &str| format!("{}{}{}", rpad(a, 16), rpad(b, 8), rpad(c, 18));
    let title = pad("나쁜 5%일 때 어디서 잃나", 26);
    out += &format!("\n{dim}{title}{}{}{rst}\n", cols("지금 금액", "비중", "평균 손익"), rpad("손실 중 몫", 12));
    for (name, value, change) in rows {
        let weight = format!("{:.1}%", value / total * 100.0);
        let part = if lost < 0.0 { format!("{:.0}%", (change / lost * 100.0).round() + 0.0) } else { "-".into() };
        out += &pad(&clip(&name, 24), 26);
        out += &format!("{}{}", rpad(&won(value), 16), rpad(&weight, 8));
        out += &format!("{}{}\n", paint(rpad(&signed_won(change), 18), change.round()), rpad(&part, 12));
    }

    out.push('\n');
    for n in &info.notes {
        out += &format!("※ {n}\n");
    }
    out += &format!(
        "{dim}최근의 변동성이 이어진다는 가정의 참고치이며 예측이 아닙니다. 매매비용과 세금은 빼지 않았습니다.{rst}\n"
    );
    out.lines().map(|l| format!("{}\n", l.trim_end())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tossinvest_analytics::montecarlo::account::{simulate, Holding, Params};
    use tossinvest_core::candle::Candle;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    fn is_wanted(s: &str) -> bool {
        wanted(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn account_word_is_lowercase_only() {
        assert!(is_wanted("mon account") && is_wanted("mon acc -d 5") && is_wanted("mon -d 5 account"));
        assert!(!is_wanted("mon ACC") && !is_wanted("mon NVDA --account 1") && !is_wanted("account"));
    }

    #[test]
    fn options() {
        let o = parse("mon account").unwrap().unwrap();
        assert_eq!((o.hold, o.days, o.paths, o.cash, o.account), (20, 250, 10_000, true, None));
        assert_eq!(o.levels(), [0.95, 0.9, 0.8]);
        let o = parse("mon acc -d 60 -n 500 -s 15 -t 10% --drift hist --no-cash --account 2 --seed 7 -p 5,000");
        let o = o.unwrap().unwrap();
        assert_eq!((o.hold, o.days, o.paths, o.cash, o.account, o.seed), (60, 500, 5000, false, Some(2), 7));
        assert_eq!((o.levels(), o.drift), (vec![0.85, 1.1], Drift::History));
        assert_eq!(parse("mon account --help").unwrap(), None);
        assert!(o.toss && !o.kiwoom, "--account는 토스 계좌");
        let on = |s: &str| parse(&format!("mon acc {s}")).unwrap().map(|o| (o.toss, o.kiwoom)).unwrap();
        assert_eq!((on(""), on("--toss"), on("--kiwoom")), ((true, true), (true, false), (false, true)));
        for s in [
            "--toss --kiwoom",
            "--kiwoom --account 1",
            "NVDA",
            "-tick",
            "--normal",
            "-d 0",
            "-s 100",
            "--account x",
            "-s",
        ] {
            assert!(parse(&format!("mon account {s}")).is_err(), "{s}");
        }
    }

    fn screen(args: &str, stocks: usize, scale: f64, color: bool) -> String {
        let o = parse(args).unwrap().unwrap();
        let series = |k: usize| -> Vec<Candle> {
            let mut c = 100.0;
            (0..251)
                .map(|i| {
                    c *= 1.0 + ((i * (k + 7) * 31 % 41) as f64 - 20.0) / 1000.0;
                    let ts = format!("2026-{:02}-{:02}", i / 28 + 1, i % 28 + 1);
                    Candle { ts, o: c, h: c, l: c, c, v: 1.0 }
                })
                .collect()
        };
        let hs: Vec<Holding> = (0..stocks)
            .map(|k| Holding { value: scale * (k + 1) as f64, usd: k % 2 == 1, candles: series(k) })
            .collect();
        let h = History::new(&hs, scale, scale / 2.0, Some(&series(99)), o.days).unwrap();
        let p = Params { days: o.hold, paths: 1000, drift: o.drift, levels: o.levels(), seed: o.seed };
        let info = Info {
            toss: 1,
            kiwoom: 1,
            names: (0..stocks).map(|k| format!("이름이 아주 긴 보유 종목 이름 {k}호")).collect(),
            krw_cash: scale,
            usd_cash: scale / 2.0,
            rate: Some(1341.4),
            notes: vec!["알림".into()],
        };
        render(&h, &simulate(&h, &p).unwrap(), &info, &o, &View { width: 100, height: 10, krw: true, color, fee: 0.0 })
    }

    #[test]
    fn shows_every_part() {
        let s = screen("mon account -t 10", 3, 1e6, false);
        for t in [
            "내 토스·키움 계좌",
            "지금 7,500,000원",
            "◀ 7,500,000 지금",
            "현금 1,500,000원",
            "환율 1,341.40원",
            "10% 이상 줄어듦 (-750,000원)",
            "10% 이상 늘어남 (+750,000원)",
            "도중 한 번이라도",
            "서로 무관하다면",
            "어디서 잃나",
            "달러 현금 (환율)",
            "원화 현금",
            "※ 알림",
        ] {
            assert!(s.contains(t), "{t}\n{s}");
        }
        assert!(!s.contains('\x1b') && !s.contains("-0%") && !s.contains("나머지"), "{s}");
        assert!(!screen("mon account", 1, 1e6, false).contains("서로 무관하다면"));
    }

    #[test]
    fn many_stocks_are_folded_and_large_amounts_fit() {
        let s = screen("mon account", 30, 1e7, false);
        assert!(s.contains("나머지 16종목"), "{s}");
        for l in s.lines() {
            assert!(vis_w(l) <= 108, "{}: {l}", vis_w(l));
        }
        assert!(screen("mon account", 2, 1e6, true).contains(BLUE));
    }
}
