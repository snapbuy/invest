//! 보유 종목과 현금의 공통 모양, 토스 계좌 조회 (읽기만). 키움 조회는 [`crate::kiwoom_account`]

use std::collections::BTreeMap;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use tossinvest_core::symbol::normalize_code;
use tossinvest_core::value::num;

use crate::auth::TokenCache;
use crate::toss::{api_get, api_get_token_with, with_token, GetOpts};

/// 보유 종목 하나. `value`는 그 종목 통화의 평가금액
#[derive(Clone, Debug, PartialEq)]
pub struct Position {
    pub symbol: String,
    pub name: String,
    pub usd: bool,
    pub value: f64,
}

/// 계좌 하나 또는 여러 계좌를 합친 잔고
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Balance {
    /// 합친 계좌 수
    pub accounts: usize,
    /// 같은 종목은 합치고 종목코드 순서
    pub positions: Vec<Position>,
    /// 현금. 조회하지 못했으면 0으로 두고 `missing`에 적는다
    pub krw: f64,
    pub usd: f64,
    /// 조회하지 못해 빠진 것 (화면에 알린다)
    pub missing: Vec<String>,
}

impl Balance {
    /// 다른 계좌와 합치기. 같은 종목은 금액을 더한다
    pub fn join(self, other: Balance) -> Balance {
        Balance {
            accounts: self.accounts + other.accounts,
            positions: merge(self.positions.into_iter().chain(other.positions)),
            krw: self.krw + other.krw,
            usd: self.usd + other.usd,
            missing: [self.missing, other.missing].concat(),
        }
    }
}

/// 보유종목 응답의 result → 종목들. 수량이 0인 종목은 빼고, 금액을 모르는 종목이 있으면 에러 (조용히 빠뜨리지 않게)
pub fn parse_positions(v: &Value) -> Result<Vec<Position>> {
    let items = v["items"].as_array().ok_or_else(|| anyhow!("보유종목 응답에 items가 없습니다"))?;
    let mut out = Vec::new();
    for it in items {
        let symbol = it["symbol"].as_str().map(normalize_code).ok_or_else(|| anyhow!("종목코드 없는 보유종목"))?;
        let qty = num(&it["quantity"]);
        if qty == Some(0.0) {
            continue;
        }
        let value = num(&it["marketValue"]["amount"]).or_else(|| Some(qty? * num(&it["lastPrice"])?));
        let value = value.ok_or_else(|| anyhow!("{symbol} 평가금액을 읽지 못했습니다"))?;
        let usd = match it["currency"].as_str() {
            Some("KRW") => false,
            Some("USD") => true,
            c => bail!("{symbol}의 통화를 알 수 없습니다: {c:?}"),
        };
        out.push(Position { name: it["name"].as_str().unwrap_or(&symbol).to_string(), symbol, usd, value });
    }
    Ok(out)
}

/// 여러 계좌의 종목 합치기
pub fn merge(list: impl IntoIterator<Item = Position>) -> Vec<Position> {
    let mut by: BTreeMap<String, Position> = BTreeMap::new();
    for p in list {
        by.entry(p.symbol.clone()).and_modify(|q| q.value += p.value).or_insert(p);
    }
    by.into_values().collect()
}

/// 토스 잔고 조회. 현금은 현금 매수가능금액이다. `wanted`가 없으면 모든 계좌를 합친다
pub async fn fetch_balance(http: &reqwest::Client, auth: &mut TokenCache, wanted: Option<i64>) -> Result<Balance> {
    let list = api_get(http, auth, "/api/v1/accounts", &[]).await.context("계좌 목록 조회 실패")?;
    let all: Vec<i64> = list.as_array().into_iter().flatten().filter_map(|a| a["accountSeq"].as_i64()).collect();
    let seqs = match wanted {
        Some(w) if all.contains(&w) => vec![w],
        Some(w) => bail!("accountSeq {w} 계좌가 없습니다 (있는 계좌: {all:?})"),
        None if all.is_empty() => bail!("조회할 수 있는 토스 계좌가 없습니다"),
        None => all,
    };
    let mut positions = Vec::new();
    let mut cash = [Some(0.0), Some(0.0)];
    for &seq in &seqs {
        let opts = GetOpts { account: Some(seq), ..Default::default() };
        let v =
            with_token(auth, |tok| async move { api_get_token_with(http, &tok, "/api/v1/holdings", &[], opts).await });
        positions.extend(parse_positions(&v.await.context("보유종목 조회 실패")?)?);
        for (sum, currency) in cash.iter_mut().zip(["KRW", "USD"]) {
            let v = with_token(auth, |tok| async move {
                api_get_token_with(http, &tok, "/api/v1/buying-power", &[("currency", currency)], opts).await
            });
            let one = v.await.ok().and_then(|v| num(&v["cashBuyingPower"]));
            *sum = sum.zip(one).map(|(a, b)| a + b);
        }
    }
    let names = cash.iter().zip(["토스 원화 현금", "토스 달러 현금"]);
    let missing = names.filter(|(c, _)| c.is_none()).map(|(_, n)| n.to_string()).collect();
    let [krw, usd] = cash.map(|c| c.unwrap_or(0.0));
    Ok(Balance { accounts: seqs.len(), positions: merge(positions), krw, usd, missing })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_positions() {
        let v = json!({"items": [
            {"symbol": "005930", "name": "삼성전자", "currency": "KRW", "quantity": "10", "lastPrice": "70000",
             "marketValue": {"amount": "700000"}},
            {"symbol": "aapl", "currency": "USD", "quantity": "0.5", "lastPrice": "190.5"},
            {"symbol": "TSLA", "currency": "USD", "quantity": "0"},
        ]});
        let p = parse_positions(&v).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].name.as_str(), p[0].usd, p[0].value), ("삼성전자", false, 700_000.0));
        assert_eq!((p[1].symbol.as_str(), p[1].name.as_str(), p[1].usd, p[1].value), ("AAPL", "AAPL", true, 95.25));
        assert!(parse_positions(&json!({"items": []})).unwrap().is_empty());
    }

    #[test]
    fn unreadable_holdings_are_errors() {
        for v in [
            json!({}),
            json!({"items": [{"symbol": "AAPL", "currency": "USD", "quantity": "1"}]}),
            json!({"items": [{"symbol": "AAPL", "quantity": "1", "lastPrice": "1"}]}),
        ] {
            assert!(parse_positions(&v).is_err(), "{v}");
        }
    }

    #[test]
    fn same_stock_in_two_accounts_is_added() {
        let p = |s: &str, value| Position { symbol: s.into(), name: s.into(), usd: true, value };
        assert_eq!(merge([p("B", 1.0), p("A", 2.0), p("B", 3.0)]), [p("A", 2.0), p("B", 4.0)]);
        let one = |positions, krw, missing: &str| Balance {
            accounts: 1,
            positions,
            krw,
            usd: 1.0,
            missing: vec![missing.to_string()],
        };
        let both = one(vec![p("B", 1.0)], 5.0, "x").join(one(vec![p("B", 2.0)], -2.0, "y"));
        assert_eq!((both.accounts, both.krw, both.usd, both.missing.len()), (2, 3.0, 2.0, 2));
        assert_eq!(both.positions, [p("B", 3.0)]);
    }
}
