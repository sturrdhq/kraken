//! SHA-256, for the keys of the cache and the checksums of libraries. It uses the instructions of the processor for it, if
//! there are any. That is found out while the program runs.

pub(crate) struct Sha256 {
    state: [u32; 8],
    /// What came last and is no whole block yet.
    rest: [u8; BLOCK],
    in_rest: usize,
    total: u64,
}

/// Always this many bytes are worked in at once.
const BLOCK: usize = 64;

const FIRST: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01,
    0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
    0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
    0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08,
    0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Sha256 {
    pub(crate) fn new() -> Self {
        Self { state: FIRST, rest: [0; BLOCK], in_rest: 0, total: 0 }
    }

    pub(crate) fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.in_rest > 0 {
            let (first, later) = data.split_at((BLOCK - self.in_rest).min(data.len()));
            self.rest[self.in_rest..self.in_rest + first.len()].copy_from_slice(first);
            self.in_rest += first.len();
            data = later;
            if self.in_rest < BLOCK {
                return;
            }
            work_in(&mut self.state, &self.rest);
        }
        let (blocks, rest) = data.split_at(data.len() - data.len() % BLOCK);
        work_in(&mut self.state, blocks);
        self.rest[..rest.len()].copy_from_slice(rest);
        self.in_rest = rest.len();
    }

    pub(crate) fn finalize(mut self) -> [u8; 32] {
        // A 1, as many zeros as fit, and the length in bits. That can need one more block.
        let mut last = [0; BLOCK * 2];
        last[..self.in_rest].copy_from_slice(&self.rest[..self.in_rest]);
        last[self.in_rest] = 0x80;
        let size = if self.in_rest < BLOCK - 8 { BLOCK } else { BLOCK * 2 };
        last[size - 8..size].copy_from_slice(&self.total.wrapping_mul(8).to_be_bytes());
        work_in(&mut self.state, &last[..size]);
        let mut hash = [0; 32];
        for (to, word) in hash.chunks_exact_mut(4).zip(self.state) {
            to.copy_from_slice(&word.to_be_bytes());
        }
        hash
    }

    pub(crate) fn hex_digest(self) -> String {
        bytes_to_hex(&self.finalize())
    }
}

pub(crate) fn bytes_to_hex(bytes: &[u8]) -> String {
    let digits = bytes.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    digits.map(|digit| char::from(b"0123456789abcdef"[usize::from(digit)])).collect()
}

/// Works whole blocks into the state.
fn work_in(state: &mut [u32; 8], blocks: &[u8]) {
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if fast::is_possible() {
        // SAFETY: the processor has the instructions.
        unsafe { fast::work_in(state, blocks) };
        return;
    }
    work_in_plain(state, blocks);
}

/// The same for every processor.
fn work_in_plain(state: &mut [u32; 8], blocks: &[u8]) {
    for block in blocks.chunks_exact(BLOCK) {
        let mut w = [0; 64];
        for (word, bytes) in w.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (k, w) in K.iter().zip(&w) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let t1 = h.wrapping_add(s1).wrapping_add((e & f) ^ (!e & g)).wrapping_add(*k).wrapping_add(*w);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
        }
        for (word, new) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *word = word.wrapping_add(new);
        }
    }
}

/// `std/hash` in `runtime/bytes.h` has the same steps in C. The state is `abcd` and `efgh` here.
#[cfg(target_arch = "aarch64")]
mod fast {
    use super::{BLOCK, K};
    use std::arch::aarch64::*;

    pub fn is_possible() -> bool {
        std::arch::is_aarch64_feature_detected!("sha2")
    }

    #[target_feature(enable = "sha2")]
    pub fn work_in(state: &mut [u32; 8], blocks: &[u8]) {
        // SAFETY: the state has eight numbers.
        let (mut abcd, mut efgh) = unsafe { (vld1q_u32(state.as_ptr()), vld1q_u32(state.as_ptr().add(4))) };
        for block in blocks.chunks_exact(BLOCK) {
            let before = (abcd, efgh);
            // SAFETY: a block has four times 16 bytes.
            let load = |i: usize| unsafe { vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(block.as_ptr().add(i * 16)))) };
            let mut w = [load(0), load(1), load(2), load(3)];
            for i in 0..16 {
                // SAFETY: the list has 16 times four numbers.
                let sum = vaddq_u32(w[i % 4], unsafe { vld1q_u32(K.as_ptr().add(i * 4)) });
                (abcd, efgh) = (vsha256hq_u32(abcd, efgh, sum), vsha256h2q_u32(efgh, abcd, sum));
                if i < 12 {
                    w[i % 4] = vsha256su1q_u32(vsha256su0q_u32(w[i % 4], w[(i + 1) % 4]), w[(i + 2) % 4], w[(i + 3) % 4]);
                }
            }
            (abcd, efgh) = (vaddq_u32(abcd, before.0), vaddq_u32(efgh, before.1));
        }
        // SAFETY: the state has eight numbers.
        unsafe {
            vst1q_u32(state.as_mut_ptr(), abcd);
            vst1q_u32(state.as_mut_ptr().add(4), efgh);
        }
    }
}

