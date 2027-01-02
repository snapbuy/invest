//! `toss-ticker mon` 화면: 앞으로의 가격 범위 그림, 날짜별 가격 표, 손익 요약

use tossinvest_analytics::montecarlo::intraday::Forecast;
use tossinvest_analytics::montecarlo::{quantile, tail_mean, Band, Drift, Model, Sim};
use tossinvest_analytics::prob::multiple;
use tossinvest_core::candle::Candle;
use tossinvest_core::symbol::{fmt_price, with_commas};

use super::{Opts, BLUE, RED};
use crate::text::{pad, rpad};

const MAX_WIDTH: usize = 100;

pub struct View {
    pub width: usize,
    /// 그림 줄 수
    pub height: usize,
    pub krw: bool,
    pub color: bool,
    /// 왕복 비용(%)
    pub fee: f64,
}

/// 화면에 담을 내용. 며칠짜리와 몇 분짜리가 같은 그림과 표를 쓴다
struct Scene<'a> {
    heading: String,
    /// 현재가 옆 설명
    info: String,
    /// 그 아래 한 줄. 비어 있으면 쓰지 않음
    note: String,
    /// 지금까지의 종가 (마지막이 현재가)
    closes: &'a [f64],
    /// "거래일" 또는 "분"
    unit: &'a str,
    /// 그림 오른쪽 아래의 끝 시점
    end: String,
    /// "지금 사서" 또는 "개장 때 사서"
    buy: &'a str,
    /// 손익률 소수 자릿수
    digits: usize,
    target: Option<f64>,
    stop: Option<f64>,
}

/// 날짜 사이는 직선으로 이은 백분위
fn band_at(bands: &[Band], day: f64) -> Band {
    let i = (day.floor() as usize).min(bands.len() - 1);
    let j = (i + 1).min(bands.len() - 1);
    std::array::from_fn(|k| bands[i][k] + (bands[j][k] - bands[i][k]) * day.fract())
}

/// 왼쪽은 지금까지의 종가, 오른쪽은 앞으로의 가격 범위. 가로 눈금은 양쪽이 같다. `here`는 지금 값 옆에 붙일 이름
pub(super) fn fan(closes: &[f64], bands: &[Band], end: &str, here: &str, v: &View) -> String {
    let (dim, bold, rst) = if v.color { ("\x1b[2m", "\x1b[1m", "\x1b[0m") } else { ("", "", "") };
    let now = closes[closes.len() - 1];
    let hold = bands.len() - 1;
    let label_w = bands[hold].iter().map(|b| fmt_price(b * now, v.krw).len()).max().unwrap_or(6);
    // 왼쪽 여백 2 + 오른쪽 " ◀ 가격 현재가"와 줄 끝 1칸
    let pw = v.width.min(MAX_WIDTH).saturating_sub(label_w + 14).max(30);
    // 앞으로에 그림의 2/3를 주고, 하루가 너무 넓어지지 않게 한 칸 폭을 제한
    let future = (pw * 2 / 3).min(hold * 6);
    let per_day = future as f64 / hold as f64;
    let past = (pw / 3).min(((closes.len() - 1) as f64 * per_day) as usize);
    let price_back = |cols: usize| {
        let back = (cols as f64 / per_day).round() as usize;
        closes[closes.len() - 1 - back.min(closes.len() - 1)] / now
    };
    let history: Vec<f64> = (0..past).map(|x| price_back(past - x)).collect();
    let all = || history.iter().copied().chain(bands.iter().flat_map(|b| [b[0], b[4]]));
    let (lo, hi) = (all().fold(1.0, f64::min), all().fold(1.0, f64::max));
    let h = v.height.max(6);
    // 현재가를 줄 한가운데에 맞춘다. 줄 경계에 걸리면 현재가 근처의 중앙값이 두 줄을 오가며 끊겨 보임
    let rows = (h - 1) as f64;
    let (up, down) = (hi - 1.0, 1.0 - lo);
    // 변동이 전혀 없던 종목도 그릴 수 있게 아주 작은 값을 더함
    let base = (up / (up + down + 1e-9) * rows).round().clamp(1.0, rows - 1.0);
    let unit = (up / base).max(down / (rows - base)).max(1e-9);
    let row = |m: f64| ((base + (1.0 - m) / unit).round().max(0.0) as usize).min(h - 1);
    let mut cells = vec![vec![' '; past + future + 1]; h];
    for (x, &m) in history.iter().enumerate() {
        cells[row(m)][x] = '·';
    }
    let now_row = row(1.0);
    for c in 0..=future {
        let b = band_at(bands, c as f64 / per_day).map(row);
        for (r, line) in cells.iter_mut().enumerate() {
            line[past + c] = if r == b[2] {
                '━'
            } else if (b[3]..=b[1]).contains(&r) {
                '▒'
            } else if (b[4]..=b[0]).contains(&r) {
                '░'
            } else {
                ' '
            };
        }
    }
    cells[now_row][past] = '●';
    let labels = [bands[hold][4], bands[hold][2], bands[hold][0]].map(|m| (row(m), m));
    let mut out = String::new();
    for (r, line) in cells.iter().enumerate() {
        let side = if r < now_row {
            RED
        } else if r > now_row {
            BLUE
        } else {
            ""
        };
        let (a, b) = line.split_at(past);
        let text = |s: &[char]| s.iter().collect::<String>();
        let col = if v.color { side } else { "" };
        if r == now_row {
            // 현재가 줄은 점, 선, 가격을 모두 굵게. 중앙값이 같은 줄이어도 현재가를 적는다 (중앙값은 아래 표에)
            out += &format!("  {dim}{}{rst}{bold}{} ◀ {} {here}{rst}\n", text(a), text(b), fmt_price(now, v.krw));
            continue;
        }
        out += &format!("  {dim}{}{rst}{col}{}{rst}", text(a), text(b));
        if let Some((_, m)) = labels.iter().rev().find(|(at, _)| *at == r) {
            out += &format!(" {}", fmt_price(m * now, v.krw));
        }
        out.truncate(out.trim_end().len());
        out.push('\n');
    }
    out += &format!(
        "  {dim}{}{rst}{bold}▲ 현재{rst}{dim}{}{rst}\n",
        " ".repeat(past),
        rpad(end, (future + 1).saturating_sub(6).max(12))
    );
    out
}

