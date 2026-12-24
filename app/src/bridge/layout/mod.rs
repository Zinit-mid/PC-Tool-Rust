//! Tạo DOCX cục bộ. Xem bằng PyMuPDF + PDFium hoặc lưu trực tiếp, không gọi Office.
//! Giữ riêng tài liệu gốc và bản nháp. UI chỉ nhận mã, không nhận đường dẫn tạm.
use super::{
    AppState, FixPreview, fixes, lock,
    video::{MakesFile, recorded},
    viewer::{RealViewer, ViewerServices},
    word,
};
use pctool_core::{
    framework::{CancelToken, Error, Fix, FixResult},
    office,
    pdftools::view,
    system::{PowerShellRunner, ProcessRunner, SystemProcessRunner},
    word::{Direction, input::check_input},
};
use serde::Serialize;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

static NEXT: AtomicU64 = AtomicU64::new(1);
type ResultFix = Result<FixResult, Error>;
pub type Slot = Arc<Mutex<Option<Arc<Draft>>>>;

#[derive(Clone, Copy, PartialEq)]
enum Engine {
    Smart,
    Image,
    Ai,
    Flow,
}
impl Engine {
    fn parse(s: &str) -> Result<Self, String> {
        match s {
            "pdfImage" => Ok(Self::Image),
            "pdfSmart" => Ok(Self::Smart),
            "pdfAI" => Ok(Self::Ai),
            "pdfFlow" => Ok(Self::Flow),
            _ => Err("Cách dựng Word không hợp lệ.".into()),
        }
    }
    fn arg(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Smart => "smart",
            Self::Ai => "ai",
            Self::Flow => "flow",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Image => "Giữ nguyên trang bằng ảnh",
            Self::Smart => "Giữ bố cục thông minh",
            Self::Ai => "PaddleOCR · PP-StructureV3",
            Self::Flow => "pdf2docx · Văn bản và bảng",
        }
    }
    fn root(self) -> Result<PathBuf, String> {
        let name = if self == Self::Ai { "ai-1" } else { "base-1" };
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Thiếu LocalAppData.")?)
            .join("ToolPC-Layout").join(name);
        if local.exists() { return Ok(local); }
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            let old = PathBuf::from(pf).join("ToolPC-Layout").join(name);
            if healthy(&old) { return Ok(old); }
        }
        Ok(local)
    }
}

