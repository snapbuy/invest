//! `kiwoom-ticker sd`: 키움 일봉으로 σ와 익절 목표 (계산·표는 [`tossinvest_tui::sd`])

use anyhow::Result;
use tossinvest_brokers::kiwoom::{is_kr_code, split_us, ticker_running, try_index_lock, Config, TokenManager};
use tossinvest_brokers::kiwoom_rest::{completed_daily, quote, short_err};
pub use tossinvest_tui::sd::is_cmd;
use tossinvest_tui::{prob, sd};

pub fn usage() -> String {
    sd::usage(
        "kiwoom-ticker sd",
        "국내 6자리 코드(005930) 또는 미국 티커(NVDA, 거래소 지정은 NY:IBM). 쉼표나 공백으로 여러 개.\n            \
         생략하면 005930.",
        "kiwoom-order sdma <종목> [수량|all]",
    )
}

pub fn parse_args(args: &[String]) -> Result<Option<sd::Opts>> {
    let symbol = |s: &str| Some(s.to_uppercase()).filter(|c| is_kr_code(c) || split_us(c).is_some());
    let mut o = sd::parse_args(args, &sd::Cmd { usage: usage(), symbol })?;
    if let Some(o) = o.as_mut().filter(|o| o.symbols.is_empty()) {
        o.symbols.push("005930".into());
    }
    Ok(o)
}

async fn line(tokens: &TokenManager, code: &str, o: &sd::Opts) -> sd::Line {
    let krw = is_kr_code(code);
    let mut line = sd::Line {
        code: code.to_string(),
        name: String::new(),
        krw,
        price: None,
        sigma: None,
        fee: o.fee.unwrap_or(prob::default_fee(krw)),
        err: None,
    };
    let q = match quote(tokens, code).await {
        Ok(q) => q,
        Err(e) => {
            line.err = Some(format!("종목 조회 실패: {}", short_err(&format!("{e:#}"))));
            return line;
        }
    };
    (line.name, line.price) = (q.name.clone(), q.last);
    match completed_daily(tokens, code, &q, o.days + 1).await {
        Ok(cs) => line.fill(&cs, o.days),
        Err(e) => line.err = Some(format!("일봉 조회 실패: {}", short_err(&format!("{e:#}")))),
    }
    line
}

pub async fn run(o: sd::Opts) -> Result<()> {
    let tokens = TokenManager::start(Config::from_env()?).await?;
    let mut lines = Vec::new();
    for code in &o.symbols {
        lines.push(line(&tokens, code, &o).await);
    }
    let color = std::io::IsTerminal::is_terminal(&std::io::stdout()) && std::env::var_os("NO_COLOR").is_none();
    print!("{}", sd::render(&lines, o.days, o.k, color));
    // 같은 키를 쓰는 호가 창·sml 지수 창이 떠 있으면 토큰을 같이 쓰고 있을 수 있어 폐기하지 않는다
    if !ticker_running() && try_index_lock().is_some() {
        let _ = tokens.revoke().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sd_args() {
        let p = |s: &str| parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
        let o = p("sd 30 005930 ny:ibm").unwrap().unwrap();
        assert_eq!((o.days, o.symbols), (30, vec!["005930".to_string(), "NY:IBM".to_string()]));
        assert_eq!(p("sd").unwrap().unwrap().symbols, ["005930"]);
        assert!(p("sd --help").unwrap().is_none());
        assert!(p("sd 12345").is_err() && p("sd 005930 30").is_err());
    }
}
