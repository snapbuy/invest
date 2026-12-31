//! 화면에 그릴 상태와 이벤트 반영, 취소할 번호 고르기 (네트워크·출력 없음)

use std::collections::{BTreeMap, VecDeque};

use serde_json::Value;
use tossinvest_core::symbol::normalize_code;

pub const MAX_EVENTS: usize = 15;

/// 화면에 그릴 상태 (네트워크와 분리해 테스트한다)
#[derive(Default)]
pub struct Board {
    pub account: i64,
    pub symbol: Option<String>,
    pub cash_krw: Option<String>,
    pub cash_usd: Option<String>,
    pub holdings: Value,
    pub open: BTreeMap<String, Value>,
    pub more_open: bool,
    /// 마지막 조회 응답에 주문 목록이 없었음. 0건이 아니라 모르는 것으로 표시한다
    pub open_unread: bool,
    pub events: VecDeque<(String, String, Value)>,
    pub status: String,
    pub synced_at: String,
    /// 입력 중인 번호 (예: "1 3")
    pub input: String,
    /// 취소 확인 대기 중인 주문
    pub pending_cancel: Vec<Value>,
    pub notice: String,
}

/// 이벤트를 반영한 결과
#[derive(Debug, PartialEq)]
pub enum Applied {
    Ignored,
    Updated,
    /// 체결(부분 포함)·취소 등 잔고가 바뀌는 이벤트
    BalanceChanged {
        filled: bool,
    },
    /// 정정·취소 거부: 원래 주문이 이전 상태로 돌아가므로 REST로 다시 받는다
    NeedResync,
}

pub fn is_terminal_status(s: &str) -> bool {
    matches!(s, "FILLED" | "CANCELED" | "REJECTED" | "REPLACED")
}

impl Board {
    /// `personal:order` 메시지의 `data`를 반영한다
    pub fn apply(&mut self, data: &Value, at: &str) -> Applied {
        let ev = data["event"].as_str().unwrap_or("?").to_string();
        let o = &data["order"];
        let Some(id) = o["orderId"].as_str().map(String::from) else { return Applied::Ignored };
        if let Some(want) = &self.symbol {
            if o["symbol"].as_str().map(normalize_code).as_deref() != Some(want.as_str()) {
                return Applied::Ignored;
            }
        }
        self.events.push_front((at.to_string(), ev.clone(), o.clone()));
        self.events.truncate(MAX_EVENTS);
        match ev.as_str() {
            // 거부 레코드는 별도 주문으로 오고 원래 주문은 이전 상태로 돌아간다
            "CANCEL_REJECTED" | "REPLACE_REJECTED" => return Applied::NeedResync,
            _ => {}
        }
        let status = o["status"].as_str().unwrap_or_default();
        if is_terminal_status(status) {
            self.open.remove(&id);
        } else {
            self.open.insert(id, o.clone());
        }
        match ev.as_str() {
            "FILL" | "PARTIAL_FILL" => Applied::BalanceChanged { filled: true },
            "CANCELED" | "REPLACED" => Applied::BalanceChanged { filled: false },
            _ => Applied::Updated,
        }
    }

    /// 화면에 보이는 순서(최근 주문 먼저)의 미체결 주문
    pub fn open_sorted(&self) -> Vec<&Value> {
        let mut v: Vec<&Value> = self.open.values().collect();
        v.sort_by(|a, b| b["orderedAt"].as_str().unwrap_or("").cmp(a["orderedAt"].as_str().unwrap_or("")));
        v
    }

