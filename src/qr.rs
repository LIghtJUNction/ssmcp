//! Minimal, zero-dependency ISO/IEC 18004 QR Code encoder (Versions 1..=10, EC Level L, Byte mode)
//! with compact UTF-8 half-block terminal rendering.

struct VersionSpec {
    version: u8,
    size: usize,
    ecc_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
    align: &'static [usize],
}

impl VersionSpec {
    const fn total_data_codewords(&self) -> usize {
        self.g1_blocks * self.g1_data + self.g2_blocks * self.g2_data
    }

    const fn char_count_bits(&self) -> usize {
        if self.version <= 9 { 8 } else { 16 }
    }

    const fn max_byte_payload(&self) -> usize {
        let total_bits = self.total_data_codewords() * 8;
        let overhead = 4 + self.char_count_bits();
        (total_bits - overhead) / 8
    }
}

const VERSIONS: &[VersionSpec] = &[
    VersionSpec {
        version: 1,
        size: 21,
        ecc_per_block: 7,
        g1_blocks: 1,
        g1_data: 19,
        g2_blocks: 0,
        g2_data: 0,
        align: &[],
    },
    VersionSpec {
        version: 2,
        size: 25,
        ecc_per_block: 10,
        g1_blocks: 1,
        g1_data: 34,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 18],
    },
    VersionSpec {
        version: 3,
        size: 29,
        ecc_per_block: 15,
        g1_blocks: 1,
        g1_data: 55,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 22],
    },
    VersionSpec {
        version: 4,
        size: 33,
        ecc_per_block: 20,
        g1_blocks: 1,
        g1_data: 80,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 26],
    },
    VersionSpec {
        version: 5,
        size: 37,
        ecc_per_block: 26,
        g1_blocks: 1,
        g1_data: 108,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 30],
    },
    VersionSpec {
        version: 6,
        size: 41,
        ecc_per_block: 18,
        g1_blocks: 2,
        g1_data: 68,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 34],
    },
    VersionSpec {
        version: 7,
        size: 45,
        ecc_per_block: 20,
        g1_blocks: 2,
        g1_data: 78,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 22, 38],
    },
    VersionSpec {
        version: 8,
        size: 49,
        ecc_per_block: 24,
        g1_blocks: 2,
        g1_data: 97,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 24, 42],
    },
    VersionSpec {
        version: 9,
        size: 53,
        ecc_per_block: 30,
        g1_blocks: 2,
        g1_data: 116,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 26, 46],
    },
    VersionSpec {
        version: 10,
        size: 57,
        ecc_per_block: 18,
        g1_blocks: 2,
        g1_data: 68,
        g2_blocks: 2,
        g2_data: 69,
        align: &[6, 28, 50],
    },
];

pub(crate) struct QrCode {
    size: usize,
    modules: Vec<bool>,
}

impl QrCode {
    pub(crate) fn encode(data: &[u8]) -> Option<Self> {
        let spec = VERSIONS
            .iter()
            .find(|v| data.len() <= v.max_byte_payload())?;
        let data_codewords = encode_data_codewords(data, spec);
        let all_codewords = interleave_with_ecc(&data_codewords, spec);

        let size = spec.size;
        let mut modules = vec![false; size * size];
        let mut is_function = vec![false; size * size];

        draw_function_patterns(spec, &mut modules, &mut is_function);
        draw_codewords(size, &all_codewords, &mut modules, &is_function);

        let mut best_mask = 0u8;
        let mut best_penalty = u32::MAX;
        let mut best_modules = Vec::new();

        for mask in 0u8..8 {
            let mut candidate = modules.clone();
            apply_mask(size, mask, &mut candidate, &is_function);
            draw_format_bits(size, mask, &mut candidate);
            let penalty = penalty_score(size, &candidate);
            if penalty < best_penalty {
                best_penalty = penalty;
                best_mask = mask;
                best_modules = candidate;
            }
        }
        let _ = best_mask;

        Some(Self {
            size,
            modules: best_modules,
        })
    }

    #[cfg(test)]
    pub(crate) fn size(&self) -> usize {
        self.size
    }

    pub(crate) fn get(&self, x: isize, y: isize) -> bool {
        if x < 0 || y < 0 {
            return false;
        }
        let (x, y) = (x as usize, y as usize);
        if x >= self.size || y >= self.size {
            return false;
        }
        self.modules[y * self.size + x]
    }

