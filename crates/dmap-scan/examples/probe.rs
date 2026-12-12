// getattrlistbulk 배치 확인용: 첫 몇 항목의 길이와 바이트를 덤프
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let private = std::env::args().nth(2).is_some();
    let c = std::ffi::CString::new(path).unwrap();
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY) };
    let mut al = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS
            | 0x2000_0000
            | libc::ATTR_CMN_NAME
            | libc::ATTR_CMN_OBJTYPE
            | libc::ATTR_CMN_MODTIME
            | libc::ATTR_CMN_FILEID,
        volattr: 0,
        dirattr: libc::ATTR_DIR_MOUNTSTATUS,
        fileattr: libc::ATTR_FILE_LINKCOUNT | libc::ATTR_FILE_TOTALSIZE | libc::ATTR_FILE_ALLOCSIZE,
        forkattr: if private {
            libc::ATTR_CMNEXT_PRIVATESIZE
        } else {
            0
        },
    };
    let mut opts = libc::FSOPT_PACK_INVAL_ATTRS as u64;
    if private {
        opts |= libc::FSOPT_ATTR_CMN_EXTENDED as u64;
    }
    let mut buf = vec![0u8; 65536];
    let n = unsafe {
        libc::getattrlistbulk(
            fd,
            &mut al as *mut _ as *mut _,
            buf.as_mut_ptr() as *mut _,
            buf.len(),
            opts,
        )
    };
    println!("n={n} errno={}", std::io::Error::last_os_error());
    let mut off = 0usize;
    for _ in 0..n.min(4) {
        let len = u32::from_ne_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
        let words: Vec<String> = buf[off..off + len]
            .chunks(4)
            .map(|w| format!("{:08x}", u32::from_le_bytes(w.try_into().unwrap_or([0; 4]))))
            .collect();
        println!("len={len}\n  {}", words.join(" "));
        off += len;
    }
}
