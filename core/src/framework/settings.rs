//! Đọc/ghi settings.json. Ghi nguyên tử (ghi .tmp rồi đổi tên), giữ 3 bản .bak,
//! file hỏng đổi tên .corrupt và dùng mặc định, file do bản app mới hơn tạo thì chỉ đọc.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::atomic_file::{self, with_suffix};
use super::{FixOptions, logger, paths};
use crate::github_manager::schedule::OverviewSchedule;

/// File cài đặt lớn hơn mức này coi như hỏng (CLAUDE.md: file nhập ≤ 1.000.000 byte).
const MAX_FILE_BYTES: u64 = 1_000_000;

pub const SAFE_MODE_MESSAGE: &str = "Chế độ an toàn đang bật nên mọi thao tác thay đổi máy bị khóa. Tắt Chế độ an toàn ở góc trên nếu bạn chắc chắn muốn làm.";

/// Nội dung settings.json. Tên trường trong file theo kiểu camelCase giống bản C#.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsData {
    pub schema_version: i32,
    /// Ô "Chạy thử" bật sẵn ở mọi màn hình.
    pub dry_run_default: bool,
    /// Chế độ an toàn (máy công ty): khóa mọi thao tác thay đổi máy, chỉ cho quét và xem.
    pub safe_mode: bool,
    pub backup_root: String,
    pub defender_off_minutes: i32,
    pub log_retention_days: i32,
    /// Luôn true: không cho tắt hộp xác nhận (an toàn cho người nhà).
    pub confirm_before_fix: bool,
    /// Chế độ máy yếu: "auto" (bật khi máy Yếu), "on", "off". Giống bản C#.
    pub low_end_mode: String,
    pub github_schedule: Option<OverviewSchedule>,
}

impl SettingsData {
    pub const CURRENT_SCHEMA: i32 = 1;

    /// Đưa giá trị sai/ngoài khoảng về mặc định, để file bị sửa tay cũng không làm hỏng app.
    pub fn normalized(mut self) -> Self {
        if !matches!(self.defender_off_minutes, 15 | 30 | 60) {
            self.defender_off_minutes = 30;
        }
        if !(7..=365).contains(&self.log_retention_days) {
            self.log_retention_days = 30;
        }
        self.confirm_before_fix = true;
        if self
            .github_schedule
            .as_ref()
            .is_some_and(|schedule| !schedule.valid())
        {
            self.github_schedule = None;
        }
        if crate::perf::LowEndMode::parse(&self.low_end_mode).is_none() {
            self.low_end_mode = "auto".into();
        }
        self
    }
}

impl Default for SettingsData {
    fn default() -> Self {
        Self {
            schema_version: Self::CURRENT_SCHEMA,
            dry_run_default: true,
            safe_mode: false,
            backup_root: String::new(),
            defender_off_minutes: 30,
            log_retention_days: 30,
            confirm_before_fix: true,
            low_end_mode: "auto".into(),
            github_schedule: None,
        }
    }
}

type Listener = Arc<dyn Fn() + Send + Sync>;

