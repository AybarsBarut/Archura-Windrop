// SPDX-License-Identifier: GPL-2.0-only
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <winioctl.h>

#include <cstring>
#include <chrono>

#include "tap.h"

namespace {

/* tap-windows6's control codes (tap-windows.h). */
constexpr DWORD tap_ctl(DWORD n) { return CTL_CODE(FILE_DEVICE_UNKNOWN, n, METHOD_BUFFERED, FILE_ANY_ACCESS); }
const DWORD kTapGetMac = tap_ctl(1);
const DWORD kTapSetMediaStatus = tap_ctl(6);

const char kAdapterClass[] =
    "SYSTEM\\CurrentControlSet\\Control\\Class\\{4D36E972-E325-11CE-BFC1-08002BE10318}";
const char kConnections[] =
    "SYSTEM\\CurrentControlSet\\Control\\Network\\{4D36E972-E325-11CE-BFC1-08002BE10318}";

std::string reg_string(HKEY key, const char *value) {
  char buf[256] = {};
  DWORD size = sizeof(buf) - 1, type = 0;
  if (RegQueryValueExA(key, value, nullptr, &type, reinterpret_cast<BYTE *>(buf), &size) != ERROR_SUCCESS ||
      type != REG_SZ)
    return {};
  return buf;
}

std::string connection_name(const std::string &guid) {
  HKEY key;
  const std::string path = std::string(kConnections) + "\\" + guid + "\\Connection";
  if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, path.c_str(), 0, KEY_READ, &key) != ERROR_SUCCESS) return {};
  std::string name = reg_string(key, "Name");
  RegCloseKey(key);
  return name;
}

/* DeviceIoControl on the overlapped handle, waited for (Codex review #22:
 * a null OVERLAPPED on an overlapped handle is outside the API contract). */
bool ioctl_wait(HANDLE h, DWORD code, void *in, DWORD in_len, void *out, DWORD out_len, DWORD *got,
                DWORD *err_out = nullptr) {
  OVERLAPPED ov{};
  ov.hEvent = CreateEventA(nullptr, TRUE, FALSE, nullptr);
  if (!ov.hEvent) {
    if (err_out) *err_out = GetLastError();
    return false;
  }
  DWORD n = 0;
  bool ok = DeviceIoControl(h, code, in, in_len, out, out_len, &n, &ov) != 0;
  DWORD err = ok ? 0 : GetLastError();
  if (!ok && err == ERROR_IO_PENDING) {
    if (WaitForSingleObject(ov.hEvent, 2000) == WAIT_OBJECT_0) {
      ok = GetOverlappedResult(h, &ov, &n, FALSE) != 0;
      if (!ok) err = GetLastError();
    } else {
      CancelIoEx(h, &ov);
      GetOverlappedResult(h, &ov, &n, TRUE);
      ok = false;
      err = ERROR_TIMEOUT;
    }
  }
  CloseHandle(ov.hEvent);
  if (got) *got = n;
  if (!ok && err_out) *err_out = err;
  return ok;
}

} // namespace

TapAdapter::~TapAdapter() {
  if (_handle) {
    {
      std::lock_guard<std::mutex> lock(_write_mutex);
      _write_stop = true;
    }
    _write_cv.notify_all();
    CancelIoEx(_handle, nullptr);
    for (auto &writer : _writers) {
      if (writer.joinable()) writer.join();
    }
    /* The read may have been started by another thread: cancel it by its
     * OVERLAPPED and wait before its buffer and event go (Codex review #21). */
    if (_read_pending) {
      auto *ov = reinterpret_cast<OVERLAPPED *>(_read_ov);
      DWORD n = 0;
      CancelIoEx(_handle, ov);
      GetOverlappedResult(_handle, ov, &n, TRUE);
      _read_pending = false;
    }
    CloseHandle(_handle);
  }
  if (_read_event) CloseHandle(_read_event);
  for (auto &ctx : _write_ctx) ctx.op.reset();
}

