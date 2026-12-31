//! 코스피200 선물·옵션의 종목 목록과 조회(REST). 실시간은 [`super::live`]

use anyhow::Result;
use serde_json::Value;
use tossinvest_core::futopt::{Book, Contract, Kind, Level, Quote, Session};
use tossinvest_core::value::num;

use super::{hms, positive, Kis};

const PATH: &str = "domestic-futureoption/v1/quotations";

/// 시장 분류 코드. 종목코드는 주간과 야간이 같고 이 값으로만 갈린다
fn market(kind: Kind, session: Session) -> &'static str {
    match (kind == Kind::Future, session) {
        (true, Session::Day) => "F",
        (true, Session::Night) => "CM",
        (false, Session::Day) => "O",
        (false, Session::Night) => "EU",
    }
}

impl Kis {
    /// 선물·옵션 호가 5단계
    pub async fn fo_book(&mut self, c: &Contract, session: Session) -> Result<Book> {
        let path = format!("{PATH}/inquire-asking-price");
        let v = self.get(&path, "FHMIF10010000", market(c.kind, session), &c.code).await?;
        Ok(parse_book(one(&v["output2"])))
    }

    /// 선물·옵션 현재가
    pub async fn fo_quote(&mut self, c: &Contract, session: Session) -> Result<Quote> {
        let path = format!("{PATH}/inquire-price");
        let v = self.get(&path, "FHMIF10000000", market(c.kind, session), &c.code).await?;
        Ok(parse_quote(one(&v["output1"]), c.kind))
    }
}

/// 객체이거나 한 칸짜리 배열
fn one(v: &Value) -> &Value {
    v.get(0).unwrap_or(v)
}

/// 전일 대비. 부호가 따로 와서(4 하한, 5 하락) 크기에 붙인다
pub(super) fn signed(size: Option<f64>, sign: &str) -> Option<f64> {
    size.map(|x| if matches!(sign, "4" | "5") { -x.abs() } else { x.abs() })
}

fn parse_book(o: &Value) -> Book {
    let side = |price: &str, qty: &str| -> Vec<Level> {
        (1..=5)
            .filter_map(|i| {
                let price = positive(&o[format!("{price}{i}")])?;
                Some(Level { price, qty: num(&o[format!("{qty}{i}")]).unwrap_or(0.0) })
            })
            .collect()
    };
    Book {
        asks: side("futs_askp", "askp_rsqn"),
        bids: side("futs_bidp", "bidp_rsqn"),
        ask_total: num(&o["total_askp_rsqn"]),
        bid_total: num(&o["total_bidp_rsqn"]),
        time: hms(&o["aspr_acpt_hour"]),
    }
}

fn parse_quote(o: &Value, kind: Kind) -> Quote {
    let price = positive(&o["futs_prpr"]);
    let sign = o["prdy_vrss_sign"].as_str().unwrap_or("");
    let greek = |k: &str| num(&o[k]).filter(|x| kind != Kind::Future && *x != 0.0);
    Quote {
        price,
        change: signed(num(&o["futs_prdy_vrss"]), sign).filter(|_| price.is_some()),
        rate: signed(num(&o["futs_prdy_ctrt"]), sign).filter(|_| price.is_some()),
        open: positive(&o["futs_oprc"]),
        high: positive(&o["futs_hgpr"]),
        low: positive(&o["futs_lwpr"]),
        volume: num(&o["acml_vol"]),
        open_interest: num(&o["hts_otst_stpl_qty"]),
        iv: greek("hts_ints_vltl"),
        delta: greek("delta_val"),
        ..Default::default()
    }
}

/// 상장된 코스피200 선물과 옵션 (미니·위클리·스프레드는 뺀다). 야간장도 같은 종목코드를 쓴다
pub async fn fetch_contracts(http: &reqwest::Client) -> Result<Vec<Contract>> {
    super::master(http, "fo_idx_code_mts", "kis-futopt.mst", "선물·옵션 종목 목록", parse_master).await
}

