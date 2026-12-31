//! `hantu-ticker fu`·`op` 실행: 코스피200 선물·옵션 호가를 한 번 조회한 뒤 웹소켓으로 이어 받는다.
//! 옵션과 그리기는 `tossinvest-tui`의 `futopt`, 조회와 실시간은 `tossinvest-brokers`의 `kis`

use std::io::IsTerminal;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use tokio::time::{interval, MissedTickBehavior};
use tossinvest_brokers::kis::futopt::fetch_contracts;
use tossinvest_brokers::kis::live::{Event, Live};
use tossinvest_brokers::kis::Kis;
use tossinvest_core::futopt::{find_month, find_strike, months, nearest, strikes, trade_day, Contract, Kind, Session};
use tossinvest_tui::book_box::{self, now_hms, BOLD, DIM, RST};
use tossinvest_tui::futopt::{month_name, screen, Opts, View};

/// 장이 바뀐 뒤 종목을 다시 고르지 못했을 때 다시 시도하는 간격
const RETRY: Duration = Duration::from_secs(10);
/// 호가가 자주 바뀌어도 화면은 이 간격으로만 다시 그린다
const FRAME: Duration = Duration::from_millis(200);

/// 터미널이 아니거나 `--once`면 한 번만 출력한다
pub fn is_live(o: &Opts) -> bool {
    !o.once && std::io::stdout().is_terminal()
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub async fn run(o: Opts, keys: (String, String)) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let mut kis = Kis::new(http.clone(), keys);
    kis.login().await?;
    let live = is_live(&o);
    let mut started = false;
    loop {
        // 장이 바뀔 때마다 처음부터: 만기가 지난 월물과 새로 상장된 행사가를 반영한다
        let session = o.session.unwrap_or_else(|| Session::at(now()));
        let picked = async { choose(&mut kis, &fetch_contracts(&http).await?, &o, session).await }.await;
        let contracts = match picked {
            Ok(v) => v,
            // 켜 둔 화면은 장이 바뀌는 순간 네트워크가 끊겨 있어도 끝내지 않는다
            Err(e) if started => {
                let text = format!(
                    "{}\n\n종목을 고르지 못해 {}초 뒤 다시 시도합니다: {e:#}\n",
                    header(&o, session, Some("")),
                    RETRY.as_secs()
                );
                book_box::draw(&text, book_box::term_size());
                tokio::time::sleep(RETRY).await;
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut views: Vec<View> =
            contracts.into_iter().map(|contract| View { contract, ..Default::default() }).collect();
        refresh(&mut kis, &mut views, session).await;
        if !live {
            if let Some(e) =
                views.iter().find_map(|v| v.error.as_ref()).filter(|_| views.iter().all(|v| v.error.is_some()))
            {
                bail!("{e}");
            }
            let text = screen(&views, &header(&o, session, None), book_box::term_size().0);
            let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
            print!("{}", if color { text } else { super::plain(&text) });
            return Ok(());
        }
        if !std::mem::replace(&mut started, true) {
            print!("\x1b[2J\x1b[?25l");
        }
        watch(&o, &kis, &mut views, session).await;
    }
}

/// 볼 장이 바뀔 때까지 실시간으로 그린다
async fn watch(o: &Opts, kis: &Kis, views: &mut [View], session: Session) {
    let contracts: Vec<Contract> = views.iter().map(|v| v.contract.clone()).collect();
    let mut feed = Live::start(kis, &contracts, session);
    let (mut status, mut notice) = ("실시간 연결 중".to_string(), String::new());
    let mut tick = interval(FRAME);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if o.session.is_none() && Session::at(now()) != session {
                    return;
                }
                let size = book_box::term_size();
                let line = if notice.is_empty() { status.clone() } else { format!("{status} · {notice}") };
                book_box::draw(&screen(views, &header(o, session, Some(&line)), size.0), size);
            }
            e = feed.next() => match e {
                None => return,
                Some(Event::Connected) => {
                    status = "실시간 연결됨".into();
                    notice.clear();
                }
                Some(Event::Down(why, wait)) => {
                    notice.clear();
                    status = format!("실시간 끊김, 조회로 갱신 중 ({}초 뒤 다시 연결): {why}", wait.as_secs());
                }
                Some(Event::Notice(m)) => notice = m,
                Some(Event::Polling(n)) => notice = format!("한투 실시간 한도를 넘은 {n}건은 2초마다 조회"),
                Some(Event::Failed(code, why)) => {
                    if let Some(v) = views.iter_mut().find(|v| v.contract.code == code) {
                        v.error = Some(why);
                    }
                }
                Some(Event::Book(code, b)) => {
                    if let Some(v) = views.iter_mut().find(|v| v.contract.code == code) {
                        v.book = b;
                        v.error = None;
                    }
                }
                Some(Event::Trade(code, q)) => {
                    if let Some(v) = views.iter_mut().find(|v| v.contract.code == code) {
                        v.trade(q);
                    }
                }
            },
        }
    }
}

