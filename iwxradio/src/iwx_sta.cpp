// SPDX-License-Identifier: GPL-2.0-only
/*
 * The station beside the AWDL listener: firmware side.
 *
 * The context layout is ForbiddenItlwm 0.6.0's coex mode turned around (there
 * the station is macOS's and the listener is added beside it; here the
 * listener comes first): MAC 1 is IWX_FW_MAC_TYPE_BSS_STA on TSF B, the access
 * point is firmware station 0, and its frames go through one queue on the
 * management TID, as itlwm sends every non-aggregated frame. On another
 * channel than the listener the station gets PHY 1 and binding 1 and the
 * firmware shares the air between the bindings; on the same channel it joins
 * binding 0. The commands follow itlwm's iwx_auth / iwx_run / iwx_set_key.
 */
#include "iwx.h"
#include "iwx_igtk_cmd.h"
#include "iwx_mld_cmd.h"

#include "plat.h"

#include <cstring>

#include "iwxreg.h"
#include "sta_tx_policy.h"

namespace {

constexpr unsigned kStaMac = 1;
constexpr unsigned kStaPhy = 1;
constexpr unsigned kStaBinding = 1;
constexpr unsigned kStaLink = 1;

/* LOW_LATENCY_CMD (MAC_CONF_GROUP 0x3, cmd 0x3): tells DYNAMIC_QUOTA firmware
 * which MAC context needs low-latency airtime scheduling. */
constexpr uint8_t kIwxLowLatencyCmd = 0x03;
struct IwxMacLowLatencyCmd {
  uint32_t mac_id;
  uint8_t low_latency_rx;
  uint8_t low_latency_tx;
  uint16_t reserved;
};
static_assert(sizeof(IwxMacLowLatencyCmd) == 8, "LOW_LATENCY_CMD v1 ABI");

/* MLD link HE fields (Linux enum iwl_link_ctx_modify_flags / iwl_link_ctx_flags). */
constexpr uint32_t kLinkModifyHeParams = 1u << 5;
constexpr uint32_t kLinkFlgBssColorDis = 1u << 0;
constexpr uint32_t kLinkFlgMuEdcaCw = 1u << 1;
constexpr uint32_t kLinkFlgRu2MhzBlock = 1u << 2;
constexpr uint32_t kLinkFlgNdpFeedback = 1u << 3;

/* EDCA defaults for a station (802.11-2016 table 9-137), per firmware AC. */
struct Edca {
  uint16_t cw_min, cw_max;
  uint8_t aifsn;
  uint16_t txop_32us;
  uint8_t fifo;
};
const Edca kEdca[IWX_AC_NUM] = {
    /* IWX_AC_BK */ {15, 1023, 7, 0, IWX_GEN2_EDCA_TX_FIFO_BK},
    /* IWX_AC_BE */ {15, 1023, 3, 0, IWX_GEN2_EDCA_TX_FIFO_BE},
    /* IWX_AC_VI */ {7, 15, 2, 94, IWX_GEN2_EDCA_TX_FIFO_VI},
    /* IWX_AC_VO */ {3, 7, 2, 47, IWX_GEN2_EDCA_TX_FIFO_VO},
};

} // namespace

int IwxDevice::sta_mac_cmd(uint32_t action, bool assoc) {
  iwx_mac_ctx_cmd cmd{};
  cmd.id_and_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
  cmd.action = htole32(action);
  if (action == IWX_FW_CTXT_ACTION_REMOVE)
    return send_cmd(IWX_MAC_CONTEXT_CMD, &cmd, sizeof(cmd), false, nullptr);
  cmd.mac_type = htole32(IWX_FW_MAC_TYPE_BSS_STA);
  cmd.tsf_id = htole32(IWX_TSF_ID_B);
  std::memcpy(cmd.node_addr, _sta.addr, 6);
  std::memcpy(cmd.bssid_addr, _sta.bssid, 6);
  cmd.cck_rates = htole32(_sta.channel <= 14 ? 0x0f : 0);
  cmd.ofdm_rates = htole32(0x15); /* 6, 12, 24: the mandatory set */
  cmd.short_slot = htole32(_sta.channel > 14 ? IWX_MAC_FLG_SHORT_SLOT : 0);
  for (unsigned ac = 0; ac < IWX_AC_NUM; ac++) {
    cmd.ac[ac].cw_min = htole16(kEdca[ac].cw_min);
    cmd.ac[ac].cw_max = htole16(kEdca[ac].cw_max);
    cmd.ac[ac].aifsn = kEdca[ac].aifsn;
    cmd.ac[ac].fifos_mask = static_cast<uint8_t>(1u << kEdca[ac].fifo);
    cmd.ac[ac].edca_txop = htole16(static_cast<uint16_t>(kEdca[ac].txop_32us * 32));
  }
  cmd.qos_flags = htole32(IWX_MAC_QOS_FLG_UPDATE_EDCA | (_sta.ht ? IWX_MAC_QOS_FLG_TGN : 0u));
  cmd.filter_flags = htole32(IWX_MAC_FILTER_ACCEPT_GRP | (assoc ? 0u : IWX_MAC_FILTER_IN_BEACON) |
                             (assoc && _sta.he ? static_cast<uint32_t>(IWX_MAC_FILTER_IN_11AX) : 0u));
  if (assoc) {
    const uint32_t bi = _sta.beacon_int ? _sta.beacon_int : 100;
    cmd.sta.is_assoc = htole32(1);
    cmd.sta.bi = htole32(bi);
    cmd.sta.bi_reciprocal = htole32(iwx_reciprocal(bi));
    cmd.sta.dtim_interval = htole32(bi * (_sta_dtim ? _sta_dtim : 1));
    cmd.sta.dtim_reciprocal = htole32(iwx_reciprocal(bi * (_sta_dtim ? _sta_dtim : 1)));
    cmd.sta.listen_interval = htole32(10);
    cmd.sta.assoc_id = htole32(_sta_aid);
  }
  return send_cmd(IWX_MAC_CONTEXT_CMD, &cmd, sizeof(cmd), false, nullptr);
}

void IwxDevice::update_dynamic_quota_priority(bool clear) {
  if ((mld_path() && !_be201_txagg) || _fw_error || _ll_unsupported ||
      !_fw.has_capa(IWX_UCODE_TLV_CAPA_DYNAMIC_QUOTA))
    return;
  uint8_t ver = cmd_version(IWX_MAC_CONF_GROUP, kIwxLowLatencyCmd);
  if (ver == IWX_FW_CMD_VER_UNKNOWN) ver = 1;
  if (ver != 1) return;

  bool want_sta = false, want_awdl = false;
  if (!clear && _be201_txagg) {
    const auto target = be201::low_latency_target(_be201_txagg, _sta_assoc, _sta_mac_added,
        _sta_shared_binding, _mac_added, _awdl_transfer_active, _sta_paused);
    want_sta = target == be201::Priority::Station;
    want_awdl = target == be201::Priority::Awdl;
  } else if (!clear) {
    const bool cross_sta = _sta_assoc && _sta_mac_added && !_sta_shared_binding && !_sta_paused;
    want_sta = cross_sta && !_awdl_transfer_active;
    want_awdl = cross_sta && _awdl_transfer_active && _mac_added;
  }

  const auto send_ll = [&](uint32_t mac_id, bool on) -> int {
    IwxMacLowLatencyCmd ll{};
    ll.mac_id = htole32(mac_id);
    ll.low_latency_rx = on ? 1 : 0;
    ll.low_latency_tx = on ? 1 : 0;
    return send_cmd(iwx_cmd_id(kIwxLowLatencyCmd, IWX_MAC_CONF_GROUP, 0), &ll, sizeof(ll), true, nullptr);
  };

  if (_ll_awdl_on && !want_awdl) {
    if (!_mac_added || send_ll(0, false) == 0) _ll_awdl_on = false;
    else if (_be201_txagg) {
      _log("station: AWDL low-latency quota release refused");
      return;
    }
  }
  if (_ll_sta_on && !want_sta) {
    if (!_sta_mac_added || send_ll(kStaMac, false) == 0) _ll_sta_on = false;
    else if (_be201_txagg) {
      _log("station: Wi-Fi low-latency quota release refused");
      return;
    }
  }
  if (!_ll_sta_on && want_sta) {
    if (const int e = send_ll(kStaMac, true)) {
      _ll_unsupported = true;
      _log("station: low-latency quota refused (" + std::to_string(e) + ")");
    } else {
      _ll_sta_on = true;
      _log("station: low-latency quota active for cross-channel Wi-Fi");
    }
  }
  if (!_ll_awdl_on && want_awdl) {
    if (const int e = send_ll(0, true)) {
      _ll_unsupported = true;
      _log("station: AWDL low-latency quota refused (" + std::to_string(e) + ")");
    } else {
      _ll_awdl_on = true;
      _log("station: low-latency quota handed to AWDL transfer");
    }
  }
}

void IwxDevice::set_awdl_transfer_active(bool active) {
  if (active == _awdl_transfer_active) return;
  _awdl_transfer_active = active;
  if ((mld_path() && !_be201_txagg) || _fw_error || !_sta_assoc || _sta_shared_binding) return;
  if (!nic_lock()) return;
  update_dynamic_quota_priority();
  nic_unlock();
}

int IwxDevice::mld_sta_power(uint16_t flags, uint32_t timeout, uint8_t skip_dtim) {
  return mld_cmd::mac_power(cmd_version(IWX_LONG_GROUP, IWX_MAC_PM_POWER_TABLE),
                            kStaMac, flags, timeout, skip_dtim, [&](const auto &pm) {
    return send_cmd(IWX_MAC_PM_POWER_TABLE, &pm, sizeof(pm), false, nullptr);
  });
}

int IwxDevice::mld_sta_mac_cmd(uint32_t action, bool assoc) {
  const auto ver = cmd_version(IWX_MAC_CONF_GROUP, IWX_MAC_CONFIG_CMD);
  return mld_cmd::mac(ver, [&](auto cmd) {
    cmd.id_and_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
    cmd.action = htole32(action);
    if (action == IWX_FW_CTXT_ACTION_REMOVE)
      return send_cmd(IWX_WIDE_ID(IWX_MAC_CONF_GROUP, IWX_MAC_CONFIG_CMD), &cmd, sizeof(cmd), _be201_txagg, nullptr);
    cmd.mac_type = htole32(IWX_FW_MAC_TYPE_BSS_STA);
    std::memcpy(cmd.local_mld_addr, _sta.addr, 6);
    cmd.filter_flags = htole32(IWX_MAC_CFG_FILTER_ACCEPT_GRP | (assoc ? 0u : IWX_MAC_CFG_FILTER_ACCEPT_BEACON));
    if (assoc) {
      cmd.client.is_assoc = 1;
      cmd.client.assoc_id = htole16(_sta_aid);
    }
    if (_sta.he) {
      /* We never advertise HE ACK_EN (Linux iwl_mvm_is_nic_ack_enabled). */
      cmd.he_support = 1;
      cmd.nic_not_ack_enabled = htole32(1);
    }
    return send_cmd(IWX_WIDE_ID(IWX_MAC_CONF_GROUP, IWX_MAC_CONFIG_CMD),
                    &cmd, sizeof(cmd), late_listener(), nullptr);
  });
}

