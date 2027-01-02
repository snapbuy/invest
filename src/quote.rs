//! 토스 시세 한 종목의 상태: REST·웹소켓 값을 받아 쌓고 공용 호가 상자(`book_box`)에 넘긴다
//! (`toss-ticker` 실시간 호가와 `toss-ticker sml`의 호가 칸이 함께 씀)

use std::collections::BTreeMap;

use serde_json::Value;
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::toss::{api_get, api_get_token, fetch_all};
use tossinvest_core::symbol::{is_kr, normalize_code};
use tossinvest_core::value::num;
use tossinvest_tui::book_box::{BoxView, Level};

const CANDLE_FETCH_CONCURRENCY: usize = 8;

#[derive(Clone, Default)]
pub struct Quote {
    pub price: String,
    pub prev: Option<f64>,
    pub dir: i8,        // 1 상승, -1 하락, 0 보합
    pub volume: String, // 마지막 체결 수량
    pub ts: String,
    pub currency: String,
    pub name: String,            // 종목명 (조회 실패 시 빈 문자열 → 코드만 표시)
    pub ohlc: Option<Ohlc>,      // 당일(최근 거래일) 시가·고가·저가·종가
    pub base: Option<f64>,       // 전일종가 (최근 일봉 직전 거래일 종가, 관심종목 화면과 같은 기준)
    pub day_volume: Option<f64>, // 누적 거래량 (최근 일봉 거래량 + 그 뒤 실시간 체결량)
    pub asks: Vec<Level>,        // 매도 1호가부터
    pub bids: Vec<Level>,        // 매수 1호가부터
    pub book_time: String,       // 호가 시각 (시:분:초)
    pub frac: usize,             // 받은 가격 문자열의 최대 소수 자릿수
}

impl Quote {
    fn note_frac(&mut self, p: &str) {
        let f = p.split_once('.').map_or(0, |(_, f)| f.trim_end_matches('0').len());
        self.frac = self.frac.max(f);
    }

    /// 현재가 API(`/api/v1/prices`)의 한 종목. 이미 가격이 있으면 그대로 둔다
    pub fn set_price(&mut self, item: &Value) {
        let Some(price) = item["lastPrice"].as_str().filter(|_| self.price.is_empty()) else { return };
        self.price = price.to_string();
        self.note_frac(price);
        self.prev = price.parse().ok();
        self.currency = item["currency"].as_str().unwrap_or("").to_string();
        self.ts = item["timestamp"].as_str().unwrap_or("").to_string();
    }

    /// 최근 일봉 2개: 시가·고가·저가·거래량·전일 종가. 가격이 아직 없으면 종가로 대신한다
    pub fn set_candles(&mut self, r: &Value) {
        let c = &r["candles"][0];
        self.ohlc = Ohlc::from_candle(c);
        self.day_volume = num(&c["volume"]);
        for k in ["openPrice", "highPrice", "lowPrice", "closePrice"] {
            self.note_frac(c[k].as_str().unwrap_or(""));
        }
        self.base = r["candles"][1]["closePrice"].as_str().and_then(|p| p.parse().ok());
        if let Some(p) = c["closePrice"].as_str().filter(|_| self.price.is_empty()) {
            self.price = p.to_string();
            self.prev = p.parse().ok();
            self.currency = c["currency"].as_str().unwrap_or("").to_string();
            self.ts = format!("{} 종가", c["timestamp"].as_str().unwrap_or("").get(..10).unwrap_or(""));
        }
    }

    /// 호가 (웹소켓 `orderbook`과 `/api/v1/orderbook`이 같은 모양)
    pub fn set_book(&mut self, data: &Value) {
        let mut frac = self.frac;
        let old: Vec<Level> = self.asks.iter().chain(&self.bids).copied().collect();
        self.asks = parse_levels(data.get("asks"), &old, &mut frac);
        self.bids = parse_levels(data.get("bids"), &old, &mut frac);
        self.frac = frac;
        if let Some(t) = data["timestamp"].as_str() {
            self.book_time = time_of(t);
        }
    }
}

/// 일봉 하나의 시가·고가·저가·종가 (원문 문자열 그대로 보관해 소수 자릿수 유지)
#[derive(Clone, Debug, PartialEq)]
pub struct Ohlc {
    pub open: String,
    pub high: String,
    pub low: String,
    pub close: String,
}

impl Ohlc {
    pub fn from_candle(c: &Value) -> Option<Self> {
        let f = |k: &str| c[k].as_str().map(String::from);
        Some(Ohlc { open: f("openPrice")?, high: f("highPrice")?, low: f("lowPrice")?, close: f("closePrice")? })
    }

    /// 실시간 체결가로 종가(현재가)·고가·저가 갱신
    fn apply_trade(&mut self, price: &str) {
        let Ok(p) = price.parse::<f64>() else { return };
        if self.high.parse::<f64>().map_or(true, |h| p > h) {
            self.high = price.to_string();
        }
        if self.low.parse::<f64>().map_or(true, |l| p < l) {
            self.low = price.to_string();
        }
        self.close = price.to_string();
    }
}

