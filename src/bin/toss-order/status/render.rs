//! 상태를 화면 문자열로 만들기 (조회·전송 없음)

use serde_json::Value;
use tossinvest_core::symbol::with_commas;
use tossinvest_core::value::num;
use tossinvest_tui::book_box::now_hms;
use tossinvest_tui::text::{pad, rpad};

use super::board::{Board, MAX_EVENTS};
use crate::order::order_line;

pub fn event_label(ev: &str) -> &str {
    match ev {
        "PENDING" => "접수",
        "PARTIAL_FILL" => "부분체결",
        "FILL" => "체결",
        "CANCELING" => "취소중",
        "CANCELED" => "취소됨",
        "REPLACING" => "정정중",
        "REPLACED" => "정정됨",
        "REJECTED" => "거부",
        "CANCEL_REJECTED" => "취소거부",
        "REPLACE_REJECTED" => "정정거부",
        other => other,
    }
}

/// 금액 표시: 원화는 정수, 달러는 소수 둘째 자리. signed면 +/- 붙임
pub fn money(x: f64, usd: bool, signed: bool) -> String {
    let body = if usd { format!("{:.2}", x.abs()) } else { format!("{:.0}", x.abs()) };
    let body = with_commas(&body).unwrap_or(body);
    let sign = if x < 0.0 && !body.trim_matches(['0', '.', ',']).is_empty() {
        "-"
    } else if signed && x > 0.0 {
        "+"
    } else {
        ""
    };
    format!("{sign}{}{body}", if usd { "$" } else { "₩" })
}

fn paint(s: &str, x: f64, color: bool) -> String {
    if !color || x == 0.0 {
        return s.to_string();
    }
    let c = if x > 0.0 { "31" } else { "34" }; // 국내 관례: 이익 빨강, 손실 파랑
    format!("\x1b[{c}m{s}\x1b[0m")
}

/// 실시간 이벤트 한 줄
pub fn event_line(at: &str, ev: &str, o: &Value, color: bool) -> String {
    let s = |k: &str| o[k].as_str().unwrap_or("-").to_string();
    let side = match (o["side"].as_str(), color) {
        (Some("BUY"), true) => "\x1b[31m매수\x1b[0m",
        (Some("SELL"), true) => "\x1b[34m매도\x1b[0m",
        (Some("BUY"), false) => "매수",
        (Some("SELL"), false) => "매도",
        _ => "-",
    };
    let label = event_label(ev);
    let label = match (ev, color) {
        ("FILL" | "PARTIAL_FILL", true) => format!("\x1b[1;33m{}\x1b[0m", pad(label, 8)),
        ("REJECTED" | "CANCEL_REJECTED" | "REPLACE_REJECTED", true) => format!("\x1b[1;31m{}\x1b[0m", pad(label, 8)),
        _ => pad(label, 8),
    };
    let ex = &o["execution"];
    let filled = ex["filledQuantity"].as_str().unwrap_or("0");
    let qty = match o["orderAmount"].as_str() {
        Some(a) if o["quantity"].is_null() => format!("${a}어치"),
        _ => format!("{filled}/{}주", s("quantity")),
    };
    let price = match o["price"].as_str() {
        Some(p) => format!("지정가 {p}"),
        None => "시장가".into(),
    };
    let avg = match ex["averageFilledPrice"].as_str() {
        Some(p) if num(&ex["filledQuantity"]).unwrap_or(0.0) > 0.0 => format!("  평균 {p}"),
        _ => String::new(),
    };
    format!("{at}  {label} {side}  {:<8} {:<12} {price}{avg}  {}", s("symbol"), qty, s("orderId"))
}

/// 글자 꾸밈. 색을 끄면 모두 빈 문자열
#[derive(Clone, Copy)]
struct Style {
    color: bool,
    bold: &'static str,
    dim: &'static str,
    r: &'static str,
}

impl Style {
    fn new(color: bool) -> Self {
        let (bold, dim, r) = if color { ("\x1b[1m", "\x1b[2m", "\x1b[0m") } else { ("", "", "") };
        Style { color, bold, dim, r }
    }
}

/// 화면 전체 (interactive=false면 키 안내 없이)
pub fn render(b: &Board, color: bool, interactive: bool) -> String {
    let st = Style::new(color);
    let mut out = [header(b, st), balance(b, st), holdings(b, st), open_orders(b, st), events(b, st)].concat();
    if interactive {
        out += &prompt(b, st);
    }
    out
}

/// 제목과 연결 상태
fn header(b: &Board, st: Style) -> String {
    let Style { bold, dim, r, .. } = st;
    let mut out = String::new();
    let filter = b.symbol.as_ref().map(|s| format!(" · {s}만")).unwrap_or_default();
    out += &format!("{bold}토스 주문 상태{r} · accountSeq {}{filter} · {} KST\n", b.account, now_hms());
    if !b.status.is_empty() {
        out += &format!("{dim}{}{r}\n", b.status);
    }
    out
}