int IwxDevice::mld_sta_link_add() {
  iwx_link_config_cmd cmd{};
  cmd.action = htole32(IWX_FW_CTXT_ACTION_ADD);
  cmd.link_id = htole32(kStaLink);
  cmd.mac_id = htole32(kStaMac);
  cmd.phy_id = htole32(IWX_FW_CTXT_INVALID);
  std::memcpy(cmd.local_link_addr, _sta.addr, 6);
  cmd.spec_link_id = 0;
  return send_cmd(IWX_WIDE_ID(IWX_MAC_CONF_GROUP, IWX_LINK_CONFIG_CMD), &cmd, sizeof(cmd), _be201_txagg, nullptr);
}

int IwxDevice::mld_sta_link_modify(bool active, uint32_t modify_mask) {
  if (late_listener() && active && !_sta_link_active &&
      !iwx_listener::may_activate_client(listener_state())) {
    _log("station: refusing to activate client link 1 with the AWDL listener present");
    return EBUSY;
  }
  iwx_link_config_cmd cmd{};
  cmd.action = htole32(IWX_FW_CTXT_ACTION_MODIFY);
  cmd.link_id = htole32(kStaLink);
  cmd.mac_id = htole32(kStaMac);
  cmd.phy_id = htole32(kStaPhy);
  std::memcpy(cmd.local_link_addr, _sta.addr, 6);
  cmd.modify_mask = htole32(modify_mask);
  cmd.active = htole32(active ? 1u : 0u);
  cmd.cck_rates = htole32(_sta.channel <= 14 ? 0x0fu : 0u);
  cmd.ofdm_rates = htole32(0x15u); /* 6, 12, 24: the mandatory set */
  cmd.short_slot = htole32(_sta.channel > 14 ? 1u : 0u);
  for (unsigned ac = 0; ac < IWX_AC_NUM; ac++) {
    cmd.ac[ac].cw_min = htole16(kEdca[ac].cw_min);
    cmd.ac[ac].cw_max = htole16(kEdca[ac].cw_max);
    cmd.ac[ac].aifsn = kEdca[ac].aifsn;
    cmd.ac[ac].fifos_mask = static_cast<uint8_t>(1u << kEdca[ac].fifo);
    cmd.ac[ac].edca_txop = htole16(static_cast<uint16_t>(kEdca[ac].txop_32us * 32));
  }
  cmd.qos_flags = htole32(IWX_MAC_QOS_FLG_UPDATE_EDCA | (_sta.ht ? IWX_MAC_QOS_FLG_TGN : 0u));
  if (modify_mask & kLinkModifyHeParams) {
    /* Linux iwl_mvm_link_changed (HE part): PE duration, RTS threshold,
     * BSS color and the AP's MU EDCA for trigger-based uplink. */
    const sta_he::ApHe &he = _sta.ap_he;
    uint32_t flags = 0;
    cmd.htc_trig_based_pkt_ext = static_cast<uint8_t>(he.op_params & sta_he::kOpPeDurationMask);
    cmd.frame_time_rts_th = htole16(static_cast<uint16_t>((he.op_params & sta_he::kOpRtsThresholdMask) >> 4));
    cmd.bss_color = he.bss_color();
    if (he.op_params & sta_he::kOpBssColorDisabled) flags |= kLinkFlgBssColorDis;
    if (he.mu_edca) {
      flags |= kLinkFlgMuEdcaCw;
      for (unsigned r = 0; r < 4; r++) {
        const uint8_t *rec = he.mu_edca_rec + 3 * r;
        iwx_he_backoff_conf &t = cmd.trig_based_txf[sta_he::mu_edca_fw_ac(r)];
        t.cwmin = htole16(static_cast<uint16_t>(rec[1] & 15));
        t.cwmax = htole16(static_cast<uint16_t>(rec[1] >> 4));
        t.aifsn = htole16(static_cast<uint16_t>(rec[0] & 15));
        t.mu_time = htole16(rec[2]);
      }
    }
    cmd.flags = htole32(flags);
    cmd.flags_mask = htole32(kLinkFlgBssColorDis | kLinkFlgMuEdcaCw | kLinkFlgRu2MhzBlock | kLinkFlgNdpFeedback);
  }
  const uint32_t bi = _sta.beacon_int ? _sta.beacon_int : 100;
  cmd.bi = htole32(bi);
  cmd.dtim_interval = htole32(bi * (_sta_dtim ? _sta_dtim : 1));
  cmd.spec_link_id = 0;
  /* Log the initial activation, after the inactive PHY bind. */
  if (active && !_sta_link_active && !_sta_assoc) {
    char diag[160];
    plat_snprintf(diag, sizeof(diag),
                  "station: MLD link activate diag: modify_mask=0x%02x, active=%u, "
                  "edca fifos_mask (bk/be/vi/vo)=%02x/%02x/%02x/%02x, ofdm_rates=0x%02x, cck_rates=0x%02x",
                  static_cast<unsigned>(le32toh(cmd.modify_mask)), static_cast<unsigned>(le32toh(cmd.active)),
                  static_cast<unsigned>(cmd.ac[IWX_AC_BK].fifos_mask),
                  static_cast<unsigned>(cmd.ac[IWX_AC_BE].fifos_mask),
                  static_cast<unsigned>(cmd.ac[IWX_AC_VI].fifos_mask),
                  static_cast<unsigned>(cmd.ac[IWX_AC_VO].fifos_mask),
                  static_cast<unsigned>(le32toh(cmd.ofdm_rates)), static_cast<unsigned>(le32toh(cmd.cck_rates)));
    _log(diag);
  }
  return send_cmd(IWX_WIDE_ID(IWX_MAC_CONF_GROUP, IWX_LINK_CONFIG_CMD),
                  &cmd, sizeof(cmd), late_listener(), nullptr);
}

int IwxDevice::mld_sta_link_remove() {
  iwx_link_config_cmd cmd{};
  cmd.action = htole32(IWX_FW_CTXT_ACTION_REMOVE);
  cmd.link_id = htole32(kStaLink);
  if (_be201_txagg) cmd.mac_id = htole32(kStaMac);
  cmd.phy_id = htole32(IWX_FW_CTXT_INVALID);
  cmd.spec_link_id = 0;
  return send_cmd(IWX_WIDE_ID(IWX_MAC_CONF_GROUP, IWX_LINK_CONFIG_CMD), &cmd, sizeof(cmd), _be201_txagg, nullptr);
}

int IwxDevice::mld_sta_cfg_ap(bool assoc) {
  const auto ver = cmd_version(IWX_MAC_CONF_GROUP, IWX_STA_CONFIG_CMD);
  return mld_cmd::station(ver, kStaLink, [&](auto &cmd, size_t size) {
    cmd.sta_id = htole32(IWX_STATION_ID);
    std::memcpy(cmd.peer_mld_address, _sta.bssid, 6);
    std::memcpy(cmd.peer_link_address, _sta.bssid, 6);
    cmd.station_type = htole32(IWX_STATION_TYPE_PEER);
    if (assoc) cmd.assoc_id = htole32(_sta_aid);
    /* Linux iwl_mvm_mld_cfg_sta: set mfp before authorization when the firmware
     * advertises STA_EXP_MFP_SUPPORT, or whenever PMF is enabled. */
    if (_sta_mfp || (!assoc && _fw.has_capa(IWX_UCODE_TLV_CAPA_STA_EXP_MFP_SUPPORT)))
      cmd.mfp = htole32(1);
    if (assoc && (_sta.ht || _sta.vht)) {
      cmd.mimo = htole32(_sta.mimo ? 1u : 0u);
      cmd.tx_ampdu_max_size = htole32(3u); /* 64 KiB (exponent 3) */
      cmd.tx_ampdu_spacing = htole32(6u);  /* 8 us (density 6) */
    }
    if (assoc && _sta.he) {
      /* Linux iwl_mvm_mld_cfg_sta: packet extension, HT Control, ACK policy. */
      if (!sta_he::packet_ext(_sta.ap_he, &cmd.pkt_ext.pkt_ext_qam_th[0][0][0], 5))
        std::memset(&cmd.pkt_ext, 7, sizeof(cmd.pkt_ext));
      cmd.htc_flags = htole32(sta_he::htc_flags(_sta.ap_he));
      if (_sta.ap_he.mac[2] & sta_he::kMac2AckEn) cmd.ack_enabled = htole32(1);
    }
    return send_cmd(IWX_WIDE_ID(IWX_MAC_CONF_GROUP, IWX_STA_CONFIG_CMD), &cmd, size, _be201_txagg, nullptr);
  });
}

int IwxDevice::mld_sec_key_remove(uint32_t key_id, uint32_t key_flags, bool fatal_on_err) {
  iwx_sec_key_cmd cmd{};
  cmd.action = htole32(IWX_FW_CTXT_ACTION_REMOVE);
  cmd.u.remove.sta_mask = htole32(1u << IWX_STATION_ID);
  cmd.u.remove.key_id = htole32(key_id);
  cmd.u.remove.key_flags = htole32(key_flags);
  const int err = send_cmd(IWX_WIDE_ID(IWX_DATA_PATH_GROUP, IWX_SEC_KEY_CMD), &cmd, sizeof(cmd), _be201_txagg, nullptr);
  if (err && fatal_on_err && _be201_txagg) listener_require_reset();
  if (err) _log("station: MLD key remove refused (" + std::to_string(err) + ")");
  return err;
}

