//! 사용자 홈 폴더: 설정(`~/.config`)과 캐시(`~/.cache`)를 둘 위치

use std::{ffi::OsString, path::PathBuf};

/// `$HOME`. Windows에는 보통 없으므로 그때는 `%USERPROFILE%`
pub fn home_dir() -> Option<PathBuf> {
    let profile = if cfg!(windows) { std::env::var_os("USERPROFILE") } else { None };
    pick(std::env::var_os("HOME"), profile)
}

fn pick(home: Option<OsString>, profile: Option<OsString>) -> Option<PathBuf> {
    [home, profile].into_iter().flatten().find(|d| !d.is_empty()).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_wins_and_profile_fills_in() {
        let p = |h: Option<&str>, u: Option<&str>| pick(h.map(Into::into), u.map(Into::into));
        assert_eq!(p(Some("/h"), Some("/u")), Some("/h".into()));
        assert_eq!(p(None, Some("/u")), Some("/u".into()));
        assert_eq!(p(Some(""), Some("/u")), Some("/u".into()));
        assert_eq!(p(None, None), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_always_has_a_home() {
        assert!(home_dir().is_some_and(|d| d.is_dir()));
    }
}
