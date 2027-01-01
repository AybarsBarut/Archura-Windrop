// SPDX-License-Identifier: GPL-2.0-only
#include "qca_dptx.h"
#include "qca_awdl.h"

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstring>

namespace qca {

namespace {

constexpr uint32_t kWmiCmdPeerCreate = 0x6001u;
constexpr uint32_t kWmiCmdPeerDelete = 0x6002u;
constexpr uint32_t kWmiCmdPeerSetParam = 0x6004u;
constexpr uint32_t kWmiCmdPeerAssoc = 0x6005u;
constexpr uint32_t kWmiCmdPeerReorderSetup = 0x6013u;
constexpr uint32_t kWmiCmdAddbaClearResp = 0x8001u;
constexpr uint32_t kWmiCmdAddbaSend = 0x8002u;
constexpr uint32_t kWmiCmdTdlsPeerUpdate = 0x20002u;

constexpr uint32_t kWmiEvPeerKickout = 0x6001u;
constexpr uint32_t kWmiEvPeerAssocConf = 0x6006u;

/* Verified wire tags (qwzreg.h shifted -2 between PEER_CREATE and TX_SEND_PARAMS). */
constexpr uint32_t kTagArrayByte = 0x11u;
constexpr uint32_t kTagArrayStruct = 0x12u;
constexpr uint32_t kTagPeerCreate = 0x61u;
constexpr uint32_t kTagPeerDelete = 0x62u;
constexpr uint32_t kTagPeerSetParam = 0x64u;
constexpr uint32_t kTagPeerAssocComplete = 0x65u;
constexpr uint32_t kTagVhtRateSet = 0x66u;
constexpr uint32_t kTagAddbaClearResp = 0xA0u;
constexpr uint32_t kTagAddbaSend = 0xA1u;
constexpr uint32_t kTagTdlsPeerUpdate = 0xC9u;
constexpr uint32_t kTagTdlsPeerCaps = 0xCBu;
constexpr uint32_t kTagPeerAssocConf = 0x1B2u;
constexpr uint32_t kTagReorderSetup = 0x225u;
constexpr uint32_t kTagHeRateSet = 0x285u; /* WMI_TAG_HE_RATE_SET (ath12k wmi.h) */
constexpr uint32_t kTagMloPeerCreate = 0x3D5u;

constexpr uint32_t kPeerParamAmpdu = 0x02u;
constexpr uint32_t kPeerParamAuthorize = 0x03u;
constexpr uint32_t kPeerParamDefaultRouting = 0x13u;
constexpr uint32_t kDpRxHashEnable = 1u;

constexpr uint32_t kHttT2hPeerMap = 0x03u;
constexpr uint32_t kHttT2hPeerUnmap = 0x04u;
constexpr uint32_t kHttT2hPeerMap2 = 0x1Eu;
constexpr uint32_t kHttT2hPeerUnmap2 = 0x1Fu;

constexpr uint32_t kMode11a = 0u;
constexpr uint32_t kMode11g = 1u;
constexpr uint32_t kMode11naHt20 = 4u;
constexpr uint32_t kMode11ngHt20 = 5u;
constexpr uint32_t kMode11naHt40 = 6u;
constexpr uint32_t kMode11ngHt40 = 7u;
constexpr uint32_t kMode11acVht20 = 8u;
constexpr uint32_t kMode11acVht40 = 9u;
constexpr uint32_t kMode11acVht80 = 10u;
constexpr uint32_t kMode11acVht160 = 15u;
constexpr uint32_t kMode11axHe20 = 16u;
constexpr uint32_t kMode11axHe40 = 17u;
constexpr uint32_t kMode11axHe80 = 18u;
constexpr uint32_t kMode11axHe160 = 20u;
constexpr uint32_t kMode11axHe20_2g = 21u;
constexpr uint32_t kMode11axHe40_2g = 22u;

constexpr uint32_t kPeerFlagAuth = 0x00000001u;
constexpr uint32_t kPeerFlagQos = 0x00000002u;
constexpr uint32_t kPeerFlagNeedPtk4Way = 0x00000004u;
constexpr uint32_t kPeerFlagNeedGtk2Way = 0x00000010u;
constexpr uint32_t kPeerFlagHe = 0x00000400u;
constexpr uint32_t kPeerFlagHt = 0x00001000u;
constexpr uint32_t kPeerFlag40Mhz = 0x00002000u;
constexpr uint32_t kPeerFlagLdpc = 0x00010000u;
constexpr uint32_t kPeerFlagVht = 0x02000000u;
constexpr uint32_t kPeerFlag80Mhz = 0x04000000u;
constexpr uint32_t kPeerFlagPmf = 0x08000000u;
constexpr uint32_t kPeerFlag160Mhz = 0x40000000u;
constexpr uint32_t kBwNssMapEnable = 0x80000000u;
constexpr uint32_t kRcDs = 0x01u;
constexpr uint32_t kRcCw40 = 0x02u;
constexpr uint32_t kRcSgi = 0x04u;
constexpr uint32_t kRcHt = 0x08u;
constexpr uint32_t kHtCapSgi20 = 0x0020u;
constexpr uint32_t kHtCapVht80 = 0x0863u; /* MAX_AMSDU_7935 | LDPC | SUP_WIDTH_20_40 | SGI20 | SGI40 */
constexpr uint32_t kVhtCapSgi80LdpcAmpdu7 = 0x03800032u; /* MAX_MPDU_11454 | RXLDPC | SGI80 | MAX_AMPDU_EXP_7 */
constexpr uint32_t kVhtDisableMcs0To11 = 0x01000000u;

constexpr uint64_t kPeerIdleMs = 120000u;
constexpr uint64_t kWaitMapTimeoutMs = 3000u;
constexpr uint64_t kWaitAssocTimeoutMs = 2000u;
constexpr uint64_t kWaitUnmapTimeoutMs = 1500u;
constexpr uint64_t kFailCooldownMs = 10000u;
constexpr uint64_t kEvictIdleMs = 2000u;
constexpr uint32_t kMaxSetupWmiPerTick = 16u;

constexpr uint32_t kReoQdescSize = 128u;
constexpr uint32_t kReoExtDescSize = 128u;
constexpr uint32_t kReoNonQosTid = 16u;

inline void put8(uint8_t *&p, uint8_t v) { *p++ = v; }
inline void put16(uint8_t *&p, uint16_t v) {
  p[0] = static_cast<uint8_t>(v & 0xFFu);
  p[1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
  p += 2;
}
inline void put32(uint8_t *&p, uint32_t v) {
  for (int i = 0; i < 4; ++i) p[i] = static_cast<uint8_t>((v >> (i * 8)) & 0xFFu);
  p += 4;
}
inline void put32_at(uint8_t *p, uint32_t v) {
  for (int i = 0; i < 4; ++i) p[i] = static_cast<uint8_t>((v >> (i * 8)) & 0xFFu);
}
inline uint32_t get32(const uint8_t *p) {
  return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
         (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
}

inline uint32_t tid_to_ac(uint32_t tid) {
  if (tid == 0u || tid == 3u) return 0u; /* BE */
  if (tid == 1u || tid == 2u) return 1u; /* BK */
  if (tid == 4u || tid == 5u) return 2u; /* VI */
  return 3u;                             /* VO */
}

inline void emit(const LogFn &log, const std::string &msg) {
  if (log) log(msg);
}

std::string mac_str(const std::array<uint8_t, 6> &m) {
  char b[20];
  std::snprintf(b, sizeof(b), "%02X:%02X:%02X:%02X:%02X:%02X", m[0], m[1], m[2], m[3], m[4], m[5]);
  return b;
}

} // namespace

bool parse_htt_peer_map(std::span<const uint8_t> body, HttpPeerMapEvent &ev) {
  if (body.size() < 4u) return false;
  const uint32_t info = get32(body.data());
  const uint32_t type = info & 0xFFu;
  ev = {};
  if (type == kHttT2hPeerUnmap || type == kHttT2hPeerUnmap2) {
    ev.is_unmap = true;
    ev.vdev_id = static_cast<uint8_t>((info >> 8) & 0xFFu);
    ev.peer_id = static_cast<uint16_t>((info >> 16) & 0xFFFFu);
    return true;
  }
  if (type != kHttT2hPeerMap && type != kHttT2hPeerMap2) return false;
  if (body.size() < 12u) return false;
  ev.is_unmap = false;
  ev.vdev_id = static_cast<uint8_t>((info >> 8) & 0xFFu);
  ev.peer_id = static_cast<uint16_t>((info >> 16) & 0xFFFFu);
  const uint32_t mac_l32 = get32(body.data() + 4u);
  const uint32_t info1 = get32(body.data() + 8u);
  ev.mac[0] = static_cast<uint8_t>(mac_l32 & 0xFFu);
  ev.mac[1] = static_cast<uint8_t>((mac_l32 >> 8) & 0xFFu);
  ev.mac[2] = static_cast<uint8_t>((mac_l32 >> 16) & 0xFFu);
  ev.mac[3] = static_cast<uint8_t>((mac_l32 >> 24) & 0xFFu);
  ev.mac[4] = static_cast<uint8_t>(info1 & 0xFFu);
  ev.mac[5] = static_cast<uint8_t>((info1 >> 8) & 0xFFu);
  if (type == kHttT2hPeerMap2) {
    ev.hw_peer_id = static_cast<uint16_t>((info1 >> 16) & 0xFFFFu);
    if (body.size() >= 16u) ev.ast_hash = static_cast<uint16_t>(get32(body.data() + 12u) & 0xFFFFu);
  }
  return true;
}

uint32_t build_wmi_peer_create(uint8_t *out, size_t cap, uint32_t vdev_id,
                               const std::array<uint8_t, 6> &mac, uint32_t peer_type) {
  if (cap < 32u) return 0u;
  uint8_t *p = out;
  put32(p, (kTagPeerCreate << 16) | 16u);
  put32(p, vdev_id);
  for (uint8_t b : mac) put8(p, b);
  put16(p, 0u);
  put32(p, peer_type); /* 0=DEFAULT, 2=TDLS, 4=NAN_DATA */
  put32(p, (kTagArrayStruct << 16) | 8u);
  put32(p, (kTagMloPeerCreate << 16) | 4u);
  put32(p, 0u); /* not MLO */
  return static_cast<uint32_t>(p - out);
}

uint32_t build_wmi_tdls_peer_update(uint8_t out[104], uint32_t vdev_id,
                                    const std::array<uint8_t, 6> &mac, uint32_t peer_state) {
  /* wmi_tdls_peer_update_cmd_fixed_param (20 B, tag 0xC9) +
   * wmi_tdls_peer_capabilities (80 B, tag 0xCB) + empty ARRAY_STRUCT (4 B). */
  std::memset(out, 0, 104u);
  uint8_t *p = out;
  put32(p, (kTagTdlsPeerUpdate << 16) | 16u);
  put32(p, vdev_id);
  for (uint8_t b : mac) put8(p, b);
  put16(p, 0u);
  put32(p, peer_state); /* 0=PEERING, 1=CONNECTED, 2=TEARDOWN */
  put32(p, (kTagTdlsPeerCaps << 16) | 76u);
  /* is_peer_responder sits at offset +64 inside wmi_tdls_peer_capabilities (8 dwords + 32 B array). */
  put32_at(out + 20u + 64u, 1u);
  put32_at(out + 100u, (kTagArrayStruct << 16) | 0u);
  return 104u;
}

uint32_t build_wmi_peer_delete(uint8_t *out, size_t cap, uint32_t vdev_id,
                               const std::array<uint8_t, 6> &mac) {
  if (cap < 16u) return 0u;
  uint8_t *p = out;
  put32(p, (kTagPeerDelete << 16) | 12u);
  put32(p, vdev_id);
  for (uint8_t b : mac) put8(p, b);
  put16(p, 0u);
  return static_cast<uint32_t>(p - out);
}

uint32_t build_wmi_peer_set_param(uint8_t *out, size_t cap, uint32_t vdev_id,
                                  const std::array<uint8_t, 6> &mac, uint32_t param_id,
                                  uint32_t value) {
  if (cap < 24u) return 0u;
  uint8_t *p = out;
  put32(p, (kTagPeerSetParam << 16) | 20u);
  put32(p, vdev_id);
  for (uint8_t b : mac) put8(p, b);
  put16(p, 0u);
  put32(p, param_id);
  put32(p, value);
  return static_cast<uint32_t>(p - out);
}

uint32_t build_wmi_peer_reorder_queue_setup(uint8_t *out, size_t cap, uint32_t vdev_id,
                                            const std::array<uint8_t, 6> &mac, uint32_t tid,
                                            uint64_t qdesc_pa, uint32_t ba_win_sz) {
  if (cap < 40u) return 0u;
  uint8_t *p = out;
  put32(p, (kTagReorderSetup << 16) | 36u);
  put32(p, vdev_id);
  for (uint8_t b : mac) put8(p, b);
  put16(p, 0u);
  put32(p, tid);
  put32(p, static_cast<uint32_t>(qdesc_pa));
  put32(p, static_cast<uint32_t>(qdesc_pa >> 32));
  put32(p, tid); /* queue_no */
  put32(p, 1u);  /* ba_window_size_valid */
  put32(p, ba_win_sz);
  return static_cast<uint32_t>(p - out);
}

uint32_t build_wmi_addba_clear_resp(uint8_t out[16], uint32_t vdev_id,
                                    const std::array<uint8_t, 6> &mac) {
  std::memset(out, 0, 16u);
  uint8_t *p = out;
  put32(p, (kTagAddbaClearResp << 16) | 12u);
  put32(p, vdev_id);
  for (uint8_t b : mac) put8(p, b);
  put16(p, 0u);
  return 16u;
}

uint32_t build_wmi_addba_send(uint8_t out[24], uint32_t vdev_id,
                              const std::array<uint8_t, 6> &mac, uint32_t tid,
                              uint32_t buf_size) {
  std::memset(out, 0, 24u);
  uint8_t *p = out;
  put32(p, (kTagAddbaSend << 16) | 20u);
  put32(p, vdev_id);
  for (uint8_t b : mac) put8(p, b);
  put16(p, 0u);
  put32(p, tid);
  put32(p, buf_size);
  return 24u;
}

uint32_t build_dot11_addba_request(uint8_t out[33], const std::array<uint8_t, 6> &peer_mac,
                                   const std::array<uint8_t, 6> &own_mac,
                                   const std::array<uint8_t, 6> &bssid, uint8_t tid,
                                   uint8_t dialog_token, uint16_t buf_size, uint16_t start_seq) {
  std::memset(out, 0, 33u);
  out[0] = 0xD0u; /* Management Action */
  std::memcpy(out + 4u, peer_mac.data(), 6u);
  std::memcpy(out + 10u, own_mac.data(), 6u);
  std::memcpy(out + 16u, bssid.data(), 6u);
  const uint16_t params =
      static_cast<uint16_t>((1u << 1) /* immediate BA */ | ((tid & 0xFu) << 2) |
                            ((buf_size & 0x3FFu) << 6));
  const uint16_t ssn = static_cast<uint16_t>(start_seq << 4);
  out[24] = 3u; /* Category: Block Ack */
  out[25] = 0u; /* Action: ADDBA Request */
  out[26] = dialog_token;
  out[27] = static_cast<uint8_t>(params & 0xFFu);
  out[28] = static_cast<uint8_t>((params >> 8) & 0xFFu);
  out[31] = static_cast<uint8_t>(ssn & 0xFFu);
  out[32] = static_cast<uint8_t>((ssn >> 8) & 0xFFu);
  return 33u;
}

bool parse_dot11_addba_request(std::span<const uint8_t> dot11, Dot11AddbaReq &out) {
  if (dot11.size() < 33u) return false;
  if (dot11[0] != 0xD0u || dot11[24] != 3u || dot11[25] != 0u) return false;
  out = {};
  std::memcpy(out.dst.data(), dot11.data() + 4u, 6u);
  std::memcpy(out.src.data(), dot11.data() + 10u, 6u);
  std::memcpy(out.bssid.data(), dot11.data() + 16u, 6u);
  out.dialog_token = dot11[26];
  const uint16_t params =
      static_cast<uint16_t>(dot11[27]) | (static_cast<uint16_t>(dot11[28]) << 8);
  out.amsdu_supported = (params & 1u) != 0u;
  out.immediate = ((params >> 1) & 1u) != 0u;
  out.tid = static_cast<uint8_t>((params >> 2) & 0xFu);
  out.buf_size = static_cast<uint16_t>(params >> 6);
  out.timeout = static_cast<uint16_t>(dot11[29]) | (static_cast<uint16_t>(dot11[30]) << 8);
  const uint16_t ssn_field =
      static_cast<uint16_t>(dot11[31]) | (static_cast<uint16_t>(dot11[32]) << 8);
  out.start_seq = static_cast<uint16_t>(ssn_field >> 4);
  return true;
}

uint32_t build_dot11_addba_response(uint8_t out[33], const std::array<uint8_t, 6> &peer_mac,
                                    const std::array<uint8_t, 6> &own_mac,
                                    const std::array<uint8_t, 6> &bssid, uint8_t dialog_token,
                                    uint16_t status, uint8_t tid, uint16_t buf_size,
                                    uint16_t timeout, bool amsdu_supported) {
  std::memset(out, 0, 33u);
  out[0] = 0xD0u; /* Management Action */
  std::memcpy(out + 4u, peer_mac.data(), 6u);
  std::memcpy(out + 10u, own_mac.data(), 6u);
  std::memcpy(out + 16u, bssid.data(), 6u);
  const uint16_t params =
      static_cast<uint16_t>((amsdu_supported ? 1u : 0u) /* A-MSDU supported */ |
                            (1u << 1) /* immediate BA */ | ((tid & 0xFu) << 2) |
                            ((buf_size & 0x3FFu) << 6));
  out[24] = 3u; /* Category: Block Ack */
  out[25] = 1u; /* Action: ADDBA Response */
  out[26] = dialog_token;
  out[27] = static_cast<uint8_t>(status & 0xFFu);
  out[28] = static_cast<uint8_t>((status >> 8) & 0xFFu);
  out[29] = static_cast<uint8_t>(params & 0xFFu);
  out[30] = static_cast<uint8_t>((params >> 8) & 0xFFu);
  out[31] = static_cast<uint8_t>(timeout & 0xFFu);
  out[32] = static_cast<uint8_t>((timeout >> 8) & 0xFFu);
  return 33u;
}

std::string describe_ba_frame(std::span<const uint8_t> dot11) {
  if (dot11.size() < 16u) return {};
  const uint8_t fc0 = dot11[0];
  std::array<uint8_t, 6> a1{}, a2{};
  std::memcpy(a1.data(), dot11.data() + 4u, 6u);
  std::memcpy(a2.data(), dot11.data() + 10u, 6u);
  char b[160];
  if (fc0 == 0x84u && dot11.size() >= 20u) {
    const uint16_t bar_ctrl = static_cast<uint16_t>(dot11[16]) | (static_cast<uint16_t>(dot11[17]) << 8);
    const uint16_t ssn = (static_cast<uint16_t>(dot11[18]) | (static_cast<uint16_t>(dot11[19]) << 8)) >> 4;
    std::snprintf(b, sizeof(b), "BAR a1=%s a2=%s tid=%u ssn=%u", mac_str(a1).c_str(),
                  mac_str(a2).c_str(), (bar_ctrl >> 12) & 0xFu, ssn);
    return b;
  }
  if (fc0 == 0x94u && dot11.size() >= 20u) {
    const uint16_t ba_ctrl = static_cast<uint16_t>(dot11[16]) | (static_cast<uint16_t>(dot11[17]) << 8);
    const uint16_t ssn = (static_cast<uint16_t>(dot11[18]) | (static_cast<uint16_t>(dot11[19]) << 8)) >> 4;
    std::snprintf(b, sizeof(b), "BA a1=%s a2=%s tid=%u ssn=%u", mac_str(a1).c_str(),
                  mac_str(a2).c_str(), (ba_ctrl >> 12) & 0xFu, ssn);
    return b;
  }
  if (fc0 == 0xD0u && dot11.size() >= 30u && dot11[24] == 3u) {
    std::array<uint8_t, 6> a3{};
    std::memcpy(a3.data(), dot11.data() + 16u, 6u);
    const uint16_t fc = static_cast<uint16_t>(dot11[0]) | (static_cast<uint16_t>(dot11[1]) << 8);
    const uint8_t act = dot11[25];
    if (act == 0u && dot11.size() >= 33u) {
      const uint16_t p = static_cast<uint16_t>(dot11[27]) | (static_cast<uint16_t>(dot11[28]) << 8);
      const uint16_t ssn = (static_cast<uint16_t>(dot11[31]) | (static_cast<uint16_t>(dot11[32]) << 8)) >> 4;
      std::snprintf(b, sizeof(b),
                    "ADDBA-REQ fc=0x%04X a1=%s a2=%s a3=%s tok=%u tid=%u win=%u amsdu=%u ssn=%u",
                    fc, mac_str(a1).c_str(), mac_str(a2).c_str(), mac_str(a3).c_str(),
                    dot11[26], (p >> 2) & 0xFu, p >> 6, p & 1u, ssn);
      return b;
    }
    if (act == 1u && dot11.size() >= 33u) {
      const uint16_t st = static_cast<uint16_t>(dot11[27]) | (static_cast<uint16_t>(dot11[28]) << 8);
      const uint16_t p = static_cast<uint16_t>(dot11[29]) | (static_cast<uint16_t>(dot11[30]) << 8);
      std::snprintf(b, sizeof(b),
                    "ADDBA-RESP fc=0x%04X a1=%s a2=%s a3=%s tok=%u status=%u tid=%u win=%u amsdu=%u",
                    fc, mac_str(a1).c_str(), mac_str(a2).c_str(), mac_str(a3).c_str(),
                    dot11[26], st, (p >> 2) & 0xFu, p >> 6, p & 1u);
      return b;
    }
    if (act == 2u) {
      const uint16_t p = static_cast<uint16_t>(dot11[26]) | (static_cast<uint16_t>(dot11[27]) << 8);
      const uint16_t rsn = static_cast<uint16_t>(dot11[28]) | (static_cast<uint16_t>(dot11[29]) << 8);
      std::snprintf(b, sizeof(b), "DELBA fc=0x%04X a1=%s a2=%s a3=%s init=%u tid=%u rsn=%u",
                    fc, mac_str(a1).c_str(), mac_str(a2).c_str(), mac_str(a3).c_str(),
                    (p >> 11) & 1u, p >> 12, rsn);
      return b;
    }
  }
  return {};
}

uint32_t build_wmi_peer_assoc_ht20(uint8_t *out, size_t cap, uint32_t vdev_id,
                                   const std::array<uint8_t, 6> &mac, bool is_5ghz,
                                   uint32_t assoc_id, bool ht20, bool vht80) {
  /* wmi_peer_assoc_complete_cmd (248 B) + legacy (4+8) + ht (4+16 or 4+0) + vht (24) + 4 empty arrays (16). */
  constexpr uint32_t kFixedBytes = 248u;
  const bool use_vht = ht20 && vht80 && is_5ghz;
  const uint32_t ht_bytes = ht20 ? 16u : 0u;
  const uint32_t total_bytes = kFixedBytes + 12u + 4u + ht_bytes + 24u + 16u;
  if (cap < total_bytes) return 0u;
  std::memset(out, 0, total_bytes);

  put32_at(out + 0u, (kTagPeerAssocComplete << 16) | (kFixedBytes - 4u));
  std::memcpy(out + 4u, mac.data(), 6u);
  put32_at(out + 12u, vdev_id);
  put32_at(out + 16u, 1u); /* peer_new_assoc */
  put32_at(out + 20u, assoc_id);
  uint32_t pflags = kPeerFlagAuth | kPeerFlagQos;
  if (ht20) pflags |= kPeerFlagHt;
  if (use_vht) pflags |= kPeerFlag40Mhz | kPeerFlagLdpc | kPeerFlagVht | kPeerFlag80Mhz;
  put32_at(out + 24u, pflags);
  put32_at(out + 28u, 0x0411u); /* ESS | SHORT_PREAMBLE | SHORT_SLOT_TIME */
  put32_at(out + 32u, 1u); /* peer_listen_intval */
  if (ht20) {
    put32_at(out + 36u, use_vht ? kHtCapVht80 : kHtCapSgi20);
    put32_at(out + 40u, use_vht ? 0xFFFFFu : 0xFFFFu); /* peer_max_mpdu */
    put32_at(out + 44u, 0u); /* peer_mpdu_density = 0 us (no min spacing restriction) */
    put32_at(out + 48u, kRcHt | kRcDs | kRcSgi | (use_vht ? kRcCw40 : 0u));
    put32_at(out + 52u, 2u); /* peer_nss = 2 */
    if (use_vht) put32_at(out + 56u, kVhtCapSgi80LdpcAmpdu7);
    put32_at(out + 60u, use_vht ? kMode11acVht80 : (is_5ghz ? kMode11naHt20 : kMode11ngHt20));
  } else {
    put32_at(out + 52u, 1u); /* peer_nss = 1 */
    put32_at(out + 60u, kMode11a);
  }
  put32_at(out + 72u, 8u);       /* num_peer_legacy_rates */
  put32_at(out + 76u, ht_bytes); /* num_peer_ht_rates */

  uint8_t *p = out + kFixedBytes;
  static const uint8_t kOfdm[8] = {12u, 18u, 24u, 36u, 48u, 72u, 96u, 108u};
  put32(p, (kTagArrayByte << 16) | 8u);
  std::memcpy(p, kOfdm, sizeof(kOfdm));
  p += 8u;

  put32(p, (kTagArrayByte << 16) | ht_bytes);
  if (ht20) {
    for (uint8_t mcs = 0; mcs < 16u; ++mcs) put8(p, mcs);
  }

  put32(p, (kTagVhtRateSet << 16) | 20u);
  if (use_vht) {
    put32(p, 867u);                              /* rx_max_rate */
    put32(p, 0xFFFAu);                           /* rx_mcs_set: 2SS MCS0-9 */
    put32(p, 867u);                              /* tx_max_rate */
    put32(p, 0xFFFAu | kVhtDisableMcs0To11);     /* tx_mcs_set: 2SS MCS0-9 */
    put32(p, 0xFFu);                             /* tx_max_mcs_nss */
  } else {
    p += 20u; /* zeroed VHT rate set */
  }

  /* HE rate set + ML params + EHT rate set + ML partner info (required empty placeholders). */
  put32(p, (kTagArrayStruct << 16) | 0u);
  put32(p, (kTagArrayStruct << 16) | 0u);
  put32(p, (kTagArrayStruct << 16) | 0u);
  put32(p, (kTagArrayStruct << 16) | 0u);
  return static_cast<uint32_t>(p - out);
}

uint32_t build_wmi_peer_assoc_sta(uint8_t *out, size_t cap, uint32_t vdev_id,
                                  const std::array<uint8_t, 6> &mac,
                                  const StaPeerAssocSpec &spec) {
  constexpr uint32_t kFixedBytes = 248u;
  const bool use_ht = spec.ht;
  const bool use_vht = spec.ht && spec.vht && spec.is_5ghz;
  const bool use_he = spec.ht && spec.he;
  const bool use_160 = (use_vht || use_he) && spec.is_5ghz && spec.width_mhz >= 160u &&
                       (!use_he || (spec.he_phy[0] & 0x08u) != 0u);
  uint32_t nss = (use_ht && spec.mimo_2ss) ? 2u : 1u;
  uint32_t he_mcs_map = 0xFFFFu;
  uint32_t he_mcs160_map = 0xFFFFu;
  uint32_t he_mcs_cnt = 0u;
  if (use_he) {
    const bool he_ldpc = (spec.he_phy[1] & 0x20u) != 0u;
    const uint32_t max_code = he_ldpc ? 2u : 1u; /* 2=MCS0-11, 1=MCS0-9 */
    auto build_he_map = [&](uint16_t raw_map, uint32_t max_s, uint32_t &out_nss) -> uint32_t {
      uint32_t map = 0xFFFFu;
      out_nss = 0u;
      for (uint32_t s = 0u; s < max_s; ++s) {
        const uint32_t ap_code = (static_cast<uint32_t>(raw_map) >> (2u * s)) & 3u;
        if (ap_code != 3u) {
          const uint32_t code = std::min(ap_code, max_code);
          map &= ~(3u << (2u * s));
          map |= (code << (2u * s));
          out_nss = s + 1u;
        }
      }
      return map;
    };
    uint32_t he_nss = 0u;
    he_mcs_map = build_he_map(spec.he_rx_mcs80, nss, he_nss);
    if (he_nss == 0u) {
      /* Fallback: 1SS MCS 0-7 if caller passed default/unparsed 0xFFFF map. */
      he_mcs_map = 0xFFFCu;
      he_nss = 1u;
    }
    nss = he_nss;
    he_mcs_cnt = 1u;
    if (use_160) {
      uint32_t he_nss160 = 0u;
      const uint16_t raw160 = (spec.he_rx_mcs160 != 0xFFFFu) ? spec.he_rx_mcs160 : spec.he_rx_mcs80;
      he_mcs160_map = build_he_map(raw160, nss, he_nss160);
      if (he_nss160 == 0u) {
        he_mcs160_map = he_mcs_map;
      } else {
        nss = std::min(nss, he_nss160);
      }
      he_mcs_cnt = 2u;
    }
  }
  const uint32_t ht_bytes = use_ht ? (nss >= 2u ? 16u : 8u) : 0u;
  const uint32_t legacy_cnt = spec.is_5ghz ? 8u : 12u;
  const uint32_t he_rate_bytes = he_mcs_cnt * 12u;
  const uint32_t total_bytes =
      kFixedBytes + (4u + legacy_cnt) + (4u + ht_bytes) + 24u + (4u + he_rate_bytes) + 12u;
  if (cap < total_bytes) return 0u;
  std::memset(out, 0, total_bytes);

  put32_at(out + 0u, (kTagPeerAssocComplete << 16) | (kFixedBytes - 4u));
  std::memcpy(out + 4u, mac.data(), 6u);
  put32_at(out + 12u, vdev_id);
  put32_at(out + 16u, spec.new_assoc ? 1u : 0u); /* peer_new_assoc */
  put32_at(out + 20u, spec.assoc_id ? spec.assoc_id : 1u);

  uint32_t pflags = kPeerFlagQos;
  if (spec.need_ptk_4_way) {
    pflags |= kPeerFlagNeedPtk4Way;
    /* Match ath12k wmi.c:2285: suppress WMI_PEER_AUTH on initial assoc when a 4-way
     * handshake is needed; WMI_PEER_AUTHORIZE(1) runs on PTK installation. */
    if (!spec.new_assoc) pflags |= kPeerFlagAuth;
  } else {
    pflags |= kPeerFlagAuth;
  }
  if (spec.need_gtk_2_way) pflags |= kPeerFlagNeedGtk2Way;
  if (spec.pmf) pflags |= kPeerFlagPmf;
  if (use_ht) pflags |= kPeerFlagHt;
  if (use_ht && spec.width_mhz >= 40u) pflags |= kPeerFlag40Mhz;
  if (use_ht && ((spec.ht_cap & 0x0001u) != 0u || use_vht ||
                 (use_he && (spec.he_phy[1] & 0x20u) != 0u))) {
    pflags |= kPeerFlagLdpc;
  }
  if (use_vht) pflags |= kPeerFlagVht;
  if (use_he) pflags |= kPeerFlagHe;
  if ((use_vht || use_he) && spec.is_5ghz && spec.width_mhz >= 80u) pflags |= kPeerFlag80Mhz;
  if (use_160) pflags |= kPeerFlag160Mhz;
  put32_at(out + 24u, pflags);
  put32_at(out + 28u, 0x0411u); /* ESS | SHORT_PREAMBLE | SHORT_SLOT_TIME */
  put32_at(out + 32u, 10u);     /* peer_listen_intval */

  uint32_t phy_mode = spec.is_5ghz ? kMode11a : kMode11g;
  if (use_he) {
    if (spec.is_5ghz) {
      if (use_160) phy_mode = kMode11axHe160;
      else if (spec.width_mhz >= 80u) phy_mode = kMode11axHe80;
      else if (spec.width_mhz >= 40u) phy_mode = kMode11axHe40;
      else phy_mode = kMode11axHe20;
    } else {
      phy_mode = (spec.width_mhz >= 40u) ? kMode11axHe40_2g : kMode11axHe20_2g;
    }
  } else if (use_vht) {
    if (use_160) phy_mode = kMode11acVht160;
    else if (spec.width_mhz >= 80u) phy_mode = kMode11acVht80;
    else if (spec.width_mhz >= 40u) phy_mode = kMode11acVht40;
    else phy_mode = kMode11acVht20;
  } else if (use_ht) {
    if (spec.is_5ghz) phy_mode = (spec.width_mhz >= 40u) ? kMode11naHt40 : kMode11naHt20;
    else phy_mode = (spec.width_mhz >= 40u) ? kMode11ngHt40 : kMode11ngHt20;
  }

  if (use_ht) {
    const uint32_t ht_cap = spec.ht_cap ? static_cast<uint32_t>(spec.ht_cap)
                                        : (spec.width_mhz >= 40u ? kHtCapVht80 : kHtCapSgi20);
    uint32_t max_mpdu = use_vht ? 0xFFFFFu : 0xFFFFu;
    if (use_he) {
      const uint32_t ampdu_exp = (spec.he_mac[3] >> 3) & 0x03u;
      if (ampdu_exp > 0u) {
        const uint32_t base_exp = use_vht ? 20u : 16u;
        max_mpdu = (1u << std::min<uint32_t>(base_exp + ampdu_exp, 23u)) - 1u;
      }
    }
    put32_at(out + 36u, ht_cap);
    put32_at(out + 40u, max_mpdu);
    put32_at(out + 44u, 0u);
    uint32_t rc = kRcHt | kRcSgi;
    if (nss >= 2u) rc |= kRcDs;
    if (spec.width_mhz >= 40u) rc |= kRcCw40;
    put32_at(out + 48u, rc);
    put32_at(out + 52u, nss);
    if (use_vht) {
      uint32_t vht_cap = spec.vht_cap ? spec.vht_cap : kVhtCapSgi80LdpcAmpdu7;
      if (!use_160) vht_cap &= ~0x0Cu; /* clear VHT 160/80+80 width bits when <=80 MHz */
      put32_at(out + 56u, vht_cap);
    }
    put32_at(out + 60u, phy_mode);
  } else {
    put32_at(out + 52u, 1u);
    put32_at(out + 60u, phy_mode);
  }
  put32_at(out + 72u, legacy_cnt);
  put32_at(out + 76u, ht_bytes);
  if (use_160) {
    /* ath12k mac.c:2543,2854: ATH12K_BW_NSS_MAP_ENABLE | RX_NSS_160MHZ(nss - 1). */
    put32_at(out + 80u, kBwNssMapEnable | ((nss > 0u ? (nss - 1u) : 0u) & 0x7u));
  }

  if (use_he) {
    /* Exact struct wmi_peer_assoc_complete_cmd HE offsets (ath12k wmi.h:4150):
     *   +84..123: peer_ppet (numss_m1, ru_info, ppet16_ppet8_ru3_ru0[8])
     *   +124: peer_he_cap_info (mac[0..3])
     *   +128: peer_he_ops (op_params & 0x00FFFFFF)
     *   +132..143: peer_he_cap_phy[0..2] (phy[0..10] zero-padded to 12 B)
     *   +144: peer_he_mcs (1 entry for <=80 MHz)
     *   +148: peer_he_cap_info_ext (mac[4..5] LE16 zero-extended) */
    if ((spec.he_phy[6] & 0x80u) != 0u && spec.he_ppe_len > 0u) {
      const uint32_t numss_m1 = spec.he_ppe[0] & 0x07u;
      const uint32_t ru_mask = (spec.he_ppe[0] >> 3) & 0x0Fu;
      put32_at(out + 84u, numss_m1);
      put32_at(out + 88u, ru_mask);
      uint32_t bit = 7u;
      for (uint32_t ss = 0u; ss <= numss_m1 && ss < 8u; ++ss) {
        uint32_t packed = 0u;
        for (uint32_t ru = 0u; ru < 4u; ++ru) {
          if ((ru_mask & (1u << ru)) == 0u) continue;
          uint32_t val = 0u;
          for (uint32_t b = 0u; b < 6u; ++b) {
            uint32_t bit_v = 0u;
            if ((bit / 8u) < spec.he_ppe_len) {
              bit_v = (spec.he_ppe[bit / 8u] >> (bit % 8u)) & 1u;
            }
            val = (val >> 1) | (bit_v << 5);
            ++bit;
          }
          packed |= (val << (ru * 6u));
        }
        put32_at(out + 92u + ss * 4u, packed);
      }
    }
    const uint32_t he_mac0 = static_cast<uint32_t>(spec.he_mac[0]) |
                             (static_cast<uint32_t>(spec.he_mac[1]) << 8) |
                             (static_cast<uint32_t>(spec.he_mac[2]) << 16) |
                             (static_cast<uint32_t>(spec.he_mac[3]) << 24);
    const uint32_t he_mac1 = static_cast<uint32_t>(spec.he_mac[4]) |
                             (static_cast<uint32_t>(spec.he_mac[5]) << 8);
    uint8_t phy12[12] = {};
    std::memcpy(phy12, spec.he_phy.data(), 11u);
    if (!use_160) phy12[0] &= static_cast<uint8_t>(~0x18u);
    if (spec.width_mhz < 40u) phy12[0] &= static_cast<uint8_t>(~0x06u);
    put32_at(out + 124u, he_mac0);
    put32_at(out + 128u, spec.he_op_params & 0x00FFFFFFu);
    put32_at(out + 132u, get32(phy12 + 0u));
    put32_at(out + 136u, get32(phy12 + 4u));
    put32_at(out + 140u, get32(phy12 + 8u));
    put32_at(out + 144u, he_mcs_cnt); /* 1 for <=80 MHz, 2 for 160 MHz */
    put32_at(out + 148u, he_mac1);
    put32_at(out + 152u, 0u);
  }

  uint8_t *p = out + kFixedBytes;
  if (spec.is_5ghz) {
    static const uint8_t kOfdm5g[8] = {12u, 18u, 24u, 36u, 48u, 72u, 96u, 108u};
    put32(p, (kTagArrayByte << 16) | 8u);
    std::memcpy(p, kOfdm5g, 8u);
    p += 8u;
  } else {
    static const uint8_t kRates2g[12] = {2u, 4u, 11u, 22u, 12u, 18u, 24u, 36u, 48u, 72u, 96u, 108u};
    put32(p, (kTagArrayByte << 16) | 12u);
    std::memcpy(p, kRates2g, 12u);
    p += 12u;
  }

  put32(p, (kTagArrayByte << 16) | ht_bytes);
  for (uint8_t mcs = 0; mcs < ht_bytes; ++mcs) put8(p, mcs);

  put32(p, (kTagVhtRateSet << 16) | 20u);
  if (use_vht) {
    const uint32_t mcs_map = (nss >= 2u) ? 0xFFFAu : 0xFFFEu;
    const uint32_t max_rate =
        use_160 ? (nss >= 2u ? 1733u : 867u)
                : ((spec.width_mhz >= 80u) ? (nss >= 2u ? 867u : 433u)
                                           : (spec.width_mhz >= 40u ? (nss >= 2u ? 400u : 200u)
                                                                    : (nss >= 2u ? 173u : 86u)));
    put32(p, max_rate);
    put32(p, mcs_map);
    put32(p, max_rate);
    put32(p, mcs_map | kVhtDisableMcs0To11);
    put32(p, 0xFFu);
  } else {
    p += 20u;
  }

  /* 1st ARRAY_STRUCT: WMI_TAG_HE_RATE_SET entries (ath12k wmi.c:2482). */
  put32(p, (kTagArrayStruct << 16) | he_rate_bytes);
  if (use_he) {
    put32(p, (kTagHeRateSet << 16) | 8u);
    put32(p, he_mcs_map);
    put32(p, he_mcs_map);
    if (he_mcs_cnt >= 2u) {
      put32(p, (kTagHeRateSet << 16) | 8u);
      put32(p, he_mcs160_map);
      put32(p, he_mcs160_map);
    }
  }
  put32(p, (kTagArrayStruct << 16) | 0u);
  put32(p, (kTagArrayStruct << 16) | 0u);
  put32(p, (kTagArrayStruct << 16) | 0u);
  return static_cast<uint32_t>(p - out);
}

void setup_reo_qdesc(void *vaddr, uint32_t tid, uint32_t ba_win_sz, uint16_t start_seq) {
  auto *b = static_cast<uint8_t *>(vaddr);
  const bool non_qos = (tid == kReoNonQosTid);
  const uint32_t total = kReoQdescSize + (non_qos ? 0u : 3u * kReoExtDescSize);
  std::memset(b, 0, total);
  put32_at(b + 0u, 4u | (8u << 4) | (0xDDBEEFu << 8)); /* REO_OWNED | QUEUE_DESC */
  put32_at(b + 4u, tid & 0xFFFFu);
  uint32_t win = ba_win_sz < 1u ? 1u : ba_win_sz;
  if (win == 1u && !non_qos) win = 2u;
  uint32_t info0 = 1u /* VLD */ | (1u << 1) /* ASSOC_LNK_DESC_COUNTER=1 */ |
                   (tid_to_ac(tid) << 5) | ((win - 1u) << 11) | (1u << 27) /* IGNORE_AMPDU_FLG */;
  if (win == 1u) info0 |= (1u << 8); /* RETRY */
  put32_at(b + 8u, info0);
  /* HAL_RX_REO_QUEUE_INFO1_SVLD = BIT(0), HAL_RX_REO_QUEUE_INFO1_SSN = GENMASK(12, 1). */
  put32_at(b + 12u, start_seq <= 0xFFFu ? ((static_cast<uint32_t>(start_seq) & 0xFFFu) << 1) : 0u);
  if (non_qos) return;
  static const uint32_t kMagics[3] = {0xADBEEFu, 0xBDBEEFu, 0xCDBEEFu};
  for (int i = 0; i < 3; ++i) {
    uint8_t *ext = b + kReoQdescSize + static_cast<size_t>(i) * kReoExtDescSize;
    put32_at(ext, 4u | (9u << 4) | (kMagics[i] << 8)); /* REO_OWNED | QUEUE_EXT_DESC */
  }
}

void build_hal_reo_update_rx_queue(uint8_t entry[48], uint64_t qdesc_pa, uint32_t ba_win_sz,
                                   uint16_t ssn) {
  /* Matches qwz_hal_reo_cmd_update_rx_queue (qwz.c:9055): preserves cmd_number at entry[8..9]. */
  const uint32_t cmd_num = get32(entry + 8u) & 0xFFFFu;
  std::memset(entry, 0, 48u);
  /* hal_tlv_64_hdr: TAG=HAL_REO_UPDATE_RX_REO_QUEUE(339) in bits[9:1], LEN=36 in bits[21:10]. */
  put32_at(entry + 0u, (339u << 1) | (36u << 10));
  put32_at(entry + 4u, 0u);
  put32_at(entry + 8u, cmd_num); /* STATUS_REQUIRED=0 so REO_STATUS ring never overflows */
  put32_at(entry + 12u, static_cast<uint32_t>(qdesc_pa));
  /* info0: QUEUE_ADDR_HI[7:0] | UPD_BA_WINDOW_SIZE(BIT 18) | UPD_SSN(BIT 26). */
  put32_at(entry + 16u, static_cast<uint32_t>((qdesc_pa >> 32) & 0xFFu) | (1u << 18) | (1u << 26));
  put32_at(entry + 20u, 0u);
  uint32_t win = ba_win_sz < 2u ? 2u : (ba_win_sz > 256u ? 256u : ba_win_sz);
  /* info2: BA_WINDOW_SIZE[9:0] = win-1, SSN[24:13] = ssn. */
  put32_at(entry + 24u, ((win - 1u) & 0x3FFu) | ((static_cast<uint32_t>(ssn) & 0xFFFu) << 13));
}

bool encode_nwifi_frame(std::span<const uint8_t> dot11, std::vector<uint8_t> &out) {
  if (dot11.size() < 24u) return false;
  if ((dot11[0] & 0x0Cu) != 0x08u) return false; /* data frame only */
  const bool is_qos = (dot11[0] & 0x80u) != 0u;
  if (!is_qos) {
    out.assign(dot11.begin(), dot11.end());
    return true;
  }
  const bool addr4 = (dot11[1] & 0x03u) == 0x03u;
  const size_t base_hdr = addr4 ? 30u : 24u;
  if (dot11.size() < base_hdr + 2u) return false;
  out.resize(dot11.size() - 2u);
  std::memcpy(out.data(), dot11.data(), base_hdr);
  out[0] &= static_cast<uint8_t>(~0x80u); /* clear FC0_SUBTYPE_QOS */
  std::memcpy(out.data() + base_hdr, dot11.data() + base_hdr + 2u,
              dot11.size() - base_hdr - 2u);
  return true;
}

bool encode_qos_data_frame(std::span<const uint8_t> dot11, std::vector<uint8_t> &out) {
  if (dot11.size() < 24u) return false;
  if ((dot11[0] & 0x0Cu) != 0x08u) return false; /* data frame only */
  if ((dot11[0] & 0x80u) != 0u) {
    out.assign(dot11.begin(), dot11.end());
    return true;
  }
  const bool addr4 = (dot11[1] & 0x03u) == 0x03u;
  const size_t base_hdr = addr4 ? 30u : 24u;
  if (dot11.size() < base_hdr) return false;
  out.resize(dot11.size() + 2u);
  std::memcpy(out.data(), dot11.data(), base_hdr);
  out[0] |= 0x80u; /* IEEE80211_FC0_SUBTYPE_QOS */
  out[base_hdr] = 0u;
  out[base_hdr + 1u] = 0u; /* TID 0 (AC_BE), normal ACK */
  std::memcpy(out.data() + base_hdr + 2u, dot11.data() + base_hdr, dot11.size() - base_hdr);
  return true;
}

void build_tcl_data_cmd(uint8_t out[32], const TclDataDesc &d) {
  put32_at(out + 0u, static_cast<uint32_t>(d.paddr));
  put32_at(out + 4u, static_cast<uint32_t>((d.paddr >> 32) & 0xFFu) |
                         ((static_cast<uint32_t>(d.rbm_id) & 0xFu) << 8) |
                         ((d.desc_id & 0xFFFFFu) << 12));
  put32_at(out + 8u, (0u << 1) /* HAL_TCL_DESC_TYPE_BUFFER = 0 */ |
                         ((static_cast<uint32_t>(d.bank_id) & 0x3Fu) << 2));
  put32_at(out + 12u, static_cast<uint32_t>(d.meta_data) << 16);
  put32_at(out + 16u, d.data_len & 0xFFFFu);
  put32_at(out + 20u, 1u /* TID_OVERWRITE */ |
                          ((static_cast<uint32_t>(d.tid) & 0xFu) << 4) |
                          ((static_cast<uint32_t>(d.lmac_id) & 0x3u) << 9) |
                          (static_cast<uint32_t>(d.vdev_id) << 24));
  put32_at(out + 24u, (d.ast_idx & 0xFFFFFu) | ((static_cast<uint32_t>(d.ast_hash) & 0xFu) << 20));
  put32_at(out + 28u, 0u);
}

uint32_t compute_tx_bank_config_ex(bool raw_encap, uint8_t hal_encrypt_type,
                                   bool sta_index_lookup) {
  /* HAL_TX_BANK_CONFIG: ENCAP(2:1), ENCRYPT(6:3), INDEX_LOOKUP_EN(9), ADDRX(10), VDEV_ID_CHECK_EN(14). */
  uint32_t cfg = (raw_encap ? 0u : (1u << 1)) |
                 ((static_cast<uint32_t>(hal_encrypt_type) & 0x0Fu) << 3) |
                 (sta_index_lookup ? (1u << 9) : 0u) |
                 (1u << 10) | (1u << 14);
  return cfg;
}

uint32_t compute_tx_bank_config(bool raw_encap, bool encrypt_open) {
  return compute_tx_bank_config_ex(raw_encap, encrypt_open ? 7u : 0u, false);
}

void QcaDpTxSession::program_tx_bank(PostReadyContext &ctx, uint32_t bank_id, uint32_t bank_cfg) {
  if (bank_id >= 8u) return;
  ctx.bus.write32(kBankCfgAddr + 4u * bank_id, bank_cfg);
  ctx.dma.barrier();
}

std::string format_tx_rate_stats(uint32_t rs) {
  if ((rs & 0x1u) == 0u) return "none";
  static const char *const kPkt[] = {"11a", "11b", "11n", "11ac", "11ax"};
  static const char *const kBw[] = {"20", "40", "80", "160"};
  const uint32_t bw = (rs >> 1) & 0x7u;
  const uint32_t pt = (rs >> 4) & 0xFu;
  const uint32_t stbc = (rs >> 8) & 1u;
  const uint32_t ldpc = (rs >> 9) & 1u;
  const uint32_t sgi = (rs >> 10) & 3u;
  const uint32_t mcs = (rs >> 12) & 0xFu;
  char b[64];
  std::snprintf(b, sizeof(b), "%s/%s/m%u%s%s%s",
                pt < 5u ? kPkt[pt] : "?", bw < 4u ? kBw[bw] : "?", mcs,
                sgi ? "/sgi" : "", ldpc ? "/ldpc" : "", stbc ? "/stbc" : "");
  return b;
}

bool parse_wbm_txcomp_entry(const uint8_t ent[32], WbmTxComp &tc) {
  tc = {};
  const uint32_t info1_addr = get32(ent + 4u);
  const uint32_t info0 = get32(ent + 8u);
  const uint32_t info1 = get32(ent + 12u);
  const uint32_t info2 = get32(ent + 16u);
  /* struct hal_wbm_release_ring (qwzreg.h:9686): rate_stats.info0 is at offset 20, VALID is BIT(0). */
  const uint32_t rate_info0 = get32(ent + 20u);
  tc.desc_id = (info1_addr >> 12) & 0xFFFFFu;
  tc.mac_id = static_cast<uint8_t>(tc.desc_id & 0x3u);
  tc.msdu_id = (tc.desc_id >> 2) & 0x1FFFFu;
  tc.rel_src = info0 & 0x7u;
  tc.tqm_reason = (info0 >> 13) & 0xFu;
  tc.tqm_sn = info1 & 0xFFFFFFu;
  tc.try_cnt = static_cast<uint8_t>((info1 >> 24) & 0x7Fu);
  tc.ack_rssi = static_cast<uint8_t>(info2 & 0xFFu);
  tc.first_msdu = static_cast<uint8_t>((info2 >> 8) & 1u);
  tc.last_msdu = static_cast<uint8_t>((info2 >> 9) & 1u);
  tc.rate_stats = (rate_info0 & 0x1u) ? rate_info0 : 0u;
  tc.ppdu_tsf = get32(ent + 24u);
  return true;
}

bool QcaDpTxSession::init(PostReadyContext &ctx, uint32_t vdev_id, uint32_t pdev_id,
                          const DpTxConfig &cfg, std::string &error, const LogFn &log) {
  if (!ctx.dp.find_ring(kTclRingId) || !ctx.dp.find_ring(kTxCompRingId)) {
    error = "TCL_DATA(24) or WBM2SW_TXCOMP(128) ring missing";
    return false;
  }
  _num_slots = kNumSlots;
  if (!ctx.dma.alloc(static_cast<size_t>(_num_slots) * kSlotBytes, 4096u, ctx.dma_limit, _tx_buf)) {
    _num_slots = kFallbackSlots;
    if (!ctx.dma.alloc(static_cast<size_t>(_num_slots) * kSlotBytes, 4096u, ctx.dma_limit,
                       _tx_buf)) {
      error = "DP TX DMA buffer pool alloc failed";
      return false;
    }
  }
  uint32_t off = 0u;
  for (uint32_t tid = 0; tid <= kReoNonQosTid; ++tid) {
    _qdesc_off[tid] = off;
    off += kReoQdescSize + (tid == kReoNonQosTid ? 0u : 3u * kReoExtDescSize);
  }
  _peer_qdesc_stride = off;
  const size_t qbytes =
      (static_cast<size_t>(kMaxPeers) * _peer_qdesc_stride + 4095u) & ~size_t(4095u);
  if (!ctx.dma.alloc(qbytes, 4096u, ctx.dma_limit, _reo_qdesc_buf)) {
    error = "DP REO queue desc alloc failed";
    return false;
  }
  std::memset(_tx_buf.cpu, 0, static_cast<size_t>(_num_slots) * kSlotBytes);
  std::memset(_reo_qdesc_buf.cpu, 0, qbytes);
  _xform_scratch.reserve(kSlotBytes);

  _cfg = cfg;
  _vdev_id = vdev_id;
  _pdev_id = pdev_id;
  _bank_id = 0u;
  const uint32_t bank_cfg = compute_tx_bank_config(_cfg.raw_encap, _cfg.encrypt_open);
  ctx.bus.write32(kBankCfgAddr + 4u * _bank_id, bank_cfg);
  ctx.dma.barrier();

  ctx.on_htt_t2h = [this, log](std::span<const uint8_t> body) { this->on_htt_event(body, log); };
  _inited = true;
  if (log) {
    char b[176];
    std::snprintf(b, sizeof(b),
                  "radio: dptx: ready (bank=%u cfg=0x%08X encap=%s enc=%s phy=%s qos=%s addba=%s "
                  "peers=%u slots=%u tcl=%u comp=%u)",
                  _bank_id, bank_cfg, _cfg.raw_encap ? "raw" : "nwifi",
                  _cfg.encrypt_open ? "open7" : "def0",
                  _cfg.force_11a ? "11a" : (_cfg.use_vht80 ? "vht80-2ss" : "ht20-2ss"),
                  _cfg.force_qos ? "on" : "off", _cfg.send_addba ? "on" : "off",
                  kMaxPeers, _num_slots, kTclRingId, kTxCompRingId);
    log(b);
  }
  return true;
}

int QcaDpTxSession::find_peer_idx(const std::array<uint8_t, 6> &mac) const {
  int failed_idx = -1;
  for (uint32_t i = 0u; i < kMaxPeers; ++i) {
    const PeerEntry &p = _peers[i];
    if (p.state == DpPeerState::Idle || p.mac != mac) continue;
    if (p.state == DpPeerState::Failed) {
      failed_idx = static_cast<int>(i);
    } else {
      return static_cast<int>(i);
    }
  }
  return failed_idx;
}

int QcaDpTxSession::find_ready_peer_idx(const std::array<uint8_t, 6> &mac) const {
  for (uint32_t i = 0u; i < kMaxPeers; ++i) {
    if (_peers[i].state == DpPeerState::Ready && !_peers[i].kickout && _peers[i].mac == mac) {
      return static_cast<int>(i);
    }
  }
  return -1;
}

bool QcaDpTxSession::ready_for(const std::array<uint8_t, 6> &dst_mac) const {
  return find_ready_peer_idx(dst_mac) >= 0;
}

DpPeerState QcaDpTxSession::state() const {
  DpPeerState best = DpPeerState::Idle;
  auto rank = [](DpPeerState st) -> int {
    switch (st) {
      case DpPeerState::Ready: return 7;
      case DpPeerState::WaitAuthorize: return 6;
      case DpPeerState::WaitAssocConf: return 5;
      case DpPeerState::WaitTidSetup: return 4;
      case DpPeerState::WaitDefaultRoute: return 3;
      case DpPeerState::WaitPeerMap: return 2;
      case DpPeerState::Deleting: return 1;
      default: return 0;
    }
  };
  for (const PeerEntry &p : _peers) {
    if (rank(p.state) > rank(best)) best = p.state;
  }
  return best;
}

uint32_t QcaDpTxSession::ready_peer_count() const {
  uint32_t n = 0u;
  for (const PeerEntry &p : _peers) {
    if (p.state == DpPeerState::Ready && !p.kickout) ++n;
  }
  return n;
}

bool QcaDpTxSession::next_host_addba_peer(std::array<uint8_t, 6> &mac_out) const {
  for (const PeerEntry &p : _peers) {
    if (p.state == DpPeerState::Ready && !p.kickout && !p.host_addba_sent) {
      mac_out = p.mac;
      return true;
    }
  }
  return false;
}

void QcaDpTxSession::mark_host_addba_sent(const std::array<uint8_t, 6> &mac) {
  const int idx = find_ready_peer_idx(mac);
  if (idx >= 0) _peers[static_cast<size_t>(idx)].host_addba_sent = true;
}

const std::array<uint8_t, 6> &QcaDpTxSession::peer_mac() const {
  static const std::array<uint8_t, 6> kZero{};
  for (const PeerEntry &p : _peers) {
    if (p.state == DpPeerState::Ready && !p.kickout) return p.mac;
  }
  for (const PeerEntry &p : _peers) {
    if (p.state != DpPeerState::Idle && p.state != DpPeerState::Failed) return p.mac;
  }
  return kZero;
}

void QcaDpTxSession::refresh_stats_peer_id() {
  for (const PeerEntry &p : _peers) {
    if (p.peer_mapped && p.peer_id != 0xFFFFu) {
      _stats.peer_id = p.peer_id;
      return;
    }
  }
  _stats.peer_id = 0xFFFFu;
}

void QcaDpTxSession::on_htt_event(std::span<const uint8_t> body, const LogFn &log) {
  HttpPeerMapEvent ev{};
  if (!parse_htt_peer_map(body, ev)) {
    if (_htt_fallback_cb) _htt_fallback_cb(body);
    return;
  }
  if (ev.vdev_id != _vdev_id) {
    if (_htt_fallback_cb) _htt_fallback_cb(body);
    return;
  }
  if (!ev.is_unmap) {
    for (uint32_t i = 0u; i < kMaxPeers; ++i) {
      PeerEntry &p = _peers[i];
      if (p.state == DpPeerState::WaitPeerMap && ev.vdev_id == _vdev_id && ev.mac == p.mac) {
        p.peer_id = ev.peer_id;
        p.hw_peer_id = ev.hw_peer_id;
        p.ast_hash = ev.ast_hash;
        p.peer_mapped = true;
        if (p.peer_gen == 0u) p.peer_gen = _next_peer_gen++;
        _stats.peer_id = ev.peer_id;
        if (log) {
          char b[144];
          std::snprintf(b, sizeof(b),
                        "radio: dptx: PEER_MAP %s peer_id=%u hw_peer_id=%u ast_hash=0x%X slot=%u",
                        mac_str(ev.mac).c_str(), ev.peer_id, ev.hw_peer_id, ev.ast_hash, i);
          log(b);
        }
        return;
      }
    }
  } else if (ev.peer_id != 0xFFFFu) {
    for (uint32_t i = 0u; i < kMaxPeers; ++i) {
      PeerEntry &p = _peers[i];
      if (p.peer_mapped && p.peer_id == ev.peer_id) {
        if (p.state == DpPeerState::Deleting) {
          emit(log, "radio: dptx: PEER_UNMAP peer_id=" + std::to_string(ev.peer_id) +
                        " slot=" + std::to_string(i));
          p.peer_mapped = false;
          p.peer_id = 0xFFFFu;
          if (p.fail_cooldown_until_ms > 0u) {
            p.state = DpPeerState::Failed;
          } else {
            p = PeerEntry{};
          }
        } else {
          emit(log, "radio: dptx: unexpected PEER_UNMAP " + mac_str(p.mac) +
                        " peer_id=" + std::to_string(ev.peer_id) +
                        " slot=" + std::to_string(i) + "; revoking peer for rebuild");
          ++_stats.peers_unexpected_unmap;
          ++_stats.peers_removed;
          p = PeerEntry{};
        }
        refresh_stats_peer_id();
        if (ready_peer_count() == 0u) {
          _have_ppdu_tsf = false;
          _cur_ampdu_run = 0u;
        }
        return;
      }
    }
  }
}

void QcaDpTxSession::on_wmi_event(uint32_t id, std::span<const uint8_t> body, const LogFn &log) {
  if (id == kWmiEvPeerAssocConf && body.size() >= 16u) {
    const uint32_t hdr = get32(body.data());
    if ((hdr >> 16) == kTagPeerAssocConf && (hdr & 0xFFFFu) >= 12u) {
      const uint32_t vdev = get32(body.data() + 4u);
      std::array<uint8_t, 6> mac{};
      std::memcpy(mac.data(), body.data() + 8u, 6u);
      for (PeerEntry &p : _peers) {
        if (p.state == DpPeerState::WaitAssocConf && vdev == _vdev_id && mac == p.mac) {
          p.assoc_conf = true;
          p.assoc_status = 0u;
          emit(log, "radio: dptx: PEER_ASSOC_CONF " + mac_str(mac));
          return;
        }
      }
    }
  } else if (id == kWmiEvPeerKickout && body.size() >= 10u) {
    /* wmi_peer_sta_kickout_event: +0 TLV hdr, +4 wmi_mac_addr (6 B + 2 B pad), +12 reason. */
    std::array<uint8_t, 6> mac{};
    std::memcpy(mac.data(), body.data() + 4u, 6u);
    for (PeerEntry &p : _peers) {
      if (p.state == DpPeerState::Ready && mac == p.mac) {
        p.kickout = true;
        emit(log, "radio: dptx: PEER_STA_KICKOUT " + mac_str(mac));
        return;
      }
    }
  } else if (((id >> 12) == 0x8u || (id >> 12) == 0x1Cu || (id >> 12) == 0x16u ||
              (id >> 12) == 0x20u) && log && _logged_wmi_extra < 24u) {
    ++_logged_wmi_extra;
    char bb[128];
    const uint32_t w0 = body.size() >= 4u ? get32(body.data()) : 0u;
    const uint32_t w1 = body.size() >= 8u ? get32(body.data() + 4u) : 0u;
    const uint32_t w2 = body.size() >= 12u ? get32(body.data() + 8u) : 0u;
    std::snprintf(bb, sizeof(bb), "radio: dptx: wmi-ev id=0x%X len=%zu w0=0x%X w1=0x%X w2=0x%X",
                  id, body.size(), w0, w1, w2);
    log(bb);
  }
}

bool QcaDpTxSession::ensure_peer(const std::array<uint8_t, 6> &dst_mac, uint64_t now_ms,
                                 const LogFn &log) {
  if (!_inited) return false;
  const int existing = find_peer_idx(dst_mac);
  if (existing >= 0) {
    PeerEntry &p = _peers[static_cast<size_t>(existing)];
    if (p.state == DpPeerState::Ready) {
      if (p.kickout) return false;
      p.last_tx_ms = now_ms;
      return true;
    }
    if (p.state == DpPeerState::Failed) {
      if (now_ms < p.fail_cooldown_until_ms) return false;
      p = PeerEntry{};
    } else {
      if (p.state != DpPeerState::Deleting) p.last_tx_ms = now_ms;
      return false;
    }
  }

  int free_idx = -1;
  for (uint32_t i = 0u; i < kMaxPeers; ++i) {
    if (_peers[i].state == DpPeerState::Idle) {
      free_idx = static_cast<int>(i);
      break;
    }
  }
  if (free_idx < 0) {
    for (uint32_t i = 0u; i < kMaxPeers; ++i) {
      if (_peers[i].state == DpPeerState::Failed) {
        free_idx = static_cast<int>(i);
        break;
      }
    }
  }
  if (free_idx >= 0) {
    PeerEntry &p = _peers[static_cast<size_t>(free_idx)];
    p = PeerEntry{};
    p.mac = dst_mac;
    p.peer_gen = _next_peer_gen++;
    p.state = DpPeerState::WaitPeerMap;
    p.state_ts_ms = 0u; /* 0 = PEER_CREATE not yet transmitted */
    p.last_tx_ms = now_ms;
    emit(log, "radio: dptx: starting peer setup for " + mac_str(dst_mac) +
                  " (slot=" + std::to_string(free_idx) + ")");
    return false;
  }

  /* All kMaxPeers slots are active: evict the least-recently-used idle Ready peer. */
  bool any_deleting = false;
  int evict_idx = -1;
  uint64_t oldest_tx = UINT64_MAX;
  for (uint32_t i = 0u; i < kMaxPeers; ++i) {
    const PeerEntry &p = _peers[i];
    if (p.state == DpPeerState::Deleting || p.kickout) {
      any_deleting = true;
      break;
    }
    if (p.state == DpPeerState::Ready && now_ms >= p.last_tx_ms &&
        now_ms - p.last_tx_ms >= kEvictIdleMs && p.last_tx_ms < oldest_tx) {
      oldest_tx = p.last_tx_ms;
      evict_idx = static_cast<int>(i);
    }
  }
  if (!any_deleting && evict_idx >= 0) {
    _peers[static_cast<size_t>(evict_idx)].kickout = true;
  }
  return false;
}

uint64_t QcaDpTxSession::active_peer_gen(const std::array<uint8_t, 6> &dst_mac) const {
  const int idx = find_peer_idx(dst_mac);
  if (idx < 0) return 0u;
  const PeerEntry &p = _peers[static_cast<size_t>(idx)];
  if (p.state == DpPeerState::Idle || p.state == DpPeerState::Deleting ||
      p.state == DpPeerState::Failed || p.kickout) {
    return 0u;
  }
  return p.peer_gen;
}

uint64_t QcaDpTxSession::ready_peer_gen(const std::array<uint8_t, 6> &dst_mac) const {
  const int idx = find_ready_peer_idx(dst_mac);
  return (idx >= 0) ? _peers[static_cast<size_t>(idx)].peer_gen : 0u;
}

uint64_t QcaDpTxSession::begin_rx_ba_req(const std::array<uint8_t, 6> &dst_mac, uint8_t tid,
                                         uint64_t now_ms, const LogFn &log) {
  if (tid >= 16u) return 0u;
  ensure_peer(dst_mac, now_ms, log);
  const int idx = find_peer_idx(dst_mac);
  if (idx < 0) return 0u;
  PeerEntry &p = _peers[static_cast<size_t>(idx)];
  if (p.state == DpPeerState::Idle || p.state == DpPeerState::Deleting ||
      p.state == DpPeerState::Failed || p.kickout) {
    return 0u;
  }
  p.rx_ba_seq[tid] = _next_rx_ba_seq++;
  return p.rx_ba_seq[tid];
}

uint64_t QcaDpTxSession::active_rx_ba_seq(const std::array<uint8_t, 6> &dst_mac,
                                          uint8_t tid) const {
  if (tid >= 16u) return 0u;
  const int idx = find_peer_idx(dst_mac);
  if (idx < 0) return 0u;
  const PeerEntry &p = _peers[static_cast<size_t>(idx)];
  if (p.state == DpPeerState::Idle || p.state == DpPeerState::Deleting ||
      p.state == DpPeerState::Failed || p.kickout) {
    return 0u;
  }
  return p.rx_ba_seq[tid];
}

bool QcaDpTxSession::start_delete_peer(PostReadyContext &ctx, uint32_t slot_idx, const char *why,
                                       uint64_t now_ms, const LogFn &log) {
  PeerEntry &p = _peers[slot_idx];
  const bool wait_unmap = p.peer_mapped && p.peer_id != 0xFFFFu;
  if (_cfg.peer_type == 2u && (p.tdls_peering_sent || p.tdls_connected_sent)) {
    uint8_t tbuf[104] = {};
    const uint32_t tlen = build_wmi_tdls_peer_update(tbuf, _vdev_id, p.mac, 2u /* TEARDOWN */);
    ctx.send_wmi(kWmiCmdTdlsPeerUpdate, tbuf, tlen, "TDLS_PEER_UPDATE(TEARDOWN)");
  }
  uint8_t buf[24] = {};
  const uint32_t len = build_wmi_peer_delete(buf, sizeof(buf), _vdev_id, p.mac);
  const bool sent = (len > 0u && ctx.send_wmi(kWmiCmdPeerDelete, buf, len, "PEER_DELETE(dp)"));
  if (sent) {
    ++_stats.peers_removed;
    emit(log, "radio: dptx: PEER_DELETE " + mac_str(p.mac) + " (" + why +
                  ", slot=" + std::to_string(slot_idx) + ")");
  }
  p.assoc_conf = false;
  p.kickout = false;
  p.ampdu_sent = false;
  p.tdls_peering_sent = false;
  p.tdls_connected_sent = false;
  p.addba_clear_sent = false;
  p.addba_sent = false;
  p.host_addba_sent = false;
  if (sent && wait_unmap) {
    p.state = DpPeerState::Deleting;
    p.state_ts_ms = now_ms;
  } else {
    p.peer_mapped = false;
    p.peer_id = 0xFFFFu;
    if (now_ms < p.fail_cooldown_until_ms) {
      p.state = DpPeerState::Failed;
    } else {
      p = PeerEntry{};
    }
    refresh_stats_peer_id();
  }
  if (ready_peer_count() == 0u) {
    _have_ppdu_tsf = false;
    _cur_ampdu_run = 0u;
  }
  return sent;
}

void QcaDpTxSession::tick_peer(PostReadyContext &ctx, uint32_t slot_idx, uint64_t now_ms,
                               bool is_5ghz, uint32_t &burst_sent, const LogFn &log) {
  PeerEntry &p = _peers[slot_idx];
  auto can_send = [&]() -> bool {
    if (burst_sent >= kMaxSetupWmiPerTick) return false;
    if (!ctx.wmi_credits) return true;
    const uint32_t c = ctx.wmi_credits();
    return (burst_sent == 0u) ? (c > 0u) : (c > 1u);
  };

  for (int step = 0; step < 8; ++step) {
    switch (p.state) {
      case DpPeerState::Idle:
        return;
      case DpPeerState::Failed:
        if (now_ms >= p.fail_cooldown_until_ms) {
          p = PeerEntry{};
        }
        return;
      case DpPeerState::WaitPeerMap: {
        if (p.state_ts_ms == 0u) {
          if (!can_send()) return;
          uint8_t buf[32] = {};
          const uint32_t len =
              build_wmi_peer_create(buf, sizeof(buf), _vdev_id, p.mac, _cfg.peer_type);
          if (len == 0u || !ctx.send_wmi(kWmiCmdPeerCreate, buf, len, "PEER_CREATE(dp)")) {
            emit(log, "radio: dptx: PEER_CREATE failed for " + mac_str(p.mac));
            p.fail_cooldown_until_ms = now_ms + kFailCooldownMs;
            p.state = DpPeerState::Failed;
            return;
          }
          ++burst_sent;
          p.state_ts_ms = now_ms;
          return;
        }
        if (p.peer_mapped) {
          p.state = DpPeerState::WaitDefaultRoute;
          p.state_ts_ms = now_ms;
          continue;
        }
        if (now_ms - p.state_ts_ms >= kWaitMapTimeoutMs) {
          emit(log, "radio: dptx: PEER_MAP timeout for " + mac_str(p.mac));
          p.fail_cooldown_until_ms = now_ms + kFailCooldownMs;
          start_delete_peer(ctx, slot_idx, "map timeout", now_ms, log);
        }
        return;
      }
      case DpPeerState::WaitDefaultRoute: {
        if (!can_send()) return;
        uint8_t buf[24] = {};
        const uint32_t reo_dest = _pdev_id + 1u; /* REO_DST ring 1 */
        const uint32_t val = kDpRxHashEnable | (reo_dest << 1);
        const uint32_t len = build_wmi_peer_set_param(buf, sizeof(buf), _vdev_id, p.mac,
                                                      kPeerParamDefaultRouting, val);
        if (len == 0u || !ctx.send_wmi(kWmiCmdPeerSetParam, buf, len, "PEER_DEFAULT_ROUTING")) {
          p.fail_cooldown_until_ms = now_ms + kFailCooldownMs;
          start_delete_peer(ctx, slot_idx, "default routing failed", now_ms, log);
          return;
        }
        ++burst_sent;
        /* Initialize all 17 REO queue descriptors for this peer slot with a single DMA barrier. */
        uint8_t *peer_qbase =
            _reo_qdesc_buf.cpu + static_cast<size_t>(slot_idx) * _peer_qdesc_stride;
        for (uint32_t tid = 0u; tid <= kReoNonQosTid; ++tid) {
          const uint32_t win = (tid == kReoNonQosTid) ? 1u : 2u;
          setup_reo_qdesc(peer_qbase + _qdesc_off[tid], tid, win);
        }
        ctx.dma.barrier();
        p.next_tid = 0u;
        p.state = DpPeerState::WaitTidSetup;
        p.state_ts_ms = now_ms;
        continue;
      }
      case DpPeerState::WaitTidSetup: {
        const uint64_t peer_qpa_base =
            _reo_qdesc_buf.pa + static_cast<uint64_t>(slot_idx) * _peer_qdesc_stride;
        while (p.next_tid <= kReoNonQosTid) {
          if (!can_send()) return;
          const uint32_t tid = p.next_tid;
          const uint32_t win = (tid == kReoNonQosTid) ? 1u : 2u;
          const uint64_t qpa = peer_qpa_base + _qdesc_off[tid];
          uint8_t buf[40] = {};
          const uint32_t len = build_wmi_peer_reorder_queue_setup(buf, sizeof(buf), _vdev_id,
                                                                  p.mac, tid, qpa, win);
          if (len == 0u || !ctx.send_wmi(kWmiCmdPeerReorderSetup, buf, len, "REORDER_Q_SETUP")) {
            p.fail_cooldown_until_ms = now_ms + kFailCooldownMs;
            start_delete_peer(ctx, slot_idx, "reo qsetup failed", now_ms, log);
            return;
          }
          ++p.next_tid;
          ++burst_sent;
        }
        if (_cfg.peer_type == 2u && !p.tdls_peering_sent) {
          if (!can_send()) return;
          uint8_t tbuf[104] = {};
          const uint32_t tlen =
              build_wmi_tdls_peer_update(tbuf, _vdev_id, p.mac, 0u /* PEERING */);
          if (!ctx.send_wmi(kWmiCmdTdlsPeerUpdate, tbuf, tlen, "TDLS_PEER_UPDATE(PEERING)")) {
            return;
          }
          p.tdls_peering_sent = true;
          ++burst_sent;
          emit(log, "radio: dptx: TDLS_PEER_UPDATE(PEERING) sent for " + mac_str(p.mac));
        }
        if (!can_send()) return;
        uint8_t abuf[320] = {};
        const bool use_ht20 = !_cfg.force_11a;
        const bool use_vht80 = use_ht20 && _cfg.use_vht80 && is_5ghz;
        const uint32_t aid = (_cfg.peer_type == 2u) ? (2u + slot_idx) : (1u + slot_idx);
        const uint32_t alen = build_wmi_peer_assoc_ht20(abuf, sizeof(abuf), _vdev_id, p.mac,
                                                        is_5ghz, aid, use_ht20, use_vht80);
        p.assoc_conf = false;
        if (alen == 0u || !ctx.send_wmi(kWmiCmdPeerAssoc, abuf, alen,
                                        use_vht80 ? "PEER_ASSOC(VHT80-2SS)"
                                                  : (use_ht20 ? "PEER_ASSOC(HT20-2SS)"
                                                              : "PEER_ASSOC(11A)"))) {
          p.fail_cooldown_until_ms = now_ms + kFailCooldownMs;
          start_delete_peer(ctx, slot_idx, "peer assoc send failed", now_ms, log);
          return;
        }
        ++burst_sent;
        p.state = DpPeerState::WaitAssocConf;
        p.state_ts_ms = now_ms;
        return;
      }
      case DpPeerState::WaitAssocConf: {
        if (p.assoc_conf) {
          p.state = DpPeerState::WaitAuthorize;
          p.state_ts_ms = now_ms;
          continue;
        }
        if (now_ms - p.state_ts_ms >= kWaitAssocTimeoutMs) {
          emit(log, "radio: dptx: PEER_ASSOC_CONF timeout for " + mac_str(p.mac));
          p.fail_cooldown_until_ms = now_ms + kFailCooldownMs;
          start_delete_peer(ctx, slot_idx, "assoc timeout", now_ms, log);
        }
        return;
      }
      case DpPeerState::WaitAuthorize: {
        if (!can_send()) return;
        uint8_t buf[24] = {};
        const uint32_t len = build_wmi_peer_set_param(buf, sizeof(buf), _vdev_id, p.mac,
                                                      kPeerParamAuthorize, 1u);
        if (len == 0u || !ctx.send_wmi(kWmiCmdPeerSetParam, buf, len, "PEER_AUTHORIZE(1)")) {
          p.fail_cooldown_until_ms = now_ms + kFailCooldownMs;
          start_delete_peer(ctx, slot_idx, "authorize failed", now_ms, log);
          return;
        }
        ++burst_sent;
        ++_stats.peers_added;
        p.last_tx_ms = now_ms;
        p.state = DpPeerState::Ready;
        emit(log, std::string("radio: dptx: peer READY (") +
                      (_cfg.force_11a ? "11A"
                                      : (_cfg.use_vht80 && is_5ghz ? "VHT80 2SS MCS0-9"
                                                                   : "HT20 2SS MCS0-15")) +
                      ") " + mac_str(p.mac) + " peer_id=" + std::to_string(p.peer_id) +
                      " slot=" + std::to_string(slot_idx));
        continue;
      }
      case DpPeerState::Ready: {
        const uint32_t del_need = (_cfg.peer_type == 2u) ? 2u : 1u;
        const bool can_delete = !ctx.wmi_credits || ctx.wmi_credits() >= del_need;
        if (p.kickout) {
          if (can_delete) {
            start_delete_peer(ctx, slot_idx, "kickout/switch", now_ms, log);
            burst_sent += del_need;
          }
          return;
        }
        if (_cfg.peer_type == 2u && !p.tdls_connected_sent && can_send()) {
          uint8_t tbuf[104] = {};
          const uint32_t tlen =
              build_wmi_tdls_peer_update(tbuf, _vdev_id, p.mac, 1u /* CONNECTED */);
          if (ctx.send_wmi(kWmiCmdTdlsPeerUpdate, tbuf, tlen, "TDLS_PEER_UPDATE(CONNECTED)")) {
            p.tdls_connected_sent = true;
            ++burst_sent;
            emit(log, "radio: dptx: TDLS_PEER_UPDATE(CONNECTED) sent for " + mac_str(p.mac));
          }
        }
        if ((_cfg.send_addba || _cfg.peer_ampdu) && !p.ampdu_sent && can_send()) {
          uint8_t pbuf[24] = {};
          const uint32_t plen = build_wmi_peer_set_param(pbuf, sizeof(pbuf), _vdev_id, p.mac,
                                                         kPeerParamAmpdu, 1u);
          if (plen > 0u && ctx.send_wmi(kWmiCmdPeerSetParam, pbuf, plen, "PEER_AMPDU(1)")) {
            p.ampdu_sent = true;
            ++burst_sent;
            emit(log, "radio: dptx: PEER_AMPDU=1 sent for " + mac_str(p.mac));
          }
        }
        if (_cfg.send_addba && !p.addba_clear_sent && can_send()) {
          /* wmi_unified.h:865: disable FW auto-ADDBA before host WMI_ADDBA_SEND. */
          uint8_t cbuf[16] = {};
          const uint32_t clen = build_wmi_addba_clear_resp(cbuf, _vdev_id, p.mac);
          if (ctx.send_wmi(kWmiCmdAddbaClearResp, cbuf, clen, "ADDBA_CLEAR_RESP")) {
            p.addba_clear_sent = true;
            ++burst_sent;
            emit(log, "radio: dptx: ADDBA_CLEAR_RESP sent for " + mac_str(p.mac));
          }
        }
        if (_cfg.send_addba && !p.addba_sent && can_send()) {
          uint8_t bbuf[24] = {};
          const uint32_t blen = build_wmi_addba_send(bbuf, _vdev_id, p.mac, 0u, 64u);
          if (ctx.send_wmi(kWmiCmdAddbaSend, bbuf, blen, "ADDBA_SEND(tid=0,win=64)")) {
            p.addba_sent = true;
            ++burst_sent;
            emit(log, "radio: dptx: ADDBA_SEND sent for " + mac_str(p.mac) + " tid=0 win=64");
          }
        }
        if (p.last_tx_ms > 0u && now_ms >= p.last_tx_ms &&
            now_ms - p.last_tx_ms >= kPeerIdleMs && can_delete) {
          start_delete_peer(ctx, slot_idx, "idle 120s", now_ms, log);
          burst_sent += del_need;
        }
        return;
      }
      case DpPeerState::Deleting: {
        if (!p.peer_mapped || now_ms - p.state_ts_ms >= kWaitUnmapTimeoutMs) {
          if (p.peer_mapped) {
            emit(log, "radio: dptx: PEER_UNMAP timeout for " + mac_str(p.mac));
          }
          p.peer_mapped = false;
          p.peer_id = 0xFFFFu;
          if (now_ms < p.fail_cooldown_until_ms) {
            p.state = DpPeerState::Failed;
          } else {
            p = PeerEntry{};
          }
          refresh_stats_peer_id();
        }
        return;
      }
      default:
        return;
    }
  }
}

void QcaDpTxSession::tick(PostReadyContext &ctx, uint64_t now_ms, bool is_5ghz, const LogFn &log) {
  if (!_inited) return;
  uint32_t burst_sent = 0u;
  for (uint32_t i = 0u; i < kMaxPeers; ++i) {
    if (_peers[i].state != DpPeerState::Idle) {
      tick_peer(ctx, i, now_ms, is_5ghz, burst_sent, log);
    }
  }
}

DpSubmitResult QcaDpTxSession::submit_ex(PostReadyContext &ctx, std::span<const uint8_t> dot11_frame,
                                         uint8_t retries, uint64_t first_ms, uint64_t now_ms,
                                         std::string &error, const LogFn &log) {
  if (!_inited || dot11_frame.size() < 24u || (dot11_frame[0] & 0x0Cu) != 0x08u) {
    error = "dptx invalid frame or not initialized";
    ++_stats.sub_err;
    ++_stats.sub_reject;
    return DpSubmitResult::Reject;
  }
  /* Validate framing and transformed length before checking transient ring/slot availability
   * so an unsendable frame is always classified Reject instead of wedging the queue as Busy. */
  std::span<const uint8_t> payload = dot11_frame;
  if (!_cfg.raw_encap) {
    /* Fast path: non-QoS 802.11 Data frames are already valid NATIVE_WIFI (zero copy). */
    if ((dot11_frame[0] & 0x80u) != 0u) {
      if (!encode_nwifi_frame(dot11_frame, _xform_scratch)) {
        error = "encode_nwifi_frame failed";
        ++_stats.sub_err;
        ++_stats.sub_reject;
        return DpSubmitResult::Reject;
      }
      payload = _xform_scratch;
    }
  } else if (_cfg.force_qos) {
    if (!encode_qos_data_frame(dot11_frame, _xform_scratch)) {
      error = "encode_qos_data_frame failed";
      ++_stats.sub_err;
      ++_stats.sub_reject;
      return DpSubmitResult::Reject;
    }
    payload = _xform_scratch;
  }
  if (payload.empty() || payload.size() > kSlotBytes) {
    error = "dptx payload size out of bounds";
    ++_stats.sub_err;
    ++_stats.sub_reject;
    return DpSubmitResult::Reject;
  }

  std::array<uint8_t, 6> dst{};
  std::memcpy(dst.data(), dot11_frame.data() + 4u, 6u);
  const int peer_idx = find_ready_peer_idx(dst);
  if (peer_idx < 0) {
    error = "dptx peer not ready";
    ++_stats.sub_busy;
    return DpSubmitResult::Busy;
  }
  PeerEntry &peer = _peers[static_cast<size_t>(peer_idx)];
  DpRing *tcl = ctx.dp.find_ring(kTclRingId);
  if (!tcl) {
    error = "TCL_DATA ring missing";
    ++_stats.sub_err;
    ++_stats.sub_reject;
    return DpSubmitResult::Reject;
  }
  const uint32_t words = tcl->entry_dw * tcl->nent;
  const uint32_t tp = *ctx.dp.rdp_slot(tcl->ring_id) % words;
  const uint32_t next_hp = (tcl->hp + tcl->entry_dw) % words;
  if (next_hp == tp) {
    error = "TCL_DATA ring full";
    ++_stats.sub_err;
    ++_stats.sub_busy;
    return DpSubmitResult::Busy;
  }
  uint32_t msdu_id = _cur;
  uint32_t scanned = 0u;
  while (scanned < _num_slots && _slots[msdu_id].busy) {
    msdu_id = (msdu_id + 1u) % _num_slots;
    ++scanned;
  }
  if (scanned >= _num_slots) {
    error = "dptx slots full";
    ++_stats.sub_busy;
    return DpSubmitResult::Busy;
  }
  uint8_t *va = _tx_buf.cpu + static_cast<size_t>(msdu_id) * kSlotBytes;
  const uint64_t pa = _tx_buf.pa + static_cast<uint64_t>(msdu_id) * kSlotBytes;
  std::memcpy(va, payload.data(), payload.size());

  TclDataDesc d{};
  d.paddr = pa;
  d.data_len = static_cast<uint32_t>(payload.size());
  d.desc_id = (_pdev_id & 0x3u) | (msdu_id << 2);
  d.rbm_id = kRbmSw0;
  d.bank_id = static_cast<uint8_t>(_bank_id);
  d.vdev_id = static_cast<uint8_t>(_vdev_id);
  d.lmac_id = 0u;
  d.tid = 0u; /* AC_BE / non-QoS 16&0xF=0 */
  d.meta_data = static_cast<uint16_t>(1u | (_vdev_id << 2) | (_pdev_id << 10));
  d.ast_hash = _cfg.use_ast_hash ? peer.ast_hash : 0u;
  d.ast_idx = 0u;

  uint8_t *ent = tcl->buf.cpu + static_cast<size_t>(tcl->hp) * 4u;
  build_tcl_data_cmd(ent, d);
  if (log && (_logged_sub < 10u || (_stats.sub >= 300u && _stats.sub < 312u))) {
    ++_logged_sub;
    char sb[240];
    std::snprintf(sb, sizeof(sb),
                  "  dp-tx[%llu]: t=%llu inf=%u s=%u r=%u len=%u | ",
                  static_cast<unsigned long long>(_stats.sub),
                  static_cast<unsigned long long>(now_ms % 100000ull), _stats.inflight,
                  msdu_id, retries, d.data_len);
    log(std::string(sb) + describe_awdl_data_frame(payload));
  }
  tcl->hp = next_hp;

  Slot &s = _slots[msdu_id];
  s.busy = true;
  s.vdev_id = static_cast<uint8_t>(_vdev_id);
  s.retries = retries;
  s.first_ms = first_ms;
  s.ts_ms = now_ms;
  s.orig.assign(dot11_frame.begin(), dot11_frame.end());
  _cur = (msdu_id + 1u) % _num_slots;
  peer.last_tx_ms = now_ms;
  ++_stats.sub;
  ++_stats.inflight;
  if (_stats.inflight > _stats.max_inflight) _stats.max_inflight = _stats.inflight;
  ++_pending_doorbell;
  return DpSubmitResult::Ok;
}

DpSubmitResult QcaDpTxSession::submit_vdev_frame(PostReadyContext &ctx, uint32_t vdev_id,
                                                 uint8_t bank_id, uint16_t ast_hash,
                                                 std::span<const uint8_t> dot11_frame,
                                                 uint64_t now_ms, std::string &error,
                                                 const LogFn &log, uint32_t ast_idx) {
  if (!_inited || dot11_frame.size() < 24u || (dot11_frame[0] & 0x0Cu) != 0x08u) {
    error = "dptx invalid STA frame or not initialized";
    return DpSubmitResult::Reject;
  }
  std::span<const uint8_t> payload = dot11_frame;
  if ((dot11_frame[0] & 0x80u) != 0u) {
    if (!encode_nwifi_frame(dot11_frame, _xform_scratch)) {
      error = "encode_nwifi_frame failed for STA";
      return DpSubmitResult::Reject;
    }
    payload = _xform_scratch;
  }
  if (payload.empty() || payload.size() > kSlotBytes) {
    error = "STA payload size out of bounds";
    return DpSubmitResult::Reject;
  }
  DpRing *tcl = ctx.dp.find_ring(kTclRingId);
  if (!tcl) {
    error = "TCL_DATA ring missing";
    return DpSubmitResult::Reject;
  }
  const uint32_t words = tcl->entry_dw * tcl->nent;
  const uint32_t tp = *ctx.dp.rdp_slot(tcl->ring_id) % words;
  const uint32_t next_hp = (tcl->hp + tcl->entry_dw) % words;
  if (next_hp == tp) {
    error = "TCL_DATA ring full";
    return DpSubmitResult::Busy;
  }
  uint32_t msdu_id = _cur;
  uint32_t scanned = 0u;
  while (scanned < _num_slots && _slots[msdu_id].busy) {
    msdu_id = (msdu_id + 1u) % _num_slots;
    ++scanned;
  }
  if (scanned >= _num_slots) {
    error = "dptx slots full";
    return DpSubmitResult::Busy;
  }
  uint8_t *va = _tx_buf.cpu + static_cast<size_t>(msdu_id) * kSlotBytes;
  const uint64_t pa = _tx_buf.pa + static_cast<uint64_t>(msdu_id) * kSlotBytes;
  std::memcpy(va, payload.data(), payload.size());

  TclDataDesc d{};
  d.paddr = pa;
  d.data_len = static_cast<uint32_t>(payload.size());
  d.desc_id = (_pdev_id & 0x3u) | (msdu_id << 2);
  d.rbm_id = kRbmSw0;
  d.bank_id = bank_id;
  d.vdev_id = static_cast<uint8_t>(vdev_id);
  d.lmac_id = 0u;
  d.tid = 0u;
  d.meta_data = static_cast<uint16_t>(1u | ((vdev_id & 0xFFu) << 2) | (_pdev_id << 10));
  d.ast_hash = ast_hash;
  d.ast_idx = ast_idx;

  uint8_t *ent = tcl->buf.cpu + static_cast<size_t>(tcl->hp) * 4u;
  build_tcl_data_cmd(ent, d);
  tcl->hp = next_hp;

  Slot &s = _slots[msdu_id];
  s.busy = true;
  s.vdev_id = static_cast<uint8_t>(vdev_id);
  s.retries = 0u;
  s.first_ms = now_ms;
  s.ts_ms = now_ms;
  s.orig.clear();
  _cur = (msdu_id + 1u) % _num_slots;
  ++_stats.inflight;
  if (_stats.inflight > _stats.max_inflight) _stats.max_inflight = _stats.inflight;
  ++_pending_doorbell;
  if (log && _logged_sub < 10u) {
    ++_logged_sub;
    const uint16_t et = (payload.size() >= 32u)
                            ? static_cast<uint16_t>((payload[30] << 8) | payload[31])
                            : 0u;
    char sb[176];
    std::snprintf(sb, sizeof(sb),
                  "  sta-dp-tx[%u]: vdev=%u bank=%u s=%u len=%u fc=0x%02X%02X et=0x%04X ast=%u/0x%X",
                  _logged_sub - 1u, vdev_id, bank_id, msdu_id, d.data_len, payload[1], payload[0],
                  et, ast_idx, ast_hash);
    log(sb);
  }
  return DpSubmitResult::Ok;
}

bool QcaDpTxSession::submit(PostReadyContext &ctx, std::span<const uint8_t> dot11_frame,
                            uint8_t retries, uint64_t first_ms, uint64_t now_ms,
                            std::string &error, const LogFn &log) {
  return submit_ex(ctx, dot11_frame, retries, first_ms, now_ms, error, log) == DpSubmitResult::Ok;
}

void QcaDpTxSession::flush_doorbell(PostReadyContext &ctx, bool force) {
  if (_pending_doorbell == 0u) return;
  if (!force && _coalesce_doorbell && _pending_doorbell < 24u) {
    const uint64_t now_us = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(
            std::chrono::steady_clock::now().time_since_epoch())
            .count());
    if (_last_tcl_flush_us > 0u && now_us >= _last_tcl_flush_us &&
        now_us - _last_tcl_flush_us < 250u) {
      return;
    }
    _last_tcl_flush_us = now_us;
  } else if (_coalesce_doorbell) {
    _last_tcl_flush_us = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(
            std::chrono::steady_clock::now().time_since_epoch())
            .count());
  }
  DpRing *tcl = ctx.dp.find_ring(kTclRingId);
  if (tcl) {
    ctx.dma.barrier();
    ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * tcl->shadow, tcl->hp);
  }
  _pending_doorbell = 0u;
}