bool IwxDevice::sta_join(const StaParams &p) {
  if (_be201_txagg && !virtual_sta_concurrent()) {
    _log("station: virtual BSS association active, refusing concurrent STA join");
    return false;
  }
  if (use_mld()) {
    /* Normally the listener comes first. BE201 defers its MAC 0/link 0 until
     * after this station's link is active (docs/BE200.md §6). */
    if (!_queue_enabled && !(late_listener() && _station_beside)) return false;
    sta_leave();
    if (late_listener() && !listener_suspend("station join")) return false;
    _sta = p;
    _sta_shared_binding = false;
    if (!nic_lock()) return false;
    char diag[224];
    plat_snprintf(diag, sizeof(diag),
                  "station: MLD join diag: listener addr %02x:%02x:%02x:%02x:%02x:%02x, "
                  "station addr %02x:%02x:%02x:%02x:%02x:%02x, same_addr=%u; "
                  "listener channel %u (%s, %u MHz), AP channel %u (%s, %u MHz), ht=%u vht=%u he=%u",
                  unsigned(_address[0]), unsigned(_address[1]), unsigned(_address[2]),
                  unsigned(_address[3]), unsigned(_address[4]), unsigned(_address[5]),
                  unsigned(p.addr[0]), unsigned(p.addr[1]), unsigned(p.addr[2]),
                  unsigned(p.addr[3]), unsigned(p.addr[4]), unsigned(p.addr[5]),
                  unsigned(std::memcmp(_address.data(), p.addr, sizeof(p.addr)) == 0),
                  unsigned(_channel), _channel <= 14 ? "2.4 GHz" : "5 GHz", _width,
                  unsigned(p.channel), p.channel <= 14 ? "2.4 GHz" : "5 GHz", p.width,
                  unsigned(p.ht), unsigned(p.vht), unsigned(p.he));
    _log(diag);
    int err = phy_cmd(kStaPhy, p.channel, 20, IWX_FW_CTXT_ACTION_ADD);
    if (err) _log("station: MLD PHY context refused (" + std::to_string(err) + ")");
    else _sta_phy_added = true;
    if (!err) {
      err = mld_sta_mac_cmd(IWX_FW_CTXT_ACTION_ADD, false);
      if (err) _log("station: MLD MAC config refused (" + std::to_string(err) + ")");
      else _sta_mac_added = true;
    }
    if (!err) {
      err = mld_sta_link_add();
      if (err) _log("station: MLD link add refused (" + std::to_string(err) + ")");
      else _sta_link_added = true;
    }
    if (!err) {
      /* Bind link 1 to PHY 1 while inactive, then activate with rates + EDCA. */
      err = mld_sta_link_modify(false, 0);
      if (err) _log("station: MLD link PHY bind refused (" + std::to_string(err) + ")");
    }
    if (!err) {
      err = mld_sta_link_modify(true, IWX_LINK_CONTEXT_MODIFY_ACTIVE |
                                          IWX_LINK_CONTEXT_MODIFY_RATES_INFO |
                                          IWX_LINK_CONTEXT_MODIFY_QOS_PARAMS);
      if (err) _log("station: MLD link activate refused (" + std::to_string(err) + ")");
      else {
        _sta_link_active = true;
        if (late_listener()) _log("station: MLD client link 1 active");
      }
    }
    if (!err) {
      err = mld_sta_cfg_ap(false);
      if (err) _log("station: MLD access point station refused (" + std::to_string(err) + ")");
      else _sta_sta_added = true;
    }
    if (!err) {
      err = enable_queue(_staq, IWX_STATION_ID, IWX_MGMT_TID);
      if (err) _log("station: MLD queue refused (" + std::to_string(err) + ")");
      else _sta_queue_enabled = true;
    }
    if (!err && _fw.has_capa(IWX_UCODE_TLV_CAPA_SESSION_PROT_CMD)) {
      const uint8_t sp_ver = cmd_version(IWX_MAC_CONF_GROUP, IWX_SESSION_PROTECTION_CMD);
      iwx_session_prot_cmd sp{};
      sp.id_and_color = htole32((sp_ver != IWX_FW_CMD_VER_UNKNOWN && sp_ver >= 2)
                                    ? kStaLink
                                    : IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
      sp.action = htole32(IWX_FW_CTXT_ACTION_ADD);
      sp.conf_id = htole32(IWX_SESSION_PROTECT_CONF_ASSOC);
      sp.duration_tu = htole32(900);
      const int e = send_cmd(iwx_cmd_id(IWX_SESSION_PROTECTION_CMD, IWX_MAC_CONF_GROUP, 0), &sp,
                             sizeof(sp), false, nullptr);
      if (e) _log("station: MLD session protection refused (" + std::to_string(e) + "), joining anyway");
      else _sta_session_prot = true;
    }
    nic_unlock();
    if (err) {
      if (late_listener() && err == ETIMEDOUT) {
        check_health();
        listener_require_reset();
      }
      sta_leave();
      return false;
    }
    char b[96];
    plat_snprintf(b, sizeof(b), "station: joining %02x:%02x:%02x:%02x:%02x:%02x on channel %u (MLD)",
                  p.bssid[0], p.bssid[1], p.bssid[2], p.bssid[3], p.bssid[4], p.bssid[5], p.channel);
    _log(b);
    return true;
  }
  if (!_queue_enabled) return false; /* the listener comes first */
  sta_leave();
  _sta = p;
  /* Share PHY 0 and binding 0 when the station joins on the listener's own
   * active channel so DYNAMIC_QUOTA never time-slices one channel across two
   * bindings (eliminating the ~76.8 ms off-binding latency sawtooth). Passive
   * channels still take their own PHY (#c62dac30, #b722ba68), and same-channel
   * joins turn off listener IN_PROMISC in mac_ctxt_cmd() so MAC 0 never steals
   * MAC 1's encrypted unicast frames (0x071b; ForbiddenItlwm iface108). */
  _sta_shared_binding = radio::can_share_station_binding(
      _opt.mac_type == MacType::Listener, _binding_added, _channel, p.channel, channel_flags(p.channel));
  if (_sta_shared_binding && _sta.width > _width) _sta.width = _width;
  if (!nic_lock()) return false;
  int err = 0;
  if (!_sta_shared_binding) {
    err = phy_cmd(kStaPhy, p.channel, 20, IWX_FW_CTXT_ACTION_ADD);
    if (err) _log("station: PHY context refused (" + std::to_string(err) + ")");
    else _sta_phy_added = true;
  }
  if (!err) {
    err = sta_mac_cmd(IWX_FW_CTXT_ACTION_ADD, false);
    if (err) _log("station: MAC context refused (" + std::to_string(err) + ")");
    else _sta_mac_added = true;
  }
  if (!err && p.channel == _channel && _mac_added) {
    _promisc = false;
    _same_chan_probe = false;
    err = mac_ctxt_cmd(IWX_FW_CTXT_ACTION_MODIFY);
    if (err) _log("station: listener filter update refused (" + std::to_string(err) + ")");
  }
  if (!err) {
    if (_sta_shared_binding) {
      err = binding_cmd(IWX_FW_CTXT_ACTION_MODIFY);
    } else {
      const uint32_t mac = IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0);
      err = binding_for(kStaBinding, kStaPhy, &mac, 1, p.channel, IWX_FW_CTXT_ACTION_ADD);
    }
    if (err) _log("station: binding refused (" + std::to_string(err) + ")");
    else _sta_binding_added = true;
  }
  if (!err && !_fw.has_capa(IWX_UCODE_TLV_CAPA_DYNAMIC_QUOTA)) {
    /* Air time halves between two bindings; keep the listener's half intact
     * so AirDrop does not lose airtime to the station. */
    iwx_time_quota_cmd q{};
    for (unsigned i = 0; i < IWX_MAX_BINDINGS; i++) q.quotas[i].id_and_color = htole32(IWX_FW_CTXT_INVALID);
    q.quotas[0].id_and_color = htole32(IWX_FW_CMD_ID_AND_COLOR(0, 0));
    if (_sta_shared_binding) {
      q.quotas[0].quota = htole32(IWX_MAX_QUOTA);
    } else {
      q.quotas[0].quota = htole32(IWX_MAX_QUOTA / 2);
      q.quotas[1].id_and_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaBinding, 0));
      q.quotas[1].quota = htole32(IWX_MAX_QUOTA / 2);
    }
    err = send_cmd(IWX_TIME_QUOTA_CMD, &q, sizeof(q), false, nullptr);
    if (err) _log("station: time quota refused (" + std::to_string(err) + ")");
  }
  if (!err) {
    iwx_add_sta_cmd cmd{};
    cmd.sta_id = IWX_STATION_ID;
    cmd.station_type = IWX_STA_LINK;
    cmd.mac_id_n_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
    std::memcpy(cmd.addr, p.bssid, 6);
    cmd.station_flags_msk = htole32(IWX_STA_FLG_FAT_EN_MSK | IWX_STA_FLG_MIMO_EN_MSK);
    cmd.tid_disable_tx = htole16(0xffff);
    uint32_t status = IWX_ADD_STA_SUCCESS;
    err = send_cmd_status(IWX_ADD_STA, &cmd, sizeof(cmd), &status);
    if (!err && (status & IWX_ADD_STA_STATUS_MASK) != IWX_ADD_STA_SUCCESS) err = EIO;
    if (err) _log("station: access point station refused (" + std::to_string(err) + ")");
    else _sta_sta_added = true;
  }
  if (!err) {
    err = enable_queue(_staq, IWX_STATION_ID, IWX_MGMT_TID);
    if (err) _log("station: queue refused (" + std::to_string(err) + ")");
    else _sta_queue_enabled = true;
  }
  if (!err && _fw.has_capa(IWX_UCODE_TLV_CAPA_SESSION_PROT_CMD)) {
    /* Keep the radio on the access point's channel while joining
     * (iwx_schedule_protect_session: 900 TU, fragmentable). */
    iwx_session_prot_cmd sp{};
    sp.id_and_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
    sp.action = htole32(IWX_FW_CTXT_ACTION_ADD);
    sp.conf_id = htole32(IWX_SESSION_PROTECT_CONF_ASSOC);
    sp.duration_tu = htole32(900);
    const int e = send_cmd(iwx_cmd_id(IWX_SESSION_PROTECTION_CMD, IWX_MAC_CONF_GROUP, 0), &sp,
                           sizeof(sp), false, nullptr);
    if (e) _log("station: session protection refused (" + std::to_string(e) + "), joining anyway");
    else _sta_session_prot = true;
  }
  nic_unlock();
  if (err) {
    sta_leave();
    return false;
  }
  char b[96];
  plat_snprintf(b, sizeof(b), "station: joining %02x:%02x:%02x:%02x:%02x:%02x on channel %u%s",
                p.bssid[0], p.bssid[1], p.bssid[2], p.bssid[3], p.bssid[4], p.bssid[5], p.channel,
                _sta_shared_binding ? " (shared with AWDL)" : "");
  _log(b);
  return true;
}

