# Windows에서 빌드

[← README](../README.md)

Windows 10·11(x64)의 PowerShell에서 합니다. 화면은 Windows Terminal에서 가장 잘 보입니다.

1. C++ 빌드 도구(링커), Rust, Git을 설치합니다. 끝나면 터미널을 새로 엽니다. 이미 있는 것은 건너뛰세요.

   ```powershell
   winget install --id Microsoft.VisualStudio.Community --source winget --override "--wait --passive --add Microsoft.VisualStudio.Workload.NativeDesktop --includeRecommended"
   winget install --id Rustlang.Rustup --source winget
   winget install --id Git.Git --source winget
   ```

2. 저장소를 받아 빌드합니다. 실행 파일은 `target\release\`에 `.exe`로 생깁니다.

   ```powershell
   cd $HOME
   git clone https://github.com/snapbuy/tossinvest.git
   cd tossinvest
   rustup default stable
   cargo --version                 # 1.89 이상이면 완료
   cargo build --release
   ```

3. PowerShell 프로필을 엽니다.

   ```powershell
   Set-ExecutionPolicy -Scope CurrentUser RemoteSigned     # 프로필 실행 허용 (한 번만)
   if (!(Test-Path $PROFILE)) { New-Item -ItemType File -Force $PROFILE }
   notepad $PROFILE
   ```

   아래 내용을 넣고 저장한 뒤 터미널을 새로 엽니다. 쓰는 증권사의 키만 있으면 됩니다.

   ```powershell
   $env:TOSS_CLIENT_ID = '발급받은 클라이언트 키'
   $env:TOSS_CLIENT_SECRET = '발급받은 비밀 키'
   $env:KIWOOM_APP_KEY = '시세용 앱키'
   $env:KIWOOM_SECRET_KEY = '시세용 시크릿키'
   $env:KIWOOM_REAL_APP_KEY = '실전투자 앱키'
   $env:KIWOOM_REAL_SECRET_KEY = '실전투자 시크릿키'

   $TOSSINVEST = "$HOME\tossinvest\target\release"
   Set-Alias tt "$TOSSINVEST\toss-ticker.exe"
   Set-Alias to "$TOSSINVEST\toss-order.exe"
   Set-Alias kt "$TOSSINVEST\kiwoom-ticker.exe"
   Set-Alias ko "$TOSSINVEST\kiwoom-order.exe"
   Set-Alias h2 "$TOSSINVEST\hantu-ticker.exe"
   Set-Alias h2o "$TOSSINVEST\hantu-order.exe"
   function ttw { tt watch @args }
   ```

4. [설치와 연결을 확인](../README.md#설치와-연결-확인)합니다. 실행 명령은 macOS와 같습니다: `tt doctor`, `tt 005930 AAPL`

## 저장 위치와 다시 빌드하기

설정과 주문 기록은 macOS의 `~`와 같은 자리인 `%USERPROFILE%` 아래(`.config`, `.cache`)에 저장합니다. `HOME` 환경변수가 있으면 그 폴더를 씁니다.
다시 빌드할 때 `액세스가 거부되었습니다`가 나오면 실행 중인 프로그램을 먼저 종료하세요.
