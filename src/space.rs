//! How much room a drive has, asked before a long job starts instead of finding out in the middle of it.

use std::path::Path;

/// Bytes this user can still write to the drive `path` is (or will be) on. None when the system does not say.
pub fn free(path: &Path) -> Option<u64> {
    let full = std::path::absolute(path).ok()?;
    let there = full.ancestors().find(|p| p.is_dir())?;
    free_at(there)
}

#[cfg(unix)]
fn free_at(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `c` is a valid C string and `s` is writable memory of the right size for the whole call.
    if unsafe { libc::statvfs(c.as_ptr(), s.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statvfs reported success, and every field is a plain integer that was zeroed before.
    let s = unsafe { s.assume_init() };
    #[allow(clippy::unnecessary_cast)] // the widths differ between systems
    let (blocks, avail, size) = (s.f_blocks as u64, s.f_bavail as u64, s.f_frsize as u64);
    // some network and virtual file systems report no size at all: that is "unknown", not "full"
    (blocks > 0).then(|| avail.saturating_mul(size))
}

#[cfg(windows)]
fn free_at(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0u64;
    // SAFETY: `wide` ends in a zero, `available` is valid for writing, and null is allowed for the other two.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(available)
}

#[cfg(not(any(unix, windows)))]
fn free_at(_dir: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_that_does_not_exist_yet_has_the_space_of_its_drive() {
        let t = std::env::temp_dir();
        assert!(super::free(&t).is_some_and(|n| n > 0));
        assert!(super::free(&t.join("not/there/yet")).is_some());
    }
}
