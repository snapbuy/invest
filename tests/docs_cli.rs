//! 문서에 적힌 명령·옵션이 실제 프로그램과 맞는지 확인한다.
//!
//! 빌드된 실행 파일을 그대로 돌려 본다. 키가 없는 빈 홈 폴더와 닫힌 프록시로 실행하므로 외부로 나가는 요청과 주문은 없다.
//! 인자가 맞으면 키나 네트워크가 없다는 오류까지 가고, 틀리면 그 전에 인자 오류로 끝나는 것으로 구분한다.
//!
//! 실패하면 메시지의 `파일:줄`을 고친다. 새 명령은 docs/<프로그램>.md와 README의 "명령 찾기" 표에 적는다.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

const PROGRAMS: [(&str, &str); 6] = [
    ("toss-ticker", env!("CARGO_BIN_EXE_toss-ticker")),
    ("toss-order", env!("CARGO_BIN_EXE_toss-order")),
    ("kiwoom-ticker", env!("CARGO_BIN_EXE_kiwoom-ticker")),
    ("kiwoom-order", env!("CARGO_BIN_EXE_kiwoom-order")),
    ("hantu-ticker", env!("CARGO_BIN_EXE_hantu-ticker")),
    ("hantu-order", env!("CARGO_BIN_EXE_hantu-order")),
];

/// 인자 해석을 통과한 뒤에만 나오는 오류
const PAST_PARSING: [&str; 8] = [
    "자격증명 파일(",       // 토스 키 없음
    "환경변수가 없습니다",  // 키움 키 없음
    "앱키가 필요합니다",    // 한국투자증권 키 없음
    "증권사 키가 없습니다", // doctor: 확인할 증권사가 없음
    "요청 실패",            // 공개 시세에 연결하지 못함
    "터미널이 아니라",      // 주문 확인을 받을 수 없음
    "종목을 적거나 먼저",   // toss-ticker evt detail: 빈 홈 폴더라 마지막으로 본 종목이 없음
    "소수점 잔고에",        // kiwoom-order frac rm: 빈 홈 폴더라 지울 것이 없음
];

// ───────────────────────── 실행 ─────────────────────────

struct Output {
    ok: bool,
    text: String,
}

fn run(program: &str, args: &[String], envs: &[(&str, &str)]) -> Output {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let exe = PROGRAMS.iter().find(|(name, _)| *name == program).expect(program).1;
    // 실행마다 빈 홈 폴더를 써서 관심종목 같은 저장 파일이 서로 섞이지 않게 한다
    let home =
        std::env::temp_dir().join(format!("docs-cli-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir_all(&home).unwrap();
    let log = home.join("output");
    let out = File::create(&log).unwrap();
    let mut cmd = Command::new(exe);
    cmd.args(args).env_clear().env("HOME", &home).env("USERPROFILE", &home);
    for proxy in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        cmd.env(proxy, "http://127.0.0.1:9");
    }
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root); // Windows는 이것이 없으면 소켓을 열지 못한다
    }
    cmd.envs(envs.iter().copied()).stdin(Stdio::null()).stdout(out.try_clone().unwrap()).stderr(out);
    let mut child = cmd.spawn().unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break Some(s);
        }
        if start.elapsed() > Duration::from_secs(30) {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        thread::sleep(Duration::from_millis(5));
    };
    let mut text = String::from_utf8_lossy(&fs::read(&log).unwrap()).into_owned();
    if status.is_none() {
        text = format!("30초 안에 끝나지 않음\n{text}");
    }
    let _ = fs::remove_dir_all(&home);
    Output { ok: status.is_some_and(|s| s.success()), text }
}