    /// Render using inverted Unicode half-blocks (light background quiet zone, dark modules)
    /// so scanners read it cleanly on both dark and light terminals.
    pub(crate) fn render_terminal(&self) -> String {
        let border: isize = 2;
        let total = self.size as isize + border * 2;
        let mut out = String::new();
        let mut y = -border;
        while y < self.size as isize + border {
            for x in -border..(self.size as isize + border) {
                // Invert: true = white/light cell (rendered as foreground block), false = dark cell (background).
                // On dark terminals, foreground is light and background is dark; printing light cells as blocks
                // creates a clean white quiet zone surrounding dark QR modules.
                let top_light = !self.get(x, y);
                let bot_light = if y + 1 < self.size as isize + border {
                    !self.get(x, y + 1)
                } else {
                    true
                };
                let ch = match (top_light, bot_light) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                };
                out.push(ch);
            }
            if y + 2 < total - border {
                out.push('\n');
            }
            y += 2;
        }
        out
    }
}

pub(crate) fn render_terminal(text: &str) -> Option<String> {
    QrCode::encode(text.as_bytes()).map(|qr| qr.render_terminal())
}

fn push_bits(bits: &mut Vec<u8>, value: usize, count: usize) {
    for i in (0..count).rev() {
        bits.push(((value >> i) & 1) as u8);
    }
}

fn encode_data_codewords(data: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let cap_bits = spec.total_data_codewords() * 8;
    let mut bits = Vec::with_capacity(cap_bits);
    // Mode indicator: Byte = 0100
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, data.len(), spec.char_count_bits());
    for &b in data {
        push_bits(&mut bits, b as usize, 8);
    }
    // Terminator (up to 4 zero bits)
    let term = (cap_bits - bits.len()).min(4);
    for _ in 0..term {
        bits.push(0);
    }
    // Pad to byte boundary
    while !bits.len().is_multiple_of(8) {
        bits.push(0);
    }
    let mut bytes = Vec::with_capacity(spec.total_data_codewords());
    for chunk in bits.chunks_exact(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | bit;
        }
        bytes.push(byte);
    }
    const PAD: [u8; 2] = [0xEC, 0x11];
    let mut pad_idx = 0;
    while bytes.len() < spec.total_data_codewords() {
        bytes.push(PAD[pad_idx & 1]);
        pad_idx += 1;
    }
    bytes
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
            a ^= 0x1D; // x^8 + x^4 + x^3 + x^2 + 1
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
        for (i, &coef) in poly.iter().enumerate() {
            next[i] ^= coef;
            next[i + 1] ^= gf_mul(coef, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], ecc_len: usize) -> Vec<u8> {
    let generator = rs_generator(ecc_len);
    let mut rem = vec![0u8; ecc_len];
    for &byte in data {
        let factor = byte ^ rem[0];
        rem.rotate_left(1);
        rem[ecc_len - 1] = 0;
        for i in 0..ecc_len {
            rem[i] ^= gf_mul(generator[i + 1], factor);
        }
    }
    rem
}

fn interleave_with_ecc(data: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let mut blocks: Vec<&[u8]> = Vec::with_capacity(spec.g1_blocks + spec.g2_blocks);
    let mut offset = 0;
    for _ in 0..spec.g1_blocks {
        blocks.push(&data[offset..offset + spec.g1_data]);
        offset += spec.g1_data;
    }
    for _ in 0..spec.g2_blocks {
        blocks.push(&data[offset..offset + spec.g2_data]);
        offset += spec.g2_data;
    }
    let ecc_blocks: Vec<Vec<u8>> = blocks
        .iter()
        .map(|b| rs_remainder(b, spec.ecc_per_block))
        .collect();

    let max_data = spec.g1_data.max(spec.g2_data);
    let mut out = Vec::with_capacity(data.len() + blocks.len() * spec.ecc_per_block);
    for i in 0..max_data {
        for block in &blocks {
            if i < block.len() {
                out.push(block[i]);
            }
        }
    }
    for i in 0..spec.ecc_per_block {
        for ecc in &ecc_blocks {
            out.push(ecc[i]);
        }
    }
    out
}

fn set_fn(size: usize, x: usize, y: usize, dark: bool, modules: &mut [bool], is_fn: &mut [bool]) {
    let idx = y * size + x;
    modules[idx] = dark;
    is_fn[idx] = true;
}

