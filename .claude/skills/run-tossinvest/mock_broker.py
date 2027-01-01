#!/usr/bin/env python3
"""실제 CLI를 오프라인으로 조작하기 위한 가짜 토스(18480)·키움(18481) 서버. driver.py가 켠다.
한국투자증권의 채권(`h2 bond`)과 선물·옵션(`h2 fu`, `h2 op`) 시세도 토스 포트에서 답한다.

증권사마다 REST와 웹소켓이 한 포트를 쓴다. 가격은 무작위, 일봉은 종목 이름으로 만든 값, 주문은 메모리에만 있다.
응답 모양은 src/·crates/가 읽는 필드와 http_tests.rs의 예시를 따랐을 뿐 실제 응답을 녹화한 것이 아니다.
여기서 된다고 실제 서버에서도 된다는 뜻은 아니다. 표준 라이브러리만 쓴다.
"""
import base64, hashlib, io, json, math, random, struct, sys, threading, time, zipfile
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

TOSS, KIWOOM = 18480, 18481
KST = timezone(timedelta(hours=9))
NAMES = {"005930": "삼성전자", "000660": "SK하이닉스", "069500": "KODEX 200",
         "AAPL": "애플", "NVDA": "엔비디아", "TSLA": "테슬라", "SPY": "SPDR S&P 500"}
START = {"005930": 70000, "000660": 200000, "069500": 40000, "AAPL": 190, "NVDA": 130, "TSLA": 250, "SPY": 600}
ACCOUNT = 7

lock = threading.RLock()
prices, candles, orders, conds, log, faults, sockets = {}, {}, {}, {}, [], [], []
held = {"005930": [10.0, 68000.0], "AAPL": [5.0, 180.0]}
cash = {"KRW": 5_000_000.0, "USD": 3000.0}
seq = [0]


def kr(s): return len(s) == 6 and s[0].isdigit()
def ccy(s): return "KRW" if kr(s) else "USD"
def tick(s): return 100 if kr(s) else 0.01
def fmt(s, p): return str(int(round(p))) if kr(s) else f"{p:.2f}"
def qstr(q): return f"{q:g}"
def now(): return datetime.now(KST).isoformat(timespec="milliseconds")
def snap(s, p): return max(tick(s), round(round(p / tick(s)) * tick(s), 2))


def price(s):
    with lock:
        if s not in prices:
            h = int(hashlib.md5(s.encode()).hexdigest(), 16)
            prices[s] = float(START.get(s) or (10000 + h % 900 * 100 if kr(s) else 20 + h % 400))
        return prices[s]


def series(s):
    """평일 일봉 800개 (오래된 것 먼저). 시장 공통 요인을 넣어 베타·상관계수가 말이 되게 한다."""
    with lock:
        if s not in candles:
            own, days, d = random.Random(s), [], datetime.now(KST).date()
            while len(days) < 800:
                if d.weekday() < 5:
                    days.append(d)
                d -= timedelta(days=1)
            days.reverse()
            market = 0.0 if s in ("069500", "SPY") else 0.012
            logp, out = 0.0, []
            for d in days:
                logp += random.Random(f"m{d}").gauss(0.0004, 0.01) + own.gauss(0.0002, market)
                out.append((d, logp))
            last = out[-1][1]
            rows = []
            for i, (d, lp) in enumerate(out):
                c = price(s) * math.exp(lp - last)
                o = price(s) * math.exp((out[i - 1][1] if i else lp) - last)
                hi, lo = max(o, c) * (1 + own.random() * .01), min(o, c) * (1 - own.random() * .01)
                rows.append((d, *(snap(s, x) for x in (o, hi, lo, c)), own.randint(10**5, 10**7)))
            candles[s] = rows
        return candles[s]


def book(s):
    p, t, r = price(s), tick(s), random.Random(f"{s}{price(s)}")
    return ([(p + t * (i + 1), r.randint(10, 9000)) for i in range(10)],
            [(max(t, p - t * i), r.randint(10, 9000)) for i in range(10)])


# ---------------------------------------------------------------- orders

def order_json(o):
    return {"orderId": o["id"], "clientOrderId": o["cid"], "symbol": o["sym"], "side": o["side"],
            "orderType": "MARKET" if o["price"] is None else "LIMIT", "timeInForce": "DAY", "status": o["status"],
            "price": o["price"], "quantity": o["qty"], "orderAmount": o["amount"], "currency": ccy(o["sym"]),
            "orderedAt": o["at"], "execution": {"filledQuantity": o["filled"], "averageFilledPrice": o["avg"]}}


def new_order(broker, sym, side, qty, px, amount=None, cid=""):
    with lock:
        seq[0] += 1
        o = {"id": f"mock-{seq[0]}" if broker == "toss" else f"{seq[0]:07d}", "broker": broker, "sym": sym,
             "side": side, "qty": qty, "price": px or None, "amount": amount, "cid": cid, "status": "PENDING",
             "filled": "0", "avg": None, "at": now()}
        orders[o["id"]] = o
    push_order(o, "PENDING")
    return o


def fill(o):
    with lock:
        if o["status"] != "PENDING":
            return
        p = float(o["price"] or price(o["sym"]))
        q = float(o["qty"] or float(o["amount"]) / p)
        o.update(status="FILLED", filled=qstr(q), qty=o["qty"] or qstr(q), avg=fmt(o["sym"], p))
        n, avg = held.get(o["sym"], [0.0, 0.0])
        sign = 1 if o["side"] == "BUY" else -1
        if sign > 0:
            avg = (n * avg + q * p) / (n + q)
        cash[ccy(o["sym"])] -= sign * q * p
        held[o["sym"]] = [n + sign * q, avg]
        if held[o["sym"]][0] <= 0:
            del held[o["sym"]]
    push_order(o, "FILL")


def cancel(o):
    with lock:
        o["status"] = "CANCELED"
    push_order(o, "CANCELED")


def marketable(o):
    if o["price"] is None:
        return True
    p, limit = price(o["sym"]), float(o["price"])
    return limit >= p if o["side"] == "BUY" else limit <= p