/// 여러 실행을 나눠 돌리고 실패 메시지만 모은다
fn check_all<T: Sync>(items: &[T], check: impl Fn(&T) -> Option<String> + Sync) -> Vec<String> {
    let next = AtomicUsize::new(0);
    let workers = thread::available_parallelism().map_or(2, |n| n.get());
    let mut found: Vec<(usize, String)> = thread::scope(|s| {
        let work = || {
            let mut found = Vec::new();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(i) else { return found };
                found.extend(check(item).map(|e| (i, e)));
            }
        };
        let handles: Vec<_> = (0..workers).map(|_| s.spawn(work)).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    found.sort();
    found.into_iter().map(|(_, e)| e).collect()
}

fn assert_none(problems: Vec<String>, what: &str) {
    assert!(problems.is_empty(), "{what} {}건\n\n{}\n", problems.len(), problems.join("\n"));
}

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

// ───────────────────────── 도움말 ─────────────────────────

/// 소문자로 시작하는 명령 이름 모양인지 (종목은 대문자나 숫자)
fn is_name(w: &str) -> bool {
    w.starts_with(|c: char| c.is_ascii_lowercase()) && w.chars().all(|c| c.is_ascii_lowercase() || c == '-')
}

/// 이 인자에 맞는 도움말. 주문 프로그램은 도움말이 하나뿐이다
fn help(program: &str, args: &[String]) -> String {
    let mut ask: Vec<String> = Vec::new();
    if !program.ends_with("-order") {
        // mon account처럼 하위 명령의 도움말이 따로 있으면 그것을 본다
        ask.extend(args.iter().take(2).take_while(|a| is_name(a)).cloned());
        ask.push("--help".into());
        if program == "toss-ticker" && ask.len() == 1 {
            return String::new(); // toss-ticker에는 전체 도움말이 없다
        }
    }
    let ask = if program == "toss-order" { Vec::new() } else { ask };
    run(program, &ask, &[]).text
}

/// 옵션을 찾아볼 도움말들: 전체 도움말, 명령마다 하나, 따로 도움말이 있는 하위 명령
fn help_pages(program: &str) -> Vec<Vec<String>> {
    let names = commands()[program].iter().map(String::as_str);
    let sub = if program == "toss-ticker" { &["mon account", "watch pick"][..] } else { &[] };
    [""].into_iter().chain(names).chain(sub.iter().copied()).map(words).collect()
}

/// 글에 나오는 옵션 이름 (`-n`, `--once`, `-tick`)
fn options(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut prev = ' ';
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '-' && !prev.is_alphanumeric() && prev != '-' {
            let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '-').unwrap_or(rest.len());
            let name = rest[..end].trim_end_matches('-');
            if name.trim_start_matches('-').starts_with(|c: char| c.is_ascii_alphabetic()) {
                found.insert(name.to_string());
            }
        }
        prev = c;
        rest = &rest[c.len_utf8()..];
    }
    found
}

/// 도움말에 나오는 옵션. 다른 프로그램을 안내하는 줄(`toss-order sd ... -p`)은 뺀다
fn help_options(program: &str, args: &[String]) -> BTreeSet<String> {
    let other = |l: &str| !l.contains(program) && PROGRAMS.iter().any(|(p, _)| l.contains(p));
    help(program, args).lines().filter(|l| !other(l)).flat_map(options).collect()
}

/// 프로그램이 스스로 알려 주는 명령 이름
fn commands() -> &'static BTreeMap<&'static str, BTreeSet<String>> {
    static ALL: OnceLock<BTreeMap<&'static str, BTreeSet<String>>> = OnceLock::new();
    ALL.get_or_init(|| PROGRAMS.iter().map(|(p, _)| (*p, list_commands(p))).collect())
}

fn list_commands(program: &str) -> BTreeSet<String> {
    let names: BTreeSet<String> = match program {
        "toss-ticker" => {
            // 전체 도움말 대신 잘못된 옵션에 나오는 안내에 명령 목록이 있다. 키를 읽은 뒤, 접속하기 전에 나온다
            let keys = [("TOSS_CLIENT_ID", "x"), ("TOSS_CLIENT_SECRET", "x")];
            let text = run(program, &words("--no-such-option"), &keys).text;
            let list = text.split_once("[종목...]").expect(&text).1.trim_start().trim_start_matches('(');
            list.split([',', ' ']).filter(|w| is_name(w)).map(String::from).collect()
        }
        "hantu-ticker" => {
            let text = help(program, &[]);
            let first = |l: &str| l.strip_prefix("  ").and_then(|l| l.split(' ').next()).map(String::from);
            text.lines().filter_map(first).filter(|w| is_name(w)).collect()
        }
        _ => {
            let text = help(program, &[]);
            let after = |l: &str| l.split_once(&format!("{program} ")).map(|(_, r)| words(r));
            text.lines().filter_map(after).filter_map(|w| w.into_iter().next()).filter(|w| is_name(w)).collect()
        }
    };
    assert!(names.len() >= 3, "{program}의 명령 목록을 읽지 못했습니다: {names:?}");
    names
}

