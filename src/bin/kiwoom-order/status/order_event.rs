//! 실시간 주문 알림(`REAL`)을 화면 한 줄로 바꾸기: 국내 `00` 주문체결, 미국 `F5` 주문체결

use tossinvest_brokers::kiwoom::{num, RealData};
use tossinvest_tui::book_box::fmt_qty;

use super::screen::hms;
use crate::api::{kr_code, money};

#[derive(Debug, PartialEq)]
pub struct OrderEvent {
    pub line: String,
    /// 체결 알림 (알림음을 울림)
    pub filled: bool,
}

/// 주문 알림이 아니면 None
pub fn describe(r: &RealData) -> Option<OrderEvent> {
    let usd = match r.kind.as_str() {
        "00" => false,
        "F5" => true,
        _ => return None,
    };
    let get = |fid: &str| r.values.get(fid).map_or("", |s| s.trim());
    let val = |fid: &str| num(get(fid)).map(f64::abs).filter(|v| *v > 0.0);
    let state = get("913");
    // 국내는 이번에 체결된 양(915)과 가격(914)이 따로 온다
    let (qty, price) = (val("915").or_else(|| val("911")), val("914").or_else(|| val("910")));
    let filled = state.contains("체결") && !state.contains("미체결") && qty.is_some();
    let side = get(if usd { "50072" } else { "905" }).trim_start_matches(['+', '-']);
    let (qty, price) = if filled { (qty, price) } else { (val("900"), val("901")) };
    let kind = get(if usd { "50073" } else { "906" });
    let mut line = format!("{} {state} {side} {} {}", hms(get("908")), kr_code(get("9001")), get("302"));
    line += &format!(" {}주", qty.map_or("-".into(), fmt_qty));
    match price {
        Some(p) => line += &format!(" {}", money(Some(p), usd)),
        None => line += &format!(" {kind}"),
    }
    if filled {
        line += &format!(" · 남은 {}주", fmt_qty(num(get("902")).unwrap_or(0.0).abs()));
    }
    if state.contains("거부") && !matches!(get("919"), "" | "0") {
        line += &format!(" · {}", get("919"));
    }
    line += &format!(" · 주문번호 {}", get("9203"));
    Some(OrderEvent { line, filled })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn real(kind: &str, v: &[(&str, &str)]) -> RealData {
        let values = v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        RealData { kind: kind.into(), name: String::new(), item: String::new(), values }
    }

    /// 키움 문서의 `00` 예시 (시장가 매수 접수)
    const KR: [(&str, &str); 12] = [
        ("9203", "0000018"),
        ("9001", "005930"),
        ("913", "접수"),
        ("302", "삼성전자"),
        ("900", "1"),
        ("901", "0"),
        ("902", "1"),
        ("905", "+매수"),
        ("906", "시장가"),
        ("908", "094022"),
        ("911", ""),
        ("919", "0"),
    ];

    #[test]
    fn kr_accept_and_fill() {
        let e = describe(&real("00", &KR)).unwrap();
        assert_eq!(e.line, "09:40:22 접수 매수 005930 삼성전자 1주 시장가 · 주문번호 0000018");
        assert!(!e.filled);
        let mut fill = KR.to_vec();
        fill.extend([("913", "체결"), ("900", "5"), ("902", "2"), ("910", "60700"), ("911", "3")]);
        fill.extend([("914", "60700"), ("915", "1")]);
        let e = describe(&real("00", &fill)).unwrap();
        assert_eq!(e.line, "09:40:22 체결 매수 005930 삼성전자 1주 ₩60,700 · 남은 2주 · 주문번호 0000018");
        assert!(e.filled);
    }

    #[test]
    fn us_accept_is_not_a_fill() {
        // 키움 문서의 `F5` 예시
        let v = [
            ("302", "엔비디아"),
            ("900", "1"),
            ("901", "0000198.4200"),
            ("902", "1"),
            ("908", "105247"),
            ("910", "000000000000"),
            ("911", "0"),
            ("913", "접수"),
            ("9001", "NVDA"),
            ("9203", "000000027"),
            ("50072", "매수"),
            ("50073", "지정가"),
        ];
        let e = describe(&real("F5", &v)).unwrap();
        assert_eq!(e.line, "10:52:47 접수 매수 NVDA 엔비디아 1주 $198.42 · 주문번호 000000027");
        assert!(!e.filled);
        assert_eq!(describe(&real("0B", &v)), None);
    }
}
