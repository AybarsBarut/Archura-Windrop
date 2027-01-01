// SPDX-License-Identifier: GPL-2.0-only
#undef NDEBUG
#include <cassert>
#include <cstddef>
#include <cstdio>
#include <cstdint>
#include <cstring>
#include <string>
#include <vector>

#include "awdl_policy.h"
#include "dma_runs.h"
#include "proxy.h"
#include "radiocommon/radio_json.h"
#include "rx_ba_reorder.h"
#include "rx_reorder.h"
#include "wifi_scan_policy.h"
#include "wifi_sta.h"
#include "ccmp.h"
#include "sta_host_cipher.h"
#include "crypto.h"

extern "C" int neko_wpi_frame(const uint8_t *, uint8_t *, size_t, size_t, int);

struct StationNegotiationTest final : StaDevice {
  StaParams params{};
  bool allow_gcmp = true, allow_tkip = false;
  unsigned installed = 0;
  bool allow_gmac = false, host_bip = false, allow_amsdu = false;
  uint16_t rx_ba_max_win = 64, added_ba_win = 0;
  bool sta_rx_amsdu_capable() const override { return allow_amsdu; }
  uint16_t sta_rx_ba_max_window() const override { return rx_ba_max_win; }
  bool sta_host_bip() const override { return host_bip; }
  std::vector<uint8_t> pair192, group192, integrity192;
  bool sta_bip_gmac256() const override { return allow_gmac; }
  bool sta_set_igtk256(unsigned id, const uint8_t *key, uint64_t rsc) override {
    if (!allow_gmac || id != 4 || rsc != 0x060504030201ULL) return false;
    integrity192.assign(key, key + 32);
    return true;
  }
  bool sta_tkip() const override { return allow_tkip; }
  bool sta_set_rsn_key(bool group, unsigned id, const uint8_t *key, sta_rsn::Pairwise suite) override {
    if (allow_gmac && suite == sta_rsn::Pairwise::Gcmp256 && id == (group ? 1u : 0u)) {
      (group ? group192 : pair192).assign(key, key + 32);
      return true;
    }
    if (!allow_tkip || suite != sta_rsn::Pairwise::Tkip || id != (group ? 1u : 0u)) return false;
    ++installed;
    return true;
  }
  bool sta_join(const StaParams &) override { return false; }
  bool sta_associated(uint16_t, uint8_t) override { return false; }
  void sta_join_update(const StaParams &) override {}
  bool sta_set_key(bool, unsigned, const uint8_t *) override { return false; }
  bool sta_gcmp() const override { return allow_gcmp; }
  bool sta_set_mfp(bool) override { return false; }
  bool sta_set_igtk(unsigned, const uint8_t *, uint64_t) override { return false; }
  bool sta_rate_control() override { return false; }
  bool sta_tlc() const override { return false; }
  std::vector<uint8_t> sent;
  bool device_encrypt = false;
  int sta_transmit(const uint8_t *data, size_t len, const TxRate &, bool encrypt) override {
    sent.assign(data, data + len);
    device_encrypt = encrypt;
    return 0;
  }
  bool sta_add_rx_ba(unsigned, uint16_t, uint16_t w) override {
    added_ba_win = w;
    return rx_ba_max_win > 64;
  }
  bool sta_remove_rx_ba(unsigned) override { return false; }
  void sta_leave() override {}
  const StaParams &sta_params() const override { return params; }

  void check_suite192() {
    using Bytes = std::vector<uint8_t>;
    WifiStation s(*this, [](const std::string &) {});
    s._cfg.bssid[0] = 2;
    s._cfg.bssid[5] = 1;
    s._addr[0] = s._addr[5] = 2;
    s._cfg.eap_config = "offline-fixture";
    s._cfg.require_suite192 = s._cfg.windows_gcmp256 = true;
    s._beacon_seen = true;
    const Bytes ie = {48,26,1,0,0,15,172,9,1,0,0,15,172,9,1,0,0,15,172,12,192,0,0,0,0,15,172,12};
    const auto select = [&](const Bytes &ad) {
      Bytes ap(36);
      ap[34] = 16;
      ap.insert(ap.end(), ad.begin(), ad.end());
      s.parse(ap.data(), ap.size());
      return s.choose_akm().empty();
    };
    assert(!select(ie)); // no backend support
    allow_gmac = true;
    for (size_t i : {7,13,19,20,27}) {
      auto weak = ie;
      weak[i] = i == 20 ? 128 : i == 19 ? 5 : i == 27 ? 6 : 4;
      assert(!select(weak));
    }
    auto truncated = ie;
    truncated.pop_back();
    assert(!select(truncated));
    assert(select(ie) && s.suite192() && s._pmf && s.key_version() == 0 && s._rsn_ie == ie);
    // Independent HMAC-SHA384 + AES-256-KW fixture. No real profile or session keys.
    const Bytes ptk = {
        0x64,0x2f,0x87,0xd7,0x85,0xbc,0xb3,0x3c,0xdf,0xd4,0x21,0x26,0x91,0xd3,0xfc,0x47,
        0x62,0x18,0x13,0x16,0xeb,0x67,0xef,0x33,0xdf,0xaa,0x84,0x40,0xa5,0xe3,0x0f,0x96,
        0x04,0xc5,0xa4,0xc1,0x85,0x0b,0x93,0x8f,0x83,0xf8,0x27,0x89,0xf2,0x5c,0xb2,0x6f,
        0xa7,0x0a,0x14,0xc1,0x3f,0x52,0xcb,0x92,0x70,0x16,0x2f,0x3d,0xd7,0x76,0x1f,0xea,
        0x4b,0xdd,0x0f,0xba,0x1d,0xa7,0x80,0xd0,0x8d,0xdd,0x26,0x8a,0x47,0xbb,0xa2,0xae,
        0x5d,0x85,0x44,0x63,0x9c,0xeb,0x2b,0x42,
    };
    const Bytes m3 = {
        0x02,0x03,0x00,0xe7,0x02,0x13,0xc8,0x00,0x20,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
        0x02,0x00,0x01,0x02,0x03,0x04,0x05,0x06,0x07,0x08,0x09,0x0a,0x0b,0x0c,0x0d,0x0e,
        0x0f,0x10,0x11,0x12,0x13,0x14,0x15,0x16,0x17,0x18,0x19,0x1a,0x1b,0x1c,0x1d,0x1e,
        0x1f,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
        0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
        0x00,0x13,0x24,0xe9,0xd5,0x43,0x23,0x29,0x5f,0x2e,0x62,0x47,0x31,0xc2,0x20,0xd6,
        0x6e,0x7b,0x71,0x3b,0x80,0x5d,0x25,0x5b,0x44,0x00,0x80,0xfa,0x0e,0xfd,0x6c,0xab,
        0x60,0x29,0xeb,0x4f,0x4f,0x62,0x9c,0x89,0xcd,0x9b,0x73,0xfd,0x47,0xdc,0xfa,0x42,
        0x1e,0xc9,0xb0,0xd7,0x18,0x29,0x29,0x62,0xcd,0x0b,0x57,0x50,0x16,0xac,0x16,0x54,
        0xbf,0x12,0xf3,0xcb,0x92,0xae,0x4b,0x0f,0x6c,0x0c,0x10,0xc3,0xe3,0x9b,0xf3,0x34,
        0x60,0x66,0x23,0x42,0x91,0xe6,0xf7,0x7c,0x77,0x6b,0xd6,0x2c,0x6d,0x4a,0x13,0xa8,
        0xd2,0x5d,0xd0,0xc1,0xd2,0xaf,0x92,0x54,0x1c,0xa1,0xbc,0x30,0x59,0x2f,0xf4,0x90,
        0xff,0x6e,0x39,0x73,0x3c,0x79,0x26,0x8d,0x72,0x9b,0x55,0x6a,0xd3,0xc3,0xc6,0x12,
        0x58,0xfc,0xd2,0xee,0x44,0x56,0xdd,0xe3,0xe2,0x6a,0x5e,0x0a,0x72,0x9d,0x5e,0xd4,
        0x15,0x97,0x82,0x37,0x9f,0x06,0xd2,0xb8,0xaa,0x38,0x42,
    };
    s._state = WifiStation::State::Handshake;
    s._eap_ready = true;
    s._now = 1;
    for (unsigned i = 0; i < 48; ++i) s._pmk[i] = uint8_t(i);
    Bytes m1(m3.begin(), m3.begin() + 107);
    m1[3] = 103;
    m1[5] = 0;
    m1[6] = 0x88;
    m1[16] = 0;
    std::memset(&m1[81], 0, 26);
    s.handle_eapol(m1.data(), m1.size(), false);
    assert(s._ptk_ready && sent.size() == 32 + 107 + ie.size());
    assert(sent[32+106] == ie.size() && Bytes(sent.begin()+32+107, sent.end()) == ie);
    assert(s.mic_ok(&sent[32], sent.size() - 32));
    // AP retransmission of 1/4 with the same ANonce (higher replay counter) must
    // reuse our existing SNonce so an in-flight 3/4 answering the first 2/4 passes MIC.
    const Bytes first_snonce(s._snonce, s._snonce + 32);
    auto m1_retry = m1;
    m1_retry[16] = 1;
    s.handle_eapol(m1_retry.data(), m1_retry.size(), false);
    assert(Bytes(s._snonce, s._snonce + 32) == first_snonce);
    assert(sent.size() == 32 + 107 + ie.size() && sent[32 + 16] == 1);
    assert(s.mic_ok(&sent[32], sent.size() - 32));
    // Substitute the fixture SNonce after checking the real random-nonce reply.
    for (unsigned i = 0; i < 32; ++i) s._snonce[i] = uint8_t(i + 32);
    assert(s.derive_ptk(s._anonce, s._ptk));
    assert(ptk.size() == 88 && !std::memcmp(ptk.data(), s._ptk, 88));
    assert(s.mic_ok(m3.data(), m3.size()));
    auto invalid = m3;
    invalid[104] ^= 1; // last byte of the 24-byte MIC
    assert(!s.mic_ok(invalid.data(), invalid.size()));
    assert(!s.mic_ok(m3.data(), 99));
    s.handle_eapol(m3.data(), m3.size(), false);
    assert(sent.size() == 32 + 107 && sent[37] == 3 && sent[38] == 8 && sent[35] == 103);
    const Bytes expected_m4 = {
        0x02,0x03,0x00,0x67,0x02,0x03,0x08,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
        0x02,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
        0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
        0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
        0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
        0x00,0x86,0x97,0xd3,0x66,0x29,0x96,0x44,0x42,0x3f,0x64,0xef,0x2b,0x26,0x30,0xd5,
        0x18,0x57,0xed,0xc9,0xb3,0xbd,0x30,0xe5,0xfd,0x00,0x00,
    };
    assert(s.mic_ok(&sent[32], 107) && pair192.empty());
    assert(Bytes(sent.begin()+32, sent.end()) == expected_m4);
    s.tick(22000);
    assert(s._state == WifiStation::State::Running && s._keys_installed);
    assert(pair192 == Bytes(ptk.begin() + 56, ptk.end()));
    assert(group192.size() == 32 && integrity192.size() == 32);
    for (unsigned i = 0; i < 32; ++i)
      assert(group192[i] == 64 + i && integrity192[i] == 96 + i);
    // The configured test profile is not real XML. Only the final valid
    // unicast Identity request below should reach the Windows session opener.
    Bytes request = {0xaa,0xaa,3,0,0,0,0x88,0x8e,2,0,0,5,1,11,0,5,1};
    uint8_t other[] = {2,0,0,0,0,3};
    s.deliver(s._addr.data(), s._cfg.bssid, request.data(), request.size(), false);
    s.deliver(s._addr.data(), other, request.data(), request.size(), true);
    s.deliver(other, s._cfg.bssid, request.data(), request.size(), true);
    request.back() = 13;
    s.deliver(s._addr.data(), s._cfg.bssid, request.data(), request.size(), true);
    request.back() = 1;
    assert(s._state == WifiStation::State::Running && !s._reauth_until && s._eap_ready);

    // Simulate the provider boundary only. Send a protected Identity reply,
    // leave the data path open and postpone any PTK exchange until success.
    s._reauth_until = s._now + 30000000;
    s._eap_ready = false;
    Bytes response = {2,0,0,6,2,11,0,6,1,'x'};
    s.eap_result(sta_eap::Peer::Action::Reply, response);
    assert(device_encrypt && (sent[1] & 0x40) && Bytes(sent.begin()+32,sent.end()) == response);
    m1[16] = 3;
    s.handle_eapol(m1.data(),m1.size(),true);
    assert(!s._rekey && s._replay[7] == 2 && s._keys_installed);
    s.eap_result(sta_eap::Peer::Action::Accepted, {});
    assert(s._eap_ready && s._reauth_until && !s._rekey);
    s.handle_eapol(m1.data(),m1.size(),true);
    assert(device_encrypt && s._rekey && s._replay[7] == 3 && s._keys_installed);
    assert(!std::memcmp(s._ptk,ptk.data(),88) && s.mic_ok(sent.data()+32,sent.size()-32));
    // Reuse the independent fixture key material solely for the wrapped GTK.
    for (unsigned i = 0; i < 32; ++i) s._snonce[i] = uint8_t(i+32);
    assert(s.derive_ptk(s._anonce, s._tptk));
    auto refresh = m3;
    refresh[16] = 4;
    assert(s.add_mic(refresh));
    s.handle_eapol(refresh.data(),refresh.size(),true);
    assert(device_encrypt && sent[48] == 4 && s._install_at && s._reauth_until);
    s.tick(44000);
    assert(!s._rekey && !s._reauth_until && s._state == WifiStation::State::Running);
    s.deliver(s._addr.data(), s._cfg.bssid, request.data(), request.size(), true);
    assert(s._state == WifiStation::State::Failed && !s._keys_installed);
    for (bool accepted : {false,true}) {
      s._state = WifiStation::State::Running;
      s._keys_installed = true;
      s._pmk[0] = 3;
      s._eap_ready = accepted;
      s._reauth_until = s._now + 100;
      s.tick(s._reauth_until);
      assert(s._state == WifiStation::State::Failed && !s._reauth_until && !s._pmk[0]);
    }
    std::puts("PASS: 802.1X protected reauthentication, PTK handover, timeout and profile rejection");
    allow_gmac = false;
    std::puts("PASS: WPA3-Enterprise 192-bit RSN, EAPOL SHA384, AES256 wrap and BIP-GMAC-256");
  }

