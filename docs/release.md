# 릴리스

[← README](../README.md)

PR마다 CI가 포맷, clippy, 테스트, 최소 Rust 버전(1.89) 컴파일, Linux 빌드를 확인합니다.
macOS 빌드는 서버 배정이 오래 걸려 `main`에 머지된 뒤에만 별도 `macOS` 워크플로로 돌리니, 태그를 올리기 전에 `main`의 CI와 macOS가 모두 통과했는지 확인하세요.
macOS만 `The job was not acquired by Runner`로 실패했다면 코드 문제가 아니라 GitHub 서버를 배정받지 못한 것이니 다시 실행하면 됩니다.
배포는 `v버전` 태그를 올리면 자동으로 됩니다.

1. `Cargo.toml`의 `version`을 올리고 `cargo check`로 `Cargo.lock`도 맞춥니다.
2. `CHANGELOG.md`의 `[Unreleased]` 내용을 `## [버전] - 날짜` 아래로 옮깁니다. 이 내용이 릴리스 노트가 됩니다.
3. PR로 `main`에 머지한 뒤 태그를 올립니다: `git tag v0.1.0 && git push origin v0.1.0`

태그와 `Cargo.toml` 버전이 다르거나, 변경 기록이 없거나, `main`에 없는 커밋이면 배포하지 않고 멈춥니다.
통과하면 Linux(x86_64)와 macOS(Apple Silicon·Intel) 압축 파일과 `SHA256SUMS`가 GitHub 릴리스에 올라갑니다.

배포 전 자동 실행 확인(`.github/scripts/smoke.sh`)은 키 없이 각 프로그램의 도움말과 `toss-mcp`의 첫 응답만 봅니다.
실제 키로 연결되는지는 확인하지 않으니, 릴리스 뒤에는 아래 순서로 직접 확인하세요.

## 받은 뒤 확인하기

1. **파일**: 같은 폴더에서 체크섬을 확인합니다.
2. **설치**: 키 없이 실행되는지 봅니다. [README의 설치 확인](../README.md#1단계-설치-확인)
3. **증권사 연결**: 키를 넣고 `toss-ticker doctor`를 실행합니다. 조회만 합니다. [README의 증권사 연결 확인](../README.md#2단계-증권사-연결-확인)

체크섬 확인:

```bash
shasum -a 256 --ignore-missing -c SHA256SUMS     # Linux는 sha256sum --ignore-missing -c SHA256SUMS
```

macOS 바이너리는 Apple 공증을 받지 않았습니다. 브라우저로 받아 실행이 막히면
`xattr -d com.apple.quarantine <파일>`로 풀 수 있습니다.
