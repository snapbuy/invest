//! sdma 인자 검증 (네트워크 없음)

use anyhow::{anyhow, bail, Result};
use tossinvest_analytics::sigma::{fee_pct, sigma_mult, SIGMA_DAYS, SIGMA_DAYS_RANGE};
use tossinvest_brokers::kiwoom::is_kr_code;

use crate::order::{check_exchange, check_symbol};

#[derive(Debug, Clone, PartialEq)]
pub struct SdmaReq {
    pub symbol: String,
    /// None이면 살 수 있는 만큼 전부
    pub qty: Option<u64>,
    pub days: usize,
    /// σ 배수
    pub k: f64,
    /// 왕복 비용 %
    pub fee: f64,
    pub exchange: String,
    pub dry_run: bool,
}

const USAGE: &str = "kiwoom-order sdma [기간] <종목> [수량|all]";

pub fn parse(args: &[String]) -> Result<SdmaReq> {
    let (mut pos, mut days, mut tp, mut fee, mut exchange, mut dry_run) = (Vec::new(), None, None, None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| anyhow!("{a} 값이 필요합니다"));
        match a.as_str() {
            "--days" => days = Some(val()?),
            "--take-profit" | "--tp" => tp = Some(val()?),
            "--fee" => fee = Some(val()?),
            "--exchange" => exchange = Some(val()?.to_uppercase()),
            "--dry-run" => dry_run = true,
            "-p" | "--price" => bail!("sdma는 시장가 매수 전용이라 {a}를 받지 않습니다"),
            f if f.starts_with('-') => bail!("알 수 없는 옵션 또는 값: {f}"),
            p => pos.push(p.to_string()),
        }
    }
    // 맨 앞 4자리 이하 숫자는 σ 산출기간 (국내 종목코드는 6자리)
    if pos.len() >= 2 && pos[0].len() <= 4 && pos[0].bytes().all(|b| b.is_ascii_digit()) {
        if days.is_some() {
            bail!("σ 산출기간을 두 번 지정했습니다 ({}와 --days)", pos[0]);
        }
        days = Some(pos.remove(0));
    }
    let days = match days {
        None => SIGMA_DAYS,
        Some(d) => d.parse().ok().filter(|d| SIGMA_DAYS_RANGE.contains(d)).ok_or_else(|| {
            anyhow!("σ 산출기간은 {}~{}거래일로 지정하세요: {d}", SIGMA_DAYS_RANGE.start(), SIGMA_DAYS_RANGE.end())
        })?,
    };
    let (symbol, qty) = match &pos[..] {
        [s] => (s, None),
        [s, q] if q.eq_ignore_ascii_case("all") => (s, None),
        [s, q] => match q.parse::<u64>() {
            Ok(n) if n > 0 && q.bytes().all(|b| b.is_ascii_digit()) => (s, Some(n)),
            _ => bail!("수량은 1 이상의 정수 또는 all이어야 합니다 (소수점 주문은 지원하지 않음): {q}"),
        },
        _ => bail!("종목이 필요합니다: {USAGE}"),
    };
    let symbol = check_symbol(symbol)?;
    let kr = is_kr_code(&symbol);
    let k = match tp {
        None => 1.0,
        Some(s) => {
            sigma_mult(&s)?.ok_or_else(|| anyhow!("sdma의 --take-profit은 σ 배수만 받습니다 (예: 1.5sigma): {s}"))?
        }
    };
    let fee = fee_pct(fee.as_deref(), kr)?;
    Ok(SdmaReq { symbol, qty, days, k, fee, exchange: check_exchange(exchange, kr)?, dry_run })
}
