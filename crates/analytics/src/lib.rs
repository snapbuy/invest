//! 입력이 같으면 결과가 같은 계산. 네트워크와 화면은 넣지 않는다
//!
//! - [`anova`]: 여러 종목의 평균 수익률 비교 (분산분석, 공분산분석)
//! - [`bollinger`]: 볼린저 밴드
//! - [`cluster`]: 상관계수가 높은 종목끼리 묶기
//! - [`evt`]: 수익률이 유난했던 구간 찾기와 이벤트 스터디
//! - [`exdiv`]: 예상 배당금으로 계산한 배당락과 실제 하락의 오차
//! - [`frontier`]: 효율적 투자선
//! - [`gap`]: 간밤 미국장으로 본 한국 시가 갭
//! - [`garch`]: GARCH(1,1)로 앞으로의 변동성 예상
//! - [`histo`]: 일간 수익률 분포
//! - [`lasso`]: 라쏘 회귀로 함께 움직이는 종목 고르기
//! - [`montecarlo`]: 앞으로의 가격 경로 시뮬레이션
//! - [`prd`]: 베이지안 구조적 시계열(BSTS)로 본 앞으로의 가격 분포
//! - [`prob`]: 목표·손절 가격에 닿을 확률
//! - [`returns`]: 공통 거래일 수익률, 공분산, 상관계수
//! - [`rules`]: 매매 전략 모음과 과거 봉에 돌려 보기 (한국투자증권 Open API 예제 참고)
//! - [`scatter`]: ROE와 PBR의 평균적인 관계 (산점도의 회귀선)
//! - [`sigma`]: 일간 수익률 표준편차(σ)와 σ 익절 (sd 표, toss-order·kiwoom-order σ 익절 공용)
//! - [`sml`]: 증권시장선(베타, 알파)
//! - [`strategy`]: 매매 신호와 백테스트
//! - [`tech`]: RSI와 이동평균 (현재가를 오늘 종가로 봄)
//! - [`treemap`]: 값에 비례하는 넓이로 화면 나누기 (시장 지도)
//! - [`volatility`]: 이동 변동성(연 환산)과 과거 분포에서의 위치
//! - [`weight`]: 변동성에 맞춘 목표 비중

pub mod anova;
pub mod bollinger;
pub mod cluster;
pub mod concentration;
pub mod evt;
pub mod exdiv;
pub mod expected;
pub mod frontier;
pub mod gap;
pub mod garch;
pub mod histo;
pub mod lasso;
pub mod montecarlo;
pub mod prd;
pub mod prob;
pub mod returns;
pub mod rules;
pub mod scatter;
pub mod sigma;
pub mod sml;
pub mod strategy;
pub mod tech;
pub mod treemap;
pub mod volatility;
pub mod weight;
