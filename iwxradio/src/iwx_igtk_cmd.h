// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "iwxreg.h"

// MGMT_MCAST_KEY (0x1f), SEC_MGMT_MULTICAST_KEY_CMD_API_S_VER_2.
// See iwlwifi fw/api/sta.h and iwl_mvm_send_sta_igtk in mvm/sta.c.
// The sequence starts immediately after sta_id, not on an 8-byte boundary.
#pragma pack(push, 1)
struct IgtkCmdV2 {
  uint32_t ctrl_flags;
  uint8_t igtk[32];
  uint32_t key_id;
  uint32_t sta_id;
  uint64_t receive_seq_cnt;
};
#pragma pack(pop)
static_assert(sizeof(IgtkCmdV2) == 52);
static_assert(offsetof(IgtkCmdV2, receive_seq_cnt) == 44);

inline IgtkCmdV2 iwx_igtk_cmd_v2(unsigned key_id, const uint8_t *key, uint64_t rsc, bool gmac256 = false) {
  IgtkCmdV2 cmd{};
  // The management multicast command uses the firmware CCM selector for
  // BIP-CMAC-128. This does not change the negotiated management cipher.
  constexpr uint32_t kGcmp = 5, kKey32 = 1u << 12;
  cmd.ctrl_flags = htole32(gmac256 ? kGcmp | kKey32 : IWX_STA_KEY_FLG_CCM);
  std::memcpy(cmd.igtk, key, gmac256 ? 32 : 16);
  cmd.key_id = htole32(key_id);
  cmd.sta_id = htole32(IWX_STATION_ID);
  cmd.receive_seq_cnt = htole64(rsc);
  return cmd;
}
