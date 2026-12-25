#ifndef BLENG_FFI_ANCHOR_H
#define BLENG_FFI_ANCHOR_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// Returns the static table of C FFI entry points required by `dart:ffi` (`LookupInProcess`)
/// and `BlengFlutterPlugin` on Apple platforms so static linking and dead-code stripping keep every symbol
/// without requiring `-force_load` or `unsafeFlags`.
const void * const *bleng_flutter_ffi_anchor(size_t *out_count);

/// Process-wide owner retention entry points exported by the statically linked `BlengFfiNative`
/// image (`crates/bleng-ffi/src/retention/abi.rs`).
int64_t bleng_central_retain(uint64_t owner_id);
int32_t bleng_central_retire(int64_t token);

#ifdef __cplusplus
}
#endif

#endif /* BLENG_FFI_ANCHOR_H */
