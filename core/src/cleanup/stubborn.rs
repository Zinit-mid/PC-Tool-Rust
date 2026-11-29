//! File/thư mục "cứng đầu": cấp lại quyền, chuyển vào thùng PCTool (không xóa thẳng), dọn thùng PCTool.
//! Viết lại từ PCTool.Core/Stubborn/Stubborn.cs (+ `SafePath` trong PCTool.Core/Tools/ExtraTools.cs).
//!
//! Khác bản C#: KHÔNG ghép đường dẫn vào đoạn PowerShell nữa. Gọi thẳng `takeown.exe` / `icacls.exe` /
//! `robocopy.exe` trong System32 với danh sách tham số riêng từng cái; chuyển và xóa file làm bằng Rust.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::{folder_guard, fs_util};
use crate::framework::{CancelToken, Error, Fix, FixResult, local_time, paths};
use crate::system::process::windows_path;
use crate::system::{ProcessOutput, ProcessRunner, SystemProcessRunner};

pub const GRANT_CODE: &str = "CAP QUYEN";
pub const EMPTY_TRASH_CODE: &str = "XOA THUNG";

/// SID nhóm Administrators: dùng SID để không phụ thuộc ngôn ngữ Windows.
const ADMINS_SID: &str = "*S-1-5-32-544";
/// Thư mục lớn có thể mất lâu.
const TIMEOUT: Duration = Duration::from_secs(1800);
/// Windows: "ổ đĩa khác, không đổi tên/chuyển thẳng được".
const ERROR_NOT_SAME_DEVICE: i32 = 17;

/// Mã xác nhận để chuyển vào thùng: `CHUYEN <tên>`.
pub fn move_code(path: &str) -> String {
    format!("CHUYEN {}", leaf(path))
}

/// Tên cuối của đường dẫn.
pub fn leaf(path: &str) -> &str {
    let p = path.trim_end_matches('\\');
    p.rsplit('\\').next().unwrap_or(p)
}

/// Kiểm tra hình thức đường dẫn (giống C# `SafePath`): `X:\...`, tối đa 240 ký tự, không có ký tự
/// đặc biệt của lệnh, không có đoạn `.` / `..`.
pub fn safe_path_check(path: &str) -> Result<(), String> {
    let b = path.as_bytes();
    let shape = !path.trim().is_empty()
        && path.chars().count() <= 240
        && b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && b[2] == b'\\';
    if !shape {
        return Err("Hãy chọn thư mục đầy đủ trên ổ cục bộ, ví dụ D:\\Thu muc.".into());
    }
    const BAD: &[char] = &[
        '\'', '"', '`', '$', ';', '&', '|', '<', '>', '%', '{', '}', '[', ']', '\r', '\n', '\t',
    ];
    if path.contains(BAD) || path.split('\\').any(|s| s == "." || s == "..") {
        return Err("Đường dẫn có ký tự không cho phép. Hãy chọn thư mục khác.".into());
    }
    Ok(())
}

/// Kiểm tra file/thư mục cứng đầu trước khi đụng tới. Dùng lại luật của bộ chặn thư mục
/// (không Windows/Program Files/ProgramData/AppData/gốc ổ/gốc hồ sơ/liên kết).
/// `Ok` trả đường dẫn đã bỏ `\` ở cuối.
pub fn guard(path: &str) -> Result<String, String> {
    safe_path_check(path)?;
    let p = path.trim_end_matches('\\').to_string();
    let meta = match fs_util::link_meta(Path::new(&p)) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err("Không thấy file/thư mục này.".into());
        }
        Err(_) => return Err("Không đọc được thuộc tính (có thể bị khóa quyền).".into()),
    };
    if fs_util::is_link(&meta) {
        return Err("Đây là liên kết (shortcut thư mục), Tool PC không đụng tới.".into());
    }
    let dir = if meta.is_dir() {
        p.clone()
    } else {
        p.rsplit_once('\\')
            .map(|(d, _)| d.to_string())
            .unwrap_or_default()
    };
    folder_guard::check(&dir)?;
    Ok(p)
}

/// Nơi lưu quyền cũ và thùng PCTool. Mặc định trong `%ProgramData%\PCTool`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StubbornDirs {
    pub acl: PathBuf,
    pub trash: PathBuf,
}

impl Default for StubbornDirs {
    fn default() -> Self {
        Self {
            acl: paths::data_dir().join("acl"),
            trash: paths::data_dir().join("trash"),
        }
    }
}

