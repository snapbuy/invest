//! 키 입력: 터미널에서 한 글자씩 받아 할 일([`Key`])로 바꾼다
//!
//! 여기서는 주문을 보내지 않는다. 취소는 확인 화면에서 `y`를 누른 [`Key::Cancel`]만 `status.rs`가 보낸다.

use std::io::{IsTerminal, Read};

use serde_json::Value;
use tokio::sync::mpsc;
use tossinvest_tui::tty::RawMode;

use super::board::Board;

/// 키 하나를 처리한 뒤 할 일
#[derive(Debug, PartialEq)]
pub enum Key {
    /// 화면만 다시 그린다
    Redraw,
    /// 확인을 받은 취소 요청을 보낸다
    Cancel(Vec<Value>),
    /// REST로 다시 조회한다
    Refresh,
    Quit,
}

/// 키 하나를 입력 칸·확인 화면에 반영한다
pub fn press(b: &mut Board, k: u8) -> Key {
    if !b.pending_cancel.is_empty() {
        let orders = std::mem::take(&mut b.pending_cancel);
        if matches!(k, b'y' | b'Y') {
            return Key::Cancel(orders);
        }
        b.notice = "취소하지 않았습니다".into();
        return Key::Redraw;
    }
    match k {
        b'0'..=b'9' | b' ' | b',' => b.input.push(k as char),
        b'a' | b'A' => b.input = "a".into(),
        0x7f | 0x08 => {
            b.input.pop();
        }
        0x1b => b.input.clear(),
        b'\n' | b'\r' => {
            let input = std::mem::take(&mut b.input);
            match b.pick(&input) {
                Ok(v) => {
                    b.notice.clear();
                    b.pending_cancel = v;
                }
                Err(e) => b.notice = e,
            }
        }
        b'r' | b'R' => return Key::Refresh,
        b'q' | b'Q' => return Key::Quit,
        _ => {}
    }
    Key::Redraw
}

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

pub async fn recv_key(rx: &mut Option<mpsc::UnboundedReceiver<u8>>) -> Option<u8> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{ev, order};
    use super::*;

    fn board() -> Board {
        let mut b = Board::default();
        b.apply(&ev("PENDING", order("o1", "AAPL", "PENDING", "0", "2026-12-18T09:00:00")), "t");
        b
    }

    fn keys(b: &mut Board, s: &str) -> Key {
        s.bytes().map(|k| press(b, k)).last().unwrap()
    }

    #[test]
    fn cancel_needs_a_number_enter_and_y() {
        let mut b = board();
        assert_eq!(keys(&mut b, "1y"), Key::Redraw, "Enter 전에는 확인 화면이 아님");
        assert_eq!(keys(&mut b, "\r"), Key::Redraw);
        assert_eq!(b.pending_cancel.len(), 1);
        let Key::Cancel(orders) = press(&mut b, b'y') else { panic!("y는 취소") };
        assert_eq!(orders[0]["orderId"], "o1");
        assert!(b.pending_cancel.is_empty());
        assert_eq!(press(&mut b, b'y'), Key::Redraw, "한 번 보낸 확인은 다시 쓰지 않음");
    }

    #[test]
    fn any_other_key_drops_the_confirmation() {
        for k in [b'n', b'q', b'r', b'\r', b' ', 0x1b] {
            let mut b = board();
            keys(&mut b, "a\r");
            assert_eq!(press(&mut b, k), Key::Redraw, "{k}");
            assert!(b.pending_cancel.is_empty());
            assert_eq!(b.notice, "취소하지 않았습니다");
        }
    }

    #[test]
    fn editing_and_other_keys() {
        let mut b = board();
        keys(&mut b, "12\x7f");
        assert_eq!(b.input, "1");
        keys(&mut b, "\x1b9\r");
        assert!(b.pending_cancel.is_empty() && b.notice.contains("9번"), "{}", b.notice);
        assert_eq!(press(&mut b, b'r'), Key::Refresh);
        assert_eq!(press(&mut b, b'q'), Key::Quit);
    }
}