bool IwxDevice::sta_associated(uint16_t aid, uint8_t dtim_period) {
  if (!_sta_mac_added) return false;
  _sta_aid = aid & 0x3fff;
  _sta_dtim = dtim_period ? dtim_period : 1;
  if (use_mld()) {
    if (late_listener() && !listener_suspend("station association")) return false;
    if (!nic_lock()) return false;
    int err = 0;
    if (_sta.width > 20) {
      _log("station: widening channel " + std::to_string(_sta.channel) + " to " +
           std::to_string(_sta.width) + " MHz for the associated AP");
      err = phy_cmd(kStaPhy, _sta.channel, _sta.width, IWX_FW_CTXT_ACTION_MODIFY);
      if (err) {
        _log("station: MLD wide PHY refused (" + std::to_string(err) + "), staying at 20 MHz");
        _sta.width = 20;
        err = 0;
      }
    }
    if (!err)
      err = mld_sta_link_modify(true, IWX_LINK_CONTEXT_MODIFY_RATES_INFO |
                                          IWX_LINK_CONTEXT_MODIFY_QOS_PARAMS |
                                          (_sta.he ? kLinkModifyHeParams : 0u));
    if (!err) {
      err = mld_sta_mac_cmd(IWX_FW_CTXT_ACTION_MODIFY, true);
      /* If the following STA_CONFIG fails, BE201 must still clear the
       * association already committed on the MAC before removing the STA. */
      if (!err && late_listener()) _sta_assoc = true;
    }
    if (!err) err = mld_sta_cfg_ap(true);
    if (!err && _be201_txagg) {
      // The virtual BSS will occupy port 1. Program the associated AP first.
      err = _sta_multicast.update(true, [&](unsigned port) { return mcast_filter(_sta.bssid, port, true); });
      if (err) _log("station: MLD multicast filter refused (" + std::to_string(err) + ")");
    }
    if (!err && (ax203_card() || late_listener() || _card.ma)) {
      /* AX203 / BE200 / BE201 / Ma: power save for the station: the firmware dozes
       * between the access point's beacons instead of dwelling on its channel,
       * which otherwise cuts AWDL bursts in Concurrent mode. Device-level power
       * save (IWX_POWER_TABLE_CMD) is also required for sta_pause() PM yield. */
      const int e = mld_sta_power(IWX_POWER_FLAGS_POWER_SAVE_ENA_MSK |
                                  IWX_POWER_FLAGS_POWER_MANAGEMENT_ENA_MSK,
                                  be201::station_timeout_us(_card.be201_interactive_yield));
      iwx_device_power_cmd pw{};
      pw.flags = htole16(IWX_DEVICE_POWER_FLAGS_POWER_SAVE_ENA_MSK);
      const int device_error = send_cmd(IWX_POWER_TABLE_CMD, &pw, sizeof(pw), false, nullptr);
      _log(e || device_error ? "station: power save refused (MAC " + std::to_string(e) + ", device " +
                         std::to_string(device_error) + ")"
                    : "station: power save on, the radio is free for AWDL");
    }
    if (err) {
      if (late_listener() && err == ETIMEDOUT) {
        check_health();
        listener_require_reset();
      }
      nic_unlock();
      _log("station: MLD association update refused (" + std::to_string(err) + ")");
      return false;
    }
    _sta_assoc = true;
    if (_be201_txagg) {
      update_dynamic_quota_priority();
      if (!healthy()) {
        nic_unlock();
        return false;
      }
    }
    _log("station: associated, AID " + std::to_string(_sta_aid));
    /* The client's link is active: the BE201 listener may now take MAC 0,
     * link 0, station 2 and its queue. */
    if (late_listener()) listener_ensure("association");
    nic_unlock();
    return !_be201_txagg || healthy();
  }
  if (!nic_lock()) return false;
  int err = 0;
  if (_sta_shared_binding && _sta.width > _width) _sta.width = _width;
  if (!_sta_shared_binding && _sta.width > 20) {
    err = phy_cmd(kStaPhy, _sta.channel, _sta.width, IWX_FW_CTXT_ACTION_MODIFY);
    if (err) {
      _log("station: wide PHY refused, staying at 20 MHz");
      _sta.width = 20;
      err = 0;
    }
  }
  err = sta_mac_cmd(IWX_FW_CTXT_ACTION_MODIFY, true);
  if (!err) {
    /* HT/VHT now that the AP agreed (iwx_add_sta_cmd update). */
    iwx_add_sta_cmd cmd{};
    cmd.sta_id = IWX_STATION_ID;
    cmd.station_type = IWX_STA_LINK;
    cmd.mac_id_n_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
    cmd.add_modify = 1;
    uint32_t flags = 0, mask = IWX_STA_FLG_FAT_EN_MSK | IWX_STA_FLG_MIMO_EN_MSK;
    if (_sta.ht || _sta.vht) {
      mask |= IWX_STA_FLG_MAX_AGG_SIZE_MSK | IWX_STA_FLG_AGG_MPDU_DENS_MSK;
      flags |= _sta.width >= 80 ? IWX_STA_FLG_FAT_EN_80MHZ
               : _sta.width >= 40 ? IWX_STA_FLG_FAT_EN_40MHZ
                                  : IWX_STA_FLG_FAT_EN_20MHZ;
      flags |= _sta.mimo ? IWX_STA_FLG_MIMO_EN_MIMO2 : IWX_STA_FLG_MIMO_EN_SISO;
      const uint32_t max_agg =
          (_sta.vht && ((_sta.ap_vht_cap >> 23) & 7u) >= 7u) ? IWX_STA_FLG_MAX_AGG_SIZE_1024K
                                                            : IWX_STA_FLG_MAX_AGG_SIZE_64K;
      flags |= max_agg | IWX_STA_FLG_AGG_MPDU_DENS_8US;
    }
    cmd.station_flags = htole32(flags);
    cmd.station_flags_msk = htole32(mask);
    cmd.tid_disable_tx = htole16(0xffff);
    uint32_t status = IWX_ADD_STA_SUCCESS;
    err = send_cmd_status(IWX_ADD_STA, &cmd, sizeof(cmd), &status);
    if (!err && (status & IWX_ADD_STA_STATUS_MASK) != IWX_ADD_STA_SUCCESS) err = EIO;
  }
  if (!err && _sta.he) {
    const int e = sta_he_context();
    if (e) {
      /* The AP still talks HE to us; without the context the firmware cannot
       * answer its triggers, so fall back to VHT rates and say so. */
      _log("station: Wi-Fi 6 context refused (" + std::to_string(e) + "), using Wi-Fi 5 rates");
      _sta.he = false;
    }
  }
  if (!err) {
    iwx_mac_power_cmd pm{};
    pm.id_and_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
    pm.keep_alive_seconds = htole16(25);
    send_cmd(IWX_MAC_PM_POWER_TABLE, &pm, sizeof(pm), false, nullptr);
  }
  if (!err) {
    /* The AP's group frames (IPv6 router advertisements, mDNS, IPv4
     * multicast) reach us only through the multicast filter of the BSS it
     * names. It named the broadcast address, the listener's: group frames
     * then arrived only while the AWDL listener was promiscuous, and once an
     * AirDrop peer's Block Ack turned that off they stopped for hours, until
     * the IPv6 address and DNS server from the router advertisements expired
     * (hardware, 2026-11-29: no DNS with ping still working). */
    if (const int e = mcast_filter(_sta.bssid))
      _log("station: multicast filter for the access point refused (" + std::to_string(e) + ")");
  }
  nic_unlock();
  if (err) {
    _log("station: association update refused (" + std::to_string(err) + ")");
    return false;
  }
  _sta_assoc = true;
  if (!use_mld() && !_fw_error && nic_lock()) {
    update_dynamic_quota_priority();
    nic_unlock();
  }
  _log("station: associated, AID " + std::to_string(_sta_aid));
  return true;
}

bool IwxDevice::sta_pause(bool pause) {
  if (pause == _sta_paused) return true;
  if (!use_mld() || !_sta_assoc || !_sta_link_added || _fw_error) return false;
  if (!nic_lock()) return false;
  if (late_listener() || _card.ma) {
    /* FM radio (BE200/BE201) and Ma: cycling LINK_CONFIG can upset the
     * firmware/rejoin path (docs/BE200.md; Ma keeps its listener active).
     * Instead, mute host TX and tighten MAC Power Save timeouts to 0 during
     * active AWDL transfers, then restore on resume. */
    const uint16_t flags = IWX_POWER_FLAGS_POWER_SAVE_ENA_MSK | IWX_POWER_FLAGS_POWER_MANAGEMENT_ENA_MSK;
    int err = 0;
    if (pause) {
      /* Do NOT call IWX_TXPATH_FLUSH here: LINK_CONFIG stays active on FM
       * radios, and flushing a busy MLD station queue leaks _staq.queued slots
       * until the 256-slot ring fills (queued 254 -> network deadlock). */
      const bool try_skip = !_sta_skip_dtim_unsupported;
      const uint16_t skip = flags | IWX_POWER_FLAGS_SKIP_OVER_DTIM_MSK;
      err = try_skip ? mld_sta_power(skip, 0, 15) : mld_sta_power(flags, 0);
      if (err && try_skip) err = mld_sta_power(skip, 0, 4);
      if (err && try_skip) {
        _sta_skip_dtim_unsupported = true;
        _log("station: PM yield skip-DTIM refused (" + std::to_string(err) + "), using standard PM");
        err = mld_sta_power(flags, 0);
      }
      if (!err) _sta_paused = true;
    } else {
      err = mld_sta_power(flags, be201::station_timeout_us(_card.be201_interactive_yield));
      _sta_paused = false;
    }
    if (_be201_txagg && _sta_paused == pause) update_dynamic_quota_priority();
    nic_unlock();
    if (err)
      _log(std::string("station: PM ") + (pause ? "yield" : "resume") + " refused (" + std::to_string(err) + ")");
    return !err && (!_be201_txagg || healthy());
  }
  int err = 0;
  if (pause) {
    /* Nothing left queued for the AP on a link that stops (Linux flushes the
     * station before a link leaves its channel context). */
    iwx_tx_path_flush_cmd f{};
    f.sta_id = htole32(IWX_STATION_ID);
    f.tid_mask = htole16(0xffff);
    if (const int e = send_cmd(IWX_TXPATH_FLUSH, &f, sizeof(f), false, nullptr))
      _log("station: could not flush before pausing (" + std::to_string(e) + ")");
    err = mld_sta_link_modify(false, IWX_LINK_CONTEXT_MODIFY_ACTIVE);
    if (!err) {
      _sta_paused = true;
      _sta_link_active = false;
    }
  } else {
    err = mld_sta_link_modify(true, IWX_LINK_CONTEXT_MODIFY_ACTIVE | IWX_LINK_CONTEXT_MODIFY_RATES_INFO |
                                        IWX_LINK_CONTEXT_MODIFY_QOS_PARAMS);
    if (!err) {
      _sta_paused = false;
      _sta_link_active = true;
    }
  }
  nic_unlock();
  if (!pause && late_listener()) {
    check_health();
    if (err == ETIMEDOUT) listener_require_reset();
    else listener_ensure(err ? "station resume failure" : "station resume");
  }
  if (err)
    _log(std::string("station: link ") + (pause ? "pause" : "resume") + " refused (" + std::to_string(err) + ")");
  return !err;
}

bool IwxDevice::sta_set_key(bool group, unsigned key_index, const uint8_t key[16]) {
  return sta_set_rsn_key(group, key_index, key, sta_rsn::Pairwise::Ccmp128);
}

bool IwxDevice::sta_tkip() const {
  // Gen2 hardware verifies Michael in firmware. Older key APIs need host TTAK updates.
  return use_mld() || fw_supports_tkip(_fw.ucode_api);
}

