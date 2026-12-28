//! `toss-ticker mon account` 실행: 보유 종목·현금과 일봉·환율을 받아 계좌 전체를 시뮬레이션. 옵션과 그리기는
//! `tossinvest-tui`의 `montecarlo::account`

use std::io::IsTerminal;

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::montecarlo::account::{simulate, History, Holding, Params};
use tossinvest_brokers::account::{fetch_balance, Position};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::candles::fetch_daily_many;
use tossinvest_brokers::public::fx;
use tossinvest_brokers::public::quotes::{parse_fx, FX_PATH, FX_QUERY};
use tossinvest_brokers::toss::api_get;
use tossinvest_core::symbol::fmt_price;
use tossinvest_tui::montecarlo::account::{render, Info, Opts};
use tossinvest_tui::montecarlo::View;

use crate::chart::term_size;

const FETCH_CONCURRENCY: usize = 8;
/// 일봉이 이보다 적은 종목은 빼고 계산한다. 넣으면 모든 종목의 과거 기간이 함께 짧아진다
const MIN_CANDLES: usize = 62;

pub async fn run(o: Opts, mut auth: TokenCache) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let (width, rows) = term_size();
    let mut notes = Vec::new();

    let balance = fetch_balance(&http, &mut auth, o.account).await?;
    if balance.positions.is_empty() {
        bail!("보유 종목이 없어 시뮬레이션할 것이 없습니다");
    }
    let mut cash = |amount: Option<f64>, name: &str| match amount {
        _ if !o.cash => 0.0,
        Some(x) => x.max(0.0),
        None => {
            notes.push(format!("{name} 현금을 조회하지 못해 빼고 계산했습니다."));
            0.0
        }
    };
    let (krw_cash, usd_cash) = (cash(balance.krw, "원화"), cash(balance.usd, "달러"));

    // 서로 쉬는 날이 달라 겹치는 날은 적어지므로 넉넉히 받는다
    let want = o.days + o.days / 10 + 12;
    let symbols: Vec<String> = balance.positions.iter().map(|p| p.symbol.clone()).collect();
    let has_usd = usd_cash > 0.0 || balance.positions.iter().any(|p| p.usd);
    let mut auth_fx = auth.fork();
    let (daily, rate, history) = tokio::join!(
        fetch_daily_many(&http, &mut auth, &symbols, want, FETCH_CONCURRENCY),
        async {
            if !has_usd {
                return None;
            }
            api_get(&http, &mut auth_fx, FX_PATH, FX_QUERY).await.ok().and_then(|v| parse_fx(&v)).map(|f| f.mid)
        },
        async {
            if !has_usd {
                return None;
            }
            fx::fetch_daily(&http, want).await.ok()
        },
    );
    if has_usd && history.is_none() {
        notes.push("과거 환율을 받지 못해 환율은 그대로라고 보고 계산했습니다.".to_string());
    }
    let rate = rate.or_else(|| history.as_ref()?.last().map(|c| c.c));
    let to_krw = match rate {
        Some(r) => r,
        None if has_usd => {
            bail!("원/달러 환율을 받지 못해 달러 자산을 원화로 바꿀 수 없습니다. 잠시 뒤 다시 실행해 주세요")
        }
        None => 1.0,
    };

    let mut names = Vec::new();
    let mut holdings: Vec<Holding> = Vec::new();
    for (p, (_, result)) in balance.positions.into_iter().zip(daily) {
        let Position { symbol, name, usd, value } = p;
        let value = if usd { value * to_krw } else { value };
        let why = match result {
            Ok(candles) if candles.len() >= MIN_CANDLES => {
                names.push(name);
                holdings.push(Holding { value, usd, candles });
                continue;
            }
            Ok(cs) => format!("일봉이 {}개뿐이라", cs.len()),
            Err(e) => format!("일봉 조회 실패({e})로"),
        };
        notes.push(format!("{name} {symbol} ({}원)은 {why} 빼고 계산했습니다.", fmt_price(value, true)));
    }
    if holdings.is_empty() {
        bail!("계산할 수 있는 보유 종목이 없습니다\n{}", notes.join("\n"));
    }

    let h = History::new(&holdings, krw_cash, usd_cash * to_krw, history.as_deref(), o.days)
        .ok_or_else(|| anyhow!("보유 종목이 함께 거래한 날이 너무 적어 시뮬레이션할 수 없습니다"))?;
    if h.samples() < o.days {
        let shortest = holdings.iter().zip(&names).min_by_key(|(h, _)| h.candles.len()).map(|(_, n)| n.as_str());
        notes.push(format!(
            "과거 기간이 {}거래일로 짧습니다. 일봉이 가장 짧은 종목은 {}입니다.",
            h.samples(),
            shortest.unwrap_or("-")
        ));
    }
    let p = Params { days: o.hold, paths: o.paths, drift: o.drift, levels: o.levels(), seed: o.seed };
    let sim = simulate(&h, &p).ok_or_else(|| anyhow!("계좌 금액이 0원이라 시뮬레이션할 수 없습니다"))?;
    let info = Info {
        accounts: balance.accounts,
        names,
        krw_cash,
        usd_cash: usd_cash * to_krw,
        rate: rate.filter(|_| has_usd),
        notes,
    };
    let view = View { width, height: rows.saturating_sub(34).clamp(8, 14), krw: true, color, fee: 0.0 };
    print!("{}", render(&h, &sim, &info, &o, &view));
    Ok(())
}
