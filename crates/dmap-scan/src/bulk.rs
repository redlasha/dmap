//! getattrlistbulk(2) 래퍼. FSOPT_PACK_INVAL_ATTRS 로 요청 속성을 항상 같은 배치로 받는다.
//!
//! 버퍼 배치 (man getattrlist + 실측): length u32 | returned attribute_set_t | ERROR u32 | NAME attrreference
//! | OBJTYPE u32 | MODTIME timespec | FILEID u64 | (디렉터리만) MOUNTSTATUS u32
//! | (그 외만) LINKCOUNT u32, TOTALSIZE off_t, ALLOCSIZE off_t | cmnext: PRIVATESIZE off_t

use crate::ScanConfig;
use dmap_core::{flags, Direct, FileEntry};
use dmap_rules::RuleSet;
use std::ffi::CString;
use std::mem::size_of;

const ATTR_CMN_ERROR: u32 = 0x2000_0000;
const VDIR: u32 = 2;

pub struct Buf(Vec<u64>);

impl Buf {
    pub fn new() -> Self {
        Buf(vec![0u64; 256 * 1024 / 8])
    }
}

impl Default for Buf {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
pub struct SubDir {
    pub name: Box<[u8]>,
    pub ino: u64,
    pub mtime: i64,
    pub mountpoint: bool,
}

/// 디렉터리 한 개를 읽은 결과 (직속 항목만)
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub flags: u16,
    pub direct: Direct,
    pub ext: Vec<(Box<[u8]>, u32, u64)>,
    pub big: Vec<FileEntry>,
    pub links: Vec<FileEntry>,
    pub hits: Vec<(u16, FileEntry)>,
    pub rule_mask: u64,
    pub subdirs: Vec<SubDir>,
    /// open/읽기 실패 errno (UNREADABLE 일 때)
    pub errno: i32,
}

#[inline]
unsafe fn rd<T: Copy>(p: &mut *const u8) -> T {
    let v = std::ptr::read_unaligned(*p as *const T);
    *p = p.add(size_of::<T>());
    v
}

/// 확장자를 소문자로 스택 버퍼에 (할당 없음)
#[inline]
fn ext_lower<'a>(name: &[u8], out: &'a mut [u8; 12]) -> Option<&'a [u8]> {
    let dot = name.iter().rposition(|&b| b == b'.')?;
    if dot == 0 || dot + 1 == name.len() {
        return None;
    }
    let e = &name[dot + 1..];
    if e.len() > 12 {
        return None;
    }
    for (i, &b) in e.iter().enumerate() {
        if !(b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return None;
        }
        out[i] = b.to_ascii_lowercase();
    }
    let e = &out[..e.len()];
    // dmap_core::ext_of 와 같은 규칙 (할당 없는 빠른 판) — 테스트로 일치 확인
    let odd = e[0].is_ascii_digit() || e.iter().any(|b| *b == b'_' || *b == b'-');
    if odd && dmap_core::ext::group_of(Some(e)) == "other" {
        return None;
    }
    Some(e)
}

fn add_ext(v: &mut Vec<(Box<[u8]>, u32, u64)>, e: &[u8], alloc: u64) {
    if let Some(x) = v.iter_mut().find(|x| &*x.0 == e) {
        x.1 += 1;
        x.2 += alloc;
    } else {
        v.push((e.into(), 1, alloc));
    }
}