/// 계좌 잔고
fn balance(b: &Board, st: Style) -> String {
    let Style { color, bold, dim, r } = st;
    let mut out = String::new();
    let h = &b.holdings;
    out += &format!(
        "\n{bold}계좌 잔고{r}{dim}  (REST {} 기준){r}\n",
        if b.synced_at.is_empty() { "-" } else { &b.synced_at }
    );
    let cash = |v: &Option<String>, usd: bool| {
        v.as_deref().and_then(|s| s.replace(',', "").parse::<f64>().ok()).map(|x| money(x, usd, false))
    };
    out += &format!(
        "  {}{}  {}\n",
        pad("매수가능", 10),
        rpad(&cash(&b.cash_krw, false).unwrap_or_else(|| "-".into()), 22),
        rpad(&cash(&b.cash_usd, true).unwrap_or_else(|| "-".into()), 18)
    );
    let cur = |path: [&str; 2], c: &str| num(&h[path[0]][path[1]][c]).or_else(|| num(&h[path[0]][c]));
    for (label, key) in [("평가금액", ["marketValue", "amount"]), ("투자원금", ["totalPurchaseAmount", ""])] {
        let get = |c: &str| if key[1].is_empty() { num(&h[key[0]][c]) } else { cur(key, c) };
        out += &format!(
            "  {}{}  {}\n",
            pad(label, 10),
            rpad(&get("krw").map(|x| money(x, false, false)).unwrap_or_else(|| "-".into()), 22),
            rpad(&get("usd").map(|x| money(x, true, false)).unwrap_or_else(|| "-".into()), 18)
        );
    }
    // 손익률은 통화별로 직접 계산 (토스 rate는 원화 환산 기준이라 달러 보유분과 어긋남)
    let pl = |c: &str, usd: bool| -> String {
        let (Some(a), purchase) = (num(&h["profitLoss"]["amount"][c]), num(&h["totalPurchaseAmount"][c])) else {
            return "-".into();
        };
        let rate = purchase.filter(|p| *p > 0.0).map(|p| format!(" ({:+.2}%)", a / p * 100.0)).unwrap_or_default();
        paint(&format!("{}{rate}", money(a, usd, true)), a, color)
    };
    out += &format!("  {}{}  {}\n", pad("평가손익", 10), rpad(&pl("krw", false), 22), rpad(&pl("usd", true), 18));
    out
}

/// 보유 종목
fn holdings(b: &Board, st: Style) -> String {
    let Style { color, bold, dim, r } = st;
    let mut out = String::new();
    let Some(items) = b.holdings["items"].as_array() else {
        return format!("\n{bold}보유 종목 -{r}\n{dim}  목록을 읽지 못했습니다{r}\n");
    };
    out += &format!("\n{bold}보유 종목 {}{r}\n", items.len());
    if !items.is_empty() {
        out += &format!(
            "{dim}  {} {} {} {} {} {} {}{r}\n",
            pad("종목", 8),
            pad("이름", 16),
            rpad("수량", 10),
            rpad("평균가", 12),
            rpad("현재가", 12),
            rpad("평가금액", 16),
            rpad("손익", 24)
        );
    }
    for it in items {
        let usd = match it["currency"].as_str() {
            Some("USD") => Some(true),
            Some("KRW") => Some(false),
            _ => None,
        };
        // 통화를 모르면 ₩나 $를 붙이지 않는다
        let money = |x: f64, signed: bool| match usd {
            Some(usd) => money(x, usd, signed),
            None => money(x, true, signed).replace('$', ""),
        };
        let p = |v: &Value| {
            num(v).map(|x| if usd == Some(false) { money(x, false) } else { format!("{x:.2}") }).unwrap_or("-".into())
        };
        let name: String = it["name"].as_str().unwrap_or("-").chars().take(8).collect();
        let pl_amt = num(&it["profitLoss"]["amount"]);
        let pl_rate = num(&it["profitLoss"]["rate"]);
        let pl_s = match (pl_amt, pl_rate) {
            (Some(a), Some(rt)) => paint(&format!("{} ({:+.2}%)", money(a, true), rt * 100.0), a, color),
            (Some(a), None) => paint(&money(a, true), a, color),
            _ => "-".into(),
        };
        out += &format!(
            "  {} {} {} {} {} {} {}{}\n",
            pad(it["symbol"].as_str().unwrap_or("-"), 8),
            pad(&name, 16),
            rpad(it["quantity"].as_str().unwrap_or("-"), 10),
            rpad(&p(&it["averagePurchasePrice"]), 12),
            rpad(&p(&it["lastPrice"]), 12),
            rpad(&num(&it["marketValue"]["amount"]).map(|x| money(x, false)).unwrap_or("-".into()), 16),
            rpad(&pl_s, 24),
            if usd.is_none() { "  통화 모름" } else { "" }
        );
    }
    out
}

