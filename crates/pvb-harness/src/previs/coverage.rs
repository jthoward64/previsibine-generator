// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Coverage buffers on the 64 x 64 view grid, their 32-byte-unit pool, and the portal raster.

pub const GRID: i32 = 64;
const UNITS: u32 = 1024;

/// Pixel rect, max exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        Rect { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) }
    }

    /// The 8 x 4 pixel block rect holding it, in pixels.
    pub fn blocks(&self) -> Rect {
        Rect { x0: self.x0 & !7, y0: self.y0 & !3, x1: (self.x1 + 7) & !7, y1: (self.y1 + 3) & !3 }
    }

    fn union(&self, o: &Rect) -> Rect {
        Rect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }

    fn units(&self) -> u32 {
        let blocks = ((self.x1 - self.x0) / 8 * ((self.y1 - self.y0) / 4)) as u32;
        (blocks * 4 + 31) >> 5
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Buf {
    None,
    /// Pool units from `start`.
    Units(u32, u32),
    /// The shared all-ones buffer: everything inside `rect` is open.
    Ones,
}

/// A cell entry's coverage. Bit x of row y is pixel (x, y); only pixels inside `rect` are meaningful.
#[derive(Clone)]
pub struct Cov {
    pub rect: Rect,
    bits: [u64; GRID as usize],
    buf: Buf,
}

impl Default for Cov {
    fn default() -> Self {
        Self { rect: Rect { x0: 0, y0: 0, x1: 0, y1: 0 }, bits: [0; GRID as usize], buf: Buf::None }
    }
}

impl Cov {
    pub fn get(&self, x: i32, y: i32) -> bool {
        let r = &self.rect;
        if x < r.x0 || x >= r.x1 || y < r.y0 || y >= r.y1 {
            return false;
        }
        self.buf == Buf::Ones || self.bits[y as usize] >> x & 1 != 0
    }

    /// Every set pixel.
    pub fn pixels(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        let r = self.rect;
        (r.y0..r.y1).flat_map(move |y| (r.x0..r.x1).map(move |x| (x, y))).filter(|&(x, y)| self.get(x, y))
    }

    /// Whether any pixel of `r` is set.
    pub fn any(&self, r: &Rect) -> bool {
        let r = r.intersect(&self.rect);
        if r.is_empty() {
            return false;
        }
        if self.buf == Buf::Ones {
            return true;
        }
        let mask = row_mask(r.x0, r.x1);
        (r.y0..r.y1).any(|y| self.bits[y as usize] & mask != 0)
    }

    /// Sets every pixel of `r` (a start cell's coverage); the buffer must already hold `r`.
    pub fn fill(&mut self, r: &Rect) {
        let mask = row_mask(r.x0, r.x1);
        for y in r.y0..r.y1 {
            self.bits[y as usize] |= mask;
        }
    }

    /// ORs `src` in; whether that set new pixels.
    pub fn blit(&mut self, src: &Cov) -> bool {
        if self.buf == Buf::Ones {
            return false;
        }
        let mut added = false;
        let r = src.rect.intersect(&self.rect);
        for y in r.y0..r.y1 {
            let s = if src.buf == Buf::Ones { row_mask(r.x0, r.x1) } else { src.bits[y as usize] & row_mask(r.x0, r.x1) };
            let d = &mut self.bits[y as usize];
            added |= s & !*d != 0;
            *d |= s;
        }
        added
    }

    /// ORs in the pixels of the 4 x 4 tiles over `r` that lie inside all four `lines` (conservatively, any part of
    /// the pixel) and are set in `src`; whether that set new pixels.
    pub fn raster(&mut self, src: &Cov, r: &Rect, lines: &[[f32; 3]; 4]) -> bool {
        if self.buf == Buf::Ones {
            return false;
        }
        let t = Rect { x0: r.x0 & !3, y0: r.y0 & !3, x1: (r.x1 + 3) & !3, y1: (r.y1 + 3) & !3 }.intersect(&self.rect);
        // per edge: value at pixel (0, 0)'s centre minus half the pixel's extent, and steps per pixel
        let edges: Vec<(f32, f32, f32)> = lines
            .iter()
            .map(|&[a, b, c]| {
                let (a, b) = (a * 0.03125, b * 0.03125);
                (c - 31.5 * a - 31.5 * b - 0.5 * (a.abs() + b.abs()).max(f32::EPSILON), a, b)
            })
            .collect();
        let mut added = false;
        for y in t.y0..t.y1 {
            let mut row = 0u64;
            for x in t.x0..t.x1 {
                if src.get(x, y) && edges.iter().all(|&(c, a, b)| c + a * (x as f32) + b * (y as f32) < 0.0) {
                    row |= 1 << x;
                }
            }
            let d = &mut self.bits[y as usize];
            added |= row & !*d != 0;
            *d |= row;
        }
        added
    }
}

fn row_mask(x0: i32, x1: i32) -> u64 {
    if x0 >= x1 {
        return 0;
    }
    let hi = if x1 >= 64 { u64::MAX } else { (1u64 << x1) - 1 };
    hi & !((1u64 << x0) - 1)
}

/// The 32 KB coverage pool of one query job: a bitmap growing up from the bump index and intra-tile buffers taken
/// from the top, which are never released before the tile ends.
pub struct Pool {
    map: [u32; (UNITS / 32) as usize],
    bump: u32,
    top: u32,
}

impl Default for Pool {
    fn default() -> Self {
        Self { map: [0; (UNITS / 32) as usize], bump: 0, top: UNITS }
    }
}

impl Pool {
    fn bit(&self, u: u32) -> bool {
        self.map[(u >> 5) as usize] >> (u & 31) & 1 != 0
    }

    fn mark(&mut self, start: u32, n: u32, on: bool) {
        for u in start..start + n {
            let w = &mut self.map[(u >> 5) as usize];
            if on {
                *w |= 1 << (u & 31);
            } else {
                *w &= !(1 << (u & 31));
            }
        }
    }

    fn alloc(&mut self, n: u32, intra: bool) -> Option<u32> {
        let mut gap = self.top - self.bump;
        while gap < n && self.bump > 0 && !self.bit(self.bump - 1) {
            self.bump -= 1;
            gap += 1;
        }
        if n <= gap {
            if intra {
                self.top -= n;
                return Some(self.top);
            }
            let start = self.bump;
            self.bump += n;
            self.mark(start, n, true);
            return Some(start);
        }
        // first fit below the top, whole words only
        let limit = self.top & !31;
        let mut run = 0;
        for u in 0..limit {
            if self.bit(u) {
                run = 0;
                continue;
            }
            run += 1;
            if run == n {
                let start = u + 1 - n;
                self.bump = self.bump.max(start + n);
                self.mark(start, n, true);
                return Some(start);
            }
        }
        None
    }

    fn release(&mut self, start: u32, n: u32) {
        if start < self.bump {
            self.mark(start, n, false);
            if start + n == self.bump {
                self.bump = start;
            }
        }
    }

    /// Frees `c`'s buffer.
    pub fn free(&mut self, c: &mut Cov) {
        if let Buf::Units(s, n) = c.buf {
            self.release(s, n);
        }
        *c = Cov::default();
    }

    /// Grows `c` to hold `r` (a block rect). False when it holds or now gets the all-ones buffer, whose rect still
    /// grows.
    pub fn ensure(&mut self, c: &mut Cov, r: &Rect, intra: bool) -> bool {
        if c.buf == Buf::None {
            c.rect = *r;
            c.bits = [0; GRID as usize];
            return match self.alloc(r.units(), intra) {
                Some(s) => {
                    c.buf = Buf::Units(s, r.units());
                    true
                }
                None => {
                    c.buf = Buf::Ones;
                    false
                }
            };
        }
        let u = c.rect.union(r);
        if u == c.rect {
            return true;
        }
        let old_units = c.rect.units();
        c.rect = u;
        let Buf::Units(start, n) = c.buf else { return false };
        if u.units() > old_units {
            match self.alloc(u.units(), intra) {
                Some(s) => {
                    self.release(start, n);
                    c.buf = Buf::Units(s, u.units());
                }
                None => {
                    self.release(start, n);
                    c.buf = Buf::Ones;
                    return false;
                }
            }
        }
        true
    }

    /// Tile end: intra-tile buffers from the top are free again.
    pub fn end_tile(&mut self) {
        self.top = UNITS;
    }
}
