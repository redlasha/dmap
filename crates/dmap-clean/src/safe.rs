//! 경로 경쟁(TOCTOU)에 안전한 삭제·휴지통 이동.
//!
//! 재확인(lstat)과 실제 동작 사이에 상위 경로가 symlink 로 바뀌면 경로 기준 API 는 다른 대상을 건드린다.
//! 여기서는 루트부터 구성 요소마다 `openat(O_NOFOLLOW)` 로 부모 디렉터리를 열고(중간 symlink 면 거부),
//! 그 fd 기준으로 대상의 (dev, ino) 를 다시 확인한 뒤 fd 기준으로만 지운다.

use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

fn cstr(b: &[u8]) -> Result<CString, String> {
    CString::new(b).map_err(|_| "path contains NUL".to_string())
}

fn errno() -> String {
    std::io::Error::last_os_error().to_string()
}

/// 부모 디렉터리를 symlink 를 따라가지 않고 연다 → (부모 fd, 마지막 이름)
pub fn open_parent(path: &str) -> Result<(OwnedFd, CString), String> {
    if !path.starts_with('/') {
        return Err("not an absolute path".into());
    }
    let comps: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
    let (last, dirs) = comps.split_last().ok_or("root")?;
    if comps.iter().any(|c| *c == "." || *c == "..") {
        return Err("path has . or ..".into());
    }
    let root = cstr(b"/")?;
    let fd = unsafe {
        libc::open(
            root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(errno());
    }
    let mut cur = unsafe { OwnedFd::from_raw_fd(fd) };
    for d in dirs {
        let c = cstr(d.as_bytes())?;
        let fd = unsafe {
            libc::openat(
                cur.as_raw_fd(),
                c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let e = std::io::Error::last_os_error();
            return Err(match e.raw_os_error() {
                Some(libc::ELOOP) | Some(libc::ENOTDIR) => {
                    format!("path component '{d}' is a symlink or not a directory")
                }
                _ => e.to_string(),
            });
        }
        cur = unsafe { OwnedFd::from_raw_fd(fd) };
    }
    Ok((cur, cstr(last.as_bytes())?))
}

fn fstatat(dir: &OwnedFd, name: &CStr) -> Result<libc::stat, String> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(errno());
    }
    Ok(st)
}

/// 부모 fd 기준으로 대상이 plan 의 (dev, ino) 그대로인지
pub fn check_child(dir: &OwnedFd, name: &CStr, dev: u64, ino: u64) -> Result<libc::stat, String> {
    let st = fstatat(dir, name)?;
    if st.st_dev as u64 != dev || st.st_ino != ino {
        return Err("replaced (dev/ino differ at delete time)".into());
    }
    Ok(st)
}

/// fd 의 실제 경로 (macOS F_GETPATH)
pub fn fd_path(fd: &OwnedFd) -> Result<String, String> {
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } != 0 {
        return Err(errno());
    }
    let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8(buf[..n].to_vec()).map_err(|_| "non-UTF-8 path".into())
}

/// 하위 트리를 dirfd 기준으로 지운다 (symlink 는 따라가지 않고 링크 자체만 지움)
fn remove_tree_at(dir: &OwnedFd, name: &CStr) -> Result<(), String> {
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(errno());
    }
    let sub = unsafe { OwnedFd::from_raw_fd(fd) };
    // 이름 목록을 먼저 모은다 (readdir 중 삭제 회피)
    let dup = unsafe { libc::dup(sub.as_raw_fd()) };
    if dup < 0 {
        return Err(errno());
    }
    let dp = unsafe { libc::fdopendir(dup) };
    if dp.is_null() {
        unsafe { libc::close(dup) };
        return Err(errno());
    }
    let mut names: Vec<CString> = Vec::new();
    loop {
        let ent = unsafe { libc::readdir(dp) };
        if ent.is_null() {
            break;
        }
        let n = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
        let b = n.to_bytes();
        if b == b"." || b == b".." {
            continue;
        }
        names.push(n.to_owned());
    }
    unsafe { libc::closedir(dp) };
    for n in &names {
        let st = fstatat(&sub, n)?;
        if st.st_mode & libc::S_IFMT == libc::S_IFDIR {
            remove_tree_at(&sub, n)?;
        } else if unsafe { libc::unlinkat(sub.as_raw_fd(), n.as_ptr(), 0) } != 0 {
            return Err(errno());
        }
    }
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
        return Err(errno());
    }
    Ok(())
}

