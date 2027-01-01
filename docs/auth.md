# 인증과 토큰

[← README](../README.md)

## 토스 키

`TOSS_CLIENT_ID`·`TOSS_CLIENT_SECRET` 환경변수를 먼저 보고, 없으면 `~/.config/toss/credentials`
(또는 `$TOSS_CREDENTIALS_FILE`)를 읽습니다. 파일은 `KEY=VALUE` 형식이고 본인만 읽을 수 있게 둡니다.

```bash
mkdir -p ~/.config/toss
cat > ~/.config/toss/credentials <<'EOF'
TOSS_CLIENT_ID=발급받은_클라이언트_키
TOSS_CLIENT_SECRET=발급받은_비밀_키
EOF
chmod 600 ~/.config/toss/credentials
```

다른 사용자도 접근할 수 있는 권한이면 실행할 때 경고합니다. 키가 Git에 들어가지 않게 막는 방법은 [보안 점검](security.md)에 있습니다.

`py/` 스크립트는 이 파일을 읽지 않으므로 환경변수가 필요합니다.

## 토스 토큰 공유

토스 토큰은 **새로 발급하면 이전 토큰이 끊깁니다**. 그래서 모든 프로그램(여러 `toss-ticker` 창, `toss-order`, `toss-mcp`,
`py/` 스크립트)이 `~/.config/tossinvest`의 토큰 하나를 함께 씁니다.

| 파일 | 내용 |
|---|---|
| `access_token` | 토큰. 비밀값이므로 공유하거나 로그에 남기지 마세요 |
| `token_meta.json` | 만료 시각과 발급에 쓴 클라이언트 키 |
| `token.lock` | 한 프로그램만 재발급하도록 잡는 잠금 |

- 유효한 토큰은 재사용하고, 만료 60초 전부터는 한 프로그램이 잠금을 잡고 새로 발급합니다.
- 401을 받으면 파일을 다시 읽어 다른 프로그램이 받아 둔 새 토큰을 쓰고, 파일의 토큰도 무효일 때만 재발급합니다.
- 위치는 `TOSS_TOKEN_DIR`로 바꿉니다(Docker는 `/data/token`). `py/` 스크립트는 이 설정과 관계없이 기본 위치만 씁니다.
- `TOSS_TOKEN_DIR=off`면 토큰을 공유하지 않습니다. [웹소켓 허브](websocket.md)도 이 폴더를 쓰므로 함께 꺼집니다.
  여러 프로그램을 같이 띄우면 서로의 토큰을 끊으니 하나만 실행할 때 쓰세요.

### 강제로 재발급하기

보통은 필요 없습니다. 파일이 꼬인 것이 확실할 때만 토스 프로그램을 모두 끄고 아래 두 파일을 지운 뒤 다시 실행합니다.

```bash
rm ~/.config/tossinvest/access_token ~/.config/tossinvest/token_meta.json
```

`python3 py/refresh_token.py --force`는 잠금을 잡고 새 토큰을 발급합니다. 이때도 이전 토큰은 끊기므로, 떠 있는 프로그램은
파일에서 새 토큰을 읽어 다시 연결합니다.

## 키움 키

| 프로그램 | 키를 찾는 순서 | 서버 |
|---|---|---|
| `kiwoom-ticker`, `toss-ticker sml kr`의 지수 | `KIWOOM_APP_KEY`·`KIWOOM_SECRET_KEY` | `KIWOOM_MOCK=1`이면 모의투자, `0`이면 실전, 없으면 키에 맞는 서버를 자동으로 찾음 |
| `kiwoom-order`, `toss-ticker mon account` | `KIWOOM_REAL_APP_KEY`·`KIWOOM_REAL_SECRET_KEY`, 둘 다 없으면 `KIWOOM_APP_KEY`·`KIWOOM_SECRET_KEY` | 항상 실전 (`KIWOOM_MOCK` 무시) |

시세용으로 모의투자 키를 쓰고 있다면 그대로 두고 실전 키만 `KIWOOM_REAL_*`로 추가하면 됩니다. `KIWOOM_REAL_*`은 둘 다 있어야 하며,
하나만 있으면 오류로 끝납니다.

키움 토큰은 파일에 저장하지 않고 프로그램마다 발급합니다. `kiwoom-ticker`는 종료(Ctrl-C)할 때 토큰을 폐기합니다. `kiwoom-order`도 끝날 때
폐기하지만, `kiwoom-ticker`, `sml` 지수, 다른 창의 실시간 `kiwoom-order status`가 키움에 붙어 있으면 같은 토큰을 쓰고 있을 수 있어 남겨 둡니다.

## 한국투자증권 키