bool TapAdapter::open(const std::string &wanted, std::string &error) {
  HKEY cls;
  if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, kAdapterClass, 0, KEY_READ, &cls) != ERROR_SUCCESS) {
    error = "cannot read the network adapter class";
    return false;
  }
  /* Try every matching tap0901 entry: a removed phantom adapter can leave a
   * stale registry entry ahead of a live one and fail with ERROR_FILE_NOT_FOUND
   * (issue #20). */
  HANDLE h = INVALID_HANDLE_VALUE;
  std::string last_path;
  DWORD last_err = 0;
  for (DWORD i = 0;; i++) {
    char sub[256];
    DWORD len = sizeof(sub);
    if (RegEnumKeyExA(cls, i, sub, &len, nullptr, nullptr, nullptr, nullptr) != ERROR_SUCCESS) break;
    HKEY key;
    if (RegOpenKeyExA(cls, sub, 0, KEY_READ, &key) != ERROR_SUCCESS) continue;
    const std::string component = reg_string(key, "ComponentId");
    const std::string id = reg_string(key, "NetCfgInstanceId");
    RegCloseKey(key);
    if (_stricmp(component.c_str(), "tap0901") != 0 || id.empty()) continue;
    const std::string name = connection_name(id);
    if (!wanted.empty() && _stricmp(wanted.c_str(), id.c_str()) != 0 && wanted != name) continue;
    const std::string path = "\\\\.\\Global\\" + id + ".tap";
    HANDLE cand = CreateFileA(path.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr, OPEN_EXISTING,
                              FILE_ATTRIBUTE_SYSTEM | FILE_FLAG_OVERLAPPED, nullptr);
    if (cand != INVALID_HANDLE_VALUE) {
      h = cand;
      _name = name;
      break;
    }
    last_path = path;
    last_err = GetLastError();
  }
  RegCloseKey(cls);
  if (h == INVALID_HANDLE_VALUE) {
    if (last_path.empty()) {
      error = "no TAP-Windows (tap0901) adapter found: install tap-windows6";
    } else if (last_err == ERROR_FILE_NOT_FOUND) {
      error = "cannot open " + last_path +
              " (error 2: TAP adapter is not present; reinstall windrop to recreate it)";
    } else {
      error = "cannot open " + last_path + " (error " + std::to_string(last_err) +
              "): is another program using the TAP adapter?";
    }
    return false;
  }
  DWORD got = 0;
  if (!ioctl_wait(h, kTapGetMac, _mac.data(), 6, _mac.data(), 6, &got) || got != 6) {
    CloseHandle(h);
    error = "the TAP adapter did not give its MAC address";
    return false;
  }
  _handle = h;
  _read_event = CreateEventA(nullptr, TRUE, FALSE, nullptr);
  for (unsigned i = 0; i < kWriterThreads; i++) {
    auto op = std::make_unique<PendingOp>();
    op->event = CreateEventA(nullptr, TRUE, FALSE, nullptr);
    op->buf.reserve(2048);
    _write_ctx[i].op = std::move(op);
    if (i < _write_threads) _writers[i] = std::thread(&TapAdapter::write_loop, this, i);
  }
  _read_buf.resize(2048);
  _free_pool.reserve(kFreePoolMax);
  for (size_t i = 0; i < 16; i++) {
    std::vector<uint8_t> b;
    b.reserve(2048);
    _free_pool.push_back(std::move(b));
  }
  return true;
}

bool TapAdapter::set_connected(bool up) {
  ULONG status = up ? 1 : 0;
  DWORD got = 0, err = 0;
  const bool ok = _handle && ioctl_wait(_handle, kTapSetMediaStatus, &status, sizeof(status), &status,
                                        sizeof(status), &got, &err);
  if (!ok) _last_ctl_err.store(err ? err : 1, std::memory_order_relaxed);
  return ok;
}