/// 영구 삭제: 부모를 O_NOFOLLOW 로 열고 (dev, ino) 를 다시 확인한 뒤 fd 기준으로만 지운다
pub fn purge(path: &str, dev: u64, ino: u64) -> Result<(), String> {
    let (dir, name) = open_parent(path)?;
    let st = check_child(&dir, &name, dev, ino)?;
    if st.st_mode & libc::S_IFMT == libc::S_IFDIR {
        remove_tree_at(&dir, &name)
    } else if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        Err(errno())
    } else {
        Ok(())
    }
}

/// 휴지통 이동: NSFileManager 는 경로만 받으므로
/// ① 부모를 O_NOFOLLOW 로 열어 실제 경로가 plan 경로와 같고 대상 (dev, ino) 가 같은지 확인한 직후 옮기고
/// ② 옮겨진 항목의 (dev, ino) 를 다시 확인한다 (다르면 실패로 보고 — 원래 위치는 저널에 남음)
pub fn trash(path: &str, dev: u64, ino: u64) -> Result<String, String> {
    let (dir, name) = open_parent(path)?;
    check_child(&dir, &name, dev, ino)?;
    let real_parent = fd_path(&dir)?;
    let want_parent = &path[..path.rfind('/').unwrap_or(0)];
    let want_parent = if want_parent.is_empty() {
        "/"
    } else {
        want_parent
    };
    if real_parent != want_parent {
        return Err(format!("parent resolved elsewhere ({real_parent})"));
    }
    let tp = crate::trash(path)?;
    let c = cstr(tp.as_bytes())?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::lstat(c.as_ptr(), &mut st) } != 0
        || st.st_dev as u64 != dev
        || st.st_ino != ino
    {
        return Err(format!("moved item is not the verified one — check {tp}"));
    }
    Ok(tp)
}

#[cfg(test)]
mod t {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("safe-{tag}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    #[test]
    fn purge_tree_and_file() {
        let d = tmp("tree");
        std::fs::create_dir_all(d.join("t/a/b")).unwrap();
        std::fs::write(d.join("t/a/b/f"), b"x").unwrap();
        std::os::unix::fs::symlink("/etc", d.join("t/a/link")).unwrap();
        let m = std::fs::symlink_metadata(d.join("t")).unwrap();
        purge(d.join("t").to_str().unwrap(), m.dev() as u64, m.ino()).unwrap();
        assert!(!d.join("t").exists());
        assert!(
            std::path::Path::new("/etc/hosts").exists(),
            "symlink target left untouched"
        );
    }

    #[test]
    fn refuses_symlinked_ancestor() {
        let d = tmp("anc");
        std::fs::create_dir_all(d.join("real/x")).unwrap();
        std::fs::write(d.join("real/x/f"), b"x").unwrap();
        std::os::unix::fs::symlink(d.join("real"), d.join("link")).unwrap();
        let m = std::fs::metadata(d.join("real/x/f")).unwrap();
        // 같은 파일(dev, ino 일치)이라도 symlink 를 거치는 경로면 거부
        let e = purge(
            d.join("link/x/f").to_str().unwrap(),
            m.dev() as u64,
            m.ino(),
        )
        .unwrap_err();
        assert!(e.contains("symlink"), "{e}");
        assert!(d.join("real/x/f").exists());
    }

    #[test]
    fn refuses_replaced_target() {
        let d = tmp("repl");
        std::fs::write(d.join("f"), b"x").unwrap();
        let m = std::fs::metadata(d.join("f")).unwrap();
        std::fs::remove_file(d.join("f")).unwrap();
        std::fs::write(d.join("g"), b"y").unwrap(); // ino 재사용 방지
        std::fs::write(d.join("f"), b"z").unwrap();
        let e = purge(d.join("f").to_str().unwrap(), m.dev() as u64, m.ino()).unwrap_err();
        assert!(e.contains("replaced"), "{e}");
        assert!(d.join("f").exists());
    }
}
