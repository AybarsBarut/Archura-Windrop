// SPDX-License-Identifier: GPL-2.0-only
#include "qca_station.h"

#include <algorithm>
#include <cstdio>
#include <cstring>

namespace qca {

namespace {

constexpr uint32_t kWmiCmdVdevCreate = 0x5001u;
constexpr uint32_t kWmiCmdVdevDelete = 0x5002u;
constexpr uint32_t kWmiCmdVdevStart = 0x5003u;
constexpr uint32_t kWmiCmdVdevRestart = 0x5004u;
constexpr uint32_t kWmiCmdVdevUp = 0x5005u;
constexpr uint32_t kWmiCmdVdevStop = 0x5006u;
constexpr uint32_t kWmiCmdVdevDown = 0x5007u;
constexpr uint32_t kWmiCmdVdevSetParam = 0x5008u;
constexpr uint32_t kWmiCmdVdevInstallKey = 0x5009u;
constexpr uint32_t kWmiCmdVdevSetWmmParams = 0x500Du;
constexpr uint32_t kWmiCmdVdevSetCustomAggrSize = 0x5019u;
constexpr uint32_t kWmiCmdPeerCreate = 0x6001u;
constexpr uint32_t kWmiCmdPeerDelete = 0x6002u;
constexpr uint32_t kWmiCmdPeerSetParam = 0x6004u;
constexpr uint32_t kWmiCmdPeerAssoc = 0x6005u;
constexpr uint32_t kWmiCmdPeerReorderSetup = 0x6013u;
constexpr uint32_t kWmiCmdStaPowersaveMode = 0x9001u;
constexpr uint32_t kWmiCmdResmgrAdaptiveOcs = 0x21001u;
constexpr uint32_t kWmiCmdResmgrSetChanTimeQuota = 0x21002u;
constexpr uint32_t kWmiCmdResmgrSetChanLatency = 0x21003u;

constexpr uint32_t kWmiEvHwModeTransition = 0x4011u;
constexpr uint32_t kWmiEvVdevStartResp = 0x5001u;
constexpr uint32_t kWmiEvVdevStopped = 0x5002u;
constexpr uint32_t kWmiEvVdevInstallKeyComplete = 0x5003u;
constexpr uint32_t kWmiEvVdevDeleteResp = 0x5006u;
constexpr uint32_t kWmiEvPeerKickout = 0x6001u;
constexpr uint32_t kWmiEvPeerAssocConf = 0x6006u;
constexpr uint32_t kWmiEvPeerDeleteResp = 0x6007u;
constexpr uint32_t kWmiEvResmgrChanTimeQuotaChanged = 0x21001u;

constexpr uint32_t kWmiTagVdevStartResp = 0x28u;
constexpr uint32_t kWmiTagPeerAssocConf = 0x1B2u;

constexpr uint32_t kVdevParamBeaconInterval = 0x03u;
constexpr uint32_t kVdevParamDtimPeriod = 0x0Du;
constexpr uint32_t kVdevParamNss = 0x22u;
constexpr uint32_t kVdevParamTxEncapType = 0x30u;
constexpr uint32_t kVdevParamRoamFwOffload = 0x3Au;
constexpr uint32_t kVdevParamIsPowerCollapseAllowed = 0x43u;
constexpr uint32_t kVdevParamIsAwakeOnTxrxEnabled = 0x44u;
constexpr uint32_t kVdevParamMccRtsCtsProtection = 0x4Eu;
constexpr uint32_t kVdevParamRxDecapType = 0x5Bu;
constexpr uint32_t kVdevParamAmpduPerAc = 0x63u;
constexpr uint32_t kVdevParamBaMode = 0x7Eu;
constexpr uint32_t kVdevParamHeOps031 = 0x8003u;

constexpr uint32_t kMccWifiStaQuotaPct = 80u; /* WMI_MCC_MAX_CHANNEL_QUOTA */
constexpr uint32_t kMccBalancedStaQuotaPct = 50u;
constexpr uint32_t kMccAwdlStaQuotaPct = 20u; /* WMI_MCC_MIN_CHANNEL_QUOTA */
constexpr uint32_t kMccFastLatencyMs = 30u;   /* WMI_MCC_MIN_NON_ZERO_CHANNEL_LATENCY */
constexpr uint32_t kMccBalancedLatencyMs = 50u;
constexpr uint32_t kMccRelaxedLatencyMs = 100u; /* matches 100 TU AP beacon interval */

constexpr uint32_t kPeerParamAuthorize = 0x03u;
constexpr uint32_t kPeerParamDefaultRouting = 0x13u;

constexpr uint32_t kWmiCipherAesCcm = 4u;
constexpr uint32_t kWmiCipherAesGcm = 9u;
constexpr uint32_t kWmiKeyPairwise = 0u;
constexpr uint32_t kWmiKeyGroup = 1u;

constexpr uint8_t kHalEncryptCcmp128 = 6u;
constexpr uint8_t kHalEncryptOpen = 7u;
constexpr uint8_t kHalEncryptGcmp128 = 9u;
constexpr uint8_t kHalEncryptGcmp256 = 10u;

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

constexpr uint32_t kReoQdescSize = 128u;
constexpr uint32_t kReoExtDescSize = 128u;

inline uint32_t get32(const uint8_t *p) {
  return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
         (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
}

std::string mac_str(const std::array<uint8_t, 6> &m) {
  char b[20];
  std::snprintf(b, sizeof(b), "%02X:%02X:%02X:%02X:%02X:%02X", m[0], m[1], m[2], m[3], m[4], m[5]);
  return b;
}

void decode_started_phy_mode(uint32_t phy_mode, uint32_t &width_out, bool &ht_out, bool &vht_out,
                             bool &he_out) {
  switch (phy_mode) {
    case kMode11axHe160:
      width_out = 160u;
      ht_out = true;
      vht_out = true;
      he_out = true;
      return;
    case kMode11axHe80:
      width_out = 80u;
      ht_out = true;
      vht_out = true;
      he_out = true;
      return;
    case kMode11axHe40:
      width_out = 40u;
      ht_out = true;
      vht_out = true;
      he_out = true;
      return;
    case kMode11axHe20:
      width_out = 20u;
      ht_out = true;
      vht_out = true;
      he_out = true;
      return;
    case kMode11axHe40_2g:
      width_out = 40u;
      ht_out = true;
      vht_out = false;
      he_out = true;
      return;
    case kMode11axHe20_2g:
      width_out = 20u;
      ht_out = true;
      vht_out = false;
      he_out = true;
      return;
    case kMode11acVht160:
      width_out = 160u;
      ht_out = true;
      vht_out = true;
      he_out = false;
      return;
    case kMode11acVht80:
      width_out = 80u;
      ht_out = true;
      vht_out = true;
      he_out = false;
      return;
    case kMode11acVht40:
      width_out = 40u;
      ht_out = true;
      vht_out = true;
      he_out = false;
      return;
    case kMode11acVht20:
      width_out = 20u;
      ht_out = true;
      vht_out = true;
      he_out = false;
      return;
    case kMode11naHt40:
    case kMode11ngHt40:
      width_out = 40u;
      ht_out = true;
      vht_out = false;
      he_out = false;
      return;
    case kMode11naHt20:
    case kMode11ngHt20:
      width_out = 20u;
      ht_out = true;
      vht_out = false;
      he_out = false;
      return;
    default:
      width_out = 20u;
      ht_out = false;
      vht_out = false;
      he_out = false;
      return;
  }
}

} // namespace

bool map_rsn_cipher_wcn7850(sta_rsn::Pairwise suite, uint32_t &wmi_cipher_out,
                            uint8_t &hal_encrypt_type_out) {
  switch (suite) {
    case sta_rsn::Pairwise::Ccmp128:
      wmi_cipher_out = kWmiCipherAesCcm;
      hal_encrypt_type_out = kHalEncryptCcmp128;
      return true;
    case sta_rsn::Pairwise::Gcmp128:
      wmi_cipher_out = kWmiCipherAesGcm;
      hal_encrypt_type_out = kHalEncryptGcmp128;
      return true;
    case sta_rsn::Pairwise::Gcmp256:
      wmi_cipher_out = kWmiCipherAesGcm;
      hal_encrypt_type_out = kHalEncryptGcmp256;
      return true;
    default:
      return false;
  }
}

bool build_pmf_mgmt_tx_frame(std::span<const uint8_t> dot11, uint64_t pn,
                             std::vector<uint8_t> &out) {
  /* Matches ath12k IEEE80211_KEY_FLAG_GENERATE_IV_MGMT: insert the 8-byte CCMP/GCMP
   * header right after the 24-byte 802.11 management header; firmware encrypts and
   * appends the MIC in hardware. */
  if (dot11.size() < 24u || (dot11[0] & 0x0Cu) != 0x00u) return false;
  out.resize(dot11.size() + 8u);
  std::memcpy(out.data(), dot11.data(), 24u);
  out[1] |= 0x40u; /* IEEE80211_FC1_PROTECTED */
  uint8_t *iv = out.data() + 24u;
  iv[0] = static_cast<uint8_t>(pn & 0xFFu);
  iv[1] = static_cast<uint8_t>((pn >> 8) & 0xFFu);
  iv[2] = 0u;
  iv[3] = 0x20u; /* ExtIV = 1, KeyID = 0 (pairwise) */
  iv[4] = static_cast<uint8_t>((pn >> 16) & 0xFFu);
  iv[5] = static_cast<uint8_t>((pn >> 24) & 0xFFu);
  iv[6] = static_cast<uint8_t>((pn >> 32) & 0xFFu);
  iv[7] = static_cast<uint8_t>((pn >> 40) & 0xFFu);
  if (dot11.size() > 24u) {
    std::memcpy(out.data() + 32u, dot11.data() + 24u, dot11.size() - 24u);
  }
  return true;
}

bool convert_qca_rx_for_sta(const qca::RxFrame &in, uint16_t fallback_freq_mhz,
                            std::vector<uint8_t> &scratch, ::RxFrame &out) {
  if (in.dot11.size() < 24u) return false;
  const uint16_t freq = in.freq_mhz ? in.freq_mhz : fallback_freq_mhz;
  out = {};
  out.dbm = in.rssi_dbm ? in.rssi_dbm : static_cast<int8_t>(-127);
  out.channel = freq_mhz_to_channel(freq);
  out.rate_n_flags = in.rate_n_flags;

  if (in.source == RxFrameSource::WmiMgmt) {
    /* WCN7850 WMI_MGMT_RX delivers hardware-decrypted PMF frames with Protected bit
     * set and both the 8-byte IV header and trailing MIC intact (ath12k wmi.c:7701). */
    out.data = in.dot11.data();
    out.len = in.dot11.size();
    if (in.hw_decrypted && (in.dot11[1] & 0x40u) != 0u) {
      out.status = kStaRxDecDone | kStaRxMicOk;
      out.mic_stripped = false;
    }
    return true;
  }

  if (in.hw_decrypted && in.decap == 1u) {
    /* WCN7850 NATIVE_WIFI hardware decrypt strips both the 8-byte CCMP/GCMP IV header
     * and the trailing MIC; re-insert crypto_hdr after the 802.11 header so
     * WifiStation::handle_data() consumes it uniformly with Intel/MTK backends. */
    const uint32_t hlen = dot11_hdr_len(in.dot11.data());
    if (hlen < 24u || hlen > in.dot11.size()) return false;
    scratch.resize(in.dot11.size() + 8u);
    std::memcpy(scratch.data(), in.dot11.data(), hlen);
    scratch[1] |= 0x40u;
    std::memcpy(scratch.data() + hlen, in.crypto_hdr.data(), 8u);
    if (in.dot11.size() > hlen) {
      std::memcpy(scratch.data() + hlen + 8u, in.dot11.data() + hlen, in.dot11.size() - hlen);
    }
    out.data = scratch.data();
    out.len = scratch.size();
    out.status = kStaRxDecDone | kStaRxMicOk;
    out.mic_stripped = true;
    return true;
  }

  out.data = in.dot11.data();
  out.len = in.dot11.size();
  if (in.hw_decrypted) {
    out.status = kStaRxDecDone | kStaRxMicOk;
    out.mic_stripped = false;
  }
  return true;
}

QcaStation::QcaStation(PostReadyContext &ctx, QcaMonSession &mon, QcaDpTxSession &dptx, LogFn log)
    : _ctx(ctx), _mon(mon), _dptx(dptx), _log(std::move(log)) {
  _rx_scratch.reserve(2100u);
  _pmf_scratch.reserve(256u);
}

void QcaStation::log_msg(const std::string &msg) const {
  if (_log) _log(msg);
}

bool QcaStation::init(std::string &error) {
  if (_inited) return true;
  uint32_t off = 0u;
  for (uint32_t tid = 0u; tid <= kReoNonQosTid; ++tid) {
    _qdesc_off[tid] = off;
    off += kReoQdescSize + (tid == kReoNonQosTid ? 0u : 3u * kReoExtDescSize);
  }
  const size_t qbytes = (static_cast<size_t>(off) + 4095u) & ~size_t(4095u);
  if (!_ctx.dma.alloc(qbytes, 4096u, _ctx.dma_limit, _reo_qdesc_buf)) {
    error = "STA REO queue descriptor DMA alloc failed";
    return false;
  }
  std::memset(_reo_qdesc_buf.cpu, 0, qbytes);
  _inited = true;
  return true;
}

void QcaStation::on_wmi_event(uint32_t id, std::span<const uint8_t> body) {
  if (id == kWmiEvHwModeTransition && body.size() >= 12u) {
    _cur_hw_mode = get32(body.data() + 8u);
    return;
  }
  if (id == kWmiEvResmgrChanTimeQuotaChanged && body.size() >= 8u) {
    /* Log firmware-confirmed MCC quota changes for live telemetry. */
    char qb[128];
    const uint32_t nch = get32(body.data() + 4u);
    std::snprintf(qb, sizeof(qb), "radio: sta: FW RESMGR quota changed event (len=%zu nch=%u)",
                  body.size(), nch);
    log_msg(qb);
    return;
  }
  if (id == kWmiEvPeerKickout && body.size() >= 10u) {
    if (_associated && std::memcmp(body.data() + 4u, _bssid.data(), 6u) == 0) {
      const uint32_t reason = body.size() >= 16u ? get32(body.data() + 12u) : 0u;
      _kicked_out = true;
      log_msg("radio: sta: PEER_STA_KICKOUT from AP " + mac_str(_bssid) +
              " reason=" + std::to_string(reason));
    }
    return;
  }
  if (id == kWmiEvVdevInstallKeyComplete) {
    WmiInstallKeyComplete ev{};
    if (parse_wmi_install_key_complete(body, ev) && ev.vdev_id == kStaVdevId) {
      _install_key_status = ev.status;
      _install_key_resp = true;
    }
    return;
  }
  size_t off = 0u;
  while (off + 4u <= body.size()) {
    const uint32_t t = get32(body.data() + off);
    const uint32_t tag = t >> 16;
    const uint32_t len = t & 0xFFFFu;
    if (off + 4u + len > body.size()) break;
    const uint8_t *v = body.data() + off + 4u;
    if (id == kWmiEvVdevStartResp && tag == kWmiTagVdevStartResp && len >= 16u) {
      if (get32(v) == kStaVdevId) {
        _vdev_start_status = get32(v + 12u);
        _vdev_start_resp = true;
        return;
      }
    } else if (id == kWmiEvVdevStopped && len >= 4u) {
      if (get32(v) == kStaVdevId) {
        _vdev_stopped = true;
        return;
      }
    } else if (id == kWmiEvVdevDeleteResp && len >= 4u) {
      if (get32(v) == kStaVdevId) {
        _vdev_deleted = true;
        return;
      }
    } else if (id == kWmiEvPeerAssocConf && tag == kWmiTagPeerAssocConf && len >= 12u) {
      if (get32(v) == kStaVdevId && std::memcmp(v + 4u, _bssid.data(), 6u) == 0) {
        _peer_assoc_conf = true;
        return;
      }
    } else if (id == kWmiEvPeerDeleteResp && len >= 10u) {
      if (get32(v) == kStaVdevId && std::memcmp(v + 4u, _bssid.data(), 6u) == 0) {
        _peer_deleted = true;
        return;
      }
    }
    off += 4u + len;
  }
}

void QcaStation::on_htt_event(std::span<const uint8_t> body) {
  HttpPeerMapEvent ev{};
  if (!parse_htt_peer_map(body, ev) || ev.vdev_id != kStaVdevId) return;
  if (!ev.is_unmap) {
    if (ev.mac == _bssid) {
      _peer_id = ev.peer_id;
      _hw_peer_id = ev.hw_peer_id;
      _ast_hash = ev.ast_hash;
      _peer_mapped = true;
      char b[160];
      std::snprintf(b, sizeof(b),
                    "radio: sta: PEER_MAP %s peer_id=%u hw_peer_id=%u ast_hash=0x%X",
                    mac_str(ev.mac).c_str(), ev.peer_id, ev.hw_peer_id, ev.ast_hash);
      log_msg(b);
    }
  } else if (ev.peer_id != 0xFFFFu && ev.peer_id == _peer_id) {
    _peer_mapped = false;
    _peer_unmapped = true;
    log_msg("radio: sta: PEER_UNMAP peer_id=" + std::to_string(ev.peer_id));
  }
}

void QcaStation::on_tx_done(bool acked, uint32_t /*tqm_reason*/, uint32_t rate_stats) {
  if (acked) ++_stats.tx_acked;
  else ++_stats.tx_failed;
  if (rate_stats != 0u) _stats.last_tx_rate = rate_stats;
}

uint32_t QcaStation::effective_width_mhz() const {
  uint32_t w = 20u;
  bool ht = false, vht = false, he = false;
  decode_started_phy_mode(_started_phy_mode, w, ht, vht, he);
  return w;
}

bool QcaStation::prepare_rx(const qca::RxFrame &rf, ::RxFrame &out) {
  if (!convert_qca_rx_for_sta(rf, _freq_mhz, _rx_scratch, out)) return false;
  if (rf.source == RxFrameSource::WmiMgmt) ++_stats.rx_mgmt;
  else ++_stats.rx_data;
  if (rf.hw_decrypted) ++_stats.rx_hw_dec;
  return true;
}

bool QcaStation::send_vdev_param(uint32_t param_id, uint32_t value, const char *name) {
  uint8_t buf[16] = {};
  const uint32_t len = build_wmi_vdev_set_param(buf, kStaVdevId, param_id, value);
  return _ctx.send_wmi(kWmiCmdVdevSetParam, buf, len, name);
}

void QcaStation::poll_until(const volatile bool &flag, uint32_t timeout_ms) {
  const uint64_t t0 = _ctx.bus.now_ms();
  while (!flag && !_ctx.is_fw_crashed() && _ctx.bus.now_ms() - t0 < timeout_ms) {
    _mon.poll(_ctx, {}, _log);
    _dptx.poll_completions(_ctx, {}, _log);
    _ctx.bus.sleep_ms(2u);
  }
}

void QcaStation::choose_phy_mode(uint16_t freq_mhz, uint32_t &phy_mode_out,
                                 uint16_t &cf1_out) const {
  cf1_out = 0u;
  const bool is_5g = (freq_mhz >= 3000u);
  const bool use_he = _params.ht && _params.he && _params.ap_he.usable();
  if (is_5g) {
    if (use_he) {
      if (_params.width >= 160u && (_params.ap_he.phy[0] & sta_he::kPhy0Width160In5) != 0u) {
        const uint16_t c160 = vht160_center_freq_mhz(freq_mhz);
        if (c160 != 0u) {
          phy_mode_out = kMode11axHe160;
          cf1_out = c160;
          return;
        }
      }
      if (_params.width >= 80u) {
        const uint16_t c80 = vht80_center_freq_mhz(freq_mhz);
        if (c80 != 0u) {
          phy_mode_out = kMode11axHe80;
          cf1_out = c80;
          return;
        }
      }
      if (_params.width >= 40u) {
        const uint16_t c40 = ht40_center_freq_mhz(freq_mhz);
        if (c40 != 0u) {
          phy_mode_out = kMode11axHe40;
          cf1_out = c40;
          return;
        }
      }
      phy_mode_out = kMode11axHe20;
      return;
    }
    if (_params.ht && _params.vht) {
      if (_params.width >= 160u) {
        const uint16_t c160 = vht160_center_freq_mhz(freq_mhz);
        if (c160 != 0u) {
          phy_mode_out = kMode11acVht160;
          cf1_out = c160;
          return;
        }
      }
      if (_params.width >= 80u) {
        const uint16_t c80 = vht80_center_freq_mhz(freq_mhz);
        if (c80 != 0u) {
          phy_mode_out = kMode11acVht80;
          cf1_out = c80;
          return;
        }
      }
      if (_params.width >= 40u) {
        const uint16_t c40 = ht40_center_freq_mhz(freq_mhz);
        if (c40 != 0u) {
          phy_mode_out = kMode11acVht40;
          cf1_out = c40;
          return;
        }
      }
      phy_mode_out = kMode11acVht20;
      return;
    }
    if (_params.ht) {
      if (_params.width >= 40u) {
        const uint16_t c40 = ht40_center_freq_mhz(freq_mhz);
        if (c40 != 0u) {
          phy_mode_out = kMode11naHt40;
          cf1_out = c40;
          return;
        }
      }
      phy_mode_out = kMode11naHt20;
      return;
    }
    phy_mode_out = kMode11a;
    return;
  }
  if (use_he) {
    if (_params.width >= 40u) {
      const uint16_t c40 = ht40_center_freq_mhz(freq_mhz);
      if (c40 != 0u) {
        phy_mode_out = kMode11axHe40_2g;
        cf1_out = c40;
        return;
      }
    }
    phy_mode_out = kMode11axHe20_2g;
    return;
  }
  if (_params.ht) {
    if (_params.width >= 40u) {
      const uint16_t c40 = ht40_center_freq_mhz(freq_mhz);
      if (c40 != 0u) {
        phy_mode_out = kMode11ngHt40;
        cf1_out = c40;
        return;
      }
    }
    phy_mode_out = kMode11ngHt20;
    return;
  }
  phy_mode_out = kMode11g;
}

bool QcaStation::sta_join(const StaParams &p) {
  if (!_inited) {
    log_msg("radio: sta: cannot join before QcaStation::init()");
    return false;
  }
  if (_active || _vdev_created || _peer_created) {
    sta_leave();
  }
  const uint16_t freq = channel_to_freq_mhz(p.channel);
  if (freq == 0u) {
    log_msg("radio: sta: unsupported channel " + std::to_string(p.channel));
    return false;
  }
  _params = p;
  std::memcpy(_bssid.data(), p.bssid, 6u);
  std::memcpy(_own_mac.data(), p.addr, 6u);
  _freq_mhz = freq;
  _aid = 0u;
  _associated = false;
  _peer_authorized = false;
  _need_ptk_4_way = false;
  _need_gtk_2_way = false;
  _mfp = false;
  _pairwise_installed = false;
  _pairwise_hal_enc = kHalEncryptCcmp128;
  _mgmt_tx_pn = 0u;
  _pending_gtk = {};
  _peer_id = 0xFFFFu;
  _hw_peer_id = 0u;
  _ast_hash = 0u;
  _peer_mapped = false;
  _peer_unmapped = false;

  uint8_t vbuf[160] = {};
  const uint32_t tx_c = _ctx.wmi.caps.tx_chain_mask ? _ctx.wmi.caps.tx_chain_mask : 3u;
  const uint32_t rx_c = _ctx.wmi.caps.rx_chain_mask ? _ctx.wmi.caps.rx_chain_mask : 3u;
  const uint32_t vlen = build_wmi_vdev_create(vbuf, sizeof(vbuf), kStaVdevId, MonVdevType::Sta,
                                              _own_mac, 0u, tx_c, rx_c);
  if (vlen == 0u || !_ctx.send_wmi(kWmiCmdVdevCreate, vbuf, vlen, "VDEV_CREATE(sta)")) {
    log_msg("radio: sta: VDEV_CREATE(1) failed");
    return false;
  }
  _vdev_created = true;

  send_vdev_param(kVdevParamTxEncapType, 1u /* NATIVE_WIFI */, "VDEV_PARAM(sta TX_ENCAP)");
  send_vdev_param(kVdevParamRxDecapType, 1u /* NATIVE_WIFI */, "VDEV_PARAM(sta RX_DECAP)");
  send_vdev_param(kVdevParamNss, 2u, "VDEV_PARAM(sta NSS=2)");
  {
    uint8_t ps[12] = {};
    const uint32_t plen = build_wmi_sta_ps_mode(ps, kStaVdevId, 0u /* DISABLED */);
    _ctx.send_wmi(kWmiCmdStaPowersaveMode, ps, plen, "STA_PS_MODE(1, DISABLED)");
  }

  /* Create AP peer before VDEV_START (matching ath12k STA join flow). */
  {
    uint8_t pbuf[32] = {};
    const uint32_t plen =
        build_wmi_peer_create(pbuf, sizeof(pbuf), kStaVdevId, _bssid, 0u /* DEFAULT */);
    if (plen == 0u || !_ctx.send_wmi(kWmiCmdPeerCreate, pbuf, plen, "PEER_CREATE(sta-ap)")) {
      log_msg("radio: sta: PEER_CREATE(1) failed");
      sta_leave();
      return false;
    }
    _peer_created = true;
    poll_until(_peer_mapped, 2000u);
    if (!_peer_mapped) {
      log_msg("radio: sta: PEER_MAP timeout for AP " + mac_str(_bssid));
      sta_leave();
      return false;
    }
  }

  /* Configure default REO routing (REO_DST ring 1) and all 17 REO queue descriptors. */
  {
    uint8_t rbuf[24] = {};
    const uint32_t val = 1u /* DP_RX_HASH_ENABLE */ | (1u << 1) /* REO_DST ring 1 */;
    const uint32_t rlen = build_wmi_peer_set_param(rbuf, sizeof(rbuf), kStaVdevId, _bssid,
                                                   kPeerParamDefaultRouting, val);
    _ctx.send_wmi(kWmiCmdPeerSetParam, rbuf, rlen, "PEER_DEFAULT_ROUTING(sta)");
  }
  for (uint32_t tid = 0u; tid <= kReoNonQosTid; ++tid) {
    const uint32_t win = (tid == kReoNonQosTid) ? 1u : 2u;
    setup_reo_qdesc(_reo_qdesc_buf.cpu + _qdesc_off[tid], tid, win);
  }
  _ctx.dma.barrier();
  for (uint32_t tid = 0u; tid <= kReoNonQosTid; ++tid) {
    const uint32_t win = (tid == kReoNonQosTid) ? 1u : 2u;
    const uint64_t qpa = _reo_qdesc_buf.pa + _qdesc_off[tid];
    uint8_t qbuf[40] = {};
    const uint32_t qlen =
        build_wmi_peer_reorder_queue_setup(qbuf, sizeof(qbuf), kStaVdevId, _bssid, tid, qpa, win);
    /* Pace WMI credits if low so we never drop a REO queue setup command. */
    const uint64_t t_cred = _ctx.bus.now_ms();
    while (_ctx.wmi_credits && _ctx.wmi_credits() == 0u && !_ctx.is_fw_crashed() &&
           _ctx.bus.now_ms() - t_cred < 500u) {
      _mon.poll(_ctx, {}, _log);
      _ctx.bus.sleep_ms(1u);
    }
    if (qlen == 0u || !_ctx.send_wmi(kWmiCmdPeerReorderSetup, qbuf, qlen, "REORDER_Q_SETUP(sta)")) {
      log_msg("radio: sta: REORDER_Q_SETUP failed on tid=" + std::to_string(tid));
      sta_leave();
      return false;
    }
  }

  auto pace_wmi_credits = [&]() {
    const uint64_t t_cred = _ctx.bus.now_ms();
    while (_ctx.wmi_credits && _ctx.wmi_credits() == 0u && !_ctx.is_fw_crashed() &&
           _ctx.bus.now_ms() - t_cred < 500u) {
      _mon.poll(_ctx, {}, _log);
      _ctx.bus.sleep_ms(1u);
    }
  };

  /* Switch to a dual-5G HBS/SBS mode (e.g. mode 0x8) ONLY when firmware explicitly
   * reports that it splits the AWDL and STA frequencies onto separate >=5 GHz PHYs
   * (e.g. via sbs_lower_band_end_freq or disjoint per-PHY 5 GHz ranges). Otherwise stay
   * on 2G+5G DBS (e.g. mode 0x5) so the 2.4 GHz PHY remains available for scans. */
  if (!_ctx.hw_modes.empty()) {
    uint32_t hbs_cfg = 0u;
    const uint32_t hbs_mode =
        pick_dual_mac_hw_mode(_ctx.hw_modes, &hbs_cfg, _ctx.mac_phys, true);
    const bool want_dual_5g = hw_mode_splits_5g_freqs(
        _ctx.mac_phys, hbs_mode, _ctx.sbs_lower_band_end_freq, _mon.current_freq(), freq);
    uint32_t want_cfg = hbs_cfg;
    const uint32_t want_mode =
        want_dual_5g ? hbs_mode
                     : pick_dual_mac_hw_mode(_ctx.hw_modes, &want_cfg, _ctx.mac_phys, false);
    if (want_mode != _mon.active_hw_mode()) {
      pace_wmi_credits();
      char hb[128];
      std::snprintf(hb, sizeof(hb),
                    "radio: sta: switching HW mode 0x%X -> 0x%X (cfg=%u dual_5g=%d) for %u+%u MHz",
                    _mon.active_hw_mode(), want_mode, want_cfg, want_dual_5g ? 1 : 0,
                    _mon.current_freq(), freq);
      log_msg(hb);
      if (!_mon.set_hw_mode(_ctx, want_mode, _log)) {
        char fb[128];
        std::snprintf(fb, sizeof(fb),
                      "radio: sta: PDEV_SET_HW_MODE(0x%X) declined/timed out; continuing in current HW mode",
                      want_mode);
        log_msg(fb);
      }
    }
  }

  /* Start STA VDEV on the AP's channel (20 MHz initially; upgraded to 40/80 in sta_associated). */
  pace_wmi_credits();
  if (_ctx.is_fw_crashed()) {
    log_msg("radio: sta: firmware crashed before VDEV_START(1)" + _ctx.diag_suffix());
    _vdev_created = false;
    _peer_created = false;
    _active = false;
    return false;
  }
  log_msg("radio: sta: sending VDEV_START(1) ch=" + std::to_string(p.channel) + " (" +
          std::to_string(freq) + " MHz) mac=" + mac_str(_own_mac) +
          " bssid=" + mac_str(_bssid));
  const uint32_t init_mode = (freq < 3000u) ? kMode11ngHt20 : kMode11naHt20;
  const uint32_t slen =
      build_wmi_vdev_start(vbuf, sizeof(vbuf), kStaVdevId, freq, init_mode, false, 2u, 2u, 0u);
  _vdev_start_resp = false;
  _vdev_start_status = 0xFFFFFFFFu;
  if (slen == 0u || !_ctx.send_wmi(kWmiCmdVdevStart, vbuf, slen, "VDEV_START(sta)")) {
    log_msg("radio: sta: VDEV_START(1) send failed" + _ctx.diag_suffix());
    if (!_ctx.is_fw_crashed()) sta_leave();
    return false;
  }
  poll_until(_vdev_start_resp, 5000u);
  if (!_vdev_start_resp || _vdev_start_status != 0u) {
    log_msg("radio: sta: VDEV_START(1) failed (resp=" + std::to_string(_vdev_start_resp ? 1 : 0) +
            " status=" + std::to_string(_vdev_start_status) +
            " crashed=" + std::to_string(_ctx.is_fw_crashed() ? 1 : 0) + ")" +
            (_ctx.is_fw_crashed() ? _ctx.diag_suffix() : std::string()));
    /* Only tear down VDEV/peer if firmware replied cleanly; deleting while a VDEV_START
     * is still queued in firmware causes a fatal firmware assert on stale VDEV access. */
    if (_vdev_start_resp && !_ctx.is_fw_crashed()) sta_leave();
    return false;
  }
  _vdev_started = true;
  _started_phy_mode = init_mode;
  _started_cf1 = 0u;
  _active = true;

  /* Program dedicated STA clear TX bank (Bank 2) matching ath12k NATIVE_WIFI STA
   * config (ENCAP=NATIVE_WIFI, ENCRYPT=0, ADDRX=1, VDEV_ID_CHECK=1), isolated from
   * AWDL's Bank 0 (OPEN=7). */
  const uint32_t open_bank_cfg = compute_tx_bank_config_ex(false, 0u, false);
  _dptx.program_tx_bank(_ctx, kStaOpenBankId, open_bank_cfg);

  char msg[176];
  std::snprintf(msg, sizeof(msg),
                "radio: sta: vdev=1 started ch=%u (%u MHz) bssid=%s mac=%s peer_id=%u",
                p.channel, freq, mac_str(_bssid).c_str(), mac_str(_own_mac).c_str(), _peer_id);
  log_msg(msg);
  return true;
}

bool QcaStation::send_peer_assoc(bool new_assoc) {
  uint32_t eff_width = 20u;
  bool eff_ht = false, eff_vht = false, eff_he = false;
  decode_started_phy_mode(_started_phy_mode, eff_width, eff_ht, eff_vht, eff_he);

  StaPeerAssocSpec spec{};
  spec.is_5ghz = (_freq_mhz >= 3000u);
  spec.new_assoc = new_assoc;
  spec.assoc_id = _aid ? _aid : 1u;
  spec.width_mhz = eff_width;
  spec.ht = _params.ht && eff_ht;
  spec.vht = _params.vht && spec.is_5ghz && eff_vht;
  spec.mimo_2ss = _params.mimo;
  spec.pmf = _mfp;
  spec.need_ptk_4_way = _need_ptk_4_way;
  spec.need_gtk_2_way = _need_gtk_2_way;
  spec.ht_cap = _params.ap_ht_cap;
  if (eff_width < 40u) spec.ht_cap &= static_cast<uint16_t>(~0x0002u);
  spec.vht_cap = _params.ap_vht_cap;
  if (eff_width < 160u) spec.vht_cap &= ~0x0Cu; /* clear VHT 160/80+80 width bits */
  spec.vht_rx_mcs = _params.ap_vht_mcs;
  spec.he = _params.he && _params.ap_he.usable() && eff_he;
  if (spec.he) {
    std::memcpy(spec.he_mac.data(), _params.ap_he.mac, 6u);
    std::memcpy(spec.he_phy.data(), _params.ap_he.phy, 11u);
    if (eff_width < 160u) spec.he_phy[0] &= static_cast<uint8_t>(~0x18u);
    if (eff_width < 40u) spec.he_phy[0] &= static_cast<uint8_t>(~0x06u);
    spec.he_rx_mcs80 = _params.ap_he.rx_mcs80;
    spec.he_rx_mcs160 = (eff_width >= 160u) ? _params.ap_he.rx_mcs160 : 0xFFFFu;
    spec.he_op_params = _params.ap_he.op_params;
    spec.he_ppe_len = std::min<uint8_t>(_params.ap_he.ppe_len, 25u);
    if (spec.he_ppe_len > 0u) {
      std::memcpy(spec.he_ppe.data(), _params.ap_he.ppe, spec.he_ppe_len);
    }
  }

  uint8_t abuf[448] = {};
  const uint32_t alen = build_wmi_peer_assoc_sta(abuf, sizeof(abuf), kStaVdevId, _bssid, spec);
  if (alen == 0u) return false;
  _peer_assoc_conf = false;
  if (!_ctx.send_wmi(kWmiCmdPeerAssoc, abuf, alen,
                     new_assoc ? "PEER_ASSOC(sta)" : "PEER_ASSOC(sta-update)")) {
    return false;
  }
  poll_until(_peer_assoc_conf, 2000u);
  return _peer_assoc_conf;
}

bool QcaStation::sta_associated(uint16_t aid, uint8_t dtim_period) {
  if (!_active || !_vdev_started) return false;
  _aid = static_cast<uint16_t>(aid & 0x3FFFu);
  if (_aid == 0u) _aid = 1u;

  /* Upgrade STA VDEV channel bandwidth/mode (HT40 / VHT / HE) if association agreed higher. */
  const bool use_he = _params.ht && _params.he && _params.ap_he.usable();
  const uint32_t he_ops = use_he ? _params.ap_he.op_params : 0u;
  const uint32_t nss = (_params.ht && _params.mimo) ? 2u : 1u;
  auto try_vdev_restart = [&](uint32_t mode, uint16_t cf1, const char *tag) -> bool {
    uint8_t vbuf[160] = {};
    const uint32_t slen = build_wmi_vdev_start(vbuf, sizeof(vbuf), kStaVdevId, _freq_mhz,
                                               mode, false, nss, nss, cf1, false, he_ops);
    _vdev_start_resp = false;
    _vdev_start_status = 0xFFFFFFFFu;
    if (slen == 0u || !_ctx.send_wmi(kWmiCmdVdevRestart, vbuf, slen, tag)) return false;
    poll_until(_vdev_start_resp, 2000u);
    if (_vdev_start_resp && _vdev_start_status == 0u) {
      _started_phy_mode = mode;
      _started_cf1 = cf1;
      return true;
    }
    return false;
  };
  uint32_t want_mode = _started_phy_mode;
  uint16_t want_cf1 = _started_cf1;
  choose_phy_mode(_freq_mhz, want_mode, want_cf1);
  if (want_mode != _started_phy_mode || want_cf1 != _started_cf1) {
    if (!try_vdev_restart(want_mode, want_cf1, "VDEV_RESTART(sta-bw)")) {
      bool fell_back = false;
      if (want_mode == kMode11axHe160 || want_mode == kMode11acVht160) {
        const uint16_t fb_cf1 = vht80_center_freq_mhz(_freq_mhz);
        const uint32_t fb_mode =
            (want_mode == kMode11axHe160) ? kMode11axHe80 : kMode11acVht80;
        if (fb_cf1 != 0u &&
            try_vdev_restart(fb_mode, fb_cf1, "VDEV_RESTART(sta-bw80-fallback)")) {
          fell_back = true;
          log_msg("radio: sta: 160 MHz restart declined; fell back cleanly to 80 MHz");
        }
      }
      if (!fell_back) {
        log_msg("radio: sta: VDEV_RESTART width upgrade status=" +
                std::to_string(_vdev_start_status) + "; staying on initial width");
      }
    }
  }

  uint32_t eff_width = 20u;
  bool eff_ht = false, eff_vht = false, eff_he = false;
  decode_started_phy_mode(_started_phy_mode, eff_width, eff_ht, eff_vht, eff_he);
  const bool peer_he = use_he && eff_he;

  send_vdev_param(kVdevParamBeaconInterval, _params.beacon_int ? _params.beacon_int : 100u,
                  "VDEV_PARAM(sta BCN_INT)");
  send_vdev_param(kVdevParamDtimPeriod, dtim_period ? dtim_period : 1u,
                  "VDEV_PARAM(sta DTIM_PERIOD)");

  if (!send_peer_assoc(true)) {
    log_msg("radio: sta: PEER_ASSOC_CONF timeout/failed for AP " + mac_str(_bssid));
    return false;
  }

  uint8_t ubuf[40] = {};
  const uint32_t ulen = build_wmi_vdev_up(ubuf, kStaVdevId, _aid, _bssid);
  if (!_ctx.send_wmi(kWmiCmdVdevUp, ubuf, ulen, "VDEV_UP(sta)")) {
    log_msg("radio: sta: VDEV_UP(1) failed");
    return false;
  }
  _vdev_up = true;

  /* Post-UP tuning: WMM EDCA, BA window 256, A-MPDU all ACs, PS disabled, authorize peer
   * (WifiStation enforces 802.1X/RSN port control on host so EAPOL flows immediately). */
  {
    uint8_t wmm[124] = {};
    const uint32_t wlen = build_wmi_vdev_set_wmm_params(wmm, kStaVdevId);
    _ctx.send_wmi(kWmiCmdVdevSetWmmParams, wmm, wlen, "VDEV_SET_WMM_PARAMS(sta)");
  }
  send_vdev_param(kVdevParamBaMode, 3u /* 256 */, "VDEV_PARAM(sta BA_MODE=256)");
  if (peer_he && he_ops != 0u) {
    send_vdev_param(kVdevParamHeOps031, he_ops, "VDEV_PARAM(sta HEOPS_0_31)");
  }
  send_vdev_param(kVdevParamAmpduPerAc, 0xFu, "VDEV_PARAM(sta AMPDU_PER_AC)");
  const uint32_t aggr_sz = peer_he ? 256u : 64u;
  {
    uint8_t cbuf[20] = {};
    const uint32_t clen = build_wmi_vdev_set_custom_aggr_size(cbuf, kStaVdevId, aggr_sz, aggr_sz, 0u);
    _ctx.send_wmi(kWmiCmdVdevSetCustomAggrSize, cbuf, clen, "VDEV_CUSTOM_AGGR(sta)");
  }
  {
    uint8_t ps[12] = {};
    const uint32_t plen = build_wmi_sta_ps_mode(ps, kStaVdevId, 0u /* DISABLED */);
    _ctx.send_wmi(kWmiCmdStaPowersaveMode, ps, plen, "STA_PS_MODE(1, post-UP)");
  }
  send_vdev_param(kVdevParamRoamFwOffload, 0u, "VDEV_PARAM(sta ROAM_OFFLOAD=0)");
  send_vdev_param(kVdevParamIsPowerCollapseAllowed, 0u, "VDEV_PARAM(sta POWER_COLLAPSE=0)");
  send_vdev_param(kVdevParamIsAwakeOnTxrxEnabled, 1u, "VDEV_PARAM(sta AWAKE_ON_TXRX=1)");
  /* Match Linux ath12k (mac.c:4193, 7266): do NOT authorize the AP peer before
   * the 4-way handshake completes; WMI_PEER_AUTHORIZE(1) is sent after PTK install
   * (or right before the first non-EAPOL data frame on Open networks). */

  _associated = true;
  _kicked_out = false;
  apply_mcc_policy(_mcc_priority, true);
  char msg[224];
  std::snprintf(msg, sizeof(msg),
                "radio: sta: associated vdev=1 aid=%u dtim=%u freq=%u cf1=%u mode=%u width=%u "
                "ht=%d vht=%d he=%d mimo=%d color=%u aggr=%u mcc=%s",
                _aid, dtim_period, _freq_mhz, _started_cf1 ? _started_cf1 : _freq_mhz,
                _started_phy_mode, eff_width, (_params.ht && eff_ht) ? 1 : 0,
                (_params.vht && eff_vht) ? 1 : 0, peer_he ? 1 : 0, _params.mimo ? 1 : 0,
                peer_he ? static_cast<unsigned>(_params.ap_he.bss_color()) : 0u, aggr_sz,
                _mcc_active ? (std::to_string(_mcc_sta_quota) + "/" +
                               std::to_string(100u - _mcc_sta_quota)).c_str()
                            : "none");
  log_msg(msg);
  return true;
}

bool QcaStation::take_kickout() {
  if (!_kicked_out) return false;
  _kicked_out = false;
  return true;
}

void QcaStation::apply_mcc_policy(MccPriority prio, bool initial) {
  const uint16_t awdl_freq = _mon.current_freq();
  const bool same_band_5g_mcc =
      _associated && _vdev_up && _freq_mhz >= 5000u && awdl_freq >= 5000u &&
      _freq_mhz != awdl_freq &&
      !hw_mode_splits_5g_freqs(_ctx.mac_phys, _mon.active_hw_mode(), _ctx.sbs_lower_band_end_freq,
                               awdl_freq, _freq_mhz);
  if (!same_band_5g_mcc) {
    _mcc_active = false;
    _mcc_sta_quota = 50u;
    _mcc_awdl_freq = 0u;
    return;
  }
  uint32_t want_quota = kMccWifiStaQuotaPct;
  uint32_t sta_lat_ms = kMccFastLatencyMs;
  uint32_t awdl_lat_ms = kMccRelaxedLatencyMs;
  if (prio == MccPriority::Balanced) {
    want_quota = kMccBalancedStaQuotaPct;
    sta_lat_ms = kMccBalancedLatencyMs;
    awdl_lat_ms = kMccBalancedLatencyMs;
  } else if (prio == MccPriority::Awdl) {
    want_quota = kMccAwdlStaQuotaPct;
    sta_lat_ms = kMccRelaxedLatencyMs;
    awdl_lat_ms = kMccFastLatencyMs;
  }
  if (!initial && _mcc_active && _mcc_sta_quota == want_quota && _mcc_awdl_freq == awdl_freq) {
    return;
  }
  if (initial || !_mcc_active) {
    send_vdev_param(kVdevParamMccRtsCtsProtection, 1u, "VDEV_PARAM(sta MCC_RTSCTS=1)");
    uint8_t ocs[12] = {};
    build_wmi_resmgr_adaptive_ocs(ocs, 0u, true);
    _ctx.send_wmi(kWmiCmdResmgrAdaptiveOcs, ocs, sizeof(ocs), "RESMGR_ADAPTIVE_OCS(1)");
  }
  uint8_t lat[28] = {};
  build_wmi_resmgr_set_chan_latency2(lat, _freq_mhz, sta_lat_ms, awdl_freq, awdl_lat_ms);
  _ctx.send_wmi(kWmiCmdResmgrSetChanLatency, lat, sizeof(lat), "RESMGR_SET_CHAN_LATENCY(mcc)");
  uint8_t qbuf[28] = {};
  build_wmi_resmgr_set_chan_time_quota(qbuf, _freq_mhz, want_quota, awdl_freq, 100u - want_quota);
  if (_ctx.send_wmi(kWmiCmdResmgrSetChanTimeQuota, qbuf, sizeof(qbuf),
                    "RESMGR_SET_CHAN_TIME_QUOTA")) {
    _mcc_active = true;
    _mcc_sta_quota = want_quota;
    _mcc_awdl_freq = awdl_freq;
    if (!initial) {
      char mb[144];
      std::snprintf(mb, sizeof(mb),
                    "radio: sta: MCC quota %u/%u lat=%u/%ums (sta=%u MHz awdl=%u MHz)",
                    want_quota, 100u - want_quota, sta_lat_ms, awdl_lat_ms, _freq_mhz, awdl_freq);
      log_msg(mb);
    }
  }
}

void QcaStation::set_mcc_priority(MccPriority prio) {
  _mcc_priority = prio;
  if (_associated && _vdev_up) {
    apply_mcc_policy(prio, false);
  }
}

bool QcaStation::sta_set_mfp(bool on) {
  const bool changed = (_mfp != on);
  _mfp = on;
  if (on && _associated && _vdev_up) {
    if (!changed) {
      log_msg("radio: sta: PMF already enabled on initial PEER_ASSOC");
      return true;
    }
    /* WifiStation enabled PMF after sta_associated(); keep WMI_PEER_AUTH withheld
     * if PTK has not been installed yet. */
    if (!send_peer_assoc(!_peer_authorized)) {
      log_msg("radio: sta: PEER_ASSOC(PMF) update timed out; continuing");
    } else {
      log_msg("radio: sta: PMF enabled on AP peer");
    }
  }
  return true;
}

void QcaStation::ensure_peer_authorized() {
  if (_peer_authorized || !_associated || !_vdev_up) return;
  uint8_t abuf[24] = {};
  const uint32_t alen = build_wmi_peer_set_param(abuf, sizeof(abuf), kStaVdevId, _bssid,
                                                 kPeerParamAuthorize, 1u);
  if (alen > 0u && _ctx.send_wmi(kWmiCmdPeerSetParam, abuf, alen, "PEER_AUTHORIZE(sta, 1)")) {
    _peer_authorized = true;
    /* Re-apply MCC policy now that VDEV_UP + handshake have completed and firmware
     * ResMgr is guaranteed to be in active MCC state. */
    apply_mcc_policy(_mcc_priority, true);
  }
}

bool QcaStation::install_key_hw(bool group, unsigned key_idx, std::span<const uint8_t> key_data,
                                sta_rsn::Pairwise suite, uint64_t rsc) {
  uint32_t wmi_cipher = 0u;
  uint8_t hal_enc = kHalEncryptOpen;
  if (!map_rsn_cipher_wcn7850(suite, wmi_cipher, hal_enc)) {
    log_msg("radio: sta: unsupported RSN cipher suite " +
            std::to_string(static_cast<unsigned>(suite)));
    return false;
  }
  const uint32_t flags = group ? kWmiKeyGroup : kWmiKeyPairwise;
  uint8_t kbuf[160] = {};
  const uint32_t klen = build_wmi_vdev_install_key(kbuf, sizeof(kbuf), kStaVdevId, _bssid,
                                                   key_idx, flags, wmi_cipher, key_data, rsc);
  if (klen == 0u) return false;

  /* Wait for any pending unencrypted TX (specifically EAPOL 4/4 submitted right before PTK
   * install) to finish over the air BEFORE WMI_VDEV_INSTALL_KEY flushes/reconfigures TQM! */
  if (!group && _dptx.stats().inflight > 0u) {
    const uint32_t init_inf = _dptx.stats().inflight;
    const uint64_t t_drain = _ctx.bus.now_ms();
    while (_dptx.stats().inflight > 0u && !_ctx.is_fw_crashed() &&
           _ctx.bus.now_ms() - t_drain < 500u) {
      _mon.poll(_ctx, {}, _log);
      _dptx.poll_completions(_ctx, {}, _log);
      _ctx.bus.sleep_ms(1u);
    }
    log_msg("radio: sta: drained " + std::to_string(init_inf) + " inflight TX before PTK (rem=" +
            std::to_string(_dptx.stats().inflight) + " dt=" +
            std::to_string(_ctx.bus.now_ms() - t_drain) + "ms)");
  }
  {
    const uint64_t t_cred = _ctx.bus.now_ms();
    while (_ctx.wmi_credits && _ctx.wmi_credits() == 0u && !_ctx.is_fw_crashed() &&
           _ctx.bus.now_ms() - t_cred < 500u) {
      _mon.poll(_ctx, {}, _log);
      _ctx.bus.sleep_ms(1u);
    }
  }

  _install_key_resp = false;
  _install_key_status = 0xFFFFFFFFu;
  if (!_ctx.send_wmi(kWmiCmdVdevInstallKey, kbuf, klen,
                     group ? "VDEV_INSTALL_KEY(GTK)" : "VDEV_INSTALL_KEY(PTK)")) {
    log_msg("radio: sta: VDEV_INSTALL_KEY send failed");
    return false;
  }
  poll_until(_install_key_resp, 2000u);
  if (!_install_key_resp || _install_key_status != 0u) {
    log_msg(std::string("radio: sta: VDEV_INSTALL_KEY(") + (group ? "GTK" : "PTK") +
            ") failed resp=" + std::to_string(_install_key_resp ? 1 : 0) +
            " status=" + std::to_string(_install_key_status));
    return false;
  }

  if (!group) {
    _pairwise_installed = true;
    _pairwise_hal_enc = hal_enc;
    _mgmt_tx_pn = 0u;
    /* Program Bank 1 for hardware-encrypted NATIVE_WIFI STA frames.
     * Note: Bank 0 stays OPEN(7) so clear EAPOL and AWDL frames never collide. */
    const uint32_t bank_cfg = compute_tx_bank_config_ex(false, hal_enc, false);
    _dptx.program_tx_bank(_ctx, kStaEncBankId, bank_cfg);
    char kb[144];
    std::snprintf(kb, sizeof(kb),
                  "radio: sta: PTK installed (cipher=%u len=%zu bank1=0x%08X)",
                  wmi_cipher, key_data.size(), bank_cfg);
    log_msg(kb);

    if (_pending_gtk.valid) {
      PendingGtk gtk = _pending_gtk;
      _pending_gtk.valid = false;
      if (!install_key_hw(true, gtk.key_idx, {gtk.key.data(), gtk.key_len}, gtk.suite, gtk.rsc)) {
        log_msg("radio: sta: cached GTK install failed after PTK; continuing with peer authorize");
      }
    }
    ensure_peer_authorized();
  } else {
    char kb[128];
    std::snprintf(kb, sizeof(kb), "radio: sta: GTK installed (idx=%u cipher=%u len=%zu)",
                  key_idx, wmi_cipher, key_data.size());
    log_msg(kb);
  }
  return true;
}

bool QcaStation::sta_set_key(bool group, unsigned key_index, const uint8_t key[16]) {
  return sta_set_rsn_key(group, key_index, key, sta_rsn::Pairwise::Ccmp128);
}

bool QcaStation::sta_set_group_key(unsigned id, const uint8_t *key, sta_rsn::Pairwise suite,
                                   uint64_t rsc) {
  const unsigned klen = sta_rsn::tk_len(suite);
  if (!_active || !key || klen == 0u || klen > 32u || id > 3u) return false;
  if (!_pairwise_installed) {
    /* WCN7850 firmware requires PTK installed before GTK (ath12k mac.c:6150). */
    _pending_gtk.valid = true;
    _pending_gtk.key_idx = id;
    _pending_gtk.suite = suite;
    _pending_gtk.rsc = rsc;
    _pending_gtk.key_len = klen;
    std::memcpy(_pending_gtk.key.data(), key, klen);
    log_msg("radio: sta: cached GTK idx=" + std::to_string(id) + " until PTK is installed");
    return true;
  }
  return install_key_hw(true, id, {key, klen}, suite, rsc);
}

bool QcaStation::sta_set_rsn_key(bool group, unsigned id, const uint8_t *key,
                                 sta_rsn::Pairwise suite) {
  const unsigned klen = sta_rsn::tk_len(suite);
  if (!_active || !key || klen == 0u || klen > 32u || id > 3u) return false;
  if (group) return sta_set_group_key(id, key, suite, 0u);
  if (id != 0u) return false;
  return install_key_hw(false, 0u, {key, klen}, suite, 0u);
}

int QcaStation::sta_transmit(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt) {
  return sta_transmit_batched(frame, len, rate, encrypt, true);
}

int QcaStation::sta_transmit_batched(const uint8_t *frame, size_t len, const TxRate & /*rate*/,
                                     bool encrypt, bool kick) {
  if (!_active || !frame || len < 24u) return -1;
  const uint8_t ftype = frame[0] & 0x0Cu;
  const bool is_mgmt = (ftype == 0x00u);
  const bool is_null = (ftype == 0x08u) && ((frame[0] & 0xF0u) == 0x40u || (frame[0] & 0xF0u) == 0xC0u);
  if (is_mgmt || is_null) {
    /* Learn RSN/WPA presence from outgoing Assoc/Reassoc Request IEs (matching
     * ath12k_peer_assoc_h_crypto) so PEER_ASSOC sets WMI_PEER_NEED_PTK_4_WAY and
     * suppresses WMI_PEER_AUTH until PTK installation. */
    if (is_mgmt) {
      const uint8_t sub = frame[0] & 0xF0u;
      if (sub == 0x00u || sub == 0x20u) {
        _need_ptk_4_way = false;
        _need_gtk_2_way = false;
        _mfp = false;
        size_t off = (sub == 0x20u) ? 34u : 28u;
        while (off + 2u <= len) {
          const uint8_t id = frame[off];
          const uint8_t ilen = frame[off + 1u];
          if (off + 2u + ilen > len) break;
          if (id == 48u /* RSN */) {
            _need_ptk_4_way = true;
            /* Parse RSN Capabilities (MFPR=0x40 / MFPC=0x80) so initial PEER_ASSOC before
             * VDEV_UP carries WMI_PEER_PMF (matching ath12k) without a post-UP update. */
            const uint8_t *v = frame + off + 2u;
            size_t pos = 6u; /* version(2) + group cipher(4) */
            if (pos + 2u <= ilen) {
              const uint16_t pw_cnt =
                  static_cast<uint16_t>(v[pos] | (static_cast<uint16_t>(v[pos + 1u]) << 8));
              pos += 2u + 4u * static_cast<size_t>(pw_cnt);
              if (pos + 2u <= ilen) {
                const uint16_t akm_cnt =
                    static_cast<uint16_t>(v[pos] | (static_cast<uint16_t>(v[pos + 1u]) << 8));
                pos += 2u + 4u * static_cast<size_t>(akm_cnt);
                if (pos + 2u <= ilen) {
                  const uint16_t rsn_caps =
                      static_cast<uint16_t>(v[pos] | (static_cast<uint16_t>(v[pos + 1u]) << 8));
                  if ((rsn_caps & 0x00C0u) != 0u) _mfp = true;
                }
              }
            }
          } else if (id == 221u && ilen >= 4u && frame[off + 2u] == 0x00u &&
                     frame[off + 3u] == 0x50u && frame[off + 4u] == 0xF2u &&
                     frame[off + 5u] == 0x01u) {
            _need_ptk_4_way = true;
            _need_gtk_2_way = true;
          }
          off += 2u + ilen;
        }
        log_msg("radio: sta: assoc-req security ptk4=" + std::to_string(_need_ptk_4_way ? 1 : 0) +
                " gtk2=" + std::to_string(_need_gtk_2_way ? 1 : 0) +
                " pmf=" + std::to_string(_mfp ? 1 : 0));
      }
    }
    std::span<const uint8_t> tx_span(frame, len);
    if (is_mgmt && encrypt && (frame[1] & 0x40u) != 0u) {
      if (!build_pmf_mgmt_tx_frame(tx_span, ++_mgmt_tx_pn, _pmf_scratch)) return -1;
      tx_span = _pmf_scratch;
    }
    std::string merr;
    const MgmtTxResult res =
        _mon.submit_mgmt_tx_vdev_ex(_ctx, kStaVdevId, tx_span, _freq_mhz, merr);
    if (res != MgmtTxResult::Ok) return -1;
    ++_stats.tx_mgmt;
    return 0;
  }
  if (ftype != 0x08u) return -1;
  /* Authorize peer before the first non-EAPOL data frame on Open networks. */
  if (!_peer_authorized && _associated) {
    const uint32_t hlen = dot11_hdr_len(frame);
    const bool is_eapol = (len >= hlen + 8u && frame[hlen] == 0xAAu && frame[hlen + 1u] == 0xAAu &&
                           frame[hlen + 2u] == 0x03u && frame[hlen + 6u] == 0x88u &&
                           frame[hlen + 7u] == 0x8Eu);
    if (!is_eapol) ensure_peer_authorized();
  }
  const uint8_t bank_id = static_cast<uint8_t>(encrypt ? kStaEncBankId : kStaOpenBankId);
  std::string derr;
  const DpSubmitResult res = _dptx.submit_vdev_frame(
      _ctx, kStaVdevId, bank_id, _ast_hash, {frame, len}, _ctx.bus.now_ms(), derr, _log,
      _hw_peer_id);
  if (res != DpSubmitResult::Ok) return -1;
  ++_stats.tx_data;
  if (kick) _dptx.flush_doorbell(_ctx);
  return 0;
}

void QcaStation::sta_kick_tx() { _dptx.flush_doorbell(_ctx); }

bool QcaStation::sta_tx_has_room() const { return _active && _dptx.has_tx_room(); }

bool QcaStation::update_rx_ba_hw(unsigned tid, uint16_t ssn, uint16_t window) {
  if (!_inited || !_active || !_peer_mapped || tid >= kReoNonQosTid) return false;
  const uint32_t win = std::clamp<uint32_t>(window, 2u, 256u);
  const uint64_t qpa = _reo_qdesc_buf.pa + _qdesc_off[tid];
  DpRing *reo = _ctx.dp.find_ring(QcaDpTxSession::kReoCmdRingId);
  if (!reo || reo->entry_dw != 12u) return false;
  const uint32_t words = reo->entry_dw * reo->nent;
  const uint32_t tp = *_ctx.dp.rdp_slot(reo->ring_id) % words;
  const uint32_t next_hp = (reo->hp + reo->entry_dw) % words;
  if (next_hp == tp) return false;
  uint8_t *ent = reo->buf.cpu + static_cast<size_t>(reo->hp) * 4u;
  build_hal_reo_update_rx_queue(ent, qpa, win, ssn);
  _ctx.dma.barrier();
  if (!_ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * reo->shadow, next_hp)) return false;
  reo->hp = next_hp;

