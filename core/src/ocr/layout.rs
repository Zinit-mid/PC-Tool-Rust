//! Xếp chữ theo thứ tự đọc từ vị trí trên trang: gom ký tự thành dòng, tách cột theo khe trắng
//! dọc (đọc hết cột trái rồi mới sang cột phải), nhận bảng (đọc theo hàng, ô cách nhau bằng Tab),
//! giữ số thứ tự đầu dòng của danh sách.
//!
//! Cách làm là chia trang đệ quy theo khe trắng ("XY-cut"). Đây là quy tắc ĐOÁN: trang rất phức
//! tạp (báo, tạp chí, bảng gộp ô) có thể vẫn sai thứ tự. Tọa độ: point, y hướng lên.

use super::model::{Rect, TextChar};

/// Một mẩu chữ có vị trí: một ký tự của lớp chữ, hoặc một chữ do OCR đọc được.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub text: String,
    pub rect: Rect,
    /// Trong file có dấu cách ngay trước mẩu này (dùng khi khoảng hở đo được quá hẹp).
    pub space_before: bool,
}

impl Item {
    pub fn new(text: impl Into<String>, rect: Rect) -> Self {
        Self {
            text: text.into(),
            rect,
            space_before: false,
        }
    }
}

fn is_combining(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// Đổi ký tự của lớp chữ thành mẩu chữ. Bỏ khoảng trắng (khoảng cách được dựng lại theo vị trí).
/// Dấu thanh tách rời (ký tự kết hợp) được gắn vào chữ đứng trước nó trong file, để không bị
/// xếp lệch chỗ khi sắp theo vị trí.
pub fn chars_to_items<'a>(chars: impl IntoIterator<Item = &'a TextChar>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut pending_space = false;
    for c in chars {
        if c.ch.is_whitespace() || c.ch.is_control() {
            pending_space = true;
            continue;
        }
        if is_combining(c.ch) {
            if let Some(last) = out.last_mut() {
                last.text.push(c.ch);
                last.rect = last.rect.union(&c.rect);
                continue;
            }
        }
        if c.rect.height() <= 0.0 {
            continue;
        }
        out.push(Item {
            text: c.ch.to_string(),
            rect: c.rect,
            space_before: pending_space,
        });
        pending_space = false;
    }
    out
}

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

/// Một dòng: các mẩu chữ (chỉ số) xếp từ trái sang phải.
struct Line {
    idx: Vec<usize>,
    y0: f32,
    y1: f32,
}

/// Gom các mẩu chữ thành dòng (chồng nhau theo chiều dọc từ một nửa chiều cao trở lên).
fn build_lines(items: &[&Item]) -> Vec<Line> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| items[b].rect.y1.total_cmp(&items[a].rect.y1));
    let mut lines: Vec<Line> = Vec::new();
    for i in order {
        let r = items[i].rect;
        let h = r.height().max(0.1);
        let found = lines.iter_mut().rev().take(8).find(|l| {
            let overlap = r.y1.min(l.y1) - r.y0.max(l.y0);
            overlap >= 0.5 * h.min(l.y1 - l.y0)
        });
        match found {
            Some(l) => {
                l.idx.push(i);
                l.y0 = l.y0.min(r.y0);
                l.y1 = l.y1.max(r.y1);
            }
            None => lines.push(Line {
                idx: vec![i],
                y0: r.y0,
                y1: r.y1,
            }),
        }
    }
    lines.sort_by(|a, b| b.y1.total_cmp(&a.y1));
    for l in &mut lines {
        l.idx
            .sort_by(|&a, &b| items[a].rect.x0.total_cmp(&items[b].rect.x0));
    }
    lines
}

/// Chữ của một dòng: thêm dấu cách khi có khoảng hở, Tab khi hở rất rộng.
fn line_text(items: &[&Item], idx: &[usize]) -> String {
    let lh = median(idx.iter().map(|&i| items[i].rect.height()).collect()).max(0.1);
    let mut s = String::new();
    let mut prev_x1: Option<f32> = None;
    for &i in idx {
        let it = items[i];
        if let Some(px) = prev_x1 {
            let gap = it.rect.x0 - px;
            if gap > 2.5 * lh {
                s.push('\t');
            } else if (gap > 0.25 * lh || it.space_before) && !s.ends_with(' ') {
                s.push(' ');
            }
        }
        s.push_str(it.text.trim());
        prev_x1 = Some(prev_x1.map_or(it.rect.x1, |p| p.max(it.rect.x1)));
    }
    s
}

