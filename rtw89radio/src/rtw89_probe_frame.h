// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "rtw89_rx.h"

#include <array>
#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <string_view>
#include <vector>

namespace rtw89 {

inline constexpr std::size_t kMaxProbePadLen = 1500;

// Build a directed IEEE 802.11 Probe Request MPDU.  The caller supplies the
// AP address for both DA and BSSID; an empty SSID produces a wildcard SSID IE.
inline std::vector<uint8_t> build_probe_request(const MacAddress& bssid,
                                                const MacAddress& source,
                                                std::string_view ssid,
                                                Band band,
                                                uint16_t sequence,
                                                std::size_t pad_len = 0) {
  if (ssid.size() > 32 || pad_len > kMaxProbePadLen) return {};

  // 24-byte management header, followed by SSID and supported-rate IEs.
  constexpr std::array<uint8_t, 8> kOfdmRates{
      0x0c, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6c};
  constexpr std::array<uint8_t, 8> kGhz2Rates{
      0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24};
  constexpr std::array<uint8_t, 4> kGhz2ExtendedRates{0x30, 0x48, 0x60, 0x6c};
  const bool is_2ghz = band == Band::Ghz2;
  const auto& rates = is_2ghz ? kGhz2Rates : kOfdmRates;

  std::vector<uint8_t> frame;
  frame.reserve(24 + 2 + ssid.size() + 2 + rates.size() +
                (is_2ghz ? 2 + kGhz2ExtendedRates.size() : 0));
  frame.insert(frame.end(), {0x40, 0x00, 0x00, 0x00}); // Probe Request, duration 0.
  frame.insert(frame.end(), bssid.begin(), bssid.end());
  frame.insert(frame.end(), source.begin(), source.end());
  frame.insert(frame.end(), bssid.begin(), bssid.end());
  const auto seq_control = static_cast<uint16_t>((sequence & 0x0fffu) << 4);
  frame.push_back(static_cast<uint8_t>(seq_control));
  frame.push_back(static_cast<uint8_t>(seq_control >> 8));

  frame.push_back(0); // SSID element.
  frame.push_back(static_cast<uint8_t>(ssid.size()));
  frame.insert(frame.end(), ssid.begin(), ssid.end());
  frame.push_back(1); // Supported Rates element.
  frame.push_back(static_cast<uint8_t>(rates.size()));
  frame.insert(frame.end(), rates.begin(), rates.end());
  if (is_2ghz) {
    frame.push_back(50); // Extended Supported Rates element.
    frame.push_back(static_cast<uint8_t>(kGhz2ExtendedRates.size()));
    frame.insert(frame.end(), kGhz2ExtendedRates.begin(), kGhz2ExtendedRates.end());
  }

  if (pad_len <= frame.size()) return frame;
  constexpr std::size_t max_ie_total = 257;
  constexpr std::size_t ie_overhead = 5;
  if (pad_len - frame.size() < ie_overhead) return {};

  // Each vendor IE is at most 257 bytes including its two-byte header.  A
  // final remainder of 1..4 bytes cannot form a vendor IE, so take the needed
  // bytes from the preceding chunk to keep both chunks valid.
  frame.reserve(pad_len);
  std::size_t payload_offset = 0;
  while (frame.size() < pad_len) {
    const auto remaining = pad_len - frame.size();
    auto chunk = std::min(remaining, max_ie_total);
    if (remaining > chunk && remaining - chunk < ie_overhead)
      chunk = remaining - ie_overhead;
    const auto payload_size = chunk - ie_overhead;
    frame.push_back(0xdd); // Vendor Specific element.
    frame.push_back(static_cast<uint8_t>(chunk - 2));
    frame.insert(frame.end(), {0x00, 0x17, 0xf2});
    for (std::size_t i = 0; i < payload_size; ++i) {
      frame.push_back(static_cast<uint8_t>((payload_offset + i) & 0xff));
    }
    payload_offset += payload_size;
  }
  return frame;
}

// Build a directed To-DS QoS Null MPDU.  This is a 26-byte data frame with no
// payload: the AP is the receiver and BSSID, while source is the station
// address placed in A2.  Unlike a broadcast/null data frame, this frame asks
// the AP for an IEEE 802.11 ACK and is transmitted through ACH0 by the TX
// descriptor builder.
inline std::vector<uint8_t> build_qos_null(const MacAddress& bssid,
                                           const MacAddress& source,
                                           uint16_t sequence) {
  std::vector<uint8_t> frame(26);
  frame[0] = 0xc8; // QoS Null Data, To-DS.
  frame[1] = 0x01;
  std::ranges::copy(bssid, frame.begin() + 4);   // A1: receiver.
  std::ranges::copy(source, frame.begin() + 10); // A2: transmitter.
  std::ranges::copy(bssid, frame.begin() + 16);  // A3: destination (the AP).
  const auto seq_control = static_cast<uint16_t>((sequence & 0x0fffu) << 4);
  frame[22] = static_cast<uint8_t>(seq_control);
  frame[23] = static_cast<uint8_t>(seq_control >> 8);
  // frame[24:26] is QoS Control: TID 0, normal ACK policy.
  return frame;
}

} // namespace rtw89
