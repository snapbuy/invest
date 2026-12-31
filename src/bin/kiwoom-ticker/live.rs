//! 실시간 호가 화면: 국내·미국 연결, REST 갱신, 키 입력을 한 화면으로 모은다

use std::io::Write;
use std::time::Duration;

use anyhow::Result;
use tokio::sync::mpsc;
use tossinvest_brokers::kiwoom::{
    hold_ticker_lock, unix_now, us_first, us_item, Config, Event, RealData, Realtime, TokenManager,
};
use tossinvest_tui::book_box::{draw, now_hms, term_size, BOLD, DIM, RST};
use tossinvest_tui::keys::{read_keys, recv_key, Shortcuts};

use super::args::Opts;
use super::book::{find_book, screen, snapshot_fids, us_snapshot_fids, us_sym, Book};
use super::fetch::{fetch_quotes, Rest};

/// 실시간이 아닌 쪽 종목을 REST로 다시 받는 간격
const POLL_EVERY: Duration = Duration::from_secs(3);
const FRAME_MS: u64 = 250; // 호가가 몰려도 화면은 초당 4번까지만
const GRP: &str = "1";

pub async fn run(opts: Opts) -> Result<()> {
    let cfg = Config::from_env()?;
    // 실행 중임을 알림: toss-ticker sml kr의 지수 상자가 같은 키로 접속해 이 연결을 끊지 않도록
    hold_ticker_lock();
    // 토큰을 먼저 받아 키 문제를 화면 전에 바로 알린다 (KIWOOM_MOCK이 없으면 키에 맞는 서버를 찾음)
    let tokens = TokenManager::start(cfg).await?;
    let cfg = tokens.config().clone();
    let server = if cfg.mock { "모의투자" } else { "실전" };

    let mut books: Vec<Book> = opts.codes.iter().map(|c| Book::new(c)).collect();
    let kr: Vec<String> = books.iter().filter(|b| !b.is_us()).map(|b| b.code.clone()).collect();
    let has_us = books.iter().any(Book::is_us);

    // 국내(0B·0D)와 미국(FE·FT)은 웹소켓 주소가 달라 연결을 따로 둔다. 미국은 거래소를 찾은 뒤 등록
    // 둘 다 볼 때는 서로 끊으므로 한쪽(`use_us`)만 접속하고 다른 쪽은 쉬게 둔 채 REST로 갱신한다
    let both = has_us && !kr.is_empty();
    let mut use_us = if both { us_first(unix_now()) } else { has_us };
    // m으로 직접 고름: 시각에 따라 바꾸지 않는다
    let mut picked = false;
    // 쓰지 않는 쪽은 연결하지 않는다 (빈 수신기는 송신기를 쥐고 있어 닫히지 않음)
    let spawn = |on: bool, live: bool, url: &str| {
        if on {
            let start = if live { Realtime::spawn } else { Realtime::spawn_paused };
            let (rt, rx) = start(tokens.clone(), url);
            (Some(rt), rx, None)
        } else {
            let (tx, rx) = mpsc::unbounded_channel::<Event>();
            (None, rx, Some(tx))
        }
    };
    let (kr_rt, mut kr_rx, _kr_idle) = spawn(!kr.is_empty(), !use_us, cfg.ws_url());
    let (us_rt, mut us_rx, _us_idle) = spawn(has_us, use_us, cfg.us_ws_url());
    if let Some(rt) = &kr_rt {
        rt.register(GRP, &kr, &["0B", "0D"]);
    }

    let (rest_tx, mut rest_rx) = mpsc::unbounded_channel();
    let initial = opts.codes.iter().map(|c| (c.clone(), c.clone())).collect();
    let mut fetching = tokio::spawn(fetch_quotes(tokens.clone(), initial, rest_tx.clone()));
    let mut poll_at = tokio::time::Instant::now();

    print!("\x1b[?1049h\x1b[?25l\x1b[2J");
    let polled = || format!("{}초마다 조회", POLL_EVERY.as_secs());
    let mut kr_conn = match (kr.is_empty(), use_us) {
        (true, _) => String::new(),
        (_, true) => polled(),
        _ => "접속 중".to_string(),
    };
    let mut us_conn = match (has_us, use_us) {
        (false, _) => String::new(),
        (_, false) => polled(),
        _ => "거래소 찾는 중".to_string(),
    };
    let mut notice = String::new();
    let mut dirty = true;
    // 같은 키로 다른 프로그램이 접속해 멈춘 연결 (Enter로 다시 접속)
    let (mut kr_paused, mut us_paused) = (false, false);
    let mut shortcuts = Shortcuts::default();
    let (_raw, mut key_rx) = match read_keys() {
        Some((g, rx)) => (Some(g), Some(rx)),
        None => (None, None),
    };
    let mut size = term_size();
    let mut frame = tokio::time::interval(Duration::from_millis(FRAME_MS));
    let mut size_check = tokio::time::interval(Duration::from_secs(1));

    let on_real = |books: &mut Vec<Book>, r: RealData| -> bool {
        let Some(i) = find_book(books, &r.item) else { return false };
        let b = &mut books[i];
        match r.kind.as_str() {
            "0D" | "FT" => {
                b.apply_book(&r.values);
                b.got_book = true;
            }
            "0B" | "FE" => {
                b.apply_trade(&r.values);
                b.got_trade = true;
            }
            _ => return false,
        }
        true
    };

    let result = loop {
        let mut switch = false;
        tokio::select! {
            // 쉬는 쪽에서 늦게 온 이벤트는 버린다
            ev = kr_rx.recv() => match ev {
                Some(_) if both && use_us => {}
                Some(Event::Connected) => { kr_conn = "연결됨".into(); dirty = true; }
                Some(Event::Disconnected(r)) => { kr_conn = format!("끊김, 다시 접속 중 ({r})"); dirty = true; }
                Some(Event::Notice(n)) => { notice = n; dirty = true; }
                Some(Event::Replaced(r)) => { kr_conn = format!("멈춤: {r} · Enter로 다시 접속"); kr_paused = true; dirty = true; }
                Some(Event::Real(r)) => dirty |= on_real(&mut books, r),
                None => break Ok(()),
            },
            ev = us_rx.recv() => match ev {
                Some(_) if both && !use_us => {}
                Some(Event::Connected) => { us_conn = "연결됨".into(); dirty = true; }
                Some(Event::Disconnected(r)) => { us_conn = format!("끊김, 다시 접속 중 ({r})"); dirty = true; }
                Some(Event::Notice(n)) => { notice = format!("미국: {n}"); dirty = true; }
                Some(Event::Replaced(r)) => { us_conn = format!("멈춤: {r} · Enter로 다시 접속"); us_paused = true; dirty = true; }
                Some(Event::Real(r)) => dirty |= on_real(&mut books, r),
                None => break Ok(()),
            },
            Some(m) = rest_rx.recv() => {
                match m {
                    Rest::Info(code, v) => if let Some(i) = books.iter().position(|b| b.code == code) { books[i].apply_info(&v) },
                    Rest::Snapshot(code, v) => if let Some(i) = books.iter().position(|b| b.code == code) {
                        if !books[i].got_book { books[i].apply_book(&snapshot_fids(&v)) }
                    },
                    Rest::Us(code, exch, v) => if let Some(i) = books.iter().position(|b| b.code == code) {
                        let b = &mut books[i];
                        let new_exch = b.us_exch.as_ref() != Some(&exch);
                        b.us_exch = Some(exch.clone());
                        b.apply_info(&v);
                        if !b.got_book { b.apply_book(&us_snapshot_fids(&v)) }
                        if let (Some(rt), Some(sym), true) = (&us_rt, us_sym(b), new_exch) {
                            rt.register(GRP, &[us_item(&exch, sym)], &["FE", "FT"]);
                        }
                        if us_conn.starts_with("거래소") { us_conn = "접속 중".into(); }
                    },
                    Rest::Error(e) => {
                        // 되풀이 조회의 같은 오류를 쌓지 않는다
                        if notice.is_empty() || notice.len() > 300 { notice = e } else if !notice.contains(&e) { notice = format!("{notice} | {e}") }
                    }
                }
                dirty = true;
            }
            k = recv_key(&mut key_rx) => {
                match k {
                    None => key_rx = None,
                    Some(b) if both && shortcuts.push(b).iter().any(|k| matches!(k, b'm' | b'M')) => { picked = true; switch = true; }
                    _ => {}
                }
                if matches!(k, Some(b'\r' | b'\n')) {
                    for (paused, rt, conn) in [(&mut kr_paused, &kr_rt, &mut kr_conn), (&mut us_paused, &us_rt, &mut us_conn)] {
                        if std::mem::take(paused) {
                            if let Some(rt) = rt { rt.reconnect(); }
                            *conn = "다시 접속 중".into();
                        }
                    }
                }
                dirty = true;
            }
            // 실시간이 아닌 쪽 종목 갱신. 앞 조회가 아직 안 끝났으면 다음 차례에
            _ = tokio::time::sleep_until(poll_at), if both => {
                if fetching.is_finished() {
                    let codes = books.iter().filter(|b| b.is_us() != use_us).map(|b| (b.code.clone(), b.query())).collect();
                    fetching = tokio::spawn(fetch_quotes(tokens.clone(), codes, rest_tx.clone()));
                }
                poll_at = tokio::time::Instant::now() + POLL_EVERY;
            }
            _ = size_check.tick() => {
                let s = term_size();
                if s != size { size = s; print!("\x1b[2J"); dirty = true; }
                // 밀려나 멈춘 동안에는 상대를 끊지 않도록 바꾸지 않는다
                switch = both && !picked && !kr_paused && !us_paused && us_first(unix_now()) != use_us;
            }
            _ = frame.tick() => if dirty {
                dirty = false;
                let conn = match (kr_conn.is_empty(), us_conn.is_empty()) {
                    (false, true) => kr_conn.clone(),
                    (true, false) => format!("미국 {us_conn}"),
                    _ => format!("국내 {kr_conn} · 미국 {us_conn} · m {} 실시간으로", if use_us { "국내" } else { "미국" }),
                };
                let mut status = format!("{BOLD}키움 실시간 호가{RST} {DIM}({server}) · {conn} · {} · Ctrl-C 종료{RST}", now_hms());
                if !notice.is_empty() { status.push_str(&format!("  {DIM}{notice}{RST}")); }
                draw(&screen(&books, opts.depth, &status, size.0), size);
            },
            _ = tokio::signal::ctrl_c() => break Ok(()),
        }
        if switch {
            use_us = !use_us;
            (kr_paused, us_paused) = (false, false);
            let (on, off) = if use_us { (&us_rt, &kr_rt) } else { (&kr_rt, &us_rt) };
            if let (Some(on), Some(off)) = (on, off) {
                off.pause();
                on.reconnect();
            }
            books.iter_mut().filter(|b| b.is_us() != use_us).for_each(Book::stop_live);
            (kr_conn, us_conn) = if use_us { (polled(), "접속 중".into()) } else { ("접속 중".into(), polled()) };
            dirty = true;
        }
    };

    print!("\x1b[?25h\x1b[?1049l");
    let _ = std::io::stdout().flush();
    for rt in kr_rt.iter().chain(us_rt.iter()) {
        rt.shutdown();
    }
    if let Err(e) = tokens.revoke().await {
        eprintln!("토큰 폐기 실패: {e:#}");
    }
    result
}