/// Thư mục do PCTool tự tạo không được là liên kết (người khác có thể cài sẵn một junction
/// trỏ vào chỗ quan trọng). Chưa có thì tạo.
fn ensure_own_dir(dir: &Path) -> Result<(), String> {
    for d in [dir.parent(), Some(dir)].into_iter().flatten() {
        if let Ok(m) = fs_util::link_meta(d)
            && fs_util::is_link(&m)
        {
            return Err(format!(
                "{} là liên kết (junction/symlink), Tool PC dừng lại để an toàn.",
                d.display()
            ));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Không tạo được {}: {e}", dir.display()))
}

/// Thư mục/file mới chưa tồn tại: `<base>`, rồi `<base>-2`, `<base>-3`...
fn fresh(parent: &Path, base: &str, ext: &str) -> PathBuf {
    let mut p = parent.join(format!("{base}{ext}"));
    let mut n = 2;
    while fs_util::link_meta(&p).is_ok() {
        p = parent.join(format!("{base}-{n}{ext}"));
        n += 1;
    }
    p
}

fn stamp_seconds() -> String {
    let t = local_time::now();
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

fn tool(name: &str) -> String {
    windows_path(&format!(r"System32\{name}"))
        .to_string_lossy()
        .into_owned()
}

fn failed_text(out: &ProcessOutput, fallback: &str) -> String {
    let e = out.error.trim();
    let o = out.output.trim();
    if !e.is_empty() {
        format!("{fallback} {e}")
    } else if !o.is_empty() {
        format!("{fallback} {o}")
    } else {
        fallback.to_string()
    }
}

/// Lấy quyền sở hữu cho nhóm Administrators rồi cấp toàn quyền (cả thư mục con).
fn take_and_grant(
    run: &dyn ProcessRunner,
    path: &str,
    is_dir: bool,
    cancel: &CancelToken,
) -> Result<Result<(), String>, Error> {
    let takeown_args: Vec<&str> = if is_dir {
        // Lưu ý: chữ "Y" (đồng ý) có thể khác trên Windows ngôn ngữ khác (bản C# cũng vậy).
        vec!["/F", path, "/A", "/R", "/D", "Y"]
    } else {
        vec!["/F", path, "/A"]
    };
    let out = run.run(&tool("takeown.exe"), &takeown_args, TIMEOUT, cancel)?;
    if out.exit_code != 0 {
        return Ok(Err(failed_text(&out, "takeown báo lỗi.")));
    }
    let grant = if is_dir {
        format!("{ADMINS_SID}:(OI)(CI)F")
    } else {
        format!("{ADMINS_SID}:F")
    };
    let out = run.run(
        &tool("icacls.exe"),
        &[path, "/grant", &grant, "/T", "/C"],
        TIMEOUT,
        cancel,
    )?;
    if out.exit_code != 0 {
        return Ok(Err(failed_text(
            &out,
            "icacls báo lỗi (một số file có thể đang bị khóa).",
        )));
    }
    Ok(Ok(()))
}

/// Kiểm tra lại "nhóm Administrators đã có toàn quyền chưa". Bản thật mở thử file/thư mục với
/// toàn quyền (chương trình luôn chạy quyền Administrator).
pub trait AccessProbe: Send + Sync {
    fn has_full_access(&self, path: &Path) -> bool;
}

impl<F> AccessProbe for F
where
    F: Fn(&Path) -> bool + Send + Sync,
{
    fn has_full_access(&self, path: &Path) -> bool {
        self(path)
    }
}

/// Mở thử với FILE_ALL_ACCESS (không đi theo liên kết).
#[derive(Debug, Default, Clone, Copy)]
pub struct OpenProbe;

impl AccessProbe for OpenProbe {
    #[cfg(windows)]
    fn has_full_access(&self, path: &Path) -> bool {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000; // cần để mở được thư mục
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        std::fs::OpenOptions::new()
            .access_mode(FILE_ALL_ACCESS)
            .share_mode(0x7) // đọc | ghi | xóa: không chặn chương trình khác
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .is_ok()
    }

    #[cfg(not(windows))]
    fn has_full_access(&self, path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|m| !m.permissions().readonly())
    }
}

/// Cấp lại toàn quyền cho nhóm Administrators trên một thư mục/file (takeown + icacls), SAU KHI lưu
/// bản sao quyền cũ vào `%ProgramData%\PCTool\acl` để khôi phục được (`icacls /restore`).
/// Không xóa, không di chuyển gì.
pub struct GrantFullAccessFix {
    path: String,
    title: String,
    run: Arc<dyn ProcessRunner>,
    probe: Arc<dyn AccessProbe>,
    dirs: StubbornDirs,
    ok: AtomicBool,
}

impl GrantFullAccessFix {
    pub fn new(path: &str, confirm: &str) -> Result<Self, String> {
        Self::with(
            path,
            confirm,
            Arc::new(SystemProcessRunner),
            Arc::new(OpenProbe),
            StubbornDirs::default(),
        )
    }

    pub fn with(
        path: &str,
        confirm: &str,
        run: Arc<dyn ProcessRunner>,
        probe: Arc<dyn AccessProbe>,
        dirs: StubbornDirs,
    ) -> Result<Self, String> {
        let path = guard(path)?;
        if confirm != GRANT_CODE {
            return Err(format!("Chưa gõ đúng mã xác nhận ({GRANT_CODE})."));
        }
        Ok(Self {
            title: format!("Cấp lại toàn quyền: {}", leaf(&path)),
            path,
            run,
            probe,
            dirs,
            ok: AtomicBool::new(false),
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

impl Fix for GrantFullAccessFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Lưu bản sao quyền hiện tại của {} vào %ProgramData%\\PCTool\\acl (để khôi phục được)",
                self.path
            ),
            "Đổi chủ sở hữu sang nhóm Administrators và cấp toàn quyền cho Administrators, cho cả thư mục con và file bên trong".into(),
            "KHÔNG xóa, KHÔNG di chuyển file nào. Chỉ làm với thư mục bạn chọn, không đụng thư mục hệ thống".into(),
            "Cấp quyền rộng cho một thư mục là thay đổi bảo mật: chỉ làm với dữ liệu của bạn (ví dụ thư mục cũ từ ổ Windows cũ)".into(),
        ]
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
        progress("Đang lưu quyền cũ rồi cấp quyền (thư mục lớn có thể mất lâu)...");
        let p = Path::new(&self.path);
        let is_dir = fs_util::link_meta(p).is_ok_and(|m| m.is_dir());
        let (Some(parent), Some(name)) = (p.parent(), p.file_name()) else {
            return Ok(FixResult::failed("Đường dẫn không hợp lệ."));
        };

        // 1. Lưu quyền cũ TRƯỚC. icacls /save phải đứng ở thư mục cha để ghi tên tương đối,
        //    nhờ vậy khôi phục bằng `icacls <thư mục cha> /restore <file>`.
        if let Err(e) = ensure_own_dir(&self.dirs.acl) {
            return Ok(FixResult::failed(format!("{e} Chưa đổi gì.")));
        }
        let acl_file = fresh(&self.dirs.acl, &stamp_seconds(), ".acl");
        let acl_text = acl_file.to_string_lossy().into_owned();
        let name = name.to_string_lossy().into_owned();
        self.run.run_in(
            &tool("icacls.exe"),
            &[&name, "/save", &acl_text, "/T", "/C"],
            parent,
            TIMEOUT,
            cancel,
        )?;
        if !acl_file.is_file() {
            return Ok(FixResult::failed(
                "Không lưu được bản sao quyền cũ nên dừng lại, chưa đổi gì.",
            ));
        }

        // 2. Lấy quyền + cấp quyền.
        if let Err(e) = take_and_grant(self.run.as_ref(), &self.path, is_dir, cancel)? {
            return Ok(FixResult::failed(e));
        }
        self.ok.store(true, Ordering::SeqCst);
        Ok(FixResult::succeeded(format!(
            "Đã cấp toàn quyền cho Administrators. Quyền cũ lưu ở {acl_text} (khôi phục: mở Command Prompt quyền Admin, chạy icacls \"{}\" /restore \"{acl_text}\").",
            parent.display()
        )))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(self.ok.load(Ordering::SeqCst) && self.probe.has_full_access(Path::new(&self.path)))
    }
}

/// Những điểm chưa đạt sau khi chuyển vào thùng.
pub fn problems(original_gone: bool, in_trash: bool) -> Vec<String> {
    let mut list = Vec::new();
    if !original_gone {
        list.push("Bản gốc vẫn còn.".to_string());
    }
    if !in_trash {
        list.push("Không thấy bản đã chuyển trong thùng.".to_string());
    }
    list
}

/// "Xóa" file/thư mục cứng đầu theo cách AN TOÀN: lấy quyền rồi CHUYỂN vào thùng riêng của PCTool
/// (`%ProgramData%\PCTool\trash\<ngày giờ>`) kèm ghi vị trí cũ. Không xóa thật; muốn xóa hẳn dùng
/// [`EmptyTrashFix`]. File đang bị chương trình khác giữ thì báo lỗi (PCTool không tắt chương trình nào).
pub struct StubbornMoveToTrashFix {
    path: String,
    title: String,
    run: Arc<dyn ProcessRunner>,
    dirs: StubbornDirs,
    ok: AtomicBool,
}

impl StubbornMoveToTrashFix {
    pub fn new(path: &str, confirm: &str) -> Result<Self, String> {
        Self::with(
            path,
            confirm,
            Arc::new(SystemProcessRunner),
            StubbornDirs::default(),
        )
    }

    pub fn with(
        path: &str,
        confirm: &str,
        run: Arc<dyn ProcessRunner>,
        dirs: StubbornDirs,
    ) -> Result<Self, String> {
        let path = guard(path)?;
        let code = move_code(&path);
        if confirm != code {
            return Err(format!("Chưa gõ đúng mã xác nhận ({code})."));
        }
        Ok(Self {
            title: format!("Chuyển vào thùng Tool PC: {}", leaf(&path)),
            path,
            run,
            dirs,
            ok: AtomicBool::new(false),
        })
    }

    /// Chuyển sang ổ khác: robocopy chép rồi bỏ bản gốc (tham số riêng từng cái).
    fn move_across_drives(
        &self,
        src: &Path,
        dest: &Path,
        is_dir: bool,
        cancel: &CancelToken,
    ) -> Result<Result<(), String>, Error> {
        const QUIET: [&str; 8] = [
            "/COPY:DAT",
            "/R:0",
            "/W:0",
            "/NP",
            "/NFL",
            "/NDL",
            "/NJH",
            "/NJS",
        ];
        let src_s = src.to_string_lossy().into_owned();
        let dest_s = dest.to_string_lossy().into_owned();
        let mut args: Vec<String> = if is_dir {
            // /XJ: không đi theo junction bên trong.
            vec![src_s, dest_s, "/E".into(), "/MOVE".into(), "/XJ".into()]
        } else {
            let parent = src
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let trash_dir = dest
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let name = src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            vec![parent, trash_dir, name, "/MOV".into()]
        };
        args.extend(QUIET.iter().map(|s| s.to_string()));
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self
            .run
            .run(&tool("robocopy.exe"), &refs, TIMEOUT, cancel)?;
        // robocopy: mã 0-7 là thành công, từ 8 trở lên là có lỗi.
        if out.timed_out || !(0..8).contains(&out.exit_code) {
            return Ok(Err(failed_text(
                &out,
                "Chép sang thùng (khác ổ đĩa) bị lỗi.",
            )));
        }
        Ok(Ok(()))
    }
}

impl Fix for StubbornMoveToTrashFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Lấy quyền sở hữu {} rồi CHUYỂN nó vào %ProgramData%\\PCTool\\trash\\<ngày giờ> (kèm file ghi vị trí cũ)",
                self.path
            ),
            "Chưa xóa hẳn: bạn có thể chép lại từ thùng. Chỉ khi bấm \"Dọn thùng Tool PC\" mới xóa thật".into(),
            "Nếu file đang được chương trình khác dùng thì sẽ báo lỗi; hãy đóng chương trình đó (Tool PC không tự tắt)".into(),
            "Nếu thùng và file khác ổ đĩa thì phải chép sang rồi mới bỏ bản gốc, có thể lâu".into(),
        ]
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
        const NOTHING_DELETED: &str = " Chưa có gì bị xóa.";
        progress("Đang lấy quyền và chuyển vào thùng Tool PC...");
        let src = Path::new(&self.path);
        let is_dir = fs_util::link_meta(src).is_ok_and(|m| m.is_dir());
        let name = leaf(&self.path).to_string();

        if let Err(e) = ensure_own_dir(&self.dirs.trash) {
            return Ok(FixResult::failed(format!("{e}{NOTHING_DELETED}")));
        }
        let trash = fresh(&self.dirs.trash, &stamp_seconds(), "");
        if let Err(e) = std::fs::create_dir_all(&trash) {
            return Ok(FixResult::failed(format!(
                "Không tạo được thùng: {e}.{NOTHING_DELETED}"
            )));
        }
        if let Err(e) = take_and_grant(self.run.as_ref(), &self.path, is_dir, cancel)? {
            return Ok(FixResult::failed(format!("{e}{NOTHING_DELETED}")));
        }
        if let Err(e) = fs_util::write_text_bom(&trash.join("vi-tri-cu.txt"), &self.path) {
            return Ok(FixResult::failed(format!(
                "Không ghi được vi-tri-cu.txt: {e}.{NOTHING_DELETED}"
            )));
        }

        let dest = trash.join(&name);
        match std::fs::rename(src, &dest) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE) => {
                progress("Thùng nằm ở ổ khác: đang chép sang (có thể lâu)...");
                if let Err(msg) = self.move_across_drives(src, &dest, is_dir, cancel)? {
                    return Ok(FixResult::failed(msg));
                }
            }
            Err(e) => {
                return Ok(FixResult::failed(format!(
                    "Không chuyển được: {e}.{NOTHING_DELETED}"
                )));
            }
        }

        let original_gone = fs_util::link_meta(src).is_err();
        let in_trash = fs_util::link_meta(&dest).is_ok();
        let list = problems(original_gone, in_trash);
        if !list.is_empty() {
            return Ok(FixResult::failed(format!("Chưa đạt: {}", list.join(" "))));
        }
        self.ok.store(true, Ordering::SeqCst);
        Ok(FixResult::succeeded(format!(
            "Đã chuyển vào thùng Tool PC ({}). Chưa xóa hẳn; dọn thùng khi chắc chắn.",
            trash.display()
        )))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(self.ok.load(Ordering::SeqCst))
    }
}