def push_order(o, event):
    if o["broker"] == "kis":  # hantu-order는 실시간 알림을 쓰지 않는다
        return
    if o["broker"] == "toss":
        push("toss", f"personal:order:{ACCOUNT}", {"event": event, "accountSeq": str(ACCOUNT), "order": order_json(o)})
        return
    # 키움 계좌 알림: 종목 없이 등록하므로 토픽의 종목 자리가 비어 있다
    us, buy, done = not kr(o["sym"]), o["side"] == "BUY", event == "FILL"
    left = 0 if event != "PENDING" else float(o["qty"])
    v = {"9203": o["id"], "9001": o["sym"], "302": NAMES.get(o["sym"], o["sym"]), "900": o["qty"], "901": o["price"] or "0",
         "902": qstr(left), "908": datetime.now(KST).strftime("%H%M%S"), "910": o["avg"] or "", "911": o["filled"] if done else "",
         "913": {"PENDING": "접수", "FILL": "체결완료" if us else "체결", "CANCELED": "취소"}[event],
         "905": "10" if us else ("+매수" if buy else "-매도"), "906": "보통" if o["price"] else "시장가",
         "50072": "매수" if buy else "매도", "50073": "지정가" if o["price"] else "시장가"}
    for k in ("F4", "F5") if us else ("00", "04") if done else ("00",):
        push("kiwoom", f"{k}:", {"trnm": "REAL", "data": [{"type": k, "name": "", "item": o["sym"], "values": v}]})


def find_open(broker):
    return [o for o in orders.values() if o["broker"] == broker and o["status"] == "PENDING"]


# ---------------------------------------------------------------- toss REST

def toss_holdings(only=None):
    items, buy, val = [], {"KRW": 0.0, "USD": 0.0}, {"KRW": 0.0, "USD": 0.0}
    for s, (n, avg) in sorted(held.items()):
        if only and s != only:
            continue
        p, c = price(s), ccy(s)
        buy[c] += n * avg
        val[c] += n * p
        items.append({"symbol": s, "name": NAMES.get(s, s), "currency": c, "quantity": qstr(n),
                      "averagePurchasePrice": fmt(s, avg), "lastPrice": fmt(s, p),
                      "marketValue": {"amount": fmt(s, n * p)},
                      "profitLoss": {"amount": fmt(s, n * (p - avg)), "rate": f"{p / avg - 1:.4f}"}})
    both = lambda f: {"krw": str(round(f("KRW"))), "usd": f"{f('USD'):.2f}"}
    return {"items": items, "totalPurchaseAmount": both(lambda c: buy[c]),
            "marketValue": {"amount": both(lambda c: val[c])},
            "profitLoss": {"amount": both(lambda c: val[c] - buy[c])}}


