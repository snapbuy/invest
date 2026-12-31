//! `hantu-ticker fu [월물...]`, `hantu-ticker op [월물] [행사가...]`: 코스피200 선물·옵션 호가 상자

use anyhow::{bail, Result};
use tossinvest_core::futopt::{month_word, Book, Contract, Kind, MonthWord, Quote, Session};

use crate::book_box::{self, book_box, fmt_num, fmt_qty, BoxView, DIM, RED, RST};
use crate::text::{clip, pad};

/// 한 화면에 볼 수 있는 월물(선물)이나 행사가(옵션) 수
pub const MAX: usize = 5;
const DEPTH: usize = 5;

pub const FU_USAGE: &str = "\
사용법: hantu-ticker fu [월물...] [--day | --night] [--once]

  코스피200 선물의 매수·매도 호가 5단계를 실시간으로 봅니다.
  월물을 생략하면 만기가 가장 가까운 월물입니다.

  월물: 3 또는 3월(다음에 오는 3월물), 2703, 202703. 공백으로 구분해 5개까지

  --day      주간장 (08:45~15:45)
  --night    야간장 (18:00~다음 날 06:00)
             둘 다 생략하면 지금 시각에 맞는 장을 보여 주고, 장이 바뀌면 따라 바뀝니다
  --once     한 번만 출력

  한국투자증권 실전투자 앱키가 필요합니다: 환경변수 KIS_APP_KEY, KIS_APP_SECRET
  또는 ~/.config/kis/credentials 파일. 조회만 하고 주문은 하지 않습니다.

  예: hantu-ticker fu
      hantu-ticker fu 3 6
      hantu-ticker fu 2706 --night";

pub const OP_USAGE: &str = "\
사용법: hantu-ticker op [월물] [행사가...] [--day | --night] [--once]

  코스피200 옵션의 매수·매도 호가 5단계를 콜과 풋을 나란히 실시간으로 봅니다.
  월물을 생략하면 만기가 가장 가까운 월물, 행사가를 생략하면 선물 현재가에 가장 가까운 행사가입니다.

  월물:   2 또는 2월(다음에 오는 2월물), 2702, 202702
  행사가: 800, 802.5처럼 적습니다. 공백으로 구분해 5개까지

  --day      주간장 (08:45~15:45)
  --night    야간장 (18:00~다음 날 06:00)
             둘 다 생략하면 지금 시각에 맞는 장을 보여 주고, 장이 바뀌면 따라 바뀝니다
  --once     한 번만 출력

  한국투자증권 실전투자 앱키가 필요합니다: 환경변수 KIS_APP_KEY, KIS_APP_SECRET
  또는 ~/.config/kis/credentials 파일. 조회만 하고 주문은 하지 않습니다.

  예: hantu-ticker op
      hantu-ticker op 2월
      hantu-ticker op 2702 790 800 810";

#[derive(Debug, Default, PartialEq)]
pub struct Opts {
    pub option: bool,
    pub months: Vec<MonthWord>,
    pub strikes: Vec<f64>,
    /// 장을 고정했으면 그 장
    pub session: Option<Session>,
    pub once: bool,
}

/// "fu"(option = false)나 "op"(option = true) 뒤의 인자. 도움말이면 Ok(None)
pub fn parse_args(option: bool, args: &[String]) -> Result<Option<Opts>> {
    let usage = if option { OP_USAGE } else { FU_USAGE };
    let mut o = Opts { option, ..Default::default() };
    for a in args {
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "--once" => o.once = true,
            "--day" | "--night" => {
                let s = if a == "--day" { Session::Day } else { Session::Night };
                if o.session.is_some_and(|x| x != s) {
                    bail!("--day와 --night 중 하나만 적어 주세요");
                }
                o.session = Some(s);
            }
            _ if a.starts_with('-') => bail!("알 수 없는 옵션: {a}\n\n{usage}"),
            _ => match (month_word(a), a.parse::<f64>()) {
                (Some(m), _) => {
                    if !o.months.contains(&m) {
                        o.months.push(m);
                    }
                }
                (None, Ok(s)) if option && s.is_finite() && s > 12.0 => {
                    if !o.strikes.contains(&s) {
                        o.strikes.push(s);
                    }
                }
                _ if option => bail!("'{a}'는 월물(2, 2702)이나 행사가(800, 802.5)가 아닙니다"),
                _ => bail!("'{a}'는 월물이 아닙니다. 3, 2703, 202703처럼 적어 주세요"),
            },
        }
    }
    if option && o.months.len() > 1 {
        bail!("옵션은 한 번에 한 월물만 볼 수 있습니다");
    }
    if o.months.len() > MAX || o.strikes.len() > MAX {
        bail!("한 번에 {MAX}개까지 볼 수 있습니다");
    }
    Ok(Some(o))
}

/// 상자 하나에 그릴 값
#[derive(Debug, Default)]
pub struct View {
    pub contract: Contract,
    pub quote: Quote,
    pub book: Book,
    /// 직전 체결 대비 (1 오름, -1 내림)
    pub tick: i8,
    /// 마지막 조회가 실패했으면 그 이유
    pub error: Option<String>,
}

impl View {
    /// 실시간 체결을 반영한다
    pub fn trade(&mut self, q: Quote) {
        self.tick = match (self.quote.price, q.price) {
            (Some(a), Some(b)) if b > a => 1,
            (Some(a), Some(b)) if b < a => -1,
            _ => self.tick,
        };
        self.quote = q;
        self.error = None;
    }
}

/// "202703" → "2027-03"
pub fn month_name(m: &str) -> String {
    format!("{}-{}", m.get(..4).unwrap_or(m), m.get(4..).unwrap_or(""))
}

