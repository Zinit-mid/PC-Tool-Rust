//! Bộ sinh ma trận QR Code (ISO/IEC 18004, Byte mode, ECC Level L, Version 1..10) thuần Rust.
//! Dùng để hiển thị mã QR ghép nối ngay trên cửa sổ PC Tool mà không cần thư viện ngoài hay mạng.

/// Ma trận QR vuông (`size x size`), mỗi phần tử `true` = ô đen, `false` = ô trắng.
#[derive(Debug, Clone)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

/// Bảng (version, total_codewords, ec_codewords_per_block, num_blocks, data_capacity_bytes) cho ECC Level L.
/// Hỗ trợ tới 271 byte UTF-8 (dư sức cho payload JSON ~110 byte của CamScan Connect).
const VERSIONS_L: &[(u8, usize, usize, usize, usize)] = &[
    (1, 26, 7, 1, 17),
    (2, 44, 10, 1, 32),
    (3, 70, 15, 1, 53),
    (4, 100, 20, 1, 78),
    (5, 134, 26, 1, 106),
    (6, 172, 18, 2, 134),
    (7, 196, 20, 2, 154),
    (8, 242, 24, 2, 192),
    (9, 292, 30, 2, 230),
    (10, 346, 18, 4, 271),
];

const ALIGN_POS: &[&[usize]] = &[
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
];

