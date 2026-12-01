//! Textures shaders write that the title's own code then reads on the CPU.
//! On the console the CPU and the GPU share memory, so what a compute pass
//! stores into a texture is in title memory for the CPU to read. Here it stays
//! in the texture's host copy. The title's ocean is one: its wave passes write
//! a 256x256 height map (R32_FLOAT) and a displacement map (R32G32_FLOAT), and
//! its CPU code samples both, which is what boats float on; it read memory
//! nothing had written (run rw1, `VICTORY_READ_WATCH=1`: about 30 places in
//! the title read those two kinds), and boats sank.
//!
//! For textures of the kinds in `VICTORY_TEXTURE_BACK` (comma-separated
//! `<width>x<height>f<format>`; unset or `1`: the four water formats found by
//! the upstream trace; `0`: none), a list in which shaders write one copies it
//! into a read-back buffer of ours when it closes, only for the union of
//! mip and array-slice ranges exposed by its bound UAVs. Once the list has run
//! the texels are tiled into the texture's title memory in the console's
//! layout, as the console's GPU would have left them.
//!
//! shortcut: by kind, not by texture: textures of those kinds the title never
//! reads are copied back too (about a megabyte per such list). The copy shows
//! what the list's last write left; a title read in between sees the frame
//! before, as it would before the console's GPU has run.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use windows::Win32::Graphics::Direct3D12::*;

use crate::object::This;

/// The kinds copied back: (width, height, format).
fn kinds() -> &'static [(u64, u32, u32)] {
    static KINDS: OnceLock<Vec<(u64, u32, u32)>> = OnceLock::new();
    KINDS.get_or_init(|| {
        const DEFAULT: &str = "256x256f41,256x256f16,64x64f16,128x128f36";
        let list = match std::env::var("VICTORY_TEXTURE_BACK").as_deref() {
            Ok("1") | Err(_) => DEFAULT.to_owned(),
            Ok(spec) => spec.to_owned(),
        };
        let kinds: Vec<(u64, u32, u32)> = list
            .split(',')
            .filter_map(|k| {
                let (size, format) = k.trim().split_once('f')?;
                let (w, h) = size.split_once('x')?;
                Some((w.parse().ok()?, h.parse().ok()?, format.parse().ok()?))
            })
            .collect();
        if !kinds.is_empty() {
            tracing::info!(?kinds, "textures of these kinds that shaders write are copied back into title memory (VICTORY_TEXTURE_BACK)");
        }
        kinds
    })
}

/// Whether title texture `resource` is of a kind copied back.
pub(crate) fn wanted(resource: This) -> bool {
    let kinds = kinds();
    !kinds.is_empty()
        && crate::resource::texture_kind(resource).is_some_and(|k| kinds.contains(&k))
}

/// An outstanding write to a specific allocation. Mapping and resource
/// changes invalidate only the writes that could touch the replaced memory.
struct Ticket {
    owner: usize,
    at: usize,
    end: usize,
    valid: AtomicBool,
}

static TICKETS: Mutex<Vec<Weak<Ticket>>> = Mutex::new(Vec::new());
static TRACKING: AtomicBool = AtomicBool::new(false);

fn track(owner: usize, at: usize, end: usize) -> Arc<Ticket> {
    let ticket = Arc::new(Ticket { owner, at, end, valid: AtomicBool::new(true) });
    let mut tickets = TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    tickets.retain(|weak| weak.strong_count() != 0);
    tickets.push(Arc::downgrade(&ticket));
    TRACKING.store(true, Ordering::Relaxed);
    ticket
}

fn invalidate(matches: impl Fn(&Ticket) -> bool) {
    if !TRACKING.load(Ordering::Relaxed) {
        return;
    }
    TICKETS.lock().unwrap_or_else(|e| e.into_inner()).retain(|weak| {
        let Some(ticket) = weak.upgrade() else { return false };
        if matches(&ticket) {
            ticket.valid.store(false, Ordering::Release);
        }
        true
    });
}

pub(crate) fn released(owner: usize) {
    invalidate(|ticket| ticket.owner == owner);
}

pub(crate) fn replaced(at: usize) {
    invalidate(|ticket| ticket.at == at);
}

