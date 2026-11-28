//! Tìm mục sổ tay liên quan tới bằng chứng quét được. Chưa dùng cơ sở dữ liệu vector.
//! 1. Khớp nguồn lỗi + mã trước (chắc nhất).
//! 2. Trùng mã nhưng KHÁC nguồn thì KHÔNG tính (nguồn khác nhau có thể dùng cùng một số mã).
//! 3. Sau đó mới tìm theo từ khóa trong tóm tắt/trích đoạn.

use super::model::Entry;
use crate::doctor::evidence::{Evidence, normalize_code, normalize_source};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchKind {
    /// Chỉ trùng từ khóa: gợi ý, cần kiểm tra thêm.
    Keyword,
    /// Cùng nguồn và cùng mã.
    SourceAndCode,
}

impl MatchKind {
    pub fn label(self) -> &'static str {
        match self {
            MatchKind::SourceAndCode => "khớp nguồn + mã",
            MatchKind::Keyword => "chỉ khớp từ khóa",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Match<'a> {
    pub entry: &'a Entry,
    pub kind: MatchKind,
    pub score: u32,
    /// Bằng chứng nào khớp mục này.
    pub evidence_ids: Vec<String>,
}

/// Một bằng chứng khớp mục sổ tay theo kiểu nào (nếu có).
pub fn match_one(entry: &Entry, ev: &Evidence) -> Option<(MatchKind, u32)> {
    let same_source = !entry.source.trim().is_empty()
        && normalize_source(&entry.source) == normalize_source(&ev.source);
    let code = normalize_code(&ev.code);
    if same_source && entry.codes.iter().any(|c| normalize_code(c) == code) {
        return Some((MatchKind::SourceAndCode, 100));
    }
    let hay = format!("{} {} {}", ev.summary, ev.sample, ev.source).to_lowercase();
    let hits = entry
        .keywords
        .iter()
        .map(|k| k.trim().to_lowercase())
        .filter(|k| k.chars().count() >= 3 && hay.contains(k.as_str()))
        .count();
    if hits > 0 {
        return Some((MatchKind::Keyword, 10 * u32::try_from(hits).unwrap_or(1)));
    }
    None
}

/// Các mục liên quan nhất, tốt nhất trước, tối đa `limit` mục.
pub fn find<'a>(entries: &[&'a Entry], evidence: &[Evidence], limit: usize) -> Vec<Match<'a>> {
    let mut out: Vec<Match<'a>> = Vec::new();
    for &entry in entries {
        let mut best: Option<MatchKind> = None;
        let mut score = 0u32;
        let mut ids = Vec::new();
        for ev in evidence {
            if let Some((kind, s)) = match_one(entry, ev) {
                best = Some(best.map_or(kind, |b| b.max(kind)));
                // Bằng chứng nặng hơn / nhiều lần hơn thì mục liên quan quan trọng hơn.
                score += s + ev.severity as u32 * 5 + ev.count.min(20);
                ids.push(ev.id.clone());
            }
        }
        if let Some(kind) = best {
            out.push(Match {
                entry,
                kind,
                score,
                evidence_ids: ids,
            });
        }
    }
    out.sort_by(|a, b| {
        b.kind
            .cmp(&a.kind)
            .then(b.score.cmp(&a.score))
            .then(a.entry.id.cmp(&b.entry.id))
    });
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::super::model::sample;
    use super::*;
    use crate::doctor::evidence::Area;
    use crate::framework::Severity;

    fn ev(id: &str, source: &str, code: &str, sample: &str) -> Evidence {
        Evidence {
            id: id.into(),
            area: Area::Events,
            source: source.into(),
            code: code.into(),
            severity: Severity::Warning,
            count: 1,
            first_seen: None,
            last_seen: None,
            summary: String::new(),
            sample: sample.into(),
        }
    }

    fn entry(id: &str, source: &str, codes: &[&str], keywords: &[&str]) -> Entry {
        let mut e = sample(id);
        e.source = source.into();
        e.codes = codes.iter().map(|s| s.to_string()).collect();
        e.keywords = keywords.iter().map(|s| s.to_string()).collect();
        e
    }

    #[test]
    fn exact_source_and_code_matches_first() {
        let kp = entry("kp", "Microsoft-Windows-Kernel-Power", &["41"], &[]);
        let kw = entry("kw", "", &[], &["rebooted"]);
        let evs = [ev(
            "E1",
            "Microsoft-Windows-Kernel-Power",
            "41",
            "The system has rebooted",
        )];
        let m = find(&[&kw, &kp], &evs, 5);
        assert_eq!(m[0].entry.id, "kp");
        assert_eq!(m[0].kind, MatchKind::SourceAndCode);
        assert_eq!(m[0].evidence_ids, vec!["E1"]);
        assert_eq!(m[1].kind, MatchKind::Keyword);
    }

    #[test]
    fn same_code_different_source_is_not_a_match() {
        let disk = entry("disk7", "disk", &["7"], &[]);
        let evs = [ev("E1", "SomeVendorService", "7", "lỗi khác")];
        assert!(find(&[&disk], &evs, 5).is_empty());
    }

    #[test]
    fn source_prefix_and_hex_codes_are_normalized() {
        let e = entry("kp", "Kernel-Power", &["0x29"], &[]);
        assert!(
            match_one(
                &e,
                &ev("E1", "Microsoft-Windows-Kernel-Power", "0x00000029", "")
            )
            .is_some()
        );
    }

    #[test]
    fn nothing_found_gives_empty() {
        let e = entry("a", "disk", &["153"], &["retried"]);
        assert!(find(&[&e], &[ev("E1", "Other", "1", "xyz")], 5).is_empty());
    }

    #[test]
    fn short_keywords_are_ignored_and_limit_applies() {
        let e = entry("a", "", &[], &["io"]);
        assert!(find(&[&e], &[ev("E1", "X", "1", "io error")], 5).is_empty());
        let list: Vec<Entry> = (0..10)
            .map(|i| entry(&format!("k{i}"), "", &[], &["retried"]))
            .collect();
        let refs: Vec<&Entry> = list.iter().collect();
        assert_eq!(
            find(&refs, &[ev("E1", "disk", "153", "was retried")], 3).len(),
            3
        );
    }
}
