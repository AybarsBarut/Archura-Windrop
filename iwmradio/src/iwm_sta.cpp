// SPDX-License-Identifier: GPL-2.0-only
/*
 * Intel 9000-series (Wireless-AC 9560) Wi-Fi station beside the AWDL listener.
 *
 * MAC 1 is IWM_FW_MAC_TYPE_BSS_STA on TSF B; the access point is firmware
 * station 0 and its frames use the four management queues (qid 5..8, one per
 * AC). On the listener's own channel the station shares PHY 0 / binding 0 with
 * the listener (MAC 0), as ForbiddenItlwm's coex mode does on iwx; while the
 * station is associated the listener drops IN_PROMISC so MAC 0 does not pass
 * MAC 1's encrypted unicast frames up as well.
 *
 * The command flow mirrors itlwm's iwm_auth / iwm_run / iwm_set_key and the
 * PoC verified on the 9560 (probe-coexw0-20261227-083941.log): firmware key
 * v1 64-byte layout (TKIP_MIC ucode API bit is 0), CCMP header in the frame
 * body with sec_ctl=CCM and the key copied into the TX command, and RX frames
 * decrypted by the firmware with the CCMP header still in place.
 */
#include "iwm.h"

#include <windows.h>

#include <algorithm>
#include <cstdio>
#include <cstring>

#include "iwmreg.h"

namespace {

constexpr unsigned kStaMac = 0; /* ROLE SWAP EXPERIMENT: station MAC 0 (TSF A), listener MAC 1 (TSF B) */
constexpr unsigned kStaPhy = 1;     /* pre-added at init (IWM_NUM_PHY_CTX = 3) */
constexpr unsigned kStaBinding = 1; /* separate binding for cross-channel STA beside PHY 0 / binding 0 */
const uint32_t kStaMacId = IWM_FW_CMD_ID_AND_COLOR(kStaMac, 0);
constexpr uint8_t kStaBeaconInterval = 100;

constexpr uint8_t kEdcaFifo[IWM_AC_NUM] = {
    IWM_TX_FIFO_BK, IWM_TX_FIFO_BE, IWM_TX_FIFO_VI, IWM_TX_FIFO_VO,
};

/* EDCA defaults for a station (802.11-2016 table 9-137). */
struct Edca { uint16_t cw_min, cw_max; uint8_t aifsn; uint16_t txop_32us; };
const Edca kEdca[IWM_AC_NUM] = {
    {15, 1023, 7, 0},
    {15, 1023, 3, 0},
    {7, 15, 2, 94},
    {3, 7, 2, 47},
};

size_t sta_hdrlen(const uint8_t *f, size_t len) {
  if (len < 24) return 24;
  size_t h = 24;
  const uint8_t type = f[0] & 0x0c;
  const bool four = (f[1] & 0x03) == 0x03;
  if (four) h += 6;
  if (type == 0x08) {
    const bool qos = (f[0] & 0x80) != 0;
    if (qos) h += 2;
    if (qos && (f[1] & 0x80)) h += 4; /* +HTC */
  }
  return len < h ? len : h;
}

uint32_t sta_reciprocal(uint32_t n) {
  if (!n) return 0;
  const uint32_t m = static_cast<uint32_t>((1ull << 32) / n);
  return m ? m : 1;
}

void sta_put_le16(uint8_t *p, uint16_t v) { p[0] = uint8_t(v); p[1] = uint8_t(v >> 8); }
std::string sta_hex32(uint32_t v) { char b[16]; std::snprintf(b, sizeof(b), "%08x", v); return b; }

} // namespace

bool IwmDevice::send_binding_shared(bool with_sta) {
  iwm_binding_cmd cmd{};
  cmd.id_and_color = htole32(IWM_FW_CMD_ID_AND_COLOR(0, 0));
  cmd.action = htole32(IWM_FW_CTXT_ACTION_MODIFY);
  cmd.phy = htole32(IWM_FW_CMD_ID_AND_COLOR(0, 0));
  for (unsigned i = 0; i < IWM_MAX_MACS_IN_BINDING; i++)
    cmd.macs[i] = htole32(IWM_FW_CTXT_INVALID);
  if (!with_sta && !_mac_added) return true; /* STA-only experiment: no listener to restore */
  /* STA-first (no listener yet): the PHY0 binding does not exist -> ADD [STA].
   * Listener present: MODIFY to [STA, listener] (PoC COEX-SHARED layout). */
  if (with_sta && !_mac_added) cmd.action = htole32(IWM_FW_CTXT_ACTION_ADD);
  cmd.macs[0] = htole32(with_sta ? kStaMacId : IWM_FW_CMD_ID_AND_COLOR(1, 0));
  if (with_sta && _mac_added) cmd.macs[1] = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
  cmd.lmac_id = htole32((_channel <= 14 || !_fw.has_capa(IWM_UCODE_TLV_CAPA_CDB_SUPPORT))
                            ? IWM_LMAC_24G_INDEX : IWM_LMAC_5G_INDEX);
  const size_t sz = _fw.has_capa(IWM_UCODE_TLV_CAPA_BINDING_CDB_SUPPORT)
                        ? sizeof(iwm_binding_cmd) : sizeof(iwm_binding_cmd_v1);
  uint32_t st = 0;
  const int err = send_cmd_status(IWM_BINDING_CONTEXT_CMD, &cmd, sz, &st);
  if (err || st != 0) {
    _log("station: binding " + std::string(with_sta ? "shared" : "listener-only") + " refused err=" +
         std::to_string(err) + " status=" + sta_hex32(st));
    return false;
  }
  return true;
}

bool IwmDevice::send_binding_sta(uint32_t action, uint8_t channel) {
  iwm_binding_cmd cmd{};
  cmd.id_and_color = htole32(IWM_FW_CMD_ID_AND_COLOR(kStaBinding, 0));
  cmd.action = htole32(action);
  cmd.phy = htole32(IWM_FW_CMD_ID_AND_COLOR(kStaPhy, 0));
  cmd.macs[0] = htole32(kStaMacId);
  for (unsigned i = 1; i < IWM_MAX_MACS_IN_BINDING; i++)
    cmd.macs[i] = htole32(IWM_FW_CTXT_INVALID);
  cmd.lmac_id = htole32((channel <= 14 || !_fw.has_capa(IWM_UCODE_TLV_CAPA_CDB_SUPPORT))
                            ? IWM_LMAC_24G_INDEX : IWM_LMAC_5G_INDEX);
  const size_t sz = _fw.has_capa(IWM_UCODE_TLV_CAPA_BINDING_CDB_SUPPORT)
                        ? sizeof(iwm_binding_cmd) : sizeof(iwm_binding_cmd_v1);
  uint32_t st = 0;
  const int err = send_cmd_status(IWM_BINDING_CONTEXT_CMD, &cmd, sz, &st);
  if (err || st != 0) {
    _log("station: binding " + std::string(action == IWM_FW_CTXT_ACTION_ADD ? "add" : "remove") +
         " (PHY 1 / ch " + std::to_string(channel) + ") refused err=" +
         std::to_string(err) + " status=" + sta_hex32(st));
    return false;
  }
  return true;
}

