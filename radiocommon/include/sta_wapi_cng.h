// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <array>
#include <cstddef>
#include <cstdint>

namespace sta_wapi {
using Point = std::array<uint8_t, 49>;
using Signature = std::array<uint8_t, 48>;

class Agreement {
public:
  Agreement() = default;
  Agreement(const Agreement &) = delete;
  Agreement &operator=(const Agreement &) = delete;
  ~Agreement() { clear(); }
  void clear();
  bool start(Point &pub);
  bool derive(const Point &peer, const uint8_t ae_nonce[32], const uint8_t sta_nonce[32], uint8_t bk[16]);
private:
  void *alg_ = nullptr, *key_ = nullptr;
};

bool verify(const Point &signer, const uint8_t *data, size_t len, const Signature &signature);
} // namespace sta_wapi
