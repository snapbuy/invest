//! `hantu-ticker bond [종목...] yc` 실행: 국고채 지표금리는 네이버에서, 적은 종목의 수익률은 한국투자증권에서
//! 받아 곡선을 몇 초마다 다시 그린다. 그리기는 `tossinvest-tui`의 `yield_curve`

use std::io::IsTerminal;
use std::time::Duration;

use anyhow::Result;
use tokio::sync::{mpsc, watch};
use tokio::time::interval;
use tossinvest_brokers::kis::{fetch_bonds, load_keys, Kis};
use tossinvest_brokers::public::bond::fetch_treasury_yields;
use tossinvest_core::bond::{index_treasuries, treasury_yield, years_between, BondLevel, TreasuryYield};
use tossinvest_core::date::kst_ymd;
use tossinvest_tui::bond::{screen, Opts, View};
use tossinvest_tui::book_box::{self, BOLD, DIM, RST};
use tossinvest_tui::sml::{apply_key, render::marker, TtyKeys};
use tossinvest_tui::yield_curve::{render, Mark, Source};

/// 공개 사이트인 네이버에는 이보다 자주 묻지 않는다
const CURVE_EVERY: Duration = Duration::from_secs(10);

/// 종목을 적지 않으면 한국투자증권 키가 없어도 된다
pub async fn run(o: Opts) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let mut marks: Vec<Mark> = Vec::new();
    let mut kis = None;
    if !o.words.is_empty() {
        let keys = load_keys()?;
        let (all, today) = (fetch_bonds(&http).await?, kst_ymd(0));
        let index = index_treasuries(&all, &today);
        let tenor = |code: &str| index.iter().find(|(_, b)| b.code == code).map(|(t, _)| *t);
        marks = super::bond::choose(&all, &o.words, &today)?
            .into_iter()
            .map(|bond| Mark { index: tenor(&bond.code), bond, ..Default::default() })
            .collect();
        kis = Some(Kis::new(http.clone(), keys));
    }
    let curve = fetch_treasury_yields(&http).await?;
    if let Some(kis) = &mut kis {
        refresh(kis, &mut marks).await;
    }

    if !super::bond::is_live(&o) {
        let text = render(&curve, &marks, &kst_ymd(0), None, book_box::term_size());
        let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        print!("{}", if color { text } else { super::plain(&text) });
        return Ok(());
    }

    live(&o, http, kis, curve, marks).await
}

/// 조회 태스크가 화면에 보내는 것
enum Update {
    Curve(Result<Vec<TreasuryYield>>),
    /// 한 바퀴 돌아 새로 받은 종목들
    Marks(Vec<Mark>),
    /// 몇 번째 종목의 호가
    Book(usize, Box<View>),
}

/// 곡선과, 번호 키로 연 종목 하나의 호가를 번갈아 보여 주는 실시간 화면.
/// 조회는 따로 도는 태스크가 맡아 답을 기다리는 동안에도 키가 바로 듣는다
async fn live(
    o: &Opts,
    http: reqwest::Client,
    kis: Option<Kis>,
    mut curve: Vec<TreasuryYield>,
    mut marks: Vec<Mark>,
) -> Result<()> {
    let every = Duration::from_secs(o.every);
    let (tx, mut updates) = mpsc::unbounded_channel();
    let (open, opened) = watch::channel(None::<usize>);
    tokio::spawn(poll_curve(http, tx.clone()));
    if let Some(kis) = kis {
        tokio::spawn(poll_bonds(kis, marks.clone(), every, opened, tx));
    }
    // _keys가 사라질 때 터미널 설정이 돌아온다
    let (_keys, mut key_rx) = TtyKeys::start().map_or((None, None), |(k, rx)| (Some(k), Some(rx)));
    let pick = if key_rx.is_some() && !marks.is_empty() { " · 번호 키로 호가" } else { "" };

    let mut redraw = interval(Duration::from_secs(1)); // 창 크기가 바뀌었을 때
    print!("\x1b[2J\x1b[?25l");
    let (mut checked, mut failed) = (book_box::now_hms(), false);
    let mut selected: Option<usize> = None;
    let mut book: Option<(usize, View)> = None;
    loop {
        let (size, today) = (book_box::term_size(), kst_ymd(0));
        let text = match selected {
            Some(i) => {
                let got = book.as_ref().filter(|(n, _)| *n == i).map(|(_, v)| std::slice::from_ref(v));
                let state = if got.is_some() { format!("{checked} 확인") } else { "불러오는 중".into() };
                let head = format!(
                    "{BOLD}{} {} 호가{RST} {DIM}· {state} · Esc 곡선으로 · 다른 번호로 바꾸기 · Ctrl-C 종료{RST}",
                    marker(i),
                    marks[i].bond.name
                );
                screen(got.unwrap_or_default(), &head, &today, size.0)
            }
            None => {
                let note = if failed { " · 곡선 갱신 실패, 앞서 받은 값" } else { "" };
                let status = format!("{checked} 확인{note}{pick} · Ctrl-C 종료");
                render(&curve, &marks, &today, Some(&status), size)
            }
        };
        book_box::draw(&text, size);
        tokio::select! {
            _ = redraw.tick() => {}
            Some(k) = async { key_rx.as_mut()?.recv().await }, if key_rx.is_some() => {
                let next = apply_key(selected, k);
                if next != selected && next.is_none_or(|i| i < marks.len()) {
                    (selected, book) = (next, None);
                    let _ = open.send(next);
                }
            }
            Some(u) = updates.recv() => {
                // 종목이 있으면 확인 시각은 한국투자증권에서 받은 때다
                if marks.is_empty() || !matches!(u, Update::Curve(_)) {
                    checked = book_box::now_hms();
                }
                match u {
                    Update::Curve(Ok(c)) => (curve, failed) = (c, false),
                    Update::Curve(Err(_)) => failed = true,
                    Update::Marks(m) => marks = m,
                    Update::Book(i, v) => book = Some((i, *v)),
                }
            }
        }
    }
}