/// 표에 보일 날짜: 기간의 1/4, 1/2, 전체
pub(super) fn checkpoints(hold: usize) -> Vec<usize> {
    let mut v = vec![hold.div_ceil(4), hold.div_ceil(2), hold];
    v.dedup();
    v
}

pub fn render(title: &str, cs: &[Candle], sim: &Sim, o: &Opts, v: &View) -> String {
    let model = match o.model {
        Model::Garch if sim.ahead.is_some() => "등락을 예상 변동성에 맞춰 다시 뽑음",
        Model::Bootstrap | Model::Garch => "등락을 무작위로 다시 뽑음",
        Model::Normal => "변동성의 정규분포",
    };
    let annual = (sim.mu * 252.0).exp_m1() * 100.0;
    let drift = match o.drift {
        Drift::Annual(0.0) => "추세 없음".to_string(),
        Drift::Annual(p) => format!("추세 연 {p:+}%"),
        Drift::History => format!("과거 평균 추세(연 {annual:+.0}%)"),
    };
    let garch = match sim.ahead {
        Some(a) => {
            let how = match a / sim.sigma {
                x if x > 1.1 => "보다 큼, 범위를 넓힘",
                x if x < 0.9 => "보다 작음, 범위를 좁힘",
                _ => "와 비슷함",
            };
            format!(
                "예상 변동성(GARCH) 하루 {:.2}% · 최근 {}거래일의 {:.2}%{how}",
                a * 100.0,
                sim.samples,
                sim.sigma * 100.0
            )
        }
        None if o.model == Model::Garch => "일봉이 모자라거나 거래가 뜸해 변동성은 예상하지 못함".to_string(),
        None => String::new(),
    };
    let sigma =
        if sim.ahead.is_some() { String::new() } else { format!(" (하루 변동성 {:.2}%)", sim.sigma * 100.0) };
    let closes: Vec<f64> = cs.iter().map(|c| c.c).collect();
    let scene = Scene {
        heading: format!("{title}\n앞으로 {}거래일 몬테카를로 시뮬레이션", o.hold),
        info: format!("최근 {}거래일 {model}{sigma} · {drift}", sim.samples),
        note: garch,
        closes: &closes,
        unit: "거래일",
        end: format!("{}거래일 뒤", o.hold),
        buy: "지금 사서",
        digits: 1,
        target: o.target,
        stop: o.stop,
    };
    draw(&scene, sim, v)
}

