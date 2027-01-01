//! Linux process memory access via `process_vm_readv` / `process_vm_writev`.
//!
//! All `unsafe` blocks in the Linux memory backend are strictly isolated in this module.

use std::fs;
use std::path::Path;

use super::{MAX_BSS_CHUNK, MAX_USER_ADDR, MIN_USER_ADDR, ProcessMemory};

/// Find the PID of a running `totk` process via `/proc`.
pub fn find_totk_pid_linux() -> Option<u32> {
    let entries = fs::read_dir("/proc").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Ok(pid) = name_str.parse::<u32>() else {
            continue;
        };
        let p = entry.path();
        if let Ok(exe) = fs::read_link(p.join("exe"))
            && exe.file_name().and_then(|s| s.to_str()) == Some("totk")
        {
            return Some(pid);
        }
        if let Ok(comm) = fs::read_to_string(p.join("comm"))
            && comm.trim() == "totk"
        {
            return Some(pid);
        }
    }
    None
}

/// Return true if `pid` exists (`kill(pid, 0)` succeeds or returns `EPERM`).
pub fn is_pid_alive_linux(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: `kill(pid, 0)` only checks process existence without delivering any signal.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    err == libc::EPERM
}

/// Read `size` bytes from `addr` in `pid` using `process_vm_readv`.
pub fn read_process_bytes_linux(pid: u32, addr: u64, size: usize) -> Result<Vec<u8>, i32> {
    if pid == 0
        || pid > i32::MAX as u32
        || !(MIN_USER_ADDR..=MAX_USER_ADDR).contains(&addr)
        || size == 0
    {
        return Err(libc::EINVAL);
    }
    let mut buf = vec![0u8; size];
    let local = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: size,
    };
    let remote = libc::iovec {
        iov_base: addr as *mut libc::c_void,
        iov_len: size,
    };
    // SAFETY: `local` points to our owned mutable buffer of length `size`, and `remote`
    // is a validated user-space address read safely by the kernel (returns EFAULT if unmapped).
    let nread = unsafe { libc::process_vm_readv(pid as libc::pid_t, &local, 1, &remote, 1, 0) };
    if nread != size as isize {
        return Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO));
    }
    Ok(buf)
}

/// Write `data` to `addr` in `pid` using `process_vm_writev`.
pub fn write_process_bytes_linux(pid: u32, addr: u64, data: &[u8]) -> Result<(), i32> {
    if pid == 0
        || pid > i32::MAX as u32
        || !(MIN_USER_ADDR..=MAX_USER_ADDR).contains(&addr)
        || data.is_empty()
    {
        return Err(libc::EINVAL);
    }
    let local = libc::iovec {
        iov_base: data.as_ptr() as *mut libc::c_void,
        iov_len: data.len(),
    };
    let remote = libc::iovec {
        iov_base: addr as *mut libc::c_void,
        iov_len: data.len(),
    };
    // SAFETY: `local` points to valid immutable slice bytes of length `data.len()`; the kernel
    // copies from `local` into `remote` without dereferencing `remote` in our address space.
    let nwritten = unsafe { libc::process_vm_writev(pid as libc::pid_t, &local, 1, &remote, 1, 0) };
    if nwritten != data.len() as isize {
        return Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO));
    }
    Ok(())
}

/// Probe whether `process_vm_readv` is permitted for `pid`.
/// `EFAULT` indicates permission succeeded (the probe address was simply unmapped).
pub fn can_read_process_memory_linux(pid: u32, probe_addr: u64) -> bool {
    if pid == 0 {
        return false;
    }
    match read_process_bytes_linux(pid, probe_addr, 1) {
        Ok(_) => true,
        Err(err) => !matches!(
            err,
            libc::EPERM | libc::EACCES | libc::ENOSYS | libc::ESRCH | libc::EIO
        ),
    }
}

/// Parse `/proc/<pid>/maps` text for writable `.bss` candidate ranges of `main`.
pub fn parse_maps_bss_ranges(maps_text: &str, main_base: u64, main_size: u64) -> Vec<(u64, usize)> {
    let start_bound = main_base.saturating_add(0x200_0000);
    let end_bound = main_base.saturating_add(main_size.max(0x680_0000));
    let mut ranges = Vec::new();
    for line in maps_text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(addr_range), Some(perms)) = (parts.next(), parts.next()) else {
            continue;
        };
        if !perms.contains('r') || !perms.contains('w') {
            continue;
        }
        let Some((lo_s, hi_s)) = addr_range.split_once('-') else {
            continue;
        };
        let (Ok(lo), Ok(hi)) = (u64::from_str_radix(lo_s, 16), u64::from_str_radix(hi_s, 16))
        else {
            continue;
        };
        if hi <= start_bound || lo >= end_bound {
            continue;
        }
        let clamped_lo = lo.max(start_bound);
        let clamped_hi = hi.min(end_bound);
        let size = (clamped_hi - clamped_lo) as usize;
        if size > 0 && size <= MAX_BSS_CHUNK {
            ranges.push((clamped_lo, size));
        }
    }
    ranges
}

/// Read `/proc/<pid>/maps` for candidate `.bss` ranges.
pub fn iter_bss_ranges_linux(pid: u32, main_base: u64, main_size: u64) -> Vec<(u64, usize)> {
    let path = format!("/proc/{pid}/maps");
    fs::read_to_string(Path::new(&path))
        .map(|text| parse_maps_bss_ranges(&text, main_base, main_size))
        .unwrap_or_default()
}

/// Linux `ProcessMemory` implementation backed by `process_vm_readv` / `process_vm_writev`.
pub struct LinuxProcessMemory {
    pid: u32,
    can_write: bool,
}

impl LinuxProcessMemory {
    pub fn attach(pid: u32) -> Self {
        Self {
            pid,
            can_write: true,
        }
    }
}

impl ProcessMemory for LinuxProcessMemory {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn is_alive(&self) -> bool {
        is_pid_alive_linux(self.pid)
    }

    fn can_write(&self) -> bool {
        self.can_write
    }

    fn read_bytes(&self, addr: u64, size: usize) -> Result<Vec<u8>, i32> {
        read_process_bytes_linux(self.pid, addr, size)
    }

    fn write_bytes(&mut self, addr: u64, data: &[u8]) -> Result<(), i32> {
        if !self.can_write {
            return Err(libc::EPERM);
        }
        match write_process_bytes_linux(self.pid, addr, data) {
            Ok(()) => Ok(()),
            Err(err) => {
                if matches!(err, libc::EPERM | libc::EACCES) {
                    self.can_write = false;
                }
                Err(err)
            }
        }
    }

    fn iter_bss_ranges(&self, main_base: u64, main_size: u64) -> Vec<(u64, usize)> {
        iter_bss_ranges_linux(self.pid, main_base, main_size)
    }
}
