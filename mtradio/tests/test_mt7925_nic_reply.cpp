// SPDX-License-Identifier: GPL-2.0-only
#include "mt7925_nic_reply.h"

#include <array>
#include <cassert>

using mt::mt7925::nic_capability_reply;
using mt::mt7925::NicReplyKind;

int main() {
  constexpr uint8_t seq = 9;
  // A capability count and one MAC TLV in a 58-byte event, followed by DMA padding.
  std::array<uint8_t, 64> data{};
  data[3] = 7u << 3;
  data[32] = 26;
  data[36] = 0x43;
  data[37] = seq;
  data[44] = 1;
  data[48] = 7;
  data[50] = 10;
  data[52] = 2;
  auto reply = nic_capability_reply(data, seq);
  assert(reply.kind == NicReplyKind::data && reply.bytes == 58);

  auto ack = data;
  ack[36] = 1;
  ack[32] = 20;
  ack[44] = 0x0e;
  ack[48] = ack[50] = 0;
  assert(nic_capability_reply(ack, seq).kind == NicReplyKind::ack);
  ack[48] = 4;
  ack[51] = 0x80;
  reply = nic_capability_reply(ack, seq);
  assert(reply.kind == NicReplyKind::rejected && reply.status == 0x80000004);
  ack[44] = 0x0f;
  assert(nic_capability_reply(ack, seq).kind == NicReplyKind::unrelated);
  ack[44] = 0x0e;
  ack[32] = 16; // DMA padding cannot supply the missing command result.
  assert(nic_capability_reply(ack, seq).kind == NicReplyKind::malformed);

  auto other = data;
  other[36] = 0x42;
  assert(nic_capability_reply(other, seq).kind == NicReplyKind::unrelated);
  assert(nic_capability_reply(data, seq + 1).kind == NicReplyKind::unrelated);
  other = data;
  other[38] = 4;
  assert(nic_capability_reply(other, seq).kind == NicReplyKind::unrelated);
  other[38] = 0;
  other[3] = mt::kPktTypeTxrxNotify << 3;
  assert(nic_capability_reply(other, seq).kind == NicReplyKind::unrelated);
  assert(nic_capability_reply(std::span(other).first(8), seq).kind == NicReplyKind::unrelated);

  assert(nic_capability_reply({}, seq).kind == NicReplyKind::unrelated);
  assert(nic_capability_reply(std::span(data).first(37), seq).kind == NicReplyKind::unrelated);
  for (size_t size = 39; size < 58; ++size)
    assert(nic_capability_reply(std::span(data).first(size), seq).kind == NicReplyKind::malformed);
  data[32] = 12; // Header only, no capability count.
  assert(nic_capability_reply(data, seq).kind == NicReplyKind::malformed);
}
