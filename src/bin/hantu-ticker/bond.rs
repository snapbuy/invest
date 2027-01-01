//! `hantu-ticker bond` 실행: 한국투자증권에서 장내채권 호가를 받아 몇 초마다 다시 그린다.
//! 옵션과 그리기는 `tossinvest-tui`의 `bond`, 조회는 `tossinvest-brokers`의 `kis`

use std::io::IsTerminal;
use std::time::Duration;

use anyhow::{bail, Result};
use tokio::time::{interval, MissedTickBehavior};
use tossinvest_brokers::kis::{fetch_bonds, Kis};
use tossinvest_core::bond::{index_treasuries, is_bond_code, is_index_word, latest_treasuries, search, Bond};
use tossinvest_core::date::kst_ymd;
use tossinvest_tui::bond::{render_matches, screen, Opts, View, MAX};
use tossinvest_tui::book_box::{self, now_hms, BOLD, DIM, RST};

/// 종목을 생략했을 때 보여 줄 국고채의 만기 (년)
const TENORS: [u32; 4] = [3, 5, 10, 30];
/// 현재가는 호가를 이만큼 받을 때마다 한 번. 장내채권은 체결이 드물어 요청을 아낀다
const PRICE_EVERY: u64 = 5;

/// 터미널이 아니거나 `--once`면 한 번만 출력한다
pub fn is_live(o: &Opts) -> bool {
    !o.once && std::io::stdout().is_terminal()
}

pub async fn run(o: Opts, keys: (String, String)) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let mut views: Vec<View> =
        pick(&http, &o.words).await?.into_iter().map(|bond| View { bond, ..Default::default() }).collect();
    let mut kis = Kis::new(http, keys);

    refresh(&mut kis, &mut views, true).await;
    // 처음부터 하나도 못 받았으면 키나 네트워크 문제라 화면을 띄우지 않는다
    if let Some(e) = views.iter().map(|v| v.error.as_ref()).collect::<Option<Vec<_>>>().and_then(|e| e.first().copied())
    {
        bail!("{e}");
    }
    if !is_live(&o) {
        let text = screen(&views, &header(None), &kst_ymd(0), book_box::term_size().0);
        let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        print!("{}", if color { text } else { super::plain(&text) });
        return Ok(());
    }

    let mut tick = interval(Duration::from_secs(o.every));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tick.tick().await;
    print!("\x1b[2J\x1b[?25l");
    let mut round = 0u64;
    loop {
        round += 1;
        let size = book_box::term_size();
        book_box::draw(&screen(&views, &header(Some(o.every)), &kst_ymd(0), size.0), size);
        tick.tick().await;
        refresh(&mut kis, &mut views, round.is_multiple_of(PRICE_EVERY)).await;
    }
}

fn header(every: Option<u64>) -> String {
    let live = every.map_or(String::new(), |s| format!(" · {s}초마다 갱신 · Ctrl-C 종료"));
    format!("{BOLD}장내채권 호가{RST} {DIM}· {} · 가격은 액면 1만원 기준{live}{RST}", now_hms())
}

/// 조회에 실패한 종목은 앞서 받은 값을 그대로 두고 이유만 적는다
pub(super) async fn refresh(kis: &mut Kis, views: &mut [View], price: bool) {
    for v in views {
        let got = async {
            v.book = kis.book(&v.bond.code).await?;
            if price {
                v.price = kis.price(&v.bond.code).await?;
            }
            anyhow::Ok(())
        }
        .await;
        v.error = got.err().map(|e| format!("{e:#}"));
    }
}

/// 적은 코드·이름 → 종목. 코드만 적었으면 종목 목록을 받지 못해도 호가는 볼 수 있다
async fn pick(http: &reqwest::Client, words: &[String]) -> Result<Vec<Bond>> {
    let all = match fetch_bonds(http).await {
        Ok(v) => v,
        Err(_) if !words.is_empty() && words.iter().all(|w| is_bond_code(w)) => Vec::new(),
        Err(e) => return Err(e),
    };
    choose(&all, words, &kst_ymd(0))
}

pub(super) fn choose(all: &[Bond], words: &[String], today: &str) -> Result<Vec<Bond>> {
    if words.is_empty() {
        let v = latest_treasuries(all, &TENORS, today);
        if v.is_empty() {
            bail!("종목 목록에서 국고채를 찾지 못했습니다. hantu-ticker bond <종목코드나 이름>으로 적어 주세요");
        }
        return Ok(v);
    }
    let mut out: Vec<Bond> = Vec::new();
    for w in words {
        if is_index_word(w) {
            let found = index_treasuries(all, today);
            if found.is_empty() {
                bail!("종목 목록에서 지표물을 찾지 못했습니다");
            }
            for (_, b) in found {
                if !out.contains(&b) {
                    out.push(b);
                }
            }
            continue;
        }
        let bond = if is_bond_code(w) {
            let known = all.iter().find(|b| b.code == *w).cloned();
            known.unwrap_or_else(|| Bond { code: w.clone(), ..Default::default() })
        } else {
            match search(all, w, today)[..] {
                [] => bail!("'{w}'에 맞는 장내채권이 없습니다"),
                [b] => b.clone(),
                ref many => bail!("{}", render_matches(w, many, today).trim_end()),
            }
        };
        if !out.contains(&bond) {
            out.push(bond);
        }
    }
    if out.len() > MAX {
        bail!("지표물까지 모두 {}종목입니다. 한 번에 {MAX}종목까지 볼 수 있습니다", out.len());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bond(code: &str, name: &str) -> Bond {
        Bond {
            code: code.into(),
            name: name.into(),
            listed: "20260428".into(),
            issued: "20260610".into(),
            matures: "20360610".into(),
        }
    }

    #[test]
    fn words_become_bonds() {
        let all = [bond("KR103501GG97", "국고03250-3606(26-5)"), bond("KR103502GG96", "국고03000-3606(26-6)")];
        let go = |w: &[&str]| choose(&all, &w.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "20261229");
        assert_eq!(go(&["26-5", "KR103501GG97"]).unwrap(), all[..1], "같은 종목은 한 번만");
        assert_eq!(go(&["KR2033022D33"]).unwrap()[0].code, "KR2033022D33", "목록에 없는 코드도 물어본다");
        assert_eq!(go(&[]).unwrap().len(), 1, "10년물 하나");
        let many = go(&["국고"]).unwrap_err().to_string();
        assert!(many.contains("2개") && many.contains("KR103502GG96"), "{many}");
        assert!(go(&["없는채권"]).is_err());
        // 지표물은 만기마다 하나. 이미 적은 종목은 되풀이하지 않는다
        let two = bond("KR103502GG96", "국고03000-2812(26-6)");
        let two = Bond { issued: "20261210".into(), matures: "20281210".into(), ..two };
        let list = [all[0].clone(), two.clone()];
        let idx = |w: &[&str]| choose(&list, &w.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "20261229").unwrap();
        assert_eq!(idx(&["IDX"]), [two.clone(), all[0].clone()]);
        assert_eq!(idx(&["26-5", "지표물"]), [all[0].clone(), two]);
        assert!(choose(&[], &["IDX".into()], "20261229").is_err());
    }
}
