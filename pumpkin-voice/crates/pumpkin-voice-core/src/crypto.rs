//! Pure-Rust RFC 6234 SHA-256, RFC 2104 HMAC-SHA256, constant-time comparison,
//! persistent device token derivation, and Rhai-compatible 4-digit `/voice` code math.

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
    0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// Compute SHA-256 digest of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut state = H0;
    let bit_len = (data.len() as u64).wrapping_mul(8);

    let full_chunks = data.len() / 64;
    for i in 0..full_chunks {
        compress(&mut state, &data[i * 64..(i + 1) * 64]);
    }

    let rem = &data[full_chunks * 64..];
    let mut block = [0u8; 128];
    block[..rem.len()].copy_from_slice(rem);
    block[rem.len()] = 0x80;

    let pad_blocks = if rem.len() < 56 { 1 } else { 2 };
    let total_len = pad_blocks * 64;
    block[total_len - 8..total_len].copy_from_slice(&bit_len.to_be_bytes());

    compress(&mut state, &block[0..64]);
    if pad_blocks == 2 {
        compress(&mut state, &block[64..128]);
    }

    let mut out = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn compress(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            block[i * 4],
            block[i * 4 + 1],
            block[i * 4 + 2],
            block[i * 4 + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// Compute HMAC-SHA256(key, msg).
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha256(key);
        k_block[..32].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }

    let mut inner = Vec::with_capacity(64 + msg.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(msg);
    let inner_hash = sha256(&inner);

    let mut outer = [0u8; 96];
    outer[..64].copy_from_slice(&opad);
    outer[64..96].copy_from_slice(&inner_hash);
    sha256(&outer)
}

/// Constant-time comparison of two equal-length byte slices.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Derive a 32-byte persistent device token bound to `(master_secret, username_lower, generation)`.
pub fn derive_device_token(master_secret: &[u8], username: &str, generation: u32) -> [u8; 32] {
    let mut msg = Vec::with_capacity(username.len() + 16);
    msg.extend_from_slice(b"pv01:device:");
    for b in username.as_bytes() {
        msg.push(b.to_ascii_lowercase());
    }
    msg.push(b':');
    msg.extend_from_slice(&generation.to_be_bytes());
    hmac_sha256(master_secret, &msg)
}

/// Time-windowed 4-digit `/voice` verification code (`1000..=9999`), designed to be
/// 100% bit-exact with the PumpkinPocket Rhai `voice_bridge` script using only
/// signed 64-bit integer arithmetic (`i64`) and ASCII character mapping.
pub const VOICE_CODE_WINDOW_SECS: u64 = 120;

/// Alphabet used in both Rust and Rhai for deterministic username hashing (indices 1..=38).
const CODE_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_.";

pub fn compute_voice_code(username: &str, unix_secs: u64, seed: i64) -> u16 {
    let window = (unix_secs / VOICE_CODE_WINDOW_SECS) as i64;
    compute_voice_code_for_window(username, window, seed)
}

pub fn compute_voice_code_for_window(username: &str, window: i64, seed: i64) -> u16 {
    let mut h: i64 = (seed ^ (window.wrapping_mul(1_000_003))) & 0x7fff_ffff;
    for b in username.as_bytes() {
        let low = b.to_ascii_lowercase();
        let idx = CODE_ALPHABET
            .iter()
            .position(|&c| c == low)
            .map(|p| (p + 1) as i64)
            .unwrap_or(39);
        h = (h.wrapping_mul(131).wrapping_add(idx).wrapping_add(17)) % 2_147_483_647;
    }
    h = (h.wrapping_mul(48_271).wrapping_add(window.wrapping_mul(7_919))) % 2_147_483_647;
    if h < 0 {
        h = -h;
    }
    (1000 + (h % 9000)) as u16
}

/// Verify a 4-digit `/voice` code allowing current window, previous window, and +1 skew.
pub fn verify_voice_code(username: &str, code: u16, unix_secs: u64, seed: i64) -> bool {
    if !(1000..=9999).contains(&code) {
        return false;
    }
    let window = (unix_secs / VOICE_CODE_WINDOW_SECS) as i64;
    for delta in [-1i64, 0, 1] {
        if compute_voice_code_for_window(username, window + delta, seed) == code {
            return true;
        }
    }
    false
}

/// Hex-encode bytes to lowercase string.
pub fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_rfc_vectors() {
        assert_eq!(
            to_hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            to_hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            to_hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn hmac_sha256_rfc4231_case2() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            to_hex(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn voice_code_case_insensitive_and_windowed() {
        let seed = 847_291_513i64;
        let now = 1_797_810_000u64;
        let c1 = compute_voice_code("DON_GAMER", now, seed);
        let c2 = compute_voice_code("don_gamer", now, seed);
        assert_eq!(c1, c2);
        assert!((1000..=9999).contains(&c1));
        assert!(verify_voice_code("DON_GAMER", c1, now + 100, seed));
        assert!(!verify_voice_code("OtherPlayer", c1, now, seed));
        assert!(!verify_voice_code("DON_GAMER", c1, now + 600, seed));
    }

    #[test]
    fn device_token_deterministic_and_ct() {
        let t1 = derive_device_token(b"secret", "DON_GAMER", 1);
        let t2 = derive_device_token(b"secret", "don_gamer", 1);
        let t3 = derive_device_token(b"secret", "don_gamer", 2);
        assert!(ct_eq(&t1, &t2));
        assert!(!ct_eq(&t1, &t3));
    }
}