bool IwmDevice::send_mac_ctxt_sta(uint32_t action, const StaParams &p, bool associated, uint16_t aid,
                                  uint16_t bi, uint8_t dtim_period) {
  iwm_mac_ctx_cmd cmd{};
  cmd.id_and_color = htole32(kStaMacId);
  cmd.action = htole32(action);
  if (action != IWM_FW_CTXT_ACTION_REMOVE) {
    cmd.mac_type = htole32(IWM_FW_MAC_TYPE_BSS_STA);
    cmd.tsf_id = htole32(IWM_TSF_ID_A); /* EXPERIMENT: TSF A (was B) */
    std::memcpy(cmd.node_addr, p.addr, 6);
    std::memcpy(cmd.bssid_addr, p.bssid, 6);
    cmd.cck_rates = htole32(p.channel <= 14 ? 0x0fu : 0u);
    cmd.ofdm_rates = htole32(0x15u); /* 6, 12, 24 Mb/s */
    cmd.short_slot = htole32(p.channel > 14 ? IWM_MAC_FLG_SHORT_SLOT : 0);
    for (unsigned ac = 0; ac < IWM_AC_NUM; ac++) {
      cmd.ac[ac].cw_min = htole16(kEdca[ac].cw_min);
      cmd.ac[ac].cw_max = htole16(kEdca[ac].cw_max);
      cmd.ac[ac].aifsn = kEdca[ac].aifsn;
      cmd.ac[ac].fifos_mask = static_cast<uint8_t>(1u << kEdcaFifo[ac]);
      cmd.ac[ac].edca_txop = htole16(static_cast<uint16_t>(kEdca[ac].txop_32us * 32));
    }
    /* Pre-association: learn the AP from beacons and accept group frames.
     * Associated: group frames only; WifiStation handles beacons from the
     * listener's copy. */
    cmd.filter_flags = htole32(IWM_MAC_FILTER_ACCEPT_GRP | (associated ? 0u : IWM_MAC_FILTER_IN_BEACON));
    if (associated) {
      const uint32_t interval = bi ? bi : kStaBeaconInterval;
      const uint32_t dtim = dtim_period ? dtim_period : 1;
      cmd.sta.is_assoc = htole32(1);
      cmd.sta.bi = htole32(interval);
      cmd.sta.bi_reciprocal = htole32(sta_reciprocal(interval));
      cmd.sta.dtim_interval = htole32(interval * dtim);
      cmd.sta.dtim_reciprocal = htole32(sta_reciprocal(interval * dtim));
      cmd.sta.listen_interval = htole32(10);
      cmd.sta.assoc_id = htole32(aid & 0x3fff);
      /* The firmware arms its DTIM TBTT from these: the TSF of the last
       * beacon heard and that beacon's TIM DTIM count, the way iwlwifi's
       * iwl_mvm_set_fw_dtim_tbtt() computes them (and the 9560 PoC that got
       * the DHCP OFFER: probe-coexw0-20261227-094121.log). Left at zero the
       * firmware has no beacon timing for the associated station. */
      if (p.beacon_tsf) {
        const uint64_t host_us = static_cast<uint32_t>(p.beacon_tsf);
        const uint64_t dtim_off = static_cast<uint64_t>(p.dtim_count) * interval * 1024ULL;
        cmd.sta.dtim_time = htole32(static_cast<uint32_t>(host_us + dtim_off));
        cmd.sta.dtim_tsf = htole64(p.beacon_tsf + dtim_off);
        cmd.sta.assoc_beacon_arrive_time = htole32(static_cast<uint32_t>(host_us));
      } else {
        cmd.sta.assoc_beacon_arrive_time = htole32(static_cast<uint32_t>(GetTickCount64()));
      }
      char tb[160];
      std::snprintf(tb, sizeof(tb),
                    "station: assoc MAC ctxt: bi=%u dtim=%u dtim_count=%u tsf=0x%llx dtim_time=0x%x dtim_tsf=0x%llx",
                    interval, dtim, p.dtim_count, static_cast<unsigned long long>(p.beacon_tsf),
                    le32toh(cmd.sta.dtim_time), static_cast<unsigned long long>(le64toh(cmd.sta.dtim_tsf)));
      _log(tb);
    }
  }
  int err = send_cmd(IWM_MAC_CONTEXT_CMD, &cmd, sizeof(cmd), false, nullptr);
  if (err) _log("station: MAC ctxt " + std::to_string(action) + " refused (" + std::to_string(err) + ")");
  return err == 0;
}

bool IwmDevice::add_sta_self(const StaParams &p, bool associated) {
  iwm_add_sta_cmd cmd{};
  cmd.sta_id = IWM_STATION_ID;
  if (_fw.has_api(IWM_UCODE_TLV_API_STA_TYPE)) cmd.station_type = IWM_STA_LINK;
  cmd.mac_id_n_color = htole32(kStaMacId);
  std::memcpy(cmd.addr, p.bssid, 6);
  /* ADD for the initial (pre-assoc) STA, MODIFY once associated: 9560 asserts
   * (LMAC 0x2073) if you re-ADD an already-present STA 0. */
  cmd.add_modify = associated ? IWM_STA_MODE_MODIFY : 0;
  cmd.tid_disable_tx = htole16(0xffff);
  cmd.tfd_queue_msk = htole32(0xfu << IWM_DQA_MIN_MGMT_QUEUE);
  uint32_t flags = 0, mask = IWM_STA_FLG_FAT_EN_MSK | IWM_STA_FLG_MIMO_EN_MSK;
  if (associated && (p.ht || p.vht)) {
    mask |= IWM_STA_FLG_MAX_AGG_SIZE_MSK | IWM_STA_FLG_AGG_MPDU_DENS_MSK;
    flags |= p.width >= 80 ? IWM_STA_FLG_FAT_EN_80MHZ
             : p.width >= 40 ? IWM_STA_FLG_FAT_EN_40MHZ
                             : IWM_STA_FLG_FAT_EN_20MHZ;
    flags |= p.mimo ? IWM_STA_FLG_MIMO_EN_MIMO2 : IWM_STA_FLG_MIMO_EN_SISO;
    const bool large = p.vht && ((p.ap_vht_cap >> 23) & 7u) >= 7u;
    flags |= large ? IWM_STA_FLG_MAX_AGG_SIZE_1024K : IWM_STA_FLG_MAX_AGG_SIZE_64K;
    flags |= IWM_STA_FLG_AGG_MPDU_DENS_8US;
  }
  cmd.station_flags_msk = htole32(mask);
  cmd.station_flags = htole32(flags);
  uint32_t status = IWM_ADD_STA_SUCCESS;
  int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &status);
  if (err || (status & IWM_ADD_STA_STATUS_MASK) != IWM_ADD_STA_SUCCESS) {
    _log("station: ADD_STA " + std::string(associated ? "assoc-update" : "self") + " failed err=" +
         std::to_string(err) + " status=0x" + [&] { char b[16]; std::snprintf(b, sizeof(b), "%x", status); return std::string(b); }());
    return false;
  }
  return true;
}

bool IwmDevice::send_sta_protect_session() {
  if (_sta_time_event_active) return true;
  iwm_time_event_cmd cmd{};
  cmd.id_and_color = htole32(kStaMacId);
  cmd.action = htole32(IWM_FW_CTXT_ACTION_ADD);
  cmd.id = htole32(IWM_TE_BSS_STA_AGGRESSIVE_ASSOC);
  cmd.apply_time = 0;
  cmd.max_delay = 0;
  cmd.depends_on = 0;
  cmd.interval = htole32(1);
  cmd.duration = htole32(2000); /* TU, keeps STA on-channel across AUTH+ASSOC */
  cmd.repeat = 1;
  cmd.max_frags = IWM_TE_V2_FRAG_NONE;
  cmd.policy = htole16(IWM_TE_V2_NOTIF_HOST_EVENT_START | IWM_TE_V2_NOTIF_HOST_EVENT_END |
                       IWM_T2_V2_START_IMMEDIATELY);
  std::vector<uint8_t> resp;
  const int err = send_cmd(IWM_TIME_EVENT_CMD, &cmd, sizeof(cmd), true, &resp);
  uint32_t status = 0xffffffffu, uid = 0;
  if (resp.size() >= sizeof(iwm_time_event_resp)) {
    iwm_time_event_resp r{};
    std::memcpy(&r, resp.data(), sizeof(r));
    status = le32toh(r.status);
    uid = le32toh(r.unique_id);
  }
  if (err == 0 && status == 0) {
    _sta_time_event_uid = uid;
    _sta_time_event_active = true;
    _log("station: session protection ok uid=" + std::to_string(uid));
    return true;
  }
  _log("station: session protection refused err=" + std::to_string(err) + " status=" + sta_hex32(status));
  return false;
}

bool IwmDevice::sta_unprotect_session() {
  if (!_sta_time_event_active) return true;
  iwm_time_event_cmd cmd{};
  cmd.id_and_color = htole32(kStaMacId);
  cmd.action = htole32(IWM_FW_CTXT_ACTION_REMOVE);
  cmd.id = htole32(_sta_time_event_uid);
  std::vector<uint8_t> resp;
  const int err = send_cmd(IWM_TIME_EVENT_CMD, &cmd, sizeof(cmd), true, &resp);
  if (err) _log("station: cancel session protection refused (" + std::to_string(err) + ")");
  _sta_time_event_active = false;
  return err == 0;
}

