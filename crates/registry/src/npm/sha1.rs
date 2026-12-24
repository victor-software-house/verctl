//! Pure-Rust FIPS 180-4 SHA-1 digest used solely for npm's legacy
//! `dist.shasum` metadata field alongside SHA-512 SRI `dist.integrity`.

use std::fmt::Write as _;

/// Compute the lowercase 40-character hexadecimal SHA-1 digest of `data`.
pub(crate) fn sha1_hex(data: &[u8]) -> String {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xefcd_ab89;
    let mut h2: u32 = 0x98ba_dcfe;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xc3d2_e1f0;

    let bit_len = u64::try_from(data.len())
        .unwrap_or(u64::MAX)
        .wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        let mut words = [0_u32; 80];
        let (chunks, _) = block.as_chunks::<4>();
        for (slot, &chunk) in words.iter_mut().zip(chunks) {
            *slot = u32::from_be_bytes(chunk);
        }
        for idx in 16..80 {
            let next = match (
                words.get(idx - 3),
                words.get(idx - 8),
                words.get(idx - 14),
                words.get(idx - 16),
            ) {
                (Some(&w3), Some(&w8), Some(&w14), Some(&w16)) => {
                    (w3 ^ w8 ^ w14 ^ w16).rotate_left(1)
                }
                _ => continue,
            };
            if let Some(slot) = words.get_mut(idx) {
                *slot = next;
            }
        }

        let (mut st_a, mut st_b, mut st_c, mut st_d, mut st_e) = (h0, h1, h2, h3, h4);
        for (idx, &word) in words.iter().enumerate() {
            let (mix, round_k) = match idx {
                0..=19 => ((st_b & st_c) | ((!st_b) & st_d), 0x5a82_7999_u32),
                20..=39 => (st_b ^ st_c ^ st_d, 0x6ed9_eba1_u32),
                40..=59 => (
                    (st_b & st_c) | (st_b & st_d) | (st_c & st_d),
                    0x8f1b_bcdc_u32,
                ),
                _ => (st_b ^ st_c ^ st_d, 0xca62_c1d6_u32),
            };
            let temp = st_a
                .rotate_left(5)
                .wrapping_add(mix)
                .wrapping_add(st_e)
                .wrapping_add(round_k)
                .wrapping_add(word);
            st_e = st_d;
            st_d = st_c;
            st_c = st_b.rotate_left(30);
            st_b = st_a;
            st_a = temp;
        }

        h0 = h0.wrapping_add(st_a);
        h1 = h1.wrapping_add(st_b);
        h2 = h2.wrapping_add(st_c);
        h3 = h3.wrapping_add(st_d);
        h4 = h4.wrapping_add(st_e);
    }

    let mut out = String::with_capacity(40);
    for word in [h0, h1, h2, h3, h4] {
        let _ = write!(out, "{word:08x}");
    }
    out
}
