//! `toss-ticker doctor`: 증권사 연결 진단 결과와 해결 방법 출력. 확인은 `tossinvest_brokers::check`

use std::io::IsTerminal;

use anyhow::{bail, Result};
use tossinvest_brokers::check::{self, Cause, Report, Status};
use tossinvest_core::http::Provider;
use tossinvest_tui::book_box::{BOLD, DIM, RST};

pub const USAGE: &str = "\
사용법: toss-ticker doctor [toss|kiwoom|kis]

  증권사 키가 맞는지, 연결이 되는지 차례로 확인합니다: 키 → 토큰 → 시세 → 계좌 → 실시간 포트
  증권사를 적지 않으면 키를 넣은 곳만 모두 확인합니다.

  toss      토스증권 (TOSS_CLIENT_ID, TOSS_CLIENT_SECRET)
  kiwoom    키움증권 시세용 키와 실계좌 키 (KIWOOM_*, KIWOOM_REAL_*)
  kis       한국투자증권 (KIS_APP_KEY, KIS_APP_SECRET, 계좌는 KIS_ACCOUNT)

  조회만 하고 주문은 보내지 않습니다. 키, 토큰, 계좌번호, 잔고는 출력하지 않습니다.
  저장된 토큰이 없으면 새로 받으며, 이때 한국투자증권은 알림톡을 보냅니다.
  문제가 있으면 종료 코드 1로 끝납니다.";

const ALL: [Provider; 3] = [Provider::Toss, Provider::Kiwoom, Provider::Kis];

/// 확인할 증권사. 적지 않았으면 빈 목록, `--help`면 None
pub fn parse_args(args: &[String]) -> Result<Option<Vec<Provider>>> {
    let mut out = Vec::new();
    for a in args {
        let p = match a.as_str() {
            "-h" | "--help" | "help" => return Ok(None),
            "toss" => Provider::Toss,
            "kiwoom" => Provider::Kiwoom,
            "kis" | "hantu" => Provider::Kis,
            _ => bail!("알 수 없는 증권사: {a}\n\n{USAGE}"),
        };
        if !out.contains(&p) {
            out.push(p);
        }
    }
    Ok(Some(out))
}

pub async fn run(asked: Vec<Provider>) -> Result<()> {
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let wanted = |p: Provider| if asked.is_empty() { check::configured(p) } else { asked.contains(&p) };
    println!("toss-ticker {} 증권사 연결 진단 (조회만 합니다)", env!("CARGO_PKG_VERSION"));
    if !ALL.into_iter().any(wanted) {
        bail!("설정된 증권사 키가 없습니다. README의 '키 발급'을 보고 키를 넣은 뒤 새 터미널에서 다시 실행하세요");
    }

    let http = tossinvest_core::http::client(tossinvest_core::http::LONG_TIMEOUT)?;
    let toss = async {
        if wanted(Provider::Toss) {
            vec![check::toss(&http).await]
        } else {
            vec![]
        }
    };
    let kiwoom = async {
        if wanted(Provider::Kiwoom) {
            check::kiwoom().await
        } else {
            vec![]
        }
    };
    let kis = async {
        if wanted(Provider::Kis) {
            vec![check::kis(&http).await]
        } else {
            vec![]
        }
    };
    let (toss, kiwoom, kis) = tokio::join!(toss, kiwoom, kis);
    let reports: Vec<Report> = toss.into_iter().chain(kiwoom).chain(kis).collect();
    for r in &reports {
        println!("\n{}", render(r, color));
    }

    let unset: Vec<&str> = ALL.into_iter().filter(|p| !wanted(*p)).map(Provider::name).collect();
    if asked.is_empty() && !unset.is_empty() {
        println!("\n키가 없어 확인하지 않음: {}", unset.join(", "));
    }
    let failed = reports.iter().flat_map(|r| &r.steps).filter(|s| matches!(s.status, Status::Fail(..))).count();
    if failed > 0 {
        println!("\n문제 {failed}건을 찾았습니다. 위의 →를 따라 고친 뒤 다시 실행하세요.");
        std::process::exit(1);
    }
    println!("\n확인한 항목은 모두 정상입니다.");
    Ok(())
}