bool IwmDevice::send_sta_lq() {
  /* Same rate ladder + agg_frame_cnt_limit 63 as the AWDL aggregate station
   * (send_peer_lq_cmd). The old table was one legacy 6 Mb/s entry with
   * agg_frame_cnt_limit = 1: firmware could never aggregate TX, so every
   * Windows TCP ACK cost its own TXOP (~2600/s while downloading, ~25% of
   * the airtime). */
  const bool vht80 = _sta_params.vht && _sta_params.width >= 80;
  const bool mimo2 = _sta_params.mimo;
  const bool ok = send_peer_lq_cmd(IWM_STATION_ID, vht80, mimo2);
  if (!ok) _log("station: LQ_CMD refused");
  return ok;
}

bool IwmDevice::sta_install_key(bool group, unsigned key_index, const uint8_t key[16]) {
  if (!_sta_active) return false;
  /* Common header (52 bytes) + v1 tail (12) = 64; v2 tail is 24 (76).
   * 9560 API 46 has TKIP_MIC(29)=0, so firmware expects v1. */
  const size_t total = _fw.has_api(29) ? 76 : 64;
  uint8_t buf[76]{};
  buf[0] = IWM_STATION_ID;
  buf[1] = static_cast<uint8_t>(group ? key_index : 0);
  const uint16_t kflags = static_cast<uint16_t>(IWM_STA_KEY_FLG_CCM | IWM_STA_KEY_FLG_WEP_KEY_MAP |
                                                ((key_index & 3u) << IWM_STA_KEY_FLG_KEYID_POS) |
                                                (group ? IWM_STA_KEY_MULTICAST : 0u));
  buf[2] = static_cast<uint8_t>(kflags);
  buf[3] = static_cast<uint8_t>(kflags >> 8);
  std::memcpy(buf + 4, key, 16);
  int err = send_cmd(IWM_ADD_STA_KEY, buf, total, false, nullptr);
  if (err) {
    _sta_key_errors++;
    _log(std::string("station: ADD_STA_KEY ") + (group ? "group" : "pairwise") + " len=" + std::to_string(total) +
         " refused (" + std::to_string(err) + ")");
    return false;
  }
  if (group) {
    std::memcpy(_sta_gtk, key, 16);
    _sta_gtk_idx = static_cast<uint8_t>(key_index & 3u);
    _sta_gtk_valid = true;
    _sta_gtk_pn = 0;
  } else {
    std::memcpy(_sta_ptk, key, 16);
    _sta_ptk_valid = true;
    _sta_ptk_pn = 0;
  }
  return true;
}

bool IwmDevice::prepare_sta_first(uint8_t channel, unsigned width_mhz) {
  if (!send_phy_ctxt(0, channel, width_mhz, IWM_FW_CTXT_ACTION_MODIFY)) {
    _log("station: PHY_CONTEXT_CMD(MODIFY) failed (sta-first)");
    return false;
  }
  _channel = channel;
  _width_mhz = width_mhz;
  _sta_first_mode = true;
  _log("station: STA-FIRST mode: PHY on ch " + std::to_string(channel) + " @ " +
       std::to_string(width_mhz) + " MHz, no listener");
  return true;
}

bool IwmDevice::sta_join(const StaParams &p) {
  if (_fw_error || (!_mac_added && !_sta_first_mode) || !healthy()) {
    _log("station: listener is not ready, refusing join");
    return false;
  }
  if (_sta_active || _sta_leave_pending) {
    if (_sta_leave_pending) { _sta_leave_pending = false; sta_teardown(true); }
    else sta_teardown(true);
  }
  if (_mac_added && std::memcmp(p.addr, _mon_mac.data(), 6) == 0) {
    _log("station: station address equals the listener address; refusing");
    return false;
  }
  const bool shared = (p.channel == _channel) || _sta_first_mode;
  _sta_shared_binding = shared;
  StaParams sp = p;
  if (sp.width == 0) sp.width = 20;
  if (shared && sp.width > _width_mhz) sp.width = _width_mhz;
  _sta_params = sp;

  if (!shared) {
    /* Cross-channel STA: tune pre-added PHY 1 to the AP's channel at 20 MHz
     * for AUTH/ASSOC (widened to _sta_params.width after association). */
    if (!send_phy_ctxt(kStaPhy, _sta_params.channel, 20, IWM_FW_CTXT_ACTION_MODIFY)) {
      _log("station: cross-channel PHY 1 modify refused for ch " + std::to_string(_sta_params.channel));
      _sta_shared_binding = false;
      return false;
    }
  }

  if (!send_mac_ctxt_sta(IWM_FW_CTXT_ACTION_ADD, _sta_params, false, 0, 0, 0)) {
    _sta_shared_binding = false;
    return false;
  }
  _sta_mac_added = true;

  if (shared) {
    /* Same channel: turn the listener's IN_PROMISC off so MAC 1 does not pass
     * MAC 0's encrypted unicast frames (iwx_sta.cpp #071b; ForbiddenItlwm).
     * Only when the listener MAC context actually exists: in STA-first mode the
     * listener (MAC 1) has not been ADDed yet, and MODIFYing a non-existent MAC
     * context makes 9560 firmware assert (LMAC 0x341C). */
    if (_promisc && _mac_added) {
      _promisc = false;
      if (!send_mac_ctxt(IWM_FW_CTXT_ACTION_MODIFY, _mon_mac.data())) {
        _log("station: listener filter update refused; rolling back");
        sta_teardown(true);
        return false;
      }
    }
    if (!send_binding_shared(true)) {
      sta_teardown(true);
      return false;
    }
  } else {
    if (!send_binding_sta(IWM_FW_CTXT_ACTION_ADD, _sta_params.channel)) {
      sta_teardown(true);
      return false;
    }
  }
  _sta_binding_added = true;
  if (!shared && !send_time_quota(true)) {
    _log("station: cross-channel TIME_QUOTA_CMD refused");
    sta_teardown(true);
    return false;
  }

  bool ok = true;
  for (unsigned i = 0; i < IWM_AC_NUM && ok; i++) {
    const uint8_t q = static_cast<uint8_t>(IWM_DQA_MIN_MGMT_QUEUE + i);
    ok = enable_txq(IWM_STATION_ID, q, kEdcaFifo[i], 0, IWM_TID_NON_QOS, 0);
    if (!ok) _log("station: enable mgmt queue " + std::to_string(q) + " refused");
  }
  ok = ok && add_sta_self(_sta_params, false);
  if (!ok) {
    sta_teardown(true);
    return false;
  }
  _sta_active = true;
  _sta_assoc = false;
  send_sta_protect_session();
  send_sta_lq();
  char b[160];
  if (shared) {
    std::snprintf(b, sizeof(b),
                  "station: joining %02x:%02x:%02x:%02x:%02x:%02x on channel %u (shared PHY 0 with listener)",
                  _sta_params.bssid[0], _sta_params.bssid[1], _sta_params.bssid[2], _sta_params.bssid[3],
                  _sta_params.bssid[4], _sta_params.bssid[5], _sta_params.channel);
  } else {
    std::snprintf(b, sizeof(b),
                  "station: joining %02x:%02x:%02x:%02x:%02x:%02x on channel %u (cross-channel PHY 1 / binding 1 beside listener ch %u)",
                  _sta_params.bssid[0], _sta_params.bssid[1], _sta_params.bssid[2], _sta_params.bssid[3],
                  _sta_params.bssid[4], _sta_params.bssid[5], _sta_params.channel, _channel);
  }
  _log(b);
  return true;
}

void IwmDevice::sta_join_update(const StaParams &p) {
  if (!_sta_active) return;
  StaParams sp = p;
  if (sp.addr[0] | sp.addr[1] | sp.addr[2]) std::memcpy(_sta_params.addr, p.addr, 6);
  std::memcpy(_sta_params.bssid, p.bssid, 6);
  _sta_params.ht = p.ht;
  _sta_params.vht = p.vht;
  _sta_params.he = p.he;
  _sta_params.mimo = p.mimo;
  _sta_params.ap_vht_cap = p.ap_vht_cap;
  _sta_params.beacon_int = p.beacon_int;
  _sta_params.width = p.width ? p.width : _sta_params.width;
  if (_sta_shared_binding && _sta_params.width > _width_mhz) _sta_params.width = _width_mhz;
  _sta_params.beacon_tsf = p.beacon_tsf;
  _sta_params.dtim_count = p.dtim_count;
}

