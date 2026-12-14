//! Đọc đồng thời stdout và stderr để tiến trình không bị kẹt khi một pipe đầy.
use super::super::probe::{self, MediaInfo};
use super::{CancelToken, ConversionError as Error};
use std::{future::Future, io, path::Path, process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{ChildStderr, ChildStdout, Command};

fn command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        let priority = if crate::perf::low_priority_children() {
            0x0000_4000
        } else {
            0
        };
        cmd.creation_flags(0x0800_0000 | priority);
    }
    cmd
}

async fn stderr_tail(mut pipe: ChildStderr) -> io::Result<String> {
    let mut tail = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        tail.extend_from_slice(&buf[..n]);
        tail.drain(..tail.len().saturating_sub(4096));
    }
    Ok(String::from_utf8_lossy(&tail).trim().to_owned())
}

async fn cancelled(token: &CancelToken) {
    while !token.is_cancelled() {
        tokio::time::sleep(Duration::from_millis(70)).await;
    }
}

async fn run<T, F: Future<Output = io::Result<T>>>(
    mut cmd: Command,
    tool: &'static str,
    token: &CancelToken,
    timeout: Duration,
    read: impl FnOnce(ChildStdout) -> F,
) -> Result<T, Error> {
    if token.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let mut child = cmd
        .spawn()
        .map_err(|source| Error::Spawn { tool, source })?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Thiếu stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("Thiếu stderr"))?;
    let result = tokio::select! {
        biased;
        _ = cancelled(token) => Err(Error::Cancelled),
        _ = tokio::time::sleep(timeout) => Err(Error::Timeout(tool)),
        result = async {
            tokio::try_join!(child.wait(), read(stdout), stderr_tail(stderr))
        } => result.map_err(Error::Io),
    };
    let (status, output, tail) = match result {
        Ok(done) => done,
        Err(e) => {
            // Chocolatey có thể chạy FFmpeg qua một tiến trình trung gian.
            // Dừng cả cây trước khi đóng handle của tiến trình cha.
            #[cfg(windows)]
            if let Some(pid) = child.id() {
                let taskkill = crate::system::process::windows_path(r"System32\taskkill.exe");
                let mut stop = command(&taskkill);
                stop.args(["/T", "/F", "/PID", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let _ = tokio::time::timeout(Duration::from_secs(5), stop.status()).await;
            }
            let _ = child.start_kill();
            let _ = child.wait().await;
            return Err(e);
        }
    };
    if token.is_cancelled() {
        return Err(Error::Cancelled);
    }
    if !status.success() {
        return Err(Error::Process { tool, status, tail });
    }
    Ok(output)
}

pub(super) async fn inspect(
    binary: &Path,
    path: &Path,
    token: &CancelToken,
) -> Result<MediaInfo, Error> {
    let mut cmd = command(binary);
    cmd.args(probe::PROBE_OPTIONS)
        .args(probe::input_options(path));
    cmd.arg(path);
    let json = run(
        cmd,
        "ffprobe",
        token,
        probe::PROBE_TIMEOUT,
        |out| async move {
            const MAX: u64 = 8 * 1024 * 1024;
            let mut json = String::new();
            out.take(MAX + 1).read_to_string(&mut json).await?;
            if json.len() as u64 > MAX {
                return Err(io::Error::other("JSON ffprobe vượt quá 8 MB"));
            }
            Ok(json)
        },
    )
    .await?;
    probe::parse_probe_json(&json).map_err(Error::Probe)
}

pub(super) fn ffmpeg(binary: &Path, input: &Path) -> Command {
    let mut cmd = command(binary);
    cmd.args([
        "-hide_banner",
        "-v",
        "error",
        "-n",
        "-nostdin",
        "-progress",
        "pipe:1",
        "-nostats",
        "-fflags",
        "+genpts",
    ]);
    cmd.args(probe::input_options(input));
    cmd.arg("-i").arg(input);
    cmd
}

pub(super) async fn encode(
    cmd: Command,
    token: &CancelToken,
    duration: f64,
    mut report: impl FnMut(f64),
) -> Result<(), Error> {
    run(
        cmd,
        "ffmpeg",
        token,
        super::super::job::timeout_for(duration),
        |out| async move {
            let mut lines = BufReader::new(out).lines();
            while let Some(line) = lines.next_line().await? {
                if let Some(us) = line
                    .strip_prefix("out_time_us=")
                    .and_then(|s| s.trim().parse::<u64>().ok())
                {
                    report(us as f64 / 1_000_000.0);
                }
            }
            Ok(())
        },
    )
    .await
}
