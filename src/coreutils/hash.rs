//! Hashing and binary encoding coreutils commands (md5sum, sha1sum,
//! sha256sum, cksum, base64, base32).

use alloc::string::String;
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

fn pad_le(data: &[u8], block: usize) -> Vec<u8> {
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % block != block - 8 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    msg
}

fn pad_be(data: &[u8], block: usize, len_bytes: usize) -> Vec<u8> {
    let bit_len = (data.len() as u128).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % block != block - len_bytes {
        msg.push(0);
    }
    let le = bit_len.to_be_bytes();
    msg.extend_from_slice(&le[16 - len_bytes..]);
    msg
}

// ---------------------------------------------------------------------------
// MD5
// ---------------------------------------------------------------------------

fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7,12,17,22, 7,12,17,22, 7,12,17,22, 7,12,17,22,
        5,9,14,20, 5,9,14,20, 5,9,14,20, 5,9,14,20,
        4,11,16,23, 4,11,16,23, 4,11,16,23, 4,11,16,23,
        6,10,15,21, 6,10,15,21, 6,10,15,21, 6,10,15,21,
    ];
    const K: [u32; 64] = [
        0xd76aa478,0xe8c7b756,0x242070db,0xc1bdceee,0xf57c0faf,0x4787c62a,0xa8304613,0xfd469501,
        0x698098d8,0x8b44f7af,0xffff5bb1,0x895cd7be,0x6b901122,0xfd987193,0xa679438e,0x49b40821,
        0xf61e2562,0xc040b340,0x265e5a51,0xe9b6c7aa,0xd62f105d,0x02441453,0xd8a1e681,0xe7d3fbc8,
        0x21e1cde6,0xc33707d6,0xf4d50d87,0x455a14ed,0xa9e3e905,0xfcefa3f8,0x676f02d9,0x8d2a4c8a,
        0xfffa3942,0x8771f681,0x6d9d6122,0xfde5380c,0xa4beea44,0x4bdecfa9,0xf6bb4b60,0xbebfbc70,
        0x289b7ec6,0xeaa127fa,0xd4ef3085,0x04881d05,0xd9d4d039,0xe6db99e5,0x1fa27cf8,0xc4ac5665,
        0xf4292244,0x432aff97,0xab9423a7,0xfc93a039,0x655b59c3,0x8f0ccc92,0xffeff47d,0x85845dd1,
        0x6fa87e4f,0xfe2ce6e0,0xa3014314,0x4e0811a1,0xf7537e82,0xbd3af235,0x2ad7d2bb,0xeb86d391,
    ];
    let msg = pad_le(data, 64);
    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([chunk[i*4], chunk[i*4+1], chunk[i*4+2], chunk[i*4+3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f2 = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f2.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

// ---------------------------------------------------------------------------
// SHA-1
// ---------------------------------------------------------------------------

fn sha1(data: &[u8]) -> [u8; 20] {
    let msg = pad_be(data, 64, 8);
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i*4], chunk[i*4+1], chunk[i*4+2], chunk[i*4+3]]);
        }
        for i in 16..80 {
            w[i] = (w[i-3] ^ w[i-8] ^ w[i-14] ^ w[i-16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(w[i]);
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

// ---------------------------------------------------------------------------
// SHA-256
// ---------------------------------------------------------------------------

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
        0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
        0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
        0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
        0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
        0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
        0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
        0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2,
    ];
    let msg = pad_be(data, 64, 8);
    let mut h: [u32; 8] = [
        0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,
        0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19,
    ];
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
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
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
    let mut out = [0u8; 32];
    for i in 0..8 {
        out[i*4..i*4+4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// POSIX cksum (CRC-32, polynomial 0x04C11DB7, MSB-first)
// ---------------------------------------------------------------------------

fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    for n in 0..256u32 {
        let mut c = n << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 { (c << 1) ^ 0x04C11DB7 } else { c << 1 };
        }
        table[n as usize] = c;
    }
    table
}

fn cksum(data: &[u8]) -> u32 {
    let table = crc_table();
    let mut crc: u32 = 0;
    for &b in data {
        crc = (crc << 8) ^ table[(((crc >> 24) as u8) ^ b) as usize];
    }
    let mut len = data.len() as u64;
    loop {
        let b = (len & 0xFF) as u8;
        crc = (crc << 8) ^ table[(((crc >> 24) as u8) ^ b) as usize];
        len >>= 8;
        if len == 0 {
            break;
        }
    }
    !crc
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HashAlg { Md5, Sha1, Sha256 }

impl HashAlg {
    fn name(self) -> &'static str {
        match self { HashAlg::Md5 => "MD5", HashAlg::Sha1 => "SHA1", HashAlg::Sha256 => "SHA256" }
    }
    fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            HashAlg::Md5 => md5(data).to_vec(),
            HashAlg::Sha1 => sha1(data).to_vec(),
            HashAlg::Sha256 => sha256(data).to_vec(),
        }
    }
}