pub(crate) fn remapped(at: usize, len: usize) {
    let end = at.saturating_add(len);
    invalidate(|ticket| at < ticket.end && ticket.at < end);
}

pub(crate) struct Target {
    pub(crate) copy: Arc<crate::resource::HostTexture>,
    layout: victory_formats::texture::Layout,
    ticket: Arc<Ticket>,
    subresources: BTreeSet<u32>,
}

impl Target {
    pub(crate) fn new(resource: This, view: Option<&[u32; 10]>) -> Option<Self> {
        // Keep the host copy independently of the title's resource lifetime.
        let copy = crate::resource::host_copy(resource)?;
        let _mapping = crate::watch::title_memory_reading();
        let (layout, at, size) = crate::resource::title_texture(resource)?;
        let end = at.checked_add(size).filter(|&end| at != 0 && end > at)?;
        let subresources = covered(view, layout.desc.mips, layout.desc.depth);
        if subresources.is_empty() {
            return None;
        }
        let ticket = track(resource as usize, at, end);
        Some(Self { copy, layout, ticket, subresources: subresources.into_iter().collect() })
    }

    pub(crate) fn owner(&self) -> usize { self.ticket.owner }

    pub(crate) fn include(&mut self, view: Option<&[u32; 10]>) {
        self.subresources.extend(covered(view, self.layout.desc.mips, self.layout.desc.depth));
    }
}

/// D3D12 default 2D UAVs expose mip zero of every array slice.
/// Explicit views expose exactly one mip and their specified slices.
/// Reject invalid ranges and other dimensions rather than copying unrelated data.
/// See ID3D12Device::CreateUnorderedAccessView and D3D12_TEX2D_ARRAY_UAV.
fn covered(words: Option<&[u32; 10]>, mips: u32, slices: u32) -> Vec<u32> {
    if mips == 0 || slices == 0 || mips.checked_mul(slices).is_none() {
        return Vec::new();
    }
    let (mip, first, count, plane) = match words {
        None => (0, 0, slices, 0),
        Some(w) if w[1] == D3D12_UAV_DIMENSION_TEXTURE2D.0 as u32 => (w[2], 0, 1, w[3]),
        Some(w) if w[1] == D3D12_UAV_DIMENSION_TEXTURE2DARRAY.0 as u32 => (w[2], w[3], w[4], w[5]),
        Some(_) => return Vec::new(),
    };
    let end = if count == u32::MAX { Some(slices) } else { first.checked_add(count) };
    match end.filter(|&end| plane == 0 && mip < mips && first < end && end <= slices) {
        Some(end) => (first..end).map(|slice| slice * mips + mip).collect(),
        None => Vec::new(),
    }
}

struct Subresource {
    index: u32,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    rows: u32,
}

/// The readback resources and the allocation the pixels belong to.
pub(crate) struct Back {
    buffer: ID3D12Resource,
    subresources: Vec<Subresource>,
    layout: victory_formats::texture::Layout,
    ticket: Arc<Ticket>,
}

impl Back {
    pub(crate) fn range(&self) -> (usize, usize) {
        (self.ticket.at, self.ticket.end)
    }
}

