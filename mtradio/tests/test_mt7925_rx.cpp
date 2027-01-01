// SPDX-License-Identifier: GPL-2.0-only
#include "mt7902.h"

#include <array>
#include <cassert>
#include <cstdio>
#include <utility>

namespace {
using Write = std::pair<uint32_t, uint32_t>;
std::vector<Write> writes;

constexpr uint32_t rx_cidx(unsigned ring) { return mt::kRxRingBase + ring * mt::kRingRegStride + 8; }
constexpr uint32_t tx_cidx(unsigned ring) { return mt::kTxRingBase + ring * mt::kRingRegStride + 8; }
}

// Link an in-memory register proxy so the real RX and MCU paths can run offline.
RegProxy::~RegProxy() = default;
bool RegProxy::open(std::string &, uint16_t, uint16_t, const std::string &) { return false; }
uint32_t RegProxy::read32(uint32_t) { return ~0u; }
bool RegProxy::write32(uint32_t reg, uint32_t value) { writes.emplace_back(reg, value); return true; }
bool RegProxy::write8(uint32_t, uint8_t) { return true; }
void RegProxy::set_bits(uint32_t, uint32_t) {}
void RegProxy::clear_bits(uint32_t, uint32_t) {}
bool RegProxy::batch(std::vector<RegOp> &) { return false; }
bool RegProxy::set_close_ops(const std::vector<RegOp> &) { return false; }

struct Mt7925RxTest {
  struct Rx {
    std::array<mt::Desc, 4> desc{};
    std::array<std::array<uint8_t, 8>, 4> data{};

    Rx(Mt7902::RxRing &ring, unsigned hw) {
      ring.hw = hw;
      ring.n = static_cast<unsigned>(desc.size());
      ring.buf_len = static_cast<uint32_t>(data[0].size());
      ring.desc = {reinterpret_cast<uint8_t *>(desc.data()), 0, sizeof(desc)};
      for (auto &buffer : data) ring.bufs.push_back({buffer.data(), 0, buffer.size()});
    }

    void write(unsigned idx, uint8_t payload, bool last = true, uint32_t flags = 0,
               uint32_t buf1 = 0, uint32_t info = 0) {
      data[idx][0] = payload;
      desc[idx].ctrl = mt::kDescDmaDone | (1u << mt::kDescSdLen0Shift) |
                       (last ? mt::kDescLastSec0 : 0) | flags;
      desc[idx].buf1 = buf1;
      desc[idx].info = info;
    }
  };

  static void drop_flags() {
    Mt7902 card(true);
    auto &ring = card._rx_data;
    Rx rx(ring, mt::kRxRingData);
    std::vector<uint8_t> frame;
    rx.write(0, 1, true, mt::bit(12)); // Legacy TO_HOST_A.
    rx.write(1, 2, true, mt::bit(14)); // Legacy DROP.
    rx.write(2, 3, true, mt::bit(7), 1u << 12); // Versioned repeat.
    rx.write(3, 4, true, mt::bit(7), 2u << 12, mt::bit(9)); // Old packet with fragment.
    assert(card.rx_take(ring, frame) && (frame == std::vector<uint8_t>{4}) && ring.tail == 0);
    for (const auto &desc : rx.desc) {
      assert(desc.ctrl == (ring.buf_len << mt::kDescSdLen0Shift) && !desc.buf1 && !desc.info);
    }

    rx.write(0, 5, true, mt::bit(7), 2u << 12); // Old packet without fragment.
    rx.write(1, 6, true, mt::bit(7) | mt::bit(13)); // PN check failed.
    rx.write(2, 7);
    assert(card.rx_take(ring, frame) && (frame == std::vector<uint8_t>{7}) && ring.tail == 3);

    Mt7902 legacy;
    Rx old_rx(legacy._rx_data, mt::kRxRingData);
    old_rx.write(0, 8, true, mt::bit(14));
    assert(legacy.rx_take(legacy._rx_data, frame) && (frame == std::vector<uint8_t>{8}));
  }

