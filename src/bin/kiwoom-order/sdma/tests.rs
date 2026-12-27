//! 가짜 증권사로 매수 → 체결 → 매도 흐름 전체를 돌리는 테스트

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tossinvest_brokers::kiwoom::Config;

use super::{account::fill_state, *};
use crate::order_rules::TempDir;

fn p(s: &str) -> Result<SdmaReq> {
    parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
}

#[test]
fn args() {
    let r = p("005930").unwrap();
    assert_eq!((r.qty, r.days, r.k, r.fee, r.exchange.as_str()), (None, 250, 1.0, 0.23, "KRX"));
    let r = p("30 nvda 5 --tp 1.5sigma --fee 0.5").unwrap();
    assert_eq!((r.symbol.as_str(), r.qty, r.days, r.k, r.fee), ("NVDA", Some(5), 30, 1.5, 0.5));
    assert_eq!(p("005930 all --days 60").unwrap().days, 60);
    for bad in [
        "",
        "5 005930",
        "30 005930 --days 60",
        "005930 0",
        "NVDA 1.5",
        "005930 1 2",
        "005930 -p 70000",
        "005930 --tp 3%",
        "NVDA --exchange NXT",
        "005930 --yes",
    ] {
        assert!(p(bad).is_err(), "{bad}");
    }
}

#[test]
fn fills_are_matched_by_order_number() {
    let kr = json!({"acnt_ord_cntr_prps_dtl": [
        {"ord_no": "0000050", "cntr_qty": "0000000009"},
        {"ord_no": "0000051", "cntr_qty": "0000000003", "acpt_tp": "접수"}
    ]});
    assert_eq!(fill_state(&kr, false, "51"), (3.0, false));
    assert_eq!(fill_state(&kr, false, "52"), (0.0, false));
    let us = json!({"result_lsit": [{"ord_no": "000000281", "cntr_qty": "000000000000", "ord_stat": "주문거부"}]});
    assert_eq!(fill_state(&us, true, "281"), (0.0, true));
}

/// 가짜 증권사: 매수하면 `fill`주 체결되어 잔고에 더해진다
struct Broker {
    us: bool,
    /// 이 수량을 넘는 매수는 증거금 부족으로 거절
    max_buy: u64,
    /// 주문 수량 중 체결되는 비율의 상한 (주)
    fill: u64,
    shares: u64,
    filled: u64,
    sell_reply: Option<&'static str>,
    orders: Vec<(String, Value)>,
}

impl Broker {
    fn new(us: bool) -> Self {
        Broker { us, max_buy: 9999, fill: 9999, shares: 2, filled: 0, sell_reply: None, orders: Vec::new() }
    }

