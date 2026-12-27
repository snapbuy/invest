//! 명령 이름과 옵션 → 실행할 명령 하나
//!
//! 순서가 안전장치라서 단계를 나눠 둔다. [`Request::parse`]는 인증·네트워크 없이 입력을 검증하고 주문 본문까지
//! 만든다(입력 오류는 키 없이도 드러난다). `main`이 터미널과 인증 정보를 확인한 뒤에야 [`Request::run`]이 돈다.

use anyhow::{bail, Result};
use serde_json::Value;

use crate::{
    api::{client_order_id, Api},
    cli::{self, expire_date, is_all, today_kst, Args, USAGE},
    cond::{build_oto, cancel_cond, list_cond, place_oto, print_cond_dry_run, resolve_oto, take_profit},
    order::{build_order, cancel, list, place, print_dry_run},
    sd, sdma, sigma,
    status::status,
    strategy::{backtest, fee_rate, signal, strategy, strategy_args, Strat},
};

enum Command {
    /// 일반 매수·매도 (`side`는 BUY·SELL)
    Order {
        side: &'static str,
        body: Value,
        summary: String,
    },
    /// `buy --take-profit`
    Oto {
        body: Value,
        summary: String,
    },
    TakeProfit,
    Sd,
    Sdma,
    Signal(Strat),
    Strategy(Strat),
    Backtest(Strat),
    Status,
    List,
    ListCond,
    Cancel,
    CancelCond,
}

pub struct Request {
    cmd: Command,
    args: Args,
}

/// σ 익절 본문인지: 감시가가 아직 비어 있어 일봉을 받아야 한다
fn needs_sigma(oto: &Value) -> bool {
    oto["second"]["triggerPrice"] == "?"
}

impl Request {
    /// `name`은 소문자 명령 이름, `rest`는 그 뒤 인자. 네트워크 없음
    pub fn parse(name: &str, rest: &[String]) -> Result<Self> {
        let mut args = cli::parse(rest)?;
        let cmd = match name {
            "buy" if args.take_profit.is_some() => {
                let expire = expire_date(args.expire.as_deref(), today_kst())?;
                let (body, summary) = build_oto(&args, &client_order_id(), &expire, None)?;
                Command::Oto { body, summary }
            }
            "sell" if args.take_profit.is_some() => {
                bail!("--take-profit은 buy에서만 씁니다. 보유분 익절은 `toss-order take-profit <종목> 3%`")
            }
            "buy" => Self::order("BUY", &args)?,
            "sell" => Self::order("SELL", &args)?,
            "take-profit" | "tp" => Command::TakeProfit,
            "sd" => {
                sigma::take_days_prefix(&mut args)?;
                sd::check_args(&args)?;
                Command::Sd
            }
            "sdma" => {
                sigma::take_days_prefix(&mut args)?;
                if args.positional.is_empty() {
                    bail!("종목이 필요합니다: toss-order sdma <종목> [수량|all]\n\n{USAGE}");
                }
                Command::Sdma
            }
            "signal" => Command::Signal(Self::read_only_strategy(name, &args)?),
            "backtest" => Command::Backtest(Self::read_only_strategy(name, &args)?),
            "strategy" => {
                let s = strategy_args(&args)?;
                fee_rate(&s.args)?;
                s.check_buy()?;
                Command::Strategy(s)
            }
            "status" | "st" => Command::Status,
            "list" | "ls" if args.cond => Command::ListCond,
            "list" | "ls" => Command::List,
            "cancel" if args.cond => Command::CancelCond,
            "cancel" => Command::Cancel,
            _ => bail!("알 수 없는 명령: {name}\n\n{USAGE}"),
        };
        Ok(Request { cmd, args })
    }

    fn order(side: &'static str, args: &Args) -> Result<Command> {
        let (body, summary) = build_order(side, args, &client_order_id())?;
        Ok(Command::Order { side, body, summary })
    }

    /// 전략 이름·기간을 떼고, 기간·비용 입력을 미리 검증한다
    fn read_only_strategy(name: &str, args: &Args) -> Result<Strat> {
        let s = strategy_args(args)?;
        fee_rate(&s.args)?;
        if s.args.take_profit.is_some() || s.args.amount.is_some() || s.args.price.is_some() {
            bail!("{name}는 조회 전용이라 주문 옵션(-p, --amount, --take-profit)을 받지 않습니다");
        }
        Ok(s)
    }

    /// 터미널에서 `y`를 받아야 끝까지 갈 수 있는 명령인지.
    /// `strategy`는 신호가 없으면 주문하지 않으므로 넣지 않는다 (주문할 때는 확인에서 거부된다)
    pub fn needs_terminal(&self) -> bool {
        use Command::*;
        !self.args.dry_run
            && match self.cmd {
                Order { .. } | Oto { .. } | TakeProfit | Sd | Sdma | Cancel | CancelCond => true,
                Signal(_) | Strategy(_) | Backtest(_) | Status | List | ListCond => false,
            }
    }