bool IwmDevice::sta_associated(uint16_t aid, uint8_t dtim_period) {
  if (!_sta_active || !_sta_mac_added) return false;
  _sta_assoc = false;
  if (!_sta_shared_binding && _sta_params.width > 20) {
    if (!send_phy_ctxt(kStaPhy, _sta_params.channel, _sta_params.width, IWM_FW_CTXT_ACTION_MODIFY)) {
      _log("station: wide PHY 1 (" + std::to_string(_sta_params.width) + " MHz) refused, staying at 20 MHz");
      _sta_params.width = 20;
    } else {
      _log("station: widened PHY 1 on ch " + std::to_string(_sta_params.channel) + " to " +
           std::to_string(_sta_params.width) + " MHz");
    }
  }
  if (!send_mac_ctxt_sta(IWM_FW_CTXT_ACTION_MODIFY, _sta_params, true, aid,
                         static_cast<uint16_t>(_sta_params.beacon_int ? _sta_params.beacon_int : kStaBeaconInterval),
                         dtim_period)) {
    _log("station: association MAC ctxt update refused");
    return false;
  }
  if (!add_sta_self(_sta_params, true)) {
    _log("station: association ADD_STA update refused");
    return false;
  }
  send_mac_power_for(kStaMacId);
  send_sta_lq();
  _sta_assoc = true;
  _log("station: associated, AID " + std::to_string(aid & 0x3fff));
  return true;
}

bool IwmDevice::sta_set_key(bool group, unsigned key_index, const uint8_t key[16]) {
  return sta_install_key(group, key_index, key);
}

// 9000-series v1 key commands only install CCMP. For GCMP keep
// the selected key on the host; never label it as a firmware CCM key.
bool IwmDevice::sta_set_rsn_key(bool group, unsigned id, const uint8_t *key, sta_rsn::Pairwise suite) {
  if (group) return sta_set_group_key(id, key, suite, 0);
  if (id != 0 || !_sta_assoc) return false;
  const bool ccmp = suite == sta_rsn::Pairwise::Ccmp128;
  if ((!ccmp || _sta_pmf) && !_sta_pair.install(key, suite, 0, 0)) return false;
  if (ccmp) return sta_install_key(false, 0, key);
  _sta_ptk_pn = 0;
  return true;
}

bool IwmDevice::sta_set_group_key(unsigned id, const uint8_t *key, sta_rsn::Pairwise suite, uint64_t rsc) {
  if (!_sta_assoc) return false;
  if (suite == sta_rsn::Pairwise::Ccmp128) return sta_install_key(true, id, key);
  return _sta_group.install(key, suite, id, rsc);
}

bool IwmDevice::sta_open_protected(RxFrame &rf, std::vector<uint8_t> &clear) {
  if (rf.len < 24 || !(rf.data[1] & 0x40)) return false;
  const bool group = (rf.data[4] & 1) != 0;
  if (std::memcmp(rf.data + 10, _sta_params.bssid, 6) ||
      (!group && std::memcmp(rf.data + 4, _sta_params.addr, 6))) return false;
  auto &key = group ? _sta_group : _sta_pair;
  if (!key.gcmp()) {
    if ((rf.status & 0x0700u) == 0x0200u && (rf.status & 0x0840u) == 0x0840u) return true;
    if (group || !_sta_pmf || (rf.data[0] & 0x0c)) return false;
  }
  if (!key.receive(rf.data, rf.len, clear)) return false;
  rf.data = clear.data();
  rf.len = clear.size();
  rf.mic_stripped = true;
  rf.status = kStaRxDecDone | kStaRxMicOk;
  return true;
}

uint32_t IwmDevice::sta_tx_rate(const TxRate &rate) const {
  const uint32_t ant = valid_tx_ant();
  const bool has2 = (ant & 3u) == 3u;
  const uint32_t single = (ant & 1u) ? IWM_RATE_MCS_ANT_A_MSK : IWM_RATE_MCS_ANT_B_MSK;
  const uint32_t both = has2 ? IWM_RATE_MCS_ANT_AB_MSK : single;
  auto legacy = [&](unsigned mbps_x2) -> uint32_t {
    unsigned plcp = 0x09u; /* 24 Mb/s */
    switch (mbps_x2) {
      case 12: plcp = 0x0Du; break;  /* 6 */
      case 18: plcp = 0x0Fu; break;  /* 9 */
      case 24: plcp = 0x05u; break;  /* 12 */
      case 36: plcp = 0x07u; break;  /* 18 */
      case 48: plcp = 0x09u; break;  /* 24 */
      case 72: plcp = 0x0Bu; break;  /* 36 */
      case 96: plcp = 0x01u; break;  /* 48 */
      case 108: plcp = 0x03u; break; /* 54 */
      default: break;
    }
    return plcp | single;
  };
  switch (rate.kind) {
    case TxRate::Legacy:
      return legacy(rate.mbps_x2);
    case TxRate::Ht: {
      unsigned mcs = rate.mcs & 0x0f;
      if (!has2 && mcs >= 8) mcs = 7;
      return mcs | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_SGI_MSK | (mcs >= 8 ? both : single);
    }
    case TxRate::Vht: {
      if (!has2) return 0x07u | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_SGI_MSK | single;
      unsigned mcs = rate.mcs > 9 ? 9 : rate.mcs;
      const uint32_t bw = (_sta_params.width >= 80 && _sta_params.channel > 14) ? IWM_RATE_MCS_CHAN_WIDTH_80
                          : (_sta_params.width >= 40)                          ? IWM_RATE_MCS_CHAN_WIDTH_40
                                                                               : IWM_RATE_MCS_CHAN_WIDTH_20;
      if (bw == IWM_RATE_MCS_CHAN_WIDTH_20 && mcs > 8) mcs = 8;
      return mcs | (1u << IWM_RATE_VHT_MCS_NSS_POS) | IWM_RATE_MCS_VHT_MSK |
             IWM_RATE_MCS_LDPC_MSK | bw | IWM_RATE_MCS_SGI_MSK |
             IWM_RATE_MCS_ANT_AB_MSK;
    }
    case TxRate::Auto:
      if (_sta_params.vht && _sta_params.mimo && has2 && _sta_params.channel > 14) {
        const uint32_t bw = (_sta_params.width >= 80) ? IWM_RATE_MCS_CHAN_WIDTH_80
                            : (_sta_params.width >= 40) ? IWM_RATE_MCS_CHAN_WIDTH_40
                                                        : IWM_RATE_MCS_CHAN_WIDTH_20;
        const uint32_t mcs = (bw == IWM_RATE_MCS_CHAN_WIDTH_20) ? 8u : 9u;
        return mcs | (1u << IWM_RATE_VHT_MCS_NSS_POS) | IWM_RATE_MCS_VHT_MSK |
               IWM_RATE_MCS_LDPC_MSK | bw | IWM_RATE_MCS_SGI_MSK |
               IWM_RATE_MCS_ANT_AB_MSK;
      }
      if (_sta_params.ht) {
        if (_sta_params.mimo && has2) return 0x0Fu | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_SGI_MSK | both;
        return 0x07u | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_SGI_MSK | single;
      }
      return legacy(108);
  }
  return legacy(24);
}

bool IwmDevice::sta_tx_has_room() const {
  if (!_sta_active || _sta_leave_pending || _fw_error) return false;
  const TxRing &r = _sta_q[IWM_AC_BE];
  return r.queued + 2 < IWM_TX_RING_COUNT;
}

