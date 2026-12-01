#define x2w_bcpack scarlight_bcpack_scalar
#include "bcpack_decoder.h"
#include <cstddef>
extern "C" int scar_bcpack_scalar(unsigned format, const unsigned char* input,
    size_t input_size, unsigned char* output, size_t output_size) noexcept {
    try {
        size_t produced = 0;
        const bool ok = x2w_bcpack::decode_bcpack(input,input_size,format,output,output_size,&produced);
        return ok && produced == output_size ? 1 : 0;
    } catch (...) { return 0; }
}
