//! 실시간 화면의 키 입력: 표준입력을 한 글자씩 채널로 받는다. 키의 뜻은 각 화면이 정한다

use std::io::{IsTerminal, Read};

use tokio::sync::mpsc;

use crate::tty::RawMode;

/// 키를 한 글자씩 받는 채널. 돌려준 [`RawMode`]를 버리면 터미널 설정이 돌아온다
pub fn read_keys() -> Option<(RawMode, mpsc::UnboundedReceiver<u8>)> {
    if !std::io::stdin().is_terminal() {
        return None;
    }
    let raw = RawMode::enable()?;
    let (tx, rx) = mpsc::unbounded_channel();
    // 표준입력 읽기는 막히므로 별도 스레드 (프로그램이 끝나면 같이 끝남)
    std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        let mut stdin = std::io::stdin();
        while let Ok(n) = stdin.read(&mut buf) {
            if n == 0 {
                break;
            }
            for &c in &buf[..n] {
                if tx.send(c).is_err() {
                    return;
                }
            }
        }
    });
    Some((raw, rx))
}

/// 다음 키. 키를 받지 않는 화면(None)이면 끝나지 않는다
pub async fn recv_key(rx: &mut Option<mpsc::UnboundedReceiver<u8>>) -> Option<u8> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}
