//! `toss-ticker mon`: 종목의 몬테카를로 시뮬레이션 옵션
//!
//! 최근 일봉의 하루 등락을 무작위로 다시 뽑아 앞으로의 가격 경로를 많이 만들고, 날짜별 가격 범위·손익 확률·최대 낙폭을 보인다.
//! 기본 추세가 0인 이유: 국내·미국 8종목의 10년 일봉으로 견줘 보니 과거 평균 수익률을 추세로 넣으면 실제 가격이 예상 범위를
//! 더 자주 벗어났다 (60거래일 뒤 90% 범위에 든 비율: 추세 0이면 87%, 과거 평균이면 82%).

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::montecarlo::{Drift, Model};
use tossinvest_core::symbol::normalize_code;
use tossinvest_core::watchlist;

pub mod account;
pub mod render;

pub use render::{render, render_minutes, View};

const RED: &str = "\x1b[31m";
const BLUE: &str = "\x1b[34m";

const DEFAULT_DAYS: usize = 250;
const MIN_DAYS: usize = 60;
const MAX_DAYS: usize = 2000;
const DEFAULT_HOLD: usize = 20;
const MAX_HOLD: usize = 250;
const DEFAULT_PATHS: usize = 10_000;
const MAX_PATHS: usize = 100_000;
const DEFAULT_MINUTES: usize = 60;
const MAX_MINUTES: usize = 390;
/// 실시간 화면은 체결마다 다시 계산하므로 경로 수를 더 작게 묶는다
const MAX_TICK_PATHS: usize = 20_000;

pub const USAGE: &str = "\
사용법: toss-ticker mon <종목...> [옵션]          앞으로 며칠
        toss-ticker mon <종목> -tick [-m 분] [옵션]   앞으로 몇 분, 실시간 체결마다 다시 계산
        toss-ticker mon account [옵션]            내 토스·키움 계좌 전체 (자세한 옵션은 mon account --help)

  종목의 몬테카를로 시뮬레이션. 최근 하루 등락을 무작위로 다시 뽑아 앞으로의 가격 경로를 10,000개 만들고,
  날짜별 가격 범위와 손익 확률을 보여 줍니다.
  요즘 시장이 요동치면 범위가 넓어지고 잔잔하면 좁아지게, 등락의 크기를 GARCH 모형으로 예상한 앞으로의 변동성에
  맞춥니다. 일봉이 500개보다 적은 종목은 맞추지 않고 그대로 뽑습니다.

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

  실시간 (-tick):
    -tick              실시간 체결이 들어올 때마다 현재가부터 다시 계산. 한 종목만. Ctrl-C로 종료
    -m, --minutes N    앞으로 몇 분 (1~390, 기본 60). 그 전에 거래가 끝나면 끝날 때까지만
    --once             한 번만 계산하고 끝냄
    -t, -s, -p(최대 20000), -f, --seed를 함께 쓸 수 있습니다. 추세는 넣지 않습니다.
    토스 API는 지난 체결을 당일 최근 50건까지만 주므로, 최근 5거래일의 1분봉으로 시작해 실시간 체결로 1분봉을 이어 갑니다.
    개장 직후처럼 시간대마다 변동성이 달라 같은 시간대(앞뒤 15분)의 등락만 뽑고, 오르내림은 반반으로 섞습니다.
    거래가 없는 시간이면 다음 정규장 개장 직후를 계산합니다 (밤사이 갭은 빠짐).

  그림: · 는 지금까지의 종가, ● 는 현재가, ━ 는 중앙값, ▒ 는 경로의 절반이 지나는 범위, ░ 는 90%가 지나는 범위
        (현재가 위는 빨강, 아래는 파랑. NO_COLOR 환경변수나 파이프 출력이면 색 없음)

  손익은 현재가에 사서 마지막 날 종가에 판다고 보고 비용을 뺀 값입니다.
  목표가·손절가는 장중 고가·저가가 닿으면 닿은 것으로 보고, 하루에 둘 다 닿으면 손절로 셉니다.
  지난 등락의 모습이 이어진다는 가정의 참고치이지 예측이 아닙니다. 실적 발표 같은 예정된 일정은 반영하지 않습니다.

  예: toss-ticker mon NVDA
      toss-ticker mon 005930 -d 60
      toss-ticker mon NVDA -t 10 -s 5
      toss-ticker mon NVDA -tick
      toss-ticker mon 005930 -tick -m 30 -t 1 -s 1";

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
    /// 실시간 장중 계산이면 앞으로 몇 분
    pub tick: Option<usize>,
    /// 실시간으로 갱신하지 않고 한 번만
    pub once: bool,
}

