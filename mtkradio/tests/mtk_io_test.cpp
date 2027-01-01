// SPDX-License-Identifier: GPL-2.0-only
#undef NDEBUG
#include <windows.h>
#include <cassert>
#include <chrono>
#include <cstdio>

#include "mtk_dev.h"

int main() {
  // No device is opened: failed I/O must retain its own error, even after other
  // Windows calls replace GetLastError. All-ones here is not a hardware sample.
  RegProxy proxy;
  assert(proxy.read32(0) == UINT32_MAX);
  assert(proxy.failed() && proxy.error_code() == ERROR_INVALID_HANDLE);
  SetLastError(ERROR_ACCESS_DENIED);
  assert(proxy.error_code() == ERROR_INVALID_HANDLE);
  assert(!proxy.set_close_ops({}));
  assert(proxy.error_code() == ERROR_INVALID_HANDLE);
  assert(!proxy.write32(0, 0));

  // Exercise the real MTK polling entry point with the unopened proxy. It must
  // stop on transport failure rather than wait out the hardware timeout.
  mtk::MtkDevice dev([](const std::string &) {});
  const auto start = std::chrono::steady_clock::now();
  assert(!dev.poll_reg(mtk::MT_WFSYS_SW_RST_B, mtk::WFSYS_SW_INIT_DONE,
                       mtk::WFSYS_SW_INIT_DONE, 10000));
  assert(std::chrono::steady_clock::now() - start < std::chrono::seconds(1));
  std::puts("mtk_io_test: failed reads, retained errors, close-op failure and bounded polling passed");
}
