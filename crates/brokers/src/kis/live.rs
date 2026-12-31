//! 국내 선물·옵션 실시간 호가와 체결 (웹소켓)
//!
//! - 접속할 때마다 접속키를 새로 받는다. 새 키를 받으면 앞서 받은 키로는 접속할 수 없기 때문이다
//! - 등록 한도가 작아(2027-01-01에 재 보니 앱키 하나에 3건) 한도를 넘은 호가와 체결은 조회로 채운다
//! - 없는 종목코드를 등록해도 성공이라고 답하므로, 첫 자료가 올 때까지는 등록된 것도 가끔 조회한다
//! - 시세는 `0|TR|건수|값^값^…`으로, 등록 결과와 연결 확인(PINGPONG)은 JSON으로 온다

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::time::{timeout, Instant};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tossinvest_core::futopt::{Book, Contract, Kind, Level, Product, Quote, Session};

use super::futopt::{delta, signed, volatility};
use super::{hms, Kis};

/// 한국투자증권은 웹소켓을 암호화하지 않은 주소로만 안내한다
pub(crate) const URL: &str = "ws://ops.koreainvestment.com:21000/tryitout";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 거래가 없어도 PINGPONG이 오므로, 이만큼 조용하면 끊긴 것으로 본다
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_WAIT: Duration = Duration::from_secs(30);
/// 이만큼 이어졌던 연결이 끊기면 처음 간격부터 다시 잡는다
const STABLE: Duration = Duration::from_secs(60);
/// 실시간으로 받지 못하는 값을 조회하는 간격
const POLL: Duration = Duration::from_secs(2);
/// 등록은 됐지만 자료가 아직 오지 않은 것은 이 횟수마다 한 번만 조회한다
const SILENT_ROUNDS: usize = 5;
/// 등록 한도 초과
const OVER_LIMIT: &str = "OPSP0008";
/// 같은 앱키가 이미 접속 중
const IN_USE: &str = "OPSP8996";

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// 접속하고 종목 등록을 보냄
    Connected,
    /// 끊김: 이유와 다시 접속할 때까지의 시간
    Down(String, Duration),
    /// 종목 등록 거절 등 연결은 이어지는 문제
    Notice(String),
    /// 등록 한도를 넘어 조회로 채우는 호가·체결 건수
    Polling(usize),
    /// 그 종목을 조회하지 못한 이유
    Failed(String, String),
    Book(String, Book),
    Trade(String, Quote),
}

/// 실시간 연결. 버리면 끊는다
pub struct Live {
    rx: mpsc::UnboundedReceiver<Event>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// 등록된 (TR, 종목코드)와 자료가 온 적이 있는지. 여기 없는 것은 조회로 채운다
type Accepted = Mutex<HashMap<(String, String), bool>>;

/// 등록할 한 건
#[derive(Clone)]
struct Sub {
    tr: &'static str,
    contract: Contract,
    book: bool,
}

impl Live {
    pub fn start(kis: &Kis, contracts: &[Contract], session: Session) -> Self {
        Self::start_at(kis, URL.into(), contracts, session)
    }

    fn start_at(kis: &Kis, url: String, contracts: &[Contract], session: Session) -> Self {
        // 한도를 넘으면 뒤에 보낸 것이 거절되므로 호가를 모두 먼저 등록한다
        let sub = |c: &Contract, i: usize| Sub { tr: trs(c, session)[i], contract: c.clone(), book: i == 0 };
        let subs: Vec<Sub> =
            [0, 1].iter().flat_map(|i| contracts.iter().map(move |c| (c, *i))).map(|(c, i)| sub(c, i)).collect();
        let (tx, rx) = mpsc::unbounded_channel();
        let (socket, rest) = (kis.twin(), kis.twin());
        let task = tokio::spawn(async move {
            let accepted = Accepted::default();
            // 받는 쪽이 사라지면 둘 중 하나가 먼저 끝난다
            tokio::select! {
                () = stay_connected(&socket, &url, &subs, &accepted, &tx) => {}
                () = poll(rest, &subs, session, &accepted, &tx) => {}
            }
        });
        Self { rx, task }
    }

    /// 다음 소식. `select!`에서 취소해도 잃지 않는다
    pub async fn next(&mut self) -> Option<Event> {
        self.rx.recv().await
    }
}

fn lock(a: &Accepted) -> std::sync::MutexGuard<'_, HashMap<(String, String), bool>> {
    a.lock().unwrap_or_else(|e| e.into_inner())
}

