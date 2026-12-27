//! `toss-ticker mon`: 종목의 몬테카를로 시뮬레이션 옵션
//!
//! 최근 일봉의 하루 등락을 무작위로 다시 뽑아 앞으로의 가격 경로를 많이 만들고, 날짜별 가격 범위·손익 확률·최대 낙폭을 보인다.
//! 기본 추세가 0인 이유: 국내·미국 8종목의 10년 일봉으로 견줘 보니 과거 평균 수익률을 추세로 넣으면 실제 가격이 예상 범위를
//! 더 자주 벗어났다 (60거래일 뒤 90% 범위에 든 비율: 추세 0이면 87%, 과거 평균이면 82%).

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::montecarlo::{Drift, Model};
use tossinvest_core::symbol::normalize_code;
use tossinvest_core::watchlist;

pub mod render;

pub use render::{render, View};

const DEFAULT_DAYS: usize = 250;
const MIN_DAYS: usize = 60;
const MAX_DAYS: usize = 2000;
const DEFAULT_HOLD: usize = 20;
const MAX_HOLD: usize = 250;
const DEFAULT_PATHS: usize = 10_000;
const MAX_PATHS: usize = 100_000;

pub const USAGE: &str = "\
사용법: toss-ticker mon <종목...> [옵션]

  종목의 몬테카를로 시뮬레이션. 최근 하루 등락을 무작위로 다시 뽑아 앞으로의 가격 경로를 10,000개 만들고,
  날짜별 가격 범위와 손익 확률을 보여 줍니다.

  종목      국내 6자리 코드(005930) 또는 해외 티커(NVDA). 여러 개면 차례로 계산

  옵션:
    -d, --hold N       앞으로 몇 거래일 (1~250, 기본 20 ≈ 한 달)
    -n, --days N       과거 몇 거래일의 등락을 쓸지 (60~2000, 기본 250 ≈ 1년)
    -t, --target PCT   비용을 뺀 목표 수익률(%). 목표가에 닿을 확률을 함께 계산
    -s, --stop PCT     비용 포함 손절 폭(%). -t와 같이 쓰면 어느 쪽에 먼저 닿는지 계산
    -p, --paths N      경로 수 (1000~100000, 기본 10000)
    --drift PCT|hist   1년에 몇 % 오르는 추세를 넣을지 (기본 0 = 추세 없음). hist면 과거 기간의 평균 추세 그대로
    --normal           과거 등락을 다시 뽑는 대신 같은 변동성의 정규분포로 (기하 브라운 운동)
    -f, --fee PCT      왕복 매매비용(%) (기본 국내 0.23, 해외 0.2)
    --seed N           난수 시드 (기본 1). 시드와 일봉이 같으면 결과도 같음

  그림: · 는 지금까지의 종가, ━ 는 중앙값, ▒ 는 경로의 절반이 지나는 범위, ░ 는 90%가 지나는 범위
        (현재가 위는 빨강, 아래는 파랑. NO_COLOR 환경변수나 파이프 출력이면 색 없음)

  손익은 현재가에 사서 마지막 날 종가에 판다고 보고 비용을 뺀 값입니다.
  목표가·손절가는 장중 고가·저가가 닿으면 닿은 것으로 보고, 하루에 둘 다 닿으면 손절로 셉니다.
  최근의 변동성이 이어진다는 가정의 참고치이지 예측이 아닙니다. 실적 발표 같은 예정된 일정은 반영하지 않습니다.

  예: toss-ticker mon NVDA
      toss-ticker mon 005930 -d 60
      toss-ticker mon NVDA -t 10 -s 5";

