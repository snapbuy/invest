//! `toss-ticker risk`: 계좌 쏠림 점검의 옵션과 화면

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::cluster::MIN_CORR;
use tossinvest_analytics::concentration::{by_sector, effective_count, GROUP_LIMIT, STOCK_LIMIT};
use tossinvest_core::finance::Sector;
use tossinvest_core::symbol::fmt_price;

use crate::montecarlo::account::{whose, won};
use crate::montecarlo::{count, pct};
use crate::text::{pad, rpad, short, vis_w};

const DEFAULT_DAYS: usize = 250;
const MIN_DAYS: usize = 60;
const MAX_DAYS: usize = 2000;
/// 종목 표에 따로 보일 최대 종목 수
const MAX_ROWS: usize = 20;
const NAME_W: usize = 26;
/// 묶음에 든 종목 이름을 적는 폭
const MEMBERS_W: usize = 46;

pub const USAGE: &str = "\
사용법: toss-ticker risk [옵션]

  내 토스·키움 계좌를 합쳐 돈이 한쪽에 몰려 있는지 점검합니다. 종목, 업종, 함께 움직이는 종목 묶음, 통화마다
  계좌의 몇 %인지 보여 주고 한도를 넘은 것을 맨 위에 알립니다. 조회만 하고 주문은 하지 않습니다.

  옵션:
    -s, --stock PCT    종목 하나의 한도 (계좌의 %, 기본 25). 여러 종목을 담은 ETF·ETN에는 적용하지 않음
    -g, --group PCT    한 업종이나 함께 움직이는 묶음의 한도 (계좌의 %, 기본 40)
    -d, --days N       함께 움직이는지 볼 과거 거래일 (60~2000, 기본 250 ≈ 1년)
    --no-cash          현금을 빼고 보유 종목만으로 비중 계산
    --toss             토스 계좌만
    --kiwoom           키움 계좌만 (일봉과 환율은 토스에서 받으므로 토스 키도 필요)
    --account N        토스 계좌 하나만 (accountSeq)

  함께 움직이는 묶음은 하루 등락의 상관계수가 평균 0.5 이상인 종목들입니다 (toss-ticker corl과 같은 기준).
  한도는 흔히 쓰는 어림값이며 넘었다고 꼭 팔아야 한다는 뜻은 아닙니다.
  키움은 실전투자 키(KIWOOM_REAL_APP_KEY·KIWOOM_REAL_SECRET_KEY)가 있을 때만 합칩니다.

  예: toss-ticker risk
      toss-ticker risk -s 20 -g 30
      toss-ticker risk --no-cash";

#[derive(Clone, Debug, PartialEq)]
pub struct Opts {
    /// 종목 하나의 한도 (%)
    pub stock: f64,
    /// 업종·묶음의 한도 (%)
    pub group: f64,
    pub days: usize,
    pub cash: bool,
    pub toss: bool,
    pub kiwoom: bool,
    pub account: Option<i64>,
}

pub fn is_cmd(cmd: &str) -> bool {
    matches!(cmd, "risk" | "--risk")
}

/// args[0]은 "risk". 도움말이면 Ok(None)
pub fn parse_args(args: &[String]) -> Result<Option<Opts>> {
    let mut o = Opts {
        stock: STOCK_LIMIT,
        group: GROUP_LIMIT,
        days: DEFAULT_DAYS,
        cash: true,
        toss: true,
        kiwoom: true,
        account: None,
    };
    let (mut only_toss, mut only_kiwoom) = (false, false);
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| anyhow!("{a} 값이 필요합니다\n\n{USAGE}"));
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "-s" | "--stock" => o.stock = pct(value()?, "--stock", 0.0, 100.0)?,
            "-g" | "--group" => o.group = pct(value()?, "--group", 0.0, 100.0)?,
            "-d" | "--days" => o.days = count(value()?, "--days", MIN_DAYS, MAX_DAYS)?,
            "--no-cash" => o.cash = false,
            "--toss" => only_toss = true,
            "--kiwoom" => only_kiwoom = true,
            "--account" => {
                let v = value()?;
                o.account = Some(v.parse().map_err(|_| anyhow!("--account는 숫자(accountSeq)입니다: {v}"))?);
            }
            s if s.starts_with('-') => bail!("risk에서 쓸 수 없는 옵션: {s}\n\n{USAGE}"),
            s => bail!("risk는 보유 종목 전체를 점검하므로 종목을 적지 않습니다: {s}\n\n{USAGE}"),
        }
    }
    only_toss |= o.account.is_some();
    if only_toss && only_kiwoom {
        bail!("--kiwoom은 --toss나 --account(토스 계좌)와 함께 쓸 수 없습니다");
    }
    (o.toss, o.kiwoom) = (!only_kiwoom, !only_toss);
    Ok(Some(o))
}

