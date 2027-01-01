# 변경 기록

사용자가 알아야 할 변경을 버전별로 적습니다. 형식은 [Keep a Changelog](https://keepachangelog.com/ko/1.1.0/),
버전은 [유의적 버전](https://semver.org/lang/ko/)을 따릅니다.

## [Unreleased]

첫 릴리스에 들어갈 내용입니다.

### 추가

- `toss-ticker`: 토스증권 실시간 시세·관심종목·차트와 분석 명령
- `toss-ticker doctor`: 증권사별 키·토큰·시세·계좌 조회·실시간 포트를 확인하고 할 일을 알려 주는 읽기 전용 연결 진단
- `toss-order`: 토스증권 주문, 조건주문, 매매 전략과 백테스트
- `kiwoom-ticker`: 키움 실시간 호가와 분석 명령
- `kiwoom-order`: 키움 실계좌 조회·주문, 실시간 계좌 화면(`status`), 소수점 잔고 직접 입력(`frac`)
- `hantu-ticker`: 한국투자증권 Open API로 장내채권 호가 조회(`bond`)와 국고채 수익률 곡선 실시간 화면(`bond yc`), 코스피200·미니·위클리·코스닥150 선물·옵션 주간·야간 실시간 호가와 주식 선물·옵션 주간 실시간 호가(`fu`, `op`)
- `hantu-order`: 한국투자증권 실계좌 국내주식 조회(`status`, `balance`)와 매수·매도·취소. `toss-ticker doctor`도 `KIS_ACCOUNT`가 있으면 계좌를 확인
- `toss-mcp`: MCP 클라이언트용 읽기 전용 시세·잔고 서버
- Windows: `HOME` 없이도 `%USERPROFILE%` 아래에 설정·기록 저장, 창 크기 자동 인식, `sml`·`toss-order status` 키 입력, 여러 프로그램의 토큰·웹소켓 공유
- Linux(x86_64), macOS(Apple Silicon·Intel) 실행 파일과 SHA-256 체크섬 배포
