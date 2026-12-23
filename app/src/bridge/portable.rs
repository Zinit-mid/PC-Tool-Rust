use pctool_core::{framework::{CancelToken, Error, Fix, FixResult}, sha256, system::process::windows_path};
use std::{fs, path::{Path,PathBuf}, process::{Command,Stdio}, time::{Duration,Instant}};

const URL:&str="https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip";
const SIZE:u64=119467219;
const HASH:&str="b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd";

pub struct Portable;
fn root()->Result<PathBuf,String>{
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute())
        .map(|p|p.join("PCTool/ffmpeg")).ok_or_else(||"Không tìm thấy LocalAppData của tài khoản Windows.".into())
}
fn run(cmd:&mut Command, dir:&Path, stage:&str, seconds:u64, progress:&mut dyn FnMut(&str), cancel:&CancelToken)->Result<(),String>{
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(0x08000000); }
    let log=dir.join("error.log");
    let err=fs::File::create(&log).map_err(|e|e.to_string())?;
    let mut child=cmd.current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(err)
        .spawn().map_err(|e|format!("{stage}: không mở được công cụ. {e}"))?;
    let start=Instant::now();
    let mut last=None;
    loop {
        if cancel.is_cancelled() || start.elapsed()>Duration::from_secs(seconds){
            let _=child.kill(); let _=child.wait();
            return Err(format!("{stage}: đã dừng hoặc quá thời gian {seconds} giây."));
        }
        match child.try_wait(){
            Ok(Some(s)) if s.success()=>return Ok(()),
            Ok(Some(s))=>{
                let detail=String::from_utf8_lossy(&fs::read(&log).unwrap_or_default()).chars().take(600).collect::<String>();
                return Err(format!("{stage} thất bại ({s}). {detail}"));
            }
            Err(e)=>{let _=child.kill();let _=child.wait();return Err(format!("{stage}: {e}"));}
            _=>{}
        }
        if stage=="Tải FFmpeg" {
            let n=fs::metadata(dir.join("package.zip")).map(|m|m.len()).unwrap_or(0);
            let pct=(n.min(SIZE)*100/SIZE).min(99);
            if last!=Some(pct){
                progress(&format!("{stage}: {pct}% · {:.1} / 119.5 MB",n as f64/1e6));
                last=Some(pct);
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
struct Cleanup(PathBuf);
impl Drop for Cleanup {fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
fn install(base:&Path, progress:&mut dyn FnMut(&str), cancel:&CancelToken)->Result<(),String>{
    fs::create_dir_all(base).map_err(|e|format!("Không tạo được {}: {e}",base.display()))?;
    let tmp=base.join(format!("stage-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
    fs::create_dir(&tmp).map_err(|e|format!("Không tạo được thư mục tạm: {e}"))?;
    let _cleanup=Cleanup(tmp.clone());
    let bin=tmp.join("bin");
    fs::create_dir(&bin).map_err(|e|e.to_string())?;
    progress("Kết nối GitHub · 0%");
    run(Command::new(windows_path("System32/curl.exe")).args(["-q","-fsSL","--proto","=https","--proto-redir","=https","--connect-timeout","30","--retry","2","--max-filesize","119467219","-o","package.zip",URL]),&tmp,"Tải FFmpeg",1200,progress,cancel)?;
    progress("Đã tải 100% · Kiểm tra SHA256");
    let file=tmp.join("package.zip");
    if fs::metadata(&file).map_err(|e|e.to_string())?.len()!=SIZE || !sha256::hex_of_file(&file).map_err(|e|e.to_string())?.eq_ignore_ascii_case(HASH) {
        return Err("Gói tải thiếu hoặc sai SHA256. Đã hủy cài đặt, hãy tải lại.".into());
    }
    progress("Đang giải nén FFmpeg và FFprobe…");
    run(Command::new(windows_path("System32/WindowsPowerShell/v1.0/powershell.exe")).args(["-NoProfile","-NonInteractive","-Command",include_str!("extract_ffmpeg.ps1")]),&tmp,"Giải nén ZIP",180,progress,cancel)?;
    for name in ["ffmpeg.exe","ffprobe.exe"] {
        progress(&format!("Kiểm tra {name} -version…"));
        run(Command::new(bin.join(name)).arg("-version"),&tmp,name,30,progress,cancel)?;
    }
    if cancel.is_cancelled(){return Err("Đã dừng".into())}
    let dest=base.join("9.1");
    let old=base.join(format!("backup-{}",tmp.file_name().unwrap().to_string_lossy()));
    let had=dest.exists();
    if had {fs::rename(&dest,&old).map_err(|e|format!("Hãy đóng FFmpeg rồi thử lại: {e}"))?;}
    if let Err(e)=fs::rename(&bin,&dest){
        if had {fs::rename(&old,&dest).map_err(|err|format!("Không thể khôi phục từ {}: {err}",old.display()))?;}
        return Err(format!("Không lưu được bộ công cụ: {e}"));
    }
    Ok(())
}
impl Fix for Portable {
    fn title(&self)->&str{"Cài FFmpeg và FFprobe 9.1"}
    fn actions(&self)->Vec<String>{vec!["Tải ZIP 119,5 MB từ GyanD trên GitHub, kiểm tra SHA256 và chạy thử cả hai công cụ. Cài vào LocalAppData/PCTool/ffmpeg/9.1, giữ bản cũ nếu có. Không đổi PATH.".into()]}
    fn requires_restore_point(&self)->bool{false}
    fn is_undoable(&self)->bool{true}
    fn execute(&self,p:&mut dyn FnMut(&str),c:&CancelToken)->Result<FixResult,Error>{
        c.check()?;
        let result=root().and_then(|d|install(&d,p,c));
        c.check()?;
        Ok(match result {Ok(())=>FixResult::succeeded("Đã cài FFmpeg và FFprobe 9.1 cho tài khoản hiện tại.".to_string()),Err(e)=>FixResult::failed(e)})
    }
    fn verify(&self,c:&CancelToken)->Result<bool,Error>{
        c.check()?;
        Ok(root().is_ok_and(|d|["ffmpeg.exe","ffprobe.exe"].iter().all(|n|d.join("9.1").join(n).is_file())))
    }
}
#[cfg(all(test,windows))]
#[test]
fn portable_install_real_zip(){
    if std::env::var_os("PCTOOL_REQUIRE_FFMPEG").is_none(){return;}
    let base=std::env::temp_dir().join(format!("pctool ff thử-{}",std::process::id()));
    fs::create_dir(&base).unwrap();
    let _cleanup=Cleanup(base.clone());
    let mut marks=Vec::new();
    install(&base,&mut |s|marks.push(s.to_owned()),&CancelToken::new()).unwrap();
    assert!(marks.iter().any(|s|s.contains("100%")));
    assert!(base.join("9.1/ffmpeg.exe").is_file() && base.join("9.1/ffprobe.exe").is_file());
}
