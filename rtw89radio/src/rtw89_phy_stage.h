// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "rtw89_elm.h"
#include "rtw89_gain.h"
#include "rtw89_proxy.h"
#include "rtw89_stage.h"

#include <array>

namespace rtw89 {

bool apply_bb_table(Rtw89Proxy& proxy, std::span<const ElmRegister> table, std::string& error);
bool bb_postinit(Rtw89Proxy& proxy, std::string& error);
bool bb_sethw(Rtw89Proxy& proxy, std::string& error);
bool configure_trx_paths(Rtw89Proxy& proxy, std::string& error);
bool initialize_tx_power(Rtw89Proxy& proxy, std::string& error);

constexpr uint32_t tx_subband(const Channel& channel) {
    const auto sb20 = channel.primary_subband_index;
    const uint32_t sb40 = channel.bw == 2 && channel.primary > channel.center ? 1u : 0u;
    return sb20 | (sb40 << 4) | (1u << (16 + sb20));
}

// rtw8922a_chan_to_rf18_val uses the same RF18 bits for retune and MCC.
constexpr uint32_t channel_rf18(const Channel& channel) {
    return channel.center | (channel.band == Band::Ghz5 ? 0x10100u : 0u) |
           (static_cast<uint32_t>(channel.bw) << 10);
}

// rtw8922a_btc_set_rfe and rtw8922a_btc_init_cfg. The shared BTG is path B.
constexpr uint32_t coex_tx_group(uint8_t rfe, uint8_t cv, uint8_t path) {
    return rfe && path == 1 && ((rfe & 1u) || cv == 0) ? 0x55fu : 0x5ffu;
}

struct CoexGrants {
    uint32_t gnt_sw_ctrl;
    uint16_t bt_plt;
};

constexpr CoexGrants coex_grants(Band band, uint32_t bt_scoreboard, bool calibrating) {
    // mac_be.c: rtw89_mac_cfg_gnt_v2, both PHYs as in coex.c's SCC actions.
    // RTL8922A's _set_ant_v1 selects the WLAN grant as the pollution source
    // in both directions. R_BE_BT_PLT maps that to RX bit 4 and TX bit 0.
    constexpr uint32_t wl_high = 0x3ccf;
    constexpr uint32_t bt_sw_low = 0x154110;
    constexpr uint32_t bt_sw_high = 0x003fc330u;
    constexpr uint32_t wlact_sw_low = 0x01400000u;
    constexpr uint16_t plt_en = 1u << 8;
    constexpr uint16_t plt_wl = (1u << 4) | (1u << 0);
    constexpr uint16_t plt = plt_en | plt_wl;
    const bool bt_off = bt_scoreboard != 0xffffffffu && !(bt_scoreboard & (1u << 1));
    if (calibrating || bt_off) return {wl_high | bt_sw_low, plt};
    if (band == Band::Ghz5) return {wl_high | bt_sw_high | wlact_sw_low, plt};
    return {0, plt};
}

bool initialize_coex(Rtw89Proxy& proxy, uint8_t rfe, uint8_t cv, std::string& error);
enum class CoexUpdate { Channel, Calibration, Refresh };
bool configure_coex_channel(Rtw89Proxy& proxy, Band band, CoexUpdate update, std::string& error);
bool stop_coex(Rtw89Proxy& proxy, std::string& error);

inline constexpr uint32_t kPhyCapAddress = 0x1700;
using PhyCap = std::array<uint8_t, 0x38>;

// rtw8922a_phycap_parsing_*_bias_trim and RR_BIASA's four nibbles.
constexpr std::optional<uint32_t> pa_pad_bias(const PhyCap& cap, uint8_t path) {
    if (cap[0] == 0xff || path >= 2) return std::nullopt;
    const uint32_t pa = cap[path == 0 ? 0x07 : 0x34];
    const uint32_t pad = cap[path == 0 ? 0x08 : 0x35];
    return (pa & 0x0fu) | ((pad & 0x0fu) << 4) |
           ((pa & 0xf0u) << 4) | ((pad & 0xf0u) << 8);
}

bool apply_power_trim(Rtw89Proxy& proxy, const PhyCap& cap, std::string& error);

bool apply_rf_table(Rtw89Proxy& proxy, const ElmElement& table, const SendH2c& send, std::string& error);
bool read_rf_register(Rtw89Proxy& proxy, uint8_t path, uint32_t address, uint32_t& value, std::string& error);
bool set_channel(Rtw89Proxy& proxy, const Channel& channel, uint8_t cv, const BeBbGain& gain,
                 const BeEfuseGain& efuse, const std::function<bool(std::string&)>& set_tx_power,
                 std::string& error);

} // namespace rtw89
