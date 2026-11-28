//! Tàn dư sau khi gỡ: tìm thư mục còn sót (CHỈ ĐỌC) và CHUYỂN vào nơi cách ly
//! `%ProgramData%\PCTool\leftovers\<ngày giờ>`. Không xóa file nào, không đụng Registry.
//! Viết lại từ PCTool.Core/Uninstall/Leftovers.cs (C#).

use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use super::program::InstalledProgram;
use super::text::{norm_path, utf16_len};
use crate::cleanup::fs_util;
use crate::cleanup::size_text;
use crate::framework::local_time::{self, LocalTime};
use crate::framework::{CancelToken, Error, Fix, FixResult, logger, paths};

/// Một thư mục còn sót.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftoverFolder {
    pub path: String,
    pub bytes: u64,
    pub files: u64,
}

pub struct LeftoverRoots;

impl LeftoverRoots {
    /// Program Files (64 và 32-bit), ProgramData, AppData\Roaming và AppData\Local.
    pub fn default_roots() -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        let candidates = [
            std::env::var("ProgramFiles").ok(),
            std::env::var("ProgramFiles(x86)").ok(),
            Some(paths::program_data().to_string_lossy().into_owned()),
            std::env::var("APPDATA").ok(),
            std::env::var("LOCALAPPDATA").ok(),
        ];
        for r in candidates.into_iter().flatten() {
            if !r.trim().is_empty() && !v.iter().any(|x| norm_path(x) == norm_path(&r)) {
                v.push(r);
            }
        }
        v
    }

    /// Nơi cách ly: `%ProgramData%\PCTool\leftovers`.
    pub fn default_quarantine() -> PathBuf {
        paths::data_dir().join("leftovers")
    }

    /// `true` nếu `path` nằm BÊN TRONG một trong các thư mục gốc (không phải chính thư mục gốc).
    /// Đường dẫn có `.` hoặc `..` luôn bị từ chối (bản C# dựa vào bước chuẩn hóa của .NET).
    pub fn inside_any(roots: &[String], path: &str) -> bool {
        let p = norm_path(path);
        if p.split('\\').any(|s| s == "." || s == "..") {
            return false;
        }
        roots.iter().any(|r| {
            let r = norm_path(r);
            !r.is_empty() && p.starts_with(&format!("{r}\\"))
        })
    }
}

/// Tên thư mục chung chung: không đoán tàn dư theo những tên này.
const GENERIC: &[&str] = &[
    "microsoft",
    "windows",
    "common files",
    "temp",
    "packages",
    "package cache",
    "programs",
    "system",
    "data",
    "cache",
    "logs",
    "apps",
    "app",
    "setup",
    "update",
    "updates",
];

/// Đếm tối đa bấy nhiêu file mỗi thư mục (đủ để hiện cho người dùng, khỏi treo lâu).
const MAX_FILES_COUNTED: u64 = 200_000;

pub struct LeftoverScanner;

