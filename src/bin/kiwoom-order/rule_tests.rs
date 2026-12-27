//! 두 주문 CLI의 공통 규칙(`tests/support/order_rules.rs`)을 `kiwoom-order`에 적용한다

use std::time::Duration;

use anyhow::{bail, Result};
use serde_json::{json, Value};
use tossinvest_brokers::kiwoom::{Config, TokenManager};
use tossinvest_core::order_safety::{Action, Journal};

use crate::{
    mock_http::{MockServer, Reply},
    order::{cancel_with, kr_cancel_call, order_call, order_with, parse, parse_cancel, send, Side},
    order_rules::{check_all, check_commands, check_source, Ask, Cli, Command, COMMAND_TIMEOUT, TIMEOUT},
    sdma::{self, Wait},
};

struct Kiwoom;

const KR_QUOTE: &str = "ka10001";
const US_QUOTE: &str = "usa20101";
const KR_DAILY: &str = "ka10081";
const KR_CASH: &str = "kt00001";
const US_CASH: &str = "ust21110";
const KR_LIMIT: &str = "kt00011";
const KR_HOLDINGS: &str = "kt00018";
const US_HOLDINGS: &str = "ust21070";
const KR_OPEN: &str = "ka10075";
const US_OPEN: &str = "ust21050";

const fn command(name: &'static str, entry: &'static str, actions: &'static [Action]) -> Command {
    Command { name, entry, symbol: "005930", actions, essential: &[KR_QUOTE], optional: &[] }
}

const fn us(name: &'static str, entry: &'static str, actions: &'static [Action]) -> Command {
    Command { name, entry, symbol: "NVDA", actions, essential: &[US_QUOTE], optional: &[] }
}

const SDMA: &[Action] = &[Action::Buy, Action::Sell];