int IwmDevice::sta_transmit(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt, bool kick) {
  if (!sta_tx_has_room()) return -1;
  const uint8_t type = len >= 2 ? (frame[0] & 0x0c) : 0x08;
  const bool mgmt = type == 0x00;
  uint8_t ac = IWM_AC_BE;
  if (mgmt || type == 0x08) {
    if (!mgmt) {
      /* QoS control sits after the 24-byte base header, optional Address 4
       * and before any HT control field; derive its offset from sta_hdrlen()
       * instead of assuming a 24-byte header. */
      const size_t qh = sta_hdrlen(frame, len);
      const size_t htc = (frame[1] & 0x80) ? 4u : 0u;
      const uint8_t tid = ((frame[0] & 0x80) && qh >= 24 + htc + 2 && qh <= len)
                              ? (frame[qh - htc - 2] & 0x0f)
                              : 0;
      if (tid == 6) ac = IWM_AC_VO;
      else if (tid == 5) ac = IWM_AC_VI;
      else if (tid == 1 || tid == 2) ac = IWM_AC_BK;
    }
    if (encrypt && (mgmt || _sta_pair.gcmp())) {
      if (!_sta_pair.protect(frame, len, _sta_ptk_pn, _sta_sealed)) return -1;
      return sta_tx_frame(_sta_sealed.data(), _sta_sealed.size(), rate, false, ac, kick) ? 0 : -1;
    }
    return sta_tx_frame(frame, len, rate, encrypt, ac, kick) ? 0 : -1;
  }
  return -1;
}

bool IwmDevice::sta_tx_frame(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt, uint8_t ac, bool kick) {
  if (!_sta_active || _fw_error || len < 24 || len > 2304) return false;
  if (ac >= IWM_AC_NUM) ac = IWM_AC_BE;
  TxRing &ring = _sta_q[ac];
  if (ring.queued >= IWM_TX_RING_COUNT - 2) return false;
  if (!ring.desc) return false;

  const bool mgmt = (frame[0] & 0x0c) == 0x00;
  const size_t hdrlen = sta_hdrlen(frame, len);
  if (hdrlen < 24 || hdrlen > len) return false;
  const bool multicast = (frame[4] & 1) != 0;
  const bool protected_frame = (frame[1] & 0x40) != 0;
  const bool do_encrypt = encrypt && !mgmt && protected_frame;

  uint8_t full[2304 + 8];
  size_t tx_hdrlen = hdrlen;
  size_t full_len = len;
  uint8_t key16[16]{};
  if (do_encrypt) {
    const bool group = multicast && _sta_gtk_valid;
    uint64_t pn;
    if (group) {
      key16[0] = 0; /* silence */
      std::memcpy(key16, _sta_gtk, 16);
      pn = ++_sta_gtk_pn;
      full[hdrlen + 0] = uint8_t(pn);
      full[hdrlen + 1] = uint8_t(pn >> 8);
      full[hdrlen + 2] = 0;
      full[hdrlen + 3] = uint8_t((_sta_gtk_idx << 6) | 0x20);
      full[hdrlen + 4] = uint8_t(pn >> 16);
      full[hdrlen + 5] = uint8_t(pn >> 24);
      full[hdrlen + 6] = uint8_t(pn >> 32);
      full[hdrlen + 7] = uint8_t(pn >> 40);
    } else {
      if (!_sta_ptk_valid) return false;
      std::memcpy(key16, _sta_ptk, 16);
      pn = ++_sta_ptk_pn;
      full[hdrlen + 0] = uint8_t(pn);
      full[hdrlen + 1] = uint8_t(pn >> 8);
      full[hdrlen + 2] = 0;
      full[hdrlen + 3] = 0x20;
      full[hdrlen + 4] = uint8_t(pn >> 16);
      full[hdrlen + 5] = uint8_t(pn >> 24);
      full[hdrlen + 6] = uint8_t(pn >> 32);
      full[hdrlen + 7] = uint8_t(pn >> 40);
    }
    std::memcpy(full, frame, hdrlen);
    std::memcpy(full + hdrlen + 8, frame + hdrlen, len - hdrlen);
    tx_hdrlen = hdrlen + 8;
    full_len = len + 8;
  } else {
    std::memcpy(full, frame, len);
  }

  const uint16_t idx = ring.cur;
  DmaBuf cmd_buf = ring.cmd_buf[idx];
  DmaBuf pay_buf = ring.tx_payload[idx];
  if (!cmd_buf || !pay_buf) return false;
  auto *devcmd = reinterpret_cast<iwm_device_cmd *>(cmd_buf.va);
  std::memset(devcmd, 0, sizeof(iwm_cmd_header) + sizeof(iwm_tx_cmd) + tx_hdrlen + 4);
  devcmd->hdr.code = IWM_TX_CMD;
  devcmd->hdr.flags = 0;
  devcmd->hdr.idx = static_cast<uint8_t>(idx);
  devcmd->hdr.qid = ring.qid;

  auto *tx = reinterpret_cast<iwm_tx_cmd *>(devcmd->data);
  tx->len = htole16(static_cast<uint16_t>(full_len));
  tx->sta_id = IWM_STATION_ID;
  tx->tid_tspec = static_cast<uint8_t>(mgmt ? IWM_MAX_TID_COUNT : IWM_TID_NON_QOS);
  tx->life_time = htole32(IWM_TX_CMD_LIFE_TIME_INFINITE);
  tx->rts_retry_limit = mgmt ? 7 : 7;
  tx->data_retry_limit = mgmt ? 3 : 7;
  tx->pm_frame_timeout = htole16(mgmt ? 2 : 0);
  const uint32_t mgmt_rate = (_sta_params.channel <= 14 ? (0x0Au | IWM_RATE_MCS_CCK_MSK) : 0x0Du) |
                             ((valid_tx_ant() & 1u) ? IWM_RATE_MCS_ANT_A_MSK : IWM_RATE_MCS_ANT_B_MSK);
  tx->rate_n_flags = htole32(mgmt ? mgmt_rate : sta_tx_rate(rate));
  uint32_t flags = IWM_TX_CMD_FLG_ACK | IWM_TX_CMD_FLG_SEQ_CTL;
  if (do_encrypt) {
    tx->sec_ctl = IWM_TX_CMD_SEC_CCM;
    std::memcpy(tx->key, key16, 16);
  }

  const uint64_t scratch_pa = cmd_buf.pa + sizeof(iwm_cmd_header) + offsetof(iwm_tx_cmd, scratch);
  tx->dram_lsb_ptr = htole32(static_cast<uint32_t>(scratch_pa & 0xFFFFFFFFu));
  tx->dram_msb_ptr = iwm_get_dma_hi_addr(scratch_pa);

  constexpr size_t tbk0 = 20; /* matches kTxTb0Size in iwm.cpp */
  const size_t raw_tb1 = sizeof(iwm_cmd_header) + sizeof(iwm_tx_cmd) + tx_hdrlen - tbk0;
  const size_t tb1_len = (raw_tb1 + 3u) & ~size_t(3u);
  if (tb1_len != raw_tb1) {
    flags |= IWM_TX_CMD_FLG_MH_PAD;
    tx->offload_assist |= htole16(IWM_TX_CMD_OFFLD_PAD);
  }
  tx->tx_flags = htole32(flags);

  std::memcpy(devcmd->data + sizeof(iwm_tx_cmd), full, tx_hdrlen);
  const size_t body_len = full_len - tx_hdrlen;
  if (body_len > 0) std::memcpy(pay_buf.va, full + tx_hdrlen, body_len);

  auto *descs = reinterpret_cast<iwm_tfd *>(ring.desc.va);
  iwm_tfd &d = descs[idx];
  std::memset(&d, 0, sizeof(d));
  d.tbs[0].lo = htole32(static_cast<uint32_t>(cmd_buf.pa & 0xFFFFFFFFu));
  d.tbs[0].hi_n_len = htole16(static_cast<uint16_t>(iwm_get_dma_hi_addr(cmd_buf.pa) | (tbk0 << 4)));
  const uint64_t tb1_pa = cmd_buf.pa + tbk0;
  d.tbs[1].lo = htole32(static_cast<uint32_t>(tb1_pa & 0xFFFFFFFFu));
  d.tbs[1].hi_n_len = htole16(static_cast<uint16_t>(iwm_get_dma_hi_addr(tb1_pa) | (tb1_len << 4)));
  if (body_len > 0) {
    d.tbs[2].lo = htole32(static_cast<uint32_t>(pay_buf.pa & 0xFFFFFFFFu));
    d.tbs[2].hi_n_len = htole16(static_cast<uint16_t>(iwm_get_dma_hi_addr(pay_buf.pa) | (body_len << 4)));
    d.num_tbs = 3;
  } else {
    d.num_tbs = 2;
  }
  MemoryBarrier();

  /* The BC table entry must include the 8-byte MIC the firmware appends. */
  const uint16_t bc_len = static_cast<uint16_t>(full_len + (do_encrypt ? 8 : 0));
  update_sched(ring.qid, idx, IWM_STATION_ID, bc_len);
  ring.cur = static_cast<uint16_t>((ring.cur + 1) % IWM_TX_RING_COUNT);
  ring.queued++;
  _sta_tx_submitted++;
  if (mgmt && _sta_tx_submitted <= 16) {
    _log("station: tx-mgmt qid=" + std::to_string(ring.qid) + " idx=" + std::to_string(idx) +
         " len=" + std::to_string(len) + " tb1=" + std::to_string(tb1_len) +
         " rate=0x" + [&]{ char b[12]; std::snprintf(b, sizeof(b), "%x", le32toh(tx->rate_n_flags)); return std::string(b); }());
  }
  if (mgmt && _sta_tx_submitted == 1) {
    std::string hx;
    const auto *rawb = reinterpret_cast<const uint8_t *>(devcmd);
    const size_t dumpn = sizeof(iwm_cmd_header) + sizeof(iwm_tx_cmd) + tx_hdrlen;
    for (size_t i = 0; i < dumpn; i++) {
      char hb[4]; std::snprintf(hb, sizeof(hb), "%02x", rawb[i]);
      hx += hb;
      if (i % 16 == 15) hx += ' ';
    }
    char tfb[256];
    std::snprintf(tfb, sizeof(tfb),
                  " tbs=%u t0=%08x/%04x t1=%08x/%04x t2=%08x/%04x cmdpa=%llx paypa=%llx",
                  unsigned(d.num_tbs), le32toh(d.tbs[0].lo), le16toh(d.tbs[0].hi_n_len),
                  le32toh(d.tbs[1].lo), le16toh(d.tbs[1].hi_n_len),
                  le32toh(d.tbs[2].lo), le16toh(d.tbs[2].hi_n_len),
                  (unsigned long long)cmd_buf.pa, (unsigned long long)pay_buf.pa);
    _log("station: TXDUMP " + hx + tfb);
  }
  if (kick) {
    MemoryBarrier();
    wr(IWM_HBUS_TARG_WRPTR, (uint32_t(ring.qid) << 8) | ring.cur);
  } else {
    /* WifiStation::flush_tx() batches frames and calls sta_kick_tx() once:
     * one regproxy doorbell write per frame cost ~1600 DeviceIoControl/s on
     * download (Windows' TCP ACKs). */
    _sta_tx_kick_mask |= static_cast<uint8_t>(1u << ac);
  }
  return true;
}

