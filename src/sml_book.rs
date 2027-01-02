//! `toss-ticker sml`에서 고른 종목의 실시간 호가: 처음 값은 REST로, 그 뒤는 sml의 웹소켓 연결로 받는다

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use serde_json::Value;
use tokio::sync::mpsc;
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::toss::api_get_token;
use tossinvest_core::http::is_unauthorized;
use tossinvest_tui::book_box::BoxView;
use tossinvest_tui::sml::{build, render::marker, Group, Opts};

use crate::quote::{apply_message, box_view, depth_of, Quote};

/// 기호 `sel`이 가리키는 종목들. 국내·해외를 함께 그리면 시장마다 하나씩
pub fn picked(groups: &[Group], names: &HashMap<String, String>, o: &Opts, sel: Option<usize>) -> Vec<String> {
    let Some(i) = sel else { return Vec::new() };
    groups.iter().filter_map(|g| Some(build(g, names, o.rm).points.get(i)?.code.clone())).collect()
}

/// 종목 하나의 현재가·일봉·호가 응답
pub struct Snapshot {
    code: String,
    price: Result<Value>,
    candles: Result<Value>,
    book: Result<Value>,
}

async fn fetch(http: &reqwest::Client, token: &str, code: String) -> Snapshot {
    let days = [("symbol", code.as_str()), ("interval", "1d"), ("count", "2")];
    let (prices, one) = ([("symbols", code.as_str())], [("symbol", code.as_str())]);
    let (price, candles, book) = tokio::join!(
        api_get_token(http, token, "/api/v1/prices", &prices),
        api_get_token(http, token, "/api/v1/candles", &days),
        api_get_token(http, token, "/api/v1/orderbook", &one),
    );
    Snapshot { code, price, candles, book }
}

/// 고른 종목들의 호가 상태
pub struct Books {
    codes: Vec<String>,
    quotes: BTreeMap<String, Quote>,
    /// 마지막 조회를 시작한 뒤 웹소켓으로 온 것 (종목 → 체결, 호가). 늦게 온 조회 값으로 덮지 않는다
    live: HashMap<String, (bool, bool)>,
    wanted: bool,
    /// 401로 토큰을 새로 받아 다시 조회했는지 (고를 때마다 한 번만)
    retried: bool,
    note: String,
    tx: mpsc::UnboundedSender<Snapshot>,
}

