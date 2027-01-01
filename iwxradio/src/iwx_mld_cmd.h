// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "iwxreg.h"
#include "plat.h"
#include <cstring>

/* Keep the listener, its peers and the associated station on the same ABI.
 * Each command has its own version. Unknown versions retain the legacy layout. */
namespace mld_cmd {
// SEC_KEY and BAID REMOVE need a successful completion, which may be
// header-only. BAID ADD additionally checks its allocation payload.
constexpr bool valid_reply(unsigned group, size_t len) {
  return !(group & IWX_CMD_FAILED_MSK) && len >= sizeof(iwx_rx_packet) && len <= IWX_CMD_RESP_MAX;
}

inline void multicast_all(iwx_mcast_filter_cmd &cmd, const uint8_t *bssid, unsigned port) {
  cmd.port_id = static_cast<uint8_t>(port);
  cmd.filter_own = 1;
  cmd.count = 0;
  cmd.pass_all = 1;
  std::memcpy(cmd.bssid, bssid, sizeof(cmd.bssid));
}

/* Sc/WH c102 also advertises TLC v6, but only its listener uses it.
 * Keep the associated station on its existing fixed rates there. */
constexpr bool station_tlc_v6(uint8_t version, bool wh) {
  return version == 6 && !wh;
}

template <class Send>
int mac_power(uint8_t version, unsigned mac_id, uint16_t flags, uint32_t timeout,
              uint8_t skip_dtim, Send send) {
  const auto fill = [&](auto pm) {
    pm.id_and_color = htole32(IWX_FW_CMD_ID_AND_COLOR(mac_id, 0));
    pm.flags = htole16(flags);
    pm.keep_alive_seconds = htole16(25);
    pm.rx_data_timeout = pm.tx_data_timeout = htole32(timeout);
    pm.skip_dtim_periods = skip_dtim;
    return send(pm);
  };
  if (version == 3) return fill(iwx_mac_power_cmd_v3{});
  return fill(iwx_mac_power_cmd{});
}

template <class Send>
int virtual_mac_power(uint8_t version, Send send) {
  // Associated virtual BSS: stay awake and avoid c107's zero keep-alive timer.
  return mac_power(version, 0, 0, 50000, 0, send);
}

template <class Send>
int mac(uint8_t version, Send send) {
  if (version == 4) return send(iwx_mac_config_cmd_v4{});
  return send(iwx_mac_config_cmd{});
}

template <class Send>
auto station(uint8_t version, unsigned link, Send send) {
  if (version == 3) {
    iwx_sta_cfg_cmd_v3 cmd{};
    cmd.link_mask = htole32(1u << link);
    return send(cmd, sizeof(cmd));
  }
  iwx_sta_cfg_cmd_v2 cmd{};
  cmd.link_id = htole32(link);
  return send(cmd, version > 1 && version != IWX_FW_CMD_VER_UNKNOWN ? sizeof(cmd) : sizeof(iwx_sta_cfg_cmd_v1));
}

/* BE201 c107 listener TX A-MPDU: the AWDL listener is a BSS_STA associated
 * with a virtual AP. This context is created unassociated, then modified when
 * the placeholder peer exists and the virtual link is active. */
inline void be201_virtual_mac(iwx_mac_config_cmd_v4 &cmd, bool associated) {
  cmd.mac_type = htole32(IWX_FW_MAC_TYPE_BSS_STA);
  cmd.filter_flags = htole32(IWX_MAC_CFG_FILTER_ACCEPT_CONTROL_AND_MGMT |
                             IWX_MAC_CFG_FILTER_ACCEPT_GRP |
                             IWX_MAC_CFG_FILTER_ACCEPT_BEACON);
  cmd.he_support = 1;
  cmd.nic_not_ack_enabled = 0;
  cmd.client.is_assoc = associated ? 1u : 0u;
  cmd.client.assoc_id = htole16(associated ? 1u : 0u);
}

/* The placeholder/peer station carries the TX A-MPDU limits: exponent 7,
 * 2 us spacing (density 4) and hardware ACK enabled. The initial
 * placeholder is unassociated (AID 0, SISO); after association it and the
 * real peers use AID 1, MIMO. */
inline void be201_virtual_peer(iwx_sta_cfg_cmd_v3 &cmd, bool associated) {
  cmd.assoc_id = htole32(associated ? 1u : 0u);
  cmd.mimo = htole32(associated ? 1u : 0u);
  cmd.ack_enabled = htole32(1);
  cmd.tx_ampdu_max_size = htole32(7);
  cmd.tx_ampdu_spacing = htole32(4);
}

/* HE80 TLC for BE201 c107: mode 3, no SGI restriction, MCS 4..11. */
inline void tlc_he(iwx_tlc_config_cmd_v6 &cmd, bool two) {
  cmd.mode = IWX_TLC_MNG_MODE_HE;
  cmd.sgi_ch_width_supp = 0;
  cmd.ht_rates[IWX_TLC_NSS_1][IWX_TLC_MCS_PER_BW_80] = htole32(0x0ff0);
  cmd.ht_rates[IWX_TLC_NSS_2][IWX_TLC_MCS_PER_BW_80] = htole32(two ? 0x0ff0 : 0);
}

/* VHT80 TLC for BE201 c107: mode 2, SGI on 20/40/80 MHz, MCS 4..9. */
inline void tlc_vht(iwx_tlc_config_cmd_v6 &cmd, bool two) {
  cmd.mode = IWX_TLC_MNG_MODE_VHT;
  cmd.sgi_ch_width_supp = static_cast<uint8_t>((1u << IWX_TLC_MNG_CH_WIDTH_20MHZ) |
                                               (1u << IWX_TLC_MNG_CH_WIDTH_40MHZ) |
                                               (1u << IWX_TLC_MNG_CH_WIDTH_80MHZ));
  cmd.ht_rates[IWX_TLC_NSS_1][IWX_TLC_MCS_PER_BW_80] = htole32(0x03f0);
  cmd.ht_rates[IWX_TLC_NSS_2][IWX_TLC_MCS_PER_BW_80] = htole32(two ? 0x03f0 : 0);
}

inline void listener_edca(iwx_link_config_cmd &cmd) {
  /* EDCA defaults for a link (802.11-2016 table 9-137), firmware AC order.
   * The listener needs them as much as a station link: with a Wi-Fi station
   * time-sharing the radio, an AWDL link without EDCA/QoS parameters loses
   * its transmit opportunities (Concurrent mode). */
  struct Edca {
    uint16_t cw_min, cw_max;
    uint8_t aifsn;
    uint16_t txop_32us;
    uint8_t fifo;
  };
  static constexpr Edca kEdca[IWX_AC_NUM] = {
      {15, 1023, 7, 0, IWX_GEN2_EDCA_TX_FIFO_BK},
      {15, 1023, 3, 0, IWX_GEN2_EDCA_TX_FIFO_BE},
      {7, 15, 2, 94, IWX_GEN2_EDCA_TX_FIFO_VI},
      {3, 7, 2, 47, IWX_GEN2_EDCA_TX_FIFO_VO},
  };
  for (unsigned ac = 0; ac < IWX_AC_NUM; ac++) {
    cmd.ac[ac].cw_min = htole16(kEdca[ac].cw_min);
    cmd.ac[ac].cw_max = htole16(kEdca[ac].cw_max);
    cmd.ac[ac].aifsn = kEdca[ac].aifsn;
    cmd.ac[ac].fifos_mask = static_cast<uint8_t>(1u << kEdca[ac].fifo);
    cmd.ac[ac].edca_txop = htole16(static_cast<uint16_t>(kEdca[ac].txop_32us * 32));
  }
}

inline constexpr uint8_t kVirtualBssid[6] = {0x00, 0x25, 0x00, 0xff, 0x94, 0x73};

inline void listener_qos(iwx_link_config_cmd &cmd, int width, int channel) {
  cmd.qos_flags = htole32(IWX_MAC_QOS_FLG_UPDATE_EDCA |
                          (width > 20 && channel > 14 ? IWX_MAC_QOS_FLG_TGN : 0u));
}
} // namespace mld_cmd
