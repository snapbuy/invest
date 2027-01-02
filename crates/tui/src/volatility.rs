//! `toss-ticker vol`: 시장 변동성 한 화면의 옵션과 그리기
//!
//! 위에는 VIX가 최근 1년 범위의 어디인지 막대로, 아래에는 지수마다 변동성(기본 20일) 추이를 선으로 그린다.
//! 색은 평온 초록·주의 노랑·불안 빨강이고, 색이 없어도 읽히게 단계를 글자로도 적는다.

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::volatility::{rank, Level, Zones, HISTORY, VIX, WINDOW, YEAR};

use tossinvest_core::symbol::fmt_price;

use crate::braille;
use crate::text::{pad, rpad, vis_w};

const MONTH: usize = 21;
const WINDOWS: std::ops::RangeInclusive<usize> = 5..=HISTORY;
/// 지금과 견줄 과거 시점 (거래일)
const AGO: usize = 20;
/// 변동성을 예상할 앞으로의 거래일 수. 20거래일 뒤까지로 검증했다
pub const AHEAD: usize = 20;
const MAX_WIDTH: usize = 100;
/// 그림 오른쪽 눈금 글자 폭
const LABEL_W: usize = 12;

pub const USAGE: &str = "\
사용법: toss-ticker vol [-d 일 | -m 월 | -y 년] [--once]

  지금 시장이 평소보다 얼마나 흔들리는지 한 화면으로 보여 주고 10초마다 갱신합니다. Ctrl-C로 끝냅니다.
  토스 키 없이 됩니다 (네이버 증권 기준).

  VIX       미국 공포지수(S&P 500 옵션에 담긴 앞으로 30일의 예상 변동성, 15분 지연)와 최근 1년 중 위치
            20 미만 평온, 20~30 주의, 30 이상 불안
  코스피·나스닥
            하루 등락의 표준편차를 1년치로 환산한 변동성(%)의 최근 1년 추이. 오늘 장중 등락도 들어갑니다
            '앞으로' 줄은 최근 6년 등락에 맞춘 GARCH 모형으로 예상한 앞으로 20거래일의 변동성 (기간 옵션과 무관)
            최근 3년의 상위 25%부터 주의, 상위 10%부터 불안

  기간      코스피·나스닥 변동성을 며칠 치 등락으로 계산할지 (기본 20거래일, 5거래일~3년)
            짧으면 최근 변화에 빠르게, 길면 천천히 움직입니다. 1년보다 길면 추이도 그만큼 길게 보입니다
    -d, --days N     N거래일. 숫자만 써도 같음 (vol 60 = vol -d 60 = 60일 변동성)
    -m, --months N   N개월 (한 달 = 21거래일)
    -y, --years N    N년 (1년 = 252거래일)

  --once    한 번만 그리고 끝냄 (파이프 출력이면 자동)

  색: 평온 초록, 주의 노랑, 불안 빨강 (NO_COLOR 환경변수나 파이프 출력이면 색 없음)

  예: toss-ticker vol
      toss-ticker vol 60
      toss-ticker vol -m 3
      toss-ticker vol -y 1";

#[derive(Debug, PartialEq)]
pub struct Opts {
    /// 변동성을 계산할 거래일 수
    pub window: usize,
    /// 화면에 쓸 기간 이름 ("60일", "3개월")
    pub label: String,
    /// 한 번만 그리고 끝냄
    pub once: bool,
}

pub fn is_cmd(cmd: &str) -> bool {
    matches!(cmd, "vol" | "--vol")
}

/// 기간 옵션 → (단위의 거래일 수, 단위 이름)
pub(crate) fn period_unit(option: &str) -> Option<(usize, &'static str)> {
    match option {
        "-d" | "-n" | "--days" => Some((1, "일")), // -n은 다른 명령과 같은 이름
        "-m" | "--months" => Some((MONTH, "개월")),
        "-y" | "--years" => Some((YEAR, "년")),
        _ => None,
    }
}

/// args[0]은 "vol". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut picked: Option<(usize, String)> = None;
    let mut once = false;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"));
        let (v, unit, name) = match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "--once" => {
                once = true;
                continue;
            }
            _ if a.bytes().all(|b| b.is_ascii_digit()) => (a, 1, "일"),
            _ => match period_unit(a) {
                Some((unit, name)) => (value()?, unit, name),
                None => bail!("알 수 없는 옵션: {a}\n\n{USAGE}"),
            },
        };
        if picked.is_some() {
            bail!("기간은 하나만 지정하세요\n\n{USAGE}");
        }
        let n: usize = v.parse().map_err(|_| anyhow!("기간은 숫자로 적어 주세요 (예: -m 3): {v}"))?;
        let window = n.checked_mul(unit).filter(|d| WINDOWS.contains(d)).ok_or_else(|| {
            anyhow!("기간은 {}거래일부터 3년({}거래일, 36개월)까지입니다", WINDOWS.start(), WINDOWS.end())
        })?;
        picked = Some((window, format!("{n}{name}")));
    }
    let (window, label) = picked.unwrap_or_else(|| (WINDOW, format!("{WINDOW}일")));
    Ok(Some(Opts { window, label, once }))
}

