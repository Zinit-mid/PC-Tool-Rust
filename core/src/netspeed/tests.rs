use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::curl::{self, CurlProbe, parse_colo, parse_stats};
use super::*;
use crate::cleanup::fs_util::test_support::TestDir;
use crate::framework::{CancelToken, Error};
use crate::system::ProcessOutput;
use crate::system::test_doubles::FakeProcessRunner;

// ---------------------------------------------------------------- Phép tính

#[test]
fn mbps_from_bytes_and_seconds() {
    assert_eq!(mbps(12_500_000, 1.0), 100.0);
    assert_eq!(mbps(1_000_000, 8.0), 1.0);
    assert_eq!(mbps(5, 0.0), 0.0, "thời gian 0 không chia cho 0");
}

#[test]
fn median_skips_outliers() {
    assert_eq!(median(&[]), 0.0);
    assert_eq!(median(&[5.0]), 5.0);
    assert_eq!(median(&[12.0, 11.0, 300.0]), 12.0);
    assert_eq!(median(&[10.0, 20.0, 12.0, 14.0]), 13.0);
}

#[test]
fn jitter_is_average_step() {
    assert_eq!(jitter(&[10.0]), 0.0);
    assert_eq!(jitter(&[10.0, 14.0, 12.0]), 3.0);
}

#[test]
fn rating_by_speed() {
    assert!(rating(5.0).starts_with("Chậm"));
    assert!(rating(10.0).starts_with("Khá"));
    assert!(rating(49.9).starts_with("Khá"));
    assert!(rating(50.0).starts_with("Tốt"));
    assert!(rating(200.0).starts_with("Rất nhanh"));
}

#[test]
fn server_names() {
    assert_eq!(server_name(Some("HAN")), "Cloudflare, Hà Nội (HAN)");
    assert_eq!(
        server_name(Some("SGN")),
        "Cloudflare, TP. Hồ Chí Minh (SGN)"
    );
    assert_eq!(server_name(Some("FRA")), "Cloudflare (FRA)");
    assert_eq!(server_name(None), "Cloudflare");
}

#[test]
fn vietnamese_number_format() {
    assert_eq!(format_number(95.34), "95,3");
    assert_eq!(format_number(0.0), "0,0");
}

#[test]
fn only_cloudflare_https_is_allowed() {
    assert!(url_allowed("https://speed.cloudflare.com/__down?bytes=0"));
    assert!(url_allowed(UP_URL));
    assert!(!url_allowed("http://speed.cloudflare.com/__up"));
    assert!(!url_allowed("https://speed.cloudflare.com.evil.com/__up"));
    assert!(!url_allowed("https://speed.cloudflare.com@evil.com/"));
    assert!(!url_allowed("https://evil.com/speed.cloudflare.com/"));
    assert!(!url_allowed("https://speed.cloudflare.com"));
    assert!(!url_allowed(""));
}

#[test]
fn chunk_grows_with_speed_within_limits() {
    let t = |bytes, secs| Transfer {
        bytes,
        secs,
        completed: true,
    };
    assert_eq!(next_chunk(&t(MB, 1.0)), 2 * MB);
    assert_eq!(next_chunk(&t(100, 1.0)), MIN_CHUNK);
    assert_eq!(next_chunk(&t(100 * MB, 1.0)), MAX_CHUNK);
    assert_eq!(next_chunk(&t(MB, 0.0)), MAX_CHUNK);
}

#[test]
fn upload_file_choice() {
    let files: Vec<(u64, PathBuf)> = UPLOAD_SIZES
        .iter()
        .map(|s| (*s, PathBuf::from(format!("f{s}"))))
        .collect();
    assert_eq!(
        pick_upload(&files, 100).unwrap().0,
        MB,
        "nhỏ quá thì lấy file nhỏ nhất"
    );
    assert_eq!(pick_upload(&files, 5 * MB).unwrap().0, 4 * MB);
    assert_eq!(pick_upload(&files, 99 * MB).unwrap().0, 16 * MB);
    assert!(pick_upload(&[], MB).is_none());
}

#[test]
fn upload_files_are_created_random_and_removed() {
    let dir = TestDir::new("netspeed-up");
    let paths: Vec<PathBuf>;
    {
        let f = UploadFiles::create_sizes(&dir.path, &[1000, 70_000]).unwrap();
        paths = f.files.iter().map(|(_, p)| p.clone()).collect();
        let a = std::fs::read(&paths[0]).unwrap();
        let b = std::fs::read(&paths[1]).unwrap();
        assert_eq!(a.len(), 1000);
        assert_eq!(b.len(), 70_000);
        let zeros = b.iter().filter(|x| **x == 0).count();
        assert!(zeros < 2_000, "nội dung không phải toàn số 0");
    }
    assert!(paths.iter().all(|p| !p.exists()), "bỏ đi là xóa file tạm");
}