fn draw_finder(size: usize, cx: isize, cy: isize, modules: &mut [bool], is_fn: &mut [bool]) {
    for dy in -4..=4 {
        for dx in -4..=4 {
            let x = cx + dx;
            let y = cy + dy;
            if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
                let dist = dx.abs().max(dy.abs());
                let dark = dist != 2 && dist != 4;
                set_fn(size, x as usize, y as usize, dark, modules, is_fn);
            }
        }
    }
}

fn draw_alignment(size: usize, cx: usize, cy: usize, modules: &mut [bool], is_fn: &mut [bool]) {
    for dy in -2isize..=2 {
        for dx in -2isize..=2 {
            let dist = dx.abs().max(dy.abs());
            let dark = dist != 1;
            set_fn(
                size,
                (cx as isize + dx) as usize,
                (cy as isize + dy) as usize,
                dark,
                modules,
                is_fn,
            );
        }
    }
}

fn draw_function_patterns(spec: &VersionSpec, modules: &mut [bool], is_fn: &mut [bool]) {
    let size = spec.size;
    // Timing patterns
    for i in 0..size {
        set_fn(size, 6, i, i % 2 == 0, modules, is_fn);
        set_fn(size, i, 6, i % 2 == 0, modules, is_fn);
    }
    // Finder patterns + separators
    draw_finder(size, 3, 3, modules, is_fn);
    draw_finder(size, size as isize - 4, 3, modules, is_fn);
    draw_finder(size, 3, size as isize - 4, modules, is_fn);

    // Alignment patterns
    let align = spec.align;
    for (i, &cy) in align.iter().enumerate() {
        for (j, &cx) in align.iter().enumerate() {
            if (i == 0 && j == 0)
                || (i == 0 && j == align.len() - 1)
                || (i == align.len() - 1 && j == 0)
            {
                continue;
            }
            draw_alignment(size, cx, cy, modules, is_fn);
        }
    }

    // Reserve format info areas (filled later per mask)
    for i in 0..=8 {
        if i != 6 {
            set_fn(size, 8, i, false, modules, is_fn);
            set_fn(size, i, 8, false, modules, is_fn);
        }
    }
    for i in 0..8 {
        set_fn(size, size - 1 - i, 8, false, modules, is_fn);
    }
    for i in 0..7 {
        set_fn(size, 8, size - 1 - i, false, modules, is_fn);
    }
    // Dark module
    set_fn(size, 8, size - 8, true, modules, is_fn);

    // Version info for Version >= 7
    if spec.version >= 7 {
        let mut rem = spec.version as u32;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let bits = ((spec.version as u32) << 12) | rem;
        for i in 0..18 {
            let dark = ((bits >> i) & 1) != 0;
            let a = size - 11 + (i % 3);
            let b = i / 3;
            set_fn(size, a, b, dark, modules, is_fn);
            set_fn(size, b, a, dark, modules, is_fn);
        }
    }
}

fn draw_format_bits(size: usize, mask: u8, modules: &mut [bool]) {
    // EC Level L = 01
    let data = (0b01u32 << 3) | (mask as u32);
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    let bits = ((data << 10) | rem) ^ 0x5412;

    // First copy around top-left finder
    for i in 0..=5 {
        modules[i * size + 8] = ((bits >> i) & 1) != 0;
    }
    modules[7 * size + 8] = ((bits >> 6) & 1) != 0;
    modules[8 * size + 8] = ((bits >> 7) & 1) != 0;
    modules[8 * size + 7] = ((bits >> 8) & 1) != 0;
    for i in 9..15 {
        modules[8 * size + (14 - i)] = ((bits >> i) & 1) != 0;
    }

    // Second copy along top-right and bottom-left
    for i in 0..8 {
        modules[8 * size + (size - 1 - i)] = ((bits >> i) & 1) != 0;
    }
    for i in 8..15 {
        modules[(size - 15 + i) * size + 8] = ((bits >> i) & 1) != 0;
    }
    modules[(size - 8) * size + 8] = true;
}