  static void segmented_and_drop_only() {
    Mt7902 card(true);
    auto &ring = card._rx_data;
    Rx data(ring, mt::kRxRingData);
    Rx event(card._rx_mcu, mt::kRxRingMcu);
    std::vector<uint8_t> frame;
    data.write(0, 1, false);
    assert(!card.rx_take(ring, frame, true) && frame.empty() && ring.tail == 1);
    data.write(1, 2);
    assert(card.rx_take(ring, frame, true) && (frame == std::vector<uint8_t>{1, 2}));

    data.write(2, 3, false);
    writes.clear();
    assert(card.poll() == 0);
    assert((writes == std::vector<Write>{{rx_cidx(mt::kRxRingData), 2}}));
    data.write(3, 4, true, mt::bit(14)); // Invalidates the earlier segment.
    event.write(0, 5, true, mt::bit(12));
    writes.clear();
    assert(card.poll() == 0);
    assert((writes == std::vector<Write>{{rx_cidx(mt::kRxRingData), 3}, {rx_cidx(mt::kRxRingMcu), 0}}));
    assert(ring.partial.empty() && !ring.discard_partial && !ring.refill_pending);
    data.write(0, 6);
    assert(card.rx_take(ring, frame) && (frame == std::vector<uint8_t>{6}));
    data.write(1, 7);
    data.desc[1].ctrl = mt::kDescDmaDone | mt::kDescLastSec0 | (9u << mt::kDescSdLen0Shift);
    data.write(2, 8);
    assert(card.rx_take(ring, frame) && (frame == std::vector<uint8_t>{8}));
  }

  static void flush_before_mcu_wait() {
    Mt7902 card(true);
    Rx data(card._rx_data, mt::kRxRingData);
    Rx event(card._rx_mcu, mt::kRxRingMcu);
    card._rx_mcu.tail = 3;
    data.write(0, 1);
    event.write(3, 2);
    std::vector<uint8_t> frame;
    assert(card.rx_take(card._rx_data, frame, true));
    assert(card.rx_take(card._rx_mcu, frame, true));

    auto &tx = card._tx_mcu;
    std::array<mt::Desc, 4> desc{};
    std::array<std::array<uint8_t, 512>, 2> bufs{};
    tx.hw = mt::kTxRingMcuWm;
    tx.n = static_cast<unsigned>(desc.size());
    tx.head = 3; // Consumer in the mock is ~0u % 4 == 3.
    tx.desc = {reinterpret_cast<uint8_t *>(desc.data()), 0, sizeof(desc)};
    for (auto &buffer : bufs) tx.bufs.push_back({buffer.data(), 0, buffer.size()});
    const auto cmd = Mt7902::uni_cmd(mt::kMcuUniStaRecUpdate);

    writes.clear();
    assert(card.mcu_send(cmd, nullptr, 0, false));
    assert((writes == std::vector<Write>{{tx_cidx(mt::kTxRingMcuWm), 0}}));
    tx.head = 3;
    writes.clear();
    assert(!card.mcu_send(cmd, nullptr, 0, true, nullptr, 0, false));
    assert((writes == std::vector<Write>{{rx_cidx(mt::kRxRingData), 0}, {rx_cidx(mt::kRxRingMcu), 3},
                                         {tx_cidx(mt::kTxRingMcuWm), 0}}));
    assert(!card._rx_data.refill_pending && !card._rx_mcu.refill_pending);
  }

  // MT7927 moves the rings (data 4, events 6) and adds data ring 7, which poll() must drain too.
  static void mt7927_rings() {
    Mt7902 card(false, true);
    assert(card.is_mt7925() && card.is_mt7927());
    Rx data(card._rx_data, mt::mt7927::kRxRingData);
    Rx event(card._rx_mcu, mt::mt7927::kRxRingMcu);
    Rx data2(card._rx_data2, mt::mt7927::kRxRingData2);
    data2.write(0, 1);
    writes.clear();
    assert(card.poll() == 1);
    assert((writes == std::vector<Write>{{rx_cidx(mt::mt7927::kRxRingData2), 0}}));
    assert(card._rx_data2.tail == 1 && !card._rx_data2.refill_pending);
  }
};

int main() {
  Mt7925RxTest::drop_flags();
  std::puts("PASS: MT7925 RX drop flags, descriptor rearm and unchanged MT7902 handling");
  Mt7925RxTest::segmented_and_drop_only();
  std::puts("PASS: partial frames stay private and drop-only polls return RX descriptors");
  Mt7925RxTest::flush_before_mcu_wait();
  std::puts("PASS: RX0/RX2 CIDX writes precede synchronous MCU submission");
  Mt7925RxTest::mt7927_rings();
  std::puts("PASS: MT7927 polls RX rings 4, 6 and 7");
}