/// VIX 자료
pub struct Vix {
    pub now: f64,
    pub prev: Option<f64>,
    /// 최근 1년 종가 (현재값 포함)
    pub year: Vec<f64>,
    /// 현재값의 시점 설명
    pub at: String,
}

/// 지수의 현재 시세
pub struct Now {
    pub price: f64,
    pub prev: Option<f64>,
    /// GARCH로 예상한 앞으로 [`AHEAD`]거래일의 변동성(연 %). 일봉이 모자라면 None
    pub ahead: Option<f64>,
    /// 시점 설명
    pub at: String,
}

pub struct View {
    pub width: usize,
    /// 지수 그림 하나의 줄 수
    pub height: usize,
    pub color: bool,
}

const LEVELS: [(Level, &str, &str); 3] =
    [(Level::Calm, "평온", "\x1b[32m"), (Level::Caution, "주의", "\x1b[33m"), (Level::Alert, "불안", "\x1b[31m")];

struct Style {
    color: bool,
    dim: &'static str,
    bold: &'static str,
    rst: &'static str,
}

impl Style {
    fn new(color: bool) -> Self {
        let (dim, bold, rst) = if color { ("\x1b[2m", "\x1b[1m", "\x1b[0m") } else { ("", "", "") };
        Self { color, dim, bold, rst }
    }

    fn of(&self, l: Level) -> (&'static str, &'static str) {
        let (_, name, code) = LEVELS.iter().find(|x| x.0 == l).copied().unwrap_or(LEVELS[0]);
        (name, if self.color { code } else { "" })
    }

    fn badge(&self, l: Level) -> String {
        let (name, col) = self.of(l);
        format!("{col}{}● {name}{}", self.bold, self.rst)
    }
}

fn plot_width(v: &View) -> usize {
    v.width.min(MAX_WIDTH).saturating_sub(LABEL_W + 3).max(30)
}

/// 막대에서 칸이 어느 단계인지. 색이 없어도 구분되게 글자도 다르다
fn zone_char(l: Level) -> char {
    match l {
        Level::Calm => '░',
        Level::Caution => '▒',
        Level::Alert => '▓',
    }
}

pub fn render_vix(x: &Vix, v: &View) -> String {
    let st = Style::new(v.color);
    let Style { dim, bold, rst, .. } = st;
    let change = x
        .prev
        .filter(|p| *p > 0.0)
        .map(|p| format!("  전일 대비 {:+.2} ({:+.1}%)", x.now - p, (x.now / p - 1.0) * 100.0))
        .unwrap_or_default();
    let mut out = format!(
        "{bold}VIX{rst} 미국 공포지수  {bold}{:.2}{rst}  {}{change}  {dim}{}{rst}\n",
        x.now,
        st.badge(VIX.level(x.now)),
        x.at
    );
    let lo = x.year.iter().copied().fold(x.now, f64::min);
    let hi = x.year.iter().copied().fold(x.now, f64::max);
    let w = plot_width(v);
    let span = (hi - lo).max(1e-9);
    let col_of = |p: f64| (((p - lo) / span) * (w - 1) as f64).round() as usize;
    let now = col_of(x.now);
    out += "  ";
    for c in 0..w {
        let l = VIX.level(lo + span * c as f64 / (w - 1) as f64);
        let (_, col) = st.of(l);
        if c == now {
            out += &format!("{bold}◆{rst}");
        } else {
            out += &format!("{col}{}{}", zone_char(l), if col.is_empty() { "" } else { rst });
        }
    }
    out.push('\n');
    // 눈금: 양 끝을 먼저 놓고, 단계 경계는 자리가 있을 때만
    let mut scale = vec![' '; w];
    let (left, right) = (format!("최저 {lo:.1}"), format!("최고 {hi:.1}"));
    let (lw, rw) = (vis_w(&left), vis_w(&right));
    for z in [VIX.caution, VIX.alert] {
        let t = format!("{z:.0}");
        if z > lo && z < hi {
            let at = col_of(z);
            if at > lw && at + t.len() + rw < w {
                for (i, ch) in t.chars().enumerate() {
                    scale[at + i] = ch;
                }
            }
        }
    }
    let mid: String = scale[lw..w - rw].iter().collect();
    out += &format!("  {dim}{left}{mid}{right}{rst}\n");
    out += &format!("  최근 1년의 {:.0}%보다 높음\n", rank(&x.year, x.now));
    out
}

