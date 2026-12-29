//! 한국투자증권 Open API로 보는 시세. 조회만 하고 주문은 하지 않는다
//!
//! 사용법:
//!   export KIS_APP_KEY=...
//!   export KIS_APP_SECRET=...
//!   hantu-ticker bond             # 최근 국고채 3년·5년·10년·30년의 호가
//!   hantu-ticker bond 26-5        # 국고채 번호, 이름 일부, 표준코드로 고르기
//!
//! 토스와 키움 API에는 채권 호가가 없어 한국투자증권을 쓴다 (조회는 `tossinvest_brokers::kis`).

mod bond;

use anyhow::{bail, Result};
use tossinvest_brokers::kis::load_keys;
use tossinvest_tui::bond as view;
use tossinvest_tui::cli::{until_ctrl_c, until_ctrl_c_live};

const USAGE: &str = "\
사용법: hantu-ticker <명령>

  bond [종목...]   장내채권의 매수·매도 호가 (자세한 옵션은 hantu-ticker bond --help)

  한국투자증권 Open API를 씁니다. 조회만 하고 주문은 하지 않습니다.";

#[tokio::main]
async fn main() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((cmd, rest)) = args.split_first() else {
        println!("{USAGE}");
        return Ok(());
    };
    match cmd.as_str() {
        "-h" | "--help" | "help" => println!("{USAGE}"),
        "bond" => {
            let Some(opts) = view::parse_args(rest)? else {
                println!("{}", view::USAGE);
                return Ok(());
            };
            let keys = load_keys()?;
            if bond::is_live(&opts) {
                until_ctrl_c_live(bond::run(opts, keys)).await?;
            } else {
                until_ctrl_c(bond::run(opts, keys)).await?;
            }
        }
        _ => bail!("알 수 없는 명령: {cmd}\n\n{USAGE}"),
    }
    Ok(())
}
