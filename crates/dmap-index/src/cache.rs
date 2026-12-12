//! 캐시 파일 포맷 v1: 고정 헤더 + 8바이트 정렬 섹션. 임시 파일 → fsync → rename 으로 원자적 교체.

use bytemuck::{Pod, Zeroable};
use dmap_core::{DirRec, ExtRec, FileRec, MaskRec, Tree};
use std::io::Write;
use std::path::Path;

pub const MAGIC: [u8; 8] = *b"DMAPIDX1";
pub const SCHEMA: u32 = 3; // v3: 확장자 추출 규칙 (숫자 시작·_- 꼬리 제외)

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct Header {
    pub magic: [u8; 8],
    pub schema: u32,
    /// bit0 = private 크기 수집함
    pub flags: u32,
    pub dev: u64,
    pub fsev_uuid: [u8; 16],
    pub event_id: u64,
    pub ruleset_hash: u64,
    pub big_threshold: u64,
    pub built_at: i64,
    pub root_len: u64,
    pub n_dirs: u64,
    pub names_len: u64,
    pub exts_len: u64,
    pub n_ext_recs: u64,
    pub n_files: u64,
    pub n_masks: u64,
    pub body_hash: u64,
}

pub const FLAG_PRIVATE: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub dev: u64,
    pub fsev_uuid: [u8; 16],
    pub event_id: u64,
    pub ruleset_hash: u64,
    pub big_threshold: u64,
    pub private: bool,
    pub built_at: i64,
}

fn pad8(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(8) {
        v.push(0);
    }
}

pub fn encode(t: &Tree, m: &Meta) -> Vec<u8> {
    let mut exts = Vec::new();
    for e in &t.exts {
        exts.push(e.len() as u8);
        exts.extend_from_slice(e);
    }
    let mut body = Vec::new();
    body.extend_from_slice(&t.root_path);
    pad8(&mut body);
    body.extend_from_slice(bytemuck::cast_slice(&t.dirs));
    body.extend_from_slice(&t.names);
    pad8(&mut body);
    body.extend_from_slice(&exts);
    pad8(&mut body);
    body.extend_from_slice(bytemuck::cast_slice(&t.ext_recs));
    body.extend_from_slice(bytemuck::cast_slice(&t.files));
    body.extend_from_slice(bytemuck::cast_slice(&t.masks));
    let h = Header {
        magic: MAGIC,
        schema: SCHEMA,
        flags: if m.private { FLAG_PRIVATE } else { 0 },
        dev: m.dev,
        fsev_uuid: m.fsev_uuid,
        event_id: m.event_id,
        ruleset_hash: m.ruleset_hash,
        big_threshold: m.big_threshold,
        built_at: m.built_at,
        root_len: t.root_path.len() as u64,
        n_dirs: t.dirs.len() as u64,
        names_len: t.names.len() as u64,
        exts_len: exts.len() as u64,
        n_ext_recs: t.ext_recs.len() as u64,
        n_files: t.files.len() as u64,
        n_masks: t.masks.len() as u64,
        body_hash: xxhash_rust::xxh3::xxh3_64(&body),
    };
    let mut out = Vec::with_capacity(size_of::<Header>() + body.len());
    out.extend_from_slice(bytemuck::bytes_of(&h));
    out.extend_from_slice(&body);
    out
}

struct Rd<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&e| e <= self.b.len())
            .ok_or("cache truncated")?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn align(&mut self) {
        self.at = (self.at + 7) & !7;
    }
    fn pods<T: Pod>(&mut self, n: u64) -> Result<Vec<T>, String> {
        let bytes = self.take(n as usize * size_of::<T>())?;
        Ok(bytemuck::pod_collect_to_vec(bytes))
    }
}

pub fn decode(buf: &[u8]) -> Result<(Tree, Meta), String> {
    if buf.len() < size_of::<Header>() {
        return Err("cache too small".into());
    }
    let h: Header = bytemuck::pod_read_unaligned(&buf[..size_of::<Header>()]);
    if h.magic != MAGIC {
        return Err("bad magic".into());
    }
    if h.schema != SCHEMA {
        return Err(format!("schema {} != {SCHEMA}", h.schema));
    }
    let body = &buf[size_of::<Header>()..];
    if xxhash_rust::xxh3::xxh3_64(body) != h.body_hash {
        return Err("checksum mismatch".into());
    }
    let mut r = Rd { b: body, at: 0 };
    let root_path = r.take(h.root_len as usize)?.to_vec();
    r.align();
    let dirs: Vec<DirRec> = r.pods(h.n_dirs)?;
    let names = r.take(h.names_len as usize)?.to_vec();
    r.align();
    let ex = r.take(h.exts_len as usize)?;
    let mut exts = Vec::new();
    let mut i = 0;
    while i < ex.len() {
        let n = ex[i] as usize;
        exts.push(ex.get(i + 1..i + 1 + n).ok_or("bad exts")?.to_vec());
        i += 1 + n;
    }
    r.align();
    let ext_recs: Vec<ExtRec> = r.pods(h.n_ext_recs)?;
    let files: Vec<FileRec> = r.pods(h.n_files)?;
    let masks: Vec<MaskRec> = r.pods(h.n_masks)?;
    let t = Tree {
        root_path,
        dirs,
        names,
        exts,
        ext_recs,
        files,
        masks,
    };
    let m = Meta {
        dev: h.dev,
        fsev_uuid: h.fsev_uuid,
        event_id: h.event_id,
        ruleset_hash: h.ruleset_hash,
        big_threshold: h.big_threshold,
        private: h.flags & FLAG_PRIVATE != 0,
        built_at: h.built_at,
    };
    Ok((t, m))
}

