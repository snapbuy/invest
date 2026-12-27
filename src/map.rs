//! `toss-ticker map` 실행: 시가총액 순위를 받아 지도로 그리고 현재가를 계속 갱신
//!
//! 순위·이름·칸 크기는 네이버 증권, 현재가는 토스 REST GET /api/v1/prices 한 번(최대 200종목)으로 1초마다 받는다.
//! 웹소켓을 쓰지 않는 까닭: 계정당 연결 2개, 연결당 구독 100건을 모든 토스 프로그램이 나눠 쓰는데
//! 지도 하나가 수십 건을 차지하면 watch와 함께 켤 수 없다.
//! 등락 기준은 `watch`와 같은 규칙(최근 일봉의 직전 종가)이다. 토스 값이 없으면 네이버의 등락률을 쓴다.
//!
//! 배치 계산은 `tossinvest-analytics`의 `treemap`, 옵션과 그리기는 `tossinvest-tui`의 `market_map`에 있다.

use std::{
    collections::HashMap,
    io::{IsTerminal, Write},
    time::{Duration, Instant},
};

use anyhow::Result;
use serde_json::Value;
use tokio::time::{interval, MissedTickBehavior};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::live::Background;
use tossinvest_brokers::public::marketcap;
use tossinvest_brokers::toss::{api_get, api_get_token, fetch_all};
use tossinvest_core::date;
use tossinvest_core::symbol::normalize_code;
use tossinvest_tui::market_map::{render, table, title, Opts, Tile};
use tossinvest_tui::text::fit_screen;

use crate::chart::term_size;
use crate::watch::{build_row, new_session, parse_daily, Daily};

/// 토스 현재가 조회 간격. MARKET_DATA 한도(초당 15회) 중 1회만 쓴다
const PRICE_SECS: u64 = 1;
/// 토스 조회가 실패했을 때 다시 시도하기까지
const RETRY: Duration = Duration::from_secs(10);
/// 토스를 못 쓸 때의 네이버 조회 간격
const NAVER: Duration = Duration::from_secs(10);
/// 시가총액 순위와 칸 크기를 다시 정하는 간격. 자주 바꾸면 칸이 자리를 옮겨 다녀 읽기 어렵다
const RANK: Duration = Duration::from_secs(600);
/// 새 거래일의 일봉을 다시 확인하는 간격
const DAILY: Duration = Duration::from_secs(300);
const DAILY_CONCURRENCY: usize = 8;

type Client = (reqwest::Client, TokenCache);

#[derive(Default)]
struct Board {
    stocks: Vec<marketcap::Stock>,
    ranked_at: Option<Instant>,
    prices: HashMap<String, Value>,
    daily: HashMap<String, (Daily, Instant)>,
    /// 마지막 토스 현재가 조회가 성공했는지
    toss_ok: bool,
    toss_err: String,
    naver_err: String,
}

impl Board {
    fn codes(&self) -> Vec<String> {
        self.stocks.iter().map(|s| s.code.clone()).collect()
    }

    /// 네이버 순위 반영. 종목이 그대로이고 [`RANK`]가 지나지 않았으면 순서와 칸 크기는 두고 시세만 바꾼다
    fn set_stocks(&mut self, fresh: Vec<marketcap::Stock>, now: Instant) {
        let keep = self.ranked_at.is_some_and(|t| now.duration_since(t) < RANK)
            && fresh.len() == self.stocks.len()
            && fresh.iter().all(|f| self.stocks.iter().any(|s| s.code == f.code));
        if !keep {
            self.stocks = fresh;
            self.ranked_at = Some(now);
            return;
        }
        for f in fresh {
            if let Some(s) = self.stocks.iter_mut().find(|s| s.code == f.code) {
                let cap = s.cap;
                *s = f;
                s.cap = cap;
            }
        }
    }