/// Các khe trắng (đầu, cuối) khi chiếu các đoạn [a, b] lên một trục, chỉ lấy khe rộng ít nhất `min_gap`.
fn gaps(mut spans: Vec<(f32, f32)>, min_gap: f32) -> Vec<(f32, f32)> {
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut end: Option<f32> = None;
    for (a, b) in spans {
        match end {
            Some(e) if a > e => {
                if a - e >= min_gap {
                    out.push((e, a));
                }
                end = Some(b);
            }
            Some(e) => end = Some(e.max(b)),
            None => end = Some(b),
        }
    }
    out
}

/// Kết quả xét chia dọc một vùng.
enum VSplit {
    /// Các cột chữ, từ trái sang phải.
    Columns(Vec<Vec<usize>>),
    /// Bảng: các nhóm cột từ trái sang phải.
    Table(Vec<Vec<usize>>),
}

fn group_extent(items: &[&Item], g: &[usize]) -> (f32, f32) {
    let x0 = g
        .iter()
        .map(|&i| items[i].rect.x0)
        .fold(f32::INFINITY, f32::min);
    let x1 = g
        .iter()
        .map(|&i| items[i].rect.x1)
        .fold(f32::NEG_INFINITY, f32::max);
    (x0, x1)
}

fn vertical_split(items: &[&Item], h: f32) -> Option<VSplit> {
    let lines = build_lines(items);
    if lines.len() < 2 {
        return None;
    }
    let vg = gaps(
        items.iter().map(|i| (i.rect.x0, i.rect.x1)).collect(),
        (1.0 * h).max(6.0),
    );
    if vg.is_empty() {
        return None;
    }
    // Chia các mẩu chữ theo khe.
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); vg.len() + 1];
    for (i, it) in items.iter().enumerate() {
        let cx = it.rect.center().0;
        let g = vg.iter().take_while(|(a, _)| cx > *a).count();
        groups[g].push(i);
    }
    groups.retain(|g| !g.is_empty());
    if groups.len() < 2 {
        return None;
    }
    let (rx0, rx1) = group_extent(items, &(0..items.len()).collect::<Vec<_>>());
    let region_w = (rx1 - rx0).max(1.0);

    let group_of = |i: usize| groups.iter().position(|g| g.contains(&i)).unwrap_or(0);
    // Mỗi dòng có chữ ở những nhóm nào, và phần dòng trong từng nhóm rộng bao nhiêu.
    let mut multi = 0usize;
    let mut fills: Vec<Vec<f32>> = vec![Vec::new(); groups.len()];
    let widths: Vec<f32> = groups
        .iter()
        .map(|g| {
            let (a, b) = group_extent(items, g);
            (b - a).max(1.0)
        })
        .collect();
    for l in &lines {
        let mut per: Vec<(f32, f32)> = vec![(f32::INFINITY, f32::NEG_INFINITY); groups.len()];
        for &i in &l.idx {
            let g = group_of(i);
            per[g].0 = per[g].0.min(items[i].rect.x0);
            per[g].1 = per[g].1.max(items[i].rect.x1);
        }
        let used = per.iter().filter(|p| p.0.is_finite()).count();
        if used >= 2 {
            multi += 1;
        }
        for (g, p) in per.iter().enumerate() {
            if p.0.is_finite() {
                fills[g].push((p.1 - p.0) / widths[g]);
            }
        }
    }

    // Cột hẹp (dưới 15% vùng) ở bên trái chỉ có 2 nhóm: thường là số thứ tự của danh sách,
    // không tách, để số vẫn đứng đầu dòng.
    if groups.len() == 2 && widths[0] < 0.15 * region_w {
        return None;
    }

    let min_w = if groups.len() == 2 { 0.25 } else { 0.18 };
    let text_like = groups.iter().enumerate().all(|(g, _)| {
        widths[g] >= min_w * region_w && fills[g].len() >= 2 && median(fills[g].clone()) >= 0.6
    });
    if text_like {
        return Some(VSplit::Columns(groups));
    }
    let aligned = multi as f32 / lines.len() as f32;
    if aligned >= 0.5 {
        return Some(VSplit::Table(groups));
    }
    Some(VSplit::Columns(groups))
}

enum Block {
    Lines(Vec<String>),
    Table(Vec<Vec<String>>),
}

fn subset<'a>(items: &[&'a Item], idx: &[usize]) -> Vec<&'a Item> {
    idx.iter().map(|&i| items[i]).collect()
}