  void check_bip() {
    using Bytes = std::vector<uint8_t>;
    const Bytes gmac = {
        0xa0,0x00,0x00,0x00,0xff,0xff,0xff,0xff,0xff,0xff,0x02,0x00,0x00,0x00,0x00,0x01,
        0x02,0x00,0x00,0x00,0x00,0x01,0x00,0x00,0x08,0x00,0x4c,0x18,0x04,0x00,0x02,0x02,
        0x03,0x04,0x05,0x06,0xf9,0x22,0x61,0x38,0xc0,0x59,0x21,0x03,0x53,0xea,0x7d,0xa1,
        0xa8,0x25,0x05,0x88,
    };
    const Bytes cmac = {
        0xa0,0x00,0x00,0x00,0xff,0xff,0xff,0xff,0xff,0xff,0x02,0x00,0x00,0x00,0x00,0x01,
        0x02,0x00,0x00,0x00,0x00,0x01,0x00,0x00,0x08,0x00,0x4c,0x10,0x04,0x00,0x02,0x02,
        0x03,0x04,0x05,0x06,0x20,0x2d,0x0e,0x6f,0x9e,0x40,0x14,0xe1,
    };
    host_bip = true;
    for (bool wide : {true, false}) {
      WifiStation s(*this, [](const std::string &) {});
      s._cfg.bssid[0] = 2;
      s._cfg.bssid[5] = 1;
      s._state = WifiStation::State::Running;
      s._pmf = s._keys_installed = s._igtk_valid = true;
      s._akm = wide ? WifiStation::Akm::Suite192 : WifiStation::Akm::Sae;
      for (unsigned i = 0; i < 32; ++i) s._igtk[i] = uint8_t(96+i);
      s._igtk_ipn = 0x060504030201ULL;
      assert(s.install_igtk());
      Bytes f = wide ? gmac : cmac;
      RxFrame rx{};
      rx.data = f.data();
      rx.len = f.size();
      for (size_t off : {10, 16, 24, 26, 28, 30, 36}) {
        f[off] ^= 1;
        s.on_frame(rx);
        assert(s._state == WifiStation::State::Running && s._bip_ipn == s._igtk_ipn);
        f[off] ^= 1;
      }
      f[1] |= 8;
      assert(s.verify_group_mgmt(f.data(), f.size()));
      assert(s.install_igtk() && !s.verify_group_mgmt(f.data(), f.size()));
      s.on_frame(rx);
      assert(s._state == WifiStation::State::Running);
      s.reset_join_state();
      assert(!s.verify_group_mgmt(f.data(), f.size()));
      s._keys_installed = s._igtk_valid = s._pmf = true;
      for (unsigned i = 0; i < 32; ++i) {
        assert(!s._igtk[i] && !s._igtk_in_fw[i]);
        s._igtk[i] = uint8_t(96+i);
      }
      assert(s.install_igtk());
      s.on_frame(rx);
      assert(s._state == WifiStation::State::Failed);
    }
    host_bip = false;
    std::puts("PASS: BIP CMAC/GMAC authenticated group disconnect, tamper and replay checks");
  }

  void check_wpa() {
    using Profile = sta_wpa::Profile;
    WifiStation s(*this, [](const std::string &) {});
    s._beacon_seen = true;
    s._cfg.passphrase = "fixture-pass";
    s._cfg.legacy = Profile::WpaTkip;
    std::vector<uint8_t> ap(36);
    ap[34] = 0x10;
    auto ie = sta_wpa::association(2, 2);
    ap.insert(ap.end(), ie.begin(), ie.end());
    s.parse(ap.data(), ap.size());
    assert(!s.choose_akm().empty()); // firmware without TKIP
    allow_tkip = true;
    s._cfg.legacy = Profile::WpaCcmp;
    assert(!s.choose_akm().empty()); // cannot silently switch from AES
    s._cfg.legacy = Profile::WpaTkip;
    assert(s.choose_akm().empty() && s.wpa1() && s.tkip() && s.key_version() == 1 && s._rsn_ie == ie);
    auto different = ie;
    different.back() = 1;
    assert(!sta_wpa::authenticated_ie(different.data(), different.size(), true, s._join_ap_ie));

    // Offline WPA pairwise + group exchange. No TAP or radio is opened.
    s._state = WifiStation::State::Handshake;
    s._now = 1;
    std::vector<uint8_t> msg(99);
    msg[0] = 1;
    msg[1] = 3;
    msg[3] = 95;
    msg[4] = 254;
    msg[6] = 0x89;
    msg[8] = 32;
    msg[16] = 1;
    msg[17] = 17;
    s.handle_eapol(msg.data(), msg.size(), false);
    assert(s._ptk_ready && sent.size() == 32 + 99 + ie.size() && sent[36] == 254);
    assert(sent[40] == 32 && !std::memcmp(&sent[131], ie.data(), ie.size()));
    assert(s.mic_ok(&sent[32], sent.size() - 32));
    msg[3] += static_cast<uint8_t>(ie.size());
    msg[5] = 1;
    msg[6] = 0xc9;
    msg[16] = 2;
    msg[98] = static_cast<uint8_t>(ie.size());
    msg.insert(msg.end(), ie.begin(), ie.end());
    assert(s.add_mic(msg));
    s.handle_eapol(msg.data(), msg.size(), false);
    assert(sent.size() == 32 + 99 && sent[37] == 1 && sent[38] == 9);
    s.tick(22000);
    assert(installed == 1 && s._keys_installed && s._state == WifiStation::State::Handshake);
    msg.assign(99, 0);
    msg[0] = 1;
    msg[1] = 3;
    msg[3] = 127;
    msg[4] = 254;
    msg[5] = 3;
    msg[6] = 0x91;
    msg[8] = 32;
    msg[16] = 3;
    msg[49] = 42;
    msg[98] = 32;
    const uint8_t fixture[32] = {1, 2, 3, 4};
    std::vector<uint8_t> wrapped;
    assert(crypto::wpa1_key_data(s._ptk + 16, &msg[49], fixture, 32, wrapped));
    msg.insert(msg.end(), wrapped.begin(), wrapped.end());
    assert(s.add_mic(msg));
    s.handle_eapol(msg.data(), msg.size(), true);
    assert(s._state == WifiStation::State::Running && installed == 2 && !std::memcmp(s._gtk, fixture, 32));
    assert(device_encrypt && sent[37] == 3 && sent[38] == 0x11);
    s.handle_eapol(msg.data(), msg.size(), true);
    assert(installed == 2);
    s._cfg.legacy = Profile::RsnCcmpAllowTkipGroup;
    ap.resize(36);
    ap.insert(ap.end(), {48, 20, 1, 0, 0, 15, 172, 2, 1, 0, 0, 15, 172, 4, 1, 0, 0, 15, 172, 2, 0, 0});
    s.parse(ap.data(), ap.size());
    assert(s.choose_akm().empty() && !s.tkip() && s._rsn_ie[7] == 2 && s._rsn_ie[13] == 4);
    allow_tkip = false;
    std::puts("PASS: WPA/TKIP pairwise and group handshake; mixed CCMP/TKIP selection");
  }