bool IwxDevice::sta_set_rsn_key(bool group, unsigned key_index, const uint8_t *key, sta_rsn::Pairwise suite) {
  if (!sta_rsn::tk_len(suite) || key_index > 3) return false;
  const bool tkip = suite == sta_rsn::Pairwise::Tkip;
  if (tkip && !sta_tkip()) return false;
  if (!_sta_sta_added) return false;
  if (use_mld()) {
    const uint8_t ver = cmd_version(IWX_DATA_PATH_GROUP, IWX_SEC_KEY_CMD);
    if (ver == IWX_FW_CMD_VER_UNKNOWN || ver < 1) {
      _log("station: SEC_KEY_CMD not advertised by firmware");
      return false;
    }
    uint32_t flags = suite == sta_rsn::Pairwise::Ccmp128 ? IWX_SEC_KEY_FLAG_CIPHER_CCMP
                                                        : IWX_SEC_KEY_FLAG_CIPHER_GCMP;
    if (tkip) flags = IWX_SEC_KEY_FLAG_CIPHER_TKIP;
    if (suite == sta_rsn::Pairwise::Gcmp256) flags |= IWX_SEC_KEY_FLAG_KEY_SIZE;
    if (group) flags |= IWX_SEC_KEY_FLAG_MCAST_KEY;
    else if (_sta_mfp) flags |= IWX_SEC_KEY_FLAG_MFP;
    iwx_sec_key_cmd cmd{};
    cmd.action = htole32(IWX_FW_CTXT_ACTION_ADD);
    cmd.u.add.sta_mask = htole32(1u << IWX_STATION_ID);
    cmd.u.add.key_id = htole32(key_index);
    cmd.u.add.key_flags = htole32(flags);
    std::memcpy(cmd.u.add.key, key, tkip ? 16 : sta_rsn::tk_len(suite));
    if (tkip) {
      // PTK/GTK on the wire use authenticator TX, then authenticator RX.
      std::memcpy(cmd.u.add.tkip_mic_rx_key, key + 16, 8);
      std::memcpy(cmd.u.add.tkip_mic_tx_key, key + 24, 8);
    }
    if (!nic_lock()) return false;
    if (!group && _sta_ptk_flags) {
      mld_sec_key_remove(key_index, _sta_ptk_flags);
      _sta_ptk_flags = 0;
    } else if (group && key_index < 4 && ((_sta_gtk_mask >> key_index) & 1)) {
      mld_sec_key_remove(key_index, _sta_gtk_flags[key_index]);
      _sta_gtk_mask &= static_cast<uint8_t>(~(1u << key_index));
    }
    const int err =
        send_cmd(IWX_WIDE_ID(IWX_DATA_PATH_GROUP, IWX_SEC_KEY_CMD), &cmd, sizeof(cmd), _be201_txagg, nullptr);
    nic_unlock();
    if (err) {
      _log("station: MLD key install refused (" + std::to_string(err) + ")");
      return false;
    }
    if (!group) _sta_ptk_flags = flags;
    else {
      _sta_gtk_flags[key_index] = flags;
      _sta_gtk_mask |= static_cast<uint8_t>(1u << key_index);
    }
    return true;
  }
  constexpr uint16_t kStaKeyMfp = 1u << 15; /* STA_KEY_MFP (iwlwifi fw/api/sta.h) */
  // iwlwifi fw/api/sta.h: STA_KEY_FLG_GCMP, STA_KEY_FLG_KEY_32BYTES.
  constexpr uint16_t kGcmp = 5, kKey32 = 1u << 12;
  const uint16_t cipher = tkip ? IWX_STA_KEY_FLG_TKIP : suite == sta_rsn::Pairwise::Ccmp128 ? IWX_STA_KEY_FLG_CCM :
                          suite == sta_rsn::Pairwise::Gcmp256 ? kGcmp | kKey32 : kGcmp;
  iwx_add_sta_key_cmd cmd{};
  cmd.common.key_flags = htole16(static_cast<uint16_t>(
      cipher | IWX_STA_KEY_FLG_WEP_KEY_MAP |
      ((key_index << IWX_STA_KEY_FLG_KEYID_POS) & IWX_STA_KEY_FLG_KEYID_MSK) |
      (group ? IWX_STA_KEY_MULTICAST : 0) |
      (!group && _sta_mfp ? kStaKeyMfp : 0)));
  cmd.common.key_offset = group ? 1 : 0;
  std::memcpy(cmd.common.key, key, tkip ? 16 : sta_rsn::tk_len(suite));
  if (tkip) {
    std::memcpy(&cmd.rx_mic_key, key + 16, 8);
    std::memcpy(&cmd.tx_mic_key, key + 24, 8);
  }
  cmd.common.sta_id = IWX_STATION_ID;
  cmd.transmit_seq_cnt = 0;
  if (!nic_lock()) return false;
  /* The firmware answers with an ADD_STA status (Linux iwl_mvm_send_sta_key
   * accepts only ADD_STA_SUCCESS). A reply of another shape is taken as
   * success, as before, so an unexpected format cannot break key installs. */
  std::vector<uint8_t> resp;
  int err = send_cmd(IWX_ADD_STA_KEY, &cmd, sizeof(cmd), true, &resp);
  nic_unlock();
  if (!err && resp.size() >= sizeof(iwx_rx_packet) + sizeof(uint32_t)) {
    const auto *pkt = reinterpret_cast<const iwx_rx_packet *>(resp.data());
    uint32_t status = 0;
    std::memcpy(&status, pkt->data, sizeof(status));
    status = le32toh(status);
    if (iwx_rx_packet_payload_len(pkt) == sizeof(iwx_cmd_response) &&
        (status & IWX_ADD_STA_STATUS_MASK) != IWX_ADD_STA_SUCCESS) {
      _log("station: key install refused, status " + std::to_string(status));
      return false;
    }
  }
  if (err) _log("station: key install refused (" + std::to_string(err) + ")");
  return err == 0;
}

bool IwxDevice::sta_set_mfp(bool on) {
  if (!_sta_sta_added) return false;
  if (use_mld()) {
    const bool prev = _sta_mfp;
    _sta_mfp = on;
    if (!nic_lock()) {
      _sta_mfp = prev;
      return false;
    }
    const int err = mld_sta_cfg_ap(_sta_assoc);
    nic_unlock();
    if (err) _sta_mfp = prev;
    _log(!err ? std::string("station: management frame protection ") + (on ? "on" : "off")
              : "station: MLD management frame protection refused (" + std::to_string(err) + ")");
    return err == 0;
  }
  /* Non-MLD Intel firmware (Gen2/Gen3 uCode 68) has no MFP bit in ADD_STA:
   * sending bit 9 crashed LMAC with ADVANCED_SYSASSERT 0x2b00 on AX211 WPA3
   * (#30). Linux iwlwifi (mvm/sta.c) enables MFP on the pairwise key via
   * STA_KEY_MFP (BIT(15)) in ADD_STA_KEY, applied in sta_set_key() below. */
  _sta_mfp = on;
  _log(std::string("station: management frame protection ") + (on ? "on" : "off"));
  return true;
}

bool IwxDevice::install_igtk(unsigned key_id, const uint8_t *key, uint64_t rsc, bool gmac256) {
  if (!_sta_sta_added || (key_id != 4 && key_id != 5)) return false;
  if (use_mld()) {
    const uint8_t ver = cmd_version(IWX_DATA_PATH_GROUP, IWX_SEC_KEY_CMD);
    if (ver == IWX_FW_CMD_VER_UNKNOWN || ver < 1) {
      _log("station: SEC_KEY_CMD not advertised by firmware");
      return false;
    }
    const uint32_t flags = IWX_SEC_KEY_FLAG_MCAST_KEY | IWX_SEC_KEY_FLAG_MFP |
        (gmac256 ? IWX_SEC_KEY_FLAG_CIPHER_GCMP | IWX_SEC_KEY_FLAG_KEY_SIZE : IWX_SEC_KEY_FLAG_CIPHER_CCMP);
    iwx_sec_key_cmd cmd{};
    cmd.action = htole32(IWX_FW_CTXT_ACTION_ADD);
    cmd.u.add.sta_mask = htole32(1u << IWX_STATION_ID);
    cmd.u.add.key_id = htole32(key_id);
    cmd.u.add.key_flags = htole32(flags);
    std::memcpy(cmd.u.add.key, key, gmac256 ? 32 : 16);
    cmd.u.add.rx_seq = htole64(rsc);
    if (!nic_lock()) return false;
    if (_sta_igtk_id) {
      mld_sec_key_remove(_sta_igtk_id, _sta_igtk_flags);
      _sta_igtk_id = 0;
    }
    const int err =
        send_cmd(IWX_WIDE_ID(IWX_DATA_PATH_GROUP, IWX_SEC_KEY_CMD), &cmd, sizeof(cmd), _be201_txagg, nullptr);
    nic_unlock();
    if (err) {
      _log("station: MLD integrity group key refused (" + std::to_string(err) + ")");
      return false;
    }
    _sta_igtk_flags = flags;
    _sta_igtk_id = static_cast<uint8_t>(key_id);
    return true;
  }
  auto cmd = iwx_igtk_cmd_v2(key_id, key, rsc, gmac256);
  if (!nic_lock()) return false;
  const int err = send_cmd(IWX_MGMT_MCAST_KEY, &cmd, sizeof(cmd), false, nullptr);
  nic_unlock();
  if (err) _log("station: integrity group key refused (" + std::to_string(err) + ")");
  return err == 0;
}

/* A Block Ack session the AP ended (DELBA), or one about to be replaced. */
// Called under the NIC lock. REMOVE needs no allocated BAID in its reply.
int IwxDevice::mld_sta_remove_baid(unsigned tid) {
  if (_be201_txagg) return bz_baid_remove(_sta_baid[tid], tid, IWX_STATION_ID);
  const uint8_t ver = cmd_version(IWX_DATA_PATH_GROUP, IWX_RX_BAID_ALLOCATION_CONFIG_CMD);
  iwx_rx_baid_cfg_cmd cmd{};
  cmd.action = htole32(IWX_RX_BAID_ACTION_REMOVE);
  if (ver == 1) cmd.remove_v1.baid = htole32(_sta_baid[tid]);
  else {
    cmd.remove.sta_id_mask = htole32(1u << IWX_STATION_ID);
    cmd.remove.tid = htole32(tid);
  }
  uint32_t baid = 0;
  return send_cmd_status(IWX_WIDE_ID(IWX_DATA_PATH_GROUP, IWX_RX_BAID_ALLOCATION_CONFIG_CMD),
                         &cmd, sizeof(cmd), &baid);
}

bool IwxDevice::sta_remove_rx_ba(unsigned tid) {
  if (!_sta_sta_added || tid >= 8 || !((_sta_ba_tids >> tid) & 1)) return true;
  if (use_mld()) {
    if (!nic_lock()) return false;
    const int err = mld_sta_remove_baid(tid);
    nic_unlock();
    if (!err) {
      /* Buffered frames go up before the BAID can be reused. */
      _reorder.close(_sta_baid[tid]);
      _sta_ba_tids &= static_cast<uint8_t>(~(1u << tid));
      _sta_baid[tid] = 0xff;
    } else {
      _log("station: MLD removing Block Ack on TID " + std::to_string(tid) +
           " failed (" + std::to_string(err) + ")");
    }
    return err == 0;
  }
  iwx_add_sta_cmd cmd{};
  cmd.sta_id = IWX_STATION_ID;
  cmd.mac_id_n_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
  cmd.add_modify = IWX_STA_MODE_MODIFY;
  cmd.remove_immediate_ba_tid = static_cast<uint8_t>(tid);
  cmd.modify_mask = IWX_STA_MODIFY_REMOVE_BA_TID;
  uint32_t status = IWX_ADD_STA_SUCCESS;
  if (!nic_lock()) return false;
  const int err = send_cmd_status(IWX_ADD_STA, &cmd, sizeof(cmd), &status);
  nic_unlock();
  const bool ok = !err && (status & IWX_ADD_STA_STATUS_MASK) == IWX_ADD_STA_SUCCESS;
  /* Only forgotten once the firmware confirms (Codex review #23); a failed
   * removal is logged, and a following add still replaces the session. */
  if (ok) {
    _reorder.close(_sta_baid[tid]);
    _sta_ba_tids &= static_cast<uint8_t>(~(1u << tid));
    _sta_baid[tid] = 0xff;
  } else {
    _log("station: removing Block Ack on TID " + std::to_string(tid) + " failed");
  }
  return ok;
}