async fn poll_curve(http: reqwest::Client, tx: mpsc::UnboundedSender<Update>) {
    loop {
        tokio::time::sleep(CURVE_EVERY).await;
        if tx.send(Update::Curve(fetch_treasury_yields(&http).await)).is_err() {
            return;
        }
    }
}

/// 호가를 열어 둔 동안에는 그 종목만, 아니면 표시한 종목 모두의 수익률을 `every`마다 받는다.
/// 한국투자증권 요청을 중간에 버리면 새로 발급한 토큰을 잃을 수 있어, 종목 하나를 다 받은 뒤에 바뀐 번호를 본다
async fn poll_bonds(
    mut kis: Kis,
    mut marks: Vec<Mark>,
    every: Duration,
    mut opened: watch::Receiver<Option<usize>>,
    tx: mpsc::UnboundedSender<Update>,
) {
    let mut view: Option<(usize, View)> = None;
    loop {
        // 첫 값은 화면을 띄우기 전에 받았으므로 기다리고 시작한다
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            r = opened.changed() => if r.is_err() { return },
        }
        let target = *opened.borrow_and_update();
        let update = if let Some(i) = target {
            // 갱신에 실패하면 앞서 받은 호가가 남도록 같은 종목이면 이어서 쓴다
            let mut v = match view.take() {
                Some((n, v)) if n == i => v,
                _ => View { bond: marks[i].bond.clone(), ..Default::default() },
            };
            super::bond::refresh(&mut kis, std::slice::from_mut(&mut v), true).await;
            let sent = v.clone();
            view = Some((i, v));
            Update::Book(i, Box::new(sent))
        } else {
            for m in &mut marks {
                refresh(&mut kis, std::slice::from_mut(m)).await;
                if opened.has_changed().unwrap_or(true) {
                    break;
                }
            }
            Update::Marks(marks.clone())
        };
        if tx.send(update).is_err() {
            return;
        }
    }
}

/// 조회에 실패한 종목은 앞서 받은 값을 그대로 두고 이유만 적는다
async fn refresh(kis: &mut Kis, marks: &mut [Mark]) {
    let today = kst_ymd(0);
    for m in marks {
        m.years = years_between(&today, &m.bond.matures).filter(|_| !m.bond.matures.starts_with("9999"));
        m.error = update(kis, m, &today).await.err().map(|e| format!("{e:#}"));
    }
}

/// 수익률은 체결, 매도·매수 1호가의 가운데, 마지막 가격으로 계산한 값(국고채만) 순으로 찾는다
async fn update(kis: &mut Kis, m: &mut Mark, today: &str) -> Result<()> {
    let price = kis.price(&m.bond.code).await?;
    if m.bond.name.is_empty() {
        m.bond.name = price.name;
    }
    m.yld = match price.yld {
        Some(y) => Some((y, Source::Trade)),
        None => {
            let book = kis.book(&m.bond.code).await?;
            let best = |side: &[BondLevel]| side.first().and_then(|l| l.yld);
            let mid = best(&book.asks).zip(best(&book.bids)).map(|(a, b)| ((a + b) / 2.0, Source::Quote));
            let last = || treasury_yield(&m.bond, price.price.or(price.prev_close)?, today);
            mid.or_else(|| Some((last()?, Source::LastPrice)))
        }
    };
    Ok(())
}