  void check_wapi() {
    using Bytes = sta_wapi::Bytes;
    WifiStation s(*this, [](const std::string &) {});
    s._cfg.bssid[0] = 2;
    s._cfg.bssid[5] = 1;
    s._addr[0] = s._addr[5] = 2;
    s._cfg.passphrase = "fixture-password";
    s._beacon_seen = true;
    Bytes beacon(36);
    beacon[34] = 16;
    const auto ie = sta_wapi::association();
    beacon.insert(beacon.end(), ie.begin(), ie.end() - 2);
    beacon[37] -= 2;
    s.parse(beacon.data(), beacon.size());
    assert(!s.choose_akm().empty()); // not a WPA password
    s._cfg.require_wapi = true;
    beacon[45] = 1;
    s.parse(beacon.data(), beacon.size());
    assert(!s.choose_akm().empty()); // not a certificate profile
    beacon[45] = 2;
    s.parse(beacon.data(), beacon.size());
    assert(s.choose_akm().empty() && s.wapi() && s._rsn_ie == ie);
    // Synthetic AP transcript generated independently using HMAC and OpenSSL SM4.
    const Bytes request = {
        0x00,0xe0,0x26,0x07,0xec,0x0b,0x70,0x36,0xc5,0xa3,0xa3,0x96,0x5f,0x96,0x56,0xfc,
        0xdf,0x00,0x02,0x00,0x00,0x00,0x00,0x01,0x02,0x00,0x00,0x00,0x00,0x02,0x00,0x01,
        0x02,0x03,0x04,0x05,0x06,0x07,0x08,0x09,0x0a,0x0b,0x0c,0x0d,0x0e,0x0f,0x10,0x11,
        0x12,0x13,0x14,0x15,0x16,0x17,0x18,0x19,0x1a,0x1b,0x1c,0x1d,0x1e,0x1f,
    };
    const Bytes response = {
        0x00,0xe0,0x26,0x07,0xec,0x0b,0x70,0x36,0xc5,0xa3,0xa3,0x96,0x5f,0x96,0x56,0xfc,
        0xdf,0x00,0x02,0x00,0x00,0x00,0x00,0x01,0x02,0x00,0x00,0x00,0x00,0x02,0x20,0x21,
        0x22,0x23,0x24,0x25,0x26,0x27,0x28,0x29,0x2a,0x2b,0x2c,0x2d,0x2e,0x2f,0x30,0x31,
        0x32,0x33,0x34,0x35,0x36,0x37,0x38,0x39,0x3a,0x3b,0x3c,0x3d,0x3e,0x3f,0x00,0x01,
        0x02,0x03,0x04,0x05,0x06,0x07,0x08,0x09,0x0a,0x0b,0x0c,0x0d,0x0e,0x0f,0x10,0x11,
        0x12,0x13,0x14,0x15,0x16,0x17,0x18,0x19,0x1a,0x1b,0x1c,0x1d,0x1e,0x1f,0x44,0x16,
        0x01,0x00,0x01,0x00,0x00,0x14,0x72,0x02,0x01,0x00,0x00,0x14,0x72,0x01,0x00,0x14,
        0x72,0x01,0x00,0x00,0x00,0x00,0x59,0xa3,0x27,0xdd,0xb2,0x3b,0x73,0x70,0x5a,0x23,
        0x5e,0xb3,0x8b,0x94,0x6f,0x37,0x8b,0xd3,0x1f,0xb7,
    };
    const Bytes confirm = {
        0x00,0xe0,0x26,0x07,0xec,0x0b,0x70,0x36,0xc5,0xa3,0xa3,0x96,0x5f,0x96,0x56,0xfc,
        0xdf,0x00,0x02,0x00,0x00,0x00,0x00,0x01,0x02,0x00,0x00,0x00,0x00,0x02,0x20,0x21,
        0x22,0x23,0x24,0x25,0x26,0x27,0x28,0x29,0x2a,0x2b,0x2c,0x2d,0x2e,0x2f,0x30,0x31,
        0x32,0x33,0x34,0x35,0x36,0x37,0x38,0x39,0x3a,0x3b,0x3c,0x3d,0x3e,0x3f,0x44,0x14,
        0x01,0x00,0x01,0x00,0x00,0x14,0x72,0x02,0x01,0x00,0x00,0x14,0x72,0x01,0x00,0x14,
        0x72,0x01,0x00,0x00,0xac,0x10,0x54,0xe3,0x84,0xba,0x58,0x32,0x31,0xdc,0x00,0x6d,
        0xa9,0xa7,0x31,0x0d,0x33,0x19,0x31,0x08,
    };
    const Bytes group = {
        0x00,0x00,0x00,0x02,0x00,0x00,0x00,0x00,0x01,0x02,0x00,0x00,0x00,0x00,0x02,0x36,
        0x5c,0x36,0x5c,0x36,0x5c,0x36,0x5c,0x36,0x5c,0x36,0x5c,0x36,0x5c,0x36,0x5c,0x00,
        0x01,0x02,0x03,0x04,0x05,0x06,0x07,0x08,0x09,0x0a,0x0b,0x0c,0x0d,0x0e,0x0f,0x10,
        0x48,0x18,0x9c,0x7c,0xf6,0x2c,0xb0,0x97,0x09,0x28,0xec,0xee,0x9a,0x79,0x7c,0x4e,
        0xce,0x4e,0xbb,0x9d,0xa1,0x97,0xb6,0xd0,0xc6,0x99,0x36,0x67,0x19,0x9d,0xff,0x81,
        0x9e,0xa7,0xa2,0xcd,
    };
    const Bytes ack = {
        0x00,0x00,0x00,0x02,0x00,0x00,0x00,0x00,0x01,0x02,0x00,0x00,0x00,0x00,0x02,0x00,
        0x01,0x02,0x03,0x04,0x05,0x06,0x07,0x08,0x09,0x0a,0x0b,0x0c,0x0d,0x0e,0x0f,0xb9,
        0x71,0x47,0x79,0x20,0xdb,0x4f,0xd9,0x10,0x4e,0x98,0x82,0xa8,0x2e,0x3b,0x66,0x68,
        0x1a,0x89,0x3e,
    };
    auto message = [](uint8_t type, const Bytes &body) {
      Bytes b = {0,1,1,type,0,0,0,uint8_t(body.size()+12),0,1,0,0};
      b.insert(b.end(), body.begin(), body.end());
      return b;
    };
    auto &wai = s._wapi;
    uint8_t nonce[32];
    for (unsigned i = 0; i < 32; ++i) nonce[i] = uint8_t(i + 32);
    Bytes out;
    auto accept = [&](const Bytes &b) { return wai.receive(b.data(), b.size(), out); };
    auto req = message(8, request);
    req[13] ^= 1;
    assert(!accept(req));
    req[13] ^= 1;
    assert(wai.request(request.data(), nonce, out) && out == message(9, response));
    assert(accept(req) && Bytes(out.begin() + 12, out.end()) == response);
    auto c = message(10, confirm);
    auto g = message(11, group);
    assert(!accept(g));
    c.back() ^= 1;
    assert(!accept(c));
    c.back() ^= 1;
    assert(accept(c) && !wai.ready() && !accept(c));
    g.back() ^= 1;
    assert(!accept(g) && !wai.ready());
    g.back() ^= 1;
    s._state = WifiStation::State::Handshake;
    Bytes llc = {0xaa,0xaa,3,0,0,0,0x88,0xb4};
    llc.insert(llc.end(), g.begin(), g.end());
    s.deliver(s._addr.data(), s._cfg.bssid, llc.data(), llc.size(), false);
    assert(wai.ready() && s._state == WifiStation::State::Running && s._keys_installed);
    assert(sent.size() == 44 + ack.size() && !device_encrypt && !(sent[1] & 0x40));
    assert(Bytes(sent.begin() + 44, sent.end()) == ack);
    assert(!s.send_data(s._cfg.bssid, 0x0800, nonce, 32, false));
    assert(s.send_data(s._cfg.bssid, 0x0800, nonce, 32, true));
    assert(!device_encrypt && sent.size() == 98 && sent[26] == 0x38 && (sent[1] & 0x40));
    assert(!accept(req) && !accept(c) && accept(g));
    assert(s.send_data(s._cfg.bssid, 0x0800, nonce, 32, true) && sent[26] == 0x3a);
    for (bool multicast : {false, true}) {
      Bytes frame(24 + 34 + 8);
      frame[0] = 8;
      frame[1] = 0x42;
      std::memcpy(frame.data() + 4, s._addr.data(), 6);
      if (multicast) frame[4] |= 1;
      std::memcpy(frame.data() + 10, s._cfg.bssid, 6);
      std::memcpy(frame.data() + 26, group.data() + 15, 16);
      frame[26] += multicast ? 1 : 3;
      std::memcpy(frame.data() + 42, nonce, 8);
      assert(neko_wpi_frame(multicast ? wai.keys_.multicast : wai.keys_.active,
                            frame.data(), frame.size(), 24, 0));
      Bytes clear;
      auto open = [&]() { return wai.open(frame.data(), frame.size(), 24, clear); };
      frame.back() ^= 1;
      assert(!open());
      frame.back() ^= 1;
      assert(open() && clear == Bytes(nonce, nonce + 8));
      assert(accept(g) && !open()); // duplicate notification cannot reopen replay window
    }
    s.reset_join_state();
    assert(!wai.ready() && !accept(g) && !accept(req));
    std::puts("PASS: WAPI-PSK WAI transcript, WPI unicast/group, integrity and replay");
  }

