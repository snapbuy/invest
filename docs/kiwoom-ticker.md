# kiwoom-ticker 명령 상세

[← README](../README.md)

키움증권 REST API 웹소켓으로 국내·미국 주식의 10호가 잔량·직전대비, 총잔량, 현재가·체결량·체결강도를 실시간으로 봅니다.

```bash
export KIWOOM_APP_KEY=... KIWOOM_SECRET_KEY=...
export KIWOOM_MOCK=1                     # 모의투자 (0이면 실전, 없으면 키에 맞는 서버를 자동으로 찾음)
cargo run --release --bin kiwoom-ticker -- 005930 000660    # 생략하면 005930
kiwoom-ticker 005930 -n 5                # 5호가까지만
kiwoom-ticker 005930_NX                  # 넥스트레이드 (_AL은 통합)
kiwoom-ticker NVDA NY:IBM                # 미국주식 (거래소 자동, ND:/NY:/NA:로 지정 가능)
kiwoom-ticker prob 005930 NVDA -t 1,2     # 키움 일봉으로 1거래일 안에 +1%·+2% 수익 낼 확률 (toss-ticker prob와 같은 표)
kiwoom-ticker sd 005930 NVDA             # 250일 표준편차(σ)와 비용 뺀 σ 익절 수익률·목표가 (sd 30 …이면 30거래일, toss-ticker sd와 같은 표, 키움 일봉)
kiwoom-ticker ma 30 005930 NVDA          # 30일 종가 이동평균·괴리 (ma 5 20 60도 가능, 종목 생략 시 005930, toss-ticker ma와 같은 표, 키움 일봉)
kiwoom-ticker sml kr                     # 증권시장선 실시간 (toss-ticker sml과 같은 그래프·옵션, 키움 일봉·체결. sml us, sml 005930 NVDA도 가능)
```

국내와 미국 종목을 함께 보면(`kiwoom-ticker 005930 NVDA`) 한쪽만 실시간이고 다른 쪽은 3초쯤마다 조회해 갱신합니다. 키움이 앱키 하나에
실시간 연결을 하나만 두기 때문입니다. 평일 08:00~20:00(한국 시간)은 국내, 그 밖에는 미국이 실시간이고 `m`으로 바꿉니다(바꾼 뒤에는 끌 때까지 그대로).
조회로 갱신하는 쪽에는 체결량·체결강도·체결시각이 나오지 않습니다. `sml`도 같은 시간 기준으로 한쪽만 실시간이고, 다른 쪽은 일봉을 다시 받을 때 바뀝니다.

`kiwoom-ticker sml`은 관심종목 목록을 `toss-ticker watch`와 같이 쓰고, 종목 이름과 미국 거래소는
`~/.cache/tossinvest/kiwoom-symbols.json`에 저장해 둡니다. 키움은 초당 조회 수가 적어 일봉을 종목마다 차례로 받으므로
30종목이면 처음에 30초쯤 걸립니다. 원/달러 환율 상자는 토스 API 값이라 `toss-ticker sml us`에만 있습니다.

키는 [인증과 토큰](auth.md), 연결이 끊기거나 "멈춤"이 뜰 때는 [웹소켓 허브와 장애 대응](websocket.md#키움-연결)을 보세요.
