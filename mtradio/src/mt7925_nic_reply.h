// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "mt_regs.h"

#include <span>

namespace mt::mt7925 {

enum class NicReplyKind { unrelated, ack, data, malformed, rejected };
struct NicReply {
  NicReplyKind kind;
  size_t bytes = 0;
  uint32_t status = 0;
};

// mt7925_mcu_rxd has eight descriptor words. Its len starts at the len field
// itself and excludes DMA padding. mt7925_mcu_uni_event follows this header.
inline NicReply nic_capability_reply(std::span<const uint8_t> frame, uint8_t seq) {
  constexpr size_t length_at = offsetof(McuRxd, len) + kRxHeaderExtra;
  constexpr size_t event_at = offsetof(McuRxd, eid) + kRxHeaderExtra;
  constexpr size_t payload = sizeof(McuRxd) + kRxHeaderExtra;
  constexpr uint8_t result_event = 0x01, nic_capab_event = 0x43, unsolicited = 1u << 2;
  static_assert(length_at == 32 && event_at == 36 && payload == 44);

  if (frame.size() < event_at + 3 || (frame[3] >> 3) != kPktTypeRxEvent ||
      frame[event_at + 1] != seq || (frame[event_at + 2] & unsolicited))
    return {NicReplyKind::unrelated};
  const auto eid = frame[event_at];
  if (eid != nic_capab_event && eid != result_event) return {NicReplyKind::unrelated};

  const size_t bytes = length_at + frame[length_at] + (frame[length_at + 1] << 8);
  if (eid == result_event) {
    // A result for a different command can carry the same four-bit sequence.
    if (frame.size() <= payload || bytes <= payload || frame[payload] != kChipConfig)
      return {NicReplyKind::unrelated};
    if (bytes < payload + 8 || bytes > frame.size()) return {NicReplyKind::malformed};
    const uint32_t status = frame[payload + 4] | (uint32_t(frame[payload + 5]) << 8) |
                            (uint32_t(frame[payload + 6]) << 16) | (uint32_t(frame[payload + 7]) << 24);
    return {status ? NicReplyKind::rejected : NicReplyKind::ack, 0, status};
  }
  if (bytes < payload + 4 || bytes > frame.size()) return {NicReplyKind::malformed};
  return {NicReplyKind::data, bytes};
}

} // namespace mt::mt7925
