//! 종목 상자 하나의 상태: 실시간·REST 값을 받아 쌓고 공용 호가 상자(`book_box`)에 넘긴다. 네트워크는 쓰지 않는다

use std::collections::BTreeMap;

use serde_json::Value;
use tossinvest_brokers::kiwoom::{is_kr_code, num, split_us};
use tossinvest_tui::book_box::{self, BoxView};

/// 키움이 주는 호가 수 (위아래 각각)
pub const MAX_DEPTH: usize = 10;

fn fnum(s: &str) -> Option<f64> {
    num(s)
}

/// "093102" → "09:31:02" (날짜가 붙은 "20261217083615"면 뒤의 시각만)
fn hms(s: &str) -> String {
    let s = s.trim();
    let s = if s.len() >= 12 && s.bytes().all(|b| b.is_ascii_digit()) { &s[s.len() - 6..] } else { s };
    if s.len() >= 6 && s.is_char_boundary(6) && s[..6].bytes().all(|b| b.is_ascii_digit()) {
        format!("{}:{}:{}", &s[0..2], &s[2..4], &s[4..6])
    } else {
        s.to_string()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Level {
    pub price: f64,
    pub qty: f64,
    /// 잔량 직전대비
    pub delta: f64,
}

#[derive(Debug, Default)]
pub struct Book {
    pub code: String,
    /// 미국주식 거래소 (`ND`·`NY`·`NA`). 국내면 None, 미국인데 아직 못 찾았으면 Some("")
    pub us_exch: Option<String>,
    pub name: String,
    /// 기준가 (전일 종가). 상승·하락 색과 등락률 기준
    pub base: Option<f64>,
    pub cur: Option<f64>,
    pub change: Option<f64>,
    pub rate: Option<f64>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub volume: Option<f64>,
    /// 마지막 체결량 (+ 매수체결, - 매도체결)
    pub last_qty: Option<f64>,
    pub trade_time: String,
    pub strength: Option<f64>,
    /// 직전 체결 대비 (1 오름, -1 내림)
    pub tick: i8,
    pub asks: [Level; MAX_DEPTH],
    pub bids: [Level; MAX_DEPTH],
    pub ask_total: Option<f64>,
    pub bid_total: Option<f64>,
    pub book_time: String,
    /// 예상체결가 (동시호가 때만 0이 아님)
    pub expected: Option<f64>,
    /// 실시간 체결·호가를 한 번이라도 받았나 (그 뒤엔 REST 스냅샷으로 덮지 않음)
    pub got_trade: bool,
    pub got_book: bool,
}

pub type Fids = BTreeMap<String, String>;

impl Book {
    pub fn new(code: &str) -> Self {
        let us_exch = (!is_kr_code(code)).then(String::new);
        Self { code: code.to_string(), us_exch, ..Default::default() }
    }

    pub fn is_us(&self) -> bool {
        self.us_exch.is_some()
    }

    /// 실시간에서 REST 갱신으로 바뀔 때: 조회 값이 화면에 들어오게 하고, 조회로는 오지 않는 체결 정보를 지운다
    pub fn stop_live(&mut self) {
        (self.got_trade, self.got_book, self.tick) = (false, false, 0);
        (self.last_qty, self.strength, self.trade_time) = (None, None, String::new());
    }

    /// REST로 조회할 종목 이름: 미국은 찾은 거래소를 붙여 다시 찾지 않게 한다
    pub fn query(&self) -> String {
        match (self.us_exch.as_deref(), us_sym(self)) {
            (Some(x), Some(sym)) if !x.is_empty() && !self.name.is_empty() => format!("{x}:{sym}"),
            _ => self.code.clone(),
        }
    }

    /// `0D` 주식호가잔량 (또는 같은 FID로 바꾼 REST 스냅샷)
    pub fn apply_book(&mut self, v: &Fids) {
        let g = |fid: usize| v.get(&fid.to_string()).and_then(|s| num(s));
        for i in 0..MAX_DEPTH {
            let set = |lv: &mut Level, p: Option<f64>, q: Option<f64>, d: Option<f64>| {
                if let Some(p) = p {
                    lv.price = p.abs();
                }
                if let Some(q) = q {
                    lv.qty = q.abs();
                }
                if let Some(d) = d {
                    lv.delta = d;
                }
            };
            set(&mut self.asks[i], g(41 + i), g(61 + i), g(81 + i));
            set(&mut self.bids[i], g(51 + i), g(71 + i), g(91 + i));
        }
        if let Some(t) = g(121) {
            self.ask_total = Some(t.abs());
        }
        if let Some(t) = g(125) {
            self.bid_total = Some(t.abs());
        }
        if let Some(e) = g(23) {
            self.expected = Some(e.abs()).filter(|e| *e > 0.0);
        }
        if let Some(t) = v.get("21") {
            self.book_time = hms(t);
        }
    }

    /// `0B` 주식체결
    pub fn apply_trade(&mut self, v: &Fids) {
        let g = |k: &str| v.get(k).and_then(|s| num(s));
        if let Some(p) = g("10").map(f64::abs) {
            if let Some(prev) = self.cur {
                self.tick = if p > prev {
                    1
                } else if p < prev {
                    -1
                } else {
                    0
                };
            }
            self.cur = Some(p);
        }
        if let Some(c) = g("11") {
            self.change = Some(c);
            if self.base.is_none() {
                self.base = self.cur.map(|p| p - c);
            }
        }
        if let Some(r) = v.get("12").and_then(|s| fnum(s)) {
            self.rate = Some(r);
        }
        if let Some(x) = g("13") {
            self.volume = Some(x.abs());
        }
        if let Some(x) = g("15") {
            self.last_qty = Some(x);
        }
        for (k, slot) in [("16", &mut self.open), ("17", &mut self.high), ("18", &mut self.low)] {
            if let Some(x) = g(k) {
                *slot = Some(x.abs());
            }
        }
        // 고가·저가는 체결가를 넘지 않게 (모의투자 서버는 시고저가 갱신되지 않고 전일 종가로 올 때가 있음)
        if let Some(p) = self.cur.filter(|p| *p > 0.0) {
            self.high = Some(self.high.map_or(p, |h| h.max(p)));
            self.low = Some(self.low.filter(|l| *l > 0.0).map_or(p, |l| l.min(p)));
        }
        if let Some(s) = v.get("228").and_then(|s| fnum(s)) {
            self.strength = Some(s);
        }
        // 미국주식(FE)은 51020 현지 체결시간(초 단위)이 따로 온다. 있으면 그걸 쓴다
        let local = v.get("51020").map(|t| t.trim()).filter(|t| !t.is_empty() && t.bytes().any(|b| b != b'0'));
        if let Some(t) = local.or(v.get("20").map(String::as_str)) {
            self.trade_time = hms(t);
        }
    }

    /// `ka10001` 주식기본정보: 종목명·기준가, 실시간 체결이 아직 없으면 현재가도
    pub fn apply_info(&mut self, v: &Value) {
        let s = |k: &str| v[k].as_str().unwrap_or("");
        let n = |k: &str| num(s(k));
        if !s("stk_nm").trim().is_empty() {
            self.name = s("stk_nm").trim().to_string();
        }
        if let Some(b) = n("base_pric").map(f64::abs).filter(|b| *b > 0.0) {
            self.base = Some(b);
        }
        if self.got_trade {
            return;
        }
        self.cur = n("cur_prc").map(f64::abs).filter(|p| *p > 0.0).or(self.cur);
        self.change = n("pred_pre").or(self.change);
        self.rate = fnum(s("flu_rt")).or(self.rate);
        self.volume = n("trde_qty").map(f64::abs).or(self.volume);
        self.open = n("open_pric").map(f64::abs).filter(|p| *p > 0.0).or(self.open);
        self.high = n("high_pric").map(f64::abs).filter(|p| *p > 0.0).or(self.high);
        self.low = n("low_pric").map(f64::abs).filter(|p| *p > 0.0).or(self.low);
    }
}

/// 실시간 데이터의 종목 → 화면 상자 번호. 미국주식은 거래소가 붙어 올 수도 있어 느슨하게 맞춘다
pub fn find_book(books: &[Book], item: &str) -> Option<usize> {
    let item = item.trim();
    if let Some(i) = books.iter().position(|b| b.code == item || us_sym(b) == Some(item)) {
        return Some(i);
    }
    let hits: Vec<usize> = books
        .iter()
        .enumerate()
        .filter(|(_, b)| us_sym(b).is_some_and(|s| item.ends_with(s) || item.starts_with(s)))
        .map(|(i, _)| i)
        .collect();
    (hits.len() == 1).then(|| hits[0])
}

/// 미국주식 상자의 티커 (거래소 접두어 없이)
pub fn us_sym(b: &Book) -> Option<&str> {
    b.us_exch.as_ref()?;
    split_us(&b.code).map(|(_, s)| s)
}

/// `ka10004` 주식호가 응답을 `0D`와 같은 FID 맵으로 바꾼다
pub fn snapshot_fids(v: &Value) -> Fids {
    let mut m = Fids::new();
    let mut put = |fid: usize, key: &str| {
        if let Some(s) = v[key].as_str().filter(|s| !s.trim().is_empty()) {
            m.insert(fid.to_string(), s.to_string());
        }
    };
    for lv in 1..=MAX_DEPTH {
        let i = lv - 1;
        let (sp, sq, bp, bq) = if lv == 1 {
            ("sel_fpr_bid".to_string(), "sel_fpr_req".to_string(), "buy_fpr_bid".to_string(), "buy_fpr_req".to_string())
        } else {
            (
                format!("sel_{lv}th_pre_bid"),
                format!("sel_{lv}th_pre_req"),
                format!("buy_{lv}th_pre_bid"),
                format!("buy_{lv}th_pre_req"),
            )
        };
        put(41 + i, &sp);
        put(61 + i, &sq);
        put(81 + i, &format!("sel_{lv}th_pre_req_pre"));
        put(51 + i, &bp);
        put(71 + i, &bq);
        put(91 + i, &format!("buy_{lv}th_pre_req_pre"));
    }
    put(121, "tot_sel_req");
    put(125, "tot_buy_req");
    put(21, "bid_req_base_tm");
    m
}

/// `usa20101` 미국주식 10호가 응답을 `FT`(= `0D`)와 같은 FID 맵으로 바꾼다
pub fn us_snapshot_fids(v: &Value) -> Fids {
    let mut m = Fids::new();
    let mut put = |fid: usize, key: &str| {
        if let Some(s) = v[key].as_str().filter(|s| !s.trim().is_empty()) {
            m.insert(fid.to_string(), s.to_string());
        }
    };
    for lv in 1..=MAX_DEPTH {
        let i = lv - 1;
        put(41 + i, &format!("sel_{lv}bid"));
        put(61 + i, &format!("sel_{lv}bid_req"));
        put(81 + i, &format!("sel_{lv}bid_jub_pre"));
        put(51 + i, &format!("buy_{lv}bid"));
        put(71 + i, &format!("buy_{lv}bid_req"));
        put(91 + i, &format!("buy_{lv}bid_jub_pre"));
    }
    put(121, "tot_sel_req");
    put(125, "tot_buy_req");
    put(21, "bid_tm");
    m
}

impl Book {
    /// 공용 호가 상자(`book_box`)에 넘길 값
    pub fn view(&self) -> BoxView {
        let lv = |l: &Level| book_box::Level { price: l.price, qty: l.qty, delta: l.delta };
        // 미국주식은 센트(1달러 미만은 0.0001달러) 단위
        let decimals = match (&self.us_exch, self.cur) {
            (None, _) => 0,
            (Some(_), Some(p)) if p > 0.0 && p < 1.0 => 4,
            (Some(_), _) => 2,
        };
        let code = match (self.us_exch.as_deref(), us_sym(self)) {
            (Some(x), Some(sym)) if !x.is_empty() => format!("{x}:{sym}"),
            _ => self.code.clone(),
        };
        BoxView {
            title: if self.name.is_empty() { code } else { format!("{}({code})", self.name) },
            decimals,
            base: self.base,
            cur: self.cur,
            change: self.change,
            rate: self.rate,
            tick: self.tick,
            volume: self.volume,
            last_qty: self.last_qty,
            neutral_qty: false,
            trade_time: self.trade_time.clone(),
            strength: self.strength,
            expected: self.expected,
            open: self.open,
            high: self.high,
            low: self.low,
            asks: self.asks.iter().map(lv).collect(),
            bids: self.bids.iter().map(lv).collect(),
            ask_total: self.ask_total,
            bid_total: self.bid_total,
            book_time: self.book_time.clone(),
        }
    }
}

pub fn screen(books: &[Book], depth: usize, status: &str, cols: usize) -> String {
    let boxes: Vec<Vec<String>> = books.iter().map(|b| book_box::book_box(&b.view(), depth)).collect();
    book_box::screen(&boxes, status, cols)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tossinvest_brokers::kiwoom::{is_no_symbol, us_snapshot_found};
    use tossinvest_brokers::kiwoom_rest::short_err;
    use tossinvest_tui::book_box::BOLD;

    use super::*;

    fn fids(pairs: &[(&str, &str)]) -> Fids {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn plain(s: &str) -> String {
        let mut out = String::new();
        let mut esc = false;
        for ch in s.chars() {
            if esc {
                esc = !ch.is_ascii_alphabetic();
            } else if ch == '\x1b' {
                esc = true;
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    fn polled_quotes_reach_a_book_that_was_live() {
        let mut b = Book::new("NVDA");
        assert_eq!(b.query(), "NVDA", "거래소를 찾기 전");
        b.us_exch = Some("ND".into());
        b.apply_info(&json!({"stk_nm": "엔비디아", "cur_prc": "+130.00"}));
        assert_eq!(b.query(), "ND:NVDA");
        b.apply_trade(&fids(&[("10", "+131.00"), ("15", "+3"), ("20", "093102")]));
        b.got_trade = true;
        b.apply_info(&json!({"cur_prc": "+129.00"}));
        assert_eq!(b.cur, Some(131.0), "실시간일 때는 조회 값으로 덮지 않음");
        b.stop_live();
        b.apply_info(&json!({"cur_prc": "+129.00"}));
        assert_eq!((b.cur, b.last_qty, b.trade_time.as_str()), (Some(129.0), None, ""));
    }

    #[test]
    fn parses_signed_numbers() {
        assert_eq!(num("+70000"), Some(70000.0));
        assert_eq!(num("-69,900"), Some(-69900.0));
        assert_eq!(num(" 0 "), Some(0.0));
        assert_eq!(num(""), None);
        assert_eq!(fnum("+2.15"), Some(2.15));
        assert_eq!(hms("093102"), "09:31:02");
    }

    #[test]
    fn applies_realtime_book_and_trade() {
        let mut b = Book::new("005930");
        b.apply_book(&fids(&[
            ("21", "093102"),
            ("41", "+70100"),
            ("61", "1234"),
            ("81", "+12"),
            ("51", "-70000"),
            ("71", "5678"),
            ("91", "-3"),
            ("121", "100000"),
            ("125", "200000"),
            ("23", "0"),
        ]));
        assert_eq!(b.asks[0], Level { price: 70100.0, qty: 1234.0, delta: 12.0 });
        assert_eq!(b.bids[0], Level { price: 70000.0, qty: 5678.0, delta: -3.0 });
        assert_eq!((b.ask_total, b.bid_total), (Some(100000.0), Some(200000.0)));
        assert_eq!(b.book_time, "09:31:02");
        assert_eq!(b.expected, None);

        b.apply_trade(&fids(&[("10", "+70100"), ("11", "+100"), ("12", "+0.14"), ("15", "+7"), ("20", "093103")]));
        assert_eq!(b.cur, Some(70100.0));
        assert_eq!(b.base, Some(70000.0)); // 현재가 - 전일대비
        assert_eq!(b.last_qty, Some(7.0));
        b.apply_trade(&fids(&[("10", "-69900"), ("15", "-3")]));
        assert_eq!(b.tick, -1);
    }

    #[test]
    fn rest_snapshot_maps_to_book_fids() {
        let v = json!({
            "sel_fpr_bid": "+70100", "sel_fpr_req": "1234", "sel_1th_pre_req_pre": "+5",
            "sel_2th_pre_bid": "+70200", "sel_2th_pre_req": "99",
            "buy_fpr_bid": "70000", "buy_fpr_req": "777",
            "buy_3th_pre_bid": "-69800", "buy_3th_pre_req": "55",
            "tot_sel_req": "1000", "tot_buy_req": "2000", "bid_req_base_tm": "153000",
        });
        let mut b = Book::new("005930");
        b.apply_book(&snapshot_fids(&v));
        assert_eq!(b.asks[0], Level { price: 70100.0, qty: 1234.0, delta: 5.0 });
        assert_eq!(b.asks[1].price, 70200.0);
        assert_eq!(b.bids[0], Level { price: 70000.0, qty: 777.0, delta: 0.0 });
        assert_eq!(b.bids[2], Level { price: 69800.0, qty: 55.0, delta: 0.0 });
        assert_eq!(b.book_time, "15:30:00");
    }

    #[test]
    fn info_does_not_override_realtime_trade() {
        let mut b = Book::new("005930");
        b.apply_trade(&fids(&[("10", "+71000"), ("11", "+1000")]));
        b.got_trade = true;
        b.apply_info(&json!({"stk_nm": "삼성전자", "base_pric": "70000", "cur_prc": "+70500"}));
        assert_eq!(b.name, "삼성전자");
        assert_eq!(b.cur, Some(71000.0));
        assert_eq!(b.base, Some(70000.0));
    }

    #[test]
    fn box_lines_have_fixed_width() {
        let mut b = Book::new("005930");
        b.apply_info(&json!({"stk_nm": "삼성전자", "base_pric": "70000", "cur_prc": "+70100", "pred_pre": "+100", "flu_rt": "+0.14", "trde_qty": "1234567"}));
        b.apply_book(&fids(&[
            ("41", "+70100"),
            ("61", "1234"),
            ("51", "70000"),
            ("71", "5678"),
            ("121", "9"),
            ("125", "11"),
            ("21", "093102"),
        ]));
        b.last_qty = Some(-12.0);
        let lines = book_box::book_box(&b.view(), 5);
        assert_eq!(lines.len(), 5 * 2 + 6);
        for l in &lines {
            assert_eq!(tossinvest_tui::text::vis_w(l), book_box::BOX_W, "{:?}", plain(l));
        }
        let all = lines.iter().map(|l| plain(l)).collect::<Vec<_>>().join("\n");
        assert!(all.contains("삼성전자(005930)"), "{all}");
        assert!(all.contains("70,100"), "{all}");
        assert!(all.contains("+0.14"), "{all}");
        // 현재가 호가는 반전 표시
        assert!(lines.iter().any(|l| l.contains(&format!("{}{BOLD}", book_box::REV))));
    }

    #[test]
    fn us_book() {
        assert!(is_kr_code("005930_NX") && !is_kr_code("NVDA") && !is_kr_code("ABCDEF"));

        let mut books = vec![Book::new("005930"), Book::new("NVDA"), Book::new("NY:IBM")];
        assert!(!books[0].is_us() && books[1].is_us() && books[2].is_us());
        assert_eq!(find_book(&books, "NVDA"), Some(1));
        assert_eq!(find_book(&books, "IBM"), Some(2));
        assert_eq!(find_book(&books, "NDNVDA"), Some(1));
        assert_eq!(find_book(&books, "005930"), Some(0));

        let v = json!({
            "stk_nm": "엔비디아", "base_pric": "180.00", "cur_prc": "+187.25", "pred_pre": "+7.25", "flu_rt": "+4.03",
            "sel_1bid": "+187.26", "sel_1bid_req": "300", "sel_1bid_jub_pre": "+10",
            "buy_1bid": "+187.25", "buy_1bid_req": "120", "buy_2bid": "+187.24", "buy_2bid_req": "50",
            "tot_sel_req": "3000", "tot_buy_req": "2500", "bid_tm": "103015",
        });
        assert!(us_snapshot_found(&v));
        assert!(!us_snapshot_found(&json!({"stk_nm": "", "cur_prc": "0"})));
        let b = &mut books[1];
        b.us_exch = Some("ND".into());
        b.apply_info(&v);
        b.apply_book(&us_snapshot_fids(&v));
        assert_eq!(b.asks[0], Level { price: 187.26, qty: 300.0, delta: 10.0 });
        assert_eq!(b.bids[1].price, 187.24);
        assert_eq!(b.base, Some(180.0));
        b.apply_trade(&fids(&[("10", "+187.30"), ("15", "+5")]));
        assert_eq!(b.tick, 1);
        let view = b.view();
        assert_eq!(view.title, "엔비디아(ND:NVDA)");
        assert_eq!(view.decimals, 2);
        let all: String = book_box::book_box(&view, 3).iter().map(|l| plain(l)).collect::<Vec<_>>().join("\n");
        assert!(all.contains("187.30") && all.contains("187.26"), "{all}");
    }

    #[test]
    fn us_errors_and_high_low() {
        let m = "키움 usa20101 실패 (7): 서비스를 처리하는 중에 오류가 발생했습니다[1903:종목 정보가 없습니다]";
        assert!(is_no_symbol(m));
        assert_eq!(short_err(m), "1903:종목 정보가 없습니다");

        let mut b = Book::new("NVDA");
        b.apply_info(
            &json!({"base_pric": "123.28", "open_pric": "123.28", "high_pric": "123.28", "low_pric": "123.28"}),
        );
        b.apply_trade(&fids(&[("10", "+129.52"), ("16", "123.28"), ("17", "123.28"), ("18", "123.28")]));
        assert_eq!((b.open, b.high, b.low), (Some(123.28), Some(129.52), Some(123.28)));
    }

    #[test]
    fn us_trade_time_prefers_local_fid() {
        let mut b = Book::new("NVDA");
        b.apply_trade(&fids(&[("10", "+128.80"), ("20", "083600"), ("51020", "083615")]));
        assert_eq!(b.trade_time, "08:36:15");
        b.apply_trade(&fids(&[("20", "083700"), ("51020", "20261217083742")]));
        assert_eq!(b.trade_time, "08:37:42");
        b.apply_trade(&fids(&[("20", "083800"), ("51020", "000000")]));
        assert_eq!(b.trade_time, "08:38:00");
    }
}