impl LeftoverScanner {
    /// Tìm thư mục còn sót sau khi gỡ: thư mục cài đặt ghi trong Registry và thư mục trùng đúng tên
    /// chương trình trong các nơi thường gặp. Chỉ trong `roots`; bỏ qua thư mục chương trình khác
    /// đang dùng và liên kết (junction/symlink).
    pub fn scan(
        program: &InstalledProgram,
        installed_now: &[InstalledProgram],
        roots: &[String],
        cancel: &CancelToken,
    ) -> Result<Vec<LeftoverFolder>, Error> {
        if installed_now.iter().any(|p| p.same_entry(program)) {
            return Err(Error::other(
                "Chương trình vẫn còn trong danh sách đã cài. Hãy gỡ xong rồi mới quét tàn dư.",
            ));
        }

        let mut candidates: Vec<String> = Vec::new();
        if !program.install_location.is_empty() {
            candidates.push(program.install_location.trim_end_matches('\\').to_string());
        }
        let name = sanitize(&program.name);
        if utf16_len(&name) >= 4 && !GENERIC.contains(&name.to_lowercase().as_str()) {
            for r in roots {
                candidates.push(Path::new(r).join(&name).to_string_lossy().into_owned());
            }
        }

        let mut seen: Vec<String> = Vec::new();
        let mut result = Vec::new();
        for c in candidates {
            cancel.check()?;
            let key = norm_path(&c);
            if seen.contains(&key) {
                continue;
            }
            seen.push(key.clone());
            if !LeftoverRoots::inside_any(roots, &c) {
                continue;
            }
            // Thư mục này đang được chương trình khác dùng chung (cùng thư mục hoặc nằm trong đó).
            let shared = installed_now.iter().any(|p| {
                let loc = norm_path(&p.install_location);
                !loc.is_empty() && (loc == key || loc.starts_with(&format!("{key}\\")))
            });
            if shared {
                continue;
            }
            match fs_util::link_meta(Path::new(&c)) {
                Ok(m) if m.is_dir() && !fs_util::is_link(&m) => {}
                _ => continue,
            }
            result.push(measure(&c, cancel)?);
        }
        Ok(result)
    }
}

/// Giữ chữ, số và ` -_.()`; bỏ dấu chấm ở cuối (giống bản C#).
fn sanitize(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || " -_.()".contains(*c))
        .collect();
    kept.trim().trim_end_matches('.').to_string()
}

fn measure(path: &str, cancel: &CancelToken) -> Result<LeftoverFolder, Error> {
    let (mut bytes, mut files) = (0u64, 0u64);
    fs_util::walk_files(Path::new(path), true, cancel, &|_, _| true, &mut |_, m| {
        bytes += m.len();
        files += 1;
        files < MAX_FILES_COUNTED
    })?;
    Ok(LeftoverFolder {
        path: path.to_string(),
        bytes,
        files,
    })
}

#[derive(Default)]
struct MoveState {
    moved_from: Vec<PathBuf>,
    moved_to: Vec<PathBuf>,
    failed: Vec<String>,
}

/// Chuyển thư mục tàn dư vào nơi cách ly (cùng ổ, chỉ đổi chỗ, KHÔNG xóa, KHÔNG đụng Registry).
/// Muốn lấy lại thì chuyển về theo `vi-tri-cu.csv`.
pub struct LeftoverMoveFix {
    program_name: String,
    title: String,
    folders: Vec<LeftoverFolder>,
    dest: PathBuf,
    state: Mutex<MoveState>,
}

impl LeftoverMoveFix {
    /// Bản thật: chỉ cho chuyển trong các thư mục gốc mặc định, cách ly vào ProgramData.
    pub fn for_this_pc(program_name: &str, folders: Vec<LeftoverFolder>) -> Result<Self, String> {
        Self::new(
            program_name,
            folders,
            &LeftoverRoots::default_roots(),
            &LeftoverRoots::default_quarantine(),
            local_time::now(),
        )
    }

    pub fn new(
        program_name: &str,
        folders: Vec<LeftoverFolder>,
        allowed_roots: &[String],
        quarantine_root: &Path,
        now: LocalTime,
    ) -> Result<Self, String> {
        if folders.is_empty() {
            return Err("Không có thư mục tàn dư nào.".into());
        }
        if let Some(f) = folders
            .iter()
            .find(|f| !LeftoverRoots::inside_any(allowed_roots, &f.path))
        {
            return Err(format!(
                "Có thư mục nằm ngoài các nơi được phép dọn: {}",
                f.path
            ));
        }
        let stamp = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            now.year, now.month, now.day, now.hour, now.minute, now.second
        );
        // Hai lần chuyển trong cùng một giây: dùng thư mục khác để không ghi đè vi-tri-cu.csv.
        let mut dest = quarantine_root.join(&stamp);
        let mut n = 2;
        while fs_util::link_meta(&dest).is_ok() {
            dest = quarantine_root.join(format!("{stamp}-{n}"));
            n += 1;
        }
        Ok(Self {
            title: format!("Chuyển tàn dư của {program_name}"),
            program_name: program_name.to_string(),
            folders,
            dest,
            state: Mutex::new(MoveState::default()),
        })
    }

    pub fn program_name(&self) -> &str {
        &self.program_name
    }

    pub fn quarantine_folder(&self) -> &Path {
        &self.dest
    }
}