pub struct SettingsService {
    path: PathBuf,
    data: Mutex<SettingsData>,
    read_only: bool,
    warning: Option<String>,
    listeners: Mutex<Vec<Listener>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl SettingsService {
    /// Mở cài đặt ở chỗ chuẩn: `%ProgramData%\PCTool\settings.json`.
    pub fn open_default() -> Self {
        Self::open(paths::settings_file())
    }

    /// Đọc file (không tự tạo file nếu chưa có).
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let (data, read_only, warning) = load_from_disk(&path);
        Self {
            path,
            data: Mutex::new(data),
            read_only,
            warning,
            listeners: Mutex::new(Vec::new()),
        }
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub fn data(&self) -> SettingsData {
        lock(&self.data).clone()
    }

    pub fn safe_mode(&self) -> bool {
        lock(&self.data).safe_mode
    }

    pub fn dry_run_default(&self) -> bool {
        lock(&self.data).dry_run_default
    }

    pub fn defender_off_minutes(&self) -> i32 {
        lock(&self.data).defender_off_minutes
    }

    pub fn low_end_mode(&self) -> crate::perf::LowEndMode {
        crate::perf::LowEndMode::parse(&lock(&self.data).low_end_mode).unwrap_or_default()
    }

    pub fn set_low_end_mode(&self, mode: crate::perf::LowEndMode) -> bool {
        self.update(|d| d.low_end_mode = mode.code().into())
    }

    /// Đăng ký nhận báo khi cài đặt thay đổi.
    pub fn on_changed(&self, listener: impl Fn() + Send + Sync + 'static) {
        lock(&self.listeners).push(Arc::new(listener));
    }

    /// Tạo tùy chọn chạy cho FixExecutor từ cài đặt hiện tại. Mọi màn hình dùng hàm này
    /// nên Chế độ an toàn luôn có hiệu lực, không thể quên ở một nơi nào đó.
    pub fn build_options(&self, dry_run: bool, create_restore_point: bool) -> FixOptions {
        FixOptions {
            dry_run,
            safe_mode: self.safe_mode(),
            create_restore_point,
        }
    }

    pub fn set_safe_mode(&self, on: bool) -> bool {
        self.update(|d| d.safe_mode = on)
    }

    pub fn set_dry_run_default(&self, on: bool) -> bool {
        self.update(|d| d.dry_run_default = on)
    }

    /// Số phút tắt tạm Defender mặc định. Chỉ nhận 15, 30, 60; số khác bị từ chối (trả `false`,
    /// không đổi gì) để giao diện không lặng lẽ lưu một giá trị khác với điều người dùng chọn.
    pub fn set_defender_off_minutes(&self, minutes: i32) -> bool {
        if !matches!(minutes, 15 | 30 | 60) {
            return false;
        }
        self.update(|d| d.defender_off_minutes = minutes)
    }

    /// Số ngày giữ nhật ký. Chỉ nhận 7 đến 365; số khác bị từ chối (trả `false`, không đổi gì).
    pub fn set_log_retention_days(&self, days: i32) -> bool {
        if !(7..=365).contains(&days) {
            return false;
        }
        self.update(|d| d.log_retention_days = days)
    }

    /// Chỉ đổi lịch khi bản đọc vẫn còn hiện hành và lưu đĩa thành công.
    pub fn update_github_schedule(
        &self,
        expected: Option<&OverviewSchedule>,
        next: Option<OverviewSchedule>,
    ) -> bool {
        let mut data = lock(&self.data);
        if self.read_only
            || data.github_schedule.as_ref() != expected
            || next.as_ref().is_some_and(|schedule| !schedule.valid())
        {
            return false;
        }
        let mut changed = data.clone();
        changed.github_schedule = next;
        if !self.try_save(&changed) {
            return false;
        }
        *data = changed;
        true
    }

    /// Trả về false nếu không ghi được (file chỉ đọc hoặc lỗi ổ đĩa).
    /// Giá trị trong bộ nhớ vẫn đổi để phiên này an toàn.
    fn update(&self, change: impl FnOnce(&mut SettingsData)) -> bool {
        let saved = {
            let mut data = lock(&self.data);
            change(&mut data);
            *data = data.clone().normalized();
            !self.read_only && self.try_save(&data)
        };
        let listeners: Vec<Listener> = lock(&self.listeners).clone();
        for l in listeners {
            l();
        }
        saved
    }

    fn try_save(&self, data: &SettingsData) -> bool {
        match save_atomic(&self.path, data) {
            Ok(()) => true,
            Err(e) => {
                logger::warn(&format!("Không ghi được settings.json: {e}"));
                false
            }
        }
    }
}

fn load_from_disk(path: &Path) -> (SettingsData, bool, Option<String>) {
    if !path.exists() {
        return (SettingsData::default(), false, None);
    }

    let parsed = read_limited(path)
        .and_then(|text| serde_json::from_str::<SettingsData>(&text).map_err(|e| e.to_string()));

    match parsed {
        Ok(data) => {
            if data.schema_version > SettingsData::CURRENT_SCHEMA {
                let w = "File cài đặt do bản Tool PC mới hơn tạo ra nên chỉ đọc, thay đổi sẽ không được lưu.";
                (data.normalized(), true, Some(w.to_string()))
            } else {
                (data.normalized(), false, None)
            }
        }
        Err(e) => {
            // Không xóa: giữ bản hỏng để người hỗ trợ xem.
            let _ = fs::rename(path, with_suffix(path, ".corrupt"));
            logger::warn(&format!(
                "settings.json bị hỏng ({e}), đã đổi tên thành .corrupt."
            ));
            let w = "File cài đặt bị hỏng, đã giữ bản hỏng (.corrupt) và dùng cài đặt mặc định.";
            (SettingsData::default(), false, Some(w.to_string()))
        }
    }
}

fn read_limited(path: &Path) -> Result<String, String> {
    let len = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_FILE_BYTES {
        return Err(format!("file quá lớn ({len} byte)"));
    }
    fs::read_to_string(path).map_err(|e| e.to_string())
}

fn save_atomic(path: &Path, data: &SettingsData) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(data).map_err(std::io::Error::other)?;
    atomic_file::write_atomic(path, json.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::test_doubles::{FakeFix, FakeRestorePoints};
    use crate::framework::{CancelToken, FixExecutor, FixOutcome};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Thư mục tạm riêng cho mỗi test, tự xóa khi xong.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("pctool-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
        fn file(&self) -> PathBuf {
            self.0.join("settings.json")
        }
        fn write(&self, text: &str) {
            fs::create_dir_all(&self.0).unwrap();
            fs::write(self.file(), text).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn no_file_uses_safe_defaults() {
        let t = TempDir::new("nofile");
        let s = SettingsService::open(t.file());

        assert!(s.dry_run_default());
        assert!(!s.safe_mode());
        assert_eq!(s.defender_off_minutes(), 30);
        assert!(!s.read_only());
        assert!(!t.file().exists()); // đọc không tự tạo file
    }

    #[test]
    fn github_schedule_persists_and_stale_claim_cannot_overwrite_changes() {
        let t = TempDir::new("github-schedule");
        let settings = SettingsService::open(t.file());
        assert!(settings.data().github_schedule.is_none());
        let first = OverviewSchedule::new(1, vec!["owner/repo".into()], 7, 10).unwrap();
        assert!(settings.update_github_schedule(None, Some(first.clone())));
        assert!(!settings.update_github_schedule(None, None));
        let reopened = SettingsService::open(t.file());
        assert_eq!(reopened.data().github_schedule, Some(first.clone()));
        assert!(reopened.update_github_schedule(Some(&first), None));
        assert!(
            SettingsService::open(t.file())
                .data()
                .github_schedule
                .is_none()
        );
    }

    #[test]
    fn safe_mode_is_persisted_across_instances() {
        let t = TempDir::new("persist");
        assert!(SettingsService::open(t.file()).set_safe_mode(true));
        assert!(SettingsService::open(t.file()).safe_mode());

        SettingsService::open(t.file()).set_safe_mode(false);
        assert!(!SettingsService::open(t.file()).safe_mode());
    }

    #[test]
    fn json_uses_documented_names() {
        let t = TempDir::new("names");
        SettingsService::open(t.file()).set_safe_mode(true);

        let text = fs::read_to_string(t.file()).unwrap();

        assert!(text.contains("\"safeMode\": true"), "{text}");
        assert!(text.contains("\"dryRunDefault\": true"));
        assert!(text.contains("\"confirmBeforeFix\": true"));
        assert!(text.contains("\"schemaVersion\": 1"));
    }

    #[test]
    fn low_end_mode_defaults_to_auto_and_is_saved() {
        use crate::perf::LowEndMode;
        let t = TempDir::new("lowend");
        t.write(r#"{"schemaVersion":1,"lowEndMode":"nhanh"}"#);
        let s = SettingsService::open(t.file());
        assert_eq!(s.low_end_mode(), LowEndMode::Auto);
        assert!(s.set_low_end_mode(LowEndMode::Off));
        assert!(
            fs::read_to_string(t.file())
                .unwrap()
                .contains("\"lowEndMode\": \"off\"")
        );
        assert_eq!(
            SettingsService::open(t.file()).low_end_mode(),
            LowEndMode::Off
        );
    }

    #[test]
    fn hand_edited_bad_values_are_normalized() {
        let t = TempDir::new("normalize");
        t.write(r#"{"schemaVersion":1,"defenderOffMinutes":9999,"logRetentionDays":1,"confirmBeforeFix":false,"safeMode":true}"#);

        let s = SettingsService::open(t.file());

        assert_eq!(s.defender_off_minutes(), 30);
        assert!(s.safe_mode());
        s.set_dry_run_default(false);
        let saved = fs::read_to_string(t.file()).unwrap();
        assert!(saved.contains("\"logRetentionDays\": 30"));
        assert!(saved.contains("\"confirmBeforeFix\": true")); // không cho tắt xác nhận
    }

    #[test]
    fn corrupt_file_is_renamed_not_deleted_and_defaults_used() {
        let t = TempDir::new("corrupt");
        t.write("{ hỏng");

        let s = SettingsService::open(t.file());

        assert!(s.dry_run_default());
        assert!(s.warning().is_some());
        assert!(with_suffix(&t.file(), ".corrupt").exists());
    }

    #[test]
    fn wrong_type_counts_as_corrupt() {
        let t = TempDir::new("wrongtype");
        t.write(r#"{"safeMode":"có"}"#);

        let s = SettingsService::open(t.file());

        assert!(s.warning().is_some());
        assert!(with_suffix(&t.file(), ".corrupt").exists());
    }

    #[test]
    fn too_large_file_counts_as_corrupt() {
        let t = TempDir::new("toolarge");
        t.write(&" ".repeat(1_000_001));

        let s = SettingsService::open(t.file());

        assert!(s.warning().is_some());
        assert!(with_suffix(&t.file(), ".corrupt").exists());
    }

    #[test]
    fn newer_schema_is_read_only_not_overwritten_but_still_applies_in_memory() {
        let t = TempDir::new("newer");
        t.write(r#"{"schemaVersion":99,"safeMode":false}"#);
        let before = fs::read_to_string(t.file()).unwrap();
        let s = SettingsService::open(t.file());

        let saved = s.set_safe_mode(true);

        assert!(s.read_only());
        assert!(!saved);
        assert!(s.safe_mode()); // phiên này vẫn an toàn
        assert_eq!(fs::read_to_string(t.file()).unwrap(), before);
    }

    #[test]
    fn changed_is_raised() {
        let t = TempDir::new("changed");
        let s = SettingsService::open(t.file());
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        s.on_changed(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        });

        s.set_safe_mode(true);

        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn save_keeps_up_to_three_backups_no_temp_left() {
        let t = TempDir::new("backups");
        let s = SettingsService::open(t.file());
        for i in 0..6 {
            s.set_safe_mode(i % 2 == 0);
        }

        assert!(with_suffix(&t.file(), ".bak3").exists());
        assert!(!with_suffix(&t.file(), ".bak4").exists());
        assert!(!with_suffix(&t.file(), ".tmp").exists());
    }

    #[test]
    fn build_options_carries_safe_mode_and_dry_run() {
        let t = TempDir::new("options");
        let s = SettingsService::open(t.file());

        let off = s.build_options(false, false);
        s.set_safe_mode(true);
        let on = s.build_options(true, false);

        assert!(!off.safe_mode);
        assert!(!off.dry_run);
        assert!(on.safe_mode);
        assert!(on.dry_run);
        assert!(!on.create_restore_point);
    }

    #[test]
    fn safe_mode_on_through_build_options_blocks_a_real_run() {
        let t = TempDir::new("blocks");
        let s = SettingsService::open(t.file());
        s.set_safe_mode(true);
        let fix = FakeFix::default();

        let r = FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            &fix,
            s.build_options(false, false),
            &mut |_| {},
            &CancelToken::new(),
        );

        assert_eq!(r.outcome, FixOutcome::Blocked);
        assert_eq!(fix.execute_calls(), 0);
    }
    #[test]
    fn defender_minutes_only_accepts_15_30_60() {
        let dir = TempDir::new("defender-minutes");
        let s = SettingsService::open(dir.file());
        assert!(s.set_defender_off_minutes(60));
        assert_eq!(s.defender_off_minutes(), 60);
        for bad in [0, 14, 45, 61, -30] {
            assert!(!s.set_defender_off_minutes(bad), "{bad}");
            assert_eq!(
                s.defender_off_minutes(),
                60,
                "{bad} không được làm đổi giá trị"
            );
        }
        let again = SettingsService::open(dir.file());
        assert_eq!(again.defender_off_minutes(), 60, "đã lưu ra file");
    }

    #[test]
    fn log_days_only_accepts_7_to_365() {
        let dir = TempDir::new("log-days");
        let s = SettingsService::open(dir.file());
        assert!(s.set_log_retention_days(7));
        assert!(s.set_log_retention_days(365));
        assert_eq!(s.data().log_retention_days, 365);
        for bad in [0, 6, 366, -1] {
            assert!(!s.set_log_retention_days(bad), "{bad}");
        }
        assert_eq!(s.data().log_retention_days, 365);
    }
}