#[test]
fn log_line_mentions_numbers() {
    let r = sample_result();
    let line = log_line(&r);
    assert!(line.contains("ping 12,0 ms"), "{line}");
    assert!(line.contains("tải về 95,3 Mbps"), "{line}");
    assert!(line.contains("tải lên 42,1 Mbps"), "{line}");
}

fn sample_result() -> SpeedResult {
    SpeedResult {
        ping_ms: 12.0,
        jitter_ms: 2.0,
        download_mbps: 95.3,
        upload_mbps: 42.1,
        server: "Cloudflare, Hà Nội (HAN)".into(),
        download_bytes: 120 * MB,
        upload_bytes: 50 * MB,
        rating: rating(95.3).into(),
    }
}

// ---------------------------------------------------------------- curl

fn out(code: i32, stdout: &str) -> ProcessOutput {
    ProcessOutput {
        exit_code: code,
        output: stdout.into(),
        error: "lỗi curl".into(),
        timed_out: false,
    }
}

fn probe(result: Result<ProcessOutput, Error>) -> (CurlProbe, std::sync::Arc<FakeProcessRunner>) {
    // FakeProcessRunner không Clone: bọc Arc để test đọc lại lời gọi.
    struct Shared(std::sync::Arc<FakeProcessRunner>);
    impl crate::system::ProcessRunner for Shared {
        fn run(
            &self,
            p: &str,
            a: &[&str],
            t: std::time::Duration,
            c: &CancelToken,
        ) -> Result<ProcessOutput, Error> {
            self.0.run(p, a, t, c)
        }
        fn run_in(
            &self,
            p: &str,
            a: &[&str],
            d: &Path,
            t: std::time::Duration,
            c: &CancelToken,
        ) -> Result<ProcessOutput, Error> {
            self.0.run_in(p, a, d, t, c)
        }
    }
    let fake = std::sync::Arc::new(FakeProcessRunner::returning(result));
    (
        CurlProbe {
            runner: Box::new(Shared(fake.clone())),
            curl: PathBuf::from("curl.exe"),
        },
        fake,
    )
}

#[test]
fn stats_line_is_parsed() {
    let s = parse_stats(
        "HTTP/1.1 200 OK\r\ncf-ray: x-HAN\r\n\r\n\nPCTOOL 200 25000000 0 2.500 0.010 0.022\n",
    )
    .unwrap();
    assert_eq!(s.http_code, 200);
    assert_eq!(s.size_download, 25_000_000);
    assert_eq!(s.time_total, 2.5);
    assert_eq!(s.time_connect, 0.022);
    assert!(parse_stats("PCTOOL 200 1 2").is_none());
    assert!(parse_stats("không có gì").is_none());
    assert!(parse_stats("PCTOOL 200 -5 0 1 0 0").is_none());
    let comma = parse_stats("PCTOOL 200 10 0 1,5 0,0 0,1").unwrap();
    assert_eq!(comma.time_total, 1.5);
}

#[test]
fn colo_from_headers() {
    assert_eq!(
        parse_colo("cf-meta-colo: SGN\r\ncf-ray: 1-HAN"),
        Some("SGN".into())
    );
    assert_eq!(
        parse_colo("CF-RAY: 8a1b2c3d4e5f-HAN\r\n"),
        Some("HAN".into())
    );
    assert_eq!(parse_colo("cf-ray: abc-<script>"), None);
    assert_eq!(parse_colo("server: cloudflare"), None);
}

#[test]
fn curl_args_are_https_only_limited_and_no_shell() {
    let a = curl::download_args(2 * MB, 7);
    let pos = |k: &str| a.iter().position(|x| x == k).unwrap();
    assert_eq!(a[pos("--proto") + 1], "=https");
    assert_eq!(a[pos("--max-redirs") + 1], "0");
    assert_eq!(a[pos("--max-time") + 1], "7");
    assert_eq!(
        a.last().unwrap(),
        "https://speed.cloudflare.com/__down?bytes=2000000"
    );
    assert_eq!(
        curl::download_args(1, 0)[pos("--max-time") + 1],
        "1",
        "ít nhất 1 giây"
    );

    let up = curl::upload_args(Path::new(r"C:\x\tai-len.bin"), 5);
    assert_eq!(up.last().unwrap(), UP_URL);
    assert!(up.contains(&r"@C:\x\tai-len.bin".to_string()));

    let p = curl::ping_args();
    assert!(p.contains(&"--dump-header".to_string()));
    assert_eq!(
        p.last().unwrap(),
        "https://speed.cloudflare.com/__down?bytes=0"
    );
}