    fn reply(&mut self, id: &str, body: Value) -> Value {
        let ok = |mut v: Value| {
            v["return_code"] = json!(0);
            v
        };
        let bars = |list: &str| {
            // ±2%를 번갈아 움직인 일봉 300개 (최신이 먼저)
            let mut c = 100.0;
            let mut rows: Vec<Value> = (0..300)
                .map(|i| {
                    c *= if i % 2 == 0 { 1.02 } else { 0.98 };
                    let ymd = tossinvest_core::date::ymd((20_000 + i) * 86_400).replace('-', "");
                    json!({"dt": ymd, "cur_prc": format!("{c:.6}")})
                })
                .collect();
            rows.reverse();
            json!({ list: rows })
        };
        match id {
            "ka10001" => ok(json!({"stk_nm": "삼성전자", "cur_prc": "-70000", "upl_pric": "+91000"})),
            "usa20101" if body["stex_tp"] != "NY" => {
                json!({"return_code": 5, "return_msg": "[1903:종목 정보 없음]"})
            }
            "usa20101" => ok(json!({"stk_nm": "IBM", "cur_prc": "200.00"})),
            "ka10081" => ok(bars("stk_dt_pole_chart_qry")),
            "usa06012" => ok(bars("result_list")),
            "kt00011" => ok(json!({"min_ord_alow_amt": "000001000000", "min_ord_alowq": "000000000014"})),
            "ust31490" => ok(json!({"min_ord_alowa": "1000.00", "min_ord_alowq": "000000000004"})),
            "kt00018" => ok(json!({"acnt_evlt_remn_indv_tot": [{"stk_cd": "A005930", "crd_tp": "00",
                "trde_able_qty": format!("{:015}", self.shares), "pur_pric": "000000000070100"}]})),
            "ust21070" => ok(json!({"result_list": [{"stk_cd": "IBM",
                "sell_alowq": format!("{:012}", self.shares), "frgn_stk_book_uv": "200.1000"}]})),
            "kt00007" => ok(json!({"acnt_ord_cntr_prps_dtl": [{"ord_no": "0000138",
                "cntr_qty": self.filled.to_string()}]})),
            "ust21510" => ok(json!({"result_list": [{"ord_no": "000000138", "cntr_qty": self.filled.to_string()}]})),
            "kt10000" | "ust20000" => {
                let n: u64 = body["ord_qty"].as_str().unwrap().parse().unwrap();
                self.orders.push((id.into(), body));
                if n > self.max_buy {
                    return json!({"return_code": 20, "return_msg": "[2000:매수증거금이 부족합니다]"});
                }
                self.filled = n.min(self.fill);
                self.shares += self.filled;
                ok(json!({"ord_no": if self.us { "000000138" } else { "0000138" }}))
            }
            "kt10001" | "ust20001" => {
                self.orders.push((id.into(), body));
                match self.sell_reply {
                    Some(m) => json!({"return_code": 20, "return_msg": m}),
                    None => ok(json!({"ord_no": "0000139"})),
                }
            }
            _ => panic!("예상하지 못한 TR {id}"),
        }
    }
}

async fn serve(b: Broker) -> (TokenManager, Arc<Mutex<Broker>>) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let shared = Arc::new(Mutex::new(b));
    let broker = shared.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let mut buf = Vec::new();
            let (head, body) = loop {
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).await.unwrap_or(0);
                buf.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&buf).to_string();
                if let Some((h, body)) = t.split_once("\r\n\r\n") {
                    let h = h.to_lowercase();
                    let len = h.lines().find_map(|l| l.strip_prefix("content-length: ")?.trim().parse().ok());
                    if n == 0 || body.len() >= len.unwrap_or(0) {
                        break (h, body.to_string());
                    }
                }
                if n == 0 {
                    break (String::new(), String::new());
                }
            };
            let out = if head.starts_with("post /oauth2/token") {
                json!({"return_code": 0, "token": "tok", "expires_dt": "20991231235959"})
            } else {
                let id = head.lines().find_map(|l| l.strip_prefix("api-id: ")).unwrap_or("").trim().to_string();
                broker.lock().unwrap().reply(&id, serde_json::from_str(&body).unwrap_or(Value::Null))
            }
            .to_string();
            let out = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                out.len()
            );
            let _ = s.write_all(out.as_bytes()).await;
        }
    });
    let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: false, detect_server: false };
    (TokenManager::with_base(cfg, &base), shared)
}

/// 결과, 보낸 주문, 물어본 횟수
async fn go(b: Broker, args: &str, yes: bool) -> (Result<()>, Vec<(String, Value)>, usize) {
    let (t, broker) = serve(b).await;
    let ms = Duration::from_millis;
    let wait = Wait { fill: ms(300), balance: ms(300), gap: ms(1) };
    let asked = std::cell::Cell::new(0);
    let ask = |_: &str| {
        asked.set(asked.get() + 1);
        Ok(yes)
    };
    let dir = TempDir::new();
    let j = Journal::at(&dir.0, "kiwoom-order", "status");
    let r = run(&t, &j, &p(args).unwrap(), &wait, ask).await;
    let orders = broker.lock().unwrap().orders.clone();
    (r, orders, asked.get())
}

/// 가짜 일봉(±2%)의 σ로 계산한 매도가
fn target(avg: f64, fee: f64, kr: bool) -> String {
    // 수익률이 +2%·-2%로 반반이라 표본표준편차 = 2 × √(250/249)
    let std = 2.0 * (250.0f64 / 249.0).sqrt();
    take_profit_price(avg, ((1.0 + fee / 100.0) * (1.0 + std / 100.0) - 1.0) * 100.0, kr)
}

