//! 기업 공시 자료형

/// 공시 하나
#[derive(Debug, Clone, PartialEq)]
pub struct Disclosure {
    /// 낸 시각 (한국 시간) "2026-10-08T08:40:12"
    pub at: String,
    /// 회사 이름을 뺀 제목
    pub title: String,
}