impl Cli for Kiwoom {
    const BUY: &'static str = "kt10000";
    const SELL: &'static str = "kt10001";
    const CANCEL: &'static str = "kt10003";
    const TOKEN: &'static str = "POST /oauth2/token";
    const FIRST_TOKEN_FROM_SERVER: bool = true;
    const ACCOUNT: Option<i64> = None;
    const SOURCE: &'static str = "kiwoom-order";
    const ORDER_KEYS: &'static [&'static str] =
        &[Self::BUY, Self::SELL, Self::CANCEL, "ust20000", "ust20001", "ust20003"];
    const COMMANDS: &'static [Command] = &[
        Command { optional: &[KR_CASH], ..command("buy 005930 3 -p 70000", "order", &[Action::Buy]) },
        Command { optional: &[KR_HOLDINGS], ..command("sell 005930 1", "order", &[Action::Sell]) },
        Command { essential: &[KR_QUOTE, KR_HOLDINGS], ..command("sell 005930 all", "order", &[Action::Sell]) },
        Command { optional: &[US_CASH], ..us("buy ND:NVDA 1", "order", &[Action::Buy]) },
        Command { essential: &[US_QUOTE, US_HOLDINGS], ..us("sell NVDA all", "order", &[Action::Sell]) },
        Command {
            essential: &[KR_QUOTE, KR_DAILY, KR_HOLDINGS],
            optional: &[KR_LIMIT],
            ..command("sdma 005930 3", "sdma", SDMA)
        },
        Command { essential: &[KR_QUOTE, KR_DAILY, KR_HOLDINGS, KR_LIMIT], ..command("sdma 005930", "sdma", SDMA) },
        Command { essential: &[KR_OPEN], ..command("cancel 138 005930", "cancel", &[Action::Cancel]) },
        Command { essential: &[US_OPEN, US_QUOTE], ..us("cancel 281 NVDA", "cancel", &[Action::Cancel]) },
    ];

    fn prepare(s: &MockServer) {
        s.on(Self::TOKEN, [Self::token()]);
    }

    fn accepted() -> (Reply, &'static str) {
        (ok(json!({"ord_no": "0000138"})), "0000138")
    }

    fn rejected() -> Reply {
        Reply::json(200, json!({"return_code": 20, "return_msg": "증거금 부족"}))
    }

    fn auth_failed() -> Reply {
        Reply::json(200, json!({"return_code": 3, "return_msg": "인증에 실패했습니다[8005:Token이 유효하지 않습니다]"}))
    }

    fn token() -> Reply {
        ok(json!({"token": "tok", "expires_dt": "20991231235959"}))
    }

    fn rate_limited() -> Reply {
        Reply::json(200, json!({"return_code": 5, "return_msg": "[1700:허용된 요청 개수를 초과하였습니다]"}))
    }

    fn lookups(s: &MockServer) {
        // ±2%를 번갈아 움직인 일봉 300개 (최신이 먼저)
        let bars: Vec<Value> = (0..300)
            .rev()
            .map(|i| {
                let ymd = tossinvest_core::date::ymd((20_000 + i) * 86_400).replace('-', "");
                json!({"dt": ymd, "cur_prc": if i % 2 == 0 { "70000" } else { "71400" }})
            })
            .collect();
        s.on(KR_QUOTE, [ok(json!({"stk_nm": "삼성전자", "cur_prc": "-70000", "upl_pric": "+91000"}))])
            .on(US_QUOTE, [ok(json!({"stk_nm": "NVIDIA", "cur_prc": "200.00"}))])
            .on(KR_DAILY, [ok(json!({"stk_dt_pole_chart_qry": bars}))])
            .on(KR_CASH, [ok(json!({"ord_alow_amt": "000001000000"}))])
            .on(US_CASH, [ok(json!({"result_list": [{"crnc_code": "USD", "fc_ord_alowa": "1000.00"}]}))])
            .on(KR_LIMIT, [ok(json!({"min_ord_alow_amt": "000001000000", "min_ord_alowq": "000000000014"}))])
            .on(
                KR_HOLDINGS,
                [ok(json!({"acnt_evlt_remn_indv_tot": [{"stk_cd": "A005930", "crd_tp": "00",
                    "trde_able_qty": "000000000000005", "pur_pric": "000000000070000"}]}))],
            )
            .on(
                US_HOLDINGS,
                [ok(json!({"result_list": [{"stk_cd": "NVDA", "sell_alowq": "000000000005",
                    "frgn_stk_book_uv": "200.0000"}]}))],
            )
            .on(
                KR_OPEN,
                [ok(json!({"oso": [{"ord_no": "0000138", "stk_cd": "005930", "oso_qty": "2", "stex_tp": "1"}]}))],
            )
            .on(US_OPEN, [ok(json!({"result_list": [{"ord_no": "000000281", "stk_cd": "NVDA", "ord_remnq": "2"}]}))]);
    }

    fn own_unclear() -> Vec<(&'static str, Reply)> {
        vec![
            ("return_code가 있는 500", Reply::json(500, json!({"return_code": 1, "return_msg": "x"}))),
            ("1999", Reply::json(200, json!({"return_code": 1, "return_msg": "[1999:예기치 못한 에러]"}))),
        ]
    }

    async fn send(base: &str, j: &Journal, action: Action, symbol: &str, qty: u64) -> Result<String> {
        let order = |side| order_call(&parse(side, &words(&format!("{symbol} 1"))).unwrap(), None, qty);
        let call = match action {
            Action::Cancel => kr_cancel_call(&json!({"ord_no": "0000138", "stk_cd": symbol, "stex_tp": "1"})),
            Action::Buy => order(Side::Buy),
            Action::Sell => order(Side::Sell),
        };
        send(&tokens(base, TIMEOUT), j, action, symbol, "테스트".into(), &call).await
    }

    async fn run(base: &str, j: &Journal, name: &str, dry_run: bool, ask: Ask<'_>) -> Result<()> {
        let t = tokens(base, COMMAND_TIMEOUT);
        let mut args = words(name);
        let cmd = args.remove(0);
        if dry_run {
            args.push("--dry-run".into());
        }
        match cmd.as_str() {
            "buy" => order_with(&t, j, &parse(Side::Buy, &args)?, ask).await,
            "sell" => order_with(&t, j, &parse(Side::Sell, &args)?, ask).await,
            "sdma" => {
                let ms = Duration::from_millis;
                let wait = Wait { fill: ms(50), balance: ms(50), gap: ms(5) };
                sdma::run(&t, j, &sdma::parse(&args)?, &wait, ask).await
            }
            "cancel" => cancel_with(&t, j, &parse_cancel(&args)?, ask).await,
            _ => bail!("모르는 명령: {name}"),
        }
    }
}

fn ok(mut v: Value) -> Reply {
    v["return_code"] = json!(0);
    Reply::json(200, v)
}

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

fn tokens(base: &str, timeout: Duration) -> TokenManager {
    let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: false, detect_server: false };
    TokenManager::with_base_timeout(cfg, base, timeout)
}

#[tokio::test]
async fn follows_the_shared_order_rules() {
    check_all::<Kiwoom>().await;
}

#[tokio::test]
async fn commands_follow_the_shared_order_rules() {
    check_commands::<Kiwoom>().await;
}

#[test]
fn source_follows_the_shared_order_rules() {
    check_source::<Kiwoom>();
}
