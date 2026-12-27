//! 두 주문 CLI의 공통 규칙(`tests/support/order_rules.rs`)을 `toss-order`에 적용한다

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Result};
use reqwest::Method;
use serde_json::json;
use tossinvest_analytics::sigma::SigmaTp;
use tossinvest_brokers::auth::{TokenCache, TokenStore};
use tossinvest_core::order_safety::{Action, Intent, Journal};

use crate::{
    api::Api,
    cli::tests::args,
    cond::{build_oto, build_take_profit, cancel_cond_with, place_oto_with, send_cond, take_profit_with},
    mock_http::{MockServer, Reply},
    order::{build_order, cancel_with, place_with, send_cancel},
    order_rules::{check_all, check_commands, check_source, Ask, Cli, Command, TempDir, COMMAND_TIMEOUT, TIMEOUT},
    sigma::sdma_with,
};

struct Toss;

const STOCKS: &str = "GET /api/v1/stocks";
const PRICES: &str = "GET /api/v1/prices";
const CASH: &str = "GET /api/v1/buying-power";
const HOLDINGS: &str = "GET /api/v1/holdings";
const ACCOUNTS: &str = "GET /api/v1/accounts";
const ORDER: &str = "GET /api/v1/orders/o-1";
const COND: &str = "GET /api/v1/conditional-orders/c-1";

const fn command(name: &'static str, entry: &'static str, actions: &'static [Action]) -> Command {
    Command { name, entry, symbol: "005930", actions, essential: &[ACCOUNTS], optional: &[] }
}