fn healthy(root: &Path) -> bool {
    let python = root.join("python.exe");
    if !python.is_file() { return false; }
    let probe = "import io,pymupdf,numpy; from docx import Document; from docx.oxml.ns import qn; b=io.BytesIO(); Document().save(b); b.seek(0); Document(b); print('DOCX_OK')";
    SystemProcessRunner.run_in(&python.to_string_lossy(), &["-I","-B","-X","utf8","-c",probe],
        root,Duration::from_secs(25),&CancelToken::new())
        .is_ok_and(|p| !p.timed_out && p.exit_code==0 && p.output.contains("DOCX_OK"))
}
struct Temp(PathBuf);
impl Temp {
    fn new(base: &Path) -> Result<Self, Error> {
        fs::create_dir_all(base).map_err(io_error)?;
        let p = base.join(format!(
            "layout-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).map_err(io_error)?;
        Ok(Self(p))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn io_error(e: std::io::Error) -> Error {
    Error::other(e.to_string())
}
fn run(program: &Path, args: &[&str], dir: &Path, cancel: &CancelToken) -> Result<String, Error> {
    cancel.check()?;
    let p = SystemProcessRunner.run_in(
        &program.to_string_lossy(),
        args,
        dir,
        Duration::from_secs(2400),
        cancel,
    )?;
    cancel.check()?;
    if p.timed_out {
        return Err(Error::other("Quá 40 phút. Hãy thử ít trang hơn."));
    }
    if p.exit_code != 0 {
        let msg = p
            .error
            .split("S=\"Error\">")
            .skip(1)
            .collect::<Vec<_>>()
            .join(" ");
        let msg = if msg.is_empty() {
            p.error.lines().rev().take(8).collect::<Vec<_>>().join(" ")
        } else {
            msg
        };
        return Err(Error::other(format!(
            "Không chạy được bộ dựng Word. {}",
            msg.chars().take(420).collect::<String>()
        )));
    }
    Ok(p.output)
}

fn install(
    engine: Engine,
    root: &Path,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<(), Error> {
    let stage = Temp::new(
        root.parent()
            .ok_or_else(|| Error::other("Thiếu thư mục cài."))?,
    )?;
    let ai = engine == Engine::Ai;
    fs::write(
        stage.0.join("packages.txt"),
        if ai {
            include_str!("ai.lock")
        } else {
            include_str!("base.lock")
        },
    )
    .map_err(io_error)?;
    progress("Đang tải Python và thư viện có kiểm SHA-256. Có thể mất vài phút…");
    let args = PowerShellRunner::build_args(include_str!("setup.ps1"))?;
    run(
        Path::new(&PowerShellRunner::executable()),
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
        &stage.0,
        cancel,
    )?;
    progress("Kiểm tra thư viện trước khi dùng…");
    let check = if ai {
        "import pymupdf, paddle, cv2; from docx import Document; from paddleocr import PPStructureV3"
    } else {
        "import pymupdf; from docx import Document; from pdf2docx import Converter"
    };
    run(
        &stage.0.join("python.exe"),
        &["-I", "-X", "utf8", "-c", check],
        &stage.0,
        cancel,
    )?;
    if !healthy(&stage.0) { return Err(Error::other("Bộ dựng không tạo và mở lại được DOCX thử nghiệm.")); }
    cancel.check()?;
    let backup = stage.0.with_extension("previous");
    let repair = root.exists();
    if repair { fs::rename(root,&backup).map_err(io_error)?; }
    if let Err(e) = fs::rename(&stage.0, root) {
        if repair { fs::rename(&backup,root).map_err(io_error)?; }
        return Err(io_error(e));
    }
    Ok(())
}
struct Setup(Engine);
impl Fix for Setup {
    fn title(&self) -> &str {
        "Cài hoặc sửa bộ dựng Word cục bộ"
    }
    fn actions(&self) -> Vec<String> {
        vec![
 if self.0==Engine::Ai{"Tải bộ AI PaddleOCR 3.8.0 (CPU). Cần vài GB trống. Lần đầu xử lý bản scan sẽ tải thêm mô hình từ Paddle."}else{"Tải bộ cơ bản gồm pdf2docx 0.5.13 và PyMuPDF. Dùng chung cho các chế độ DOCX cơ bản."}.into(),
 "Cài Python 3.12.10 riêng vào LocalAppData\\ToolPC-Layout (giữ bản cũ khi sửa). Tải từ python.org và PyPI, kiểm SHA-256. Không đổi Python hệ thống.".into(),
 "Không gửi tài liệu lên mạng. Dùng PDFium để xem trong Tool PC. Không cần Microsoft Word.".into()]
    }
    fn requires_restore_point(&self) -> bool {
        false
    }
    fn is_undoable(&self) -> bool {
        false
    }
    fn execute(&self, progress: &mut dyn FnMut(&str), cancel: &CancelToken) -> ResultFix {
        let root = self.0.root().map_err(Error::other)?;
        install(self.0, &root, progress, cancel)?;
        Ok(FixResult::succeeded("Đã cài bộ dựng Word."))
    }
    fn verify(&self, _: &CancelToken) -> Result<bool, Error> {
        Ok(healthy(&self.0.root().map_err(Error::other)?))
    }
}
pub fn installed(mode: &str) -> Result<bool, String> {
    Ok(healthy(&Engine::parse(mode)?.root()?))
}
pub fn setup(state: &AppState, mode: &str) -> Result<FixPreview, String> {
    if installed(mode)? {
        return Err("Bộ này đã cài.".into());
    }
    Ok(fixes::preview(state, Box::new(Setup(Engine::parse(mode)?))))
}

#[derive(Clone, Serialize)]
pub struct Info {
    id: u64,
    pages: usize,
    message: String,
}
pub struct Draft {
    temp: Temp,
    input: PathBuf,
    info: Info,
}
impl Draft {
    fn docx(&self) -> PathBuf {
        self.temp.0.join("preview.docx")
    }
}
fn local_preview(
    root: &Path,
    output: &Path,
    engine: Engine,
    cancel: &CancelToken,
) -> Result<usize, Error> {
    let path = output.with_extension("pdf");
    run(
        &root.join("python.exe"),
        &[
            "-I",
            "-X",
            "utf8",
            "-c",
            include_str!("preview.py"),
            &output.to_string_lossy(),
            &path.to_string_lossy(),
            engine.arg(),
        ],
        root,
        cancel,
    )?;
    let info = RealViewer.info(&path).map_err(Error::other)?;
    Ok(info.pages)
}

struct Build {
    runtime: PathBuf,
    input: PathBuf,
    engine: Engine,
    pages: Vec<usize>,
    slot: Slot,
    id: u64,
    destination: Option<PathBuf>,
    created: Mutex<Option<PathBuf>>,
}
impl MakesFile for Build {
    fn created(&self) -> Option<PathBuf> {
        lock(&self.created).clone()
    }
}
impl Fix for Build {
    fn title(&self) -> &str {
        if self.destination.is_some() {
            "Xuất Word ngay"
        } else {
            "Xem trước DOCX"
        }
    }
    fn actions(&self) -> Vec<String> {
        let action = match &self.destination {
            Some(dir) => format!(
                "Tạo DOCX mới trong {}. Không ghi đè tệp có sẵn.",
                dir.display()
            ),
            None => "Dựng bản tạm để xem. Bấm Lưu Word để giữ lại tệp.".to_string(),
        };
        let detail = match self.engine {
            Engine::Ai => {
                "Trang thiếu chữ dùng PaddleOCR. Có thể phải tải mô hình lần đầu. Hãy kiểm tra dấu và số liệu."
            }
            Engine::Image => "Mỗi trang là một ảnh trong Word, không sửa được từng chữ.",
            Engine::Flow => "Ưu tiên đoạn văn và bảng. Vị trí và số trang có thể thay đổi.",
            Engine::Smart => "Vùng phức tạp có thể được giữ dưới dạng ảnh.",
        };
        vec![format!("{} · {} trang từ {}",self.engine.name(),self.pages.len(),self.input.display()),
              action, "Dùng các trang PDF gốc đã chọn, bỏ qua phần chỉnh sửa chữ OCR. Không cần Microsoft Word.".into(), detail.into()]
    }
    fn requires_restore_point(&self) -> bool {
        false
    }
    fn is_undoable(&self) -> bool {
        false
    }
    fn execute(&self, progress: &mut dyn FnMut(&str), cancel: &CancelToken) -> ResultFix {
        let root = &self.runtime;
        let temp = Temp::new(&office::temp_root())?;
        let output = temp.0.join("preview.docx");
        let selection = self
            .pages
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",");
        progress(if self.engine == Engine::Ai {
            "PaddleOCR đang dựng trang. Lần đầu có thể cần tải mô hình…"
        } else {
            "Đang dựng bố cục và chữ trong Word…"
        });
        use pctool_core::ocr::tesseract;
        let tess = tesseract::find_exe()
            .filter(|exe| tesseract::data_file(exe, "vie").is_file())
            .unwrap_or_default();
        let out = run(
            &root.join("python.exe"),
            &[
                "-I",
                "-X",
                "utf8",
                "-c",
                include_str!("convert.py"),
                &self.input.to_string_lossy(),
                &output.to_string_lossy(),
                self.engine.arg(),
                &selection,
                &tess.to_string_lossy(),
            ],
            root,
            cancel,
        )?;
        let mut message = out
            .lines()
            .find_map(|s| s.strip_prefix("PC_RESULT="))
            .ok_or_else(|| Error::other("Thiếu kết quả dựng Word."))?
            .to_owned();
        let mut header = [0; 4];
        fs::File::open(&output)
            .and_then(|mut f| f.read_exact(&mut header))
            .map_err(io_error)?;
        if &header != b"PK\x03\x04" {
            return Err(Error::other("Bản Word không hợp lệ."));
        }
        let mut pages = 0;
        if self.destination.is_none() {
            progress("Đang đọc DOCX để xem ngay trong Tool PC…");
            match local_preview(root, &output, self.engine, cancel) {
                Ok(n) => pages = n,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => {
                    pctool_core::framework::logger::warn(&format!("Xem DOCX: {e}"));
                    message.push_str(" Không tạo được bản xem. DOCX đã sẵn sàng để lưu.");
                }
            }
        }
        if pages > 0 && pages != self.pages.len() {
            message.push_str(&format!(
                " Số trang đổi từ {} thành {pages}.",
                self.pages.len()
            ));
        }
        let draft = Draft {
            input: self.input.clone(),
            temp,
            info: Info {
                id: self.id,
                pages,
                message,
            },
        };
        cancel.check()?;
        if let Some(dir) = &self.destination {
            let save = Save {
                draft: Arc::new(draft),
                dir: dir.clone(),
                created: Mutex::new(None),
            };
            let result = save.execute(progress, cancel)?;
            *lock(&self.created) = save.created();
            return Ok(result);
        }
        *lock(&self.slot) = Some(Arc::new(draft));
        Ok(FixResult::succeeded(
            "Đã dựng DOCX tạm. Kiểm tra trước khi lưu.",
        ))
    }
    fn verify(&self, _: &CancelToken) -> Result<bool, Error> {
        if self.destination.is_some() {
            return Ok(self.created().is_some_and(|p| p.is_file()));
        }
        Ok(lock(&self.slot)
            .as_ref()
            .is_some_and(|d| d.info.id == self.id && d.docx().is_file()))
    }
}
fn validate_pages(pages: &[usize], max: usize) -> Result<(), String> {
    if pages.is_empty()
        || pages.len() > 100
        || pages.iter().any(|&n| n == 0 || n > max)
        || pages.iter().collect::<std::collections::HashSet<_>>().len() != pages.len()
    {
        return Err("Chọn từ 1 đến 100 trang hợp lệ, không lặp.".into());
    }
    Ok(())
}
pub fn build(
    state: &AppState,
    source: u64,
    mode: &str,
    pages: Vec<usize>,
    out: Option<&str>,
) -> Result<(FixPreview, u64), String> {
    let f = state.viewer.get(source)?;
    if let Some(e) = check_input(Direction::PdfToWord, Some(&f.original)) {
        return Err(e);
    }
    validate_pages(&pages, f.pages)?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let destination = out
        .map(|dir| word::output_dir(&f.original, dir))
        .transpose()?;
    let engine = Engine::parse(mode)?;
    let fix = Build {
        runtime: engine.root()?,
        destination,
        created: Mutex::new(None),
        input: f.original,
        engine,
        pages,
        slot: state.layout.clone(),
        id,
    };
    let action: Box<dyn Fix> = if out.is_some() {
        recorded(state, fix)
    } else {
        Box::new(fix)
    };
    Ok((fixes::preview(state, action), id))
}
fn get(slot: &Slot, id: u64) -> Result<Arc<Draft>, String> {
    lock(slot)
        .as_ref()
        .filter(|d| d.info.id == id)
        .cloned()
        .ok_or_else(|| "Bản nháp đã đổi. Hãy dựng lại.".into())
}
pub fn info(state: &AppState, id: u64) -> Result<Info, String> {
    Ok(get(&state.layout, id)?.info.clone())
}
pub fn discard(state: &AppState, id: u64) {
    let mut slot = lock(&state.layout);
    if slot.as_ref().is_some_and(|d| d.info.id == id) {
        *slot = None;
    }
}
pub fn render(slot: &Slot, id: u64, n: usize) -> Result<String, String> {
    let draft = get(slot, id)?;
    if n == 0 || n > draft.info.pages {
        return Err("Không có trang Word này.".into());
    }
    RealViewer
        .render(&draft.docx().with_extension("pdf"), n - 1, 1400)
        .map(|img| view::bmp_data_url(&img))
}

struct Save {
    draft: Arc<Draft>,
    dir: PathBuf,
    created: Mutex<Option<PathBuf>>,
}
impl MakesFile for Save {
    fn created(&self) -> Option<PathBuf> {
        lock(&self.created).clone()
    }
}
impl Fix for Save {
    fn title(&self) -> &str {
        "Lưu bản Word đã dựng"
    }
    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Lưu DOCX mới trong {}. Không ghi đè file cũ.",
                self.dir.display()
            ),
            self.draft.info.message.clone(),
        ]
    }
    fn requires_restore_point(&self) -> bool {
        false
    }
    fn is_undoable(&self) -> bool {
        false
    }
    fn execute(&self, progress: &mut dyn FnMut(&str), cancel: &CancelToken) -> ResultFix {
        progress("Đang lưu bản Word…");
        let mut src = fs::File::open(self.draft.docx()).map_err(io_error)?;
        let stem = self
            .draft
            .input
            .file_stem()
            .ok_or_else(|| Error::other("Thiếu tên file."))?
            .to_string_lossy();
        for i in 1..=1000 {
            cancel.check()?;
            let path = self.dir.join(if i == 1 {
                format!("{stem}.docx")
            } else {
                format!("{stem} ({i}).docx")
            });
            let mut file = match fs::File::create_new(&path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io_error(e)),
            };
            let result = (|| -> Result<(), Error> {
                let mut buf = vec![0u8; 262144];
                loop {
                    cancel.check()?;
                    let n = src.read(&mut buf).map_err(io_error)?;
                    if n == 0 {
                        break;
                    }
                    file.write_all(&buf[..n]).map_err(io_error)?;
                }
                file.sync_all().map_err(io_error)
            })();
            drop(file);
            if let Err(e) = result {
                let _ = fs::remove_file(&path);
                return Err(e);
            }
            let msg = format!("Đã lưu {}", path.display());
            *lock(&self.created) = Some(path);
            return Ok(FixResult::succeeded(msg));
        }
        Err(Error::other("Không tìm được tên file mới."))
    }
    fn verify(&self, _: &CancelToken) -> Result<bool, Error> {
        Ok(self.created().is_some_and(|p| p.is_file()))
    }
}
pub fn save(state: &AppState, id: u64, out: &str) -> Result<FixPreview, String> {
    let draft = get(&state.layout, id)?;
    let dir = word::output_dir(&draft.input, out)?;
    Ok(fixes::preview(
        state,
        recorded(
            state,
            Save {
                draft,
                dir,
                created: Mutex::new(None),
            },
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_selection() {
        assert!(validate_pages(&[5, 2], 5).is_ok());
        for invalid in [vec![], vec![0], vec![2, 2], vec![6], (1..=101).collect()] {
            assert!(validate_pages(&invalid, if invalid.len() > 100 { 101 } else { 5 }).is_err());
        }
        assert!(Engine::parse("bad").is_err());
    }
    #[test]
    fn save_exact_draft_without_overwrite() {
        let base = std::env::temp_dir();
        let temp = Temp::new(&base).unwrap();
        let dir = temp.0.clone();
        let draft = Arc::new(Draft {
            temp,
            input: dir.join("abc.pdf"),
            info: Info {
                id: 1,
                pages: 0,
                message: String::new(),
            },
        });
        fs::write(draft.docx(), b"new").unwrap();
        fs::write(dir.join("abc.docx"), b"old").unwrap();
        let fix = Save {
            draft,
            dir: dir.clone(),
            created: Mutex::new(None),
        };
        fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(fs::read(dir.join("abc.docx")).unwrap(), b"old");
        assert_eq!(fs::read(dir.join("abc (2).docx")).unwrap(), b"new");
    }
}

#[cfg(all(windows, test))]
mod integration {
    use super::*;
    #[test]
    fn windows_packages_and_docx() {
        if std::env::var_os("GITHUB_ACTIONS").is_none() {
            return;
        }
        let c = CancelToken::new();
        for engine in [Engine::Smart, Engine::Ai] {
            let stage = Temp::new(&std::env::temp_dir()).unwrap();
            let root = stage.0.join("runtime");
            install(engine, &root, &mut |s| println!("{s}"), &c).unwrap();
            let python = root.join("python.exe");
            assert!(healthy(&root));
            let init = root.join("Lib/site-packages/docx/__init__.py");
            let hidden = init.with_extension("disabled");
            fs::rename(&init,&hidden).unwrap();
            assert!(!healthy(&root), "A namespace-only docx is unusable");
            fs::rename(&hidden,&init).unwrap();
            let make = "import pymupdf as p;d=p.open();page=d.new_page();page.insert_text((50,80),'Document 123');d.save('sample.pdf')";
            run(&python, &["-I", "-X", "utf8", "-c", make], &root, &c).unwrap();
            if engine == Engine::Smart {
                let photo_test = format!("{}\n{}",include_str!("convert.py"),r#"
import io
source=pdf.open()
for i in range(2):
    sheet=source.new_page(width=400,height=600)
    sheet.draw_rect((53,53,56,56),fill=(0,0,0))
def fake_ocr(exe,pix,boxes):
    return [((125,125,25,25),98,'Invoice123')]
vietnamese_words=fake_ocr
fixed(source,'photo.docx','smart','test')
assert len(Document('photo.docx').sections)==2
with zipfile.ZipFile('photo.docx') as z:
    assert z.read('word/document.xml').count(b'Invoice123')==2
"#);
                let photo_test = photo_test.replace("if __name__ == \"__main__\":","if False:");
                run(&python,&["-I","-X","utf8","-c",&photo_test],&root,&c).unwrap();
                let rotated = "import pymupdf as p;d=p.open();a=d.new_page();a.insert_text((60,100),'Drawing 123',rotate=270);a.set_rotation(270);d.save('rotated.pdf')";
                run(&python,&["-I","-c",rotated],&root,&c).unwrap();
                run(&python,&["-I","-X","utf8","-c",include_str!("convert.py"),"rotated.pdf","rotated.docx","smart","1"],&root,&c).unwrap();
                run(&python,&["-I","-c","import zipfile; data=zipfile.ZipFile('rotated.docx').read('word/document.xml'); assert b'txbxContent' in data and b'Drawing 123' in data"],&root,&c).unwrap();
            }
            let job = Build {
                runtime: root.clone(),
                input: root.join("sample.pdf"),
                engine,
                pages: vec![1],
                slot: Default::default(),
                id: 1,
                destination: Some(root.clone()),
                created: Mutex::new(None),
            };
            job.execute(&mut |_| {}, &c).unwrap();
            assert!(job.verify(&c).unwrap());
            assert_eq!(job.created().unwrap(), root.join("sample.docx"));
            assert!(lock(&job.slot).is_none());
            for mode in if engine == Engine::Ai {
                vec!["ai"]
            } else {
                vec!["smart", "flow", "image"]
            } {
                let file = format!("{mode}.docx");
                let result = run(
                    &python,
                    &[
                        "-I",
                        "-X",
                        "utf8",
                        "-c",
                        include_str!("convert.py"),
                        "sample.pdf",
                        &file,
                        mode,
                        "1",
                    ],
                    &root,
                    &c,
                )
                .unwrap();
                assert!(result.contains("PC_RESULT="), "{result}");
                let proof = format!("{mode}.pdf");
                run(
                    &python,
                    &[
                        "-I",
                        "-X",
                        "utf8",
                        "-c",
                        include_str!("preview.py"),
                        &file,
                        &proof,
                        mode,
                    ],
                    &root,
                    &c,
                )
                .unwrap();
                let check = r#"
import pymupdf as p,sys,zipfile
path, mode = sys.argv[1:]
with p.open(path) as d:
    assert len(d) == 1, (mode, len(d))
    page = d[0]
    pixels = page.get_pixmap(colorspace=p.csGRAY)
    assert min(pixels.samples) < 100, (mode, 'empty preview')
    if mode == 'image':
        assert page.get_images(), mode
    else:
        text = page.get_text()
        assert 'Document123' in ''.join(text.split()), (mode, repr(text))
with zipfile.ZipFile(mode + '.docx') as docx:
    assert docx.testzip() is None and 'word/document.xml' in docx.namelist()
"#;
                run(
                    &python,
                    &["-I", "-X", "utf8", "-c", check, &proof, mode],
                    &root,
                    &c,
                )
                .unwrap();
            }
        }
    }
}
