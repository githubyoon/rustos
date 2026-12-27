//! Additional GNU coreutils-compatible hash and encoding commands.
//!
//! Implemented in Rust from the algorithms and CLI behaviour of GNU coreutils
//! (`sha224sum`, `sha384sum`, `sha512sum`, `b2sum`, `basenc`, `sum`).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::*;
use crate::kprintln;

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 15) as usize] as char);
    }
    s
}

// ---------------------------------------------------------------------------
// SHA-2 (224/256 share the 32-bit core, 384/512 share the 64-bit core)
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
    0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
    0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
    0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
    0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2,
];

fn sha256_core(data: &[u8], iv: [u32; 8]) -> [u32; 8] {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let mut h = iv;
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i*4], chunk[i*4+1], chunk[i*4+2], chunk[i*4+3]]);
        }
        for i in 16..64 {
            let s0 = w[i-15].rotate_right(7) ^ w[i-15].rotate_right(18) ^ (w[i-15] >> 3);
            let s1 = w[i-2].rotate_right(17) ^ w[i-2].rotate_right(19) ^ (w[i-2] >> 10);
            w[i] = w[i-16].wrapping_add(s0).wrapping_add(w[i-7]).wrapping_add(s1);
        }
        let mut a = h[0]; let mut b = h[1]; let mut c = h[2]; let mut d = h[3];
        let mut e = h[4]; let mut f = h[5]; let mut g = h[6]; let mut hh = h[7];
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA256_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a); h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c); h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e); h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g); h[7] = h[7].wrapping_add(hh);
    }
    h
}

fn sha224(data: &[u8]) -> Vec<u8> {
    let h = sha256_core(data, [
        0xc1059ed8,0x367cd507,0x3070dd17,0xf70e5939,
        0xffc00b31,0x68581511,0x64f98fa7,0xbefa4fa4,
    ]);
    let mut out = Vec::with_capacity(28);
    for x in &h[..7] { out.extend_from_slice(&x.to_be_bytes()); }
    out
}

const SHA512_K: [u64; 80] = [
    0x428a2f98d728ae22,0x7137449123ef65cd,0xb5c0fbcfec4d3b2f,0xe9b5dba58189dbbc,
    0x3956c25bf348b538,0x59f111f1b605d019,0x923f82a4af194f9b,0xab1c5ed5da6d8118,
    0xd807aa98a3030242,0x12835b0145706fbe,0x243185be4ee4b28c,0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f,0x80deb1fe3b1696b1,0x9bdc06a725c71235,0xc19bf174cf692694,
    0xe49b69c19ef14ad2,0xefbe4786384f25e3,0x0fc19dc68b8cd5b5,0x240ca1cc77ac9c65,
    0x2de92c6f592b0275,0x4a7484aa6ea6e483,0x5cb0a9dcbd41fbd4,0x76f988da831153b5,
    0x983e5152ee66dfab,0xa831c66d2db43210,0xb00327c898fb213f,0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2,0xd5a79147930aa725,0x06ca6351e003826f,0x142929670a0e6e70,
    0x27b70a8546d22ffc,0x2e1b21385c26c926,0x4d2c6dfc5ac42aed,0x53380d139d95b3df,
    0x650a73548baf63de,0x766a0abb3c77b2a8,0x81c2c92e47edaee6,0x92722c851482353b,
    0xa2bfe8a14cf10364,0xa81a664bbc423001,0xc24b8b70d0f89791,0xc76c51a30654be30,
    0xd192e819d6ef5218,0xd69906245565a910,0xf40e35855771202a,0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8,0x1e376c085141ab53,0x2748774cdf8eeb99,0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63,0x4ed8aa4ae3418acb,0x5b9cca4f7763e373,0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc,0x78a5636f43172f60,0x84c87814a1f0ab72,0x8cc702081a6439ec,
    0x90befffa23631e28,0xa4506cebde82bde9,0xbef9a3f7b2c67915,0xc67178f2e372532b,
    0xca273eceea26619c,0xd186b8c721c0c207,0xeada7dd6cde0eb1e,0xf57d4f7fee6ed178,
    0x06f067aa72176fba,0x0a637dc5a2c898a6,0x113f9804bef90dae,0x1b710b35131c471b,
    0x28db77f523047d84,0x32caab7b40c72493,0x3c9ebe0a15c9bebc,0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6,0x597f299cfc657e2a,0x5fcb6fab3ad6faec,0x6c44198c4a475817,
];