void QcaDpTxSession::flush_comp_shadow(PostReadyContext &ctx) {
  if (!_inited || _comp_tp_pending == 0u) return;
  DpRing *comp = ctx.dp.find_ring(kTxCompRingId);
  if (comp) {
    ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * comp->shadow, comp->tp);
  }
  _comp_tp_pending = 0u;
  _comp_tp_flush_ms = ctx.bus.now_ms();
}

uint32_t QcaDpTxSession::poll_completions(PostReadyContext &ctx, const DpTxDoneFn &on_done,
                                          const LogFn &log) {
  if (!_inited) return 0u;
  DpRing *comp = ctx.dp.find_ring(kTxCompRingId);
  if (!comp) return 0u;
  const uint32_t words = comp->entry_dw * comp->nent;
  const uint32_t hp = *ctx.dp.rdp_slot(comp->ring_id) % words;
  const uint64_t now_c = (comp->tp != hp) ? ctx.bus.now_ms() : 0u;
  uint32_t processed = 0u;
  int budget = 1024;
  while (comp->tp != hp && budget-- > 0) {
    ++processed;
    const uint8_t *ent = comp->buf.cpu + static_cast<size_t>(comp->tp) * 4u;
    WbmTxComp tc{};
    parse_wbm_txcomp_entry(ent, tc);
    if (tc.msdu_id < _num_slots && _slots[tc.msdu_id].busy) {
      Slot &s = _slots[tc.msdu_id];
      /* TQM completions use rel_src==0 (TQM) with tqm_reason==0 (FRAME_ACKED);
       * STA FW-inspected frames (EAPOL, multicast/broadcast) return rel_src==3 (FW)
       * with HTT_TX_WBM_COMP_INFO0_STATUS==0 (OK) in the same bits [16:13]. Keep
       * AWDL vdev completions strictly on rel_src==0 so FW drops still retry. */
      const bool acked =
          ((tc.rel_src == 0u || (s.vdev_id != _vdev_id && tc.rel_src == 3u)) &&
           tc.tqm_reason == 0u);
      ++_stats.done;
      if (acked) {
        ++_stats.acked;
        if (tc.rel_src == 0u) {
          ++_stats.ampdu_frames;
          if (_have_ppdu_tsf && tc.ppdu_tsf == _last_ppdu_tsf) {
            ++_cur_ampdu_run;
          } else {
            _have_ppdu_tsf = true;
            _last_ppdu_tsf = tc.ppdu_tsf;
            ++_stats.ppdu_cnt;
            _cur_ampdu_run = 1u;
          }
          if (_cur_ampdu_run > _stats.max_ampdu) _stats.max_ampdu = _cur_ampdu_run;
        }
      } else if (tc.rel_src == 0u && tc.tqm_reason == 2u) {
        ++_stats.noack;
      } else {
        ++_stats.other;
      }
      if (tc.rate_stats != 0u) {
        _stats.last_rate = tc.rate_stats;
        const uint32_t mcs = (tc.rate_stats >> 12) & 0xFu;
        if (mcs < _stats.min_mcs) _stats.min_mcs = mcs;
        if (mcs > _stats.max_mcs) _stats.max_mcs = mcs;
      }
      const uint32_t age_ms = (now_c >= s.ts_ms) ? static_cast<uint32_t>(now_c - s.ts_ms) : 0u;
      const uint32_t dt_ms =
          (_last_done_ms > 0u && now_c >= _last_done_ms) ? static_cast<uint32_t>(now_c - _last_done_ms) : 0u;
      _last_done_ms = now_c;
      _stats.age_sum_ms += age_ms;
      if (age_ms > _stats.age_max_ms) _stats.age_max_ms = age_ms;
      ++_stats.age_cnt;
      const uint8_t retries = s.retries;
      const bool is_gap = (dt_ms >= 15u && _stats.done > 10u && _logged_gaps < 32u);
      if (log && is_gap) {
        ++_logged_gaps;
        char gb[160];
        std::snprintf(gb, sizeof(gb),
                      "  dp-gap[%llu]: t=%llu dt=%u age=%u inf=%u ack=%d rsn=%u try=%u rssi=%u rate=%s",
                      static_cast<unsigned long long>(_stats.done - 1u),
                      static_cast<unsigned long long>(now_c % 100000ull), dt_ms, age_ms,
                      _stats.inflight, acked ? 1 : 0, tc.tqm_reason, tc.try_cnt, tc.ack_rssi,
                      format_tx_rate_stats(tc.rate_stats).c_str());
        log(gb);
      }
      const bool bulk_sample = (_stats.done >= 300u && _stats.done < 340u);
      if (log && (_logged_done < 8u || bulk_sample ||
                  (tc.tqm_reason != 0u && tc.tqm_reason != 2u && _logged_other < 16u))) {
        ++_logged_done;
        if (tc.tqm_reason != 0u && tc.tqm_reason != 2u) ++_logged_other;
        char db[352];
        std::snprintf(db, sizeof(db),
                      "  dp-done[%llu]: t=%llu dt=%u age=%u inf=%u src=%u ack=%d rsn=%u try=%u "
                      "rssi=%u fl=%u%u sn=%u tsf=0x%08X rate=%s w2=0x%08X w3=0x%08X r=%u | ",
                      static_cast<unsigned long long>(_stats.done - 1u),
                      static_cast<unsigned long long>(now_c % 100000ull), dt_ms, age_ms,
                      _stats.inflight, tc.rel_src, acked ? 1 : 0, tc.tqm_reason, tc.try_cnt,
                      tc.ack_rssi, tc.first_msdu, tc.last_msdu, tc.tqm_sn, tc.ppdu_tsf,
                      format_tx_rate_stats(tc.rate_stats).c_str(), get32(ent + 8u),
                      get32(ent + 12u), retries);
        log(std::string(db) + describe_awdl_data_frame(s.orig));
      }
      const uint8_t slot_vdev = s.vdev_id;
      const uint64_t first_ms = s.first_ms;
      s.busy = false;
      if (_stats.inflight > 0u) --_stats.inflight;
      if (slot_vdev != _vdev_id) {
        if (_sta_tx_done_cb) _sta_tx_done_cb(acked, tc.tqm_reason, tc.rate_stats);
      } else if (on_done) {
        /* Pass span without moving out s.orig so slot capacity stays allocated across completions. */
        on_done(acked, tc.tqm_reason, tc.try_cnt, tc.rate_stats, retries, first_ms, s.orig);
      }
      s.orig.clear();
    }
    comp->tp = (comp->tp + comp->entry_dw) % words;
  }
  if (processed > 0u) {
    _comp_tp_pending += processed;
  }
  if (_comp_tp_pending > 0u) {
    const uint32_t thresh = std::min<uint32_t>(64u, std::max<uint32_t>(1u, comp->nent / 8u));
    const uint64_t now_f = (processed > 0u) ? now_c : ctx.bus.now_ms();
    if (_comp_tp_pending >= thresh || now_f > _comp_tp_flush_ms) {
      ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * comp->shadow, comp->tp);
      _comp_tp_pending = 0u;
      _comp_tp_flush_ms = now_f;
    }
  }
  return processed;
}

