//! Trang web các công cụ cắt/ghép video (dùng FFmpeg). PCTool chỉ MỞ trang bằng trình duyệt,
//! không tải hay chạy file nào. Chỉ nhận đúng các địa chỉ dưới đây.
//! Viết lại từ PCTool.Core/Tools/VideoToolPages.cs.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub title: &'static str,
    pub url: &'static str,
}

pub const ALL: [Page; 3] = [
    Page {
        title: "LosslessCut (trang chính thức)",
        url: "https://github.com/mifi/lossless-cut/releases",
    },
    Page {
        title: "Videomass (trang chính thức)",
        url: "https://jeanslack.github.io/Videomass/",
    },
    Page {
        title: "FFmpeg GUI Editor (CHƯA kiểm chứng)",
        url: "https://github.com/DevedevT/FFmpeg-GUI-Editor-Windows",
    },
];

pub fn is_allowed(url: Option<&str>) -> bool {
    url.is_some_and(|u| ALL.iter().any(|p| p.url == u))
}

/// Mở trang bằng `opener` (ví dụ `installer::browser::open_in_browser`). Địa chỉ lạ bị từ chối.
pub fn open(url: &str, opener: impl FnOnce(&str)) -> Result<(), String> {
    if !is_allowed(Some(url)) {
        return Err("Chỉ mở các trang đã định sẵn.".into());
    }
    opener(url);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fixed_https_urls() {
        // Giống VideoToolPages_OnlyFixedHttpsUrls (C#).
        assert!(ALL.iter().all(|p| p.url.starts_with("https://")));
        assert!(is_allowed(Some(ALL[0].url)));
        assert!(!is_allowed(Some("https://evil.example/x")));
        assert!(!is_allowed(None));
        let mut opened = false;
        assert!(open("https://evil.example/x", |_| opened = true).is_err());
        assert!(!opened);
        assert!(open(ALL[1].url, |_| opened = true).is_ok());
        assert!(opened);
        assert!(ALL.iter().any(|p| p.title.contains("CHƯA kiểm chứng")));
    }
}
