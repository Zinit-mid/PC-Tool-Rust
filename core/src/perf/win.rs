//! Vài hàm API Windows (kernel32) khai báo tay, không cần thêm crate.
//! Trên máy khác (Linux, chỉ để build/test) dùng bản thay thế an toàn.

/// (RAM tổng, RAM trống) theo byte; 0 nếu không đọc được.
pub(crate) fn memory_status() -> (u64, u64) {
    imp::memory_status()
}

/// (RAM đang dùng, RAM đỉnh) của chính PCTool, theo byte; 0 nếu không đọc được.
pub(crate) fn process_memory() -> (u64, u64) {
    imp::process_memory()
}

/// Bật EcoQoS (Windows ưu tiên tiết kiệm điện) cho một tiến trình con. Lỗi thì bỏ qua.
pub(crate) fn set_eco_qos(child: &std::process::Child) {
    imp::set_eco_qos(child)
}

/// Cho luồng hiện tại vào / ra "chế độ nền" (ưu tiên CPU, đọc đĩa thấp). Trả `true` nếu được.
pub(crate) fn background_mode(begin: bool) -> bool {
    imp::background_mode(begin)
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[repr(C)]
    struct PowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }

    const PROCESS_POWER_THROTTLING: i32 = 4;
    const EXECUTION_SPEED: u32 = 0x1;
    const THREAD_MODE_BACKGROUND_BEGIN: i32 = 0x0001_0000;
    const THREAD_MODE_BACKGROUND_END: i32 = 0x0002_0000;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentThread() -> *mut c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
        fn SetProcessInformation(
            process: *mut c_void,
            class: i32,
            info: *const c_void,
            size: u32,
        ) -> i32;
        fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
    }

    pub(super) fn memory_status() -> (u64, u64) {
        let mut m = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        // SAFETY: con trỏ tới biến cục bộ đúng kích thước, length đã đặt như API yêu cầu.
        let ok = unsafe { GlobalMemoryStatusEx(&mut m) };
        if ok != 0 {
            (m.total_phys, m.avail_phys)
        } else {
            (0, 0)
        }
    }

    pub(super) fn process_memory() -> (u64, u64) {
        let size = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        let mut c = ProcessMemoryCounters {
            cb: size,
            page_fault_count: 0,
            peak_working_set_size: 0,
            working_set_size: 0,
            quota_peak_paged_pool_usage: 0,
            quota_paged_pool_usage: 0,
            quota_peak_non_paged_pool_usage: 0,
            quota_non_paged_pool_usage: 0,
            pagefile_usage: 0,
            peak_pagefile_usage: 0,
        };
        // SAFETY: GetCurrentProcess trả giả-handle luôn hợp lệ; c là biến cục bộ đúng kích thước.
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, size) };
        if ok != 0 {
            (c.working_set_size as u64, c.peak_working_set_size as u64)
        } else {
            (0, 0)
        }
    }

    pub(super) fn set_eco_qos(child: &std::process::Child) {
        let state = PowerThrottlingState {
            version: 1,
            control_mask: EXECUTION_SPEED,
            state_mask: EXECUTION_SPEED,
        };
        // SAFETY: handle của tiến trình con còn sống trong suốt lời gọi (child đang được mượn);
        // state là biến cục bộ đúng kích thước. Windows cũ không hỗ trợ thì hàm trả lỗi, bỏ qua.
        unsafe {
            SetProcessInformation(
                child.as_raw_handle() as *mut c_void,
                PROCESS_POWER_THROTTLING,
                (&state as *const PowerThrottlingState).cast(),
                std::mem::size_of::<PowerThrottlingState>() as u32,
            );
        }
    }

    pub(super) fn background_mode(begin: bool) -> bool {
        let mode = if begin {
            THREAD_MODE_BACKGROUND_BEGIN
        } else {
            THREAD_MODE_BACKGROUND_END
        };
        // SAFETY: GetCurrentThread trả giả-handle của luồng hiện tại, luôn hợp lệ.
        unsafe { SetThreadPriority(GetCurrentThread(), mode) != 0 }
    }
}

#[cfg(not(windows))]
mod imp {
    /// Đọc `/proc/meminfo` (chỉ để test trên Linux).
    pub(super) fn memory_status() -> (u64, u64) {
        let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        (
            kb(&text, "MemTotal:") * 1024,
            kb(&text, "MemAvailable:") * 1024,
        )
    }

    pub(super) fn process_memory() -> (u64, u64) {
        let text = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        (kb(&text, "VmRSS:") * 1024, kb(&text, "VmHWM:") * 1024)
    }

    fn kb(text: &str, key: &str) -> u64 {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    pub(super) fn set_eco_qos(_child: &std::process::Child) {}

    pub(super) fn background_mode(_begin: bool) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_read_on_this_machine() {
        let (total, free) = memory_status();
        assert!(total > 0, "RAM tổng phải > 0");
        assert!(free <= total);
        let (ws, peak) = process_memory();
        assert!(ws > 0 && peak >= ws, "ws={ws} peak={peak}");
    }

    #[test]
    fn background_mode_can_be_left_after_entering() {
        if background_mode(true) {
            assert!(background_mode(false));
        }
    }
}