pub(crate) fn count(s: &str, name: &str, lo: usize, hi: usize) -> Result<usize> {
    let n = s.replace(',', "").parse().ok().filter(|n| (lo..=hi).contains(n));
    n.ok_or_else(|| anyhow!("{name}는 {lo}~{hi} 사이의 정수입니다: {s}"))
}

/// lo 초과 hi 미만의 % 값
pub(crate) fn pct(s: &str, name: &str, lo: f64, hi: f64) -> Result<f64> {
    let x = s.trim().trim_end_matches('%').parse().ok().filter(|&x: &f64| x > lo && x < hi);
    x.ok_or_else(|| anyhow!("{name}는 {lo}보다 크고 {hi}보다 작은 숫자(%)입니다: {s}"))
}

fn parse_drift(s: &str) -> Result<Drift> {
    Ok(if s == "hist" { Drift::History } else { Drift::Annual(pct(s, "--drift(또는 hist)", -100.0, 1000.0)?) })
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
        model: Model::Garch,
        seed: 1,
        tick: None,
        once: false,
    };
    let mut tick = false;
    let mut minutes = None;
    // -tick과 함께 쓸 수 없는 옵션을 적었는지
    let mut daily_only: Option<&str> = None;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"));
        if matches!(a.as_str(), "-n" | "--days" | "-d" | "--hold" | "--drift" | "--normal") {
            daily_only = Some(a);
        }
        match a.as_str() {
            "-tick" | "--tick" => tick = true,
            "--once" => o.once = true,
            "-m" | "--minutes" => minutes = Some(count(value()?, "--minutes", 1, MAX_MINUTES)?),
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
            "--drift" => o.drift = parse_drift(value()?)?,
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
    if tick {
        if let Some(a) = daily_only {
            bail!("{a}는 -tick과 함께 쓸 수 없습니다. 앞으로의 기간은 -m 60처럼 분으로 적어 주세요");
        }
        if o.symbols.len() > 1 {
            bail!("-tick은 한 종목만 됩니다: {}", o.symbols.join(" "));
        }
        if o.paths > MAX_TICK_PATHS {
            bail!("-tick에서 --paths는 {MAX_TICK_PATHS}까지입니다");
        }
        o.tick = Some(minutes.unwrap_or(DEFAULT_MINUTES));
    } else if minutes.is_some() {
        bail!("--minutes는 -tick과 함께 씁니다 (예: mon NVDA -tick -m 30)");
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
        assert_eq!((o.drift, o.model, o.target, o.stop), (Drift::Annual(0.0), Model::Garch, None, None));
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
    fn tick_options() {
        let o = parse("mon nvda -tick").unwrap().unwrap();
        assert_eq!((o.tick, o.once, o.paths), (Some(60), false, 10_000));
        let o = parse("mon nvda --tick -m 30 -t 1 -s 0.5 --once").unwrap().unwrap();
        assert_eq!((o.tick, o.once, o.target, o.stop), (Some(30), true, Some(1.0), Some(0.5)));
        assert_eq!(parse("mon nvda").unwrap().unwrap().tick, None);
        for s in ["NVDA AAPL -tick", "NVDA -tick -d 5", "NVDA --drift 1 -tick", "NVDA -m 30", "NVDA -tick -p 50000"] {
            assert!(parse(&format!("mon {s}")).is_err(), "{s}");
        }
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
