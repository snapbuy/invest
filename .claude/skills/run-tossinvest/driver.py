#!/usr/bin/env python3
"""tossinvest CLI를 내 컴퓨터 안의 가짜 증권사에 붙여 조작한다. 설명은 옆의 SKILL.md.

  build                     src/·crates/를 target/mock/src에 복사해 증권사 주소를 127.0.0.1로 바꾸고 컴파일
  up | down                 가짜 증권사 켜기 / 끄기 (down은 터미널을 닫고 가짜 HOME도 지움)
  run BIN ARGS...           가짜 키와 별도 HOME으로 끝까지 실행
  open BIN ARGS...          tmux 터미널에서 실행 (실시간 화면, y/N을 묻는 명령)
  wait TEXT [초]            그 터미널에 TEXT가 나오면 화면을 출력 (시간이 지나면 종료 코드 1)
  screen                    그 터미널 화면 출력
  keys KEY...               키 입력, tmux send-keys 형식 (예: keys y Enter)
  price 종목 값             가격을 고정 (체결될 수 있게 된 주문은 체결됨)
  fault ON KIND [횟수]      다음 ON 요청("POST /api/v1/orders", "kt10000", "TTTC0012U")에 KIND(HTTP 상태 코드 또는 drop)로 답함
  requests [글자]           증권사가 받은 요청, 한 줄에 JSON 하나
"""
import json, os, re, shlex, shutil, signal, subprocess, sys, time, urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
WORK = ROOT / "target" / "mock"
SRC, BIN, HOME = WORK / "src", WORK / "build" / "debug", WORK / "home"
PID, TMUX = WORK / "broker.pid", ["tmux", "-L", "tossinvest-mock"]
BINS = ["toss-ticker", "toss-order", "kiwoom-ticker", "kiwoom-order", "hantu-ticker", "hantu-order", "toss-mcp"]
URLS = [("https://openapi.tossinvest.com", "http://127.0.0.1:18480"),
        ("wss://openapi-ws.tossinvest.com", "ws://127.0.0.1:18480"),
        ("wss://api.kiwoom.com:10000", "ws://127.0.0.1:18481"),
        ("wss://mockapi.kiwoom.com:10000", "ws://127.0.0.1:18481"),
        ("https://api.kiwoom.com", "http://127.0.0.1:18481"),
        ("https://mockapi.kiwoom.com", "http://127.0.0.1:18481"),
        ("https://openapi.koreainvestment.com:9443", "http://127.0.0.1:18480"),
        ("ws://ops.koreainvestment.com:21000", "ws://127.0.0.1:18480"),
        ("https://new.real.download.dws.co.kr", "http://127.0.0.1:18480")]
DOMAIN = re.compile(rb"\.(?:(?:tossinvest|kiwoom|koreainvestment)\.com|dws\.co\.kr)")
WEBSITE = {b"openapi.kiwoom.com"}  # kiwoom-order 오류 문구에만 나오고 접속하지 않는 주소


def build():
    wanted = set()
    for top in ("Cargo.toml", "Cargo.lock", "src", "crates", "tests", "examples"):
        for f in [ROOT / top] if (ROOT / top).is_file() else (ROOT / top).rglob("*"):
            if not f.is_file():
                continue
            data = f.read_bytes()
            if f.suffix == ".rs":
                for real, fake in URLS:
                    data = data.replace(real.encode(), fake.encode())
            out = SRC / f.relative_to(ROOT)
            wanted.add(out)
            if not out.exists() or out.read_bytes() != data:  # 그대로인 파일은 mtime을 지켜 증분 빌드
                out.parent.mkdir(parents=True, exist_ok=True)
                out.write_bytes(data)
    for f in list(SRC.rglob("*")):
        if f.is_file() and f not in wanted:
            f.unlink()
    env = dict(os.environ, CARGO_TARGET_DIR=str(WORK / "build"))
    subprocess.run(["cargo", "build", "--locked", "--bins"], cwd=SRC, env=env, check=True)
    for b in BINS:
        check(b)
    print(f"빌드 완료: {BIN}")


def check(name):
    """실제 증권사 주소가 남은 실행 파일은 거부한다. 주문이 진짜로 나갈 곳이 없어야 한다."""
    if name not in BINS:
        sys.exit(f"모르는 프로그램 {name}: {', '.join(BINS)}")
    path = BIN / name
    if not path.exists():
        sys.exit("빌드가 없습니다. 먼저 `driver.py build`")
    data = path.read_bytes()
    hosts = {re.search(rb"[\w-]*$", data[m.start() - 40:m.start()])[0] + m[0] for m in DOMAIN.finditer(data)}
    if found := hosts - WEBSITE:
        sys.exit(f"{name}에 실제 증권사 주소 {found}가 남아 있습니다. driver.py의 URLS를 고치세요")
    return str(path)