  void check_static_wep() {
    WifiStation s(*this, [](const std::string &) {});
    s._beacon_seen = true;
    std::vector<uint8_t> frame(36);
    frame[34] = 0x10;
    auto &profile = s._cfg.wep.emplace();
    profile.length = 5;
    profile.index = 2;
    for (unsigned i = 0; i < 13; ++i) profile.key[i] = static_cast<uint8_t>(i + 1);
    s.parse(frame.data(), frame.size());
    assert(s.choose_akm().empty() && s.wep() && s._rsn_ie.empty());
    frame[34] = 0;
    s.parse(frame.data(), frame.size());
    assert(!s.choose_akm().empty());
    frame[34] = 0x10;
    for (std::vector<uint8_t> ie : std::vector<std::vector<uint8_t>>{
             {48, 0}, {68, 1, 1}, {221, 4, 0, 80, 242, 1}, {48, 24, 1}}) {
      frame.resize(36);
      frame.insert(frame.end(), ie.begin(), ie.end());
      s.parse(frame.data(), frame.size());
      assert(!s.choose_akm().empty());
    }
    frame.resize(36);
    s.parse(frame.data(), frame.size());
    assert(s.choose_akm().empty());
    for (unsigned size : {5u, 13u}) {
      profile.length = size;
      assert(s._wep.begin(profile));
      sta_wep::Session receiver;
      assert(receiver.begin(profile));
      std::vector<uint8_t> opened;
      const uint8_t da[6] = {2, 1, 2, 3, 4, 5};
      const uint8_t payload[] = {1, 2, 3, 4};
      assert(!s.send_data(da, 0x0800, payload, sizeof(payload), false));
      assert(s.send_data(da, 0x0800, payload, sizeof(payload), true));
      assert(!device_encrypt && (sent[1] & 0x40) && sent[27] == 0x80 && sent.size() == 44);
      assert(receiver.open(&sent[24], sent.size() - 24, opened));
      assert(opened.size() == 12 && !std::memcmp(opened.data() + 8, payload, 4));
      auto first = sent;
      assert(s.send_data(da, 0x0800, payload, sizeof(payload), true));
      assert(std::memcmp(&first[24], &sent[24], 3) != 0);
      sent.back() ^= 1;
      assert(!receiver.open(&sent[24], sent.size() - 24, opened) && opened.empty());
      first[27] = 0;
      assert(!receiver.open(&first[24], first.size() - 24, opened));
    }
    profile.shared = true;
    s._state = WifiStation::State::Authenticating;
    s.send_auth();
    assert(sent.size() == 30 && sent[24] == 1 && sent[26] == 1);
    auto response = sent;
    response.resize(160);
    response[26] = 2;
    response[30] = 16;
    response[31] = 128;
    RxFrame rx{};
    rx.data = response.data();
    rx.len = response.size();
    s.handle_mgmt(rx);
    std::vector<uint8_t> opened;
    assert(sent.size() == 168 && (sent[1] & 0x40) && s._wep.open(&sent[24], 144, opened));
    assert(opened[0] == 1 && opened[2] == 3 && opened[6] == 16 && opened[7] == 128);
    response[24] = 0;
    s.handle_mgmt(rx);
    assert(s._state == WifiStation::State::Authenticating);
    response[24] = 1;
    response[26] = 4;
    rx.len = 30;
    s.handle_mgmt(rx);
    assert(s._state == WifiStation::State::Associating);
    std::puts("PASS: static WEP 40/104, open/shared authentication and profile isolation");
  }

  void check_server_auth_deadlines() {
    using Akm = WifiStation::Akm;
    using State = WifiStation::State;
    for (auto method : {Akm::Eap, Akm::EapSha256, Akm::Suite192, Akm::Psk, Akm::Wapi}) {
      WifiStation s(*this, [](const std::string &) {});
      s._state = State::Handshake;
      s._state_since = 1;
      s._akm = method;
      s.tick(31000001);
      if (s.enterprise()) {
        assert(s._state == State::Handshake);
        s.tick(60000002);
      }
      assert(s._state == State::Failed);
    }
    std::puts("PASS: initial enterprise authentication and local key timeouts are independent");
  }

  void run() {
    check_server_auth_deadlines();
    check_suite192();
    check_bip();
    check_wapi();
    check_static_wep();
    check_wpa();
    using Akm = WifiStation::Akm;
    WifiStation s(*this, [](const std::string &) {});
    s._beacon_seen = true;
    s._cfg.passphrase = "test-password";
    auto beacon = [&](uint8_t group, uint8_t pair, uint8_t first, uint8_t second, uint8_t caps) {
      std::vector<uint8_t> frame(36);
      frame.insert(frame.end(), {48, 24, 1, 0, 0, 15, 172, group, 1, 0, 0, 15, 172, pair,
                                 2, 0, 0, 15, 172, first, 0, 15, 172, second, caps, 0, 244, 1, 32});
      s.parse(frame.data(), frame.size());
    };
    beacon(4, 4, 2, 8, 128);
    assert(s.choose_akm().empty() && s._akm == Akm::Sae && s._sae_h2e && s._pmf);
    assert(s.matches_rsnxe({244, 1, 32, 221, 0}));
    assert(!s.matches_rsnxe({}) && !s.matches_rsnxe({244, 1, 0}));
    assert(!s.matches_rsnxe({244, 1, 32, 244, 1, 32}));
    s._cfg.passphrase.clear();
    s._cfg.psk_hex.assign(64, '0');
    assert(s.choose_akm().empty() && s._akm == Akm::Psk && !s._sae_h2e);
    s._cfg.require_sae = true;
    assert(!s.choose_akm().empty());
    s._cfg = {};
    s._cfg.open = s._cfg.require_owe = true;
    assert(!s.choose_akm().empty());
    beacon(4, 8, 18, 18, 128);
    assert(s.choose_akm().empty() && s._akm == Akm::Owe && s.key_version() == 0);
    assert(s._rsn_ie[7] == 4 && s._rsn_ie[13] == 8);
    allow_gcmp = false;
    assert(!s.choose_akm().empty());
    allow_gcmp = true;
    s._cfg = {};
    s._cfg.passphrase = "test-password";
    beacon(9, 9, 6, 2, 128);
    assert(s.choose_akm().empty() && s._akm == Akm::PskSha256 && s.key_version() == 3);
    assert(s._rsn_ie[7] == 9 && s._rsn_ie[13] == 9);
    std::vector<uint8_t> gtk{221, 22, 0, 15, 172, 1, 1, 0};
    gtk.resize(24);
    assert(!s.take_gtk(gtk));
    gtk[1] = 38;
    gtk.resize(40);
    assert(s.take_gtk(gtk) && s._gtk_len == 32);
    s._cfg = {};
    s._cfg.eap_config = "fixture";
    assert(!s.choose_akm().empty());
    beacon(4, 4, 1, 1, 0);
    assert(s.choose_akm().empty() && s._akm == Akm::Eap && s.key_version() == 2);
    s._cfg.require_eap_sha256 = true;
    assert(!s.choose_akm().empty());
    beacon(4, 4, 1, 5, 192);
    assert(s.choose_akm().empty() && s._akm == Akm::EapSha256 && s.key_version() == 3);
    check_he_rx_ba();
  }

  void check_he_rx_ba() {
    const uint8_t own[6] = {0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
    const uint8_t ap[6] = {0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee};
    auto make_req = [&](uint16_t win, uint8_t tok) {
      std::vector<uint8_t> f(33, 0);
      f[0] = 0xd0;
      std::memcpy(f.data() + 4, own, 6);
      std::memcpy(f.data() + 10, ap, 6);
      std::memcpy(f.data() + 16, ap, 6);
      f[24] = 3;
      f[25] = 0;
      f[26] = tok;
      const uint16_t params = static_cast<uint16_t>(1u | (1u << 1) | ((win & 0x3ffu) << 6));
      f[27] = static_cast<uint8_t>(params & 0xffu);
      f[28] = static_cast<uint8_t>(params >> 8);
      f[31] = 0x40;
      return f;
    };
    allow_amsdu = true;
    rx_ba_max_win = 256;
    added_ba_win = 0;
    WifiStation s(*this, [](const std::string &) {});
    std::memcpy(s._addr.data(), own, 6);
    std::memcpy(s._cfg.bssid, ap, 6);
    s._cfg.block_ack = true;
    s._state = WifiStation::State::Running;
    auto req256 = make_req(256, 7);
    RxFrame rx{};
    rx.data = req256.data();
    rx.len = req256.size();

    s._he_active = true;
    s.handle_mgmt(rx);
    assert(added_ba_win == 256);
    std::vector<uint8_t> ans;
    assert(s.take_addba(ans) && ans.size() == awdl::kAddbaResponseLength);
    const uint16_t he_params = static_cast<uint16_t>(ans[29] | (ans[30] << 8));
    assert((he_params >> 6) == 256 && (he_params & 1u) == 1u);

    /* Non-HE association clamps back to 64 even when device supports 256. */
    added_ba_win = 0;
    s._he_active = false;
    auto req256_b = make_req(256, 8);
    rx.data = req256_b.data();
    s.handle_mgmt(rx);
    assert(added_ba_win == 64);
    assert(s.take_addba(ans) && ans.size() == awdl::kAddbaResponseLength);
    const uint16_t ht_params = static_cast<uint16_t>(ans[29] | (ans[30] << 8));
    assert((ht_params >> 6) == 64);
    allow_amsdu = false;
    rx_ba_max_win = 64;
    std::puts("PASS: HE 256-frame RX Block Ack & A-MSDU negotiation gating");
  }
};

namespace {

void test_tls_provider() {
  // Offline XML conversion only: no WLAN profile, user, certificate, service or NIC changes.
  const char *xml = R"xml(<EapHostConfig xmlns="http://www.microsoft.com/provisioning/EapHostConfig"
    xmlns:m="http://www.microsoft.com/provisioning/EapCommon"
    xmlns:b="http://www.microsoft.com/provisioning/BaseEapConnectionPropertiesV1"
    xmlns:t="http://www.microsoft.com/provisioning/EapTlsConnectionPropertiesV1">
    <EapMethod><m:Type>13</m:Type><m:AuthorId>0</m:AuthorId></EapMethod>
    <Config><b:Eap><b:Type>13</b:Type><t:EapType>
      <t:CredentialsSource><t:CertificateStore /></t:CredentialsSource>
      <t:ServerValidation>
        <t:DisableUserPromptForServerValidation>true</t:DisableUserPromptForServerValidation>
        <t:ServerNames>radius.example</t:ServerNames>
        <t:TrustedRootCA>0011223344556677889900112233445566778899</t:TrustedRootCA>
      </t:ServerValidation>
      <t:DifferentUsername>false</t:DifferentUsername>
    </t:EapType></b:Eap></Config>
  </EapHostConfig>)xml";
  assert(sta_eap::profile_method(xml) == 13);
  assert(sta_eap::profile_method(xml, true) == 13);
  assert(sta_eap::profile_method(xml, true, true) == 13);
  assert(sta_eap::profile_method(xml, false, true) == 13);
  std::puts("Windows EAPHost converted the TLS fixture");

