/* SPDX-License-Identifier: GPL-2.0-only */
#ifndef WINDROP_SDK_H
#define WINDROP_SDK_H
#ifdef __cplusplus
extern "C" {
#endif

/* Blocking call on a worker thread. Input: NUL-terminated UTF-8 JSON.
 * Result: UTF-8 JSON envelope, or NULL. Never use free() on the result. */
__declspec(dllimport) char *__cdecl nd_call(const char *request_utf8);
/* Release each non-NULL result exactly once, after copying it. */
__declspec(dllimport) void __cdecl nd_free(char *response_utf8);

#ifdef __cplusplus
}
#endif
#endif
