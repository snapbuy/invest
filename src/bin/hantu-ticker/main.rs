//! 한국투자증권 Open API로 보는 시세. 조회만 하고 주문은 하지 않는다
//!
//! 사용법:
//!   export KIS_APP_KEY=...
//!   export KIS_APP_SECRET=...
//!   hantu-ticker bond             # 최근 국고채 3년·5년·10년·30년의 호가
//!   hantu-ticker bond 26-5        # 국고채 번호, 이름 일부, 표준코드로 고르기
//!   hantu-ticker bond 26-5 yc     # 국고채 수익률 곡선 위에 그 채권을 표시
//!   hantu-ticker fu               # 코스피200 선물 최근월물 (시간에 따라 주간·야간)
//!   hantu-ticker op               # 코스피200 옵션 최근월물, 현재가에 가까운 행사가의 콜과 풋
//!   hantu-ticker op 위클리        # 미니, 위클리, 코스닥, 코스닥위클리, 주식 종목코드나 이름
//!
//! 토스와 키움 API에는 채권과 선물·옵션 호가가 없어 한국투자증권을 쓴다 (조회는 `tossinvest_brokers::kis`).

mod bond;
mod futopt;
mod yield_curve;

use anyhow::{bail, Result};
use tossinvest_brokers::kis::load_keys;
use tossinvest_tui::bond as view;
use tossinvest_tui::cli::{until_ctrl_c, until_ctrl_c_live};
use tossinvest_tui::futopt as fo_view;

const USAGE: &str = "\
사용법: hantu-ticker <명령>

  bond [종목...]            장내채권 호가
  bond [종목...] yc         국고채 수익률 곡선과 그 위의 종목 위치
  fu [상품] [월물...]       선물 실시간 호가 (코스피200·미니·코스닥150·주식)
  op [상품] [월물] [행사가...]
                            옵션 실시간 호가 (코스피200·미니·위클리·코스닥150·주식)

  자세한 옵션은 hantu-ticker bond --help처럼 명령 뒤에 --help를 붙이면 나옵니다.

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
            if opts.curve {
                return if bond::is_live(&opts) {
                    until_ctrl_c_live(yield_curve::run(opts)).await
                } else {
                    until_ctrl_c(yield_curve::run(opts)).await
                };
            }
            let keys = load_keys()?;
            if bond::is_live(&opts) {
                until_ctrl_c_live(bond::run(opts, keys)).await?;
            } else {
                until_ctrl_c(bond::run(opts, keys)).await?;
            }
        }
        "fu" | "op" => {
            let option = cmd == "op";
            let Some(opts) = fo_view::parse_args(option, rest)? else {
                println!("{}", if option { fo_view::OP_USAGE } else { fo_view::FU_USAGE });
                return Ok(());
            };
            let keys = load_keys()?;
            if futopt::is_live(&opts) {
                until_ctrl_c_live(futopt::run(opts, keys)).await?;
            } else {
                until_ctrl_c(futopt::run(opts, keys)).await?;
            }
        }
        _ => bail!("알 수 없는 명령: {cmd}\n\n{USAGE}"),
    }
    Ok(())
}

/// 색 코드를 뺀 글자
fn plain(s: &str) -> String {
    let mut esc = false;
    s.chars()
        .filter(|c| {
            let skip = esc || *c == '\x1b';
            esc = if esc { !c.is_ascii_alphabetic() } else { *c == '\x1b' };
            !skip
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_drops_colors() {
        assert_eq!(super::plain("\x1b[31m가\x1b[0m 1"), "가 1");
    }
}
