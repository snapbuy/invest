//! `kiwoom-ticker ma`: 키움 일봉·현재가로 이동평균과 괴리 (계산·표는 [`tossinvest_tui::ma`])

use anyhow::Result;
use tossinvest_brokers::kiwoom::{is_kr_code, split_us, ticker_running, try_index_lock, Config, TokenManager};
use tossinvest_brokers::kiwoom_rest::{daily, quote, short_err};
use tossinvest_tui::ma;
pub use tossinvest_tui::ma::is_cmd;

pub fn usage() -> String {
    ma::usage(
        "kiwoom-ticker ma",
        "국내 6자리 코드(005930) 또는 미국 티커(NVDA, 거래소 지정은 NY:IBM). 쉼표나 공백으로 여러 개.\n        \
         생략하면 005930.",
    )
}

pub fn parse_args(args: &[String]) -> Result<Option<ma::Opts>> {
    let symbol = |s: &str| Some(s.to_uppercase()).filter(|c| is_kr_code(c) || split_us(c).is_some());
    let mut o = ma::parse_args(args, &ma::Cmd { usage: usage(), symbol })?;
    if let Some(o) = o.as_mut().filter(|o| o.symbols.is_empty()) {
        o.symbols.push("005930".into());
    }
    Ok(o)
}

async fn line(tokens: &TokenManager, code: &str, periods: &[usize]) -> ma::Line {
    let mut line = ma::Line {
        code: code.to_string(),
        name: String::new(),
        krw: is_kr_code(code),
        price: None,
        mas: vec![None; periods.len()],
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
    match daily(tokens, code, &q, periods.iter().copied().max().unwrap_or(1)).await {
        Ok(cs) => line.fill(&cs.iter().map(|c| c.c).collect::<Vec<_>>(), periods),
        Err(e) => line.err = Some(format!("일봉 조회 실패: {}", short_err(&format!("{e:#}")))),
    }
    line
}

pub async fn run(o: ma::Opts) -> Result<()> {
    let tokens = TokenManager::start(Config::from_env()?).await?;
    let mut lines = Vec::new();
    for code in &o.symbols {
        lines.push(line(&tokens, code, &o.periods).await);
    }
    let color = std::io::IsTerminal::is_terminal(&std::io::stdout()) && std::env::var_os("NO_COLOR").is_none();
    print!("{}", ma::render(&lines, &o.periods, color));
    // sd와 같은 이유로, 다른 창이 토큰을 같이 쓰고 있을 수 있으면 폐기하지 않는다
    if !ticker_running() && try_index_lock().is_some() {
        let _ = tokens.revoke().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn ma_args() {
        let p = |s: &str| parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
        let o = p("ma 5 20 005930_nx,ny:ibm").unwrap().unwrap();
        assert_eq!((o.periods, o.symbols), (vec![5, 20], vec!["005930_NX".to_string(), "NY:IBM".into()]));
        assert_eq!(p("ma60").unwrap().unwrap().symbols, ["005930"]);
        assert!(p("ma").unwrap().is_none() && p("ma 30 --help").unwrap().is_none());
        assert!(p("ma 30 -x").is_err() && p("ma 005930 30").is_err());
        assert!(!ma::is_cmd("MA")); // 마스터카드 호가
    }

    /// 가짜 키움 서버로 이름·현재가·일봉(오늘 봉 포함, 최신이 먼저)을 받아 표 한 줄까지
    #[tokio::test]
    async fn ma_lines_from_fake_server() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let _ = rustls::crypto::ring::default_provider().install_default();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut req = String::new();
                let mut buf = [0u8; 4096];
                // 본문(JSON 객체)이 끝날 때까지 읽는다
                while !req.split_once("\r\n\r\n").is_some_and(|(_, b)| b.ends_with('}')) {
                    match s.read(&mut buf).await {
                        Ok(n) if n > 0 => req.push_str(&String::from_utf8_lossy(&buf[..n])),
                        _ => break,
                    }
                }
                let has = |t: &str| req.contains(t);
                let bar = |dt: &str, c: &str| json!({ "dt": dt, "cur_prc": c });
                let out = if has("/oauth2/token") {
                    json!({ "return_code": 0, "token": "tok", "expires_dt": "20991231235959" })
                } else if has("ka10001") && has("005930") {
                    json!({ "return_code": 0, "stk_nm": "삼성전자", "cur_prc": "-110" })
                } else if has("ka10001") {
                    json!({ "return_code": 0, "stk_nm": "" })
                } else if has("ka10081") {
                    let rows = [bar("20261222", "-105"), bar("20261221", "+100"), bar("20261218", "90")];
                    json!({ "return_code": 0, "stk_dt_pole_chart_qry": rows })
                } else if has("usa20101") && has("\"NY\"") {
                    json!({ "return_code": 0, "stk_nm": "IBM", "cur_prc": "200.5", "sel_1bid": "200.6" })
                } else if has("usa06012") && has("\"NY\"") {
                    json!({ "return_code": 0, "result_list": [bar("20261222", "199"), bar("20261221", "210.5")] })
                } else {
                    json!({ "return_code": 0 })
                }
                .to_string();
                let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
                let _ = s.write_all(format!("{head}\r\ncontent-length: {}\r\n\r\n{out}", out.len()).as_bytes()).await;
            }
        });
        let cfg = Config { app_key: "k".into(), secret_key: "s".into(), mock: true, detect_server: false };
        let t = TokenManager::with_base(cfg, &base);
        let mut lines = Vec::new();
        for code in ["005930", "IBM", "999999"] {
            lines.push(line(&t, code, &[2, 3]).await);
        }
        // 오늘 종가(105) 자리에 현재가(110)
        assert_eq!((lines[0].price, &lines[0].mas), (Some(110.0), &vec![Some(105.0), Some(100.0)]));
        assert_eq!((lines[1].price, &lines[1].mas), (Some(200.5), &vec![Some(205.5), None]));
        let out = ma::render(&lines, &[2, 3], false);
        println!("{out}");
        let row = |c: &str| out.lines().find(|l| l.starts_with(c)).unwrap().to_string();
        assert!(row("005930").contains("삼성전자") && row("005930").contains("+10.00%"), "{out}");
        assert!(row("IBM").contains("$205.50") && row("IBM").contains("3일선 계산 불가"), "{out}");
        assert!(row("999999").contains("종목 조회 실패"), "{out}");
    }
}