pub struct Holding {
    pub name: String,
    /// 평가금액(원)
    pub value: f64,
    pub usd: bool,
    pub sector: Sector,
}

/// 함께 움직이는 종목들
pub struct Group {
    /// [`Report::holdings`]의 번호
    pub members: Vec<usize>,
    /// 종목끼리의 상관계수 평균
    pub corr: f64,
}

/// 상관계수를 계산한 결과
pub struct Moves {
    /// 2종목 이상인 묶음
    pub groups: Vec<Group>,
    /// 계산에 쓴 거래일 수와 기간
    pub samples: usize,
    pub from: String,
    pub to: String,
}

pub struct Report {
    /// 합친 계좌 수
    pub toss: usize,
    pub kiwoom: usize,
    pub holdings: Vec<Holding>,
    /// 원화로 바꾼 현금
    pub krw_cash: f64,
    pub usd_cash: f64,
    pub rate: Option<f64>,
    /// 종목이 하나뿐이거나 일봉이 모자라 계산하지 못했으면 None
    pub moves: Option<Moves>,
    pub notes: Vec<String>,
}

fn sector_name(s: &Sector) -> &str {
    match s {
        Sector::Industry(n) => n,
        Sector::Fund => "ETF·ETN",
        Sector::Unknown => "업종 모름",
    }
}

