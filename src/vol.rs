//! `toss-ticker vol` 실행: 네이버에서 VIX·코스피·나스닥을 받아 변동성 화면을 그리고 계속 갱신. 토스 자격증명은 필요 없다
//!
//! 과거는 일봉으로, 오늘은 10초마다 받는 현재값으로 계산한다. 현재값의 날짜가 일봉보다 새로우면 봉 하나를 더한 것으로 본다.
//!
//! 계산은 `tossinvest-analytics`의 `volatility`, 옵션과 그리기는 `tossinvest-tui`의 `volatility`에 있다.

use std::{
    io::{IsTerminal, Write},
    time::{Duration, Instant},
};

use anyhow::{bail, Result};
use tokio::time::{interval, MissedTickBehavior};
use tossinvest_analytics::garch;
use tossinvest_analytics::volatility::{rolling, HISTORY, YEAR};
use tossinvest_brokers::live::Background;
use tossinvest_brokers::public::index::{fetch_daily, fetch_now, KOSPI, NASDAQ, VIX};
use tossinvest_brokers::public::quotes::POLL_SECS;
use tossinvest_core::candle::Candle;
use tossinvest_core::date::{market_hms, unix};
use tossinvest_core::quotes::Quote;
use tossinvest_tui::book_box::now_hms;
use tossinvest_tui::text::fit_screen;
use tossinvest_tui::volatility::{footer, render_index, render_vix, Now, Opts, View, Vix, AHEAD};

use crate::chart::term_size;

/// 일봉을 다시 받는 간격. 오늘 값은 현재값으로 채우므로 자주 받을 필요가 없다
const DAILY: Duration = Duration::from_secs(1800);
/// 일봉 조회가 실패했거나 거래일이 바뀌었을 때 다시 받기까지
const DAILY_RETRY: Duration = Duration::from_secs(60);
const NAMES: [&str; 3] = ["VIX", "코스피", "나스닥"];

/// GARCH 모형을 맞추는 최근 거래일 수. 코스피는 750일보다 1500일이 오차가 작았다
const GARCH_DAYS: usize = 6 * YEAR;

/// 3년치 변동성에 첫 `window`거래일을 더한 기간(GARCH 모형에 더 필요하면 그만큼)의 달력 날짜 수. 휴장이 많은 한국도 1거래일이 달력 1.55일을 넘지 않는다
fn calendar_days(window: usize) -> i64 {
    (((HISTORY + window).max(GARCH_DAYS) + 1) as f64 * 1.55) as i64
}

/// 앞으로 [`AHEAD`]거래일의 예상 변동성(연 %)
fn ahead(cs: &[Candle]) -> Option<f64> {
    let g = garch::fit(&garch::log_returns(&cs[cs.len().saturating_sub(GARCH_DAYS + 1)..]))?;
    Some(g.ahead(AHEAD) * (YEAR as f64).sqrt() * 100.0)
}

async fn load_daily(http: &reqwest::Client, window: usize) -> [Result<Vec<Candle>>; 3] {
    let days = calendar_days(window);
    tokio::join!(
        fetch_daily(http, VIX, 2 * YEAR as i64),
        fetch_daily(http, KOSPI, days),
        fetch_daily(http, NASDAQ, days)
    )
    .into()
}

async fn load_now(http: &reqwest::Client) -> [Result<Quote>; 3] {
    tokio::join!(fetch_now(http, VIX), fetch_now(http, KOSPI), fetch_now(http, NASDAQ)).into()
}

/// 지수 하나의 자료. 조회가 실패하면 앞서 받은 값을 그대로 둔다
#[derive(Default)]
struct Series {
    daily: Vec<Candle>,
    now: Option<Quote>,
    daily_err: String,
    now_err: String,
}

impl Series {
    fn live_date(&self) -> Option<&str> {
        self.now.as_ref()?.at.get(..10)
    }