pub fn encode(text: &str) -> Option<QrMatrix> {
    let data = text.as_bytes();
    let &(ver, total_cw, ec_per_blk, blocks, _) =
        VERSIONS_L.iter().find(|&&(_, _, _, _, cap)| data.len() <= cap)?;

    let total_data_cw = total_cw - ec_per_blk * blocks;
    // 1. Encode Byte mode bitstream
    let mut bits: Vec<bool> = Vec::with_capacity(total_data_cw * 8);
    push_bits(&mut bits, 0b0100, 4); // Byte mode
    let count_bits = if ver <= 9 { 8 } else { 16 };
    push_bits(&mut bits, data.len() as u32, count_bits);
    for &b in data {
        push_bits(&mut bits, b as u32, 8);
    }
    // Terminator (up to 4 zeros)
    let max_bits = total_data_cw * 8;
    let term = (max_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut codewords: Vec<u8> = bits
        .chunks_exact(8)
        .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | u8::from(b)))
        .collect();
    let mut pad_idx = 0;
    while codewords.len() < total_data_cw {
        codewords.push(if pad_idx % 2 == 0 { 0xEC } else { 0x11 });
        pad_idx += 1;
    }

    // 2. Split into blocks & compute Reed-Solomon EC
    let short_blocks = blocks - (total_data_cw % blocks);
    let short_len = total_data_cw / blocks;
    let mut data_blocks: Vec<Vec<u8>> = Vec::with_capacity(blocks);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(blocks);
    let mut offset = 0;
    let poly = rs_generator(ec_per_blk);
    for b in 0..blocks {
        let len = short_len + usize::from(b >= short_blocks);
        let blk = codewords[offset..offset + len].to_vec();
        offset += len;
        ec_blocks.push(rs_remainder(&blk, &poly));
        data_blocks.push(blk);
    }

    // Interleave data then EC
    let mut interleaved = Vec::with_capacity(total_cw);
    let max_data_len = short_len + usize::from(short_blocks < blocks);
    for i in 0..max_data_len {
        for blk in &data_blocks {
            if i < blk.len() {
                interleaved.push(blk[i]);
            }
        }
    }
    for i in 0..ec_per_blk {
        for ec in &ec_blocks {
            interleaved.push(ec[i]);
        }
    }

    // 3. Draw function patterns
    let size = (ver as usize) * 4 + 17;
    let mut grid = vec![false; size * size];
    let mut is_func = vec![false; size * size];

    let mut set_func = |r: usize, c: usize, dark: bool| {
        grid[r * size + c] = dark;
        is_func[r * size + c] = true;
    };

    // Timing patterns
    for i in 0..size {
        set_func(6, i, i % 2 == 0);
        set_func(i, 6, i % 2 == 0);
    }

    // Finder patterns + separators
    for &(fr, fc) in &[(3isize, 3isize), (3, size as isize - 4), (size as isize - 4, 3)] {
        for dy in -4..=4 {
            for dx in -4..=4 {
                let r = fr + dy;
                let c = fc + dx;
                if r >= 0 && r < size as isize && c >= 0 && c < size as isize {
                    let dist = dy.abs().max(dx.abs());
                    let dark = dist != 2 && dist != 4;
                    set_func(r as usize, c as usize, dark);
                }
            }
        }
    }

    // Alignment patterns
    let aligns = ALIGN_POS[(ver - 1) as usize];
    for &ar in aligns {
        for &ac in aligns {
            let overlaps_finder = (ar <= 8 && ac <= 8)
                || (ar <= 8 && ac >= size - 9)
                || (ar >= size - 9 && ac <= 8);
            if overlaps_finder {
                continue;
            }
            for dy in -2isize..=2 {
                for dx in -2isize..=2 {
                    let dist = dy.abs().max(dx.abs());
                    set_func((ar as isize + dy) as usize, (ac as isize + dx) as usize, dist != 1);
                }
            }
        }
    }

    // Reserve format info areas + dark module
    for i in 0..=8 {
        if i != 6 {
            set_func(8, i, false);
            set_func(i, 8, false);
        }
    }
    for i in 0..8 {
        set_func(8, size - 1 - i, false);
        set_func(size - 1 - i, 8, false);
    }
    set_func(size - 8, 8, true); // Dark module

    // Version info (ver >= 7)
    if ver >= 7 {
        let mut rem = ver as u32;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let bits_v = ((ver as u32) << 12) | rem;
        for i in 0..18 {
            let dark = ((bits_v >> i) & 1) != 0;
            let a = size - 11 + (i % 3);
            let b = i / 3;
            set_func(a, b, dark);
            set_func(b, a, dark);
        }
    }

    // 4. Place data bits (zigzag) + apply mask 0 ((r + c) % 2 == 0)
    let mut bit_idx = 0usize;
    let total_bits = interleaved.len() * 8;
    let mut right = size as isize - 1;
    let mut upward = true;
    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let r = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let c = (right - dx) as usize;
                if !is_func[r * size + c] {
                    let mut dark = if bit_idx < total_bits {
                        let byte = interleaved[bit_idx / 8];
                        ((byte >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    bit_idx += 1;
                    // Mask 0: (r + c) % 2 == 0
                    if (r + c) % 2 == 0 {
                        dark = !dark;
                    }
                    grid[r * size + c] = dark;
                }
            }
        }
        upward = !upward;
        right -= 2;
    }

    // 5. Write Format Information (ECC L = 01, Mask 0 = 000 -> 5-bit = 01000)
    let fmt_data: u32 = (0b01 << 3) | 0b000;
    let mut rem = fmt_data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    let fmt_bits = ((fmt_data << 10) | rem) ^ 0x5412;

    for i in 0..=5 {
        grid[8 * size + i] = ((fmt_bits >> (14 - i)) & 1) != 0;
    }
    grid[8 * size + 7] = ((fmt_bits >> 8) & 1) != 0;
    grid[8 * size + 8] = ((fmt_bits >> 7) & 1) != 0;
    grid[7 * size + 8] = ((fmt_bits >> 6) & 1) != 0;
    for i in 9..15 {
        grid[(14 - i) * size + 8] = ((fmt_bits >> (14 - i)) & 1) != 0;
    }
    for i in 0..8 {
        grid[8 * size + (size - 1 - i)] = ((fmt_bits >> i) & 1) != 0;
    }
    for i in 0..7 {
        grid[(size - 1 - i) * size + 8] = ((fmt_bits >> (14 - i)) & 1) != 0;
    }

    Some(QrMatrix { size, modules: grid })
}

fn push_bits(out: &mut Vec<bool>, val: u32, count: usize) {
    for i in (0..count).rev() {
        out.push(((val >> i) & 1) != 0);
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            r ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    r
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &c) in poly.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= gf_mul(c, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], poly: &[u8]) -> Vec<u8> {
    let deg = poly.len() - 1;
    let mut rem = vec![0u8; deg];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[deg - 1] = 0;
        for i in 0..deg {
            rem[i] ^= gf_mul(poly[i + 1], factor);
        }
    }
    rem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_connect_json_qr_with_valid_finder_patterns() {
        let payload = r#"{"app":"camscan-connect","v":1,"ip":"192.168.1.20","port":53318,"name":"DESKTOP-PC","pin":"482913"}"#;
        let qr = encode(payload).expect("should encode connect payload");
        assert!(qr.size >= 37);
        assert_eq!(qr.modules.len(), qr.size * qr.size);
        // Top-left finder pattern center (3,3) must be dark, ring at (1,1) white, corner (0,0) dark
        assert!(qr.modules[0]);
        assert!(!qr.modules[qr.size + 1]);
        assert!(qr.modules[3 * qr.size + 3]);
    }
}
