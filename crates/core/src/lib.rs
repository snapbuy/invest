//! 다른 크레이트가 함께 쓰는 공통 자료형과 규칙. 특정 증권사의 주소나 응답 형식, 계산, 화면은 넣지 않는다
//!
//! - [`bond`]: 장내채권 자료형, 이름 검색과 만기별 국고채 고르기
//! - [`candle`]: 봉(OHLCV) 하나
//! - [`date`]: 날짜 변환, 시장별 현지 시각과 장 시간
//! - [`disclosure`]: 기업 공시와 기사 자료형
//! - [`dividend`]: 배당 지급 내역과 연도별 합계
//! - [`file`]: 임시 파일에 쓰고 바꿔 넣는 파일 저장
//! - [`finance`]: 재무 자료형 (현금흐름표, 종목 정보, EPS)
//! - [`flow`]: 투자자별 순매수 자료형
//! - [`futopt`]: 코스피200 선물·옵션 자료형, 주간·야간 장 구분, 월물·행사가 고르기
//! - [`home`]: 설정·캐시를 두는 홈 폴더
//! - [`http`]: 모든 제공자의 HTTP 공통 계층 (시간 제한, 오류 분류, 조회 재시도, 요청 간격)
//! - [`order_lookup`]: 불명 주문을 풀기 전에 증권사 주문 내역과 견주기
//! - [`order_safety`]: 실계좌 주문 공통 안전 규칙: 확인, 결과 판정, 주문 기록, 재전송 차단 (toss-order·kiwoom-order·hantu-order 공용)
//! - [`picks`]: 증권사 추천 종목을 관심종목에 반영하는 규칙과 기록 파일
//! - [`price`]: 호가 단위, 익절 가격 올림
//! - [`quotes`]: 지수·선물·환율 시세 상자의 상태
//! - [`short`]: 공매도 자료형 (국내 일별 거래, 미국 잔고)
//! - [`symbol`]: 종목코드 정규화·숫자 표기
//! - [`value`]: API 응답 값 → 숫자 (모든 제공자 공용)
//! - [`watchlist`]: 관심종목·시가총액 상위 목록 읽기

pub mod bond;
pub mod candle;
pub mod date;
pub mod disclosure;
pub mod dividend;
pub mod file;
pub mod finance;
pub mod flow;
pub mod futopt;
pub mod home;
pub mod http;
pub mod order_lookup;
pub mod order_safety;
pub mod picks;
pub mod price;
pub mod quotes;
pub mod short;
pub mod symbol;
pub mod value;
pub mod watchlist;
