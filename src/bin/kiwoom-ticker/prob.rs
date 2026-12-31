//! `kiwoom-ticker prob`: 키움 일봉으로 목표 수익을 낼 과거 확률 (계산·화면은 [`tossinvest_tui::prob`])

use anyhow::{bail, Result};
use tossinvest_brokers::kiwoom::{is_kr_code, split_us, Config, TokenManager};
use tossinvest_brokers::kiwoom_rest::daily_named;
use tossinvest_tui::prob;

const PROB_CMD: &str = "kiwoom-ticker prob";
pub fn parse_args(args: &[String]) -> Result<prob::Opts> {
    let o = prob::parse_args(args, PROB_CMD)?;
    for c in &o.symbols {
        if !is_kr_code(c) && split_us(c).is_none() {
            bail!("종목은 국내 6자리 코드(뒤에 _NX/_AL 가능) 또는 미국 티커(앞에 ND:/NY:/NA: 가능): {c}");
        }
    }
    Ok(o)
}

pub async fn run(o: prob::Opts) -> Result<()> {
    let cfg = Config::from_env()?;
    let tokens = TokenManager::start(cfg).await?;
    let server = if tokens.config().mock { "모의투자" } else { "실전" };
    let color = std::io::IsTerminal::is_terminal(&std::io::stdout()) && std::env::var_os("NO_COLOR").is_none();
    let mut result = Ok(());
    for (i, arg) in o.symbols.iter().enumerate() {
        let krw = is_kr_code(arg);
        let fee = o.fee.unwrap_or(prob::default_fee(krw));
        let (name, cs) = match daily_named(&tokens, arg, o.days).await {
            Ok(r) => r,
            Err(e) => {
                result = Err(e);
                break;
            }
        };
        let title = if name.is_empty() || name.contains(':') {
            format!("{} (키움 {server})", if name.is_empty() { arg.as_str() } else { name.as_str() })
        } else {
            format!("{name} {arg} (키움 {server})")
        };
        if i > 0 {
            println!();
        }
        print!(
            "{}",
            prob::render(
                &title,
                &cs,
                &o.targets,
                &o.stops,
                o.hold,
                fee,
                &prob::View { krw, color, session_left: None }
            )
        );
    }
    let _ = tokens.revoke().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prob_args_and_dates() {
        let o = parse_args(&["005930,nvda".into(), "-t".into(), "1,2".into()]).unwrap();
        assert_eq!(o.symbols, ["005930", "NVDA"]);
        assert_eq!(o.targets, [1.0, 2.0]);
        assert!(parse_args(&["12345".into()]).is_err());
    }
}
