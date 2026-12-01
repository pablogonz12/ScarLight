#define x2w_bcpack scarlight_bcpack_avx2
#define SCARLIGHT_BCPACK_AVX2 1
#include "bcpack_decoder.h"
#include <cstddef>
extern "C" int scar_bcpack_avx2(unsigned format, const unsigned char* input,
    size_t input_size, unsigned char* output, size_t output_size) noexcept {
    try {
        size_t produced = 0;
        const bool ok = x2w_bcpack::decode_bcpack(input,input_size,format,output,output_size,&produced);
        return ok && produced == output_size ? 1 : 0;
    } catch (...) { return 0; }
}
