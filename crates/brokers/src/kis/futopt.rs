//! 국내 선물·옵션의 종목 목록과 조회(REST). 실시간은 [`super::live`]

use anyhow::Result;
use serde_json::Value;
use tossinvest_core::futopt::{Book, Contract, Kind, Level, Product, Quote, Session};
use tossinvest_core::value::num;

use super::{hms, positive, Kis};

const PATH: &str = "domestic-futureoption/v1/quotations";

/// 시장 분류 코드. 종목코드는 주간과 야간이 같고 이 값으로만 갈린다
fn market(c: &Contract, session: Session) -> &'static str {
    match (c.product == Product::Stock, c.kind == Kind::Future, session) {
        (true, true, _) => "JF",
        (true, false, _) => "JO",
        (false, true, Session::Day) => "F",
        (false, true, Session::Night) => "CM",
        (false, false, Session::Day) => "O",
        (false, false, Session::Night) => "EU",
    }
}

impl Kis {
    /// 선물·옵션 호가 5단계
    pub async fn fo_book(&mut self, c: &Contract, session: Session) -> Result<Book> {
        let path = format!("{PATH}/inquire-asking-price");
        let v = self.get(&path, "FHMIF10010000", market(c, session), &c.code).await?;
        Ok(parse_book(one(&v["output2"])))
    }

    /// 선물·옵션 현재가
    pub async fn fo_quote(&mut self, c: &Contract, session: Session) -> Result<Quote> {
        let path = format!("{PATH}/inquire-price");
        let v = self.get(&path, "FHMIF10000000", market(c, session), &c.code).await?;
        Ok(parse_quote(one(&v["output1"]), c.kind))
    }
}

/// 객체이거나 한 칸짜리 배열
pub(crate) fn one(v: &Value) -> &Value {
    v.get(0).unwrap_or(v)
}

/// 전일 대비. 부호가 따로 와서(4 하한, 5 하락) 크기에 붙인다
pub(super) fn signed(size: Option<f64>, sign: &str) -> Option<f64> {
    size.map(|x| if matches!(sign, "4" | "5") { -x.abs() } else { x.abs() })
}

/// 내재변동성(%). 지수옵션은 34.5, 주식옵션은 0.4855처럼 비율로 온다. 0은 값이 없다는 뜻
pub(super) fn volatility(raw: Option<f64>) -> Option<f64> {
    raw.filter(|x| *x > 0.0).map(|x| if x < 3.0 { x * 100.0 } else { x })
}

/// 델타. 야간옵션과 주식옵션은 행사가와 상관없이 0이나 1로만 오므로 그런 값은 버린다
pub(super) fn delta(raw: Option<f64>) -> Option<f64> {
    raw.filter(|x| (0.0001..0.9999).contains(&x.abs()))
}

