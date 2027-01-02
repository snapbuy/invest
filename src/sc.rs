//! `toss-ticker sc` 실행: 시가총액 상위 종목의 ROE·PBR 산점도를 현재가에 맞춰 계속 다시 그린다
//!
//! 순위와 현재가는 `map`과 같은 [`Board`]로 받는다 (토스 REST 1초, 안 되면 네이버 10초). EPS·BPS는 네이버·야후에서
//! 한 시간마다 받고, 고른 종목의 호가만 웹소켓으로 받는다([`sml_book`]). 그래서 구독은 고른 종목의 2건뿐이다.

use std::{
    collections::{HashMap, HashSet},
    io::IsTerminal,
    time::{Duration, Instant},
};

use anyhow::{bail, Result};
use tokio::time::{interval, MissedTickBehavior};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::live::{Background, Event, Live};
use tossinvest_brokers::public::{bookvalue, marketcap};
use tossinvest_brokers::ws::trade_book_declaration;
use tossinvest_core::finance::{PastValue, PerShare};
use tossinvest_core::symbol::is_kr;
use tossinvest_core::watchlist::{load_market, Market, MAX_TOP};
use tossinvest_tui::book_box::draw;
use tossinvest_tui::scatter::{render, title, Item, Opts, Picked, PAGE};
use tossinvest_tui::sml::{apply_key, panel, Key, TtyKeys, FRAME_MS};

use crate::chart::term_size;
use crate::map::{fetch_daily, fetch_prices, today, Board, NAVER, PRICE_SECS, RANK, RETRY};
use crate::sml_book;

const SUB_ID: &str = "sc-1";
/// EPS·BPS를 다시 받는 간격. 실적이 나올 때만 바뀐다
const PER_SHARE: Duration = Duration::from_secs(3600);
/// 조회가 실패했거나 순위에 새 종목이 들어왔을 때 다시 받기까지
const PER_SHARE_RETRY: Duration = Duration::from_secs(60);

/// 보여 줄 종목들: 시가총액 순위, 또는 관심종목 파일(볼 때마다 다시 읽음)
async fn fetch_stocks(http: &reqwest::Client, m: Market, top: usize, watch: bool) -> Result<Vec<marketcap::Stock>> {
    if !watch {
        return marketcap::fetch(http, m, top).await;
    }
    let mut codes: Vec<String> = load_market(m)?.into_iter().filter(|c| is_kr(c) == (m == Market::Kr)).collect();
    codes.truncate(MAX_TOP);
    let hint = if m == Market::Kr { "watch kr" } else { "watch us" };
    if codes.is_empty() {
        bail!("관심종목이 없습니다. toss-ticker {hint} add <종목>으로 넣으세요");
    }
    marketcap::by_codes(http, m, &codes).await
}

fn items(b: &Board, per_share: &HashMap<String, PerShare>) -> Vec<Item> {
    let item = |t: tossinvest_tui::market_map::Tile| Item {
        per_share: per_share.get(&t.code).copied(),
        code: t.code,
        name: t.name,
        price: t.price,
        pct: t.pct,
    };
    b.tiles().into_iter().map(item).collect()
}

/// 고른 종목의 지난 결산. 한 번 받은 것은 다시 받지 않고, 실패하면 이유를 남긴다
type Past = HashMap<String, std::result::Result<Vec<PastValue>, String>>;

fn picked<'a>(past: &'a Past, index: usize, code: &str) -> Picked<'a> {
    let (past, note) = match past.get(code) {
        None => (&[][..], "지난 결산을 불러오는 중..."),
        Some(Ok(v)) if v.is_empty() => (&[][..], "지난 결산 자료가 없습니다"),
        Some(Ok(v)) => (v.as_slice(), ""),
        Some(Err(e)) => (&[][..], e.as_str()),
    };
    Picked { index, past, note }
}

