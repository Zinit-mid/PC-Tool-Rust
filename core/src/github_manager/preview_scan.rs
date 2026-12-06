//! Kiểm tra tính nhất quán của dữ liệu phân trang trước khi lập báo cáo.

use std::collections::HashSet;

const MAX_ITEMS: u64 = 10_000;
const MAX_PAGES: u32 = 100;

pub(super) struct PreviewScan<T> {
    items: Vec<T>,
    ids: HashSet<u64>,
    total: Option<u64>,
}

impl<T> Default for PreviewScan<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            ids: HashSet::new(),
            total: None,
        }
    }
}

impl<T> PreviewScan<T> {
    pub fn append(
        &mut self,
        count: u64,
        batch: Vec<T>,
        next: Option<u32>,
        id: impl Fn(&T) -> u64,
    ) -> Result<Option<u32>, &'static str> {
        if count > MAX_ITEMS {
            return Err("Dữ liệu vượt giới hạn 10.000 mục cho mỗi nhóm trong một báo cáo.");
        }
        if *self.total.get_or_insert(count) != count
            || batch.iter().any(|item| !self.ids.insert(id(item)))
        {
            return Err("Danh sách đã thay đổi trong lúc quét. Hãy quét lại.");
        }
        match (
            (self.items.len() as u64 + batch.len() as u64).cmp(&count),
            next,
        ) {
            (std::cmp::Ordering::Equal, None) => {}
            (std::cmp::Ordering::Less, Some(page)) if page <= MAX_PAGES && !batch.is_empty() => {}
            _ => return Err("GitHub chưa trả đủ dữ liệu nhất quán. Hãy quét lại."),
        }
        self.items.extend(batch);
        Ok(next)
    }

    pub fn finish(self) -> Vec<T> {
        self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_thousands_in_order() {
        let mut scan = PreviewScan::default();
        for page in 1..=30 {
            let next = (page < 30).then_some(page + 1);
            let from = u64::from((page - 1) * 100);
            assert_eq!(
                scan.append(3000, (from..from + 100).collect(), next, |item| *item),
                Ok(next)
            );
        }
        assert_eq!(scan.finish(), (0..3000).collect::<Vec<_>>());
    }

    #[test]
    fn rejects_missing_repeated_and_inconsistent_pages() {
        for (count, ids, next) in [
            (2, vec![1], None),
            (2, vec![1], Some(101)),
            (2, vec![], Some(2)),
            (2, vec![1, 1], None),
            (1, vec![1], Some(2)),
            (1, vec![1, 2], None),
            (10001, vec![1], Some(2)),
        ] {
            let mut scan = PreviewScan::default();
            assert!(scan.append(count, ids, next, |item| *item).is_err());
        }
        let mut scan = PreviewScan::default();
        assert_eq!(scan.append(2, vec![1], Some(2), |item| *item), Ok(Some(2)));
        assert!(scan.append(3, vec![2], Some(3), |item| *item).is_err());
    }
}