    fn set_prices(&mut self, r: Result<Value>) {
        self.toss_ok = r.is_ok();
        match r {
            Ok(v) => {
                self.toss_err.clear();
                for item in v.as_array().into_iter().flatten() {
                    if let Some(sym) = item["symbol"].as_str() {
                        self.prices.insert(normalize_code(sym), item.clone());
                    }
                }
            }
            Err(e) => self.toss_err = format!("토스 조회 실패({e:#})"),
        }
    }

    /// 일봉을 받아야 할 종목: 아직 없거나, 받은 뒤 새 거래일이 시작된 종목
    fn daily_due(&self) -> Vec<String> {
        let due = |c: &String| match self.daily.get(c) {
            None => true,
            Some((d, at)) => at.elapsed() >= DAILY && new_session(d, self.prices.get(c)),
        };
        self.codes().into_iter().filter(due).collect()
    }

    /// 토스 현재가와 등락률(%). 등락 기준(일봉)까지 있을 때만 쓴다
    fn toss(&self, code: &str) -> Option<(f64, f64)> {
        let (d, _) = self.daily.get(code).filter(|_| self.toss_ok)?;
        let r = build_row(code, None, self.prices.get(code), Some(d));
        Some((r.price?, r.change()?.1 * 100.0))
    }

    fn tiles(&self) -> Vec<Tile> {
        let tile = |s: &marketcap::Stock| {
            let (price, pct) = match self.toss(&s.code) {
                Some((p, c)) => (Some(p), Some(c)),
                None => (s.price, s.change),
            };
            Tile { code: s.code.clone(), name: s.name.clone(), cap: s.cap, price, pct }
        };
        self.stocks.iter().map(tile).collect()
    }

    /// 지금 칠한 값이 어디서 온 언제 시세인지
    fn status(&self, today: &str) -> String {
        let toss = self.stocks.iter().filter(|s| self.toss(&s.code).is_some()).count();
        let toss_at = self.prices.values().filter_map(|v| date::unix(v["timestamp"].as_str()?)).max();
        let naver_at = self.stocks.iter().filter_map(|s| date::unix(&s.at)).max();
        let (source, at) =
            if toss > 0 { ("토스 실시간", toss_at.or(naver_at)) } else { ("네이버 증권", naver_at) };
        let mut out = source.to_string();
        if toss > 0 && toss < self.stocks.len() {
            out += &format!(" ({}종목은 네이버)", self.stocks.len() - toss);
        }
        if let Some(t) = at {
            out += &format!(" · 마지막 체결 {}", kst(t, today));
        }
        for e in [&self.toss_err, &self.naver_err].into_iter().filter(|e| !e.is_empty()) {
            out += &format!(" · {e}");
        }
        out
    }
}

/// 유닉스 초 → 한국 시각. 오늘이면 시각만, 아니면 날짜도
fn kst(t: i64, today: &str) -> String {
    let ymd = date::ymd(t + 9 * 3600);
    let hms = date::market_hms(true, t);
    if ymd == today {
        hms
    } else {
        format!("{} {hms}", ymd.get(5..).unwrap_or(&ymd))
    }
}

fn today() -> String {
    let ymd = date::kst_ymd(0);
    format!("{}-{}-{}", &ymd[..4], &ymd[4..6], &ymd[6..])
}

async fn fetch_prices((http, mut auth): Client, codes: Vec<String>) -> (Client, Result<Value>) {
    let r = api_get(&http, &mut auth, "/api/v1/prices", &[("symbols", &codes.join(","))]).await;
    ((http, auth), r)
}

async fn fetch_daily((http, mut auth): Client, codes: Vec<String>) -> (Client, Vec<(String, Daily)>) {
    let client = &http;
    let got = fetch_all(&mut auth, codes, DAILY_CONCURRENCY, |code, token| async move {
        let q = [("symbol", code.as_str()), ("interval", "1d"), ("count", "2"), ("adjusted", "true")];
        api_get_token(client, &token, "/api/v1/candles", &q).await
    })
    .await;
    let ok = got.into_iter().filter_map(|(c, r)| Some((c, parse_daily(&r.ok()?)))).filter(|(_, d)| d.last.is_some());
    let ok = ok.collect();
    ((http, auth), ok)
}

