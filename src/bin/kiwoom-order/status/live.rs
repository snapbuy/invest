//! `kiwoom-order status` 실시간 화면
//!
//! - 주문: 국내 `00`(주문체결)·`04`(잔고), 미국 `F4`(주문)·`F5`(주문체결). 종목과 관계없이 이 계좌의 일만 온다.
//!   알림은 바로 한 줄로 보이고, 숫자는 알림을 더하고 빼지 않고 REST로 계좌 전체를 다시 받아 맞춘다.
//! - 현재가: 보유종목의 국내 `0B`, 미국 `FE` 체결가로 평가금액·손익을 다시 계산한다 (`revalue.rs`).
//! - REST: 시작할 때, (다시) 접속할 때, 주문 알림이 온 뒤, 그리고 `every`마다. 끊긴 동안의 알림은 다시 오지 않는다.
//! - 키움은 앱키당 웹소켓이 하나라 새로 접속하면 먼저 붙은 쪽이 끊긴다. 주소가 다른 국내와 미국도 서로 끊는다
//!   (실계좌에서 `R10001 동일한 App key로 접속`). 그래서 한 번에 한쪽만 접속하고 다른 쪽은 REST로 갱신한다.
//!   어느 쪽인지는 시각으로 정하고([`us_first`]), `m` 키로 바꿀 수 있다. 같은 키의 kiwoom-ticker나 다른 status 창이
//!   쓰고 있으면 접속하지 않고 REST로만 갱신하다가, 그쪽이 끝나면 접속한다. 쓰는 중에 밀려나도 마찬가지다.

mod input;
mod view;

use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    io::Write,
    time::Duration,
};

use anyhow::Result;
use serde_json::Value;
use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{interval, sleep_until, Instant},
};
use tossinvest_brokers::{
    kiwoom::{
        num, take_status_seat, unix_now, us_first, us_item, Config, Event, RealData, Realtime, StatusSeat, TokenManager,
    },
    kiwoom_rest::quote,
};
use tossinvest_tui::{
    book_box::{draw, now_hms, term_size},
    keys::{read_keys, recv_key, Shortcuts},
};

use self::{
    input::{Decoder, Key},
    view::{frame, Head},
};
use super::{
    fetch,
    order_event::describe,
    revalue::revalue,
    screen::{render, Market, KR, US},
    use_color, Account,
};
use crate::api::{kr_code, num as field, text};

/// 주문 알림 뒤 REST로 다시 받기까지. 몰려 온 알림을 한 번에 처리한다
const AFTER_EVENT: Duration = Duration::from_millis(700);
/// 다른 창이 연결을 놓았는지 확인하는 간격
const SEAT_CHECK: Duration = Duration::from_secs(1);
/// 조회가 간격보다 오래 걸려도 다음 조회 전에 이만큼은 쉰다. 같은 앱키로 내는 주문이 호출 한도에 걸리지 않게
const MIN_REST: Duration = Duration::from_secs(1);
const MAX_EVENTS: usize = 4;
/// 등록 그룹: 계좌 알림과 종목 시세
const GRP_ACCOUNT: &str = "1";
const GRP_PRICE: &str = "2";

/// 국내·미국 중 한쪽의 실시간 연결과 그쪽 보유종목 시세
struct Feed {
    name: &'static str,
    url: &'static str,
    /// 계좌 알림 항목, 시세 항목
    account_types: [&'static str; 2],
    price_type: &'static str,
    market: &'static Market,
    rt: Option<(Realtime, mpsc::UnboundedReceiver<Event>)>,
    conn: String,
    /// 다른 접속에 밀려나 멈춤
    paused: bool,
    /// 시세를 등록한 종목
    items: BTreeSet<String>,
    prices: HashMap<String, (f64, Instant)>,
}

impl Feed {
    fn new(us: bool, cfg: &Config) -> Self {
        let (name, url, account_types, price_type, market) = if us {
            ("미국", cfg.us_ws_url(), ["F4", "F5"], "FE", &US)
        } else {
            ("국내", cfg.ws_url(), ["00", "04"], "0B", &KR)
        };
        let (items, prices) = Default::default();
        Self {
            name,
            url,
            account_types,
            price_type,
            market,
            rt: None,
            conn: String::new(),
            paused: false,
            items,
            prices,
        }
    }

