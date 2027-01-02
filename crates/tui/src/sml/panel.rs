//! SML 화면 오른쪽의 호가 칸: 고른 종목의 호가 상자를 그래프·표 옆에 세로로 나란히 둔다

use super::BOX_GAP;
use crate::book_box::{book_box, BoxView, BOLD, BOX_W, DIM, RST};
use crate::text::{clip_ansi, pad, short, vis_w};

/// 종목 표의 폭. 왼쪽이 이보다 좁아지면 호가 칸을 두지 않는다
pub const TABLE_W: usize = 114;
const SEP_W: usize = 3; // " │ "

/// 호가 칸이 들어가는 가장 좁은 창 (마지막 칸은 비운다, `fit_screen`)
pub const MIN_COLS: usize = TABLE_W + SEP_W + BOX_W + 1;

/// 호가 칸을 뺀 왼쪽(그래프·표)의 폭. 창이 좁아 호가 칸을 둘 수 없으면 None
pub fn left_width(cols: usize) -> Option<usize> {
    (cols >= MIN_COLS).then(|| cols - 1 - SEP_W - BOX_W)
}

/// 지수 상자가 폭 `left`인 왼쪽의 표 옆에 들어가는지. 아니면 호가 상자 아래에 둔다
pub fn board_fits(left: usize, board: &[String]) -> bool {
    TABLE_W + BOX_GAP + board.first().map_or(0, |l| vis_w(l)) <= left
}

/// 호가 칸의 줄들: 제목, 고른 종목의 호가 상자(없으면 안내), `board`(왼쪽에 못 둔 지수 상자).
/// 호가 단계는 `depth`까지이고, 상자가 여러 개라 `rows`줄을 넘으면 줄인다
pub fn lines(books: &[BoxView], depth: usize, status: &str, board: &[String], rows: usize, color: bool) -> Vec<String> {
    const HEAD: &str = "토스 실시간 호가";
    let status = short(&format!(" · {status}"), BOX_W - vis_w(HEAD));
    let mut out = vec![format!("{BOLD}{HEAD}{RST}{DIM}{status}{RST}")];
    if books.is_empty() {
        out.push(String::new());
        out.push(format!("{DIM}종목 앞 기호(1~9, A~Z)를 누르면 그래프의 궤적과 함께{RST}"));
        out.push(format!("{DIM}그 종목의 실시간 호가가 여기에 나옵니다.{RST}"));
    }
    // 상자 하나는 빈 줄 1 + 호가 밖의 줄 6 + 위아래 호가
    let fit = (rows.saturating_sub(1) / books.len().max(1)).saturating_sub(7) / 2;
    for b in books {
        out.push(String::new());
        out.extend(book_box(b, depth.min(fit).max(1)));
    }
    if !board.is_empty() {
        out.push(String::new());
        out.extend_from_slice(board);
    }
    if !color {
        out.iter_mut().for_each(|l| *l = strip(l));
    }
    out
}

fn strip(s: &str) -> String {
    let mut esc = false;
    s.chars()
        .filter(|&ch| {
            let code = esc || ch == '\x1b';
            esc = code && !ch.is_ascii_alphabetic();
            !code
        })
        .collect()
}

/// 왼쪽 화면과 호가 칸을 세로선으로 나눠 `rows`줄에 나란히 놓는다
pub fn join(left: &str, left_w: usize, panel: &[String], rows: usize, color: bool) -> String {
    let (d, r) = if color { (DIM, RST) } else { ("", "") };
    let left: Vec<&str> = left.lines().collect();
    (0..rows)
        .map(|i| {
            let l = pad(&clip_ansi(left.get(i).copied().unwrap_or(""), left_w), left_w);
            format!("{l} {d}│{r} {}\n", panel.get(i).map_or("", String::as_str))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book_box::Level;

    fn book(title: &str) -> BoxView {
        let side = |p: f64| (0..10).map(|i| Level { price: p + i as f64, qty: 5.0, delta: 0.0 }).collect();
        BoxView { title: title.into(), cur: Some(134.45), asks: side(135.0), bids: side(100.0), ..Default::default() }
    }

    #[test]
    fn panel_needs_room_for_the_table() {
        assert_eq!(left_width(MIN_COLS - 1), None);
        assert_eq!(left_width(MIN_COLS), Some(TABLE_W));
        let board = vec!["x".repeat(41)];
        assert!(!board_fits(left_width(200).unwrap(), &board));
        assert!(board_fits(left_width(236).unwrap(), &board));
    }

    #[test]
    fn rows_line_up_and_fit_the_window() {
        let left = "짧은 줄\n\x1b[31m".to_string() + &"가".repeat(200) + "\x1b[0m\n";
        for color in [false, true] {
            let p = lines(&[book("엔비디아(NVDA)")], 10, &"긴 상태 ".repeat(20), &[], 40, color);
            let out = join(&left, 130, &p, 40, color);
            assert_eq!(out.lines().count(), 40);
            for l in out.lines() {
                let at = l.find('│').unwrap();
                assert_eq!(vis_w(&l[..at]), 131, "{l}");
                assert!(vis_w(l) <= 130 + SEP_W + BOX_W, "{l}");
            }
            assert!(out.contains("엔비디아(NVDA)"));
            assert_eq!(out.contains('\x1b'), color || left.contains('\x1b'));
        }
        assert!(lines(&[], 10, "연결됨", &[], 40, false).iter().any(|l| l.contains("기호(1~9")));
    }

    #[test]
    fn two_books_shrink_to_fit() {
        let p = lines(&[book("삼성전자(005930)"), book("엔비디아(NVDA)")], 10, "실시간", &[], 41, false);
        assert!(p.len() <= 41, "{}", p.len());
        assert!(p.iter().any(|l| l.contains("005930")) && p.iter().any(|l| l.contains("NVDA")));
        assert_eq!(p.iter().filter(|l| l.contains("총")).count(), 2);
    }
}