/// Xóa THẬT nội dung thùng PCTool (`%ProgramData%\PCTool\trash`). Đường dẫn cố định, không nhận
/// đường dẫn từ ngoài. KHÔNG hoàn tác được.
pub struct EmptyTrashFix {
    trash: PathBuf,
    ok: AtomicBool,
}

impl EmptyTrashFix {
    pub fn new(confirm: &str) -> Result<Self, String> {
        Self::with(confirm, StubbornDirs::default())
    }

    pub fn with(confirm: &str, dirs: StubbornDirs) -> Result<Self, String> {
        if confirm != EMPTY_TRASH_CODE {
            return Err(format!("Chưa gõ đúng mã xác nhận ({EMPTY_TRASH_CODE})."));
        }
        Ok(Self {
            trash: dirs.trash,
            ok: AtomicBool::new(false),
        })
    }
}

/// Xóa một mục trong thùng. Liên kết chỉ gỡ chính liên kết, không đụng nơi nó trỏ tới.
fn remove_entry(path: &Path) -> std::io::Result<()> {
    let meta = fs_util::link_meta(path)?;
    if fs_util::is_link(&meta) {
        return if meta.is_dir() {
            std::fs::remove_dir(path)
        } else {
            std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))
        };
    }
    if meta.is_dir() {
        if std::fs::remove_dir_all(path).is_ok() {
            return Ok(());
        }
        // Lần 2: bỏ thuộc tính chỉ-đọc của mọi file rồi thử lại.
        let _ = fs_util::walk_files(
            path,
            true,
            &CancelToken::new(),
            &|_, _| true,
            &mut |p, _| {
                fs_util::clear_readonly(p);
                true
            },
        );
        std::fs::remove_dir_all(path)
    } else {
        fs_util::clear_readonly(path);
        std::fs::remove_file(path)
    }
}

