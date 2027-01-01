//! 기업 공시와 기사 자료형

/// 공시 하나
#[derive(Debug, Clone, PartialEq)]
pub struct Disclosure {
    /// 낸 시각 (한국 시간) "2026-10-08T08:40:12"
    pub at: String,
    /// 회사 이름을 뺀 제목
    pub title: String,
}

/// 그 종목을 다룬 뉴스 기사나 증권사 리포트 하나
#[derive(Debug, Clone, PartialEq)]
pub struct Article {
    /// 한국 시간 "2026-10-08T08:40". 리포트는 날짜만 있다 "2026-10-08"
    pub at: String,
    /// 언론사나 증권사
    pub source: String,
    pub title: String,
    /// 본문 앞부분
    pub body: String,
}
