//! Ghi ảnh trang ra file BMP xám 8 bit (Tesseract đọc được), không cần thêm thư viện ảnh.

use std::io::Write;
use std::path::Path;

/// Kiểu điểm ảnh của ảnh nguồn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Gray,
    Bgr,
    /// 4 byte, byte thứ tư bỏ qua.
    Bgrx,
    Bgra,
}

impl PixelFormat {
    pub fn bytes(self) -> usize {
        match self {
            PixelFormat::Gray => 1,
            PixelFormat::Bgr => 3,
            PixelFormat::Bgrx | PixelFormat::Bgra => 4,
        }
    }
}

/// Ghi ảnh BGRA (mỗi hàng `stride` byte) ra BMP xám 8 bit. File phải chưa tồn tại.
pub fn write_gray_bmp_from_bgra(
    path: &Path,
    width: usize,
    height: usize,
    stride: usize,
    bgra: &[u8],
) -> std::io::Result<()> {
    write_gray_bmp(path, width, height, stride, PixelFormat::Bgra, bgra)
}

/// Đổi ảnh sang xám rồi ghi BMP 8 bit. File phải chưa tồn tại.
pub fn write_gray_bmp(
    path: &Path,
    width: usize,
    height: usize,
    stride: usize,
    format: PixelFormat,
    data: &[u8],
) -> std::io::Result<()> {
    let bpp = format.bytes();
    if width == 0
        || height == 0
        || stride < width * bpp
        || data.len() < stride * (height - 1) + width * bpp
    {
        return Err(std::io::Error::other("Ảnh trang không hợp lệ."));
    }
    let row = width.div_ceil(4) * 4;
    let palette = 256 * 4;
    let offset = 14 + 40 + palette;
    let size = offset + row * height;
    let mut out = Vec::with_capacity(size);
    // BITMAPFILEHEADER
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    // BITMAPINFOHEADER
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes()); // dương: hàng dưới cùng ghi trước
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&((row * height) as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&256u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for i in 0..=255u8 {
        out.extend_from_slice(&[i, i, i, 0]);
    }
    for y in (0..height).rev() {
        let src = &data[y * stride..y * stride + width * bpp];
        for px in src.chunks_exact(bpp) {
            let gray = if bpp == 1 {
                px[0] as u32
            } else {
                let (b, g, r) = (px[0] as u32, px[1] as u32, px[2] as u32);
                let gray = (r * 299 + g * 587 + b * 114) / 1000;
                if format == PixelFormat::Bgra {
                    // Nền trong suốt coi như trắng.
                    let a = px[3] as u32;
                    (gray * a + 255 * (255 - a)) / 255
                } else {
                    gray
                }
            };
            out.push(gray as u8);
        }
        out.extend(std::iter::repeat_n(0u8, row - width));
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    f.write_all(&out)
}

/// Xoay ảnh BMP xám 8 bit (do [`write_gray_bmp`] tạo) theo chiều kim đồng hồ 90°, 180° hoặc 270°.
pub fn rotate_gray_bmp(src: &Path, dst: &Path, degrees: u16) -> std::io::Result<()> {
    let bytes = std::fs::read(src)?;
    if bytes.len() < 54 || &bytes[..2] != b"BM" {
        return Err(std::io::Error::other("Không phải file BMP hợp lệ."));
    }
    let offset = u32::from_le_bytes(bytes[10..14].try_into().unwrap()) as usize;
    let w = i32::from_le_bytes(bytes[18..22].try_into().unwrap());
    let h_signed = i32::from_le_bytes(bytes[22..26].try_into().unwrap());
    let bpp = u16::from_le_bytes(bytes[28..30].try_into().unwrap());
    if bpp != 8 || w <= 0 || h_signed == 0 {
        return Err(std::io::Error::other("Chỉ hỗ trợ xoay BMP xám 8 bit."));
    }
    let width = w as usize;
    let height = h_signed.unsigned_abs() as usize;
    let bottom_up = h_signed > 0;
    let row = width.div_ceil(4) * 4;
    if bytes.len() < offset + row * height {
        return Err(std::io::Error::other("Dữ liệu ảnh BMP bị thiếu."));
    }

    // Đọc pixel theo tọa độ top-down (0,0 là góc trên trái).
    let mut grid = vec![0u8; width * height];
    for y in 0..height {
        let src_row = if bottom_up { height - 1 - y } else { y };
        let start = offset + src_row * row;
        grid[y * width..(y + 1) * width].copy_from_slice(&bytes[start..start + width]);
    }

    let (new_w, new_h, rotated) = match degrees {
        180 => {
            let mut out = vec![0u8; width * height];
            for y in 0..height {
                for x in 0..width {
                    out[(height - 1 - y) * width + (width - 1 - x)] = grid[y * width + x];
                }
            }
            (width, height, out)
        }
        90 => {
            let mut out = vec![0u8; width * height];
            for y in 0..height {
                for x in 0..width {
                    out[x * height + (height - 1 - y)] = grid[y * width + x];
                }
            }
            (height, width, out)
        }
        270 => {
            let mut out = vec![0u8; width * height];
            for y in 0..height {
                for x in 0..width {
                    out[(width - 1 - x) * height + y] = grid[y * width + x];
                }
            }
            (height, width, out)
        }
        _ => {
            return Err(std::io::Error::other(
                "Chỉ hỗ trợ xoay 90, 180 hoặc 270 độ.",
            ));
        }
    };

    write_gray_bmp(dst, new_w, new_h, new_w, PixelFormat::Gray, &rotated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;

    #[test]
    fn writes_valid_bmp_header_and_pixels() {
        let dir = TestDir::new("ocr-bmp");
        let p = dir.join("a.bmp");
        // 3x2: hàng trên trắng, hàng dưới đen; stride có đệm.
        let stride = 16;
        let mut buf = vec![0u8; stride * 2];
        for x in 0..3 {
            buf[x * 4..x * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
            buf[stride + x * 4..stride + x * 4 + 4].copy_from_slice(&[0, 0, 0, 255]);
        }
        write_gray_bmp_from_bgra(&p, 3, 2, stride, &buf).unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!(&b[..2], b"BM");
        let off = u32::from_le_bytes(b[10..14].try_into().unwrap()) as usize;
        assert_eq!(b.len(), off + 4 * 2);
        // Hàng dưới (đen) ghi trước.
        assert_eq!(&b[off..off + 3], &[0, 0, 0]);
        assert_eq!(&b[off + 4..off + 7], &[255, 255, 255]);
        // Không ghi đè file đã có.
        assert!(write_gray_bmp_from_bgra(&p, 3, 2, stride, &buf).is_err());
        assert!(write_gray_bmp_from_bgra(&dir.join("b.bmp"), 3, 2, 4, &buf).is_err());
    }

    #[test]
    fn rotate_gray_bmp_180_and_90_works() {
        let dir = TestDir::new("ocr-bmp-rot");
        let src = dir.join("src.bmp");
        // 2x2: [10, 20 / 30, 40]
        let data = [10u8, 20, 30, 40];
        write_gray_bmp(&src, 2, 2, 2, PixelFormat::Gray, &data).unwrap();

        let r180 = dir.join("r180.bmp");
        rotate_gray_bmp(&src, &r180, 180).unwrap();
        let r180_back = dir.join("r180_back.bmp");
        rotate_gray_bmp(&r180, &r180_back, 180).unwrap();
        assert_eq!(
            std::fs::read(&src).unwrap(),
            std::fs::read(&r180_back).unwrap()
        );

        let r90 = dir.join("r90.bmp");
        rotate_gray_bmp(&src, &r90, 90).unwrap();
        let r90_270 = dir.join("r90_270.bmp");
        rotate_gray_bmp(&r90, &r90_270, 270).unwrap();
        assert_eq!(
            std::fs::read(&src).unwrap(),
            std::fs::read(&r90_270).unwrap()
        );
    }
}