  const std::string host = R"xml(<EapHostConfig xmlns="http://www.microsoft.com/provisioning/EapHostConfig"
    xmlns:m="http://www.microsoft.com/provisioning/EapCommon"
    xmlns:b="http://www.microsoft.com/provisioning/BaseEapConnectionPropertiesV1"
    xmlns:p="http://www.microsoft.com/provisioning/MsPeapConnectionPropertiesV1"
    xmlns:v="http://www.microsoft.com/provisioning/MsChapV2ConnectionPropertiesV1">)xml";
  const std::string inner = R"xml(<b:Eap><b:Type>26</b:Type><v:EapType>
    <v:UseWinLogonCredentials>true</v:UseWinLogonCredentials>
    </v:EapType></b:Eap>)xml";
  auto peap = host + R"xml(
    <EapMethod><m:Type>25</m:Type><m:AuthorId>0</m:AuthorId></EapMethod>
    <Config><b:Eap><b:Type>25</b:Type><p:EapType>
      <p:ServerValidation>
        <p:DisableUserPromptForServerValidation>true</p:DisableUserPromptForServerValidation>
        <p:ServerNames>radius.example</p:ServerNames>
        <p:TrustedRootCA>0011223344556677889900112233445566778899</p:TrustedRootCA>
      </p:ServerValidation>
      <p:FastReconnect>true</p:FastReconnect>
      <p:InnerEapOptional>false</p:InnerEapOptional>)xml" + inner + R"xml(
      <p:EnableQuarantineChecks>false</p:EnableQuarantineChecks>
      <p:RequireCryptoBinding>true</p:RequireCryptoBinding>
      <p:PeapExtensions/>
    </p:EapType></b:Eap></Config>
  </EapHostConfig>)xml";
  assert(sta_eap::profile_method(peap) == 25);
  assert(sta_eap::profile_method(peap, true) == 25);
  assert(!sta_eap::profile_method(peap, true, true));
  std::puts("Windows EAPHost converted the PEAP-MSCHAPv2 fixture");

  auto ttls = host + R"xml(
    <EapMethod><m:Type>21</m:Type><m:AuthorId>311</m:AuthorId></EapMethod>
    <Config><EapTtls xmlns="http://www.microsoft.com/provisioning/EapTtlsConnectionPropertiesV1">
      <ServerValidation>
        <ServerNames>radius.example</ServerNames>
        <TrustedRootCAHash>00 11 22 33 44 55 66 77 88 99 00 11 22 33 44 55 66 77 88 99</TrustedRootCAHash>
        <DisablePrompt>true</DisablePrompt>
      </ServerValidation>
      <Phase2Authentication>)xml" + host + R"xml(
        <EapMethod><m:Type>26</m:Type><m:AuthorId>0</m:AuthorId></EapMethod>
        <Config>)xml" + inner + R"xml(</Config></EapHostConfig>
      </Phase2Authentication>
      <Phase1Identity><IdentityPrivacy>true</IdentityPrivacy><AnonymousIdentity>anonymous</AnonymousIdentity></Phase1Identity>
    </EapTtls></Config>
  </EapHostConfig>)xml";
  assert(sta_eap::profile_method(ttls) == 21);
  assert(sta_eap::profile_method(ttls, true) == 21);
  assert(!sta_eap::profile_method(ttls, true, true));
  std::puts("PASS: EAPHost machine/user TLS, PEAP, TTLS; 192-bit TLS-only policy");
  std::puts("Windows EAPHost converted the TTLS fixture");
}

void test_enterprise_peer() {
  uint64_t binding = 0;
  std::string config;
  for (auto bad : {"1:aa", "0000000000000000:11", "0000000000000007:g1", "0000000000000007:1",
                   "0000000000000007:", "000000000000000X:11"})
    assert(!sta_eap::parse_user_profile(bad, binding, config));
  assert(!binding && config.empty());
  assert(sta_eap::parse_user_profile("0000000000000007:abcd", binding, config));
  assert(binding == 7 && config == "abcd");
  uint8_t identity[] = {2, 0, 0, 5, 1, 3, 0, 5, 1};
  assert(sta_eap::valid_request(identity, sizeof(identity)));
  assert(!sta_eap::valid_request(identity, sizeof(identity) - 1));
  identity[7] = 4;
  assert(!sta_eap::valid_request(identity, sizeof(identity)));
  uint8_t success[] = {2, 0, 0, 4, 3, 3, 0, 4};
  assert(sta_eap::valid_request(success, sizeof(success)));
  uint8_t attr[56] = {0, 0, 1, 55, 16, 52, 0, 0, 32};
  uint8_t pmk[32] = {};
  attr[9] = 1;
  attr[40] = 2;
  assert(sta_eap::client_key(attr, sizeof(attr), pmk) && pmk[0] == 1 && pmk[31] == 2);
  assert(!sta_eap::client_key(attr, sizeof(attr) - 1, pmk));
  attr[4] = 17;
  assert(!sta_eap::client_key(attr, sizeof(attr), pmk));
  uint8_t rx[56] = {0,0,1,55,17,52,0,0,32}, full[48]{};
  rx[9] = 3;
  rx[24] = 4;
  attr[4] = 16;
  assert(!sta_eap::session_key(attr, 56, nullptr, 0, full, 48));
  assert(!sta_eap::session_key(attr, 56, attr, 56, full, 48));
  assert(sta_eap::session_key(attr, 56, rx, 56, full, 48));
  assert(full[0] == 1 && full[31] == 2 && full[32] == 3 && full[47] == 4);
  // TLS 1.3 ServerHello split both at the record header and inside key_share.
  using Bytes = std::vector<uint8_t>;
  Bytes flight = {22,3,3,0,155, 2,0,0,151, 3,3};
  flight.resize(9 + 34);
  flight.insert(flight.end(), {0,0x13,2,0,0,111, 0,43,0,2,3,4, 0,51,0,101,0,24,0,97,4});
  flight.resize(160, 1);
  auto fragment = [](const Bytes &f, unsigned start, unsigned end, uint8_t id) {
    Bytes b = {2,0,0,uint8_t(6+end-start),1,id,0,uint8_t(6+end-start),13,uint8_t(end < f.size() ? 64 : 0)};
    b.insert(b.end(), f.begin()+start, f.begin()+end);
    return b;
  };
  // In the wire fixture bytes 59..60 are Supported Group 0x0018.
  // Reject both adjacent named groups even with a 97-byte point.
  for (unsigned variant : {0,1,2,3}) {
    auto f = flight;
    if (variant == 1) f[45] = 1; // TLS_AES_128_GCM_SHA256
    if (variant == 2) f[60] = 23;
    if (variant == 3) f[60] = 25;
    sta_eap::SuitePolicy policy;
    const auto a = fragment(f,0,4,1), b = fragment(f,4,77,2), c = fragment(f,77,160,3);
    assert(policy.observe(a.data(), a.size()) && policy.observe(b.data(), b.size()));
    assert(policy.observe(b.data(), b.size()) && !policy.ready());
    assert(policy.observe(c.data(), c.size()) == !variant && policy.ready() == !variant);
  }
  sta_eap::Peer peer;
  assert(!peer.begin("<!DOCTYPE blocked>"));
  std::vector<uint8_t> reply;
  assert(peer.process(success, sizeof(success), reply, pmk, sizeof(pmk)) == sta_eap::Peer::Action::Ignore);
}

