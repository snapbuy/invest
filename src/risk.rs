//! `toss-ticker risk` 실행: 토스·키움의 보유 종목·현금과 업종·일봉을 받아 계좌의 쏠림을 출력. 주문은 하지 않는다
//!
//! 계산은 `tossinvest-analytics`의 `concentration`·`cluster`, 옵션과 표는 `tossinvest-tui`의 `risk`에 있다.

use std::io::IsTerminal;

use anyhow::{bail, Result};
use tossinvest_analytics::cluster;
use tossinvest_analytics::montecarlo::account::{History, Holding as Candles};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::candles::fetch_daily_many;
use tossinvest_brokers::public::quotes::{parse_fx, FX_PATH, FX_QUERY};
use tossinvest_brokers::public::{fx, sector};
use tossinvest_brokers::toss::api_get;
use tossinvest_core::finance::Sector;
use tossinvest_tui::risk::{render, Group, Holding, Moves, Opts, Report};

use crate::my_account::{self, Loaded, Which};

const FETCH_CONCURRENCY: usize = 8;
/// 일봉이 이보다 적은 종목은 상관계수에서 뺀다. 넣으면 모든 종목의 과거 기간이 함께 짧아진다
const MIN_CANDLES: usize = 62;

pub async fn run(o: Opts, mut auth: TokenCache) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let which = Which { toss: o.toss, kiwoom: o.kiwoom, account: o.account };
    let Loaded { balance, toss, kiwoom, mut notes } = my_account::load(&http, &mut auth, which, o.cash).await?;
    if balance.positions.is_empty() {
        let why: String = notes.iter().map(|n| format!("\n{n}")).collect();
        bail!("보유 종목이 없어 점검할 것이 없습니다{why}");
    }
    let (krw_cash, usd_cash) = if o.cash { (balance.krw, balance.usd) } else { (0.0, 0.0) };
    let has_usd = usd_cash != 0.0 || balance.positions.iter().any(|p| p.usd);
    let symbols: Vec<String> = balance.positions.iter().map(|p| p.symbol.clone()).collect();

    // 서로 쉬는 날이 달라 겹치는 날은 적어지므로 넉넉히 받는다
    let want = o.days + o.days / 10 + 12;
    let mut auth_fx = auth.fork();
    let (daily, rate, mut sectors) = tokio::join!(
        fetch_daily_many(&http, &mut auth, &symbols, want, FETCH_CONCURRENCY),
        async {
            if !has_usd {
                return None;
            }
            match api_get(&http, &mut auth_fx, FX_PATH, FX_QUERY).await.ok().and_then(|v| parse_fx(&v)) {
                Some(f) => Some(f.mid),
                None => fx::fetch_daily(&http, 5).await.ok()?.last().map(|c| c.c),
            }
        },
        sector::fetch(&http, &symbols),
    );
    let to_krw = match rate {
        Some(r) => r,
        None if has_usd => {
            bail!("원/달러 환율을 받지 못해 달러 자산을 원화로 바꿀 수 없습니다. 잠시 뒤 다시 실행해 주세요")
        }
        None => 1.0,
    };

    let mut failed = Vec::new();
    let holdings: Vec<Holding> = balance
        .positions
        .into_iter()
        .map(|p| {
            let sector = match sectors.remove(&p.symbol) {
                Some(Ok(s)) => s,
                _ => {
                    failed.push(p.name.clone());
                    Sector::Unknown
                }
            };
            Holding { value: if p.usd { p.value * to_krw } else { p.value }, name: p.name, usd: p.usd, sector }
        })
        .collect();
    if !failed.is_empty() {
        notes.push(format!("업종을 조회하지 못한 종목: {}", failed.join(", ")));
    }
    let total = holdings.iter().map(|h| h.value).sum::<f64>() + krw_cash + usd_cash * to_krw;
    if total <= 0.0 {
        bail!("계좌 금액이 0원 이하라 비중을 계산할 수 없습니다");
    }

    let moves = moves(&holdings, daily, o.days, &mut notes);
    let report = Report {
        toss,
        kiwoom,
        holdings,
        krw_cash,
        usd_cash: usd_cash * to_krw,
        rate: rate.filter(|_| has_usd),
        moves,
        notes,
    };
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    print!("{}", render(&report, &o, color));
    Ok(())
}

type Daily = Vec<(String, Result<Vec<tossinvest_core::candle::Candle>>)>;

/// 함께 움직이는 묶음. 일봉이 모자란 종목은 빼고 `notes`에 적는다
fn moves(holdings: &[Holding], daily: Daily, days: usize, notes: &mut Vec<String>) -> Option<Moves> {
    if holdings.len() < 2 {
        return None;
    }
    let (mut index, mut list) = (Vec::new(), Vec::new());
    let mut short = Vec::new();
    for (i, (h, (_, result))) in holdings.iter().zip(daily).enumerate() {
        match result {
            Ok(candles) if candles.len() >= MIN_CANDLES => {
                index.push(i);
                list.push(Candles { value: h.value, usd: h.usd, candles });
            }
            Ok(cs) => short.push(format!("{}(일봉 {}개)", h.name, cs.len())),
            Err(_) => short.push(format!("{}(일봉 조회 실패)", h.name)),
        }
    }
    if !short.is_empty() {
        notes.push(format!("함께 움직이는지 계산하지 못한 종목: {}", short.join(", ")));
    }
    if list.len() < 2 {
        return None;
    }
    // 환율을 넣으면 달러 종목끼리 더 닮아 보이므로 현지 통화의 등락만 본다
    let Some(h) = History::new(&list, 0.0, 0.0, None, days) else {
        notes.push("보유 종목이 함께 거래한 날이 너무 적어 함께 움직이는지 계산하지 못했습니다.".into());
        return None;
    };
    if h.samples() < days {
        let least = list.iter().zip(&index).min_by_key(|(c, _)| c.candles.len()).map(|(_, &i)| &holdings[i].name);
        notes.push(format!(
            "상관계수를 {}거래일로 계산했습니다. 일봉이 가장 짧은 종목은 {}입니다.",
            h.samples(),
            least.map_or("-", |n| n)
        ));
    }
    let corr = h.correlation();
    let groups = cluster::groups(&corr)
        .into_iter()
        .filter(|g| g.len() > 1)
        .map(|g| Group { corr: cluster::mean_corr(&g, &corr), members: g.into_iter().map(|k| index[k]).collect() })
        .collect();
    Some(Moves { groups, samples: h.samples(), from: h.from, to: h.to })
}
