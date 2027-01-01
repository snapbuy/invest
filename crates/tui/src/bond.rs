//! `hantu-ticker bond [종목...]`: 장내채권 호가 상자

use anyhow::{bail, Context, Result};
use tossinvest_core::bond::{years_between, Bond, BondBook, BondLevel, BondPrice};

use crate::book_box::{fmt_num, fmt_qty, BLUE, BOLD, DIM, RED, REV, RST};
use crate::text::{clip, pad, rpad, vis_w};

/// 한 화면에 볼 수 있는 종목 수. 요청 한도 안에서 갱신되게 막는다
pub const MAX: usize = 10;
const EVERY: u64 = 2;
/// 이름 검색 결과를 보여 줄 최대 개수
const LIST: usize = 30;

pub const USAGE: &str = "\
사용법: hantu-ticker bond [종목...] [-e 초] [--once]
        hantu-ticker bond [종목...] yc [-e 초] [--once]

  장내채권의 매수·매도 호가 5단계를 잔량, 수익률과 함께 실시간으로 봅니다.
  종목을 생략하면 최근에 발행된 국고채 3년·5년·10년·30년입니다.

  종목: 표준코드 12자리(KR2033022D33) 또는 종목명의 일부(26-5, 삼성).
        이름이 여러 종목에 맞으면 목록을 보여 주니 코드나 더 긴 이름으로 다시 적으세요.
        idx(또는 지표물)는 만기별로 가장 최근에 나온 국고채 2·3·5·10·20·30·50년 전부입니다.
        공백으로 구분해 10종목까지.

  yc       호가 대신 국고채 수익률 곡선(yield curve)을 실시간으로 그리고, 적은 종목을 그 위에 표시합니다.
           같은 만기의 국고채보다 수익률이 얼마나 높은지도 나옵니다. 종목 없이 yc만 쓰면 키가 필요 없습니다.
           켜 둔 화면에서 종목의 번호를 누르면 그 종목의 호가창이 열리고, Esc나 같은 번호를 누르면 곡선으로 돌아옵니다.
           곡선은 -e와 관계없이 10초보다 자주 받지 않습니다
  -e 초    갱신 간격 (기본 2, 1~60)
  --once   한 번만 출력

  한국투자증권 앱키가 필요합니다: 환경변수 KIS_APP_KEY, KIS_APP_SECRET
  또는 ~/.config/kis/credentials 파일. 조회만 하고 주문은 하지 않습니다.

  예: hantu-ticker bond
      hantu-ticker bond 26-5
      hantu-ticker bond KR2033022D33 --once
      hantu-ticker bond 26-5 yc
      hantu-ticker bond idx yc";

#[derive(Debug, PartialEq)]
pub struct Opts {
    /// 코드 또는 이름의 일부. 비어 있으면 국고채
    pub words: Vec<String>,
    pub every: u64,
    pub once: bool,
    /// 호가 대신 수익률 곡선
    pub curve: bool,
}

/// "bond" 뒤의 인자. 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut o = Opts { words: Vec::new(), every: EVERY, once: false, curve: false };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "--once" => o.once = true,
            "-e" | "--every" => {
                let v = it.next().and_then(|v| v.parse().ok()).filter(|n| (1..=60).contains(n));
                o.every = v.context("-e에는 1~60 사이의 초를 적어 주세요")?;
            }
            _ if a.starts_with('-') => bail!("알 수 없는 옵션: {a}\n\n{USAGE}"),
            _ => {
                let w = a.trim().to_uppercase();
                if w == "YC" {
                    o.curve = true;
                } else if !w.is_empty() && !o.words.contains(&w) {
                    o.words.push(w);
                }
            }
        }
    }
    if o.words.len() > MAX {
        bail!("한 번에 {MAX}종목까지 볼 수 있습니다");
    }
    Ok(Some(o))
}

/// 상자 하나에 그릴 값
#[derive(Debug, Clone, Default)]
pub struct View {
    pub bond: Bond,
    pub price: BondPrice,
    pub book: BondBook,
    /// 마지막 조회가 실패했으면 그 이유
    pub error: Option<String>,
}

fn date(s: &str) -> String {
    match (s.get(..4), s.get(4..6), s.get(6..8)) {
        (Some(y), Some(m), Some(d)) => format!("{y}-{m}-{d}"),
        _ => s.to_string(),
    }
}

/// 만기까지 남은 기간. 1년 미만은 개월. 9999년은 만기가 없는 영구채
pub(crate) fn left(today: &str, matures: &str) -> String {
    if matures.starts_with("9999") {
        return "영구채".into();
    }
    match years_between(today, matures) {
        Some(y) if y >= 1.0 => format!("{y:.1}년 남음"),
        Some(y) if y >= 0.0 => format!("{:.0}개월 남음", (y * 12.0).max(1.0)),
        _ => String::new(),
    }
}

