/// A dirty refresh pairs title subresources with host footprints by index.
/// A reduced host mip chain needs the mip offset applied by the whole detile.
pub(crate) fn can_detile_dirty_pages(
    skipped: u32,
    title_ranges: usize,
    host_footprints: usize,
) -> bool {
    skipped == 0 && title_ranges == host_footprints
}

#[cfg(test)]
mod tests {
    use super::can_detile_dirty_pages;
    use victory_formats::texture::{Dimension, Swizzle, Texture, TextureDesc};

    fn rgba8_subresources(width: u32, height: u32, slices: u32, mips: u32) -> usize {
        let layout = Texture::new(&TextureDesc {
            dimension: Dimension::Tex2d,
            width,
            height,
            depth_or_array: slices,
            mips,
            format: 28, // R8G8B8A8_UNORM
            samples: 1,
            swizzle: Swizzle::SW_64KB_Z_X,
        })
        .expect("valid RGBA8 texture layout");
        layout
            .planes
            .iter()
            .map(|plane| plane.layout.mips.len())
            .sum::<usize>()
            * slices as usize
    }

    #[test]
    fn complete_array_mip_chain_uses_dirty_page_detiling() {
        let subresources = rgba8_subresources(512, 256, 2, 10);
        assert_eq!(subresources, 20);
        assert!(can_detile_dirty_pages(0, subresources, subresources));
    }

    #[test]
    fn valid_array_with_top_mips_dropped_uses_whole_texture_detiling() {
        let title = rgba8_subresources(512, 256, 2, 10);
        let reduced_host = rgba8_subresources(128, 64, 2, 8);
        assert_eq!((title, reduced_host), (20, 16));
        assert!(!can_detile_dirty_pages(2, title, reduced_host));
    }
}