/// `-tick` 화면. `closes`는 최근 1분 종가(마지막이 현재가), `asked`는 요청한 분
pub fn render_minutes(title: &str, closes: &[f64], f: &Forecast, asked: usize, o: &Opts, v: &View) -> String {
    let n = f.minutes;
    let when = match (f.next_open, n < asked) {
        (true, _) => format!("다음 개장 뒤 {n}분"),
        (false, true) => format!("거래가 끝날 때까지 {n}분"),
        (false, false) => format!("앞으로 {n}분"),
    };
    let scene = Scene {
        heading: format!("{title}\n{when} 몬테카를로 시뮬레이션"),
        info: format!("같은 시간대의 1분 등락을 무작위로 뽑음 ({n}분 변동성 {:.2}%)", f.sim.sigma * 100.0),
        note: String::new(),
        closes,
        unit: "분",
        end: format!("{}{n}분 뒤", if f.next_open { "개장 " } else { "" }),
        buy: if f.next_open { "개장 때 현재가에 사서" } else { "지금 사서" },
        digits: 2,
        target: o.target,
        stop: o.stop,
    };
    let mut out = draw(&scene, &f.sim, v);
    if f.next_open {
        out += "지금은 거래가 없어 다음 정규장 개장 직후로 계산했습니다. 밤사이 갭은 들어 있지 않습니다.\n";
    }
    out
}