bool TapAdapter::read(std::vector<uint8_t> &frame, unsigned timeout_ms) {
  frame.clear();
  if (!_handle) return false;
  auto *ov = reinterpret_cast<OVERLAPPED *>(_read_ov);
  static_assert(sizeof(OVERLAPPED) <= sizeof(_read_ov), "overlapped storage");
  if (!_read_pending) {
    std::memset(ov, 0, sizeof(*ov));
    ov->hEvent = _read_event;
    ResetEvent(_read_event);
    DWORD got = 0;
    if (ReadFile(_handle, _read_buf.data(), static_cast<DWORD>(_read_buf.size()), &got, ov)) {
      frame.assign(_read_buf.begin(), _read_buf.begin() + got);
      return true;
    }
    if (GetLastError() != ERROR_IO_PENDING) return false;
    _read_pending = true;
  }
  if (WaitForSingleObject(_read_event, timeout_ms) != WAIT_OBJECT_0) return true;
  DWORD got = 0;
  _read_pending = false;
  if (!GetOverlappedResult(_handle, ov, &got, FALSE)) return false;
  frame.assign(_read_buf.begin(), _read_buf.begin() + got);
  return true;
}

std::vector<uint8_t> TapAdapter::acquire_buf(size_t size) {
  std::vector<uint8_t> buf;
  {
    std::lock_guard<std::mutex> lock(_write_mutex);
    if (!_free_pool.empty()) {
      buf = std::move(_free_pool.back());
      _free_pool.pop_back();
    }
  }
  if (buf.capacity() < 2048 && size <= 2048) buf.reserve(2048);
  buf.resize(size);
  return buf;
}

void TapAdapter::recycle_buf(std::vector<uint8_t> &&buf) {
  if (buf.capacity() == 0 || buf.capacity() > 4096) return;
  buf.clear();
  std::lock_guard<std::mutex> lock(_write_mutex);
  if (_free_pool.size() < kFreePoolMax) _free_pool.push_back(std::move(buf));
}

bool TapAdapter::write(const uint8_t *frame, size_t len) {
  if (!_handle) return false;
  std::vector<uint8_t> buf = acquire_buf(len);
  if (len) std::memcpy(buf.data(), frame, len);
  return submit_buf(std::move(buf));
}

bool TapAdapter::write_eth(const uint8_t *da, const uint8_t *sa, uint16_t ethertype,
                           const uint8_t *payload, size_t len) {
  if (!_handle) return false;
  std::vector<uint8_t> buf = acquire_buf(14 + len);
  std::memcpy(buf.data(), da, 6);
  std::memcpy(buf.data() + 6, sa, 6);
  buf[12] = static_cast<uint8_t>(ethertype >> 8);
  buf[13] = static_cast<uint8_t>(ethertype);
  if (len) std::memcpy(buf.data() + 14, payload, len);
  return submit_buf(std::move(buf));
}

bool TapAdapter::submit_buf(std::vector<uint8_t> &&frame) {
  if (!_write_threads) return write_one(std::move(frame), _write_ctx[0]);
  if (!_handle) return false;
  bool was_empty = false;
  {
    std::lock_guard<std::mutex> lock(_write_mutex);
    if (_write_stop) return false;
    if (_write_queue.size() >= kMaxQueue) {
      if (_free_pool.size() < kFreePoolMax && frame.capacity() <= 4096) {
        frame.clear();
        _free_pool.push_back(std::move(frame));
      }
      _stat_drops.fetch_add(1, std::memory_order_relaxed);
      return false;
    }
    was_empty = _write_queue.empty();
    _write_queue.push_back(std::move(frame));
    const uint64_t qsz = static_cast<uint64_t>(_write_queue.size());
    uint64_t prev = _stat_queued_max.load(std::memory_order_relaxed);
    while (qsz > prev && !_stat_queued_max.compare_exchange_weak(prev, qsz, std::memory_order_relaxed)) {
    }
  }
  if (was_empty) _write_cv.notify_one();
  return true;
}