async fn stay_connected(kis: &Kis, url: &str, subs: &[Sub], accepted: &Accepted, tx: &mpsc::UnboundedSender<Event>) {
    let mut wait = Duration::from_secs(1);
    loop {
        let began = Instant::now();
        let Err(e) = connection(kis, url, subs, accepted, tx).await else { return };
        lock(accepted).clear();
        if began.elapsed() > STABLE {
            wait = Duration::from_secs(1);
        }
        let why = format!("{e:#}");
        if why.contains(IN_USE) {
            wait = MAX_WAIT;
        }
        if tx.send(Event::Down(why, wait)).is_err() {
            return;
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(MAX_WAIT);
    }
}

/// 실시간으로 등록되지 않은 호가와 현재가를 되풀이해 조회한다. 등록 한도를 넘은 종목과 연결이 끊긴 동안을 채운다
async fn poll(mut kis: Kis, subs: &[Sub], session: Session, accepted: &Accepted, tx: &mpsc::UnboundedSender<Event>) {
    for round in 1.. {
        tokio::time::sleep(POLL).await;
        for s in subs {
            let state = || lock(accepted).get(&(s.tr.to_string(), s.contract.code.clone())).copied();
            match state() {
                Some(true) => continue,
                Some(false) if round % SILENT_ROUNDS != 0 => continue,
                _ => {}
            }
            let code = s.contract.code.clone();
            let got = if s.book {
                kis.fo_book(&s.contract, session).await.map(|b| Event::Book(code.clone(), b))
            } else {
                kis.fo_quote(&s.contract, session).await.map(|q| Event::Trade(code.clone(), q))
            };
            // 조회하는 사이에 실시간 자료가 왔으면 그 값이 더 새것이다
            if state() == Some(true) {
                continue;
            }
            if tx.send(got.unwrap_or_else(|e| Event::Failed(code, format!("{e:#}")))).is_err() {
                return;
            }
        }
    }
}

/// 호가와 체결의 TR
fn trs(c: &Contract, session: Session) -> [&'static str; 2] {
    match (c.product == Product::Stock, c.kind == Kind::Future, session) {
        (true, true, _) => ["H0ZFASP0", "H0ZFCNT0"],
        (true, false, _) => ["H0ZOASP0", "H0ZOCNT0"],
        (false, true, Session::Day) => ["H0IFASP0", "H0IFCNT0"],
        (false, true, Session::Night) => ["H0MFASP0", "H0MFCNT0"],
        (false, false, Session::Day) => ["H0IOASP0", "H0IOCNT0"],
        (false, false, Session::Night) => ["H0EUASP0", "H0EUCNT0"],
    }
}

/// 한 번의 연결. 받는 쪽이 사라졌으면 Ok, 끊기면 Err
async fn connection(
    kis: &Kis,
    url: &str,
    subs: &[Sub],
    accepted: &Accepted,
    tx: &mpsc::UnboundedSender<Event>,
) -> Result<()> {
    let key = kis.approval().await?;
    let (mut ws, _) = timeout(CONNECT_TIMEOUT, connect_async(url))
        .await
        .map_err(|_| anyhow!("웹소켓 접속 시간 초과"))?
        .context("웹소켓 접속 실패")?;
    for Sub { tr, contract, .. } in subs {
        let m = json!({
            "header": {"approval_key": key, "custtype": "P", "tr_type": "1", "content-type": "utf-8"},
            "body": {"input": {"tr_id": tr, "tr_key": contract.code}},
        });
        ws.send(Message::Text(m.to_string().into())).await.context("종목 등록 실패")?;
    }
    if tx.send(Event::Connected).is_err() {
        return Ok(());
    }
    let mut over = 0;
    loop {
        let text = match timeout(IDLE_TIMEOUT, ws.next()).await {
            Err(_) => bail!("{}초 동안 수신 없음", IDLE_TIMEOUT.as_secs()),
            Ok(None | Some(Ok(Message::Close(_)))) => bail!("서버가 연결을 닫음"),
            Ok(Some(Err(e))) => return Err(e).context("수신 오류"),
            Ok(Some(Ok(Message::Text(t)))) => t,
            Ok(Some(Ok(_))) => continue,
        };
        if text.starts_with(['0', '1']) {
            let tr = text.split('|').nth(1).unwrap_or("");
            for e in parse_real(&text) {
                if let Event::Book(code, _) | Event::Trade(code, _) = &e {
                    lock(accepted).insert((tr.to_string(), code.clone()), true);
                }
                if tx.send(e).is_err() {
                    return Ok(());
                }
            }
            continue;
        }
        let v: Value = serde_json::from_str(&text).unwrap_or_default();
        if v["header"]["tr_id"] == "PINGPONG" {
            ws.send(Message::Text(text)).await.context("연결 확인 응답 실패")?;
            continue;
        }
        let (body, name) = (&v["body"], |k: &str| v["header"][k].as_str().unwrap_or("").to_string());
        if body["rt_cd"] == "0" {
            lock(accepted).entry((name("tr_id"), name("tr_key"))).or_insert(false);
        }
        if body["msg_cd"] == OVER_LIMIT {
            over += 1;
            if tx.send(Event::Polling(over)).is_err() {
                return Ok(());
            }
            continue;
        }
        if body["rt_cd"].as_str().is_some_and(|c| c != "0") {
            let (code, msg) = (body["msg_cd"].as_str().unwrap_or(""), body["msg1"].as_str().unwrap_or("").trim());
            let why = if code == IN_USE {
                format!("다른 창에서 같은 앱키 사용 중 [{code}]")
            } else {
                format!("한국투자증권: {} [{code}]", msg.replace(&key, "***"))
            };
            // 접속키가 거절됐거나 자리가 없으면 다시 접속해야 하고, 나머지는 그 종목만의 문제
            if code == IN_USE || code == "OPSP0011" {
                bail!("{why}");
            }
            if tx.send(Event::Notice(format!("{} {why}", name("tr_key")).trim().into())).is_err() {
                return Ok(());
            }
        }
    }
}

/// `0|TR|건수|값^값^…`. 여러 건이 이어져 오면 한 건씩 나눈다. 암호화된 자료(`1|`)는 쓰지 않는다
fn parse_real(text: &str) -> Vec<Event> {
    let mut it = text.splitn(4, '|');
    let (Some("0"), Some(tr), Some(n), Some(data)) = (it.next(), it.next(), it.next(), it.next()) else {
        return Vec::new();
    };
    let f: Vec<&str> = data.split('^').collect();
    let size = f.len() / n.parse::<usize>().unwrap_or(1).max(1);
    let parse: fn(&[&str]) -> Option<Event> = match tr {
        "H0IFASP0" | "H0MFASP0" | "H0IOASP0" | "H0EUASP0" | "H0ZOASP0" => index_book,
        "H0ZFASP0" => stock_future_book,
        "H0IFCNT0" | "H0MFCNT0" => future_trade,
        "H0ZFCNT0" => stock_future_trade,
        "H0IOCNT0" | "H0EUCNT0" | "H0ZOCNT0" => option_trade,
        _ => return Vec::new(),
    };
    f.chunks_exact(size.max(1)).filter_map(parse).collect()
}

fn n(s: &str) -> Option<f64> {
    s.trim().parse().ok()
}

fn positive(s: &str) -> Option<f64> {
    n(s).filter(|x| *x > 0.0)
}

fn time(s: &str) -> String {
    hms(&Value::from(s))
}

/// 코드, 시각, 매도가 5, 매수가 5, 매도 건수 5, 매수 건수 5, 매도 잔량 5, 매수 잔량 5, 총건수 2, 총잔량 2, 증감 2.
/// 주식옵션은 이 뒤에 6~10호가가 더 온다
fn index_book(f: &[&str]) -> Option<Event> {
    book(f, [2, 7, 22, 27, 34])
}

/// 코드, 시각, 매도가 10, 매수가 10, 매도 건수 10, 매수 건수 10, 매도 잔량 10, 매수 잔량 10, 총건수 2, 총잔량 2, 증감 2.
/// 조회로는 5호가까지만 와서 화면이 오락가락하지 않게 5호가만 쓴다
fn stock_future_book(f: &[&str]) -> Option<Event> {
    book(f, [2, 12, 42, 52, 64])
}

/// 매도가, 매수가, 매도 잔량, 매수 잔량, 총잔량이 시작하는 칸
fn book(f: &[&str], [ask, bid, ask_qty, bid_qty, total]: [usize; 5]) -> Option<Event> {
    if f.len() < total + 2 {
        return None;
    }
    let side = |price: usize, qty: usize| {
        (0..5)
            .filter_map(|i| Some(Level { price: positive(f[price + i])?, qty: n(f[qty + i]).unwrap_or(0.0) }))
            .collect()
    };
    let b = Book {
        asks: side(ask, ask_qty),
        bids: side(bid, bid_qty),
        ask_total: n(f[total]),
        bid_total: n(f[total + 1]),
        time: time(f[1]),
    };
    Some(Event::Book(f[0].trim().into(), b))
}

/// 코드, 시각, 대비, 부호, 등락률, 현재가, 시, 고, 저, 체결량, 거래량, …, 18 미결제약정
fn future_trade(f: &[&str]) -> Option<Event> {
    if f.len() < 19 {
        return None;
    }
    trade(f, [5, 2, 3, 4], 18, None)
}

/// 코드, 시각, 현재가, 부호, 대비, 등락률, 시, 고, 저, 체결량, 거래량, …, 18 미결제약정
fn stock_future_trade(f: &[&str]) -> Option<Event> {
    if f.len() < 19 {
        return None;
    }
    trade(f, [2, 4, 3, 5], 18, None)
}

/// 코드, 시각, 현재가, 부호, 대비, 등락률, 시, 고, 저, 체결량, 거래량, …, 13 미결제약정, 28 델타, 33 내재변동성
fn option_trade(f: &[&str]) -> Option<Event> {
    if f.len() < 34 {
        return None;
    }
    trade(f, [2, 4, 3, 5], 13, Some((28, 33)))
}

fn trade(
    f: &[&str],
    [price, change, sign, rate]: [usize; 4],
    oi: usize,
    greeks: Option<(usize, usize)>,
) -> Option<Event> {
    let q = Quote {
        price: Some(positive(f[price])?),
        change: signed(n(f[change]), f[sign]),
        rate: signed(n(f[rate]), f[sign]),
        open: positive(f[6]),
        high: positive(f[7]),
        low: positive(f[8]),
        volume: n(f[10]),
        last_qty: positive(f[9]),
        time: time(f[1]),
        open_interest: n(f[oi]),
        delta: delta(greeks.and_then(|(d, _)| n(f[d]))),
        iv: volatility(greeks.and_then(|(_, v)| n(f[v]))),
    };
    Some(Event::Trade(f[0].trim().into(), q))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{issued, kis, TOKEN};
    use super::*;
    use crate::mock_http::{MockServer, Reply};
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    /// `at`에 적은 칸만 채운 한 건
    fn row(len: usize, at: &[(usize, &str)]) -> String {
        let mut f = vec!["0"; len];
        for (i, s) in at {
            f[*i] = s;
        }
        f.join("^")
    }

    fn book_row(code: &str, ask: &str) -> String {
        row(38, &[(0, code), (1, "181530"), (2, ask), (7, "800.05"), (22, "12"), (27, "7"), (34, "90"), (35, "80")])
    }

    #[test]
    fn several_rows_in_one_message_are_split() {
        let got =
            parse_real(&format!("0|H0MFASP0|002|{}^{}", book_row("A01703", "800.10"), book_row("A01706", "805.10")));
        let [Event::Book(a, x), Event::Book(b, _)] = &got[..] else { panic!("{got:?}") };
        assert_eq!((a.as_str(), b.as_str(), x.time.as_str()), ("A01703", "A01706", "18:15:30"));
        assert_eq!((x.asks.as_slice(), x.bids[0].qty), (&[Level { price: 800.1, qty: 12.0 }][..], 7.0));
        assert_eq!((x.ask_total, x.bid_total), (Some(90.0), Some(80.0)));
        for bad in ["", "0|H0MFASP0|001|A01703^1", "0|OTHER|001|1^2", "1|H0MFASP0|001|x", "0|H0MFASP0"] {
            assert!(parse_real(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn futures_and_options_put_the_price_in_different_places() {
        let fut = row(
            49,
            &[
                (0, "A01703"),
                (2, "-1.50"),
                (3, "5"),
                (4, "-0.19"),
                (5, "798.50"),
                (9, "3"),
                (10, "1200"),
                (18, "250000"),
            ],
        );
        let opt = row(
            58,
            &[
                (0, "B01701800"),
                (2, "3.15"),
                (3, "2"),
                (4, "0.25"),
                (5, "8.62"),
                (13, "900"),
                (28, "0.51"),
                (33, "18.2"),
            ],
        );
        let one = |tr: &str, r: &str| match parse_real(&format!("0|{tr}|001|{r}")).pop() {
            Some(Event::Trade(_, q)) => q,
            e => panic!("{e:?}"),
        };
        let q = one("H0IFCNT0", &fut);
        assert_eq!((q.price, q.change, q.rate, q.last_qty), (Some(798.5), Some(-1.5), Some(-0.19), Some(3.0)));
        assert_eq!((q.volume, q.open_interest, q.iv), (Some(1200.0), Some(250_000.0), None));
        let q = one("H0EUCNT0", &opt);
        assert_eq!((q.price, q.change, q.open_interest), (Some(3.15), Some(0.25), Some(900.0)));
        assert_eq!((q.delta, q.iv), (Some(0.51), Some(18.2)));
    }

    #[test]
    fn stock_products_have_their_own_layout() {
        let real = |tr: &str, r: String| parse_real(&format!("0|{tr}|001|{r}")).pop();
        let at = [
            (0, "A11701"),
            (1, "101530"),
            (2, "176100"),
            (12, "176000"),
            (42, "11"),
            (52, "9"),
            (64, "90"),
            (65, "80"),
        ];
        let Some(Event::Book(_, b)) = real("H0ZFASP0", row(68, &at)) else { panic!() };
        assert_eq!((b.asks[0], b.bids[0]), (Level { price: 176100.0, qty: 11.0 }, Level { price: 176000.0, qty: 9.0 }));
        assert_eq!((b.ask_total, b.bid_total), (Some(90.0), Some(80.0)));
        // 주식옵션은 지수옵션과 같은 배치 뒤에 6~10호가가 붙는다
        let mut long = book_row("B11701086", "5900");
        long.push_str(&"^1".repeat(30));
        assert!(
            matches!(real("H0ZOASP0", long), Some(Event::Book(_, b)) if b.asks[0].price == 5900.0 && b.asks.len() == 1)
        );
        let at = [(0, "A11701"), (2, "176000"), (3, "5"), (4, "-5500"), (5, "-3.03"), (9, "3"), (10, "100"), (18, "7")];
        let Some(Event::Trade(_, q)) = real("H0ZFCNT0", row(49, &at)) else { panic!() };
        assert_eq!((q.price, q.change, q.open_interest), (Some(176000.0), Some(-5500.0), Some(7.0)));
        let c = |kind| Contract { product: Product::Stock, kind, ..Default::default() };
        assert_eq!(trs(&c(Kind::Future), Session::Day), ["H0ZFASP0", "H0ZFCNT0"]);
        assert_eq!(trs(&c(Kind::Put), Session::Day), ["H0ZOASP0", "H0ZOCNT0"]);
    }

    /// 등록 확인 → PINGPONG 되돌리기 → 호가 → 끊긴 뒤 새 접속키로 다시 등록
    #[tokio::test]
    async fn reconnects_with_a_fresh_key() {
        const APPROVAL: &str = "POST /oauth2/Approval";
        let http = MockServer::start().await;
        let key = |k: &str| Reply::json(200, json!({ "approval_key": k }));
        http.on(APPROVAL, [key("key-1"), key("key-2")]);
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let mut ws = accept_async(l.accept().await.unwrap().0).await.unwrap();
                for _ in 0..2 {
                    let v: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
                    let s = |v: &Value| v.as_str().unwrap().to_string();
                    let i = &v["body"]["input"];
                    seen.push([s(&v["header"]["approval_key"]), s(&i["tr_id"]), s(&i["tr_key"])].join(" "));
                }
                let ping = json!({"header": {"tr_id": "PINGPONG", "datetime": "x"}}).to_string();
                ws.send(Message::Text(ping.clone().into())).await.unwrap();
                assert_eq!(ws.next().await.unwrap().unwrap().to_text().unwrap(), ping);
                ws.send(Message::Text(format!("0|H0MFASP0|001|{}", book_row("A01703", "800.10")).into()))
                    .await
                    .unwrap();
            }
            seen
        });
        let fut = [Contract { code: "A01703".into(), ..Default::default() }];
        let mut live = Live::start_at(&kis(&http, "live"), url, &fut, Session::Night);
        let mut got = Vec::new();
        while got.iter().filter(|e| matches!(e, Event::Book(..))).count() < 2 {
            got.push(timeout(Duration::from_secs(10), live.next()).await.unwrap().unwrap());
        }
        assert!(
            matches!(&got[..], [Event::Connected, Event::Book(..), Event::Down(..), Event::Connected, Event::Book(..)]),
            "{got:?}"
        );
        assert_eq!(
            server.await.unwrap(),
            ["key-1 H0MFASP0 A01703", "key-1 H0MFCNT0 A01703", "key-2 H0MFASP0 A01703", "key-2 H0MFCNT0 A01703"]
        );
        assert_eq!(http.requests(APPROVAL)[0].json()["secretkey"], "app-secret-1234");
    }

    /// 호가를 먼저 등록하고, 한도를 넘어 거절된 체결은 조회로 채운다
    #[tokio::test]
    async fn rejected_items_are_polled() {
        const PRICE: &str = "GET /uapi/domestic-futureoption/v1/quotations/inquire-price";
        const BOOK: &str = "GET /uapi/domestic-futureoption/v1/quotations/inquire-asking-price";
        let http = MockServer::start().await;
        http.on("POST /oauth2/Approval", [Reply::json(200, json!({"approval_key": "key-1"}))]);
        http.on(TOKEN, [issued("t")]);
        http.on(PRICE, [Reply::json(200, json!({"rt_cd": "0", "output1": {"futs_prpr": "3.15"}}))]);
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut ws = accept_async(l.accept().await.unwrap().0).await.unwrap();
            let mut seen = Vec::new();
            for i in 0..4 {
                let mut v: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
                let header = v["body"]["input"].take();
                seen.push(format!("{} {}", header["tr_id"], header["tr_key"]).replace('"', ""));
                let (rt, code) = if i < 3 { ("0", "OPSP0000") } else { ("1", OVER_LIMIT) };
                let m = json!({"header": header, "body": {"rt_cd": rt, "msg_cd": code, "msg1": "x"}});
                ws.send(Message::Text(m.to_string().into())).await.unwrap();
            }
            (seen, ws)
        });
        let c = |code: &str, kind| Contract { code: code.into(), kind, ..Default::default() };
        let pair = [c("B01701800", Kind::Call), c("C01701800", Kind::Put)];
        let mut live = Live::start_at(&kis(&http, "polled"), url, &pair, Session::Night);
        let mut got = Vec::new();
        for _ in 0..3 {
            got.push(timeout(Duration::from_secs(10), live.next()).await.unwrap().unwrap());
        }
        let [Event::Connected, Event::Polling(1), Event::Trade(code, q)] = &got[..] else { panic!("{got:?}") };
        assert_eq!((code.as_str(), q.price), ("C01701800", Some(3.15)));
        assert_eq!(http.count(BOOK), 0, "등록된 호가는 조회하지 않는다");
        let (seen, _ws) = server.await.unwrap();
        assert_eq!(seen, ["H0EUASP0 B01701800", "H0EUASP0 C01701800", "H0EUCNT0 B01701800", "H0EUCNT0 C01701800"]);
    }

    #[tokio::test]
    async fn a_second_connection_with_the_same_key_waits() {
        let http = MockServer::start().await;
        http.on("POST /oauth2/Approval", [Reply::json(200, json!({"approval_key": "key-1"}))]);
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            let mut ws = accept_async(l.accept().await.unwrap().0).await.unwrap();
            for (code, msg) in [("OPSP0002", "거절"), (IN_USE, "ALREADY IN USE appkey")] {
                let m = json!({"header": {"tr_id": "H0IFASP0", "tr_key": "A01703"}, "body": {"rt_cd": "9", "msg_cd": code, "msg1": msg}});
                ws.send(Message::Text(m.to_string().into())).await.unwrap();
            }
            std::future::pending::<()>().await;
        });
        let mut live = Live::start_at(&kis(&http, "in-use"), url, &[], Session::Day);
        assert_eq!(live.next().await, Some(Event::Connected));
        assert!(matches!(live.next().await, Some(Event::Notice(m)) if m.contains("A01703") && m.contains("OPSP0002")));
        assert!(matches!(live.next().await, Some(Event::Down(m, w)) if m.contains("다른 창") && w == MAX_WAIT));
    }
}
