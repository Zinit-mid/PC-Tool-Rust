//! Báo cáo giữ bản phát hành theo thời điểm công bố và bằng chứng bảo vệ.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::{ReleaseAsset, Repository};
use crate::hardware::parse_iso8601;

#[derive(Clone, Deserialize)]
pub struct ReleasePreviewOptions {
    pub days: u16,
    pub keep_stable: usize,
    pub keep_prerelease: usize,
    #[serde(default)]
    pub keep_recent: bool,
    pub pinned: String,
}

#[derive(Deserialize)]
pub(super) struct Release {
    pub id: u64,
    pub(super) tag_name: String,
    name: Option<String>,
    draft: bool,
    prerelease: bool,
    published_at: Option<String>,
    assets: Option<Vec<ReleaseAsset>>,
}

#[derive(Serialize)]
pub struct ReleasePreview {
    repository: String,
    review_count: usize,
    review_bytes: Option<u64>,
    entries: Vec<ReleaseDecision>,
}

#[derive(Serialize)]
struct ReleaseDecision {
    id: String,
    tag: String,
    name: Option<String>,
    published_at: Option<String>,
    channel: &'static str,
    bytes: Option<u64>,
    reason: &'static str,
    assets: Option<Vec<ReleaseAsset>>,
    review: bool,
    can_remove_release: bool,
}

pub(super) fn protected_asset(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("checksum")
        || name.contains("sha256")
        || name.contains("installer")
        || name.contains("updater")
        || name.ends_with(".json")
        || name.ends_with(".sig")
        || name.ends_with(".asc")
        || name.ends_with(".exe")
        || name.ends_with(".msi")
        || name.ends_with(".appinstaller")
        || name.ends_with(".msix")
        || name.ends_with(".msixbundle")
}

#[cfg(windows)]
impl ReleasePreview {
    pub(super) fn allows_review(&self, id: u64) -> bool {
        let id = id.to_string();
        self.entries
            .iter()
            .any(|entry| entry.id == id && entry.review)
    }
}

#[cfg(any(windows, test))]
pub(super) fn safe_auxiliary_asset(name: &str, downloads: Option<u64>) -> bool {
    let name = name.to_ascii_lowercase();
    downloads == Some(0)
        && !protected_asset(&name)
        && !["manifest", "update", "signature", "changelog", "sums"]
            .iter()
            .any(|part| name.contains(part))
        && [".log", ".txt"]
            .iter()
            .any(|extension| name.ends_with(extension))
}

pub(super) fn allows_installer_cleanup(policy: &ReleasePreviewOptions) -> bool {
    policy.keep_recent && matches!(policy.keep_stable, 5 | 10)
}

pub(super) fn protected_release_attachment(name: &str, installer_cleanup: bool) -> bool {
    if !installer_cleanup {
        return protected_asset(name);
    }
    let name = name.to_ascii_lowercase();
    name.contains("updater")
        || name.contains("manifest")
        || name.ends_with(".json")
        || name.ends_with(".appinstaller")
}

pub(super) fn safe_release_attachment(
    asset: &ReleaseAsset,
    after_backup: bool,
    installer_cleanup: bool,
) -> bool {
    let count = asset
        .download_count
        .filter(|count| *count <= u64::from(after_backup))
        .map(|_| 0);
    asset.id > 0
        && asset.size.is_some()
        && (if installer_cleanup {
            !protected_release_attachment(&asset.name, true)
        } else {
            safe_auxiliary_asset(&asset.name, count)
        })
        && asset
            .digest
            .as_deref()
            .and_then(crate::update::parse_sha256)
            .is_some()
}

