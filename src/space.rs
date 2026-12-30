//! How much room a drive has, asked before a long job starts instead of finding out in the middle of it.

use std::path::Path;

/// The room on a drive, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    /// What this user can still write.
    pub free: u64,
    pub total: u64,
}

/// The room on the drive `path` is (or will be) on. None when the system does not say.
pub fn room(path: &Path) -> Option<Room> {
    let full = std::path::absolute(path).ok()?;
    let there = full.ancestors().find(|p| p.is_dir())?;
    room_at(there)
}

/// Bytes this user can still write to the drive `path` is (or will be) on.
pub fn free(path: &Path) -> Option<u64> {
    room(path).map(|r| r.free)
}

/// Warn when less than this many percent of the backup drive is free, unless the person chose another limit.
pub const DEFAULT_LIMIT: u8 = 10;

impl Room {
    pub fn percent(self) -> u64 {
        if self.total == 0 { 100 } else { (u128::from(self.free) * 100 / u128::from(self.total)) as u64 }
    }

    /// What is wrong, in a sentence, when the drive is below the limit or may not hold another backup like the
    /// largest recent one (`largest`, 0 when there is none). `limit` is in percent, 0 = never warn.
    pub fn low(self, limit: u8, largest: u64) -> Option<String> {
        let human = crate::core::human;
        if limit == 0 || self.total == 0 {
            return None;
        }
        // a backup grows with the files in it, so a quarter on top
        if largest > 0 && self.free < largest.saturating_add(largest / 4) {
            return Some(format!("Only {} is free, and your largest recent backup is {}. The next full backup may not fit.", human(self.free), human(largest)));
        }
        if u128::from(self.free) * 100 >= u128::from(self.total) * u128::from(limit) {
            return None;
        }
        let percent = match self.percent() {
            0 => "less than 1%".to_string(),
            n => format!("{n}%"),
        };
        Some(format!("Only {} of {} is free ({percent}).", human(self.free), human(self.total)))
    }
}

#[cfg(unix)]
fn room_at(dir: &Path) -> Option<Room> {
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
    let (blocks, avail, frsize, bsize) = (s.f_blocks as u64, s.f_bavail as u64, s.f_frsize as u64, s.f_bsize as u64);
    let size = if frsize > 0 { frsize } else { bsize };
    // some network and virtual file systems report no size at all: that is "unknown", not "full"
    (blocks > 0 && size > 0).then(|| Room { free: avail.saturating_mul(size), total: blocks.saturating_mul(size) })
}

#[cfg(windows)]
fn room_at(dir: &Path) -> Option<Room> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let (mut available, mut total) = (0u64, 0u64);
    // SAFETY: `wide` ends in a zero, the two numbers are valid for writing, and null is allowed for the last one.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, &mut total, std::ptr::null_mut()) };
    (ok != 0).then_some(Room { free: available, total })
}

#[cfg(not(any(unix, windows)))]
fn room_at(_dir: &Path) -> Option<Room> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_that_does_not_exist_yet_has_the_space_of_its_drive() {
        let t = std::env::temp_dir();
        assert!(super::free(&t).is_some_and(|n| n > 0));
        assert!(super::free(&t.join("not/there/yet")).is_some());
        let r = super::room(&t).unwrap();
        assert!(r.free <= r.total && r.percent() <= 100, "{r:?}");
    }

    #[test]
    fn a_drive_is_low_below_the_limit_or_when_the_next_backup_may_not_fit() {
        const GB: u64 = 1 << 30;
        let room = |free, total| super::Room { free: free * GB, total: total * GB };
        assert_eq!(room(300, 475).low(10, 9 * GB), None);
        assert_eq!(room(10, 100).low(10, GB), None, "exactly at the limit is still fine");
        assert_eq!(room(9, 100).low(10, GB).unwrap(), "Only 9.0 GB of 100.0 GB is free (9%).");
        assert!(room(1, 500).low(10, 0).unwrap().contains("(less than 1%)"));
        // plenty in percent, but the backups are large
        assert!(room(40, 100).low(10, 35 * GB).unwrap().contains("may not fit"));
        assert_eq!(room(44, 100).low(10, 35 * GB), None);
        // switched off, or a drive that does not say how large it is
        assert_eq!(room(0, 100).low(0, 35 * GB), None);
        assert_eq!(room(0, 0).low(10, GB), None);
        assert_eq!(super::Room { free: u64::MAX, total: u64::MAX }.low(20, u64::MAX / 2), None);
    }
}