/// Records a host copy from a texture already in COPY_SOURCE.
pub(crate) fn record(list: &ID3D12GraphicsCommandList, target: Target) -> Option<Back> {
    if !target.ticket.valid.load(Ordering::Acquire) {
        return None;
    }
    let host = crate::host::host()?;
    let texture = &target.copy.texture;
    // SAFETY: a live texture kept through the command list's state tracking.
    let desc = unsafe { texture.GetDesc() };
    // A shortened host mip chain cannot be indexed like the title's full
    // chain. The supported readback kinds are full, single-plane 2D copies.
    if target.copy.base != 0
        || u32::from(desc.MipLevels) != target.layout.desc.mips
        || u32::from(desc.DepthOrArraySize) != target.layout.desc.depth
        || desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.SampleDesc.Count != 1
    {
        return None;
    }
    let mut subresources = Vec::with_capacity(target.subresources.len());
    let mut total = 0u64;
    for index in target.subresources {
        let offset = total.checked_next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT))?;
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut rows = 0;
        // SAFETY: the selected index is within the full 2D mip/slice chain.
        unsafe {
            host.device.GetCopyableFootprints(
                &desc, index, 1, offset, Some(&mut footprint), Some(&mut rows), None, None,
            );
        }
        let f = footprint.Footprint;
        if f.RowPitch == 0 || rows == 0 || f.Depth != 1 {
            return None;
        }
        // Include row-end padding, which the tiler reads as part of a pitch.
        let pitched = u64::from(f.RowPitch).checked_mul(u64::from(rows))?;
        total = footprint.Offset.checked_add(pitched)?;
        subresources.push(Subresource { index, footprint, rows });
    }
    let buffer = host.read_back_buffer(total)?;
    for sub in &subresources {
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: borrowed pointer, the location never releases it.
            pResource: unsafe { std::mem::transmute_copy(&buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: sub.footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub.index },
        };
        // SAFETY: an open list; the texture is in the copy-source state.
        unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
    }
    Some(Back { buffer, subresources, layout: target.layout, ticket: target.ticket })
}

/// Once the list has run, tile its texels back into the same title allocation.
pub(crate) fn land(back: &Back) {
    static COPIED: AtomicU64 = AtomicU64::new(0);
    static STALE: AtomicU64 = AtomicU64::new(0);
    let _mapping = crate::watch::title_memory_reading();
    let _ticket_guard = TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    if !back.ticket.valid.load(Ordering::Acquire) {
        let skipped = STALE.fetch_add(1, Ordering::Relaxed) + 1;
        if skipped.is_power_of_two() {
            tracing::info!(skipped, "skipping texture readbacks whose title allocation changed");
        }
        return;
    }
    let (at, end) = back.range();
    let size = end - at;
    let mut tiled = vec![0u8; size];
    // Stage only GPU-produced texels. Never snapshot unrelated title bytes
    // and write that snapshot back over CPU stores made in the meantime.
    let mut written = Vec::new();
    let mut data = std::ptr::null_mut();
    // SAFETY: our read-back buffer, written by the list that has run.
    unsafe {
        if back.buffer.Map(0, None, Some(&mut data)).is_err() || data.is_null() {
            return;
        }
    }
    let mips = back.layout.desc.mips;
    for &Subresource { index, footprint, rows } in &back.subresources {
        let (mip, slice) = (index % mips, index / mips);
        let f = footprint.Footprint;
        let pitch = f.RowPitch as usize;
        let len = pitch * rows as usize * f.Depth as usize;
        // SAFETY: the subresource's part of the mapped buffer.
        let linear = unsafe { std::slice::from_raw_parts(data.cast::<u8>().add(footprint.Offset as usize), len) };
        if let Err(e) = back.layout.tile_with_written_ranges(
            &mut tiled, mip, slice, linear, pitch, pitch * rows as usize, &mut written,
        ) {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!(?e, mip, slice, "a texture copied back could not be tiled"));
            // SAFETY: mapped above.
            unsafe { back.buffer.Unmap(0, None) };
            return;
        }
    }
    // SAFETY: mapped above.
    unsafe { back.buffer.Unmap(0, None) };
    let bytes = commit_written_ranges(&tiled, written, |offset, data| {
        crate::host::copy_mapped((at + offset) as *mut u8, data.as_ptr(), data.len(), true);
    });
    let copied = COPIED.fetch_add(1, Ordering::Relaxed) + 1;
    if copied == 1 || copied.is_multiple_of(128) {
        tracing::info!(copied, bytes, "texture readback landed");
    }
}

