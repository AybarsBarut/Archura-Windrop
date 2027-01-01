// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "radio_link.h"
#include "rtw89_txrx.h"

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <span>
#include <vector>

namespace rtw89::radiotap {

#pragma pack(push, 1)
struct MinimalRadiotap {
    uint8_t version;
    uint8_t pad;
    uint16_t length;
    uint32_t present; /* bit 3 = Channel, bit 5 = Antenna signal (dBm) */
    uint16_t freq_mhz;
    uint16_t flags;
    int8_t dbm;
    uint8_t pad2;
};
#pragma pack(pop)
static_assert(sizeof(MinimalRadiotap) == 14);
constexpr size_t kAwdldMaxFrame = 12800; // RADIO_CLIENT_MAX_FRAME in winawdl.

struct TxParams {
    uint16_t hw_rate = HwRateV1::Ofdm6;
    uint8_t bw = 0; /* 0=20, 1=40, 2=80 MHz */
    uint8_t gi_ltf = 0; /* BE_TXD_BODY7_GI_LTF: 0=long GI, 1=short GI */
    bool no_ack = false;
    uint8_t sideband_width = 0; /* 0=unspecified, 1=40, 2=80 MHz */
    uint8_t sideband_index = 0;

    bool matches_primary(uint8_t channel_bw, uint8_t primary_subband) const {
        if (bw > channel_bw) return false;
        if (!sideband_width) return true;
        return sideband_width == channel_bw && (primary_subband >> bw) == sideband_index;
    }
};

inline uint16_t channel_to_mhz(uint8_t ch) {
    if (ch >= 1 && ch <= 13) return static_cast<uint16_t>(2407 + ch * 5);
    if (ch == 14) return 2484;
    return static_cast<uint16_t>(5000 + ch * 5);
}

inline uint16_t legacy_mbps_to_hw_rate(unsigned mbps_x2) {
    switch (mbps_x2) {
    case 2: return HwRateV1::Cck1;
    case 4: return HwRateV1::Cck2;
    case 11: return HwRateV1::Cck5_5;
    case 22: return HwRateV1::Cck11;
    case 12: return HwRateV1::Ofdm6;
    case 18: return HwRateV1::Ofdm9;
    case 24: return HwRateV1::Ofdm12;
    case 36: return HwRateV1::Ofdm18;
    case 48: return HwRateV1::Ofdm24;
    case 72: return HwRateV1::Ofdm36;
    case 96: return HwRateV1::Ofdm48;
    case 108: return HwRateV1::Ofdm54;
    default: return HwRateV1::Ofdm24;
    }
}

/* Strip 4-byte trailing FCS when B_BE_APPEND_FCS is set. */
inline std::span<const uint8_t> strip_fcs(std::span<const uint8_t> frame, bool append_fcs) {
    if (!append_fcs) return frame;
    return frame.size() >= 4 ? frame.first(frame.size() - 4) : std::span<const uint8_t>{};
}

inline void append_rx_wire(std::span<const uint8_t> frame, int8_t dbm, uint8_t channel,
                           std::vector<uint8_t>& batch) {
    // Owl synchronizes against its host clock. The BE RX descriptor's
    // free-running counter is not a radiotap TSFT, and the MPDU is FCS-free.
    if (frame.size() > kAwdldMaxFrame - sizeof(MinimalRadiotap)) return;
    MinimalRadiotap rt{};
    rt.version = 0;
    rt.length = sizeof(rt);
    rt.present = (1u << 3) | (1u << 5);
    rt.freq_mhz = channel_to_mhz(channel);
    rt.flags = (channel <= 14) ? 0x0080u : 0x0100u; // Band, independent of RX rate.
    rt.dbm = dbm;

    const radio_link_header hdr{static_cast<uint16_t>(RADIO_LINK_RX), 0,
                                static_cast<uint32_t>(sizeof(rt) + frame.size())};
    const size_t old_sz = batch.size();
    batch.resize(old_sz + sizeof(hdr) + sizeof(rt) + frame.size());
    uint8_t* dst = batch.data() + old_sz;
    std::memcpy(dst, &hdr, sizeof(hdr));
    std::memcpy(dst + sizeof(hdr), &rt, sizeof(rt));
    std::memcpy(dst + sizeof(hdr) + sizeof(rt), frame.data(), frame.size());
}

inline bool parse_tx_radiotap(std::span<const uint8_t> packet, std::span<const uint8_t>& frame,
                              TxParams& params) {
    if (packet.size() < 8 || packet[0] != 0) return false;
    const uint16_t rt_len = static_cast<uint16_t>(packet[2] | (packet[3] << 8));
    if (rt_len < 8 || rt_len >= packet.size()) return false;
    frame = packet.subspan(rt_len);
    if (frame.size() < 16) return false;

    const bool is_data = (frame[0] & 0x0cu) == 0x08u;
    const bool is_bmc = (frame[4] & 1u) != 0;
    params = TxParams{};
    params.hw_rate = (is_data && !is_bmc) ? HwRateV1::Ofdm24 : HwRateV1::Ofdm6;
    params.no_ack = is_bmc;

    const auto le32 = [&](size_t off) -> uint32_t {
        return static_cast<uint32_t>(packet[off]) |
               (static_cast<uint32_t>(packet[off + 1]) << 8) |
               (static_cast<uint32_t>(packet[off + 2]) << 16) |
               (static_cast<uint32_t>(packet[off + 3]) << 24);
    };
    const uint32_t present0 = le32(4);
    size_t pos = 8;
    uint32_t cur = present0;
    while (cur & (1u << 31)) {
        if (pos + 4 > rt_len) return false;
        cur = le32(pos);
        pos += 4;
    }

    struct RtField { uint8_t align, size; };
    static constexpr std::array<RtField, 22> fields{{
        {8, 8}, {1, 1}, {1, 1}, {2, 4}, {2, 2}, {1, 1}, {1, 1}, {2, 2},
        {2, 2}, {2, 2}, {1, 1}, {1, 1}, {1, 1}, {1, 1}, {2, 2}, {2, 2},
        {1, 1}, {1, 1}, {4, 8}, {1, 3}, {4, 8}, {2, 12},
    }};
    for (size_t bit = 0; bit < fields.size(); ++bit) {
        if (!(present0 & (1u << bit))) continue;
        const size_t align = fields[bit].align;
        const size_t size = fields[bit].size;
        pos = (pos + align - 1) & ~(align - 1);
        if (pos + size > rt_len) return false;
        if (bit == 1 && (packet[pos] & 0x50u)) {
            // RADIO_LINK_TX carries an MPDU without an FCS.
            return false;
        } else if (bit == 2 && packet[pos] > 0) {
            params.hw_rate = legacy_mbps_to_hw_rate(packet[pos]);
        } else if (bit == 15) {
            const uint16_t tx_flags = static_cast<uint16_t>(packet[pos] | (packet[pos + 1] << 8));
            if (tx_flags & 0x0008u) params.no_ack = true;
        } else if (bit == 19) {
            const uint8_t known = packet[pos];
            const uint8_t mcs_flags = packet[pos + 1];
            const uint8_t mcs = packet[pos + 2];
            if (known & 0x02u) {
                if (mcs > 15) return false; // RTL8922AE uses at most two streams.
                params.hw_rate = static_cast<uint16_t>(HwRateV1::HtMcs0 + mcs);
                if (known & 0x01u) {
                    const uint8_t mcs_bw = mcs_flags & 0x03u;
                    params.bw = mcs_bw == 1 ? 1 : 0;
                    if (mcs_bw >= 2) {
                        params.sideband_width = 1;
                        params.sideband_index = static_cast<uint8_t>(mcs_bw - 2);
                    }
                }
                if (known & 0x04u)
                    params.gi_ltf = (mcs_flags & 0x04u) != 0 ? 1 : 0;
            }
        } else if (bit == 21) {
            const uint16_t known = static_cast<uint16_t>(packet[pos] | (packet[pos + 1] << 8));
            const uint8_t vht_flags = packet[pos + 2];
            const uint8_t vht_bw = packet[pos + 3];
            const uint8_t mcs_nss = packet[pos + 4];
            const uint8_t mcs = static_cast<uint8_t>((mcs_nss >> 4) & 0x0fu);
            const uint8_t nss = static_cast<uint8_t>(mcs_nss & 0x0fu);
            if (nss < 1 || nss > 2 || mcs > 9) return false;
            params.hw_rate = static_cast<uint16_t>(HwRateV1::VhtNss1Mcs0 + ((nss - 1) << 5) + mcs);
            params.bw = 0;
            params.sideband_width = params.sideband_index = 0;
            params.gi_ltf = 0;
            if (known & 0x0004u)
                params.gi_ltf = (vht_flags & 0x04u) != 0 ? 1 : 0;
            if (known & 0x0040u) {
                const auto code = vht_bw & 0x1fu;
                if (code > 10) return false; // Wider sidebands require 160 MHz.
                constexpr std::array<uint8_t, 11> widths{0, 1, 0, 0, 2, 1, 1, 0, 0, 0, 0};
                params.bw = widths[code];
                if (code == 2 || code == 3) {
                    params.sideband_width = 1;
                    params.sideband_index = static_cast<uint8_t>(code - 2);
                } else if (code >= 5) {
                    params.sideband_width = 2;
                    params.sideband_index = static_cast<uint8_t>(code - (code < 7 ? 5 : 7));
                }
            }
        }
        pos += size;
    }
    return true;
}

} // namespace rtw89::radiotap