fn draw(s: &Scene, sim: &Sim, v: &View) -> String {
    let (dim, bold, rst) = if v.color { ("\x1b[2m", "\x1b[1m", "\x1b[0m") } else { ("", "", "") };
    let now = s.closes[s.closes.len() - 1];
    let hold = sim.bands.len() - 1;
    let zero = 0.5 / 10f64.powi(s.digits as i32);
    let price = |m: f64| fmt_price(m * now, v.krw);
    // 비용을 뺀 손익률(%)
    let net = |m: f64| (m / (1.0 + v.fee / 100.0) - 1.0) * 100.0;
    let signed = |x: f64| {
        let col = if !v.color || x.abs() < zero {
            ""
        } else if x > 0.0 {
            RED
        } else {
            BLUE
        };
        // 반올림해서 0이면 부호를 붙이지 않음
        let t = if x.abs() < zero { format!("{:.1$}%", 0.0, s.digits) } else { format!("{x:+.0$}%", s.digits) };
        format!("{col}{t}{}", if col.is_empty() { "" } else { rst })
    };
    let paths = with_commas(&sim.finals.len().to_string()).unwrap_or_default();
    let (name, what) = s.heading.split_once('\n').unwrap_or((&s.heading, ""));
    let mut out = format!("{bold}{name}{rst} · {what}\n");
    out += &format!("현재가 {bold}{}{rst}  {dim}경로 {paths}개 · {}{rst}\n", price(1.0), s.info);
    if !s.note.is_empty() {
        out += &format!("{dim}{}{rst}\n", s.note);
    }
    out.push('\n');
    out += &fan(s.closes, &sim.bands, &s.end, "현재가", v);
    out += &format!("  {dim}· 지금까지의 종가  ● 현재가  ━ 중앙값  ▒ 경로의 50%  ░ 경로의 90%{rst}\n\n");

    let days = checkpoints(hold);
    let head: String = days.iter().map(|d| rpad(&format!("{d}{} 뒤", s.unit), 22)).collect();
    out += &format!("{dim}{}{head}{rst}\n", pad("가격 (현재가 대비)", 20));
    for (k, name) in [(4, "상위 5%"), (3, "상위 25%"), (2, "중앙값"), (1, "하위 25%"), (0, "하위 5%")] {
        out += &pad(name, 20);
        for &d in &days {
            let m = sim.bands[d][k];
            out += &rpad(&format!("{} {}", price(m), rpad(&signed((m - 1.0) * 100.0), 8)), 22);
        }
        out.push('\n');
    }

    let n = sim.finals.len() as f64;
    let even = 1.0 + v.fee / 100.0;
    let win = sim.finals.iter().filter(|&&m| m > even).count() as f64 / n * 100.0;
    let mean = sim.finals.iter().sum::<f64>() / n;
    let line = |name: &str, value: String, note: &str| format!("{}{value}  {dim}{note}{rst}\n", pad(name, 20));
    out += &format!("\n{dim}{} {hold}{} 뒤에 팔 때 (왕복 비용 {}% 뺌){rst}\n", s.buy, s.unit, v.fee);
    out += &line("이익일 확률", format!("{bold}{win:.1}%{rst}"), "");
    out += &line("평균 손익", signed(net(mean)), "");
    out += &line("나쁜 5%의 경계", signed(net(quantile(&sim.finals, 0.05))), "20번 중 1번은 이보다 나쁨 (95% VaR)");
    out += &line("나쁜 5%의 평균", signed(net(tail_mean(&sim.finals, 0.05))), "그 경우들의 평균 손익 (CVaR)");
    out += &line(
        "도중 최대 낙폭",
        signed(-quantile(&sim.drawdowns, 0.5) * 100.0),
        &format!("고점 대비, 중앙값. 나쁜 5%는 -{:.1$}% 이상", quantile(&sim.drawdowns, 0.95) * 100.0, s.digits),
    );

    if s.target.is_some() || s.stop.is_some() {
        let rate = |c: usize| format!("{bold}{:.1}%{rst}", c as f64 / n * 100.0);
        let both = s.target.is_some() && s.stop.is_some();
        let first = if both { "먼저 닿을 확률" } else { "닿을 확률" };
        out += &format!("\n{dim}{hold}{} 안에 {first} (장중 고가·저가 기준){rst}\n", s.unit);
        if let Some(t) = s.target {
            let name = format!("목표 +{t}%");
            out += &line(&name, rate(sim.touch.target), &format!("목표가 {}", price(multiple(t, v.fee))));
        }
        if let Some(cut) = s.stop {
            let name = format!("손절 -{cut}%");
            out += &line(&name, rate(sim.touch.stop), &format!("손절가 {}", price(multiple(-cut, v.fee))));
        }
        out += &line(if both { "둘 다 안 닿음" } else { "안 닿음" }, rate(sim.touch.neither), "");
    }
    out += &format!("\n{dim}지난 등락의 모습이 이어진다는 가정의 참고치이며 예측이 아닙니다.{rst}\n");
    // 설명이 없는 줄 끝의 공백 정리
    out.lines().map(|l| format!("{}\n", l.trim_end())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::montecarlo::parse_args;
    use crate::text::vis_w;
    use tossinvest_analytics::montecarlo::{simulate, Params, Touch};

    fn screen(args: &str, flat: bool, color: bool, width: usize) -> String {
        screen_of(251, args, flat, color, width)
    }

    fn screen_of(bars: usize, args: &str, flat: bool, color: bool, width: usize) -> String {
        let mut c = 70_000.0;
        let cs: Vec<Candle> = (0..bars)
            .map(|i| {
                if !flat {
                    c *= if i % 2 == 0 { 1.02 } else { 0.981 };
                }
                Candle { ts: format!("d{i}"), o: c, h: c * 1.01, l: c * 0.99, c, v: 1.0 }
            })
            .collect();
        let args: Vec<String> = args.split_whitespace().map(String::from).collect();
        let o = parse_args(&args).unwrap().unwrap();
        let v = View { width, height: 14, krw: true, color, fee: 0.23 };
        let p = Params {
            days: o.hold,
            paths: 2000,
            past: o.days,
            model: o.model,
            drift: o.drift,
            target: o.target.map(|t| multiple(t, v.fee)),
            stop: o.stop.map(|s| multiple(-s, v.fee)),
            seed: o.seed,
        };
        render("삼성전자 005930", &cs, &simulate(&cs, &p).unwrap(), &o, &v)
    }

    #[test]
    fn shows_chart_table_and_touch() {
        let s = screen("mon 005930 -t 10 -s 5", false, false, 100);
        assert!(!s.contains('\x1b'));
        for t in
            ["경로 2,000개", "추세 없음", "━", "▒", "░", "5거래일 뒤", "이익일 확률", "먼저 닿을 확률", "목표 +10%"]
        {
            assert!(s.contains(t), "{t}\n{s}");
        }
        let s = screen("mon 005930 -s 5", false, false, 100);
        assert!(s.contains("거래일 안에 닿을 확률") && !s.contains("목표가"), "{s}");
        assert!(!screen("mon 005930", false, false, 100).contains("닿을 확률"));
    }

    #[test]
    fn says_how_volatility_was_forecast() {
        let s = screen_of(751, "mon 005930", false, false, 80);
        assert!(s.contains("예상 변동성(GARCH) 하루 ") && s.contains("예상 변동성에 맞춰 다시 뽑음"), "{s}");
        assert!(s.lines().filter(|l| l.contains("GARCH")).all(|l| vis_w(l) <= 80), "{s}");
        assert!(screen("mon 005930", false, false, 80).contains("변동성은 예상하지 못함"));
        let s = screen_of(751, "mon 005930 --normal", false, false, 80);
        assert!(!s.contains("GARCH") && !s.contains("예상하지 못함"), "{s}");
    }

    #[test]
    fn fits_width_for_any_horizon() {
        for hold in [1, 2, 3, 20, 250] {
            for width in [80, 100, 200] {
                let s = screen(&format!("mon 005930 -d {hold}"), false, true, width);
                for l in s.lines().filter(|l| !l.contains("경로 2,000개")) {
                    assert!(vis_w(l) <= 100.min(width.max(88)), "{hold} {width}: {l}");
                }
            }
        }
    }

    #[test]
    fn minutes_screen_says_what_it_covers() {
        let o = parse_args(&["mon", "NVDA", "-tick", "-t", "1", "-s", "1"].map(String::from)).unwrap().unwrap();
        let bands: Vec<Band> =
            (0..=30).map(|i| [-2.0, -1.0, 0.0, 1.0, 2.0].map(|z| 1.0 + z * 0.0002 * i as f64)).collect();
        let sim = Sim {
            finals: (0..1000).map(|i| 0.99 + i as f64 * 0.00002).collect(),
            drawdowns: vec![0.004; 1000],
            touch: Touch { target: 200, stop: 300, neither: 500 },
            samples: 1950,
            sigma: 0.005,
            mu: 0.0,
            ahead: None,
            bands,
        };
        let closes: Vec<f64> = (0..60).map(|i| 180.0 + (i % 7) as f64 * 0.1).collect();
        let v = View { width: 100, height: 8, krw: false, color: false, fee: 0.2 };
        let show = |minutes, next_open, asked| {
            render_minutes("NVDA", &closes, &Forecast { sim: sim.clone(), minutes, next_open }, asked, &o, &v)
        };
        let s = show(30, false, 30);
        assert!(s.contains("앞으로 30분") && s.contains("30분 안에 먼저 닿을 확률") && s.contains("+0.60%"), "{s}");
        assert!(show(30, false, 60).contains("거래가 끝날 때까지 30분"));
        let s = show(30, true, 30);
        assert!(s.contains("다음 개장 뒤 30분") && s.contains("개장 30분 뒤") && s.contains("밤사이 갭"), "{s}");
        assert!(s.lines().all(|l| vis_w(l) <= 100), "{s}");
    }

    #[test]
    fn current_price_is_bold_in_chart() {
        let s = screen("mon 005930", false, true, 100);
        let l = s.lines().find(|l| l.contains('◀')).unwrap();
        let bold = l.split("\x1b[1m").nth(1).unwrap();
        assert!(bold.starts_with('●') && bold.contains("현재가\x1b[0m"), "{l}");
        // 현재가는 그림에 한 번만, 색이 없어도 보임
        assert_eq!(screen("mon 005930 --drift 300 -d 250", false, false, 100).matches('◀').count(), 1);
    }

    #[test]
    fn flat_price_does_not_panic() {
        assert!(screen("mon 005930", true, false, 80).contains("70,000"));
    }

    #[test]
    fn checkpoints_have_no_duplicates() {
        assert_eq!(checkpoints(20), [5, 10, 20]);
        assert_eq!(checkpoints(1), [1]);
        assert_eq!(checkpoints(2), [1, 2]);
    }
}
