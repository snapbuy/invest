//! 모든 주문 CLI가 똑같이 지켜야 하는 규칙 (`docs/order-safety.md`)을 모의 서버로 확인한다.
//! `toss-order`·`kiwoom-order`·`hantu-order`가 [`Cli`]만 구현하고 아래 세 함수를 부른다. 규칙을 바꾸면 여기 한 곳만 고친다.
//!
//! - [`check_all`]: 전송 함수 하나의 기록·판정·차단
//! - [`check_commands`]: 사용자가 실행하는 명령 전체 (조회 → 확인 → 전송). 명령마다 같은 시나리오를 돌린다
//! - [`check_source`]: 위 두 검사를 피해 가는 전송 경로나 명령이 새로 생기지 않았는지
//!
//! 주문·취소 명령을 새로 만들면 그 CLI의 [`Cli::COMMANDS`]에 넣는다. 빠뜨리면 [`check_source`]가 실패한다.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use futures_util::future::join_all;
use serde_json::json;
use tossinvest_core::order_lookup::Lookup;
use tossinvest_core::order_safety::{submit, Action, Intent, Journal, Outcome, Record, State};

use crate::mock_http::{MockServer, Reply};

/// 테스트의 요청 시간 제한. 모의 서버의 늦은 응답은 이보다 길다
// Windows는 닫힌 포트에도 2초쯤 다시 접속해 보고 나서 거절로 알려 준다
pub const TIMEOUT: Duration = Duration::from_millis(if cfg!(windows) { 3000 } else { 300 });
/// 명령 전체를 돌릴 때의 요청 시간 제한. 시간 초과는 시험하지 않으므로 느린 컴퓨터에서도 걸리지 않게 넉넉히 둔다
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// 사용자가 실행하는 주문·취소 명령 하나
pub struct Command {
    /// 실패 메시지에 쓰는 이름이자 [`Cli::run`]이 받는 값
    pub name: &'static str,
    /// 확인을 받는 함수. 같은 함수를 거치는 명령이 여럿이면 이름이 같다
    pub entry: &'static str,
    /// 기록에 남는 종목
    pub symbol: &'static str,
    /// 내는 주문의 방향 (보내는 순서). 하나라도 불명 주문이 남아 있으면 시작하지 않는다
    pub actions: &'static [Action],
    /// 실패하면 확인을 묻기 전에 멈춰야 하는 조회 (모의 서버 키)
    pub essential: &'static [&'static str],
    /// 실패해도 경고만 하고 사용자에게 묻는 조회
    pub optional: &'static [&'static str],
}

