//! 주문 CLI의 공통 규칙(`tests/support/order_rules.rs`)을 `hantu-order`에 적용한다

use std::time::Duration;

use anyhow::{bail, Result};
use serde_json::{json, Value};
use tossinvest_brokers::kis::{account::Account, Kis};
use tossinvest_core::order_safety::{Action, Journal};

use crate::{
    mock_http::{MockServer, Reply},
    order::{cancel_call, cancel_with, order_call, order_with, parse, parse_cancel, send, Side},
    order_rules::{check_all, check_commands, check_source, Ask, Cli, Command, COMMAND_TIMEOUT, TIMEOUT},
    Broker,
};

struct Hantu;

const QUOTE: &str = "FHKST01010100";
const NAME: &str = "CTPF1002R";
const CASH: &str = "TTTC8908R";
const BALANCE: &str = "TTTC8434R";
const OPEN: &str = "TTTC0084R";

const fn command(
    name: &'static str,
    actions: &'static [Action],
    essential: &'static [&'static str],
    optional: &'static [&'static str],
) -> Command {
    Command { name, entry: "order", symbol: "005930", actions, essential, optional }
}

impl Cli for Hantu {
    const BUY: &'static str = "TTTC0012U";
    const SELL: &'static str = "TTTC0011U";
    const CANCEL: &'static str = "TTTC0013U";
    const TOKEN: &'static str = "POST /oauth2/tokenP";
    const FIRST_TOKEN_FROM_SERVER: bool = true;
    const ACCOUNT: Option<i64> = Some(1_234_567_890);
    const SOURCE: &'static str = "hantu-order";
    const ORDER_KEYS: &'static [&'static str] = &[Self::BUY, Self::SELL, Self::CANCEL];
    const COMMANDS: &'static [Command] = &[
        command("buy 005930 3 -p 70000", &[Action::Buy], &[QUOTE], &[NAME, CASH]),
        command("sell 005930 1", &[Action::Sell], &[QUOTE], &[NAME, BALANCE]),
        command("sell 005930 all", &[Action::Sell], &[QUOTE, BALANCE], &[NAME]),
        Command { entry: "cancel", ..command("cancel 138", &[Action::Cancel], &[OPEN], &[]) },
    ];

    fn prepare(s: &MockServer) {
        s.on(Self::TOKEN, [Self::token()]);
    }

    fn accepted() -> (Reply, &'static str) {
        (ok(json!({"output": {"KRX_FWDG_ORD_ORGNO": "06010", "ODNO": "0000138", "ORD_TMD": "100000"}})), "0000138")
    }

    fn rejected() -> Reply {
        error(200, "APBK0952", "주문가능금액을 초과 했습니다")
    }

    fn auth_failed() -> Reply {
        error(500, "EGW00123", "기간이 만료된 token 입니다.")
    }

    fn token() -> Reply {
        Reply::json(200, json!({"access_token": "tok", "expires_in": 86400}))
    }

    fn rate_limited() -> Reply {
        error(500, "EGW00201", "초당 거래건수를 초과하였습니다.")
    }

    fn lookups(s: &MockServer) {
        s.on(QUOTE, [ok(json!({"output": {"stck_prpr": "70000"}}))])
            .on(NAME, [ok(json!({"output": {"prdt_abrv_name": "삼성전자"}}))])
            .on(CASH, [ok(json!({"output": {"nrcvb_buy_amt": "1000000"}}))])
            .on(BALANCE, [ok(json!({"output1": [{"pdno": "005930", "ord_psbl_qty": "5", "loan_amt": "0"}]}))])
            .on(OPEN, [ok(json!({"output": [{"odno": "0000138", "pdno": "005930", "psbl_qty": "2"}]}))]);
    }

    fn own_unclear() -> Vec<(&'static str, Reply)> {
        vec![
            ("서버 오류 코드가 있는 500", error(500, "EGW00002", "서버 에러가 발생했습니다.")),
            ("200으로 온 서버 오류", error(200, "EGW00002", "서버 에러가 발생했습니다.")),
            ("rt_cd가 있는 500", error(500, "APBK0000", "x")),
        ]
    }

    async fn send(base: &str, j: &Journal, action: Action, symbol: &str, qty: u64) -> Result<String> {
        let mut b = broker(base, TIMEOUT);
        let order = |side| order_call(&parse(side, &words(&format!("{symbol} 1"))).unwrap(), &b.account, qty);
        let call = match action {
            Action::Cancel => cancel_call(&json!({"odno": "0000138", "pdno": symbol}), &b.account),
            Action::Buy => order(Side::Buy),
            Action::Sell => order(Side::Sell),
        };
        send(&mut b, j, action, symbol, "테스트".into(), &call).await
    }

    async fn run(base: &str, j: &Journal, name: &str, dry_run: bool, ask: Ask<'_>) -> Result<()> {
        let mut b = broker(base, COMMAND_TIMEOUT);
        let mut args = words(name);
        let cmd = args.remove(0);
        if dry_run {
            args.push("--dry-run".into());
        }
        match cmd.as_str() {
            "buy" => order_with(&mut b, j, &parse(Side::Buy, &args)?, ask).await,
            "sell" => order_with(&mut b, j, &parse(Side::Sell, &args)?, ask).await,
            "cancel" => cancel_with(&mut b, j, &parse_cancel(&args)?, ask).await,
            _ => bail!("모르는 명령: {name}"),
        }
    }
}

pub fn ok(mut v: Value) -> Reply {
    v["rt_cd"] = json!("0");
    Reply::json(200, v)
}

fn error(status: u16, code: &str, msg: &str) -> Reply {
    Reply::json(status, json!({"rt_cd": "1", "msg_cd": code, "msg1": msg}))
}

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

pub fn broker(base: &str, timeout: Duration) -> Broker {
    let kis = Kis::with_base(("app-key".into(), "app-secret".into()), base, timeout);
    Broker { kis, account: Account::parse("1234567890").unwrap() }
}

#[tokio::test]
async fn follows_the_shared_order_rules() {
    check_all::<Hantu>().await;
}

#[tokio::test]
async fn commands_follow_the_shared_order_rules() {
    check_commands::<Hantu>().await;
}

#[test]
fn source_follows_the_shared_order_rules() {
    check_source::<Hantu>();
}