    /// 인증 정보가 없을 때(`e`): dry-run 주문은 검증된 요청 본문까지는 보여준다
    pub fn without_credentials(self, e: anyhow::Error) -> Result<()> {
        if !self.args.dry_run {
            return Err(e);
        }
        match self.cmd {
            Command::Oto { body, .. } if needs_sigma(&body) => {
                Err(e.context("σ 익절은 일봉으로 σ를 계산해야 해서 dry-run에도 인증 정보가 필요합니다"))
            }
            Command::Oto { body, .. } => {
                eprintln!("인증 정보를 불러오지 못해 계좌·시세 조회 없이 요청 본문만 출력합니다: {e:#}");
                print_cond_dry_run(&body)
            }
            Command::Order { body, .. } => {
                eprintln!("인증 정보를 불러오지 못해 계좌·시세 조회 없이 요청 본문만 출력합니다: {e:#}");
                if self.args.amount.as_deref().is_some_and(is_all) {
                    eprintln!(
                        "--amount all: 금액(매수)·수량(매도)은 계좌 조회 후 채워지므로 아래 본문에는 빠져 있습니다"
                    );
                }
                print_dry_run(&body)
            }
            _ => Err(e),
        }
    }

    pub async fn run(self, api: &mut Api) -> Result<()> {
        let args = &self.args;
        match self.cmd {
            Command::Order { side, body, summary } => place(api, side, args, body, summary).await,
            Command::Oto { body, summary } => {
                // σ 익절이면 일봉으로 감시가를 채운다 (clientOrderId는 그대로)
                let (body, summary) = if needs_sigma(&body) {
                    resolve_oto(api, args, body["clientOrderId"].as_str().unwrap_or_default()).await?
                } else {
                    (body, summary)
                };
                place_oto(api, args, body, summary).await
            }
            Command::TakeProfit => take_profit(api, args).await,
            Command::Sd => sd::sd(api, args).await,
            Command::Sdma => sdma::sdma(api, args).await,
            Command::Signal(s) => signal(api, &s).await,
            Command::Strategy(s) => strategy(api, &s).await,
            Command::Backtest(s) => backtest(api, &s).await,
            Command::Status => status(api, args).await,
            Command::List => list(api, args).await,
            Command::ListCond => list_cond(api, args).await,
            Command::Cancel => cancel(api, args).await,
            Command::CancelCond => cancel_cond(api, args).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(s: &str) -> Result<Request> {
        let v: Vec<String> = s.split_whitespace().map(String::from).collect();
        Request::parse(&v[0], &v[1..])
    }

    #[test]
    fn every_command_that_sends_orders_needs_a_terminal() {
        for s in [
            "buy AAPL 1",
            "sell AAPL 1",
            "buy AAPL 1 -p 100 --tp 3%",
            "take-profit AAPL 3%",
            "tp AAPL 3%",
            "sd AAPL 1",
            "sdma AAPL",
            "cancel o-1",
            "cancel --cond c-1",
        ] {
            assert!(req(s).unwrap().needs_terminal(), "{s}");
            assert!(!req(&format!("{s} --dry-run")).unwrap().needs_terminal(), "{s} --dry-run");
        }
        for s in ["status", "st", "list", "ls --cond", "signal AAPL", "backtest AAPL", "strategy AAPL 1"] {
            assert!(!req(s).unwrap().needs_terminal(), "{s}");
        }
    }

    #[test]
    fn bad_input_fails_before_credentials() {
        for (s, want) in [
            ("bogus", "알 수 없는 명령"),
            ("sell AAPL 1 --tp 3%", "buy에서만"),
            ("buy AAPL", "수량이 필요합니다"),
            ("sd", "종목이 필요합니다"),
            ("sd 30 AAPL", "toss-ticker sd AAPL"),
            ("sdma", "종목이 필요합니다"),
            ("signal AAPL -p 5", "조회 전용"),
            ("strategy AAPL", "수량이 필요합니다"),
            ("backtest AAPL --fee 9", "--fee"),
        ] {
            let e = format!("{:#}", req(s).err().expect(s));
            assert!(e.contains(want), "{s}: {e}");
        }
    }

    #[test]
    fn only_dry_run_orders_work_without_credentials() {
        let run = |s: &str| req(s).unwrap().without_credentials(anyhow::anyhow!("키 없음"));
        assert!(run("buy AAPL 1 --dry-run").is_ok());
        assert!(run("buy AAPL 1 -p 100 --tp 3% --dry-run").is_ok());
        for s in ["buy AAPL 1", "buy AAPL 1 -p 100 --tp sigma --dry-run", "sdma AAPL --dry-run", "list --dry-run"] {
            assert!(run(s).is_err(), "{s}");
        }
    }
}
