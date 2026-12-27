//! CPUID probe for the `cpu` command.

use core::arch::x86_64::{__cpuid, __cpuid_count};

pub struct CpuInfo {
    pub vendor: [u8; 12],
    pub brand: [u8; 48],
    pub brand_len: usize,
    pub max_leaf: u32,
    pub max_ext_leaf: u32,
    pub family: u32,
    pub model: u32,
    pub stepping: u32,
    pub sse: bool,
    pub sse2: bool,
    pub sse3: bool,
    pub ssse3: bool,
    pub sse41: bool,
    pub sse42: bool,
    pub avx: bool,
    pub long_mode: bool,
    pub hypervisor: bool,
    pub hv_vendor: [u8; 12],
    pub hv_signature: u32,
}

impl CpuInfo {
    pub fn vendor_str(&self) -> &str {
        core::str::from_utf8(&self.vendor).unwrap_or("unknown").trim()
    }

    pub fn brand_str(&self) -> &str {
        core::str::from_utf8(&self.brand[..self.brand_len]).unwrap_or("").trim()
    }

    pub fn hv_vendor_str(&self) -> &str {
        core::str::from_utf8(&self.hv_vendor).unwrap_or("").trim()
    }
}

pub fn probe() -> CpuInfo {
    let leaf0 = __cpuid(0);
    let mut vendor = [0u8; 12];
    vendor[0..4].copy_from_slice(&leaf0.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&leaf0.edx.to_le_bytes());
    vendor[8..12].copy_from_slice(&leaf0.ecx.to_le_bytes());

    let max_leaf = leaf0.eax;
    let leaf1 = if max_leaf >= 1 { __cpuid(1) } else { __cpuid(0) };

    let family = ((leaf1.eax >> 8) & 0xF) + if (leaf1.eax >> 8) & 0xF == 0xF { (leaf1.eax >> 20) & 0xFF } else { 0 };
    let model = ((leaf1.eax >> 4) & 0xF) | if (leaf1.eax >> 8) & 0xF == 0x6 || (leaf1.eax >> 8) & 0xF == 0xF { ((leaf1.eax >> 16) & 0xF) << 4 } else { 0 };
    let stepping = leaf1.eax & 0xF;

    let ext0 = __cpuid(0x8000_0000);
    let max_ext_leaf = ext0.eax;
    let mut long_mode = false;
    if max_ext_leaf >= 0x8000_0001 {
        let ext1 = __cpuid(0x8000_0001);
        long_mode = ext1.edx & (1 << 29) != 0;
    }

    let mut brand = [0u8; 48];
    let mut brand_len = 0usize;
    if max_ext_leaf >= 0x8000_0004 {
        for (i, leaf) in [0x8000_0002u32, 0x8000_0003, 0x8000_0004].iter().enumerate() {
            let r = __cpuid(*leaf);
            let bytes = [
                r.eax.to_le_bytes(),
                r.ebx.to_le_bytes(),
                r.ecx.to_le_bytes(),
                r.edx.to_le_bytes(),
            ];
            for (j, chunk) in bytes.iter().enumerate() {
                let off = i * 16 + j * 4;
                brand[off..off + 4].copy_from_slice(chunk);
            }
        }
        brand_len = 48;
        // Trim leading NULs/spaces by shifting left.
        let mut start = 0;
        while start < brand_len && (brand[start] == 0 || brand[start] == b' ') {
            start += 1;
        }
        if start > 0 {
            for i in start..brand_len {
                brand[i - start] = brand[i];
            }
            brand_len -= start;
        }
        while brand_len > 0 && (brand[brand_len - 1] == 0 || brand[brand_len - 1] == b' ') {
            brand_len -= 1;
        }
    }

    let hypervisor = leaf1.ecx & (1 << 31) != 0;
    let mut hv_vendor = [0u8; 12];
    let mut hv_signature = 0;
    if hypervisor {
        let hv = __cpuid_count(0x4000_0000, 0);
        hv_signature = hv.eax;
        hv_vendor[0..4].copy_from_slice(&hv.ebx.to_le_bytes());
        hv_vendor[4..8].copy_from_slice(&hv.ecx.to_le_bytes());
        hv_vendor[8..12].copy_from_slice(&hv.edx.to_le_bytes());
    }

    CpuInfo {
        vendor,
        brand,
        brand_len,
        max_leaf,
        max_ext_leaf,
        family,
        model,
        stepping,
        sse: leaf1.edx & (1 << 25) != 0,
        sse2: leaf1.edx & (1 << 26) != 0,
        sse3: leaf1.ecx & (1 << 0) != 0,
        ssse3: leaf1.ecx & (1 << 9) != 0,
        sse41: leaf1.ecx & (1 << 19) != 0,
        sse42: leaf1.ecx & (1 << 20) != 0,
        avx: leaf1.ecx & (1 << 28) != 0,
        long_mode,
        hypervisor,
        hv_vendor,
        hv_signature,
    }
}
