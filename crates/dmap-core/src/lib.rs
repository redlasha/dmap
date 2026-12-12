//! dmap-core — 모델·정본화·집계. 시계·환경·HashMap 순회에 의존하지 않는 순수 코드만 둔다.
//!
//! 흐름: 스캐너가 만든 [`Forest`](순서 무작위) → [`canonicalize`] → [`Tree`](정본, 바이트 결정적)
//! → [`Tree::cumulative`] 로 하위 트리 누적값.

pub mod artifact;
pub mod ext;
pub mod forest;
pub mod gitsafe;
pub mod size;
pub mod tree;

pub use forest::{Direct, FileEntry, Forest, RawDir, NO_PARENT};
pub use tree::{canonicalize, Cum, DirRec, ExtRec, FileKind, FileRec, MaskRec, Tree};

/// 디렉터리 플래그 (DirRec.flags / RawDir.flags)
pub mod flags {
    /// open/getattrlistbulk 실패 — 내용 미확인
    pub const UNREADABLE: u16 = 1 << 0;
    /// 다른 볼륨 마운트 지점 — 내려가지 않음
    pub const MOUNTPOINT: u16 = 1 << 1;
    /// 일부 항목 속성 읽기 실패(ATTR_CMN_ERROR)
    pub const PARTIAL: u16 = 1 << 2;
}

/// 정렬 기준이 되는 크기 종류
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeKind {
    Alloc,
    Logical,
    Private,
}

impl SizeKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "alloc" => Some(Self::Alloc),
            "logical" => Some(Self::Logical),
            "private" => Some(Self::Private),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alloc => "alloc",
            Self::Logical => "logical",
            Self::Private => "private",
        }
    }
}