    /// 접속한다. 밀려나 멈춘 연결이면 다시 접속하고, 이미 붙어 있으면 그대로 둔다
    fn connect(&mut self, tokens: &TokenManager) {
        match &self.rt {
            Some(_) if !self.paused => return,
            Some((rt, _)) => rt.reconnect(),
            None => {
                let (rt, rx) = Realtime::spawn(tokens.clone(), self.url);
                rt.register_account(GRP_ACCOUNT, &self.account_types);
                if !self.items.is_empty() {
                    rt.register(GRP_PRICE, &Vec::from_iter(&self.items), &[self.price_type]);
                }
                self.rt = Some((rt, rx));
            }
        }
        self.paused = false;
        self.conn = "접속 중".into();
    }

    /// 시세를 받을 종목을 바꾼다
    fn watch(&mut self, items: BTreeSet<String>) {
        if let Some((rt, _)) = &self.rt {
            let diff = |a: &BTreeSet<String>, b: &BTreeSet<String>| a.difference(b).cloned().collect::<Vec<_>>();
            let (new, gone) = (diff(&items, &self.items), diff(&self.items, &items));
            if !new.is_empty() {
                rt.register(GRP_PRICE, &new, &[self.price_type]);
            }
            if !gone.is_empty() {
                rt.remove(GRP_PRICE, &gone, &[self.price_type]);
            }
        }
        self.items = items;
    }

    fn set_price(&mut self, r: &RealData) {
        // 국내는 `005930_AL`처럼 시장 표시가 붙을 수 있다
        let code = kr_code(r.item.trim()).split('_').next().unwrap_or("").to_string();
        if let Some(p) = r.values.get("10").and_then(|s| num(s)).map(f64::abs).filter(|p| *p > 0.0) {
            self.prices.insert(code, (p, Instant::now()));
        }
    }

    fn revalued(&self, v: &Result<Value>) -> Result<Value> {
        match v {
            Ok(v) => {
                let prices = self.prices.iter().map(|(k, (p, _))| (k.clone(), *p)).collect();
                Ok(revalue(v, self.market, &prices))
            }
            Err(e) => Err(anyhow::anyhow!("{e:#}")),
        }
    }

