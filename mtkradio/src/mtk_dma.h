// SPDX-License-Identifier: GPL-2.0-only
/*
 * 32-bit DMA physical memory pool for MT7921/MT7922 WFDMA.
 * Thin adapter over radiocommon's canonical DmaPool with a 4 GiB physical ceiling.
 */
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

#include "dma.h"

namespace mtk {

struct DmaBuf {
  uint8_t *va = nullptr;
  uint32_t pa = 0; /* 32-bit bus address (< 4 GiB) */
  size_t size = 0;
  explicit operator bool() const { return va != nullptr; }
};

class DmaPool32 {
public:
  DmaPool32() = default;
  ~DmaPool32() = default;
  DmaPool32(const DmaPool32 &) = delete;
  DmaPool32 &operator=(const DmaPool32 &) = delete;

  static constexpr size_t kPageBytes = DmaPool::kPageBytes;
  static constexpr uintptr_t kMaxPfn32 = 0x100000u; /* 4 GiB / 4 KiB */

  bool init(size_t want_pages, size_t min_pages, std::string &error) {
    return _pool.init(want_pages, min_pages, error, 1ULL << 32);
  }

  DmaBuf alloc(size_t size, size_t align = 256) { return wrap(_pool.alloc(size, align)); }
  DmaBuf alloc_page() { return wrap(_pool.alloc_page()); }
  void trim() { _pool.trim(); }

  size_t pages_locked() const { return _pool.pages_locked(); }
  size_t pages_used() const { return _pool.pages_used(); }

private:
  static DmaBuf wrap(const ::DmaBuf &b) {
    if (!b || b.pa >= (1ULL << 32)) return {};
    return {b.va, static_cast<uint32_t>(b.pa), b.size};
  }

  DmaPool _pool;
};

} // namespace mtk