#[test]
fn curl_ping_reads_rtt_and_colo() {
    let (p, fake) = probe(Ok(out(
        0,
        "HTTP/1.1 200 OK\r\ncf-ray: 8a1b-HAN\r\n\r\n\nPCTOOL 200 0 0 0.05 0.010 0.025\n",
    )));
    let s = p.ping(&CancelToken::new()).unwrap();
    assert!((s.rtt_ms - 15.0).abs() < 1e-9);
    assert_eq!(s.colo.as_deref(), Some("HAN"));
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].program, "curl.exe");
}

#[test]
fn curl_download_ok_and_timeout_partial() {
    let (p, _) = probe(Ok(out(0, "\nPCTOOL 200 2000000 0 0.5 0 0.01\n")));
    let t = p.download(2 * MB, 10, &CancelToken::new()).unwrap();
    assert_eq!(
        t,
        Transfer {
            bytes: 2 * MB,
            secs: 0.5,
            completed: true
        }
    );

    let (p, _) = probe(Ok(out(28, "\nPCTOOL 200 400000 0 2.0 0 0.01\n")));
    let t = p.download(25 * MB, 2, &CancelToken::new()).unwrap();
    assert_eq!(t.bytes, 400_000);
    assert!(!t.completed);

    let (p, _) = probe(Ok(out(28, "\nPCTOOL 000 0 0 5.0 0 0\n")));
    assert!(
        p.download(MB, 5, &CancelToken::new()).is_err(),
        "hết giờ mà không nhận gì: lỗi"
    );
}

#[test]
fn curl_errors_are_readable() {
    let (p, _) = probe(Ok(out(6, "\nPCTOOL 000 0 0 0 0 0\n")));
    let e = p.download(MB, 5, &CancelToken::new()).unwrap_err();
    assert!(e.to_string().contains("DNS"), "{e}");

    let (p, _) = probe(Ok(out(0, "\nPCTOOL 403 0 0 0.1 0 0.01\n")));
    let e = p
        .upload(Path::new("x.bin"), 5, &CancelToken::new())
        .unwrap_err();
    assert!(e.to_string().contains("HTTP 403"), "{e}");

    let (p, _) = probe(Err(Error::Cancelled));
    assert_eq!(p.ping(&CancelToken::new()), Err(Error::Cancelled));

    let (p, _) = probe(Ok(ProcessOutput {
        exit_code: -1,
        output: String::new(),
        error: String::new(),
        timed_out: true,
    }));
    assert!(p.ping(&CancelToken::new()).is_err());
}

#[test]
fn curl_upload_counts_uploaded_bytes() {
    let (p, fake) = probe(Ok(out(0, "\nPCTOOL 200 0 4000000 1.0 0 0.01\n")));
    let t = p
        .upload(Path::new("x.bin"), 9, &CancelToken::new())
        .unwrap();
    assert_eq!(t.bytes, 4 * MB);
    assert!(t.completed);
    let args = &fake.calls()[0].args;
    assert!(args.contains(&"@x.bin".to_string()));
}

// ---------------------------------------------------------------- Cả lần đo (máy chủ giả)

/// Máy chủ giả: mạng 80 Mbps tải về (10 MB/giây), 40 Mbps tải lên (5 MB/giây), ping 10-14 ms.
struct FakeNet {
    pings: Mutex<Vec<Result<PingSample, Error>>>,
    down_bps: f64,
    up_bps: f64,
    fail_down: Option<Error>,
    calls: AtomicUsize,
    cancel_after: Option<(usize, CancelToken)>,
}

impl FakeNet {
    fn good() -> Self {
        let pings = [12.0, 10.0, 14.0, 11.0, 13.0, 12.0, 300.0, 12.0, 11.0, 13.0]
            .iter()
            .map(|ms| {
                Ok(PingSample {
                    rtt_ms: *ms,
                    colo: Some("HAN".into()),
                })
            })
            .collect();
        Self {
            pings: Mutex::new(pings),
            down_bps: 10.0 * MB as f64,
            up_bps: 5.0 * MB as f64,
            fail_down: None,
            calls: AtomicUsize::new(0),
            cancel_after: None,
        }
    }