/// Coalesce only touching/overlapping written byte ranges, never gaps.
/// Invoke the same copy path for a synthetic destination in regression tests.
fn commit_written_ranges(
    tiled: &[u8],
    mut written: Vec<std::ops::Range<usize>>,
    mut copy: impl FnMut(usize, &[u8]),
) -> usize {
    written.sort_unstable_by_key(|r| (r.start, r.end));
    let mut ranges = written.into_iter().peekable();
    let mut bytes = 0;
    while let Some(mut range) = ranges.next() {
        while ranges.peek().is_some_and(|next| next.start <= range.end) {
            range.end = range.end.max(ranges.next().unwrap().end);
        }
        let data = &tiled[range.clone()];
        copy(range.start, data);
        bytes += data.len();
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readback_selection_covers_only_valid_uav_subresources() {
        let view = |mip, first, count, plane| [41, D3D12_UAV_DIMENSION_TEXTURE2DARRAY.0 as u32,
            mip, first, count, plane, 0, 0, 0, 0];
        let single = [41, D3D12_UAV_DIMENSION_TEXTURE2D.0 as u32, 1, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(covered(None, 3, 4), vec![0, 3, 6, 9]);
        assert_eq!(covered(Some(&single), 3, 4), vec![1]);
        assert_eq!(covered(Some(&view(2, 2, u32::MAX, 0)), 3, 4), vec![8, 11]);
        assert_eq!(covered(Some(&view(0, 1, 2, 0)), 3, 4), vec![3, 6]);
        for invalid in [view(3, 0, 1, 0), view(0, 4, 1, 0), view(0, 3, 2, 0),
            view(0, 0, 0, 0), view(0, 0, 1, 1), view(0, u32::MAX, 2, 0)] {
            assert!(covered(Some(&invalid), 3, 4).is_empty());
        }
        let buffer = [41, D3D12_UAV_DIMENSION_BUFFER.0 as u32, 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(covered(Some(&buffer), 3, 4).is_empty());
        assert!(covered(None, u32::MAX, 2).is_empty());
    }

    #[test]
    fn readback_preserves_cpu_stores_outside_written_texels() {
        use victory_formats::texture::{Desc, Dimension, Layout, Swizzle};
        for swizzle in [Swizzle::LINEAR, Swizzle::SW_4KB_S, Swizzle::SW_64KB_D] {
            let d = Desc {
                dimension: Dimension::Tex2d, width: 73, height: 39, depth: 2,
                mips: 6, element_bytes: 4, block: 1, samples: 1, swizzle,
            };
            let layout = Layout::new(&d).unwrap();
            let mut staging = vec![0; layout.size as usize];
            let mut written = Vec::new();
            // Two disjoint subresources, with padding, including a mip tail.
            let mut expected_mask = vec![false; staging.len()];
            for (mip, slice) in [(0, 1), (5, 0)] {
                let m = layout.mips[mip as usize];
                let row = m.width as usize * 4 + 13;
                let plane = row * m.height as usize;
                let linear = vec![0x91; plane];
                layout.tile_with_written_ranges(
                    &mut staging, mip, slice, &linear, row, plane, &mut written,
                ).unwrap();
                for y in 0..m.height {
                    for x in 0..m.width {
                        let at = layout.offset(mip, x, y, slice).unwrap() as usize;
                        expected_mask[at..at + 4].fill(true);
                    }
                }
            }
            // Model stores arriving after tiling but before the commit.
            let mut title = vec![0x5a; staging.len()];
            for (i, b) in title.iter_mut().enumerate() {
                *b = (i as u8).wrapping_mul(17).wrapping_add(3);
            }
            let mut expected = title.clone();
            for (i, &covered) in expected_mask.iter().enumerate() {
                if covered { expected[i] = 0x91; }
            }
            let count = commit_written_ranges(&staging, written, |offset, data| {
                title[offset..offset + data.len()].copy_from_slice(data);
            });
            assert_eq!(count, expected_mask.iter().filter(|&&v| v).count());
            assert_eq!(title, expected, "{swizzle:?}");
        }
    }

    #[test]
    fn only_readbacks_for_changed_allocations_are_invalidated() {
        let first = track(91, 0x1000, 0x2000);
        let next = track(92, 0x2000, 0x3000);
        let far = track(93, 0x4000, 0x5000);

        remapped(0x0f00, 0x200);
        assert!(!first.valid.load(Ordering::Acquire));
        assert!(next.valid.load(Ordering::Acquire));
        replaced(0x2000);
        assert!(!next.valid.load(Ordering::Acquire));
        assert!(far.valid.load(Ordering::Acquire));

        released(93);
        assert!(!far.valid.load(Ordering::Acquire));
        assert!(track(94, 0x2000, 0x3000).valid.load(Ordering::Acquire));
    }
}