bool IwxDevice::sta_add_rx_ba(unsigned tid, uint16_t ssn, uint16_t window) {
  if (!_sta_sta_added || tid >= 8) return false;
  /* A new ADDBA for an open TID is a new session with its own start (the
   * AP restarts sessions after idling, or after a DELBA we missed). Keeping
   * the old one left the firmware's reorder window at the old sequence
   * number, and it dropped the AP's frames as stale before we ever saw them
   * (hardware, 2026-11-17: no internet after a while, "connected", every
   * counter clean). Replace it, as the AWDL side does. */
  if (((_sta_ba_tids >> tid) & 1) && !sta_remove_rx_ba(tid) && _be201_txagg) return false;
  if (use_mld()) {
    const uint8_t ver = cmd_version(IWX_DATA_PATH_GROUP, IWX_RX_BAID_ALLOCATION_CONFIG_CMD);
    if (ver == IWX_FW_CMD_VER_UNKNOWN || ver < 1) return false;
    iwx_rx_baid_cfg_cmd cmd{};
    cmd.action = htole32(IWX_RX_BAID_ACTION_ADD);
    cmd.alloc.sta_id_mask = htole32(1u << IWX_STATION_ID);
    cmd.alloc.tid = static_cast<uint8_t>(tid);
    cmd.alloc.ssn = htole16(ssn);
    cmd.alloc.win_size = htole16(window);
    uint32_t baid = 0xffffffffu;
    if (!nic_lock()) return false;
    const int err = send_cmd_status(IWX_WIDE_ID(IWX_DATA_PATH_GROUP, IWX_RX_BAID_ALLOCATION_CONFIG_CMD),
                                    &cmd, sizeof(cmd), &baid);
    nic_unlock();
    if (err || baid >= IWX_MAX_BAID) {
      _log("station: MLD Block Ack add on TID " + std::to_string(tid) +
           (err ? " refused (" + std::to_string(err) + ")" : " returned invalid BAID " + std::to_string(baid)));
      return false;
    }
    _sta_ba_tids |= static_cast<uint8_t>(1u << tid);
    _sta_baid[tid] = static_cast<uint8_t>(baid);
    /* The firmware reorders by BAID/NSSN; the host does the same (Linux
     * iwl_mvm_reorder) so the frames it releases come up in order. */
    _reorder.open(baid, ssn, window);
    _log("station: Block Ack open (BAID " + std::to_string(baid) + "), tid " + std::to_string(tid) +
         ", window " + std::to_string(window));
    return true;
  }
  iwx_add_sta_cmd cmd{};
  cmd.sta_id = IWX_STATION_ID;
  cmd.mac_id_n_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
  cmd.add_modify = IWX_STA_MODE_MODIFY;
  cmd.add_immediate_ba_tid = static_cast<uint8_t>(tid);
  cmd.add_immediate_ba_ssn = htole16(ssn);
  cmd.rx_ba_window = htole16(window);
  cmd.modify_mask = IWX_STA_MODIFY_ADD_BA_TID;
  uint32_t status = IWX_ADD_STA_SUCCESS;
  if (!nic_lock()) return false;
  const int err = send_cmd_status(IWX_ADD_STA, &cmd, sizeof(cmd), &status);
  nic_unlock();
  if (err || (status & IWX_ADD_STA_STATUS_MASK) != IWX_ADD_STA_SUCCESS ||
      !(status & IWX_ADD_STA_BAID_VALID_MASK))
    return false;
  const unsigned baid = (status & IWX_ADD_STA_BAID_MASK) >> IWX_ADD_STA_BAID_SHIFT;
  if (baid >= 0x7fu || baid >= RxReorder::kMaxBaid) {
    iwx_add_sta_cmd rm{};
    rm.sta_id = IWX_STATION_ID;
    rm.mac_id_n_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
    rm.add_modify = IWX_STA_MODE_MODIFY;
    rm.remove_immediate_ba_tid = static_cast<uint8_t>(tid);
    rm.modify_mask = IWX_STA_MODIFY_REMOVE_BA_TID;
    uint32_t rm_status = IWX_ADD_STA_SUCCESS;
    if (nic_lock()) {
      send_cmd_status(IWX_ADD_STA, &rm, sizeof(rm), &rm_status);
      nic_unlock();
    }
    return false;
  }
  _sta_ba_tids |= static_cast<uint8_t>(1u << tid);
  _sta_baid[tid] = static_cast<uint8_t>(baid);
  _reorder.open(baid, ssn, window);
  return true;
}

bool IwxDevice::sta_he_capable() const {
  if (_card.firmware.find("-jf-") != std::string::npos) return false; /* Wireless-AC 9560 class radio */
  if (use_mld()) return true; /* Bz: HE goes in the link and station config */
  const uint8_t ver = cmd_version(IWX_DATA_PATH_GROUP, IWX_STA_HE_CTXT_CMD);
  return ver == 1 || ver == 2;
}

/* ForbiddenItlwm iwx_build_he_sta / iwx_config_he_sta (Linux iwl_mvm_cfg_he_sta). */
int IwxDevice::sta_he_context() {
  const uint8_t ver = cmd_version(IWX_DATA_PATH_GROUP, IWX_STA_HE_CTXT_CMD);
  if (ver != 1 && ver != 2) return EOPNOTSUPP;
  static_assert(sizeof(iwx_he_sta_context_cmd) == 88, "HE context v2 ABI");
  const sta_he::ApHe &he = _sta.ap_he;
  iwx_he_sta_context_cmd cmd{};
  cmd.sta_id = IWX_STATION_ID;
  cmd.tid_limit = 1; /* single-TID aggregation */
  uint32_t flags = IWX_HE_NIC_NOT_ACK_ENABLED;
  cmd.bss_color = he.bss_color();
  if (he.op_params & sta_he::kOpBssColorDisabled) flags |= IWX_HE_BSS_COLOR_DIS;
  if (he.op_params & sta_he::kOpPartialBssColor) flags |= IWX_HE_PARTIAL_BSS_COLOR;
  cmd.htc_trig_based_pkt_ext = static_cast<uint8_t>(he.op_params & sta_he::kOpPeDurationMask);
  cmd.frame_time_rts_th = htole16(static_cast<uint16_t>((he.op_params & sta_he::kOpRtsThresholdMask) >> 4));
  cmd.htc_flags = htole32(sta_he::htc_flags(he));
  if (he.mac[2] & sta_he::kMac2Ba32) flags |= IWX_HE_32BIT_BA_BITMAP;
  if (he.mac[2] & sta_he::kMac2AckEn) flags |= IWX_HE_ACK_ENABLED;
  if (sta_he::packet_ext(he, &cmd.pkt_ext[0][0][0], 4)) flags |= IWX_HE_PACKET_EXT;
  if (he.mu_edca) {
    flags |= IWX_HE_MU_EDCA_CW;
    for (unsigned r = 0; r < 4; r++) {
      const uint8_t *rec = he.mu_edca_rec + 3 * r;
      iwx_he_backoff_conf &t = cmd.trig_based_txf[sta_he::mu_edca_fw_ac(r)];
      t.cwmin = htole16(static_cast<uint16_t>(rec[1] & 15));
      t.cwmax = htole16(static_cast<uint16_t>(rec[1] >> 4));
      t.aifsn = htole16(static_cast<uint16_t>(rec[0] & 15));
      t.mu_time = htole16(rec[2]);
    }
  }
  cmd.flags = htole32(flags);
  const int err = send_cmd(iwx_cmd_id(IWX_STA_HE_CTXT_CMD, IWX_DATA_PATH_GROUP, 0), &cmd,
                           ver == 1 ? 80 : sizeof(cmd), false, nullptr);
  char b[112];
  plat_snprintf(b, sizeof(b), "station: Wi-Fi 6 context v%u: BSS color %u, flags 0x%04x%s", ver, cmd.bss_color,
                static_cast<unsigned>(flags), err ? " (refused)" : "");
  _log(b);
  return err;
}

bool IwxDevice::sta_rate_control() {
  if (!_sta_sta_added) return false;
  iwx_tlc_config_cmd_v4 c{};
  c.sta_id = IWX_STATION_ID;
  /* Legacy rate indexes: 0-3 CCK, 4-11 OFDM 6..54. */
  c.non_ht_rates = htole16(static_cast<uint16_t>(_sta.channel <= 14 ? 0x0fff : 0x0ff0));
  const uint8_t ant = valid_tx_ant();
  c.chains = static_cast<uint8_t>(((ant & 1) ? IWX_TLC_MNG_CHAIN_A_MSK : 0) |
                                  ((ant & 2) ? IWX_TLC_MNG_CHAIN_B_MSK : 0));
  const bool mimo = _sta.mimo && (ant & 3) == 3;
  if (_sta.he) {
    /* ForbiddenItlwm iwx_rs_fw_he_set_enabled_rates: the AP's HE receive
     * map against ours (MCS 0-11, two streams), 80 MHz and below. */
    const sta_he::ApHe &he = _sta.ap_he;
    c.mode = IWX_TLC_MNG_MODE_HE;
    const unsigned nss = mimo && sta_he::ap_streams(he.rx_mcs80) > 1 ? 2u : 1u;
    for (unsigned ss = 0; ss < nss; ss++)
      c.ht_rates[ss][IWX_TLC_MCS_PER_BW_80] = htole16(sta_he::tlc_mask(he.rx_mcs80, ss, he.ldpc()));
    uint16_t flags = 0;
    if ((ant & 3) == 3 && (he.phy[2] & sta_he::kPhy2StbcRxUnder80)) flags |= IWX_TLC_MNG_CFG_FLAGS_STBC_MSK;
    if (he.ldpc()) flags |= IWX_TLC_MNG_CFG_FLAGS_LDPC_MSK;
    c.flags = htole16(flags);
  } else if (_sta.vht) {
    c.mode = IWX_TLC_MNG_MODE_VHT;
    c.ht_rates[IWX_TLC_NSS_1][IWX_TLC_MCS_PER_BW_80] = htole16(0x03ff); /* MCS 0-9 */
    if (mimo) c.ht_rates[IWX_TLC_NSS_2][IWX_TLC_MCS_PER_BW_80] = htole16(0x03ff);
  } else if (_sta.ht) {
    c.mode = IWX_TLC_MNG_MODE_HT;
    c.ht_rates[IWX_TLC_NSS_1][IWX_TLC_MCS_PER_BW_80] = htole16(0x00ff); /* MCS 0-7 */
    if (mimo) c.ht_rates[IWX_TLC_NSS_2][IWX_TLC_MCS_PER_BW_80] = htole16(0x00ff);
  } else {
    c.mode = IWX_TLC_MNG_MODE_NON_HT;
  }
  c.max_ch_width = static_cast<uint8_t>(_sta.width >= 80 ? IWX_TLC_MNG_CH_WIDTH_80MHZ
                                        : _sta.width >= 40 ? IWX_TLC_MNG_CH_WIDTH_40MHZ
                                                           : IWX_TLC_MNG_CH_WIDTH_20MHZ);
  if (!_sta.he && (_sta.ht || _sta.vht)) {
    c.sgi_ch_width_supp = static_cast<uint8_t>((1u << IWX_TLC_MNG_CH_WIDTH_20MHZ) |
                                               (1u << IWX_TLC_MNG_CH_WIDTH_40MHZ) |
                                               (_sta.vht ? (1u << IWX_TLC_MNG_CH_WIDTH_80MHZ) : 0u));
    if (sta_tx::allow_stbc_tx(ant, _sta.vht, _sta.ap_ht_cap, _sta.ap_vht_cap))
      c.flags = htole16(IWX_TLC_MNG_CFG_FLAGS_STBC_MSK);
  }
  /* The longest MPDU the AP takes (iwlwifi rs_fw_get_max_amsdu_len): VHT
   * Capabilities bits 0-1, else HT Capabilities bit 11. */
  uint16_t max_mpdu = 0;
  if (_sta.vht || _sta.he) {
    static const uint16_t vht_mpdu[4] = {3895, 7991, 11454, 3895};
    max_mpdu = vht_mpdu[_sta.ap_vht_cap & 3];
  } else if (_sta.ht) {
    max_mpdu = (_sta.ap_ht_cap & 0x0800) ? 7935 : 3839;
  }
  c.max_mpdu_len = htole16(max_mpdu);
  const uint32_t id = iwx_cmd_id(IWX_TLC_MNG_CONFIG_CMD, IWX_DATA_PATH_GROUP, 0);
  const uint8_t ver = cmd_version(IWX_DATA_PATH_GROUP, IWX_TLC_MNG_CONFIG_CMD);
  const bool v6 = use_mld() && mld_cmd::station_tlc_v6(ver, _card.wh);
  if (use_mld() && ver != 4 && !v6) {
    _sta_tlc = false;
    _log("station: MLD TLC_MNG_CONFIG_CMD version " + std::to_string(ver) + " not supported, fixed rates");
    return false;
  }
  if (!nic_lock()) return false;
  int err;
  if (v6) {
    /* Linux fw/api/rs.h and mld/tlc.c: v6 keeps the A/B chain mask and
     * LE16 flags from v4. Zero max_tx_op leaves TXOP unlimited. */
    iwx_tlc_config_cmd_v6 c6{};
    c6.sta_mask = htole32(1u << IWX_STATION_ID);
    c6.phy_id = htole32(kStaPhy);
    c6.max_ch_width = c.max_ch_width;
    c6.mode = c.mode;
    c6.chains = c.chains;
    c6.sgi_ch_width_supp = c.sgi_ch_width_supp;
    c6.flags = c.flags;
    c6.non_ht_rates = c.non_ht_rates;
    for (unsigned ss = 0; ss < 2; ++ss)
      c6.ht_rates[ss][IWX_TLC_MCS_PER_BW_80] = htole32(le16toh(c.ht_rates[ss][IWX_TLC_MCS_PER_BW_80]));
    c6.max_mpdu_len = c.max_mpdu_len;
    err = send_cmd(id, &c6, sizeof(c6), false, nullptr);
  } else if (ver == 4) {
    err = send_cmd(id, &c, sizeof(c), false, nullptr);
  } else {
    iwl_tlc_config_cmd_v3 v3{};
    v3.sta_id = c.sta_id;
    v3.max_ch_width = c.max_ch_width;
    v3.mode = c.mode;
    v3.chains = c.chains;
    v3.flags = c.flags;
    v3.non_ht_rates = c.non_ht_rates;
    v3.ht_rates[0][0] = c.ht_rates[0][0];
    v3.ht_rates[1][0] = c.ht_rates[1][0];
    v3.sgi_ch_width_supp = c.sgi_ch_width_supp;
    v3.max_mpdu_len = c.max_mpdu_len;
    err = send_cmd(id, &v3, sizeof(v3), false, nullptr);
  }
  nic_unlock();
  _sta_tlc = err == 0;
  _log(_sta_tlc ? "station: firmware rate control on (TLC v" + std::to_string(ver) + (_sta.he ? ", Wi-Fi 6" : "") + ")"
                : "station: rate control refused (" + std::to_string(err) + "), fixed rates");
  return _sta_tlc;
}