// ───────────────────────── 문서 ─────────────────────────

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// 문서 속 명령 하나
struct Example {
    at: String,
    program: &'static str,
    args: Vec<String>,
    /// 코드 블록의 한 줄인지 (아니면 글 속의 `코드`)
    block: bool,
}

impl Example {
    fn text(&self) -> String {
        format!("{}: {} {}", self.at, self.program, self.args.join(" "))
    }
    /// 명령 이름. 종목만 적은 호가 화면이면 없음
    fn command(&self) -> Option<&str> {
        self.args.first().map(String::as_str).filter(|a| is_name(a))
    }
    /// `tt rsi`처럼 이름만 부른 것은 실행할 예시로 보지 않는다
    fn runnable(&self) -> bool {
        self.block || self.args.len() > 1
    }
}

/// 글 속에 옵션만 적은 것. 같은 줄에 적힌 명령이나 그 문서의 프로그램에 있어야 한다
struct LooseOption {
    at: String,
    name: String,
    owners: Vec<(&'static str, Vec<String>)>,
}

#[derive(Default)]
struct Docs {
    examples: Vec<Example>,
    loose: Vec<LooseOption>,
    /// README "명령 찾기" 표에 있는 (프로그램, 명령)
    index: BTreeSet<(&'static str, String)>,
    index_rows: Vec<(String, &'static str, String)>,
}

fn program_named(word: &str) -> Option<&'static str> {
    static ALIASES: OnceLock<BTreeMap<String, &'static str>> = OnceLock::new();
    let full = |w: &str| PROGRAMS.iter().map(|(p, _)| *p).find(|p| *p == w);
    let aliases = ALIASES.get_or_init(|| {
        // README가 등록하라고 안내하는 단축 명령: tt="$TOSSINVEST/toss-ticker"
        let readme = fs::read_to_string(root().join("README.md")).unwrap();
        let pair = |w: &str| {
            let (name, target) = w.split_once("=\"$TOSSINVEST/")?;
            Some((name.to_string(), full(target.strip_suffix('"')?)?))
        };
        let found: BTreeMap<_, _> = readme.split_whitespace().filter_map(pair).collect();
        assert_eq!(found.len(), PROGRAMS.len(), "README의 단축 명령을 읽지 못했습니다: {found:?}");
        found
    });
    full(word).or_else(|| aliases.get(word).copied())
}

/// 줄에서 `코드` 부분만
fn spans(line: &str) -> impl Iterator<Item = &str> {
    line.split('`').skip(1).step_by(2)
}

fn read_docs() -> Docs {
    let mut files: Vec<PathBuf> = fs::read_dir(root().join("docs")).unwrap().map(|e| e.unwrap().path()).collect();
    files.push(root().join("README.md"));
    files.retain(|f| f.extension().is_some_and(|e| e == "md"));
    files.sort();
    let mut docs = Docs::default();
    for file in files {
        let name = file.strip_prefix(root()).unwrap().display().to_string().replace('\\', "/");
        let owner = file.file_stem().and_then(|s| s.to_str()).and_then(program_named);
        read_doc(&mut docs, &name, owner, &fs::read_to_string(&file).unwrap());
    }
    docs
}

fn read_doc(docs: &mut Docs, file: &str, owner: Option<&'static str>, text: &str) {
    let mut block = false;
    let mut heading = "";
    for (i, line) in text.lines().enumerate() {
        let at = format!("{file}:{}", i + 1);
        if line.trim_start().starts_with("```") {
            block = !block;
            continue;
        }
        if block {
            let code = line.split(" #").next().unwrap_or(line);
            let code = words(code.split_once("--bin ").map_or(code, |(_, c)| c));
            if let Some(program) = code.first().and_then(|w| program_named(w)) {
                let args = code[1..].iter().filter(|a| *a != "--").cloned().collect();
                docs.examples.push(Example { at, program, args, block });
            }
            continue;
        }
        if let Some(h) = line.strip_prefix("## ") {
            heading = h;
        }
        let start = docs.examples.len();
        let mut loose = Vec::new();
        let mut row = None; // "명령 찾기" 표에서 `tt rsi`, `ma`의 ma는 앞의 tt를 이어받는다
        for span in spans(line) {
            let w = words(span);
            let Some(first) = w.first() else { continue };
            if let Some(program) = program_named(first) {
                row = Some(program);
                docs.examples.push(Example { at: at.clone(), program, args: w[1..].to_vec(), block });
            } else if first.starts_with('-') {
                loose.extend(options(span));
            }
            if let (true, Some(program)) = (heading == "명령 찾기" && line.starts_with('|'), row) {
                let args = if program_named(first).is_some() { &w[1..] } else { &w[..] };
                if let Some(cmd) = args.first() {
                    docs.index.insert((program, cmd.clone()));
                    docs.index_rows.push((at.clone(), program, cmd.clone()));
                }
            }
        }
        if file == "docs/docker.md" {
            continue; // 글 속의 옵션은 docker의 것
        }
        let on_line: Vec<_> = docs.examples[start..].iter().map(|e| (e.program, e.args.clone())).collect();
        for name in loose {
            let owners = if on_line.iter().any(|(_, a)| !a.is_empty()) {
                on_line.clone()
            } else {
                // 줄에 명령이 없으면 그 문서의 프로그램 전체에서 찾는다
                let of = |p: &'static str| help_pages(p).into_iter().map(move |page| (p, page));
                match owner {
                    Some(p) => of(p).collect(),
                    None => PROGRAMS.iter().flat_map(|(p, _)| of(p)).collect(),
                }
            };
            docs.loose.push(LooseOption { at: at.clone(), name, owners });
        }
    }
}

// ───────────────────────── 검사 ─────────────────────────

/// 문서 예시의 `<종목>`, `가격` 같은 자리를 값으로 채운다
fn fill(args: &[String]) -> Vec<String> {
    let value = |a: &String| match a.as_str() {
        "<종목>" => "005930".to_string(),
        "가격" => "70000".to_string(),
        a if a.starts_with('<') => "1".to_string(),
        a => a.to_string(),
    };
    args.iter().map(value).collect()
}

/// 인자 오류로 끝나면 그 첫 줄
fn parse_error(program: &str, args: &[String]) -> Option<String> {
    let out = run(program, args, &[]);
    let past = out.ok || PAST_PARSING.iter().any(|m| out.text.contains(m));
    (!past).then(|| out.text.lines().next().unwrap_or("(출력 없음)").to_string())
}

#[test]
fn doc_examples_are_accepted() {
    let docs = read_docs();
    let examples: Vec<_> = docs.examples.iter().filter(|e| e.runnable()).collect();
    assert!(examples.len() > 100, "문서에서 예시를 {}개만 찾았습니다", examples.len());
    let problems =
        check_all(&examples, |e| parse_error(e.program, &fill(&e.args)).map(|err| format!("{}\n    {err}", e.text())));
    assert_none(problems, "프로그램이 받지 않는 문서 예시");
}

#[test]
fn doc_options_are_in_help() {
    let docs = read_docs();
    let mut problems = check_all(&docs.examples, |e| {
        let used: Vec<_> = e.args.iter().flat_map(|a| options(a)).filter(|o| o != "--help").collect();
        if used.is_empty() {
            return None;
        }
        let known = help_options(e.program, &e.args);
        let missing: Vec<_> = used.into_iter().filter(|o| !known.contains(o)).collect();
        (!missing.is_empty()).then(|| format!("{}\n    도움말에 없음: {}", e.text(), missing.join(", ")))
    });
    problems.extend(check_all(&docs.loose, |o| {
        let known = o.name == "--help" || o.owners.iter().any(|(p, args)| help_options(p, args).contains(&o.name));
        (!known).then(|| format!("{}: {}\n    도움말에 없음", o.at, o.name))
    }));
    assert_none(problems, "도움말에 없는 문서 옵션");
}

#[test]
fn every_command_is_documented() {
    let docs = read_docs();
    let mut problems = Vec::new();
    for (program, names) in commands() {
        let page = format!("docs/{program}.md:");
        for name in names {
            let in_page = docs
                .examples
                .iter()
                .any(|e| e.program == *program && e.command() == Some(name) && e.at.starts_with(&page));
            if !in_page {
                problems.push(format!("{program} {name}: docs/{program}.md에 없음"));
            }
            if !docs.index.contains(&(program, name.clone())) {
                problems.push(format!("{program} {name}: README의 \"명령 찾기\" 표에 없음"));
            }
        }
    }
    assert_none(problems, "문서에 없는 명령");
}

#[test]
fn documented_commands_exist() {
    let docs = read_docs();
    let named = docs.examples.iter().filter_map(|e| Some((e.at.clone(), e.program, e.command()?.to_string())));
    let problems = named
        .chain(docs.index_rows.iter().cloned())
        .filter(|(_, program, cmd)| !commands()[program].contains(cmd))
        .map(|(at, program, cmd)| format!("{at}: {program} {cmd}"))
        .collect();
    assert_none(problems, "프로그램의 명령 목록에 없는 문서 속 명령");
}

/// toss-ticker의 명령 목록은 손으로 적으므로, 코드의 사용법에 나오는 명령이 빠지지 않았는지 본다
#[test]
fn toss_ticker_command_list_is_complete() {
    let mut names = BTreeSet::new();
    let mut dirs = vec![root().join("src"), root().join("crates")];
    while let Some(dir) = dirs.pop() {
        for path in fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let code = fs::read_to_string(&path).unwrap();
                let after = code.split("toss-ticker ").skip(1);
                let word = |s: &str| s.split(|c: char| !c.is_ascii_lowercase()).next().unwrap_or("").to_string();
                names.extend(after.map(word).filter(|w| !w.is_empty()));
            }
        }
    }
    assert!(names.len() > 30, "코드에서 명령을 {}개만 찾았습니다", names.len());
    let missing = names.difference(&commands()["toss-ticker"]).cloned().collect();
    assert_none(missing, "src/main.rs의 종목코드·옵션 오류 안내에 없는 명령");
}