/// 지수 하나. `series`는 날짜별 변동성(오래된 날이 먼저), 그림에는 최근 1년(기간이 더 길면 그만큼)만 쓴다
pub fn render_index(name: &str, x: &Now, series: &[(String, f64)], o: &Opts, v: &View) -> Result<String> {
    let st = Style::new(v.color);
    let Style { dim, bold, rst, .. } = st;
    let all: Vec<f64> = series.iter().map(|x| x.1).collect();
    let past = &all[all.len().saturating_sub(HISTORY)..];
    let zones = Zones::from_history(past).ok_or_else(|| anyhow!("일봉이 모자라 변동성을 비교할 수 없음"))?;
    let now = all[all.len() - 1];
    let mut out = format!(
        "{bold}{name}{rst} {} 변동성  {bold}연 {now:.1}%{rst}  {}  {dim}하루 ±{:.2}%{}{rst}\n",
        o.label,
        st.badge(zones.level(now)),
        now / (YEAR as f64).sqrt(),
        all.len().checked_sub(AGO + 1).map(|i| format!(" · {AGO}거래일 전 연 {:.1}%", all[i])).unwrap_or_default(),
    );
    let change = x.prev.filter(|p| *p > 0.0).map(|p| format!("  전일 대비 {:+.2}%", (x.price / p - 1.0) * 100.0));
    out += &format!("  지수 {}{}  {dim}{}{rst}\n", fmt_price(x.price, false), change.unwrap_or_default(), x.at);
    if let Some(a) = x.ahead {
        let how = match a / now {
            r if r > 1.1 => "지금보다 높음",
            r if r < 0.9 => "지금보다 낮음",
            _ => "지금과 비슷함",
        };
        out += &format!("  앞으로 {AHEAD}거래일 예상 {bold}연 {a:.1}%{rst}  {dim}{how} (GARCH){rst}\n");
    }
    let years = if past.len() == HISTORY { "3년".to_string() } else { format!("{}거래일", past.len()) };
    let Zones { caution, alert } = zones;
    out += &format!(
        "  최근 {years}의 {:.0}%보다 높음  {dim}({caution:.0}%부터 주의, {alert:.0}%부터 불안){rst}\n",
        rank(past, now)
    );

    let w = plot_width(v);
    let h = v.height.max(3);
    let shown = &series[series.len().saturating_sub(o.window.max(YEAR))..];
    let values = squeeze(shown.iter().map(|x| x.1).collect(), w * 2);
    // 바닥은 0. 최저값을 바닥에 두면 작은 변화도 커 보인다
    let hi = values.iter().copied().fold(zones.alert, f64::max) * 1.02;
    let row = |p: f64| h - 1 - ((p / hi * h as f64) as usize).min(h - 1);
    let (cells, _) = braille::line(&values, 0.0, hi, w, h);
    let (now_row, caution, alert) = (row(now), row(zones.caution), row(zones.alert));
    for (r, line) in cells.iter().enumerate() {
        let (_, col) = st.of(zones.level(hi * ((h - 1 - r) as f64 + 0.5) / h as f64));
        let guide = if r == caution || r == alert { '┈' } else { ' ' };
        out += "  ";
        for &ch in line {
            match (ch, guide) {
                (' ', ' ') => out.push(' '),
                (' ', g) => out += &format!("{dim}{g}{rst}"),
                (ch, _) => out += &format!("{col}{ch}{}", if col.is_empty() { "" } else { rst }),
            }
        }
        let label = if r == now_row {
            format!("{bold}◀ {now:.1}%{rst}")
        } else if r == alert {
            format!("{dim}불안 {:.0}%{rst}", zones.alert)
        } else if r == caution {
            format!("{dim}주의 {:.0}%{rst}", zones.caution)
        } else if r == h - 1 {
            format!("{dim}0%{rst}")
        } else {
            String::new()
        };
        out += &format!(" {label}");
        out.truncate(out.trim_end().len());
        out.push('\n');
    }
    let (from, to) = (&shown[0].0, &shown[shown.len() - 1].0);
    out += &format!("  {dim}{}{}{rst}\n", pad(from, w / 2), rpad(to, w - w / 2));
    Ok(out)
}

/// 값이 `max`개보다 많으면 이웃끼리 묶어 평균
fn squeeze(values: Vec<f64>, max: usize) -> Vec<f64> {
    if values.len() <= max {
        return values;
    }
    let k = values.len().div_ceil(max);
    // 마지막 묶음이 꽉 차도록 뒤에서부터
    let mut out: Vec<f64> = values.rchunks(k).map(|g| g.iter().sum::<f64>() / g.len() as f64).collect();
    out.reverse();
    out
}