fn render(r: &Report, color: bool) -> String {
    let paint = |code: &str, s: &str| if color { format!("{code}{s}{RST}") } else { s.to_string() };
    let mut out = paint(BOLD, r.title);
    for s in &r.steps {
        let (mark, text, fix) = match &s.status {
            Status::Ok(t) => (paint("\x1b[32m", "✓"), t.clone(), None),
            Status::Skip(t) => (paint(DIM, "-"), t.clone(), None),
            Status::Fail(c, e) => (paint("\x1b[31m", "✗"), format!("{e:#}"), advice(r.provider, *c)),
        };
        out += &format!("\n  {mark} {}: {text}", s.name);
        if let Some(f) = fix {
            out += &format!("\n    → {f}");
        }
    }
    out
}

/// 원인별로 할 일. 원인을 모르면 None (오류 문구만 보여 준다)
fn advice(p: Provider, c: Cause) -> Option<&'static str> {
    Some(match (c, p) {
        (Cause::BadKeyFormat, _) => {
            "키를 넣은 곳(~/.zshrc나 자격증명 파일)을 확인하고, 고쳤으면 새 터미널에서 다시 실행하세요"
        }
        (Cause::WrongKey, Provider::Kiwoom) => {
            "앱키와 시크릿키가 같은 쌍인지, 실전투자 키와 모의투자 키가 섞이지 않았는지 확인하세요"
        }
        (Cause::WrongKey, _) => "두 키가 같은 쌍인지, 재발급이나 만료로 예전 값이 되지 않았는지 확인하세요",
        (Cause::IpNotAllowed, Provider::Toss) => {
            "토스증권 PC 웹의 설정 > Open API > 허용 IP 관리에 지금 공인 IP를 등록하세요. VPN을 쓰면 IP가 바뀝니다"
        }
        (Cause::IpNotAllowed, _) => {
            "키움 REST API 사이트의 계좌 App Key 관리에 지금 공인 IP를 등록하세요. VPN을 쓰면 IP가 바뀝니다"
        }
        (Cause::AccessDenied, _) => "허용 IP가 아닌 다른 이유로 막혔습니다. 위에 적힌 이유를 확인하세요",
        (Cause::WrongServer, _) => {
            "키의 종류(실전/모의)가 다릅니다. 실계좌에는 실전투자 키를 KIWOOM_REAL_*로 넣고, 시세용이면 KIWOOM_MOCK을 지우세요"
        }
        (Cause::TokenInvalid, _) => {
            "같은 키로 다른 컴퓨터나 컨테이너가 토큰을 새로 받고 있지 않은지 확인하고 다시 실행하세요"
        }
        (Cause::TokenTooSoon, _) => "토큰은 1분에 한 번만 받을 수 있습니다. 1분 뒤에 다시 실행하세요",
        (Cause::RateLimited, _) => "요청 한도를 넘었습니다. 떠 있는 다른 창을 줄이거나 잠시 뒤 다시 실행하세요",
        (Cause::ServerError, _) => "증권사 서버 오류입니다. 점검 시간일 수 있으니 잠시 뒤 다시 실행하세요",
        (Cause::Network, _) => "인터넷 연결, VPN, 프록시, 방화벽을 확인하세요",
        (Cause::PortBlocked, _) => {
            "방화벽이나 회사망이 이 포트를 막는지 확인하세요. 다른 항목이 정상이면 조회는 되고 실시간 시세만 안 됩니다"
        }
        (Cause::Unknown, _) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use tossinvest_brokers::check::Step;

    fn args(a: &[&str]) -> Result<Option<Vec<Provider>>> {
        parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn picks_brokers() {
        assert_eq!(args(&[]).unwrap(), Some(vec![]));
        assert_eq!(args(&["kis", "toss", "hantu"]).unwrap(), Some(vec![Provider::Kis, Provider::Toss]));
        assert_eq!(args(&["toss", "--help"]).unwrap(), None);
        assert!(args(&["005930"]).is_err());
    }

    #[test]
    fn failures_show_what_to_do() {
        let step = |name, status| Step { name, status };
        let r = Report {
            provider: Provider::Toss,
            title: "토스증권",
            steps: vec![
                step("키", Status::Ok("환경변수".into())),
                step("토큰", Status::Fail(Cause::IpNotAllowed, anyhow!("403"))),
                step("계좌", Status::Fail(Cause::Unknown, anyhow!("이상함"))),
            ],
        };
        let s = render(&r, false);
        assert!(s.starts_with("토스증권\n  ✓ 키: 환경변수\n  ✗ 토큰: 403\n    → 토스증권 PC 웹"), "{s}");
        assert!(s.ends_with("✗ 계좌: 이상함"), "{s}");
    }
}