bool QcaDpTxSession::setup_rx_ba_tid_step(PostReadyContext &ctx,
                                          const std::array<uint8_t, 6> &peer_mac, uint8_t tid,
                                          uint16_t ba_win_sz, uint16_t ssn, bool &reo_done,
                                          bool &wmi_done, const LogFn &log) {
  if (!_inited || tid >= kReoNonQosTid) return false;
  const int slot_idx = find_ready_peer_idx(peer_mac);
  if (slot_idx < 0) return false;
  const uint32_t win = std::clamp<uint32_t>(ba_win_sz, 2u, 256u);
  const uint64_t qpa = _reo_qdesc_buf.pa +
                       static_cast<uint64_t>(slot_idx) * _peer_qdesc_stride + _qdesc_off[tid];
  if (!reo_done) {
    DpRing *reo = ctx.dp.find_ring(kReoCmdRingId);
    if (reo && reo->entry_dw == 12u) {
      const uint32_t words = reo->entry_dw * reo->nent;
      const uint32_t tp = *ctx.dp.rdp_slot(reo->ring_id) % words;
      const uint32_t next_hp = (reo->hp + reo->entry_dw) % words;
      if (next_hp != tp) {
        uint8_t *ent = reo->buf.cpu + static_cast<size_t>(reo->hp) * 4u;
        build_hal_reo_update_rx_queue(ent, qpa, win, ssn);
        ctx.dma.barrier();
        if (ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * reo->shadow, next_hp)) {
          reo->hp = next_hp;
          reo_done = true;
        }
      }
    }
    if (!reo_done) return false;
  }
  if (!wmi_done) {
    if (!ctx.wmi_credits || ctx.wmi_credits() > 0u) {
      uint8_t buf[40] = {};
      const uint32_t len = build_wmi_peer_reorder_queue_setup(buf, sizeof(buf), _vdev_id, peer_mac,
                                                              tid, qpa, win);
      if (len > 0u &&
          ctx.send_wmi(kWmiCmdPeerReorderSetup, buf, len, "REORDER_Q_SETUP(rx-ba)")) {
        wmi_done = true;
      }
    }
  }
  if (log && reo_done && wmi_done) {
    char rb[176];
    std::snprintf(rb, sizeof(rb),
                  "radio: dptx: rx-ba setup %s slot=%d tid=%u win=%u ssn=%u reo_cmd=1 wmi=1",
                  mac_str(peer_mac).c_str(), slot_idx, tid, win, ssn);
    log(rb);
  }
  return reo_done && wmi_done;
}