/// 한 줄은 `|`로 나뉜 CP949: 상품종류, 단축코드, 표준코드, 이름, ATM구분(1 등가격), 행사가, 월물순번, 기초자산 코드, 기초자산 이름.
/// 만기는 이름에만 있다 ("F 202703", "C 202701   605.0")
fn parse_master(raw: &[u8]) -> Vec<Contract> {
    let text = encoding_rs::EUC_KR.decode(raw).0;
    let line = |l: &str| {
        let f: Vec<&str> = l.split('|').map(str::trim).collect();
        let kind = match *f.first()? {
            "1" => Kind::Future,
            "5" => Kind::Call,
            "6" => Kind::Put,
            _ => return None,
        };
        let month = f.get(3)?.split_whitespace().nth(1)?;
        let strike: f64 = f.get(5)?.parse().ok()?;
        let valid = month.len() == 6 && month.bytes().all(|b| b.is_ascii_digit()) && !f[1].is_empty();
        (valid && (kind == Kind::Future || strike > 0.0)).then(|| Contract {
            code: f[1].into(),
            kind,
            month: month.into(),
            strike,
            atm: f[4] == "1",
        })
    };
    text.lines().filter_map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{issued, kis, TOKEN};
    use super::*;
    use crate::mock_http::{MockServer, Reply};
    use serde_json::json;

    #[test]
    fn master_keeps_kospi200_futures_and_monthly_options() {
        // 실제 파일(2026-12-30)에서 옮긴 줄
        let text = "1|A01703|KR4A01730006|F 202703| |00000.00|1|2001|KOSPI200\n\
                    2|D0170301|KR4D017376S6|SP 2703-2706| |00000.00|1|2001|KOSPI200\n\
                    5|B01701607|KR4B01716079|C 202701   607.5|2|00607.50| |2001|KOSPI200\n\
                    6|C01701800|KR4C01718009|P 202701   800.0|1|00800.00| |2001|KOSPI200\n\
                    B|A05701|KR4A05710004|미니F 202701| |00000.00|1|2001|KOSPI200\n\
                    L|B09FRW630|KR4B09FR6301|위클리C 2612W5   630.0|2|00630.00| |2001|KOSPI200\n";
        let got = parse_master(&encoding_rs::EUC_KR.encode(text).0);
        let c = |code: &str, kind, month: &str, strike, atm| Contract {
            code: code.into(),
            kind,
            month: month.into(),
            strike,
            atm,
        };
        assert_eq!(
            got,
            [
                c("A01703", Kind::Future, "202703", 0.0, false),
                c("B01701607", Kind::Call, "202701", 607.5, false),
                c("C01701800", Kind::Put, "202701", 800.0, true),
            ]
        );
    }

    #[tokio::test]
    async fn night_uses_its_own_market_code() {
        const BOOK: &str = "GET /uapi/domestic-futureoption/v1/quotations/inquire-asking-price";
        const PRICE: &str = "GET /uapi/domestic-futureoption/v1/quotations/inquire-price";
        let s = MockServer::start().await;
        let ok = |v: Value| Reply::json(200, v);
        let book = json!({"rt_cd": "0", "output1": {}, "output2": {"aspr_acpt_hour": "181530",
            "futs_askp1": "800.10", "askp_rsqn1": "12", "futs_askp2": "0.00", "askp_rsqn2": "0",
            "futs_bidp1": "800.05", "bidp_rsqn1": "7", "total_askp_rsqn": "12", "total_bidp_rsqn": "7"}});
        let price = json!({"rt_cd": "0", "output1": {"futs_prpr": "3.15", "prdy_vrss_sign": "5", "futs_prdy_vrss": "-0.25",
            "futs_prdy_ctrt": "-7.35", "futs_oprc": "0.00", "acml_vol": "120", "hts_ints_vltl": "18.2", "delta_val": "0.51"}});
        s.on(TOKEN, [issued("t")]).on(BOOK, [ok(book)]).on(PRICE, [ok(price)]);
        let mut k = kis(&s, "futopt");
        let fut = Contract { code: "A01703".into(), ..Default::default() };
        let b = k.fo_book(&fut, Session::Night).await.unwrap();
        assert_eq!((b.asks.len(), b.bids[0], b.time.as_str()), (1, Level { price: 800.05, qty: 7.0 }, "18:15:30"));
        let call = Contract { code: "B01701800".into(), kind: Kind::Call, ..Default::default() };
        let q = k.fo_quote(&call, Session::Day).await.unwrap();
        assert_eq!((q.price, q.change, q.rate, q.open), (Some(3.15), Some(-0.25), Some(-7.35), None));
        assert_eq!((q.iv, q.delta), (Some(18.2), Some(0.51)));
        let asked = |on| s.requests(on)[0].query.clone();
        assert!(asked(BOOK).contains("FID_COND_MRKT_DIV_CODE=CM"), "{}", asked(BOOK));
        assert!(asked(PRICE).contains("FID_COND_MRKT_DIV_CODE=O"), "{}", asked(PRICE));
    }
}
