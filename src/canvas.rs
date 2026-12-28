//! Off-screen drawing surface used by the GUI apps.
//!
//! Pixels are stored already encoded for the active framebuffer format, so a
//! finished app frame (or damaged sub-rectangle) can be presented with a fast
//! row copy (`Frame::blit`). All primitives clip to the canvas bounds.

use font8x8::UnicodeFonts;

pub struct Canvas<'a> {
    buf: &'a mut [u32],
    w: i32,
    h: i32,
}

impl<'a> Canvas<'a> {
    pub fn new(buf: &'a mut [u32], w: i32, h: i32) -> Self {
        Canvas { buf, w, h }
    }

    #[inline]
    fn color(rgb: u32) -> u32 {
        crate::fb::encode_rgb(rgb)
    }

    #[inline]
    fn put(&mut self, x: i32, y: i32, color: u32) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            self.buf[(y * self.w + x) as usize] = color;
        }
    }

    #[inline]
    fn fill_row_px(&mut self, x: i32, y: i32, count: i32, color: u32) {
        if y < 0 || y >= self.h || count <= 0 {
            return;
        }
        let x0 = x.max(0);
        let x1 = (x + count).min(self.w);
        if x0 >= x1 {
            return;
        }
        let n = (x1 - x0) as usize;
        let p = unsafe { self.buf.as_mut_ptr().add((y * self.w + x0) as usize) };
        crate::fb::fill_row(p, n, color);
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let color = Self::color(rgb);
        let y0 = y.max(0);
        let y1 = (y + h).min(self.h);
        let x0 = x.max(0);
        let x1 = (x + w).min(self.w);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let count = x1 - x0;
        for yy in y0..y1 {
            self.fill_row_px(x0, yy, count, color);
        }
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, rgb: u32, alpha: u32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || alpha == 0 {
            return;
        }
        let idx = (y * self.w + x) as usize;
        if alpha >= 255 {
            self.buf[idx] = Self::color(rgb);
            return;
        }
        let dst = crate::fb::decode_rgb_with(self.buf[idx], crate::fb::is_rgb());
        let a = alpha.min(255);
        let ia = 255 - a;
        let mut out = 0u32;
        for shift in [16u32, 8, 0] {
            let s = (rgb >> shift) & 0xFF;
            let d = (dst >> shift) & 0xFF;
            let v = (s * a + d * ia + 127) / 255;
            out |= (v & 0xFF) << shift;
        }
        self.buf[idx] = Self::color(out);
    }

    /// Anti-aliased rounded rectangle filled with one colour.
    pub fn round_rect(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, rgb: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let r = r.max(0).min(w / 2).min(h / 2);
        if r <= 1 {
            self.fill_rect(x, y, w, h, rgb);
            return;
        }
        let cw = w - 2 * r;
        let color = Self::color(rgb);
        for ry in 0..h {
            let yy = y + ry;
            if yy < 0 || yy >= self.h {
                continue;
            }
            let top = ry < r;
            let bottom = ry >= h - r;
            if !top && !bottom {
                self.fill_row_px(x, yy, w, color);
                continue;
            }
            if cw > 0 {
                self.fill_row_px(x + r, yy, cw, color);
            }
            let py = if top { ry } else { h - 1 - ry };
            for px in 0..r {
                let cov = crate::fb::round_coverage(px, py, r);
                if cov == 0 {
                    continue;
                }
                let lx = x + px;
                let rx = x + w - 1 - px;
                if cov >= 16 {
                    if lx >= 0 && lx < self.w {
                        self.buf[(yy * self.w + lx) as usize] = color;
                    }
                    if rx >= 0 && rx < self.w {
                        self.buf[(yy * self.w + rx) as usize] = color;
                    }
                } else {
                    let alpha = (cov * 255 + 8) / 16;
                    self.blend_px(lx, yy, rgb, alpha);
                    self.blend_px(rx, yy, rgb, alpha);
                }
            }
        }
    }

    /// Rounded outline of thickness `t`, leaving the interior untouched.
    pub fn round_outline(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        r: i32,
        t: i32,
        rgb: u32,
    ) {
        if w <= 0 || h <= 0 || t <= 0 {
            return;
        }
        let r = r.max(0).min(w / 2).min(h / 2);
        let t = t.min(w / 2).min(h / 2).max(1);
        let iw = w - 2 * t;
        let ih = h - 2 * t;
        let ir = (r - t).max(0);
        let color = Self::color(rgb);
        for ry in 0..h {
            let (ox0, ox1) = crate::fb::round_span(w, h, r, ry);
            if ry >= t && ry < h - t && iw > 0 && ih > 0 {
                let (ix0, ix1) = crate::fb::round_span(iw, ih, ir, ry - t);
                let ix0 = ix0 + t;
                let ix1 = ix1 + t;
                if ix0 > ox0 {
                    self.fill_row_px(x + ox0, y + ry, ix0 - ox0, color);
                }
                if ox1 > ix1 {
                    self.fill_row_px(x + ix1, y + ry, ox1 - ix1, color);
                }
            } else {
                self.fill_row_px(x + ox0, y + ry, ox1 - ox0, color);
            }
        }
    }

    pub fn clear(&mut self, rgb: u32) {
        self.fill_rect(0, 0, self.w, self.h, rgb);
    }

    /// Draw `s` using the 8x8 bitmap font at `scale`x. With `bg = None`
    /// only foreground pixels are touched. Glyph scanlines are assembled in a
    /// small scratch buffer and copied per run, avoiding per-pixel bounds
    /// checks and branches in the hot text path.
    pub fn text(&mut self, x: i32, y: i32, s: &str, scale: i32, fg_rgb: u32, bg_rgb: Option<u32>) {
        let scale = scale.max(1);
        let fg = Self::color(fg_rgb);
        let bg = bg_rgb.map(Self::color);
        let step = 8 * scale;
        let mut px = x;
        if scale <= 4 {
            let mut rowbuf = [0u32; 32];
            for ch in s.chars() {
                if px >= self.w {
                    break;
                }
                if px + step > 0 {
                    let glyph = font8x8::BASIC_FONTS.get(ch).unwrap_or([0u8; 8]);
                    let x0 = px.max(0);
                    let x1 = (px + step).min(self.w);
                    if x0 < x1 {
                        let clip_w = (x1 - x0) as usize;
                        let src_off = (x0 - px) as usize;
                        match bg {
                            Some(bg) => {
                                for (r, &bits) in glyph.iter().enumerate() {
                                    let py0 = y + r as i32 * scale;
                                    if py0 >= self.h {
                                        break;
                                    }
                                    let py1 = (py0 + scale).min(self.h);
                                    if py1 <= 0 {
                                        continue;
                                    }
                                    if py1 <= py0 {
                                        continue;
                                    }
                                    for bit in 0..8 {
                                        let c = if bits & (1 << bit) != 0 { fg } else { bg };
                                        for k in 0..scale as usize {
                                            rowbuf[bit * scale as usize + k] = c;
                                        }
                                    }
                                    for yy in py0.max(0)..py1 {
                                        let dst = unsafe {
                                            self.buf
                                                .as_mut_ptr()
                                                .add((yy * self.w + x0) as usize)
                                        };
                                        let src = unsafe { rowbuf.as_ptr().add(src_off) };
                                        crate::fb::copy_row(dst, src, clip_w);
                                    }
                                }
                            }
                            None => {
                                for (r, &bits) in glyph.iter().enumerate() {
                                    let py0 = y + r as i32 * scale;
                                    if py0 >= self.h {
                                        break;
                                    }
                                    let py1 = (py0 + scale).min(self.h);
                                    if py1 <= 0 || py1 <= py0 {
                                        continue;
                                    }
                                    let mut bit = 0;
                                    while bit < 8 {
                                        if bits & (1 << bit) == 0 {
                                            bit += 1;
                                            continue;
                                        }
                                        let start = bit;
                                        while bit < 8 && bits & (1 << bit) != 0 {
                                            bit += 1;
                                        }
                                        let gx0 = px + start * scale;
                                        let gx1 = px + bit * scale;
                                        let cx0 = gx0.max(0);
                                        let cx1 = gx1.min(self.w);
                                        if cx0 < cx1 {
                                            for yy in py0.max(0)..py1 {
                                                let dst = unsafe {
                                                    self.buf
                                                        .as_mut_ptr()
                                                        .add((yy * self.w + cx0) as usize)
                                                };
                                                crate::fb::fill_row(
                                                    dst,
                                                    (cx1 - cx0) as usize,
                                                    fg,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                px += step;
            }
            return;
        }
        for ch in s.chars() {
            let glyph = font8x8::BASIC_FONTS.get(ch).unwrap_or([0u8; 8]);
            for (r, bits) in glyph.iter().enumerate() {
                let py0 = y + r as i32 * scale;
                if py0 >= self.h {
                    break;
                }
                if py0 + scale <= 0 {
                    continue;
                }
                for bit in 0..8 {
                    let on = bits & (1 << bit) != 0;
                    let color = if on {
                        fg
                    } else {
                        match bg {
                            Some(c) => c,
                            None => continue,
                        }
                    };
                    let px0 = px + bit as i32 * scale;
                    if px0 >= self.w {
                        break;
                    }
                    if px0 + scale <= 0 {
                        continue;
                    }
                    for yy in py0..(py0 + scale).min(self.h) {
                        if yy < 0 {
                            continue;
                        }
                        let row = (yy * self.w) as usize;
                        for xx in px0..(px0 + scale).min(self.w) {
                            if xx >= 0 {
                                self.buf[row + xx as usize] = color;
                            }
                        }
                    }
                }
            }
            px += step;
            if px >= self.w {
                break;
            }
        }
    }

    #[inline]
    fn line_px(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) {
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let mut x = x0;
        let mut y = y0;
        loop {
            self.put(x, y, color);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, rgb: u32) {
        let color = Self::color(rgb);
        self.line_px(x0, y0, x1, y1, color);
    }

    /// Draw a line by stamping a `t`x`t` square at each Bresenham point.
    pub fn thick_line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, t: i32, rgb: u32) {
        let t = t.max(1);
        let half = t / 2;
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let mut x = x0;
        let mut y = y0;
        loop {
            self.fill_rect(x - half, y - half, t, t, rgb);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// Draw a line with a round brush of radius `r` at each point.
    pub fn brush_line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, r: i32, rgb: u32) {
        let r = r.max(1);
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let mut x = x0;
        let mut y = y0;
        loop {
            self.disc(x, y, r, rgb);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    pub fn disc(&mut self, cx: i32, cy: i32, r: i32, rgb: u32) {
        if r <= 0 {
            return;
        }
        let color = Self::color(rgb);
        let rr = r * r;
        for dy in -r..=r {
            let rem = rr - dy * dy;
            if rem < 0 {
                continue;
            }
            let dx = isqrt(rem as u32) as i32;
            self.fill_row_px(cx - dx, cy + dy, dx * 2 + 1, color);
        }
    }

    /// Draw a ring of radius `r` and thickness `t` using midpoint circles.
    pub fn circle(&mut self, cx: i32, cy: i32, r: i32, t: i32, rgb: u32) {
        if r <= 0 || t <= 0 {
            return;
        }
        let color = Self::color(rgb);
        let half = t / 2;
        let mut x = r;
        let mut y = 0;
        let mut err = 1 - r;
        while x >= y {
            let pts = [
                (cx + x, cy + y),
                (cx + y, cy + x),
                (cx - y, cy + x),
                (cx - x, cy + y),
                (cx - x, cy - y),
                (cx - y, cy - x),
                (cx + y, cy - x),
                (cx + x, cy - y),
            ];
            for &(px, py) in pts.iter() {
                if t == 1 {
                    self.put(px, py, color);
                } else {
                    self.fill_rect(px - half, py - half, t, t, rgb);
                }
            }
            y += 1;
            if err < 0 {
                err += 2 * y + 1;
            } else {
                x -= 1;
                err += 2 * (y - x) + 1;
            }
        }
    }

    /// Copy a rectangle of already-encoded pixels from `src` (with stride
    /// `src_w`) onto this canvas at (dx, dy), clipping to the canvas bounds.
    pub fn put_image(&mut self, dx: i32, dy: i32, src: &[u32], src_w: i32, src_h: i32) {
        let src_h = src_h.min(src.len() as i32 / src_w.max(1));
        for sy in 0..src_h {
            let y = dy + sy;
            if y < 0 || y >= self.h {
                continue;
            }
            let x0 = dx.max(0);
            let x1 = (dx + src_w).min(self.w);
            if x0 >= x1 {
                continue;
            }
            let sx0 = x0 - dx;
            let count = (x1 - x0) as usize;
            let dst = unsafe { self.buf.as_mut_ptr().add((y * self.w + x0) as usize) };
            let s = unsafe { src.as_ptr().add((sy * src_w + sx0) as usize) };
            crate::fb::copy_row(dst, s, count);
        }
    }
}

fn isqrt(n: u32) -> u32 {
    if n == 0 {
        return 0;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}
