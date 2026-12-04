//! Chế độ máy yếu và số luồng nên dùng cho từng loại việc, tính từ [`MachineProfile`].
//! Viết lại từ PCTool.Core/Perf/WorkPlan.cs và ChildProcessPolicy.cs.
//! Chỉ là con số gợi ý + ưu tiên của tiến trình con; không đổi gì vĩnh viễn trên máy.

use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

use super::machine::{DiskKind, MachineProfile, MachineTier};

/// Cài đặt "Chế độ máy yếu" (lưu trong settings.json là "auto" / "on" / "off").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LowEndMode {
    /// Bật khi máy xếp hạng Yếu.
    #[default]
    Auto,
    On,
    Off,
}

impl LowEndMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkPlan {
    pub low_end: bool,
    /// Số luồng đọc nhiều file cùng lúc.
    pub io_workers: u32,
    /// Số việc tính toán / kiểm tra chạy cùng lúc.
    pub cpu_workers: u32,
    /// `-threads` cho libx264; 0 = để FFmpeg tự chọn.
    pub ffmpeg_threads: u32,
    pub robocopy_threads: u32,
    /// Chương trình phụ chạy ưu tiên "dưới bình thường" + EcoQoS.
    pub low_priority_children: bool,
}

impl WorkPlan {
    pub fn is_low_end(p: &MachineProfile, mode: LowEndMode) -> bool {
        match mode {
            LowEndMode::On => true,
            LowEndMode::Off => false,
            LowEndMode::Auto => p.tier() == MachineTier::Weak,
        }
    }

    pub fn for_machine(p: &MachineProfile, mode: LowEndMode) -> Self {
        let low = Self::is_low_end(p, mode);
        let cpus = p.logical_cpus.max(1);
        let half = (cpus / 2).clamp(1, 8);
        // HDD chỉ 1 luồng (nhiều luồng làm đầu đọc nhảy qua lại, chậm hơn); SSD song song có giới hạn.
        let io = if p.system_disk == DiskKind::Ssd && !low {
            half
        } else {
            1
        };
        Self {
            low_end: low,
            io_workers: io,
            cpu_workers: if low { 1 } else { half },
            // Máy yếu chừa lại ít nhất 1 luồng cho Windows và giao diện.
            ffmpeg_threads: if low { (cpus - 1).max(1) } else { 0 },
            robocopy_threads: if p.system_disk == DiskKind::Hdd {
                2
            } else if low {
                4
            } else {
                8
            },
            low_priority_children: low,
        }
    }

    /// Kế hoạch an toàn khi chưa đọc được cấu hình máy: ít luồng nhưng không hạ ưu tiên.
    pub const FALLBACK: WorkPlan = WorkPlan {
        low_end: false,
        io_workers: 1,
        cpu_workers: 1,
        ffmpeg_threads: 0,
        robocopy_threads: 2,
        low_priority_children: false,
    };

    pub fn describe(&self) -> String {
        if self.low_end {
            format!(
                "Chế độ máy yếu: BẬT (đọc đĩa {} luồng, xử lý {} luồng, chương trình phụ chạy ưu tiên thấp)",
                self.io_workers, self.cpu_workers
            )
        } else {
            format!(
                "Chế độ máy yếu: tắt (đọc đĩa {} luồng, xử lý {} luồng)",
                self.io_workers, self.cpu_workers
            )
        }
    }
}

static PLAN: RwLock<Option<WorkPlan>> = RwLock::new(None);
static LOW_PRIORITY: AtomicBool = AtomicBool::new(false);

/// Đặt kế hoạch cho phiên này (khi mở app và khi đổi công tắc).
pub fn set_plan(plan: WorkPlan) {
    *PLAN.write().unwrap_or_else(|e| e.into_inner()) = Some(plan);
    LOW_PRIORITY.store(plan.low_priority_children, Ordering::Relaxed);
}