    async fn next(&mut self) -> Event {
        if let Some((_, rx)) = &mut self.rt {
            if let Some(e) = rx.recv().await {
                return e;
            }
        }
        std::future::pending().await
    }
}

/// 보유 중인 종목 코드
fn held(v: &Result<Value>, m: &Market) -> BTreeSet<String> {
    let rows = v.as_ref().ok().and_then(|v| v[m.rows].as_array());
    rows.into_iter()
        .flatten()
        .filter(|r| field(&r[m.cols[0]]) != Some(0.0))
        .map(|r| kr_code(text(r, "stk_cd")).to_string())
        .filter(|c| !c.is_empty())
        .collect()
}

/// 이번 조회가 실패한 칸은 앞서 받은 값을 남긴다. 돌려주는 것은 그렇게 남긴 칸과 실패 이유
fn keep_previous(new: &mut Account, old: Account) -> Vec<String> {
    let mut stale = Vec::new();
    let mut keep = |name: &str, new: &mut Result<Value>, old: Result<Value>| {
        if let (Err(e), Ok(_)) = (&*new, &old) {
            stale.push(format!("{name} ({e:#})"));
            *new = old;
        }
    };
    keep("계좌번호", &mut new.number, old.number);
    keep("예수금", &mut new.kr_cash, old.kr_cash);
    keep("국내 보유종목", &mut new.kr_holdings, old.kr_holdings);
    keep("외화예수금", &mut new.us_cash, old.us_cash);
    keep("미국 보유종목", &mut new.us_holdings, old.us_holdings);
    keep("국내 소수점", &mut new.kr_fraction, old.kr_fraction);
    keep("미국 소수점", &mut new.us_fraction, old.us_fraction);
    if let (Some(n), Some(o)) = (&mut new.today, old.today) {
        keep("국내 미체결", &mut n.kr_open, o.kr_open);
        keep("국내 실현손익", &mut n.kr_realized, o.kr_realized);
        keep("국내 종목별 실현손익", &mut n.kr_realized_rows, o.kr_realized_rows);
        keep("미국 미체결", &mut n.us_open, o.us_open);
        keep("미국 실현손익", &mut n.us_realized, o.us_realized);
    }
    stale
}

/// 미국 시세 등록에는 거래소가 필요한데 잔고 응답에는 없어서 종목마다 찾는다. 못 찾은 것은 다음 조회 때 다시
async fn find_exchanges(t: TokenManager, symbols: Vec<String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for s in symbols {
        if let Ok(Some((exch, _))) = quote(&t, &s).await.map(|q| q.us) {
            out.push((s, exch));
        }
    }
    out
}

/// 조회가 끝난 뒤 다음 조회까지. 간격은 조회를 시작한 때부터 센다
fn next_sync(every: Duration, took: Duration) -> Duration {
    every.saturating_sub(took).max(MIN_REST)
}

struct Live {
    kr: Feed,
    us: Feed,
    /// 지금 실시간을 쓰는 쪽이 미국인지
    use_us: bool,
    /// `m`으로 직접 고름: 시각에 따라 바꾸지 않는다
    picked: bool,
    seat: Option<StatusSeat>,
    /// 연결을 쓰고 있는 다른 프로그램
    busy: Option<&'static str>,
    account: Option<Account>,
    /// 미국 종목 → 거래소
    exchanges: HashMap<String, String>,
    events: VecDeque<String>,
    /// 조회에 실패해 앞의 값을 보이는 칸
    stale: Vec<String>,
    notice: String,
    /// 다음 REST 조회 시각
    due: Option<Instant>,
    updated: String,
    /// `r`로 부른 조회가 끝나지 않음. 저절로 하는 조회는 잦아서 표시하지 않는다
    loading: bool,
}

impl Live {
    fn sync_within(&mut self, d: Duration) {
        let at = Instant::now() + d;
        self.due = Some(self.due.map_or(at, |x| x.min(at)));
    }

    /// 자리가 비었으면 접속한다. 밀려난 뒤에는 상대가 자리를 잡았다가 놓은 것을 본 다음에만 다시 접속한다
    /// (다른 컴퓨터처럼 잠금이 보이지 않는 상대와 서로 끊기를 반복하지 않게)
    fn try_seat(&mut self, tokens: &TokenManager, shares_key: bool) {
        if self.seat.is_some() {
            return;
        }
        match take_status_seat(shares_key) {
            Err(who) => self.busy = Some(who),
            Ok(seat) => {
                if self.active().rt.is_none() || self.busy.take().is_some() {
                    self.seat = Some(seat);
                    self.connect(tokens);
                }
            }
        }
    }

    fn connect(&mut self, tokens: &TokenManager) {
        let f = if self.use_us { &mut self.us } else { &mut self.kr };
        f.connect(tokens);
    }

    fn active(&self) -> &Feed {
        if self.use_us {
            &self.us
        } else {
            &self.kr
        }
    }

    /// 실시간을 쓸 시장을 바꾼다. 붙어 있던 연결은 닫고, 자리가 없어 쉬는 중이면 고른 쪽만 바꿔 둔다
    fn switch(&mut self, us: bool, tokens: &TokenManager) {
        if us == self.use_us {
            return;
        }
        let old = if self.use_us { &mut self.us } else { &mut self.kr };
        let was_on = old.rt.take().inspect(|(rt, _)| rt.pause()).is_some();
        old.paused = false;
        self.use_us = us;
        if was_on {
            self.connect(tokens);
        }
    }

    /// 직접 고르지 않았으면 시각에 맞춘다. 밀려나 멈춘 동안에는 상대를 끊지 않도록 그대로 둔다
    fn follow_clock(&mut self, now: u64, tokens: &TokenManager) {
        if !self.picked && !self.active().paused {
            self.switch(us_first(now), tokens);
        }
    }

