// SPDX-License-Identifier: GPL-2.0-only
#undef NDEBUG
#include "mtk_dev.h"
#include "mtk_platform.h"
#include <cassert>
#include <cstdio>
#include <vector>

namespace mtk {
struct MtkPeerCapsTest {
  static void check_phy_update(AwdlPeerCaps modern, const AwdlPeerCaps &legacy) {
    modern.he = true;
    const auto update = MtkDevice::build_peer_phy_update(3, modern, 2, modern.ht_ampdu(true));
    const size_t he = 8 + 12, he_v2 = he + 28, state = he_v2 + 28 + 16;
    assert(update[1] == 3 && update[2] == 5);
    // Connac2 HE and HE_V2 both require the 16 us packet extension. This
    // checks the same encoded records submitted to firmware in production.
    assert(update[he + 18] == 2 && update[he_v2 + 21] == 2);
    assert(caps_le16(update.data() + he + 20) == caps_le16(update.data() + he_v2 + 22));
    assert(update[state + 9] == 0x12);
    const auto old = MtkDevice::build_peer_phy_update(1, legacy, 1, legacy.ht_ampdu(true));
    assert(old[he + 18] == 0 && old[he_v2 + 21] == 0);
    assert(caps_le16(old.data() + he + 20) == 0xffff);
    assert(caps_le16(old.data() + he_v2 + 22) == 0xffff);
    assert(old[state + 9] == 1);
  }
  static void check_reuse(MtkDevice &device, const uint8_t mac[6], const uint8_t replacement[6]) {
    for (uint8_t i = 1; i < MtkDevice::kApWcid; ++i) {
      device._peers[i].in_use = true;
      device._peers[i].last_used_ms = i;
    }
    auto &peer = device._peers[1];
    std::memcpy(peer.mac.data(), mac, 6);
    peer.caps = device.awdl_peer_caps(mac);
    peer.programmed_bw = device.awdl_peer_bw(peer.caps);
    peer.tx_ba_active[0] = peer.tx_ba_amsdu[0] = true;
    assert(device.peer_tx_ba_active(mac) && device.peer_tx_ba_amsdu(mac));
    device._channel = 6;
    assert(!device.peer_tx_ba_active(mac) && !device.peer_tx_ba_amsdu(mac));
    assert(device.get_or_add_peer_wcid(mac) == 1); // Don't reset an active BA session.
    device._channel = 149;
    assert(device.peer_tx_ba_active(mac));
    peer.last_used_ms = 1;
    // A WTBL admission poll failure occurs before peer registration is sent.
    // Keep the existing peer's ownership and BA state until firmware may change.
    assert(device.get_or_add_peer_wcid(replacement) < 0);
    assert(device.find_peer_wcid(mac) == 1 && device.find_peer_wcid(replacement) < 0);
    assert(device.peer_tx_ba_active(mac) && device.peer_tx_ba_amsdu(mac));

    // No BA sessions left. Now an outdated PHY must be reprogrammed, not reused.
    peer.caps = {};
    peer.tx_ba_active.fill(false);
    peer.rx_ba_active.fill(false);
    assert(device.get_or_add_peer_wcid(mac) < 0);
    assert(peer.in_use && !device.peer_rate_ready(peer));
  }
  static void check_channel_hops(const std::vector<uint8_t> &action) {
    MtkDevice device([](const std::string &) {});
    const uint8_t *mac = action.data() + 10;
    device.set_awdl_channel(149, 80);
    device.note_peer_caps(action.data(), action.size());
    // Register while on a 2.4 GHz social channel, then retain the BA session
    // when returning to the 5 GHz AWDL home channel.
    device._channel = 6;
    device._width_mhz = 20;
    auto &peer = device._peers[1];
    peer.in_use = true;
    std::memcpy(peer.mac.data(), mac, 6);
    peer.caps = device.awdl_peer_caps(mac);
    peer.programmed_bw = device.awdl_peer_bw(peer.caps);
    peer.rx_ba_active[0] = true;
    peer.tx_ba_active[0] = peer.tx_ba_amsdu[0] = true;
    assert(peer.caps.vht && peer.programmed_bw == 2);
    assert(device.peer_phy_matches(peer));
    assert(!device.peer_tx_ba_active(mac));
    const auto update = MtkDevice::build_peer_phy_update(
        1, peer.caps, device.awdl_peer_bw(peer.caps), peer.caps.ht_ampdu(true));
    assert(update[8 + 12 + 28 + 28 + 16 + 9] == 0x12);
    device._channel = 149;
    device._width_mhz = 80;
    assert(device.get_or_add_peer_wcid(mac) == 1);
    assert(device.peer_tx_ba_active(mac) && device.peer_tx_ba_amsdu(mac));
    const auto programmed = peer.caps;
    // A narrow 5 GHz station visit must not reprogram the AWDL rate table.
    device._channel = 36;
    device._width_mhz = 20;
    assert(device.peer_phy_matches(peer));
    assert(!device.peer_tx_ba_active(mac));
    assert(device.get_or_add_peer_wcid(mac) == 1);
    TxParams requested;
    requested.is_vht = true; requested.bw = 2; requested.nss = 2; requested.mcs = 9;
    assert(device.peer_tx_params(mac, requested).bw == 0);
    device._channel = 149;
    device._width_mhz = 80;
    assert(peer.caps == programmed);
    assert(peer.rx_ba_active[0] && peer.tx_ba_active[0]);
    assert(device.peer_tx_ba_active(mac) && device.peer_tx_ba_amsdu(mac));
    // When AWDL itself is 2.4 GHz, a 5 GHz station visit must not enable VHT.
    device.set_awdl_channel(6, 80);
    peer.caps = device.awdl_peer_caps(mac);
    peer.programmed_bw = device.awdl_peer_bw(peer.caps);
    assert(peer.caps.ht && !peer.caps.vht && !peer.caps.he && peer.programmed_bw == 0);
    device._channel = 36;
    assert(device.peer_phy_matches(peer) && device.peer_rate_ready(peer));
    const auto tx = device.peer_tx_params(mac, requested);
    assert(tx.is_ht && !tx.is_vht && tx.bw == 0);
  }
  static void check_cache_flood(const std::vector<uint8_t> &action) {
    MtkDevice device([](const std::string &) {});
    const uint8_t *mac = action.data() + 10;
    device.note_peer_caps(action.data(), action.size());
    auto &peer = device._peers[1];
    peer.in_use = true;
    std::memcpy(peer.mac.data(), mac, 6);
    peer.caps = device.awdl_peer_caps(mac);
    peer.programmed_bw = device.awdl_peer_bw(peer.caps);
    peer.tx_ba_active[0] = peer.tx_ba_amsdu[0] = true;
    const auto expected = peer.caps;
    for (unsigned i = 0; i < AwdlPeerCapsCache::kCapacity * 3; ++i) {
      auto unknown = action;
      unknown[10] = 0x04;
      unknown[15] = static_cast<uint8_t>(i);
      device.note_peer_caps(unknown.data(), unknown.size());
    }
    assert(device.awdl_peer_caps(mac) == expected);
    assert(device.peer_tx_ba_active(mac) && device.peer_tx_ba_amsdu(mac));
  }
  static void check_late_caps(const std::vector<uint8_t> &action) {
    MtkDevice device([](const std::string &) {});
    const uint8_t *mac = action.data() + 10;
    auto &peer = device._peers[1];
    peer.in_use = true;
    std::memcpy(peer.mac.data(), mac, 6);
    peer.rx_ba_active[0] = peer.tx_ba_active[0] = peer.tx_ba_amsdu[0] = true;
    device.note_peer_caps(action.data(), action.size());
    const auto caps = device.awdl_peer_caps(mac);
    assert(caps.vht && !device.peer_phy_matches(peer));
    const auto rates = MtkDevice::build_peer_rate_update(1, caps, caps.ht_ampdu(true));
    assert(rates[1] == 1 && caps_le16(rates.data() + 2) == 3);
    assert(caps_le16(rates.data() + 8) == STA_REC_HT);
    assert(caps_le16(rates.data() + 16) == STA_REC_VHT);
    assert(caps_le16(rates.data() + 24) == caps.vht_rx_mcs);
    assert(caps_le16(rates.data() + 32) == STA_REC_WTBL);
    assert(rates[37] == WTBL_SET && caps_le16(rates.data() + 38) == 2);
    assert(caps_le16(rates.data() + 44) == WTBL_HT);
    assert(caps_le16(rates.data() + 56) == WTBL_VHT);
    // The unopened proxy causes update failure. A retry must remain pending
    // while host RX/TX BA windows and WCID ownership are kept intact.
    assert(!device.update_peer_phy(1));
    assert(peer.in_use && peer.phy_dirty && peer.phy_retry_ms > 0);
    assert(peer.rx_ba_active[0] && peer.tx_ba_active[0] && peer.tx_ba_amsdu[0]);
    assert(!device.peer_rate_ready(peer));
    peer.caps = caps;
    peer.programmed_bw = device.awdl_peer_bw(caps);
    assert(!device.peer_rate_ready(peer)); // An unverified partial update is still disabled.
  }
  static void check_phy_quiescence(const std::vector<uint8_t> &action) {
    MtkDevice device([](const std::string &) {});
    auto &peer = device._peers[1];
    peer.in_use = true;
    std::memcpy(peer.mac.data(), action.data() + 10, 6);
    peer.rx_ba_active[0] = peer.tx_ba_active[0] = true;
    device.note_peer_caps(action.data(), action.size());
    assert(!device.peer_phy_update_due(0, 0));
    assert(!device.peer_phy_update_due(MtkDevice::kApWcid, 0));
    assert(!device.peer_phy_update_due(2, 0));

    // A continuously sending second peer must not starve this peer's update.
    auto &other = device._tx_ba_tokens[0];
    other.in_flight = true;
    other.wcid = 2;
    other.ts_ms = 1200;
    device._tx_ba_in_flight = 1;
    assert(device.peer_phy_update_due(1, 0));
    // A full one-slot MCU ring rejects enqueue before any descriptor or I/O.
    device._tx_mcu.count = 1;
    device._dma_running = true;
    device.flush_peer_phy_updates();
    device._dma_running = false;
    assert(peer.phy_attempts == 1 && peer.phy_dirty);
    peer.phy_retry_ms = 0;
    peer.phy_attempts = 0;

    // Short BA MPDUs need the same quiescence as long A-MSDUs.
    auto &target = device._tx_ba_tokens[1];
    target.in_flight = true;
    target.wcid = 1;
    target.long_amsdu_wcid = 0;
    device._tx_ba_in_flight = 2;
    assert(!device.peer_phy_update_due(1, 0));
    assert(!device.update_peer_phy(1) && peer.phy_attempts == 0);
    const std::array<uint32_t, 3> completion = {
        field_prep(MT_TX_FREE_MSDU_CNT, 1), 0,
        field_prep(MT_TX_FREE_MSDU_ID, MtkDevice::kTxBaTokenBase + 1)};
    device.handle_tx_free(reinterpret_cast<const uint8_t *>(completion.data()), sizeof(completion));
    assert(!target.in_flight && target.wcid == 0);
    assert(other.in_flight && device._tx_ba_in_flight == 1);
    assert(device.peer_phy_update_due(1, 0));

    target.in_flight = true;
    target.wcid = 1;
    target.ts_ms = 1000;
    device._tx_ba_in_flight = 2;
    device.reap_tx_tokens(1000 + MtkDevice::kTxTokenTimeoutMs - 1);
    assert(!device.peer_phy_update_due(1, 0));
    device.reap_tx_tokens(1000 + MtkDevice::kTxTokenTimeoutMs);
    assert(!target.in_flight && target.wcid == 0);
    assert(other.in_flight && device._tx_ba_in_flight == 1);
    assert(device.peer_phy_update_due(1, 0));
    assert(peer.rx_ba_active[0] && peer.tx_ba_active[0]);
  }
  static void check_phy_retry_limit(const std::vector<uint8_t> &action) {
    unsigned exhausted = 0;
    MtkDevice device([&](const std::string &message) {
      if (message.find("retaining BA with fixed rates") != std::string::npos) ++exhausted;
    });
    auto &peer = device._peers[1];
    peer.in_use = true;
    std::memcpy(peer.mac.data(), action.data() + 10, 6);
    peer.rx_ba_active[0] = peer.tx_ba_active[0] = peer.tx_ba_amsdu[0] = true;
    device.note_peer_caps(action.data(), action.size());
    const auto original = peer.caps;
    for (unsigned attempt = 1; attempt <= MtkDevice::kPeerPhyMaxAttempts; ++attempt) {
      const uint64_t before = plat::now_ms();
      assert(!device.update_peer_phy(1)); // DMA is disabled: no firmware command can be sent.
      const uint64_t after = plat::now_ms();
      const uint64_t delay = 1000u << (attempt - 1u);
      assert(peer.phy_attempts == attempt && peer.phy_dirty && peer.caps == original);
      assert(peer.phy_retry_ms >= before + delay && peer.phy_retry_ms <= after + delay);
      assert(!device.peer_phy_update_due(1, peer.phy_retry_ms - 1));
      assert(device.peer_phy_update_due(1, peer.phy_retry_ms) ==
             (attempt < MtkDevice::kPeerPhyMaxAttempts));
      // Test the blocked retry without waiting on wall-clock sleeps.
      assert(!device.update_peer_phy(1) && peer.phy_attempts == attempt);
      peer.phy_retry_ms = 0;
    }
    assert(exhausted == 1);
    assert(!device.peer_phy_update_due(1, plat::now_ms() + 60000));
    assert(!device.update_peer_phy(1) && peer.phy_attempts == MtkDevice::kPeerPhyMaxAttempts);
    assert(exhausted == 1 && !device.peer_rate_ready(peer));
    assert(peer.rx_ba_active[0] && peer.tx_ba_active[0] && peer.tx_ba_amsdu[0]);

    // Identical announcements and home settings must not restart exhausted retries.
    device.note_peer_caps(action.data(), action.size());
    device.set_awdl_channel(149, 80);
    assert(peer.phy_attempts == MtkDevice::kPeerPhyMaxAttempts);
    auto changed = action;
    changed[45] ^= 1u; // Revise the advertised HT capability.
    device.note_peer_caps(changed.data(), changed.size());
    assert(peer.phy_attempts == 0 && peer.phy_retry_ms == 0);
    assert(device.peer_phy_update_due(1, 0));

    peer.phy_attempts = MtkDevice::kPeerPhyMaxAttempts;
    peer.phy_retry_ms = 60000;
    device.set_awdl_channel(149, 20);
    assert(peer.phy_attempts == 0 && peer.phy_retry_ms == 0);
    assert(device.peer_phy_update_due(1, 0));
    peer.phy_attempts = MtkDevice::kPeerPhyMaxAttempts;
    peer.phy_retry_ms = 60000;
    device.set_awdl_channel(6, 80);
    assert(peer.phy_attempts == 0 && peer.phy_retry_ms == 0);
    assert(device._awdl_width_mhz == 20 && device._channel == 149 && device._width_mhz == 80);
    peer.phy_attempts = MtkDevice::kPeerPhyMaxAttempts;
    device.set_awdl_channel(6, 40);
    assert(peer.phy_attempts == MtkDevice::kPeerPhyMaxAttempts); // Same effective 20 MHz.
  }
  static void check_full_ba_table(const uint8_t replacement[6]) {
    MtkDevice device([](const std::string &) {});
    for (uint8_t wcid = 1; wcid < MtkDevice::kApWcid; ++wcid) {
      auto &peer = device._peers[wcid];
      peer.in_use = true;
      peer.mac = {2, 1, 2, 3, 4, wcid};
      peer.tx_ba_active[0] = true;
    }
    assert(device.get_or_add_peer_wcid(replacement) < 0);
    assert(!device._proxy.failed()); // No firmware I/O when every slot has live BA.
    for (uint8_t wcid = 1; wcid < MtkDevice::kApWcid; ++wcid)
      assert(device._peers[wcid].in_use && device._peers[wcid].tx_ba_active[0]);
  }
};
} // namespace mtk