    fn tick(&self) {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some((after, c)) = &self.cancel_after {
            if n >= *after {
                c.cancel();
            }
        }
    }

    fn transfer(bytes: u64, bps: f64, max_secs: u64) -> Transfer {
        let need = bytes as f64 / bps;
        if need <= max_secs as f64 {
            Transfer {
                bytes,
                secs: need,
                completed: true,
            }
        } else {
            Transfer {
                bytes: (bps * max_secs as f64) as u64,
                secs: max_secs as f64,
                completed: false,
            }
        }
    }
}

impl SpeedProbe for FakeNet {
    fn ping(&self, cancel: &CancelToken) -> Result<PingSample, Error> {
        cancel.check()?;
        self.tick();
        let mut p = self.pings.lock().unwrap();
        if p.is_empty() {
            return Ok(PingSample {
                rtt_ms: 12.0,
                colo: None,
            });
        }
        p.remove(0)
    }

    fn download(&self, bytes: u64, max_secs: u64, cancel: &CancelToken) -> Result<Transfer, Error> {
        cancel.check()?;
        self.tick();
        if let Some(e) = &self.fail_down {
            return Err(e.clone());
        }
        // 4 luồng chia nhau đường truyền.
        Ok(Self::transfer(bytes, self.down_bps / 4.0, max_secs))
    }

    fn upload(&self, file: &Path, max_secs: u64, cancel: &CancelToken) -> Result<Transfer, Error> {
        cancel.check()?;
        self.tick();
        let size: u64 = file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .trim_start_matches('f')
            .parse()
            .unwrap();
        Ok(Self::transfer(size, self.up_bps / 4.0, max_secs))
    }
}

fn fake_uploads() -> Vec<(u64, PathBuf)> {
    UPLOAD_SIZES
        .iter()
        .map(|s| (*s, PathBuf::from(format!("f{s}"))))
        .collect()
}

#[test]
fn full_test_with_fake_network() {
    let net = FakeNet::good();
    let mut lines = Vec::new();
    let r = run_test(
        &net,
        &SpeedConfig::default(),
        &fake_uploads(),
        &mut |l| lines.push(l.to_string()),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(r.ping_ms, 12.0, "lần 300 ms bất thường bị bỏ qua");
    assert!((r.download_mbps - 80.0).abs() < 1.0, "{}", r.download_mbps);
    assert!((r.upload_mbps - 40.0).abs() < 2.0, "{}", r.upload_mbps);
    assert_eq!(r.server, "Cloudflare, Hà Nội (HAN)");
    assert!(r.rating.starts_with("Tốt"));
    assert!(r.download_bytes <= 110 * MB, "khoảng 10 giây × 10 MB/giây");
    assert!(lines.iter().any(|l| l.contains("Đang đo ping")));
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Đang đo tải về:") && l.contains("Mbps"))
    );
    assert!(lines.iter().any(|l| l.contains("Đang đo tải lên:")));
    assert_eq!(lines.last().unwrap(), "Đo xong. 100%");
}

