//! Kiểm tra nội dung và tạo manifest cho bản sao lưu tệp đính kèm của GitHub Release.

use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

use crate::framework::{CancelToken, Error};
use crate::sha256::Sha256;

#[derive(Deserialize, Serialize)]
pub(super) struct ReleaseMetadata {
    pub id: u64,
    pub tag_name: String,
    pub name: Option<String>,
    pub body: Option<String>,
    pub draft: bool,
    pub prerelease: bool,
    pub published_at: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct AssetMetadata {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub digest: Option<String>,
}

impl AssetMetadata {
    pub fn local_name(&self) -> String {
        format!("asset-{}.bin", self.id)
    }
}

#[derive(Serialize)]
pub(super) struct SavedAsset {
    pub remote_id: u64,
    pub original_name: String,
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub github_digest_verified: bool,
}

#[derive(Serialize)]
pub(super) struct Manifest {
    pub schema_version: u32,
    pub repository_id: u64,
    pub repository: String,
    pub downloaded_at_unix: i64,
    pub release: ReleaseMetadata,
    pub assets: Vec<SavedAsset>,
    pub recovery: &'static str,
}

#[cfg(windows)]
#[derive(Serialize)]
pub struct ReleaseBackup {
    pub path: String,
    pub assets: usize,
    pub bytes: u64,
}

pub(super) fn signed_release_url(url: &str) -> bool {
    if url.len() > 8192
        || url
            .bytes()
            .any(|byte| !byte.is_ascii_graphic() || matches!(byte, b'"' | b'\\' | b'#'))
    {
        return false;
    }
    let Some((host, path)) = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    matches!(
        host,
        "release-assets.githubusercontent.com"
            | "objects.githubusercontent.com"
            | "github-releases.githubusercontent.com"
    ) && !path.is_empty()
}

pub(super) fn copy_verified(
    input: &mut impl Read,
    file: &mut impl Write,
    asset: &AssetMetadata,
    cancel: &CancelToken,
) -> Result<SavedAsset, Error> {
    let expected = asset
        .digest
        .as_deref()
        .map(|digest| {
            crate::update::parse_sha256(digest)
                .ok_or_else(|| Error::other("GitHub trả SHA-256 của tệp không hợp lệ."))
        })
        .transpose()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut size = 0u64;
    loop {
        cancel.check()?;
        let n = input
            .read(&mut buffer)
            .map_err(|_| Error::other("Kết nối tải tệp bị gián đoạn."))?;
        if n == 0 {
            break;
        }
        size = size
            .checked_add(n as u64)
            .filter(|size| *size <= asset.size)
            .ok_or_else(|| Error::other("Tệp tải lớn hơn kích thước GitHub báo."))?;
        file.write_all(&buffer[..n])
            .map_err(|error| Error::other(format!("Không ghi được bản sao: {error}")))?;
        hasher.update(&buffer[..n]);
    }
    if size != asset.size {
        return Err(Error::other(
            "Tệp tải thiếu dữ liệu so với kích thước GitHub báo.",
        ));
    }
    let sha256 = crate::sha256::to_hex(&hasher.finish()).to_ascii_lowercase();
    if expected.as_deref().is_some_and(|digest| digest != sha256) {
        return Err(Error::other("SHA-256 của tệp tải không khớp GitHub."));
    }
    Ok(SavedAsset {
        remote_id: asset.id,
        original_name: asset.name.clone(),
        path: asset.local_name(),
        size,
        sha256,
        github_digest_verified: expected.is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(size: u64, digest: Option<String>) -> AssetMetadata {
        AssetMetadata {
            id: 42,
            name: "../bad:filename.exe".into(),
            size,
            digest,
        }
    }

    #[test]
    fn hashes_streamed_bytes_and_uses_numeric_local_path() {
        let bytes = vec![b'a'; 64 * 1024 + 71];
        let expected = crate::sha256::hex_of_bytes(&bytes).to_ascii_lowercase();
        let mut output = Vec::new();
        let saved = copy_verified(
            &mut bytes.as_slice(),
            &mut output,
            &asset(bytes.len() as u64, Some(format!("sha256:{expected}"))),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(output, bytes);
        assert_eq!(saved.path, "asset-42.bin");
        assert_eq!(saved.sha256, expected);
        assert!(saved.github_digest_verified);
    }

    #[test]
    fn rejects_short_oversized_and_changed_content() {
        for (size, digest) in [(2, None), (4, None), (3, Some("a".repeat(64)))] {
            assert!(
                copy_verified(
                    &mut &b"abc"[..],
                    &mut Vec::new(),
                    &asset(size, digest),
                    &CancelToken::new()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn rejects_untrusted_redirects_and_config_injection() {
        assert!(signed_release_url(
            "https://release-assets.githubusercontent.com/path?token=opaque%2Fabc"
        ));
        for url in [
            "https://release-assets.githubusercontent.com.example.com/path",
            "https://release-assets.githubusercontent.com@attacker.com/path",
            "https://release-assets.githubusercontent.com:443/path",
            "https://release-assets.githubusercontent.com/path\"\nheader = bad",
            "http://release-assets.githubusercontent.com/path",
        ] {
            assert!(!signed_release_url(url));
        }
    }

    #[test]
    fn manifest_records_scope_and_keeps_remote_name_out_of_local_path() {
        let saved = copy_verified(
            &mut &b"abc"[..],
            &mut Vec::new(),
            &asset(3, None),
            &CancelToken::new(),
        )
        .unwrap();
        let manifest = Manifest {
            schema_version: 1,
            repository_id: 10,
            repository: "owner/repo".into(),
            downloaded_at_unix: 123,
            release: ReleaseMetadata {
                id: 123,
                tag_name: "v1".into(),
                name: None,
                body: None,
                draft: false,
                prerelease: false,
                published_at: None,
            },
            assets: vec![saved],
            recovery: "Tải lại với tên gốc",
        };
        let json = serde_json::to_value(manifest).unwrap();
        assert_eq!(json["repository_id"], 10);
        assert_eq!(json["release"]["tag_name"], "v1");
        assert_eq!(json["assets"][0]["path"], "asset-42.bin");
        assert_eq!(json["assets"][0]["original_name"], "../bad:filename.exe");
        assert_eq!(json["assets"][0]["github_digest_verified"], false);
    }

    #[test]
    fn can_cancel_before_reading() {
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(
            copy_verified(&mut &b"abc"[..], &mut Vec::new(), &asset(3, None), &cancel),
            Err(Error::Cancelled)
        ));
    }
}
