//! Windows `ProcessMemory` placeholder (ready to implement with `windows-sys` on Windows).

use super::ProcessMemory;

pub struct WindowsProcessMemory;

impl ProcessMemory for WindowsProcessMemory {
    fn pid(&self) -> u32 {
        0
    }
    fn is_alive(&self) -> bool {
        false
    }
    fn can_write(&self) -> bool {
        false
    }
    fn read_bytes(&self, _addr: u64, _size: usize) -> Result<Vec<u8>, i32> {
        Err(-1)
    }
    fn write_bytes(&mut self, _addr: u64, _data: &[u8]) -> Result<(), i32> {
        Err(-1)
    }
    fn iter_bss_ranges(&self, _main_base: u64, _main_size: u64) -> Vec<(u64, usize)> {
        Vec::new()
    }
}
