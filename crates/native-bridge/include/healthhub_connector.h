#ifndef HEALTHHUB_CONNECTOR_H
#define HEALTHHUB_CONNECTOR_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * HealthHub Connector C ABI (interface version 0.2.0).
 *
 * SECURITY NOTE:
 * The Rust implementation wraps every FFI entrypoint in `catch_unwind` with
 * `panic = "unwind"` so Rust panics are converted into error codes instead of
 * unwinding across the C ABI boundary. `catch_unwind` is NOT process-level
 * sandbox isolation: memory corruption, UB, or abort signals in native code
 * can still terminate the host process.
 *
 * MEMORY OWNERSHIP:
 * Every non-null `hh_bytes_t` buffer returned via an out parameter is allocated
 * by Rust and MUST be released exactly once by calling `hh_bytes_free(buf)`.
 * All returned buffers contain UTF-8 JSON payloads.
 */

typedef struct hh_session hh_session_t;

typedef struct {
    uint8_t *ptr;
    size_t len;
} hh_bytes_t;

enum {
    HH_OK = 0,
    HH_ERR_NULL_PTR = -1,
    HH_ERR_INVALID_UTF8 = -2,
    HH_ERR_INVALID_JSON = -3,
    HH_ERR_UNKNOWN_PLUGIN = -4,
    HH_ERR_CONNECTOR = -5,
    HH_ERR_PANIC = -6
};

int32_t hh_list_manifests(hh_bytes_t *out);
int32_t hh_probe(const uint8_t *in_ptr, size_t in_len, hh_bytes_t *out);
int32_t hh_session_open(
    const char *plugin_id,
    const uint8_t *in_ptr,
    size_t in_len,
    hh_session_t **out_session,
    hh_bytes_t *out_err
);
int32_t hh_session_step(
    hh_session_t *session,
    const uint8_t *ev_ptr,
    size_t ev_len,
    hh_bytes_t *out
);
void hh_session_close(hh_session_t *session, int32_t reason);
void hh_bytes_free(hh_bytes_t buf);

#ifdef __cplusplus
}
#endif

#endif /* HEALTHHUB_CONNECTOR_H */
