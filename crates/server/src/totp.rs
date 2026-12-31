//! Pure-Rust RFC 6238 TOTP (Google Authenticator / Authy / 1Password compatible),
//! RFC 4648 Base32, local SVG QR code rendering, and single-use recovery backup codes.

use qrcode::render::svg;
use qrcode::QrCode;
use rand::RngCore;
use sha2::{Digest, Sha256};

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
pub const TOTP_PERIOD_SECS: u64 = 30;

/// Generate a fresh 160-bit (20-byte) cryptographic TOTP secret encoded as Base32 (no padding).
pub fn generate_secret() -> String {
    let mut bytes = [0u8; 20];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    base32_encode(&bytes)
}

/// Build a standard `otpauth://totp/...` URI accepted by Google Authenticator, Authy, 1Password, etc.
pub fn otpauth_uri(issuer: &str, username: &str, secret_b32: &str) -> String {
    let clean_issuer = issuer.trim();
    let issuer_use = if clean_issuer.is_empty() {
        "openendpoint"
    } else {
        clean_issuer
    };
    let enc_issuer = pct_encode(issuer_use);
    let enc_user = pct_encode(username.trim());
    format!(
        "otpauth://totp/{enc_issuer}:{enc_user}?secret={secret_b32}&issuer={enc_issuer}&algorithm=SHA1&digits=6&period=30"
    )
}

/// Render an `otpauth://` URI into a crisp, self-contained SVG QR code locally on the server
/// (secrets never touch any external QR API).
pub fn render_qr_svg(uri: &str) -> Result<String, String> {
    let code = QrCode::new(uri.as_bytes()).map_err(|e| format!("qr generation failed: {e}"))?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(210, 210)
        .quiet_zone(true)
        .dark_color(svg::Color("#111827"))
        .light_color(svg::Color("#ffffff"))
        .build())
}

/// Verify a 6-digit TOTP code against `secret_b32` with ±1 step (±30s) clock-skew tolerance.
/// Returns `Some(matched_time_step)` on success so callers can prevent replay of that time step.
pub fn verify_code(secret_b32: &str, code: &str, unix_secs: u64) -> Option<u64> {
    let normalized: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    if normalized.len() != 6 {
        return None;
    }
    let key = base32_decode(secret_b32)?;
    let now_step = unix_secs / TOTP_PERIOD_SECS;
    for offset in [-1i64, 0, 1] {
        let step = (now_step as i64).saturating_add(offset);
        if step < 0 {
            continue;
        }
        let step_u = step as u64;
        let expected = format!("{:06}", hotp_sha1(&key, step_u) % 1_000_000);
        if constant_time_eq(normalized.as_bytes(), expected.as_bytes()) {
            return Some(step_u);
        }
    }
    None
}

/// Generate 8 human-friendly single-use recovery backup codes (e.g. `A7K9-M2P4`).
pub fn generate_recovery_codes() -> Vec<String> {
    // Ambiguous characters (0/O, 1/I/L) omitted for easy manual typing.
    const CHARS: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
    let mut rng = rand::rngs::OsRng;
    let mut out = Vec::with_capacity(8);
    for _ in 0..8 {
        let mut raw = [0u8; 8];
        rng.fill_bytes(&mut raw);
        let s: String = raw
            .iter()
            .map(|b| CHARS[(*b as usize) % CHARS.len()] as char)
            .collect();
        out.push(format!("{}-{}", &s[0..4], &s[4..8]));
    }
    out
}

/// Hash a recovery code salted with `user_id` for database storage.
pub fn hash_recovery_code(user_id: &str, code: &str) -> String {
    let clean: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let mut h = Sha256::new();
    h.update(b"oe-recovery-v1:");
    h.update(user_id.as_bytes());
    h.update(b":");
    h.update(clean.as_bytes());
    hex::encode(h.finalize())
}

// ---------------------------------------------------------------------------
// RFC 4226 HOTP / RFC 2104 HMAC-SHA1 / RFC 3174 SHA-1 / RFC 4648 Base32
// ---------------------------------------------------------------------------

fn hotp_sha1(key: &[u8], counter: u64) -> u32 {
    let msg = counter.to_be_bytes();
    let mac = hmac_sha1(key, &msg);
    let offset = (mac[19] & 0x0f) as usize;
    ((u32::from(mac[offset]) & 0x7f) << 24)
        | (u32::from(mac[offset + 1]) << 16)
        | (u32::from(mac[offset + 2]) << 8)
        | u32::from(mac[offset + 3])
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha1(key);
        k_block[..20].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0u8; 64];
    let mut opad = [0u8; 64];
    for i in 0..64 {
        ipad[i] = k_block[i] ^ 0x36;
        opad[i] = k_block[i] ^ 0x5c;
    }
    let mut inner = Vec::with_capacity(64 + msg.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(msg);
    let inner_hash = sha1(&inner);

    let mut outer = [0u8; 84];
    outer[..64].copy_from_slice(&opad);
    outer[64..].copy_from_slice(&inner_hash);
    sha1(&outer)
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC_u32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 8 + 4) / 5);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for &b in data {
        buf = (buf << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let idx = ((buf >> bits) & 0x1f) as usize;
            out.push(BASE32_ALPHABET[idx] as char);
        }
    }
    if bits > 0 {
        let idx = ((buf << (5 - bits)) & 0x1f) as usize;
        out.push(BASE32_ALPHABET[idx] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 5 / 8);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for ch in s.bytes() {
        if ch == b'=' || ch.is_ascii_whitespace() || ch == b'-' {
            continue;
        }
        let val = match ch.to_ascii_uppercase() {
            b'A'..=b'Z' => ch.to_ascii_uppercase() - b'A',
            b'2'..=b'7' => (ch - b'2') + 26,
            _ => return None,
        };
        buf = (buf << 5) | u32::from(val);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_sha1_vectors() {
        // RFC 6238 Appendix B test key: ASCII "12345678901234567890"
        let key = b"12345678901234567890";
        let secret = base32_encode(key);
        assert_eq!(base32_decode(&secret).unwrap(), key);

        // RFC 6238 8-digit vectors truncated to last 6 digits (standard Google Authenticator 6-digit TOTP)
        let vectors = [
            (59u64, "287082"),
            (1_111_111_109u64, "081804"),
            (1_111_111_111u64, "050471"),
            (1_234_567_890u64, "005924"),
            (2_000_000_000u64, "279037"),
        ];
        for (ts, expected) in vectors {
            assert_eq!(
                verify_code(&secret, expected, ts),
                Some(ts / 30),
                "failed vector at ts={ts}"
            );
        }
        assert!(verify_code(&secret, "999999", 59).is_none());
    }

    #[test]
    fn qr_svg_renders() {
        let secret = generate_secret();
        let uri = otpauth_uri("openendpoint", "admin", &secret);
        let svg = render_qr_svg(&uri).unwrap();
        assert!(svg.contains("<svg") && svg.contains("</svg>"));
    }
}