/// Kế hoạch hiện tại; chưa có thì [`WorkPlan::FALLBACK`].
pub fn current_plan() -> WorkPlan {
    PLAN.read()
        .unwrap_or_else(|e| e.into_inner())
        .unwrap_or(WorkPlan::FALLBACK)
}

/// Chương trình phụ có nên chạy ưu tiên thấp không (đọc rất nhanh, dùng khi khởi động tiến trình).
pub fn low_priority_children() -> bool {
    LOW_PRIORITY.load(Ordering::Relaxed)
}

/// Cho luồng hiện tại vào "chế độ nền" của Windows (ưu tiên CPU, đọc đĩa thấp) khi quét ổ trên
/// máy yếu, để máy không bị đơ. Ra khỏi chế độ khi hết phạm vi.
pub struct BackgroundIoScope {
    on: bool,
}

impl BackgroundIoScope {
    pub fn enter(enabled: bool) -> Self {
        Self {
            on: enabled && super::win::background_mode(true),
        }
    }

    /// Theo Chế độ máy yếu hiện tại.
    pub fn when_low_end() -> Self {
        Self::enter(current_plan().low_end)
    }

    pub fn active(&self) -> bool {
        self.on
    }
}

impl Drop for BackgroundIoScope {
    fn drop(&mut self) {
        if self.on {
            super::win::background_mode(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(cpus: u32, ram_gb: u64, disk: DiskKind) -> MachineProfile {
        MachineProfile {
            logical_cpus: cpus,
            total_ram: ram_gb * 1_073_741_824,
            free_ram: 0,
            system_disk: disk,
            windows_build: 19045,
        }
    }

    // Tương đương WorkPlanTests (C#).
    #[test]
    fn auto_follows_tier_and_user_choice_wins() {
        let weak = p(4, 4, DiskKind::Hdd);
        let strong = p(16, 32, DiskKind::Ssd);
        assert!(WorkPlan::is_low_end(&weak, LowEndMode::Auto));
        assert!(!WorkPlan::is_low_end(&strong, LowEndMode::Auto));
        assert!(WorkPlan::is_low_end(&strong, LowEndMode::On));
        assert!(!WorkPlan::is_low_end(&weak, LowEndMode::Off));
    }

    #[test]
    fn numbers_for_weak_and_strong_machines() {
        let w = WorkPlan::for_machine(&p(4, 4, DiskKind::Hdd), LowEndMode::Auto);
        assert_eq!(
            w,
            WorkPlan {
                low_end: true,
                io_workers: 1,
                cpu_workers: 1,
                ffmpeg_threads: 3,
                robocopy_threads: 2,
                low_priority_children: true,
            }
        );
        let s = WorkPlan::for_machine(&p(16, 32, DiskKind::Ssd), LowEndMode::Auto);
        assert_eq!(
            s,
            WorkPlan {
                low_end: false,
                io_workers: 8,
                cpu_workers: 8,
                ffmpeg_threads: 0,
                robocopy_threads: 8,
                low_priority_children: false,
            }
        );
        let one = WorkPlan::for_machine(&p(1, 2, DiskKind::Ssd), LowEndMode::Auto);
        assert_eq!(one.ffmpeg_threads, 1);
        assert_eq!(one.robocopy_threads, 4);
        let forced = WorkPlan::for_machine(&p(16, 32, DiskKind::Ssd), LowEndMode::On);
        assert_eq!(forced.io_workers, 1);
        assert!(forced.describe().starts_with("Chế độ máy yếu: BẬT"));
        assert!(s.describe().starts_with("Chế độ máy yếu: tắt"));
    }

    #[test]
    fn mode_codes_round_trip() {
        for m in [LowEndMode::Auto, LowEndMode::On, LowEndMode::Off] {
            assert_eq!(LowEndMode::parse(m.code()), Some(m));
        }
        assert_eq!(LowEndMode::parse("ON"), None);
    }

    #[test]
    fn background_scope_off_does_nothing() {
        assert!(!BackgroundIoScope::enter(false).active());
        let s = BackgroundIoScope::enter(true);
        drop(s);
    }
}