void test_host_ciphers() {
  ccmp::Replay replay;
  replay.install(true, 2, 80);
  auto video = replay.stamp(true, 2, true, 5);
  auto voice = replay.stamp(true, 2, true, 6);
  auto data = replay.stamp(false, 0, true, 0);
  auto mgmt = replay.stamp(false, 0, false, 0);
  assert(!replay.accept(voice, 80) && replay.accept(video, 120));
  assert(replay.accept(voice, 81) && !replay.accept(video, 120));
  assert(replay.accept(data, 10) && replay.accept(mgmt, 1));
  replay.install(false, 0, 0);
  assert(!replay.accept(data, 11) && !replay.current(mgmt));
  assert(replay.accept(replay.stamp(false, 0, true, 0), 1));
  assert(replay.current(voice));
  replay.install(true, 2, 42);
  assert(!replay.accept(video, 121) && !replay.current(voice));
  std::puts("PASS: MediaTek group RSC per TID and stale reordered frame rejection");
  using Bytes = std::vector<uint8_t>;
  using sta_rsn::Pairwise;
  const Bytes from_ap = {0x88,2,0,0, 2,0,0,0,0,1, 2,0,0,0,0,2, 2,0,0,0,0,3, 0,0,5,0, 9,8,7,6};
  uint8_t tk[32] = {};
  for (unsigned i = 0; i < 32; ++i) tk[i] = uint8_t(i+1);
  for (auto suite : {Pairwise::Gcmp128, Pairwise::Gcmp256, Pairwise::Ccmp128}) {
    ccmp::Key ap;
    StaHostCipher pair, group;
    assert(ap.set(tk,suite) && pair.install(tk,suite,0,0) && group.install(tk,suite,2,100));
    assert(pair.gcmp() == (suite != Pairwise::Ccmp128));
    Bytes wire, out;
    auto data = from_ap;
    data[4] |= 1;
    assert(ap.seal(data.data(),data.size(),100,2,wire));
    assert(!group.receive(wire.data(),wire.size(),out)); // RSC from EAPOL
    assert(ap.seal(data.data(),data.size(),101,2,wire));
    assert(!pair.receive(wire.data(),wire.size(),out));
    wire.back() ^= 1;
    assert(!group.receive(wire.data(),wire.size(),out));
    wire.back() ^= 1;
    assert(group.receive(wire.data(),wire.size(),out) && out.back() == 6);
    assert(!group.receive(wire.data(),wire.size(),out));
    data[24] = 3;
    assert(ap.seal(data.data(),data.size(),102,2,wire));
    assert(group.receive(wire.data(),wire.size(),out));
    uint64_t pn = 0;
    data = from_ap;
    data[1] = 1;
    assert(pair.protect(data.data(),data.size(),pn,wire) && pn == 1);
    assert(ap.open(wire.data(),wire.size(),out) && out.back() == 6);
    data[0] = 0xd0;
    data[1] = 0;
    assert(pair.protect(data.data(),data.size(),pn,wire) && pn == 2);
    assert(ap.open(wire.data(),wire.size(),out));
    assert(ap.seal(data.data(),data.size(),103,0,wire));
    assert(pair.receive(wire.data(),wire.size(),out));
    assert(!pair.receive(wire.data(),wire.size(),out));
    pn = (1ULL << 48)-1;
    assert(!pair.protect(data.data(),data.size(),pn,wire));
    pair.clear();
    assert(!pair.gcmp() && !pair.receive(wire.data(),wire.size(),out));
  }
  std::puts("PASS: host GCMP-128/256 and CCMP management, group RSC, replay and PN exhaustion");
}

void test_station_ciphers() {
  using sta_rsn::Pairwise;
  const uint8_t suites[] = {0, 15, 172, 8, 0, 15, 172, 9, 0, 15, 172, 4};
  assert(sta_rsn::pairwise(suites, 1) == Pairwise::Gcmp128);
  assert(sta_rsn::pairwise(suites, 2) == Pairwise::Gcmp256);
  assert(sta_rsn::pairwise(suites, 3) == Pairwise::Ccmp128);
  assert(sta_rsn::pairwise(suites, 3, true) == Pairwise::Gcmp256);
  uint8_t tk[32] = {};
  for (unsigned i = 0; i < 32; ++i) tk[i] = static_cast<uint8_t>(i);
  ccmp::Key key;
  assert(!key.set(tk, Pairwise::Other));
  const uint8_t frame[] = {
      0x88, 1, 0, 0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13,
      14, 15, 16, 17, 18, 19, 0, 0, 5, 0, 1, 2, 3, 4};
  std::vector<uint8_t> wire, clear;
  for (auto suite : {Pairwise::Ccmp128, Pairwise::Gcmp128, Pairwise::Gcmp256}) {
    assert(key.set(tk, suite));
    assert(!key.seal(frame, sizeof(frame), 1ULL << 48, 0, wire));
    assert(key.seal(frame, sizeof(frame), 0x010203040506ULL, 0, wire));
    assert(wire.size() == sizeof(frame) + 8 + (suite == Pairwise::Ccmp128 ? 8 : 16));
    // Independent AES-GCM fixture: nonce 08090a0b0c0d010203040506,
    // AAD 884102030405060708090a0b0c0d0e0f1011121300000500.
    const uint8_t gc128[] = {0xfa, 0x52, 0xdf, 0xc0, 0x2f, 0xfb, 0xe7, 0xb5, 0x3a, 0x38,
                               0x75, 0xc7, 0x7c, 0xaf, 0xe9, 0x45, 0xb2, 0xb1, 0xea, 0x3f};
    const uint8_t gc256[] = {0xb8, 0xd2, 0x19, 0x01, 0x15, 0x73, 0x38, 0x54, 0xaa, 0x3d,
                               0xa1, 0xdb, 0xb0, 0x59, 0x4b, 0xc4, 0x80, 0xcf, 0xbf, 0xdc};
    if (suite == Pairwise::Gcmp128) assert(!std::memcmp(&wire[34], gc128, sizeof(gc128)));
    if (suite == Pairwise::Gcmp256) assert(!std::memcmp(&wire[34], gc256, sizeof(gc256)));
    assert(ccmp::packet_number(&wire[26]) == 0x010203040506ULL);
    assert(key.open(wire.data(), wire.size(), clear));
    assert(clear.size() == sizeof(frame) + 8 && !std::memcmp(&clear[34], frame + 26, 4));
    wire.back() ^= 1;
    assert(!key.open(wire.data(), wire.size(), clear));
    wire.back() ^= 1;
    wire[10] ^= 1;
    assert(!key.open(wire.data(), wire.size(), clear));
  }
}

void test_sae_h2e() {
  const uint8_t sta[6] = {2, 0, 0, 0, 0, 1}, ap[6] = {2, 0, 0, 0, 0, 2};
  wpa3::Sae a, b;
  assert(a.prepare_h2e(sta, ap, "test", "test-password"));
  assert(b.prepare_h2e(ap, sta, "test", "test-password"));
  assert(a.commit() && b.commit());
  auto x = a.commit_body({}), y = b.commit_body({});
  assert(x.size() == 98 && y.size() == 98);
  auto token = a.commit_body({1, 2});
  auto expected = x;
  expected.insert(expected.end(), {255, 3, 93, 1, 2});
  assert(token == expected);
  assert(a.commit_body(std::vector<uint8_t>(255)).empty());
  assert(a.process_commit(y.data(), y.size()));
  assert(b.process_commit(x.data(), x.size()));
  assert(std::memcmp(a.pmk(), b.pmk(), 32) == 0);
  uint8_t verify[32];
  assert(a.confirm(1, verify) && b.verify(1, verify));
  assert(b.confirm(1, verify) && a.verify(1, verify));
  assert(!a.prepare_h2e(sta, ap, "", "test-password") && !a.commit());
  assert(a.prepare(sta, ap, "test-password") && a.commit());
  token = a.commit_body({1, 2});
  assert(token.size() == 100 && token[2] == 1 && token[3] == 2);

  WifiBeacon beacon;
  std::vector<uint8_t> frame(36);
  frame.insert(frame.end(), {244, 1, 0x20, 50, 1, 0xfb});
  beacon.parse(frame.data(), frame.size());
  assert(beacon._ap_h2e && beacon._ap_h2e_only);
  beacon.parse(frame.data(), 39);
  assert(beacon._ap_h2e && !beacon._ap_h2e_only);
  beacon.parse(frame.data(), 36);
  assert(!beacon._ap_h2e && !beacon._ap_h2e_only);
}

void test_reorder_session_state() {
  unsigned delivered = 0;
  RxReorder r([&](const RxFrame &) { ++delivered; });
  uint16_t head = 0, window = 0;
  assert(!r.session_state(RxReorder::kMaxBaid, head, window));
  r.open(3, 0xfffe, 32);
  assert(r.session_state(3, head, window) && head == 4094 && window == 32);
  uint8_t bytes[26] = {0x88};
  RxFrame f{};
  f.data = bytes;
  f.len = sizeof(bytes);
  for (unsigned sn = 4094; sn <= 4095; ++sn) {
    const unsigned next = (sn + 1) & 0xfff;
    assert(r.frame(f, (3u << 24) | (sn << 12) | next, false, true, sn));
    assert(r.session_state(3, head, window) && head == next && window == 32);
  }
  r.release(3, 12);
  assert(r.session_state(3, head, window) && head == 12 && window == 32);
  r.close(3);
  assert(!r.session_state(3, head, window));

  r.open(3, 4094, 32);
  delivered = 0;
  assert(r.frame(f, (3u << 24) | (2u << 12) | 4094, false, true, 1));
  assert(r.frame(f, (3u << 24) | (4095u << 12) | 4094, false, true, 2));
  assert(r.session_state(3, head, window) && head == 3 && window == 32);
  assert(delivered == 0);
  r.close(3);
  assert(delivered == 2);
}