  uint8_t qbuf[40] = {};
  const uint32_t qlen =
      build_wmi_peer_reorder_queue_setup(qbuf, sizeof(qbuf), kStaVdevId, _bssid, tid, qpa, win);
  if (qlen == 0u || !_ctx.send_wmi(kWmiCmdPeerReorderSetup, qbuf, qlen, "REORDER_Q_SETUP(sta-ba)")) {
    return false;
  }
  return true;
}

bool QcaStation::sta_add_rx_ba(unsigned tid, uint16_t ssn, uint16_t window) {
  if (!update_rx_ba_hw(tid, ssn, window)) return false;
  ++_stats.rx_ba_sessions;
  char b[128];
  std::snprintf(b, sizeof(b), "radio: sta: RX BA setup tid=%u win=%u ssn=%u", tid, window, ssn);
  log_msg(b);
  return true;
}

bool QcaStation::sta_remove_rx_ba(unsigned tid) {
  if (!_active || !_peer_mapped || tid >= kReoNonQosTid) return true;
  (void)update_rx_ba_hw(tid, 0u, 2u);
  return true;
}

void QcaStation::sta_leave() {
  /* Drain any in-flight STA data TX before stopping VDEV / deleting peer so firmware TQM
   * never races a live TX completion against PEER_DELETE. */
  if (_dptx.stats().inflight > 0u && !_ctx.is_fw_crashed()) {
    const uint64_t t_drain = _ctx.bus.now_ms();
    while (_dptx.stats().inflight > 0u && !_ctx.is_fw_crashed() &&
           _ctx.bus.now_ms() - t_drain < 500u) {
      _mon.poll(_ctx, {}, _log);
      _dptx.poll_completions(_ctx, {}, _log);
      _ctx.bus.sleep_ms(2u);
    }
  }
  auto pace_credits = [&]() {
    const uint64_t t0 = _ctx.bus.now_ms();
    while (_ctx.wmi_credits && _ctx.wmi_credits() == 0u && !_ctx.is_fw_crashed() &&
           _ctx.bus.now_ms() - t0 < 500u) {
      _mon.poll(_ctx, {}, _log);
      _ctx.bus.sleep_ms(1u);
    }
  };
  if (_vdev_up) {
    pace_credits();
    uint8_t b[8] = {};
    const uint32_t n = build_wmi_vdev_down(b, kStaVdevId);
    _ctx.send_wmi(kWmiCmdVdevDown, b, n, "VDEV_DOWN(sta)");
    _vdev_up = false;
  }
  if (_vdev_started) {
    pace_credits();
    uint8_t b[8] = {};
    const uint32_t n = build_wmi_vdev_stop(b, kStaVdevId);
    _vdev_stopped = false;
    if (_ctx.send_wmi(kWmiCmdVdevStop, b, n, "VDEV_STOP(sta)")) {
      poll_until(_vdev_stopped, 1000u);
    }
    _vdev_started = false;
  }
  if (_peer_created) {
    pace_credits();
    uint8_t b[24] = {};
    const uint32_t n = build_wmi_peer_delete(b, sizeof(b), kStaVdevId, _bssid);
    _peer_deleted = false;
    _peer_unmapped = false;
    if (n > 0u && _ctx.send_wmi(kWmiCmdPeerDelete, b, n, "PEER_DELETE(sta)")) {
      poll_until(_peer_deleted, 1000u);
      if (_peer_mapped) {
        const uint64_t t0 = _ctx.bus.now_ms();
        while (_peer_mapped && !_ctx.is_fw_crashed() && _ctx.bus.now_ms() - t0 < 500u) {
          _mon.poll(_ctx, {}, _log);
          _dptx.poll_completions(_ctx, {}, _log);
          _ctx.bus.sleep_ms(2u);
        }
      }
    }
    _peer_created = false;
    _peer_mapped = false;
    _peer_id = 0xFFFFu;
  }
  if (_vdev_created) {
    uint8_t b[8] = {};
    const uint32_t n = build_wmi_vdev_delete(b, kStaVdevId);
    _vdev_deleted = false;
    if (_ctx.send_wmi(kWmiCmdVdevDelete, b, n, "VDEV_DELETE(sta)")) {
      poll_until(_vdev_deleted, 1000u);
    }
    _vdev_created = false;
  }
  /* Restore 2G+5G DBS mode after leaving a dual-5G HBS session so subsequent 2.4 GHz
   * scans and 2.4 GHz AP joins always have an active 2.4 GHz PHY. */
  if (!_ctx.hw_modes.empty() && !_ctx.is_fw_crashed()) {
    const uint32_t dbs_mode =
        pick_dual_mac_hw_mode(_ctx.hw_modes, nullptr, _ctx.mac_phys, false);
    if (_mon.active_hw_mode() != 0xFFFFFFFFu && _mon.active_hw_mode() != dbs_mode) {
      pace_credits();
      _mon.set_hw_mode(_ctx, dbs_mode, _log);
    }
  }
  _active = false;
  _associated = false;
  _peer_authorized = false;
  _need_ptk_4_way = false;
  _need_gtk_2_way = false;
  _mfp = false;
  _pairwise_installed = false;
  _pending_gtk = {};
  _kicked_out = false;
  _mcc_active = false;
  _mcc_sta_quota = 50u;
  _mcc_awdl_freq = 0u;
  _freq_mhz = 0u;
  _aid = 0u;
}

} // namespace qca