void TapAdapter::write_loop(unsigned index) {
  SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
  WriteCtx &ctx = _write_ctx[index];
  std::vector<std::vector<uint8_t>> batch;
  std::vector<std::vector<uint8_t>> reclaimed;
  batch.reserve(64);
  reclaimed.reserve(64);
  for (;;) {
    batch.clear();
    {
      std::unique_lock<std::mutex> lock(_write_mutex);
      for (auto &buf : reclaimed) {
        if (_free_pool.size() < kFreePoolMax && buf.capacity() <= 4096) {
          buf.clear();
          _free_pool.push_back(std::move(buf));
        }
      }
      reclaimed.clear();
      _write_cv.wait(lock, [this] { return _write_stop || !_write_queue.empty(); });
      if (_write_stop && _write_queue.empty()) break;
      for (size_t i = 0; i < 64 && !_write_queue.empty(); ++i) {
        batch.push_back(std::move(_write_queue.front()));
        _write_queue.pop_front();
      }
    }
    for (auto &frame : batch) {
      write_one(std::move(frame), ctx, &reclaimed);
    }
  }
}

bool TapAdapter::write_one(std::vector<uint8_t> &&frame, WriteCtx &ctx,
                           std::vector<std::vector<uint8_t>> *reclaimed) {
  if (!ctx.op) {
    ctx.op = std::make_unique<PendingOp>();
    ctx.op->event = CreateEventA(nullptr, TRUE, FALSE, nullptr);
  }
  PendingOp *op = ctx.op.get();
  if (!op || !op->event) return false;
  const auto started = std::chrono::steady_clock::now();
  op->buf.swap(frame);
  std::memset(&op->ov, 0, sizeof(op->ov));
  op->ov.hEvent = op->event;
  ResetEvent(op->event);
  DWORD put = 0;
  bool ok = false;
  bool leaked = false;
  DWORD err = 0;
  if (WriteFile(_handle, op->buf.data(), static_cast<DWORD>(op->buf.size()), &put, &op->ov)) {
    ok = true;
  } else if ((err = GetLastError()) == ERROR_IO_PENDING) {
    if (WaitForSingleObject(op->event, 500) == WAIT_OBJECT_0) {
      ok = GetOverlappedResult(_handle, &op->ov, &put, FALSE) != 0;
      if (!ok) err = GetLastError();
    } else {
      /* Bounded cancel wait (Codex review #8 / round 2 #14): if the kernel
       * still holds the IRP after 1 s, detach and leak op so we neither UAF
       * nor deadlock shutdown. */
      CancelIoEx(_handle, &op->ov);
      if (WaitForSingleObject(op->event, 1000) == WAIT_OBJECT_0) {
        GetOverlappedResult(_handle, &op->ov, &put, FALSE);
      } else {
        ctx.op.release();
        leaked = true;
      }
      err = ERROR_TIMEOUT;
    }
  }
  if (!leaked) {
    frame.swap(op->buf);
    if (reclaimed) {
      if (frame.capacity() > 0 && frame.capacity() <= 4096) {
        frame.clear();
        reclaimed->push_back(std::move(frame));
      }
    } else {
      recycle_buf(std::move(frame));
    }
  }
  const auto us = static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::microseconds>(
                                            std::chrono::steady_clock::now() - started)
                                            .count());
  _stat_writes.fetch_add(1, std::memory_order_relaxed);
  _stat_total_us.fetch_add(us, std::memory_order_relaxed);
  uint64_t prev_max = _stat_max_us.load(std::memory_order_relaxed);
  while (us > prev_max && !_stat_max_us.compare_exchange_weak(prev_max, us, std::memory_order_relaxed)) {
  }
  if (!ok) {
    _stat_failed.fetch_add(1, std::memory_order_relaxed);
    _last_err.store(err ? err : 1UL, std::memory_order_relaxed);
  }
  return ok;
}