    /// 실시간 이벤트 하나 반영. 체결이면 true
    fn on_event(&mut self, us: bool, ev: Event) -> bool {
        let f = if us { &mut self.us } else { &mut self.kr };
        match ev {
            Event::Connected => {
                f.conn = "실시간".into();
                self.sync_within(Duration::ZERO);
            }
            Event::Disconnected(r) => f.conn = format!("끊김, 다시 접속 중 ({r})"),
            Event::Notice(n) => self.notice = format!("{} {}: {n}", now_hms(), f.name),
            Event::Replaced(_) => {
                f.paused = true;
                f.conn = "다른 접속에 밀려 멈춤".into();
                self.seat = None; // 상대가 잡을 수 있게 놓는다
                self.busy = None;
            }
            Event::Real(r) if r.kind == f.price_type => f.set_price(&r),
            Event::Real(r) => {
                self.sync_within(AFTER_EVENT);
                if let Some(e) = describe(&r) {
                    self.events.push_front(e.line);
                    self.events.truncate(MAX_EVENTS);
                    return e.filled;
                }
            }
        }
        false
    }

    /// REST 조회 결과 반영. `started` 뒤에 받은 시세만 남긴다
    fn on_account(&mut self, mut new: Account, started: Instant) {
        for (f, r) in [(&mut self.kr, &new.kr_holdings), (&mut self.us, &new.us_holdings)] {
            if r.is_ok() {
                f.prices.retain(|_, (_, at)| *at >= started);
            }
        }
        self.stale = self.account.take().map(|old| keep_previous(&mut new, old)).unwrap_or_default();
        // 직접 입력한 미국 종목은 거래소를 이미 안다
        for r in new.us_fraction.iter().flat_map(|v| v[US.rows].as_array()).flatten() {
            self.exchanges.insert(text(r, "stk_cd").into(), text(r, "stex_tp").into());
        }
        self.kr.watch(&held(&new.kr_holdings, &KR) | &held(&new.kr_fraction, &KR));
        self.account = Some(new);
        self.watch_us();
        self.updated = now_hms();
    }

    fn us_held(&self) -> BTreeSet<String> {
        self.account.as_ref().map(|a| &held(&a.us_holdings, &US) | &held(&a.us_fraction, &US)).unwrap_or_default()
    }

    fn watch_us(&mut self) {
        let items = self.us_held().iter().filter_map(|s| Some(us_item(self.exchanges.get(s)?, s))).collect();
        self.us.watch(items);
    }

    fn conn_line(&self, every: Duration) -> String {
        let (on, off) = if self.use_us { (&self.us, &self.kr) } else { (&self.kr, &self.us) };
        let secs = every.as_secs();
        let mut s = match self.busy {
            Some(who) if on.rt.is_none() || on.paused => {
                format!("실시간 쉼: {who} 사용 중 · Enter로 이쪽에 접속(그쪽은 끊김) · {secs}초마다 조회")
            }
            _ => {
                let hint = if on.paused { " (Enter로 다시 접속)" } else { "" };
                format!("{} {}{hint} · {} {secs}초마다 조회", on.name, on.conn, off.name)
            }
        };
        if self.loading {
            s += " (조회 중…)";
        } else if !self.updated.is_empty() {
            s += &format!(" (마지막 {})", self.updated);
        }
        s
    }

