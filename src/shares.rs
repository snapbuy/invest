//! `toss-ticker ns`·`cs` 실행: 네이버에서 이름과 발행주식수를, 야후에서 유통주식수를 받아 표를 출력. 옵션과 표는 `tossinvest-tui`의 `shares`

use anyhow::Result;
use futures_util::{stream, StreamExt};
use tossinvest_brokers::public::float::Session;
use tossinvest_brokers::public::naver::fetch_issued;
use tossinvest_tui::shares::{render, Kind, Line, Opts};

const CONCURRENCY: usize = 4;

pub async fn run(o: Opts) -> Result<()> {
    let http = &tossinvest_core::http::client(tossinvest_core::http::READ_TIMEOUT)?;
    let session = match o.kind {
        Kind::Floating => Some(Session::open(http).await.map_err(|e| format!("{e:#}"))),
        Kind::Issued => None,
    };
    let (o, session) = (&o, session.as_ref());
    let lines: Vec<Line> = stream::iter(&o.symbols)
        .map(|code| async move {
            let mut errs = Vec::new();
            let (mut count, kosdaq) = fetch_issued(http, code).await.unwrap_or_else(|e| {
                errs.push(format!("네이버 조회 실패: {e:#}"));
                Default::default()
            });
            if o.kind == Kind::Issued && count.issued.is_none() && errs.is_empty() {
                errs.push("발행주식수 없음".into());
            }
            match session {
                Some(Ok(s)) => match s.floating(http, code, kosdaq).await {
                    Ok(n) => count.float = Some(n),
                    Err(e) => errs.push(format!("{e:#}")),
                },
                Some(Err(e)) => errs.push(format!("유통주식수 조회 실패: {e}")),
                None => {}
            }
            Line { code: code.clone(), count, err: (!errs.is_empty()).then(|| errs.join(", ")) }
        })
        .buffered(CONCURRENCY)
        .collect()
        .await;
    print!("{}", render(&lines, o.kind));
    Ok(())
}
