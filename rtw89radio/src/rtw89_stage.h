// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <chrono>
#include <cstdint>
#include <functional>
#include <optional>
#include <span>
#include <string>

namespace rtw89 {

// Linux core.h: rtw89_band, rtw89_bandwidth, rtw89_subband and rtw89_sc_offset.
enum class Band : uint8_t { Ghz2 = 0, Ghz5 = 1 };

struct Channel {
    Band band;
    uint8_t primary;
    uint8_t center;
    uint8_t width_mhz;
    uint16_t primary_freq_mhz;
    uint16_t center_freq_mhz;
    uint8_t bw;
    uint8_t primary_index;  // AX-style subcarrier, phy.c: rtw89_phy_get_txsc.
    uint8_t subband;
    uint8_t primary_subband_index;  // BE subband, phy.c: rtw89_phy_get_txsb.
};

// A center of zero selects the standard channel block containing the primary.
constexpr std::optional<Channel> make_channel(Band band, int primary, int center, int width_mhz) {
    if (band == Band::Ghz2) {
        if (primary < 1 || primary > 13 || width_mhz != 20 || (center && center != primary))
            return std::nullopt;
        const auto freq = static_cast<uint16_t>(2407 + 5 * primary);
        return Channel{band, static_cast<uint8_t>(primary), static_cast<uint8_t>(primary),
                       20, freq, freq, 0, 0, 0, 0};
    }
    if (band != Band::Ghz5 || (width_mhz != 20 && width_mhz != 40 && width_mhz != 80))
        return std::nullopt;

    // core.c: the three contiguous blocks of 20 MHz 5 GHz channels, with
    // channel 165 starting a new block (NO_HT40MINUS).
    const int base = primary >= 149 ? 149 : primary >= 100 ? 100 : 36;
    const int last = base == 149 ? 165 : base == 100 ? 144 : 64;
    if (primary < base || primary > last || (primary - base) % 4)
        return std::nullopt;
    const int step = width_mhz / 5;
    const int first = base + (primary - base) / step * step;
    const int expected_center = first + (step - 4) / 2;
    if (center && center != expected_center) return std::nullopt;

    uint8_t primary_index = 0;
    if (width_mhz != 20) {
        const int delta = primary - expected_center;
        primary_index = static_cast<uint8_t>(delta > 0 ? delta / 2 : -delta / 2 + 1);
    }
    return Channel{band, static_cast<uint8_t>(primary), static_cast<uint8_t>(expected_center),
                   static_cast<uint8_t>(width_mhz), static_cast<uint16_t>(5000 + 5 * primary),
                   static_cast<uint16_t>(5000 + 5 * expected_center),
                   static_cast<uint8_t>(width_mhz == 20 ? 0 : width_mhz == 40 ? 1 : 2),
                   primary_index, static_cast<uint8_t>(base == 36 ? 1 : base == 100 ? 3 : 4),
                   static_cast<uint8_t>((primary - first) / 4)};
}

struct H2cCommand {
    uint8_t category;
    uint8_t cls;
    uint8_t function;
    std::span<const uint8_t> payload;
    bool receive_ack = false;
    bool done_ack = false;
    // Inspect a length-validated complete C2H (including its 8-byte header).
    // nullopt ignores unrelated messages, zero succeeds, other values fail.
    std::function<std::optional<uint8_t>(std::span<const uint8_t>)> response{};
    std::chrono::milliseconds timeout{2000};
};

using SendH2c = std::function<bool(const H2cCommand&, std::string&)>;

} // namespace rtw89
