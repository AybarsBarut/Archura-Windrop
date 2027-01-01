// SPDX-License-Identifier: BSD-3-Clause OR GPL-2.0-only
// RTL8922AE BE BB-gain ELM decoder and PHY0 programming.
#pragma once

#include "rtw89_elm.h"
#include "rtw89_proxy.h"
#include "rtw89_stage.h"

#include <array>
#include <cstdint>
#include <span>
#include <string>
#include <vector>

namespace rtw89 {

// Sizes from phy_be.c/core.h.  The two BE bandwidth classes are 20/40 and
// 80/160/320; this Phase 2 port uses the 20/40/80 channel subset.
constexpr std::size_t kBeGainBandCount = 12;
constexpr std::size_t kBeGainBwCount = 2;
constexpr std::size_t kBeRfPathCount = 2;
constexpr std::size_t kBeLnaGainCount = 7;
constexpr std::size_t kBeTiaGainCount = 2;
constexpr std::size_t kBeRpl20Count = 1;
constexpr std::size_t kBeRpl40Count = 2;
constexpr std::size_t kBeRpl80Count = 4;
constexpr std::size_t kBeRpl160Count = 8;

// Decoded rtw89_phy_bb_gain_info_be, with signed S8 values retained exactly
// as Linux stores them.  direct_writes contains only cfg_type 15 records;
// all other records are encoded fields and must not be sent to MMIO.
struct BeBbGain {
    using Lna = std::array<std::array<std::array<std::array<std::int8_t,
        kBeLnaGainCount>, kBeRfPathCount>, kBeGainBwCount>, kBeGainBandCount>;
    using Tia = std::array<std::array<std::array<std::array<std::int8_t,
        kBeTiaGainCount>, kBeRfPathCount>, kBeGainBwCount>, kBeGainBandCount>;
    using TiaLna = std::array<std::array<std::array<std::array<std::int8_t,
        kBeLnaGainCount + 1>, kBeRfPathCount>, kBeGainBwCount>, kBeGainBandCount>;
    using Rpl20 = std::array<std::array<std::array<std::int8_t,
        kBeRpl20Count>, kBeRfPathCount>, kBeGainBandCount>;
    using Rpl40 = std::array<std::array<std::array<std::int8_t,
        kBeRpl40Count>, kBeRfPathCount>, kBeGainBandCount>;
    using Rpl80 = std::array<std::array<std::array<std::int8_t,
        kBeRpl80Count>, kBeRfPathCount>, kBeGainBandCount>;
    using Rpl160 = std::array<std::array<std::array<std::int8_t,
        kBeRpl160Count>, kBeRfPathCount>, kBeGainBandCount>;

    Lna lna_gain{};
    Tia tia_gain{};
    Lna lna_op1db{};
    TiaLna tia_lna_op1db{};
    Rpl20 rpl_ofst_20{};
    Rpl40 rpl_ofst_40{};
    Rpl80 rpl_ofst_80{};
    Rpl160 rpl_ofst_160{};
    std::vector<ElmRegister> direct_writes;
};

// The five 2/5 GHz eFuse RX-gain offsets used by rtw8922a_set_rx_gain_normal.
// Entries are transformed to the signed S(8,2) representation used by Linux.
struct BeEfuseGain {
    static constexpr std::size_t kOffsetCount = 13;
    std::array<std::array<std::int8_t, kOffsetCount>, kBeRfPathCount> offset{};
    bool offset_valid = false;
};

// Decode selected ElmId::BbGain records using the byte layout of
// rtw89_phy_config_bb_gain_be(). Unknown cfg types and the Linux-only bypass
// type are ignored; cfg type 15 is retained as an actual direct write.
bool decode_bb_gain_be(std::span<const ElmRegister> records, BeBbGain &out,
                       std::string &error);

// Decode the RF logical eFuse block retained by the Phase 1 wrapper. The
// RTL8922A gain fields begin at 0xd4 (path A) and 0xd9 (path B).
bool decode_efuse_gain_be(std::span<const std::uint8_t> rf_logical,
                          BeEfuseGain &out, std::string &error);

// Channel-dependent gain tables followed by eFuse compensation after band select.
bool program_bb_gain_be(Rtw89Proxy &proxy, const BeBbGain &gain,
                        const Channel &channel, std::string &error);
bool program_efuse_gain_be(Rtw89Proxy &proxy, const BeEfuseGain &efuse,
                           const Channel &channel, std::string &error);

} // namespace rtw89