fn draw_codewords(size: usize, data: &[u8], modules: &mut [bool], is_fn: &[bool]) {
    let total_bits = data.len() * 8;
    let mut bit_idx = 0usize;
    let mut right = size as isize - 1;
    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        let upward = ((right + 1) & 2) == 0;
        for step in 0..size {
            let y = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let x = (right - dx) as usize;
                let idx = y * size + x;
                if !is_fn[idx] {
                    let dark = if bit_idx < total_bits {
                        let byte = data[bit_idx >> 3];
                        ((byte >> (7 - (bit_idx & 7))) & 1) != 0
                    } else {
                        false
                    };
                    modules[idx] = dark;
                    bit_idx += 1;
                }
            }
        }
        right -= 2;
    }
}

fn apply_mask(size: usize, mask: u8, modules: &mut [bool], is_fn: &[bool]) {
    for y in 0..size {
        for x in 0..size {
            let idx = y * size + x;
            if is_fn[idx] {
                continue;
            }
            let invert = match mask {
                0 => (x + y).is_multiple_of(2),
                1 => y.is_multiple_of(2),
                2 => x.is_multiple_of(3),
                3 => (x + y).is_multiple_of(3),
                4 => (y / 2 + x / 3).is_multiple_of(2),
                5 => (x * y) % 2 + (x * y) % 3 == 0,
                6 => ((x * y) % 2 + (x * y) % 3).is_multiple_of(2),
                7 => ((x + y) % 2 + (x * y) % 3).is_multiple_of(2),
                _ => false,
            };
            if invert {
                modules[idx] = !modules[idx];
            }
        }
    }
}

fn penalty_score(size: usize, modules: &[bool]) -> u32 {
    let mut score = 0u32;
    // Rule 1: runs of 5+ same-colored modules in rows and columns
    for y in 0..size {
        let mut run_color = modules[y * size];
        let mut run_len = 1u32;
        for x in 1..size {
            let c = modules[y * size + x];
            if c == run_color {
                run_len += 1;
                if run_len == 5 {
                    score += 3;
                } else if run_len > 5 {
                    score += 1;
                }
            } else {
                run_color = c;
                run_len = 1;
            }
        }
    }
    for x in 0..size {
        let mut run_color = modules[x];
        let mut run_len = 1u32;
        for y in 1..size {
            let c = modules[y * size + x];
            if c == run_color {
                run_len += 1;
                if run_len == 5 {
                    score += 3;
                } else if run_len > 5 {
                    score += 1;
                }
            } else {
                run_color = c;
                run_len = 1;
            }
        }
    }
    // Rule 2: 2x2 blocks of same color
    for y in 0..size - 1 {
        for x in 0..size - 1 {
            let c = modules[y * size + x];
            if c == modules[y * size + x + 1]
                && c == modules[(y + 1) * size + x]
                && c == modules[(y + 1) * size + x + 1]
            {
                score += 3;
            }
        }
    }
    // Rule 4: balance of dark modules
    let dark = modules.iter().filter(|&&m| m).count() as isize;
    let total = (size * size) as isize;
    let k = ((dark * 20 - total * 10).abs() + total - 1) / total - 1;
    score += (k.max(0) as u32) * 10;
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_device_verification_urls_and_renders_terminal_blocks() {
        let url = "https://ssmcp.lmm.best/oauth/device?user_code=ABCD-EFGH";
        let qr = QrCode::encode(url.as_bytes()).expect("encodes URL");
        // 55 bytes fits in Version 4-L (33x33)
        assert_eq!(qr.size(), 33);
        // Top-left finder pattern center (3,3) is dark, ring at dist 2 is light, outer ring at dist 3 is dark
        assert!(qr.get(3, 3));
        assert!(!qr.get(1, 3));
        assert!(qr.get(0, 0));
        // Dark module at (8, size - 8)
        assert!(qr.get(8, (qr.size() - 8) as isize));

        let rendered = qr.render_terminal();
        assert!(!rendered.is_empty());
        assert!(rendered.contains('█') && rendered.contains('▀') && rendered.contains('▄'));
        // Every line has equal character count (size + 4 quiet zone)
        let widths: Vec<_> = rendered.lines().map(|l| l.chars().count()).collect();
        assert!(widths.iter().all(|&w| w == qr.size() + 4));
    }

    #[test]
    fn encodes_version_1_and_version_10_boundaries() {
        let small = QrCode::encode(b"HELLO").expect("v1");
        assert_eq!(small.size(), 21);
        let large = QrCode::encode(&vec![b'a'; 271]).expect("v10");
        assert_eq!(large.size(), 57);
        assert!(QrCode::encode(&vec![b'a'; 272]).is_none());
    }
}