/// 이름이 여러 종목에 맞을 때의 목록
pub fn render_matches(word: &str, found: &[&Bond], today: &str) -> String {
    let mut out =
        format!("'{word}'에 맞는 채권이 {}개입니다. 코드나 더 긴 이름으로 다시 적어 주세요.\n\n", found.len());
    let w = found.iter().take(LIST).map(|b| vis_w(&b.name)).max().unwrap_or(0);
    for b in found.iter().take(LIST) {
        out += &format!("{}  {}  만기 {} ({})\n", b.code, pad(&b.name, w), date(&b.matures), left(today, &b.matures));
    }
    if found.len() > LIST {
        out += &format!("… 만기가 가까운 {LIST}개만 보여 줍니다\n");
    }
    out
}

const W_QTY: usize = 14;
const W_PRICE: usize = 10;
const W_YLD: usize = 9;
const BOX_W: usize = W_QTY * 2 + W_PRICE + W_YLD + 6;
const DEPTH: usize = 5;

/// 호가 상자 (줄마다 표시 폭이 같고 줄 수도 늘 같다)
pub fn bond_box(v: &View, today: &str) -> Vec<String> {
    let p = &v.price;
    let color = |x: f64| match p.prev_close {
        Some(b) if x > b => RED,
        Some(b) if x < b => BLUE,
        _ => "",
    };
    let money = |x: f64| fmt_num(x, 1);
    let split = |l: &str, r: &str| format!("{}{r}", pad(l, BOX_W.saturating_sub(vis_w(r))));
    let mut out = Vec::new();

    let head = match p.price {
        Some(x) => {
            let c = color(x);
            let change = p.prev_close.map_or(String::new(), |b| {
                let mark = if x > b {
                    "▲"
                } else if x < b {
                    "▼"
                } else {
                    ""
                };
                format!(" {mark}{} {:+.2}%", money((x - b).abs()), (x - b) / b * 100.0)
            });
            format!("{c}{BOLD}{}{RST}{c}{change}{RST}", money(x))
        }
        None => format!("{DIM}현재가 없음{RST}"),
    };
    let name = if v.bond.name.is_empty() { &p.name } else { &v.bond.name };
    let name = if name.is_empty() { &v.bond.code } else { name };
    out.push(split(&format!("{BOLD}{}{RST}", clip(name, BOX_W.saturating_sub(vis_w(&head) + 1))), &head));

    let yld = p.yld.map_or(String::new(), |y| format!("수익률 {BOLD}{y:.3}%{RST}"));
    let volume = p.volume.map_or(String::new(), |q| format!("거래량 {}", fmt_qty(q)));
    out.push(split(&yld, &volume));

    let term = if v.bond.matures.is_empty() {
        String::new()
    } else {
        format!("만기 {} ({})", date(&v.bond.matures), left(today, &v.bond.matures))
    };
    out.push(split(&format!("{DIM}{}{RST}", v.bond.code), &format!("{DIM}{term}{RST}")));

    let ohl: Vec<String> = [("시", p.open), ("고", p.high), ("저", p.low)]
        .iter()
        .filter_map(|(k, x)| x.map(|x| format!("{DIM}{k}{RST} {}{}{RST}", color(x), money(x))))
        .collect();
    let base = p.prev_close.map_or(String::new(), |b| format!("{DIM}전일{RST} {}", money(b)));
    out.push(split(&ohl.join("  "), &base));

    let rule = |mid: &str| {
        let bar = |n: usize| "─".repeat(n);
        format!("{DIM}{}{mid}{}{mid}{}{RST}", bar(W_QTY + 1), bar(W_PRICE + W_YLD + 2), bar(W_QTY + 1))
    };
    let row = |ask: &str, price: &str, yld: &str, bid: &str| {
        format!("{} │ {}{} │ {}", rpad(ask, W_QTY), rpad(price, W_PRICE), rpad(yld, W_YLD), rpad(bid, W_QTY))
    };
    out.push(rule("┬"));
    out.push(format!("{DIM}{}{RST}", row("매도잔량", "가격", "수익률", "매수잔량")));
    let level = |l: Option<&BondLevel>, ask: bool| {
        let Some(l) = l else { return row("", "", "", "") };
        let now = if p.price.is_some_and(|x| (x - l.price).abs() < 0.05) { REV } else { "" };
        let price = format!("{}{now}{}{RST}", color(l.price), money(l.price));
        let yld = l.yld.map_or(String::new(), |y| format!("{y:.3}%"));
        let qty = format!("{}{}{RST}", if ask { BLUE } else { RED }, fmt_qty(l.qty));
        if ask {
            row(&qty, &price, &yld, "")
        } else {
            row("", &price, &yld, &qty)
        }
    };
    if v.book.asks.is_empty() && v.book.bids.is_empty() {
        for i in 0..DEPTH * 2 {
            let note = if i == DEPTH - 1 { "호가 없음" } else { "" };
            out.push(row("", &format!("{DIM}{note}{RST}"), "", ""));
        }
    } else {
        out.extend((0..DEPTH).rev().map(|i| level(v.book.asks.get(i), true)));
        out.extend((0..DEPTH).map(|i| level(v.book.bids.get(i), false)));
    }
    out.push(rule("┴"));

    let total = |x: Option<f64>| x.map(fmt_qty).unwrap_or_default();
    let time = format!("{DIM}{}{RST}", v.book.time);
    let sums = row(&total(v.book.ask_total), &time, "", &total(v.book.bid_total)).replace('│', " ");
    out.push(sums);
    out.push(
        v.error.as_ref().map_or(String::new(), |e| format!("{RED}{}{RST}", clip(&format!("갱신 실패: {e}"), BOX_W))),
    );
    out.into_iter().map(|l| pad(&l, BOX_W)).collect()
}

