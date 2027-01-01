//! 토스·키움 계좌를 합친 잔고 (`mon account`와 `risk`가 함께 씀)

use anyhow::{anyhow, Result};
use tossinvest_brokers::account::{self, Balance};
use tossinvest_brokers::auth::TokenCache;
use tossinvest_brokers::kiwoom::{is_wrong_server, Config, TokenManager};
use tossinvest_brokers::kiwoom_account;
use tossinvest_brokers::kiwoom_fraction;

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

/// 어느 계좌를 볼지
#[derive(Clone, Copy, Debug)]
pub struct Which {
    pub toss: bool,
    pub kiwoom: bool,
    /// 토스 계좌 하나만
    pub account: Option<i64>,
}

pub struct Loaded {
    pub balance: Balance,
    /// 합친 계좌 수
    pub toss: usize,
    pub kiwoom: usize,
    /// 화면에 알릴 것
    pub notes: Vec<String>,
}

/// 잔고를 받아 합친다. 둘 다 볼 때 키움이 실패하면 알리고 토스만 쓴다. `cash`가 아니면 현금을 못 받은 것은 알리지 않는다
pub async fn load(http: &reqwest::Client, auth: &mut TokenCache, o: Which, cash: bool) -> Result<Loaded> {
    let mut notes = Vec::new();
    let toss = async {
        if o.toss {
            account::fetch_balance(http, auth, o.account).await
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
    let mut balance = toss.join(kiwoom);
    let missing: Vec<String> =
        std::mem::take(&mut balance.missing).into_iter().filter(|m| cash || !m.ends_with("현금")).collect();
    if !missing.is_empty() {
        notes.push(format!("조회하지 못해 계산에 넣지 못한 것: {}", missing.join(", ")));
    }
    Ok(Loaded { balance, toss: toss_accounts, kiwoom: kiwoom_accounts, notes })
}