impl Fix for EmptyTrashFix {
    fn title(&self) -> &str {
        "Dọn thùng Tool PC (xóa thật)"
    }

    fn actions(&self) -> Vec<String> {
        vec![
            "XÓA HẲN mọi thứ trong %ProgramData%\\PCTool\\trash (những gì bạn đã chuyển vào bằng Tool PC)".into(),
            "KHÔNG THỂ hoàn tác. Hãy mở thư mục đó xem lại trước".into(),
            "Không đụng gì ngoài thư mục thùng".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        _progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        let meta = match fs_util::link_meta(&self.trash) {
            Ok(m) => m,
            Err(_) => {
                self.ok.store(true, Ordering::SeqCst);
                return Ok(FixResult::succeeded(
                    "Thùng đang trống, không có gì để dọn.",
                ));
            }
        };
        let parent_is_link = self
            .trash
            .parent()
            .and_then(|p| fs_util::link_meta(p).ok())
            .is_some_and(|m| fs_util::is_link(&m));
        if fs_util::is_link(&meta) || parent_is_link || !meta.is_dir() {
            return Ok(FixResult::failed(
                "Thùng Tool PC không phải thư mục thường (có thể là liên kết), dừng lại để an toàn.",
            ));
        }
        let entries: Vec<PathBuf> = std::fs::read_dir(&self.trash)
            .map_err(|e| Error::other(format!("Không đọc được thùng: {e}")))?
            .flatten()
            .map(|e| e.path())
            .collect();
        for p in entries {
            cancel.check()?;
            let _ = remove_entry(&p);
        }
        let left = std::fs::read_dir(&self.trash)
            .map(|r| r.flatten().count())
            .unwrap_or(0);
        if left == 0 {
            self.ok.store(true, Ordering::SeqCst);
            Ok(FixResult::succeeded("Đã dọn sạch thùng Tool PC."))
        } else {
            Ok(FixResult::failed(format!(
                "Còn {left} mục chưa xóa được (có thể đang bị chương trình khác giữ)."
            )))
        }
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(self.ok.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    // Nhiều test chỉ chạy trên Windows; ngoài Windows một số hàm phụ không dùng tới.
    #![cfg_attr(not(windows), allow(dead_code, unused_imports))]

    use std::sync::Mutex;

    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};

    const REAL: FixOptions = FixOptions {
        dry_run: false,
        safe_mode: false,
        create_restore_point: false,
    };

    type Call = (String, Vec<String>, Option<PathBuf>);
    type Reply = Box<dyn Fn(&str, &[&str]) -> ProcessOutput + Send + Sync>;

    /// Bộ chạy giả: ghi lại lời gọi, trả lời theo hàm định sẵn.
    struct Scripted {
        reply: Reply,
        calls: Mutex<Vec<Call>>,
    }

    impl Scripted {
        fn new(
            reply: impl Fn(&str, &[&str]) -> ProcessOutput + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                reply: Box::new(reply),
                calls: Mutex::new(Vec::new()),
            })
        }
        fn ok() -> Arc<Self> {
            Self::new(|_, _| out(0, ""))
        }
        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ProcessRunner for Scripted {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _t: Duration,
            _c: &CancelToken,
        ) -> Result<ProcessOutput, Error> {
            self.calls.lock().unwrap().push((
                program.into(),
                args.iter().map(|a| a.to_string()).collect(),
                None,
            ));
            Ok((self.reply)(program, args))
        }
        fn run_in(
            &self,
            program: &str,
            args: &[&str],
            dir: &Path,
            _t: Duration,
            _c: &CancelToken,
        ) -> Result<ProcessOutput, Error> {
            self.calls.lock().unwrap().push((
                program.into(),
                args.iter().map(|a| a.to_string()).collect(),
                Some(dir.to_path_buf()),
            ));
            Ok((self.reply)(program, args))
        }
    }