impl Books {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<Snapshot>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let b = Self {
            codes: Vec::new(),
            quotes: BTreeMap::new(),
            live: HashMap::new(),
            wanted: false,
            retried: false,
            note: String::new(),
            tx,
        };
        (b, rx)
    }

    pub fn codes(&self) -> &[String] {
        &self.codes
    }

    /// 보여 줄 종목을 바꾼다. 바뀌었으면 true (구독을 다시 선언해야 함)
    pub fn select(&mut self, codes: Vec<String>, names: &HashMap<String, String>) -> bool {
        if codes == self.codes {
            return false;
        }
        self.quotes.retain(|c, _| codes.contains(c));
        for c in &codes {
            self.quotes.entry(c.clone()).or_default().name = names.get(c).cloned().unwrap_or_default();
        }
        self.codes = codes;
        self.retried = false;
        self.refresh();
        true
    }

    /// 현재가·일봉·호가를 다시 조회하게 한다 (고른 직후, 다시 연결된 뒤, 일봉 재동기화 뒤)
    pub fn refresh(&mut self) {
        self.wanted = !self.codes.is_empty();
        self.note.clear();
    }

    pub fn wants_fetch(&self) -> bool {
        self.wanted
    }

    /// 조회를 시작한다. 결과는 [`new`](Self::new)가 준 수신기로 온다
    pub async fn start_fetch(&mut self, http: &reqwest::Client, auth: &mut TokenCache) {
        self.wanted = false;
        self.live.clear();
        let token = match auth.get().await {
            Ok(t) => t,
            Err(e) => {
                self.note = format!("호가 조회 실패: {e:#}");
                return;
            }
        };
        for code in self.codes.clone() {
            let (http, token, tx) = (http.clone(), token.clone(), self.tx.clone());
            tokio::spawn(async move { tx.send(fetch(&http, &token, code).await) });
        }
    }

    /// 조회 결과를 반영한다. 표에도 넣을 (가격, 시각)을 돌려준다.
    /// 토큰이 무효라 다시 조회해야 하면 `auth`의 토큰을 버린다
    pub fn on_snapshot(&mut self, s: Snapshot, auth: Option<&mut TokenCache>) -> Option<(String, f64, String)> {
        let old = self.quotes.get(&s.code)?;
        let expired = [&s.price, &s.candles, &s.book].iter().any(|r| r.as_ref().is_err_and(is_unauthorized));
        if let Some(auth) = auth.filter(|_| expired && !self.retried) {
            auth.invalidate();
            self.retried = true;
            self.wanted = true;
            return None;
        }
        if !expired {
            self.retried = false;
        }
        let (traded, booked) = self.live.get(&s.code).copied().unwrap_or_default();
        let mut q = old.clone();
        match &s.price {
            Ok(v) if !traded && v[0]["lastPrice"].is_string() => {
                // 끊긴 사이의 옛 체결 대신 지금 가격으로
                (q.price, q.volume, q.dir) = (String::new(), String::new(), 0);
                q.set_price(&v[0]);
            }
            _ => {}
        }
        if let Ok(v) = &s.candles {
            if v["candles"][0].is_object() {
                q.set_candles(v);
            }
        }
        if let (Ok(v), false) = (&s.book, booked) {
            q.set_book(v);
        }
        if let Some(e) = [&s.price, &s.candles, &s.book].iter().find_map(|r| r.as_ref().err()) {
            self.note = format!("{} 시세 조회 실패: {e:#}", s.code);
        }
        let hit =
            q.price.parse().ok().filter(|_| !traded && q.ts.contains('T')).map(|p| (s.code.clone(), p, q.ts.clone()));
        self.quotes.insert(s.code, q);
        hit
    }

    /// 웹소켓 체결·호가. 고른 종목의 것이면 반영하고 true
    pub fn on_message(&mut self, topic: &str, data: &Value) -> bool {
        let mut parts = topic.splitn(3, ':');
        let (Some(kind), Some(code)) = (parts.next(), parts.nth(1)) else { return false };
        if !self.quotes.contains_key(code) {
            return false;
        }
        let seen = self.live.entry(code.to_string()).or_default();
        match kind {
            "trade" => seen.0 = true,
            "orderbook" => seen.1 = true,
            _ => return false,
        }
        apply_message(&mut self.quotes, topic, data);
        true
    }

    pub fn note(&self) -> &str {
        &self.note
    }

    pub fn depth(&self) -> usize {
        depth_of(&self.quotes)
    }

    /// 호가 상자에 그릴 값 (그래프의 시장 순서). 제목 앞에 누른 기호를 붙인다
    pub fn views(&self, sel: Option<usize>) -> Vec<BoxView> {
        let mark = sel.map(|i| format!("{} ", marker(i))).unwrap_or_default();
        self.codes
            .iter()
            .filter_map(|c| {
                let mut v = box_view(c, self.quotes.get(c)?);
                v.title = format!("{mark}{}", v.title);
                Some(v)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snap(code: &str, price: &str) -> Snapshot {
        Snapshot {
            code: code.into(),
            price: Ok(
                json!([{"symbol": code, "lastPrice": price, "currency": "USD", "timestamp": "2027-01-02T07:00:00+09:00"}]),
            ),
            candles: Ok(json!({"candles": [
                {"openPrice": "135.45", "highPrice": "136.64", "lowPrice": "133.91", "closePrice": "134.85", "volume": "100"},
                {"closePrice": "136.67"}]})),
            book: Ok(book("134.50", "9")),
        }
    }

    fn book(ask: &str, qty: &str) -> Value {
        json!({"asks": [{"price": ask, "volume": qty}], "bids": [], "timestamp": "2027-01-02T07:00:01+09:00"})
    }

    fn books(codes: &[&str]) -> Books {
        let mut b = Books::new().0;
        assert!(b.select(codes.iter().map(|c| c.to_string()).collect(), &HashMap::new()));
        b
    }

    #[test]
    fn snapshot_fills_a_closed_market_and_syncs_the_table() {
        let mut b = books(&["NVDA"]);
        assert!(b.wants_fetch());
        let hit = b.on_snapshot(snap("NVDA", "134.45"), None);
        assert_eq!(hit, Some(("NVDA".into(), 134.45, "2027-01-02T07:00:00+09:00".into())));
        let v = &b.views(Some(2))[0];
        assert_eq!((v.title.as_str(), v.cur, v.base), ("3 NVDA", Some(134.45), Some(136.67)));
        assert_eq!((v.asks[0].price, v.asks[0].qty), (134.5, 9.0));
    }

    #[test]
    fn late_snapshot_does_not_replace_live_values() {
        let mut b = books(&["NVDA"]);
        assert!(b.on_message(
            "trade:us:NVDA",
            &json!({"price": "140", "volume": "1", "timestamp": "2027-01-02T07:00:02+09:00"})
        ));
        assert!(b.on_message("orderbook:us:NVDA", &book("140.10", "3")));
        assert_eq!(b.on_snapshot(snap("NVDA", "134.45"), None), None);
        let v = &b.views(None)[0];
        assert_eq!((v.cur, v.asks[0].price, v.base), (Some(140.0), 140.1, Some(136.67)));
    }

    #[test]
    fn previous_symbol_is_ignored_after_switching() {
        let mut b = books(&["NVDA"]);
        assert!(!b.select(vec!["NVDA".into()], &HashMap::new()));
        assert!(b.select(vec!["AAPL".into()], &HashMap::new()));
        assert!(!b.on_message("orderbook:us:NVDA", &book("1", "1")));
        assert_eq!(b.on_snapshot(snap("NVDA", "1"), None), None);
        assert_eq!(b.views(None).len(), 1);
        assert!(b.select(vec![], &HashMap::new()));
        assert!(!b.wants_fetch() && b.views(None).is_empty());
    }
}