void IwmDevice::sta_kick_tx() {
  const uint8_t mask = _sta_tx_kick_mask;
  if (!mask) return;
  _sta_tx_kick_mask = 0;
  if (!_sta_active || _fw_error) return;
  MemoryBarrier();
  for (unsigned ac = 0; ac < IWM_AC_NUM; ac++) {
    if (!(mask & (1u << ac))) continue;
    const TxRing &ring = _sta_q[ac];
    wr(IWM_HBUS_TARG_WRPTR, (uint32_t(ring.qid) << 8) | ring.cur);
  }
}

bool IwmDevice::sta_do_add_rx_ba(unsigned tid, uint16_t ssn, uint16_t window) {
  if (!_sta_active || !_sta_assoc) return false;
  if (tid >= 8) return false;
  if ((_sta_ba_tids >> tid) & 1) {
    const uint8_t old = _sta_baid[tid];
    if (old != 0xff) _reorder.close(old);
    _sta_ba_tids &= static_cast<uint8_t>(~(1u << tid));
    _sta_baid[tid] = 0xff;
  }
  iwm_add_sta_cmd cmd{};
  cmd.sta_id = IWM_STATION_ID;
  cmd.station_type = IWM_STA_LINK;
  cmd.mac_id_n_color = htole32(kStaMacId);
  cmd.add_modify = IWM_STA_MODE_MODIFY;
  cmd.modify_mask = IWM_STA_MODIFY_ADD_BA_TID;
  cmd.add_immediate_ba_tid = static_cast<uint8_t>(tid);
  cmd.add_immediate_ba_ssn = htole16(ssn);
  cmd.rx_ba_window = htole16(window);
  cmd.tid_disable_tx = htole16(0xffff);
  uint32_t status = IWM_ADD_STA_SUCCESS;
  int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &status);
  if (err || (status & IWM_ADD_STA_STATUS_MASK) != IWM_ADD_STA_SUCCESS ||
      !(status & IWM_ADD_STA_BAID_VALID_MASK)) {
    _log("station: ADD_BA tid=" + std::to_string(tid) + " refused err=" + std::to_string(err) +
         " status=0x" + sta_hex32(status));
    return false;
  }
  const unsigned baid = (status & IWM_ADD_STA_BAID_MASK) >> IWM_ADD_STA_BAID_SHIFT;
  if (baid >= 0x7fu || baid >= RxReorder::kMaxBaid) {
    _log("station: ADD_BA tid=" + std::to_string(tid) + " bad baid " + std::to_string(baid));
    return false;
  }
  _sta_baid[tid] = static_cast<uint8_t>(baid);
  _sta_ba_tids |= static_cast<uint8_t>(1u << tid);
  _reorder.open(baid, ssn, window, RxReorder::kAwdlTimeoutUs);
  _log("station: RX BA tid=" + std::to_string(tid) + " ssn=" + std::to_string(ssn) + " win=" +
       std::to_string(window) + " baid=" + std::to_string(baid));
  return true;
}

bool IwmDevice::sta_do_remove_rx_ba(unsigned tid) {
  if (tid >= 8) return false;
  if (((_sta_ba_tids >> tid) & 1) && _sta_active && _sta_assoc && !_fw_error) {
    iwm_add_sta_cmd cmd{};
    cmd.sta_id = IWM_STATION_ID;
    cmd.station_type = IWM_STA_LINK;
    cmd.mac_id_n_color = htole32(kStaMacId);
    cmd.add_modify = IWM_STA_MODE_MODIFY;
    cmd.modify_mask = IWM_STA_MODIFY_REMOVE_BA_TID;
    cmd.remove_immediate_ba_tid = static_cast<uint8_t>(tid);
    cmd.tid_disable_tx = htole16(0xffff);
    uint32_t status = IWM_ADD_STA_SUCCESS;
    int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &status);
    if (err) _log("station: REMOVE_BA tid=" + std::to_string(tid) + " refused (" + std::to_string(err) + ")");
  }
  if ((_sta_ba_tids >> tid) & 1) {
    if (_sta_baid[tid] != 0xff) _reorder.close(_sta_baid[tid]);
    _sta_baid[tid] = 0xff;
    _sta_ba_tids &= static_cast<uint8_t>(~(1u << tid));
  }
  return true;
}

bool IwmDevice::sta_add_rx_ba(unsigned tid, uint16_t ssn, uint16_t window) {
  if (!_sta_active || !_sta_assoc || _sta_leave_pending) return false;
  if (_active_rx_cb) {
    _sta_ba_pending.push_back({true, tid, ssn, window});
    return true;
  }
  return sta_do_add_rx_ba(tid, ssn, window);
}

bool IwmDevice::sta_remove_rx_ba(unsigned tid) {
  if (_active_rx_cb) {
    _sta_ba_pending.push_back({false, tid, 0, 0});
    return true;
  }
  return sta_do_remove_rx_ba(tid);
}

void IwmDevice::sta_service() {
  if (_active_rx_cb) return;
  if (_sta_leave_pending) {
    _sta_leave_pending = false;
    sta_teardown(true);
    return;
  }
  if (!_sta_active) {
    _sta_ba_pending.clear();
    return;
  }
  while (!_sta_ba_pending.empty()) {
    PendingStaBa b = _sta_ba_pending.front();
    _sta_ba_pending.pop_front();
    if (b.add) sta_do_add_rx_ba(b.tid, b.ssn, b.window);
    else sta_do_remove_rx_ba(b.tid);
  }
}

