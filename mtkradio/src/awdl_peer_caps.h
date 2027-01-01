// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "awdl_policy.h"

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>

namespace mtk {

// Peer receive capabilities, rather than the capabilities of our own adapter.
// Missing capabilities permit legacy OFDM only. An ADDBA agreement does not
// establish a PHY mode, channel width, or number of spatial streams.
struct AwdlPeerCaps {
  bool ht = false, vht = false, he = false;
  uint16_t ht_cap = 0;
  uint8_t ampdu = 0;
  std::array<uint8_t, 2> ht_mcs{};
  uint32_t vht_cap = 0;
  uint16_t vht_rx_mcs = 0xffff, vht_tx_mcs = 0xffff;

  bool operator==(const AwdlPeerCaps &) const = default;

  AwdlPeerCaps on_channel(uint8_t channel) const {
    AwdlPeerCaps allowed = *this;
    if (channel <= 14 || !vht) {
      // The HE flag alone doesn't describe a usable 5 GHz channel width.
      allowed.vht = allowed.he = false;
      allowed.vht_cap = 0;
      allowed.vht_rx_mcs = allowed.vht_tx_mcs = 0xffff;
    }
    return allowed;
  }

  uint8_t nss() const {
    if (vht) return ((vht_rx_mcs >> 2) & 3u) != 3u ? 2u : 1u;
    return ht && ht_mcs[1] ? 2u : 1u;
  }
  uint8_t bw(unsigned local_mhz, uint8_t channel) const {
    const uint8_t local = channel <= 14 || local_mhz < 40 ? 0u : local_mhz < 80 ? 1u : 2u;
    const uint8_t peer = vht ? 2u : ht && (ht_cap & 2u) ? 1u : 0u;
    return std::min(local, peer);
  }
  uint8_t ht_ampdu(bool allow_64k) const {
    if (!ht) return 0;
    // Keep the peer's minimum spacing and the smaller of the two length limits.
    return static_cast<uint8_t>((ampdu & 0x1cu) | std::min(ampdu & 3u, allow_64k ? 3u : 1u));
  }
  bool ldpc(bool use_vht) const { return use_vht ? (vht_cap & 0x10u) != 0 : (ht_cap & 1u) != 0; }
  bool sgi(uint8_t width) const {
    return width == 2 ? vht && (vht_cap & 0x20u) : ht && (ht_cap & (width ? 0x40u : 0x20u));
  }
};

struct AwdlPeerCapsUpdate {
  AwdlPeerCaps caps;
  bool ht_seen = false, vht_seen = false, he_seen = false;
};

inline uint16_t caps_le16(const uint8_t *p) { return uint16_t(p[0] | uint16_t(p[1]) << 8); }
inline uint32_t caps_le32(const uint8_t *p) { return uint32_t(caps_le16(p)) | uint32_t(caps_le16(p + 2)) << 16; }

// HT is AWDL TLV 7; VHT is IEEE element 191 in container TLV 17. PSF and
// MIF need not contain identical TLVs, so omitted fields do not revoke a
// capability learned from another complete frame from the same peer.
inline bool parse_awdl_peer_caps(const uint8_t *f, size_t len, AwdlPeerCapsUpdate &out) {
  if (!f || len < 40 || !awdl::is_awdl_action(f, len)) return false;
  AwdlPeerCapsUpdate parsed;
  for (size_t p = 40; p < len;) {
    if (len - p < 3) {
      // As in awdl_tlv_fit, only zero padding may follow the last complete TLV.
      if (std::any_of(f + p, f + len, [](uint8_t b) { return b != 0; })) return false;
      break;
    }
    const size_t n = caps_le16(f + p + 1);
    if (n > len - p - 3) return false;
    const uint8_t *v = f + p + 3;
    if (f[p] == 7) {
      if (n < 6) return false;
      parsed.ht_seen = true;
      parsed.caps.ht_cap = caps_le16(v + 2);
      parsed.caps.ampdu = v[4];
      parsed.caps.ht_mcs = {v[5], n > 6 ? v[6] : uint8_t{0}};
      parsed.caps.ht = parsed.caps.ht_mcs[0] != 0;
    } else if (f[p] == 17) {
      for (size_t i = 0; i < n;) {
        if (n - i < 2 || v[i + 1] > n - i - 2) return false;
        if (v[i] == 191) {
          if (v[i + 1] != 12) return false;
          parsed.vht_seen = true;
          parsed.caps.vht_cap = caps_le32(v + i + 2);
          // The MT792x radio uses at most two streams.
          parsed.caps.vht_rx_mcs = caps_le16(v + i + 6) | 0xfff0u;
          parsed.caps.vht_tx_mcs = caps_le16(v + i + 10) | 0xfff0u;
          parsed.caps.vht = (parsed.caps.vht_rx_mcs & 3u) != 3u;
        }
        i += 2 + v[i + 1];
      }
    } else if (f[p] == 12) {
      if (n < 2) return false;
      const uint16_t flags = caps_le16(v);
      // Optional fields precede extended flags. Byte 14 is correct for only
      // one layout; it may instead contain a MAC address or UMI options.
      size_t q = 2;
      if (flags & 0x0100u) q += 3; // country
      if (flags & 0x0200u) q += 2; // social channels
      if (flags & 0x0001u) q += 8; // infrastructure BSSID and channel
      if (flags & 0x0002u) q += 6; // infrastructure address
      if (flags & 0x0004u) q += 6; // AWDL address
      if (flags & 0x0010u) q += 2; // UMI
      if (q > n) return false;
      if (flags & 0x1000u) {
        if (n - q < 2) return false;
        const size_t options = caps_le16(v + q);
        q += 2;
        if (options > n - q) return false;
        q += options;
      }
      if (flags & 0x8000u) {
        if (n - q < 2) return false;
        parsed.he_seen = true;
        parsed.caps.he = (caps_le16(v + q) & 0x0100u) != 0;
      }
    }
    p += 3 + n;
  }
  if (!parsed.ht_seen && !parsed.vht_seen && !parsed.he_seen) return false;
  out = parsed;
  return true;
}

class AwdlPeerCapsCache {
 public:
  static constexpr size_t kCapacity = 32;
  void clear() { entries = {}; }
  AwdlPeerCaps get(const uint8_t mac[6]) const {
    for (const auto &e : entries) if (e.used && !std::memcmp(e.mac.data(), mac, 6)) return e.caps;
    return {};
  }
  bool note(const uint8_t *frame, size_t len, uint64_t now) {
    return note(frame, len, now, [](const uint8_t *) { return false; });
  }
  template <class Preserve>
  bool note(const uint8_t *frame, size_t len, uint64_t now, Preserve preserve) {
    static constexpr uint8_t bssid[6] = {0x00, 0x25, 0x00, 0xff, 0x94, 0x73};
    if (!frame || len < 40 || std::memcmp(frame + 16, bssid, sizeof(bssid))) return false;
    AwdlPeerCapsUpdate update;
    if (!parse_awdl_peer_caps(frame, len, update) || (frame[10] & 1u)) return false;
    Entry *slot = nullptr;
    for (auto &e : entries) if (e.used && !std::memcmp(e.mac.data(), frame + 10, 6)) { slot = &e; break; }
    if (!slot) {
      for (auto &e : entries) {
        if (!e.used) { slot = &e; break; }
        if (!preserve(e.mac.data()) && (!slot || e.heard < slot->heard)) slot = &e;
      }
      if (!slot) return false;
      *slot = {};
      slot->used = true;
      std::memcpy(slot->mac.data(), frame + 10, 6);
    }
    const auto previous = slot->caps;
    if (update.ht_seen) {
      slot->caps.ht = update.caps.ht;
      slot->caps.ht_cap = update.caps.ht_cap;
      slot->caps.ampdu = update.caps.ampdu;
      slot->caps.ht_mcs = update.caps.ht_mcs;
    }
    if (update.vht_seen) {
      slot->caps.vht = update.caps.vht;
      slot->caps.vht_cap = update.caps.vht_cap;
      slot->caps.vht_rx_mcs = update.caps.vht_rx_mcs;
      slot->caps.vht_tx_mcs = update.caps.vht_tx_mcs;
    }
    if (update.he_seen) slot->caps.he = update.caps.he;
    slot->heard = now;
    return !(previous == slot->caps);
  }
 private:
  struct Entry { bool used = false; std::array<uint8_t, 6> mac{}; AwdlPeerCaps caps; uint64_t heard = 0; };
  std::array<Entry, kCapacity> entries{};
};

} // namespace mtk
