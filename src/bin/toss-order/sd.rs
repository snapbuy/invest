//! `sd [기간] <종목> <수량> [-p 가격]`: 지정가 매수 + 체결 후 σ 익절 매도(OTO) 조건주문

use anyhow::{anyhow, bail, Result};
use tossinvest_core::symbol::{is_kr, normalize_code};

use crate::{
    api::{client_order_id, Api},
    cli::{decimal, expire_date, today_kst, Args, USAGE},
    cond::{build_oto, place_oto},
    price::{fmt_price, take_profit_price, tick},
    sigma::{fee_pct, fetch_sigma, parse_tp, sigma_days, TpSpec},
};

/// σ 값만 보는 명령 (주문 없음)은 toss-ticker로 옮겼다
const SD_VIEW_HINT: &str = "toss-ticker sd";

/// 인증 전에 종목·수량이 있는지만 본다
pub fn check_args(a: &Args) -> Result<()> {
    match &a.positional[..] {
        [] => bail!("종목이 필요합니다: toss-order sd <종목> <수량> [-p 가격]\n\n{USAGE}"),
        [symbol] => bail!(
            "수량이 필요합니다: toss-order sd <종목> <수량> [-p 가격]\n  σ 값만 보기는 toss-ticker로 옮겼습니다: {SD_VIEW_HINT} {symbol}"
        ),
        _ => Ok(()),
    }
}

/// `sd [기간] <종목> <수량> [-p 가격]`: 지정가(기본 현재가) 매수 + 체결 후 σ 익절 매도(OTO) 조건주문을 낸다.
/// σ 값만 보려면 `toss-ticker sd <종목>`
pub async fn sd(api: &mut Api, a: &Args) -> Result<()> {
    let symbol = normalize_code(a.positional.first().ok_or_else(|| anyhow!("종목이 필요합니다\n\n{USAGE}"))?);
    if a.positional.len() > 2 {
        bail!("인자가 너무 많습니다: {:?} (sd <종목> [수량] [-p 가격])", &a.positional[2..]);
    }
    if a.amount.is_some() || a.tif.is_some() || a.market || a.base.is_some() {
        bail!("sd에는 --amount·--tif·--market·--base를 쓸 수 없습니다 (지정가 수량 매수만, 토스 OTO는 지정가 전용)");
    }
    let k = match a.take_profit.as_deref().map(parse_tp).transpose()? {
        None => 1.0,
        Some(TpSpec::Sigma(k)) => k,
        Some(TpSpec::Pct(_)) => bail!("sd의 --take-profit은 σ 배수만 받습니다 (예: 1.5sigma)"),
    };
    let kr = is_kr(&symbol);
    let currency = if kr { "KRW" } else { "USD" };
    let fee = fee_pct(a.fee.as_deref(), kr)?;
    // 주문 입력(수량·가격)은 일봉을 받기 전에 확인
    let price_arg = a.price.as_deref().map(|p| decimal(p, "가격")).transpose()?;
    let qty = match a.positional.get(1) {
        Some(q) => decimal(q, "수량")?,
        None => {
            bail!("수량이 필요합니다: toss-order sd <종목> <수량> [-p 가격]\n  σ 값만 보려면: {SD_VIEW_HINT} {symbol}")
        }
    };
    if qty.contains('.') {
        bail!("sd 매수는 정수 수량만 가능합니다 (조건주문)");
    }
    let expire = expire_date(a.expire.as_deref(), today_kst())?;

    let s = fetch_sigma(api, &symbol, k, fee, sigma_days(a)?).await?;
    println!("{}", s.detail(&symbol));

    let price = match price_arg {
        Some(p) => p,
        None => {
            let v = api.get("/api/v1/prices", &[("symbols", &symbol)], None).await?;
            let last: f64 = v[0]["lastPrice"]
                .as_str()
                .and_then(|p| p.replace(',', "").parse().ok())
                .filter(|p: &f64| *p > 0.0)
                .ok_or_else(|| anyhow!("{symbol} 현재가를 받지 못했습니다. -p 가격으로 매수가를 지정하세요"))?;
            let t = tick(last, kr);
            fmt_price((last / t).round() * t, kr)
        }
    };
    let tp = take_profit_price(price.parse()?, s.rate(), kr);
    let src = if a.price.is_some() { "지정가" } else { "현재가" };
    println!("  {src} {price} {currency}에 사면 → {tp} {currency}에 자동 매도 ({})", s.label());

    let args = Args {
        positional: vec![symbol, qty],
        price: Some(price),
        take_profit: Some(format!("{k}sigma")),
        tif: None,
        ..a.clone()
    };
    let (body, summary) = build_oto(&args, &client_order_id(), &expire, Some(&s))?;
    place_oto(api, &args, body, summary).await
}