    fn body(&self, color: bool) -> String {
        match &self.account {
            None => "키움 실계좌\n계좌 조회 중…".into(),
            Some(a) => {
                let ok = |r: &Result<Value>| match r {
                    Ok(v) => Ok(v.clone()),
                    Err(e) => Err(anyhow::anyhow!("{e:#}")),
                };
                let a = Account {
                    number: ok(&a.number),
                    kr_cash: ok(&a.kr_cash),
                    kr_holdings: self.kr.revalued(&a.kr_holdings),
                    us_cash: ok(&a.us_cash),
                    us_holdings: self.us.revalued(&a.us_holdings),
                    kr_fraction: self.kr.revalued(&a.kr_fraction),
                    us_fraction: self.us.revalued(&a.us_fraction),
                    today: a.today.as_ref().map(|d| super::Today {
                        kr_open: ok(&d.kr_open),
                        kr_realized: ok(&d.kr_realized),
                        kr_realized_rows: ok(&d.kr_realized_rows),
                        us_open: ok(&d.us_open),
                        us_realized: ok(&d.us_realized),
                    }),
                };
                render(&a, &now_hms(), color)
            }
        }
    }
}

/// 돌고 있는 작업의 결과. 작업이 없으면 끝나지 않는다
async fn finished<T>(h: &mut Option<JoinHandle<T>>) -> Option<T> {
    match h {
        Some(j) => {
            let r = j.await.ok();
            *h = None;
            r
        }
        None => std::future::pending().await,
    }
}

/// 끝날 때 커서와 원래 화면을 되살린다
struct ScreenGuard;

impl Drop for ScreenGuard {
    fn drop(&mut self) {
        print!("\x1b[?25h\x1b[?1049l");
        let _ = std::io::stdout().flush();
    }
}

pub async fn run(tokens: &TokenManager, every: Duration) -> Result<()> {
    let color = use_color();
    let cfg = tokens.config();
    let shares_key = Config::from_env().is_ok_and(|c| c.app_key == cfg.app_key);
    let mut l = Live {
        kr: Feed::new(false, cfg),
        us: Feed::new(true, cfg),
        use_us: us_first(unix_now()),
        picked: false,
        seat: None,
        busy: None,
        account: None,
        exchanges: HashMap::new(),
        events: VecDeque::new(),
        stale: Vec::new(),
        notice: String::new(),
        due: Some(Instant::now()),
        updated: String::new(),
        loading: false,
    };
    l.try_seat(tokens, shares_key);

    let (_raw, mut key_rx) = match read_keys() {
        Some((g, rx)) => (Some(g), Some(rx)),
        None => (None, None),
    };
    print!("\x1b[?1049h\x1b[?25l\x1b[2J");
    let _screen = ScreenGuard;

    let mut shortcuts = Shortcuts::default();
    let mut decoder = Decoder::default();
    let mut syncing: Option<JoinHandle<(Account, Instant)>> = None;
    let mut finding: Option<JoinHandle<Vec<(String, String)>>> = None;
    let mut draw_tick = interval(Duration::from_millis(250));
    let mut clock = interval(Duration::from_secs(1));
    let mut seat_tick = interval(SEAT_CHECK);
    let mut size = term_size();
    let (mut scroll, mut page, mut dirty) = (0usize, 1usize, true);

    loop {
        tokio::select! {
            _ = draw_tick.tick() => if dirty {
                dirty = false;
                let conn = l.conn_line(every);
                let notice = if l.stale.is_empty() {
                    l.notice.clone()
                } else {
                    format!("조회 실패, 앞서 받은 값을 보이는 중: {}", l.stale.join(", "))
                };
                let head = Head {
                    conn: &conn,
                    notice: &notice,
                    events: l.events.iter().map(String::as_str).collect(),
                    keys: key_rx.is_some(),
                    other: if l.use_us { "국내" } else { "미국" },
                };
                let (s, at, p) = frame(&l.body(color), &head, scroll, size.1, color);
                (scroll, page) = (at, p);
                draw(&s, size);
            },
            _ = clock.tick() => {
                size = term_size();
                l.follow_clock(unix_now(), tokens);
                dirty = true;
            }
            _ = seat_tick.tick() => l.try_seat(tokens, shares_key),
            _ = sleep_until(l.due.unwrap_or_else(Instant::now)), if l.due.is_some() && syncing.is_none() => {
                l.due = None;
                let t = tokens.clone();
                syncing = Some(tokio::spawn(async move {
                    let started = Instant::now();
                    (fetch(&t, true).await, started)
                }));
            }
            r = finished(&mut syncing) => {
                let now = Instant::now();
                // 조회하는 사이에 누른 `r`은 이어지는 조회가 끝나야 끝난다
                l.loading &= l.due.is_some_and(|d| d <= now);
                let mut next = every;
                if let Some((a, started)) = r {
                    next = next_sync(every, now - started);
                    l.on_account(a, started);
                    let unknown: Vec<String> =
                        l.us_held().into_iter().filter(|s| !l.exchanges.contains_key(s)).collect();
                    if finding.is_none() && !unknown.is_empty() {
                        finding = Some(tokio::spawn(find_exchanges(tokens.clone(), unknown)));
                    }
                }
                l.sync_within(next);
                dirty = true;
            }
            r = finished(&mut finding) => {
                l.exchanges.extend(r.unwrap_or_default());
                l.watch_us();
            }
            (us, ev) = async {
                tokio::select! { e = l.kr.next() => (false, e), e = l.us.next() => (true, e) }
            } => {
                if l.on_event(us, ev) {
                    print!("\x07"); // 체결 알림음
                }
                dirty = true;
            }
            k = recv_key(&mut key_rx) => {
                let Some(b) = k else { key_rx = None; continue };
                dirty = true;
                let mut quit = false;
                for key in shortcuts.push(b).into_iter().filter_map(|b| decoder.push(b)) {
                    match key {
                        Key::Scroll(n) => scroll = scroll.saturating_add_signed(n),
                        Key::Page(n) => scroll = scroll.saturating_add_signed(n * page as isize),
                        Key::Refresh => {
                            l.loading = true;
                            l.sync_within(Duration::ZERO);
                        }
                        Key::Reconnect => {
                            if l.seat.is_none() {
                                l.seat = take_status_seat(shares_key).ok();
                            }
                            l.connect(tokens);
                        }
                        Key::Market => {
                            l.picked = true;
                            l.switch(!l.use_us, tokens);
                        }
                        Key::Quit => quit = true,
                    }
                }
                if quit {
                    break;
                }
            }
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    for (rt, _) in l.kr.rt.iter().chain(&l.us.rt) {
        rt.shutdown();
    }
    // 토큰을 폐기하기 전에 조회를 멈춘다
    syncing.iter().for_each(|h| h.abort());
    finding.iter().for_each(|h| h.abort());
    Ok(())
}

#[cfg(test)]
mod tests {
    use anyhow::anyhow;
    use serde_json::json;

    use super::super::fraction::as_holdings;
    use super::super::screen::tests::sample;
    use super::*;

    fn live() -> Live {
        let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: false, detect_server: false };
        Live {
            kr: Feed::new(false, &cfg),
            us: Feed::new(true, &cfg),
            use_us: false,
            picked: false,
            seat: None,
            busy: None,
            account: None,
            exchanges: HashMap::new(),
            events: VecDeque::new(),
            stale: Vec::new(),
            notice: String::new(),
            due: None,
            updated: String::new(),
            loading: false,
        }
    }

    fn real(kind: &str, item: &str, v: &[(&str, &str)]) -> Event {
        let values = v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Event::Real(RealData { kind: kind.into(), name: String::new(), item: item.into(), values })
    }

    #[test]
    fn price_ticks_change_the_screen_until_the_next_rest_answer() {
        let mut l = live();
        let started = Instant::now();
        l.on_account(sample(), started);
        assert_eq!(l.kr.items, BTreeSet::from(["005930".to_string()]), "수량 0인 종목은 시세를 받지 않음");
        assert!(l.us.items.is_empty(), "거래소를 찾기 전");
        l.exchanges.insert("AAPL".into(), "ND".into());
        l.watch_us();
        assert_eq!(l.us.items, BTreeSet::from([us_item("ND", "AAPL")]));

        l.on_event(true, real("FE", "AAPL", &[("10", "+300.0000")]));
        assert!(l.due.is_none(), "시세로는 다시 조회하지 않음");
        assert!(l.body(false).contains("$300.00") && l.body(false).contains("$118,500.00"), "{}", l.body(false));
        // 시세보다 나중에 시작한 조회가 오면 키움 값으로 돌아간다
        l.on_account(sample(), Instant::now() + Duration::from_millis(1));
        assert!(!l.body(false).contains("$300.00") && l.body(false).contains("$275.24"));
    }

    #[test]
    fn typed_fraction_gets_live_prices() {
        let mut l = live();
        let us = as_holdings(&[(super::super::fraction::tests::nvda(), Ok(200.0))], &US);
        l.on_account(Account { us_fraction: Ok(us), ..sample() }, Instant::now());
        assert_eq!(l.us.items, BTreeSet::from([us_item("ND", "NVDA")]), "입력할 때 찾은 거래소로 바로 등록");
        l.on_event(true, real("FE", "NVDA", &[("10", "-120.0000")]));
        assert!(l.body(false).contains("-$10.00 (-25.00%)"), "{}", l.body(false));
    }

    #[test]
    fn order_events_are_listed_and_trigger_a_resync() {
        let mut l = live();
        let fill = [("913", "체결"), ("905", "+매수"), ("9001", "005930"), ("911", "1"), ("910", "70000")];
        assert!(l.on_event(false, real("00", "005930", &fill)));
        assert!(l.events[0].contains("체결 매수 005930") && l.due.is_some());
        l.due = None;
        assert!(!l.on_event(false, real("04", "005930", &[("930", "3")])));
        assert!(l.events.len() == 1 && l.due.is_some(), "잔고 알림은 조회만 다시");
    }

    #[test]
    fn failed_refresh_keeps_the_last_value_and_says_so() {
        let mut l = live();
        l.on_account(sample(), Instant::now());
        let mut bad = sample();
        bad.kr_holdings = Err(anyhow!("한도 초과"));
        l.on_account(bad, Instant::now());
        assert_eq!(l.stale, ["국내 보유종목 (한도 초과)"]);
        assert!(l.body(false).contains("+₩8,138,825") && !l.body(false).contains("조회 실패"));
        l.on_account(sample(), Instant::now());
        assert!(l.stale.is_empty());
        // 처음부터 실패한 칸은 실패로 보인다
        let mut l = live();
        l.on_account(Account { kr_holdings: Err(anyhow!("한도 초과")), ..sample() }, Instant::now());
        assert!(l.stale.is_empty() && l.body(false).contains("보유종목 조회 실패: 한도 초과"));
    }

    #[test]
    fn replaced_connection_waits_instead_of_fighting() {
        let mut l = live();
        l.on_event(false, Event::Connected);
        l.on_event(false, Event::Replaced("Bye".into()));
        assert!(l.kr.paused && l.seat.is_none());
        assert!(l.conn_line(Duration::from_secs(30)).contains("Enter로 다시 접속"));
        l.busy = Some("kiwoom-ticker");
        assert!(l.conn_line(Duration::from_secs(30)).contains("kiwoom-ticker 사용 중"));
    }

    #[tokio::test]
    async fn only_one_market_is_connected_at_a_time() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: false, detect_server: false };
        // 닫힌 포트라 접속은 되지 않는다. 연결 작업이 몇 개 떠 있는지만 본다
        let t = TokenManager::with_base(cfg, "http://127.0.0.1:1");
        let mut l = live();
        let open = |l: &Live| (l.kr.rt.is_some(), l.us.rt.is_some());
        l.switch(true, &t);
        assert_eq!(open(&l), (false, false), "자리를 얻기 전에는 고른 쪽만 바꿈");
        l.connect(&t);
        assert_eq!(open(&l), (false, true));
        l.switch(false, &t);
        assert_eq!(open(&l), (true, false));
        // 밀려나 멈춘 동안에는 시각이 바뀌어도 다시 접속하지 않는다
        let sunday = tossinvest_core::date::unix("2026-12-27T10:00:00+09:00").unwrap() as u64;
        l.on_event(false, Event::Replaced("R10001".into()));
        l.follow_clock(sunday, &t);
        assert_eq!(open(&l), (true, false));
        l.kr.paused = false;
        l.picked = true;
        l.follow_clock(sunday, &t);
        assert_eq!(open(&l), (true, false), "직접 고른 시장은 그대로");
        l.picked = false;
        l.follow_clock(sunday, &t);
        assert_eq!(open(&l), (false, true));
    }

    #[test]
    fn empty_codes_are_not_registered() {
        assert!(held(&Ok(json!({"result_list": [{"stk_cd": "", "poss_qty": "1"}]})), &US).is_empty());
    }

    #[test]
    fn the_interval_counts_from_the_start_of_a_fetch_but_leaves_a_pause() {
        let s = Duration::from_secs;
        assert_eq!(next_sync(s(5), s(3)), s(2));
        assert_eq!(next_sync(s(5), s(9)), MIN_REST);
    }
}