void test_radio_json_events() {
  using namespace radiocommon::npp;

  assert(event_ready(149, "AA:BB:CC:DD:EE:FF") ==
         "{\"npp\":1,\"event\":\"ready\",\"channel\":149,\"mac\":\"AA:BB:CC:DD:EE:FF\"}");
  assert(event_client(true, true) ==
         "{\"npp\":1,\"event\":\"client\",\"attached\":true,\"shm\":true}");
  assert(event_stats(10, 4, 2, 100, 95, 3) ==
         "{\"npp\":1,\"event\":\"stats\",\"rx\":10,\"awdl\":4,\"to_us\":2,\"tx_submitted\":100,\"tx_done\":95,\"tx_failed\":3}");

  const uint8_t seq[] = {44, 149, 6};
  assert(event_peer(149, "US", seq) ==
         "{\"npp\":1,\"event\":\"peer\",\"channel\":149,\"country\":\"US\",\"sequence\":[44,149,6]}");
  assert(event_channel(44, false) ==
         "{\"npp\":1,\"event\":\"channel\",\"channel\":44,\"state\":\"passive\"}");
  assert(event_wifi("unsupported", "tkip-group") ==
         "{\"npp\":1,\"event\":\"wifi\",\"state\":\"unsupported\",\"reason\":\"tkip-group\"}");
  assert(event_wifi_yield(true) ==
         "{\"npp\":1,\"event\":\"wifi_yield\",\"on\":true}");
  assert(event_bss("00:11:22:33:44:55", 36, -50, "wpa2", "Cafe \"WiFi\"\\5G") ==
         "{\"npp\":1,\"event\":\"bss\",\"bssid\":\"00:11:22:33:44:55\",\"channel\":36,\"dbm\":-50,\"security\":\"wpa2\",\"ssid\":\"Cafe \\\"WiFi\\\"\\\\5G\"}");
  assert(event_scan("done", 7) ==
         "{\"npp\":1,\"event\":\"scan\",\"state\":\"done\",\"count\":7}");
  assert(event_fault("off_bus", "read 0xffffffff") ==
         "{\"npp\":1,\"event\":\"fault\",\"kind\":\"off_bus\",\"detail\":\"read 0xffffffff\"}");
}

void test_radio_json_commands() {
  using namespace radiocommon::npp;

  assert(parse_command("quit").kind == CommandKind::Quit);
  assert(parse_command("  quit\r\n").kind == CommandKind::Quit);
  assert(parse_command("{\"cmd\":\"quit\"}").kind == CommandKind::Quit);
  assert(parse_command("rejoin").kind == CommandKind::Rejoin);
  assert(parse_command("{\"cmd\":\"rejoin\"}").kind == CommandKind::Rejoin);
  assert(parse_command("panel-open").kind == CommandKind::PanelOpen);
  assert(parse_command("panel-closed").kind == CommandKind::PanelClosed);
  assert(parse_command("{\"cmd\":\"panel\",\"open\":true}").kind == CommandKind::PanelOpen);
  assert(parse_command("{\"cmd\":\"panel\",\"open\":false}").kind == CommandKind::PanelClosed);

  const auto s1 = parse_command("scan 48656c6c6f");
  assert(s1.kind == CommandKind::Scan && s1.arg == "48656c6c6f");
  const auto s2 = parse_command("scan-bg");
  assert(s2.kind == CommandKind::ScanBg && s2.arg.empty());
  const auto s3 = parse_command("{\"cmd\":\"scan\",\"bg\":true,\"ssid\":\"Home5G\"}");
  assert(s3.kind == CommandKind::ScanBg && s3.arg == "Home5G");
  assert(parse_command("{\"cmd\":\"unknown\"}").kind == CommandKind::None);
}

void test_dma_runs_allocator() {
  // Frames: [10..11] (len 2), [20..27] (len 8), [40] (len 1), [50..53] (len 4)
  std::vector<uintptr_t> frames = {10, 11, 20, 21, 22, 23, 24, 25, 26, 27, 40, 50, 51, 52, 53};
  DmaRuns runs;
  runs.reset(frames);
  assert(runs.longest() == 8);
  assert(runs.count_runs(4) == 3); // 8/4 + 4/4
  assert(runs.can_reserve({8, 4, 2}));
  assert(!runs.can_reserve({8, 4, 4}));

  auto res = runs.reserve({8, 4});
  assert(res.has_value());
  // Single page allocation should pick the isolated page (40) rather than splitting the 2-page run!
  auto p1 = runs.take(1);
  assert(p1.has_value() && frames[*p1] == 40);
  auto r2 = runs.take(2);
  assert(r2.has_value() && frames[*r2] == 10);
  assert(!runs.take(1).has_value());
}

void test_wifi_scan_policy() {
  const uint8_t home[] = {'H', 'o', 'm', 'e'}, zeros[4] = {};
  std::string name;
  wifi_scan::note_ssid(name, zeros, 0);
  assert(name.empty());
  wifi_scan::note_ssid(name, home, 4); /* the answer to the probe */
  wifi_scan::note_ssid(name, home, 0); /* the hidden network's next beacons */
  wifi_scan::note_ssid(name, zeros, 4);
  assert(name == "Home");

  using wifi_scan::must_wait;
  assert(must_wait(true, false, 0, 0));
  assert(must_wait(true, false, 0, 9999999));
  assert(!must_wait(true, false, 0, 10000000));
  assert(must_wait(false, true, 1000000, 5000000));
  assert(!must_wait(false, true, 3000000, 5000000));
  assert(!must_wait(false, false, 0, 0)); /* no network to join, or the join failed */
}

void test_proxy_instance_selection() {
  const std::string inst_a = R"(PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&1111&0&00E0)";
  const std::string inst_b = R"(PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&2222&0&00E1)";
  const std::string inst_missing = R"(PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&9999&0&00E2)";
  const ProxyCandidate cand_a{inst_a, R"(\\?\pci#a)", 0x17CBu, 0x1107u, 0xE0F7105Bu};
  const ProxyCandidate cand_b{inst_b, R"(\\?\pci#b)", 0x17CBu, 0x1107u, 0xE0F7105Bu};

  size_t idx = 999u;
  std::string err;

  // Normal and reversed enumeration order with explicit instance binding.
  const std::vector<ProxyCandidate> normal = {cand_a, cand_b};
  const std::vector<ProxyCandidate> reversed = {cand_b, cand_a};
  assert(select_proxy_candidate(normal, 0x17CBu, 0x1107u, inst_b, idx, err));
  assert(idx == 1u && normal[idx].instance_id == inst_b);
  assert(select_proxy_candidate(reversed, 0x17CBu, 0x1107u, inst_b, idx, err));
  assert(idx == 0u && reversed[idx].instance_id == inst_b);
  // Case-insensitive exact instance match.
  assert(select_proxy_candidate(
      reversed, 0x17CBu, 0x1107u, R"(pci\ven_17cb&dev_1107&subsys_e0f7105b&rev_01\4&1111&0&00e0)",
      idx, err));
  assert(idx == 1u && reversed[idx].instance_id == inst_a);

  // Ambiguity without an explicit instance ID must fail closed.
  assert(!select_proxy_candidate(normal, 0x17CBu, 0x1107u, "", idx, err));
  assert(err.find("multiple") != std::string::npos);

  // Missing or unplugged target must fail closed with zero fallback to the sibling adapter.
  assert(!select_proxy_candidate(normal, 0x17CBu, 0x1107u, inst_missing, idx, err));
  assert(err.find("not found") != std::string::npos);
  const std::vector<ProxyCandidate> only_a = {cand_a};
  assert(!select_proxy_candidate(only_a, 0x17CBu, 0x1107u, inst_b, idx, err));
  assert(err.find("not found") != std::string::npos);

  // Single matching adapter without explicit instance still works.
  assert(select_proxy_candidate(only_a, 0x17CBu, 0x1107u, "", idx, err));
  assert(idx == 0u);
}

std::vector<uint8_t> make_qos_frame(uint8_t fc0, const uint8_t peer[6], uint16_t seq, uint8_t tid) {
  std::vector<uint8_t> f(32, 0u);
  f[0] = fc0;
  std::memcpy(f.data() + 10, peer, 6);
  const uint16_t sc = static_cast<uint16_t>((seq & 0x0fffu) << 4);
  f[22] = static_cast<uint8_t>(sc & 0xffu);
  f[23] = static_cast<uint8_t>(sc >> 8);
  f[24] = static_cast<uint8_t>(tid & 0x0fu);
  return f;
}

uint16_t qos_seq(const uint8_t *f) {
  return static_cast<uint16_t>((static_cast<uint16_t>(f[22] | (f[23] << 8)) >> 4) & 0x0fffu);
}