bool QcaDpTxSession::setup_rx_ba_tid(PostReadyContext &ctx, const std::array<uint8_t, 6> &peer_mac,
                                     uint8_t tid, uint16_t ba_win_sz, uint16_t ssn,
                                     const LogFn &log) {
  bool reo_done = false;
  bool wmi_done = false;
  return setup_rx_ba_tid_step(ctx, peer_mac, tid, ba_win_sz, ssn, reo_done, wmi_done, log);
}

uint32_t QcaDpTxSession::oldest_inflight_age_ms(uint64_t now_ms) const {
  if (!_inited || _stats.inflight == 0u) return 0u;
  uint32_t oldest = 0u;
  for (const Slot &s : _slots) {
    if (s.busy && now_ms >= s.ts_ms) {
      const uint32_t age = static_cast<uint32_t>(now_ms - s.ts_ms);
      if (age > oldest) oldest = age;
    }
  }
  return oldest;
}

bool QcaDpTxSession::reset_peer(PostReadyContext &ctx, const char *why, const LogFn &log,
                                const std::function<void()> &poll_wmi) {
  if (!_inited) return true;
  const uint64_t t0 = ctx.bus.now_ms();
  bool all_delete_sent = true;
  for (uint32_t i = 0u; i < kMaxPeers; ++i) {
    PeerEntry &p = _peers[i];
    p.fail_cooldown_until_ms = 0u;
    if (p.state == DpPeerState::WaitPeerMap || p.state == DpPeerState::WaitDefaultRoute ||
        p.state == DpPeerState::WaitTidSetup || p.state == DpPeerState::WaitAssocConf ||
        p.state == DpPeerState::WaitAuthorize || p.state == DpPeerState::Ready) {
      if (ctx.is_fw_crashed() || !start_delete_peer(ctx, i, why, t0, log)) {
        all_delete_sent = false;
      }
    }
  }
  auto any_deleting = [&]() -> bool {
    for (const PeerEntry &p : _peers) {
      if (p.state == DpPeerState::Deleting) return true;
    }
    return false;
  };
  while ((any_deleting() || _stats.inflight > 0u) && !ctx.is_fw_crashed() &&
         ctx.bus.now_ms() - t0 < 500u) {
    if (poll_wmi) {
      poll_wmi();
    } else {
      ctx.poll_ce([&](uint32_t id, std::span<const uint8_t> body) { on_wmi_event(id, body, log); });
    }
    poll_completions(ctx, {}, log);
    ctx.bus.sleep_ms(2u);
  }
  poll_completions(ctx, {}, log);
  const bool clean_drain =
      all_delete_sent && !any_deleting() && !ctx.is_fw_crashed() && (_stats.inflight == 0u);
  /* Busy DMA slots are NEVER forcibly reclaimed here: only real WBM completions free a slot.
   * Returning false tells callers to abort soft VDEV rebuild and perform a full HW reset. */
  for (PeerEntry &p : _peers) {
    p = PeerEntry{};
  }
  _stats.peer_id = 0xFFFFu;
  _have_ppdu_tsf = false;
  _cur_ampdu_run = 0u;
  return clean_drain;
}

void QcaDpTxSession::teardown(PostReadyContext &ctx, const LogFn &log,
                              const std::function<void()> &poll_wmi) {
  if (!_inited) return;
  reset_peer(ctx, "teardown", log, poll_wmi);
  ctx.on_htt_t2h = nullptr;
  _inited = false;
}

} // namespace qca