/// `std/hash` in `runtime/bytes.h` has the same steps in C. The state is `feba` and `hgdc` here, the lowest one first.
#[cfg(target_arch = "x86_64")]
mod fast {
    use super::{BLOCK, K};
    use std::arch::x86_64::*;

    pub fn is_possible() -> bool {
        std::arch::is_x86_feature_detected!("sha") && std::arch::is_x86_feature_detected!("sse4.1")
    }

    #[target_feature(enable = "sha,sse4.1")]
    pub fn work_in(state: &mut [u32; 8], blocks: &[u8]) {
        let [a, b, c, d, e, f, g, h] = state.map(u32::cast_signed);
        let (mut feba, mut hgdc) = (_mm_set_epi32(a, b, e, f), _mm_set_epi32(c, d, g, h));
        // The first byte of each word is its highest one.
        let turned = _mm_set_epi64x(0x0c0d_0e0f_0809_0a0b, 0x0405_0607_0001_0203);
        for block in blocks.chunks_exact(BLOCK) {
            let before = (feba, hgdc);
            // SAFETY: a block has four times 16 bytes, and they can start anywhere.
            let load = |i: usize| _mm_shuffle_epi8(unsafe { _mm_loadu_si128(block.as_ptr().add(i * 16).cast()) }, turned);
            let mut w = [load(0), load(1), load(2), load(3)];
            for i in 0..16 {
                // SAFETY: the list has 16 times four numbers.
                let sum = _mm_add_epi32(w[i % 4], unsafe { _mm_loadu_si128(K.as_ptr().add(i * 4).cast()) });
                // Two rounds each. The new `feba` stands where `hgdc` was, so they change places twice.
                hgdc = _mm_sha256rnds2_epu32(hgdc, feba, sum);
                feba = _mm_sha256rnds2_epu32(feba, hgdc, _mm_shuffle_epi32::<0b1110>(sum));
                if i < 12 {
                    let [a, b, c, d] = [0, 1, 2, 3].map(|n| w[(i + n) % 4]);
                    let sum = _mm_add_epi32(_mm_sha256msg1_epu32(a, b), _mm_alignr_epi8::<4>(d, c));
                    w[i % 4] = _mm_sha256msg2_epu32(sum, d);
                }
            }
            (feba, hgdc) = (_mm_add_epi32(feba, before.0), _mm_add_epi32(hgdc, before.1));
        }
        let numbers = |four: __m128i| {
            let mut to = [0; 4];
            // SAFETY: there is place for four numbers, and they can start anywhere.
            unsafe { _mm_storeu_si128(to.as_mut_ptr().cast(), four) };
            to
        };
        let ([f, e, b, a], [h, g, d, c]) = (numbers(feba), numbers(hgdc));
        *state = [a, b, c, d, e, f, g, h];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each time another number, but the same ones in every run.
    fn random() -> impl FnMut() -> u64 {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        }
    }

    #[test]
    fn known_hashes() {
        let million = vec![b'a'; 1_000_000];
        // The examples of NIST for SHA-256.
        for (text, want) in [
            (&b""[..], "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
            (b"abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            (b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq", "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"),
            (&million, "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"),
        ] {
            let mut hash = Sha256::new();
            hash.update(text);
            assert_eq!(hash.hex_digest(), want);
        }
    }

    /// The instructions of the processor give the same as the code for every processor.
    #[test]
    fn both_ways_give_the_same() {
        let mut next = random();
        for i in 0..2_000 {
            let state: [u32; 8] = std::array::from_fn(|_| next() as u32);
            let start = next() as usize % 16;
            let data: Vec<u8> = (0..start + BLOCK * (i % 20)).map(|_| next() as u8).collect();
            let (mut fast, mut plain) = (state, state);
            work_in(&mut fast, &data[start..]);
            work_in_plain(&mut plain, &data[start..]);
            assert_eq!(fast, plain, "{i}");
        }
    }

    /// However a text is cut, its hash is the same.
    #[test]
    fn in_several_parts() {
        let mut next = random();
        for length in (0..300_usize).chain([4_095, 4_096, 65_537]) {
            let data: Vec<u8> = (0..length).map(|_| next() as u8).collect();
            // By hand: a 1, zeros up to a whole block, and the length.
            let mut whole = [&data[..], &[0x80]].concat();
            whole.resize((length + 9).next_multiple_of(BLOCK) - 8, 0);
            whole.extend((length as u64 * 8).to_be_bytes());
            let mut state = FIRST;
            work_in_plain(&mut state, &whole);
            let want: Vec<u8> = state.iter().flat_map(|word| word.to_be_bytes()).collect();
            for _ in 0..5 {
                let (mut hash, mut left) = (Sha256::new(), &data[..]);
                while !left.is_empty() {
                    let (part, later) = left.split_at((next() as usize % 200).min(left.len()));
                    hash.update(part);
                    left = later;
                }
                assert_eq!(hash.finalize()[..], want, "{length}");
            }
        }
    }
}
