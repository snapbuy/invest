//! 종목코드 구분(국내·미국 거래소)과 종목 조회 응답 확인.

use serde_json::Value;

/// 미국주식 거래소 (나스닥 → 뉴욕 → 아멕스 순서로 찾는다)
pub const US_EXCHANGES: [&str; 3] = ["ND", "NY", "NA"];

/// 국내 종목코드 (6자리, 뒤에 _NX/_AL)
pub fn is_kr_code(code: &str) -> bool {
    let (base, suffix) = code.split_once('_').map_or((code, ""), |(b, x)| (b, x));
    base.len() == 6
        && base.bytes().next().is_some_and(|b| b.is_ascii_digit())
        && base.bytes().all(|b| b.is_ascii_alphanumeric())
        && ["", "NX", "AL"].contains(&suffix)
}

/// "NVDA" → (None, "NVDA"), "NY:IBM" → (Some("NY"), "IBM")
pub fn split_us(arg: &str) -> Option<(Option<&str>, &str)> {
    let (exch, sym) = match arg.split_once(':') {
        Some((x, s)) if US_EXCHANGES.contains(&x) => (Some(x), s),
        Some(_) => return None,
        None => (None, arg),
    };
    let ok = !sym.is_empty()
        && sym.len() <= 12
        && sym.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && sym.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    ok.then_some((exch, sym))
}

/// `usa20101` 응답에 종목이 들어 있나 (없는 거래소로 물으면 빈 값이 온다)
pub fn us_snapshot_found(v: &Value) -> bool {
    let has = |k: &str| v[k].as_str().is_some_and(|s| !s.trim().is_empty());
    has("stk_nm") || v["cur_prc"].as_str().and_then(num).is_some_and(|p| p != 0.0)
}

/// 1903: 종목 정보 없음 (그 거래소에 없는 종목)
pub fn is_no_symbol(msg: &str) -> bool {
    msg.contains("1903")
}

pub use tossinvest_core::value::parse_num as num;
