//! 파일 순회로 안 보이는 공간 (`dmap hidden`): 로컬 스냅샷, purgeable, 스왑·sleepimage.

use objc2_foundation::{NSArray, NSNumber, NSString, NSURL};
use std::ffi::CString;
use std::process::Command;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Hidden {
    /// statfs 기준 즉시 사용 가능
    pub free: u64,
    /// purgeable 포함 사용 가능 (NSURLVolumeAvailableCapacityForImportantUsageKey)
    pub free_important: Option<u64>,
    pub local_snapshots: Vec<String>,
    pub swap_used: Option<u64>,
    /// /private/var/vm 파일들 (sleepimage, swapfile*)
    pub vm_files: Vec<(String, u64)>,
}

impl Hidden {
    pub fn purgeable(&self) -> Option<u64> {
        self.free_important.map(|x| x.saturating_sub(self.free))
    }
}

fn statfs_free(path: &str) -> u64 {
    let c = CString::new(path).unwrap();
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return 0;
    }
    s.f_bavail * s.f_bsize as u64
}

fn important(path: &str) -> Option<u64> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let key = unsafe { objc2_foundation::NSURLVolumeAvailableCapacityForImportantUsageKey };
    let keys = NSArray::from_slice(&[key]);
    let d = url.resourceValuesForKeys_error(&keys).ok()?;
    let v = d.objectForKey(key)?;
    let n = v.downcast::<NSNumber>().ok()?;
    u64::try_from(n.longLongValue()).ok()
}

pub fn hidden(path: &str) -> Hidden {
    let snaps = Command::new("tmutil")
        .args(["listlocalsnapshots", "/"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| l.starts_with("com.apple"))
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    let swap = Command::new("sysctl")
        .args(["-n", "vm.swapusage"])
        .output()
        .ok()
        .and_then(|o| {
            let s = String::from_utf8_lossy(&o.stdout).to_string();
            let used = s
                .split("used = ")
                .nth(1)?
                .split('M')
                .next()?
                .trim()
                .parse::<f64>()
                .ok()?;
            Some((used * 1024.0 * 1024.0) as u64)
        });
    let mut vm: Vec<(String, u64)> = std::fs::read_dir("/private/var/vm")
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| Some((e.path().display().to_string(), e.metadata().ok()?.len())))
                .collect()
        })
        .unwrap_or_default();
    vm.sort();
    Hidden {
        free: statfs_free(path),
        free_important: important(path),
        local_snapshots: snaps,
        swap_used: swap,
        vm_files: vm,
    }
}