void IwxDevice::sta_leave() {
  _sta_ba_probe = {};
  if (!_sta_phy_added && !_sta_mac_added && !_sta_binding_added && !_sta_link_added && !_sta_sta_added) return;
  if (use_mld()) {
    if (_be201_txagg && virtual_sta_concurrent() && healthy() && !listener_suspend("station leave"))
      return; // Only a firmware reset may reclaim uncertain listener resources.
    if (!_fw_error && nic_lock()) {
      if (_be201_txagg) {
        update_dynamic_quota_priority(true);
        if (!healthy()) {
          nic_unlock();
          return;
        }
        const int err = _sta_multicast.update(false, [&](unsigned port) { return mcast_filter(kNoBss, port, true); });
        if (err) {
          _log("station: MLD multicast clear refused (" + std::to_string(err) + ")");
          listener_require_reset();
          nic_unlock();
          return;
        }
      }
      if (late_listener() && _sta_assoc) {
        /* Clear the MAC's association before removing its AP station, as in
         * iwlmld. BE201 FM can assert at STA_REMOVE while MAC 1 is associated. */
        const int err = mld_sta_mac_cmd(IWX_FW_CTXT_ACTION_MODIFY, false);
        _log("station: MLD MAC 1 disassociate -> " + std::to_string(err));
        if (!err) _sta_assoc = false;
        check_health();
        if (err) listener_require_reset();
      }
      /* MLD teardown order (Linux mvm/mld-mac80211.c + mld-sta.c + link.c):
       * session protection, RX BAIDs, TX flush, SCD queue remove, keys,
       * STA remove, link deactivate, link remove, MAC remove, PHY remove. */
      if (_sta_session_prot && _sta_link_active && !_fw_error) {
        const uint8_t sp_ver = cmd_version(IWX_MAC_CONF_GROUP, IWX_SESSION_PROTECTION_CMD);
        iwx_session_prot_cmd sp{};
        sp.id_and_color = htole32((sp_ver != IWX_FW_CMD_VER_UNKNOWN && sp_ver >= 2)
                                      ? kStaLink
                                      : IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
        sp.action = htole32(IWX_FW_CTXT_ACTION_REMOVE);
        sp.conf_id = htole32(IWX_SESSION_PROTECT_CONF_ASSOC);
        if (const int e = send_cmd(iwx_cmd_id(IWX_SESSION_PROTECTION_CMD, IWX_MAC_CONF_GROUP, 0), &sp, sizeof(sp),
                                   false, nullptr))
          _log("station: MLD could not cancel session protection (" + std::to_string(e) + ")");
      }
      if (_sta_sta_added && _sta_ba_tids && !_fw_error) {
        for (unsigned tid = 0; tid < 8 && !_fw_error; tid++) {
          if (!((_sta_ba_tids >> tid) & 1)) continue;
          if (const int e = mld_sta_remove_baid(tid)) {
            _log("station: MLD could not remove Block Ack on TID " + std::to_string(tid) +
                 " (" + std::to_string(e) + ")");
            if (_be201_txagg) listener_require_reset();
          }
        }
      }
      /* Buffered frames go up before the firmware can reuse these BAIDs. */
      for (unsigned tid = 0; tid < 8; tid++)
        if ((_sta_ba_tids >> tid) & 1) _reorder.close(_sta_baid[tid]);
      if (_sta_sta_added && !_fw_error) {
        iwx_tx_path_flush_cmd f{};
        f.sta_id = htole32(IWX_STATION_ID);
        f.tid_mask = htole16(0xffff);
        if (const int e = send_cmd(IWX_TXPATH_FLUSH, &f, sizeof(f), _be201_txagg, nullptr)) {
          _log("station: MLD could not flush before removing it (" + std::to_string(e) + ")");
          if (_be201_txagg) listener_require_reset();
        }
      }
      if (_sta_agg_queue_enabled && !_fw_error) {
        if (const int e = disable_queue(IWX_STATION_ID, 0)) {
          _log("station: MLD could not disable TX agg queue (" + std::to_string(e) + ")");
          if (_be201_txagg) listener_require_reset();
        }
      }
      if (_sta_sta_added && !_fw_error && (ax203_card() || late_listener() || _card.ma)) {
        /* Back to continuous awake before the station goes. */
        iwx_device_power_cmd pw{};
        pw.flags = 0;
        if (const int e = send_cmd(IWX_POWER_TABLE_CMD, &pw, sizeof(pw), false, nullptr))
          _log("station: MLD device power restore refused (" + std::to_string(e) + ")");
        if (const int e = mld_sta_power(0, 0))
          _log("station: MLD MAC power restore refused (" + std::to_string(e) + ")");
      }
      if (_sta_queue_enabled && !_fw_error) {
        if (const int e = disable_queue(IWX_STATION_ID, IWX_MGMT_TID)) {
          _log("station: MLD could not disable queue (" + std::to_string(e) + ")");
          if (_be201_txagg) listener_require_reset();
        }
      }
      if (_sta_sta_added && !_fw_error) {
        if (_sta_ptk_flags) mld_sec_key_remove(0, _sta_ptk_flags, true);
        for (unsigned i = 0; i < 4 && !_fw_error; i++) {
          if ((_sta_gtk_mask >> i) & 1)
            mld_sec_key_remove(i, _sta_gtk_flags[i], true);
        }
        if (_sta_igtk_id && !_fw_error)
          mld_sec_key_remove(_sta_igtk_id, _sta_igtk_flags, true);
      }
      if (_sta_sta_added && !_fw_error) {
        iwx_remove_sta_cmd rm{};
        rm.sta_id = htole32(IWX_STATION_ID);
        const int e = send_cmd(IWX_WIDE_ID(IWX_MAC_CONF_GROUP, IWX_STA_REMOVE_CMD),
                               &rm, sizeof(rm), late_listener(), nullptr);
        if (e)
          _log("station: MLD station remove refused (" + std::to_string(e) + ")");
        if (late_listener()) {
          check_health();
          if (e) listener_require_reset();
        }
      }
      if (_sta_link_active && !_fw_error) {
        if (const int e = mld_sta_link_modify(false, IWX_LINK_CONTEXT_MODIFY_ACTIVE)) {
          _log("station: MLD link deactivate refused (" + std::to_string(e) + ")");
          if (_be201_txagg) listener_require_reset();
        }
      }
      if (_sta_link_added && !_fw_error) {
        if (const int e = mld_sta_link_remove()) {
          _log("station: MLD link remove refused (" + std::to_string(e) + ")");
          if (_be201_txagg) listener_require_reset();
        }
      }
      if (_sta_mac_added && !_fw_error) {
        if (const int e = mld_sta_mac_cmd(IWX_FW_CTXT_ACTION_REMOVE, false)) {
          _log("station: MLD MAC config remove refused (" + std::to_string(e) + ")");
          if (_be201_txagg) listener_require_reset();
        }
      }
      if (_sta_phy_added && !_fw_error) {
        if (const int e = phy_cmd(kStaPhy, _sta.channel, 20, IWX_FW_CTXT_ACTION_REMOVE)) {
          _log("station: MLD PHY context remove refused (" + std::to_string(e) + ")");
          if (_be201_txagg) listener_require_reset();
        }
      }
      nic_unlock();
    } else if (late_listener()) {
      check_health();
      listener_require_reset();
    }
    if (_be201_txagg) {
      if (!healthy()) return;
      _ll_sta_on = _ll_awdl_on = false;
      _sta_session_on = false;
      _sta_session_sent_us = _sta_join_us = 0;
    }
    _sta_phy_added = _sta_mac_added = _sta_binding_added = _sta_link_added = _sta_link_active = false;
    _sta_sta_added = _sta_queue_enabled = _sta_agg_queue_enabled = _sta_agg_active = _sta_assoc = _sta_tlc = _sta_session_prot = _sta_mfp = false;
    _sta_paused = false;
    _sta_ba_tids = _sta_gtk_mask = _sta_igtk_id = 0;
    _sta_ptk_flags = 0;
    std::memset(_sta_baid, 0xff, sizeof(_sta_baid));
    _staq.queued = 0;
    _sta_aggq.queued = 0;
    return;
  }
  if (!_fw_error && nic_lock()) {
    _sta_assoc = false;
    update_dynamic_quota_priority();
    /* The multicast filter goes back to the listener's broadcast BSSID. */
    mcast_filter(kNoBss);
    /* iwlwifi's teardown order: queue, station, quota, binding, MAC, PHY.
     * A station removed with its queue still enabled, or a time quota naming
     * a binding that is gone, asserts the firmware at the next join. */
    /* The TVQM queue needs no command: the firmware frees a removed
     * station's queues (iwl_mvm_disable_txq with the new TX API). */
    /* OpenBSD/itlwm's iwx_deauth starts by cancelling the session protection
     * and flushing the station (iwx_flush_sta: drain on, TXPATH_FLUSH of all
     * TIDs, drain off) before REMOVE_STA. Skipping both, a join whose access
     * point never answered authentication left frames queued and the time
     * event live: REMOVE_STA timed out and the firmware asserted (LMAC 0x125F),
     * three joins in a row in #21. */
    if (_sta_session_prot && _sta_mac_added && !_fw_error) {
      iwx_session_prot_cmd sp{};
      sp.id_and_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
      sp.action = htole32(IWX_FW_CTXT_ACTION_REMOVE);
      sp.conf_id = htole32(IWX_SESSION_PROTECT_CONF_ASSOC);
      if (const int e = send_cmd(iwx_cmd_id(IWX_SESSION_PROTECTION_CMD, IWX_MAC_CONF_GROUP, 0), &sp, sizeof(sp),
                                 false, nullptr))
        _log("station: could not cancel session protection (" + std::to_string(e) + ")");
    }
    if (_sta_sta_added && !_fw_error) {
      const auto drain = [this](bool on) {
        iwx_add_sta_cmd d{};
        d.sta_id = IWX_STATION_ID;
        d.mac_id_n_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
        d.add_modify = IWX_STA_MODE_MODIFY;
        d.station_flags = htole32(on ? IWX_STA_FLG_DRAIN_FLOW : 0u);
        d.station_flags_msk = htole32(IWX_STA_FLG_DRAIN_FLOW);
        uint32_t status = IWX_ADD_STA_SUCCESS;
        return send_cmd_status(IWX_ADD_STA, &d, sizeof(d), &status);
      };
      int e = drain(true);
      if (!e && !_fw_error) {
        iwx_tx_path_flush_cmd f{};
        f.sta_id = htole32(IWX_STATION_ID);
        f.tid_mask = htole16(0xffff);
        e = send_cmd(IWX_TXPATH_FLUSH, &f, sizeof(f), false, nullptr);
        if (!e && !_fw_error) e = drain(false);
      }
      if (e) _log("station: could not flush before removing it (" + std::to_string(e) + ")");
    }
    for (unsigned tid = 0; tid < 8; tid++) {
      if ((_sta_ba_tids >> tid) & 1) _reorder.close(_sta_baid[tid]);
    }
    if (_sta_sta_added && !_fw_error) {
      iwx_rm_sta_cmd rm{};
      rm.sta_id = IWX_STATION_ID;
      send_cmd(IWX_REMOVE_STA, &rm, sizeof(rm), false, nullptr);
    }
    if (_sta_binding_added && !_sta_shared_binding && !_fw.has_capa(IWX_UCODE_TLV_CAPA_DYNAMIC_QUOTA)) {
      iwx_time_quota_cmd tq{};
      for (unsigned i = 0; i < IWX_MAX_BINDINGS; i++) tq.quotas[i].id_and_color = htole32(IWX_FW_CTXT_INVALID);
      tq.quotas[0].id_and_color = htole32(IWX_FW_CMD_ID_AND_COLOR(0, 0));
      tq.quotas[0].quota = htole32(IWX_MAX_QUOTA);
      send_cmd(IWX_TIME_QUOTA_CMD, &tq, sizeof(tq), false, nullptr);
    }
    if (_sta_binding_added) {
      if (_sta_shared_binding) {
        _sta_mac_added = false; /* binding_cmd() then lists the listener alone */
        binding_cmd(IWX_FW_CTXT_ACTION_MODIFY);
        _sta_mac_added = true;
      } else {
        const uint32_t mac = IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0);
        binding_for(kStaBinding, kStaPhy, &mac, 1, _sta.channel, IWX_FW_CTXT_ACTION_REMOVE);
      }
    }
    if (_sta_mac_added) {
      sta_mac_cmd(IWX_FW_CTXT_ACTION_REMOVE, false);
      _sta_mac_added = false;
    }
    if (_sta_phy_added) phy_cmd(kStaPhy, _sta.channel, 20, IWX_FW_CTXT_ACTION_REMOVE);
    _sta_shared_binding = false;
    _same_chan_probe = false;
    if (_mac_added && !_fw_error && _sta.channel == _channel)
      mac_ctxt_cmd(IWX_FW_CTXT_ACTION_MODIFY);
    nic_unlock();
  }
  _sta_phy_added = _sta_mac_added = _sta_binding_added = _sta_sta_added = _sta_shared_binding = false;
  _same_chan_probe = false;
  _sta_queue_enabled = _sta_agg_queue_enabled = _sta_agg_active = _sta_assoc = _sta_tlc = _sta_session_prot = _sta_mfp = false;
  _ll_sta_on = _ll_awdl_on = false;
  _sta_ba_tids = 0;
  std::memset(_sta_baid, 0xff, sizeof(_sta_baid));
  _staq.queued = 0;
  _sta_aggq.queued = 0;
}