`hantu-ticker`(선물·옵션과 채권 호가)와 `hantu-order`(국내주식 계좌와 주문)가 씁니다. 발급 순서는 [README의 키 발급](../README.md#한국투자증권)에 있습니다. 실전투자용 키를 넣으세요. 모의투자 서버는 지원하지 않습니다.
`hantu-order`에는 계좌번호 `KIS_ACCOUNT`도 필요합니다. 앞 8자리와 상품코드 2자리를 `12345678-01`처럼 적습니다. 키를 신청한 계좌여야 합니다.

`~/.zshrc` 대신 파일에 두려면 이렇게 합니다.

```bash
mkdir -p ~/.config/kis
cat > ~/.config/kis/credentials <<'EOF'
KIS_APP_KEY=발급받은_앱키
KIS_APP_SECRET=발급받은_앱시크릿
KIS_ACCOUNT=12345678-01
EOF
chmod 600 ~/.config/kis/credentials
```

같은 이름의 환경변수가 있으면 그 값을 먼저 씁니다. 토큰은 하루 동안 유효하고 발급할 때마다 한국투자증권이 알림톡을 보내므로,
`~/.config/kis`의 `access_token`에 저장해 두고 다시 씁니다. 이 파일도 비밀값입니다.

## 연결 진단: tt doctor

`toss-ticker doctor`는 키를 넣은 증권사마다 아래 순서로 확인합니다. 키나 토큰에서 막히면 그 뒤의 조회는 건너뜁니다.
한 곳만 보려면 `doctor toss`, `doctor kiwoom`, `doctor kis`처럼 적습니다.

| 항목 | 확인하는 것 | 실패하면 의심할 것 |
|---|---|---|
| 키 | 두 값이 다 있는지, 공백·한글이 섞이지 않았는지, 어디서 읽었는지 | 환경변수, 자격증명 파일 |
| 토큰 | 증권사가 키를 받아 주는지 | 틀린 키, 허용 IP, 실전·모의 혼동 |
| 시세 | 삼성전자 현재가 조회 | 허용 IP, 요청 한도, 서버 점검 |
| 계좌 | 토스는 계좌 목록, 키움은 예수금, 한국투자증권은 주문가능금액 조회 (금액은 버림) | 계좌 등록, 허용 IP |
| 실시간 포트 | 실시간 시세 서버에 연결되는지 | 방화벽, 회사망, VPN |

- 조회만 하고 주문은 보내지 않습니다. 키, 토큰, 계좌번호, 잔고는 출력하지 않습니다.
- 키움은 시세용 키(`kt`)와 실계좌 키(`ko`)를 따로 확인합니다. 한국투자증권 계좌는 `KIS_ACCOUNT`를 넣었을 때만 확인합니다.
- 토큰은 다른 프로그램과 같은 방식으로 씁니다. 저장된 토큰이 있으면 그대로 쓰고, 없으면 새로 받습니다. 한국투자증권은 이때 알림톡을 보냅니다.
  저장된 토큰을 쓴 때에는 비밀 키가 맞는지까지는 알 수 없습니다. `TOSS_TOKEN_DIR=off`면 매번 새로 받아 떠 있는 토스 프로그램의 토큰이 끊깁니다.
- 실시간 포트는 연결되는지만 봅니다. 로그인하면 떠 있는 실시간 화면이 끊길 수 있어서입니다. 포트가 정상인데 실시간만 안 되면 [웹소켓 문서](websocket.md)를 보세요.
- 주문 권한은 확인하지 못합니다. 주문은 `--dry-run`으로 요청 내용만 미리 볼 수 있습니다.
- 문제가 있거나 설정된 키가 없으면 종료 코드 1로 끝납니다.

## 문제 해결

먼저 [`tt doctor`](#연결-진단-tt-doctor)로 어디서 막혔는지 확인하세요.

| 증상 | 확인할 것 |
|---|---|
| `TOSS_CLIENT_ID / TOSS_CLIENT_SECRET 환경변수도, 자격증명 파일(…)도 없습니다` | 새 터미널이면 `source ~/.zshrc`, 아니면 자격증명 파일 위치 |
| `토큰 발급 실패: 401` | 클라이언트 키와 비밀 키. 비밀 키를 재발급했다면 환경변수나 파일도 새 값으로 바꿉니다 |
| `토큰 발급 실패: 403`, 또는 주문에서 `허용 IP 미등록일 수 있음` | WTS > Open API > 허용 IP 관리에 지금 공인 IP가 있는지. `[forbidden]`처럼 `ip-not-allowed`가 아닌 코드가 함께 나오면 그 이유 |
| `경고: 토큰 공유 파일을 쓸 수 없어 …` | 토큰 폴더의 쓰기 권한과 디스크 여유. 그대로 두면 다른 프로그램의 토큰이 끊길 수 있습니다 |
| 토스 프로그램들이 번갈아 401을 냄 | 같은 키로 다른 컴퓨터나 컨테이너, `TOSS_TOKEN_DIR=off`인 프로그램이 토큰을 따로 발급하고 있는지 |
| `모의투자 키라서 실계좌를 쓸 수 없습니다` | 키움 REST API 사이트에서 실전투자용 앱키를 받아 `KIWOOM_REAL_*`로 설정 |
