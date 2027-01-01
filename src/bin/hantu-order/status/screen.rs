//! 조회 결과를 화면 문자열로 만들기 (조회 없음)

use serde_json::Value;
use tossinvest_brokers::kis::account::rows;
use tossinvest_core::value::num;
use tossinvest_tui::book_box::{fmt_qty, BOLD, DIM, RST};
use tossinvest_tui::text::{clip, pad, rpad};

use super::{side_name, Today, View};
use crate::{text, won};

struct Screen {
    out: String,
    color: bool,
}

pub fn render(v: &View, time: &str, color: bool) -> String {
    let mut s = Screen { out: String::new(), color };
    s.head("한국투자증권 국내주식", &format!("계좌 {}  {time}", v.number));
    s.balance(v);
    if let Some(t) = &v.today {
        s.realized(t);
        s.open_orders(t);
    }
    s.out
}

impl Screen {
    fn style(&self, s: &str, code: &str) -> String {
        if self.color {
            format!("{code}{s}{RST}")
        } else {
            s.to_string()
        }
    }

    fn line(&mut self, s: &str) {
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn head(&mut self, title: &str, note: &str) {
        let (t, n) = (self.style(title, BOLD), self.style(note, DIM));
        self.line(&format!("\n{t}  {n}"));
    }

    fn failed(&mut self, what: &str, e: &anyhow::Error) {
        self.line(&format!("  {what} 조회 실패: {e:#}"));
    }

    fn amount(&mut self, label: &str, v: Option<f64>) {
        self.line(&format!("  {}{}", pad(label, 16), rpad(&won(v), 20)));
    }

    /// 손익과 수익률 (이익 빨강, 손실 파랑)
    fn profit(&self, amt: Option<f64>, rate: Option<f64>, w: usize) -> String {
        let Some(a) = amt else { return rpad("-", w) };
        let rate = rate.map(|r| format!(" ({r:+.2}%)")).unwrap_or_default();
        let s = rpad(&format!("{}{}{rate}", if a > 0.0 { "+" } else { "" }, won(amt)), w);
        match a {
            a if a > 0.0 => self.style(&s, "\x1b[31m"),
            a if a < 0.0 => self.style(&s, "\x1b[34m"),
            _ => s,
        }
    }

    fn balance(&mut self, v: &View) {
        let b = match &v.balance {
            Ok(b) => b,
            Err(e) => {
                self.failed("잔고", e);
                return self.buying_power(v);
            }
        };
        let total = |k: &str| num(&b["output2"][0][k]);
        self.amount("예수금", total("dnca_tot_amt"));
        self.amount("예수금 (D+2)", total("prvs_rcdl_excc_amt"));
        self.buying_power(v);
        let (buy, pl) = (total("pchs_amt_smtl_amt"), total("evlu_pfls_smtl_amt"));
        self.amount("매입금액", buy);
        self.amount("평가금액", total("evlu_amt_smtl_amt"));
        let rate = pl.zip(buy).filter(|(_, b)| *b > 0.0).map(|(p, b)| p / b * 100.0);
        let p = self.profit(pl, rate, 20);
        self.line(&format!("  {}{p}", pad("평가손익", 16)));
        self.amount("총평가금액", total("tot_evlu_amt"));
        self.holdings(b);
    }

    fn buying_power(&mut self, v: &View) {
        match &v.buying_power {
            Ok(x) => self.amount("주문가능금액", Some(*x)),
            Err(e) => self.failed("주문가능금액", e),
        }
    }

    fn holdings(&mut self, b: &Value) {
        // 오늘 전량 매도한 종목은 수량 0으로 남아 있을 수 있음
        let rows: Vec<&Value> = match rows(b, "output1") {
            Ok(r) => r.iter().filter(|r| num(&r["hldg_qty"]) != Some(0.0)).collect(),
            Err(e) => return self.failed("보유종목", &e),
        };
        self.line(&format!("\n  보유종목 {}", rows.len()));
        if rows.is_empty() {
            return;
        }
        let header = format!(
            "  {} {} {} {} {} {} {}",
            pad("종목", 8),
            pad("이름", 18),
            rpad("수량", 10),
            rpad("매입가", 12),
            rpad("현재가", 12),
            rpad("평가금액", 16),
            rpad("평가손익", 26)
        );
        let header = self.style(&header, DIM);
        self.line(&header);
        for r in rows {
            let [qty, avg, cur, eval, pl, rate] =
                ["hldg_qty", "pchs_avg_pric", "prpr", "evlu_amt", "evlu_pfls_amt", "evlu_pfls_rt"].map(|k| num(&r[k]));
            let p = self.profit(pl, rate, 26);
            self.line(&format!(
                "  {} {} {} {} {} {} {p}",
                pad(text(r, "pdno"), 8),
                pad(&clip(text(r, "prdt_name"), 18), 18),
                rpad(&qty.map_or("-".into(), fmt_qty), 10),
                rpad(&won(avg), 12),
                rpad(&won(cur), 12),
                rpad(&won(eval), 16),
            ));
        }
    }

    fn realized(&mut self, t: &Today) {
        self.line("");
        let (v, list) = match t.realized.as_ref().map(|v| (v, rows(v, "output1"))) {
            Ok((v, Ok(list))) => (v, list),
            Ok((_, Err(e))) => return self.failed("오늘 실현손익", &e),
            Err(e) => return self.failed("오늘 실현손익", e),
        };
        if list.is_empty() {
            return self.line(&format!("  {}{}", pad("오늘 실현손익", 16), rpad("내역 없음", 20)));
        }
        let sum = if v["output2"].is_array() { &v["output2"][0] } else { &v["output2"] };
        let p = self.profit(num(&sum["tot_rlzt_pfls"]), num(&sum["tot_pftrt"]), 20);
        self.line(&format!("  {}{p}", pad("오늘 실현손익", 16)));
        for r in list.iter().filter(|r| num(&r["sll_qty"]) != Some(0.0)) {
            let p = self.profit(num(&r["rlzt_pfls"]), num(&r["pfls_rt"]), 26);
            self.line(&format!(
                "  {} {} {} {p}",
                pad(text(r, "pdno"), 8),
                pad(&clip(text(r, "prdt_name"), 18), 18),
                rpad(&format!("{}주 매도", num(&r["sll_qty"]).map_or("-".into(), fmt_qty)), 15)
            ));
        }
    }

    fn open_orders(&mut self, t: &Today) {
        self.line("");
        let rows: Vec<&Value> = match t.open.as_ref().map(|v| rows(v, "output")) {
            Ok(Ok(r)) => r.iter().filter(|r| num(&r["psbl_qty"]) != Some(0.0)).collect(),
            Ok(Err(e)) => return self.failed("미체결", &e),
            Err(e) => return self.failed("미체결", e),
        };
        self.line(&format!("  미체결 주문 {}", rows.len()));
        for r in rows {
            let side = match side_name(r) {
                "매수" => self.style("매수", "\x1b[31m"),
                "매도" => self.style("매도", "\x1b[34m"),
                s => pad(s, 4),
            };
            let tm = text(r, "ord_tmd");
            let time = match (tm.get(..2), tm.get(2..4), tm.get(4..6)) {
                (Some(h), Some(m), Some(s)) => format!("{h}:{m}:{s}"),
                _ => pad("-", 8),
            };
            // 시장가 주문은 가격이 0으로 온다
            let price = match num(&r["ord_unpr"]) {
                Some(0.0) => String::new(),
                p => format!(" {}", won(p)),
            };
            let qty = |k: &str| num(&r[k]).map_or("-".into(), fmt_qty);
            self.line(&format!(
                "  {time}  {side} {} {} 남은 {}/{}주  {}{price}  {}  주문번호 {}",
                pad(text(r, "pdno"), 8),
                pad(&clip(text(r, "prdt_name"), 18), 18),
                qty("psbl_qty"),
                qty("ord_qty"),
                text(r, "ord_dvsn_name"),
                text(r, "excg_id_dvsn_cd"),
                text(r, "odno"),
            ));
        }
    }
}
