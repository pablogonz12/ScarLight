//! Payload-free request routing for the local developer/testing base.

/// Inflate zlib (RFC 1950) data.
pub(crate) const ZLIB: u64 = 1;
/// Bits 1-4 select a BCPack format.
pub(crate) const BCPACK: u64 = 0xf << 1;
pub(crate) const PAGE_DESTINATION: u64 = 1 << 21;
pub(crate) const MEMORY_SOURCE: u64 = 1 << 22;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rejection {
    UnsupportedOptions,
    MissingTables,
    UnsupportedCodec,
}

/// Reject unsupported requests without invoking the payload-accessing closure.
pub(crate) fn dispatch<T, E>(
    options: u64,
    tables_available: bool,
    bc2_available: bool,
    unsupported: impl FnOnce(Rejection) -> E,
    supported: impl FnOnce(bool, u8) -> Result<T, E>,
) -> Result<T, E> {
    let bc = ((options & BCPACK) >> 1) as u8;
    if options & !(ZLIB | BCPACK | PAGE_DESTINATION | MEMORY_SOURCE) != 0 {
        return Err(unsupported(Rejection::UnsupportedOptions));
    }
    if bc != 0 && !tables_available {
        return Err(unsupported(Rejection::MissingTables));
    }
    if (bc == 2 && !bc2_available) || bc > 7 {
        return Err(unsupported(Rejection::UnsupportedCodec));
    }
    supported(options & ZLIB != 0, bc)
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
                let result: Result<(), Rejection> = dispatch(
                    (bc << 1) | flags,
                    false,
                    false,
                    |reason| {
                        rejected.set(rejected.get() + 1);
                        reason
                    },
                    |_, _| {
                        called.set(true);
                        Ok(())
                    },
                );
                assert_eq!(result, Err(if flags & (1 << 7) != 0 {
                    Rejection::UnsupportedOptions
                } else {
                    Rejection::MissingTables
                }));
                assert_eq!(rejected.get(), 1);
                assert!(!called.get());
            }
        }
        let result: Result<(), Rejection> =
            dispatch(1 << 7, true, false, |reason| reason, |_, _| panic!("payload access"));
        assert_eq!(result, Err(Rejection::UnsupportedOptions));
        for tables in [false, true] {
            for bit in [1 << 5, 1 << 7] {
                let result: Result<(), Rejection> = dispatch(
                    (2 << 1) | bit, tables, false, |reason| reason, |_, _| panic!("payload access"),
                );
                assert_eq!(result, Err(Rejection::UnsupportedOptions));
            }
        }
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
                    false,
                    |_| panic!("supported request rejected"),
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
    fn built_in_provider_routes_all_seven_formats() {
        for bc in 1..=15 {
            for zlib in [false, true] {
                let r: Result<(bool, u8), Rejection> = dispatch(
                    (bc << 1) | u64::from(zlib), true, true, |reason| reason, |z, kind| Ok((z, kind)),
                );
                assert_eq!(r, if bc <= 7 { Ok((zlib, bc as u8)) } else { Err(Rejection::UnsupportedCodec) });
            }
        }
    }

    #[test]
    fn installed_provider_routes_only_supported_bc_kinds_and_preserves_flags() {
        for bc in 1..=15 {
            for zlib in [false, true] {
                let result: Result<(bool, u8), Rejection> = dispatch(
                    (bc << 1) | if zlib { ZLIB } else { 0 },
                    true,
                    false,
                    |reason| reason,
                    |z, kind| Ok((z, kind)),
                );
                if bc == 2 || bc > 7 {
                    assert_eq!(result, Err(Rejection::UnsupportedCodec));
                } else {
                    assert_eq!(result, Ok((zlib, bc as u8)));
                }
            }
        }
    }
}