pub fn footer(color: bool) -> String {
    let Style { dim, rst, .. } = Style::new(color);
    format!("{dim}VIX와 '앞으로' 줄은 예상, 나머지는 지나간 등락입니다. 크기만 재고 방향은 모릅니다.{rst}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    fn opts(window: usize) -> Opts {
        Opts { window, label: format!("{window}일"), once: false }
    }

    fn now() -> Now {
        Now { price: 5139.09, prev: Some(5246.43), ahead: Some(18.2), at: "2026-12-28 종가".into() }
    }

    fn view(width: usize, color: bool) -> View {
        View { width, height: 8, color }
    }

    fn vix(now: f64) -> Vix {
        let year = (0..252).map(|i| 14.0 + (i % 23) as f64).chain([now]).collect();
        Vix { now, prev: Some(16.0), year, at: "2026-12-24 종가".into() }
    }

    fn series(n: usize, last: f64) -> Vec<(String, f64)> {
        let mut v: Vec<_> = (0..n).map(|i| (format!("d{i:09}"), 10.0 + (i % 40) as f64)).collect();
        v[n - 1].1 = last;
        v
    }

    #[test]
    fn args() {
        assert!(is_cmd("vol") && !is_cmd("VOL"));
        for (args, window, label) in [
            ("vol", 20, "20일"),
            ("vol 60", 60, "60일"),
            ("vol -d 60", 60, "60일"),
            ("vol -n 60", 60, "60일"),
            ("vol -m 3", 63, "3개월"),
            ("vol -m 36", 756, "36개월"),
            ("vol --years 2", 504, "2년"),
        ] {
            assert_eq!(parse(args).unwrap(), Some(Opts { window, label: label.into(), once: false }), "{args}");
        }
        assert_eq!(parse("vol --once -m 3").unwrap(), Some(Opts { window: 63, label: "3개월".into(), once: true }));
        assert_eq!(parse("vol --help").unwrap(), None);
        for bad in [
            "vol -d",
            "vol -m x",
            "vol -d 4",
            "vol 757",
            "vol -y 4",
            "vol -y 0",
            "vol -m 99999999999999999999",
            "vol -m 3 -y 1",
            "vol 60 90",
            "vol NVDA",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn vix_level_and_marker() {
        for (now, name) in [(14.0, "평온"), (20.0, "주의"), (45.0, "불안")] {
            let s = render_vix(&vix(now), &view(90, false));
            assert!(s.contains(name) && s.matches('◆').count() == 1, "{s}");
        }
        let s = render_vix(&vix(14.0), &view(90, false));
        assert!(s.lines().nth(1).unwrap().starts_with("  ◆░"), "{s}");
        assert!(
            s.contains("최저 14.0") && s.contains(" 20 ") && s.contains(" 30 ") && s.contains("-2.00 (-12.5%)"),
            "{s}"
        );
        // 1년 내내 같은 값이어도 그린다
        let flat = Vix { now: 15.0, prev: None, year: vec![15.0; 5], at: String::new() };
        assert!(render_vix(&flat, &view(20, false)).contains('◆'));
    }

    #[test]
    fn index_level_follows_history() {
        for (last, name) in [(12.0, "● 평온"), (42.0, "● 주의"), (60.0, "● 불안")] {
            let s = render_index("코스피", &now(), &series(900, last), &opts(60), &view(90, false)).unwrap();
            assert!(s.contains("코스피 60일 변동성"), "{s}");
            assert!(s.contains("지수 5,139.09  전일 대비 -2.05%  2026-12-28 종가"), "{s}");
            assert!(s.contains(name) && s.contains(&format!("◀ {last:.1}%")) && s.contains("최근 3년의"), "{s}");
        }
        assert!(render_index("코스피", &now(), &series(100, 12.0), &opts(60), &view(90, false))
            .unwrap()
            .contains("최근 100거래일의"));
        assert!(render_index("코스피", &now(), &series(30, 12.0), &opts(60), &view(90, false)).is_err());
    }

    #[test]
    fn colors_and_width() {
        for width in [60, 80, 200] {
            for days in [20, 252, 756] {
                let s = render_index("나스닥", &now(), &series(900, 60.0), &opts(days), &view(width, true)).unwrap();
                assert!(s.contains("\x1b[31m") && s.contains("\x1b[32m"), "{s}");
                for l in s.lines().skip(2) {
                    assert!(vis_w(l) <= width.min(MAX_WIDTH), "{width} {days}: {l}");
                }
            }
        }
        assert!(!render_index("나스닥", &now(), &series(900, 60.0), &opts(60), &view(80, false))
            .unwrap()
            .contains('\x1b'));
    }

    #[test]
    fn squeeze_keeps_latest_group_full() {
        assert_eq!(squeeze(vec![1.0, 2.0, 4.0, 6.0, 8.0], 3), [1.0, 3.0, 7.0]);
        assert_eq!(squeeze(vec![1.0, 2.0], 2), [1.0, 2.0]);
    }
}