fn table_block(items: &[&Item], groups: &[Vec<usize>]) -> Block {
    let lines = build_lines(items);
    let group_of = |i: usize| groups.iter().position(|g| g.contains(&i)).unwrap_or(0);
    let mut rows = Vec::new();
    for l in &lines {
        let mut cells: Vec<Vec<usize>> = vec![Vec::new(); groups.len()];
        for &i in &l.idx {
            cells[group_of(i)].push(i);
        }
        let mut row: Vec<String> = cells.iter().map(|c| line_text(items, c)).collect();
        while row.last().is_some_and(|c| c.is_empty()) {
            row.pop();
        }
        if !row.is_empty() {
            rows.push(row);
        }
    }
    Block::Table(rows)
}

fn cut(items: Vec<&Item>, h: f32, depth: usize, out: &mut Vec<Block>, shape: &mut LayoutShape) {
    if items.is_empty() {
        return;
    }
    if items.len() > 1 && depth < 40 {
        // Chia ngang trước (tiêu đề, các đoạn), rồi mới chia dọc trong từng dải. Kiểm chứng trên
        // CI Windows: chia dọc trước làm tiêu đề hẹp hơn cột trái bị gộp vào cột, cả trang thành bảng.
        // Chia ngang theo khe trắng giữa các đoạn.
        let hg = gaps(
            items.iter().map(|i| (i.rect.y0, i.rect.y1)).collect(),
            (0.9 * h).max(3.0),
        );
        if !hg.is_empty() {
            let mut bands: Vec<Vec<&Item>> = vec![Vec::new(); hg.len() + 1];
            for it in &items {
                let cy = it.rect.center().1;
                // Dải 0 là dải trên cùng: số khe nằm trên mẩu chữ này = số thứ tự dải.
                let above = hg.iter().filter(|(bottom, _)| cy < *bottom).count();
                bands[above].push(*it);
            }
            bands.retain(|b| !b.is_empty());
            // Hai dải liền nhau đều chia cột giống nhau thì gộp lại, để đọc hết cột trái rồi
            // mới sang cột phải (tránh trường hợp hai cột tình cờ cùng ngắt đoạn ở một độ cao).
            let mut merged: Vec<Vec<&Item>> = Vec::new();
            for b in bands {
                if let Some(last) = merged.last_mut() {
                    let both_cols = matches!(vertical_split(last, h), Some(VSplit::Columns(_)))
                        && matches!(vertical_split(&b, h), Some(VSplit::Columns(_)));
                    if both_cols {
                        let mut u = last.clone();
                        u.extend(b.iter().copied());
                        if matches!(vertical_split(&u, h), Some(VSplit::Columns(_))) {
                            *last = u;
                            continue;
                        }
                    }
                }
                merged.push(b);
            }
            if merged.len() > 1 {
                for b in merged {
                    cut(b, h, depth + 1, out, shape);
                }
                return;
            }
        }
        match vertical_split(&items, h) {
            Some(VSplit::Table(groups)) => {
                shape.tables += 1;
                out.push(table_block(&items, &groups));
                return;
            }
            Some(VSplit::Columns(groups)) => {
                shape.max_columns = shape.max_columns.max(groups.len());
                for g in groups {
                    cut(subset(&items, &g), h, depth + 1, out, shape);
                }
                return;
            }
            None => {}
        }
    }
    let lines = build_lines(&items);
    out.push(Block::Lines(
        lines.iter().map(|l| line_text(&items, &l.idx)).collect(),
    ));
}

/// Hình dạng bố cục đoán được của một trang (dùng để cảnh báo trước khi chuyển sang Word).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LayoutShape {
    /// Số cột nhiều nhất tìm thấy ở một chỗ (0 hoặc 1 = một cột).
    pub max_columns: usize,
    /// Số bảng tìm thấy.
    pub tables: usize,
}

fn cut_all(items: &[Item]) -> (Vec<Block>, LayoutShape) {
    let items: Vec<&Item> = items
        .iter()
        .filter(|i| !i.text.trim().is_empty() && i.rect.height() > 0.0)
        .collect();
    let mut blocks = Vec::new();
    let mut shape = LayoutShape::default();
    if items.is_empty() {
        return (blocks, shape);
    }
    let h = median(items.iter().map(|i| i.rect.height()).collect()).max(1.0);
    cut(items, h, 0, &mut blocks, &mut shape);
    (blocks, shape)
}

/// Đoán trang có nhiều cột / có bảng không (cùng quy tắc với [`layout_text`]).
pub fn layout_shape(items: &[Item]) -> LayoutShape {
    cut_all(items).1
}

