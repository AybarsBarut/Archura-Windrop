// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "rtw89_regs.h"
#include "rtw89_stage.h"
#include "rtw89_txrx.h"

#include <vector>

namespace rtw89 {

using MacAddress = std::array<uint8_t, 6>;
inline constexpr MacAddress kAwdlBssid{0x00, 0x25, 0x00, 0xff, 0x94, 0x73};

struct WifiAddresses {
    MacAddress receiver;
    MacAddress source;
    MacAddress destination;
    std::optional<MacAddress> bssid;
};

std::optional<WifiAddresses> wifi_addresses(std::span<const uint8_t> frame);

struct VhtRxCapabilities {
    // VHT MCS map: two bits per receive spatial stream. Values 0, 1, and 2
    // advertise MCS 0-7, 0-8, and 0-9 respectively; 3 means unavailable.
    uint16_t rx_mcs_map = 0xffff;
    // RTL8922AE has two receive chains; this is the contiguous supported prefix
    // of the peer map, capped to those two local streams.
    uint8_t rx_spatial_streams = 0;
};

std::optional<VhtRxCapabilities> awdl_vht_rx_capabilities(std::span<const uint8_t> frame);

struct HtRxCapabilities {
    // The first byte of the HT MCS set. Bits 6 and 7 are MCS 6 and 7.
    uint8_t rx_mcs = 0;
    uint8_t ampdu_density = 0;

    bool supports_mcs6_7() const { return (rx_mcs & 0xc0u) == 0xc0u; }
};

std::optional<HtRxCapabilities> awdl_ht_rx_capabilities(std::span<const uint8_t> frame);

enum class WifiFrameType : uint8_t { Management, Control, Data, Extension };

struct MonitorFrame {
    uint16_t frame_control = 0;
    WifiFrameType type = WifiFrameType::Management;
    std::optional<MacAddress> bssid;
    std::optional<MacAddress> receiver;
    std::optional<MacAddress> source;
    std::optional<MacAddress> destination;
    std::optional<std::string> ssid;
    std::optional<int> rssi_dbm;
    uint16_t length = 0;
    uint16_t rate = 0;
    uint8_t channel = 0;
    bool addr1_match = false;
};

struct MonitorStats {
    uint64_t wifi = 0;
    uint64_t management = 0;
    uint64_t control = 0;
    uint64_t data = 0;
    uint64_t ppdu = 0;
    uint64_t c2h = 0;
    uint64_t bad_fcs = 0;
    uint64_t malformed = 0;
    uint16_t rxq_host = 0;
    uint16_t rxq_hardware = 0;
    uint16_t rxq_expected_tag = 0;
    std::optional<uint16_t> rxq_waiting_tag;
};

using FrameHandler = std::function<void(const MonitorFrame&)>;

struct RxBdCursor {
    uint16_t next = 0;
    uint16_t tag = 1;

    bool matches(uint32_t bd_info) const {
        return ((bd_info & rtw89_regs::RTW89_PCI_RXBD_TAG) >> 16) == tag;
    }

    // In the RTL8922AE ring, the host index names the last buffer returned.
    uint16_t advance(uint16_t ring_size) {
        const auto returned = next;
        next = static_cast<uint16_t>((next + 1) % ring_size);
        tag = static_cast<uint16_t>((tag % 0x1fffu) + 1);
        return returned;
    }
};

class RxQueueAssembler {
public:
    enum class Status { Incomplete, Complete, Malformed };
    struct Result {
        Status status;
        std::span<const uint8_t> payload{};
    };

    // A complete payload stays valid until this assembler receives another buffer.
    Result push(std::span<const uint8_t> buffer, uint32_t bd_info);
    const RxDescInfo& descriptor() const { return packet_; }

private:
    bool continuation_ = false;
    bool discard_ = false;
    RxDescInfo packet_{};
    std::vector<uint8_t> segments_;
};

std::optional<MonitorFrame> decode_wifi(std::span<const uint8_t> payload,
                                        const RxDescInfo& descriptor, const Channel& channel,
                                        bool has_fcs = false);
std::optional<std::span<const uint8_t>> rpq_report_payload(std::span<const uint8_t> buffer,
                                                           uint32_t bd_info);
std::string format_mac_address(const MacAddress& address);
std::string format_rx_rate(uint16_t rate);

} // namespace rtw89
