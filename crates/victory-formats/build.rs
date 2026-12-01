fn main() {
    println!("cargo:rerun-if-changed=vendor/standalone-bcpack");
    let mut scalar=cc::Build::new();
    scalar.cpp(true).std("c++20").file("vendor/standalone-bcpack/scalar.cpp").opt_level(3);
    scalar.flag_if_supported("/EHsc");
    scalar.compile("scar_bcpack_scalar");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref()==Ok("x86_64") {
        let mut avx=cc::Build::new();
        avx.cpp(true).std("c++20").file("vendor/standalone-bcpack/avx2.cpp").opt_level(3);
        if avx.get_compiler().is_like_msvc() {
            avx.flag("/arch:AVX2").flag("/EHsc");
        } else {
            avx.flag("-mavx2").flag("-mpopcnt");
        }
        avx.compile("scar_bcpack_avx2");
    }
}