namespace {
constexpr uint8_t phone[] = {2, 0x10, 0x20, 0x30, 0x40, 0x50};
constexpr uint8_t modern[] = {2, 0x10, 0x20, 0x30, 0x40, 0x60};
std::vector<uint8_t> frame(const uint8_t mac[6]) {
  std::vector<uint8_t> f(40);
  f[0] = 0xd0;
  std::memcpy(f.data() + 10, mac, 6);
  const uint8_t bssid[] = {0x00, 0x25, 0x00, 0xff, 0x94, 0x73};
  std::memcpy(f.data() + 16, bssid, sizeof(bssid));
  const uint8_t action[] = {0x7f, 0, 0x17, 0xf2, 8};
  std::memcpy(f.data() + 24, action, sizeof(action));
  return f;
}
void tlv(std::vector<uint8_t> &f, uint8_t kind, std::initializer_list<uint8_t> value) {
  f.push_back(kind); f.push_back(static_cast<uint8_t>(value.size())); f.push_back(0);
  f.insert(f.end(), value);
}
std::vector<uint8_t> old_phone() {
  auto f = frame(phone);
  // iPhone 5s / iOS 10.3.3 payload captured through the radio. MACs are synthetic.
  tlv(f, 7, {0, 0, 0x6e, 1, 0x19, 0xff, 0, 0});
  return f;
}
std::vector<uint8_t> modern_phone() {
  auto f = frame(modern);
  // iPhone 15 Pro HT and VHT payloads from the same capture.
  tlv(f, 7, {0, 0, 0x6f, 0, 0x1f, 0xff, 0xff, 0, 0});
  tlv(f, 17, {0xbf, 12, 0x36, 0, 0x80, 3, 0xfa, 0xff, 0, 0, 0xfa, 0xff, 0, 0});
  return f;
}
}