pub async fn run(o: Opts, auth: Option<TokenCache>) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let tty = std::io::stdout().is_terminal();
    let color = tty && std::env::var_os("NO_COLOR").is_none();
    let mut b = Board::default();
    b.set_stocks(marketcap::fetch(&http, o.market, o.top).await?, Instant::now());
    let name = title(o.market, o.top);

    if o.once || !color {
        if let Some(mut auth) = auth {
            let _ = auth.get().await; // 먼저 받아 두면 두 조회가 토큰을 따로 발급하지 않는다
            let other = (http.clone(), auth.fork());
            let ((_, prices), (_, daily)) =
                tokio::join!(fetch_prices((http, auth), b.codes()), fetch_daily(other, b.codes()));
            b.set_prices(prices);
            b.daily.extend(daily.into_iter().map(|(c, d)| (c, (d, Instant::now()))));
        }
        let (tiles, status) = (b.tiles(), b.status(&today()));
        if color {
            let (cols, rows) = term_size();
            // 끝난 뒤 프롬프트가 한 줄을 쓴다
            print!("{}", render(&name, &status, &tiles, o.market, (cols, rows.saturating_sub(1))));
        } else {
            print!("{}", table(&name, &status, &tiles, o.market));
        }
        return Ok(());
    }

    let has_key = auth.is_some();
    // 키가 없으면 아래 토스 조회를 시작하지 않으므로 빈 자격증명은 쓰이지 않는다
    let mut auth = auth.unwrap_or_else(|| TokenCache::new(String::new(), String::new()));
    if has_key {
        let _ = auth.get().await;
    }
    // 일봉 수십 개를 받는 몇 초 동안에도 현재가가 멈추지 않게 조회를 나눈다
    let mut price_bg = Background::new((http.clone(), auth.fork()));
    let mut daily_bg = Background::new((http.clone(), auth));
    let mut naver_bg = Background::new(http);
    let start = Instant::now();
    let (mut price_at, mut daily_at, mut naver_at) = (start, start, start + NAVER);
    let mut tick = interval(Duration::from_secs(PRICE_SECS)); // 첫 tick 즉시
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let (mut drawn, mut size) = (String::new(), (0, 0));
    print!("\x1b[?25l\x1b[2J"); // 커서 숨김 (종료 시 main에서 복구)

    loop {
        let new_size = term_size();
        if new_size != size {
            size = new_size;
            drawn.clear();
            print!("\x1b[2J");
        }
        let status = format!("{} · Ctrl-C 종료", b.status(&today()));
        let screen = fit_screen(&render(&name, &status, &b.tiles(), o.market, size), size.0, size.1);
        if screen != drawn {
            let mut out = std::io::stdout().lock();
            let _ = write!(out, "\x1b[?2026h\x1b[H{screen}\x1b[J\x1b[?2026l");
            let _ = out.flush();
            drawn = screen;
        }
        tokio::select! {
            _ = tick.tick() => {
                let now = Instant::now();
                if has_key && now >= price_at {
                    let codes = b.codes();
                    price_bg.start(move |c| fetch_prices(c, codes));
                }
                let due = if b.toss_ok && now >= daily_at { b.daily_due() } else { vec![] };
                if !due.is_empty() && daily_bg.start(move |c| fetch_daily(c, due)) {
                    daily_at = now + RETRY;
                }
                // 토스가 되는 동안에는 순위를 다시 정할 때만 네이버를 부른다
                let ranked = b.ranked_at.is_some_and(|t| now.duration_since(t) < RANK);
                if now >= naver_at && !(b.toss_ok && ranked) {
                    let (m, n) = (o.market, o.top);
                    if naver_bg.start(move |http| async move {
                        let r = marketcap::fetch(&http, m, n).await;
                        (http, r)
                    }) {
                        naver_at = now + NAVER;
                    }
                }
            }
            r = price_bg.done() => {
                if r.is_err() {
                    price_at = Instant::now() + RETRY;
                }
                b.set_prices(r);
            }
            got = daily_bg.done() => {
                b.daily.extend(got.into_iter().map(|(c, d)| (c, (d, Instant::now()))));
            }
            r = naver_bg.done() => match r {
                Ok(v) => { b.naver_err.clear(); b.set_stocks(v, Instant::now()) }
                Err(e) => b.naver_err = format!("네이버 조회 실패({e:#})"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tossinvest_core::watchlist::Market;

    fn stock(code: &str, cap: f64, price: f64, change: f64) -> marketcap::Stock {
        let page = json!({"stocks": [{
            "itemCode": code, "stockName": code, "stockEndType": "stock", "marketValueRaw": cap.to_string(),
            "closePrice": price.to_string(), "fluctuationsRatio": change.to_string(),
            "localTradedAt": "2026-12-24T15:30:00+09:00",
        }]});
        marketcap::pick(&[page], Market::Kr, 1).remove(0)
    }

    fn board() -> Board {
        let mut b = Board::default();
        b.set_stocks(vec![stock("005930", 200.0, 110.0, 10.0), stock("000660", 100.0, 90.0, -10.0)], Instant::now());
        b
    }

    fn day(last: &str, prev: &str) -> Daily {
        parse_daily(&json!({"candles": [
            {"closePrice": last, "timestamp": "2026-12-28T00:00:00+09:00"}, {"closePrice": prev},
        ]}))
    }

    fn pct(b: &Board) -> Vec<Option<f64>> {
        b.tiles().iter().map(|t| t.pct.map(f64::round)).collect()
    }

    #[test]
    fn toss_price_replaces_naver_once_the_base_is_known() {
        let mut b = board();
        assert_eq!(pct(&b), [Some(10.0), Some(-10.0)]);
        assert!(b.status("2026-12-24").starts_with("네이버 증권 · 마지막 체결 15:30:00"), "{}", b.status("2026-12-24"));

        let price = json!([{"symbol": "005930", "lastPrice": "120", "timestamp": "2026-12-28T10:00:05.000+09:00"}]);
        b.set_prices(Ok(price));
        // 기준이 되는 일봉이 아직 없으면 네이버의 가격·등락률을 짝지어 쓴다
        assert_eq!(pct(&b), [Some(10.0), Some(-10.0)]);
        b.daily.insert("005930".into(), (day("110", "100"), Instant::now()));
        assert_eq!(pct(&b), [Some(20.0), Some(-10.0)]);
        let s = b.status("2026-12-29");
        assert_eq!(s, "토스 실시간 (1종목은 네이버) · 마지막 체결 12-28 10:00:05");
        assert_eq!(b.daily_due(), ["000660"]);
    }

    #[test]
    fn failed_toss_query_falls_back_to_naver() {
        let mut b = board();
        b.set_prices(Ok(json!([{"symbol": "005930", "lastPrice": "120"}])));
        b.daily.insert("005930".into(), (day("110", "100"), Instant::now()));
        b.set_prices(Err(anyhow::anyhow!("끊김")));
        assert_eq!(pct(&b), [Some(10.0), Some(-10.0)]);
        assert!(b.status("2026-12-24").contains("토스 조회 실패(끊김)"));
    }

    #[test]
    fn tiles_keep_their_place_between_rankings() {
        let mut b = board();
        let t0 = b.ranked_at.unwrap();
        let fresh = || vec![stock("000660", 300.0, 95.0, -5.0), stock("005930", 200.0, 111.0, 11.0)];
        b.set_stocks(fresh(), t0 + Duration::from_secs(10));
        assert_eq!(b.codes(), ["005930", "000660"]);
        assert_eq!((b.stocks[1].cap, b.stocks[1].change), (100.0, Some(-5.0)));
        b.set_stocks(fresh(), t0 + RANK);
        assert_eq!(b.codes(), ["000660", "005930"]);
        // 상위 목록이 바뀌면 바로 다시 정한다
        b.set_stocks(vec![stock("005930", 200.0, 111.0, 11.0)], t0 + RANK);
        assert_eq!(b.codes(), ["005930"]);
    }
}