#[tokio::test]
async fn buys_all_cash_then_sells_everything_at_target() {
    let (r, o, asked) = go(Broker::new(false), "005930", true).await;
    r.unwrap();
    assert_eq!((o.len(), asked), (2, 1));
    // 1,000,000 / (70,000 × 1.0123) = 14.1 → 14주 시장가
    assert_eq!((o[0].0.as_str(), &o[0].1["ord_qty"], &o[0].1["trde_tp"]), ("kt10000", &json!("14"), &json!("3")));
    // 기존 2주 + 14주를 평균단가 기준 지정가로
    assert_eq!((o[1].0.as_str(), &o[1].1["ord_qty"], &o[1].1["trde_tp"]), ("kt10001", &json!("16"), &json!("0")));
    assert_eq!(o[1].1["ord_uv"], target(70_100.0, 0.23, true));
}

#[tokio::test]
async fn us_uses_found_exchange_and_cents() {
    let (r, o, _) = go(Broker::new(true), "IBM", true).await;
    r.unwrap();
    assert_eq!((o[0].0.as_str(), &o[0].1["ord_qty"], &o[0].1["stex_tp"]), ("ust20000", &json!("4"), &json!("NY")));
    assert_eq!((o[1].0.as_str(), &o[1].1["ord_qty"], &o[1].1["trde_tp"]), ("ust20001", &json!("6"), &json!("00")));
    assert_eq!(o[1].1["ord_uv"], target(200.1, 0.2, false));
}

#[tokio::test]
async fn nothing_is_sent_without_yes_or_in_dry_run() {
    let (r, o, asked) = go(Broker::new(false), "005930 3", false).await;
    assert!(r.is_ok() && o.is_empty() && asked == 1);
    let (r, o, asked) = go(Broker::new(false), "005930 3 --dry-run", true).await;
    assert!(r.is_ok() && o.is_empty() && asked == 0);
}

#[tokio::test]
async fn unfilled_buy_does_not_sell_old_shares() {
    let (r, o, _) = go(Broker { fill: 0, ..Broker::new(false) }, "005930 3", true).await;
    let e = format!("{:#}", r.unwrap_err());
    assert!(e.contains("체결이 확인되지 않아") && e.contains("cancel 0000138"), "{e}");
    assert_eq!(o.len(), 1, "매도는 내지 않음");
}

#[tokio::test]
async fn partial_fill_sells_what_was_bought() {
    let (r, o, _) = go(Broker { fill: 1, ..Broker::new(false) }, "005930 3", true).await;
    r.unwrap();
    assert_eq!(o[1].1["ord_qty"], "3"); // 기존 2 + 체결 1
}

#[tokio::test]
async fn margin_rejection_asks_again_with_fewer_shares() {
    // 1,000,000 / (91,000 × 1.0123) = 10.8 → 상한가 기준 10주
    let (r, o, asked) = go(Broker { max_buy: 10, ..Broker::new(false) }, "005930", true).await;
    r.unwrap();
    assert_eq!(asked, 2);
    let qty: Vec<_> = o.iter().map(|x| x.1["ord_qty"].as_str().unwrap()).collect();
    assert_eq!(qty, ["14", "10", "12"]);
    // 수량을 직접 지정했으면 줄이지 않고 거절을 그대로 알린다
    let (r, o, asked) = go(Broker { max_buy: 10, ..Broker::new(false) }, "005930 14", true).await;
    assert!(format!("{:#}", r.unwrap_err()).contains("거절했습니다"));
    assert_eq!((o.len(), asked), (1, 1));
}

#[tokio::test]
async fn failed_sell_tells_the_manual_command() {
    let (r, o, _) = go(Broker { sell_reply: Some("장종료"), ..Broker::new(false) }, "005930 3", true).await;
    let e = format!("{:#}", r.unwrap_err());
    let cmd = format!("kiwoom-order sell 005930 all -p {}", target(70_100.0, 0.23, true));
    assert!(e.contains(&cmd) && e.contains("장종료"), "{e}");
    assert_eq!(o.len(), 2, "다시 보내지 않음");
}