#[test]
fn data_cap_stops_very_fast_network() {
    let mut net = FakeNet::good();
    net.down_bps = 1e12; // mạng "vô hạn"
    let cfg = SpeedConfig {
        max_phase_bytes: 100 * MB,
        ..SpeedConfig::default()
    };
    let r = run_test(
        &net,
        &cfg,
        &fake_uploads(),
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap();
    // Mỗi luồng có thể đang giữa một gói khi chạm giới hạn: cho dư 4 gói.
    assert!(
        r.download_bytes <= 100 * MB + 4 * MAX_CHUNK,
        "{}",
        r.download_bytes
    );
}

#[test]
fn no_internet_reports_clearly_and_stops_early() {
    let net = FakeNet::good();
    *net.pings.lock().unwrap() = (0..10).map(|_| Err(curl::curl_error(6, ""))).collect();
    let e = run_test(
        &net,
        &SpeedConfig::default(),
        &fake_uploads(),
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(e.to_string().starts_with(NO_SERVER), "{e}");
    assert!(e.to_string().contains("DNS"), "{e}");
    assert_eq!(
        net.calls.load(Ordering::SeqCst),
        2,
        "lỗi 2 lần đầu thì dừng sớm"
    );
}

#[test]
fn some_ping_failures_are_ignored() {
    let net = FakeNet::good();
    net.pings.lock().unwrap()[0] = Err(Error::other("rớt gói"));
    let r = run_test(
        &net,
        &SpeedConfig::default(),
        &fake_uploads(),
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap();
    assert!(r.ping_ms > 0.0);
}

#[test]
fn download_failure_is_an_error_not_zero() {
    let mut net = FakeNet::good();
    net.fail_down = Some(curl::curl_error(7, ""));
    let e = run_test(
        &net,
        &SpeedConfig::default(),
        &fake_uploads(),
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(e.to_string().starts_with(NO_SERVER), "{e}");
}

#[test]
fn cancel_stops_without_result() {
    let cancel = CancelToken::new();
    let mut net = FakeNet::good();
    net.cancel_after = Some((14, cancel.clone()));
    let r = run_test(
        &net,
        &SpeedConfig::default(),
        &fake_uploads(),
        &mut |_| {},
        &cancel,
    );
    assert_eq!(r, Err(Error::Cancelled));
    assert!(
        net.calls.load(Ordering::SeqCst) < 30,
        "dừng ngay, không đo tiếp"
    );
}

#[test]
fn zero_time_transfers_do_not_loop_forever() {
    struct Instant;
    impl SpeedProbe for Instant {
        fn ping(&self, _: &CancelToken) -> Result<PingSample, Error> {
            Ok(PingSample {
                rtt_ms: 1.0,
                colo: None,
            })
        }
        fn download(&self, _: u64, _: u64, _: &CancelToken) -> Result<Transfer, Error> {
            Ok(Transfer {
                bytes: 0,
                secs: 0.0,
                completed: true,
            })
        }
        fn upload(&self, _: &Path, _: u64, _: &CancelToken) -> Result<Transfer, Error> {
            Ok(Transfer {
                bytes: 0,
                secs: 0.0,
                completed: true,
            })
        }
    }
    let e = run_test(
        &Instant,
        &SpeedConfig::default(),
        &fake_uploads(),
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(e.to_string().contains("Không đo được tốc độ tải về"), "{e}");
}

// ---------------------------------------------------------------- Lịch sử

fn entry(n: u32) -> HistoryEntry {
    HistoryEntry {
        when: format!("30/11/2026 10:{n:02}"),
        ping_ms: 10.0,
        jitter_ms: 1.0,
        download_mbps: n as f64,
        upload_mbps: 5.0,
        server: "Cloudflare".into(),
    }
}

#[test]
fn history_keeps_newest_ten_and_backups() {
    let dir = TestDir::new("netspeed-hist");
    let store = HistoryStore::new(dir.join("netspeed-history.json"));
    assert!(store.load().is_empty());
    for n in 0..12 {
        store.add(entry(n)).unwrap();
    }
    let list = store.load();
    assert_eq!(list.len(), history::MAX_ENTRIES);
    assert_eq!(list[0].download_mbps, 11.0, "mới nhất trước");
    assert_eq!(list[9].download_mbps, 2.0);
    assert!(dir.join("netspeed-history.json.bak1").exists());
    assert!(dir.join("netspeed-history.json.bak3").exists());
    assert!(!dir.join("netspeed-history.json.bak4").exists());
    assert!(!dir.join("netspeed-history.json.tmp").exists());
}

#[test]
fn broken_history_is_ignored() {
    let dir = TestDir::new("netspeed-hist-bad");
    let path = dir.join("netspeed-history.json");
    let store = HistoryStore::new(path.clone());
    std::fs::write(&path, "{ hỏng").unwrap();
    assert!(store.load().is_empty());
    std::fs::write(&path, vec![b' '; 1_000_001]).unwrap();
    assert!(store.load().is_empty(), "file quá lớn bị bỏ qua");
    std::fs::write(
        &path,
        r#"[{"when":"x","pingMs":-1,"jitterMs":0,"downloadMbps":1,"uploadMbps":1,"server":"a"}]"#,
    )
    .unwrap();
    assert!(store.load().is_empty(), "số âm bị bỏ");
    let list = store.add(entry(1)).unwrap();
    assert_eq!(list.len(), 1, "ghi đè được file hỏng");
}

#[test]
fn history_entry_from_result() {
    let e = HistoryEntry::from_result("30/11/2026 21:40".into(), &sample_result());
    assert_eq!(e.download_mbps, 95.3);
    assert_eq!(e.server, "Cloudflare, Hà Nội (HAN)");
    let json = serde_json::to_string(&e).unwrap();
    assert!(json.contains("\"downloadMbps\""), "{json}");
}
