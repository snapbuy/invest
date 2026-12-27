# syntax=docker/dockerfile:1
# check=skip=SecretsUsedInArgOrEnv
#
# toss-ticker / toss-order / toss-mcp 를 담은 멀티 스테이지 이미지.
# 자격증명은 이미지에 넣지 않는다. 실행할 때 환경변수(--env-file)나 읽기 전용 파일 마운트로 넘길 것.
# 위 check 줄은 폴더 경로일 뿐인 TOSS_TOKEN_DIR을 비밀값으로 오인하는 경고를 끈다.
#
#   docker build -t toss-ticker .
#   docker run --rm -it --init --env-file .env -v toss-data:/data toss-ticker 005930 AAPL

ARG RUST_VERSION=1
ARG DEBIAN_RELEASE=bookworm

# ───────────── 빌드 ─────────────
FROM rust:${RUST_VERSION}-slim-${DEBIAN_RELEASE} AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY src ./src

# 레지스트리·target 캐시를 BuildKit 캐시로 재사용해서 재빌드를 빠르게.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    cargo build --release --locked --bins \
 && mkdir -p /out \
 && cp target/release/toss-ticker target/release/toss-order target/release/toss-mcp /out/

# ───────────── 실행 ─────────────
FROM debian:${DEBIAN_RELEASE}-slim AS runtime

RUN useradd --create-home --uid 10001 toss \
 && mkdir -p /data \
 && chown toss:toss /data

# TLS 루트 인증서는 바이너리에 내장(webpki-roots)되어 있지만, 혹시 몰라 시스템 번들도 복사 (apt 불필요)
COPY --from=builder /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=builder /out/ /usr/local/bin/

ENV LANG=C.UTF-8 \
    TERM=xterm-256color \
    TOSS_WATCHLIST_FILE=/data/watchlist \
    TOSS_TOKEN_DIR=/data/token \
    TOSS_CANDLE_CACHE=/data/candles \
    ORDER_LOG_DIR=/data/orders

USER toss
WORKDIR /home/toss
VOLUME ["/data"]

# PID 1은 처리기가 없는 SIGTERM을 무시하므로, docker stop이 Ctrl-C와 같은 신호를 보내 바로 정상 종료하게 한다
STOPSIGNAL SIGINT

ENTRYPOINT ["toss-ticker"]