void test_rx_ba_reorder_window_shift_and_invariants() {
  const uint8_t peer[6] = {0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
  mtk::RxBaReorder r;
  std::vector<uint16_t> out;
  auto emit = [&](const uint8_t *d, size_t n, uint8_t, int8_t) {
    assert(n >= 26);
    out.push_back(qos_seq(d));
  };

  /* 1. Multi-GB stall reproducer: missing seq 0, buffer seq 1..63, then receive seq 64.
   *    advance_to(1) + drain_in_order() must immediately emit 1..64 with zero orphans,
   *    zero timeouts, and zero buffered underflow on subsequent wraps. */
  r.on_addba(peer, 0, 0, 64, 1000000ULL, emit);
  for (uint16_t s = 1; s <= 63; ++s) {
    auto f = make_qos_frame(0x88u, peer, s, 0);
    assert(r.process(f.data(), f.size(), 149, -45, 1000000ULL + s * 10ULL, emit));
  }
  assert(out.empty());
  auto f64 = make_qos_frame(0x88u, peer, 64, 0);
  assert(r.process(f64.data(), f64.size(), 149, -45, 1001000ULL, emit));
  assert(out.size() == 64);
  for (size_t i = 0; i < 64; ++i) assert(out[i] == static_cast<uint16_t>(i + 1));
  /* Follow-up flush_expired must NOT fire a spurious timeout or leave stale slots. */
  r.flush_expired(1200000ULL, emit);
  assert(r.timeouts() == 0);
  out.clear();
  /* Next wrap around seq 65..130 must stay completely in-order. */
  for (uint16_t s = 65; s <= 130; ++s) {
    auto f = make_qos_frame(0x88u, peer, s, 0);
    assert(r.process(f.data(), f.size(), 149, -45, 1200000ULL + s * 10ULL, emit));
  }
  assert(out.size() == 66);
  for (size_t i = 0; i < 66; ++i) assert(out[i] == static_cast<uint16_t>(65 + i));
  assert(r.timeouts() == 0 && r.resyncs() == 0);

  /* 2. QoS Null (fc0=0xc8) must NOT be consumed or advance/resync the BA window. */
  out.clear();
  auto qnull = make_qos_frame(0xc8u, peer, 3000, 0);
  assert(!r.process(qnull.data(), qnull.size(), 149, -45, 1300000ULL, emit));
  assert(out.empty() && r.resyncs() == 0);
  auto f131 = make_qos_frame(0x88u, peer, 131, 0);
  assert(r.process(f131.data(), f131.size(), 149, -45, 1300100ULL, emit));
  assert(out.size() == 1 && out[0] == 131 && r.resyncs() == 0);

  /* 3a. Late arrival strictly beyond win_size (33 behind head 133 with win 32)
   *     must be delivered once without rewinding the active window. */
  mtk::RxBaReorder rl;
  rl.set_deliver_late(true);
  out.clear();
  rl.on_addba(peer, 0, 100, 32, 2000000ULL, emit);
  /* Receiving 101..132 advances window past 100 (head=133). */
  for (uint16_t s = 101; s <= 132; ++s) {
    auto f = make_qos_frame(0x88u, peer, s, 0);
    assert(rl.process(f.data(), f.size(), 149, -45, 2000000ULL + s * 10ULL, emit));
  }
  assert(out.size() == 32 && rl.resyncs() == 0);
  out.clear();
  auto f100_too_late = make_qos_frame(0x88u, peer, 100, 0);
  assert(rl.process(f100_too_late.data(), f100_too_late.size(), 149, -45, 2010000ULL, emit));
  assert(rl.late() == 1 && rl.resyncs() == 0 && out.size() == 1);
  assert(rl.process(f100_too_late.data(), f100_too_late.size(), 149, -45, 2010100ULL, emit));
  assert(rl.duplicates() == 1 && rl.resyncs() == 0 && out.size() == 1);

  /* 3b. Late delivery within win_size (seq 200 skipped via timeout, arriving 16
   *     behind head 216 <= win 32) plus retransmitted duplicate: delivered once,
   *     duplicate dropped without triggering a false backward resync. */
  mtk::RxBaReorder rl2;
  rl2.set_deliver_late(true);
  out.clear();
  rl2.on_addba(peer, 0, 200, 32, 3000000ULL, emit);
  auto f201 = make_qos_frame(0x88u, peer, 201, 0);
  assert(rl2.process(f201.data(), f201.size(), 149, -45, 3000100ULL, emit));
  rl2.flush_expired(3050000ULL, emit); /* skips 200, emits 201, head=202 */
  assert(out.size() == 1 && out[0] == 201 && rl2.timeouts() == 1);
  for (uint16_t s = 202; s <= 215; ++s) {
    auto f = make_qos_frame(0x88u, peer, s, 0);
    assert(rl2.process(f.data(), f.size(), 149, -45, 3050000ULL + s * 10ULL, emit));
  }
  out.clear();
  auto f200_late = make_qos_frame(0x88u, peer, 200, 0);
  /* First arrival of late seq 200 (16 behind head 216 <= win 32): delivered once. */
  assert(rl2.process(f200_late.data(), f200_late.size(), 149, -45, 3060000ULL, emit));
  assert(out.size() == 1 && out[0] == 200 && rl2.late() == 1 && rl2.resyncs() == 0);
  /* Retransmitted duplicate of late seq 200: dropped as duplicate, ZERO false resync. */
  out.clear();
  assert(rl2.process(f200_late.data(), f200_late.size(), 149, -45, 3060100ULL, emit));
  assert(out.empty() && rl2.duplicates() == 1 && rl2.resyncs() == 0);

  /* 4. Deterministic 5,000-frame fuzz across 4096 wraparound (loss, reorder, dup,
   *    window overflow, QoS Null, periodic flush_expired) must never stall or drop
   *    delivered non-lost frames due to state corruption. */
  mtk::RxBaReorder rf;
  rf.set_deliver_late(true);
  uint64_t t_us = 5000000ULL;
  uint32_t rng = 0x13579bdfu;
  auto next_rng = [&]() -> uint32_t {
    rng ^= rng << 13;
    rng ^= rng >> 17;
    rng ^= rng << 5;
    return rng;
  };
  out.clear();
  rf.on_addba(peer, 0, 4050, 64, t_us, emit);
  uint16_t tx_seq = 4050;
  std::vector<uint16_t> in_flight;
  uint64_t emitted_total = 0;
  uint64_t delivered_inputs = 0;
  std::array<uint8_t, 4096> emitted_epoch{};
  uint8_t cur_epoch = 1;
  for (int step = 0; step < 5000; ++step) {
    if (step > 0 && (step % 2048) == 0) ++cur_epoch;
    t_us += 500ULL + (next_rng() % 2000ULL);
    const uint16_t seq = tx_seq;
    tx_seq = static_cast<uint16_t>((tx_seq + 1u) & 0x0fffu);
    const uint32_t rval = next_rng() % 100u;
    if (rval < 5u) {
      /* 5% frame loss */
    } else if (rval < 30u && in_flight.size() < 80u) {
      in_flight.push_back(seq);
      ++delivered_inputs;
    } else {
      ++delivered_inputs;
      auto f = make_qos_frame(0x88u, peer, seq, 0);
      assert(rf.process(f.data(), f.size(), 149, -45, t_us, emit));
      if ((next_rng() % 10u) == 0u) {
        /* 10% duplicate */
        assert(rf.process(f.data(), f.size(), 149, -45, t_us + 5ULL, emit));
      }
    }
    if ((step % 17) == 0) {
      auto qn = make_qos_frame(0xc8u, peer, static_cast<uint16_t>(next_rng() & 0x0fffu), 0);
      assert(!rf.process(qn.data(), qn.size(), 149, -45, t_us + 10ULL, emit));
    }
    while (!in_flight.empty() && ((next_rng() % 3u) == 0u || in_flight.size() >= 70u)) {
      const size_t pick = next_rng() % in_flight.size();
      const uint16_t dseq = in_flight[pick];
      in_flight.erase(in_flight.begin() + static_cast<std::ptrdiff_t>(pick));
      auto f = make_qos_frame(0x88u, peer, dseq, 0);
      assert(rf.process(f.data(), f.size(), 149, -45, t_us + 20ULL, emit));
    }
    if ((step % 25) == 0) {
      rf.flush_expired(t_us + 50000ULL, emit);
      t_us += 50000ULL;
    }
    for (uint16_t eseq : out) {
      /* No sequence number may be emitted twice within the same half-space epoch. */
      assert(emitted_epoch[eseq] != cur_epoch);
      emitted_epoch[eseq] = cur_epoch;
    }
    emitted_total += out.size();
    out.clear();
  }
  for (uint16_t dseq : in_flight) {
    auto f = make_qos_frame(0x88u, peer, dseq, 0);
    assert(rf.process(f.data(), f.size(), 149, -45, t_us + 100ULL, emit));
  }
  rf.flush_expired(t_us + 100000ULL, emit);
  for (uint16_t eseq : out) {
    assert(emitted_epoch[eseq] != cur_epoch);
    emitted_epoch[eseq] = cur_epoch;
  }
  emitted_total += out.size();
  assert(emitted_total >= 4500u && emitted_total <= delivered_inputs);
  assert(rf.resyncs() == 0);
}

void test_addba_he_window_policy() {
  const uint8_t own[6] = {0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
  const uint8_t ap[6] = {0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee};
  auto make_addba_req = [&](uint16_t win, uint8_t tok) {
    std::vector<uint8_t> f(33, 0);
    f[0] = 0xd0; /* Action */
    std::memcpy(f.data() + 4, own, 6);
    std::memcpy(f.data() + 10, ap, 6);
    std::memcpy(f.data() + 16, ap, 6);
    f[24] = 3; /* Block Ack */
    f[25] = 0; /* ADDBA Request */
    f[26] = tok;
    const uint16_t params = static_cast<uint16_t>(1u /* amsdu */ | (1u << 1) /* immediate */ |
                                                  (0u << 2) /* tid=0 */ | ((win & 0x3ffu) << 6));
    f[27] = static_cast<uint8_t>(params & 0xffu);
    f[28] = static_cast<uint8_t>(params >> 8);
    f[31] = 0x40; /* ssn = 4 */
    f[32] = 0x00;
    return f;
  };

  /* Default (non-HE / AWDL): caps 256 -> 64 and treats 0 -> 64. */
  {
    awdl::AddbaRequest r{};
    auto f256 = make_addba_req(256, 1);
    assert(awdl::parse_addba_request(f256.data(), f256.size(), own, &r));
    assert(r.window == 64 && r.amsdu && r.immediate && r.ssn == 4);
    auto f0 = make_addba_req(0, 2);
    assert(awdl::parse_addba_request(f0.data(), f0.size(), own, &r));
    assert(r.window == 64);
  }

  /* HE STA (max_window = 256): accepts 256 & 128, clamps 512 -> 256, treats 0 -> 256. */
  {
    awdl::AddbaRequest r{};
    auto f256 = make_addba_req(256, 3);
    assert(awdl::parse_addba_request(f256.data(), f256.size(), own, &r, 256));
    assert(r.window == 256 && r.amsdu);
    auto f128 = make_addba_req(128, 4);
    assert(awdl::parse_addba_request(f128.data(), f128.size(), own, &r, 256));
    assert(r.window == 128);
    auto f512 = make_addba_req(512, 5);
    assert(awdl::parse_addba_request(f512.data(), f512.size(), own, &r, 256));
    assert(r.window == 256);
    auto f0 = make_addba_req(0, 6);
    assert(awdl::parse_addba_request(f0.data(), f0.size(), own, &r, 256));
    assert(r.window == 256);
  }
}

} // namespace

void test_wapi_certificate();
int main(int argc, char **argv) {
  test_wapi_certificate();
  if (argc == 2 && !std::strcmp(argv[1], "--eap-provider")) test_tls_provider();
  StationNegotiationTest{}.run();
  test_enterprise_peer();
  test_host_ciphers();
  test_station_ciphers();
  test_sae_h2e();
  test_reorder_session_state();
  test_rx_ba_reorder_window_shift_and_invariants();
  test_addba_he_window_policy();
  test_wifi_scan_policy();
  test_radio_json_events();
  test_radio_json_commands();
  test_dma_runs_allocator();
  test_proxy_instance_selection();
  std::printf("PASS: radiocommon_selftest (RxReorder + RxBaReorder + NPP-Radio v1 JSON events/commands + DmaRuns + Wi-Fi scan policy + RegProxy instance selection)\n");
  return 0;
}
