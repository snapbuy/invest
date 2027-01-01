//! 한국투자증권 국내주식 계좌 조회 (읽기만). 해외주식, 채권, 선물·옵션 잔고는 보지 않는다
//!
//! 쓰는 TR (`/uapi/domestic-stock/v1/trading`): `TTTC8434R` 잔고, `TTTC8908R` 매수가능, `TTTC0084R` 정정취소가능(미체결),
//! `TTTC0081R` 하루치 주문·체결, `TTTC8715R` 실현손익. 종목 이름은 `CTPF1002R`.
//!
//! 목록이 없는 응답은 '없음'이 아니라 오류로 본다.

use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use tossinvest_core::value::num;

use super::{credentials_path, output, Kis};
use crate::auth::file_value;

const TRADING: &str = "domestic-stock/v1/trading";
/// 이어 받는 최대 횟수. 넘으면 일부만 보여 주지 않고 오류로 끝낸다
const MAX_PAGES: usize = 20;

/// 계좌번호 10자리: 종합계좌번호 8자리와 상품코드 2자리
#[derive(Clone, PartialEq)]
pub struct Account {
    pub cano: String,
    pub product: String,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Account({})", self.masked())
    }
}

impl Account {
    /// "12345678-01" 또는 "1234567801"
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        let digits = match s.split_once('-') {
            Some((a, b)) if a.len() == 8 && b.len() == 2 => format!("{a}{b}"),
            Some(_) => String::new(),
            None => s.to_string(),
        };
        // 값은 계좌번호일 수 있으므로 오류에 그대로 적지 않는다
        ensure!(
            digits.len() == 10 && digits.bytes().all(|b| b.is_ascii_digit()),
            "KIS_ACCOUNT는 계좌번호 10자리입니다 (예: 12345678-01, 뒤 두 자리는 상품코드)"
        );
        Ok(Self { cano: digits[..8].into(), product: digits[8..].into() })
    }

    /// `KIS_ACCOUNT` 환경변수, 없으면 `~/.config/kis/credentials`. 어디에도 없으면 None
    pub fn load() -> Result<Option<Self>> {
        let env = std::env::var("KIS_ACCOUNT").ok().filter(|s| !s.trim().is_empty());
        let file = || {
            let text = std::fs::read_to_string(credentials_path()?).ok()?;
            file_value(&text, "KIS_ACCOUNT").filter(|s| !s.is_empty())
        };
        env.or_else(file).map(|s| Self::parse(&s)).transpose()
    }

    /// 주문 기록에서 계좌를 구분하는 번호
    pub fn id(&self) -> i64 {
        format!("{}{}", self.cano, self.product).parse().unwrap_or_default()
    }

    /// "1234****-01"
    pub fn masked(&self) -> String {
        format!("{}****-{}", &self.cano[..4], self.product)
    }
}

/// 목록 필드의 줄들. 없으면 오류
pub fn rows<'a>(v: &'a Value, list: &str) -> Result<&'a [Value]> {
    v[list].as_array().map(Vec::as_slice).with_context(|| format!("응답에 {list} 목록이 없습니다"))
}

impl Kis {
    /// 목록을 끝까지 이어 받는다. `list` 말고는 마지막 쪽의 값이다
    async fn all(&mut self, a: &Account, path: &str, tr: &str, params: &[(&str, &str)], list: &str) -> Result<Value> {
        let (mut joined, mut keys) = (Vec::new(), (String::new(), String::new()));
        for page in 0..MAX_PAGES {
            let mut q = vec![("CANO", a.cano.as_str()), ("ACNT_PRDT_CD", a.product.as_str())];
            q.extend(params);
            q.extend([("CTX_AREA_FK100", keys.0.as_str()), ("CTX_AREA_NK100", keys.1.as_str())]);
            let (mut v, more) = self.query(&format!("{TRADING}/{path}"), tr, &q, page > 0).await?;
            joined.extend_from_slice(rows(&v, list)?);
            if !more {
                v[list] = joined.into();
                return Ok(v);
            }
            let key = |k: &str| v[k].as_str().unwrap_or("").to_string();
            keys = (key("ctx_area_fk100"), key("ctx_area_nk100"));
        }
        bail!("목록이 {MAX_PAGES}쪽을 넘어 전부 받지 못했습니다")
    }

    /// 잔고: `output1` 보유 종목, `output2` 예수금과 합계
    pub async fn balance(&mut self, a: &Account) -> Result<Value> {
        let params = [
            ("AFHR_FLPR_YN", "N"),
            ("OFL_YN", ""),
            ("INQR_DVSN", "02"),
            ("UNPR_DVSN", "01"),
            ("FUND_STTL_ICLD_YN", "N"),
            ("FNCG_AMT_AUTO_RDPT_YN", "N"),
            ("PRCS_DVSN", "00"),
        ];
        self.all(a, "inquire-balance", "TTTC8434R", &params, "output1").await
    }