def toss(method, path, q, body):
    get = lambda k, d="": q.get(k, [d])[0]
    ok = lambda v: (200, {"result": v})
    miss = (404, {"error": {"code": "not-found", "message": "mock: not found"}})
    p = path.removeprefix("/api/v1")
    if path in ("/oauth2/tokenP", "/oauth2/Approval") or path.startswith("/uapi/domestic-"):
        return 200, kis(path, get("FID_INPUT_ISCD"))
    if path == "/common/master/bond_code.mst.zip":
        return 200, bond_master()
    if path == "/common/master/fo_idx_code_mts.mst.zip":
        return 200, futopt_master()
    if path == "/common/master/fo_stk_code_mts.mst.zip":
        return 200, futopt_stock_master()
    if path == "/oauth2/token":
        return 200, {"access_token": "mock-toss-token", "expires_in": 86400}
    syms = [s for s in get("symbols").split(",") if s]
    if p == "/stocks":
        return ok([{"symbol": s, "name": NAMES.get(s, f"모의 {s}"), "currency": ccy(s)} for s in syms])
    if p == "/prices":
        return ok([{"symbol": s, "lastPrice": fmt(s, price(s)), "currency": ccy(s), "timestamp": now()} for s in syms])
    if p == "/orderbook":
        return ok(toss_book(get("symbol")))
    if p == "/candles":
        s, n, before = get("symbol"), int(get("count", "200")), get("before")
        if get("interval") != "1d":
            # 시각은 봉이 끝난 시각. 24시간 이어지는 봉을 before로 며칠이든 거슬러 받을 수 있다
            end = datetime.fromisoformat(before) if before else datetime.now(KST).replace(second=0, microsecond=0) + timedelta(minutes=1)
            m0 = int(end.timestamp()) // 60

            def at(m):
                wave = .01 * (math.sin(m / 97) - math.sin(time.time() / 60 / 97))
                return snap(s, price(s) * (1 + wave + random.Random(f"{s}{m}").gauss(0, .0004)))
            ps = [at(m0 - i) for i in range(n + 1)]
            rows = [((end - timedelta(minutes=i)).isoformat(), ps[i + 1], max(ps[i:i + 2]), min(ps[i:i + 2]), ps[i],
                     1000 + (m0 - i) % 997) for i in range(n)]
            more = (end - timedelta(minutes=n)).isoformat()
        else:
            all_ = [(f"{d}T00:00:00.000+09:00", *r) for d, *r in reversed(series(s))]
            all_ = [r for r in all_ if not before or r[0] < before]
            rows, more = all_[:n], all_[n - 1][0] if len(all_) > n else None
        keys = ("timestamp", "openPrice", "highPrice", "lowPrice", "closePrice")
        return ok({"candles": [dict(zip(keys, (r[0], *(fmt(s, x) for x in r[1:5]))), volume=str(r[5]), currency=ccy(s))
                               for r in rows], "nextBefore": more})
    if p.startswith("/stocks/") and p.endswith("/investor-trading"):
        s, n = p.split("/")[2], int(get("count", "10"))
        if not kr(s):
            return 400, {"error": {"code": "unsupported-market", "message": "mock: KR only"}}

        def net(v):
            return {"buyVolume": str(max(v, 0)), "sellVolume": str(max(-v, 0)), "netBuyVolume": str(v)}
        kinds = ("financialInvestment", "insurance", "trust", "privateEquityFund", "bank",
                 "otherFinancialInstitution", "pensionFund")
        rows = []
        for d, *_, vol in list(reversed(series(s)))[:n]:
            r = random.Random(f"flow{s}{d}")
            f, parts = int(vol * r.uniform(-.2, .2)), [int(vol * r.uniform(-.05, .05)) for _ in kinds]
            # 오늘은 장중 잠정치: 외국인과 기관 합계만 있다
            live = str(d) >= now()[:10]
            rows.append({"date": str(d), "updatedAt": now(), "foreigner": net(f),
                         "individual": None if live else net(-f - sum(parts)),
                         "institution": {**net(sum(parts)),
                                         "breakdown": None if live else {k: net(v) for k, v in zip(kinds, parts)}},
                         "otherCorporation": None if live else net(0), "cfd": None,
                         "foreignerHolding": None if live else {"holdingRate": f"{r.uniform(.45, .46):.4f}"}})
        return ok({"records": rows, "nextUntil": None})
    if p.startswith("/stocks/") and p.endswith("/short-selling"):
        s, n = p.split("/")[2], int(get("count", "10"))
        if not kr(s):
            return 400, {"error": {"code": "unsupported-market", "message": "mock: KR only"}}
        # 그날 값은 저녁에 나오므로 오늘은 뺀다
        days = [r for r in reversed(series(s)) if str(r[0]) < now()[:10]][:n]
        rows = []
        for d, _, _, _, c, vol in days:
            rate = random.Random(f"short{s}{d}").uniform(.005, .12)
            rows.append({"date": str(d), "updatedAt": f"{d}T17:25:43+09:00", "shortSellingVolume": str(int(vol * rate)),
                         "shortSellingAmount": str(int(vol * rate * c)), "shortSellingVolumeRate": f"{rate:.5f}",
                         "shortSellingAmountRate": f"{rate:.5f}"})
        return ok({"records": rows, "nextUntil": None})
    if p == "/rankings":
        pick = [s for s in NAMES if (ccy(s) == "KRW") == (get("marketCountry", get("market", "KR")) == "KR")]
        return ok({"rankedAt": now(), "rankings": [
            {"rank": i + 1, "symbol": s, "price": {"lastPrice": fmt(s, price(s)), "changeRate": f"{.03 - i * .02:.4f}"},
             "tradingVolume": str(10**6 * (9 - i)), "tradingAmount": str(10**11 * (9 - i))} for i, s in enumerate(pick)]})
    if p == "/exchange-rate":
        return ok({"rate": "1400.00", "baseCurrency": "USD", "quoteCurrency": "KRW", "timestamp": now()})
    if p == "/accounts":
        return ok([{"accountSeq": ACCOUNT, "accountNo": "10000000001", "accountType": "BROKERAGE"}])
    if p == "/buying-power":
        c = get("currency", "KRW")
        return ok({"currency": c, "cashBuyingPower": str(round(cash[c], 2 if c == "USD" else None))})
    if p == "/holdings":
        return ok(toss_holdings(get("symbol")))
    if p == "/orders" and method == "POST":
        return ok({"orderId": new_order("toss", body["symbol"], body["side"], body.get("quantity"), body.get("price"),
                                        body.get("orderAmount"), body.get("clientOrderId", ""))["id"],
                   "clientOrderId": body.get("clientOrderId")})
    if p == "/orders":
        rows = [o for o in orders.values() if o["broker"] == "toss"
                and (o["status"] == "PENDING") == (get("status") == "OPEN") and get("symbol", o["sym"]) == o["sym"]]
        return ok({"orders": [order_json(o) for o in reversed(rows)], "hasNext": False})
    if p.startswith("/orders/"):
        o = orders.get(p.split("/")[2])
        if not o:
            return miss
        if method == "POST":
            cancel(o)
            return ok({"orderId": o["id"]})
        return ok(order_json(o))
    if p == "/conditional-orders" and method == "POST":
        with lock:
            seq[0] += 1
            cid = f"cond-{seq[0]}"
            conds[cid] = dict(body, conditionalOrderId=cid, status="PENDING", createdAt=now())
        return ok({"conditionalOrderId": cid})
    if p == "/conditional-orders":
        rows = [c for c in conds.values() if (c["status"] == "PENDING") == (get("status") == "OPEN")]
        return ok({"conditionalOrders": rows, "hasNext": False})
    if p.startswith("/conditional-orders/"):
        c = conds.get(p.split("/")[2])
        if not c:
            return miss
        if method == "DELETE":
            c["status"] = "CANCELED"
        return ok(c)
    return 501, {"error": {"code": "mock-unhandled", "message": f"mock_broker.py has no {method} {path}"}}


# ---------------------------------------------------------------- 한국투자증권 장내채권

def bonds():
    """만기별 국고채와 회사채 (코드, 이름, 발행일, 상환일)"""
    y = (datetime.now(KST) - timedelta(days=10)).year  # 1월 초에는 1월 6일 발행분이 아직 없다
    out = [(f"KR10350{i}GG9{i}", f"국고03{i}00-{(y + t) % 100}06(26-{i})", f"{y}0106", f"{y + t}0106")
           for i, t in enumerate((3, 5, 10, 30, 2, 20, 50), 1)]
    out.append(("KR103508GG98", f"국고01500-{(y + 1) % 100}12(22-8)", f"{y - 4}1210", f"{y + 1}1210"))
    return out + [(f"KR600593{i}G11", f"삼성전자{i}", f"{y}0106", f"{y + i}0601") for i in (1, 2)]


def zipped(name, data):
    z = io.BytesIO()
    with zipfile.ZipFile(z, "w", zipfile.ZIP_DEFLATED) as f:
        f.writestr(name, data)
    return z.getvalue()