/// path 디렉터리의 직속 항목을 읽는다. 실패하면 flags=UNREADABLE 인 빈 Listing.
pub fn list_dir(path: &[u8], cfg: &ScanConfig, rules: &RuleSet, buf: &mut Buf) -> Listing {
    let mut l = Listing {
        rule_mask: rules.dir_mask(path),
        ..Default::default()
    };
    let file_mask = rules.file_rule_mask(l.rule_mask);
    let big = rules.big_threshold;
    let Ok(c) = CString::new(path) else {
        l.flags |= flags::UNREADABLE;
        return l;
    };
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        l.flags |= flags::UNREADABLE;
        l.errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        return l;
    }
    let mut al = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_ERROR
            | libc::ATTR_CMN_NAME
            | libc::ATTR_CMN_OBJTYPE
            | libc::ATTR_CMN_MODTIME
            | libc::ATTR_CMN_FILEID,
        volattr: 0,
        dirattr: libc::ATTR_DIR_MOUNTSTATUS,
        fileattr: libc::ATTR_FILE_LINKCOUNT | libc::ATTR_FILE_TOTALSIZE | libc::ATTR_FILE_ALLOCSIZE,
        forkattr: if cfg.private {
            libc::ATTR_CMNEXT_PRIVATESIZE
        } else {
            0
        },
    };
    let mut opts = libc::FSOPT_PACK_INVAL_ATTRS as u64;
    if cfg.private {
        opts |= libc::FSOPT_ATTR_CMN_EXTENDED as u64;
    }
    let bytes = buf.0.len() * 8;
    loop {
        let n = unsafe {
            libc::getattrlistbulk(
                fd,
                &mut al as *mut _ as *mut libc::c_void,
                buf.0.as_mut_ptr() as *mut libc::c_void,
                bytes,
                opts,
            )
        };
        if n < 0 {
            l.flags |= flags::UNREADABLE;
            l.errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            break;
        }
        if n == 0 {
            break;
        }
        let mut entry = buf.0.as_ptr() as *const u8;
        for _ in 0..n {
            unsafe {
                let mut p = entry;
                let len: u32 = rd(&mut p);
                entry = entry.add(len as usize);
                let _ret: libc::attribute_set_t = rd(&mut p);
                let err: u32 = rd(&mut p);
                let name_ref_at = p;
                let nr: libc::attrreference_t = rd(&mut p);
                let name_ptr = name_ref_at.offset(nr.attr_dataoffset as isize);
                let name = std::slice::from_raw_parts(
                    name_ptr,
                    (nr.attr_length as usize).saturating_sub(1),
                );
                let objtype: u32 = rd(&mut p);
                let mtime: libc::timespec = rd(&mut p);
                let ino: u64 = rd(&mut p);
                // PACK_INVAL 이어도 dir 속성은 디렉터리에만, file 속성은 그 외에만 채워진다 (실측 2026-12-11)
                let (mnt, nlink, total, alloc) = if objtype == VDIR {
                    (rd::<u32>(&mut p), 0u32, 0i64, 0i64)
                } else {
                    (
                        0u32,
                        rd::<u32>(&mut p),
                        rd::<i64>(&mut p),
                        rd::<i64>(&mut p),
                    )
                };
                let private: i64 = if cfg.private { rd(&mut p) } else { alloc };
                if err != 0 {
                    l.flags |= flags::PARTIAL;
                    continue;
                }
                if name == b"." || name == b".." {
                    continue;
                }
                if objtype == VDIR {
                    l.subdirs.push(SubDir {
                        name: name.into(),
                        ino,
                        mtime: mtime.tv_sec,
                        mountpoint: mnt & libc::DIR_MNTSTATUS_MNTPOINT != 0,
                    });
                    continue;
                }
                let (alloc, total, private) = (
                    alloc.max(0) as u64,
                    total.max(0) as u64,
                    // nlink 는 다른 디렉터리의 변경만으로도 바뀐다(이벤트 없음) → 저장 데이터에 쓰지 않는다 (ADR-6).
                    // skip_linked 는 저장하지 않는 일회성 스캔에서만 켠다.
                    if cfg.skip_linked && nlink > 1 {
                        0
                    } else {
                        private.max(0) as u64
                    },
                );
                // 하드링크는 이름마다 센다 (du -l). 디렉터리 집계가 자기 목록만으로 정해져야 증분이 정확하다 (ADR-6)
                l.direct.files += 1;
                l.direct.alloc += alloc;
                l.direct.logical += total;
                l.direct.private += private;
                l.direct.max_mtime = l.direct.max_mtime.max(mtime.tv_sec);
                let mut eb = [0u8; 12];
                if let Some(e) = ext_lower(name, &mut eb) {
                    add_ext(&mut l.ext, e, alloc);
                }
                if alloc >= big {
                    l.big.push(FileEntry {
                        name: name.into(),
                        ino,
                        alloc,
                        logical: total,
                        private,
                        mtime: mtime.tv_sec,
                    });
                }
                if file_mask != 0 {
                    for r in rules.file_hits(file_mask, name) {
                        l.hits.push((
                            r,
                            FileEntry {
                                name: name.into(),
                                ino,
                                alloc,
                                logical: total,
                                private,
                                mtime: mtime.tv_sec,
                            },
                        ));
                    }
                }
            }
        }
    }
    unsafe { libc::close(fd) };
    l
}

#[cfg(test)]
mod ext_t {
    #[test]
    fn same_as_core() {
        for n in [
            "a.JAR",
            ".bashrc",
            "x.",
            "a.tar.gz",
            "x.0_x5",
            "core.1-2",
            "a.7z",
            "f.Woff2",
            "noext",
            "a.b_c",
            "a.thisistoolong1",
        ] {
            let mut b = [0u8; 12];
            assert_eq!(
                super::ext_lower(n.as_bytes(), &mut b).map(|e| e.to_vec()),
                dmap_core::ext::ext_of(n.as_bytes()),
                "{n}"
            );
        }
    }
}
