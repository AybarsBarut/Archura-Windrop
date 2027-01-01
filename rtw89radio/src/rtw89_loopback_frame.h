// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "rtw89_rx.h"

#include <algorithm>
#include <array>
#include <iomanip>
#include <sstream>
#include <string_view>
#include <vector>

namespace rtw89 {

inline constexpr MacAddress kLoopbackMac{0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
inline constexpr MacAddress kLoopbackPeer{0x8a, 0x69, 0xda, 0x88, 0xcf, 0xa1};
inline constexpr std::array<uint8_t, 8> kLoopbackSignature{
    0x4e, 0x4b, 0x44, 0x50, 0x89, 0x22, 0xa5, 0x5a};

struct LoopbackFrame {
    std::string_view name;
    std::vector<uint8_t> mpdu;
    bool require_addr1_match = false;
};

inline std::array<LoopbackFrame, 5> build_loopback_frames() {
    constexpr MacAddress broadcast{0xff, 0xff, 0xff, 0xff, 0xff, 0xff};
    constexpr MacAddress multicast{0x33, 0x33, 0, 0, 0, 0xfb};
    constexpr std::array<uint8_t, 8> action_header{0x7f, 0x00, 0x17, 0xf2, 0x08, 0x10, 0x03, 0};
    constexpr std::array<uint8_t, 16> data_header{
        0xaa, 0xaa, 0x03, 0x00, 0x17, 0xf2, 0x08, 0x00,
        0x03, 0x04, 0x13, 0x00, 0x00, 0x00, 0x86, 0xdd};
    constexpr std::array receivers{broadcast, multicast, multicast, kLoopbackPeer, kLoopbackMac};
    constexpr std::array sources{kLoopbackMac, kLoopbackMac, kLoopbackMac, kLoopbackMac,
                                 kLoopbackPeer};
    // The final frame is self-directed (A1 = our CAM identity) while using a
    // peer source (A2); its RX descriptor must report an A1 match.
    std::array<LoopbackFrame, 5> frames{{
        {"CH8 Action", std::vector<uint8_t>(302)},
        {"CH0 Data multicast", std::vector<uint8_t>(116)},
        {"CH0 Data multicast", std::vector<uint8_t>(450)},
        {"CH0 Data unicast peer", std::vector<uint8_t>(120)},
        {"CH0 Data unicast self", std::vector<uint8_t>(120), true},
    }};
    for (size_t i = 0; i < frames.size(); ++i) {
        auto& mpdu = frames[i].mpdu;
        mpdu[0] = i == 0 ? 0xd0 : 0x08;
        std::ranges::copy(receivers[i], mpdu.begin() + 4);
        std::ranges::copy(sources[i], mpdu.begin() + 10);
        std::ranges::copy(kAwdlBssid, mpdu.begin() + 16);
        mpdu[22] = static_cast<uint8_t>((i + 1) << 4);
        const auto header = i == 0 ? std::span<const uint8_t>(action_header)
                                   : std::span<const uint8_t>(data_header);
        auto payload = std::ranges::copy(header, mpdu.begin() + 24).out;
        payload = std::ranges::copy(kLoopbackSignature, payload).out;
        *payload++ = static_cast<uint8_t>(i);
        for (; payload != mpdu.end(); ++payload)
            *payload = static_cast<uint8_t>((payload - mpdu.begin()) * 29 + i * 71);
    }
    return frames;
}

inline bool matches_loopback_frame(std::span<const uint8_t> mpdu) {
    return (mpdu.size() >= 16 && std::ranges::equal(kLoopbackMac, mpdu.subspan(10, 6))) ||
           !std::ranges::search(mpdu, kLoopbackSignature).empty();
}

// Log the first changed byte offsets, including missing or unexpected bytes.
inline bool write_mpdu_diff(std::ostream& out, std::span<const uint8_t> expected,
                            std::span<const uint8_t> actual) {
    const size_t size = std::max(expected.size(), actual.size());
    constexpr size_t limit = 8;
    size_t differences = 0;
    std::ostringstream detail;
    const auto write_byte = [&](std::span<const uint8_t> bytes, size_t offset) {
        if (offset < bytes.size())
            detail << "0x" << std::hex << std::setfill('0') << std::setw(2)
                   << unsigned(bytes[offset]) << std::dec;
        else
            detail << "<missing>";
    };
    for (size_t i = 0; i < size; ++i) {
        if (i < expected.size() && i < actual.size() && expected[i] == actual[i]) continue;
        if (++differences > limit) continue;
        detail << " [" << i << " expected=";
        write_byte(expected, i);
        detail << " actual=";
        write_byte(actual, i);
        detail << ']';
    }
    if (differences == 0) {
        out << "EXACT MATCH";
        return true;
    }
    out << differences << " mismatching byte(s), expected length=" << expected.size()
        << " actual length=" << actual.size() << detail.str();
    if (differences > limit) out << " (" << differences - limit << " more)";
    return false;
}

} // namespace rtw89