pub(super) fn preview(
    repo: &Repository,
    policy: &ReleasePreviewOptions,
    cutoff: i64,
    latest_id: Option<u64>,
    pinned: &HashSet<u64>,
    mut releases: Vec<Release>,
) -> ReleasePreview {
    let latest_id = latest_id.filter(|id| {
        releases
            .iter()
            .any(|release| release.id == *id && !release.draft && !release.prerelease)
    });
    releases.sort_by_cached_key(|release| std::cmp::Reverse((published_at(release), release.id)));
    let tool_pc = repo.id == 1475623873
        || repo.full_name.split_once('/').is_some_and(|(owner, name)| {
            owner.eq_ignore_ascii_case(crate::update::OWNER)
                && name.eq_ignore_ascii_case(crate::update::REPO)
        });
    let installer_cleanup = allows_installer_cleanup(policy);
    let mut published_seen = 0;
    let mut stable_seen = 0;
    let mut prerelease_seen = 0;
    let mut review_count = 0;
    let mut review_bytes = Some(0u64);
    let mut classified = Vec::with_capacity(releases.len());
    for release in releases {
        let published = published_at(&release);
        if published.is_some() && !release.draft {
            published_seen += 1;
        }
        let (channel, retain_in_channel) = if release.draft {
            ("Bản nháp", false)
        } else if release.prerelease {
            if published.is_some() {
                prerelease_seen += 1;
            }
            (
                "Bản thử nghiệm",
                published.is_some() && prerelease_seen <= policy.keep_prerelease,
            )
        } else {
            if published.is_some() {
                stable_seen += 1;
            }
            (
                "Bản ổn định",
                published.is_some() && stable_seen <= policy.keep_stable.max(1),
            )
        };
        let retain = if policy.keep_recent {
            published.is_some() && published_seen <= policy.keep_stable.max(1)
        } else {
            retain_in_channel
        };
        let bytes = release.assets.as_ref().and_then(|assets| {
            assets
                .iter()
                .try_fold(0u64, |total, asset| total.checked_add(asset.size?))
        });
        let reason = if repo.archived {
            Some("Giữ vì kho mã đã lưu trữ")
        } else if tool_pc {
            Some("Giữ để bảo vệ bộ cài, updater và bản quay lui của PC Tool")
        } else if pinned.contains(&release.id) {
            Some("Giữ theo ID được ghim")
        } else if latest_id == Some(release.id) {
            Some("Giữ bản Latest do GitHub xác nhận")
        } else if release.draft {
            Some("Giữ bản nháp")
        } else if retain {
            Some(if policy.keep_recent {
                "Giữ trong nhóm bản phát hành mới nhất"
            } else {
                "Giữ theo số bản mới nhất của kênh"
            })
        } else if latest_id.is_none() {
            Some("Giữ vì chưa xác minh được bản Latest")
        } else if published.is_none() || release.assets.is_none() {
            Some("Giữ vì thiếu thời điểm công bố hoặc danh sách tệp")
        } else if release.assets.as_ref().is_some_and(|assets| {
            assets
                .iter()
                .any(|asset| protected_release_attachment(&asset.name, installer_cleanup))
        }) {
            Some(if installer_cleanup {
                "Giữ vì có tệp cấu hình hoặc manifest cập nhật"
            } else {
                "Giữ vì có tệp bộ cài, manifest, chữ ký hoặc checksum"
            })
        } else if !policy.keep_recent && published.is_some_and(|date| date >= cutoff) {
            Some("Giữ theo ngưỡng tuổi đã chọn")
        } else {
            None
        };
        if reason.is_none() {
            review_count += 1;
            review_bytes = review_bytes
                .zip(bytes)
                .and_then(|(total, size)| total.checked_add(size));
        }
        let can_remove_release = reason.is_none()
            && release.assets.as_ref().is_some_and(|assets| {
                assets
                    .iter()
                    .all(|asset| safe_release_attachment(asset, false, installer_cleanup))
            });
        classified.push((
            reason.is_none(),
            ReleaseDecision {
                id: release.id.to_string(),
                tag: release.tag_name,
                name: release.name,
                published_at: release.published_at,
                channel,
                bytes,
                reason: reason.unwrap_or(
                    "Cần xác minh updater, nhu cầu quay lui và sao lưu trước khi cân nhắc xóa",
                ),
                assets: release.assets,
                review: reason.is_none(),
                can_remove_release,
            },
        ));
    }
    classified.sort_by_key(|(review, _)| !*review);
    ReleasePreview {
        repository: repo.full_name.clone(),
        review_count,
        review_bytes,
        entries: classified.into_iter().map(|(_, entry)| entry).collect(),
    }
}