impl Cli for Toss {
    const BUY: &'static str = "POST /api/v1/orders";
    // 조건주문도 같은 규칙인지 함께 보려고 매도는 익절 조건주문으로 보낸다
    const SELL: &'static str = "POST /api/v1/conditional-orders";
    const CANCEL: &'static str = "POST /api/v1/orders/o-1/cancel";
    const TOKEN: &'static str = "POST /oauth2/token";
    const FIRST_TOKEN_FROM_SERVER: bool = false;
    const ACCOUNT: Option<i64> = Some(7);
    const SOURCE: &'static str = "toss-order";
    const ORDER_KEYS: &'static [&'static str] =
        &[Self::BUY, Self::SELL, Self::CANCEL, "DELETE /api/v1/conditional-orders/c-1"];
    const COMMANDS: &'static [Command] = &[
        Command {
            optional: &[STOCKS, PRICES, CASH, HOLDINGS],
            ..command("buy 005930 3 -p 70000", "place", &[Action::Buy])
        },
        Command {
            symbol: "AAPL",
            essential: &[ACCOUNTS, CASH],
            optional: &[PRICES],
            ..command("buy AAPL --amount all", "place", &[Action::Buy])
        },
        Command { optional: &[PRICES, HOLDINGS], ..command("sell 005930 1", "place", &[Action::Sell]) },
        Command {
            essential: &[ACCOUNTS, HOLDINGS],
            optional: &[PRICES],
            ..command("sell 005930 --amount all", "place", &[Action::Sell])
        },
        Command {
            optional: &[PRICES, CASH],
            ..command("oto 005930 3 -p 70000 --take-profit 3%", "place_oto", &[Action::Buy])
        },
        Command {
            essential: &[ACCOUNTS, HOLDINGS],
            ..command("take-profit 005930 3%", "take_profit", &[Action::Sell])
        },
        Command {
            essential: &[ACCOUNTS, PRICES, HOLDINGS],
            optional: &[CASH],
            ..command("sdma 005930 3", "sdma", &[Action::Buy, Action::Sell])
        },
        Command {
            essential: &[ACCOUNTS, PRICES, HOLDINGS, CASH],
            ..command("sdma 005930", "sdma", &[Action::Buy, Action::Sell])
        },
        Command { essential: &[ACCOUNTS, ORDER], ..command("cancel o-1", "cancel", &[Action::Cancel]) },
        Command { essential: &[ACCOUNTS, COND], ..command("cancel-cond c-1", "cancel_cond", &[Action::Cancel]) },
    ];

    fn accepted() -> (Reply, &'static str) {
        (Reply::result(json!({"orderId": "o-1"})), "o-1")
    }

    fn rejected() -> Reply {
        Reply::error(422, "insufficient-buying-power")
    }

    fn auth_failed() -> Reply {
        Reply::error(401, "auth-expired")
    }

    fn token() -> Reply {
        Reply::json(200, json!({"access_token": "new", "expires_in": 3600}))
    }

    fn rate_limited() -> Reply {
        Reply::error(429, "rate-limit-exceeded")
    }

    fn lookups(s: &MockServer) {
        let item =
            |c: &str| json!({"symbol": c, "quantity": "5", "averagePurchasePrice": "70000", "lastPrice": "70000"});
        s.on(ACCOUNTS, [Reply::result(json!([{"accountSeq": 7}]))])
            .on(STOCKS, [Reply::result(json!([{"name": "삼성전자"}]))])
            .on(PRICES, [Reply::result(json!([{"lastPrice": "70000"}]))])
            .on(CASH, [Reply::result(json!({"cashBuyingPower": "1000000"}))])
            .on(HOLDINGS, [Reply::result(json!({"items": [item("005930"), item("AAPL")]}))])
            .on(ORDER, [Reply::result(json!({"orderId": "o-1", "symbol": "005930", "status": "PENDING"}))])
            .on(COND, [Reply::result(json!({"conditionalOrderId": "c-1", "symbol": "005930", "status": "WATCHING"}))]);
    }

    fn own_unclear() -> Vec<(&'static str, Reply)> {
        vec![
            ("500 internal-error", Reply::error(500, "internal-error")),
            ("409 처리 중", Reply::error(409, "request-in-progress")),
        ]
    }

    async fn send(base: &str, j: &Journal, action: Action, symbol: &str, qty: u64) -> Result<String> {
        let dir = TempDir::new();
        let mut api = api(base, j, &dir, TIMEOUT);
        match action {
            Action::Cancel => send_cancel(&mut api, 7, &json!({"symbol": symbol}), "o-1").await,
            Action::Sell => {
                let b = build_take_profit(symbol, &qty.to_string(), 100.0, 3.0, false, "2027-01-09", "cid");
                send_cond(&mut api, 7, action, &b, "테스트".into()).await
            }
            Action::Buy => {
                let body = json!({"clientOrderId": "cid", "symbol": symbol, "quantity": qty.to_string()});
                let intent =
                    Intent { action, symbol: symbol.into(), account: Some(7), summary: "테스트".into(), body };
                api.order(Method::POST, "/api/v1/orders", &intent).await
            }
        }
    }

    async fn run(base: &str, j: &Journal, name: &str, dry_run: bool, ask: Ask<'_>) -> Result<()> {
        let dir = TempDir::new();
        let mut api = api(base, j, &dir, COMMAND_TIMEOUT);
        let (cmd, rest) = name.split_once(' ').unwrap();
        let mut a = args(rest);
        a.dry_run = dry_run;
        match cmd {
            "buy" | "sell" => {
                let side = cmd.to_uppercase();
                let (body, summary) = build_order(&side, &a, "cid")?;
                place_with(&mut api, &side, &a, body, summary, ask).await
            }
            "oto" => {
                let (body, summary) = build_oto(&a, "cid", "2027-01-09", None)?;
                place_oto_with(&mut api, &a, body, summary, ask).await
            }
            "take-profit" => take_profit_with(&mut api, &a, ask).await,
            "sdma" => {
                let s = SigmaTp { k: 1.0, std: 2.0, n: 250, from: String::new(), to: String::new(), fee: 0.23 };
                let ms = Duration::from_millis;
                sdma_with(&mut api, &a, Some(s), ms(50), ms(5), ask).await
            }
            "cancel" => cancel_with(&mut api, &a, ask).await,
            "cancel-cond" => cancel_cond_with(&mut api, &a, ask).await,
            _ => bail!("모르는 명령: {name}"),
        }
    }
}

/// 토큰은 파일 저장소에 미리 넣어 두고, 새로 발급할 때는 모의 서버로 간다
fn api(base: &str, j: &Journal, dir: &TempDir, timeout: Duration) -> Api {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let store = TokenStore::new(&dir.0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    store.write("id", "tok", 3600, now).unwrap();
    let auth = TokenCache::with_store("id".into(), "secret".into(), Some(store))
        .with_token_url(format!("{base}/oauth2/token"));
    Api::with_base(base, auth, j.clone(), timeout).unwrap()
}

#[tokio::test]
async fn follows_the_shared_order_rules() {
    check_all::<Toss>().await;
}

#[tokio::test]
async fn commands_follow_the_shared_order_rules() {
    check_commands::<Toss>().await;
}

#[test]
fn source_follows_the_shared_order_rules() {
    check_source::<Toss>();
}
