//! 한국투자증권 실계좌 조회·주문 CLI (국내주식, 터미널 전용)
//!
//!   hantu-order status                                  예수금, 보유종목·평가손익, 오늘 실현손익, 미체결 주문
//!   hantu-order balance                                 예수금, 보유종목·평가손익만 짧게
//!   hantu-order buy  <종목> <수량> [-p 가격]             매수 (가격 있으면 지정가, 없으면 시장가)
//!   hantu-order sell <종목> <수량|all> [-p 가격]         매도 (all은 매도가능수량 전부)
//!   hantu-order cancel <주문번호>                        미체결 잔량 전부 취소
//!   hantu-order log [-n N] / resolve <기록번호>          주문 기록 보기 / 증권사 내역과 견줘 보고 불명 주문 풀기
//!
//! 항상 실전 서버만 쓴다. 키는 hantu-ticker와 같고(`KIS_APP_KEY`·`KIS_APP_SECRET`), 계좌번호 `KIS_ACCOUNT`가 더 필요하다.
//! 토큰은 hantu-ticker와 나눠 쓰고 하루 동안 유효하므로 끝날 때 폐기하지 않는다.
//!
//! 안전장치는 toss-order·kiwoom-order와 같다 (docs/order-safety.md): 터미널에서 직접 `y`를 입력해야 보내고,
//! 보내기 전에 기록하고, 한 번만 보내고, 결과를 모르는 주문은 `resolve`로 풀 때까지 같은 종목·방향을 막는다.
//!
//! 코드 구성:
//!   status.rs  status / balance 명령 (status/screen.rs 화면 문자열)
//!   order.rs   buy / sell / cancel 명령 (order/: args 인자, send 요청 본문·전송, screen 확인 화면)
//!   lookup.rs  resolve 전에 보여 줄 주문 내역
//!   조회 TR은 `tossinvest_brokers::kis::account`에 있다

mod lookup;
mod order;
mod status;

#[cfg(test)]
mod http_tests;
#[cfg(test)]
#[path = "../../../tests/support/mock_http.rs"]
mod mock_http;
#[cfg(test)]
#[path = "../../../tests/support/order_rules.rs"]
mod order_rules;
#[cfg(test)]
#[path = "../../../tests/support/responses.rs"]
mod responses;
#[cfg(test)]
mod rule_tests;

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde_json::Value;
use tossinvest_brokers::kis::{account::Account, load_keys, Kis};
use tossinvest_core::http::{client, LONG_TIMEOUT};
use tossinvest_core::order_safety::{confirm, require_terminal, Journal, Record};
use tossinvest_tui::book_box::fmt_num;

const HELP: &str = "\
한국투자증권 실계좌 조회·주문 (국내주식)

사용법:
  hantu-order status                              예수금, 보유종목·평가손익, 오늘 실현손익, 미체결 주문
  hantu-order balance                             예수금, 보유종목·평가손익만 짧게
  hantu-order buy  <종목> <수량> [-p 가격]         매수 (-p 없으면 시장가)
  hantu-order sell <종목> <수량|all> [-p 가격]     매도 (all은 매도가능수량 전부)
  hantu-order cancel <주문번호>                    미체결 잔량 전부 취소 (번호는 status로 확인)
  hantu-order log [-n 개수]                       이 컴퓨터에서 보낸 주문 기록과 결과
  hantu-order resolve <기록번호>                  접수 여부를 모르는 주문을 한국투자증권 주문 내역과 견줘 보고 풀기

  종목              국내 6자리 코드 (005930)
  -p, --price P     지정가 (원)
  --exchange X      거래소: KRX(기본), NXT, SOR(자동 선택)
  --dry-run         조회까지만 하고 보낼 요청을 출력 (전송 안 함)

주문·취소는 터미널에서 y를 직접 입력해야 전송됩니다.
결과를 확인하지 못한 주문이 있으면 resolve로 풀 때까지 같은 종목·방향의 주문을 보내지 않습니다.

환경변수: KIS_APP_KEY, KIS_APP_SECRET (실전투자 키)
         KIS_ACCOUNT (계좌번호 10자리, 예: 12345678-01)
항상 실전 서버만 씁니다.";

/// 로그인한 계좌
pub struct Broker {
    pub kis: Kis,
    pub account: Account,
}

enum Cmd {
    Help,
    Status,
    Balance,
    Order(order::Req),
    Cancel(order::CancelReq),
}

fn parse(args: &[String]) -> Result<Cmd> {
    if args.is_empty() || args.iter().any(|a| matches!(a.as_str(), "-h" | "--help" | "help")) {
        return Ok(Cmd::Help);
    }
    let rest = &args[1..];
    match args[0].as_str() {
        c @ ("status" | "balance") if !rest.is_empty() => bail!("{c}는 인자가 없습니다: {}", rest.join(" ")),
        "status" => Ok(Cmd::Status),
        "balance" => Ok(Cmd::Balance),
        "buy" => Ok(Cmd::Order(order::parse(order::Side::Buy, rest)?)),
        "sell" => Ok(Cmd::Order(order::parse(order::Side::Sell, rest)?)),
        "cancel" => Ok(Cmd::Cancel(order::parse_cancel(rest)?)),
        c => bail!("모르는 명령: {c} (hantu-order --help 참고)"),
    }
}

async fn login() -> Result<Broker> {
    let keys = load_keys()?;
    let account = Account::load()?.context(
        "한국투자증권 계좌번호가 필요합니다. 환경변수 KIS_ACCOUNT에 10자리로 넣으세요 (예: 12345678-01, 설정 방법: docs/auth.md의 한국투자증권 키)",
    )?;
    let mut kis = Kis::new(client(LONG_TIMEOUT)?, keys);
    kis.login().await?;
    Ok(Broker { kis, account })
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let journal = || Journal::from_env("hantu-order", "`hantu-order status`와 한국투자증권 앱의 주문내역(체결 포함)");
    // 주문 기록 보기는 인증도 네트워크도 필요 없고, resolve는 조회에 실패해도 풀 수 있다
    match args.first().map(String::as_str) {
        Some("log") => return journal()?.print_log(&args[1..]),
        Some("resolve") => return resolve(&journal()?, &args[1..]).await,
        _ => {}
    }
    let cmd = parse(&args)?;
    match &cmd {
        Cmd::Help => {
            println!("{HELP}");
            return Ok(());
        }
        // 확인을 받을 수 없으면 조회도 하기 전에 멈춘다
        Cmd::Order(order::Req { dry_run: false, .. }) | Cmd::Cancel(order::CancelReq { dry_run: false, .. }) => {
            require_terminal()?
        }
        _ => {}
    }
    let journal = journal()?;
    let mut b = login().await?;
    match &cmd {
        Cmd::Help => Ok(()),
        Cmd::Status => status::status(&mut b).await,
        Cmd::Balance => status::balance(&mut b).await,
        Cmd::Order(r) => order::order(&mut b, &journal, r).await,
        Cmd::Cancel(r) => order::cancel(&mut b, &journal, r).await,
    }
}

async fn resolve(journal: &Journal, args: &[String]) -> Result<()> {
    require_terminal()?;
    let lookup = async |r: Record| {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
        lookup::lookup(&mut login().await?, &r, now).await
    };
    journal.resolve(args, lookup, confirm).await
}

/// 응답의 글자 필드 (없으면 빈칸)
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("").trim()
}

/// 원화 금액. 모르면 "-"
fn won(v: Option<f64>) -> String {
    let Some(v) = v else { return "-".into() };
    format!("{}₩{}", if v <= -0.5 { "-" } else { "" }, fmt_num(v.abs(), 0))
}