pub fn render(r: &Report, o: &Opts, color: bool) -> String {
    let (dim, bold, warn, rst) = if color { ("\x1b[2m", "\x1b[1m", "\x1b[1;33m", "\x1b[0m") } else { ("", "", "", "") };
    let hs = &r.holdings;
    let stocks: f64 = hs.iter().map(|h| h.value).sum();
    let cash = r.krw_cash + r.usd_cash;
    let total = stocks + cash;
    let share = |v: f64| v / total * 100.0;
    let weight = |v: f64| format!("{:.1}%", share(v));
    let sum = |m: &[usize]| m.iter().map(|&i| hs[i].value).sum::<f64>();
    // 금액이 큰 종목부터 적고, 폭을 넘으면 몇 종목인지로 줄인다
    let members = |m: &[usize], w: usize| {
        let mut m = m.to_vec();
        m.sort_by(|&a, &b| hs[b].value.total_cmp(&hs[a].value));
        let mut out = String::new();
        for (k, &i) in m.iter().enumerate() {
            let next = if k == 0 { short(&hs[i].name, w) } else { format!("{out}, {}", hs[i].name) };
            if vis_w(&next) > w {
                return format!("{out} 외 {}", m.len() - k);
            }
            out = next;
        }
        out
    };

    let mut out = format!("{bold}{}{rst} · 쏠림 점검\n", whose(r.toss, r.kiwoom));
    let mut parts = vec![format!("종목 {}개", hs.len())];
    if cash != 0.0 {
        parts.push(format!("현금 {} ({})", won(cash), weight(cash)));
    }
    if let Some(r) = r.rate {
        parts.push(format!("환율 {}원", fmt_price(r, false)));
    }
    out += &format!("지금 {bold}{}{rst}  {dim}{}{rst}\n\n", won(total), parts.join(" · "));

    let sectors = by_sector(&hs.iter().map(|h| (h.value, h.sector.clone())).collect::<Vec<_>>());
    let groups: &[Group] = r.moves.as_ref().map_or(&[], |m| &m.groups);
    let over_stock = |h: &Holding| h.sector != Sector::Fund && share(h.value) > o.stock;
    let over_group = |v: f64| share(v) > o.group;
    let over_sector = |s: &Sector, v: f64| matches!(s, Sector::Industry(_)) && over_group(v);

    // 한도를 넘은 것
    let mut alerts = Vec::new();
    let excess = |v: f64, limit: f64| format!("한도 {limit}%보다 {} 많음", won(v - total * limit / 100.0));
    let mut order: Vec<usize> = (0..hs.len()).collect();
    order.sort_by(|&a, &b| hs[b].value.total_cmp(&hs[a].value));
    for h in order.iter().map(|&i| &hs[i]).filter(|h| over_stock(h)) {
        alerts.push(format!("종목  {} {}, {}", h.name, weight(h.value), excess(h.value, o.stock)));
    }
    for s in sectors.iter().filter(|s| over_sector(&s.sector, s.value)) {
        alerts.push(format!("업종  {} {}, {}", sector_name(&s.sector), weight(s.value), excess(s.value, o.group)));
    }
    for m in groups.iter().map(|g| &g.members).filter(|m| over_group(sum(m))) {
        alerts.push(format!("묶음  {} {}, {}", members(m, MEMBERS_W), weight(sum(m)), excess(sum(m), o.group)));
    }
    if alerts.is_empty() {
        out += &format!("한도를 넘은 것이 없습니다 {dim}(종목 {}%, 업종·묶음 {}%){rst}\n", o.stock, o.group);
    } else {
        out += &format!("{warn}한도를 넘은 것 {}개{rst}\n", alerts.len());
        for a in alerts {
            out += &format!("  {warn}!{rst} {a}\n");
        }
    }

    // 몇 종목에 나눈 셈인지
    if let Some(n) = effective_count(&hs.iter().map(|h| h.value).collect::<Vec<_>>()).filter(|_| hs.len() > 1) {
        out += &format!("\n{}종목이지만 금액으로 보면 {bold}{n:.1}종목{rst}에 똑같이 나눈 것과 같습니다.", hs.len());
        if !groups.is_empty() {
            let alone = (0..hs.len()).filter(|i| !groups.iter().any(|g| g.members.contains(i)));
            let bets: Vec<f64> = groups.iter().map(|g| sum(&g.members)).chain(alone.map(|i| hs[i].value)).collect();
            if let Some(n) = effective_count(&bets) {
                out += &format!(" 함께 움직이는 묶음을 하나로 세면 {bold}{n:.1}개{rst}입니다.");
            }
        }
        out.push('\n');
    }

    // 비중은 색을 입히기 전에 폭을 맞춘다
    let paint = |text: String, over: bool| if over { format!("{warn}{text}{rst}") } else { text };
    let head = |name: &str, last: &str| {
        format!("\n{dim}{}{}{}  {last}{rst}\n", pad(name, NAME_W), rpad("금액", 16), rpad("비중", 8))
    };
    let row = |name: &str, v: f64, over: bool, last: &str| {
        let name = pad(&short(name, NAME_W), NAME_W);
        format!("{name}{}{}  {last}\n", rpad(&won(v), 16), paint(rpad(&weight(v), 8), over))
    };

    out += &head("종목", "업종");
    let shown = if hs.len() > MAX_ROWS { MAX_ROWS - 1 } else { hs.len() };
    for h in order[..shown].iter().map(|&i| &hs[i]) {
        out += &row(&h.name, h.value, over_stock(h), sector_name(&h.sector));
    }
    let rest = &order[shown..];
    if !rest.is_empty() {
        out += &row(&format!("나머지 {}종목", rest.len()), sum(rest), rest.iter().any(|&i| over_stock(&hs[i])), "");
    }

    out += &head("업종", "종목");
    for s in &sectors {
        let over = over_sector(&s.sector, s.value);
        out += &row(sector_name(&s.sector), s.value, over, &members(&s.members, MEMBERS_W));
    }

    if let Some(m) = &r.moves {
        out += &head("함께 움직이는 묶음", "종목");
        for g in groups {
            let v = sum(&g.members);
            out += &row(&format!("평균 상관계수 {:.2}", g.corr), v, over_group(v), &members(&g.members, MEMBERS_W));
        }
        if groups.is_empty() {
            out += &format!("평균 상관계수 {MIN_CORR} 이상으로 묶이는 종목이 없습니다.\n");
        }
        out += &format!("{dim}{}~{}, {}거래일의 하루 등락{rst}\n", m.from, m.to, m.samples);
    }

    let usd: f64 = hs.iter().filter(|h| h.usd).map(|h| h.value).sum::<f64>() + r.usd_cash;
    out += &head("통화", "");
    out += &row("원화", total - usd, false, "");
    let fx = if usd > 0.0 {
        format!("환율이 10% 내리면 계좌가 {:.1}% 줄어듦", share(usd) / 10.0)
    } else {
        String::new()
    };
    out += &row("달러", usd, false, &format!("{dim}{fx}{rst}"));

    out.push('\n');
    for n in &r.notes {
        out += &format!("※ {n}\n");
    }
    let base = if o.cash { "현금을 더한 계좌 전체" } else { "현금을 뺀 보유 종목" };
    out += &format!(
        "{dim}비중은 {base}에서 차지하는 몫입니다. ETF 안에 든 종목은 나눠 보지 않으므로 종목·업종 비중이 실제보다 작을 수 있습니다.\n\
         한도는 어림값이며 넘었다고 꼭 팔아야 한다는 뜻은 아닙니다.{rst}\n"
    );
    out.lines().map(|l| format!("{}\n", l.trim_end())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Option<Opts>> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn options() {
        assert!(is_cmd("risk") && !is_cmd("RISK"));
        let o = parse("risk").unwrap().unwrap();
        assert_eq!((o.stock, o.group, o.days, o.cash, o.toss, o.kiwoom), (25.0, 40.0, 250, true, true, true));
        let o = parse("risk -s 20% -g 30 -d 120 --no-cash --account 2").unwrap().unwrap();
        assert_eq!((o.stock, o.group, o.days, o.cash), (20.0, 30.0, 120, false));
        assert_eq!((o.toss, o.kiwoom, o.account), (true, false, Some(2)));
        assert_eq!(parse("risk --help").unwrap(), None);
        for bad in ["NVDA", "-s", "-s 0", "-g 100", "-g nan", "-d 59", "-x", "--toss --kiwoom", "--kiwoom --account 1"]
        {
            assert!(parse(&format!("risk {bad}")).is_err(), "{bad}");
        }
    }

    fn holding(name: &str, value: f64, usd: bool, sector: Sector) -> Holding {
        Holding { name: name.into(), value, usd, sector }
    }

    fn report() -> Report {
        let chips = || Sector::Industry("반도체와반도체장비".into());
        Report {
            toss: 1,
            kiwoom: 1,
            holdings: vec![
                holding("KODEX 200", 300e4, false, Sector::Fund),
                holding("삼성전자", 200e4, false, chips()),
                holding("엔비디아", 260e4, true, chips()),
                holding("오라클", 90e4, true, Sector::Unknown),
            ],
            krw_cash: 100e4,
            usd_cash: 50e4,
            rate: Some(1400.0),
            moves: Some(Moves {
                groups: vec![Group { members: vec![0, 1], corr: 0.81 }],
                samples: 240,
                from: "2026-01-05".into(),
                to: "2026-12-30".into(),
            }),
            notes: vec!["알림".into()],
        }
    }

    #[test]
    fn reports_what_is_over_the_limit() {
        // 전체 1,000만원. ETF는 30%여도 종목 한도에 걸리지 않는다
        let s = render(&report(), &parse("risk").unwrap().unwrap(), false);
        let alerts: Vec<&str> = s.lines().filter(|l| l.starts_with("  !")).collect();
        assert_eq!(
            alerts,
            [
                "  ! 종목  엔비디아 26.0%, 한도 25%보다 100,000원 많음",
                "  ! 업종  반도체와반도체장비 46.0%, 한도 40%보다 600,000원 많음",
                "  ! 묶음  KODEX 200, 삼성전자 50.0%, 한도 40%보다 1,000,000원 많음",
            ]
        );
        let row = |name: &str| s.lines().rfind(|l| l.starts_with(name)).unwrap();
        assert!(row("달러").contains("4,000,000원") && row("달러").contains("계좌가 4.0% 줄어듦"), "{s}");
        assert!(row("원화").contains("60.0%") && row("업종 모름").contains("오라클"), "{s}");
        // 850² ÷ (300² + 200² + 260² + 90²), 묶으면 850² ÷ (500² + 260² + 90²)
        assert!(s.contains("3.5종목") && s.contains("2.2개"), "{s}");
        assert!(s.contains("※ 알림") && !s.contains('\x1b'), "{s}");
    }

    #[test]
    fn nothing_over_the_limit_and_no_correlation() {
        let r = Report { moves: None, ..report() };
        let s = render(&r, &parse("risk -s 30 -g 50").unwrap().unwrap(), true);
        assert!(s.contains("한도를 넘은 것이 없습니다") && !s.contains("묶음이") && !s.contains("상관계수"), "{s}");
    }

    #[test]
    fn many_long_names_fit() {
        let mut r = report();
        r.holdings = (0..30)
            .map(|k| holding(&format!("이름이 아주 긴 보유 종목 이름 {k}호"), 1e8, false, Sector::Fund))
            .collect();
        r.moves.as_mut().unwrap().groups[0].members = (0..30).collect();
        let s = render(&r, &parse("risk").unwrap().unwrap(), false);
        assert!(s.contains("나머지 11종목") && s.contains(" 외 29"), "{s}");
        for l in s.lines().filter(|l| !l.ends_with("습니다.") && !l.ends_with("입니다.")) {
            assert!(vis_w(l) <= 108, "{}: {l}", vis_w(l));
        }
    }
}