void IwmDevice::sta_teardown(bool full) {
  (void)full;
  _log("station: teardown begin CSR_INT=" + sta_hex32(rd(IWM_CSR_INT)) +
       " FH_INT=" + sta_hex32(rd(IWM_CSR_FH_INT_STATUS)) + " fw_error=" + std::to_string(_fw_error));
  if (!_fw_error) dump_fw_error();
  _sta_ba_pending.clear();
  if (_fw_error) {
    _sta_agg_active = false;
    _sta_agg_queue_enabled = false;
    reset_tx_ring(_sta_aggq);
    _sta_active = false;
    _sta_assoc = false;
    _sta_time_event_active = false;
    _sta_mac_added = false;
    _sta_binding_added = false;
    _sta_shared_binding = false;
    _sta_ptk_valid = _sta_gtk_valid = false;
    _sta_ba_tids = 0;
    std::memset(_sta_baid, 0xff, sizeof(_sta_baid));
    for (auto &r : _sta_q) reset_tx_ring(r);
    return;
  }
  if (_sta_time_event_active) sta_unprotect_session();
  for (unsigned tid = 0; tid < 8; tid++) {
    if ((_sta_ba_tids >> tid) & 1) sta_do_remove_rx_ba(tid);
  }
  if (_sta_agg_active || _sta_agg_queue_enabled) sta_tx_agg_enable(false);
  if (_sta_active || _sta_mac_added) {
    if (_sta_active) {
      for (unsigned i = 0; i < IWM_AC_NUM; i++)
        disable_txq(IWM_STATION_ID, static_cast<uint8_t>(IWM_DQA_MIN_MGMT_QUEUE + i), IWM_TID_NON_QOS);
    }
    if (_sta_mac_added && full) {
      iwm_rm_sta_cmd rm{};
      rm.sta_id = IWM_STATION_ID;
      const int err = send_cmd(IWM_REMOVE_STA, &rm, sizeof(rm), false, nullptr);
      if (err) _log("station: REMOVE_STA refused (" + std::to_string(err) + ")");
    }
    if (_sta_binding_added) {
      if (_sta_shared_binding) {
        send_binding_shared(false);
      } else {
        /* Restore 100% quota to binding 0 BEFORE removing binding 1. */
        send_time_quota(false);
        send_binding_sta(IWM_FW_CTXT_ACTION_REMOVE, _sta_params.channel);
      }
      _sta_binding_added = false;
      _sta_shared_binding = false;
    }
    if (_sta_mac_added) {
      send_mac_ctxt_sta(IWM_FW_CTXT_ACTION_REMOVE, _sta_params, false, 0, 0, 0);
      _sta_mac_added = false;
    }
    for (auto &r : _sta_q) reset_tx_ring(r);
    /* Give the listener IN_PROMISC back unless an AWDL RX BA session needs
     * it off (same rule as set_promiscuous). */
    if (_mac_added && !_fw_error) {
      const bool want = !_ba_station;
      if (want != _promisc) {
        _promisc = want;
        send_mac_ctxt(IWM_FW_CTXT_ACTION_MODIFY, _mon_mac.data());
      }
    }
  }
  _sta_active = false;
  _sta_assoc = false;
  _sta_shared_binding = false;
  _sta_ptk_valid = _sta_gtk_valid = false;
  _sta_ba_tids = 0;
  std::memset(_sta_baid, 0xff, sizeof(_sta_baid));
}

void IwmDevice::sta_leave() {
  _sta_pair.clear();
  _sta_group.clear();
  _sta_pmf = false;
  if (_active_rx_cb) {
    /* Defer the teardown out of the RX callback, but keep _sta_active set:
     * sta_teardown() uses it to decide whether the TX queues, aggregation
     * queue and RX BA sessions have to be torn down. TX submission is stopped
     * by _sta_leave_pending (see sta_tx_has_room / sta_add_rx_ba). */
    _sta_assoc = false;
    _sta_leave_pending = true;
    return;
  }
  _sta_leave_pending = false;
  sta_teardown(true);
}

/* ---- Station TX A-MPDU aggregation on TID 0 (DQA queue 11) ----
 * Mirrors the AWDL aggregate queue (queue 10) in iwm.cpp: an aggregating SCD
 * queue bound to TID 0 whose frames the firmware packs into A-MPDUs until
 * agg_frame_cnt_limit (63) or agg_time_limit. The host negotiated the TX
 * Block Ack with the AP (wifi_sta.cpp) and stamped sequence numbers itself
 * (transmit_qos_agg), so TX_CMD goes out without SEQ_CTL and with STA_RATE so
 * the LQ rate ladder applies. */

bool IwmDevice::sta_tx_agg_setup() {
  if (!_sta_active || !_sta_assoc || !healthy()) return false;
  reset_tx_ring(_sta_aggq);
  _sta_agg_seq = 0;
  return true;
}

bool IwmDevice::sta_tx_agg_flush() {
  if (!_sta_agg_queue_enabled || !healthy()) {
    _sta_aggq.tail = _sta_aggq.cur;
    _sta_aggq.queued = 0;
    return true;
  }
  iwm_tx_path_flush_cmd_v1 cmd{};
  cmd.queues_ctl = htole32(1u << _sta_aggqid);
  cmd.flush_ctl = htole16(IWM_DUMP_TX_FIFO_FLUSH);
  const int err = send_cmd(IWM_TXPATH_FLUSH, &cmd, sizeof(cmd), false);
  while (_sta_aggq.tail != _sta_aggq.cur) {
    reset_sched(_sta_aggqid, _sta_aggq.tail, IWM_STATION_ID);
    _sta_aggq.tail = static_cast<uint16_t>((_sta_aggq.tail + 1u) % IWM_TX_RING_COUNT);
  }
  _sta_aggq.queued = 0;
  return err == 0;
}

bool IwmDevice::sta_tx_agg_enable(bool on) {
  if (!_sta_active || !healthy()) {
    if (!on) {
      _sta_agg_active = false;
      _sta_agg_queue_enabled = false;
      reset_tx_ring(_sta_aggq);
    }
    return !on;
  }
  if (on) {
    if (_sta_agg_active) return true;
    reset_tx_ring(_sta_aggq);
    if (!enable_txq(IWM_STATION_ID, _sta_aggqid, IWM_TX_FIFO_BE, static_cast<uint16_t>(_sta_agg_seq & 0x0FFFu), 0, 1)) {
      _log("station: TX agg enable_txq qid=" + std::to_string(_sta_aggqid) + " refused");
      return false;
    }
    _sta_agg_queue_enabled = true;
    iwm_add_sta_cmd cmd{};
    cmd.sta_id = IWM_STATION_ID;
    cmd.mac_id_n_color = htole32(kStaMacId);
    cmd.add_modify = IWM_STA_MODE_MODIFY;
    cmd.modify_mask = IWM_STA_MODIFY_QUEUES | IWM_STA_MODIFY_TID_DISABLE_TX;
    /* Keep the station's four AC queues (5..8) and add the aggregate queue. */
    cmd.tfd_queue_msk = htole32((0xfu << IWM_DQA_MIN_MGMT_QUEUE) | (1u << _sta_aggqid));
    cmd.tid_disable_tx = htole16(0xFFFEu); /* enable TID 0 TX A-MPDU */
    uint32_t st = IWM_ADD_STA_SUCCESS;
    const int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
    if (err || (st & IWM_ADD_STA_STATUS_MASK) != IWM_ADD_STA_SUCCESS) {
      _log("station: TX agg ADD_STA enable failed err=" + std::to_string(err) + " status=" + sta_hex32(st));
      disable_txq(IWM_STATION_ID, _sta_aggqid, 0);
      _sta_agg_queue_enabled = false;
      return false;
    }
    _sta_agg_active = true;
    _log("station: TX agg queue " + std::to_string(_sta_aggqid) + " enabled (TID 0, seq " +
         std::to_string(_sta_agg_seq) + ")");
    return true;
  }
  if (!_sta_agg_active && !_sta_agg_queue_enabled) return true;
  if (_sta_agg_queue_enabled) sta_tx_agg_flush();
  {
    /* Disable TID 0 TX A-MPDU first (without IWM_STA_MODIFY_QUEUES), then
     * disable SCD queue 11 — same order the AWDL path needs on 9000 DQA. */
    iwm_add_sta_cmd cmd{};
    cmd.sta_id = IWM_STATION_ID;
    cmd.mac_id_n_color = htole32(kStaMacId);
    cmd.add_modify = IWM_STA_MODE_MODIFY;
    cmd.modify_mask = IWM_STA_MODIFY_TID_DISABLE_TX;
    cmd.tid_disable_tx = htole16(0xFFFFu);
    uint32_t st = IWM_ADD_STA_SUCCESS;
    send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
  }
  if (_sta_agg_queue_enabled) disable_txq(IWM_STATION_ID, _sta_aggqid, 0);
  _sta_agg_active = false;
  _sta_agg_queue_enabled = false;
  reset_tx_ring(_sta_aggq);
  return true;
}