    /// 일봉에 현재값을 얹은 봉과 마지막 봉의 시점 설명. 일봉이 없으면 None
    fn merged(&self) -> Option<(Vec<Candle>, String)> {
        let mut cs = self.daily.clone();
        let last = cs.last()?;
        let closed = format!("{} 종가", last.ts);
        // 시각은 현지 기준이라 앞 10자리가 일봉 날짜와 같은 날짜다
        let Some((q, date)) = self.now.as_ref().zip(self.live_date()) else { return Some((cs, closed)) };
        // 개장 전에는 오늘 날짜에 어제 종가가 실려 오기도 한다. 봉으로 치면 등락 0%인 날이 생긴다
        let not_open = date > last.ts.as_str() && !q.open_now && (q.price - last.c).abs() < 0.005;
        if date < last.ts.as_str() || not_open {
            return Some((cs, closed));
        }
        cs.retain(|c| c.ts != date);
        cs.push(Candle { ts: date.into(), o: q.price, h: q.price, l: q.price, c: q.price, v: 0.0 });
        let at = if q.open_now {
            let time = unix(&q.at).map(|t| market_hms(true, t)).unwrap_or_default();
            match q.delay_min {
                0 => format!("장중 {time}"),
                n => format!("{} ({n}분 지연)", time.get(..5).unwrap_or("")),
            }
        } else {
            format!("{date} 종가")
        };
        Some((cs, at))
    }
}

#[derive(Default)]
struct Board {
    items: [Series; 3],
    /// 일봉을 받은 때의 현재값 날짜들. 달라지면 거래일이 바뀐 것이라 일봉을 다시 받는다
    dates: Vec<Option<String>>,
}

impl Board {
    fn set_daily(&mut self, got: [Result<Vec<Candle>>; 3]) {
        for (s, r) in self.items.iter_mut().zip(got) {
            match r {
                Ok(cs) => (s.daily, s.daily_err) = (cs, String::new()),
                Err(e) => s.daily_err = format!("{e:#}"),
            }
        }
        self.dates = self.live_dates();
    }

    fn set_now(&mut self, got: [Result<Quote>; 3]) {
        for (s, r) in self.items.iter_mut().zip(got) {
            match r {
                Ok(q) => (s.now, s.now_err) = (Some(q), String::new()),
                Err(e) => s.now_err = format!("{e:#}"),
            }
        }
    }

    fn live_dates(&self) -> Vec<Option<String>> {
        self.items.iter().map(|s| s.live_date().map(String::from)).collect()
    }

    /// 일봉을 마지막으로 요청한 뒤 다시 받기까지
    fn daily_wait(&self) -> Duration {
        let failed = self.items.iter().any(|s| !s.daily_err.is_empty());
        if failed || self.dates != self.live_dates() {
            DAILY_RETRY
        } else {
            DAILY
        }
    }

    fn errors(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, s) in NAMES.iter().zip(&self.items) {
            for (what, e) in [("일봉", &s.daily_err), ("현재값", &s.now_err)] {
                if !e.is_empty() {
                    out.push(format!("{name} {what} 조회 실패: {e}"));
                }
            }
        }
        out
    }

    /// 자료가 있는 지수만 위에서부터. 하나도 없으면 빈 문자열
    fn screen(&self, o: &Opts, v: &View) -> String {
        let mut blocks = Vec::new();
        for (i, s) in self.items.iter().enumerate() {
            let Some((cs, at)) = s.merged() else { continue };
            let (price, prev) = (cs[cs.len() - 1].c, cs.len().checked_sub(2).map(|i| cs[i].c));
            blocks.push(if i == 0 {
                let year = cs[cs.len().saturating_sub(YEAR)..].iter().map(|c| c.c).collect();
                render_vix(&Vix { now: price, prev, year, at }, v)
            } else {
                render_index(NAMES[i], &Now { price, prev, ahead: ahead(&cs), at }, &rolling(&cs, o.window), o, v)
                    .unwrap_or_else(|e| format!("{}: {e:#}\n", NAMES[i]))
            });
        }
        if blocks.is_empty() {
            return String::new();
        }
        blocks.join("\n") + &footer(v.color)
    }
}

