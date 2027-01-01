//! 바깥에서 데이터를 가져오고 주문을 보내는 일: 토스증권, 키움증권, 공개 시세·재무. 계산과 화면은 넣지 않는다
//!
//! - [`account`]: 토스 계좌의 보유 종목과 현금 조회 (읽기만)
//! - [`auth`]: 자격증명·토큰 발급·프로세스 간 토큰 공유
//! - [`candles`]: 토스 일봉·분봉 조회와 디스크 캐시
//! - [`check`]: 증권사 연결 진단 (키·토큰·시세·계좌·실시간 포트, 읽기만)
//! - [`flow`]: 토스 투자자별 순매수 조회 (국내)
//! - [`hub`]: 여러 프로세스가 토스 웹소켓 연결 하나를 나눠 쓰기
//! - [`kis`]: 한국투자증권 토큰, 장내채권과 선물·옵션 시세, 국내주식 계좌 조회와 주문 요청
//! - [`kiwoom`]: 키움증권 REST 토큰 관리·실시간 웹소켓 클라이언트
//! - [`kiwoom_account`]: 키움 예수금·잔고 조회 (읽기만)
//! - [`kiwoom_fraction`]: 직접 입력한 키움 소수점 잔고 (파일과 현재가)
//! - [`kiwoom_rest`]: 키움 REST 일봉·현재가 조회 (kiwoom-ticker·kiwoom-order 공용)
//! - [`live`]: 실시간 연결 관리 (재연결·PING·무응답 감지, 모든 실시간 화면 공용)
//! - [`public`]: 네이버·야후의 공개 시세와 재무 자료
//! - [`short`]: 토스 일별 공매도 조회 (국내)
//! - [`toss`]: 토스 REST 조회 (토큰 재발급, 여러 종목 동시 조회)
//! - [`ws`]: 웹소켓 구독 선언·에러 프레임 분류

pub mod account;
pub mod auth;
pub mod candles;
pub mod check;
pub mod flow;
pub mod hub;
pub mod kis;
pub mod kiwoom;
pub mod kiwoom_account;
pub mod kiwoom_fraction;
pub mod kiwoom_rest;
pub mod live;
pub mod public;
pub mod short;
pub mod toss;
pub mod ws;

#[cfg(test)]
#[path = "../../../tests/support/mock_http.rs"]
mod mock_http;
#[cfg(test)]
mod response_tests;
#[cfg(test)]
#[path = "../../../tests/support/responses.rs"]
mod responses;
