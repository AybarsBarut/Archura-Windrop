// SPDX-License-Identifier: GPL-2.0-only
/* Pure-C++ AWDL frame classifier, TX preparation, and radio_link.h wire framing.
 * Frame classification and TX rewrite logic adapted from qwz_awdl_cell.c
 * (WCN7850-macOS, commit 83c3ce86, Copyright (c) 2026 razvanccr, GPL-2.0-or-later). */
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string>
#include <vector>

#include "radio_link.h"

namespace qca {

inline constexpr std::array<uint8_t, 6> kAwdlBssid = {0x00, 0x25, 0x00, 0xFF, 0x94, 0x73};
inline constexpr size_t kAwdlMgmtMin = 24;
inline constexpr size_t kAwdlActionMin = 32;
inline constexpr size_t kAwdlDataMin = 26;
inline constexpr size_t kAwdlMaxFrame = 2400;
inline constexpr uint8_t kMontxFlagNoAck = 0x01;

enum class AwdlFrameKind : uint8_t {
  Other = 0,
  ActionAwdl = 1,
  DataAwdl = 2,
};

struct MontxHeader {
  uint8_t flags = 0;
  uint8_t rate = 0;
  uint16_t pad = 0;
};

/* Classify an 802.11 frame (no FCS) as non-AWDL, AWDL Action, or AWDL Data.
 * When `self_addr` is non-empty (6 bytes), Data frames addressed to A1 == self_addr
 * also match (matching qwz_awdl_cell_classify_to). */
AwdlFrameKind classify_awdl_frame(std::span<const uint8_t> frame,
                                  const std::array<uint8_t, 6> *self_addr = nullptr);

/* Rewrite an engine-provided 802.11 frame (no FCS) for transmission:
 * A2 = self_addr, A3 = kAwdlBssid, NO_ACK when A1 is multicast/broadcast.
 * Leaves AWDL timestamps (offsets 32..39) completely untouched. */
bool prepare_awdl_tx_frame(std::span<const uint8_t> engine_frame,
                           const std::array<uint8_t, 6> &self_addr,
                           std::vector<uint8_t> &out_frame, MontxHeader &hdr,
                           AwdlFrameKind &kind);

/* Minimal 12-byte radiotap header (flags + channel + rate) for radio_link.h RX/TX. */
struct RadiotapRxMeta {
  uint16_t freq_mhz = 5745;
  uint8_t rate_500kbps = 48; /* 24 Mbps */
  int8_t rssi_dbm = -50;
};

std::vector<uint8_t> build_radio_link_hello(uint8_t channel, uint8_t width_mhz);
std::vector<uint8_t> build_radio_link_rx(std::span<const uint8_t> dot11_no_fcs,
                                         const RadiotapRxMeta &meta);
bool parse_radio_link_message(std::span<const uint8_t> wire, radio_link_header &hdr,
                              std::span<const uint8_t> &payload);
bool strip_radiotap_header(std::span<const uint8_t> payload, std::span<const uint8_t> &dot11);

/* Compact 1-line diagnostic summary of an 802.11 Data frame (LLC/AWDL/IPv6/UDP/TCP/mDNS). */
std::string describe_awdl_data_frame(std::span<const uint8_t> dot11_no_fcs);

} // namespace qca