pub trait Cli {
    /// 매수 요청이 가는 곳 (모의 서버 키)
    const BUY: &'static str;
    const SELL: &'static str;
    const CANCEL: &'static str;
    /// 토큰 발급 요청이 가는 곳
    const TOKEN: &'static str;
    /// 실행할 때마다 토큰을 서버에서 받는지 (아니면 저장해 둔 것을 먼저 씀)
    const FIRST_TOKEN_FROM_SERVER: bool;
    /// 주문 기록에 남는 계좌
    const ACCOUNT: Option<i64>;
    /// `src/bin` 아래 소스 폴더
    const SOURCE: &'static str;
    /// 주문·취소를 내는 모든 요청. 명령을 돌린 뒤 하나라도 나갔는지 센다
    const ORDER_KEYS: &'static [&'static str];
    const COMMANDS: &'static [Command];
    /// 모의 서버의 공통 준비 (토큰 발급 등)
    fn prepare(_: &MockServer) {}
    /// 접수 응답과 그 주문번호
    fn accepted() -> (Reply, &'static str);
    /// 증권사가 이유를 밝혀 거절한 응답
    fn rejected() -> Reply;
    /// 토큰이 무효라 처리하지 않았다는 응답
    fn auth_failed() -> Reply;
    /// 새 토큰
    fn token() -> Reply;
    /// 요청 한도를 넘었다는 응답
    fn rate_limited() -> Reply;
    /// 명령이 쓰는 모든 조회가 성공하게 준비한다
    fn lookups(s: &MockServer);
    /// 이 증권사에만 있는 '처리 여부를 알 수 없는' 응답
    fn own_unclear() -> Vec<(&'static str, Reply)>;
    /// 주문 전송 함수를 그대로 부른다 (확인 화면 다음 단계). 취소면 `qty`는 무시
    async fn send(base: &str, j: &Journal, action: Action, symbol: &str, qty: u64) -> Result<String>;
    /// 명령 전체를 돌린다. `ask`는 터미널 확인을 대신한다
    async fn run(base: &str, j: &Journal, name: &str, dry_run: bool, ask: Ask<'_>) -> Result<()>;
}

pub type Ask<'a> = &'a dyn Fn(&str) -> Result<bool>;

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("order-rules-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn nothing(_: Record) -> Result<Lookup> {
    Ok(Lookup::default())
}

fn states(j: &Journal) -> Vec<State> {
    j.records().unwrap().iter().map(|r| r.state).collect()
}

async fn setup<C: Cli>() -> (MockServer, TempDir, Journal) {
    let d = TempDir::new();
    let j = Journal::at(&d.0, "test-order", "status");
    let s = MockServer::start().await;
    C::prepare(&s);
    (s, d, j)
}

pub async fn check_all<C: Cli>() {
    accepted_is_recorded::<C>().await;
    rejected_can_be_sent_again::<C>().await;
    rate_limited_is_not_resent::<C>().await;
    only_auth_failure_is_resent_once::<C>().await;
    failed_reissue_does_not_block::<C>().await;
    unclear_is_sent_once_and_blocks::<C>().await;
    unreachable_server_does_not_block::<C>().await;
    unclear_cancel_can_be_repeated::<C>().await;
    nothing_is_sent_without_a_record::<C>().await;
}

async fn accepted_is_recorded<C: Cli>() {
    let (s, _d, j) = setup::<C>().await;
    let (reply, id) = C::accepted();
    s.on(C::BUY, [reply]);
    for n in 1..=2 {
        assert_eq!(C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap(), id);
        assert_eq!(s.count(C::BUY), n, "접수된 뒤에는 같은 주문을 또 낼 수 있음");
    }
    assert_eq!(states(&j), [State::Accepted; 2]);
    assert_eq!(j.records().unwrap()[0].body, s.requests(C::BUY)[0].json(), "보낸 본문 그대로 기록");
}

async fn rejected_can_be_sent_again<C: Cli>() {
    let (s, _d, j) = setup::<C>().await;
    s.on(C::BUY, [C::rejected(), C::accepted().0]);
    let e = format!("{:#}", C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap_err());
    assert!(e.contains("거절했습니다") && !e.contains("접수됐을 수"), "{e}");
    assert_eq!(s.count(C::BUY), 1, "거절돼도 자동으로 다시 보내지 않음");
    C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap();
    assert_eq!(states(&j), [State::Rejected, State::Accepted]);
}

async fn rate_limited_is_not_resent<C: Cli>() {
    let (s, _d, j) = setup::<C>().await;
    s.on(C::BUY, [C::rate_limited(), C::accepted().0]);
    assert!(C::send(&s.base, &j, Action::Buy, "005930", 1).await.is_err());
    assert_eq!((s.count(C::BUY), states(&j)), (1, vec![State::Rejected]));
}

async fn only_auth_failure_is_resent_once<C: Cli>() {
    let (s, _d, j) = setup::<C>().await;
    s.on(C::TOKEN, [C::token()]).on(C::BUY, [C::auth_failed(), C::accepted().0]);
    C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap();
    let sent = s.requests(C::BUY);
    assert_eq!((sent.len(), sent[0].json()), (2, sent[1].json()), "같은 본문으로 한 번 더");
    assert_eq!(states(&j), [State::Accepted], "다시 보내도 기록은 한 건");

    // 새 토큰도 막히면 그만둔다
    let (s, _d, j) = setup::<C>().await;
    s.on(C::TOKEN, [C::token()]).on(C::BUY, [C::auth_failed()]);
    assert!(C::send(&s.base, &j, Action::Buy, "005930", 1).await.is_err());
    assert_eq!((s.count(C::BUY), states(&j)), (2, vec![State::Rejected]));
}

/// 인증에서 막힌 주문은 처리되지 않았으므로, 새 토큰을 받지 못한 이유가 무엇이든 불명이 아니다
async fn failed_reissue_does_not_block<C: Cli>() {
    for (name, broken) in [("500", Reply::text(500, "점검")), ("끊김", Reply::disconnect())] {
        let (s, _d, j) = setup::<C>().await;
        s.on(C::BUY, [C::auth_failed(), C::accepted().0]);
        // 첫 토큰을 서버에서 받는 CLI와 저장해 둔 것을 쓰는 CLI가 있어, 막힌 뒤에 발급이 고장 나게 한다
        if C::FIRST_TOKEN_FROM_SERVER {
            s.on(C::TOKEN, [C::token(), broken]);
        } else {
            s.on(C::TOKEN, [broken]);
        }
        let e = format!("{:#}", C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap_err());
        assert!(e.contains("보내지 않았습니다") && !e.contains("접수됐을 수"), "{name}: {e}");
        assert_eq!((s.count(C::BUY), states(&j)), (1, vec![State::NotSent]), "{name}");
    }
}

async fn unclear_is_sent_once_and_blocks<C: Cli>() {
    let mut cases = vec![
        ("응답 없이 끊김", Reply::disconnect()),
        ("시간 초과", C::accepted().0.delayed(TIMEOUT * 4)),
        ("본문이 잘림", C::accepted().0.truncated()),
        ("502", Reply::text(502, "Bad Gateway")),
        ("해석할 수 없는 200", Reply::text(200, "<html>")),
        ("주문번호 없는 200", Reply::text(200, "{}")),
    ];
    cases.extend(C::own_unclear());
    for (name, reply) in cases {
        let (s, _d, j) = setup::<C>().await;
        s.on(C::BUY, [reply, C::accepted().0]);
        s.on(C::SELL, [C::accepted().0]);
        let e = format!("{:#}", C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap_err());
        assert!(e.contains("접수됐을 수") && e.contains("test-order resolve 1"), "{name}: {e}");
        assert!(!e.contains("거절했습니다"), "{name}: {e}");
        assert_eq!((s.count(C::BUY), states(&j)), (1, vec![State::Unknown]), "{name}: 한 번만 보냄");

        // 수량을 바꿔도 같은 종목·방향이면 보내지 않는다
        let e = format!("{:#}", C::send(&s.base, &j, Action::Buy, "005930", 2).await.unwrap_err());
        assert!(e.contains("보내지 않았습니다") && e.contains("#1"), "{name}: {e}");
        assert_eq!(s.count(C::BUY), 1, "{name}: 막힌 주문이 나감");

        // 확인을 거부하면 그대로 막혀 있고, 확인하면 풀린다
        j.resolve(&["1".into()], nothing, |_| Ok(false)).await.unwrap();
        assert!(C::send(&s.base, &j, Action::Buy, "005930", 1).await.is_err(), "{name}");
        // 다른 종목과 반대 방향은 막지 않는다
        C::send(&s.base, &j, Action::Buy, "000660", 1).await.unwrap();
        C::send(&s.base, &j, Action::Sell, "005930", 1).await.unwrap();
        j.resolve(&["1".into()], nothing, |_| Ok(true)).await.unwrap();
        C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap();
        assert_eq!(s.count(C::BUY), 3, "{name}");
    }
}

async fn unreachable_server_does_not_block<C: Cli>() {
    let (s, _d, j) = setup::<C>().await;
    s.on(C::BUY, [C::accepted().0]);
    // 아무도 듣지 않는 포트: 연결 자체가 안 되므로 주문이 나가지 않은 것이 확실하다
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let e = format!("{:#}", C::send(&format!("http://{port}"), &j, Action::Buy, "005930", 1).await.unwrap_err());
    assert!(e.contains("보내지 않았습니다") && !e.contains("접수됐을 수"), "{e}");
    C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap();
    assert_eq!(states(&j), [State::NotSent, State::Accepted]);
}

async fn unclear_cancel_can_be_repeated<C: Cli>() {
    let (s, _d, j) = setup::<C>().await;
    s.on(C::CANCEL, [Reply::disconnect(), C::accepted().0]);
    s.on(C::BUY, [C::accepted().0]);
    let e = format!("{:#}", C::send(&s.base, &j, Action::Cancel, "005930", 0).await.unwrap_err());
    assert!(e.contains("접수됐을 수") && !e.contains("resolve"), "{e}");
    assert_eq!(s.count(C::CANCEL), 1);
    C::send(&s.base, &j, Action::Cancel, "005930", 0).await.unwrap();
    C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap();
}

async fn nothing_is_sent_without_a_record<C: Cli>() {
    let (s, d, _) = setup::<C>().await;
    s.on(C::BUY, [C::accepted().0]).on(C::CANCEL, [C::accepted().0]);
    // 폴더가 있어야 할 자리에 파일이 있어 기록할 수 없음
    std::fs::write(d.0.join("file"), "").unwrap();
    let j = Journal::at(&d.0.join("file"), "test-order", "status");
    let e = format!("{:#}", C::send(&s.base, &j, Action::Buy, "005930", 1).await.unwrap_err());
    assert!(e.contains("보내지 않았습니다"), "{e}");
    assert_eq!(s.count(C::BUY), 0);
    // 취소는 위험을 줄이는 요청이라 기록하지 못해도 보낸다
    C::send(&s.base, &j, Action::Cancel, "005930", 0).await.unwrap();
}

// ───────────────────────── 명령 전체 ─────────────────────────

pub async fn check_commands<C: Cli>() {
    // 명령마다 서버와 기록 폴더가 따로라 함께 돌려도 섞이지 않는다 (키움은 호출 간격 제한이 있어 차례로 하면 느림)
    join_all(C::COMMANDS.iter().map(|c| async move {
        tokio::join!(
            nothing_is_sent_without_yes::<C>(c),
            unclear_order_stops_the_command::<C>(c),
            other_orders_do_not_stop_it::<C>(c),
            failed_lookups_are_not_ignored::<C>(c),
        )
    }))
    .await;
}

/// 명령 하나를 돌린 결과: (반환값, 확인을 물은 횟수, 나간 주문 수)
async fn go<C: Cli>(
    s: &MockServer,
    j: &Journal,
    c: &Command,
    dry_run: bool,
    answer: impl Fn() -> Result<bool>,
) -> (Result<()>, usize, usize) {
    let asked = Cell::new(0);
    let before = sent::<C>(s);
    let r = C::run(&s.base, j, c.name, dry_run, &|_| {
        asked.set(asked.get() + 1);
        answer()
    })
    .await;
    (r, asked.get(), sent::<C>(s) - before)
}

fn sent<C: Cli>(s: &MockServer) -> usize {
    C::ORDER_KEYS.iter().map(|k| s.count(k)).sum()
}

async fn ready<C: Cli>() -> (MockServer, TempDir, Journal) {
    let (s, d, j) = setup::<C>().await;
    C::lookups(&s);
    for k in C::ORDER_KEYS {
        s.on(k, [Reply::disconnect()]);
    }
    (s, d, j)
}

/// 결과를 모르는 주문을 기록에 남긴다
async fn leave_unclear<C: Cli>(j: &Journal, action: Action, symbol: &str) {
    let i =
        Intent { action, symbol: symbol.into(), account: C::ACCOUNT, summary: "앞 주문".into(), body: json!({}) };
    submit(j, &i, async { Outcome::Unknown(anyhow!("끊김")) }).await.unwrap_err();
}

async fn nothing_is_sent_without_yes<C: Cli>(c: &Command) {
    let (s, _d, j) = ready::<C>().await;
    let (r, asked, n) = go::<C>(&s, &j, c, false, || Ok(false)).await;
    assert!(r.is_ok(), "{}: 거부는 오류가 아님: {r:?}", c.name);
    assert_eq!((asked, n), (1, 0), "{}: 거부했는데 나감", c.name);

    let (r, asked, n) = go::<C>(&s, &j, c, false, || bail!("터미널이 아님")).await;
    assert!(r.is_err(), "{}", c.name);
    assert_eq!((asked, n), (1, 0), "{}: 확인을 받지 못했는데 나감", c.name);

    let (r, asked, n) = go::<C>(&s, &j, c, true, || Ok(true)).await;
    assert!(r.is_ok(), "{}: {r:?}", c.name);
    assert_eq!((asked, n), (0, 0), "{}: dry-run은 묻지도 보내지도 않음", c.name);
    assert!(states(&j).is_empty(), "{}: 보내지 않은 주문은 기록하지 않음", c.name);
}

async fn unclear_order_stops_the_command<C: Cli>(c: &Command) {
    let (s, _d, j) = ready::<C>().await;
    // 응답이 끊긴 첫 주문: 한 번만 나가고, 이어지는 주문은 내지 않고, 불명으로 남는다
    let (r, asked, n) = go::<C>(&s, &j, c, false, || Ok(true)).await;
    let e = format!("{:#}", r.unwrap_err());
    assert!(e.contains("접수됐을 수"), "{}: {e}", c.name);
    assert_eq!((asked, n, states(&j)), (1, 1, vec![State::Unknown]), "{}", c.name);
    let r = &j.records().unwrap()[0];
    assert_eq!((r.action, r.symbol.as_str(), r.account), (c.actions[0], c.symbol, C::ACCOUNT), "{}", c.name);

    // 같은 명령을 다시 실행하면 묻기도 전에 막힌다. 취소는 막지 않는다
    let cancel = c.actions == [Action::Cancel];
    let (r, asked, n) = go::<C>(&s, &j, c, false, || Ok(true)).await;
    assert!(r.is_err(), "{}", c.name);
    let want = if cancel { (1, 1) } else { (0, 0) };
    assert_eq!((asked, n), want, "{}: 불명 주문이 있을 때", c.name);

    // 여러 주문을 잇는 명령은 뒤에 낼 방향이 막혀 있어도 첫 주문부터 내지 않는다
    for a in c.actions.iter().filter(|a| **a != Action::Cancel) {
        let (s, _d, j) = ready::<C>().await;
        leave_unclear::<C>(&j, *a, c.symbol).await;
        let (r, asked, n) = go::<C>(&s, &j, c, false, || Ok(true)).await;
        let e = format!("{:#}", r.unwrap_err());
        assert!(e.contains("resolve 1"), "{} / 불명 {a:?}: {e}", c.name);
        assert_eq!((asked, n), (0, 0), "{} / 불명 {a:?}", c.name);
    }
}

async fn other_orders_do_not_stop_it<C: Cli>(c: &Command) {
    let (s, _d, j) = ready::<C>().await;
    for a in [Action::Buy, Action::Sell] {
        leave_unclear::<C>(&j, a, "000660").await;
        if !c.actions.contains(&a) {
            leave_unclear::<C>(&j, a, c.symbol).await;
        }
    }
    let (r, asked, _) = go::<C>(&s, &j, c, false, || Ok(false)).await;
    assert!(r.is_ok() && asked == 1, "{}: 다른 종목이나 반대 방향 때문에 막힘: {r:?}", c.name);
}

async fn failed_lookups_are_not_ignored<C: Cli>(c: &Command) {
    for (keys, want) in [(c.essential, 0), (c.optional, 1)] {
        for k in keys {
            let (s, _d, j) = ready::<C>().await;
            s.on(k, [Reply::text(500, "점검")]);
            let (r, asked, n) = go::<C>(&s, &j, c, false, || Ok(false)).await;
            assert!(s.count(k) > 0, "{}: {k}를 조회하지 않음 (목록이 낡음)", c.name);
            assert_eq!((r.is_err(), asked, n), (want == 0, want, 0), "{}: {k} 조회 실패: {r:?}", c.name);
        }
    }
}

// ───────────────────────── 소스 ─────────────────────────

/// 공통 규칙을 거치지 않는 경로가 생겼는지 소스에서 찾는다. 파일을 나누거나 옮겨도 그대로 쓸 수 있다
pub fn check_source<C: Cli>() {
    let mut files = Vec::new();
    read_sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bin").join(C::SOURCE), &mut files);
    let mut confirms = 0;
    for (name, code) in &files {
        // 증권사에 직접 요청하는 코드는 submit()을 부르는 파일에만 둔다
        let direct = [".request(", ".request_page(", ".post(", ".put(", ".patch(", ".delete("];
        if let Some(d) = direct.iter().find(|d| code.contains(**d)) {
            assert!(code.contains("submit("), "{name}: `{d}`로 직접 요청합니다. 주문이면 submit()을 거쳐야 합니다");
        }
        // 확인은 인자로 넘겨야 거부·미확인 시나리오를 시험할 수 있다
        assert!(!calls_confirm(code), "{name}: confirm()을 직접 부르지 말고 `ask` 인자로 받으세요");
        confirms += code.matches(",confirm)").count() + code.matches(",confirm,)").count();
    }
    // resolve도 confirm을 쓰지만 주문을 내지 않으므로 하나 뺀다
    let entries: BTreeSet<_> = C::COMMANDS.iter().map(|c| c.entry).collect();
    assert_eq!(
        confirms - 1,
        entries.len(),
        "{}: 확인을 받는 명령 수가 COMMANDS와 다릅니다. 새 명령을 COMMANDS에 넣으세요 (지금 {entries:?})",
        C::SOURCE
    );
}

fn calls_confirm(code: &str) -> bool {
    code.match_indices("confirm(").any(|(i, _)| !code[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
}

/// 테스트 파일과 `#[cfg(test)]` 뒤의 `mod tests`, 주석, 공백을 뺀 소스
fn read_sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            read_sources(&p, out);
            continue;
        }
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if !name.ends_with(".rs") || name.ends_with("tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap().replace("\r\n", "\n");
        let text = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
        let code: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
        out.push((name, code.split_whitespace().collect()));
    }
}