int IwmDevice::sta_transmit_agg(const uint8_t *frame, size_t len, bool encrypt, bool kick) {
  if (!_sta_active || _fw_error || !_sta_agg_active || !_sta_agg_queue_enabled) return -1;
  if (!frame || len < 26 || len > 2304) return -1;
  if (_sta_aggq.queued >= IWM_TX_RING_COUNT - 4) return -1;
  if (!_sta_aggq.desc) return -1;
  if (encrypt && _sta_pair.gcmp()) {
    if (!_sta_pair.protect(frame, len, _sta_ptk_pn, _sta_sealed) || _sta_sealed.size() > 2304) return -1;
    frame = _sta_sealed.data();
    len = _sta_sealed.size();
    encrypt = false;
  }

  const size_t hdrlen = sta_hdrlen(frame, len);
  if (hdrlen < 26 || hdrlen > len) return -1;
  const bool protected_frame = (frame[1] & 0x40) != 0;
  const bool do_encrypt = encrypt && protected_frame;

  uint8_t full[2304 + 8];
  size_t tx_hdrlen = hdrlen;
  size_t full_len = len;
  uint8_t key16[16]{};
  if (do_encrypt) {
    if (!_sta_ptk_valid) return -1;
    std::memcpy(key16, _sta_ptk, 16);
    const uint64_t pn = ++_sta_ptk_pn;
    full[hdrlen + 0] = uint8_t(pn);
    full[hdrlen + 1] = uint8_t(pn >> 8);
    full[hdrlen + 2] = 0;
    full[hdrlen + 3] = 0x20;
    full[hdrlen + 4] = uint8_t(pn >> 16);
    full[hdrlen + 5] = uint8_t(pn >> 24);
    full[hdrlen + 6] = uint8_t(pn >> 32);
    full[hdrlen + 7] = uint8_t(pn >> 40);
    std::memcpy(full, frame, hdrlen);
    std::memcpy(full + hdrlen + 8, frame + hdrlen, len - hdrlen);
    tx_hdrlen = hdrlen + 8;
    full_len = len + 8;
  } else {
    std::memcpy(full, frame, len);
  }
  /* The sequence number is ours (no TX_CMD_FLG_SEQ_CTL); keep it aligned
   * with the SCD queue's SSN started at sta_tx_agg_enable(). */
  const uint16_t sc = static_cast<uint16_t>((_sta_agg_seq & 0x0FFFu) << 4);
  full[22] = static_cast<uint8_t>(sc & 0xFFu);
  full[23] = static_cast<uint8_t>(sc >> 8);

  const uint16_t idx = _sta_aggq.cur;
  DmaBuf cmd_buf = _sta_aggq.cmd_buf[idx];
  DmaBuf pay_buf = _sta_aggq.tx_payload[idx];
  if (!cmd_buf || !pay_buf) return -1;
  auto *devcmd = reinterpret_cast<iwm_device_cmd *>(cmd_buf.va);
  std::memset(devcmd, 0, sizeof(iwm_cmd_header) + sizeof(iwm_tx_cmd) + tx_hdrlen + 4);
  devcmd->hdr.code = IWM_TX_CMD;
  devcmd->hdr.flags = 0;
  devcmd->hdr.idx = static_cast<uint8_t>(idx);
  devcmd->hdr.qid = _sta_aggq.qid;

  auto *tx = reinterpret_cast<iwm_tx_cmd *>(devcmd->data);
  tx->len = htole16(static_cast<uint16_t>(full_len));
  tx->sta_id = IWM_STATION_ID;
  tx->tid_tspec = 0; /* TID 0 QoS data */
  tx->initial_rate_index = 0;
  tx->life_time = htole32(IWM_TX_CMD_LIFE_TIME_INFINITE);
  tx->rts_retry_limit = 7;
  tx->data_retry_limit = 15;
  if (do_encrypt) {
    tx->sec_ctl = IWM_TX_CMD_SEC_CCM;
    std::memcpy(tx->key, key16, 16);
  }
  uint32_t flags = IWM_TX_CMD_FLG_ACK | IWM_TX_CMD_FLG_STA_RATE;
  const uint64_t scratch_pa = cmd_buf.pa + sizeof(iwm_cmd_header) + offsetof(iwm_tx_cmd, scratch);
  tx->dram_lsb_ptr = htole32(static_cast<uint32_t>(scratch_pa & 0xFFFFFFFFu));
  tx->dram_msb_ptr = iwm_get_dma_hi_addr(scratch_pa);

  constexpr size_t tbk0 = 20; /* matches kTxTb0Size in iwm.cpp */
  const size_t raw_tb1 = sizeof(iwm_cmd_header) + sizeof(iwm_tx_cmd) + tx_hdrlen - tbk0;
  const size_t tb1_len = (raw_tb1 + 3u) & ~size_t(3u);
  if (tb1_len != raw_tb1) {
    flags |= IWM_TX_CMD_FLG_MH_PAD;
    tx->offload_assist |= htole16(IWM_TX_CMD_OFFLD_PAD);
  }
  tx->tx_flags = htole32(flags);

  std::memcpy(devcmd->data + sizeof(iwm_tx_cmd), full, tx_hdrlen);
  const size_t body_len = full_len - tx_hdrlen;
  if (body_len > 0) std::memcpy(pay_buf.va, full + tx_hdrlen, body_len);

  auto *descs = reinterpret_cast<iwm_tfd *>(_sta_aggq.desc.va);
  iwm_tfd &d = descs[idx];
  std::memset(&d, 0, sizeof(d));
  d.tbs[0].lo = htole32(static_cast<uint32_t>(cmd_buf.pa & 0xFFFFFFFFu));
  d.tbs[0].hi_n_len = htole16(static_cast<uint16_t>(iwm_get_dma_hi_addr(cmd_buf.pa) | (tbk0 << 4)));
  const uint64_t tb1_pa = cmd_buf.pa + tbk0;
  d.tbs[1].lo = htole32(static_cast<uint32_t>(tb1_pa & 0xFFFFFFFFu));
  d.tbs[1].hi_n_len = htole16(static_cast<uint16_t>(iwm_get_dma_hi_addr(tb1_pa) | (tb1_len << 4)));
  if (body_len > 0) {
    d.tbs[2].lo = htole32(static_cast<uint32_t>(pay_buf.pa & 0xFFFFFFFFu));
    d.tbs[2].hi_n_len = htole16(static_cast<uint16_t>(iwm_get_dma_hi_addr(pay_buf.pa) | (body_len << 4)));
    d.num_tbs = 3;
  } else {
    d.num_tbs = 2;
  }
  MemoryBarrier();

  /* The BC table entry must include the 8-byte MIC the firmware appends. */
  const uint16_t bc_len = static_cast<uint16_t>(full_len + (do_encrypt ? 8 : 0));
  update_sched(_sta_aggq.qid, idx, IWM_STATION_ID, bc_len);
  _sta_aggq.cur = static_cast<uint16_t>((_sta_aggq.cur + 1u) % IWM_TX_RING_COUNT);
  _sta_aggq.queued++;
  _sta_agg_seq = static_cast<uint16_t>((_sta_agg_seq + 1u) & 0x0FFFu);
  _sta_agg_submitted++;
  if (kick) sta_kick_tx_agg();
  return 0;
}

void IwmDevice::sta_kick_tx_agg() {
  if (!_sta_agg_queue_enabled || !healthy()) return;
  MemoryBarrier();
  wr(IWM_HBUS_TARG_WRPTR, (uint32_t(_sta_aggq.qid) << 8) | _sta_aggq.cur);
}