fn header(o: &Opts, session: Session, live: Option<&str>) -> String {
    let what = if o.option { "옵션" } else { "선물" };
    let open = if session.is_open(now()) { session.hours() } else { "장 마감, 마지막 값" };
    let live = live.map_or(String::new(), |s| format!(" · Ctrl-C 종료 · {s}")).trim_end_matches(" · ").to_string();
    format!("{BOLD}코스피200 {what} 호가 [{}]{RST} {DIM}{open} · {}{live}{RST}", session.name(), now_hms())
}

/// 조회에 실패한 종목은 앞서 받은 값을 그대로 두고 이유만 적는다
async fn refresh(kis: &mut Kis, views: &mut [View], session: Session) {
    for v in views {
        let got = async {
            v.book = kis.fo_book(&v.contract, session).await?;
            v.quote = kis.fo_quote(&v.contract, session).await?;
            anyhow::Ok(())
        }
        .await;
        v.error = got.err().map(|e| format!("{e:#}"));
    }
}

/// 적은 월물과 행사가 → 종목
async fn choose(kis: &mut Kis, all: &[Contract], o: &Opts, session: Session) -> Result<Vec<Contract>> {
    let day = trade_day(now());
    let picked = pick_months(all, o, day)?;
    if !o.option {
        let of = |m: &String| all.iter().find(|c| c.kind == Kind::Future && c.month == *m).cloned();
        return Ok(picked.iter().filter_map(of).collect());
    }
    let month = &picked[0];
    let list = strikes(all, month);
    let wanted = if o.strikes.is_empty() {
        let atm = match front_price(kis, all, day, session).await {
            Some(p) => nearest(&list, p),
            None => all.iter().find(|c| c.kind == Kind::Call && c.month == *month && c.atm).map(|c| c.strike),
        };
        vec![atm.context("선물 현재가를 받지 못해 행사가를 고를 수 없습니다. hantu-ticker op 800처럼 적어 주세요")?]
    } else {
        pick_strikes(&list, &o.strikes, month)?
    };
    let of = |s: &f64, k: Kind| all.iter().find(|c| c.kind == k && c.month == *month && c.strike == *s).cloned();
    Ok(wanted.iter().flat_map(|s| [of(s, Kind::Call), of(s, Kind::Put)]).flatten().collect())
}

fn pick_months(all: &[Contract], o: &Opts, day: i64) -> Result<Vec<String>> {
    let list = months(all, o.option, day);
    let first = list.first().context("종목 목록에 만기가 남은 월물이 없습니다")?;
    if o.months.is_empty() {
        return Ok(vec![first.clone()]);
    }
    let mut out: Vec<String> = Vec::new();
    for w in &o.months {
        let Some(m) = find_month(&list, *w) else {
            let names: Vec<_> = list.iter().map(|m| month_name(m)).collect();
            bail!("상장되지 않은 월물입니다. 볼 수 있는 월물: {}", names.join(", "));
        };
        if !out.contains(m) {
            out.push(m.clone());
        }
    }
    Ok(out)
}

fn pick_strikes(list: &[f64], want: &[f64], month: &str) -> Result<Vec<f64>> {
    let mut out = Vec::new();
    for w in want {
        let Some(s) = find_strike(list, *w) else {
            let i = list.partition_point(|s| s < w);
            let near: Vec<_> =
                list[i.saturating_sub(2)..(i + 2).min(list.len())].iter().map(|s| format!("{s:.1}")).collect();
            bail!("{} 옵션에 행사가 {w}가 없습니다. 가까운 행사가: {}", month_name(month), near.join(", "));
        };
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

/// 만기가 가장 가까운 선물의 현재가. 그 장의 값이 없으면 다른 장의 값
async fn front_price(kis: &mut Kis, all: &[Contract], day: i64, session: Session) -> Option<f64> {
    let month = months(all, false, day).into_iter().next()?;
    let front = all.iter().find(|c| c.kind == Kind::Future && c.month == month)?;
    let other = if session == Session::Day { Session::Night } else { Session::Day };
    for s in [session, other] {
        if let Some(p) = kis.fo_quote(front, s).await.ok().and_then(|q| q.price) {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tossinvest_core::futopt::MonthWord;

    #[test]
    fn months_default_to_the_front_and_report_what_is_listed() {
        let c = |m: &str| Contract { month: m.into(), ..Default::default() };
        let all = [c("202706"), c("202703")];
        let go = |w: &[MonthWord]| pick_months(&all, &Opts { months: w.to_vec(), ..Default::default() }, 0);
        assert_eq!(go(&[]).unwrap(), ["202703"]);
        assert_eq!(go(&[MonthWord::Next(6), MonthWord::Exact(2027, 6)]).unwrap(), ["202706"], "같은 월물은 한 번만");
        let e = go(&[MonthWord::Next(5)]).unwrap_err().to_string();
        assert!(e.contains("2027-03, 2027-06"), "{e}");
    }

    #[test]
    fn unknown_strikes_suggest_neighbours() {
        let list = [795.0, 797.5, 800.0, 802.5];
        assert_eq!(pick_strikes(&list, &[797.0, 797.5, 800.0], "202701").unwrap(), [797.5, 800.0]);
        let e = pick_strikes(&list, &[798.0], "202701").unwrap_err().to_string();
        assert!(e.contains("795.0, 797.5, 800.0, 802.5"), "{e}");
        assert!(pick_strikes(&list, &[2000.0], "202701").is_err());
    }
}
