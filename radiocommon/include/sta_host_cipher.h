// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include "ccmp.h"
#include <array>

// A receive key for a radio that delivers untouched MPDUs when a suite
// is not offloaded. The caller checks BSSID and receiver before dispatch.
// Use a single TX PN across TIDs and management (GCMP nonce = A2 || PN).
class StaHostCipher {
public:
  bool install(const uint8_t *key, sta_rsn::Pairwise suite, unsigned id, uint64_t rsc) {
    clear();
    if (id > 3 || rsc >= (1ULL << 48) || !_key.set(key, suite)) return false;
    _index = id;
    _last.fill(rsc);
    _gcmp = suite != sta_rsn::Pairwise::Ccmp128;
    return true;
  }
  bool gcmp() const { return _gcmp; }
  void clear() {
    _key.clear();
    _gcmp = false;
    _last.fill(0);
  }
  bool protect(const uint8_t *f, size_t len, uint64_t &pn, std::vector<uint8_t> &out) const {
    if (!_key.valid() || len < 24 || (f[4] & 1) || pn >= (1ULL << 48) - 1) return false;
    return _key.seal(f, len, ++pn, _index, out);
  }
  bool receive(const uint8_t *f, size_t len, std::vector<uint8_t> &out) {
    const size_t h = ccmp::header_len(f, len);
    if (!h || len < h + 8 || !(f[1] & 0x40) || f[h+2] ||
        f[h+3] != (0x20 | (_index << 6))) return false;
    const bool data = (f[0] & 0x0c) == 8;
    if (data ? ((f[1] & 3) != 2 || (f[0] & 0x40)) : ((f[0] & 0x0c) || (f[1] & 3))) return false;
    if ((f[1] & 4) || (f[22] & 15)) return false;
    const unsigned queue = !data ? 16 : (f[0] & 0x80) ? (f[24] & 15) : 0;
    auto &last = _last[queue];
    const uint64_t pn = ccmp::packet_number(f + h);
    if (pn <= last || !_key.open(f, len, out)) return false;
    last = pn;
    return true;
  }
private:
  ccmp::Key _key;
  unsigned _index = 0;
  bool _gcmp = false;
  std::array<uint64_t, 17> _last{};
};
