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

fn decode_on(kind: u8, input: &[u8], output: &mut [u8], avx2: bool) -> Result<(), DecodeError> {
    if !(1..=7).contains(&kind) || input.is_empty() || output.is_empty() {
        return Err(DecodeError);
    }
    let block = if matches!(kind, 1 | 4) { 8 } else { 16 };
    if !output.len().is_multiple_of(block) { return Err(DecodeError); }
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