    /// 미수 없이 살 수 있는 금액. 종목을 비우면 금액만 조회한다. `price`는 시장가면 빈칸
    pub async fn buying_power(&mut self, a: &Account, symbol: &str, price: &str, ord_dvsn: &str) -> Result<f64> {
        let params = [
            ("CANO", a.cano.as_str()),
            ("ACNT_PRDT_CD", a.product.as_str()),
            ("PDNO", symbol),
            ("ORD_UNPR", price),
            ("ORD_DVSN", ord_dvsn),
            ("CMA_EVLU_AMT_ICLD_YN", "N"),
            ("OVRS_ICLD_YN", "N"),
        ];
        let (v, _) = self.query(&format!("{TRADING}/inquire-psbl-order"), "TTTC8908R", &params, false).await?;
        num(&output(&v)["nrcvb_buy_amt"]).context("응답에 주문가능금액이 없습니다")
    }

    /// 아직 체결되지 않아 취소할 수 있는 주문 (`output`)
    pub async fn open_orders(&mut self, a: &Account) -> Result<Value> {
        let params = [("INQR_DVSN_1", "0"), ("INQR_DVSN_2", "0")];
        self.all(a, "inquire-psbl-rvsecncl", "TTTC0084R", &params, "output").await
    }

    /// 하루치 주문·체결 내역 (`output1`, 취소·거부 포함, 모든 거래소). `side`: 00 전체, 01 매도, 02 매수. 3개월 안만 된다
    pub async fn orders(&mut self, a: &Account, date: &str, side: &str, symbol: &str) -> Result<Value> {
        let params = [
            ("INQR_STRT_DT", date),
            ("INQR_END_DT", date),
            ("SLL_BUY_DVSN_CD", side),
            ("INQR_DVSN", "00"),
            ("PDNO", symbol),
            ("CCLD_DVSN", "00"),
            ("ORD_GNO_BRNO", ""),
            ("ODNO", ""),
            ("INQR_DVSN_3", "00"),
            ("INQR_DVSN_1", ""),
            ("EXCG_ID_DVSN_CD", "ALL"),
        ];
        self.all(a, "inquire-daily-ccld", "TTTC0081R", &params, "output1").await
    }

    /// 하루치 실현손익: `output1` 종목별, `output2` 합계
    pub async fn realized(&mut self, a: &Account, date: &str) -> Result<Value> {
        let params =
            [("SORT_DVSN", "00"), ("INQR_STRT_DT", date), ("INQR_END_DT", date), ("CBLC_DVSN", "00"), ("PDNO", "")];
        self.all(a, "inquire-period-trade-profit", "TTTC8715R", &params, "output1").await
    }

    /// 국내 종목 이름
    pub async fn stock_name(&mut self, code: &str) -> Result<String> {
        let params = [("PRDT_TYPE_CD", "300"), ("PDNO", code)];
        let (v, _) = self.query("domestic-stock/v1/quotations/search-stock-info", "CTPF1002R", &params, false).await?;
        let name = output(&v)["prdt_abrv_name"].as_str().map(str::trim).filter(|n| !n.is_empty());
        name.map(String::from).context("응답에 종목 이름이 없습니다")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::kis::tests::{issued, kis, TOKEN};
    use crate::mock_http::{MockServer, Reply};

    #[test]
    fn account_number_is_checked_and_never_echoed() {
        let a = Account::parse("12345678-01").unwrap();
        assert_eq!(a, Account::parse(" 1234567801 ").unwrap());
        assert_eq!((a.id(), a.masked().as_str()), (1_234_567_801, "1234****-01"));
        assert!(!format!("{a:?}").contains("12345678"));
        for bad in ["12345678", "1234567-801", "12345678-0a", "", "가나다라마바사아자차"] {
            let e = Account::parse(bad).unwrap_err().to_string();
            assert!(bad.is_empty() || !e.contains(&format!("{bad} ")), "{e}");
        }
    }

    fn page(code: &str) -> Reply {
        let v = json!({"rt_cd": "0", "ctx_area_fk100": "F1", "ctx_area_nk100": "N1",
            "output1": [{"pdno": code}], "output2": [{"dnca_tot_amt": code}]});
        Reply::json(200, v)
    }

    #[tokio::test]
    async fn pages_are_joined_and_an_incomplete_list_is_an_error() {
        const TR: &str = "TTTC8434R";
        let a = Account::parse("1234567890").unwrap();
        let more = |r: Reply| r.header("tr_cont", "M");
        let s = MockServer::start().await;
        s.on(TOKEN, [issued("t")]).on(TR, [more(page("1")), page("2").header("tr_cont", "D")]);
        let mut k = kis(&s, "pages");
        let v = k.balance(&a).await.unwrap();
        assert_eq!(v["output1"], json!([{"pdno": "1"}, {"pdno": "2"}]));
        assert_eq!(v["output2"][0]["dnca_tot_amt"], "2");
        let seen = s.requests(TR);
        assert_eq!((seen[0].header("tr_cont"), seen[1].header("tr_cont")), ("", "N"));
        assert!(seen[0].query.ends_with("CTX_AREA_FK100=&CTX_AREA_NK100="), "{}", seen[0].query);
        assert!(seen[1].query.ends_with("CTX_AREA_FK100=F1&CTX_AREA_NK100=N1"), "{}", seen[1].query);

        // 뒤쪽을 못 받았거나 끝나지 않으면 앞쪽만으로 '전부'라고 하지 않는다
        s.on(TR, [more(page("1")), Reply::disconnect()]);
        assert!(k.balance(&a).await.is_err());
        s.on(TR, [Reply::json(200, json!({"rt_cd": "0"}))]);
        assert!(k.balance(&a).await.is_err(), "목록이 없으면 보유 종목 없음이 아님");
    }
}