/// 미체결 주문
fn open_orders(b: &Board, st: Style) -> String {
    let Style { bold, dim, r, .. } = st;
    let mut out = String::new();
    let open = b.open_sorted();
    out += &format!(
        "\n{bold}미체결 주문 {}{r}{}\n",
        if b.open_unread { "-".to_string() } else { open.len().to_string() },
        if b.more_open { " (100건 넘음, 일부만 표시)" } else { "" }
    );
    if b.open_unread {
        let old = if open.is_empty() { "" } else { ". 아래는 앞서 확인한 주문입니다" };
        out += &format!("{dim}  목록을 읽지 못했습니다{old}{r}\n");
    } else if open.is_empty() {
        out += &format!("{dim}  없음{r}\n");
    }
    for (i, o) in open.iter().enumerate() {
        out += &format!("  {}{:>2}{r}  {}\n", bold, i + 1, order_line(o));
    }
    out
}

/// 실시간 주문 이벤트
fn events(b: &Board, st: Style) -> String {
    let Style { color, bold, dim, r } = st;
    let mut out = String::new();
    out += &format!("\n{bold}실시간 주문 이벤트{r}{dim}  (이 화면을 켠 뒤부터, 최근 {MAX_EVENTS}건){r}\n");
    if b.events.is_empty() {
        out += &format!("{dim}  아직 없음 — 접수·체결·취소가 생기면 여기에 표시됩니다{r}\n");
    }
    for (at, ev, o) in &b.events {
        out += &format!("  {}\n", event_line(at, ev, o, color));
    }
    out
}

/// 취소 확인 또는 키 안내
fn prompt(b: &Board, st: Style) -> String {
    let Style { bold, dim, r, .. } = st;
    let mut out = String::new();
    out += "\n";
    if !b.pending_cancel.is_empty() {
        out += &format!("\x1b[1;33m아래 {}건을 취소할까요?{r}\n", b.pending_cancel.len());
        for o in &b.pending_cancel {
            out += &format!("  {}\n", order_line(o));
        }
        out += &format!("{bold}y{r} 취소 요청 보내기 · 다른 키는 그만두기\n");
    } else {
        if !b.notice.is_empty() {
            out += &format!("{}\n", b.notice);
        }
        out += &format!(
            "{dim}취소: 번호 입력 후 Enter (여러 개는 1 3, 전부는 a) · r 새로고침 · q 종료{r}   > {}{bold}_{r}\n",
            b.input
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{ev, order};
    use super::*;

    #[test]
    fn money_format() {
        assert_eq!(money(1234567.0, false, false), "₩1,234,567");
        assert_eq!(money(-12345.0, false, true), "-₩12,345");
        assert_eq!(money(12.5, true, true), "+$12.50");
        assert_eq!(money(1234.567, true, false), "$1,234.57");
        assert_eq!(money(0.0, true, true), "$0.00");
        assert_eq!(money(-0.001, true, true), "$0.00");
    }

    #[test]
    fn render_shows_balance_holdings_orders_and_events() {
        let mut b = Board {
            account: 3,
            cash_krw: Some("1500000".into()),
            cash_usd: Some("250.5".into()),
            holdings: json!({
                "totalPurchaseAmount": {"krw": "1000000", "usd": "1000"},
                "marketValue": {"amount": {"krw": "1100000", "usd": "950"}},
                "profitLoss": {"amount": {"krw": "100000", "usd": "-50"}},
                "items": [{"symbol": "005930", "name": "삼성전자", "currency": "KRW", "quantity": "10",
                    "averagePurchasePrice": "100000", "lastPrice": "110000",
                    "marketValue": {"amount": "1100000"}, "profitLoss": {"amount": "100000", "rate": "0.1"}}]
            }),
            ..Default::default()
        };
        b.apply(&ev("PARTIAL_FILL", order("o1", "AAPL", "PARTIAL_FILLED", "4", "2026-12-18T10:00:00")), "10:00:01");
        let s = render(&b, false, true);
        for want in [
            "₩1,500,000",
            "$250.50",
            "₩1,100,000",
            "$950.00",
            "+₩100,000 (+10.00%)",
            "-$50.00 (-5.00%)",
            "삼성전자",
            "미체결 주문 1",
            "부분체결",
            "4/10주",
            "평균 189.9",
            "취소: 번호 입력",
        ] {
            assert!(s.contains(want), "{want} 없음:\n{s}");
        }
        assert!(!render(&b, false, false).contains("취소: 번호 입력"), "조회 전용이면 키 안내 없음");
        b.pending_cancel = vec![b.open["o1"].clone()];
        assert!(render(&b, false, true).contains("1건을 취소할까요?"));
    }
}
