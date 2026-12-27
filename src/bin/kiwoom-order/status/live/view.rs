//! 실시간 화면 문자열: 위에 고정되는 머리말(연결 상태·키·주문 알림)과 스크롤되는 계좌 내용

use tossinvest_tui::book_box::{BOLD, DIM, RST};

pub struct Head<'a> {
    pub conn: &'a str,
    pub notice: &'a str,
    /// 주문 알림, 최근 것이 먼저
    pub events: Vec<&'a str>,
    /// 키 입력을 받는지
    pub keys: bool,
    /// `m`을 누르면 실시간으로 바뀔 시장
    pub other: &'a str,
}

/// `account`(첫 줄은 제목)를 창 높이에 맞춘다. 돌려준 스크롤 값은 끝을 넘지 않게 고친 것, 마지막은 본문 높이
pub fn frame(account: &str, h: &Head, scroll: usize, rows: usize, color: bool) -> (String, usize, usize) {
    let style = |s: &str, code: &str| if color { format!("{code}{s}{RST}") } else { s.to_string() };
    let (title, body) = account.split_once('\n').unwrap_or((account, ""));
    let body: Vec<&str> = body.trim_matches('\n').lines().collect();
    let mut head = vec![title.to_string(), h.conn.to_string(), String::new()];
    if !h.notice.is_empty() {
        head.push(style(h.notice, "\x1b[33m"));
    }
    head.extend(h.events.iter().enumerate().map(|(i, e)| style(e, if i == 0 { BOLD } else { DIM })));
    head.push(String::new());
    let page = rows.saturating_sub(head.len()).max(1);
    let scroll = scroll.min(body.len().saturating_sub(page));
    let below = body.len().saturating_sub(scroll + page);
    let mut keys = if h.keys {
        format!("m {} 실시간으로 · r 새로고침 · q 종료", h.other)
    } else {
        "Ctrl-C 종료".into()
    };
    if h.keys && scroll + below > 0 {
        keys = format!("↑↓ 스크롤 (위 {scroll}줄, 아래 {below}줄 더 있음) · {keys}");
    }
    head[2] = style(&keys, DIM);
    head.extend(body.iter().skip(scroll).take(page).map(|s| s.to_string()));
    (head.join("\n"), scroll, page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_account_scrolls_under_a_fixed_head() {
        let account = format!("제목\n\n{}", (1..=20).map(|i| format!("줄{i}\n")).collect::<String>());
        let h = Head { conn: "국내 실시간", notice: "", events: vec!["체결"], keys: true, other: "미국" };
        let (s, scroll, page) = frame(&account, &h, 0, 10, false);
        assert_eq!((s.lines().count(), scroll, page), (10, 0, 5));
        assert!(s.contains("제목\n국내 실시간\n↑↓") && s.contains("아래 15줄") && s.ends_with("줄5"), "{s}");
        let (s, scroll, _) = frame(&account, &h, 999, 10, false);
        assert!(scroll == 15 && s.contains("체결") && s.ends_with("줄20"), "{s}");
        let (s, scroll, _) = frame(&account, &h, 3, 50, false);
        assert!(scroll == 0 && !s.contains("↑↓") && s.contains("줄1\n"), "{s}");
    }
}