fn published_at(release: &Release) -> Option<i64> {
    release.published_at.as_deref().and_then(parse_iso8601)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(id: u64, date: &str, prerelease: bool, asset: &str) -> Release {
        serde_json::from_value(serde_json::json!({
            "id": id, "tag_name": format!("v{id}"), "draft": false, "prerelease": prerelease,
            "published_at": date, "assets": [{ "id": id, "name": asset, "size": 10 }],
        }))
        .unwrap()
    }

    fn repo(id: u64) -> Repository {
        serde_json::from_value(serde_json::json!({
            "id": id, "full_name": "owner/repo", "default_branch": "main",
            "archived": false, "private": false
        }))
        .unwrap()
    }

    fn policy() -> ReleasePreviewOptions {
        ReleasePreviewOptions {
            days: 90,
            keep_stable: 1,
            keep_prerelease: 1,
            keep_recent: false,
            pinned: String::new(),
        }
    }

    #[test]
    fn keeps_protected_or_downloaded_assets() {
        assert!(safe_auxiliary_asset("job.log", Some(0)));
        for name in [
            "SHA256SUMS.txt",
            "update.txt",
            "release-manifest.txt",
            "app.zip",
            "installer.txt",
        ] {
            assert!(!safe_auxiliary_asset(name, Some(0)));
        }
        assert!(!safe_auxiliary_asset("job.log", Some(1)));
        assert!(!safe_auxiliary_asset("job.log", None));
    }

    #[test]
    fn whole_release_requires_an_unused_verified_auxiliary_file() {
        let asset = |name: &str, count: u64, digest: Option<String>| -> ReleaseAsset {
            serde_json::from_value(serde_json::json!({
                "id": 1, "name": name, "size": 2, "download_count": count, "digest": digest,
            }))
            .unwrap()
        };
        let hash = format!("sha256:{}", "a".repeat(64));
        assert!(safe_release_attachment(
            &asset("build.log", 0, Some(hash.clone())),
            false,
            false
        ));
        assert!(!safe_release_attachment(
            &asset("build.log", 1, Some(hash.clone())),
            false,
            false
        ));
        assert!(safe_release_attachment(
            &asset("build.log", 1, Some(hash.clone())),
            true,
            false
        ));
        assert!(!safe_release_attachment(
            &asset("build.log", 2, Some(hash.clone())),
            true,
            false
        ));
        assert!(!safe_release_attachment(
            &asset("setup.exe", 0, Some(hash)),
            false,
            false
        ));
        assert!(!safe_release_attachment(
            &asset("build.log", 0, None),
            false,
            false
        ));
    }

    #[test]
    fn installer_cleanup_works_across_repositories_and_keeps_latest_releases() {
        fn viet_hoa_releases() -> Vec<Release> {
            (1..=26)
                .map(|id| {
                    serde_json::from_value(serde_json::json!({
                        "id": id, "tag_name": format!("v0.6.{id}"), "draft": false, "prerelease": false,
                        "published_at": format!("2025-01-{id:02}T00:00:00Z"),
                        "assets": (["VietHoa.exe".to_owned(), format!("VietHoa_0.6.{id}.zip"),
                            "mpv-runtime.zip".into(), "mpv-runtime.zip.sha256".into()]
                            .into_iter().enumerate().map(|(index, name)| serde_json::json!({
                                "id": index + 1, "name": name, "size": 10, "download_count": 2,
                                "digest": format!("sha256:{}", "a".repeat(64)),
                            })).collect::<Vec<_>>())
                    }))
                    .unwrap()
                })
                .collect()
        }
        let mut viet_hoa = repo(1469353115);
        viet_hoa.full_name = "Zinit-mid/Viet-hoa".into();
        let mut options = policy();
        options.keep_recent = true;
        for (keep, expected) in [(5, 21), (10, 16)] {
            options.keep_stable = keep;
            let report = preview(
                &viet_hoa,
                &options,
                0,
                Some(26),
                &HashSet::new(),
                viet_hoa_releases(),
            );
            assert_eq!(
                report
                    .entries
                    .iter()
                    .filter(|entry| entry.can_remove_release)
                    .count(),
                expected
            );
            assert!(
                report
                    .entries
                    .iter()
                    .filter(|entry| entry.can_remove_release)
                    .all(|entry| entry.id.parse::<usize>().unwrap() <= 26 - keep)
            );
        }
        for (id, name, expected) in [
            (1, "owner/another-repo", 16),
            (1475623873, "Zinit-mid/PC-Tool-Rust", 0),
        ] {
            let mut other = repo(id);
            other.full_name = name.into();
            let report = preview(
                &other,
                &options,
                0,
                Some(26),
                &HashSet::new(),
                viet_hoa_releases(),
            );
            assert_eq!(
                report
                    .entries
                    .iter()
                    .filter(|entry| entry.can_remove_release)
                    .count(),
                expected
            );
        }
        assert!(!protected_release_attachment("OtherSetup.msi", true));
        assert!(protected_release_attachment("latest.json", true));
        assert!(protected_release_attachment(
            "production.appinstaller",
            true
        ));
        assert!(protected_release_attachment("OtherSetup.msi", false));
    }

    #[test]
    fn keeps_latest_and_each_channel_using_publish_date() {
        let releases = vec![
            release(99, "2025-01-01T00:00:00Z", false, "source.tar.gz"),
            release(1, "2025-05-01T00:00:00Z", false, "source.tar.gz"),
            release(2, "2025-04-01T00:00:00Z", false, "source.tar.gz"),
            release(3, "2025-06-01T00:00:00Z", true, "source.tar.gz"),
            release(4, "2025-02-01T00:00:00Z", true, "LATEST.JSON"),
            release(5, "2025-02-01T00:00:00Z", true, "source.tar.gz"),
        ];
        let report = preview(
            &repo(1),
            &policy(),
            i64::MAX,
            Some(2),
            &HashSet::from([5]),
            releases,
        );
        assert_eq!(report.review_count, 1);
        assert_eq!(report.review_bytes, Some(10));
        assert_eq!(report.entries[0].id, "99");
        assert!(
            report
                .entries
                .iter()
                .any(|row| row.id == "2" && row.reason.contains("Latest"))
        );
        assert!(
            report
                .entries
                .iter()
                .any(|row| row.id == "4" && row.reason.contains("manifest"))
        );
    }

    #[test]
    fn keeps_newest_published_releases_together_across_channels() {
        let mut options = policy();
        options.keep_recent = true;
        options.keep_stable = 2;
        let mut draft = release(5, "2025-06-01T00:00:00Z", false, "archive.zip");
        draft.draft = true;
        let report = preview(
            &repo(1),
            &options,
            0,
            Some(3),
            &HashSet::new(),
            vec![
                release(1, "2025-01-01T00:00:00Z", true, "archive.zip"),
                release(2, "2025-02-01T00:00:00Z", false, "archive.zip"),
                release(3, "2025-03-01T00:00:00Z", false, "archive.zip"),
                release(4, "2025-04-01T00:00:00Z", true, "archive.zip"),
                draft,
            ],
        );
        let review_ids: Vec<_> = report
            .entries
            .iter()
            .filter(|entry| entry.review)
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(review_ids, ["2", "1"]);
    }

    #[test]
    fn holds_when_latest_is_unverified_or_repo_is_pc_tool() {
        for (id, latest) in [(1, None), (1, Some(200)), (1475623873, Some(2))] {
            let report = preview(
                &repo(id),
                &policy(),
                i64::MAX,
                latest,
                &HashSet::new(),
                vec![
                    release(1, "2025-01-01T00:00:00Z", false, "archive.zip"),
                    release(2, "2025-02-01T00:00:00Z", false, "archive.zip"),
                ],
            );
            assert_eq!(report.review_count, 0);
        }
    }
}