    /// "1 3", "1,3", "a" → 고른 주문 (번호가 틀리면 Err)
    pub fn pick(&self, input: &str) -> Result<Vec<Value>, String> {
        let list = self.open_sorted();
        let t = input.trim();
        if t.is_empty() {
            return Err(String::new());
        }
        if t.eq_ignore_ascii_case("a") || t.eq_ignore_ascii_case("all") {
            return if list.is_empty() {
                Err("취소할 미체결 주문이 없습니다".into())
            } else {
                Ok(list.into_iter().cloned().collect())
            };
        }
        let mut out: Vec<Value> = Vec::new();
        for part in t.split([' ', ',']).filter(|p| !p.is_empty()) {
            let n: usize = part.parse().map_err(|_| format!("번호가 아닙니다: {part}"))?;
            let o = list.get(n.wrapping_sub(1)).ok_or_else(|| format!("{n}번 미체결 주문이 없습니다"))?;
            if !out.iter().any(|x| x["orderId"] == o["orderId"]) {
                out.push((*o).clone());
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{ev, order};
    use super::*;

    #[test]
    fn events_update_open_orders() {
        let mut b = Board { account: 3, ..Default::default() };
        let at = "2026-12-18T10:00:00";
        assert_eq!(b.apply(&ev("PENDING", order("o1", "AAPL", "PENDING", "0", at)), "10:00:00"), Applied::Updated);
        assert!(b.open.contains_key("o1"));
        assert_eq!(
            b.apply(&ev("PARTIAL_FILL", order("o1", "AAPL", "PARTIAL_FILLED", "4", at)), "10:00:01"),
            Applied::BalanceChanged { filled: true }
        );
        assert_eq!(b.open["o1"]["execution"]["filledQuantity"], "4");
        assert_eq!(
            b.apply(&ev("FILL", order("o1", "AAPL", "FILLED", "10", at)), "10:00:02"),
            Applied::BalanceChanged { filled: true }
        );
        assert!(b.open.is_empty(), "다 체결되면 미체결에서 빠짐");
        assert_eq!(b.events.len(), 3);
        assert_eq!(b.events[0].1, "FILL", "최근 이벤트가 먼저");

        b.apply(&ev("PENDING", order("o2", "AAPL", "PENDING", "0", at)), "t");
        assert_eq!(b.apply(&ev("CANCELING", order("o2", "AAPL", "PENDING_CANCEL", "0", at)), "t"), Applied::Updated);
        assert!(b.open.contains_key("o2"));
        assert_eq!(
            b.apply(&ev("CANCELED", order("o2", "AAPL", "CANCELED", "0", at)), "t"),
            Applied::BalanceChanged { filled: false }
        );
        assert!(b.open.is_empty());
        // 거부 레코드는 미체결에 넣지 않고 REST로 다시 받게
        assert_eq!(
            b.apply(&ev("CANCEL_REJECTED", order("o3", "AAPL", "CANCEL_REJECTED", "0", at)), "t"),
            Applied::NeedResync
        );
        assert!(b.open.is_empty());
        // 모르는 이벤트도 받아들임
        assert_eq!(b.apply(&ev("SOMETHING_NEW", order("o4", "AAPL", "PENDING", "0", at)), "t"), Applied::Updated);
        assert_eq!(b.apply(&json!({"event": "FILL"}), "t"), Applied::Ignored);
    }

    #[test]
    fn symbol_filter_ignores_other_symbols() {
        let mut b = Board { account: 3, symbol: Some("AAPL".into()), ..Default::default() };
        assert_eq!(b.apply(&ev("PENDING", order("o1", "TSLA", "PENDING", "0", "x")), "t"), Applied::Ignored);
        assert!(b.events.is_empty());
        assert_eq!(b.apply(&ev("PENDING", order("o2", "aapl", "PENDING", "0", "x")), "t"), Applied::Updated);
    }

    #[test]
    fn pick_by_number_in_display_order() {
        let mut b = Board::default();
        b.apply(&ev("PENDING", order("old", "AAPL", "PENDING", "0", "2026-12-18T09:00:00")), "t");
        b.apply(&ev("PENDING", order("new", "TSLA", "PENDING", "0", "2026-12-18T10:00:00")), "t");
        let ids = |v: Vec<Value>| v.iter().map(|o| o["orderId"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(ids(b.pick("1").unwrap()), ["new"], "최근 주문이 1번");
        assert_eq!(ids(b.pick("2, 1 2").unwrap()), ["old", "new"], "중복 제거");
        assert_eq!(ids(b.pick("a").unwrap()).len(), 2);
        assert!(b.pick("3").is_err());
        assert!(b.pick("0").is_err());
        assert!(b.pick("x").is_err());
        assert_eq!(b.pick("  "), Err(String::new()));
        assert!(Board::default().pick("a").is_err());
    }
}
