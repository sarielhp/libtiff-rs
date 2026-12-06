/*
 * R5 C oracle: runs the shared stateful bytecode interpreter from
 * fuzz/r5_program.h against the upstream C libtiff (statically linked with
 * only r5_c_exec exported). The identical header is compiled into
 * fuzz/r5_stateful_fuzzer.cc against the Rust libtiff, so both sides issue
 * exactly the same TIFF* call sequence.
 */

#include "r5_stateful.h"
#include "r5_program.h"

#include <string.h>

int32_t r5_c_exec(const uint8_t *ops, size_t len, R5Outcome *out) {
    if (out == NULL) {
        return -1;
    }
    memset(out, 0, sizeof(*out));
    return execute_program(ops, len, out);
}
