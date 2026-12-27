//! 터미널 자체를 다루는 부분: 창 크기, 한 글자씩 읽는 입력 모드. macOS·Linux는 `stty`, Windows는 콘솔 API를 쓴다

/// 터미널을 한 글자씩·에코 없이 읽게 바꾸고, 끝날 때 원래 설정으로 돌린다. Ctrl+C는 그대로 동작한다
pub struct RawMode {
    saved: sys::Saved,
}

impl RawMode {
    /// 터미널이 없거나 설정을 바꾸지 못하면 None (키 없이 동작)
    pub fn enable() -> Option<Self> {
        sys::enable_raw().map(|saved| Self { saved })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        sys::restore(&self.saved);
    }
}

/// 표준입력이 파이프여도 키보드를 읽을 수 있는 터미널 입력
pub fn open_input() -> Option<std::fs::File> {
    std::fs::File::open(sys::INPUT).ok()
}

/// 창 크기 (cols, rows). 터미널이 아니면 None
pub fn size() -> Option<(usize, usize)> {
    sys::size().filter(|&(c, r)| c > 0 && r > 0)
}

#[cfg(not(windows))]
mod sys {
    pub const INPUT: &str = "/dev/tty";
    pub type Saved = String;

    fn stty(args: &[&str]) -> Option<String> {
        let tty = std::fs::File::open(INPUT).ok()?;
        let out = std::process::Command::new("stty").args(args).stdin(tty).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub fn enable_raw() -> Option<Saved> {
        let saved = stty(&["-g"])?;
        stty(&["-icanon", "-echo", "min", "1"])?;
        Some(saved)
    }

    pub fn restore(saved: &Saved) {
        let _ = stty(&[saved]);
    }

    pub fn size() -> Option<(usize, usize)> {
        let s = stty(&["size"])?;
        let mut it = s.split_whitespace().map(|x| x.parse::<usize>().ok());
        let (rows, cols) = (it.next()??, it.next()??);
        Some((cols, rows))
    }
}

#[cfg(windows)]
mod sys {
    use std::{fs::File, os::windows::io::AsRawHandle};

    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetConsoleScreenBufferInfo, SetConsoleMode, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT,
        ENABLE_LINE_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT,
    };

    pub const INPUT: &str = "CONIN$";
    pub type Saved = u32;

    fn set_mode(mode: u32) -> Option<()> {
        // 모드를 바꾸려면 쓰기 권한도 필요하다
        let f = File::options().read(true).write(true).open(INPUT).ok()?;
        // SAFETY: 핸들은 f가 살아 있는 동안 유효하다
        (unsafe { SetConsoleMode(f.as_raw_handle(), mode) } != 0).then_some(())
    }

    pub fn enable_raw() -> Option<Saved> {
        let f = File::open(INPUT).ok()?;
        let mut saved = 0;
        // SAFETY: 핸들은 f가 살아 있는 동안 유효하고, saved는 쓸 수 있는 u32다
        if unsafe { GetConsoleMode(f.as_raw_handle(), &mut saved) } == 0 {
            return None;
        }
        // VIRTUAL_TERMINAL_INPUT을 끄면 화살표 키가 글자로 들어오지 않는다
        set_mode(saved & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_VIRTUAL_TERMINAL_INPUT))?;
        Some(saved)
    }

    pub fn restore(saved: &Saved) {
        let _ = set_mode(*saved);
    }

    pub fn size() -> Option<(usize, usize)> {
        let f = File::open("CONOUT$").ok()?;
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        // SAFETY: 핸들은 f가 살아 있는 동안 유효하고, info는 쓸 수 있는 구조체다
        if unsafe { GetConsoleScreenBufferInfo(f.as_raw_handle(), &mut info) } == 0 {
            return None;
        }
        // 버퍼 전체가 아니라 지금 보이는 창의 크기
        let w = info.srWindow;
        let len = |a: i16, b: i16| usize::try_from(i32::from(b) - i32::from(a) + 1).ok();
        Some((len(w.Left, w.Right)?, len(w.Top, w.Bottom)?))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::{io::Read, os::windows::io::AsRawHandle};

    use windows_sys::Win32::System::Console::{
        AllocConsole, GetConsoleMode, WriteConsoleInputW, INPUT_RECORD, KEY_EVENT,
    };

    use super::*;

    fn press(c: char) {
        let f = std::fs::File::options().read(true).write(true).open("CONIN$").unwrap();
        let mut r = INPUT_RECORD { EventType: KEY_EVENT as u16, ..Default::default() };
        r.Event.KeyEvent.bKeyDown = 1;
        r.Event.KeyEvent.wRepeatCount = 1;
        r.Event.KeyEvent.uChar.UnicodeChar = c as u16;
        let mut n = 0;
        // SAFETY: 핸들과 기록 하나가 호출 동안 유효하다
        assert_ne!(unsafe { WriteConsoleInputW(f.as_raw_handle(), &r, 1, &mut n) }, 0);
    }

    fn mode() -> u32 {
        let mut m = 0;
        // SAFETY: 임시 File이 문장 끝까지 살아 있다
        assert_ne!(unsafe { GetConsoleMode(open_input().unwrap().as_raw_handle(), &mut m) }, 0);
        m
    }

    #[test]
    fn keys_arrive_without_enter_and_mode_is_restored() {
        // CI처럼 콘솔 없이 실행되면 하나 만든다 (이미 있으면 실패하고 그대로 쓴다)
        // SAFETY: 인자가 없다
        unsafe { AllocConsole() };
        let before = mode();
        let raw = RawMode::enable().unwrap();
        assert_ne!(mode(), before);
        for c in ['A', '\x1b', '\r'] {
            press(c);
            let mut buf = [0u8; 32];
            let n = open_input().unwrap().read(&mut buf).unwrap();
            assert_eq!(&buf[..n], [c as u8]);
        }
        drop(raw);
        assert_eq!(mode(), before);
        assert!(size().is_some_and(|(c, r)| c > 1 && r > 1), "{:?}", size());
    }
}
