//! `toss-ticker mon <종목> -tick`: 실시간 체결마다 앞으로 몇 분의 가격 경로를 다시 시뮬레이션한다
//!
//! 최근 1분봉을 REST로 받아 시작하고, 웹소켓 체결을 그 분의 봉에 반영한 뒤 현재가부터 다시 계산한다.
//! 60초마다 최근 1분봉을 REST로 다시 받아 놓친 체결을 메운다.

use std::{
    io::{IsTerminal, Write},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, Result};
use serde_json::Value;
use tokio::time::{interval, MissedTickBehavior};
use tossinvest_analytics::montecarlo::intraday::{Minutes, Params};
use tossinvest_analytics::prob::{default_fee, multiple};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::candles::{fetch_minutes, PAGE};
use tossinvest_brokers::live::{Background, Event, Live};
use tossinvest_brokers::ws::trade_declaration;
use tossinvest_core::date::{market_hms, unix};
use tossinvest_core::symbol::{fmt_price, is_kr};
use tossinvest_core::value::num;
use tossinvest_tui::montecarlo::{render_minutes, Opts, View};
use tossinvest_tui::text::fit_screen;

use crate::chart::term_size;

/// 체결이 몰려도 계산과 화면은 초당 2번까지만
const FRAME_MS: u64 = 500;
const RESYNC_SECS: u64 = 60;
/// 오늘 말고 며칠치 1분봉을 쓸지
const PAST_DATES: usize = 5;
/// 하루 24시간 거래되는 종목도 6일이면 8640개
const MAX_BARS: usize = 9000;

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

struct Screen {
    title: String,
    krw: bool,
    color: bool,
    fee: f64,
    minutes: usize,
    o: Opts,
}

impl Screen {
    fn text(&self, bars: &Minutes, size: (usize, usize)) -> String {
        let params = Params {
            minutes: self.minutes,
            paths: self.o.paths,
            target: self.o.target.map(|t| multiple(t, self.fee)),
            stop: self.o.stop.map(|s| multiple(-s, self.fee)),
            seed: self.o.seed,
        };
        let Some(f) = bars.simulate(now_unix(), &params) else {
            return format!(
                "{}\n최근 1분봉이 모자라 시뮬레이션할 수 없습니다 (거래가 드물거나 상장 직후)\n",
                self.title
            );
        };
        // 그림 아래 표·요약과 상태 줄까지 한 화면에 들어오게
        let height = size.1.saturating_sub(29).clamp(6, 16);
        let view = View { width: size.0, height, krw: self.krw, color: self.color, fee: self.fee };
        render_minutes(&self.title, &bars.recent(self.minutes), &f, self.minutes, &self.o, &view)
    }
}

pub async fn run(o: Opts, mut auth: TokenCache) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let tty = std::io::stdout().is_terminal();
    let color = tty && std::env::var_os("NO_COLOR").is_none();
    let sym = o.symbols[0].clone();
    let krw = is_kr(&sym);
    if tty && !o.once {
        eprintln!("최근 {PAST_DATES}거래일의 1분봉을 받는 중…");
    }
    let _ = auth.get().await;
    let mut auth_names = auth.fork();
    let (names, cs) = tokio::join!(
        tossinvest_brokers::toss::fetch_names(&http, &mut auth_names, &o.symbols),
        fetch_minutes(&http, &mut auth, &sym, PAST_DATES, MAX_BARS),
    );
    let mut bars = Minutes::new(krw);
    bars.insert(&cs.map_err(|e| anyhow!("{sym} 1분봉 조회 실패: {e}"))?);
    let scr = Screen {
        title: format!("{}{sym}", names.get(&sym).map(|n| format!("{n} ")).unwrap_or_default()),
        krw,
        color,
        fee: o.fee.unwrap_or(default_fee(krw)),
        minutes: o.tick.unwrap_or(60),
        o,
    };
    let mut size = term_size();
    if scr.o.once || !tty {
        print!("{}", scr.text(&bars, size));
        return Ok(());
    }

    let (d, r) = if color { ("\x1b[2m", "\x1b[0m") } else { ("", "") };
    let mut rest = Background::new(auth);
    let mut live = Live::new(trade_declaration("mon-1", std::slice::from_ref(&sym)))
        .waiting_text("실시간 연결됨 · 체결 대기 중 (장 시간이 아니면 체결이 오지 않음)")
        .fallback(format!(" ({RESYNC_SECS}초마다 REST로 갱신)"));
    let mut rest_status = String::new();
    // 반영한 체결 수와 마지막 체결
    let mut trades = 0usize;
    let mut last: Option<(f64, i64)> = None;
    let mut dirty = true;
    let mut frame = interval(Duration::from_millis(FRAME_MS));
    frame.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut resync = interval(Duration::from_secs(RESYNC_SECS));
    resync.tick().await;
    let mut second = interval(Duration::from_secs(1));
    let mut minute = now_unix() / 60;
    print!("\x1b[?25l\x1b[2J"); // 커서 숨김 (종료 시 main에서 복구)

    loop {
        // REST 재동기화가 토큰 캐시를 빌려 간 동안에는 재연결을 미룬다 (조회가 끝나면 곧바로)
        if let Some(auth) = rest.state() {
            if live.ensure(auth).await.is_some() {
                dirty = true;
            }
        }
        tokio::select! {
            _ = frame.tick(), if dirty => {
                let mut s = scr.text(&bars, size);
                let got = last.map_or(String::new(), |(p, t)| {
                    format!(" · 체결 {trades}건 반영, 마지막 {} ({})", fmt_price(p, krw), market_hms(krw, t))
                });
                s += &format!("\n{d}{}{got} · Ctrl-C 종료{r}", live.status());
                if !rest_status.is_empty() {
                    s += &format!("\n{d}{rest_status}{r}");
                }
                let mut out = std::io::stdout().lock();
                let _ = write!(out, "\x1b[?2026h\x1b[H{}\x1b[J\x1b[?2026l", fit_screen(&s, size.0, size.1));
                let _ = out.flush();
                dirty = false;
            }
            _ = second.tick() => {
                let new = term_size();
                if new != size {
                    size = new;
                    print!("\x1b[2J");
                    dirty = true;
                }
                // 체결이 없어도 분이 바뀌면 남은 시간과 시간대가 달라진다
                let now = now_unix() / 60;
                if now != minute {
                    minute = now;
                    dirty = true;
                }
            }
            _ = resync.tick() => {
                let (http, sym) = (http.clone(), sym.clone());
                rest.start(move |mut auth| async move {
                    let r = fetch_minutes(&http, &mut auth, &sym, PAST_DATES, PAGE).await;
                    (auth, r)
                });
            }
            fresh = rest.done() => {
                rest_status.clear();
                match fresh {
                    Ok(cs) => bars.insert(&cs),
                    Err(e) => rest_status = format!("REST 갱신 실패: {e:#}"),
                }
                dirty = true;
            }
            ev = live.next() => match ev {
                Event::Message { topic, data } if topic.starts_with("trade:") => {
                    let at = data["timestamp"].as_str().and_then(unix);
                    if let (Some(p), Some(t)) = (num(&data["price"]), at) {
                        if bars.trade(p, t) {
                            trades += 1;
                            last = Some((p, t));
                            dirty = true;
                        }
                    }
                }
                Event::Rejected(rej) => {
                    rest_status =
                        format!("실시간 구독 거부: {} — REST {RESYNC_SECS}초 갱신만 동작", Value::Array(rej));
                    dirty = true;
                }
                Event::Idle => {}
                _ => dirty = true,
            },
        }
    }
}