def futopt_months():
    """이번 달은 만기가 지났을 수 있어 다음 달부터"""
    d = datetime.now(KST)
    return [((d.month + i) // 12 + d.year, (d.month + i) % 12 + 1) for i in range(12)]


def futopt_weeks(weekday):
    """앞으로 세 번 오는 그 요일(월 0, 목 3): (연, 월, 주차)"""
    d = datetime.now(KST).date()
    d += timedelta(days=(weekday - d.weekday()) % 7 + 7)
    return [(x.year, x.month, (x.day - 1) // 7 + 1) for x in (d, d + timedelta(days=7), d + timedelta(days=14))]


def futopt_master():
    """코스피200·미니·코스닥150 선물과 옵션, 위클리 옵션"""
    yms = futopt_months()
    k200, kq = "2001|KOSPI200", "3003|KSQ150"
    rows = [f"1|A01{y % 10}{m:02}|KR4|F {y}{m:02}| |00000.00|1|{k200}" for y, m in yms if m % 3 == 0]
    rows += [f"3|A06{y % 10}{m:02}|KR4|코스닥150F {y}{m:02}| |00000.00|1|{kq}" for y, m in yms if m % 3 == 0]
    rows += [f"B|A05{y % 10}{m:02}|KR4|미니F {y}{m:02}| |00000.00|1|{k200}" for y, m in yms[:6]]
    grid = lambda mid, step: [mid + step * i for i in range(-8, 9)]
    opt = lambda kind, code, name, k, mid, under: f"{kind}|{code}|KR4|{name}   {k:,.1f}|{1 if k == mid else 2}|{k:08.2f}| |{under}"
    for i, (y, m) in enumerate(yms[:3]):
        for c, cp in enumerate("CP"):
            for k in grid(800, 2.5):
                rows.append(opt("56"[c], f"{'BC'[c]}01{y % 10}{m:02}{int(k)}", f"{cp} {y}{m:02}", k, 800, k200))
                rows.append(opt("DE"[c], f"{'BC'[c]}05{y % 10}{m:02}{int(k)}", f"미니{cp} {y}{m:02}", k, 800, k200))
            for j, k in enumerate(grid(1275, 25)):
                rows.append(opt("JK"[c], f"{'BC'[c]}06{y % 10}{m:02}{j:03}", f"코스닥150{cp} {y}{m:02}", k, 1275, kq))
    for day, tag, kinds, kq_kinds, mark in ((3, "09", "LM", "PQ", ""), (0, "AF", "NO", "RS", "M ")):
        for i, (y, m, w) in enumerate(futopt_weeks(day)):
            for c, cp in enumerate("CP"):
                name = f"{mark}{cp} {y % 100}{m:02}W{w}"
                rows += [opt(kinds[c], f"{'BC'[c]}{tag}{i}W{int(k)}", f"위클리{name}", k, 800, k200) for k in grid(800, 2.5)]
                rows += [opt(kq_kinds[c], f"{'BC'[c]}{'J' if day else 'K'}6{i}W{j:03}", f"코스닥위클리{name}", k, 1275, kq)
                         for j, k in enumerate(grid(1275, 25))]
    return zipped("fo_idx_code_mts.mst", "\n".join(rows).encode("cp949"))


def futopt_stock_master():
    """삼성전자 선물과 옵션, 선물만 있는 삼성전기"""
    yms, rows = futopt_months(), []
    for y, m in yms[:4]:
        rows.append(f"1|A11{y % 10}{m:02}|KR4|삼성전자   F {y}{m:02} (  10)| |00000.00|1|005930|삼성전자")
        rows.append(f"1|AEM{y % 10}{m:02}|KR4|삼성전기   F {y}{m:02} (  10)| |00000.00|1|009150|삼성전기")
        for c, cp in enumerate("CP"):
            for j, k in enumerate(range(150000, 205000, 5000)):
                rows.append(f"{'56'[c]}|{'BC'[c]}11{y % 10}{m:02}{j:03}|KR4|삼성전자   {cp} {y}{m:02}   {k:,}(  10)|{1 if k == 180000 else 2}|{k:08}| |005930|삼성전자")
    return zipped("fo_stk_code_mts.mst", "\n".join(rows).encode("cp949"))


def futopt(code):
    """(현재가, 기준가, 매도 5단계, 매수 5단계). 1초마다 바뀐다"""
    stock, fut = code[1:3] in ("11", "EM"), code[0] == "A"
    if stock:
        base, step = (176000.0, 100) if fut else (5900.0, 50)
    else:
        base, step = (1275.0 if code[1:3] == "06" else 800.0, 0.05) if fut else (12.0, 0.05)
    mid = round(base + random.Random(f"{code}{int(time.time())}").randint(-20, 20) * step, 2)
    r = random.Random(f"{code}{time.time()}")
    side = lambda sign, first: [(round(mid + sign * (i + first) * step, 2), r.randint(1, 300)) for i in range(5)]
    return mid, base, side(1, 1), side(-1, 0)


def futopt_rest(path, code):
    p, base, asks, bids = futopt(code)
    head = {"futs_prpr": f"{p:.2f}", "futs_prdy_vrss": f"{p - base:.2f}", "prdy_vrss_sign": "2" if p > base else "5" if p < base else "3",
            "futs_prdy_ctrt": f"{(p / base - 1) * 100:.2f}", "acml_vol": "123456"}
    if path.endswith("/inquire-price"):
        return {"rt_cd": "0", "output1": head | {"futs_oprc": f"{base:.2f}", "futs_hgpr": f"{base + 1:.2f}", "futs_lwpr": f"{base - 1:.2f}",
                                               "hts_otst_stpl_qty": "250000", "hts_ints_vltl": "0.4855" if code[1:3] == "11" else "18.25", "delta_val": "0.5100"}}
    o = {"aspr_acpt_hour": datetime.now(KST).strftime("%H%M%S"), "total_askp_rsqn": str(sum(q for _, q in asks)),
         "total_bidp_rsqn": str(sum(q for _, q in bids))}
    for side, rows in (("askp", asks), ("bidp", bids)):
        for i, (x, q) in enumerate(rows, 1):
            o |= {f"futs_{side}{i}": f"{x:.2f}", f"{side}_rsqn{i}": str(q)}
    return {"rt_cd": "0", "output1": head, "output2": o}


def futopt_frame(tr, code):
    """웹소켓 한 건: `0|TR|건수|값^값^…`"""
    p, base, asks, bids = futopt(code)
    hms, sign = datetime.now(KST).strftime("%H%M%S"), "2" if p > base else "5" if p < base else "3"
    if tr.endswith("ASP0"):
        pad = [(0, 0)] * 5 if tr == "H0ZFASP0" else []  # 주식선물은 10호가 (6호가부터는 비움)
        lv = lambda i: [f"{x[i]:.2f}" if i == 0 else str(x[i]) for x in asks + pad + bids + pad]
        f = [code, hms, *lv(0), *["1"] * (10 + 2 * len(pad)), *lv(1), "5", "5", str(sum(q for _, q in asks)), str(sum(q for _, q in bids)), "0", "0"]
        if tr == "H0ZOASP0":
            f += ["0"] * 30
    else:
        diff, rate, ohl = f"{p - base:.2f}", f"{(p / base - 1) * 100:.2f}", [f"{base + x:.2f}" for x in (0, 1, -1)]
        if code[0] == "A":
            head = [f"{p:.2f}", sign, diff, rate] if tr == "H0ZFCNT0" else [diff, sign, rate, f"{p:.2f}"]
            f = [code, hms, *head, *ohl, "3", "123456"] + ["0"] * 39
            f[18] = "250000"
        else:
            f = [code, hms, f"{p:.2f}", sign, diff, rate, *ohl, "3", "123456"] + ["0"] * 47
            f[13], f[28], f[33] = "250000", "0.51", "18.25"
    return f"0|{tr}|001|{'^'.join(f)}".encode()


def futopt_push(sock):
    while sock in sockets:
        try:
            for tr, code in sorted(sock.topics):
                sock.send(futopt_frame(tr, code))
            sock.send({"header": {"tr_id": "PINGPONG", "datetime": now()}})
        except OSError:
            return
        time.sleep(0.5)


def bond_master():
    cell = lambda s, n: s.encode("cp949").ljust(n)  # 실제 파일처럼 107바이트 고정폭
    rows = [b"F902" + c.encode() + cell(n, 40) + f"13{i}{i}{m}{'':24}N".encode() for c, n, i, m in bonds()]
    rows.append(cell("F9MML11         서울도철등당월물", 107))
    return zipped("bond_code.mst", b"".join(r + b"\n" for r in rows))


def kis(path, code):
    if path.endswith("/tokenP"):
        return {"access_token": "mock-kis-token", "expires_in": 86400, "token_type": "Bearer"}
    if path.endswith("/Approval"):
        return {"approval_key": "mock-kis-approval"}
    if "/domestic-futureoption/" in path:
        return futopt_rest(path, code)
    if "/domestic-stock/" in path:
        return {"rt_cd": "0", "msg_cd": "MCA00000", "msg1": "정상처리 되었습니다.", "output": {"stck_prpr": fmt(code, price(code))}}
    base = 9800 + int(hashlib.md5(code.encode()).hexdigest(), 16) % 400
    r, mid = random.Random(f"{code}{int(time.time())}"), base + random.Random(f"{code}{int(time.time()) // 4}").randint(-3, 3)
    left = next((int(b[3][:4]) - datetime.now(KST).year for b in bonds() if b[0] == code), 3)
    level = 2.6 + 0.35 * math.log(max(left, 1)) - 0.004 * left + (0.6 if code.startswith("KR6") else 0)  # 우상향 곡선, 회사채는 그 위
    yld = lambda p: f"{level - (p - base) / 800:.3f}"
    if path.endswith("/inquire-price"):
        o = {"hts_kor_isnm": dict(b[:2] for b in bonds()).get(code, ""), "bond_prpr": f"{mid}.0", "bond_prdy_clpr": f"{base}.0",
             "bond_oprc": f"{base}.0", "bond_hgpr": f"{base + 5}.0", "bond_lwpr": f"{base - 5}.0", "ernn_rate": yld(mid),
             "acml_vol": "1250000"}
    else:
        o = {"aspr_acpt_hour": datetime.now(KST).strftime("%H%M%S")}
        for side, qty, rate, sign in (("askp", "askp", "seln", 1), ("bidp", "bidp", "shnu", -1)):
            rows = [(mid + (i if sign > 0 else 1 - i) * 1.5, r.randint(1, 500) * 1000) for i in range(1, 6)]
            for i, (p, q) in enumerate(rows, 1):
                o |= {f"bond_{side}{i}": f"{p:.1f}", f"{qty}_rsqn{i}": str(q), f"{rate}_ernn_rate{i}": yld(p)}
            o[f"total_{side}_rsqn"] = str(sum(q for _, q in rows))
    return {"rt_cd": "0", "msg_cd": "MCA00000", "msg1": "정상처리 되었습니다.", "output": o}


def kis_stock(tr, q, body):
    get = lambda k: q.get(k, [""])[0]
    s, head = get("PDNO") or body.get("PDNO", ""), {"rt_cd": "0", "msg_cd": "MCA00000", "msg1": "정상처리 되었습니다."}
    if tr == "CTPF1002R":
        return head | {"output": {"prdt_abrv_name": NAMES.get(s, f"모의 {s}")}}
    if tr == "TTTC8908R":
        return head | {"output": {"nrcvb_buy_amt": str(round(cash["KRW"]))}}
    if tr == "TTTC8434R":
        mine = [(x, n, a, price(x)) for x, (n, a) in sorted(held.items()) if kr(x)]
        buy, val, c = sum(n * a for _, n, a, _ in mine), sum(n * p for _, n, _, p in mine), round(cash["KRW"])
        return head | {
            "output1": [{"pdno": x, "prdt_name": NAMES.get(x, x), "hldg_qty": qstr(n), "ord_psbl_qty": qstr(n),
                         "pchs_avg_pric": f"{a:.4f}", "prpr": fmt(x, p), "evlu_amt": str(round(n * p)), "loan_amt": "0",
                         "evlu_pfls_amt": str(round(n * (p - a))), "evlu_pfls_rt": f"{(p / a - 1) * 100:.2f}"} for x, n, a, p in mine],
            "output2": [{"dnca_tot_amt": str(c), "prvs_rcdl_excc_amt": str(c), "pchs_amt_smtl_amt": str(round(buy)),
                         "evlu_amt_smtl_amt": str(round(val)), "evlu_pfls_smtl_amt": str(round(val - buy)), "tot_evlu_amt": str(round(c + val))}]}
    if tr == "TTTC8715R":
        return head | {"output1": [], "output2": {}}
    if tr in ("TTTC0084R", "TTTC0081R"):
        rows = [o for o in orders.values() if o["broker"] == "kis" and (o["status"] == "PENDING" or tr == "TTTC0081R")]
        return head | {"output" if tr == "TTTC0084R" else "output1": [
            {"odno": o["id"], "orgn_odno": "", "ord_gno_brno": "06010", "pdno": o["sym"], "prdt_name": NAMES.get(o["sym"], o["sym"]),
             "ord_qty": o["qty"], "psbl_qty": o["qty"], "rmn_qty": qstr(float(o["qty"]) - float(o["filled"])), "tot_ccld_qty": o["filled"],
             "ord_unpr": o["price"] or "0", "ord_tmd": o["at"][11:19].replace(":", ""), "sll_buy_dvsn_cd": "02" if o["side"] == "BUY" else "01",
             "ord_dvsn_cd": "00" if o["price"] else "01", "ord_dvsn_name": "지정가" if o["price"] else "시장가",
             "cncl_yn": "Y" if o["status"] == "CANCELED" else "N", "rjct_qty": "0", "excg_id_dvsn_cd": "KRX"} for o in rows]}
    if tr in ("TTTC0011U", "TTTC0012U"):
        o = new_order("kis", s, "BUY" if tr == "TTTC0012U" else "SELL", body["ORD_QTY"], body["ORD_UNPR"] if body["ORD_DVSN"] == "00" else None)
        return head | {"output": {"KRX_FWDG_ORD_ORGNO": "06010", "ODNO": o["id"], "ORD_TMD": "100000"}}
    if tr == "TTTC0013U":
        o = orders.get(body["ORGN_ODNO"])
        if not o or o["status"] != "PENDING":
            return {"rt_cd": "1", "msg_cd": "APBK0344", "msg1": "mock: 원주문 없음"}
        cancel(o)
        seq[0] += 1
        return head | {"output": {"ODNO": f"{seq[0]:07d}"}}
    return {"rt_cd": "1", "msg_cd": "MOCK", "msg1": f"mock_broker.py has no TR {tr}"}


def toss_book(s):
    asks, bids = book(s)
    lv = lambda rows: [{"price": fmt(s, p), "volume": str(v)} for p, v in rows]
    return {"symbol": s, "asks": lv(asks), "bids": lv(bids), "timestamp": now(), "currency": ccy(s)}


# ---------------------------------------------------------------- kiwoom REST (TR은 api-id 헤더로 고른다)

def kiwoom(tr, path, body):
    s = body.get("stk_cd", "")
    s = s[1:] if len(s) == 7 and s[0] == "A" and kr(s[1:]) else s  # "A005930"만 떼고 AAPL은 그대로
    hms = datetime.now(KST).strftime("%H%M%S")
    if path == "/oauth2/token":
        return {"token": "mock-kiwoom-token", "token_type": "bearer", "expires_dt": "20991231235959"}
    if path == "/oauth2/revoke":
        return {}
    if tr in ("ka10001", "usa20101", "ka10004"):
        asks, bids = book(s)
        base, p = series(s)[-2][4], price(s)
        v = {"stk_nm": NAMES.get(s, f"모의 {s}"), "cur_prc": f"{'+' if p >= base else '-'}{fmt(s, p)}",
             "base_pric": fmt(s, base), "pred_pre": fmt(s, p - base), "flu_rt": f"{(p / base - 1) * 100:+.2f}",
             "trde_qty": "1234567", "open_pric": fmt(s, base), "high_pric": fmt(s, max(p, base)),
             "low_pric": fmt(s, min(p, base)), "upl_pric": fmt(s, base * 1.3), "bid_tm": hms, "bid_req_base_tm": hms}
        for i in range(10):
            for side, rows in (("sel", asks), ("buy", bids)):
                a, n = fmt(s, rows[i][0]), str(rows[i][1])
                v[f"{side}_{i + 1}bid"], v[f"{side}_{i + 1}bid_req"] = a, n
                pre = f"{side}_fpr" if i == 0 else f"{side}_{i + 1}th_pre"
                v[f"{pre}_bid"], v[f"{pre}_req"] = a, n
        return v
    if tr in ("ka10081", "usa06012"):
        rows = [{"dt": d.strftime("%Y%m%d"), "open_pric": fmt(s, o), "high_pric": fmt(s, h), "low_pric": fmt(s, l),
                 "cur_prc": fmt(s, c)} for d, o, h, l, c, _ in reversed(series(s))]
        return {"stk_dt_pole_chart_qry" if tr == "ka10081" else "result_list": rows}
    if tr == "ka00001":
        return {"acctNo": "1000000001"}
    if tr == "kt00001":
        c = str(round(cash["KRW"]))
        return {"entr": c, "d2_entra": c, "ord_alow_amt": c, "pymn_alow_amt": c}
    if tr == "ust21110":
        c = f"{cash['USD']:.2f}"
        return {"result_list": [{"crnc_code": "USD", "fc_entra": c, "fc_ord_alowa": c, "fc_pymn_alowa": c}]}
    if tr in ("kt00011", "ust31490"):
        c = cash[ccy(s)]
        return {"min_ord_alow_amt": f"{c:.0f}", "min_ord_alowa": f"{c:.2f}", "min_ord_alowq": str(int(c / float(body["uv"])))}
    if tr in ("kt00018", "ust21070"):
        us = tr == "ust21070"
        mine = [(x, n, a, price(x)) for x, (n, a) in sorted(held.items()) if kr(x) != us]
        buy, val = sum(n * a for _, n, a, _ in mine), sum(n * p for _, n, _, p in mine)
        rt = f"{(val / buy - 1) * 100:.2f}" if buy else "0"
        m = lambda v: f"{v:.2f}" if us else str(round(v))
        if us:
            return {"tot_prch_amt": m(buy), "tot_evlt_amt": m(val), "tot_pl_amt": m(val - buy), "tot_pl_rt": rt,
                    "result_list": [{"stk_cd": x, "frgn_stk_nm": NAMES.get(x, x), "poss_qty": qstr(n),
                                     "sell_alowq": qstr(n), "frgn_stk_book_uv": m(a), "now_pric": m(p),
                                     "evlt_amt": m(n * p), "pl_amt": m(n * (p - a)), "pl_rt": f"{(p / a - 1) * 100:.2f}"}
                                    for x, n, a, p in mine]}
        return {"tot_pur_amt": m(buy), "tot_evlt_amt": m(val), "tot_evlt_pl": m(val - buy), "tot_prft_rt": rt,
                "acnt_evlt_remn_indv_tot": [
                    {"stk_cd": "A" + x, "stk_nm": NAMES.get(x, x), "rmnd_qty": qstr(n), "trde_able_qty": qstr(n),
                     "pur_pric": m(a), "cur_prc": m(p), "evlt_amt": m(n * p), "evltv_prft": m(n * (p - a)),
                     "prft_rt": f"{(p / a - 1) * 100:.2f}", "crd_tp": "00"} for x, n, a, p in mine]}
    if tr in ("ka10075", "kt00007", "ust21050", "ust21510"):
        us = tr.startswith("ust")
        rows = [o for o in orders.values() if o["broker"] == "kiwoom" and kr(o["sym"]) != us
                and (o["status"] == "PENDING" or tr in ("kt00007", "ust21510"))]
        key = {"ka10075": "oso", "kt00007": "acnt_ord_cntr_prps_dtl"}.get(tr, "result_list")
        return {key: [kiwoom_order(o) for o in rows]}
    if tr == "ka10074":
        return {"rlzt_pl": "0", "tot_sell_amt": "0", "trde_cmsn": "0", "trde_tax": "0", "dt_rlzt_pl": []}
    if tr == "ka10072":
        return {"dt_stk_div_rlzt_pl": []}
    if tr == "ust21630":
        return {"tot_tdy_pl_amt": "0", "result_list": []}
    if tr in ("kt10000", "kt10001", "ust20000", "ust20001"):
        o = new_order("kiwoom", s, "BUY" if tr.endswith("0") else "SELL", body["ord_qty"], body["ord_uv"])
        return {"ord_no": o["id"]}
    if tr in ("kt10003", "ust20003"):
        o = orders.get(body["orig_ord_no"])
        if not o:
            return {"return_code": 20, "return_msg": "mock: 원주문 없음"}
        cancel(o)
        seq[0] += 1
        return {"ord_no": f"{seq[0]:07d}"}
    return {"return_code": 2, "return_msg": f"mock_broker.py has no TR {tr} {path}"}


def kiwoom_order(o):
    buy, left = o["side"] == "BUY", float(o["qty"]) - float(o["filled"])
    side, t = ("매수" if buy else "매도"), o["at"][11:19].replace(":", "")
    state = {"PENDING": "접수", "FILLED": "체결", "CANCELED": "취소"}[o["status"]]
    kind = "보통" if o["price"] else "시장가"
    return {"ord_no": o["id"], "stk_cd": o["sym"], "stk_nm": NAMES.get(o["sym"], o["sym"]),
            "frgn_stk_nm": NAMES.get(o["sym"], o["sym"]), "ord_qty": o["qty"], "oso_qty": qstr(left),
            "ord_remnq": qstr(left), "cntr_qty": o["filled"], "ord_pric": o["price"] or "0", "ord_uv": o["price"] or "0",
            "tm": t, "ord_tm": t, "ord_time": t, "io_tp_nm": ("+" if buy else "-") + side, "slby_tp_nm": side,
            "trde_tp": kind, "frgn_trde_nm": kind, "ord_stt": state, "ord_stat": state, "acpt_tp": state,
            "stex_tp": "ND" if not kr(o["sym"]) else "1", "sor_yn": "N", "ori_ord": ""}


# ---------------------------------------------------------------- websocket

class Socket:
    def __init__(self, conn, broker):
        self.conn, self.broker, self.login, self.topics, self.lock = conn, broker, False, set(), threading.Lock()

    def send(self, obj, op=1):
        data = obj if isinstance(obj, bytes) else json.dumps(obj, ensure_ascii=False).encode()
        n = len(data)
        head = bytes([0x80 | op]) + (bytes([n]) if n < 126 else struct.pack("!BH", 126, n) if n < 65536
                                     else struct.pack("!BQ", 127, n))
        with self.lock:
            self.conn.sendall(head + data)

    def frames(self, rfile):
        while True:
            h = rfile.read(2)
            if len(h) < 2:
                return
            n = h[1] & 127
            if n >= 126:
                n = struct.unpack("!H" if n == 126 else "!Q", rfile.read(2 if n == 126 else 8))[0]
            mask, data = rfile.read(4), rfile.read(n)
            data = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
            op = h[0] & 15
            if op == 8:
                return
            if op == 9:
                self.send(data, 10)
            elif op == 1:
                yield data.decode()

    def serve(self, rfile):
        for text in self.frames(rfile):
            log.append({"at": now(), "broker": self.broker, "ws": text.replace("mock-kiwoom-token", "***")})
            if text == "PING":
                self.send({"type": "pong"})
                continue
            m = json.loads(text)
            if self.broker == "kis":
                if m["header"].get("tr_id") != "PINGPONG":
                    i = m["body"]["input"]
                    full = len(self.topics) >= 3  # 실제 서버에서 잰 한도 (2027-01-01)
                    if not full:
                        self.topics = self.topics | {(i["tr_id"], i["tr_key"])}
                    self.send({"header": {"tr_id": i["tr_id"], "tr_key": i["tr_key"], "encrypt": "N"},
                               "body": {"rt_cd": "1", "msg_cd": "OPSP0008", "msg1": "MAX SUBSCRIBE OVER"} if full else
                                       {"rt_cd": "0", "msg_cd": "OPSP0000", "msg1": "SUBSCRIBE SUCCESS"}})
                continue
            if self.broker == "toss":  # 마지막 선언이 곧 구독 전체
                self.topics = {f"{x['type']}:{c}" for x in m for c in x.get("codes", [])}
                self.send({"type": "subscriptions", "rejected": []})
            elif m["trnm"] == "LOGIN":
                for old in [x for x in sockets if x is not self and x.broker == self.broker and x.login]:  # 앱키당 연결 하나, 국내·미국 주소를 합쳐서
                    old.send({"trnm": "SYSTEM", "code": "R10001",
                              "message": "동일한 App key로 접속이 되었습니다. 기존 세션은 종료가 됩니다"})
                    old.send(struct.pack("!H", 1000) + b"Bye", 8)
                    old.login = False
                self.login = True
                self.send({"trnm": "LOGIN", "return_code": 0, "return_msg": ""})
            elif m["trnm"] in ("REG", "REMOVE"):
                t = {f"{k}:{i['jmcode'] if isinstance(i, dict) else i}"
                     for d in m["data"] for k in d["type"] for i in d["item"]}
                self.topics = self.topics | t if m["trnm"] == "REG" else self.topics - t
                self.send({"trnm": m["trnm"], "return_code": 0, "return_msg": ""})


def push(broker, topic, data):
    for s in list(sockets):
        if s.broker == broker and topic in s.topics:
            try:
                s.send({"type": "message", "topic": topic, "data": data} if broker == "toss" else data)
            except OSError:
                pass


def push_quote(s):
    p, n, m = price(s), random.randint(1, 500), "kr" if kr(s) else "us"
    push("toss", f"trade:{m}:{s}", {"price": fmt(s, p), "volume": str(n), "timestamp": now(), "currency": ccy(s)})
    push("toss", f"orderbook:{m}:{s}", toss_book(s))
    base, (asks, bids) = series(s)[-2][4], book(s)
    hms = datetime.now(KST).strftime("%H%M%S")
    trade = {"10": fmt(s, p), "11": fmt(s, p - base), "12": f"{(p / base - 1) * 100:.2f}", "13": "1234567",
             "15": f"{random.choice('+-')}{n}", "20": hms, "228": "101.50"}
    lv = {"21": hms, "121": str(sum(v for _, v in asks)), "125": str(sum(v for _, v in bids))}
    for i in range(10):
        lv |= {str(41 + i): fmt(s, asks[i][0]), str(61 + i): str(asks[i][1]),
               str(51 + i): fmt(s, bids[i][0]), str(71 + i): str(bids[i][1])}
    for kinds, values in ((("0B", "FE"), trade), (("0D", "FT"), lv)):
        k = kinds[0 if kr(s) else 1]
        push("kiwoom", f"{k}:{s}", {"trnm": "REAL", "data": [{"type": k, "name": "", "item": s, "values": values}]})


def ticker():
    """구독 중인 종목의 가격을 움직이고, 체결될 수 있는 주문을 접수 1초 뒤에 체결시킨다."""
    while True:
        time.sleep(0.5)
        for s in {t.rsplit(":", 1)[1] for w in list(sockets) if w.broker != "kis" for t in w.topics if "order:" not in t and not t.endswith(":")}:
            with lock:
                if s not in pinned:
                    prices[s] = snap(s, price(s) + random.choice((-1, 0, 1)) * tick(s))
            push_quote(s)
        for o in find_open("toss") + find_open("kiwoom"):
            age = datetime.now(KST) - datetime.fromisoformat(o["at"])
            if age.total_seconds() > 1 and marketable(o):
                fill(o)


pinned = set()


# ---------------------------------------------------------------- http

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a): pass

    def reply(self, status, body):
        data = body if isinstance(body, bytes) else json.dumps(body, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json;charset=UTF-8")
        self.send_header("Content-Length", str(len(data)))
        if status == 429:
            self.send_header("Retry-After", "1")
        self.end_headers()
        self.wfile.write(data)

    def handle_any(self):
        broker = "toss" if self.server.server_port == TOSS else "kiwoom"
        u, tr = urlsplit(self.path), self.headers.get("api-id", "")
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        if u.path.startswith("/_mock/"):
            return self.reply(200, control(u.path[7:], json.loads(raw or b"{}")))
        if self.headers.get("Upgrade", "").lower() == "websocket":
            return self.websocket("kis" if u.path == "/tryitout" else broker)
        stock = u.path.startswith("/uapi/domestic-stock/v1/trading/") or u.path.endswith("/search-stock-info")
        if stock:
            tr = self.headers.get("tr_id", "")
        key = tr or f"{self.command} {u.path}"
        try:
            body = json.loads(raw or b"{}")
        except ValueError:
            body = {}  # 토스 토큰 요청은 폼 형식
        entry = {"at": now(), "broker": broker, "request": key, "query": u.query}
        log.append(entry | ({} if u.path.startswith("/oauth2") else {"body": body}))
        with lock:
            f = next((f for f in faults if f["on"] == key), None)
            if f:
                f["times"] -= 1
                if f["times"] <= 0:
                    faults.remove(f)
        kind = f["kind"] if f else None
        if kind and kind.isdigit():
            return self.reply(int(kind), {"error": {"code": "mock-fault", "message": "mock fault"},
                                          "return_code": 1, "return_msg": "mock fault"})
        if stock:
            status, out = 200, kis_stock(tr, parse_qs(u.query), body)
        elif broker == "toss":
            status, out = toss(self.command, u.path, parse_qs(u.query), body)
        else:
            status, out = 200, {"return_code": 0, "return_msg": ""} | kiwoom(tr, u.path, body)
        if "mock_broker.py has no" in str(out):
            print(f"unhandled: {key} {u.path}", flush=True)
        if kind == "drop":  # 증권사는 처리했지만 응답이 오지 않는 상황
            self.close_connection = True
            return self.connection.shutdown(2)
        self.reply(status, out)

    do_GET = do_POST = do_DELETE = handle_any

    def websocket(self, broker):
        accept = hashlib.sha1((self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode())
        self.send_response(101)
        for k, v in (("Upgrade", "websocket"), ("Connection", "Upgrade"),
                     ("Sec-WebSocket-Accept", base64.b64encode(accept.digest()).decode())):
            self.send_header(k, v)
        self.end_headers()
        self.wfile.flush()
        self.close_connection = True
        s = Socket(self.connection, broker)
        sockets.append(s)
        if broker == "kis":
            threading.Thread(target=futopt_push, args=(s,), daemon=True).start()
        try:
            s.serve(self.rfile)
        except OSError:
            pass
        finally:
            sockets.remove(s)


def control(cmd, a):
    if cmd == "log":
        return log
    if cmd == "price":
        prices[a["symbol"]] = float(a["price"])
        pinned.add(a["symbol"])
        push_quote(a["symbol"])
    elif cmd == "fault":
        faults.append({"on": a["on"], "kind": a["kind"], "times": int(a.get("times", 1))})
    return {"ok": True, "faults": faults, "pinned": sorted(pinned)}


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address):
        if not isinstance(sys.exc_info()[1], (ConnectionError, BrokenPipeError)):
            super().handle_error(request, client_address)


if __name__ == "__main__":
    servers = [Server(("127.0.0.1", p), Handler) for p in (TOSS, KIWOOM)]
    threading.Thread(target=ticker, daemon=True).start()
    threading.Thread(target=servers[1].serve_forever, daemon=True).start()
    print("ready", flush=True)
    servers[0].serve_forever()