bool IwxDevice::sta_fw_ba() const {
  if (!_sta_tlc || !gen3() || use_mld()) return false;
  // Let TLC own ADDBA on Ty and integrated So/GF. Keep the 128-entry
  // DMA fallback on host ADDBA: on Ty it produced no TX BA notifications.
  const auto version = cmd_version(IWX_DATA_PATH_GROUP, IWX_TLC_MNG_CONFIG_CMD);
  const bool offload = _fw.has_capa(IWX_UCODE_TLV_CAPA_TLC_OFFLOAD);
  return cards::ty_tx_ba_offload(_hw_rev, _sta_aggq.count, offload, version) ||
         (cards::so_gf_tx_ba_offload(_card.so_gf, _sta_aggq.count, offload, version) &&
          !_sta_ba_probe.retired());
}

bool IwxDevice::sta_fw_ba_fallback(uint64_t now) {
  if (!_card.so_gf || _sta_paused || !_sta_assoc || !_sta_agg_queue_enabled || _fw_error) return false;
  _sta_ba_probe.resume(now);
  _sta_ba_probe.tick(now, _sta_aggq.queued, [this] { return sta_tx_agg_enable(false); });
  return _sta_ba_probe.retired();
}

bool IwxDevice::sta_tx_agg_setup() {
  if (!_sta_sta_added || !_sta_assoc || !_sta_aggq.count || _fw_error) return false;
  if (_sta_agg_queue_enabled) return true;
  if (!nic_lock()) return false;
  const int err = enable_queue(_sta_aggq, IWX_STATION_ID, 0);
  nic_unlock();
  if (err) {
    _log("station: TX aggregation queue refused (" + std::to_string(err) + ")");
    return false;
  }
  _sta_agg_queue_enabled = true;
  _sta_agg_active = false;
  _sta_agg_seq = static_cast<uint16_t>(_sta_aggq.cur & 0xfff);
  _log("station: TX aggregation queue open (qid " + std::to_string(_sta_aggq.qid) + ", tid 0)");
  return true;
}

bool IwxDevice::sta_tx_agg_enable(bool on) {
  if (!_sta_sta_added || !_sta_agg_queue_enabled || _fw_error) return false;
  if (use_mld()) {
    _sta_agg_active = on;
    return true;
  }
  iwx_add_sta_cmd cmd{};
  cmd.sta_id = IWX_STATION_ID;
  cmd.station_type = IWX_STA_LINK;
  cmd.mac_id_n_color = htole32(IWX_FW_CMD_ID_AND_COLOR(kStaMac, 0));
  cmd.add_modify = IWX_STA_MODE_MODIFY;
  cmd.tid_disable_tx = htole16(static_cast<uint16_t>(on ? 0xfffe : 0xffff));
  cmd.modify_mask = IWX_STA_MODIFY_TID_DISABLE_TX;
  uint32_t status = IWX_ADD_STA_SUCCESS;
  if (!nic_lock()) return false;
  const int err = send_cmd_status(IWX_ADD_STA, &cmd, sizeof(cmd), &status);
  nic_unlock();
  const bool ok = !err && (status & IWX_ADD_STA_STATUS_MASK) == IWX_ADD_STA_SUCCESS;
  if (ok) _sta_agg_active = on;
  else _log("station: TX aggregation " + std::string(on ? "enable" : "disable") + " refused (" + std::to_string(err) + ")");
  return ok;
}

bool IwxDevice::sta_tx_agg_flush() {
  if (!_sta_sta_added || !_sta_agg_queue_enabled || _fw_error) return false;
  iwx_tx_path_flush_cmd cmd{};
  cmd.sta_id = htole32(IWX_STATION_ID);
  cmd.tid_mask = htole16(1u);
  if (!nic_lock()) return false;
  const int err = send_cmd(IWX_TXPATH_FLUSH, &cmd, sizeof(cmd), false, nullptr);
  nic_unlock();
  if (!err) {
    _sta_aggq.tail = _sta_aggq.cur & (_sta_aggq.count - 1);
    _sta_aggq.queued = 0;
    _sta_agg_seq = static_cast<uint16_t>(_sta_aggq.cur & 0xfff);
  } else if (use_mld()) {
    _log("station: MLD TX aggregation flush refused (" + std::to_string(err) + ")");
  }
  return err == 0;
}

int IwxDevice::sta_transmit_agg(const uint8_t *frame, size_t len, bool encrypt, bool kick) {
  if (!sta_tx_agg_ready() || _fw_error) return -1;
  TxRate rate;
  if (_sta_tlc) {
    rate.kind = TxRate::Auto;
  } else if (_sta.ht || _sta.vht) {
    rate.kind = TxRate::Ht;
    rate.mcs = _sta.mimo ? 12 : 7;
  } else {
    rate.kind = TxRate::Legacy;
    rate.mbps_x2 = 108;
  }
  const int slot = transmit_on(_sta_aggq, frame, len, rate, encrypt, kick);
  if (slot >= 0) {
    _sta_agg_seq = static_cast<uint16_t>((_sta_agg_seq + 1) & 0xfff);
    if (_card.so_gf) _sta_ba_probe.submitted();
  }
  return slot;
}

void IwxDevice::sta_kick_tx_agg() {
  if (!sta_tx_agg_ready() || _fw_error) return;
  plat_fence();
  wr(IWX_HBUS_TARG_WRPTR, (_sta_aggq.qid << 16) | _sta_aggq.cur);
}
