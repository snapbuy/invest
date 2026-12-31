//! 실시간 등록 상태와 메시지: 무엇을 등록했는지, REG/REMOVE 만들기, REAL 해석.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::RealData;

/// REG/REMOVE 한 번에 보내는 종목 수
const ITEMS_PER_REQUEST: usize = 100;

/// 등록 상태: 그룹 → 실시간 항목 → 종목들. 재접속 때 이걸 다시 보낸다
pub(in crate::kiwoom) type Subs = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

pub(in crate::kiwoom) fn subs_add(subs: &mut Subs, grp: &str, items: &[String], types: &[String]) {
    let g = subs.entry(grp.to_string()).or_default();
    for t in types {
        g.entry(t.clone()).or_default().extend(items.iter().cloned());
    }
}

pub(in crate::kiwoom) fn subs_remove(subs: &mut Subs, grp: &str, items: &[String], types: &[String]) {
    let Some(g) = subs.get_mut(grp) else { return };
    for t in types {
        if let Some(set) = g.get_mut(t) {
            for i in items {
                set.remove(i);
            }
        }
    }
    g.retain(|_, set| !set.is_empty());
    if g.is_empty() {
        subs.remove(grp);
    }
}

/// 미국주식 실시간 등록 종목 (`{"jmcode":"NVDA","stex_tp":"ND"}`). [`Realtime::register`]에 문자열로 넘긴다.
/// 거래소: `ND` 나스닥, `NY` 뉴욕, `NA` 아멕스
pub fn us_item(stex_tp: &str, code: &str) -> String {
    json!({"jmcode": code, "stex_tp": stex_tp}).to_string()
}

/// 등록 종목 문자열 → REG 메시지의 item 값. JSON 객체 문자열([`us_item`])은 객체로 보낸다
pub(in crate::kiwoom) fn item_value(s: &str) -> Value {
    if s.starts_with('{') {
        if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(s) {
            return v;
        }
    }
    Value::String(s.to_string())
}

/// REG/REMOVE 메시지들 (종목이 많으면 나눠서)
pub(in crate::kiwoom) fn requests(trnm: &str, grp: &str, items: &[String], types: &[String]) -> Vec<String> {
    items
        .chunks(ITEMS_PER_REQUEST)
        .map(|chunk| {
            let chunk: Vec<Value> = chunk.iter().map(|s| item_value(s)).collect();
            let mut m = json!({"trnm": trnm, "grp_no": grp, "data": [{"item": chunk, "type": types}]});
            if trnm == "REG" {
                m["refresh"] = json!("1"); // 기존 등록 유지
            }
            m.to_string()
        })
        .collect()
}

/// 지금 등록 상태 전체를 다시 등록하는 메시지들
pub(in crate::kiwoom) fn reregister_requests(subs: &Subs) -> Vec<String> {
    let mut out = Vec::new();
    for (grp, by_type) in subs {
        for (t, items) in by_type {
            let items: Vec<String> = items.iter().cloned().collect();
            out.extend(requests("REG", grp, &items, std::slice::from_ref(t)));
        }
    }
    out
}

pub(in crate::kiwoom) fn parse_real(v: &Value) -> Vec<RealData> {
    let Some(rows) = v["data"].as_array() else { return Vec::new() };
    rows.iter()
        .map(|r| RealData {
            kind: r["type"].as_str().unwrap_or("").to_string(),
            name: r["name"].as_str().unwrap_or("").to_string(),
            // 미국주식은 객체로 올 수도 있다 ({"jmcode": ..})
            item: match &r["item"] {
                Value::String(s) => s.clone(),
                Value::Object(o) => o.get("jmcode").and_then(Value::as_str).unwrap_or("").to_string(),
                _ => String::new(),
            },
            values: r["values"]
                .as_object()
                .map(|o| {
                    o.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}
