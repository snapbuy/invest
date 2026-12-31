//! 증권사 응답 예시(`tests/fixtures`)를 조금씩 바꿔 읽혀 보고, 달라지는 결과를 파일로 고정한다.
//!
//! [`check`]는 예시 하나로 네 가지를 본다.
//! - 정상 응답의 결과
//! - 필드가 하나씩 빠지거나 null이 되면 달라지는 결과
//! - 문자열이던 값이 숫자로 바뀌면 달라지는 결과
//! - 모르는 필드가 늘어도 결과가 그대로인지
//!
//! 결과는 예시 옆의 `.txt`와 비교한다. 일부러 바꿨으면 `UPDATE_RESPONSES=1 cargo test response`로 다시 쓰고
//! `git diff`로 확인한다. 예시를 더하는 방법은 `tests/fixtures/README.md`에 있다.
#![allow(dead_code)]

use std::path::PathBuf;

use serde_json::{json, Value};

/// 예시에 쓸 수 있는 계좌번호. 공개 저장소라 실제 번호가 들어오면 실패한다
const FAKE_ACCOUNTS: [&str; 2] = ["10000000001", "1234567890"];

fn dir() -> PathBuf {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let found = here.ancestors().map(|p| p.join("tests/fixtures")).find(|p| p.is_dir());
    found.expect("tests/fixtures 폴더")
}

/// `name`은 확장자를 뺀 경로 (`"toss/holdings"`)
pub fn fixture(name: &str) -> Value {
    let path = dir().join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}.json: {e}"));
    for p in fields(&v) {
        let key = p.rsplit('/').next().unwrap().to_ascii_lowercase();
        if matches!(key.as_str(), "accountno" | "acctno" | "acnt_no" | "cano") {
            let no = v.pointer(&p).and_then(Value::as_str).unwrap_or_default();
            assert!(FAKE_ACCOUNTS.contains(&no), "{name}.json {p}: 가짜 계좌번호만 넣으세요");
        }
    }
    v
}

/// 예시 `name`을 `show`로 읽은 결과를 `<report>.txt`와 비교한다
pub async fn check(name: &str, report: &str, show: impl AsyncFn(&Value) -> String) {
    check_value(fixture(name), report, show).await;
}

/// 응답 여러 개를 함께 쓰는 화면. `show`는 `{"예시 이름": 응답}`을 받는다
pub async fn check_all(dir: &str, names: &[&str], report: &str, show: impl AsyncFn(&Value) -> String) {
    let all: serde_json::Map<_, _> = names.iter().map(|n| (n.to_string(), fixture(&format!("{dir}/{n}")))).collect();
    check_value(Value::Object(all), report, show).await;
}

async fn check_value(v: Value, report: &str, show: impl AsyncFn(&Value) -> String) {
    let base = clean(&show(&v).await);
    assert_eq!(clean(&show(&with_unknown(&v)).await), base, "{report}: 모르는 필드가 늘면 결과가 달라짐");

    let (mut missing, mut unread, mut numbers) = (String::new(), Vec::new(), String::new());
    for p in fields(&v) {
        let gone = clean(&show(&without(&v, &p)).await);
        let null = clean(&show(&replaced(&v, &p, Value::Null)).await);
        if gone != base {
            missing += &changes(&p, &base, &gone);
        }
        if null != gone {
            missing += &changes(&format!("{p} (null일 때만)"), &base, &null);
        }
        if gone == base && null == base {
            unread.push(p.clone());
        }
        if let Some(n) = v.pointer(&p).and_then(as_number) {
            let got = clean(&show(&replaced(&v, &p, n)).await);
            if got != base {
                numbers += &changes(&p, &base, &got);
            }
        }
    }
    let none = |s: String| if s.is_empty() { "(없음)\n".into() } else { s };
    let out = format!(
        "# 정상\n{base}\n\n# 필드가 빠지거나 null이면\n{}\n# 빠져도 결과가 같은 필드\n{}\n# 문자열이 숫자로 바뀌면\n{}",
        none(missing),
        none(unread.iter().map(|p| format!("{p}\n")).collect()),
        none(numbers)
    );
    golden(report, &out);
}

