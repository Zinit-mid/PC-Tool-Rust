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

#[derive(Deserialize, Serialize)]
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

#[derive(Deserialize)]
pub(super) struct BackupIndex {
    pub schema_version: u32,
    pub repository_id: u64,
    pub repository: String,
    pub release: BackupReleaseIdentity,
    pub assets: Vec<SavedAsset>,
}

#[derive(Deserialize)]
pub(super) struct BackupReleaseIdentity {
    pub id: u64,
    pub tag_name: String,
}

impl BackupIndex {
    pub fn parse(data: &[u8]) -> Result<Self, Error> {
        let index: Self = serde_json::from_slice(data)
            .map_err(|_| Error::other("Manifest không đúng định dạng bản sao Release."))?;
        if index.schema_version != 1
            || index.repository_id == 0
            || index.release.id == 0
            || index.repository.is_empty()
            || index.release.tag_name.is_empty()
            || index.assets.len() > 10000
        {
            return Err(Error::other(
                "Manifest thiếu thông tin hoặc không đúng phiên bản hỗ trợ.",
            ));
        }
        let mut ids = std::collections::HashSet::new();
        for asset in &index.assets {
            if asset.remote_id == 0
                || !ids.insert(asset.remote_id)
                || asset.path != format!("asset-{}.bin", asset.remote_id)
                || asset.sha256.len() != 64
                || !asset.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(Error::other(
                    "Manifest có ID, đường dẫn hoặc SHA-256 của tệp không hợp lệ.",
                ));
            }
        }
        Ok(index)
    }
}

#[cfg(windows)]
#[derive(Serialize)]
pub struct BackupVerification {
    pub repository: String,
    pub tag: String,
    pub rows: Vec<BackupFileVerification>,
    pub verified: usize,
}

#[cfg(windows)]
#[derive(Serialize)]
pub struct BackupFileVerification {
    pub name: String,
    pub path: String,
    pub state: &'static str,
}

#[cfg(windows)]
#[derive(Serialize)]
pub struct BackupRecovery {
    pub path: String,
    pub files: usize,
    pub renamed: usize,
}

pub(super) fn recovery_names(assets: &[SavedAsset]) -> Vec<String> {
    let mut used: std::collections::HashSet<_> = assets
        .iter()
        .map(|asset| asset.path.to_lowercase())
        .collect();
    assets
        .iter()
        .map(|asset| {
            if is_windows_filename(&asset.original_name)
                && used.insert(asset.original_name.to_lowercase())
            {
                asset.original_name.clone()
            } else {
                asset.path.clone()
            }
        })
        .collect()
}

fn is_windows_filename(name: &str) -> bool {
    if name.is_empty()
        || name.encode_utf16().count() > 150
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|ch| ch.is_control() || "<>:\"/\\|?*".contains(ch))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_lowercase();
    if matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) {
        return false;
    }
    !stem
        .strip_prefix("com")
        .or_else(|| stem.strip_prefix("lpt"))
        .is_some_and(|port| {
            matches!(
                port,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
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
    fn rejects_traversal_repeated_ids_and_invalid_checksum_in_manifest() {
        let valid = serde_json::json!({
            "schema_version": 1, "repository_id": 10, "repository": "owner/repo",
            "release": {"id": 20, "tag_name": "v1"},
            "assets": [{
                "remote_id": 42, "path": "asset-42.bin", "original_name": "file.exe",
                "size": 11, "sha256": "f".repeat(64), "github_digest_verified": false
            }]
        });
        let index = BackupIndex::parse(&serde_json::to_vec(&valid).unwrap()).unwrap();
        assert_eq!(index.repository, "owner/repo");
        assert_eq!(index.release.tag_name, "v1");
        let mut invalid = valid.clone();
        invalid["assets"][0]["path"] = "../asset-42.bin".into();
        assert!(BackupIndex::parse(&serde_json::to_vec(&invalid).unwrap()).is_err());
        let mut invalid = valid.clone();
        invalid["assets"][0]["sha256"] = "XYZ".into();
        assert!(BackupIndex::parse(&serde_json::to_vec(&invalid).unwrap()).is_err());
        let mut invalid = valid.clone();
        invalid["assets"]
            .as_array_mut()
            .unwrap()
            .push(valid["assets"][0].clone());
        assert!(BackupIndex::parse(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }

    #[test]
    fn original_names_are_restored_without_aliases_or_traversal() {
        let entries: Vec<_> = [
            "Setup.exe",
            "setup.EXE",
            "../bad",
            "LPT¹.zip",
            "asset-6.bin",
            "pkg.tar.gz",
            "NUL.txt",
            "d.exe ",
        ]
        .iter()
        .enumerate()
        .map(|(position, name)| {
            let id = position + 1;
            SavedAsset {
                remote_id: id as u64,
                original_name: (*name).into(),
                path: format!("asset-{id}.bin"),
                size: 0,
                sha256: "0".repeat(64),
                github_digest_verified: false,
            }
        })
        .collect();
        assert_eq!(
            recovery_names(&entries),
            [
                "Setup.exe",
                "asset-2.bin",
                "asset-3.bin",
                "asset-4.bin",
                "asset-5.bin",
                "pkg.tar.gz",
                "asset-7.bin",
                "asset-8.bin"
            ]
        );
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
