//! 웹소켓 자리: 같은 앱키를 쓰는 프로그램끼리 서로 연결을 끊지 않게 하는 잠금 파일.
//!
//! 키움은 앱키당 웹소켓을 하나만 둔다. 같은 키로 두 번째 접속이 오면 서버가 먼저 붙은 쪽을 닫는다.
//! 주소가 다른 국내와 미국도 서로 끊으므로, 둘 다 볼 때는 한쪽만 접속한다 ([`us_first`], [`Realtime::pause`](super::Realtime::pause)).
//! 그래서 kiwoom-ticker가 실행 중이면 다른 프로그램(toss-ticker sml kr의 지수 상자)은 접속하지 않는다:
//!   - `ws.lock`: kiwoom-ticker가 실행 내내 잡는다 ([`hold_ticker_lock`]).
//!     다른 프로그램은 [`ticker_running`]으로 잠깐 확인만 하고 잡지 않는다.
//!   - `status.lock`: 실시간 `kiwoom-order status` 창 하나만 잡는다. 앱키가 kiwoom-ticker와 같으면 `ws.lock`도 잡아
//!     kiwoom-ticker와 같은 우선순위를 갖는다 ([`take_status_seat`]).
//!   - `index.lock`: 지수 상자를 키움으로 받는 프로그램 하나만 잡는다 (sml kr 창 두 개가 서로 밀어내지 않게).
//!
//! 위치: `$KIWOOM_LOCK_DIR`, 없으면 `~/.config/kiwoom`.

/// 국내·미국을 함께 볼 때 실시간을 미국에 쓸 시각인지. 평일 08:00~20:00(한국 시간, 넥스트레이드 포함 거래 시간)은
/// 국내, 나머지는 미국. `now`는 유닉스 초
pub fn us_first(now: u64) -> bool {
    let kst = now as i64 + 9 * 3600;
    let weekday = (kst.div_euclid(86_400) + 4).rem_euclid(7); // 0 = 일요일
    !((1..=5).contains(&weekday) && (8 * 3600..20 * 3600).contains(&kst.rem_euclid(86_400)))
}

fn lock_path(name: &str) -> Option<std::path::PathBuf> {
    let dir = match std::env::var_os("KIWOOM_LOCK_DIR") {
        Some(d) => std::path::PathBuf::from(d),
        None => tossinvest_core::home::home_dir()?.join(".config/kiwoom"),
    };
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(name))
}

fn open_lock(name: &str) -> Option<std::fs::File> {
    tossinvest_core::file::open_lock(&lock_path(name)?).ok()
}

/// kiwoom-ticker 시작 때 부름: 프로세스가 끝날 때까지 `ws.lock`을 잡는다.
/// 다른 프로그램이 확인하느라 잠깐 잡고 있을 수 있어서 별도 스레드에서 기다려 잡는다
pub fn hold_ticker_lock() {
    let Some(f) = open_lock("ws.lock") else { return };
    std::thread::spawn(move || {
        if f.lock().is_ok() {
            loop {
                std::thread::park(); // 잠금을 쥔 채로 프로세스 끝까지
            }
        }
    });
}

/// kiwoom-ticker가 실행 중인지 (`ws.lock`이 잡혀 있는지). 확인한 뒤 곧바로 놓는다
pub fn ticker_running() -> bool {
    let Some(f) = open_lock("ws.lock") else { return false };
    match f.try_lock() {
        Ok(()) => {
            let _ = f.unlock();
            false
        }
        Err(_) => true,
    }
}

/// 지수 상자용 자리 (`index.lock`). 얻으면 파일을 쥐고 있는 동안 내 차지, 다른 프로세스가 쥐고 있으면 None
pub fn try_index_lock() -> Option<std::fs::File> {
    let f = open_lock("index.lock")?;
    f.try_lock().ok()?;
    Some(f)
}

/// `kiwoom-order status` 실시간 연결 자리. 버리면 놓는다
pub struct StatusSeat {
    _locks: Vec<std::fs::File>,
}

/// 실시간 계좌 창의 자리를 얻는다. 누가 이미 연결을 쓰고 있으면 그 이름을 돌려준다.
/// `shares_ticker_key`: kiwoom-ticker와 같은 앱키를 쓰는지 (다른 키면 서로 끊지 않으므로 따지지 않는다).
/// 잠금 파일을 만들 수 없는 곳에서는 잠금 없이 자리를 준다
pub fn take_status_seat(shares_ticker_key: bool) -> std::result::Result<StatusSeat, &'static str> {
    let mut locks = Vec::new();
    let wanted =
        [("status.lock", "다른 kiwoom-order status 창", true), ("ws.lock", "kiwoom-ticker", shares_ticker_key)];
    for (name, who, needed) in wanted {
        let Some(f) = needed.then(|| open_lock(name)).flatten() else { continue };
        if f.try_lock().is_err() {
            return Err(who);
        }
        locks.push(f);
    }
    Ok(StatusSeat { _locks: locks })
}

/// 실시간 `kiwoom-order status` 창이 떠 있는지. 같은 키의 토큰을 쓰고 있을 수 있어 폐기 전에 확인한다
pub fn status_running() -> bool {
    open_lock("status.lock").is_some_and(|f| f.try_lock().is_err())
}