int main() {
  mtk::AwdlPeerCapsCache cache;
  auto old = old_phone(), current = modern_phone();
  assert(cache.note(old.data(), old.size(), 1));
  auto caps = cache.get(phone);
  assert(caps.ht && !caps.vht && !caps.he && caps.nss() == 1);
  assert(caps.bw(80, 149) == 1 && caps.bw(20, 149) == 0);
  assert(!caps.ldpc(false) && caps.ampdu == 0x19);
  assert(caps.ht_ampdu(true) == 0x19 && caps.ht_ampdu(false) == 0x19);
  assert(cache.note(current.data(), current.size(), 2));
  assert(cache.get(modern).vht && cache.get(modern).nss() == 2);
  assert(cache.get(modern).ht_ampdu(true) == 0x1f && cache.get(modern).ht_ampdu(false) == 0x1d);
  assert(cache.get(modern).bw(80, 149) == 2 && cache.get(phone) == caps);
  const auto band = cache.get(modern).on_channel(6);
  assert(band.ht && !band.vht && !band.he && band.bw(80, 6) == 0);
  assert(cache.get(modern).on_channel(149) == cache.get(modern));

  // The captured iPhone 15 Pro action frames end in eight zero bytes after
  // the last TLV. A non-zero partial header must still reject the whole update.
  auto padded = current;
  padded.insert(padded.end(), 8, 0);
  mtk::AwdlPeerCapsUpdate parsed;
  assert(mtk::parse_awdl_peer_caps(padded.data(), padded.size(), parsed));
  assert(parsed.caps == cache.get(modern));
  padded.back() = 1;
  assert(!mtk::parse_awdl_peer_caps(padded.data(), padded.size(), parsed));

  // An HT-only PSF must not erase VHT learned from a MIF.
  auto partial = frame(modern);
  tlv(partial, 7, {0, 0, 0x6f, 0, 0x1f, 0xff, 0xff, 0, 0});
  cache.note(partial.data(), partial.size(), 3);
  assert(cache.get(modern).vht);
  auto broken = old;
  broken.push_back(17); broken.push_back(14); broken.push_back(0);
  assert(!cache.note(broken.data(), broken.size(), 4));
  assert(cache.get(phone) == caps);
  auto foreign_bssid = current;
  foreign_bssid[16] ^= 1u;
  assert(!cache.note(foreign_bssid.data(), foreign_bssid.size(), 4));
  assert(cache.get(modern).vht);
  for (size_t n = 0; n < old.size(); ++n) {
    mtk::AwdlPeerCapsUpdate update;
    assert(!mtk::parse_awdl_peer_caps(old.data(), n, update));
  }

  // Production rate selection, without opening or touching any hardware.
  mtk::MtkDevice device([](const std::string &) {});
  device.note_peer_caps(old.data(), old.size());
  device.note_peer_caps(current.data(), current.size());
  mtk::TxParams requested;
  requested.is_vht = true; requested.bw = 2; requested.nss = 2; requested.mcs = 9; requested.sgi = true;
  auto tx = device.peer_tx_params(phone, requested);
  assert(tx.is_ht && !tx.is_vht && tx.mcs == 7 && tx.nss == 1 && tx.bw == 1);
  auto vht = device.peer_tx_params(modern, requested);
  assert(vht.is_vht && vht.mcs == 9 && vht.nss == 2 && vht.bw == 2);
  auto slow = requested;
  slow.bw = 0;
  assert(device.peer_tx_params(modern, slow).mcs == 8);
  slow.mcs = 2;
  assert(device.peer_tx_params(phone, slow).mcs == 2);
  auto automatic = device.peer_tx_params(phone, {}, true);
  assert(automatic.is_ht && !automatic.is_vht && automatic.nss == 1 && automatic.bw == 1);
  uint8_t unknown[6] = {2, 3, 4, 5, 6, 7};
  auto legacy = device.peer_tx_params(unknown, requested);
  assert(!legacy.is_ht && !legacy.is_vht && legacy.rate_mbps == 6);
  mtk::TxParams ofdm;
  ofdm.rate_mbps = 24;
  ofdm.no_ack = true;
  const auto explicit_ofdm = device.peer_tx_params(unknown, ofdm);
  assert(!explicit_ofdm.is_ht && !explicit_ofdm.is_vht && explicit_ofdm.rate_mbps == 24);
  assert(explicit_ofdm.no_ack);

  auto one = frame(unknown);
  tlv(one, 17, {0xbf, 12, 0, 0, 0, 0, 0xfc, 0xff, 0, 0, 0xfc, 0xff, 0, 0});
  device.note_peer_caps(one.data(), one.size());
  auto narrow = device.peer_tx_params(unknown, requested);
  assert(narrow.is_vht && narrow.nss == 1 && narrow.mcs == 7 && !narrow.sgi);
  // Extended flags follow the indicated optional fields, not a fixed byte.
  auto he = frame(phone);
  tlv(he, 12, {0, 0x80, 0, 1});
  assert(cache.note(he.data(), he.size(), 5));
  assert(cache.get(phone).he && cache.get(phone).ht);
  assert(!cache.get(phone).on_channel(149).he);
  auto variable = frame(phone);
  std::vector<uint8_t> body(36);
  body[0] = 0x17; body[1] = 0x93; // all known optional fields + options + extended flags
  body[14] = 1; // part of the infrastructure BSSID, not HE
  body[29] = 3; // UMI options length; extended flags are at offset 34
  variable.insert(variable.end(), {12, 36, 0});
  variable.insert(variable.end(), body.begin(), body.end());
  assert(cache.note(variable.data(), variable.size(), 6));
  assert(!cache.get(phone).he);
  body[29] = 0xff;
  std::copy(body.begin(), body.end(), variable.begin() + 43);
  assert(!cache.note(variable.data(), variable.size(), 7));
  assert(!cache.get(phone).he);
  auto he_modern = frame(modern);
  tlv(he_modern, 12, {0, 0x80, 0x7d, 0x19});
  assert(cache.note(he_modern.data(), he_modern.size(), 8));
  assert(cache.get(modern).on_channel(149).he && !cache.get(modern).on_channel(6).he);
  // With the cache full, a refresh protects just that peer from eviction.
  for (size_t i = 2; i < mtk::AwdlPeerCapsCache::kCapacity; ++i) {
    auto other = old;
    other[15] = static_cast<uint8_t>(i);
    assert(cache.note(other.data(), other.size(), 10 + i));
  }
  assert(!cache.note(old.data(), old.size(), 100));
  assert(cache.note(one.data(), one.size(), 101));
  assert(cache.get(phone).ht && !cache.get(modern).vht && cache.get(unknown).vht);
  cache.clear();
  assert(!cache.get(phone).ht && !cache.get(unknown).vht);
  mtk::AwdlPeerCapsUpdate modern_update;
  assert(mtk::parse_awdl_peer_caps(current.data(), current.size(), modern_update));
  mtk::MtkPeerCapsTest::check_phy_update(modern_update.caps, caps);
  mtk::MtkPeerCapsTest::check_channel_hops(current);
  mtk::MtkPeerCapsTest::check_cache_flood(current);
  mtk::MtkPeerCapsTest::check_late_caps(current);
  mtk::MtkPeerCapsTest::check_phy_quiescence(current);
  mtk::MtkPeerCapsTest::check_phy_retry_limit(current);
  mtk::MtkPeerCapsTest::check_full_ba_table(phone);
  mtk::MtkPeerCapsTest::check_reuse(device, modern, phone);
  std::puts("mtk_peer_caps_test: captured legacy/modern peers, malformed TLVs and per-peer rates passed");
}