def env():
    keep = {k: v for k, v in os.environ.items() if not k.startswith(("TOSS_", "KIWOOM_", "KIS_", "ORDER_LOG_"))}
    HOME.mkdir(parents=True, exist_ok=True)
    return keep | {"HOME": str(HOME), "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1",
                   "TOSS_CLIENT_ID": "mock", "TOSS_CLIENT_SECRET": "mock",
                   "KIWOOM_APP_KEY": "mock", "KIWOOM_SECRET_KEY": "mock",
                   "KIS_APP_KEY": "mock", "KIS_APP_SECRET": "mock", "KIS_ACCOUNT": "12345678-01",
                   "KIWOOM_REAL_APP_KEY": "mock", "KIWOOM_REAL_SECRET_KEY": "mock"}


def call(cmd, **args):
    req = urllib.request.Request(f"http://127.0.0.1:18480/_mock/{cmd}", json.dumps(args).encode())
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        return json.load(opener.open(req, timeout=5))
    except OSError as e:
        sys.exit(f"가짜 증권사가 응답하지 않습니다 ({e}). `driver.py up`")


def up():
    down()
    WORK.mkdir(parents=True, exist_ok=True)
    out = open(WORK / "broker.log", "w")
    p = subprocess.Popen([sys.executable, str(HERE / "mock_broker.py")], stdout=out, stderr=out, start_new_session=True)
    PID.write_text(str(p.pid))
    for _ in range(50):
        if "ready" in (WORK / "broker.log").read_text():
            return print(f"가짜 증권사 켜짐 (pid {p.pid}, 로그 {WORK / 'broker.log'})")
        if p.poll() is not None:
            break
        time.sleep(0.1)
    sys.exit((WORK / "broker.log").read_text() or "가짜 증권사가 켜지지 않았습니다")


def down():
    subprocess.run([*TMUX, "kill-server"], capture_output=True)
    while subprocess.run([*TMUX, "ls"], capture_output=True).returncode == 0:
        time.sleep(0.05)
    if PID.exists():
        pid = PID.read_text()
        cmd = subprocess.run(["ps", "-o", "args=", "-p", pid], capture_output=True, text=True).stdout
        if "mock_broker.py" in cmd:
            os.kill(int(pid), signal.SIGTERM)
            time.sleep(0.3)
        PID.unlink()
    shutil.rmtree(HOME, ignore_errors=True)


def screen():
    r = subprocess.run([*TMUX, "capture-pane", "-p", "-t", "cli"], capture_output=True, text=True)
    if r.returncode:
        sys.exit("열린 터미널이 없습니다. `driver.py open BIN ARGS...`")
    return r.stdout.rstrip() + "\n"


def open_(name, *args):
    check(name)
    call("ping")
    line = f"{shlex.join([sys.executable, __file__, 'run', name, *args])}; echo \"[exit $?]\"; exec cat"
    # 새 세션을 먼저 만든다: 마지막 세션을 닫으면 tmux 서버가 꺼지는 중이라 바로 여는 데 실패할 수 있다
    subprocess.run([*TMUX, "-u", "new-session", "-d", "-s", "next", "-x", "160", "-y", "50", line], check=True)
    subprocess.run([*TMUX, "kill-session", "-t", "cli"], capture_output=True)
    subprocess.run([*TMUX, "rename-session", "-t", "next", "cli"], check=True)


def wait(text, seconds="15"):
    end = time.time() + float(seconds)
    while text not in (s := screen()):
        if time.time() > end:
            sys.exit(f"{s}\n{seconds}초 안에 '{text}'이(가) 나오지 않았습니다")
        time.sleep(0.1)
    print(s, end="")


def main():
    cmd, *a = sys.argv[1:] or ["help"]
    if cmd == "build":
        build()
    elif cmd == "up":
        up()
    elif cmd == "down":
        down()
    elif cmd == "run" and a:
        path = check(a[0])
        call("ping")
        os.execve(path, [path, *a[1:]], env())
    elif cmd == "open" and a:
        open_(*a)
    elif cmd == "wait" and a:
        wait(*a)
    elif cmd == "screen":
        print(screen(), end="")
    elif cmd == "keys" and a:
        subprocess.run([*TMUX, "send-keys", "-t", "cli", *a], check=True)
    elif cmd == "price" and len(a) == 2:
        call("price", symbol=a[0], price=a[1])
    elif cmd == "fault" and len(a) in (2, 3):
        call("fault", on=a[0], kind=a[1], times=(a[2:] or [1])[0])
    elif cmd == "requests":
        for r in call("log"):
            line = json.dumps(r, ensure_ascii=False)
            if not a or a[0] in line:
                print(line)
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