fn sha512_core(data: &[u8], iv: [u64; 8]) -> [u64; 8] {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u128).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 128 != 112 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let mut h = iv;
    for chunk in msg.chunks_exact(128) {
        let mut w = [0u64; 80];
        for i in 0..16 {
            w[i] = u64::from_be_bytes([
                chunk[i*8], chunk[i*8+1], chunk[i*8+2], chunk[i*8+3],
                chunk[i*8+4], chunk[i*8+5], chunk[i*8+6], chunk[i*8+7],
            ]);
        }
        for i in 16..80 {
            let s0 = w[i-15].rotate_right(1) ^ w[i-15].rotate_right(8) ^ (w[i-15] >> 7);
            let s1 = w[i-2].rotate_right(19) ^ w[i-2].rotate_right(61) ^ (w[i-2] >> 6);
            w[i] = w[i-16].wrapping_add(s0).wrapping_add(w[i-7]).wrapping_add(s1);
        }
        let mut a = h[0]; let mut b = h[1]; let mut c = h[2]; let mut d = h[3];
        let mut e = h[4]; let mut f = h[5]; let mut g = h[6]; let mut hh = h[7];
        for i in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA512_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a); h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c); h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e); h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g); h[7] = h[7].wrapping_add(hh);
    }
    h
}

fn sha384(data: &[u8]) -> Vec<u8> {
    let h = sha512_core(data, [
        0xcbbb9d5dc1059ed8,0x629a292a367cd507,0x9159015a3070dd17,0x152fecd8f70e5939,
        0x67332667ffc00b31,0x8eb44a8768581511,0xdb0c2e0d64f98fa7,0x47b5481dbefa4fa4,
    ]);
    let mut out = Vec::with_capacity(48);
    for x in &h[..6] { out.extend_from_slice(&x.to_be_bytes()); }
    out
}

fn sha512(data: &[u8]) -> Vec<u8> {
    let h = sha512_core(data, [
        0x6a09e667f3bcc908,0xbb67ae8584caa73b,0x3c6ef372fe94f82b,0xa54ff53a5f1d36f1,
        0x510e527fade682d1,0x9b05688c2b3e6c1f,0x1f83d9abfb41bd6b,0x5be0cd19137e2179,
    ]);
    let mut out = Vec::with_capacity(64);
    for x in &h { out.extend_from_slice(&x.to_be_bytes()); }
    out
}

// ---------------------------------------------------------------------------
// BLAKE2b (RFC 7693)
// ---------------------------------------------------------------------------

const BLAKE2B_IV: [u64; 8] = [
    0x6a09e667f3bcc908,0xbb67ae8584caa73b,0x3c6ef372fe94f82b,0xa54ff53a5f1d36f1,
    0x510e527fade682d1,0x9b05688c2b3e6c1f,0x1f83d9abfb41bd6b,0x5be0cd19137e2179,
];

const BLAKE2B_SIGMA: [[usize; 16]; 12] = [
    [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15],
    [14,10,4,8,9,15,13,6,1,12,0,2,11,7,5,3],
    [11,8,12,0,5,2,15,13,10,14,3,6,7,1,9,4],
    [7,9,3,1,13,12,11,14,2,6,5,10,4,0,15,8],
    [9,0,5,7,2,4,10,15,14,1,11,12,6,8,3,13],
    [2,12,6,10,0,11,8,3,4,13,7,5,15,14,1,9],
    [12,5,1,15,14,13,4,10,0,7,6,3,9,2,8,11],
    [13,11,7,14,12,1,3,9,5,0,15,4,8,6,2,10],
    [6,15,14,9,11,3,0,8,12,2,13,7,1,4,10,5],
    [10,2,8,4,7,6,1,5,15,11,9,14,3,12,13,0],
    [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15],
    [14,10,4,8,9,15,13,6,1,12,0,2,11,7,5,3],
];