/// 호가 배열 → Level. 잔량 직전대비는 같은 가격의 이전 잔량과 비교 (토스는 대비를 주지 않음)
fn parse_levels(v: Option<&Value>, prev: &[Level], frac: &mut usize) -> Vec<Level> {
    v.and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| {
                    let price = num(&x["price"])?;
                    if let Some(s) = x["price"].as_str() {
                        *frac = (*frac).max(s.split_once('.').map_or(0, |(_, f)| f.trim_end_matches('0').len()));
                    }
                    let qty = num(&x["volume"]).unwrap_or(0.0);
                    let delta = prev.iter().find(|l| l.price == price).map_or(0.0, |l| qty - l.qty);
                    Some(Level { price, qty, delta })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn apply_message(quotes: &mut BTreeMap<String, Quote>, topic: &str, data: &Value) {
    // topic 예: "trade:kr:005930", "orderbook:kr:005930"
    let mut parts = topic.splitn(3, ':');
    let (Some(kind), Some(_market), Some(code)) = (parts.next(), parts.next(), parts.next()) else {
        return;
    };
    let q = quotes.entry(code.to_string()).or_default();
    match kind {
        "trade" => {
            // 숫자는 전부 문자열(decimal)로 옴
            let price = data["price"].as_str().unwrap_or("").to_string();
            let p = price.parse::<f64>().ok();
            if let (Some(p), Some(prev)) = (p, q.prev) {
                q.dir = if p > prev {
                    1
                } else if p < prev {
                    -1
                } else {
                    0
                };
            }
            q.prev = p.or(q.prev);
            if let Some(o) = q.ohlc.as_mut() {
                o.apply_trade(&price);
            }
            q.note_frac(&price);
            q.price = price;
            q.volume = data["volume"].as_str().unwrap_or("").to_string();
            if let (Some(d), Ok(v)) = (q.day_volume.as_mut(), q.volume.parse::<f64>()) {
                *d += v;
            }
            q.ts = data["timestamp"].as_str().unwrap_or("").to_string();
            q.currency = data["currency"].as_str().unwrap_or("").to_string();
        }
        "orderbook" => q.set_book(data),
        _ => {} // 모르는 타입은 무시
    }
}

/// 호가 제목: "삼성전자(005930)", 종목명을 모르면 코드만
fn orderbook_title(code: &str, q: &Quote) -> String {
    let name = q.name.trim();
    if name.is_empty() {
        code.to_string()
    } else {
        format!("{name}({code})")
    }
}

/// 원화면 소수 없이, 외화면 소수 둘째 자리 이상 (받은 값에 더 긴 소수가 있으면 그만큼)
fn decimals(code: &str, q: &Quote) -> usize {
    let krw = if q.currency.is_empty() { is_kr(code) } else { q.currency == "KRW" };
    if krw {
        q.frac
    } else {
        q.frac.max(2)
    }
}

/// 시각 문자열에서 시:분:초만. "2026-12-15T01:13:23.000+09:00" → "01:13:23", 그 밖의 형식은 그대로
fn time_of(ts: &str) -> String {
    let b = ts.as_bytes();
    if b.len() >= 19 && b[10] == b'T' && b[13] == b':' && b[16] == b':' {
        ts[11..19].to_string()
    } else {
        ts.to_string()
    }
}

/// 공용 호가 상자(`book_box`)에 넘길 값
pub fn box_view(code: &str, q: &Quote) -> BoxView {
    let p = |s: &str| s.trim().parse::<f64>().ok();
    let o = q.ohlc.as_ref();
    let total = |side: &[Level]| (!side.is_empty()).then(|| side.iter().map(|l| l.qty).sum());
    BoxView {
        title: orderbook_title(code, q),
        decimals: decimals(code, q),
        base: q.base,
        cur: p(&q.price),
        tick: q.dir,
        volume: q.day_volume,
        // 토스 체결에는 매수·매도 구분이 없어 체결량은 기본색
        last_qty: p(&q.volume),
        neutral_qty: true,
        trade_time: time_of(&q.ts),
        open: o.and_then(|o| p(&o.open)),
        high: o.and_then(|o| p(&o.high)),
        low: o.and_then(|o| p(&o.low)),
        asks: q.asks.clone(),
        bids: q.bids.clone(),
        // 토스는 총잔량을 주지 않아 받은 호가 잔량의 합
        ask_total: total(&q.asks),
        bid_total: total(&q.bids),
        book_time: q.book_time.clone(),
        ..Default::default()
    }
}

/// 위아래로 보일 호가 수: 받은 호가 중 가장 깊은 단계 (최대 10, 아직 없으면 10)
pub fn depth_of(quotes: &BTreeMap<String, Quote>) -> usize {
    match quotes.values().map(|q| q.asks.len().max(q.bids.len())).max().unwrap_or(0) {
        0 => 10,
        n => n.min(10),
    }
}

/// 웹소켓 체결은 장중에만 오므로, 시작할 때 REST로 마지막 가격을 채워 둔다
/// (휴장·장 마감이면 현재가 API → 그것도 없으면 최근 일봉 종가). 실패해도 실시간 수신은 계속.
pub async fn seed_quotes(
    http: &reqwest::Client,
    auth: &mut TokenCache,
    codes: &[String],
    quotes: &mut BTreeMap<String, Quote>,
) {
    let joined = codes.join(",");
    // 종목명 (호가 제목용). 실패하면 코드만 표시
    if let Ok(list) = api_get(http, auth, "/api/v1/stocks", &[("symbols", &joined)]).await {
        for item in list.as_array().into_iter().flatten() {
            let (Some(sym), Some(name)) = (item["symbol"].as_str(), item["name"].as_str()) else { continue };
            quotes.entry(normalize_code(sym)).or_default().name = name.to_string();
        }
    }
    if let Ok(list) = api_get(http, auth, "/api/v1/prices", &[("symbols", &joined)]).await {
        for item in list.as_array().into_iter().flatten() {
            let Some(sym) = item["symbol"].as_str() else { continue };
            quotes.entry(normalize_code(sym)).or_default().set_price(item);
        }
    }
    // 최근 일봉: 호가 옆 시가·고가·저가·종가 + 현재가가 없을 때 종가로 대체
    let results = fetch_all(auth, codes.to_vec(), CANDLE_FETCH_CONCURRENCY, |code, token| async move {
        let q = [("symbol", code.as_str()), ("interval", "1d"), ("count", "2")];
        api_get_token(http, &token, "/api/v1/candles", &q).await
    })
    .await;
    for (code, result) in results {
        if let Ok(r) = result {
            quotes.entry(code).or_default().set_candles(&r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orderbook_title_uses_name_when_known() {
        let q = Quote { name: "삼성전자".into(), ..Default::default() };
        assert_eq!(orderbook_title("005930", &q), "삼성전자(005930)");
        assert_eq!(orderbook_title("005930", &Quote::default()), "005930");
    }

    fn candle() -> Value {
        serde_json::json!({"openPrice": "71000", "highPrice": "72000", "lowPrice": "70500", "closePrice": "71800"})
    }

    #[test]
    fn ohlc_from_candle() {
        let o = Ohlc::from_candle(&candle()).unwrap();
        assert_eq!(
            (o.open.as_str(), o.high.as_str(), o.low.as_str(), o.close.as_str()),
            ("71000", "72000", "70500", "71800")
        );
        assert_eq!(Ohlc::from_candle(&serde_json::json!({"closePrice": "1"})), None);
    }

    #[test]
    fn trade_updates_high_low_close_and_volume() {
        let mut quotes = BTreeMap::new();
        quotes.insert(
            "005930".to_string(),
            Quote { ohlc: Ohlc::from_candle(&candle()), day_volume: Some(100.0), ..Default::default() },
        );
        apply_message(&mut quotes, "trade:kr:005930", &serde_json::json!({"price": "72500", "volume": "5"}));
        apply_message(&mut quotes, "trade:kr:005930", &serde_json::json!({"price": "70000", "volume": "7"}));
        apply_message(&mut quotes, "trade:kr:005930", &serde_json::json!({"price": "71200"}));
        let q = &quotes["005930"];
        let o = q.ohlc.clone().unwrap();
        assert_eq!(
            (o.open.as_str(), o.high.as_str(), o.low.as_str(), o.close.as_str()),
            ("71000", "72500", "70000", "71200")
        );
        assert_eq!(q.day_volume, Some(112.0));
        assert_eq!(q.dir, 1);
    }

    #[test]
    fn orderbook_delta_compares_same_price() {
        let mut quotes = BTreeMap::new();
        let book = |a: &str, b: &str| {
            serde_json::json!({
                "asks": [{"price": "70100", "volume": a}],
                "bids": [{"price": "70000", "volume": b}],
                "timestamp": "2026-12-15T09:31:02.000+09:00",
            })
        };
        apply_message(&mut quotes, "orderbook:kr:005930", &book("100", "50"));
        apply_message(&mut quotes, "orderbook:kr:005930", &book("90", "60"));
        let q = &quotes["005930"];
        assert_eq!(q.asks[0], Level { price: 70100.0, qty: 90.0, delta: -10.0 });
        assert_eq!(q.bids[0], Level { price: 70000.0, qty: 60.0, delta: 10.0 });
        assert_eq!(q.book_time, "09:31:02");
    }

    #[test]
    fn time_of_keeps_hms() {
        assert_eq!(time_of("2026-12-15T01:13:23.000+09:00"), "01:13:23");
        assert_eq!(time_of("2026-12-11 종가"), "2026-12-11 종가");
    }

    #[test]
    fn decimals_follow_currency() {
        let mut q = Quote::default();
        assert_eq!(decimals("005930", &q), 0);
        assert_eq!(decimals("AAPL", &q), 2);
        q.note_frac("12.3450");
        assert_eq!(decimals("AAPL", &q), 3);
    }
}