/// 그림 둘과 나머지 줄(19줄)이 한 화면에 들어오게
fn view((width, rows): (usize, usize), color: bool) -> View {
    View { width, height: (rows.saturating_sub(19) / 2).clamp(3, 12), color }
}

fn use_color() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

/// 실시간 화면을 쓸지. 파이프 출력이면 한 번만 그린다
pub fn is_live(o: &Opts) -> bool {
    !o.once && std::io::stdout().is_terminal()
}

async fn first(http: &reqwest::Client, o: &Opts) -> Result<Board> {
    let mut b = Board::default();
    let (daily, now) = tokio::join!(load_daily(http, o.window), load_now(http));
    b.set_now(now);
    b.set_daily(daily);
    if b.items.iter().all(|s| s.daily.is_empty()) {
        bail!("{}", b.errors().join("\n"));
    }
    Ok(b)
}

pub async fn once(o: Opts) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let b = first(&http, &o).await?;
    print!("{}", b.screen(&o, &view(term_size(), use_color())));
    for e in b.errors() {
        eprintln!("{e}");
    }
    Ok(())
}

pub async fn live(o: Opts) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = use_color();
    let (dim, rst) = if color { ("\x1b[2m", "\x1b[0m") } else { ("", "") };
    let mut b = first(&http, &o).await?;
    let mut checked = now_hms();
    let mut daily_at = Instant::now();
    let mut now_bg = Background::new(http.clone());
    let mut daily_bg = Background::new(http);
    let mut poll = interval(Duration::from_secs(POLL_SECS));
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    poll.tick().await; // 첫 tick은 즉시 온다. 방금 받았으므로 넘긴다
    let mut resize = interval(Duration::from_secs(1));
    resize.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut size = term_size();
    let mut dirty = true;
    print!("\x1b[?25l\x1b[2J"); // 커서 숨김 (종료 시 main에서 복구)

    loop {
        if dirty {
            let errors = b.errors();
            let note = if errors.is_empty() { String::new() } else { format!(" · {}", errors.join(" · ")) };
            // 상태는 맨 위에 둔다. 창이 낮아 아래가 잘려도 갱신이 멈췄는지 알 수 있다
            let head = format!("{dim}{POLL_SECS}초마다 갱신 · 마지막 확인 {checked}{note} · Ctrl-C 종료{rst}");
            let screen = fit_screen(&format!("{head}\n{}", b.screen(&o, &view(size, color))), size.0, size.1);
            let mut out = std::io::stdout().lock();
            let _ = write!(out, "\x1b[?2026h\x1b[H{screen}\x1b[J\x1b[?2026l");
            let _ = out.flush();
            dirty = false;
        }
        tokio::select! {
            _ = poll.tick() => {
                now_bg.start(|http| async move { let r = load_now(&http).await; (http, r) });
                if daily_at.elapsed() >= b.daily_wait() {
                    let window = o.window;
                    if daily_bg.start(move |http| async move { let r = load_daily(&http, window).await; (http, r) }) {
                        daily_at = Instant::now();
                    }
                }
            }
            r = now_bg.done() => {
                if r.iter().any(|x| x.is_ok()) {
                    checked = now_hms();
                }
                b.set_now(r);
                dirty = true;
            }
            r = daily_bg.done() => {
                b.set_daily(r);
                dirty = true;
            }
            _ = resize.tick() => {
                let new = term_size();
                if new != size {
                    size = new;
                    print!("\x1b[2J");
                    dirty = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;

    fn day(ts: &str, c: f64) -> Candle {
        Candle { ts: ts.into(), o: c, h: c, l: c, c, v: 0.0 }
    }

    fn quote(at: &str, price: f64, open_now: bool, delay: u64) -> Quote {
        let v = serde_json::json!({"datas": [{
            "closePrice": price.to_string(), "localTradedAt": at,
            "marketStatus": if open_now { "OPEN" } else { "CLOSE" }, "stockExchangeType": {"delayTime": delay}
        }]});
        tossinvest_brokers::public::quotes::parse(&v).unwrap()
    }

    fn series(now: Option<Quote>) -> Series {
        Series { daily: vec![day("2026-12-23", 15.7), day("2026-12-24", 14.8)], now, ..Default::default() }
    }

    #[test]
    fn live_value_joins_daily_closes() {
        let get = |now| {
            let (cs, at) = series(now).merged().unwrap();
            (cs.len(), cs[cs.len() - 1].c, at)
        };
        let old = (2, 14.8, "2026-12-24 종가".to_string());
        assert_eq!(get(None), old);
        // 같은 날이면 바꾸고, 다음 날이면 더하고, 일봉보다 오래된 값은 버린다
        let same = get(Some(quote("2026-12-24T12:00:00-05:00", 16.0, true, 15)));
        assert_eq!(same, (2, 16.0, "02:00 (15분 지연)".into()));
        let next = get(Some(quote("2026-12-28T16:15:00-05:00", 17.0, false, 0)));
        assert_eq!(next, (3, 17.0, "2026-12-28 종가".into()));
        assert_eq!(get(Some(quote("2026-12-22T16:15:00-05:00", 20.0, false, 0))), old);
        // 개장 전: 오늘 날짜에 어제 종가
        assert_eq!(get(Some(quote("2026-12-28T00:00:00+09:00", 14.8, false, 0))), old);
        // 장중이면 어제와 값이 같아도 오늘 봉이다
        let open = get(Some(quote("2026-12-28T09:00:05+09:00", 14.8, true, 0)));
        assert_eq!(open, (3, 14.8, "장중 09:00:05".into()));
        assert!(Series::default().merged().is_none());
    }

    fn quotes(date: &str) -> [Result<Quote>; 3] {
        std::array::from_fn(|_| Ok(quote(&format!("{date}T10:00:00+09:00"), 15.0, true, 0)))
    }

    #[test]
    fn failed_fetch_keeps_last_values() {
        let mut b = Board::default();
        b.set_now(quotes("2026-12-28"));
        b.set_daily(std::array::from_fn(|_| Ok(series(None).daily)));
        assert!(b.errors().is_empty());
        b.set_now([Err(anyhow!("끊김")), Err(anyhow!("끊김")), Err(anyhow!("끊김"))]);
        assert_eq!(b.items[1].merged().unwrap().0.len(), 3);
        assert_eq!(b.errors()[1], "코스피 현재값 조회 실패: 끊김");
        assert_eq!(b.daily_wait(), DAILY);
        b.set_daily(std::array::from_fn(|_| Err(anyhow!("끊김"))));
        assert_eq!((b.items[0].daily.len(), b.daily_wait()), (2, DAILY_RETRY));
    }

    #[test]
    fn new_trading_day_refreshes_daily_bars() {
        let mut b = Board::default();
        b.set_now(quotes("2026-12-28"));
        b.set_daily(std::array::from_fn(|_| Ok(series(None).daily)));
        b.set_now(quotes("2026-12-28"));
        assert_eq!(b.daily_wait(), DAILY);
        b.set_now(quotes("2026-12-29"));
        assert_eq!(b.daily_wait(), DAILY_RETRY);
    }

    #[test]
    fn whole_screen_fits_small_terminal() {
        let mut b = Board::default();
        let cs: Vec<Candle> = (0..1200).map(|i| day(&format!("d{i:09}"), 100.0 + (i * 7 % 13) as f64)).collect();
        b.set_daily(std::array::from_fn(|_| Ok(cs.clone())));
        let o = Opts { window: 20, label: "20일".into(), once: false };
        for rows in [24, 30, 42] {
            let s = b.screen(&o, &view((80, rows), false));
            assert!(
                s.contains("앞으로 20거래일 예상") && s.lines().count() < rows,
                "{rows}: {}\n{s}",
                s.lines().count()
            );
        }
    }
}
