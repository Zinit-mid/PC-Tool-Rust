//! Đo thật với speed.cloudflare.com bằng curl.exe của Windows. Chỉ chạy khi đặt
//! `PCTOOL_REAL_NET=1` (CI đặt biến này), vì cần Internet và tốn dữ liệu.

use super::*;
use crate::cleanup::fs_util::test_support::TestDir;

#[cfg(windows)]
#[test]
fn real_speed_test_against_cloudflare() {
    if std::env::var("PCTOOL_REAL_NET").is_err() {
        eprintln!("Bỏ qua đo mạng thật (chưa đặt PCTOOL_REAL_NET=1).");
        return;
    }
    let dir = TestDir::new("netspeed-real");
    let uploads = UploadFiles::create(&dir.path).unwrap();
    // Ngắn hơn bản thật cho CI đỡ tốn thời gian / dữ liệu.
    let cfg = SpeedConfig {
        streams: 2,
        phase_secs: 4.0,
        ping_count: 4,
        max_phase_bytes: 200 * MB,
    };
    let probe = CurlProbe::default();
    // Máy chủ có thể lỗi tạm thời: thử lại 1 lần.
    let mut last = None;
    for _ in 0..2 {
        match run_test(
            &probe,
            &cfg,
            &uploads.files,
            &mut |l| eprintln!("{l}"),
            &CancelToken::new(),
        ) {
            Ok(r) => {
                eprintln!("{}", log_line(&r));
                assert!(r.ping_ms > 0.0 && r.ping_ms < 2_000.0, "{r:?}");
                assert!(r.download_mbps > 0.0, "{r:?}");
                assert!(r.upload_mbps > 0.0, "{r:?}");
                return;
            }
            Err(e) => last = Some(e),
        }
    }
    panic!("Đo mạng thật lỗi 2 lần: {:?}", last);
}

/// Ngoài Windows chỉ kiểm tạo file tạm (không có curl.exe của Windows).
#[test]
fn upload_files_default_sizes() {
    let dir = TestDir::new("netspeed-sizes");
    let f = UploadFiles::create(&dir.path).unwrap();
    let sizes: Vec<u64> = f
        .files
        .iter()
        .map(|(_, p)| std::fs::metadata(p).unwrap().len())
        .collect();
    assert_eq!(sizes, UPLOAD_SIZES.to_vec());
}
