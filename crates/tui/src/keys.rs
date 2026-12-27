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

// 두벌식 자모 → 같은 자리의 영문 키. 순서는 유니코드의 초성·중성·종성 순서
const INITIALS: [&str; 19] =
    ["r", "R", "s", "e", "E", "f", "a", "q", "Q", "t", "T", "d", "w", "W", "c", "z", "x", "v", "g"];
const VOWELS: [&str; 21] =
    ["k", "o", "i", "O", "j", "p", "u", "P", "h", "hk", "ho", "hl", "y", "n", "nj", "np", "nl", "b", "m", "ml", "l"];
const FINALS: [&str; 28] = [
    "", "r", "R", "rt", "s", "sw", "sg", "e", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a", "q", "qt", "t", "T",
    "d", "w", "c", "z", "x", "v", "g",
];
/// 낱자 자음 ㄱ(U+3131)~ㅎ(U+314E)
const CONSONANTS: [&str; 30] = [
    "r", "R", "rt", "s", "sw", "sg", "e", "E", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a", "q", "Q", "qt", "t",
    "T", "d", "w", "W", "c", "z", "x", "v", "g",
];

/// 한글 한 글자를 치는 데 누른 영문 키들 ("ㄱ" → "r", "브" → "qm"). 한글이 아니면 None
fn qwerty(c: char) -> Option<String> {
    let u = c as usize;
    match u {
        0x3131..=0x314E => Some(CONSONANTS[u - 0x3131].into()),
        0x314F..=0x3163 => Some(VOWELS[u - 0x314F].into()),
        0xAC00..=0xD7A3 => {
            let i = u - 0xAC00;
            Some([INITIALS[i / 588], VOWELS[i % 588 / 28], FINALS[i % 28]].concat())
        }
        _ => None,
    }
}

/// 한글 입력 상태에서 누른 키도 영문 단축키로 읽는다: [`recv_key`]로 받은 바이트를 하나씩 넣는다.
/// 주문·취소 확인처럼 글자를 그대로 받아야 하는 화면에는 쓰지 않는다
#[derive(Default)]
pub struct Shortcuts {
    /// 받는 중인 UTF-8 글자
    partial: Vec<u8>,
}

impl Shortcuts {
    pub fn push(&mut self, b: u8) -> Vec<u8> {
        if b < 0x80 {
            self.partial.clear();
            return vec![b];
        }
        if b >= 0xC0 {
            self.partial.clear(); // 새 글자의 첫 바이트
        }
        self.partial.push(b);
        let Ok(s) = std::str::from_utf8(&self.partial) else {
            if self.partial.len() >= 4 {
                self.partial.clear();
            }
            return Vec::new();
        };
        let keys = s.chars().filter_map(qwerty).collect::<String>().into_bytes();
        self.partial.clear();
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hangul_input_is_read_as_the_same_keys() {
        let keys = |s: &str| {
            let mut k = Shortcuts::default();
            String::from_utf8(s.bytes().flat_map(|b| k.push(b)).collect()).unwrap()
        };
        assert_eq!(keys("ㄱㅂㅡㅓㅏㅠㄲㅃ"), "rqmjkbRQ");
        assert_eq!(keys("브"), "qm", "글자로 합쳐져 와도 누른 순서대로");
        assert_eq!(keys("각힣ㅎㅣ"), "rkrglggl");
        assert_eq!(keys("r\x1b[A\r é漢"), "r\x1b[A\r ");
    }
}
