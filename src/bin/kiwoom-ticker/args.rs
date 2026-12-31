//! 호가 화면(`kiwoom-ticker [종목...]`)의 옵션과 도움말

use anyhow::{bail, Result};
use tossinvest_brokers::kiwoom::{is_kr_code, split_us};

use super::book::MAX_DEPTH;

pub struct Opts {
    /// 국내 6자리 코드(뒤에 _NX/_AL) 또는 미국 티커(앞에 ND:/NY:/NA: 가능)
    pub codes: Vec<String>,
    pub depth: usize,
}

pub const HELP: &str = "\
키움 실시간 호가 뷰어

사용법: kiwoom-ticker [종목...] [-n 호가수]
       kiwoom-ticker prob <종목...> [-t 목표%,...] [-d 거래일] [-n 일봉 수] [-f 비용%]
         지금 사면 N거래일 안에 비용 빼고 +목표% 수익 낼 과거 확률 (키움 일봉, 자세히는 prob --help)
       kiwoom-ticker sd [기간] <종목...> [-k 배수] [-f 비용%]
         최근 250거래일 일간 수익률 표준편차(σ)와 비용 뺀 σ 익절 수익률·목표가 (키움 일봉, 자세히는 sd --help)
       kiwoom-ticker ma <N...> [종목...]
         N일 종가 이동평균과 현재가 괴리 (예: ma 5 20 60 005930, 키움 일봉, 자세히는 ma --help)
       kiwoom-ticker sml [kr|us] [종목...]
         증권시장선: 베타 대비 수익률 그래프와 알파 표, 실시간 (키움 일봉·체결, 자세히는 sml --help)
         소문자 ma·sd·sml은 명령, 대문자 MA·SD는 미국 티커(마스터카드 등)

  종목       국내: 6자리 코드 (예: 005930). _NX(넥스트레이드)·_AL(통합)을 붙일 수 있음
             미국: 티커 (예: NVDA, BRK.B). 거래소는 자동으로 찾고, ND:/NY:/NA:로 정할 수도 있음
             생략하면 005930
  -n N       위아래로 보일 호가 수 (1~10, 기본 10)

국내와 미국을 함께 보면 한쪽만 실시간이고 다른 쪽은 몇 초마다 조회합니다 (키움은 앱키당 실시간 연결이 하나).
평일 08:00~20:00은 국내, 그 밖에는 미국이 실시간이고 m 키로 바꿉니다.

환경변수: KIWOOM_APP_KEY, KIWOOM_SECRET_KEY, KIWOOM_MOCK=1(모의투자)/0(실전), 없으면 자동
종료: Ctrl-C";

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Option<Opts>> {
    let mut codes = Vec::new();
    let mut depth = MAX_DEPTH;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "-n" | "--depth" => {
                let v = it.next().unwrap_or_default();
                depth = match v.parse::<usize>() {
                    Ok(n) if (1..=MAX_DEPTH).contains(&n) => n,
                    _ => bail!("-n 은 1~{MAX_DEPTH} 사이 숫자: {v:?}"),
                };
            }
            s if s.starts_with('-') => bail!("모르는 옵션: {s} (--help 참고)"),
            s => {
                let code = s.trim().to_uppercase();
                if !is_kr_code(&code) && split_us(&code).is_none() {
                    bail!("종목은 국내 6자리 코드(뒤에 _NX/_AL 가능) 또는 미국 티커(앞에 ND:/NY:/NA: 가능): {s}");
                }
                if !codes.contains(&code) {
                    codes.push(code);
                }
            }
        }
    }
    if codes.is_empty() {
        codes.push("005930".into());
    }
    Ok(Some(Opts { codes, depth }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        let o = parse_args(["005930".into(), "-n".into(), "5".into(), "000660_nx".into()]).unwrap().unwrap();
        assert_eq!(o.codes, ["005930", "000660_NX"]);
        assert_eq!(o.depth, 5);
        assert!(parse_args(["-n".into(), "11".into()]).is_err());
        assert!(parse_args(["12345".into()]).is_err());
        assert_eq!(parse_args(Vec::<String>::new()).unwrap().unwrap().codes, ["005930"]);
    }

    #[test]
    fn us_args() {
        let o = parse_args(["nvda".into(), "ny:ibm".into(), "BRK.B".into(), "005930".into()]).unwrap().unwrap();
        assert_eq!(o.codes, ["NVDA", "NY:IBM", "BRK.B", "005930"]);
        assert!(parse_args(["XX:NVDA".into()]).is_err());
    }
}
