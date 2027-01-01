//! 파일 저장: 임시 파일에 다 쓴 뒤 바꿔 넣는다 (토큰·관심종목·캐시 공용)

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, Result};

/// 무엇을 저장하는지. 권한과 디스크 동기화 여부가 달라진다
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// 토큰·비밀값: 본인만 읽을 수 있게(0600), 디스크까지 기록
    Secret,
    /// 사용자가 만든 데이터: 디스크까지 기록
    Data,
    /// 잃어도 다시 받으면 되는 캐시: 여러 개를 빨리 쓰도록 동기화하지 않음
    Cache,
}

/// 같은 폴더의 임시 파일에 쓰고 rename한다. 다른 프로그램은 이전 내용 아니면 새 내용만 보고,
/// 도중에 중단돼도 기존 파일이 반쯤 잘리지 않는다. 실패하면 임시 파일을 지운다. 폴더는 미리 있어야 한다.
pub fn atomic_write(path: &Path, content: impl AsRef<[u8]>, kind: Kind) -> Result<()> {
    // 같은 파일을 여러 프로세스·스레드가 동시에 써도 임시 파일이 겹치지 않게 한다
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().with_context(|| format!("파일 경로가 아닙니다: {}", path.display()))?;
    let mut last_collision = None;
    for _ in 0..32 {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".{}.{}.{seq}.tmp", name.to_string_lossy(), std::process::id()));
        match write_new(&tmp, content.as_ref(), kind) {
            // A stale temp file or planted path must never be opened. Pick another
            // name; exhausting the bounded retries fails safely.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last_collision = Some(e),
            Err(e) => return Err(e).with_context(|| format!("{} 저장 실패", path.display())),
            Ok(()) => {
                let done = fs::rename(&tmp, path);
                if done.is_err() {
                    let _ = fs::remove_file(&tmp);
                }
                return done.with_context(|| format!("{} 저장 실패", path.display()));
            }
        }
    }
    Err(last_collision.unwrap_or_else(|| std::io::Error::other("임시 파일 이름 충돌")))
        .with_context(|| format!("{} 저장 실패", path.display()))
}

/// 프로세스끼리 겹치지 않게 잠글 파일을 연다 (없으면 만들고, 내용은 건드리지 않음).
/// Windows는 append 권한만으로 연 파일을 잠그지 못하므로 읽기 권한도 함께 연다
pub fn open_lock(path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new().create(true).read(true).append(true).open(path)
}

fn write_new(tmp: &Path, content: &[u8], kind: Kind) -> std::io::Result<()> {
    let mut opts = OpenOptions::new();
    // `create_new` is exclusive and refuses to follow a pre-existing symlink.
    // Temp names can be guessed; exclusivity ensures a collision only fails the write.
    opts.write(true).create_new(true);
    #[cfg(unix)]
    if kind == Kind::Secret {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    fill(opts.open(tmp)?, tmp, content, kind)
}

/// 방금 만든 임시 파일에 내용을 쓴다. 디스크가 가득 차는 등으로 실패하면 쓰다 만 파일(비밀값일 수 있음)을 지운다
fn fill(mut f: fs::File, tmp: &Path, content: &[u8], kind: Kind) -> std::io::Result<()> {
    let done = f.write_all(content).and_then(|()| if kind == Kind::Cache { Ok(()) } else { f.sync_all() });
    drop(f);
    if done.is_err() {
        let _ = fs::remove_file(tmp);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(std::path::PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("toss-file-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn files(&self) -> Vec<String> {
            fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn replaces_content_without_leftovers() {
        let d = Dir::new("replace");
        let p = d.0.join("watchlist.txt");
        for (text, kind) in [("긴 이전 내용\n", Kind::Data), ("새 내용", Kind::Cache)] {
            atomic_write(&p, text, kind).unwrap();
            assert_eq!(fs::read_to_string(&p).unwrap(), text);
        }
        assert_eq!(d.files(), ["watchlist.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn secrets_are_owner_only_even_over_a_readable_file() {
        use std::os::unix::fs::PermissionsExt;
        let d = Dir::new("secret");
        let p = d.0.join("access_token");
        fs::write(&p, "old").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        atomic_write(&p, "new", Kind::Secret).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn failure_keeps_target_and_removes_temp() {
        let d = Dir::new("fail");
        // 비어 있지 않은 폴더 자리에는 rename할 수 없다
        let p = d.0.join("taken");
        fs::create_dir_all(p.join("inner")).unwrap();
        let e = atomic_write(&p, "x", Kind::Data).unwrap_err();
        assert!(e.to_string().contains("taken 저장 실패"), "{e}");
        assert_eq!(d.files(), ["taken"]);
        assert!(atomic_write(&d.0.join("no-dir/f"), "x", Kind::Cache).is_err());
    }

    #[test]
    fn failed_write_removes_temp() {
        let d = Dir::new("write-fail");
        let tmp = d.0.join(".token.tmp");
        fs::write(&tmp, "").unwrap();
        // 읽기 전용으로 연 파일에는 쓸 수 없다
        let f = fs::File::open(&tmp).unwrap();
        assert!(fill(f, &tmp, b"secret", Kind::Secret).is_err());
        assert!(d.files().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn planted_symlink_is_not_followed() {
        let d = Dir::new("symlink");
        let (victim, tmp) = (d.0.join("victim"), d.0.join(".x.tmp"));
        fs::write(&victim, "keep").unwrap();
        std::os::unix::fs::symlink(&victim, &tmp).unwrap();
        let e = write_new(&tmp, b"secret", Kind::Secret).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        assert!(tmp.is_symlink());
    }

    #[test]
    fn lock_file_is_held_by_one_opener() {
        let d = Dir::new("lock");
        let p = d.0.join("x.lock");
        let (a, b) = (open_lock(&p).unwrap(), open_lock(&p).unwrap());
        a.try_lock().unwrap();
        assert!(matches!(b.try_lock(), Err(fs::TryLockError::WouldBlock)));
        drop(a);
        b.try_lock().unwrap();
    }

    #[test]
    fn concurrent_writers_never_mix() {
        let d = Dir::new("race");
        let p = d.0.join("AAPL.json");
        std::thread::scope(|s| {
            for i in 0..8u8 {
                let p = &p;
                s.spawn(move || (0..20).for_each(|_| atomic_write(p, vec![b'0' + i; 5000], Kind::Cache).unwrap()));
            }
        });
        let got = fs::read(&p).unwrap();
        assert!(got.len() == 5000 && got.iter().all(|b| *b == got[0]));
        assert_eq!(d.files(), ["AAPL.json"]);
    }
}