    fn out(code: i32, err: &str) -> ProcessOutput {
        ProcessOutput {
            exit_code: code,
            output: String::new(),
            error: err.into(),
            timed_out: false,
        }
    }

    /// Giả icacls /save: tạo file .acl như icacls thật.
    fn saving(code_for_takeown: i32) -> Arc<Scripted> {
        Scripted::new(move |prog, args| {
            if args.contains(&"/save") {
                std::fs::write(args[2], "acl").unwrap();
            }
            if prog.ends_with("takeown.exe") {
                return out(code_for_takeown, "takeown lỗi");
            }
            out(0, "")
        })
    }

    fn exec(fix: &dyn Fix, o: FixOptions) -> FixResult {
        FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            fix,
            o,
            &mut |_| {},
            &CancelToken::new(),
        )
    }

    fn dirs(t: &TestDir) -> StubbornDirs {
        StubbornDirs {
            acl: t.join("data/acl"),
            trash: t.join("data/trash"),
        }
    }

    #[test]
    fn safe_path_rejects_dangerous_shapes() {
        for bad in [
            "",
            "relative",
            r"\\srv\share",
            r"D:\a'; calc; '",
            r"D:\x\..\y",
            r"D:\x\.\y",
            r"D:\a$b",
            r"D:\a%TEMP%",
            "D:\\a\nb",
            "D:/a",
        ] {
            assert!(safe_path_check(bad).is_err(), "{bad:?}");
        }
        assert!(safe_path_check(&format!("D:\\{}", "a".repeat(240))).is_err());
        assert!(safe_path_check(r"D:\Thư mục cũ\a.txt").is_ok());
    }

    #[test]
    fn guard_rejects_dangerous_and_missing() {
        for bad in [
            r"C:\Windows",
            r"C:\Windows\System32\cmd.exe",
            r"C:\Program Files",
            r"C:\",
            r"D:\",
            r"C:\ProgramData",
            r"\\srv\share",
            "relative",
            r"D:\a'; calc; '",
            r"D:\x\..\y",
            "",
        ] {
            assert!(guard(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn codes_and_leaf() {
        assert_eq!(move_code(r"D:\Cu\Thu muc cu"), "CHUYEN Thu muc cu");
        assert_eq!(move_code(r"D:\Cu\Thu muc cu\"), "CHUYEN Thu muc cu");
        assert_eq!(leaf(r"D:\a\b.txt"), "b.txt");
    }

    #[test]
    fn problems_lists_what_is_wrong() {
        assert!(problems(true, true).is_empty());
        assert_eq!(problems(false, true), ["Bản gốc vẫn còn."]);
        assert_eq!(
            problems(true, false),
            ["Không thấy bản đã chuyển trong thùng."]
        );
        assert_eq!(problems(false, false).len(), 2);
    }

    #[test]
    fn empty_trash_needs_exact_code() {
        assert!(EmptyTrashFix::new("xoa thung").is_err());
        assert!(EmptyTrashFix::new("XOA THUNG").is_ok());
        assert!(
            EmptyTrashFix::new("XOA THUNG")
                .unwrap()
                .trash
                .ends_with(Path::new("PCTool").join("trash"))
        );
    }

    #[test]
    fn empty_trash_deletes_everything_inside_only() {
        let t = TestDir::new("stub-empty");
        let d = dirs(&t);
        let keep = t.file("keep.txt", 5, 0);
        t.file("data/trash/20261121-100000/cu/a.txt", 5, 0);
        let ro = t.file("data/trash/20261121-100000/cu/ro.txt", 5, 0);
        let mut perms = std::fs::metadata(&ro).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ro, perms).unwrap();
        t.file("data/trash/le.txt", 5, 0);
        let fix = EmptyTrashFix::with("XOA THUNG", d.clone()).unwrap();

        let r = exec(&fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
        assert_eq!(std::fs::read_dir(&d.trash).unwrap().count(), 0);
        assert!(d.trash.exists());
        assert!(keep.exists());
    }

    #[test]
    fn empty_trash_when_missing_is_success_and_dry_run_safe_mode_keep_files() {
        let t = TestDir::new("stub-empty2");
        let d = dirs(&t);
        let fix = EmptyTrashFix::with("XOA THUNG", d.clone()).unwrap();
        assert_eq!(exec(&fix, REAL).outcome, FixOutcome::Succeeded);

        let f = t.file("data/trash/x/a.txt", 5, 0);
        let fix = EmptyTrashFix::with("XOA THUNG", d).unwrap();
        assert_eq!(
            exec(
                &fix,
                FixOptions {
                    dry_run: true,
                    ..FixOptions::default()
                }
            )
            .outcome,
            FixOutcome::Simulated
        );
        assert_eq!(
            exec(
                &fix,
                FixOptions {
                    safe_mode: true,
                    ..REAL
                }
            )
            .outcome,
            FixOutcome::Blocked
        );
        assert!(f.exists());
    }

    #[cfg(windows)]
    mod windows_only {
        use super::*;
        use crate::cleanup::fs_util::test_support::make_junction;

        fn s(p: &Path) -> String {
            p.to_string_lossy().into_owned()
        }

        #[test]
        fn guard_allows_test_dir_and_file() {
            let t = TestDir::new("stub-guard");
            let d = t.dir("cu");
            let f = t.file("cu/a.txt", 5, 0);
            assert_eq!(guard(&s(&d)), Ok(s(&d)));
            assert!(guard(&s(&f)).is_ok());
            let e = guard(&s(&t.join("khong-co"))).unwrap_err();
            assert!(e.contains("Không thấy"));
            let other = TestDir::new("stub-guard-target");
            make_junction(&t.join("lk"), &other.path);
            assert!(guard(&s(&t.join("lk"))).unwrap_err().contains("liên kết"));
        }

        #[test]
        fn grant_needs_code_and_safe_path() {
            let t = TestDir::new("stub-grant-code");
            let d = t.dir("cu");
            let run = Scripted::ok();
            let probe: Arc<dyn AccessProbe> = Arc::new(|_: &Path| true);
            assert!(
                GrantFullAccessFix::with(&s(&d), "sai", run.clone(), probe.clone(), dirs(&t))
                    .is_err()
            );
            assert!(
                GrantFullAccessFix::with(r"C:\Windows", GRANT_CODE, run, probe, dirs(&t)).is_err()
            );
        }

        #[test]
        fn grant_saves_old_acl_first_uses_sid_and_never_deletes() {
            let t = TestDir::new("stub-grant-order");
            let d = t.dir("cu");
            let run = saving(0);
            let fix = GrantFullAccessFix::with(
                &s(&d),
                GRANT_CODE,
                run.clone(),
                Arc::new(|_: &Path| true),
                dirs(&t),
            )
            .unwrap();

            let r = exec(&fix, REAL);

            assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
            let calls = run.calls();
            assert_eq!(calls.len(), 3);
            // 1. Lưu quyền cũ TRƯỚC, đứng ở thư mục cha, ghi tên tương đối.
            assert!(calls[0].0.ends_with("icacls.exe"));
            assert_eq!(calls[0].1[0], "cu");
            assert_eq!(calls[0].1[1], "/save");
            assert_eq!(calls[0].2.as_deref(), Some(t.path.as_path()));
            // 2. Rồi mới lấy quyền.
            assert!(calls[1].0.ends_with("takeown.exe"));
            assert_eq!(calls[1].1, ["/F", &s(&d), "/A", "/R", "/D", "Y"]);
            // 3. Cấp quyền bằng SID, không phụ thuộc ngôn ngữ.
            assert!(calls[2].0.ends_with("icacls.exe"));
            assert!(calls[2].1.contains(&"*S-1-5-32-544:(OI)(CI)F".to_string()));
            for (prog, args, _) in &calls {
                let all = format!("{prog} {}", args.join(" ")).to_lowercase();
                assert!(!all.contains("/deny"));
                assert!(!all.contains("everyone"));
                assert!(!all.contains("del") && !all.contains("rd ") && !all.contains("remove"));
            }
            assert!(d.exists());
            assert!(r.message.contains("/restore"));
        }

        #[test]
        fn grant_on_single_file_uses_file_form() {
            let t = TestDir::new("stub-grant-file");
            let f = t.file("cu/a.txt", 5, 0);
            let run = saving(0);
            let fix = GrantFullAccessFix::with(
                &s(&f),
                GRANT_CODE,
                run.clone(),
                Arc::new(|_: &Path| true),
                dirs(&t),
            )
            .unwrap();
            assert_eq!(exec(&fix, REAL).outcome, FixOutcome::Succeeded);
            let calls = run.calls();
            assert_eq!(calls[1].1, ["/F", &s(&f), "/A"]);
            assert!(calls[2].1.contains(&"*S-1-5-32-544:F".to_string()));
        }

        #[test]
        fn grant_verifies_and_reports_failures() {
            let t = TestDir::new("stub-grant-verify");
            let d = t.dir("cu");
            let make = |run: Arc<Scripted>, ok: bool| {
                GrantFullAccessFix::with(
                    &s(&d),
                    GRANT_CODE,
                    run,
                    Arc::new(move |_: &Path| ok),
                    dirs(&t),
                )
                .unwrap()
            };
            assert_eq!(
                exec(&make(saving(0), true), REAL).outcome,
                FixOutcome::Succeeded
            );
            assert_eq!(
                exec(&make(saving(0), false), REAL).outcome,
                FixOutcome::StillPresent
            );
            let r = exec(&make(saving(1), true), REAL);
            assert_eq!(r.outcome, FixOutcome::Failed);
            assert!(r.message.contains("takeown"));
            // icacls /save không tạo được file: dừng, KHÔNG gọi takeown.
            let no_save = Scripted::ok();
            let r = exec(&make(no_save.clone(), true), REAL);
            assert_eq!(r.outcome, FixOutcome::Failed);
            assert!(r.message.contains("chưa đổi gì"));
            assert_eq!(no_save.calls().len(), 1);
        }

        #[test]
        fn real_open_probe_sees_full_access_on_own_folder() {
            let t = TestDir::new("stub-probe");
            assert!(OpenProbe.has_full_access(&t.dir("cu")));
            assert!(OpenProbe.has_full_access(&t.file("a.txt", 1, 0)));
            assert!(!OpenProbe.has_full_access(&t.join("khong-co")));
        }

        #[test]
        fn move_needs_exact_code_with_name() {
            let t = TestDir::new("stub-move-code");
            let d = t.dir("Thu muc cu");
            assert_eq!(move_code(&s(&d)), "CHUYEN Thu muc cu");
            for bad in ["CHUYEN", "chuyen thu muc cu"] {
                assert!(
                    StubbornMoveToTrashFix::with(&s(&d), bad, Scripted::ok(), dirs(&t)).is_err()
                );
            }
            assert!(
                StubbornMoveToTrashFix::with(&s(&d), "CHUYEN Thu muc cu", Scripted::ok(), dirs(&t))
                    .is_ok()
            );
        }

        #[test]
        fn move_really_moves_into_trash_writes_old_location_and_never_deletes() {
            let t = TestDir::new("stub-move");
            let d = t.dir("cu");
            t.file("cu/sub/a.txt", 5, 3);
            let run = Scripted::ok();
            let dd = dirs(&t);
            let fix =
                StubbornMoveToTrashFix::with(&s(&d), "CHUYEN cu", run.clone(), dd.clone()).unwrap();

            let r = exec(&fix, REAL);

            assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
            assert!(!d.exists());
            let batch: Vec<PathBuf> = std::fs::read_dir(&dd.trash)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .collect();
            assert_eq!(batch.len(), 1);
            assert_eq!(
                std::fs::read(batch[0].join("cu/sub/a.txt")).unwrap(),
                [3; 5]
            );
            let old = std::fs::read_to_string(batch[0].join("vi-tri-cu.txt")).unwrap();
            assert!(old.contains(&s(&d)));
            // Chỉ gọi takeown + icacls; không có lệnh xóa nào.
            let calls = run.calls();
            assert_eq!(calls.len(), 2);
            assert!(calls[0].0.ends_with("takeown.exe"));
            assert!(calls[1].0.ends_with("icacls.exe"));
        }

        #[test]
        fn move_error_says_nothing_deleted_and_dry_run_safe_mode_skip() {
            let t = TestDir::new("stub-move-err");
            let d = t.dir("cu");
            let fail = Scripted::new(|_, _| out(1, "bị khóa"));
            let fix = StubbornMoveToTrashFix::with(&s(&d), "CHUYEN cu", fail, dirs(&t)).unwrap();
            let r = exec(&fix, REAL);
            assert_eq!(r.outcome, FixOutcome::Failed);
            assert!(r.message.contains("Chưa có gì bị xóa"));
            assert!(d.exists());

            let run = Scripted::ok();
            let fix =
                StubbornMoveToTrashFix::with(&s(&d), "CHUYEN cu", run.clone(), dirs(&t)).unwrap();
            assert_eq!(
                exec(
                    &fix,
                    FixOptions {
                        dry_run: true,
                        ..FixOptions::default()
                    }
                )
                .outcome,
                FixOutcome::Simulated
            );
            assert_eq!(
                exec(
                    &fix,
                    FixOptions {
                        safe_mode: true,
                        ..REAL
                    }
                )
                .outcome,
                FixOutcome::Blocked
            );
            assert!(run.calls().is_empty());
            assert!(d.exists());
        }

        #[test]
        fn move_refuses_when_trash_is_a_junction() {
            let t = TestDir::new("stub-move-junction");
            let d = t.dir("cu");
            let elsewhere = TestDir::new("stub-elsewhere");
            std::fs::create_dir_all(t.join("data")).unwrap();
            make_junction(&t.join("data/trash"), &elsewhere.path);
            let run = Scripted::ok();
            let fix =
                StubbornMoveToTrashFix::with(&s(&d), "CHUYEN cu", run.clone(), dirs(&t)).unwrap();
            let r = exec(&fix, REAL);
            assert_eq!(r.outcome, FixOutcome::Failed);
            assert!(d.exists());
            assert!(run.calls().is_empty());
        }

        #[test]
        fn empty_trash_refuses_junction_and_reports_locked_items() {
            use std::os::windows::fs::OpenOptionsExt;
            // Thùng là junction trỏ ra ngoài: không xóa gì.
            let t = TestDir::new("stub-empty-junction");
            let elsewhere = TestDir::new("stub-empty-target");
            let precious = elsewhere.file("quan-trong.txt", 5, 0);
            std::fs::create_dir_all(t.join("data")).unwrap();
            make_junction(&t.join("data/trash"), &elsewhere.path);
            let fix = EmptyTrashFix::with("XOA THUNG", dirs(&t)).unwrap();
            assert_eq!(exec(&fix, REAL).outcome, FixOutcome::Failed);
            assert!(precious.exists());

            // Một file đang bị khóa: báo còn lại.
            let t2 = TestDir::new("stub-empty-locked");
            let locked_path = t2.file("data/trash/x/locked.txt", 5, 0);
            t2.file("data/trash/y.txt", 5, 0);
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&locked_path)
                .unwrap();
            let r = exec(&EmptyTrashFix::with("XOA THUNG", dirs(&t2)).unwrap(), REAL);
            assert_eq!(r.outcome, FixOutcome::Failed);
            assert!(r.message.contains("Còn 1 mục"), "{}", r.message);
            drop(lock);
        }

        #[test]
        fn empty_trash_removes_junction_inside_without_touching_target() {
            let t = TestDir::new("stub-empty-inner");
            let elsewhere = TestDir::new("stub-empty-inner-target");
            let precious = elsewhere.file("quan-trong.txt", 5, 0);
            std::fs::create_dir_all(t.join("data/trash")).unwrap();
            make_junction(&t.join("data/trash/lk"), &elsewhere.path);
            let r = exec(&EmptyTrashFix::with("XOA THUNG", dirs(&t)).unwrap(), REAL);
            assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
            assert!(precious.exists());
        }
    }
}