/// 첫 인자가 mon 명령인지
pub fn is_cmd(cmd: &str) -> bool {
    matches!(cmd, "mon" | "--mon" | "montecarlo")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Opts {
    pub symbols: Vec<String>,
    /// 과거 거래일 수
    pub days: usize,
    /// 앞으로의 거래일 수
    pub hold: usize,
    pub paths: usize,
    pub target: Option<f64>,
    pub stop: Option<f64>,
    pub fee: Option<f64>,
    pub drift: Drift,
    pub model: Model,
    pub seed: u64,
}

fn count(s: &str, name: &str, lo: usize, hi: usize) -> Result<usize> {
    let n = s.replace(',', "").parse().ok().filter(|n| (lo..=hi).contains(n));
    n.ok_or_else(|| anyhow!("{name}는 {lo}~{hi} 사이의 정수입니다: {s}"))
}

/// lo 초과 hi 미만의 % 값
fn pct(s: &str, name: &str, lo: f64, hi: f64) -> Result<f64> {
    let x = s.trim().trim_end_matches('%').parse().ok().filter(|&x: &f64| x > lo && x < hi);
    x.ok_or_else(|| anyhow!("{name}는 {lo}보다 크고 {hi}보다 작은 숫자(%)입니다: {s}"))
}

/// args[0]은 "mon". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut o = Opts {
        symbols: Vec::new(),
        days: DEFAULT_DAYS,
        hold: DEFAULT_HOLD,
        paths: DEFAULT_PATHS,
        target: None,
        stop: None,
        fee: None,
        drift: Drift::Annual(0.0),
        model: Model::Bootstrap,
        seed: 1,
    };
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"));
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "-n" | "--days" => o.days = count(value()?, "--days", MIN_DAYS, MAX_DAYS)?,
            "-d" | "--hold" => o.hold = count(value()?, "--hold", 1, MAX_HOLD)?,
            "-p" | "--paths" => o.paths = count(value()?, "--paths", 1000, MAX_PATHS)?,
            "-t" | "--target" => o.target = Some(pct(value()?, "--target", 0.0, 1000.0)?),
            "-s" | "--stop" => o.stop = Some(pct(value()?, "--stop", 0.0, 100.0)?),
            "-f" | "--fee" => {
                let v = value()?;
                o.fee = Some(if v.trim_end_matches('%') == "0" { 0.0 } else { pct(v, "--fee", 0.0, 50.0)? });
            }
            "--drift" => {
                let v = value()?;
                o.drift = if v == "hist" {
                    Drift::History
                } else {
                    Drift::Annual(pct(v, "--drift(또는 hist)", -100.0, 1000.0)?)
                };
            }
            "--normal" => o.model = Model::Normal,
            "--seed" => {
                let v = value()?;
                o.seed = v.parse().map_err(|_| anyhow!("--seed는 0 이상의 정수입니다: {v}"))?;
            }
            s if s.starts_with('-') => bail!("알 수 없는 옵션: {s}\n\n{USAGE}"),
            s => {
                for c in watchlist::split_codes(s) {
                    // 앞으로의 기간인지 과거 기간인지 알 수 없으므로 옵션으로만 받는다
                    if c.len() < 6 && c.bytes().all(|b| b.is_ascii_digit()) {
                        bail!("{c}이(가) 기간이면 -d {c}(앞으로) 또는 -n {c}(과거)로 적어 주세요");
                    }
                    let c = normalize_code(&c);
                    if !watchlist::valid_code(&c) {
                        bail!("알 수 없는 종목코드: {c}\n\n{USAGE}");
                    }
                    if !o.symbols.contains(&c) {
                        o.symbols.push(c);
                    }
                }
            }
        }
    }
    if o.symbols.is_empty() {
        bail!("종목이 필요합니다\n\n{USAGE}");
    }
    Ok(Some(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn command_names() {
        assert!(is_cmd("mon") && is_cmd("--mon") && is_cmd("montecarlo"));
        assert!(!is_cmd("MON"), "대문자는 종목");
    }

    #[test]
    fn defaults_and_options() {
        let o = parse("mon nvda").unwrap().unwrap();
        assert_eq!((o.symbols.clone(), o.days, o.hold, o.paths), (vec!["NVDA".to_string()], 250, 20, 10_000));
        assert_eq!((o.drift, o.model, o.target, o.stop), (Drift::Annual(0.0), Model::Bootstrap, None, None));
        let o = parse("mon 005930,nvda NVDA -d 60 -n 500 -t 10% -s 5 -p 50,000 --drift -20 --normal --seed 7 -f 0")
            .unwrap()
            .unwrap();
        assert_eq!(o.symbols, ["005930", "NVDA"]);
        assert_eq!((o.hold, o.days, o.paths, o.seed), (60, 500, 50_000, 7));
        assert_eq!((o.target, o.stop, o.fee), (Some(10.0), Some(5.0), Some(0.0)));
        assert_eq!((o.drift, o.model), (Drift::Annual(-20.0), Model::Normal));
        assert_eq!(parse("mon NVDA --drift hist").unwrap().unwrap().drift, Drift::History);
        assert_eq!(parse("mon --help").unwrap(), None);
    }

    #[test]
    fn rejects_bad_input() {
        for s in [
            "mon",
            "mon NVDA -d 0",
            "mon NVDA -d 251",
            "mon NVDA -n 10",
            "mon NVDA -p 10",
            "mon NVDA -t 0",
            "mon NVDA -s 100",
            "mon NVDA -f -1",
            "mon NVDA --drift -100",
            "mon NVDA --drift nan",
            "mon NVDA --seed x",
            "mon NVDA --foo",
            "mon NVDA -d",
        ] {
            assert!(parse(s).is_err(), "{s}");
        }
        assert!(parse("mon 60 NVDA").unwrap_err().to_string().contains("-d 60"));
    }
}