/// Phần gốc của đường dẫn (ổ đĩa trên Windows) để biết hai nơi có cùng ổ không.
fn root_of(p: &Path) -> Option<String> {
    match p.components().next()? {
        c @ (Component::Prefix(_) | Component::RootDir) => {
            Some(c.as_os_str().to_string_lossy().to_lowercase())
        }
        _ => None,
    }
}

impl Fix for LeftoverMoveFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let dest = self.dest.display();
        let mut list: Vec<String> = self
            .folders
            .iter()
            .map(|f| {
                format!(
                    "Chuyển {} ({} file, {}) sang {dest}",
                    f.path,
                    f.files,
                    size_text(f.bytes)
                )
            })
            .collect();
        list.push("Chỉ đổi chỗ trên cùng ổ đĩa, KHÔNG xóa file nào, KHÔNG đụng Registry; ghi vi-tri-cu.csv để chuyển về nếu cần".into());
        list.push("Thư mục đang bị chương trình khác khóa sẽ báo lỗi và được bỏ qua".into());
        list
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        if let Err(e) = std::fs::create_dir_all(&self.dest) {
            return Ok(FixResult::failed(format!(
                "Không tạo được thư mục chứa {}: {e}",
                self.dest.display()
            )));
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut rows: Vec<(String, String)> = Vec::new();
        let dest_root = root_of(&self.dest);
        let mut n = 0;
        let mut result: Result<(), Error> = Ok(());
        for f in &self.folders {
            if let Err(e) = cancel.check() {
                result = Err(e);
                break;
            }
            let src_text = f.path.trim_end_matches(['\\', '/']);
            let src = PathBuf::from(src_text);
            match fs_util::link_meta(&src) {
                Err(_) => continue, // đã mất: coi như đã sạch
                Ok(m) if fs_util::is_link(&m) => {
                    st.failed.push(format!("{src_text} (là liên kết)"));
                    continue;
                }
                Ok(m) if !m.is_dir() => continue,
                Ok(_) => {}
            }
            if root_of(&src) != dest_root {
                st.failed
                    .push(format!("{src_text} (khác ổ đĩa với nơi chứa)"));
                continue;
            }
            n += 1;
            let file_name = src
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let dst = self.dest.join(format!("{n:02}_{file_name}"));
            match std::fs::rename(&src, &dst) {
                Ok(()) => {
                    rows.push((src_text.to_string(), dst.to_string_lossy().into_owned()));
                    st.moved_from.push(src);
                    st.moved_to.push(dst);
                    progress(&format!(
                        "Đã chuyển {}/{} thư mục...",
                        st.moved_to.len(),
                        self.folders.len()
                    ));
                }
                Err(e) => st.failed.push(format!("{src_text} ({e})")),
            }
        }

        // Ghi vị trí cũ kể cả khi bị dừng giữa chừng, để còn chuyển về được.
        let csv = self.dest.join("vi-tri-cu.csv");
        let csv_note = match fs_util::write_moves_csv(&csv, &rows) {
            Ok(()) => String::new(),
            Err(e) => {
                logger::warn(&format!("Không ghi được {}: {e}", csv.display()));
                format!(" (chưa ghi được vi-tri-cu.csv: {e})")
            }
        };
        result?;

        if st.moved_to.is_empty() && !st.failed.is_empty() {
            return Ok(FixResult::failed(format!(
                "Không chuyển được thư mục nào: {}",
                st.failed.join("; ")
            )));
        }
        let mut msg = format!(
            "Đã chuyển {} thư mục sang {}",
            st.moved_to.len(),
            self.dest.display()
        );
        if !st.failed.is_empty() {
            msg.push_str(&format!(
                "; chưa chuyển được {}: {}",
                st.failed.len(),
                st.failed.join("; ")
            ));
        }
        msg.push_str(&csv_note);
        msg.push('.');
        Ok(FixResult::succeeded(msg))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let gone = |p: &Path| fs_util::link_meta(p).is_err();
        Ok(st.failed.is_empty()
            && st.moved_to.iter().all(|p| p.is_dir())
            && st.moved_from.iter().all(|p| gone(p))
            && self
                .folders
                .iter()
                .all(|f| gone(Path::new(f.path.trim_end_matches(['\\', '/'])))))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};

    fn p(name: &str, location: &str, key: &str) -> InstalledProgram {
        InstalledProgram {
            hive: "HKLM".into(),
            key: key.into(),
            name: name.into(),
            version: "1".into(),
            publisher: "Pub".into(),
            uninstall_string: "x".into(),
            install_location: location.into(),
            ..Default::default()
        }
    }

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    fn run(fix: &dyn Fix, options: FixOptions) -> crate::framework::FixResult {
        FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            fix,
            options,
            &mut |_| {},
            &CancelToken::new(),
        )
    }

    fn real() -> FixOptions {
        FixOptions {
            dry_run: false,
            safe_mode: false,
            create_restore_point: false,
        }
    }

    fn noon() -> LocalTime {
        LocalTime {
            year: 2026,
            month: 11,
            day: 21,
            hour: 10,
            minute: 0,
            second: 0,
        }
    }

    #[test]
    fn inside_any_cases() {
        let roots = vec![r"C:\Program Files".to_string(), "/tmp/goc/".to_string()];
        assert!(LeftoverRoots::inside_any(&roots, r"C:\Program Files\Cool"));
        assert!(LeftoverRoots::inside_any(&roots, r"c:\program files\Cool\"));
        assert!(LeftoverRoots::inside_any(&roots, "/tmp/goc/x"));
        assert!(!LeftoverRoots::inside_any(&roots, r"C:\Program Files"));
        assert!(!LeftoverRoots::inside_any(
            &roots,
            r"C:\Program Files (x86)\X"
        ));
        assert!(!LeftoverRoots::inside_any(
            &roots,
            r"C:\Program Files\Cool\..\..\Windows"
        ));
        assert!(!LeftoverRoots::inside_any(&[String::new()], r"\x"));
    }

    #[test]
    fn default_roots_and_quarantine() {
        let q = LeftoverRoots::default_quarantine();
        assert!(q.ends_with("leftovers"));
        assert!(q.starts_with(paths::data_dir()));
        let roots = LeftoverRoots::default_roots();
        assert!(!roots.is_empty());
        #[cfg(windows)]
        assert!(roots.len() >= 4, "{roots:?}");
    }

    #[test]
    fn scan_refuses_when_still_installed() {
        let t = TestDir::new("lo-still");
        let prog = p("Cool App", "", "k");
        let r = LeftoverScanner::scan(
            &prog,
            std::slice::from_ref(&prog),
            &[s(&t.path)],
            &CancelToken::new(),
        );
        assert!(r.is_err());
    }

    #[test]
    fn scan_finds_install_location_and_same_name_folders_only_inside_roots() {
        let t = TestDir::new("lo-find");
        let outside = TestDir::new("lo-outside");
        t.file("Cool App/a.dat", 3, 1);
        t.file("Cool App/sub/b.dat", 4, 1);
        t.file("Cool Location/c.dat", 1, 1);
        t.file("Khac/d.dat", 1, 1);
        outside.file("Cool App/e.dat", 1, 1);
        let roots = [s(&t.path)];
        let prog = p("Cool App", &s(&t.join("Cool Location")), "k");

        let found = LeftoverScanner::scan(&prog, &[], &roots, &CancelToken::new()).unwrap();

        let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, [s(&t.join("Cool Location")), s(&t.join("Cool App"))]);
        assert_eq!(found[1].files, 2);
        assert_eq!(found[1].bytes, 7);
        // Thư mục cài đặt ngoài các thư mục gốc được phép thì bị bỏ qua
        let p2 = p("Zed Zed", &s(&outside.join("Cool App")), "k");
        assert!(
            LeftoverScanner::scan(&p2, &[], &roots, &CancelToken::new())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn scan_skips_generic_names_and_folders_used_by_other_programs() {
        let t = TestDir::new("lo-generic");
        t.file("Microsoft/x.dat", 1, 1);
        t.file("Shared Dir/y.dat", 1, 1);
        t.file("Shared Dir/Other/z.dat", 1, 1);
        let roots = [s(&t.path)];
        let c = CancelToken::new();
        assert!(
            LeftoverScanner::scan(&p("Microsoft", "", "k"), &[], &roots, &c)
                .unwrap()
                .is_empty()
        );
        let shared = s(&t.join("Shared Dir"));
        let other = p("Other", &shared, "o");
        let prog = p("Cool", &shared, "k");
        assert!(
            LeftoverScanner::scan(&prog, &[other], &roots, &c)
                .unwrap()
                .is_empty()
        );
        // Chương trình khác cài BÊN TRONG thư mục đó cũng được tính là dùng chung.
        let inner = p("Other", &s(&t.join("Shared Dir/Other")), "o");
        assert!(
            LeftoverScanner::scan(&prog, &[inner], &roots, &c)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn sanitize_keeps_safe_characters_only() {
        assert_eq!(sanitize("Cool: App/2.0..."), "Cool App2.0");
        assert_eq!(sanitize(".."), "");
        assert_eq!(sanitize("Trò chơi (x86)"), "Trò chơi (x86)");
    }

    #[test]
    fn move_moves_folder_writes_csv_keeps_data() {
        let t = TestDir::new("lo-move");
        let q = TestDir::new("lo-q");
        let f = t.file("Cool App/a.dat", 2048, 4);
        let found = vec![LeftoverFolder {
            path: s(&t.join("Cool App")),
            bytes: 2048,
            files: 1,
        }];
        let fix = LeftoverMoveFix::new("Cool App", found, &[s(&t.path)], &q.path, noon()).unwrap();
        assert!(fix.quarantine_folder().ends_with("20261121-100000"));

        let res = run(&fix, real());

        assert_eq!(res.outcome, FixOutcome::Succeeded, "{}", res.message);
        assert!(!f.exists());
        let moved = fix.quarantine_folder().join("01_Cool App").join("a.dat");
        assert_eq!(std::fs::read(&moved).unwrap(), vec![4u8; 2048]); // dữ liệu còn nguyên, chỉ đổi chỗ
        let csv = std::fs::read_to_string(fix.quarantine_folder().join("vi-tri-cu.csv")).unwrap();
        assert!(csv.contains("Cool App"));
        assert!(csv.starts_with('\u{FEFF}'));
    }

    #[test]
    fn move_dry_run_safe_mode_nothing_and_ctor_guards() {
        let t = TestDir::new("lo-dry");
        let q = TestDir::new("lo-dry-q");
        let f = t.file("Cool App/a.dat", 1, 1);
        let roots = [s(&t.path)];
        let folder = |path: String| LeftoverFolder {
            path,
            bytes: 1,
            files: 1,
        };
        let fix = LeftoverMoveFix::new(
            "Cool App",
            vec![folder(s(&t.join("Cool App")))],
            &roots,
            &q.path,
            noon(),
        )
        .unwrap();
        assert_eq!(
            run(&fix, FixOptions::default()).outcome,
            FixOutcome::Simulated
        );
        let safe = FixOptions {
            safe_mode: true,
            ..real()
        };
        assert_eq!(run(&fix, safe).outcome, FixOutcome::Blocked);
        assert!(f.exists());
        assert!(!fix.quarantine_folder().exists());

        assert!(LeftoverMoveFix::new("x", vec![], &roots, &q.path, noon()).is_err());
        // chính thư mục gốc
        assert!(
            LeftoverMoveFix::new("x", vec![folder(s(&t.path))], &roots, &q.path, noon()).is_err()
        );
        assert!(
            LeftoverMoveFix::new(
                "x",
                vec![folder(r"C:\Windows\System32".into())],
                &roots,
                &q.path,
                noon()
            )
            .is_err()
        );
        assert!(
            fix.actions()
                .iter()
                .any(|a| a.contains("KHÔNG xóa") && a.contains("Registry"))
        );
        assert!(fix.is_undoable());
        assert!(!fix.requires_restore_point());
    }

    #[test]
    fn move_uses_new_folder_when_same_second_and_skips_missing() {
        let t = TestDir::new("lo-twice");
        let q = TestDir::new("lo-twice-q");
        std::fs::create_dir_all(q.path.join("20261121-100000")).unwrap();
        t.file("Gone/x.dat", 1, 1);
        let found = vec![
            LeftoverFolder {
                path: s(&t.join("Missing")),
                bytes: 0,
                files: 0,
            },
            LeftoverFolder {
                path: s(&t.join("Gone")),
                bytes: 1,
                files: 1,
            },
        ];
        let fix = LeftoverMoveFix::new("Gone", found, &[s(&t.path)], &q.path, noon()).unwrap();
        assert!(fix.quarantine_folder().ends_with("20261121-100000-2"));
        let res = run(&fix, real());
        assert_eq!(res.outcome, FixOutcome::Succeeded, "{}", res.message);
        assert!(
            fix.quarantine_folder()
                .join("01_Gone")
                .join("x.dat")
                .exists()
        );
    }

    #[cfg(unix)]
    #[test]
    fn move_refuses_symlinked_folder() {
        let t = TestDir::new("lo-link");
        let q = TestDir::new("lo-link-q");
        let target = TestDir::new("lo-link-target");
        target.file("secret.dat", 1, 1);
        std::os::unix::fs::symlink(&target.path, t.join("Cool App")).unwrap();
        let found = vec![LeftoverFolder {
            path: s(&t.join("Cool App")),
            bytes: 1,
            files: 1,
        }];
        let fix = LeftoverMoveFix::new("Cool App", found, &[s(&t.path)], &q.path, noon()).unwrap();
        assert_eq!(run(&fix, real()).outcome, FixOutcome::Failed);
        assert!(target.join("secret.dat").exists());
    }

    #[cfg(windows)]
    #[test]
    fn move_refuses_junction_and_scan_skips_it() {
        let t = TestDir::new("lo-junction");
        let q = TestDir::new("lo-junction-q");
        let target = TestDir::new("lo-junction-target");
        target.file("secret.dat", 1, 1);
        crate::cleanup::fs_util::test_support::make_junction(&t.join("Cool App"), &target.path);
        let roots = [s(&t.path)];
        let found =
            LeftoverScanner::scan(&p("Cool App", "", "k"), &[], &roots, &CancelToken::new())
                .unwrap();
        assert!(found.is_empty());
        let fix = LeftoverMoveFix::new(
            "Cool App",
            vec![LeftoverFolder {
                path: s(&t.join("Cool App")),
                bytes: 1,
                files: 1,
            }],
            &roots,
            &q.path,
            noon(),
        )
        .unwrap();
        assert_eq!(run(&fix, real()).outcome, FixOutcome::Failed);
        assert!(target.join("secret.dat").exists());
    }
}
