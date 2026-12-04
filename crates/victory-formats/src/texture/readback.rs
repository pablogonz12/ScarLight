//! Commit only the texels actually returned, not a snapshot of their allocation.

use super::{Error, Layout};

const BITS: usize = u64::BITS as usize;

/// CPU-side staging for any number of subresources from the same texture.
/// Delay every destination write until all returned subresources have tiled.
pub struct TexelReadback<'a> {
    layout: &'a Layout,
    bytes: Vec<u8>,
    // A bit per allocation byte: padding and neighboring tail mips are not writes.
    written: Vec<u64>,
}

impl<'a> TexelReadback<'a> {
    pub fn new(layout: &'a Layout, bytes: Vec<u8>) -> Self {
        let written = vec![0; bytes.len().div_ceil(BITS)];
        Self {
            layout,
            bytes,
            written,
        }
    }

    /// Use the existing address walk for both the data and its write coverage.
    pub fn stage(
        &mut self,
        mip: u32,
        slice: u32,
        linear: &[u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        self.layout.walk_spans(
            self.bytes.len(),
            mip,
            slice,
            linear.len(),
            row_pitch,
            depth_pitch,
            None,
            |at, from, n| {
                self.bytes[at..][..n].copy_from_slice(&linear[from..][..n]);
                mark(&mut self.written, at, n);
            },
        )
    }

    /// Emit contiguous runs in destination order. A zero-valued texel is a
    /// write too; whether it equals the original snapshot is irrelevant.
    pub fn commit(&self, mut write: impl FnMut(usize, &[u8])) {
        let mut pos = 0;
        while let Some(start) = next(&self.written, pos, true) {
            let end = next(&self.written, start, false).unwrap_or(self.bytes.len());
            write(start, &self.bytes[start..end]);
            pos = end;
        }
    }
}

fn mark(mask: &mut [u64], at: usize, n: usize) {
    if n == 0 {
        return;
    }
    let end = at + n;
    let first = at / BITS;
    let last = (end - 1) / BITS;
    let head = u64::MAX << (at % BITS);
    let tail = u64::MAX >> (BITS - 1 - (end - 1) % BITS);
    if first == last {
        mask[first] |= head & tail;
    } else {
        mask[first] |= head;
        mask[first + 1..last].fill(u64::MAX);
        mask[last] |= tail;
    }
}

fn next(mask: &[u64], from: usize, set: bool) -> Option<usize> {
    let start = from / BITS;
    let mut allowed = u64::MAX << (from % BITS);
    for (i, &word) in mask.get(start..)?.iter().enumerate() {
        let bits = (if set { word } else { !word }) & allowed;
        if bits != 0 {
            return Some((start + i) * BITS + bits.trailing_zeros() as usize);
        }
        allowed = u64::MAX;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texture::{Desc, Dimension, Swizzle};

    #[test]
    fn selected_rows_preserve_new_cpu_stores_in_other_slices_and_padding() {
        let layout = Layout::new(&Desc {
            dimension: Dimension::Tex2d,
            width: 3,
            height: 2,
            depth: 2,
            mips: 1,
            element_bytes: 4,
            block: 1,
            samples: 1,
            swizzle: Swizzle::LINEAR,
        })
        .unwrap();
        // Two 256-byte-pitch rows in each slice; only three RGBA texels per row.
        assert_eq!((layout.slice_size, layout.size), (512, 1024));
        let mut title = vec![0; 1024];
        let mut staged = TexelReadback::new(&layout, title.clone());
        let mut returned = [0xee; 32]; // source padding must not land
        returned[..12].fill(0); // a GPU store can equal the original snapshot
        returned[16..28].fill(0x62);
        staged.stage(0, 1, &returned, 16, 32).unwrap();

        // Ordinary application updates after the original read, before commit.
        title[7] = 0x91; // another slice
        title[512] = 0x73; // the GPU returned this byte as zero
        title[524] = 0x82; // first row's padding
        title[999] = 0x21; // second row's padding
        let mut expected = title.clone();
        expected[512..524].fill(0);
        expected[768..780].fill(0x62);

        let mut runs = Vec::new();
        staged.commit(|at, bytes| {
            runs.push((at, bytes.len()));
            title[at..][..bytes.len()].copy_from_slice(bytes);
        });
        assert_eq!(runs, [(512, 12), (768, 12)]);
        assert_eq!(title, expected);
    }

    #[test]
    fn distinct_mips_in_the_same_tail_keep_their_own_texels() {
        let layout = Layout::new(&Desc {
            dimension: Dimension::Tex2d,
            width: 64,
            height: 64,
            depth: 2,
            mips: 6,
            element_bytes: 4,
            block: 1,
            samples: 1,
            swizzle: Swizzle::SW_4KB_S,
        })
        .unwrap();
        let mip = layout.first_tail_mip;
        assert!(mip + 1 < layout.desc.mips);
        let extents = layout.mip_extents();
        assert_eq!(extents[mip as usize], extents[mip as usize + 1]);

        let mut live = vec![0x11; layout.size as usize];
        let mut staged = TexelReadback::new(&layout, live.clone());
        // The CPU edits the allocation before the readback lands. Mip extents
        // cannot distinguish the two siblings; the scalar offsets can.
        live.fill(0x7e);
        let mut expected = live.clone();
        for (level, slice, value) in [(mip, 0, 0x24), (mip + 1, 1, 0x36)] {
            let m = &layout.mips[level as usize];
            let pitch = m.width as usize * 4;
            let size = pitch * m.height as usize;
            staged
                .stage(level, slice, &vec![value; size], pitch, size)
                .unwrap();
            for y in 0..m.height {
                for x in 0..m.width {
                    let at = layout.offset(level, x, y, slice).unwrap() as usize;
                    expected[at..at + 4].fill(value);
                }
            }
        }
        staged.commit(|at, bytes| live[at..][..bytes.len()].copy_from_slice(bytes));
        assert_eq!(live, expected);
    }

    #[test]
    fn out_of_order_and_adjacent_writes_combine_across_words() {
        let mut mask = [0; 3];
        for (at, n) in [(128, 9), (63, 65), (2, 61), (63, 64), (138, 1)] {
            mark(&mut mask, at, n);
        }
        assert_eq!(next(&mask, 0, true), Some(2));
        assert_eq!(next(&mask, 2, false), Some(137));
        assert_eq!(next(&mask, 137, true), Some(138));
        assert_eq!(next(&mask, 138, false), Some(139));
        assert_eq!(next(&mask, 139, true), None);
    }
}
