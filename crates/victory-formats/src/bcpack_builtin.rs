//! Source-built standalone BCPack decoder. No runtime external file is needed.
//! The C++ implementation is pinned and attributed in vendor/standalone-bcpack.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError;

unsafe extern "C" {
    fn scar_bcpack_scalar(kind: u32, input: *const u8, len: usize, output: *mut u8, out: usize) -> i32;
    #[cfg(target_arch = "x86_64")]
    fn scar_bcpack_avx2(kind: u32, input: *const u8, len: usize, output: *mut u8, out: usize) -> i32;
}

fn avx2_available() -> bool {
    #[cfg(target_arch = "x86_64")]
    { std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("popcnt") }
    #[cfg(not(target_arch = "x86_64"))]
    { false }
}

fn lanes(kind: u8) -> Option<u64> {
    Some(match kind {
        1 | 3..=5 => 12,
        2 => 15,
        6 | 7 => 16,
        _ => return None,
    })
}

/// Every lane must have at least its two-byte fragment header.
pub fn minimum_input_bytes(kind: u8) -> Option<usize> {
    lanes(kind).map(|n| n as usize * 2)
}

/// Size of the native decoder's lane-symbol allocation for whole blocks.
/// The decoder allocates output_bytes / 8 u16 symbols per lane. Keep the
/// arithmetic checked so callers can use it to admit work before decoding.
pub fn symbol_bytes(kind: u8, output_bytes: u64) -> Option<u64> {
    let lanes = lanes(kind)?;
    let block = if matches!(kind, 1 | 4) { 8 } else { 16 };
    if output_bytes == 0 || !output_bytes.is_multiple_of(block) {
        return None;
    }
    (output_bytes / 8).checked_mul(lanes)?.checked_mul(2)
}

fn decode_on(kind: u8, input: &[u8], output: &mut [u8], avx2: bool) -> Result<(), DecodeError> {
    if !minimum_input_bytes(kind).is_some_and(|n| input.len() >= n)
        || symbol_bytes(kind, output.len() as u64).is_none()
    {
        return Err(DecodeError);
    }
    // SAFETY: the disjoint slices remain valid for the duration of the call;
    // the C bridge catches C++ exceptions, and the AVX2 unit is CPU/OS gated.
    let ok = unsafe {
        #[cfg(target_arch = "x86_64")]
        if avx2 && avx2_available() {
            scar_bcpack_avx2(u32::from(kind), input.as_ptr(), input.len(), output.as_mut_ptr(), output.len())
        } else {
            scar_bcpack_scalar(u32::from(kind), input.as_ptr(), input.len(), output.as_mut_ptr(), output.len())
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let _ = avx2;
            scar_bcpack_scalar(u32::from(kind), input.as_ptr(), input.len(), output.as_mut_ptr(), output.len())
        }
    };
    if ok == 1 { Ok(()) } else { Err(DecodeError) }
}

/// Decode a complete stream. On failure the staging output may be modified;
/// the caller must not publish it. The DirectStorage path already stages it.
pub fn decode(kind: u8, input: &[u8], output: &mut [u8]) -> Result<(), DecodeError> {
    decode_on(kind, input, output, avx2_available())
}

#[cfg(test)]
mod tests {
    use super::*;
    include!("bcpack_builtin_fixtures.rs");

    #[test]
    fn independent_synthetic_blocks_match_scalar_and_avx2() {
        for &(kind, _, input, expected) in FIXTURES {
            let mut out = vec![0xa5; expected.len()];
            decode_on(kind, input, &mut out, false).unwrap();
            assert_eq!(out, expected, "scalar format {kind}");
            out.fill(0xa5);
            decode(kind, input, &mut out).unwrap();
            assert_eq!(out, expected, "selected path format {kind}");
        }
    }

    #[test]
    fn lane_headers_and_scratch_match_all_decoder_formats() {
        let bytes = 256u64 << 20;
        for (kind, lanes) in [(1, 12), (2, 15), (3, 12), (4, 12), (5, 12), (6, 16), (7, 16)] {
            assert_eq!(minimum_input_bytes(kind), Some(lanes * 2));
            assert_eq!(symbol_bytes(kind, bytes), Some(bytes / 8 * lanes as u64 * 2));
            let mut output = [0xa5; 16];
            for size in 0..lanes * 2 {
                assert!(decode(kind, &[0; 32][..size], &mut output).is_err());
                assert_eq!(output, [0xa5; 16]);
            }
        }
        assert_eq!(symbol_bytes(7, bytes), Some(1 << 30));
        assert_eq!(symbol_bytes(7, u64::MAX - 15), None);
        assert_eq!(symbol_bytes(7, 17), None);
        assert_eq!(minimum_input_bytes(0), None);
        assert_eq!(symbol_bytes(8, 16), None);
    }

    #[test]
    fn malformed_inputs_fail() {
        let (_, _, input, expected) = FIXTURES[0];
        let mut out = vec![0xa5; expected.len()];
        assert!(decode(0, input, &mut out).is_err());
        assert!(decode(8, input, &mut out).is_err());
        assert!(decode(1, &input[..1], &mut out).is_err());
        let mut trailing = input.to_vec();
        trailing.push(0xff);
        assert!(decode(1, &trailing, &mut out).is_err());
    }
}