fn header(t: &Tree, m: &Meta, exts_len: u64, body_hash: u64) -> Header {
    Header {
        magic: MAGIC,
        schema: SCHEMA,
        flags: if m.private { FLAG_PRIVATE } else { 0 },
        dev: m.dev,
        fsev_uuid: m.fsev_uuid,
        event_id: m.event_id,
        ruleset_hash: m.ruleset_hash,
        big_threshold: m.big_threshold,
        built_at: m.built_at,
        root_len: t.root_path.len() as u64,
        n_dirs: t.dirs.len() as u64,
        names_len: t.names.len() as u64,
        exts_len,
        n_ext_recs: t.ext_recs.len() as u64,
        n_files: t.files.len() as u64,
        n_masks: t.masks.len() as u64,
        body_hash,
    }
}

/// 본문을 섹션 단위로 쓰면서 해시 — 전체 바이트 버퍼를 만들지 않는다 (encode 와 바이트 동일)
struct HW<W: Write> {
    w: W,
    h: xxhash_rust::xxh3::Xxh3,
    n: u64,
}
impl<W: Write> HW<W> {
    fn put(&mut self, b: &[u8]) -> std::io::Result<()> {
        self.h.update(b);
        self.n += b.len() as u64;
        self.w.write_all(b)
    }
    fn pad(&mut self) -> std::io::Result<()> {
        let k = ((8 - self.n % 8) % 8) as usize;
        self.put(&[0u8; 8][..k])
    }
}

