//! Công tắc "Máy yếu" ở thanh trên: Tự động / Luôn bật / Tắt, và dòng cấu hình máy.
//! Cấu hình máy đọc MỘT lần lúc mở app (ở nền), đổi công tắc thì tính lại kế hoạch ngay.

use std::sync::Mutex;

use pctool_core::framework::{CancelToken, SettingsService, logger};
use pctool_core::perf::{
    DiskKind, LowEndMode, MachineProfile, WorkPlan, current_plan, read_profile, set_plan,
};
use pctool_core::system::ScriptRunner;
use serde::Serialize;

use super::lock;

static PROFILE: Mutex<Option<MachineProfile>> = Mutex::new(None);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LowEndView {
    /// "auto" / "on" / "off".
    pub mode: &'static str,
    /// Chế độ máy yếu đang có hiệu lực.
    pub active: bool,
    /// "Yếu" / "Trung bình" / "Mạnh"; rỗng khi chưa đọc xong cấu hình máy.
    pub tier: String,
    /// Một dòng mô tả máy + lý do (hiện khi rê chuột).
    pub detail: String,
}

/// Cấu hình tạm khi chưa đọc xong: số luồng CPU thật, còn lại "không rõ" (không bị coi là yếu).
fn unknown_profile() -> MachineProfile {
    MachineProfile {
        logical_cpus: std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1),
        total_ram: 0,
        free_ram: 0,
        system_disk: DiskKind::Unknown,
        windows_build: 0,
    }
}

fn apply(profile: &MachineProfile, mode: LowEndMode) -> WorkPlan {
    let plan = WorkPlan::for_machine(profile, mode);
    set_plan(plan);
    plan
}

pub fn view(settings: &SettingsService) -> LowEndView {
    let profile = lock(&PROFILE).clone();
    let plan = current_plan();
    LowEndView {
        mode: settings.low_end_mode().code(),
        active: plan.low_end,
        tier: profile
            .as_ref()
            .map(|p| p.tier().text().to_string())
            .unwrap_or_default(),
        detail: match &profile {
            Some(p) => format!("{}\n{}", p.describe(), plan.describe()),
            None => "Đang đọc cấu hình máy...".into(),
        },
    }
}

/// Đọc cấu hình máy (gọi ở luồng nền lúc mở app) rồi bật / tắt Chế độ máy yếu theo cài đặt.
pub fn init(settings: &SettingsService, run: &dyn ScriptRunner) {
    // Trong lúc đọc: tính theo số luồng CPU, chưa hạ ưu tiên (trừ khi người dùng chọn Luôn bật).
    apply(&unknown_profile(), settings.low_end_mode());
    let mut timer = pctool_core::perf::PerfTimer::start("Đọc cấu hình máy");
    let profile = match read_profile(run, &CancelToken::new()) {
        Ok(p) => p,
        Err(e) => {
            timer.fail();
            logger::warn(&format!(
                "Không đọc được cấu hình máy, dùng mặc định an toàn: {e}"
            ));
            return;
        }
    };
    drop(timer);
    let plan = apply(&profile, settings.low_end_mode());
    logger::info(&format!("Cấu hình máy: {}", profile.describe()));
    logger::info(&plan.describe());
    *lock(&PROFILE) = Some(profile);
}

/// Đổi công tắc. Trả về trạng thái mới, hoặc lỗi nếu giá trị lạ.
pub fn change(settings: &SettingsService, code: &str) -> Result<LowEndView, String> {
    let mode = LowEndMode::parse(code)
        .ok_or_else(|| "Chỉ chọn được Tự động, Luôn bật hoặc Tắt.".to_string())?;
    if !settings.set_low_end_mode(mode) {
        logger::warn("Không lưu được cài đặt Chế độ máy yếu (vẫn áp dụng cho lần chạy này).");
    }
    let profile = lock(&PROFILE).clone().unwrap_or_else(unknown_profile);
    let plan = apply(&profile, mode);
    logger::info(&plan.describe());
    Ok(view(settings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::test_support::TempDir;
    use pctool_core::framework::Error;
    use pctool_core::system::PowerShellOutput;

    /// Một test duy nhất vì kế hoạch là trạng thái chung của cả app.
    #[test]
    fn init_reads_profile_and_switch_changes_plan() {
        let dir = TempDir::new("lowend");
        let s = SettingsService::open(dir.0.join("settings.json"));
        let hdd = |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            Ok(PowerShellOutput {
                exit_code: 0,
                output: "HDD|7200|SATA".into(),
                error: String::new(),
                timed_out: false,
            })
        };
        init(&s, &hdd);
        let v = view(&s);
        assert_eq!(v.mode, "auto");
        assert_eq!(v.tier, "Yếu", "ổ HDD luôn là máy yếu");
        assert!(v.active);
        assert!(v.detail.contains("ổ hệ thống HDD"), "{}", v.detail);
        assert!(pctool_core::perf::low_priority_children());

        let v = change(&s, "off").unwrap();
        assert!(!v.active);
        assert_eq!(v.mode, "off");
        assert!(!pctool_core::perf::low_priority_children());
        assert_eq!(s.low_end_mode(), LowEndMode::Off);

        assert!(change(&s, "nhanh").is_err());
        let v = change(&s, "auto").unwrap();
        assert!(v.active);
        // Trả lại trạng thái bình thường cho các test khác.
        set_plan(WorkPlan::FALLBACK);
    }
}