pub async fn run(o: Opts, auth: Option<TokenCache>) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let tty = std::io::stdout().is_terminal();
    let color = tty && std::env::var_os("NO_COLOR").is_none();
    let (dim, bold, rst) = if color { ("\x1b[2m", "\x1b[1m", "\x1b[0m") } else { ("", "", "") };
    let mut b = Board::default();
    b.set_stocks(fetch_stocks(&http, o.market, o.top, o.watch).await?, Instant::now());
    let mut per_share = bookvalue::fetch(&http, &b.codes()).await?;
    let head = |b: &Board, more: &str| {
        format!("{bold}{}{rst}  {dim}{}{more}{rst}\n", title(&o, b.codes().len()), b.status(&today()))
    };

    if o.once || !tty {
        if let Some(mut auth) = auth {
            let _ = auth.get().await; // 먼저 받아 두면 두 조회가 토큰을 따로 발급하지 않는다
            let other = (http.clone(), auth.fork());
            let ((_, prices), (_, daily)) =
                tokio::join!(fetch_prices((http, auth), b.codes()), fetch_daily(other, b.codes()));
            b.set_prices(prices);
            b.daily.extend(daily.into_iter().map(|(c, d)| (c, (d, Instant::now()))));
        }
        let (cols, rows) = term_size();
        let size = (cols.saturating_sub(1), rows.saturating_sub(2).max(24));
        print!("{}{}", head(&b, ""), render(&items(&b, &per_share), o.market, 0, None, size, color));
        return Ok(());
    }

    let has_key = auth.is_some();
    // 키가 없으면 토스 조회를 시작하지 않으므로 빈 자격증명은 쓰이지 않는다
    let mut auth = auth.unwrap_or_else(|| TokenCache::new(String::new(), String::new()));
    if has_key {
        let _ = auth.get().await;
    }
    let mut price_bg = Background::new((http.clone(), auth.fork()));
    let mut daily_bg = Background::new((http.clone(), auth.fork()));
    let mut naver_bg = Background::new(http.clone());
    let mut share_bg = Background::new(http.clone());
    let mut past_bg: Background<_, (String, Result<Vec<PastValue>>)> = Background::new(http.clone());
    let start = Instant::now();
    let (mut price_at, mut daily_at, mut naver_at) = (start, start, start + NAVER);
    let (mut share_at, mut share_tried) = (start + PER_SHARE, start);
    let mut share_note = String::new();
    // 받았는데도 EPS·BPS가 없던 종목 (달러 재무제표가 아닌 회사 등). 1분마다 다시 묻지 않는다
    let mut none: HashSet<String> = b.codes().into_iter().filter(|c| !per_share.contains_key(c)).collect();
    let mut past = Past::new();

    // 순위가 바뀌어도 고른 종목이 그대로이게 번호가 아니라 코드로 기억한다
    let mut sel: Option<String> = None;
    let (mut books, mut snap_rx) = sml_book::Books::new();
    let mut live: Option<Live> = None;
    let (_keys, mut key_rx) = match TtyKeys::start() {
        Some((k, rx)) => (Some(k), Some(rx)),
        None => (None, None),
    };

    let mut tick = interval(Duration::from_secs(PRICE_SECS)); // 첫 tick 즉시
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut frame = interval(Duration::from_millis(FRAME_MS));
    frame.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let (mut size, mut dirty) = (term_size(), true);
    let mut page = 0;
    print!("\x1b[?25l\x1b[2J"); // 커서 숨김 (종료 시 main에서 복구)

    loop {
        if let Some(l) = live.as_mut() {
            if let Some(r) = l.ensure(&mut auth).await {
                if r.is_ok() {
                    books.refresh(); // 끊긴 사이 바뀐 호가
                }
                dirty = true;
            }
        }
        if books.wants_fetch() {
            books.start_fetch(&http, &mut auth).await;
        }

        tokio::select! {
            _ = frame.tick(), if dirty => {
                dirty = false;
                let list = items(&b, &per_share);
                let index = sel.as_ref().and_then(|c| list.iter().position(|i| i.code == *c));
                let pick = index.map(|i| picked(&past, i, &list[i].code));
                let mut scr = head(&b, " · 기호 키로 종목 궤적·호가(Esc 해제) · Ctrl+C 종료");
                let left = panel::left_width(size.0).filter(|_| has_key);
                let mut notes = vec![share_note.as_str(), books.note()];
                let narrow = format!(
                    "창을 {}칸 이상으로 넓히면 고른 종목의 실시간 호가가 오른쪽에 나옵니다 (지금 {}칸)",
                    panel::MIN_COLS, size.0
                );
                if sel.is_some() && !has_key {
                    notes.push("토스 키가 있으면 고른 종목의 실시간 호가도 나옵니다");
                } else if sel.is_some() && left.is_none() {
                    notes.push(&narrow);
                }
                for n in notes.into_iter().filter(|n| !n.is_empty()) {
                    scr += &format!("{dim}{n}{rst}\n");
                }
                let rows = size.1.saturating_sub(scr.lines().count());
                let Some(left) = left else {
                    draw(&(scr + &render(&list, o.market, page, pick, (size.0.saturating_sub(1), rows), color)), size);
                    continue;
                };
                scr += &render(&list, o.market, page, pick, (left, rows), color);
                let status = match &live {
                    Some(l) if l.is_connected() && !l.upstream_down() => "연결됨",
                    Some(l) => l.status(),
                    None => "종목을 고르면 시작",
                };
                let side = panel::lines(&books.views(index.map(|i| i % PAGE)), books.depth(), status, &[], size.1, color);
                draw(&panel::join(&scr, left, &side, size.1, color), size);
            }
            Some(k) = async { key_rx.as_mut()?.recv().await }, if key_rx.is_some() => {
                let codes = b.codes();
                if k == Key::Page {
                    // 기호가 다른 종목으로 옮겨 가므로 고른 것도 푼다
                    page = (page + 1) % codes.len().div_ceil(PAGE).max(1);
                    sel = None;
                } else {
                    let now = sel.as_ref().and_then(|c| codes.iter().position(|x| x == c)).map(|i| i % PAGE);
                    sel = apply_key(now, k).and_then(|i| codes.get(page * PAGE + i).cloned());
                }
                dirty = true;
            }
            Some(s) = snap_rx.recv() => {
                books.on_snapshot(s, Some(&mut auth));
                dirty = true;
            }
            ev = async { live.as_mut().expect("아래 조건").next().await }, if live.is_some() => {
                match ev {
                    Event::Message { topic, data } => dirty |= books.on_message(&topic, &data),
                    Event::Rejected(_) => share_note = "토스가 호가 구독을 거부했습니다. 호가는 고를 때 받은 값입니다".into(),
                    Event::Idle => {}
                    _ => dirty = true,
                }
            }
            _ = tick.tick() => {
                let now = Instant::now();
                let new = term_size();
                if new != size {
                    size = new;
                    print!("\x1b[2J");
                }
                dirty = true;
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
                    let (m, n, w) = (o.market, o.top, o.watch);
                    if naver_bg.start(move |http| async move {
                        let r = fetch_stocks(&http, m, n, w).await;
                        (http, r)
                    }) {
                        naver_at = now + NAVER;
                    }
                }
                let codes = b.codes();
                let missing = codes.iter().any(|c| !per_share.contains_key(c) && !none.contains(c));
                let due = now >= share_at || (missing && now >= share_tried + PER_SHARE_RETRY);
                if due && share_bg.start(move |http| async move {
                    let r = bookvalue::fetch(&http, &codes).await;
                    (http, (codes, r))
                }) {
                    share_tried = now;
                }
            }
            r = price_bg.done() => {
                if r.is_err() {
                    price_at = Instant::now() + RETRY;
                }
                b.set_prices(r);
                dirty = true;
            }
            got = daily_bg.done() => {
                b.daily.extend(got.into_iter().map(|(c, d)| (c, (d, Instant::now()))));
                dirty = true;
            }
            r = naver_bg.done() => {
                match r {
                    Ok(v) => { b.naver_err.clear(); b.set_stocks(v, Instant::now()) }
                    Err(e) => b.naver_err = format!("네이버 조회 실패({e:#})"),
                }
                dirty = true;
            }
            (codes, r) = share_bg.done() => {
                match r {
                    Ok(v) => {
                        none = codes.into_iter().filter(|c| !v.contains_key(c)).collect();
                        per_share.extend(v);
                        share_at = Instant::now() + PER_SHARE;
                        share_note.clear();
                    }
                    Err(e) => {
                        share_at = Instant::now() + PER_SHARE_RETRY;
                        share_note = format!("EPS·순자산 조회 실패({e:#}), 이전 값으로 표시");
                    }
                }
                dirty = true;
            }
            (code, r) = past_bg.done() => {
                past.insert(code, r.map_err(|e| format!("지난 결산 조회 실패: {e:#}")));
                dirty = true;
            }
        }

        // 순위에서 빠진 종목은 선택을 푼다
        sel = sel.filter(|c| b.codes().contains(c));
        page = page.min(b.codes().len().saturating_sub(1) / PAGE);
        // 고른 종목의 궤적 자료. 실패한 종목은 해제했다가 다시 고르면 다시 받는다
        match &sel {
            Some(c) if !past.contains_key(c) => {
                let code = c.clone();
                past_bg.start(move |http| async move {
                    let r = bookvalue::fetch_past(&http, &code).await;
                    (http, (code, r))
                });
            }
            None => past.retain(|_, r| r.is_ok()),
            _ => {}
        }
        // 호가 구독은 고른 종목만. 고른 종목이 없거나 호가 칸이 없으면 연결도 닫는다
        let codes: Vec<String> =
            sel.iter().filter(|_| has_key && panel::left_width(size.0).is_some()).cloned().collect();
        let names: HashMap<String, String> =
            b.tiles().into_iter().filter(|t| codes.contains(&t.code)).map(|t| (t.code, t.name)).collect();
        if books.select(codes, &names) {
            let decl = trade_book_declaration(SUB_ID, books.codes(), books.codes());
            match &mut live {
                _ if books.codes().is_empty() => live = None,
                Some(l) => l.set_declaration(decl),
                None => live = Some(Live::new(decl)),
            }
            dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_trail_shows_loading_failure_and_values() {
        let v = PastValue { month: "2025-12".into(), roe: 10.0, pbr: 1.0 };
        let past = Past::from([("A".into(), Ok(vec![v])), ("B".into(), Err("끊김".into())), ("C".into(), Ok(vec![]))]);
        assert_eq!((picked(&past, 0, "A").past.len(), picked(&past, 0, "A").note), (1, ""));
        assert_eq!(picked(&past, 1, "B").note, "끊김");
        assert!(picked(&past, 2, "C").note.contains("없습니다") && picked(&past, 3, "D").note.contains("불러오는 중"));
    }
}