pub(crate) fn parse_book(o: &Value) -> Book {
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

pub(crate) fn parse_quote(o: &Value, kind: Kind) -> Quote {
    let price = positive(&o["futs_prpr"]);
    let sign = o["prdy_vrss_sign"].as_str().unwrap_or("");
    let greek = |k: &str| num(&o[k]).filter(|_| kind != Kind::Future);
    Quote {
        price,
        change: signed(num(&o["futs_prdy_vrss"]), sign).filter(|_| price.is_some()),
        rate: signed(num(&o["futs_prdy_ctrt"]), sign).filter(|_| price.is_some()),
        open: positive(&o["futs_oprc"]),
        high: positive(&o["futs_hgpr"]),
        low: positive(&o["futs_lwpr"]),
        volume: num(&o["acml_vol"]),
        open_interest: num(&o["hts_otst_stpl_qty"]),
        iv: volatility(greek("hts_ints_vltl")),
        delta: delta(greek("delta_val")),
        ..Default::default()
    }
}

/// 상장된 지수 선물과 옵션. 야간장도 같은 종목코드를 쓴다
pub async fn fetch_contracts(http: &reqwest::Client) -> Result<Vec<Contract>> {
    super::master(http, "fo_idx_code_mts", "kis-futopt.mst", "선물·옵션 종목 목록", parse_index).await
}

/// 상장된 주식(ETF 포함) 선물과 옵션
pub async fn fetch_stock_contracts(http: &reqwest::Client) -> Result<Vec<Contract>> {
    super::master(http, "fo_stk_code_mts", "kis-stock-futopt.mst", "주식 선물·옵션 종목 목록", parse_stock).await
}

/// 상품종류 칸 → 상품, 선물·콜·풋, 위클리의 만기 요일(월 M, 목 T). 스프레드와 모르는 종류는 None
fn index_kind(s: &str) -> Option<(Product, Kind, &'static str)> {
    use Kind::*;
    Some(match s {
        "1" => (Product::Kospi200, Future, ""),
        "5" => (Product::Kospi200, Call, ""),
        "6" => (Product::Kospi200, Put, ""),
        "B" => (Product::Mini, Future, ""),
        "D" => (Product::Mini, Call, ""),
        "E" => (Product::Mini, Put, ""),
        "3" => (Product::Kosdaq150, Future, ""),
        "J" => (Product::Kosdaq150, Call, ""),
        "K" => (Product::Kosdaq150, Put, ""),
        "L" => (Product::Weekly, Call, "T"),
        "M" => (Product::Weekly, Put, "T"),
        "N" => (Product::Weekly, Call, "M"),
        "O" => (Product::Weekly, Put, "M"),
        "P" => (Product::KosdaqWeekly, Call, "T"),
        "Q" => (Product::KosdaqWeekly, Put, "T"),
        "R" => (Product::KosdaqWeekly, Call, "M"),
        "S" => (Product::KosdaqWeekly, Put, "M"),
        _ => return None,
    })
}

fn stock_kind(s: &str) -> Option<(Product, Kind, &'static str)> {
    let kind = match s {
        "1" | "3" | "7" => Kind::Future,
        "5" => Kind::Call,
        "6" => Kind::Put,
        _ => return None,
    };
    Some((Product::Stock, kind, ""))
}

fn parse_index(raw: &[u8]) -> Vec<Contract> {
    parse_master(raw, index_kind)
}

fn parse_stock(raw: &[u8]) -> Vec<Contract> {
    parse_master(raw, stock_kind)
}

/// 이름 속의 만기: "202703", 위클리는 "2701W1"에 요일을 붙여 "202701W1M"
fn term(name: &str, day: &str) -> Option<String> {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let six = |t: &&str| t.len() == 6 && t.is_ascii();
    if day.is_empty() {
        return name.split_whitespace().filter(six).find(|t| digits(t)).map(String::from);
    }
    let week = |t: &&str| digits(&t[..4]) && t.as_bytes()[4] == b'W' && digits(&t[5..]);
    name.split_whitespace().filter(six).find(week).map(|t| format!("20{t}{day}"))
}

/// 한 줄은 `|`로 나뉜 CP949: 상품종류, 단축코드, 표준코드, 이름, ATM구분(1 등가격), 행사가, 월물순번, 기초자산 코드, 기초자산 이름.
/// 만기는 이름에만 있다 ("F 202703", "위클리C 2701W1   800.0"). 이름의 행사가는 반올림된 것이 있어 쓰지 않는다
fn parse_master(raw: &[u8], kinds: fn(&str) -> Option<(Product, Kind, &'static str)>) -> Vec<Contract> {
    let text = encoding_rs::EUC_KR.decode(raw).0;
    let line = |l: &str| {
        let f: Vec<&str> = l.split('|').map(str::trim).collect();
        let (product, kind, day) = kinds(f.first()?)?;
        let month = term(f.get(3)?, day)?;
        let strike: f64 = f.get(5)?.parse().ok()?;
        (!f[1].is_empty() && (kind == Kind::Future || strike > 0.0)).then(|| Contract {
            code: f[1].into(),
            kind,
            product,
            under: f.get(7).copied().unwrap_or("").into(),
            under_name: f.get(8).copied().unwrap_or("").into(),
            month,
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

    /// 읽은 줄마다 "코드 상품 종류 월물 행사가 기초자산"
    fn rows(text: &str, parse: fn(&[u8]) -> Vec<Contract>) -> Vec<String> {
        let show = |c: &Contract| {
            let atm = if c.atm { " atm" } else { "" };
            format!("{} {:?} {:?} {} {} {}{atm}", c.code, c.product, c.kind, c.month, c.strike, c.under_name)
        };
        parse(&encoding_rs::EUC_KR.encode(text).0).iter().map(show).collect()
    }

    /// 실제 파일(2026-12-30)에서 옮긴 줄
    #[test]
    fn index_master_covers_every_product() {
        let text = "1|A01703|KR4A01730006|F 202703| |00000.00|1|2001|KOSPI200\n\
                    2|D0170301|KR4D017376S6|SP 2703-2706| |00000.00|1|2001|KOSPI200\n\
                    5|B01701607|KR4B01716079|C 202701   607.5|2|00607.50| |2001|KOSPI200\n\
                    B|A05701|KR4A05710004|미니F 202701| |00000.00|1|2001|KOSPI200\n\
                    D|B05701800|KR4B05718006|미니C 202701   800.0|1|00800.00| |2001|KOSPI200\n\
                    3|A06703|KR4A06730001|코스닥150F 202703| |00000.00|1|3003|KSQ150\n\
                    J|B06701022|KR4B06710226|코스닥150C 202701 1,225|1|01225.00| |3003|KSQ150\n\
                    L|B09FSW800|KR4B09FS8009|위클리C 2701W1   800.0|1|00800.00| |2001|KOSPI200\n\
                    N|BAFCDW800|KR4BAFCD8009|위클리M C 2701W1   800.0|1|00800.00| |2001|KOSPI200\n\
                    R|BAK62W046|KR4BAK620466|코스닥위클리M C 2701W1 1,225|1|01225.00| |3003|KSQ150\n";
        assert_eq!(
            rows(text, parse_index),
            [
                "A01703 Kospi200 Future 202703 0 KOSPI200",
                "B01701607 Kospi200 Call 202701 607.5 KOSPI200",
                "A05701 Mini Future 202701 0 KOSPI200",
                "B05701800 Mini Call 202701 800 KOSPI200 atm",
                "A06703 Kosdaq150 Future 202703 0 KSQ150",
                "B06701022 Kosdaq150 Call 202701 1225 KSQ150 atm",
                "B09FSW800 Weekly Call 202701W1T 800 KOSPI200 atm",
                "BAFCDW800 Weekly Call 202701W1M 800 KOSPI200 atm",
                "BAK62W046 KosdaqWeekly Call 202701W1M 1225 KSQ150 atm",
            ]
        );
    }

    #[test]
    fn stock_master_reads_strikes_from_their_own_column() {
        let text = "1|A11701|KR4A11710006|삼성전자   F 202701 (  10)| |00000.00|1|005930|삼성전자\n\
                    2|4GNW0401|KR44GNW4W5S8|금양       SP 2504-2505 (  10)| |00000.00|1|001570|금양\n\
                    3|AEY703|KR4AEY730001|에코프로비 F 202703 (  10)*| |00000.00|3|247540|에코프로비엠\n\
                    5|B48703112|KR4B48731123|미래에셋증 C 202703    43,700(  10)*|3|00043749| |006800|미래에셋증권\n\
                    6|C11701086|KR4C11710863|삼성전자   P 202701   180,000(  10)|1|00180000| |005930|삼성전자\n\
                    7|AM0703|KR4AM0730002|KODEX 삼성그룹 F 202703| |00000.00|1|102780|KODEX 삼성그룹\n";
        assert_eq!(
            rows(text, parse_stock),
            [
                "A11701 Stock Future 202701 0 삼성전자",
                "AEY703 Stock Future 202703 0 에코프로비엠",
                "B48703112 Stock Call 202703 43749 미래에셋증권",
                "C11701086 Stock Put 202701 180000 삼성전자 atm",
                "AM0703 Stock Future 202703 0 KODEX 삼성그룹",
            ]
        );
    }

    #[test]
    fn volatility_is_percent_and_dummy_deltas_are_dropped() {
        assert_eq!([Some(0.5), Some(34.5), Some(0.0), None].map(volatility), [Some(50.0), Some(34.5), None, None]);
        assert_eq!([Some(1.0), Some(-0.0), Some(-0.46)].map(delta), [None, None, Some(-0.46)]);
    }

    #[test]
    fn each_product_has_its_market() {
        let of = |product, kind| Contract { product, kind, ..Default::default() };
        let go = |p, k, s| market(&of(p, k), s);
        assert_eq!(go(Product::Stock, Kind::Future, Session::Day), "JF");
        assert_eq!(go(Product::Stock, Kind::Put, Session::Day), "JO");
        assert_eq!(go(Product::Mini, Kind::Future, Session::Night), "CM");
        assert_eq!(go(Product::Weekly, Kind::Call, Session::Night), "EU");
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