/// 오류 응답 예시 하나. `body`가 문자열이면 JSON이 아닌 본문
pub struct ErrorCase {
    pub name: String,
    pub status: u16,
    pub body: String,
}

/// 오류 예시 모음을 하나씩 `show`로 읽은 결과를 `<report>.txt`와 비교한다. 재시도로 쉬는 시간이 겹치게 함께 돌린다
pub async fn check_errors(name: &str, report: &str, show: impl AsyncFn(&ErrorCase) -> String) {
    let cases = fixture(name);
    let cases = cases.as_array().expect("오류 예시는 배열");
    let run = |c: &Value| {
        let body = c["body"].as_str().map_or_else(|| c["body"].to_string(), String::from);
        let (name, status) = (c["name"].as_str().unwrap().to_string(), c["status"].as_u64().unwrap() as u16);
        let (case, show) = (ErrorCase { name, status, body }, &show);
        async move { format!("# {} (HTTP {})\n{}\n", case.name, case.status, clean(&show(&case).await)) }
    };
    let got = futures_util::future::join_all(cases.iter().map(run)).await;
    golden(report, &got.join("\n"));
}

fn golden(report: &str, got: &str) {
    let path = dir().join(format!("{report}.txt"));
    if std::env::var_os("UPDATE_RESPONSES").is_some() {
        return std::fs::write(&path, got).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
    assert!(
        want == got,
        "tests/fixtures/{report}.txt와 다름 (- 고정한 결과, + 지금)\n{}\n일부러 바꿨으면 UPDATE_RESPONSES=1로 다시 쓰세요",
        changes("", &want, got)
    );
}

/// 색을 지우고 줄 끝 공백을 뺀다
fn clean(s: &str) -> String {
    let mut out = String::new();
    let mut parts = s.split("\x1b[");
    out += parts.next().unwrap_or_default();
    for p in parts {
        out += p.split_once('m').map_or(p, |x| x.1);
    }
    out.trim_end().lines().map(str::trim_end).collect::<Vec<_>>().join("\n")
}

/// 한쪽에만 있는 줄
fn changes(title: &str, old: &str, new: &str) -> String {
    let only = |a: &str, b: &str, mark: &str| {
        let mut rest: Vec<&str> = b.lines().collect();
        let mut out = String::new();
        for l in a.lines() {
            match rest.iter().position(|x| *x == l) {
                Some(i) => drop(rest.remove(i)),
                None => out += &format!("  {mark} {}\n", l.trim_start()),
            }
        }
        out
    };
    format!("{title}\n{}{}", only(old, new, "-"), only(new, old, "+"))
}

/// 모든 필드의 위치 (JSON 포인터). 배열의 칸 자체는 넣지 않는다
fn fields(v: &Value) -> Vec<String> {
    fn walk(v: &Value, at: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => o.iter().for_each(|(k, x)| {
                let p = format!("{at}/{k}");
                out.push(p.clone());
                walk(x, &p, out);
            }),
            Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| walk(x, &format!("{at}/{i}"), out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, "", &mut out);
    out
}

fn replaced(v: &Value, at: &str, new: Value) -> Value {
    let mut v = v.clone();
    *v.pointer_mut(at).unwrap() = new;
    v
}

fn without(v: &Value, at: &str) -> Value {
    let mut v = v.clone();
    let (parent, key) = at.rsplit_once('/').unwrap();
    v.pointer_mut(parent).unwrap().as_object_mut().unwrap().remove(key);
    v
}

/// 모든 객체에 모르는 필드를 넣는다
fn with_unknown(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut o: serde_json::Map<_, _> = o.iter().map(|(k, x)| (k.clone(), with_unknown(x))).collect();
            o.insert("aNewField".into(), json!({"value": ["1"]}));
            Value::Object(o)
        }
        Value::Array(a) => a.iter().map(with_unknown).collect(),
        v => v.clone(),
    }
}

/// "000123" → 123, "-1.50" → -1.5. 숫자로 된 문자열이 아니면 None
fn as_number(v: &Value) -> Option<Value> {
    let x: f64 = v.as_str()?.parse().ok().filter(|x: &f64| x.is_finite())?;
    Some(if x.fract() == 0.0 { json!(x as i64) } else { json!(x) })
}