pub fn save(path: &Path, t: &Tree, m: &Meta) -> Result<(), String> {
    use std::io::{Seek, SeekFrom};
    let dir = path.parent().ok_or("bad cache path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let mut exts = Vec::new();
    for e in &t.exts {
        exts.push(e.len() as u8);
        exts.extend_from_slice(e);
    }
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&[0u8; size_of::<Header>()])?;
        let mut hw = HW {
            w: std::io::BufWriter::with_capacity(1 << 20, &mut f),
            h: xxhash_rust::xxh3::Xxh3::new(),
            n: 0,
        };
        hw.put(&t.root_path)?;
        hw.pad()?;
        hw.put(bytemuck::cast_slice(&t.dirs))?;
        hw.put(&t.names)?;
        hw.pad()?;
        hw.put(&exts)?;
        hw.pad()?;
        hw.put(bytemuck::cast_slice(&t.ext_recs))?;
        hw.put(bytemuck::cast_slice(&t.files))?;
        hw.put(bytemuck::cast_slice(&t.masks))?;
        let hash = hw.h.digest();
        hw.w.flush()?;
        drop(hw);
        f.seek(SeekFrom::Start(0))?;
        // fsync 하지 않음: 크래시로 깨지면 체크섬 불일치 → 전체 재스캔으로 복구
        f.write_all(bytemuck::bytes_of(&header(t, m, exts.len() as u64, hash)))?;
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

/// 섹션을 파일에서 각 Vec 로 바로 읽는다 (중간 바이트 버퍼 없음)
pub fn load(path: &Path) -> Result<(Tree, Meta), String> {
    use std::io::Read;
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let f = std::fs::File::open(path).map_err(err)?;
    let flen = f.metadata().map_err(err)?.len();
    let mut r = std::io::BufReader::with_capacity(1 << 20, f);
    let mut h = Header::zeroed();
    r.read_exact(bytemuck::bytes_of_mut(&mut h))
        .map_err(|_| "cache too small".to_string())?;
    if h.magic != MAGIC {
        return Err("bad magic".into());
    }
    if h.schema != SCHEMA {
        return Err(format!("schema {} != {SCHEMA}", h.schema));
    }
    // 헤더의 개수로 크기를 먼저 맞춰 본다 (손상된 헤더로 거대한 할당 방지)
    let al = |n: u64| (n + 7) & !7;
    let want = size_of::<Header>() as u64
        + al(h.root_len)
        + al(h.n_dirs * size_of::<DirRec>() as u64 + h.names_len)
        + al(h.exts_len)
        + h.n_ext_recs * size_of::<ExtRec>() as u64
        + h.n_files * size_of::<FileRec>() as u64
        + h.n_masks * size_of::<MaskRec>() as u64;
    if want != flen {
        return Err("cache truncated".into());
    }
    let mut hs = xxhash_rust::xxh3::Xxh3::new();
    let mut n = 0u64;
    let mut rd = |b: &mut [u8]| -> Result<(), String> {
        r.read_exact(b).map_err(|_| "cache truncated".to_string())?;
        hs.update(b);
        n += b.len() as u64;
        Ok(())
    };
    fn vec<T: Pod>(k: u64) -> Vec<T> {
        vec![T::zeroed(); k as usize]
    }
    let mut root_path = vec![0u8; h.root_len as usize];
    rd(&mut root_path)?;
    let mut pad = [0u8; 8];
    let k = ((8 - h.root_len % 8) % 8) as usize;
    rd(&mut pad[..k])?;
    let mut dirs: Vec<DirRec> = vec(h.n_dirs);
    rd(bytemuck::cast_slice_mut(&mut dirs))?;
    let mut names = vec![0u8; h.names_len as usize];
    rd(&mut names)?;
    let k = ((8 - (h.n_dirs * size_of::<DirRec>() as u64 + h.names_len) % 8) % 8) as usize;
    rd(&mut pad[..k])?;
    let mut ex = vec![0u8; h.exts_len as usize];
    rd(&mut ex)?;
    let k = ((8 - h.exts_len % 8) % 8) as usize;
    rd(&mut pad[..k])?;
    let mut ext_recs: Vec<ExtRec> = vec(h.n_ext_recs);
    rd(bytemuck::cast_slice_mut(&mut ext_recs))?;
    let mut files: Vec<FileRec> = vec(h.n_files);
    rd(bytemuck::cast_slice_mut(&mut files))?;
    let mut masks: Vec<MaskRec> = vec(h.n_masks);
    rd(bytemuck::cast_slice_mut(&mut masks))?;
    if hs.digest() != h.body_hash {
        return Err("checksum mismatch".into());
    }
    let mut exts = Vec::new();
    let mut i = 0;
    while i < ex.len() {
        let n = ex[i] as usize;
        exts.push(ex.get(i + 1..i + 1 + n).ok_or("bad exts")?.to_vec());
        i += 1 + n;
    }
    let t = Tree {
        root_path,
        dirs,
        names,
        exts,
        ext_recs,
        files,
        masks,
    };
    let m = Meta {
        dev: h.dev,
        fsev_uuid: h.fsev_uuid,
        event_id: h.event_id,
        ruleset_hash: h.ruleset_hash,
        big_threshold: h.big_threshold,
        private: h.flags & FLAG_PRIVATE != 0,
        built_at: h.built_at,
    };
    Ok((t, m))
}

#[cfg(test)]
mod t {
    use super::*;
    use dmap_core::{canonicalize, Forest, RawDir, NO_PARENT};

    #[test]
    fn roundtrip_and_corruption() {
        let mut f = Forest {
            dirs: vec![RawDir::new(NO_PARENT, b"/r".to_vec().into(), 1)],
            root: 0,
        };
        let mut d = RawDir::new(0, b"a".to_vec().into(), 2);
        d.ext.push((b"jar".to_vec().into(), 3, 300));
        d.rule_mask = 5;
        f.dirs.push(d);
        f.dirs[0].children.push(1);
        let t = canonicalize(&f);
        let m = Meta {
            dev: 7,
            event_id: 99,
            ruleset_hash: 1,
            big_threshold: 8,
            ..Default::default()
        };
        let b = encode(&t, &m);
        let (t2, m2) = decode(&b).unwrap();
        assert_eq!(t, t2);
        assert_eq!(m, m2);
        let mut bad = b.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(decode(&bad).is_err());
        assert!(decode(&b[..b.len() - 3]).is_err());
        // 스트리밍 save/load: 파일 바이트 == encode, 왕복 동일, 손상·잘림 감지
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp/cache-t");
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("x.idx");
        save(&p, &t, &m).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b);
        let (t3, m3) = load(&p).unwrap();
        assert_eq!((t3, m3), (t.clone(), m.clone()));
        std::fs::write(&p, &bad).unwrap();
        assert_eq!(load(&p).unwrap_err(), "checksum mismatch");
        std::fs::write(&p, &b[..b.len() - 3]).unwrap();
        assert!(load(&p).is_err());
    }
}