fn hashsum(cmd: &str, alg: HashAlg, rest: &str) {
    let args = split_args(rest);
    let mut binary = false;
    let mut tag = false;
    let mut files: Vec<String> = Vec::new();
    let mut check = false;
    let mut quiet = false;
    let mut _status = false;
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "--binary" || a == "-b" { binary = true; }
        else if a == "--text" || a == "-t" { binary = false; }
        else if a == "--tag" { tag = true; }
        else if a == "--check" || a == "-c" { check = true; }
        else if a == "--quiet" || a == "--warn" { quiet = true; }
        else if a == "--status" { _status = true; }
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
                let mut it = trimmed.splitn(2, char::is_whitespace);
                let expected = match it.next() { Some(v) => v.to_ascii_lowercase(), None => continue };
                let rest = match it.next() { Some(v) => v.trim_start(), None => { kprintln!("{}: improperly formatted checksum line", cf); continue; } };
                let name = rest.strip_prefix('*').unwrap_or(rest).trim_start();
                let Some(data) = read_file(cmd, name) else { continue; };
                let actual = to_hex(&alg.digest(&data));
                if actual == expected {
                    if !quiet { kprintln!("{}: OK", name); }
                } else {
                    kprintln!("{}: FAILED", name);
                }
            }
        }
        return;
    }
    for f in &files {
        let Some(data) = read_file(cmd, f) else { continue; };
        let hx = to_hex(&alg.digest(&data));
        if tag {
            kprintln!("{} ({}) = {}", alg.name(), f, hx);
        } else {
            kprintln!("{}{}{}", hx, if binary { " *" } else { "  " }, f);
        }
    }
}

pub fn cmd_md5sum(rest: &str) -> () { hashsum("md5sum", HashAlg::Md5, rest); }
pub fn cmd_sha1sum(rest: &str) -> () { hashsum("sha1sum", HashAlg::Sha1, rest); }
pub fn cmd_sha256sum(rest: &str) -> () { hashsum("sha256sum", HashAlg::Sha256, rest); }

pub fn cmd_cksum(rest: &str) -> () {
    let args = split_args(rest);
    let mut files: Vec<String> = Vec::new();
    for a in &args {
        if a == "--" { continue; }
        if a.starts_with('-') && a != "-" {
            usage("cksum", &format!("invalid option '{}'", a));
            return;
        }
        files.push(a.clone());
    }
    let implicit_stdin = files.is_empty();
    if implicit_stdin { files.push("-".to_string()); }
    for f in &files {
        let Some(data) = read_file("cksum", f) else { continue; };
        if implicit_stdin {
            kprintln!("{} {}", cksum(&data), data.len());
        } else {
            kprintln!("{} {} {}", cksum(&data), data.len(), f);
        }
    }
}

// ---------------------------------------------------------------------------
// base64 / base32
// ---------------------------------------------------------------------------

