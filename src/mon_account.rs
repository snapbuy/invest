//! `toss-ticker mon account` 실행: 토스·키움의 보유 종목·현금과 일봉·환율을 받아 계좌 전체를 시뮬레이션. 옵션과 그리기는
//! `tossinvest-tui`의 `montecarlo::account`

use std::io::IsTerminal;

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::montecarlo::account::{simulate, History, Holding, Params};
use tossinvest_brokers::account::{self, Balance, Position};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::candles::fetch_daily_many;
use tossinvest_brokers::kiwoom::{is_wrong_server, Config, TokenManager};
use tossinvest_brokers::kiwoom_account;
use tossinvest_brokers::kiwoom_fraction;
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

const KIWOOM_KEYS: [&str; 4] = ["KIWOOM_REAL_APP_KEY", "KIWOOM_REAL_SECRET_KEY", "KIWOOM_APP_KEY", "KIWOOM_APPKEY"];

fn has_kiwoom_key() -> bool {
    KIWOOM_KEYS.iter().any(|k| std::env::var(k).is_ok_and(|v| !v.trim().is_empty()))
}

/// 키움 실계좌 잔고(직접 입력한 소수점 잔고 포함)와 소수점 잔고 안내. 같은 키로 떠 있는 다른 키움 프로그램이 토큰을 같이 쓸 수 있어 다 쓴 토큰을 폐기하지 않는다
async fn kiwoom_balance() -> Result<(Balance, String)> {
    let tokens = TokenManager::start(Config::real_from_env()?).await.map_err(|e| {
        if is_wrong_server(&format!("{e:#}")) {
            anyhow!(
                "모의투자 키로는 실계좌를 볼 수 없습니다. 실전투자 키를 KIWOOM_REAL_APP_KEY·KIWOOM_REAL_SECRET_KEY로 넣어 주세요"
            )
        } else {
            e
        }
    })?;
    let mut b = kiwoom_account::fetch_balance(&tokens).await?;
    let note = match kiwoom_fraction::path().and_then(|p| kiwoom_fraction::load(&p)) {
        Ok(list) => {
            let note = fraction_note(&list);
            let (positions, missing) = kiwoom_fraction::positions(kiwoom_fraction::priced(&tokens, list).await);
            b.positions.extend(positions);
            b.missing.extend(missing);
            note
        }
        Err(e) => format!("키움의 소수점 잔고를 빼고 계산했습니다: {e:#}"),
    };
    Ok((b, note))
}

fn fraction_note(list: &[kiwoom_fraction::Fraction]) -> String {
    match list.iter().map(|f| f.date.as_str()).max() {
        Some(d) => format!("키움의 소수점 잔고는 직접 입력한 {}종목의 수량입니다 (마지막 입력 {d}).", list.len()),
        None => "키움의 소수점 잔고는 API가 주지 않아 빠져 있습니다. `kiwoom-order frac`으로 입력하면 넣습니다.".into(),
    }
}

pub async fn run(o: Opts, mut auth: TokenCache) -> Result<()> {
    let http = tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let (width, rows) = term_size();
    let mut notes = Vec::new();

    let toss = async {
        if o.toss {
            account::fetch_balance(&http, &mut auth, o.account).await
        } else {
            Ok(Balance::default())
        }
    };
    let (toss, kiwoom) = tokio::join!(toss, async {
        if o.kiwoom {
            Some(kiwoom_balance().await)
        } else {
            None
        }
    });
    let toss = toss?;
    let kiwoom = match kiwoom {
        Some(Ok((b, note))) => {
            notes.push(note);
            b
        }
        // 키움만 보려던 것이면 계산할 것이 없다. 키가 아예 없는 사람에게는 매번 알리지 않는다
        Some(Err(e)) if !o.toss => return Err(e),
        Some(Err(e)) if has_kiwoom_key() => {
            notes.push(format!("키움 계좌를 빼고 계산했습니다: {e:#}"));
            Balance::default()
        }
        _ => Balance::default(),
    };
    let (toss_accounts, kiwoom_accounts) = (toss.accounts, kiwoom.accounts);
    let balance = toss.join(kiwoom);
    if balance.positions.is_empty() {
        let why: String = notes.iter().map(|n| format!("\n{n}")).collect();
        bail!("보유 종목이 없어 시뮬레이션할 것이 없습니다{why}");
    }
    let missing: Vec<String> = balance.missing.into_iter().filter(|m| o.cash || !m.ends_with("현금")).collect();
    if !missing.is_empty() {
        notes.push(format!("조회하지 못해 계산에 넣지 못한 것: {}", missing.join(", ")));
    }
    let (krw_cash, usd_cash) = if o.cash { (balance.krw, balance.usd) } else { (0.0, 0.0) };

    // 서로 쉬는 날이 달라 겹치는 날은 적어지므로 넉넉히 받는다
    let want = o.days + o.days / 10 + 12;
    let symbols: Vec<String> = balance.positions.iter().map(|p| p.symbol.clone()).collect();
    let has_usd = usd_cash != 0.0 || balance.positions.iter().any(|p| p.usd);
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
        toss: toss_accounts,
        kiwoom: kiwoom_accounts,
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