/// Xếp các mẩu chữ thành văn bản theo thứ tự đọc.
pub fn layout_text(items: &[Item]) -> String {
    let (blocks, _) = cut_all(items);
    if blocks.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = blocks
        .into_iter()
        .map(|b| match b {
            Block::Lines(l) => l.join("\n"),
            Block::Table(rows) => rows
                .iter()
                .map(|r| r.join("\t"))
                .collect::<Vec<_>>()
                .join("\n"),
        })
        .filter(|s| !s.trim().is_empty())
        .collect();
    // Các hàng bảng cách nhau rộng bị chia thành từng khối một dòng: nối lại không có dòng trống.
    let row_like = |s: &str| !s.contains('\n') && s.contains('\t');
    let mut out = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(if row_like(&parts[i - 1]) && row_like(p) {
                "\n"
            } else {
                "\n\n"
            });
        }
        out.push_str(p);
    }
    out
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// Một dòng chữ: mỗi ký tự rộng 6 pt, cao 10 pt, bắt đầu ở (x, y) (y là chân dòng).
    pub fn line_items(text: &str, x: f32, y: f32) -> Vec<Item> {
        text.chars()
            .enumerate()
            .filter(|(_, c)| !c.is_whitespace())
            .map(|(i, c)| {
                Item::new(
                    c.to_string(),
                    Rect::new(x + i as f32 * 6.0, y, x + i as f32 * 6.0 + 5.0, y + 10.0),
                )
            })
            .collect()
    }

    /// Nhiều dòng, cách nhau 14 pt, dòng đầu ở `y_top`.
    pub fn para(lines: &[&str], x: f32, y_top: f32) -> Vec<Item> {
        lines
            .iter()
            .enumerate()
            .flat_map(|(i, l)| line_items(l, x, y_top - i as f32 * 14.0))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    #[test]
    fn single_paragraph_keeps_lines_and_spaces() {
        let items = para(&["Xin chào các bạn", "dòng thứ hai"], 50.0, 700.0);
        assert_eq!(layout_text(&items), "Xin chào các bạn\ndòng thứ hai");
    }

    #[test]
    fn order_does_not_depend_on_input_order() {
        let mut items = para(&["Dòng một", "Dòng hai", "Dòng ba"], 50.0, 700.0);
        items.reverse();
        assert_eq!(layout_text(&items), "Dòng một\nDòng hai\nDòng ba");
    }

    #[test]
    fn paragraphs_are_separated_by_blank_line() {
        let mut items = para(&["Đoạn một dòng một", "Đoạn một dòng hai"], 50.0, 700.0);
        items.extend(para(&["Đoạn hai"], 50.0, 650.0));
        assert_eq!(
            layout_text(&items),
            "Đoạn một dòng một\nĐoạn một dòng hai\n\nĐoạn hai"
        );
    }

    const L: [&str; 4] = [
        "Cột trái dòng một có chữ dài",
        "Cột trái dòng hai có chữ dài",
        "Cột trái dòng ba có chữ dài.",
        "Cột trái dòng bốn có chữ dài",
    ];
    const R: [&str; 4] = [
        "Cột phải dòng một có chữ dài",
        "Cột phải dòng hai có chữ dài",
        "Cột phải dòng ba có chữ dài.",
        "Cột phải dòng bốn có chữ dài",
    ];

    #[test]
    fn two_columns_read_left_column_first() {
        let mut items = para(&L, 40.0, 700.0);
        items.extend(para(&R, 320.0, 700.0));
        let t = layout_text(&items);
        let left = t.find("Cột trái dòng bốn").unwrap();
        let right = t.find("Cột phải dòng một").unwrap();
        assert!(left < right, "{t}");
        assert!(!t.contains('\t'), "{t}");
    }

    #[test]
    fn title_above_two_columns_comes_first() {
        let mut items = line_items(
            "TIÊU ĐỀ BÀI BÁO TRẢI RỘNG CẢ HAI CỘT CỦA TRANG",
            40.0,
            740.0,
        );
        items.extend(para(&L, 40.0, 700.0));
        items.extend(para(&R, 320.0, 700.0));
        let t = layout_text(&items);
        assert!(t.starts_with("TIÊU ĐỀ"), "{t}");
        assert!(
            t.find("Cột trái dòng bốn").unwrap() < t.find("Cột phải dòng một").unwrap(),
            "{t}"
        );
    }

    #[test]
    fn narrow_title_above_two_columns_is_not_a_table() {
        // Tiêu đề hẹp hơn cột trái (gặp trên CI Windows với font Arial).
        let mut items = line_items("BẢN TIN TUẦN", 40.0, 740.0);
        items.extend(para(&L[..3], 40.0, 712.0));
        items.extend(para(&R[..3], 320.0, 712.0));
        let t = layout_text(&items);
        assert!(t.starts_with("BẢN TIN TUẦN\n\n"), "{t}");
        assert!(!t.contains('\t'), "{t}");
        assert!(
            t.find("Cột trái dòng ba").unwrap() < t.find("Cột phải dòng một").unwrap(),
            "{t}"
        );
    }

    #[test]
    fn columns_with_coinciding_paragraph_break_still_read_column_by_column() {
        // Cả hai cột cùng ngắt đoạn ở cùng độ cao.
        let mut items = para(&L[..2], 40.0, 700.0);
        items.extend(para(&L[2..], 40.0, 650.0));
        items.extend(para(&R[..2], 320.0, 700.0));
        items.extend(para(&R[2..], 320.0, 650.0));
        let t = layout_text(&items);
        assert!(
            t.find("Cột trái dòng bốn").unwrap() < t.find("Cột phải dòng một").unwrap(),
            "{t}"
        );
    }

    #[test]
    fn table_is_read_row_by_row_with_tabs() {
        let mut items = Vec::new();
        let rows = [
            ["STT", "Tên hàng", "Số lượng", "Đơn giá"],
            ["1", "Bút bi", "10", "5.000"],
            ["2", "Vở", "3", "12.000"],
        ];
        for (r, row) in rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                items.extend(line_items(
                    cell,
                    40.0 + c as f32 * 130.0,
                    700.0 - r as f32 * 20.0,
                ));
            }
        }
        let t = layout_text(&items);
        assert_eq!(
            t,
            "STT\tTên hàng\tSố lượng\tĐơn giá\n1\tBút bi\t10\t5.000\n2\tVở\t3\t12.000"
        );
    }

    #[test]
    fn numbered_list_keeps_numbers_at_line_start() {
        let mut items = Vec::new();
        let rows = [
            "Mở máy và đăng nhập vào tài khoản",
            "Chọn mục Cài đặt",
            "Bấm Lưu để hoàn tất",
        ];
        for (i, r) in rows.iter().enumerate() {
            let y = 700.0 - i as f32 * 14.0;
            items.extend(line_items(&format!("{}.", i + 1), 40.0, y));
            items.extend(line_items(r, 70.0, y));
        }
        let t = layout_text(&items);
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines.len(), 3, "{t}");
        assert!(
            lines[0].starts_with("1.") && lines[0].ends_with("tài khoản"),
            "{t}"
        );
        assert!(
            lines[2].starts_with("3.") && lines[2].contains("Bấm Lưu"),
            "{t}"
        );
    }

    #[test]
    fn combining_marks_stay_with_their_letter() {
        // "á" viết bằng "a" + dấu sắc kết hợp, dấu nằm hơi lệch trái.
        let a = TextChar::plain('a', Rect::new(10.0, 0.0, 15.0, 10.0));
        let acute = TextChar::plain('\u{301}', Rect::new(9.0, 8.0, 14.0, 12.0));
        let b = TextChar::plain('b', Rect::new(16.0, 0.0, 21.0, 10.0));
        let items = chars_to_items([&a, &acute, &b]);
        assert_eq!(items.len(), 2);
        assert_eq!(layout_text(&items), "a\u{301}b");
    }

    #[test]
    fn explicit_space_is_kept_even_when_gap_is_tiny() {
        // Chữ "ự" có khung rộng lấn sang dấu cách: khoảng hở đo được gần 0.
        let cs = [
            TextChar::plain('T', Rect::new(0.0, 0.0, 6.0, 10.0)),
            TextChar::plain('ự', Rect::new(6.0, 0.0, 13.5, 10.0)),
            TextChar::plain(' ', Rect::new(13.0, 0.0, 14.0, 10.0)),
            TextChar::plain('d', Rect::new(14.0, 0.0, 20.0, 10.0)),
            TextChar::plain('o', Rect::new(20.0, 0.0, 26.0, 10.0)),
        ];
        assert_eq!(layout_text(&chars_to_items(cs.iter())), "Tự do");
    }

    #[test]
    fn empty_input_gives_empty_text() {
        assert_eq!(layout_text(&[]), "");
    }
}
