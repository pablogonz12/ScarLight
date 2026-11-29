//! Payload-free request routing for the local developer/testing base.

/// Inflate zlib (RFC 1950) data.
pub(crate) const ZLIB: u64 = 1;
/// Bits 1-4 select a BCPack format.
pub(crate) const BCPACK: u64 = 0xf << 1;
pub(crate) const PAGE_DESTINATION: u64 = 1 << 21;
pub(crate) const MEMORY_SOURCE: u64 = 1 << 22;

/// Reject unsupported requests without invoking the payload-accessing closure.
pub(crate) fn dispatch<T, E>(
    options: u64,
    tables_available: bool,
    unsupported: impl FnOnce() -> E,
    supported: impl FnOnce(bool, u8) -> Result<T, E>,
) -> Result<T, E> {
    if (options & BCPACK != 0 && !tables_available)
        || options & !(ZLIB | BCPACK | PAGE_DESTINATION | MEMORY_SOURCE) != 0 {
        return Err(unsupported());
    }
    supported(options & ZLIB != 0, ((options & BCPACK) >> 1) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn generated_bcpack_and_unknown_options_never_access_payload() {
        for bc in 1..=15 {
            for flags in [
                0,
                ZLIB,
                MEMORY_SOURCE,
                PAGE_DESTINATION,
                ZLIB | MEMORY_SOURCE | PAGE_DESTINATION,
                1 << 7,
            ] {
                let called = Cell::new(false);
                let rejected = Cell::new(0);
                let result: Result<(), &str> = dispatch(
                    (bc << 1) | flags,
                    false,
                    || {
                        rejected.set(rejected.get() + 1);
                        "unsupported"
                    },
                    |_, _| {
                        called.set(true);
                        Ok(())
                    },
                );
                assert_eq!(result, Err("unsupported"));
                assert_eq!(rejected.get(), 1);
                assert!(!called.get());
            }
        }
        let result: Result<(), &str> =
            dispatch(1 << 7, true, || "unsupported", |_, _| panic!("payload access"));
        assert_eq!(result, Err("unsupported"));
    }

    #[test]
    fn generated_raw_and_zlib_controls_reach_their_own_path_once() {
        for flags in [
            0,
            MEMORY_SOURCE,
            PAGE_DESTINATION,
            MEMORY_SOURCE | PAGE_DESTINATION,
        ] {
            for zlib in [false, true] {
                let calls = Cell::new(0);
                let result: Result<bool, &str> = dispatch(
                    flags | if zlib { ZLIB } else { 0 },
                    false,
                    || panic!("supported request rejected"),
                    |route, bc| {
                        assert_eq!(bc, 0);
                        calls.set(calls.get() + 1);
                        Ok(route)
                    },
                );
                assert_eq!(result, Ok(zlib));
                assert_eq!(calls.get(), 1);
            }
        }
    }

    #[test]
    fn installed_provider_routes_all_bc_kinds_and_preserves_flags() {
        for bc in 1..=15 {
            for zlib in [false, true] {
                let result: Result<(bool, u8), ()> = dispatch(
                    (bc << 1) | if zlib { ZLIB } else { 0 },
                    true,
                    || panic!("provider-backed request rejected"),
                    |z, kind| Ok((z, kind)),
                );
                assert_eq!(result, Ok((zlib, bc as u8)));
            }
        }
    }
}