/// 상자들을 창 폭에 맞춰 나란히 놓은 화면
pub fn screen(views: &[View], head: &str, today: &str, cols: usize) -> String {
    const GAP: usize = 4;
    let boxes: Vec<_> = views.iter().map(|v| bond_box(v, today)).collect();
    let per_row = ((cols.saturating_sub(1) + GAP) / (BOX_W + GAP)).max(1);
    let mut out = format!("{head}\n");
    for chunk in boxes.chunks(per_row) {
        out.push('\n');
        for i in 0..chunk[0].len() {
            let row: Vec<&str> = chunk.iter().map(|b| b[i].as_str()).collect();
            out += row.join(&" ".repeat(GAP)).trim_end();
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    fn view() -> View {
        let lv = |price, qty, yld| BondLevel { price, qty, yld: Some(yld) };
        View {
            bond: Bond {
                code: "KR103501GG97".into(),
                name: "국고03250-3606(26-5)".into(),
                listed: "20260428".into(),
                issued: "20260610".into(),
                matures: "20360610".into(),
            },
            price: BondPrice {
                price: Some(10012.0),
                prev_close: Some(10000.0),
                yld: Some(3.655),
                volume: Some(1234.0),
                ..Default::default()
            },
            book: BondBook {
                asks: vec![lv(10015.0, 5000.0, 3.65), lv(10020.5, 700.0, 3.64)],
                bids: vec![lv(10012.0, 300.0, 3.655)],
                ask_total: Some(5700.0),
                bid_total: Some(300.0),
                time: "10:15:30".into(),
            },
            error: None,
        }
    }

    #[test]
    fn args_take_codes_names_and_options() {
        assert_eq!(args("").unwrap(), Some(Opts { words: vec![], every: 2, once: false, curve: false }));
        let o = args("26-5 kr2033022d33 26-5 -e 5 --once").unwrap().unwrap();
        assert_eq!(o, Opts { words: vec!["26-5".into(), "KR2033022D33".into()], every: 5, once: true, curve: false });
        let o = args("26-5 yc -e 5").unwrap().unwrap();
        assert!(o.curve && o.every == 5 && o.words == ["26-5"]);
        assert_eq!(args("--help").unwrap(), None);
        for bad in ["-e 0", "-e", "-x", "1 2 3 4 5 6 7 8 9 10 11"] {
            assert!(args(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn box_has_equal_widths_and_asks_above_bids() {
        let b = bond_box(&view(), "20261229");
        assert!(b.iter().all(|l| vis_w(l) == BOX_W), "{b:#?}");
        let at = |s: &str| b.iter().position(|l| l.contains(s)).unwrap_or_else(|| panic!("{s} 없음: {b:#?}"));
        assert!(at("10,020.5") < at("10,015.0") && at("10,015.0") < at("3.655% │"));
        assert!(b[0].contains("▲12.0 +0.12%") && b[2].contains("만기 2036-06-10 (9.4년 남음)"), "{b:#?}");
        // 현재가와 같은 호가만 반전
        assert_eq!(b.iter().filter(|l| l.contains(REV)).count(), 1);
    }

    #[test]
    fn remaining_term() {
        assert_eq!(left("20261229", "99991231"), "영구채");
        assert_eq!(left("20261229", "20270601"), "5개월 남음");
    }

    #[test]
    fn empty_and_failed_views_keep_the_same_height() {
        let full = bond_box(&view(), "20261229").len();
        let v = View { error: Some("한국투자증권: 거절 ".repeat(9)), ..Default::default() };
        let b = bond_box(&v, "20261229");
        assert_eq!(b.len(), full);
        assert!(b.iter().all(|l| vis_w(l) == BOX_W), "{b:#?}");
        assert!(b.iter().any(|l| l.contains("호가 없음")) && b.last().unwrap().contains("갱신 실패"));
    }

    #[test]
    fn screen_places_boxes_side_by_side_when_wide() {
        let two = [view(), view()];
        let lines = |cols| screen(&two, "머리", "20261229", cols).lines().count();
        assert!(lines(BOX_W * 2 + 5) < lines(BOX_W + 1));
    }
}