/// 도움말도 손으로 적으므로 실제 인자 해석과 맞는지 본다
#[test]
fn help_options_are_accepted() {
    let rejects = |program: &str, page: &[String], option: &str| {
        let mut args = page.to_vec();
        args.push(option.into());
        let text = run(program, &args, &[]).text;
        let first = text.lines().next().unwrap_or_default().to_lowercase();
        (first.contains("알 수 없는") || first.contains("모르는")) && first.contains(&option.to_lowercase())
    };
    let mut items = Vec::new();
    for (program, _) in PROGRAMS {
        let pages = help_pages(program);
        for page in &pages {
            // 전체 도움말의 옵션은 어느 명령이든 하나가 받으면 되고, 명령의 도움말이면 그 명령이나 하위 명령이 받아야 한다
            let users: Vec<_> = pages.iter().filter(|p| p.starts_with(page)).cloned().collect();
            if program.ends_with("-order") && !page.is_empty() {
                continue; // 도움말이 하나뿐이라 위에서 한 번만 본다
            }
            items.extend(help_options(program, page).into_iter().map(|o| (program, users.clone(), page.join(" "), o)));
        }
    }
    assert!(items.len() > 100, "도움말에서 옵션을 {}개만 찾았습니다", items.len());
    let problems = check_all(&items, |(program, users, page, option)| {
        users.iter().all(|u| rejects(program, u, option)).then(|| format!("{program} {page}: {option}"))
    });
    assert_none(problems, "도움말에는 있지만 프로그램이 받지 않는 옵션");
}