fn title(c: &Contract) -> String {
    let month = month_name(&c.month);
    match c.kind {
        Kind::Future => format!("선물 {month} ({})", c.code),
        Kind::Call => format!("콜 {:.1} {month} ({})", c.strike, c.code),
        Kind::Put => format!("풋 {:.1} {month} ({})", c.strike, c.code),
    }
}

/// 공용 호가 상자 아래에 미결제약정과 옵션 지표를 한 줄 붙인다
pub fn fo_box(v: &View) -> Vec<String> {
    let q = &v.quote;
    let levels = |l: &[tossinvest_core::futopt::Level]| {
        l.iter().map(|x| book_box::Level { price: x.price, qty: x.qty, delta: 0.0 }).collect()
    };
    let view = BoxView {
        title: title(&v.contract),
        decimals: 2,
        base: q.price.zip(q.change).map(|(p, c)| p - c),
        cur: q.price,
        change: q.change,
        rate: q.rate,
        tick: v.tick,
        volume: q.volume,
        last_qty: q.last_qty,
        neutral_qty: true,
        trade_time: q.time.clone(),
        open: q.open,
        high: q.high,
        low: q.low,
        asks: levels(&v.book.asks),
        bids: levels(&v.book.bids),
        ask_total: v.book.ask_total,
        bid_total: v.book.bid_total,
        book_time: v.book.time.clone(),
        ..Default::default()
    };
    let mut out = book_box(&view, DEPTH);
    let last = match &v.error {
        Some(e) => format!("{RED}{}{RST}", clip(&format!("조회 실패: {e}"), book_box::BOX_W)),
        None => [
            q.open_interest.map(|x| format!("미결제 {}", fmt_qty(x))),
            q.iv.map(|x| format!("내재변동성 {x:.2}%")),
            q.delta.map(|x| format!("델타 {}", fmt_num(x, 2))),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("  "),
    };
    out.push(pad(&format!("{DIM}{last}{RST}"), book_box::BOX_W));
    out
}

/// 상자들을 창 폭에 맞춰 놓은 화면. 옵션은 콜과 풋이 짝을 이루도록 한 줄에 둘까지만 놓는다
pub fn screen(views: &[View], head: &str, cols: usize) -> String {
    let boxes: Vec<_> = views.iter().map(fo_box).collect();
    let option = views.iter().any(|v| v.contract.kind != Kind::Future);
    let cols = if option { cols.min(book_box::BOX_W * 2 + 4) } else { cols };
    book_box::screen(&boxes, head, cols)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::vis_w;
    use tossinvest_core::futopt::Level;

    fn args(option: bool, s: &str) -> Result<Option<Opts>> {
        parse_args(option, &s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn args_tell_months_from_strikes() {
        let o = args(true, "2702 800 802.5 800 --night").unwrap().unwrap();
        assert_eq!((o.months, o.strikes), (vec![MonthWord::Exact(2027, 2)], vec![800.0, 802.5]));
        assert_eq!(o.session, Some(Session::Night));
        let o = args(false, "3 6월 --once").unwrap().unwrap();
        assert_eq!((o.months, o.once), (vec![MonthWord::Next(3), MonthWord::Next(6)], true));
        assert_eq!(args(true, "--help").unwrap(), None);
        for (option, bad) in [
            (false, "800"),
            (true, "2 3"),
            (true, "0"),
            (true, "콜"),
            (true, "nan"),
            (false, "--day --night"),
            (false, "-x"),
            (true, "1 2 3"),
        ] {
            assert!(args(option, bad).is_err(), "{bad}");
        }
    }

    fn view(kind: Kind) -> View {
        View {
            contract: Contract { code: "B01701800".into(), kind, month: "202701".into(), strike: 800.0, atm: true },
            quote: Quote {
                price: Some(3.15),
                change: Some(-0.25),
                rate: Some(-7.35),
                open_interest: Some(1234.0),
                iv: Some(18.2),
                ..Default::default()
            },
            book: Book {
                asks: vec![Level { price: 3.2, qty: 12.0 }],
                bids: vec![Level { price: 3.15, qty: 7.0 }],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn boxes_keep_their_size_with_and_without_data() {
        let full = fo_box(&view(Kind::Call));
        let all = full.join("\n");
        assert!(all.contains("콜 800.0 2027-01 (B01701800)") && all.contains("▼0.25 -7.35%"), "{all}");
        assert!(all.contains("미결제 1,234  내재변동성 18.20%"), "{all}");
        let empty = fo_box(&View { error: Some("거절 ".repeat(40)), ..Default::default() });
        assert_eq!(full.len(), empty.len());
        assert!(full.iter().chain(&empty).all(|l| vis_w(l) == book_box::BOX_W), "{empty:#?}");
    }

    #[test]
    fn calls_and_puts_stay_paired_on_wide_screens() {
        let four = [view(Kind::Call), view(Kind::Put), view(Kind::Call), view(Kind::Put)];
        let wide = screen(&four, "머리", 400);
        assert_eq!(wide.lines().filter(|l| l.contains("콜 800.0") && l.contains("풋 800.0")).count(), 2, "{wide}");
    }

    #[test]
    fn trades_mark_the_direction() {
        let mut v = view(Kind::Call);
        let at = |p| Quote { price: Some(p), ..Default::default() };
        v.trade(at(3.2));
        assert_eq!(v.tick, 1);
        v.trade(at(3.2));
        assert_eq!(v.tick, 1, "같은 값이면 그대로");
        v.trade(at(3.1));
        assert_eq!(v.tick, -1);
    }
}