fn blake2b_compress(h: &mut [u64; 8], block: &[u8; 128], t: u128, last: bool) {
    let mut m = [0u64; 16];
    for i in 0..16 {
        m[i] = u64::from_le_bytes([
            block[i*8], block[i*8+1], block[i*8+2], block[i*8+3],
            block[i*8+4], block[i*8+5], block[i*8+6], block[i*8+7],
        ]);
    }
    let mut v = [0u64; 16];
    v[..8].copy_from_slice(h);
    v[8..].copy_from_slice(&BLAKE2B_IV);
    v[12] ^= t as u64;
    v[13] ^= (t >> 64) as u64;
    if last { v[14] = !v[14]; }
    fn g(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
        v[d] = (v[d] ^ v[a]).rotate_right(32);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(24);
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
        v[d] = (v[d] ^ v[a]).rotate_right(16);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(63);
    }
    for r in 0..12 {
        let s = &BLAKE2B_SIGMA[r];
        g(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
        g(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
        g(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
        g(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
        g(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
        g(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
        g(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
        g(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
    }
    for i in 0..8 {
        h[i] ^= v[i] ^ v[i + 8];
    }
}

fn blake2b(data: &[u8], outlen: usize) -> Vec<u8> {
    let mut h = BLAKE2B_IV;
    h[0] ^= 0x0101_0000u64 ^ outlen as u64;
    let mut offset = 0usize;
    let mut t: u128 = 0;
    while data.len() - offset > 128 {
        let mut block = [0u8; 128];
        block.copy_from_slice(&data[offset..offset + 128]);
        t += 128;
        blake2b_compress(&mut h, &block, t, false);
        offset += 128;
    }
    let mut block = [0u8; 128];
    let rem = data.len() - offset;
    block[..rem].copy_from_slice(&data[offset..]);
    t += rem as u128;
    blake2b_compress(&mut h, &block, t, true);
    let mut out = Vec::with_capacity(64);
    for x in &h { out.extend_from_slice(&x.to_le_bytes()); }
    out.truncate(outlen);
    out
}

// ---------------------------------------------------------------------------
// Hash command driver
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Alg {
    Sha224,
    Sha384,
    Sha512,
    Blake2b(usize),
}

impl Alg {
    fn title(self) -> &'static str {
        match self {
            Alg::Sha224 => "SHA224",
            Alg::Sha384 => "SHA384",
            Alg::Sha512 => "SHA512",
            Alg::Blake2b(_) => "BLAKE2b",
        }
    }
    fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            Alg::Sha224 => sha224(data),
            Alg::Sha384 => sha384(data),
            Alg::Sha512 => sha512(data),
            Alg::Blake2b(n) => blake2b(data, n),
        }
    }
}

fn hash_files(cmd: &str, alg: Alg, rest: &str) {
    let args = split_args(rest);
    let mut binary = false;
    let mut tag = false;
    let mut check = false;
    let mut quiet = false;
    let mut status = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { files.extend_from_slice(&args[i + 1..]); break; }
        if a == "--binary" || a == "-b" { binary = true; }
        else if a == "--text" || a == "-t" { binary = false; }
        else if a == "--tag" { tag = true; }
        else if a == "--check" || a == "-c" { check = true; }
        else if a == "--quiet" || a == "-w" || a == "--warn" { quiet = true; }
        else if a == "--status" { status = true; }
        else if a == "--strict" || a == "--ignore-missing" { }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'b' => binary = true,
                    't' => binary = false,
                    'c' => check = true,
                    'w' => quiet = true,
                    _ => { usage(cmd, &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage(cmd, &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() { files.push("-".to_string()); }
    if check {
        for cf in &files {
            let Some(cdata) = read_file(cmd, cf) else { continue; };
            for line in split_lines(&cdata) {
                let line_s = String::from_utf8_lossy(line);
                let trimmed = line_s.trim();
                if trimmed.is_empty() { continue; }
                // Support both GNU "HASH  FILE" and BSD "TAG (FILE) = HASH".
                let mut rest_name = "";
                let mut expected = String::new();
                let mut parsed = false;
                if let Some(eq) = trimmed.rfind(" = ") {
                    let left = &trimmed[..eq];
                    let rhs = &trimmed[eq + 3..];
                    if let Some(op) = left.find(" (") {
                        if left.ends_with(')') {
                            expected = rhs.to_ascii_lowercase();
                            rest_name = &left[op + 2..left.len() - 1];
                            parsed = true;
                        }
                    }
                }
                if !parsed {
                    let mut it = trimmed.splitn(2, char::is_whitespace);
                    expected = match it.next() { Some(v) => v.to_ascii_lowercase(), None => continue };
                    let r = match it.next() { Some(v) => v.trim_start(), None => { if !status { kprintln!("{}: improperly formatted checksum line", cf); } continue; } };
                    rest_name = r.strip_prefix('*').unwrap_or(r).trim_start();
                }
                let Some(data) = read_file(cmd, rest_name) else { continue; };
                let actual = to_hex(&alg.digest(&data));
                if actual == expected {
                    if !quiet && !status { kprintln!("{}: OK", rest_name); }
                } else if !status {
                    kprintln!("{}: FAILED", rest_name);
                }
            }
        }
        return;
    }
    for f in &files {
        let Some(data) = read_file(cmd, f) else { continue; };
        let hx = to_hex(&alg.digest(&data));
        if tag {
            kprintln!("{} ({}) = {}", alg.title(), f, hx);
        } else {
            kprintln!("{}{}{}", hx, if binary { " *" } else { "  " }, f);
        }
    }
}

pub fn cmd_sha224sum(rest: &str) -> () { hash_files("sha224sum", Alg::Sha224, rest); }
pub fn cmd_sha384sum(rest: &str) -> () { hash_files("sha384sum", Alg::Sha384, rest); }
pub fn cmd_sha512sum(rest: &str) -> () { hash_files("sha512sum", Alg::Sha512, rest); }

pub fn cmd_b2sum(rest: &str) -> () {
    let args = split_args(rest);
    let mut bits: usize = 512;
    let mut pass: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "-l" || a == "--length" {
            i += 1;
            if i >= args.len() { usage("b2sum", "option requires an argument -- 'l'"); return; }
            match args[i].parse::<usize>() {
                Ok(v) if v >= 8 && v <= 512 && v % 8 == 0 => bits = v,
                _ => { usage("b2sum", &format!("invalid length: '{}'", args[i])); return; }
            }
        } else if let Some(v) = a.strip_prefix("--length=") {
            match v.parse::<usize>() {
                Ok(n) if n >= 8 && n <= 512 && n % 8 == 0 => bits = n,
                _ => { usage("b2sum", &format!("invalid length: '{}'", v)); return; }
            }
        } else if a.starts_with("-l") && a.len() > 2 {
            let v = &a[2..];
            match v.parse::<usize>() {
                Ok(n) if n >= 8 && n <= 512 && n % 8 == 0 => bits = n,
                _ => { usage("b2sum", &format!("invalid length: '{}'", v)); return; }
            }
        } else {
            pass.push(a.clone());
        }
        i += 1;
    }
    let rebuilt = pass.join(" ");
    hash_files("b2sum", Alg::Blake2b(bits / 8), &rebuilt);
}

// ---------------------------------------------------------------------------
// sum (BSD and System V checksums)
// ---------------------------------------------------------------------------

pub fn cmd_sum(rest: &str) -> () {
    let args = split_args(rest);
    let mut sysv = false;
    let mut files: Vec<String> = Vec::new();
    for a in &args {
        if a == "--" { continue; }
        if a == "-r" || a == "--bsd" { sysv = false; }
        else if a == "-s" || a == "--sysv" { sysv = true; }
        else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'r' => sysv = false,
                    's' => sysv = true,
                    _ => { usage("sum", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with("--") {
            usage("sum", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
    }
    let implicit = files.is_empty();
    if implicit { files.push("-".to_string()); }
    for f in &files {
        let Some(data) = read_file("sum", f) else { continue; };
        if sysv {
            let mut s: u32 = 0;
            for &b in &data { s = s.wrapping_add(b as u32); }
            let csum = (s & 0xffff) + (s >> 16);
            let blocks = (data.len() + 511) / 512;
            if implicit {
                kprintln!("{} {}", csum, blocks);
            } else {
                kprintln!("{} {} {}", csum, blocks, f);
            }
        } else {
            let mut s: u32 = 0;
            for &b in &data {
                s = (s >> 1) | ((s & 1) << 15);
                s = (s + b as u32) & 0xffff;
            }
            let blocks = (data.len() + 1023) / 1024;
            if implicit {
                kprintln!("{:05} {:5}", s, blocks);
            } else {
                kprintln!("{:05} {:5} {}", s, blocks, f);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// basenc (base16/base32/base32hex/base64/base64url/base2/z85/base58)
// ---------------------------------------------------------------------------

fn encode_generic(data: &[u8], alphabet: &[u8], bits: u32, wrap: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mask = (1u64 << bits) - 1;
    let mut acc: u64 = 0;
    let mut nbits = 0u32;
    let mut col = 0usize;
    let chars_per_group: usize = if bits == 6 { 4 } else if bits == 5 { 8 } else { 0 };
    let mut in_group = 0usize;
    let put = |out: &mut Vec<u8>, c: u8, col: &mut usize| {
        if wrap > 0 && *col == wrap { out.push(b'\n'); *col = 0; }
        out.push(c);
        *col += 1;
    };
    for &b in data {
        acc = (acc << 8) | b as u64;
        nbits += 8;
        while nbits >= bits {
            nbits -= bits;
            let idx = ((acc >> nbits) & mask) as usize;
            put(&mut out, alphabet[idx], &mut col);
            in_group += 1;
            if chars_per_group > 0 && in_group == chars_per_group { in_group = 0; }
        }
    }
    if nbits > 0 {
        let idx = ((acc << (bits - nbits)) & mask) as usize;
        put(&mut out, alphabet[idx], &mut col);
        in_group += 1;
        if chars_per_group > 0 && in_group == chars_per_group { in_group = 0; }
    }
    if chars_per_group > 0 {
        while in_group != 0 {
            put(&mut out, b'=', &mut col);
            in_group += 1;
            if in_group == chars_per_group { in_group = 0; }
        }
    }
    if wrap > 0 && !out.is_empty() && *out.last().unwrap() != b'\n' {
        out.push(b'\n');
    }
    out
}

fn decode_generic(cmd: &str, data: &[u8], alphabet: &[u8], bits: u32, ignore_garbage: bool) -> Option<Vec<u8>> {
    let mut rev = [255u8; 256];
    for (i, &c) in alphabet.iter().enumerate() { rev[c as usize] = i as u8; }
    let mut out = Vec::new();
    let mut acc: u64 = 0;
    let mut nbits = 0u32;
    let mut pad = 0usize;
    for &b in data {
        if b == b'=' { if !ignore_garbage { pad += 1; } continue; }
        if b == b'\n' || b == b'\r' || b == b' ' || b == b'\t' { continue; }
        let v = rev[b as usize];
        if v == 255 {
            if ignore_garbage { continue; }
            kprintln!("{}: invalid input", cmd);
            return None;
        }
        if pad > 0 {
            if ignore_garbage { continue; }
            kprintln!("{}: invalid input", cmd);
            return None;
        }
        acc = (acc << bits) | v as u64;
        nbits += bits;
        while nbits >= 8 {
            nbits -= 8;
            out.push(((acc >> nbits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn encode_base16(data: &[u8], wrap: usize) -> Vec<u8> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = Vec::new();
    for (i, &b) in data.iter().enumerate() {
        if wrap > 0 && i > 0 && i % wrap == 0 { out.push(b'\n'); }
        out.push(HEX[(b >> 4) as usize]);
        out.push(HEX[(b & 15) as usize]);
    }
    if wrap > 0 && wrap % 2 == 0 && data.len() * 2 > wrap && (data.len() * 2) % wrap == 0 {
        // GNU basenc wraps lines without a trailing empty line.
    }
    if wrap > 0 && !out.is_empty() && *out.last().unwrap() != b'\n' { out.push(b'\n'); }
    out
}

fn encode_base2(data: &[u8], msb: bool, wrap: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut col = 0usize;
    for &b in data {
        for k in 0..8 {
            let bit = if msb { (b >> (7 - k)) & 1 } else { (b >> k) & 1 };
            if wrap > 0 && col == wrap { out.push(b'\n'); col = 0; }
            out.push(b'0' + bit);
            col += 1;
        }
    }
    if wrap > 0 && !out.is_empty() && *out.last().unwrap() != b'\n' { out.push(b'\n'); }
    out
}

fn encode_z85(data: &[u8]) -> Option<Vec<u8>> {
    const A: &[u8; 85] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?&<>()[]{}@%$#";
    if data.len() % 4 != 0 { return None; }
    let mut out = Vec::new();
    for chunk in data.chunks_exact(4) {
        let mut v = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let mut digits = [0u8; 5];
        for j in (0..5).rev() {
            digits[j] = A[(v % 85) as usize];
            v /= 85;
        }
        out.extend_from_slice(&digits);
    }
    out.push(b'\n');
    Some(out)
}

fn encode_base58(data: &[u8]) -> Vec<u8> {
    const A: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let zeros = data.iter().take_while(|&&b| b == 0).count();
    let mut digits: Vec<u8> = Vec::new();
    for &b in &data[zeros..] {
        let mut carry = b as u32;
        for d in digits.iter_mut() {
            carry += (*d as u32) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let mut out = Vec::new();
    for _ in 0..zeros { out.push(b'1'); }
    for &d in digits.iter().rev() { out.push(A[d as usize]); }
    out.push(b'\n');
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Enc {
    Base64,
    Base64Url,
    Base32,
    Base32Hex,
    Base16,
    Base2Msb,
    Base2Lsb,
    Z85,
    Base58,
}

pub fn cmd_basenc(rest: &str) -> () {
    let args = split_args(rest);
    let mut enc: Option<Enc> = None;
    let mut decode = false;
    let mut ignore_garbage = false;
    let mut wrap: usize = 76;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" { files.extend_from_slice(&args[i + 1..]); break; }
        if a == "-d" || a == "--decode" { decode = true; }
        else if a == "-i" || a == "--ignore-garbage" { ignore_garbage = true; }
        else if a == "--base64" { enc = Some(Enc::Base64); }
        else if a == "--base64url" { enc = Some(Enc::Base64Url); }
        else if a == "--base32" { enc = Some(Enc::Base32); }
        else if a == "--base32hex" { enc = Some(Enc::Base32Hex); }
        else if a == "--base16" { enc = Some(Enc::Base16); }
        else if a == "--base2msbf" { enc = Some(Enc::Base2Msb); }
        else if a == "--base2lsbf" { enc = Some(Enc::Base2Lsb); }
        else if a == "--z85" { enc = Some(Enc::Z85); }
        else if a == "--base58" { enc = Some(Enc::Base58); }
        else if a == "-w" || a == "--wrap" {
            i += 1;
            if i >= args.len() { usage("basenc", "option requires an argument -- 'w'"); return; }
            match args[i].parse::<usize>() {
                Ok(v) => wrap = v,
                Err(_) => { usage("basenc", "invalid wrap size"); return; }
            }
        } else if let Some(v) = a.strip_prefix("--wrap=") {
            match v.parse::<usize>() {
                Ok(n) => wrap = n,
                Err(_) => { usage("basenc", "invalid wrap size"); return; }
            }
        } else if a.starts_with("-w") && a.len() > 2 {
            match a[2..].parse::<usize>() {
                Ok(n) => wrap = n,
                Err(_) => { usage("basenc", "invalid wrap size"); return; }
            }
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'd' => decode = true,
                    'i' => ignore_garbage = true,
                    _ => { usage("basenc", &format!("invalid option -- '{}'", c)); return; }
                }
            }
        } else if a.starts_with('-') && a != "-" {
            usage("basenc", &format!("unrecognized option '{}'", a));
            return;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    let Some(kind) = enc else {
        usage("basenc", "missing encoding type");
        return;
    };
    if files.len() > 1 { usage("basenc", "extra operand"); return; }
    let file = files.first().cloned().unwrap_or_else(|| "-".to_string());
    let Some(data) = read_file("basenc", &file) else { return; };
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const B64U: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    const B32H: &[u8; 32] = b"0123456789ABCDEFGHIJKLMNOPQRSTUV";
    if decode {
        let out = match kind {
            Enc::Base64 => decode_generic("basenc", &data, B64, 6, ignore_garbage),
            Enc::Base64Url => decode_generic("basenc", &data, B64U, 6, ignore_garbage),
            Enc::Base32 => decode_generic("basenc", &data, B32, 5, ignore_garbage),
            Enc::Base32Hex => decode_generic("basenc", &data, B32H, 5, ignore_garbage),
            Enc::Base16 => {
                let mut out = Vec::new();
                let mut hi: Option<u8> = None;
                let mut bad = false;
                for &b in &data {
                    if b == b'\n' || b == b'\r' || b == b' ' || b == b'\t' { continue; }
                    let v = match b {
                        b'0'..=b'9' => b - b'0',
                        b'a'..=b'f' => b - b'a' + 10,
                        b'A'..=b'F' => b - b'A' + 10,
                        _ => { if ignore_garbage { continue; } bad = true; break; }
                    };
                    if let Some(h) = hi.take() { out.push((h << 4) | v); } else { hi = Some(v); }
                }
                if bad { kprintln!("basenc: invalid input"); None } else { Some(out) }
            }
            Enc::Base2Msb | Enc::Base2Lsb => {
                let msb = kind == Enc::Base2Msb;
                let mut out = Vec::new();
                let mut cur = 0u8;
                let mut n = 0u32;
                let mut bad = false;
                for &b in &data {
                    if b == b'\n' || b == b'\r' || b == b' ' || b == b'\t' { continue; }
                    let bit = match b { b'0' => 0u8, b'1' => 1u8, _ => { if ignore_garbage { continue; } bad = true; break; } };
                    if msb { cur = (cur << 1) | bit; } else { cur |= bit << n; }
                    n += 1;
                    if n == 8 { out.push(cur); cur = 0; n = 0; }
                }
                if bad { kprintln!("basenc: invalid input"); None } else { Some(out) }
            }
            Enc::Z85 => {
                const A: &[u8; 85] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?&<>()[]{}@%$#";
                let mut rev = [255u8; 256];
                for (i, &c) in A.iter().enumerate() { rev[c as usize] = i as u8; }
                if data.len() % 5 != 0 {
                    kprintln!("basenc: invalid input (length must be multiple of 5 characters)");
                    return;
                }
                let mut out = Vec::new();
                for chunk in data.chunks_exact(5) {
                    let mut v: u64 = 0;
                    let mut bad = false;
                    for &c in chunk {
                        let d = rev[c as usize];
                        if d == 255 { bad = true; break; }
                        v = v * 85 + d as u64;
                    }
                    if bad || v > 0xffff_ffff { kprintln!("basenc: invalid input"); return; }
                    out.extend_from_slice(&(v as u32).to_be_bytes());
                }
                Some(out)
            }
            Enc::Base58 => {
                const A: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
                let mut rev = [255u8; 256];
                for (i, &c) in A.iter().enumerate() { rev[c as usize] = i as u8; }
                let zeros = data.iter().take_while(|&&b| b == b'1').count();
                let mut bytes: Vec<u8> = Vec::new();
                for &c in &data[zeros..] {
                    if c == b'\n' || c == b'\r' { continue; }
                    let d = rev[c as usize];
                    if d == 255 { kprintln!("basenc: invalid input"); return; }
                    let mut carry = d as u32;
                    for b in bytes.iter_mut() {
                        carry += (*b as u32) * 58;
                        *b = (carry & 0xff) as u8;
                        carry >>= 8;
                    }
                    while carry > 0 { bytes.push((carry & 0xff) as u8); carry >>= 8; }
                }
                let mut out = Vec::new();
                for _ in 0..zeros { out.push(0); }
                for &b in bytes.iter().rev() { out.push(b); }
                Some(out)
            }
        };
        if let Some(out) = out { print_bytes(&out); }
    } else {
        let out = match kind {
            Enc::Base64 => encode_generic(&data, B64, 6, wrap),
            Enc::Base64Url => encode_generic(&data, B64U, 6, wrap),
            Enc::Base32 => encode_generic(&data, B32, 5, wrap),
            Enc::Base32Hex => encode_generic(&data, B32H, 5, wrap),
            Enc::Base16 => encode_base16(&data, wrap),
            Enc::Base2Msb => encode_base2(&data, true, wrap),
            Enc::Base2Lsb => encode_base2(&data, false, wrap),
            Enc::Z85 => match encode_z85(&data) {
                Some(v) => v,
                None => { kprintln!("basenc: invalid input (length must be multiple of 4 bytes)"); return; }
            },
            Enc::Base58 => encode_base58(&data),
        };
        print_bytes(&out);
    }
}