fn encode_bits(data: &[u8], alphabet: &[u8], bits_per_char: u32, wrap: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mask = (1u32 << bits_per_char) - 1;
    let mut acc: u32 = 0;
    let mut nbits = 0u32;
    let mut col = 0usize;
    let chars_per_group = if bits_per_char == 6 { 4 } else { 8 };
    let mut in_group = 0usize;
    let put = |out: &mut Vec<u8>, c: u8, col: &mut usize| {
        if wrap > 0 && *col == wrap {
            out.push(b'\n');
            *col = 0;
        }
        out.push(c);
        *col += 1;
    };
    for &b in data {
        acc = (acc << 8) | b as u32;
        nbits += 8;
        while nbits >= bits_per_char {
            nbits -= bits_per_char;
            let idx = ((acc >> nbits) & mask) as usize;
            put(&mut out, alphabet[idx], &mut col);
            in_group += 1;
            if in_group == chars_per_group { in_group = 0; }
        }
    }
    if nbits > 0 {
        let idx = ((acc << (bits_per_char - nbits)) & mask) as usize;
        put(&mut out, alphabet[idx], &mut col);
        in_group += 1;
        if in_group == chars_per_group { in_group = 0; }
    }
    // Pad to a complete quantum.
    while in_group != 0 {
        put(&mut out, b'=', &mut col);
        in_group += 1;
        if in_group == chars_per_group { in_group = 0; }
    }
    if wrap > 0 && !out.is_empty() {
        if *out.last().unwrap() != b'\n' { out.push(b'\n'); }
    }
    out
}

fn decode_bits(cmd: &str, data: &[u8], alphabet: &[u8], bits_per_char: u32, ignore_garbage: bool) -> Option<Vec<u8>> {
    let mut rev = [255u8; 256];
    for (i, &c) in alphabet.iter().enumerate() { rev[c as usize] = i as u8; }
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut nbits = 0u32;
    let mut pad = 0usize;
    let mask = (1u32 << bits_per_char) - 1;
    for &b in data {
        if b == b'=' {
            pad += 1;
            continue;
        }
        if b == b'\n' || b == b'\r' || b == b' ' || b == b'\t' {
            if pad > 0 && !ignore_garbage { }
            continue;
        }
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
        acc = (acc << bits_per_char) | v as u32;
        nbits += bits_per_char;
        if nbits >= 8 {
            nbits -= 8;
            out.push(((acc >> nbits) & 0xff) as u8);
        }
    }
    let _ = (mask, pad);
    Some(out)
}

fn base_cmd(cmd: &str, alphabet: &[u8], bits_per_char: u32, rest: &str) {
    let args = split_args(rest);
    let mut decode = false;
    let mut ignore_garbage = false;
    let mut wrap: usize = 76;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            files.extend_from_slice(&args[i + 1..]);
            break;
        }
        if a == "-d" || a == "--decode" { decode = true; }
        else if a == "-i" || a == "--ignore-garbage" { ignore_garbage = true; }
        else if a == "-w" || a == "--wrap" {
            i += 1;
            if i >= args.len() { usage(cmd, "option requires an argument -- 'w'"); return; }
            wrap = match args[i].parse() { Ok(v) => v, Err(_) => { usage(cmd, "invalid wrap size"); return; } };
        } else if let Some(v) = a.strip_prefix("--wrap=") {
            wrap = match v.parse() { Ok(v) => v, Err(_) => { usage(cmd, "invalid wrap size"); return; } };
        } else if a.starts_with("-w") && a.len() > 2 {
            wrap = match a[2..].parse() { Ok(v) => v, Err(_) => { usage(cmd, "invalid wrap size"); return; } };
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            for c in a[1..].chars() {
                match c {
                    'd' => decode = true,
                    'i' => ignore_garbage = true,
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
    if files.len() > 1 {
        usage(cmd, "extra operand");
        return;
    }
    if files.is_empty() { files.push("-".to_string()); }
    let Some(f) = files.first() else { return; };
    let Some(data) = read_file(cmd, f) else { return; };
    if decode {
        if let Some(out) = decode_bits(cmd, &data, alphabet, bits_per_char, ignore_garbage) {
            print_bytes(&out);
        }
    } else {
        let out = encode_bits(&data, alphabet, bits_per_char, wrap);
        print_bytes(&out);
    }
}

pub fn cmd_base64(rest: &str) -> () {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    base_cmd("base64", ALPHABET, 6, rest);
}

pub fn cmd_base32(rest: &str) -> () {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    base_cmd("base32", ALPHABET, 5, rest);
}

