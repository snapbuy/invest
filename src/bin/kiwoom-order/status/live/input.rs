//! 실시간 화면의 키: 스크롤, 새로고침, 시장 전환, 다시 접속, 종료. 주문을 보내는 키는 없다

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key {
    /// 줄 수만큼 스크롤 (아래가 +)
    Scroll(isize),
    /// 쪽 단위 스크롤 (아래가 +)
    Page(isize),
    Refresh,
    /// 실시간을 국내 ↔ 미국으로 바꾼다
    Market,
    Reconnect,
    Quit,
}

/// 바이트를 키로 바꾼다. 화살표·Page Up/Down은 여러 바이트로 온다 (`ESC [ A`, `ESC [ 5 ~`)
#[derive(Default)]
pub struct Decoder {
    esc: u8,
}

impl Decoder {
    pub fn push(&mut self, b: u8) -> Option<Key> {
        match (std::mem::take(&mut self.esc), b) {
            (_, 0x1b) => self.esc = 1,
            (1, b'[' | b'O') => self.esc = 2,
            (2, b'A') => return Some(Key::Scroll(-1)),
            (2, b'B') => return Some(Key::Scroll(1)),
            (2, b'5') => return Some(Key::Page(-1)),
            (2, b'6') => return Some(Key::Page(1)),
            (2, _) => {}
            (_, b'k') => return Some(Key::Scroll(-1)),
            (_, b'j') => return Some(Key::Scroll(1)),
            (_, b'b') => return Some(Key::Page(-1)),
            (_, b' ') => return Some(Key::Page(1)),
            (_, b'r' | b'R') => return Some(Key::Refresh),
            (_, b'm' | b'M') => return Some(Key::Market),
            (_, b'\r' | b'\n') => return Some(Key::Reconnect),
            (_, b'q' | b'Q') => return Some(Key::Quit),
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_and_letters() {
        let keys = |s: &str| {
            let mut d = Decoder::default();
            s.bytes().filter_map(|b| d.push(b)).collect::<Vec<_>>()
        };
        assert_eq!(keys("\x1b[A\x1b[B\x1bOB"), [Key::Scroll(-1), Key::Scroll(1), Key::Scroll(1)]);
        assert_eq!(keys("\x1b[5~\x1b[6~ b"), [Key::Page(-1), Key::Page(1), Key::Page(1), Key::Page(-1)]);
        assert_eq!(keys("\x1b[Crm\rq"), [Key::Refresh, Key::Market, Key::Reconnect, Key::Quit]);
        assert_eq!(keys("\x1bq"), [Key::Quit], "Esc만 눌러도 다음 키를 먹지 않음");
    }
}
