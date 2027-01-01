// SPDX-License-Identifier: GPL-2.0-only
/* Offline unit tests for qcaradio (Qualcomm WCN7850 user-mode radio prototype).
 * Zero hardware access, zero admin privilege required. */
#include "qca_aligned_dma.h"
#include "qca_awdl.h"
#include "qca_board.h"
#include "qca_bringup.h"
#include "qca_bus.h"
#include "qca_mem_plan.h"
#include "qca_mon.h"
#include "qca_dptx.h"
#include "qca_station.h"
#include "qca_serve.h"
#include "qca_regs.h"
#include "proxy.h"
#include "wifi_sta.h"

extern "C" {
#include "bhie.h"
#include "boot_protocol.h"
#include "ce_m3a.h"
#include "htt_m4a.h"
#include "mhi_host.h"
#include "qrtr_m1.h"
#include "wcn.h"
#include "wlfw_m2.h"
}

#include <array>
#include <cassert>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <map>
#include <memory>
#include <vector>

namespace {

int g_passed = 0;

void pass(const char *name) {
  ++g_passed;
  std::printf("[PASS] %s\n", name);
}

/* Mock MMIO bus simulating WCN7850 BAR0 + windowed SoC registers. */
class MockQcaBus final : public qca::IQcaMmio {
public:
  uint32_t bar_len_val = qca::kMinBarBytes;
  uint64_t clock_ms = 0;
  bool close_ops_armed = false;
  std::map<uint32_t, uint32_t> regs;
  int writes = 0;
  uint32_t fail_next_writes = 0;

  MockQcaBus() {
    regs[qca::kMhiBhiOff] = 0x100u;
    regs[qca::kTcsrSocHwVersion] = 0x00020000u;
    regs[qca::kPcieParfLtssm] = 0x100u;
    regs[qca::kGccPcieHotRst] = 0x0u;
    regs[qca::kWlaonQfpromPwrCtrl] = qca::kQfpromPwrCtrlVdd4Blow;
    regs[qca::kWlaonWarmSwEntry] = 0xDEADBEEFu;
    regs[qca::kPcieSocGlobalReset] = 0x0u;
    regs[0x100u + qca::kBhiExecEnv] = 0x2u; /* starts in AMSS before reset */
  }

  uint32_t bar_len() const override { return bar_len_val; }

  bool read32(uint32_t soc_addr, uint32_t &out) override {
    uint32_t off = 0, win = 0;
    bool needs_win = false;
    if (!qca::translate_soc_addr(soc_addr, bar_len_val, off, needs_win, win)) return false;
    auto it = regs.find(soc_addr);
    out = (it != regs.end()) ? it->second : 0u;
    return true;
  }

  bool write32(uint32_t soc_addr, uint32_t value) override {
    if (fail_next_writes > 0u) {
      --fail_next_writes;
      return false;
    }
    uint32_t off = 0, win = 0;
    bool needs_win = false;
    if (!qca::translate_soc_addr(soc_addr, bar_len_val, off, needs_win, win)) return false;
    ++writes;
    regs[soc_addr] = value;
    /* Simulate SOC_GLOBAL_RESET + MHICTRL reset dropping chip back into PBL. */
    if (soc_addr == qca::kMhiCtrl && (value & qca::kMhiCtrlResetBit)) {
      regs[0x100u + qca::kBhiExecEnv] = 0u;
    }
    return true;
  }

  bool arm_close_ops() override {
    close_ops_armed = true;
    return true;
  }

  void sleep_ms(uint32_t ms) override { clock_ms += ms; }
  uint64_t now_ms() const override { return clock_ms; }
};

/* Fake allocator with a configurable max contiguous chunk size and address base. */
class FakeContigAlloc final : public qca::IContigAllocator {
public:
  size_t max_chunk = SIZE_MAX;
  uint64_t next_pa = 0x10000000ULL; /* 256 MiB */
  uint64_t limit_pa = 0;
  int release_calls = 0;
  std::vector<uint64_t> allocated;

  bool alloc(size_t bytes, size_t align, uint64_t &pa_out) override {
    if (bytes > max_chunk) return false;
    const uint64_t aligned = (next_pa + (align - 1u)) & ~(static_cast<uint64_t>(align) - 1u);
    if (limit_pa != 0 && aligned + bytes > limit_pa) return false;
    pa_out = aligned;
    next_pa = aligned + bytes;
    allocated.push_back(pa_out);
    return true;
  }

  void release_all() override {
    ++release_calls;
    allocated.clear();
  }
};

void test_window_translation_and_sw_reset() {
  uint32_t bar_off = 0, win = 0;
  bool needs_win = false;

  /* Direct BAR0 access below 0x80000. */
  assert(qca::translate_soc_addr(qca::kMhiStatus, qca::kMinBarBytes, bar_off, needs_win, win));
  assert(!needs_win && bar_off == qca::kMhiStatus && win == 0u);

  /* Windowed access for TCSR_SOC_HW_VERSION (0x01B00000). */
  assert(
      qca::translate_soc_addr(qca::kTcsrSocHwVersion, qca::kMinBarBytes, bar_off, needs_win, win));
  assert(needs_win);
  assert(win == (qca::kWindowEnableBit | ((qca::kTcsrSocHwVersion >> 19) & 0x3Fu)));
  assert(bar_off == (qca::kWindowStart + (qca::kTcsrSocHwVersion & 0x7FFFFu)));

  /* Unaligned and out-of-range rejected. */
  assert(!qca::translate_soc_addr(0x49u, qca::kMinBarBytes, bar_off, needs_win, win));
  assert(!qca::translate_soc_addr(qca::kMaxWindowedAddr + 4u, qca::kMinBarBytes, bar_off, needs_win,
                                  win));
  assert(!qca::translate_soc_addr(qca::kWindowStart, 0x40000u, bar_off, needs_win, win));

  MockQcaBus bus;
  const qca::SwResetReport rep = qca::sw_reset_power_on(bus);
  assert(rep.ok);
  assert(rep.ltssm == qca::kParfLtssmValue);
  assert((rep.hot_rst & qca::kGccPcieHotRstVal) != 0u);
  assert(rep.warm_sw_entry_before == 0xDEADBEEFu);
  assert(rep.warm_sw_entry_after == 0u);
  assert(rep.exec_env == 0u);
  assert((bus.regs[qca::kWlaonQfpromPwrCtrl] & qca::kQfpromPwrCtrlVdd4Blow) == 0u);
  assert(bus.regs[0x100u + qca::kBhiIntVec] == 0u);

  /* Short BAR rejected safely. */
  MockQcaBus tiny;
  tiny.bar_len_val = 0x2000u; /* 8 KiB (Intel CSR size) */
  assert(!qca::sw_reset_power_on(tiny).ok);
  pass("window translation and ath12k_pci_sw_reset sequence");
}

void test_wcn7850_pci_and_ce_layout() {
  uint8_t cfg[64] = {};
  /* Vendor 0x17CB, Device 0x1107, Rev 0x01, SubVendor 0x105B, SubDevice 0xE0F7 */
  cfg[0] = 0xCB;
  cfg[1] = 0x17;
  cfg[2] = 0x07;
  cfg[3] = 0x11;
  cfg[8] = 0x01;
  cfg[0x2C] = 0x5B;
  cfg[0x2D] = 0x10;
  cfg[0x2E] = 0xF7;
  cfg[0x2F] = 0xE0;

  WcnPciId id{};
  assert(WcnIdentifyPci({cfg, sizeof(cfg)}, &id) == WcnOk);
  assert(id.vendor == 0x17CB && id.device == 0x1107);
  assert(id.subvendor == 0x105B && id.subdevice == 0xE0F7);
  assert(id.pci_revision == 0x01);

  WcnCeLayout ce{};
  WcnCeMakeLayout(&ce);
  assert(ce.bytes > 0u);
  uint32_t offset = 0, selector = 0;
  assert(WcnCeMapRegister(ce.rings[0].base, qca::kMinBarBytes, &offset, &selector));
  assert(offset >= qca::kWindowStart && offset < qca::kMinBarBytes);
  assert((selector & qca::kWindowEnableBit) != 0u);

  uint8_t wlan_cfg[WlfwMaxBody] = {};
  const size_t wlan_cfg_len = WcnWlfwWlanBody(wlan_cfg, WlfwWlanCfg, &ce);
  assert(wlan_cfg_len > 0u && wlan_cfg_len <= sizeof(wlan_cfg));

  uint8_t mode_normal[64] = {};
  assert(WcnWlfwModeBody(mode_normal, WlfwModeNormal) > 0u);

  /* Check M4a HTT setup encoding produces expected byte lengths. */
  uint8_t htt_sring[WcnHttSringSetupBytes] = {};
  assert(WcnHttSringSetupBody(htt_sring, &WcnM4aRings[0], 0x20000000u, 0x20001000u, 0x20001004u) ==
         WcnHttSringSetupBytes);
  uint8_t htt_sel[WcnHttRxSelectionBytes] = {};
  assert(WcnHttRxSelectionBody(htt_sel, 0) == WcnHttRxSelectionBytes);
  pass("wcn7850_core PCI ID, CE layout, WLFW body, and HTT setup");
}

void test_mhi_host_and_qrtr() {
  alignas(4096) std::vector<uint8_t> arena(WCN_HOST_BYTES, 0);
  WcnMappedBuffer buf{};
  buf.cpu = arena.data();
  buf.capacity = arena.size();
  buf.device_address = 0x10000000ULL;

  WcnHost host{};
  assert(WcnHostInit(&host, buf, 1, 2) == WcnOk);
  assert(WcnHostPrime(&host) == WcnOk);
  assert((WcnChannelContext(&host) & 0xFu) == 0u);
  assert(WcnDmaRange32(WcnChannelContext(&host), WCN_HOST_ARENA_BYTES));

  uint64_t cmd = 0;
  assert(WcnIpcrStartCommand(&host, WcnIpcrTx, 0x10010000ULL, &cmd) == WcnOk);
  assert(WcnIpcrChannelState(&host, WcnIpcrTx) != 0u || cmd != 0u);

  uint8_t tre[WcnMhiTreBytes] = {};
  assert(WcnIpcrWriteTre(tre, 0x10020000ULL, 64u) == WcnOk);

  uint8_t hello[WcnM1FrameBytes] = {};
  assert(WcnEncodeHello(hello, WcnQwzWlanNode) > 0u);
  WcnQrtrPacket pkt{};
  assert(WcnDecodeQrtr(hello, WcnM1FrameBytes, &pkt) == 1);
  assert(pkt.type == WcnQrtrHello);
  pass("MHI host contexts, IPCR commands, and QRTR HELLO round-trip");
}

void test_wlfw_memory_plan_and_delayed_retry() {
  /* WCN7850 hw2.0 typical 7,012,352-byte type 1 request + small 64 KiB segment. */
  const WcnWlfwMemory big_req[] = {
      {7012352u, 1u, 0u},
      {65536u, 4u, 0u},
  };

  /* 1. Under qwz power-of-2 alignment (8 MiB align), allocation succeeds if unfragmented. */
  FakeContigAlloc ample;
  auto r_pow2 =
      qca::plan_wlfw_memory(big_req, ample, qca::AlignPolicy::AlignPow2, qca::kDma32Limit, true,
                            false);
  assert(r_pow2.status == qca::MemPlanStatus::Ready);
  assert((r_pow2.segments[0].address & ((8u << 20) - 1u)) == 0u);
  assert(r_pow2.total_allocated_bytes == 7012352u + 65536u);

  /* 1b. Board default policy: existing boards (E0F7105B, 80001EAC) keep Align64K;
   * new board E0E617AA uses AlignAuto (pow2 for >512 KiB, 64 KiB for <=512 KiB). */
  assert(qca::default_wlfw_align_for_board(0x105Bu, 0xE0F7u) == qca::AlignPolicy::Align64K);
  assert(qca::default_wlfw_align_for_board(0x1EACu, 0x8000u) == qca::AlignPolicy::Align64K);
  assert(qca::default_wlfw_align_for_board(0x17AAu, 0xE0E6u) == qca::AlignPolicy::AlignAuto);

  FakeContigAlloc ample_auto;
  ample_auto.next_pa = 0x10010000u; /* 64 KiB aligned, NOT 8 MiB aligned */
  auto r_auto_big =
      qca::plan_wlfw_memory(big_req, ample_auto, qca::AlignPolicy::AlignAuto, qca::kDma32Limit,
                            true, false);
  assert(r_auto_big.status == qca::MemPlanStatus::Ready);
  assert((r_auto_big.segments[0].address & ((8u << 20) - 1u)) == 0u);
  assert((r_auto_big.segments[1].address & 0xFFFFu) == 0u);

  /* 1c. Simulated allocator accepting <=64 KiB alignment and failing larger alignments:
   * existing boards (Align64K) succeed on first attempt, retry, and no-retry paths;
   * E0E617AA (AlignAuto) never relaxes >512 KiB alignment (DelayedRetry on first try
   * with retry enabled, Failed on retry or no-retry, Ready on <=512 KiB chunks). */
  struct AlignCapAlloc final : qca::IContigAllocator {
    uint64_t next_pa = 0x10010000u; /* 64 KiB aligned, NOT 8 MiB aligned */
    size_t max_align = 64u * 1024u;
    int release_calls = 0;
    bool alloc(size_t bytes, size_t align, uint64_t &pa_out) override {
      if (align > max_align) return false;
      const uint64_t aligned = (next_pa + align - 1u) & ~(static_cast<uint64_t>(align) - 1u);
      pa_out = aligned;
      next_pa = aligned + bytes;
      return true;
    }
    void release_all() override {
      ++release_calls;
      next_pa = 0x10010000u;
    }
  };
  const qca::AlignPolicy existing_pol = qca::default_wlfw_align_for_board(0x105Bu, 0xE0F7u);
  const qca::AlignPolicy e0e6_pol = qca::default_wlfw_align_for_board(0x17AAu, 0xE0E6u);
  for (bool allow_retry : {true, false}) {
    for (bool is_retry : {false, true}) {
      AlignCapAlloc cap_existing;
      const auto r_ex = qca::plan_wlfw_memory(big_req, cap_existing, existing_pol, qca::kDma32Limit,
                                              allow_retry, is_retry);
      assert(r_ex.status == qca::MemPlanStatus::Ready);
      assert(r_ex.segments[0].address == 0x10010000u);
      assert((r_ex.segments[1].address & 0xFFFFu) == 0u);

      AlignCapAlloc cap_e0e6;
      const auto r_new = qca::plan_wlfw_memory(big_req, cap_e0e6, e0e6_pol, qca::kDma32Limit,
                                               allow_retry, is_retry);
      if (allow_retry && !is_retry) {
        assert(r_new.status == qca::MemPlanStatus::DelayedRetry);
      } else {
        assert(r_new.status == qca::MemPlanStatus::Failed);
      }
      assert(cap_e0e6.release_calls == 1);
    }
  }
  {
    /* E0E617AA succeeds on the <=512 KiB delayed-retry chunks under 64 KiB-only allocator. */
    std::vector<WcnWlfwMemory> chunks(14u, {524288u, 1u, 0u});
    AlignCapAlloc cap_chunks;
    const auto r_ok =
        qca::plan_wlfw_memory(chunks, cap_chunks, e0e6_pol, qca::kDma32Limit, true, true);
    assert(r_ok.status == qca::MemPlanStatus::Ready && r_ok.segments.size() == 14u);
  }

  /* 2. Fragmented host under AlignAuto: max contiguous run is 512 KiB -> DelayedRetry. */
  FakeContigAlloc frag;
  frag.max_chunk = qca::kDelayedMemChunkLimit;
  auto r_delay =
      qca::plan_wlfw_memory(big_req, frag, qca::AlignPolicy::AlignAuto, qca::kDma32Limit, true,
                            false);
  assert(r_delay.status == qca::MemPlanStatus::DelayedRetry);
  assert(frag.release_calls == 1);
  std::vector<uint8_t> body(WlfwMaxBody, 0);
  const size_t empty_len = qca::encode_wlfw_respond_body(r_delay, body.data(), body.size());
  assert(empty_len == 4u && body[0] == 0x01u && body[1] == 0x01u && body[2] == 0x00u &&
         body[3] == 0x00u); /* valid empty 0x36 TLV */

  /* 3. Firmware re-requests in 512 KiB chunks -> succeeds with 64 KiB alignment. */
  std::vector<WcnWlfwMemory> small_reqs;
  for (int i = 0; i < 14; ++i) small_reqs.push_back({524288u, 1u, 0u});
  auto r_retry = qca::plan_wlfw_memory(small_reqs, frag, qca::AlignPolicy::Align64K,
                                       qca::kDma32Limit, true, true);
  assert(r_retry.status == qca::MemPlanStatus::Ready);
  assert(r_retry.segments.size() == 14u);
  for (const auto &s : r_retry.segments) {
    assert((s.address & 0xFFFFu) == 0u);
    assert(s.address + s.size <= qca::kDma32Limit);
  }
  const size_t ready_len = qca::encode_wlfw_respond_body(r_retry, body.data(), body.size());
  assert(ready_len > empty_len);

  /* 4. Streaming 36-bit ceiling accepts addresses above 4 GiB, while 32-bit rejects. */
  FakeContigAlloc high;
  high.next_pa = (1ULL << 32) + 0x100000ULL;
  auto r_32 =
      qca::plan_wlfw_memory(small_reqs, high, qca::AlignPolicy::Align64K, qca::kDma32Limit, false,
                            true);
  assert(r_32.status == qca::MemPlanStatus::Failed);
  high.next_pa = (1ULL << 32) + 0x100000ULL;
  auto r_36 =
      qca::plan_wlfw_memory(small_reqs, high, qca::AlignPolicy::Align64K, qca::kDma36Limit, false,
                            true);
  assert(r_36.status == qca::MemPlanStatus::Ready);
  {
    FakeContigAlloc cal_alloc;
    const WcnWlfwMemory mixed[2] = {{512u * 1024u, 1u, 0}, {512u * 1024u, 4u, 0}};
    const auto r_skip =
        qca::plan_wlfw_memory(mixed, cal_alloc, qca::AlignPolicy::Align64K, qca::kDma32Limit,
                              true, true, true);
    assert(r_skip.status == qca::MemPlanStatus::Ready);
    assert(r_skip.segments.size() == 2u);
    assert(r_skip.segments[0].address != 0u && r_skip.segments[1].address == 0u);
    assert(r_skip.total_allocated_bytes == 512u * 1024u);
    assert(cal_alloc.allocated.size() == 1u);
  }
  pass("WLFW 0x35/0x36 memory planner (AlignPow2, Align64K, 512 KiB delayed retry, 32/36-bit, skip_caldb)");
}

void test_awdl_classifier_and_radio_link() {
  const std::array<uint8_t, 6> self = {0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
  const std::array<uint8_t, 6> peer = {0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF};

  /* Build a valid Apple AWDL Action frame (type 0, subtype 0xD0, cat 127, OUI 00:17:F2:08). */
  std::vector<uint8_t> action(44, 0);
  action[0] = 0xD0;
  /* A1 = multicast so TX prep should set NO_ACK. */
  action[4] = 0x33;
  action[5] = 0x33;
  action[24] = 127;
  action[25] = 0x00;
  action[26] = 0x17;
  action[27] = 0xF2;
  action[28] = 0x08;
  /* Unique timestamps at offsets 32..39 must survive TX prep verbatim. */
  for (size_t i = 32; i < 40; ++i) action[i] = static_cast<uint8_t>(0xA0 + (i - 32));

  assert(qca::classify_awdl_frame(action) == qca::AwdlFrameKind::ActionAwdl);

  std::vector<uint8_t> tx;
  qca::MontxHeader mh{};
  qca::AwdlFrameKind kind = qca::AwdlFrameKind::Other;
  assert(qca::prepare_awdl_tx_frame(action, self, tx, mh, kind));
  assert(kind == qca::AwdlFrameKind::ActionAwdl);
  assert(mh.flags == qca::kMontxFlagNoAck);
  assert(std::memcmp(tx.data() + 10, self.data(), 6) == 0);
  assert(std::memcmp(tx.data() + 16, qca::kAwdlBssid.data(), 6) == 0);
  for (size_t i = 32; i < 40; ++i) assert(tx[i] == action[i]);

  /* Non-AWDL action frame (different OUI type). */
  auto other_action = action;
  other_action[28] = 0x09;
  assert(qca::classify_awdl_frame(other_action) == qca::AwdlFrameKind::Other);

  /* Data frame addressed to self (A1 = self, A3 = peer). */
  std::vector<uint8_t> data(32, 0);
  data[0] = 0x88; /* QoS data */
  std::memcpy(data.data() + 4, self.data(), 6);
  std::memcpy(data.data() + 16, peer.data(), 6);
  assert(qca::classify_awdl_frame(data) == qca::AwdlFrameKind::Other);
  assert(qca::classify_awdl_frame(data, &self) == qca::AwdlFrameKind::DataAwdl);

  /* Truncated frame rejected. */
  assert(qca::classify_awdl_frame(std::span<const uint8_t>(action.data(), 10)) ==
         qca::AwdlFrameKind::Other);
  assert(!qca::prepare_awdl_tx_frame(std::span<const uint8_t>(data.data(), 24), self, tx, mh,
                                     kind));

  /* radio_link.h HELLO + RX round-trip. */
  const auto hello_wire = qca::build_radio_link_hello(149, 80);
  radio_link_header h{};
  std::span<const uint8_t> pl;
  assert(qca::parse_radio_link_message(hello_wire, h, pl));
  assert(h.type == RADIO_LINK_HELLO && pl.size() == sizeof(radio_link_hello));
  radio_link_hello hello{};
  std::memcpy(&hello, pl.data(), sizeof(hello));
  assert(hello.version == RADIO_LINK_VERSION && hello.channel == 149 && hello.width_mhz == 80);

  const auto rx_wire = qca::build_radio_link_rx(tx, {5745, 48, -42});
  assert(qca::parse_radio_link_message(rx_wire, h, pl));
  assert(h.type == RADIO_LINK_RX);
  std::span<const uint8_t> dot11;
  assert(qca::strip_radiotap_header(pl, dot11));
  assert(dot11.size() == tx.size());
  assert(std::memcmp(dot11.data(), tx.data(), tx.size()) == 0);

  /* Compact data-frame summary decodes AWDL/IPv6/UDP mDNS query names safely. */
  std::vector<uint8_t> mdns_f(24u + 8u + 8u + 40u + 8u + 12u + 21u + 4u, 0u);
  mdns_f[0] = 0x08u;
  mdns_f[4] = 0x33u; mdns_f[5] = 0x33u; mdns_f[15] = 0xFBu;
  std::memcpy(mdns_f.data() + 10u, self.data(), 6u);
  std::memcpy(mdns_f.data() + 16u, qca::kAwdlBssid.data(), 6u);
  const uint8_t awdl_llc[] = {0xAA, 0xAA, 0x03, 0x00, 0x17, 0xF2, 0x08, 0x00};
  std::memcpy(mdns_f.data() + 24u, awdl_llc, 8u);
  mdns_f[32u + 6u] = 0x86u; mdns_f[32u + 7u] = 0xDDu;
  mdns_f[40u + 6u] = 17u; /* UDP */
  mdns_f[40u + 24u] = 0xFFu; mdns_f[40u + 25u] = 0x02u; mdns_f[40u + 39u] = 0xFBu;
  mdns_f[80u + 0u] = 0x14u; mdns_f[80u + 1u] = 0xE9u; /* 5353 */
  mdns_f[80u + 2u] = 0x14u; mdns_f[80u + 3u] = 0xE9u;
  mdns_f[88u + 5u] = 1u; /* QDCOUNT = 1 */
  const uint8_t qname[] = "\x08_airdrop\x04_tcp\x05local";
  std::memcpy(mdns_f.data() + 100u, qname, sizeof(qname));
  const std::string desc = qca::describe_awdl_data_frame(mdns_f);
  assert(desc.find("et=0x86DD") != std::string::npos);
  assert(desc.find("_airdrop._tcp.local") != std::string::npos);
  pass("AWDL classifier, TX timestamp preservation, and radio_link v3 round-trip");
}

struct SimMappedHost final : public qca::IDmaHost {
  struct Entry {
    std::vector<uint8_t> storage;
    uint8_t *va = nullptr;
    uint64_t pa = 0;
    size_t len = 0;
  };
  std::vector<Entry> entries;
  uint64_t next_pa = 0x20000000ULL;

  bool alloc(size_t bytes, size_t align, uint64_t dma_limit, qca::DmaRegion &out) override {
    Entry e;
    e.storage.assign(bytes + align, 0);
    const uintptr_t raw = reinterpret_cast<uintptr_t>(e.storage.data());
    e.va = reinterpret_cast<uint8_t *>((raw + (align - 1u)) & ~(align - 1u));
    e.pa = (next_pa + (align - 1u)) & ~(static_cast<uint64_t>(align) - 1u);
    if (e.pa + bytes > dma_limit) return false;
    e.len = bytes;
    next_pa = e.pa + ((bytes + 4095u) & ~size_t{4095u});
    out = {e.va, e.pa, bytes};
    entries.push_back(std::move(e));
    return true;
  }

  void barrier() override {}

  uint8_t *map_pa(uint64_t pa, size_t len) {
    for (auto &e : entries) {
      if (pa >= e.pa && pa + len <= e.pa + e.len) return e.va + (pa - e.pa);
    }
    return nullptr;
  }
};

/* Faithful simulated WCN7850 device covering Checkpoints 1..9. */
class SimWcn7850 final : public qca::IQcaMmio {
public:
  SimMappedHost &dma;
  uint64_t clock_ms = 0;
  bool close_ops_armed = false;
  std::map<uint32_t, uint32_t> regs;
  uint32_t chdb_off = 0x400u;
  uint32_t erdb_off = 0x500u;
  uint32_t bhi_off = 0x100u;
  uint32_t bhie_off = 0x200u;
  uint64_t ccabap = 0, ecabap = 0, crcbap = 0;
  uint32_t ev_wp[2] = {};
  uint32_t tx_rp = 0, rx_rp = 0;
  uint64_t db_low[2048] = {};
  int mem_req_round = 0;
  bool saw_delayed_empty_0x36 = false;
  bool saw_36_shadows = false;
  bool ce_htc_ready_sent = false;
  uint8_t wmi_endpoint = 2u;
  uint32_t regdb_segs = 0, bdf_segs = 0;
  uint32_t ce_rx_wp = 0;
  uint32_t ce_tx_rp = 0;
  uint64_t ce_base[7] = {};
  uint64_t ce_wb[7] = {};
  uint32_t ce_n[7] = {16, 512, 512, 64, 64, 32, 2048};
  uint32_t ce_w[7] = {4, 2, 4, 2, 4, 4, 4};

  static void p16(uint8_t *p, uint16_t v) {
    p[0] = static_cast<uint8_t>(v & 0xFFu);
    p[1] = static_cast<uint8_t>(v >> 8);
  }
  static void p32(uint8_t *p, uint32_t v) {
    for (int i = 0; i < 4; ++i) p[i] = static_cast<uint8_t>(v >> (8 * i));
  }
  static void p64(uint8_t *p, uint64_t v) {
    p32(p, static_cast<uint32_t>(v));
    p32(p + 4, static_cast<uint32_t>(v >> 32));
  }
  static uint16_t g16(const uint8_t *p) {
    return static_cast<uint16_t>(p[0] | (uint16_t(p[1]) << 8));
  }
  static uint32_t g32(const uint8_t *p) {
    return uint32_t(p[0]) | (uint32_t(p[1]) << 8) | (uint32_t(p[2]) << 16) | (uint32_t(p[3]) << 24);
  }
  static uint64_t g64(const uint8_t *p) { return uint64_t(g32(p)) | (uint64_t(g32(p + 4)) << 32); }

  explicit SimWcn7850(SimMappedHost &d) : dma(d) {
    regs[qca::kMhiBhiOff] = bhi_off;
    regs[qca::kMhiBhieOff] = bhie_off;
    regs[qca::kMhiChDbOff] = chdb_off;
    regs[qca::kMhiErDbOff] = erdb_off;
    regs[qca::kTcsrSocHwVersion] = 0x00020100u;
    regs[bhi_off + qca::kBhiExecEnv] = 2u;
  }

  uint32_t bar_len() const override { return qca::kMinBarBytes; }
  bool arm_close_ops() override {
    close_ops_armed = true;
    return true;
  }
  void sleep_ms(uint32_t ms) override { clock_ms += ms; }
  uint64_t now_ms() const override { return clock_ms; }

  bool read32(uint32_t addr, uint32_t &out) override {
    out = regs.count(addr) ? regs[addr] : 0u;
    return true;
  }

  void push_event(unsigned ring, uint64_t ptr, uint32_t data, uint32_t ctrl) {
    uint8_t *ectx = dma.map_pa(ecabap + ring * 44u, 44u);
    assert(ectx != nullptr);
    const uint64_t rbase = g64(ectx + 12);
    const uint64_t rlen = g64(ectx + 20);
    const uint32_t slots = static_cast<uint32_t>(rlen / 16u);
    const uint32_t idx = ev_wp[ring] % slots;
    uint8_t *el = dma.map_pa(rbase + idx * 16u, 16u);
    assert(el != nullptr);
    p64(el, ptr);
    p32(el + 8, data);
    p32(el + 12, ctrl);
    ev_wp[ring] = (ev_wp[ring] + 1u) % slots;
    p64(ectx + 28, rbase + ev_wp[ring] * 16u); /* device RP */
  }

  void send_qrtr_pkt(const uint8_t *raw, size_t len) {
    uint8_t *rx_ctx = dma.map_pa(ccabap + WcnIpcrRx * 44u, 44u);
    assert(rx_ctx != nullptr);
    const uint64_t ring_pa = g64(rx_ctx + 12);
    const uint32_t slot = rx_rp % WcnIpcrSlots;
    uint8_t *tre = dma.map_pa(ring_pa + slot * 16u, 16u);
    assert(tre != nullptr);
    const uint64_t buf_pa = g64(tre);
    uint8_t *dst = dma.map_pa(buf_pa, len);
    assert(dst != nullptr);
    std::memcpy(dst, raw, len);
    rx_rp = (rx_rp + 1u) % WcnIpcrSlots;
    push_event(1, ring_pa + slot * 16u, (2u << 24) | static_cast<uint32_t>(len),
               (uint32_t(WcnIpcrRx) << 24) | (0x22u << 16));
  }

  bool write32(uint32_t addr, uint32_t val) override {
    regs[addr] = val;
    if (addr == qca::kMhiCtrl && (val & qca::kMhiCtrlResetBit)) {
      regs[bhi_off + qca::kBhiExecEnv] = 0u; /* PBL */
    }
    if (addr == bhi_off + qca::kBhiImgTxDb) {
      regs[bhi_off + qca::kBhiStatus] = 2u << 30; /* SUCCESS */
      regs[bhi_off + qca::kBhiExecEnv] = 1u;     /* SBL */
      regs[qca::kMhiStatus] = 1u;                /* READY */
    }
    if (addr == qca::kMhiCtrl && ((val >> 8) & 0xFFu) == 2u) {
      regs[qca::kMhiStatus] = (2u << 8) | 1u; /* M0 + READY */
    }
    if (addr == bhie_off + 0x3Cu) { /* BHIE_TXVECDB */
      regs[bhie_off + 0x44u] = (2u << 30) | (val & 0x3FFFFFFFu); /* SUCCESS + id */
      regs[bhi_off + qca::kBhiExecEnv] = 2u;                     /* AMSS */
    }
    if (addr == qca::kMhiCcabapLow) ccabap = (ccabap & ~0xFFFFFFFFULL) | val;
    if (addr == qca::kMhiCcabapHigh) ccabap = (ccabap & 0xFFFFFFFFULL) | (uint64_t(val) << 32);
    if (addr == qca::kMhiEcabapLow) ecabap = (ecabap & ~0xFFFFFFFFULL) | val;
    if (addr == qca::kMhiEcabapHigh) ecabap = (ecabap & 0xFFFFFFFFULL) | (uint64_t(val) << 32);
    if (addr == qca::kMhiCrcbapLow) crcbap = (crcbap & ~0xFFFFFFFFULL) | val;
    if (addr == qca::kMhiCrcbapHigh) crcbap = (crcbap & 0xFFFFFFFFULL) | (uint64_t(val) << 32);

    /* Capture CE ring bases & writeback addresses. */
    WcnCeLayout layout{};
    WcnCeMakeLayout(&layout);
    for (unsigned i = 0; i < WcnCeRingCount; ++i) {
      const auto &r = layout.rings[i];
      if (addr == r.base + 0x00u) ce_base[i] = (ce_base[i] & ~0xFFFFFFFFULL) | val;
      if (addr == r.base + 0x04u) ce_base[i] = (ce_base[i] & 0xFFFFFFFFULL) | (uint64_t(val & 0xFFu) << 32);
      if (addr == r.base + 0x14u || addr == r.base + 0x1Cu) ce_wb[i] = (ce_wb[i] & ~0xFFFFFFFFULL) | val;
      if (addr == r.base + 0x18u || addr == r.base + 0x20u) ce_wb[i] = (ce_wb[i] & 0xFFFFFFFFULL) | (uint64_t(val) << 32);
    }

    /* Handle command ring doorbell. */
    if (addr == qca::kMhiCrdbLow) {
      uint8_t *cmd_ctx = dma.map_pa(crcbap, 44u);
      const uint64_t rbase = g64(cmd_ctx + 12);
      const uint64_t wp = g64(cmd_ctx + 36);
      if (wp >= rbase + 16u) {
        const uint64_t cmd_pa = wp - 16u;
        push_event(0, cmd_pa, 1u << 24, 0x21u << 16);
      }
    }

    /* Handle IPCR TX doorbell (ch20). */
    if (addr == chdb_off + 8u * WcnIpcrTx) {
      uint8_t *tx_ctx = dma.map_pa(ccabap + WcnIpcrTx * 44u, 44u);
      const uint64_t rbase = g64(tx_ctx + 12);
      const uint32_t slot = tx_rp % WcnIpcrSlots;
      uint8_t *tre = dma.map_pa(rbase + slot * 16u, 16u);
      if (tre) {
        const uint64_t pay_pa = g64(tre);
        const uint32_t pay_len = g32(tre + 8);
        uint8_t *pkt = dma.map_pa(pay_pa, pay_len);
        if (pkt) on_host_qrtr(pkt, pay_len);
        tx_rp = (tx_rp + 1u) % WcnIpcrSlots;
      }
    }

    /* Handle CE shadow doorbells: index 30 triggers HTC READY; index 29 handles CONNECT_SERVICE. */
    if (addr == 0x8FCu + 4u * 30u && !ce_htc_ready_sent) {
      ce_htc_ready_sent = true;
      std::vector<uint8_t> htc(16, 0);
      p16(htc.data() + 0, 0u);  /* endpoint 0 */
      p16(htc.data() + 2, 8u);  /* payload len */
      p16(htc.data() + 8, 1u);  /* HTC_MSG_READY_ID */
      p16(htc.data() + 10, 4u); /* credits */
      p16(htc.data() + 12, 256u);
      htc[14] = 9u;
      push_ce1_rx(htc);
    }
    if (addr == 0x8FCu + 4u * 29u && ce_base[0] != 0) {
      const uint32_t slot = ce_tx_rp % ce_n[0];
      uint8_t *desc = dma.map_pa(ce_base[0] + slot * 16u, 16u);
      const uint64_t pay_pa = g32(desc);
      const uint32_t len = g16(desc + 6);
      uint8_t *pkt = dma.map_pa(pay_pa, len);
      if (pkt && len >= 16) {
        const uint16_t svc = g16(pkt + 10);
        std::vector<uint8_t> rsp(20, 0);
        p16(rsp.data() + 0, 0u);
        p16(rsp.data() + 2, 12u);
        p16(rsp.data() + 8, 3u); /* CONNECT_SERVICE_RESP */
        p16(rsp.data() + 10, svc);
        rsp[12] = 0u; /* status SUCCESS */
        rsp[13] = (svc == 0x300u) ? 1u : wmi_endpoint; /* assigned eid */
        p16(rsp.data() + 14, 1536u);
        push_ce1_rx(rsp);
      }
      ce_tx_rp = (ce_tx_rp + 1u) % ce_n[0];
      uint8_t *wb = dma.map_pa(ce_wb[0], 4u);
      if (wb) p32(wb, ce_tx_rp * ce_w[0]);
    }
    return true;
  }

  void push_ce1_rx(const std::vector<uint8_t> &frame) {
    const uint32_t slot = ce_rx_wp % ce_n[1];
    uint8_t *rx_desc = dma.map_pa(ce_base[1] + slot * 8u, 8u);
    uint8_t *st_desc = dma.map_pa(ce_base[2] + slot * 16u, 16u);
    uint8_t *wb = dma.map_pa(ce_wb[2], 4u);
    assert(rx_desc && st_desc && wb);
    const uint64_t buf_pa = g32(rx_desc);
    uint8_t *buf = dma.map_pa(buf_pa, frame.size());
    assert(buf);
    std::memcpy(buf, frame.data(), frame.size());
    p16(st_desc + 2, static_cast<uint16_t>(frame.size()));
    ce_rx_wp = (ce_rx_wp + 1u) % ce_n[1];
    p32(wb, ce_rx_wp * ce_w[2]);
  }

  /* Declared below once qrtr_m1 exact wire format is helper-built. */
  void on_host_qrtr(const uint8_t *pkt, size_t len);
  void emit_qrtr_v1(uint32_t type, uint32_t src_node, uint32_t src_port, uint32_t dst_node,
                    uint32_t dst_port, const std::vector<uint8_t> &body);
  void emit_qmi_resp(uint16_t txn, uint16_t msg_id, uint16_t result, uint16_t err,
                     const std::vector<uint8_t> &extra = {});
  void emit_qmi_ind(uint16_t msg_id, const std::vector<uint8_t> &tlvs);
};

/* Helper matching OpenBSD/Linux QRTR v1 header (32 bytes = 8x LE32, per qrtr_m1.c). */
void SimWcn7850::emit_qrtr_v1(uint32_t type, uint32_t src_node, uint32_t src_port,
                              uint32_t dst_node, uint32_t dst_port,
                              const std::vector<uint8_t> &body) {
  const size_t pad = (4u - (body.size() & 3u)) & 3u;
  std::vector<uint8_t> pkt(32u + body.size() + pad, 0);
  p32(pkt.data() + 0, 1u);
  p32(pkt.data() + 4, type);
  p32(pkt.data() + 8, src_node);
  p32(pkt.data() + 12, src_port);
  p32(pkt.data() + 16, 0u);
  p32(pkt.data() + 20, static_cast<uint32_t>(body.size()));
  p32(pkt.data() + 24, dst_node);
  p32(pkt.data() + 28, dst_port);
  if (!body.empty()) std::memcpy(pkt.data() + 32, body.data(), body.size());
  WcnQrtrPacket check{};
  assert(WcnDecodeQrtr(pkt.data(), pkt.size(), &check) == 1);
  send_qrtr_pkt(pkt.data(), pkt.size());
}

void SimWcn7850::emit_qmi_resp(uint16_t txn, uint16_t msg_id, uint16_t result, uint16_t err,
                               const std::vector<uint8_t> &extra) {
  std::vector<uint8_t> q(7u + 7u + extra.size(), 0);
  q[0] = 2u; /* response */
  p16(q.data() + 1, txn);
  p16(q.data() + 3, msg_id);
  p16(q.data() + 5, static_cast<uint16_t>(7u + extra.size()));
  q[7] = 0x02u; /* result TLV */
  p16(q.data() + 8, 4u);
  p16(q.data() + 10, result);
  p16(q.data() + 12, err);
  if (!extra.empty()) std::memcpy(q.data() + 14, extra.data(), extra.size());
  emit_qrtr_v1(WcnQrtrData, WcnQwzWlanNode, 0x100u, WcnQrtrLocalNode, WcnQrtrClientPort, q);
}

void SimWcn7850::emit_qmi_ind(uint16_t msg_id, const std::vector<uint8_t> &tlvs) {
  std::vector<uint8_t> q(7u + tlvs.size(), 0);
  q[0] = 4u; /* indication */
  p16(q.data() + 1, 0u);
  p16(q.data() + 3, msg_id);
  p16(q.data() + 5, static_cast<uint16_t>(tlvs.size()));
  if (!tlvs.empty()) std::memcpy(q.data() + 7, tlvs.data(), tlvs.size());
  emit_qrtr_v1(WcnQrtrData, WcnQwzWlanNode, 0x100u, WcnQrtrLocalNode, WcnQrtrClientPort, q);
}

void SimWcn7850::on_host_qrtr(const uint8_t *raw, size_t len) {
  WcnQrtrPacket pkt{};
  if (WcnDecodeQrtr(raw, len, &pkt) != 1) return;
  if (pkt.type == WcnQrtrHello) {
    /* Announce WLFW service 69 on node 7, port 0x100 (20-byte QRTR ctrl pkt). */
    std::vector<uint8_t> srv(20, 0);
    p32(srv.data() + 0, WcnQrtrNewServer);
    p32(srv.data() + 4, WcnWlfwService);
    p32(srv.data() + 8, 1u);
    p32(srv.data() + 12, WcnQwzWlanNode);
    p32(srv.data() + 16, 0x100u);
    emit_qrtr_v1(WcnQrtrNewServer, WcnQwzWlanNode, WCN_QRTR_CONTROL, WcnQrtrLocalNode,
                 WCN_QRTR_CONTROL, srv);
    return;
  }
  if (pkt.type != WcnQrtrData || pkt.size < 7) return;
  const uint16_t txn = g16(pkt.payload + 1);
  const uint16_t msg_id = g16(pkt.payload + 3);
  const uint16_t tlv_len = g16(pkt.payload + 5);
  const uint8_t *tlvs = pkt.payload + 7;

  if (msg_id == WlfwRegister) {
    emit_qmi_resp(txn, msg_id, 0, 0);
  } else if (msg_id == WlfwHostCap) {
    emit_qmi_resp(txn, msg_id, 0, 0);
    /* First REQUEST_MEM asks for 7,012,352 B (type 1) to exercise delayed retry. */
    std::vector<uint8_t> ind(4 + 9, 0);
    ind[0] = 0x01u;
    p16(ind.data() + 1, 1 + 9);
    ind[3] = 1u;
    p32(ind.data() + 4, 7012352u);
    p32(ind.data() + 8, 1u);
    ind[12] = 0u;
    mem_req_round = 1;
    emit_qmi_ind(WlfwRequestMemory, ind);
  } else if (msg_id == WlfwRespondMemory) {
    assert(tlv_len >= 4 && tlvs[0] == 0x01u);
    const uint8_t cnt = tlvs[3];
    if (cnt == 0u) {
      saw_delayed_empty_0x36 = true;
      emit_qmi_resp(txn, msg_id, 1 /* FAILURE */, 0 /* expected for delayed retry */);
      /* Re-request 14 x 512 KiB segments. */
      std::vector<uint8_t> ind(4 + 14 * 9, 0);
      ind[0] = 0x01u;
      p16(ind.data() + 1, 1 + 14 * 9);
      ind[3] = 14u;
      for (int i = 0; i < 14; ++i) {
        p32(ind.data() + 4 + i * 9, 524288u);
        p32(ind.data() + 8 + i * 9, 1u);
        ind[12 + i * 9] = 0u;
      }
      mem_req_round = 2;
      emit_qmi_ind(WlfwRequestMemory, ind);
    } else {
      assert(cnt == 14u);
      emit_qmi_resp(txn, msg_id, 0, 0);
      emit_qmi_ind(WlfwMemoryReady, {});
    }
  } else if (msg_id == WlfwTargetCap) {
    std::vector<uint8_t> ex;
    /* TLV 0x10 chip_id=2, family=0; TLV 0x11 board_id=255; TLV 0x1C cmem=0x100000 */
    ex.resize(11 + 7 + 19, 0);
    ex[0] = 0x10u; p16(ex.data() + 1, 8u); p32(ex.data() + 3, 2u);
    ex[11] = 0x11u; p16(ex.data() + 12, 4u); p32(ex.data() + 14, 255u);
    ex[18] = 0x1Cu; p16(ex.data() + 19, 16u); p64(ex.data() + 21, 0x100000ULL);
    p64(ex.data() + 29, 0x20000ULL);
    emit_qmi_resp(txn, msg_id, 0, 0, ex);
  } else if (msg_id == WlfwBdf) {
    if (tlv_len > 0) {
      size_t off = 0;
      uint8_t btype = 0;
      while (off + 3 <= tlv_len) {
        uint8_t t = tlvs[off];
        uint16_t l = g16(tlvs + off + 1);
        if (t == 0x15u && l >= 1) btype = tlvs[off + 3];
        off += 3 + l;
      }
      if (btype == WlfwRegDb) ++regdb_segs;
      else ++bdf_segs;
    }
    emit_qmi_resp(txn, msg_id, 0, 0);
  } else if (msg_id == WlfwM3) {
    emit_qmi_resp(txn, msg_id, 0, 0);
    emit_qmi_ind(WlfwFwReady, {});
  } else if (msg_id == WlfwWlanIni || msg_id == WlfwWlanMode) {
    emit_qmi_resp(txn, msg_id, 0, 0);
  } else if (msg_id == WlfwWlanCfg) {
    size_t off = 0;
    while (off + 3 <= tlv_len) {
      uint8_t t = tlvs[off];
      uint16_t l = g16(tlvs + off + 1);
      if (t == 0x17u && l >= 1 && tlvs[off + 3] == 36u) saw_36_shadows = true;
      off += 3 + l;
    }
    emit_qmi_resp(txn, msg_id, 0, 0);
  }
}

void test_stage3_e2e_simulation(const std::string &fw_dir) {
  qca::FirmwareBundle fw;
  std::string err;
  if (!fw_dir.empty()) {
    assert(qca::load_firmware_bundle(fw_dir, fw, err));
    qca::BoardEntry regdb{}, bdf{};
    assert(qca::select_regdb(fw.board2, 0x105Bu, 0xE0F7u, 2u, 255u, regdb));
    assert(qca::select_bdf(fw.board2, 0x105Bu, 0xE0F7u, 2u, 255u, bdf));
    assert(!bdf.used_fallback); /* exact SUBSYS_E0F7105B exists in real board-2.bin! */
    /* Every listed board needs its own exact entry; the lookup must not borrow another's. */
    for (const auto &b : qca::kVerifiedBoards) {
      qca::BoardEntry board_bdf{};
      assert(qca::select_bdf(fw.board2, b.subven, b.subdev, 2u, 255u, board_bdf));
      assert(!board_bdf.used_fallback && board_bdf.is_elf);
      assert(board_bdf.matched_name.rfind(
                 qca::format_board_name(b.subven, b.subdev, 2u, 255u), 0) == 0);
    }
    pass("real WCN7850 firmware & board-2.bin lookup (exact BDF for every listed board)");
  } else {
    /* Minimal synthetic bundle when --fw-dir is omitted (valid QCA-ATH12K-BOARD
     * container with a bus=pci regdb and exact 105B:E0F7 BDF entry). */
    fw.amss.assign(qca::kSblSize + 1024u, 0);
    fw.amss[0] = 0x7Fu; fw.amss[1] = 'E'; fw.amss[2] = 'L'; fw.amss[3] = 'F';
    fw.m3 = {0x7Fu, 'E', 'L', 'F', 0, 0, 0, 0};
    auto append_u32 = [](std::vector<uint8_t> &v, uint32_t x) {
      v.push_back(static_cast<uint8_t>(x & 0xFFu));
      v.push_back(static_cast<uint8_t>((x >> 8) & 0xFFu));
      v.push_back(static_cast<uint8_t>((x >> 16) & 0xFFu));
      v.push_back(static_cast<uint8_t>((x >> 24) & 0xFFu));
    };
    auto append_ie = [&](uint32_t ie_id, const std::string &name,
                         const std::vector<uint8_t> &blob) {
      std::vector<uint8_t> sub;
      append_u32(sub, 0u);
      append_u32(sub, static_cast<uint32_t>(name.size()));
      sub.insert(sub.end(), name.begin(), name.end());
      while ((sub.size() & 3u) != 0u) sub.push_back(0u);
      append_u32(sub, 1u);
      append_u32(sub, static_cast<uint32_t>(blob.size()));
      sub.insert(sub.end(), blob.begin(), blob.end());
      while ((sub.size() & 3u) != 0u) sub.push_back(0u);
      append_u32(fw.board2, ie_id);
      append_u32(fw.board2, static_cast<uint32_t>(sub.size()));
      fw.board2.insert(fw.board2.end(), sub.begin(), sub.end());
    };
    fw.board2.assign(20, 0);
    std::memcpy(fw.board2.data(), "QCA-ATH12K-BOARD", 17);
    std::vector<uint8_t> fake_regdb(64u, 0x5Au);
    std::vector<uint8_t> fake_bdf(64u, 0u);
    fake_bdf[0] = 0x7Fu; fake_bdf[1] = 'E'; fake_bdf[2] = 'L'; fake_bdf[3] = 'F';
    append_ie(1u, "bus=pci", fake_regdb);
    append_ie(0u, qca::format_board_name(0x105Bu, 0xE0F7u, 2u, 255u), fake_bdf);
  }

  SimMappedHost dma;
  SimWcn7850 sim(dma);
  FakeContigAlloc wlfw_alloc;
  wlfw_alloc.max_chunk = qca::kDelayedMemChunkLimit; /* force target_mem_delayed! */

  qca::BringupConfig cfg;
  cfg.subven = 0x105Bu;
  cfg.subdev = 0xE0F7u;
  cfg.timeout_ms = 2000u;
  std::vector<std::string> logs;
  const auto res = qca::run_stage3_bringup(
      sim, dma, wlfw_alloc, fw, cfg, [&](const std::string &l) { logs.push_back(l); });
  if (!res.ok) {
    std::fprintf(stderr, "sim bringup failed at stage %d: %s\n", static_cast<int>(res.stage),
                 res.error.c_str());
    for (const auto &l : logs) std::fprintf(stderr, "  %s\n", l.c_str());
  }
  assert(res.ok && res.stage == qca::BringupStage::Complete);
  assert(sim.close_ops_armed);
  assert(sim.saw_delayed_empty_0x36 && res.delayed_mem_retry_used);
  assert(sim.saw_36_shadows);
  assert(sim.regdb_segs >= 1u && sim.bdf_segs >= 1u);
  assert(res.chip_id == 2u && res.board_id == 255u && res.cmem_base == 0x100000u);
  assert(res.htt_ep == 1u && res.wmi_ep == 2u && res.htc_credits == 4u);
  pass("end-to-end Stage 3 bring-up simulation (checkpoints 1..9 + delayed 0x36 retry)");

  for (const uint8_t bad_ep : std::array<uint8_t, 4>{0u, 1u, 9u, 255u}) {
    SimMappedHost bad_dma;
    SimWcn7850 bad_sim(bad_dma);
    bad_sim.wmi_endpoint = bad_ep;
    FakeContigAlloc bad_alloc;
    bad_alloc.max_chunk = qca::kDelayedMemChunkLimit;
    const auto bad = qca::run_stage3_bringup(bad_sim, bad_dma, bad_alloc, fw, cfg);
    assert(!bad.ok && bad.error.find("invalid HTC endpoint") != std::string::npos);
  }

  /* Verified-board guard, strict BDF (no silent generic fallback), and failed bring-up
   * on an unknown OEM board (e.g. 1028:1234) even when generic 17cb:1107/255 exists. */
  assert(qca::is_verified_board(0x105Bu, 0xE0F7u));
  assert(!qca::is_verified_board(0x1028u, 0x1234u));
  assert(!qca::is_verified_board(0x17CBu, 0x1107u));
  assert(!qca::is_verified_board(0x0000u, 0x0000u));
  /* 1EAC:8000 and 17AA:E0E6 are listed; siblings and mixed vendor/device pairs are not. */
  assert(qca::is_verified_board(0x1EACu, 0x8000u));
  assert(!qca::is_verified_board(0x1EACu, 0x8001u));
  assert(!qca::is_verified_board(0x1EACu, 0xE0F7u));
  assert(!qca::is_verified_board(0x105Bu, 0x8000u));
  assert(qca::is_verified_board(0x17AAu, 0xE0E6u));
  assert(!qca::is_verified_board(0x17AAu, 0xE0E7u));
  assert(!qca::is_verified_board(0x17AAu, 0xE0F7u));
  assert(!qca::is_verified_board(0x105Bu, 0xE0E6u));
  assert(qca::format_board_name(0x105Bu, 0xE0F7u, 2u, 255u) ==
         "bus=pci,vendor=17cb,device=1107,subsystem-vendor=105b,subsystem-device=e0f7,"
         "qmi-chip-id=2,qmi-board-id=255");
  assert(qca::format_board_name(0x1EACu, 0x8000u, 2u, 255u) ==
         "bus=pci,vendor=17cb,device=1107,subsystem-vendor=1eac,subsystem-device=8000,"
         "qmi-chip-id=2,qmi-board-id=255");
  assert(qca::format_board_name(0x17AAu, 0xE0E6u, 2u, 255u) ==
         "bus=pci,vendor=17cb,device=1107,subsystem-vendor=17aa,subsystem-device=e0e6,"
         "qmi-chip-id=2,qmi-board-id=255");

  qca::FirmwareBundle fw_with_generic = fw;
  {
    auto append_u32 = [](std::vector<uint8_t> &v, uint32_t x) {
      v.push_back(static_cast<uint8_t>(x & 0xFFu));
      v.push_back(static_cast<uint8_t>((x >> 8) & 0xFFu));
      v.push_back(static_cast<uint8_t>((x >> 16) & 0xFFu));
      v.push_back(static_cast<uint8_t>((x >> 24) & 0xFFu));
    };
    const std::string ref_name = qca::format_board_name(0x17CBu, 0x1107u, 2u, 255u);
    std::vector<uint8_t> blob(64u, 0u);
    blob[0] = 0x7Fu; blob[1] = 'E'; blob[2] = 'L'; blob[3] = 'F';
    std::vector<uint8_t> sub;
    append_u32(sub, 0u);
    append_u32(sub, static_cast<uint32_t>(ref_name.size()));
    sub.insert(sub.end(), ref_name.begin(), ref_name.end());
    while ((sub.size() & 3u) != 0u) sub.push_back(0u);
    append_u32(sub, 1u);
    append_u32(sub, static_cast<uint32_t>(blob.size()));
    sub.insert(sub.end(), blob.begin(), blob.end());
    while ((sub.size() & 3u) != 0u) sub.push_back(0u);
    append_u32(fw_with_generic.board2, 0u);
    append_u32(fw_with_generic.board2, static_cast<uint32_t>(sub.size()));
    fw_with_generic.board2.insert(fw_with_generic.board2.end(), sub.begin(), sub.end());
  }
  qca::BoardEntry bdf_unknown{};
  assert(!qca::select_bdf(fw_with_generic.board2, 0x1028u, 0x1234u, 2u, 255u, bdf_unknown));
  assert(!qca::select_bdf(fw_with_generic.board2, 0x0000u, 0x0000u, 2u, 255u, bdf_unknown));

  SimMappedHost dma_unk;
  SimWcn7850 sim_unk(dma_unk);
  FakeContigAlloc alloc_unk;
  alloc_unk.max_chunk = qca::kDelayedMemChunkLimit;
  qca::BringupConfig cfg_unk;
  cfg_unk.subven = 0x1028u;
  cfg_unk.subdev = 0x1234u;
  cfg_unk.timeout_ms = 2000u;
  const auto res_unk = qca::run_stage3_bringup(sim_unk, dma_unk, alloc_unk, fw_with_generic, cfg_unk);
  assert(!res_unk.ok && res_unk.error.find("unsupported board") != std::string::npos);

  /* Two identical WCN7850 cards: reversed enumeration, ambiguity fail-closed, missing target. */
  const std::string inst_a = R"(PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&1111&0&00E0)";
  const std::string inst_b = R"(PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&2222&0&00E1)";
  const ProxyCandidate cands_rev[] = {
      {inst_b, R"(\\?\pci#b)", qca::kVendorQualcomm, qca::kDeviceWcn7850, 0xE0F7105Bu},
      {inst_a, R"(\\?\pci#a)", qca::kVendorQualcomm, qca::kDeviceWcn7850, 0xE0F7105Bu},
  };
  size_t sel = 999u;
  std::string sel_err;
  assert(select_proxy_candidate(cands_rev, qca::kVendorQualcomm, qca::kDeviceWcn7850, inst_a, sel, sel_err));
  assert(sel == 1u && cands_rev[sel].instance_id == inst_a);
  assert(!select_proxy_candidate(cands_rev, qca::kVendorQualcomm, qca::kDeviceWcn7850, "", sel, sel_err));
  assert(sel_err.find("multiple") != std::string::npos);
  const ProxyCandidate only_a[] = {cands_rev[1]};
  assert(!select_proxy_candidate(only_a, qca::kVendorQualcomm, qca::kDeviceWcn7850, inst_b, sel, sel_err));
  assert(sel_err.find("not found") != std::string::npos);
  pass("WCN7850 verified-board guard, strict BDF (no generic fallback), and multi-adapter instance binding");
}

void test_mon_protocol_helpers() {
  auto g32 = [](const uint8_t *p) -> uint32_t {
    return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
           (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
  };
  assert(qca::channel_to_freq_mhz(6) == 2437u);
  assert(qca::channel_to_freq_mhz(14) == 2484u);
  assert(qca::channel_to_freq_mhz(149) == 5745u);
  assert(qca::channel_to_freq_mhz(200) == 0u);

  qca::LmacRing r{};
  r.pa = 0x51000000ull;
  r.entry_dw = 2u;
  r.nent = 4096u;
  r.is_dst = false;
  uint8_t sring[52] = {};
  assert(qca::build_htt_lmac_sring_setup(sring, r, 1u, 1u, 0u, 0x52000000ull, 0x53000000ull, 0u,
                                         200u, 1024u) == 52u);
  assert(g32(sring) == (0x0Bu | (1u << 8) | (1u << 24)));
  assert(g32(sring + 4u) == 0x51000000u);
  assert((g32(sring + 12u) & (1u << 25)) != 0u); /* LOOPCNT_DISABLE for SW_TO_HW */
  assert(g32(sring + 16u) == 0x53000000u);
  assert(g32(sring + 24u) == 0x52000000u);

  uint8_t filt[68] = {};
  assert(qca::build_htt_mon_rx_filter_cfg(filt, 1u, false, true) == 68u);
  assert(g32(filt) == (0x0Cu | (1u << 8) | (1u << 26) | (1u << 27) | (1u << 28)));
  assert(g32(filt + 4u) == (0x800u | (7u << 16) | (7u << 19) | (7u << 22)));
  assert(g32(filt + 24u) == 0x00003F7Fu);
  assert(g32(filt + 28u) == (400u | (272u << 16)));
  /* Station RX filter (en_rxmon=false) keeps FP Action in FW and FP Data in REO. */
  assert(qca::build_htt_mon_rx_filter_cfg(filt, 1u, false, false) == 68u);
  assert(g32(filt) == (0x0Cu | (1u << 8) | (1u << 26)));
  assert(g32(filt + 4u) == 0x800u);
  assert(g32(filt + 8u) == 0u && g32(filt + 12u) == 0u);
  assert(g32(filt + 16u) == (1u << 24) && g32(filt + 20u) == 0x01240000u);
  assert(g32(filt + 24u) == 0x0Du && g32(filt + 28u) == (400u | (272u << 16)));
  assert(g32(filt + 44u) == 0u && g32(filt + 64u) == 0u);

  uint8_t tdls_st[68] = {};
  assert(qca::build_wmi_tdls_set_state(tdls_st, 0u, 1u) == 68u);
  assert(g32(tdls_st) == ((0xC8u << 16) | 64u) && g32(tdls_st + 4u) == 0u && g32(tdls_st + 8u) == 1u);

  std::array<uint8_t, 6> mac = {0xDA, 0xB3, 0x2F, 0x66, 0x00, 0xC1};
  uint8_t cmd[200] = {};
  assert(qca::build_wmi_vdev_create(cmd, sizeof(cmd), 0u, qca::MonVdevType::Monitor, mac, 0u, 3u,
                                    3u) == 84u);
  assert((g32(cmd) >> 16) == 0x56u && g32(cmd + 8u) == 4u);
  assert(qca::build_wmi_vdev_start(cmd, sizeof(cmd), 0u, 5745u, 4u, false, 2u, 2u) == 148u);
  assert((g32(cmd) >> 16) == 0x58u && (g32(cmd + 116u) >> 16) == 0x50u);
  assert(g32(cmd + 120u) == 5745u);
  assert(qca::build_wmi_vdev_up(cmd, 0u, 0u, qca::kAwdlBssid) == 40u);
  assert((g32(cmd) >> 16) == 0x5Cu && std::memcmp(cmd + 12u, qca::kAwdlBssid.data(), 6u) == 0);

  std::vector<uint8_t> act(44u, 0u);
  act[0] = 0xD0u;
  act[24] = 127u; act[25] = 0x00u; act[26] = 0x17u; act[27] = 0xF2u; act[28] = 0x08u;
  assert(qca::build_wmi_bcn_tmpl(cmd, sizeof(cmd), 0u, 6u, mac, qca::kAwdlBssid) == 132u);
  assert((g32(cmd) >> 16) == 0x67u && (g32(cmd + 56u) >> 16) == 0x69u);
  assert(qca::build_wmi_mgmt_tx(cmd, sizeof(cmd), 0u, 7u, 0x60001000ull, act, 0u) == 84u);
  assert((g32(cmd) >> 16) == 0x1A6u && g32(cmd + 24u) == 44u && g32(cmd + 28u) == 44u &&
         g32(cmd + 32u) == 0u);
  const qca::TxSendParams txp{qca::kAwdlTxpMc0, qca::kAwdlTxpData1};
  assert(qca::build_wmi_mgmt_tx(cmd, sizeof(cmd), 0u, 8u, 0x60002000ull, act, 0u, &txp) == 96u);
  assert(g32(cmd + 32u) == 1u && (g32(cmd + 84u) >> 16) == 0x284u &&
         (g32(cmd + 84u) & 0xFFFFu) == 8u && g32(cmd + 88u) == qca::kAwdlTxpMc0 &&
         g32(cmd + 92u) == qca::kAwdlTxpData1);

  /* Decode RAW descriptor with trailing 4-byte FCS. */
  std::vector<uint8_t> rxbuf(2048u, 0u);
  uint32_t mlen_raw = 48u;
  std::memcpy(rxbuf.data() + 80u, &mlen_raw, 4u);
  uint32_t decap_raw = 0u;
  std::memcpy(rxbuf.data() + 84u, &decap_raw, 4u);
  std::memcpy(rxbuf.data() + 400u, act.data(), act.size());
  std::vector<uint8_t> out;
  uint8_t decap = 9u;
  assert(qca::decode_rx_desc_frame(rxbuf, true, out, decap));
  assert(decap == 0u && out.size() == 44u && out[0] == 0xD0u);

  /* Decode NATIVE_WIFI descriptor: full 802.11 header + payload already sit at buf+400. */
  std::fill(rxbuf.begin(), rxbuf.end(), uint8_t{0});
  uint32_t mlen_nat = 36u;
  std::memcpy(rxbuf.data() + 80u, &mlen_nat, 4u);
  uint32_t decap_nat = (1u << 8);
  std::memcpy(rxbuf.data() + 84u, &decap_nat, 4u);
  rxbuf[400u] = 0x08u; /* Data */
  std::memcpy(rxbuf.data() + 400u + 16u, qca::kAwdlBssid.data(), 6u);
  rxbuf[400u + 24u] = 0xAAu;
  assert(qca::decode_rx_desc_frame(rxbuf, true, out, decap));
  assert(decap == 1u && out.size() == 36u && out[0] == 0x08u && out[24] == 0xAAu);

  /* Decode NATIVE_WIFI A-MSDU continuation subframe (first_msdu=0, enc_valid=0 in mpdu_start,
   * ENCRYPT_REQUIRED=1 in msdu_end.info13, DECRYPT_STATUS_CODE_OK=0 in msdu_end.info14). */
  rxbuf[400u + 1u] = 0x42u; /* Protected | FromDS */
  const uint16_t info5_cont = (1u << 13); /* LAST_MSDU=1, FIRST_MSDU=0 */
  std::memcpy(rxbuf.data() + 50u, &info5_cont, 2u);
  const uint32_t info13_enc = (1u << 24); /* ENCRYPT_REQUIRED, no errors */
  std::memcpy(rxbuf.data() + 128u, &info13_enc, 4u);
  const uint32_t info14_ok = 0u; /* RX_DESC_DECRYPT_STATUS_CODE_OK */
  std::memcpy(rxbuf.data() + 132u, &info14_ok, 4u);
  qca::RxDescMeta meta_cont{};
  assert(qca::decode_rx_desc_frame_ex(rxbuf, true, out, meta_cont));
  assert(meta_cont.hw_decrypted && !meta_cont.decrypt_err && meta_cont.crypto_hdr[3] == 0x20u);
  /* Reject continuation subframe when DECRYPT_ERR or non-OK decrypt status is signaled. */
  const uint32_t info14_unprot = (1u << 10); /* UNPROTECTED_FRAME */
  std::memcpy(rxbuf.data() + 132u, &info14_unprot, 4u);
  assert(qca::decode_rx_desc_frame_ex(rxbuf, true, out, meta_cont));
  assert(!meta_cont.hw_decrypted);
  std::memcpy(rxbuf.data() + 132u, &info14_ok, 4u);
  const uint32_t info13_err = (1u << 24) | (1u << 29); /* DECRYPT_ERR */
  std::memcpy(rxbuf.data() + 128u, &info13_err, 4u);
  assert(qca::decode_rx_desc_frame_ex(rxbuf, true, out, meta_cont));
  assert(!meta_cont.hw_decrypted && meta_cont.decrypt_err);

  /* Parse WBM2SW_RXREL entries (both raw buf_addr_info and cookie-converted cc_rx). */
  uint8_t wbm[32] = {};
  const uint32_t ck = (256u << 9) | 42u;
  const uint32_t raw_info1 = 0x00000000u | (6u << 8) | (ck << 12);
  const uint32_t raw_pa_lo = 0x60015000u;
  const uint32_t raw_info0 = 2u /* REO */ | (0u << 6) /* REL_MSDU */ | (3u << 26);
  const uint32_t msdu_single = 3u; /* first | last | !cont */
  std::memcpy(wbm + 0u, &raw_pa_lo, 4u);
  std::memcpy(wbm + 4u, &raw_info1, 4u);
  std::memcpy(wbm + 8u, &raw_info0, 4u);
  std::memcpy(wbm + 20u, &msdu_single, 4u);
  bool wcc = true, wsingle = false, wcont = true;
  uint32_t wsrc = 0, werr = 0, wck = 0;
  uint64_t wpa = 0;
  assert(qca::parse_wbm_rxrel_entry(wbm, wcc, wsrc, werr, wck, wpa, wsingle, wcont));
  assert(!wcc && wsrc == 2u && werr == 3u && wck == ck && wpa == 0x60015000ull && wsingle && !wcont);

  std::memset(wbm, 0, sizeof(wbm));
  const uint32_t cc_info0 = 1u /* RXDMA */ | (1u << 16) /* CC_STATUS */ | (5u << 19);
  const uint32_t cc_info1 = (ck << 8);
  std::memcpy(wbm + 8u, &cc_info0, 4u);
  std::memcpy(wbm + 20u, &msdu_single, 4u);
  std::memcpy(wbm + 28u, &cc_info1, 4u);
  assert(qca::parse_wbm_rxrel_entry(wbm, wcc, wsrc, werr, wck, wpa, wsingle, wcont));
  assert(wcc && wsrc == 1u && werr == 5u && wck == ck && wsingle && !wcont);

  /* Parse WMI_MGMT_RX_EVENTID body (tag 0x2C hdr + tag 0x11 frame). */
  std::vector<uint8_t> ev;
  auto push32 = [&](uint32_t v) {
    for (int i = 0; i < 4; ++i) ev.push_back(static_cast<uint8_t>((v >> (i * 8)) & 0xFFu));
  };
  push32((0x2Cu << 16) | 72u);
  size_t hstart = ev.size();
  ev.resize(hstart + 72u, 0u);
  uint32_t flen = 44u, rssi = static_cast<uint32_t>(-47), freq = 5745u;
  std::memcpy(ev.data() + hstart + 16u, &flen, 4u);
  std::memcpy(ev.data() + hstart + 44u, &rssi, 4u);
  std::memcpy(ev.data() + hstart + 64u, &freq, 4u);
  push32((0x11u << 16) | 44u);
  ev.insert(ev.end(), act.begin(), act.end());
  std::span<const uint8_t> fr;
  uint16_t efreq = 0;
  int8_t erssi = 0;
  assert(qca::parse_wmi_mgmt_rx_event(ev, fr, efreq, erssi));
  assert(fr.size() == 44u && efreq == 5745u && erssi == -47);
  assert(qca::ofdm_rate_code(48u) == 0x10000000u);
  assert(qca::ofdm_rate_code(24u) == 0x10000001u);
  assert(qca::ofdm_rate_code(12u) == 0x10000002u);
  assert(qca::ofdm_rate_code(6u) == 0x10000003u);
  assert(qca::ofdm_rate_code(54u) == 0x10000004u);
  assert(qca::ofdm_rate_code(36u) == 0x10000005u);
  assert(qca::ofdm_rate_code(18u) == 0x10000006u);
  assert(qca::ofdm_rate_code(9u) == 0x10000007u);
  assert(qca::ofdm_rate_code(11u) == 0u);

  /* IBSS VDEV_START (no unsolicited beacon_interval without BCN_TMPL) + WMM_PARAMS + CUSTOM_AGGR_SIZE. */
  uint8_t ibss_start[160] = {};
  assert(qca::build_wmi_vdev_start(ibss_start, sizeof(ibss_start), 0u, 5220u, 10u, false, 2u, 2u,
                                   5210u, true) == 148u);
  assert(g32(ibss_start + 12u) == 0u && g32(ibss_start + 16u) == 0u);
  assert(g32(ibss_start + 20u) == (1u << 3)); /* LDPC_RX only, no HIDDEN_SSID */
  assert(g32(ibss_start + 24u) == 0u);
  assert(g32(ibss_start + 100u) == 0u); /* mbssid_flags=0 for IBSS */

  uint8_t wmm[124] = {};
  assert(qca::build_wmi_vdev_set_wmm_params(wmm, 0u) == 124u);
  assert(g32(wmm) == ((0xC7u << 16) | 120u) && g32(wmm + 4u) == 0u);
  assert(g32(wmm + 8u) == ((0xC7u << 16) | 24u) && g32(wmm + 12u) == 15u &&
         g32(wmm + 16u) == 1023u && g32(wmm + 20u) == 3u && g32(wmm + 24u) == 0u);
  assert(g32(wmm + 8u + 2u * 28u + 16u) == 3008u); /* VI txoplimit */
  assert(g32(wmm + 8u + 3u * 28u + 16u) == 1504u); /* VO txoplimit */
  assert(g32(wmm + 120u) == 0u);                   /* WMM_PARAM_TYPE_LEGACY */

  uint8_t aggr[20] = {};
  assert(qca::build_wmi_vdev_set_custom_aggr_size(aggr, 0u, 64u, 64u, 0u) == 20u);
  assert(g32(aggr) == ((0x20Eu << 16) | 16u) && g32(aggr + 8u) == 64u &&
         g32(aggr + 12u) == 64u && g32(aggr + 16u) == 0u);
  pass("monitor HTT/WMI framing, RX desc decode & WMI_MGMT_RX parsing");
}

void test_dptx_wire_helpers() {
  auto g32 = [](const uint8_t *p) -> uint32_t {
    return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
           (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
  };
  const std::array<uint8_t, 6> mac = {0x4A, 0xC8, 0xEA, 0x3B, 0xDA, 0x2C};

  /* HTT PEER_MAP2 + PEER_UNMAP2. */
  uint8_t pmap[16] = {};
  const uint32_t w0 = 0x1Eu | (0u << 8) | (7u << 16);
  const uint32_t w1 = 0x3BEAC84Au;
  const uint32_t w2 = 0x2CDAu | (42u << 16);
  const uint32_t w3 = 0x1234u;
  std::memcpy(pmap + 0, &w0, 4);
  std::memcpy(pmap + 4, &w1, 4);
  std::memcpy(pmap + 8, &w2, 4);
  std::memcpy(pmap + 12, &w3, 4);
  qca::HttpPeerMapEvent ev{};
  assert(qca::parse_htt_peer_map(pmap, ev));
  assert(!ev.is_unmap && ev.vdev_id == 0 && ev.peer_id == 7 && ev.hw_peer_id == 42 &&
         ev.ast_hash == 0x1234u && ev.mac == mac);
  const uint32_t uw0 = 0x1Fu | (7u << 16);
  std::memcpy(pmap, &uw0, 4);
  assert(qca::parse_htt_peer_map(std::span<const uint8_t>(pmap, 4), ev));
  assert(ev.is_unmap && ev.peer_id == 7);

  /* WMI peer commands & exact 320-byte HT20 2SS PEER_ASSOC. */
  uint8_t buf[352] = {};
  assert(qca::build_wmi_peer_create(buf, sizeof(buf), 0u, mac) == 32u);
  assert((g32(buf) >> 16) == 0x61u);
  assert(qca::build_wmi_peer_delete(buf, sizeof(buf), 0u, mac) == 16u);
  assert((g32(buf) >> 16) == 0x62u);
  assert(qca::build_wmi_peer_set_param(buf, sizeof(buf), 0u, mac, 0x03u, 1u) == 24u);
  assert((g32(buf) >> 16) == 0x64u && g32(buf + 16) == 3u && g32(buf + 20) == 1u);
  assert(qca::build_wmi_peer_reorder_queue_setup(buf, sizeof(buf), 0u, mac, 0u, 0x60001000ull,
                                                 2u) == 40u);
  assert((g32(buf) >> 16) == 0x225u && g32(buf + 20) == 0x60001000u && g32(buf + 36) == 2u);
  const uint32_t alen = qca::build_wmi_peer_assoc_ht20(buf, sizeof(buf), 0u, mac, true, 1u);
  assert(alen == 320u);
  assert(g32(buf) == ((0x65u << 16) | 244u));
  assert(g32(buf + 24) == 0x1003u && g32(buf + 52) == 2u && g32(buf + 60) == 4u);
  assert(g32(buf + 248) == ((0x11u << 16) | 8u) && g32(buf + 260) == ((0x11u << 16) | 16u));
  assert(g32(buf + 280) == ((0x66u << 16) | 20u));
  for (int i = 0; i < 4; ++i) assert(g32(buf + 304 + i * 4) == (0x12u << 16));

  /* REO queue descriptors (with and without SSN) + HAL_REO_UPDATE_RX_REO_QUEUE. */
  uint8_t qdesc[512] = {};
  qca::setup_reo_qdesc(qdesc, 0u, 2u);
  assert(g32(qdesc) == (4u | (8u << 4) | (0xDDBEEFu << 8)));
  assert(g32(qdesc + 12u) == 0u);
  assert(g32(qdesc + 128) == (4u | (9u << 4) | (0xADBEEFu << 8)));
  assert(g32(qdesc + 384) == (4u | (9u << 4) | (0xCDBEEFu << 8)));
  qca::setup_reo_qdesc(qdesc, 0u, 64u, 0x123u);
  assert(((g32(qdesc + 8u) >> 11) & 0x3FFu) == 63u);
  assert(g32(qdesc + 12u) == (0x123u << 1));

  uint8_t reo_cmd[48] = {};
  reo_cmd[8] = 0x2Au;
  reo_cmd[9] = 0x00u; /* pre-initialized cmd_number = 42 */
  qca::build_hal_reo_update_rx_queue(reo_cmd, 0x160004000ull, 64u, 0x345u);
  assert(g32(reo_cmd + 0u) == ((339u << 1) | (36u << 10)));
  assert(g32(reo_cmd + 8u) == 42u);
  assert(g32(reo_cmd + 12u) == 0x60004000u);
  assert(g32(reo_cmd + 16u) == (1u | (1u << 18) | (1u << 26)));
  assert(g32(reo_cmd + 24u) == (63u | (0x345u << 13)));

  /* NATIVE_WIFI encap strips 2-byte QoS control. */
  std::vector<uint8_t> qos(34u, 0xABu);
  qos[0] = 0x88u; qos[1] = 0x00u; qos[24] = 0x00u; qos[25] = 0x00u;
  qos[26] = 0xAAu; qos[27] = 0xAAu;
  std::vector<uint8_t> nwifi;
  assert(qca::encode_nwifi_frame(qos, nwifi));
  assert(nwifi.size() == 32u && nwifi[0] == 0x08u && nwifi[24] == 0xAAu);
  std::vector<uint8_t> re_qos;
  assert(qca::encode_qos_data_frame(nwifi, re_qos));
  assert(re_qos.size() == 34u && re_qos[0] == 0x88u && re_qos[24] == 0u &&
         re_qos[25] == 0u && re_qos[26] == 0xAAu);

  /* TCL_DATA descriptor & WBM2SW_TXCOMP parse. */
  qca::TclDataDesc td{};
  td.paddr = 0x62001000ull; td.data_len = 1490u; td.desc_id = 17u << 2;
  td.rbm_id = 5u; td.bank_id = 0u; td.vdev_id = 0u; td.meta_data = 1u; td.ast_hash = 3u;
  uint8_t tcl[32] = {};
  qca::build_tcl_data_cmd(tcl, td);
  assert(g32(tcl) == 0x62001000u && ((g32(tcl + 4) >> 8) & 0xFu) == 5u);
  assert(((g32(tcl + 4) >> 12) & 0xFFFFFu) == (17u << 2));
  assert(g32(tcl + 8) == 0u && g32(tcl + 12) == 0x10000u && g32(tcl + 16) == 1490u);
  assert((g32(tcl + 20) & 1u) == 1u && ((g32(tcl + 24) >> 20) & 0xFu) == 3u);

  uint8_t comp[32] = {};
  const uint32_t ci1a = (5u << 8) | ((17u << 2) << 12);
  const uint32_t ci0 = 0u /* TQM */ | (0u << 13) /* ACKED */;
  const uint32_t ci1 = (2u << 24); /* try_cnt=2 */
  const uint32_t crs = 0x7421u; /* VALID(0) | BW20(0) | 11N(2<<4) | SGI(1<<10) | MCS7(7<<12) */
  const uint32_t ctsf = 0x1234ABCDu;
  std::memcpy(comp + 4, &ci1a, 4);
  std::memcpy(comp + 8, &ci0, 4);
  std::memcpy(comp + 12, &ci1, 4);
  std::memcpy(comp + 20, &crs, 4);
  std::memcpy(comp + 24, &ctsf, 4);
  qca::WbmTxComp tc{};
  assert(qca::parse_wbm_txcomp_entry(comp, tc));
  assert(tc.rel_src == 0u && tc.tqm_reason == 0u && tc.msdu_id == 17u &&
         tc.try_cnt == 2u && tc.rate_stats == 0x7421u && tc.ppdu_tsf == 0x1234ABCDu);
  assert(qca::format_tx_rate_stats(tc.rate_stats) == "11n/20/m7/sgi");
  assert(qca::compute_tx_bank_config(false, false) == 0x00004402u);
  assert(qca::compute_tx_bank_config(false, true) == 0x0000443Au);
  assert(qca::compute_tx_bank_config(true, true) == 0x00004438u);
  uint8_t pa11a[320] = {};
  assert(qca::build_wmi_peer_assoc_ht20(pa11a, sizeof(pa11a), 0u, mac, true, 1u, false) == 304u);
  assert(g32(pa11a + 60) == 0u && g32(pa11a + 52) == 1u && g32(pa11a + 76) == 0u);
  uint8_t pavht[320] = {};
  assert(qca::build_wmi_peer_assoc_ht20(pavht, sizeof(pavht), 0u, mac, true, 1u, true, true) == 320u);
  assert(g32(pavht + 60) == 10u && g32(pavht + 36) == 0x0863u &&
         g32(pavht + 56) == 0x03800032u && g32(pavht + 24) == 0x06013003u &&
         g32(pavht + 248 + 12 + 20 + 8) == 0xFFFAu);
  uint8_t addba_clr[16] = {};
  assert(qca::build_wmi_addba_clear_resp(addba_clr, 0u, mac) == 16u);
  assert(g32(addba_clr) == ((0xA0u << 16) | 12u) && g32(addba_clr + 4) == 0u &&
         std::memcmp(addba_clr + 8, mac.data(), 6u) == 0);
  uint8_t addba[24] = {};
  assert(qca::build_wmi_addba_send(addba, 0u, mac, 0u, 64u) == 24u);
  assert(g32(addba) == ((0xA1u << 16) | 20u) && g32(addba + 16) == 0u && g32(addba + 20) == 64u);
  const std::array<uint8_t, 6> own = {0xDA, 0xB3, 0x2F, 0x66, 0x00, 0xC1};
  const std::array<uint8_t, 6> bssid = {0x00, 0x25, 0x00, 0xFF, 0x94, 0x73};
  uint8_t areq[33] = {};
  assert(qca::build_dot11_addba_request(areq, mac, own, bssid, 0u, 1u, 64u, 7u) == 33u);
  assert(areq[0] == 0xD0u && areq[24] == 3u && areq[25] == 0u && areq[26] == 1u);
  assert(areq[27] == 0x02u && areq[28] == 0x10u && areq[31] == 0x70u && areq[32] == 0x00u);
  qca::Dot11AddbaReq parsed_req{};
  assert(qca::parse_dot11_addba_request(areq, parsed_req));
  assert(parsed_req.dst == mac && parsed_req.src == own && parsed_req.bssid == bssid &&
         parsed_req.dialog_token == 1u && parsed_req.tid == 0u && parsed_req.buf_size == 64u &&
         parsed_req.start_seq == 7u && parsed_req.immediate);
  const std::string req_desc = qca::describe_ba_frame(areq);
  assert(req_desc.find("ADDBA-REQ") != std::string::npos &&
         req_desc.find("win=64") != std::string::npos &&
         req_desc.find("ssn=7") != std::string::npos);
  uint8_t aresp[33] = {};
  assert(qca::build_dot11_addba_response(aresp, mac, own, bssid, 5u, 0u, 0u, 64u, 0u, true) == 33u);
  assert((aresp[29] & 0x03u) == 0x03u); /* A-MSDU supported + Immediate BA */
  const std::string resp_desc = qca::describe_ba_frame(aresp);
  assert(resp_desc.find("ADDBA-RESP") != std::string::npos &&
         resp_desc.find("tok=5") != std::string::npos &&
         resp_desc.find("status=0") != std::string::npos &&
         resp_desc.find("win=64") != std::string::npos &&
         resp_desc.find("amsdu=1") != std::string::npos);
  uint8_t tdls_upd[104] = {};
  assert(qca::build_wmi_tdls_peer_update(tdls_upd, 0u, mac, 1u) == 104u);
  assert(g32(tdls_upd) == ((0xC9u << 16) | 16u) && g32(tdls_upd + 16u) == 1u);
  assert(g32(tdls_upd + 20u) == ((0xCBu << 16) | 76u) && g32(tdls_upd + 84u) == 1u);
  assert(g32(tdls_upd + 100u) == (0x12u << 16));
  pass("Stage 4 DP TX wire helpers (PEER_MAP2, PEER_ASSOC HT20/11A/VHT80, ADDBA, REO, TCL/WBM)");
}

void test_dptx_multipeer_session() {
  auto p32 = [](uint8_t *dst, uint32_t v) { std::memcpy(dst, &v, 4u); };
  auto g32 = [](const uint8_t *src) -> uint32_t {
    uint32_t v = 0;
    std::memcpy(&v, src, 4u);
    return v;
  };
  MockQcaBus bus;
  SimMappedHost dma;
  qca::DpRuntime dp{};
  assert(dma.alloc(1024u, 4096u, 1ULL << 32, dp.rdp_buf));
  std::memset(dp.rdp_buf.cpu, 0, 1024u);
  auto add_ring = [&](const char *name, uint32_t id, uint32_t dw, uint32_t nent, uint32_t shadow,
                      bool is_dst) {
    qca::DpRing &r = dp.rings[dp.ring_count++];
    r.name = name;
    r.ring_id = id;
    r.entry_dw = dw;
    r.nent = nent;
    r.shadow = shadow;
    r.is_dst = is_dst;
    assert(dma.alloc(static_cast<size_t>(dw) * nent * 4u, 4096u, 1ULL << 32, r.buf));
    std::memset(r.buf.cpu, 0, r.buf.bytes);
  };
  add_ring("TCL_DATA", qca::QcaDpTxSession::kTclRingId, 8u, 64u, 12u, false);
  add_ring("WBM2SW_TXCOMP", qca::QcaDpTxSession::kTxCompRingId, 8u, 64u, 21u, true);
  add_ring("REO_CMD", qca::QcaDpTxSession::kReoCmdRingId, 12u, 32u, 8u, false);

  WcnWmi wmi{};
  struct SentWmi {
    uint32_t id = 0;
    std::vector<uint8_t> body;
  };
  std::vector<SentWmi> wmi_cmds;
  uint32_t credits = 32u;
  qca::PostReadyContext ctx{bus, dma, dp, wmi};
  ctx.wmi_credits = [&]() -> uint32_t { return credits; };
  ctx.is_fw_crashed = []() { return false; };
  ctx.poll_ce = [](const std::function<void(uint32_t, std::span<const uint8_t>)> &) {};
  ctx.send_wmi = [&](uint32_t id, const void *body, size_t len, const char *) -> bool {
    if (credits == 0u) return false;
    --credits;
    SentWmi s{};
    s.id = id;
    const auto *b = static_cast<const uint8_t *>(body);
    s.body.assign(b, b + len);
    wmi_cmds.push_back(std::move(s));
    return true;
  };

  qca::QcaDpTxSession dptx;
  qca::DpTxConfig dcfg{};
  dcfg.encrypt_open = true;
  dcfg.use_vht80 = true;
  dcfg.peer_type = 2u; /* TDLS */
  std::string err;
  assert(dptx.init(ctx, 0u, 0u, dcfg, err));

  auto send_peer_map = [&](const std::array<uint8_t, 6> &mac, uint16_t pid, uint16_t hash) {
    uint8_t pmap[16] = {};
    p32(pmap + 0u, 0x1Eu | (0u << 8) | (static_cast<uint32_t>(pid) << 16));
    uint32_t ml = static_cast<uint32_t>(mac[0]) | (static_cast<uint32_t>(mac[1]) << 8) |
                  (static_cast<uint32_t>(mac[2]) << 16) | (static_cast<uint32_t>(mac[3]) << 24);
    uint32_t mh = static_cast<uint32_t>(mac[4]) | (static_cast<uint32_t>(mac[5]) << 8) |
                  (static_cast<uint32_t>(pid + 10u) << 16);
    p32(pmap + 4u, ml);
    p32(pmap + 8u, mh);
    p32(pmap + 12u, hash);
    dptx.on_htt_event(pmap);
  };
  auto send_peer_unmap = [&](uint16_t pid) {
    uint8_t pum[4] = {};
    p32(pum, 0x1Fu | (static_cast<uint32_t>(pid) << 16));
    dptx.on_htt_event(pum);
  };
  auto send_assoc_conf = [&](const std::array<uint8_t, 6> &mac) {
    uint8_t ac[16] = {};
    p32(ac + 0u, (0x1B2u << 16) | 12u);
    p32(ac + 4u, 0u);
    std::memcpy(ac + 8u, mac.data(), 6u);
    dptx.on_wmi_event(0x6006u, ac);
  };

  const std::array<uint8_t, 6> macA = {0x4A, 0xC8, 0xEA, 0x3B, 0xDA, 0x2C};
  const std::array<uint8_t, 6> macB = {0xBA, 0xD4, 0xB7, 0x5D, 0xE2, 0x34};
  const std::array<uint8_t, 6> macC = {0x42, 0x35, 0x8E, 0xEE, 0xD2, 0xD4};
  const std::array<uint8_t, 6> macD = {0xDE, 0x5B, 0xCE, 0x86, 0x4D, 0x94};
  const std::array<uint8_t, 6> macE = {0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33};

  /* Bring up 2 peers concurrently and verify fast batched setup + distinct AIDs. */
  bus.clock_ms = 100u;
  assert(!dptx.ensure_peer(macA, bus.clock_ms));
  assert(!dptx.ensure_peer(macB, bus.clock_ms));
  dptx.tick(ctx, bus.clock_ms, true);
  assert(wmi_cmds.size() == 2u && wmi_cmds[0].id == 0x6001u && wmi_cmds[1].id == 0x6001u);

  send_peer_map(macA, 11u, 0x15u);
  send_peer_map(macB, 12u, 0x16u);
  wmi_cmds.clear();
  credits = 32u;
  dptx.tick(ctx, bus.clock_ms, true);
  /* Fast setup batches 16 WMI cmds in a single tick instead of 1 per tick. */
  assert(wmi_cmds.size() == 16u);
  for (int t = 0; t < 3; ++t) {
    credits = 32u;
    dptx.tick(ctx, bus.clock_ms, true);
  }
  uint32_t aidA = 0u, aidB = 0u;
  for (const auto &c : wmi_cmds) {
    if (c.id == 0x6005u && c.body.size() >= 24u) {
      if (std::memcmp(c.body.data() + 4u, macA.data(), 6u) == 0) aidA = g32(c.body.data() + 20u);
      if (std::memcmp(c.body.data() + 4u, macB.data(), 6u) == 0) aidB = g32(c.body.data() + 20u);
    }
  }
  assert(aidA == 2u && aidB == 3u);

  send_assoc_conf(macA);
  send_assoc_conf(macB);
  wmi_cmds.clear();
  credits = 32u;
  /* Single tick chains WaitAssocConf -> WaitAuthorize -> Ready -> TDLS_CONNECTED for both peers. */
  dptx.tick(ctx, bus.clock_ms, true);
  assert(dptx.ready_for(macA) && dptx.ready_for(macB) && dptx.ready_peer_count() == 2u);
  assert(wmi_cmds.size() == 4u);

  /* Distinct REO queue descriptor addresses per peer in setup_rx_ba_tid. */
  wmi_cmds.clear();
  credits = 32u;
  assert(dptx.setup_rx_ba_tid(ctx, macA, 0u, 64u, 100u));
  assert(dptx.setup_rx_ba_tid(ctx, macB, 0u, 64u, 200u));
  assert(wmi_cmds.size() == 2u && wmi_cmds[0].id == 0x6013u && wmi_cmds[1].id == 0x6013u);
  const uint64_t qpaA = static_cast<uint64_t>(g32(wmi_cmds[0].body.data() + 20u)) |
                        (static_cast<uint64_t>(g32(wmi_cmds[0].body.data() + 24u)) << 32);
  const uint64_t qpaB = static_cast<uint64_t>(g32(wmi_cmds[1].body.data() + 20u)) |
                        (static_cast<uint64_t>(g32(wmi_cmds[1].body.data() + 24u)) << 32);
  assert(qpaB > qpaA && (qpaB - qpaA) == 8320u);

  /* Multi-peer zero-alloc submit + WBM completion callback via std::span. */
  std::vector<uint8_t> frA(48u, 0x5Au), frB(52u, 0xA5u);
  frA[0] = 0x08u; frA[1] = 0x00u; std::memcpy(frA.data() + 4u, macA.data(), 6u);
  frB[0] = 0x08u; frB[1] = 0x00u; std::memcpy(frB.data() + 4u, macB.data(), 6u);
  assert(dptx.submit(ctx, frA, 0u, 100u, 100u, err));
  assert(dptx.submit(ctx, frB, 1u, 100u, 100u, err));
  dptx.flush_doorbell(ctx);
  assert(dptx.stats().inflight == 2u);

  qca::DpRing *comp = dp.find_ring(qca::QcaDpTxSession::kTxCompRingId);
  assert(comp != nullptr);
  auto push_comp = [&](uint32_t msdu_id, uint32_t tqm_reason) {
    uint8_t *ent = comp->buf.cpu + static_cast<size_t>(comp->hp) * 4u;
    std::memset(ent, 0, 32u);
    p32(ent + 4u, (5u << 8) | ((msdu_id << 2) << 12));
    p32(ent + 8u, (tqm_reason << 13));
    p32(ent + 20u, 0x9435u);
    comp->hp = (comp->hp + comp->entry_dw) % (comp->entry_dw * comp->nent);
    *dp.rdp_slot(comp->ring_id) = comp->hp;
  };
  push_comp(0u, 0u); /* ACKed */
  push_comp(1u, 2u); /* NOACK */
  uint32_t cb_ack = 0u, cb_noack = 0u;
  std::vector<uint8_t> got_noack;
  const uint32_t ncomp = dptx.poll_completions(
      ctx, [&](bool acked, uint32_t, uint8_t, uint32_t, uint8_t, uint64_t,
               std::span<const uint8_t> orig) {
        if (acked) {
          ++cb_ack;
          assert(orig.size() == frA.size() && std::memcmp(orig.data(), frA.data(), frA.size()) == 0);
        } else {
          ++cb_noack;
          got_noack.assign(orig.begin(), orig.end());
        }
      });
  assert(ncomp == 2u && cb_ack == 1u && cb_noack == 1u && got_noack == frB);
  assert(dptx.stats().inflight == 0u && dptx.stats().acked == 1u && dptx.stats().noack == 1u);

  /* Fill slots 2 and 3, then verify 5th peer evicts only LRU idle peer (macA). */
  auto bring_up = [&](const std::array<uint8_t, 6> &mac, uint16_t pid) {
    assert(!dptx.ensure_peer(mac, bus.clock_ms));
    credits = 32u;
    dptx.tick(ctx, bus.clock_ms, true);
    send_peer_map(mac, pid, static_cast<uint16_t>(pid));
    for (int t = 0; t < 3; ++t) {
      credits = 32u;
      dptx.tick(ctx, bus.clock_ms, true);
    }
    send_assoc_conf(mac);
    credits = 32u;
    dptx.tick(ctx, bus.clock_ms, true);
    assert(dptx.ready_for(mac));
  };
  bus.clock_ms = 200u;
  bring_up(macC, 13u);
  bring_up(macD, 14u);
  assert(dptx.ready_peer_count() == 4u);

  /* Refresh macB/macC/macD at t=5000 so macA (last_tx=100) is LRU idle > 2s. */
  bus.clock_ms = 5000u;
  assert(dptx.ensure_peer(macB, bus.clock_ms));
  assert(dptx.ensure_peer(macC, bus.clock_ms));
  assert(dptx.ensure_peer(macD, bus.clock_ms));
  assert(!dptx.ensure_peer(macE, bus.clock_ms));
  credits = 32u;
  dptx.tick(ctx, bus.clock_ms, true);
  assert(!dptx.ready_for(macA) && dptx.ready_for(macB) && dptx.ready_for(macC) &&
         dptx.ready_for(macD) && dptx.ready_peer_count() == 3u);
  send_peer_unmap(11u);
  bring_up(macE, 15u);
  assert(dptx.ready_for(macE) && dptx.ready_peer_count() == 4u);

  /* WMI_PEER_STA_KICKOUT (0x6001) carries peer_macaddr at offset +4 (no vdev_id). */
  uint8_t kick[20] = {};
  p32(kick + 0u, (0x1B3u << 16) | 16u);
  std::memcpy(kick + 4u, macC.data(), 6u);
  p32(kick + 12u, 4u); /* reason */
  p32(kick + 16u, static_cast<uint32_t>(-128)); /* rssi */
  dptx.on_wmi_event(0x6001u, kick);
  credits = 32u;
  dptx.tick(ctx, bus.clock_ms, true);
  assert(!dptx.ready_for(macC) && dptx.ready_for(macB) && dptx.ready_for(macD) &&
         dptx.ready_for(macE) && dptx.ready_peer_count() == 3u);
  send_peer_unmap(13u);

  dptx.teardown(ctx);
  assert(dptx.ready_peer_count() == 0u);
  pass("Stage 4 DP TX multi-peer session (4 TDLS peers, fast setup, per-peer RX BA, LRU eviction, kickout)");
}

void test_serve_and_dptx_robustness() {
  auto p32 = [](uint8_t *dst, uint32_t v) { std::memcpy(dst, &v, 4u); };
  auto g16 = [](const uint8_t *src) -> uint16_t {
    uint16_t v = 0;
    std::memcpy(&v, src, 2u);
    return v;
  };

  /* 1. VDEV recovery cooldown preserves firmware fault across cooldown window. */
  {
    qca::VdevRecoveryState rec{};
    rec.reset(0u);
    uint32_t streak = 0u;
    bool is_fw = false;
    std::string why;
    rec.note_fw_fault("unsolicited WMI_VDEV_STOPPED");
    assert(rec.evaluate(1000u, streak, is_fw, why) == qca::VdevRecoveryAction::Recover);
    assert(is_fw && why == "unsolicited WMI_VDEV_STOPPED");
    rec.on_clean_rebuild(1000u, false);

    /* Second and third faults arrive during the 30s cooldown: coalesced, never dropped. */
    rec.note_fw_fault("unsolicited WMI_VDEV_STOPPED");
    assert(rec.evaluate(11000u, streak, is_fw, why) == qca::VdevRecoveryAction::None);
    rec.note_fw_fault("unsolicited WMI_VDEV_STOPPED");
    assert(rec.evaluate(30999u, streak, is_fw, why) == qca::VdevRecoveryAction::None);
    assert(rec.pending_fw_fault);
    assert(rec.evaluate(31000u, streak, is_fw, why) == qca::VdevRecoveryAction::Recover);
    assert(is_fw);
    rec.on_clean_rebuild(31000u, false);
    assert(!rec.pending_fw_fault);
    assert(rec.evaluate(62000u, streak, is_fw, why) == qca::VdevRecoveryAction::None);

    /* Normal rebuild / shutdown clears stale pending faults. */
    rec.note_fw_fault("stale");
    rec.clear_pending();
    assert(rec.evaluate(100000u, streak, is_fw, why) == qca::VdevRecoveryAction::None);
  }

  /* Shared mock DP TX harness for scenarios 2..5. */
  MockQcaBus bus;
  SimMappedHost dma;
  qca::DpRuntime dp{};
  assert(dma.alloc(1024u, 4096u, 1ULL << 32, dp.rdp_buf));
  std::memset(dp.rdp_buf.cpu, 0, 1024u);
  auto add_ring = [&](const char *name, uint32_t id, uint32_t dw, uint32_t nent, uint32_t shadow,
                      bool is_dst) {
    qca::DpRing &r = dp.rings[dp.ring_count++];
    r.name = name;
    r.ring_id = id;
    r.entry_dw = dw;
    r.nent = nent;
    r.shadow = shadow;
    r.is_dst = is_dst;
    assert(dma.alloc(static_cast<size_t>(dw) * nent * 4u, 4096u, 1ULL << 32, r.buf));
    std::memset(r.buf.cpu, 0, r.buf.bytes);
  };
  add_ring("TCL_DATA", qca::QcaDpTxSession::kTclRingId, 8u, 16u, 12u, false);
  add_ring("WBM2SW_TXCOMP", qca::QcaDpTxSession::kTxCompRingId, 8u, 64u, 21u, true);
  add_ring("REO_CMD", qca::QcaDpTxSession::kReoCmdRingId, 12u, 4u, 8u, false);

  WcnWmi wmi{};
  struct SentWmi {
    uint32_t id = 0;
    std::vector<uint8_t> body;
  };
  std::vector<SentWmi> wmi_cmds;
  uint32_t credits = 64u;
  qca::PostReadyContext ctx{bus, dma, dp, wmi};
  ctx.wmi_credits = [&]() -> uint32_t { return credits; };
  ctx.is_fw_crashed = []() { return false; };
  ctx.poll_ce = [](const std::function<void(uint32_t, std::span<const uint8_t>)> &) {};
  ctx.send_wmi = [&](uint32_t id, const void *body, size_t len, const char *) -> bool {
    if (credits == 0u) return false;
    --credits;
    SentWmi s{};
    s.id = id;
    const auto *b = static_cast<const uint8_t *>(body);
    s.body.assign(b, b + len);
    wmi_cmds.push_back(std::move(s));
    return true;
  };

  qca::QcaDpTxSession dptx;
  qca::DpTxConfig dcfg{};
  dcfg.encrypt_open = true;
  dcfg.use_vht80 = true;
  dcfg.peer_type = 2u;
  std::string err;
  assert(dptx.init(ctx, 0u, 0u, dcfg, err));

  auto send_peer_map = [&](const std::array<uint8_t, 6> &mac, uint16_t pid) {
    uint8_t pmap[16] = {};
    p32(pmap + 0u, 0x1Eu | (0u << 8) | (static_cast<uint32_t>(pid) << 16));
    uint32_t ml = static_cast<uint32_t>(mac[0]) | (static_cast<uint32_t>(mac[1]) << 8) |
                  (static_cast<uint32_t>(mac[2]) << 16) | (static_cast<uint32_t>(mac[3]) << 24);
    uint32_t mh = static_cast<uint32_t>(mac[4]) | (static_cast<uint32_t>(mac[5]) << 8) |
                  (static_cast<uint32_t>(pid + 10u) << 16);
    p32(pmap + 4u, ml);
    p32(pmap + 8u, mh);
    p32(pmap + 12u, pid);
    dptx.on_htt_event(pmap);
  };
  auto send_peer_unmap = [&](uint16_t pid) {
    uint8_t pum[4] = {};
    p32(pum, 0x1Fu | (static_cast<uint32_t>(pid) << 16));
    dptx.on_htt_event(pum);
  };
  auto send_assoc_conf = [&](const std::array<uint8_t, 6> &mac) {
    uint8_t ac[16] = {};
    p32(ac + 0u, (0x1B2u << 16) | 12u);
    p32(ac + 4u, 0u);
    std::memcpy(ac + 8u, mac.data(), 6u);
    dptx.on_wmi_event(0x6006u, ac);
  };
  auto bring_up = [&](const std::array<uint8_t, 6> &mac, uint16_t pid) {
    assert(!dptx.ensure_peer(mac, bus.clock_ms));
    credits = 64u;
    dptx.tick(ctx, bus.clock_ms, true);
    send_peer_map(mac, pid);
    for (int t = 0; t < 3; ++t) {
      credits = 64u;
      dptx.tick(ctx, bus.clock_ms, true);
    }
    send_assoc_conf(mac);
    credits = 64u;
    dptx.tick(ctx, bus.clock_ms, true);
    assert(dptx.ready_for(mac));
  };
  auto make_data_frame = [](const std::array<uint8_t, 6> &dst, size_t len) {
    std::vector<uint8_t> fr(len, 0x5Au);
    fr[0] = 0x08u;
    fr[1] = 0x00u;
    std::memcpy(fr.data() + 4u, dst.data(), 6u);
    return fr;
  };
  qca::DpRing *comp = dp.find_ring(qca::QcaDpTxSession::kTxCompRingId);
  qca::DpRing *tcl = dp.find_ring(qca::QcaDpTxSession::kTclRingId);
  qca::DpRing *reo = dp.find_ring(qca::QcaDpTxSession::kReoCmdRingId);
  assert(comp && tcl && reo);
  auto drain_tcl = [&]() { *dp.rdp_slot(tcl->ring_id) = tcl->hp; };
  auto push_comp = [&](uint32_t msdu_id, uint32_t tqm_reason) {
    uint8_t *ent = comp->buf.cpu + static_cast<size_t>(comp->hp) * 4u;
    std::memset(ent, 0, 32u);
    p32(ent + 4u, (5u << 8) | ((msdu_id << 2) << 12));
    p32(ent + 8u, (tqm_reason << 13));
    p32(ent + 20u, 0x9435u);
    comp->hp = (comp->hp + comp->entry_dw) % (comp->entry_dw * comp->nent);
    *dp.rdp_slot(comp->ring_id) = comp->hp;
  };

  const std::array<uint8_t, 6> self_mac = {0x02, 0x93, 0xA3, 0xFB, 0x7C, 0xBC};
  const std::array<uint8_t, 6> bssid = {0x00, 0x25, 0x00, 0xFF, 0x94, 0x73};
  const std::array<uint8_t, 6> macA = {0x4A, 0xC8, 0xEA, 0x3B, 0xDA, 0x2C};
  const std::array<uint8_t, 6> macB = {0xBA, 0xD4, 0xB7, 0x5D, 0xE2, 0x34};
  const std::array<uint8_t, 6> macC = {0x42, 0x35, 0x8E, 0xEE, 0xD2, 0xD4};
  const std::array<uint8_t, 6> macD = {0xDE, 0x5B, 0xCE, 0x86, 0x4D, 0x94};

  bus.clock_ms = 1000u;
  bring_up(macA, 11u);
  bring_up(macB, 12u);
  bring_up(macC, 13u);
  bring_up(macD, 14u);
  assert(dptx.ready_peer_count() == 4u);

  /* 2. Unexpected PEER_UNMAP revokes Ready (4 -> 3), stops stale submit, keeps other 3 peers
   *    transmitting, and triggers a fresh PEER_CREATE rebuild for the unmapped peer. */
  wmi_cmds.clear();
  send_peer_unmap(12u); /* macB unexpectedly unmapped by firmware */
  assert(dptx.ready_peer_count() == 3u);
  assert(!dptx.ready_for(macB));
  assert(dptx.ready_for(macA) && dptx.ready_for(macC) && dptx.ready_for(macD));
  assert(dptx.stats().peers_unexpected_unmap == 1u);
  assert(dptx.submit_ex(ctx, make_data_frame(macB, 100u), 0u, 1000u, 1000u, err) ==
         qca::DpSubmitResult::Busy);
  assert(dptx.stats().inflight == 0u);
  /* Sibling peers A, C, D keep transmitting uninterrupted. */
  assert(dptx.submit_ex(ctx, make_data_frame(macA, 100u), 0u, 1000u, 1000u, err) ==
         qca::DpSubmitResult::Ok);
  assert(dptx.submit_ex(ctx, make_data_frame(macC, 100u), 0u, 1000u, 1000u, err) ==
         qca::DpSubmitResult::Ok);
  assert(dptx.submit_ex(ctx, make_data_frame(macD, 100u), 0u, 1000u, 1000u, err) ==
         qca::DpSubmitResult::Ok);
  drain_tcl();
  push_comp(0u, 0u);
  push_comp(1u, 0u);
  push_comp(2u, 0u);
  assert(dptx.poll_completions(ctx, {}) == 3u);
  assert(dptx.stats().inflight == 0u && dptx.stats().acked == 3u);
  /* Next ensure_peer + tick emits fresh WMI_PEER_CREATE for macB and rebuilds it. */
  assert(!dptx.ensure_peer(macB, 1050u));
  credits = 64u;
  dptx.tick(ctx, 1050u, true);
  assert(!wmi_cmds.empty() && wmi_cmds[0].id == 0x6001u);
  send_peer_map(macB, 22u);
  for (int t = 0; t < 3; ++t) {
    credits = 64u;
    dptx.tick(ctx, 1060u, true);
  }
  send_assoc_conf(macB);
  credits = 64u;
  dptx.tick(ctx, 1070u, true);
  assert(dptx.ready_for(macB) && dptx.ready_peer_count() == 4u);

  /* 3. RX ADDBA negotiation: REO ring full, no WMI credits, recovery retry, timeout decline,
   *    write32 failure, pre-Ready disconnect/reconnect, and queued-response stale drop. */
  std::vector<qca::ServeQueuedTx> addba_resps;
  auto push_resp = [&](qca::ServeQueuedTx rq) { addba_resps.push_back(std::move(rq)); };
  std::array<qca::PendingRxBaEntry, 4> rxba{};
  const uint32_t reo_words = reo->entry_dw * reo->nent;
  auto make_addba_req = [&](const std::array<uint8_t, 6> &peer, uint8_t tok, uint8_t tid,
                            uint16_t ssn) {
    qca::Dot11AddbaReq r{};
    r.dst = self_mac;
    r.src = peer;
    r.bssid = bssid;
    r.dialog_token = tok;
    r.tid = tid;
    r.buf_size = 64u;
    r.start_seq = ssn;
    r.immediate = true;
    r.amsdu_supported = true;
    return r;
  };

  /* 3a. REO command ring full: must NOT send SUCCESS or WMI, then succeeds once ring drains. */
  reo->hp = (reo_words - reo->entry_dw);
  *dp.rdp_slot(reo->ring_id) = 0u; /* next_hp == 0 == tp => full */
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macA, 7u, 0u, 100u), 10000u));
  wmi_cmds.clear();
  credits = 16u;
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 10050u, push_resp) == 0u);
  assert(rxba[0].valid && !rxba[0].reo_done && !rxba[0].wmi_done);
  assert(addba_resps.empty() && wmi_cmds.empty());
  *dp.rdp_slot(reo->ring_id) = reo->hp; /* drain REO ring */
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 10100u, push_resp) == 1u);
  assert(!rxba[0].valid && addba_resps.size() == 1u);
  assert(g16(addba_resps[0].frame.data() + 27u) == 0u); /* status = SUCCESS */
  assert(addba_resps[0].require_peer == macA &&
         addba_resps[0].require_peer_gen == dptx.ready_peer_gen(macA));
  assert(wmi_cmds.size() == 1u && wmi_cmds[0].id == 0x6013u);

  /* 3b. No WMI credits: REO executes once, WMI waits for credits, retry does NOT duplicate REO. */
  addba_resps.clear();
  wmi_cmds.clear();
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  const uint32_t reo_hp0 = reo->hp;
  credits = 0u;
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macA, 8u, 1u, 200u), 11000u));
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 11050u, push_resp) == 0u);
  assert(rxba[0].valid && rxba[0].reo_done && !rxba[0].wmi_done);
  assert(reo->hp != reo_hp0 && addba_resps.empty() && wmi_cmds.empty());
  const uint32_t reo_hp1 = reo->hp;
  credits = 8u;
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 11100u, push_resp) == 1u);
  assert(!rxba[0].valid && reo->hp == reo_hp1); /* no duplicate REO cmd */
  assert(addba_resps.size() == 1u && g16(addba_resps[0].frame.data() + 27u) == 0u);
  assert(wmi_cmds.size() == 1u && wmi_cmds[0].id == 0x6013u);

  /* 3c. Persistent failure past timeout -> explicit ADDBA-RESP status=37 (DECLINED). */
  addba_resps.clear();
  credits = 0u;
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macA, 9u, 2u, 300u), 12000u));
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 13000u, push_resp) == 0u);
  assert(rxba[0].valid && addba_resps.empty());
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 14000u, push_resp) == 1u);
  assert(!rxba[0].valid && addba_resps.size() == 1u);
  assert(g16(addba_resps[0].frame.data() + 27u) == 37u); /* status = DECLINED */

  /* 3d. REO doorbell write32 failure: must NOT advance reo->hp or reo_done or reply SUCCESS. */
  addba_resps.clear();
  wmi_cmds.clear();
  credits = 16u;
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  const uint32_t reo_hp_wfail = reo->hp;
  bus.fail_next_writes = 1u;
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macA, 10u, 3u, 400u), 12500u));
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 12510u, push_resp) == 0u);
  assert(rxba[0].valid && !rxba[0].reo_done && !rxba[0].wmi_done && reo->hp == reo_hp_wfail);
  assert(addba_resps.empty() && wmi_cmds.empty());
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 12520u, push_resp) == 1u);
  assert(!rxba[0].valid && addba_resps.size() == 1u && g16(addba_resps[0].frame.data() + 27u) == 0u);

  /* 3e. Peer disconnects & rebuilds under same MAC between REO and WMI: stale negotiation
   *     bound to the old peer generation must be cancelled instead of replying SUCCESS. */
  addba_resps.clear();
  wmi_cmds.clear();
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  credits = 0u;
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macB, 11u, 4u, 500u), 12600u));
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 12610u, push_resp) == 0u);
  assert(rxba[0].valid && rxba[0].reo_done && !rxba[0].wmi_done && rxba[0].peer_gen != 0u);
  send_peer_unmap(22u); /* macB disconnects */
  bus.clock_ms = 12620u;
  bring_up(macB, 32u);  /* macB rebuilds under new peer_id & peer_gen (REO qdesc reset) */
  wmi_cmds.clear();
  credits = 16u;
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 12630u, push_resp) == 0u);
  assert(!rxba[0].valid && addba_resps.empty() && wmi_cmds.empty());

  /* 3f. Deadline checked BEFORE setup: credits returning at 2100 ms must DECLINE (37), not 0. */
  addba_resps.clear();
  wmi_cmds.clear();
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  credits = 0u;
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macA, 12u, 5u, 600u), 13001u));
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 13002u, push_resp) == 0u);
  assert(rxba[0].valid && rxba[0].reo_done && !rxba[0].wmi_done);
  credits = 16u;
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 15101u, push_resp) == 1u);
  assert(!rxba[0].valid && addba_resps.size() == 1u && g16(addba_resps[0].frame.data() + 27u) == 37u);
  assert(wmi_cmds.empty());

  /* 3g. ADDBA-REQ arrives BEFORE peer finishes connecting -> peer disconnects & reconnects:
   *     must NOT be accepted by the newer peer connection. */
  addba_resps.clear();
  wmi_cmds.clear();
  send_peer_unmap(14u); /* remove macD so it starts from Idle */
  assert(!dptx.ready_for(macD));
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macD, 13u, 0u, 700u), 13200u));
  const uint64_t pre_ready_gen = dptx.active_peer_gen(macD);
  assert(pre_ready_gen != 0u && rxba[0].valid && rxba[0].peer_gen == pre_ready_gen);
  credits = 16u;
  dptx.tick(ctx, 13200u, true);
  send_peer_map(macD, 24u);
  send_peer_unmap(24u); /* disconnects before Ready */
  bus.clock_ms = 13250u;
  bring_up(macD, 34u);  /* reconnects with a fresh peer_gen */
  assert(dptx.ready_peer_gen(macD) != pre_ready_gen);
  wmi_cmds.clear();
  credits = 16u;
  assert(qca::process_pending_rx_ba(ctx, dptx, rxba, self_mac, 13260u, push_resp) == 0u);
  assert(!rxba[0].valid && addba_resps.empty() && wmi_cmds.empty());

  /* 3h. ADDBA-RESP SUCCESS already queued in mgmt_tx_q -> peer disconnects before transmit:
   *     drain_mgmt_tx_queue MUST drop the stale response without submitting to firmware. */
  assert(dma.alloc(static_cast<size_t>(qca::DpRuntime::kNumSptPages) * 4096u, 4096u, 1ULL << 32,
                   dp.spt_buf));
  std::memset(dp.spt_buf.cpu, 0, dp.spt_buf.bytes);
  ctx.send_htt = [](const void *, size_t) { return true; };
  qca::QcaMonSession mon;
  assert(mon.setup_rx_datapath(ctx, false, false, err));
  std::deque<qca::ServeQueuedTx> mgmt_q;
  wmi_cmds.clear();
  credits = 16u;
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macD, 14u, 0u, 710u), 13300u));
  assert(qca::process_pending_rx_ba(
             ctx, dptx, rxba, self_mac, 13310u,
             [&](qca::ServeQueuedTx rq) { mgmt_q.push_front(std::move(rq)); }) == 1u);
  assert(mgmt_q.size() == 1u && mgmt_q.front().require_peer_gen == dptx.ready_peer_gen(macD));
  send_peer_unmap(34u); /* macD disconnects while ADDBA-RESP is sitting in mgmt_q */
  wmi_cmds.clear();
  bus.clock_ms = 13320u;
  uint32_t m_drop = 0u, m_stale = 0u;
  assert(qca::drain_mgmt_tx_queue(ctx, mon, &dptx, mgmt_q, 2u, m_drop, m_stale) == 0u);
  assert(m_stale == 1u && m_drop == 0u && mgmt_q.empty() && wmi_cmds.empty());

  /* 3i. Timeout DECLINED is ALSO bound to peer_gen: dropped if peer disconnects/reconnects
   *     before transmit, transmitted normally if the originating peer session is still active. */
  bus.clock_ms = 13350u;
  bring_up(macD, 35u);
  const uint64_t dec_gen1 = dptx.ready_peer_gen(macD);
  assert(dec_gen1 != 0u);
  credits = 0u;
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macD, 15u, 0u, 720u), 13400u));
  assert(qca::process_pending_rx_ba(
             ctx, dptx, rxba, self_mac, 15400u,
             [&](qca::ServeQueuedTx rq) { mgmt_q.push_front(std::move(rq)); }) == 1u);
  assert(mgmt_q.size() == 1u && g16(mgmt_q.front().frame.data() + 27u) == 37u);
  assert(mgmt_q.front().require_peer == macD && mgmt_q.front().require_peer_gen == dec_gen1 &&
         !mgmt_q.front().require_peer_ready);
  send_peer_unmap(35u);
  bus.clock_ms = 15405u;
  bring_up(macD, 36u); /* new peer session under same MAC */
  assert(dptx.ready_peer_gen(macD) != dec_gen1);
  wmi_cmds.clear();
  credits = 16u;
  m_drop = 0u;
  m_stale = 0u;
  bus.clock_ms = 15410u;
  assert(qca::drain_mgmt_tx_queue(ctx, mon, &dptx, mgmt_q, 2u, m_drop, m_stale) == 0u);
  assert(m_stale == 1u && m_drop == 0u && mgmt_q.empty() && wmi_cmds.empty());

  /* Active pre-Ready peer session timing out still delivers its DECLINED response. */
  send_peer_unmap(36u);
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macD, 16u, 0u, 725u), 15500u));
  const uint64_t pre_dec_gen = dptx.active_peer_gen(macD);
  assert(pre_dec_gen != 0u && dptx.ready_peer_gen(macD) == 0u);
  assert(qca::process_pending_rx_ba(
             ctx, dptx, rxba, self_mac, 17500u,
             [&](qca::ServeQueuedTx rq) { mgmt_q.push_front(std::move(rq)); }) == 1u);
  wmi_cmds.clear();
  credits = 16u;
  m_drop = 0u;
  m_stale = 0u;
  bus.clock_ms = 17510u;
  assert(qca::drain_mgmt_tx_queue(ctx, mon, &dptx, mgmt_q, 2u, m_drop, m_stale) == 1u);
  assert(m_stale == 0u && m_drop == 0u && mgmt_q.empty() && wmi_cmds.size() == 1u);
  /* Complete bring-up of that pre-Ready macD slot so subsequent tests have macD Ready. */
  dptx.tick(ctx, 17510u, true);
  send_peer_map(macD, 37u);
  for (int t = 0; t < 4; ++t) {
    credits = 32u;
    dptx.tick(ctx, 17510u, true);
  }
  send_assoc_conf(macD);
  credits = 32u;
  dptx.tick(ctx, 17510u, true);
  assert(dptx.ready_for(macD));

  /* 3j. ADDBA-RESP SUCCESS queued at 1999 ms, drained at 2100 ms -> dropped past 2 s deadline. */
  wmi_cmds.clear();
  credits = 16u;
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macD, 17u, 0u, 730u), 20000u));
  assert(qca::process_pending_rx_ba(
             ctx, dptx, rxba, self_mac, 21999u,
             [&](qca::ServeQueuedTx rq) { mgmt_q.push_front(std::move(rq)); }) == 1u);
  assert(mgmt_q.size() == 1u && g16(mgmt_q.front().frame.data() + 27u) == 0u &&
         mgmt_q.front().deadline_ms == 22000u);
  wmi_cmds.clear();
  m_drop = 0u;
  m_stale = 0u;
  bus.clock_ms = 22100u; /* 2100 ms after original ADDBA-REQ */
  assert(qca::drain_mgmt_tx_queue(ctx, mon, &dptx, mgmt_q, 2u, m_drop, m_stale) == 0u);
  assert(m_stale == 1u && m_drop == 0u && mgmt_q.empty() && wmi_cmds.empty());

  /* 3k. PEER_STA_KICKOUT immediately revokes peer readiness/gen BEFORE dptx.tick(), so a
   *     queued ADDBA-RESP SUCCESS is dropped on the very next turn instead of transmitted. */
  wmi_cmds.clear();
  credits = 16u;
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req(macD, 18u, 1u, 740u), 23000u));
  assert(qca::process_pending_rx_ba(
             ctx, dptx, rxba, self_mac, 23010u,
             [&](qca::ServeQueuedTx rq) { mgmt_q.push_front(std::move(rq)); }) == 1u);
  assert(mgmt_q.size() == 1u && g16(mgmt_q.front().frame.data() + 27u) == 0u);
  uint8_t kick_ev[20] = {};
  p32(kick_ev + 0u, (0x1B3u << 16) | 16u);
  std::memcpy(kick_ev + 4u, macD.data(), 6u);
  p32(kick_ev + 12u, 4u);
  p32(kick_ev + 16u, static_cast<uint32_t>(-128));
  dptx.on_wmi_event(0x6001u, kick_ev); /* kickout arrives; dptx.tick() has NOT run yet */
  assert(!dptx.ready_for(macD) && dptx.ready_peer_gen(macD) == 0u &&
         dptx.active_peer_gen(macD) == 0u);
  wmi_cmds.clear();
  m_drop = 0u;
  m_stale = 0u;
  bus.clock_ms = 23020u; /* well within 2 s deadline */
  assert(qca::drain_mgmt_tx_queue(ctx, mon, &dptx, mgmt_q, 2u, m_drop, m_stale) == 0u);
  assert(m_stale == 1u && m_drop == 0u && mgmt_q.empty() && wmi_cmds.empty());
  credits = 16u;
  dptx.tick(ctx, 23020u, true);
  send_peer_unmap(37u);

  /* 3l. Same-connection duplicate ADDBA renegotiation: old win=64 queued, then new win=16
   *     arrives and queues on same (peer, tid) -> MUST transmit ONLY new win=16 and drop
   *     superseded old win=64, without disturbing an independent TID on the same peer. */
  bus.clock_ms = 24000u;
  bring_up(macD, 38u);
  *dp.rdp_slot(reo->ring_id) = reo->hp;
  credits = 32u;
  auto make_addba_req_win = [&](const std::array<uint8_t, 6> &src, uint8_t tok, uint8_t tid,
                                uint16_t win, uint16_t ssn) {
    qca::Dot11AddbaReq r = make_addba_req(src, tok, tid, ssn);
    r.buf_size = win;
    return r;
  };
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req_win(macD, 19u, 0u, 64u, 800u),
                                       24000u));
  assert(qca::process_pending_rx_ba(
             ctx, dptx, rxba, self_mac, 24010u,
             [&](qca::ServeQueuedTx rq) { mgmt_q.push_front(std::move(rq)); }) == 1u);
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req_win(macD, 21u, 1u, 32u, 900u),
                                       24015u));
  assert(qca::process_pending_rx_ba(
             ctx, dptx, rxba, self_mac, 24020u,
             [&](qca::ServeQueuedTx rq) { mgmt_q.push_front(std::move(rq)); }) == 1u);
  /* Renegotiate tid=0 with win=16 on the exact same peer_gen before mgmt_q drains. */
  assert(qca::enqueue_rx_addba_request(dptx, rxba, make_addba_req_win(macD, 20u, 0u, 16u, 810u),
                                       24025u));
  assert(qca::process_pending_rx_ba(
             ctx, dptx, rxba, self_mac, 24030u,
             [&](qca::ServeQueuedTx rq) { mgmt_q.push_front(std::move(rq)); }) == 1u);
  assert(mgmt_q.size() == 3u); /* front: tid=0 win=16, mid: tid=1 win=32, back: stale tid=0 win=64 */
  wmi_cmds.clear();
  m_drop = 0u;
  m_stale = 0u;
  bus.clock_ms = 24040u;
  /* Drain with budget=3: sends tid=0 win=16 and tid=1 win=32, drops superseded tid=0 win=64. */
  assert(qca::drain_mgmt_tx_queue(ctx, mon, &dptx, mgmt_q, 3u, m_drop, m_stale) == 2u);
  assert(m_stale == 1u && m_drop == 0u && mgmt_q.empty() && wmi_cmds.size() == 2u);
  /* Inspect inline 802.11 payload (after WMI_MGMT_TX_SEND fixed/buf TLV headers) for tokens:
   * tok=20 (win=16) and tok=21 (tid=1 win=32) were sent, NEVER tok=19 (win=64). */
  auto find_addba_tok = [](const std::vector<uint8_t> &wmi_body) -> uint8_t {
    /* ADDBA-RESP is 33 B; look for Action(0xD0) + Cat=3 + Act=1 (ADDBA-RESP) */
    for (size_t i = 0; i + 29u < wmi_body.size(); ++i) {
      if (wmi_body[i] == 0xD0u && wmi_body[i + 24u] == 3u && wmi_body[i + 25u] == 1u) {
        return wmi_body[i + 26u];
      }
    }
    return 0xFFu;
  };
  assert(find_addba_tok(wmi_cmds[0].body) == 20u);
  assert(find_addba_tok(wmi_cmds[1].body) == 21u);
  send_peer_unmap(38u);

  /* 4. DP TX queue tri-state prevents HOL blocking on oversized frames (including force_qos)
   *    while keeping temporary TCL-ring-full frames queued until space returns. */
  std::deque<qca::ServePendingRetry> retries_q;
  std::deque<qca::ServeQueuedTx> data_q;
  drain_tcl();
  data_q.push_back({make_data_frame(macB, 2100u), {}, false, 15000u, 0u});
  data_q.push_back({make_data_frame(macC, 1500u), {}, false, 15000u, 0u});
  const qca::DpDrainCounters dc1 =
      qca::drain_dp_tx_queues(ctx, dptx, retries_q, data_q, 15000u, 128u);
  assert(dc1.rejected == 1u && dc1.data_sent == 1u && data_q.empty());
  assert(dptx.stats().sub_reject == 1u && dptx.stats().inflight == 1u);
  /* Complete slot 3 (macC) to restore inflight=0. */
  drain_tcl();
  push_comp(3u, 0u);
  assert(dptx.poll_completions(ctx, {}) == 1u && dptx.stats().inflight == 0u);

  /* Temporary Busy (TCL ring full) holds front frame and succeeds immediately once drained. */
  const uint32_t tcl_words = tcl->entry_dw * tcl->nent;
  tcl->hp = (tcl_words - tcl->entry_dw);
  *dp.rdp_slot(tcl->ring_id) = 0u; /* full */
  data_q.push_back({make_data_frame(macC, 1500u), {}, false, 16000u, 0u});
  const qca::DpDrainCounters dc_busy =
      qca::drain_dp_tx_queues(ctx, dptx, retries_q, data_q, 16000u, 128u);
  assert(dc_busy.hold_data && dc_busy.busy_holds == 1u && dc_busy.data_sent == 0u &&
         data_q.size() == 1u);
  drain_tcl();
  const qca::DpDrainCounters dc_ok =
      qca::drain_dp_tx_queues(ctx, dptx, retries_q, data_q, 16010u, 128u);
  assert(dc_ok.data_sent == 1u && data_q.empty() && dptx.stats().inflight == 1u);

  /* Verify force_qos length growth (2048 B non-QoS -> 2050 B > kSlotBytes) returns Reject. */
  {
    qca::QcaDpTxSession dptx_qos;
    qca::DpTxConfig qcfg{};
    qcfg.raw_encap = true;
    qcfg.force_qos = true;
    assert(dptx_qos.init(ctx, 0u, 0u, qcfg, err));
    assert(dptx_qos.submit_ex(ctx, make_data_frame(macC, 2048u), 0u, 16000u, 16000u, err) ==
           qca::DpSubmitResult::Reject);
    dptx_qos.teardown(ctx);
  }

  /* 5. Wait policy & stuck-inflight safety: enters bounded TimedWait when completion is held
   *    or software retry is not yet due, reports oldest inflight age, and never reuses an
   *    unreturned DMA slot when hardware does not confirm peer unmap. */
  uint32_t spins = 0u;
  for (int i = 0; i < 7; ++i) {
    const auto wd = qca::decide_serve_wait(0u, 0u, 0u, false, true, 0u, 20000u, spins);
    assert(wd.kind == qca::ServeWaitKind::BriefYield);
  }
  const auto wd_wait = qca::decide_serve_wait(0u, 0u, 0u, false, true, 0u, 20000u, spins);
  assert(wd_wait.kind == qca::ServeWaitKind::TimedWait && wd_wait.wait_ms == 1u);
  /* Future retry deadline does not busy-spin. */
  spins = 0u;
  const auto wd_future_rt = qca::decide_serve_wait(0u, 0u, 0u, false, false, 20050u, 20000u, spins);
  assert(wd_future_rt.kind == qca::ServeWaitKind::TimedWait && wd_future_rt.wait_ms == 1u);
  /* Completion held for 60 s: oldest_inflight_age_ms reflects 60000 ms.
   * 5a. With 0 WMI credits (0 PEER_DELETE sent), reset_peer MUST return false and keep
   *     the unconfirmed DMA slot (slot 4, 1500 B) busy so it cannot be reused. */
  bus.clock_ms = 76010u;
  assert(dptx.oldest_inflight_age_ms(bus.clock_ms) == 60000u);
  wmi_cmds.clear();
  credits = 0u;
  assert(!dptx.reset_peer(ctx, "no-credits-test"));
  assert(wmi_cmds.empty() && dptx.stats().inflight == 1u);

  /* 5b. Submitting a new 1200 B frame after failed reset uses a DIFFERENT slot (slot 5);
   *     a late completion for old slot 4 must confirm ONLY the old 1500 B frame, NEVER 1200 B. */
  bring_up(macC, 43u);
  drain_tcl();
  assert(dptx.submit_ex(ctx, make_data_frame(macC, 1200u), 0u, 76100u, 76100u, err) ==
         qca::DpSubmitResult::Ok);
  assert(dptx.stats().inflight == 2u);
  size_t confirmed_len = 0u;
  push_comp(4u, 0u); /* late completion for old 1500 B frame on slot 4 */
  assert(dptx.poll_completions(
             ctx, [&](bool acked, uint32_t, uint8_t, uint32_t, uint8_t, uint64_t,
                      std::span<const uint8_t> orig) {
               assert(acked);
               confirmed_len = orig.size();
             }) == 1u);
  assert(confirmed_len == 1500u && dptx.stats().inflight == 1u);

  /* 5c. Repeated reset_peer without firmware PEER_UNMAP must return false and keep the
   *     remaining busy DMA slot (slot 5, 1200 B) reserved on BOTH 1st and 2nd reset. */
  credits = 64u;
  assert(!dptx.reset_peer(ctx, "stuck-test-1"));
  assert(dptx.stats().inflight == 1u);
  assert(!dptx.reset_peer(ctx, "stuck-test-2"));
  assert(dptx.stats().inflight == 1u);

  /* 6. WMI MGMT TX path never overwrites an unconfirmed DMA buffer at 500 ms+:
   *    delay frame 0's completion, complete 63 other frames, verify 499/500/9000 ms all keep
   *    frame 0's slot reserved while all 63 other slots continue serving, and full ring fails
   *    closed until frame 0's actual completion arrives. */
  qca::QcaMonSession mon6;
  assert(mon6.setup_rx_datapath(ctx, false, false, err));
  std::vector<uint32_t> pending_mgmt_compl;
  ctx.poll_ce = [&](const std::function<void(uint32_t, std::span<const uint8_t>)> &on_wmi) {
    for (uint32_t id : pending_mgmt_compl) {
      uint8_t ev[24] = {};
      p32(ev + 0u, (0x1A7u << 16) | 20u); /* WMI_TAG_MGMT_TX_COMPL_EVENT */
      p32(ev + 4u, id);
      p32(ev + 8u, 0u); /* status = 0 */
      on_wmi(0x7006u, ev);
    }
    pending_mgmt_compl.clear();
  };
  bus.clock_ms = 100000u;
  credits = 256u;
  std::vector<uint8_t> mframe0(64u, 0xA1u);
  mframe0[0] = 0xD0u;
  uint32_t did0 = 0u;
  assert(mon6.submit_mgmt_tx_async(ctx, mframe0, 0u, err, nullptr, &did0));
  const uint32_t slot0 = did0 % qca::QcaMonSession::kMgmtSlots;
  assert(mon6.mgmt_inflight() == 1u);

  /* Submit & complete 63 frames across the remaining slots (leaving slot0 busy). */
  for (uint32_t k = 0u; k < 63u; ++k) {
    uint32_t did = 0u;
    std::vector<uint8_t> mf(64u, static_cast<uint8_t>(0x20u + k));
    mf[0] = 0xD0u;
    assert(mon6.submit_mgmt_tx_async(ctx, mf, 0u, err, nullptr, &did));
    assert((did % qca::QcaMonSession::kMgmtSlots) != slot0);
    pending_mgmt_compl.push_back(did);
  }
  mon6.poll(ctx, {});
  assert(mon6.mgmt_inflight() == 1u);

  /* Advance well past 499 ms and 500 ms (to +500 ms and +9000 ms): submit 63 more frames
   * without completing them -> every single one skips slot0 (zero DMA buffer overwrite). */
  bus.clock_ms = 100500u;
  std::vector<uint32_t> held_dids;
  for (uint32_t k = 0u; k < 63u; ++k) {
    uint32_t did = 0u;
    std::vector<uint8_t> mf(64u, static_cast<uint8_t>(0x60u + k));
    mf[0] = 0xD0u;
    assert(mon6.submit_mgmt_tx_async(ctx, mf, 0u, err, nullptr, &did));
    assert((did % qca::QcaMonSession::kMgmtSlots) != slot0);
    held_dids.push_back(did);
  }
  assert(mon6.mgmt_inflight() == qca::QcaMonSession::kMgmtSlots);
  /* All 64 slots busy even at +9000 ms -> 65th frame MUST fail closed, never overwriting slot0. */
  bus.clock_ms = 109000u;
  uint32_t did_fail = 0u;
  assert(mon6.submit_mgmt_tx_ex(ctx, mframe0, 0u, err, nullptr, &did_fail) ==
         qca::MgmtTxResult::Busy);
  assert(mon6.oldest_mgmt_inflight_age_ms(115000u) == 15000u);
  /* Once frame 0's late completion arrives, slot0 is safely freed and reusable. */
  pending_mgmt_compl.push_back(did0);
  mon6.poll(ctx, {});
  assert(mon6.mgmt_inflight() == qca::QcaMonSession::kMgmtSlots - 1u);
  uint32_t did_reused = 0u;
  assert(mon6.submit_mgmt_tx_async(ctx, mframe0, 0u, err, nullptr, &did_reused));
  assert((did_reused % qca::QcaMonSession::kMgmtSlots) == slot0 && did_reused != did0);

  /* 6b. MGMT TX ring full: drain_mgmt_tx_queue(max_send=2) preserves all 64 queued frames
   *     on Busy instead of draining/dropping the queue, while permanent Reject frames do not
   *     head-of-line block. */
  assert(mon6.mgmt_inflight() == qca::QcaMonSession::kMgmtSlots);
  std::deque<qca::ServeQueuedTx> full_q;
  full_q.push_back({}); /* empty frame -> permanent Reject */
  for (uint32_t k = 0u; k < 64u; ++k) {
    qca::ServeQueuedTx q{};
    q.frame.assign(64u, static_cast<uint8_t>(0x90u + (k & 0x3Fu)));
    q.frame[0] = 0xD0u;
    q.enqueued_ms = 109000u;
    full_q.push_back(std::move(q));
  }
  m_drop = 0u;
  m_stale = 0u;
  assert(qca::drain_mgmt_tx_queue(ctx, mon6, &dptx, full_q, 2u, m_drop, m_stale) == 0u);
  assert(m_drop == 1u && m_stale == 0u && full_q.size() == 64u);
  /* Second call while ring is still full drops zero valid frames. */
  assert(qca::drain_mgmt_tx_queue(ctx, mon6, &dptx, full_q, 2u, m_drop, m_stale) == 0u);
  assert(m_drop == 1u && full_q.size() == 64u);
  /* Once 2 slots complete, next drain sends exactly 2 frames and leaves 62 queued. */
  pending_mgmt_compl.push_back(held_dids[0]);
  pending_mgmt_compl.push_back(held_dids[1]);
  mon6.poll(ctx, {});
  assert(mon6.mgmt_inflight() == qca::QcaMonSession::kMgmtSlots - 2u);
  assert(qca::drain_mgmt_tx_queue(ctx, mon6, &dptx, full_q, 2u, m_drop, m_stale) == 2u);
  assert(full_q.size() == 62u && mon6.mgmt_inflight() == qca::QcaMonSession::kMgmtSlots);

  /* 7. VDEV rebuild reset_peer() using unified mon.poll() MUST NOT drop a WMI_MGMT_TX_COMPLETION
   *    arriving while waiting for PEER_UNMAP (preventing a false 15 s stuck-MGMT HW reset). */
  {
    qca::QcaMonSession mon_rb;
    qca::QcaDpTxSession dptx_rb;
    qca::DpTxConfig rb_cfg{};
    rb_cfg.peer_type = 2u;
    assert(mon_rb.setup_rx_datapath(ctx, false, false, err));
    assert(dptx_rb.init(ctx, 0u, 0u, rb_cfg, err));
    mon_rb.set_wmi_event_cb([&](uint32_t id, std::span<const uint8_t> body) {
      dptx_rb.on_wmi_event(id, body);
    });
    credits = 64u;
    bus.clock_ms = 200000u;
    assert(!dptx_rb.ensure_peer(macA, bus.clock_ms));
    dptx_rb.tick(ctx, bus.clock_ms, true);
    /* Map + bring up macA on dptx_rb. */
    {
      uint8_t pm[16] = {};
      p32(pm + 0u, 0x1Eu | (51u << 16));
      p32(pm + 4u, static_cast<uint32_t>(macA[0]) | (static_cast<uint32_t>(macA[1]) << 8) |
                       (static_cast<uint32_t>(macA[2]) << 16) |
                       (static_cast<uint32_t>(macA[3]) << 24));
      p32(pm + 8u, static_cast<uint32_t>(macA[4]) | (static_cast<uint32_t>(macA[5]) << 8) |
                       (51u << 16));
      p32(pm + 12u, 0x51u);
      dptx_rb.on_htt_event(pm);
      for (int t = 0; t < 4; ++t) {
        credits = 64u;
        dptx_rb.tick(ctx, bus.clock_ms, true);
      }
      uint8_t ac[16] = {};
      p32(ac + 0u, (0x1B2u << 16) | 12u);
      p32(ac + 4u, 0u);
      std::memcpy(ac + 8u, macA.data(), 6u);
      dptx_rb.on_wmi_event(0x6006u, ac);
      credits = 64u;
      dptx_rb.tick(ctx, bus.clock_ms, true);
      assert(dptx_rb.ready_for(macA));
    }

    uint32_t did_rb = 0u;
    assert(mon_rb.submit_mgmt_tx_async(ctx, mframe0, 0u, err, nullptr, &did_rb));
    assert(mon_rb.mgmt_inflight() == 1u);

    /* Firmware delivers WMI_MGMT_TX_COMPLETION and HTT PEER_UNMAP during reset_peer wait. */
    bool delivered_mid_rebuild = false;
    ctx.poll_ce = [&](const std::function<void(uint32_t, std::span<const uint8_t>)> &on_wmi) {
      if (!delivered_mid_rebuild) {
        delivered_mid_rebuild = true;
        uint8_t mev[24] = {};
        p32(mev + 0u, (0x1A7u << 16) | 20u);
        p32(mev + 4u, did_rb);
        p32(mev + 8u, 0u);
        on_wmi(0x7006u, mev);
        uint8_t um[4] = {};
        p32(um, 0x1Fu | (51u << 16));
        if (ctx.on_htt_t2h) ctx.on_htt_t2h(um);
      }
    };
    credits = 64u;
    assert(dptx_rb.reset_peer(ctx, "rebuild-mgmt-compl-test", {},
                              [&]() { mon_rb.poll(ctx, {}); }));
    assert(delivered_mid_rebuild);
    assert(mon_rb.mgmt_inflight() == 0u);
    assert(mon_rb.oldest_mgmt_inflight_age_ms(bus.clock_ms + 15000u) == 0u);
    dptx_rb.teardown(ctx, {}, [&]() { mon_rb.poll(ctx, {}); });
  }

  /* 8. MAC switch / VDEV rebuild drops stale old-MAC management frames both via
   *    reset_serve_queues_for_rebuild() and via TA == mon.vdev_mac() guard in drain_mgmt_tx_queue(). */
  {
    const std::array<uint8_t, 6> old_mac = {0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
    const std::array<uint8_t, 6> new_mac = {0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE};
    auto make_mgmt_with_ta = [&](const std::array<uint8_t, 6> &ta) {
      qca::ServeQueuedTx q{};
      q.frame.assign(44u, 0u);
      q.frame[0] = 0xD0u;
      std::memset(q.frame.data() + 4u, 0xFF, 6u);
      std::memcpy(q.frame.data() + 10u, ta.data(), 6u);
      std::memcpy(q.frame.data() + 16u, bssid.data(), 6u);
      q.enqueued_ms = 210000u;
      return q;
    };

    /* 8a. reset_serve_queues_for_rebuild clears mgmt_tx_q along with data/retry/rxba queues. */
    std::array<qca::PendingRxBaEntry, 2> rb_rxba{};
    rb_rxba[0].valid = true;
    std::deque<qca::ServeQueuedTx> rb_mgmt_q;
    rb_mgmt_q.push_back(make_mgmt_with_ta(old_mac));
    std::deque<qca::ServePendingRetry> rb_retries;
    rb_retries.push_back({});
    std::deque<qca::ServeQueuedTx> rb_data_q;
    rb_data_q.push_back(make_mgmt_with_ta(old_mac));
    qca::reset_serve_queues_for_rebuild(rb_rxba, rb_mgmt_q, rb_retries, rb_data_q);
    assert(!rb_rxba[0].valid && rb_mgmt_q.empty() && rb_retries.empty() && rb_data_q.empty());

    /* 8b. Even if an old-MAC management frame sits ahead of a new-MAC frame after VDEV MAC
     *     changes to new_mac, drain_mgmt_tx_queue submits ONLY the new-MAC frame. */
    qca::QcaMonSession mon_mac;
    assert(mon_mac.setup_rx_datapath(ctx, false, false, err));
    ctx.poll_ce = [&](const std::function<void(uint32_t, std::span<const uint8_t>)> &on_wmi) {
      uint8_t vsr[20] = {};
      p32(vsr + 0u, (0x28u << 16) | 16u); /* WMI_TAG_VDEV_START_RESPONSE_EVENT */
      p32(vsr + 4u, 0u);                  /* vdev_id */
      p32(vsr + 16u, 0u);                 /* status = 0 */
      on_wmi(0x5001u, vsr);
    };
    credits = 64u;
    assert(mon_mac.setup_vdev(ctx, 44u, qca::MonVdevType::Monitor, new_mac, bssid, false, false,
                              false, false, false, err));
    assert(mon_mac.vdev_mac() == new_mac);
    rb_mgmt_q.push_back(make_mgmt_with_ta(old_mac));
    rb_mgmt_q.push_back(make_mgmt_with_ta(new_mac));
    wmi_cmds.clear();
    m_drop = 0u;
    m_stale = 0u;
    assert(qca::drain_mgmt_tx_queue(ctx, mon_mac, nullptr, rb_mgmt_q, 2u, m_drop, m_stale) == 1u);
    assert(m_stale == 1u && m_drop == 0u && rb_mgmt_q.empty() && wmi_cmds.size() == 1u);
    /* Verify the lone transmitted frame carries new_mac (never old_mac) in 802.11 TA. */
    bool found_new_ta = false, found_old_ta = false;
    for (size_t i = 0; i + 16u <= wmi_cmds[0].body.size(); ++i) {
      if (wmi_cmds[0].body[i] == 0xD0u) {
        if (std::memcmp(wmi_cmds[0].body.data() + i + 10u, new_mac.data(), 6u) == 0)
          found_new_ta = true;
        if (std::memcmp(wmi_cmds[0].body.data() + i + 10u, old_mac.data(), 6u) == 0)
          found_old_ta = true;
      }
    }
    assert(found_new_ta && !found_old_ta);
  }

  /* 9. Low-level CE3/WMI send atomicity: CE3 ring full does NOT burn HTC credits/seq, and
   *    doorbell bus.write32 failure returns false and rolls back credits/seq/posted cleanly. */
  {
    WcnCeLayout ce_layout{};
    WcnCeMakeLayout(&ce_layout);
    qca::DmaRegion ce_arena{};
    assert(dma.alloc(ce_layout.bytes, 4096u, 1ULL << 32, ce_arena));
    WcnMappedBuffer ce_mb{ce_arena.cpu, ce_arena.pa, ce_arena.bytes};
    assert(WcnCePrepare(&ce_layout, ce_mb) == 1);

    WcnHtc htc{};
    WcnHtcReady ready{4u, 256u, 9u};
    WcnHtcStart(&htc, ready);
    htc.wmi = 2u;
    htc.endpoints[2].connected = 1u;
    htc.endpoints[2].limit = 2048u;
    htc.endpoints[2].flow = 1u;
    htc.endpoints[2].credits = 4u;
    htc.endpoints[2].sequence = 7u;

    WcnCeRing &ce3 = ce_layout.rings[5];
    const uint8_t wmi_body[16] = {1, 2, 3, 4};
    std::string serr;

    /* 9a. Force CE3_SRC ring full (posted == slots - 1, writeback == 0): repeated failures
     *     must NEVER decrement HTC WMI credits or advance sequence/posted. */
    ce3.posted = ce3.slots - 1u;
    ce3.consumer = 0u;
    p32(ce_arena.cpu + ce3.writeback, 0u);
    for (int k = 0; k < 5; ++k) {
      assert(!qca::submit_ce_wmi_cmd(htc, ce3, ce_arena.cpu, ce_arena.pa, 0x7001u, wmi_body,
                                     sizeof(wmi_body), bus, dma, &serr));
      assert(htc.endpoints[2].credits == 4u && htc.endpoints[2].sequence == 7u &&
             ce3.posted == ce3.slots - 1u);
    }

    /* 9b. Free CE3_SRC ring, then fail doorbell bus.write32: MUST return false and roll back
     *     credits, sequence, and CE3 posted index. */
    p32(ce_arena.cpu + ce3.writeback, ce3.posted * ce3.words);
    bus.fail_next_writes = 1u;
    assert(!qca::submit_ce_wmi_cmd(htc, ce3, ce_arena.cpu, ce_arena.pa, 0x7001u, wmi_body,
                                   sizeof(wmi_body), bus, dma, &serr));
    assert(htc.endpoints[2].credits == 4u && htc.endpoints[2].sequence == 7u &&
           ce3.posted == ce3.slots - 1u);

    /* 9c. Once bus.write32 succeeds, command submits cleanly with intact credit/seq state. */
    assert(qca::submit_ce_wmi_cmd(htc, ce3, ce_arena.cpu, ce_arena.pa, 0x7001u, wmi_body,
                                  sizeof(wmi_body), bus, dma, &serr));
    assert(htc.endpoints[2].credits == 3u && htc.endpoints[2].sequence == 8u && ce3.posted == 0u);
  }

  pass("Serve & DP TX robustness (cooldown fault retention, unexpected PEER_UNMAP, RX ADDBA, tri-state queue, bounded wait, rebuild/MAC-switch & CE3/WMI atomicity)");
}

void test_aligned_dma_large_page_free_and_trim_helpers() {
  /* 1. Every 2 MiB base PFN must expand to all 512 consecutive 4 KiB PFNs for
   *    FreeUserPhysicalPages (skipping zero placeholders). */
  const uintptr_t bases[3] = {0x100200u, 0u, 0xC29400u};
  std::vector<uintptr_t> expanded;
  qca::expand_large_block_pfns(bases, 3u, qca::AlignedDmaPool::kPagesPerLarge, expanded);
  assert(expanded.size() == 2u * 512u);
  assert(expanded.front() == 0x100200u);
  assert(expanded[511u] == 0x100200u + 511u);
  assert(expanded[512u] == 0xC29400u);
  assert(expanded.back() == 0xC29400u + 511u);

  /* 2. Large-RAM hosts (>= 48 GiB fresh boot) must sweep past 40 GiB to reach < 4 GiB
   *    while keeping a >= 1 GiB OS reserve. */
  const uint64_t reserve_48g = qca::compute_os_reserve_bytes(44ULL << 30, true);
  assert(reserve_48g == (1024ULL << 20));
  const size_t passes_48g = qca::compute_large_sweep_passes(44ULL << 30, reserve_48g, 512u,
                                                            qca::AlignedDmaPool::kLargeBytes);
  assert(passes_48g >= 45u && passes_48g <= 256u);
  const size_t passes_128g = qca::compute_large_sweep_passes(120ULL << 30, reserve_48g, 512u,
                                                             qca::AlignedDmaPool::kLargeBytes);
  assert(passes_128g >= 120u && passes_128g <= 256u);
  const uint64_t reserve_4g_4k = qca::compute_os_reserve_bytes(8ULL << 30, false);
  assert(reserve_4g_4k == (512ULL << 20));
  const uint64_t reserve_small = qca::compute_os_reserve_bytes(1500ULL << 20, true);
  assert(reserve_small == (256ULL << 20));

  /* 3. Contiguous unused-page run extraction for trim_unused() skips used and zeroed frames. */
  const std::vector<uintptr_t> frames = {10, 11, 12, 13, 0, 20, 21, 22, 23};
  const std::vector<uint8_t> used = {0, 1, 0, 0, 0, 0, 0, 1, 0};
  const auto runs = qca::collect_unused_page_runs(frames, used);
  assert(runs.size() == 4u);
  assert(runs[0].first == 0u && runs[0].second == 1u);
  assert(runs[1].first == 2u && runs[1].second == 2u);
  assert(runs[2].first == 5u && runs[2].second == 2u);
  assert(runs[3].first == 8u && runs[3].second == 1u);

  pass("AlignedDmaPool large-page 512-PFN expansion, large-RAM sweep sizing, and trim runs");
}

void test_concurrent_sta_and_scan() {
  auto p32 = [](uint8_t *dst, uint32_t v) { std::memcpy(dst, &v, 4u); };
  auto g32 = [](const uint8_t *src) -> uint32_t {
    uint32_t v = 0;
    std::memcpy(&v, src, 4u);
    return v;
  };

  /* 1. Frequency <-> channel + HT40 / VHT80 center frequency helpers. */
  assert(qca::freq_mhz_to_channel(2412u) == 1u);
  assert(qca::freq_mhz_to_channel(2437u) == 6u);
  assert(qca::freq_mhz_to_channel(2472u) == 13u);
  assert(qca::freq_mhz_to_channel(2484u) == 14u);
  assert(qca::freq_mhz_to_channel(5180u) == 36u);
  assert(qca::freq_mhz_to_channel(5745u) == 149u);
  assert(qca::freq_mhz_to_channel(5825u) == 165u);
  assert(qca::freq_mhz_to_channel(3000u) == 0u);
  assert(qca::ht40_center_freq_mhz(2412u) == 2422u);
  assert(qca::ht40_center_freq_mhz(2462u) == 2452u);
  assert(qca::ht40_center_freq_mhz(5180u) == 5190u);
  assert(qca::ht40_center_freq_mhz(5745u) == 5755u);
  assert(qca::vht80_center_freq_mhz(5180u) == 5210u);
  assert(qca::vht80_center_freq_mhz(5745u) == 5775u);
  assert(qca::vht80_center_freq_mhz(5825u) == 0u);

  /* 2. WMI_VDEV_INSTALL_KEY + WMI_VDEV_INSTALL_KEY_COMPLETE wire formats. */
  {
    uint8_t buf[160] = {};
    const std::array<uint8_t, 6> ap = {0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33};
    const std::array<uint8_t, 16> ptk = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16};
    const uint32_t len =
        qca::build_wmi_vdev_install_key(buf, sizeof(buf), 1u, ap, 0u, 0u, 4u, ptk, 0x123456789ABCULL);
    assert(len == 104u + 4u + 16u);
    assert((g32(buf + 0u) >> 16) == 0x60u && (g32(buf + 0u) & 0xFFFFu) == 100u);
    assert(g32(buf + 4u) == 1u);
    assert(std::memcmp(buf + 8u, ap.data(), 6u) == 0);
    assert(g32(buf + 16u) == 0u && g32(buf + 20u) == 0u && g32(buf + 24u) == 4u);
    assert(g32(buf + 28u) == 0x56789ABCu && g32(buf + 32u) == 0x00001234u);
    assert(g32(buf + 84u) == 16u);
    assert((g32(buf + 104u) >> 16) == 0x11u && (g32(buf + 104u) & 0xFFFFu) == 16u);
    assert(std::memcmp(buf + 108u, ptk.data(), 16u) == 0);

    uint8_t ev[28] = {};
    p32(ev + 0u, (0x2Au << 16) | 24u);
    p32(ev + 4u, 1u);
    std::memcpy(ev + 8u, ap.data(), 6u);
    p32(ev + 16u, 0u);
    p32(ev + 20u, 0u);
    p32(ev + 24u, 0u);
    qca::WmiInstallKeyComplete parsed{};
    assert(qca::parse_wmi_install_key_complete(ev, parsed));
    assert(parsed.vdev_id == 1u && parsed.peer_mac == ap && parsed.status == 0u);
  }

  /* 3. WMI_START_SCAN / WMI_STOP_SCAN / WMI_SCAN_EVENT wire formats. */
  {
    const uint16_t freqs[3] = {2412u, 2437u, 5745u};
    const uint8_t ssid[4] = {'T', 'e', 's', 't'};
    uint8_t buf[384] = {};
    const uint32_t len =
        qca::build_wmi_start_scan(buf, sizeof(buf), 0u, 0xA101u, 2u, freqs, ssid, 40u, 110u);
    assert(len == 160u + (4u + 12u) + (4u + 36u) + (4u + 8u) + 4u);
    assert((g32(buf + 0u) >> 16) == 0x4Du && (g32(buf + 0u) & 0xFFFFu) == 156u);
    assert(g32(buf + 4u) == 0xA101u && g32(buf + 12u) == 0u);
    assert(g32(buf + 60u) == 0x1Eu); /* BCAST_PROBE | CCK | OFDM | CHAN_STAT */
    assert(g32(buf + 68u) == 3u && g32(buf + 72u) == 1u && g32(buf + 76u) == 1u);
    assert((g32(buf + 160u) >> 16) == 0x10u && g32(buf + 164u) == 2412u);
    assert((g32(buf + 176u) >> 16) == 0x13u && g32(buf + 180u) == 4u);
    assert((g32(buf + 216u) >> 16) == 0x13u && buf[220u] == 0xFFu);
    assert((g32(buf + 228u) >> 16) == 0x11u && (g32(buf + 228u) & 0xFFFFu) == 0u);

    uint8_t stop[24] = {};
    assert(qca::build_wmi_stop_scan(stop, 0u, 0xA101u, 2u, 1u) == 24u);
    assert((g32(stop + 0u) >> 16) == 0x4Eu && g32(stop + 8u) == 0xA101u);

    uint8_t sev[28] = {};
    p32(sev + 0u, (0x24u << 16) | 24u);
    p32(sev + 4u, 0x2u); /* COMPLETED */
    p32(sev + 8u, 0u);
    p32(sev + 12u, 5745u);
    p32(sev + 16u, 2u);
    p32(sev + 20u, 0xA101u);
    p32(sev + 24u, 0u);
    qca::WmiScanEvent parsed{};
    assert(qca::parse_wmi_scan_event(sev, parsed));
    assert(parsed.event_type == 0x2u && parsed.scan_id == 0xA101u && parsed.channel_freq == 5745u);
  }

  /* 4. decode_rx_desc_frame_ex + convert_qca_rx_for_sta HW-decrypt CCMP header reconstruction. */
  {
    std::vector<uint8_t> desc(512u, 0u);
    /* Native-WiFi QoS Data payload (26 B hdr + 8 B LLC + 4 B body = 38 B). */
    const uint32_t mlen = 38u;
    p32(desc.data() + 80u, mlen);
    p32(desc.data() + 84u, 1u << 8); /* decap=1 (NATIVE_WIFI) */
    p32(desc.data() + 96u, (3u << 8) | (9u << 14) | (2u << 18)); /* VHT, MCS9, 80 MHz */
    p32(desc.data() + 108u, 5745u); /* phy_meta_data = freq */
    p32(desc.data() + 128u, 0u);    /* info13: no decrypt err */
    p32(desc.data() + 132u, 0u);    /* info14: decrypt_code=0 (OK) */
    p32(desc.data() + 164u, 0x44332211u); /* pn0 */
    p32(desc.data() + 168u, 0x00006655u); /* pn1 */
    p32(desc.data() + 180u, (6u << 2) | (0u << 15)); /* CCMP_128, tid=0 */
    p32(desc.data() + 196u, (1u << 9) | (1u << 18)); /* ENCRYPT_INFO_VALID | ENCRYPTED */
    p32(desc.data() + 200u, 1u); /* key_id = 1 */

    uint8_t *pl = desc.data() + 400u;
    pl[0] = 0x88u; pl[1] = 0x02u; /* QoS Data, FromDS (HW cleared Protected bit in NATIVE_WIFI) */
    pl[26] = 0xAAu; pl[27] = 0xAAu; pl[28] = 0x03u;
    pl[32] = 0x08u; pl[33] = 0x00u; pl[34] = 0xDEu; pl[35] = 0xADu;

    std::vector<uint8_t> rebuilt;
    qca::RxDescMeta meta{};
    assert(qca::decode_rx_desc_frame_ex(desc, true, rebuilt, meta));
    assert(meta.decap == 1u && meta.hw_decrypted && meta.encrypt_type == 6u);
    assert(meta.freq_mhz == 5745u);
    assert((meta.rate_n_flags & (1u << 26)) != 0u && (meta.rate_n_flags & 0xFu) == 9u);
    assert(meta.crypto_hdr[0] == 0x11u && meta.crypto_hdr[1] == 0x22u &&
           meta.crypto_hdr[2] == 0x00u && meta.crypto_hdr[3] == 0x60u /* ExtIV | key_id=1 */ &&
           meta.crypto_hdr[4] == 0x33u && meta.crypto_hdr[5] == 0x44u &&
           meta.crypto_hdr[6] == 0x55u && meta.crypto_hdr[7] == 0x66u);

    qca::RxFrame qrf{rebuilt, meta.freq_mhz, -52, meta.decap, qca::RxFrameSource::ReoDst,
                     meta.hw_decrypted, meta.encrypt_type, meta.peer_id, meta.rate_n_flags,
                     meta.crypto_hdr};
    std::vector<uint8_t> scratch;
    ::RxFrame srf{};
    assert(qca::convert_qca_rx_for_sta(qrf, 5745u, scratch, srf));
    assert(srf.len == rebuilt.size() + 8u);
    assert(srf.channel == 149u && srf.dbm == -52 && srf.mic_stripped);
    assert((srf.status & (kStaRxDecDone | kStaRxMicOk)) == (kStaRxDecDone | kStaRxMicOk));
    assert((srf.data[1] & 0x40u) != 0u);
    assert(std::memcmp(srf.data + 26u, meta.crypto_hdr.data(), 8u) == 0);
    assert(srf.data[34u] == 0xAAu && srf.data[42u] == 0xDEu);
  }

  /* 5. PMF management frame IV insertion + cipher mapping + BSS security string. */
  {
    std::vector<uint8_t> mgmt(28u, 0u);
    mgmt[0] = 0xD0u; mgmt[1] = 0x40u; mgmt[24] = 8u; mgmt[25] = 1u; mgmt[26] = 0xABu; mgmt[27] = 0xCDu;
    std::vector<uint8_t> out;
    assert(qca::build_pmf_mgmt_tx_frame(mgmt, 0x010203040506ULL, out));
    assert(out.size() == 36u && out[24] == 0x06u && out[25] == 0x05u && out[26] == 0x00u &&
           out[27] == 0x20u && out[28] == 0x04u && out[29] == 0x03u && out[30] == 0x02u &&
           out[31] == 0x01u && out[32] == 8u && out[35] == 0xCDu);

    uint32_t wmi_c = 0u;
    uint8_t hal_e = 0u;
    assert(qca::map_rsn_cipher_wcn7850(sta_rsn::Pairwise::Ccmp128, wmi_c, hal_e) && wmi_c == 4u && hal_e == 6u);
    assert(qca::map_rsn_cipher_wcn7850(sta_rsn::Pairwise::Gcmp128, wmi_c, hal_e) && wmi_c == 9u && hal_e == 9u);
    assert(qca::map_rsn_cipher_wcn7850(sta_rsn::Pairwise::Gcmp256, wmi_c, hal_e) && wmi_c == 9u && hal_e == 10u);
    assert(!qca::map_rsn_cipher_wcn7850(sta_rsn::Pairwise::Tkip, wmi_c, hal_e));

    const uint8_t rsn_sae_psk[] = {
        48, 24, 1, 0, 0x00, 0x0F, 0xAC, 4, 1, 0, 0x00, 0x0F, 0xAC, 4,
        2, 0, 0x00, 0x0F, 0xAC, 2, 0x00, 0x0F, 0xAC, 8, 0xC0, 0x00};
    assert(qca::format_bss_security(rsn_sae_psk, 0x0011u) == "wpa2/3-psk");
    assert(qca::format_bss_security({}, 0x0001u) == "open");
  }

  /* 6. End-to-end mock QcaStation lifecycle (join -> assoc -> PMF -> GTK-before-PTK -> TX -> BA -> leave). */
  {
    MockQcaBus bus;
    SimMappedHost dma;
    qca::DpRuntime dp{};
    assert(dma.alloc(1024u, 4096u, 1ULL << 32, dp.rdp_buf));
    std::memset(dp.rdp_buf.cpu, 0, 1024u);
    assert(dma.alloc(512u * 512u * 8u, 4096u, 1ULL << 32, dp.spt_buf));
    auto add_ring = [&](const char *name, uint32_t id, uint32_t dw, uint32_t nent, uint32_t shadow,
                        bool is_dst) {
      qca::DpRing &r = dp.rings[dp.ring_count++];
      r.name = name;
      r.ring_id = id;
      r.entry_dw = dw;
      r.nent = nent;
      r.shadow = shadow;
      r.is_dst = is_dst;
      assert(dma.alloc(static_cast<size_t>(dw) * nent * 4u, 4096u, 1ULL << 32, r.buf));
      std::memset(r.buf.cpu, 0, r.buf.bytes);
    };
    add_ring("TCL_DATA", qca::QcaDpTxSession::kTclRingId, 8u, 16u, 12u, false);
    add_ring("REO_CMD", qca::QcaDpTxSession::kReoCmdRingId, 12u, 8u, 15u, false);
    add_ring("WBM2SW_TXCOMP", qca::QcaDpTxSession::kTxCompRingId, 8u, 16u, 21u, true);

    WcnWmi wmi{};
    wmi.caps.tx_chain_mask = 3u;
    wmi.caps.rx_chain_mask = 3u;
    struct SentWmi { uint32_t id; std::vector<uint8_t> body; };
    std::vector<SentWmi> wmi_log;
    struct QueuedEv { uint32_t id; std::vector<uint8_t> body; };
    std::vector<QueuedEv> pending_evs;
    qca::QcaMonSession mon;
    qca::QcaDpTxSession dptx;

    qca::PostReadyContext ctx{
        bus, dma, dp, wmi, 1ULL << 32, 0u, {0x10, 0x20, 0x30, 0x40, 0x50, 0x60},
        nullptr,
        [](const void *, size_t) { return true; },
        [&](const std::function<void(uint32_t, std::span<const uint8_t>)> &on_wmi) {
          auto evs = std::move(pending_evs);
          pending_evs.clear();
          for (const auto &e : evs) on_wmi(e.id, e.body);
        },
        []() { return false; },
        []() { return std::string(); },
        []() { return 32u; },
        nullptr,
    };

    std::string err;
    assert(mon.setup_rx_datapath(ctx, false, false, err));
    qca::DpTxConfig dcfg{};
    dcfg.encrypt_open = true;
    assert(dptx.init(ctx, 0u, 0u, dcfg, err));

    qca::QcaStation sta(ctx, mon, dptx);
    assert(sta.init(err));
    mon.set_wmi_event_cb([&](uint32_t id, std::span<const uint8_t> body) {
      dptx.on_wmi_event(id, body);
      sta.on_wmi_event(id, body);
    });
    dptx.set_htt_fallback_cb([&](std::span<const uint8_t> body) { sta.on_htt_event(body); });
    dptx.set_sta_tx_done_cb([&](bool acked, uint32_t reason, uint32_t rate) {
      sta.on_tx_done(acked, reason, rate);
    });

    const std::array<uint8_t, 6> ap = {0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC};
    const std::array<uint8_t, 6> own = {0x10, 0x20, 0x30, 0x40, 0x50, 0x60};

    ctx.send_wmi = [&](uint32_t id, const void *body, size_t len, const char *) -> bool {
      const auto *b = static_cast<const uint8_t *>(body);
      wmi_log.push_back({id, std::vector<uint8_t>(b, b + len)});
      if (id == 0x6001u && len >= 14u && g32(b + 4u) == 1u) {
        /* Auto-reply HTT PEER_MAP2 for vdev=1. */
        uint8_t ev[16] = {};
        p32(ev + 0u, 0x1Eu | (1u << 8) | (42u << 16));
        p32(ev + 4u, static_cast<uint32_t>(ap[0]) | (static_cast<uint32_t>(ap[1]) << 8) |
                         (static_cast<uint32_t>(ap[2]) << 16) | (static_cast<uint32_t>(ap[3]) << 24));
        p32(ev + 8u, static_cast<uint32_t>(ap[4]) | (static_cast<uint32_t>(ap[5]) << 8) | (77u << 16));
        p32(ev + 12u, 0x0Au);
        if (ctx.on_htt_t2h) ctx.on_htt_t2h(ev);
      } else if (id == 0x5003u || id == 0x5004u) {
        std::vector<uint8_t> r(24u, 0u);
        p32(r.data() + 0u, (0x28u << 16) | 20u);
        p32(r.data() + 4u, 1u);
        p32(r.data() + 16u, 0u);
        pending_evs.push_back({0x5001u, std::move(r)});
      } else if (id == 0x6005u) {
        std::vector<uint8_t> r(16u, 0u);
        p32(r.data() + 0u, (0x1B2u << 16) | 12u);
        p32(r.data() + 4u, 1u);
        std::memcpy(r.data() + 8u, ap.data(), 6u);
        pending_evs.push_back({0x6006u, std::move(r)});
      } else if (id == 0x5009u) {
        std::vector<uint8_t> r(28u, 0u);
        p32(r.data() + 0u, (0x2Au << 16) | 24u);
        p32(r.data() + 4u, 1u);
        std::memcpy(r.data() + 8u, ap.data(), 6u);
        p32(r.data() + 24u, 0u);
        pending_evs.push_back({0x5003u, std::move(r)});
      } else if (id == 0x5006u) {
        std::vector<uint8_t> r(8u, 0u);
        p32(r.data() + 0u, (0x29u << 16) | 4u);
        p32(r.data() + 4u, 1u);
        pending_evs.push_back({0x5002u, std::move(r)});
      } else if (id == 0x6002u) {
        std::vector<uint8_t> r(16u, 0u);
        p32(r.data() + 0u, (0x1B4u << 16) | 12u);
        p32(r.data() + 4u, 1u);
        std::memcpy(r.data() + 8u, ap.data(), 6u);
        pending_evs.push_back({0x6007u, std::move(r)});
      } else if (id == 0x5002u) {
        std::vector<uint8_t> r(8u, 0u);
        p32(r.data() + 0u, (0x1E0u << 16) | 4u);
        p32(r.data() + 4u, 1u);
        pending_evs.push_back({0x5006u, std::move(r)});
      }
      return true;
    };

    StaParams sp{};
    std::memcpy(sp.bssid, ap.data(), 6u);
    std::memcpy(sp.addr, own.data(), 6u);
    sp.channel = 149u;
    sp.width = 20u;
    assert(sta.sta_join(sp));
    assert(sta.active() && sta.peer_id() == 42u);

    assert(sta.sta_he_capable());
    sp.ht = true;
    sp.vht = true;
    sp.mimo = true;
    sp.width = 80u;
    sp.he = true;
    sp.ap_he.cap = true;
    sp.ap_he.op = true;
    sp.ap_he.mac[0] = 0x01u;
    sp.ap_he.phy[0] = 0x04u;
    sp.ap_he.phy[1] = 0x20u;
    sp.ap_he.rx_mcs80 = 0xFFFAu;
    sp.ap_he.op_params = 0x15003FF4u;
    sta.sta_join_update(sp);
    wmi_log.clear();
    assert(sta.sta_associated(5u, 1u));
    assert(sta.associated());
    {
      bool saw_he_restart = false, saw_he_assoc = false, saw_heops_param = false;
      for (const auto &c : wmi_log) {
        if (c.id == 0x5004u && c.body.size() >= 140u) {
          /* VDEV_RESTART: he_ops at off 84, channel info (phy_mode) at off 132. */
          if (g32(c.body.data() + 84u) == 0x15003FF4u &&
              (g32(c.body.data() + 132u) & 0x3Fu) == 18u) {
            saw_he_restart = true;
          }
        } else if (c.id == 0x6005u && c.body.size() >= 320u) {
          if ((g32(c.body.data() + 24u) & 0x00000400u) != 0u &&
              g32(c.body.data() + 60u) == 18u && g32(c.body.data() + 144u) == 1u) {
            saw_he_assoc = true;
          }
        } else if (c.id == 0x5008u && c.body.size() >= 16u) {
          if (g32(c.body.data() + 8u) == 0x8003u && g32(c.body.data() + 12u) == 0x15003FF4u) {
            saw_heops_param = true;
          }
        }
      }
      assert(saw_he_restart && saw_he_assoc && saw_heops_param);
    }
    assert(sta.sta_set_mfp(true));

    /* WCN7850 quirk: GTK before PTK must be cached and installed right after PTK. */
    const uint8_t gtk[16] = {0xA0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15};
    const uint8_t ptk[16] = {0xB0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15};
    wmi_log.clear();
    assert(sta.sta_set_group_key(1u, gtk, sta_rsn::Pairwise::Ccmp128, 7u));
    assert(wmi_log.empty()); /* cached until PTK */
    assert(sta.sta_set_rsn_key(false, 0u, ptk, sta_rsn::Pairwise::Ccmp128));
    assert(wmi_log.size() == 3u && wmi_log[0].id == 0x5009u && wmi_log[1].id == 0x5009u &&
           wmi_log[2].id == 0x6004u /* PEER_AUTHORIZE after PTK+GTK */);
    assert(g32(wmi_log[0].body.data() + 20u) == 0u /* PAIRWISE first */);
    assert(g32(wmi_log[1].body.data() + 20u) == 1u /* GROUP second */);
    /* Verify TX Bank 1 was programmed for CCMP_128(6) NATIVE_WIFI. */
    const uint32_t expected_b1 = qca::compute_tx_bank_config_ex(false, 6u, false);
    assert(bus.regs[qca::QcaDpTxSession::kBankCfgAddr + 4u] == expected_b1);

    /* Data TX: clear -> Bank 0, encrypted -> Bank 1. */
    std::vector<uint8_t> dfr(40u, 0u);
    dfr[0] = 0x08u; dfr[1] = 0x01u;
    std::memcpy(dfr.data() + 4u, ap.data(), 6u);
    TxRate tr{};
    assert(sta.sta_transmit(dfr.data(), dfr.size(), tr, false) == 0);
    dfr[1] = 0x41u;
    assert(sta.sta_transmit(dfr.data(), dfr.size(), tr, true) == 0);
    assert(sta.stats().tx_data == 2u);

    /* RX Block Ack setup on TID 0. */
    assert(sta.sta_add_rx_ba(0u, 123u, 64u));
    assert(sta.stats().rx_ba_sessions == 1u);

    sta.sta_leave();
    assert(!sta.active() && !sta.associated());
    dptx.teardown(ctx);
  }

  /* 7. HBS/SBS hardware mode discovery, priority selection, and HW_MODE_TRANSITION formatting. */
  {
    /* Fallback to DBS (1) when no dual-MAC modes are advertised. */
    uint32_t cfg = 0u;
    assert(qca::pick_dual_mac_hw_mode({}, &cfg) == 1u && cfg == 1u);
    assert(qca::pick_dual_mac_hw_mode({{0u, 1u, 0u}}, &cfg) == 1u && cfg == 1u);

    /* Priority: DBS_OR_SBS(5) > DBS_SBS(4) > SBS(3) > DBS(1). */
    const std::vector<qca::HwModeCap> m_dbs = {{0u, 1u, 0u}, {1u, 3u, 1u}};
    assert(qca::pick_dual_mac_hw_mode(m_dbs, &cfg) == 1u && cfg == 1u);
    const std::vector<qca::HwModeCap> m_sbs = {{0u, 1u, 0u}, {1u, 3u, 1u}, {7u, 3u, 3u}};
    assert(qca::pick_dual_mac_hw_mode(m_sbs, &cfg) == 7u && cfg == 3u);
    const std::vector<qca::HwModeCap> m_all = {
        {0u, 1u, 0u}, {1u, 3u, 1u}, {7u, 3u, 3u}, {9u, 7u, 4u}, {0xAu, 3u, 5u}};
    assert(qca::pick_dual_mac_hw_mode(m_all, &cfg) == 0xAu && cfg == 5u);

    /* Parse WMI_SERVICE_READY_EXT (0x4009) HW_MODE_CAPABILITIES + MAC_PHY_CAPABILITIES. */
    std::vector<uint8_t> ext;
    auto push32 = [&](std::vector<uint8_t> &v, uint32_t x) {
      for (int i = 0; i < 4; ++i) v.push_back(static_cast<uint8_t>((x >> (8 * i)) & 0xFFu));
    };
    push32(ext, (0x12u << 16) | 32u); /* 1st ARRAY_STRUCT: 2 * 16 B HW_MODE_CAPABILITIES */
    push32(ext, (0x211u << 16) | 12u); push32(ext, 1u); push32(ext, 3u); push32(ext, 1u);
    push32(ext, (0x211u << 16) | 12u); push32(ext, 0xAu); push32(ext, 3u); push32(ext, 0x10000005u);
    push32(ext, (0x12u << 16) | 240u); /* 2nd ARRAY_STRUCT: 1 * 240 B MAC_PHY_CAPABILITIES */
    push32(ext, (0x210u << 16) | 236u);
    std::vector<uint8_t> mp(236u, 0u);
    p32(mp.data() + 0u, 0xAu);   /* hw_mode_id */
    p32(mp.data() + 8u, 1u);     /* phy_id */
    p32(mp.data() + 16u, 2u);    /* 5 GHz */
    p32(mp.data() + 224u, 5490u); /* low_5g */
    p32(mp.data() + 228u, 5835u); /* high_5g */
    ext.insert(ext.end(), mp.begin(), mp.end());
    std::vector<qca::HwModeCap> parsed_modes;
    std::vector<qca::MacPhyFreqCap> parsed_phys;
    qca::parse_service_ready_ext_hw_modes(ext, parsed_modes, parsed_phys);
    assert(parsed_modes.size() == 2u && parsed_modes[1].id == 0xAu && parsed_modes[1].cfg_type == 5u);
    assert(parsed_phys.size() == 1u && parsed_phys[0].hw_mode_id == 0xAu &&
           parsed_phys[0].low_5g == 5490u && parsed_phys[0].high_5g == 5835u);
    assert(qca::pick_dual_mac_hw_mode(parsed_modes, &cfg) == 0xAu && cfg == 5u);

    /* Parse WMI_SERVICE_READY_EXT2 (0x4022) 8th ARRAY_STRUCT sbs_lower_band_end_freq. */
    std::vector<uint8_t> ext2;
    for (int i = 0; i < 7; ++i) push32(ext2, (0x12u << 16) | 0u);
    push32(ext2, (0x12u << 16) | 8u);
    push32(ext2, 0xAu);
    push32(ext2, 5350u);
    uint32_t sbs_mode = 0u;
    assert(qca::parse_service_ready_ext2_sbs_freq(ext2, &sbs_mode) == 5350u && sbs_mode == 0xAu);

    /* Real WCN7850 hw_modes + mac_phys: 0x0(SINGLE 2G+5G), 0x5(DBS 2G+5G), 0x8(HBS 5G+5G). */
    const std::vector<qca::HwModeCap> m_wcn = {
        {0u, 1u, 0u}, {5u, 3u, 5u}, {8u, 3u, 8u}};
    const std::vector<qca::MacPhyFreqCap> p_wcn = {
        {0u, 0u, 3u, 88u, 0u, 0u, 0u, 0u},
        {5u, 0u, 1u, 88u, 0u, 0u, 0u, 0u},
        {5u, 1u, 2u, 88u, 0u, 0u, 0u, 0u},
        {8u, 0u, 2u, 88u, 0u, 0u, 0u, 0u},
        {8u, 1u, 2u, 88u, 0u, 0u, 0u, 0u},
    };
    assert(qca::pick_dual_mac_hw_mode(m_wcn, &cfg, p_wcn, false) == 5u && cfg == 5u);
    assert(qca::pick_dual_mac_hw_mode(m_wcn, &cfg, p_wcn, true) == 8u && cfg == 8u);
    assert(!qca::hw_mode_splits_5g_freqs(p_wcn, 8u, 0u, 5180u, 5745u));
    assert(qca::hw_mode_splits_5g_freqs(p_wcn, 8u, 5350u, 5180u, 5745u));
    assert(!qca::hw_mode_splits_5g_freqs(p_wcn, 8u, 5900u, 5180u, 5745u));
    const std::vector<qca::MacPhyFreqCap> p_split = {
        {8u, 0u, 2u, 236u, 0u, 0u, 5150u, 5350u},
        {8u, 1u, 2u, 236u, 0u, 0u, 5490u, 5895u},
    };
    assert(qca::hw_mode_splits_5g_freqs(p_split, 8u, 0u, 5180u, 5745u));
    assert(!qca::hw_mode_splits_5g_freqs(p_split, 8u, 0u, 5180u, 5240u));

    /* Format WMI_PDEV_HW_MODE_TRANSITION_EVENT (0x4011) with vdev->mac entries. */
    std::vector<uint8_t> tr;
    push32(tr, (0x207u << 16) | 12u); push32(tr, 0u); push32(tr, 0xAu); push32(tr, 2u);
    push32(tr, (0x12u << 16) | 32u);
    push32(tr, (0x208u << 16) | 12u); push32(tr, 1u); push32(tr, 0u); push32(tr, 0u);
    push32(tr, (0x208u << 16) | 12u); push32(tr, 1u); push32(tr, 1u); push32(tr, 1u);
    const std::string tstr = qca::format_hw_mode_transition_event(tr);
    assert(tstr.find("old=0x0 new=0xA entries=2") != std::string::npos);
    assert(tstr.find("p1/v0->m0,p1/v1->m1") != std::string::npos);
  }

  /* 8. 802.11ax Wi-Fi 6 (HE20/40/80) PEER_ASSOC wire layout + QcaStation HE negotiation. */
  {
    const std::array<uint8_t, 6> ap = {0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC};
    qca::StaPeerAssocSpec spec{};
    spec.is_5ghz = true;
    spec.new_assoc = true;
    spec.assoc_id = 7u;
    spec.width_mhz = 80u;
    spec.ht = true;
    spec.vht = true;
    spec.mimo_2ss = true;
    spec.he = true;
    spec.he_mac = {0x01u, 0x08u, 0x20u, 0x10u /* ampdu_exp=2 */, 0x40u, 0x00u};
    spec.he_phy = {0x04u, 0x20u /* LDPC */, 0x02u, 0u, 0u, 0u, 0x80u /* PPE */, 0x04u, 0u, 0x80u, 0u};
    spec.he_rx_mcs80 = 0xFFAAu; /* 4SS MCS0-11 AP -> clamped to 2SS 0xFFFA */
    spec.he_op_params = 0x2A003FF4u; /* BSS color 0x2A in top byte */
    /* PPE: numss_m1=1 (2SS), ru_mask=0x3 (RU0+RU1), 1st 6-bit=0x15 (bits 7..12). */
    spec.he_ppe = {0x99u, 0x0Au, 0x00u};
    spec.he_ppe_len = 3u;

    uint8_t buf[416] = {};
    const uint32_t len = qca::build_wmi_peer_assoc_sta(buf, sizeof(buf), 1u, ap, spec);
    /* 248 fixed + 12 legacy + 20 ht + 24 vht + 16 he_array (4 hdr + 12 item) + 12 (3 empty arrays) = 332 B. */
    assert(len == 332u);
    assert((g32(buf + 24u) & 0x00000400u) != 0u); /* WMI_PEER_HE */
    assert((g32(buf + 24u) & 0x04000000u) != 0u); /* WMI_PEER_80MHZ */
    assert((g32(buf + 24u) & 0x00010000u) != 0u); /* WMI_PEER_LDPC */
    assert(g32(buf + 40u) == ((1u << 22) - 1u));   /* VHT base 20 + HE ampdu_exp 2 */
    assert(g32(buf + 52u) == 2u);                  /* 2SS */
    assert(g32(buf + 60u) == 18u);                 /* MODE_11AX_HE80 */
    assert(g32(buf + 84u) == 1u && g32(buf + 88u) == 3u); /* peer_ppet numss_m1, ru_mask */
    assert((g32(buf + 92u) & 0x3Fu) == 0x15u);
    assert(g32(buf + 124u) == 0x10200801u);        /* peer_he_cap_info */
    assert(g32(buf + 128u) == 0x00003FF4u);        /* peer_he_ops (top BSS color byte masked) */
    assert(g32(buf + 132u) == 0x00022004u);        /* peer_he_cap_phy[0] */
    assert(g32(buf + 144u) == 1u);                 /* peer_he_mcs = 1 */
    assert(g32(buf + 148u) == 0x00000040u);        /* peer_he_cap_info_ext */
    /* 1st ARRAY_STRUCT starts at 248 + 12 + 20 + 24 = 304. */
    assert(g32(buf + 304u) == ((0x12u << 16) | 12u));
    assert(g32(buf + 308u) == ((0x285u << 16) | 8u)); /* WMI_TAG_HE_RATE_SET = 0x285 */
    assert(g32(buf + 312u) == 0xFFFAu && g32(buf + 316u) == 0xFFFAu);

    /* 2.4 GHz HE40 1SS without LDPC clamps MCS0-11 (2) to MCS0-9 (1) -> 0xFFFD. */
    qca::StaPeerAssocSpec spec2g{};
    spec2g.is_5ghz = false;
    spec2g.width_mhz = 40u;
    spec2g.ht = true;
    spec2g.mimo_2ss = false;
    spec2g.he = true;
    spec2g.he_rx_mcs80 = 0xFFFAu;
    const uint32_t len2g = qca::build_wmi_peer_assoc_sta(buf, sizeof(buf), 1u, ap, spec2g);
    assert(len2g == 248u + 16u + 12u + 24u + 16u + 12u);
    assert(g32(buf + 60u) == 22u); /* MODE_11AX_HE40_2G */
    assert(g32(buf + 304u) == ((0x285u << 16) | 8u));
    assert(g32(buf + 308u) == 0xFFFDu);
  }

  /* 9. 5 GHz 160 MHz (HE160/VHT160), WMI RESMGR MCC quota/latency, PDEV DYNAMIC_BW, and STA kickout. */
  {
    assert(qca::vht160_center_freq_mhz(5180u) == 5250u);
    assert(qca::vht160_center_freq_mhz(5320u) == 5250u);
    assert(qca::vht160_center_freq_mhz(5500u) == 5570u);
    assert(qca::vht160_center_freq_mhz(5640u) == 5570u);
    assert(qca::vht160_center_freq_mhz(5745u) == 0u);

    uint8_t pdev[16] = {};
    assert(qca::build_wmi_pdev_set_param(pdev, 0u, 0x0Au, 1u) == 16u);
    assert(g32(pdev + 0u) == ((0x52u << 16) | 12u) && g32(pdev + 4u) == 0u &&
           g32(pdev + 8u) == 0x0Au && g32(pdev + 12u) == 1u);

    uint8_t ocs[12] = {};
    assert(qca::build_wmi_resmgr_adaptive_ocs(ocs, 0u, true) == 12u);
    assert(g32(ocs + 0u) == ((0xCFu << 16) | 8u) && g32(ocs + 4u) == 1u && g32(ocs + 8u) == 0u);

    uint8_t qbuf[28] = {};
    assert(qca::build_wmi_resmgr_set_chan_time_quota(qbuf, 5180u, 75u, 5745u, 25u) == 28u);
    assert(g32(qbuf + 0u) == ((0xD0u << 16) | 4u) && g32(qbuf + 4u) == 2u);
    assert(g32(qbuf + 8u) == ((0x11u << 16) | 16u));
    assert(g32(qbuf + 12u) == 5180u && g32(qbuf + 16u) == 75u &&
           g32(qbuf + 20u) == 5745u && g32(qbuf + 24u) == 25u);

    uint8_t lbuf[20] = {};
    assert(qca::build_wmi_resmgr_set_chan_latency(lbuf, 5180u, 30u) == 20u);
    assert(g32(lbuf + 0u) == ((0xD1u << 16) | 4u) && g32(lbuf + 4u) == 1u);
    assert(g32(lbuf + 8u) == ((0x11u << 16) | 8u) && g32(lbuf + 12u) == 5180u &&
           g32(lbuf + 16u) == 30u);

    /* HE160 2SS PEER_ASSOC: 2 WMI_TAG_HE_RATE_SET entries + peer_bw_rxnss_override. */
    const std::array<uint8_t, 6> ap = {0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC};
    qca::StaPeerAssocSpec spec160{};
    spec160.is_5ghz = true;
    spec160.new_assoc = true;
    spec160.assoc_id = 3u;
    spec160.width_mhz = 160u;
    spec160.ht = true;
    spec160.vht = true;
    spec160.mimo_2ss = true;
    spec160.he = true;
    spec160.he_phy = {0x0Cu /* 40/80 + 160 */, 0x20u /* LDPC */, 0u, 0u, 0u, 0u, 0u, 0u, 0x0Cu, 0u, 0u};
    spec160.he_rx_mcs80 = 0xFFFAu;
    spec160.he_rx_mcs160 = 0xFFF5u; /* 2SS MCS0-9 at 160 MHz */
    uint8_t abuf[448] = {};
    const uint32_t alen = qca::build_wmi_peer_assoc_sta(abuf, sizeof(abuf), 1u, ap, spec160);
    /* 248 + 12 + 20 + 24 + (4 + 24) + 12 = 344 B. */
    assert(alen == 344u);
    assert((g32(abuf + 24u) & 0x40000000u) != 0u); /* WMI_PEER_160MHZ */
    assert(g32(abuf + 60u) == 20u);                /* MODE_11AX_HE160 */
    assert(g32(abuf + 80u) == 0x80000001u);        /* BW_NSS_MAP_ENABLE | (2SS-1) */
    assert(g32(abuf + 144u) == 2u);                /* peer_he_mcs = 2 */
    assert(g32(abuf + 304u) == ((0x12u << 16) | 24u));
    assert(g32(abuf + 308u) == ((0x285u << 16) | 8u) && g32(abuf + 312u) == 0xFFFAu);
    assert(g32(abuf + 320u) == ((0x285u << 16) | 8u) && g32(abuf + 324u) == 0xFFF5u);

    /* sta_he::our_cap_element_160 + parse_cap round-trip for 160 MHz MCS map. */
    uint8_t he160_ie[sta_he::kOurCapElement160Size] = {};
    assert(sta_he::our_cap_element_160(he160_ie, true) == sta_he::kOurCapElement160Size);
    sta_he::ApHe parsed{};
    assert(sta_he::parse_cap(he160_ie + 3u, sizeof(he160_ie) - 3u, parsed));
    assert((parsed.phy[0] & sta_he::kPhy0Width160In5) != 0u);
    assert(parsed.rx_mcs80 == 0xFFFAu && parsed.rx_mcs160 == 0xFFFAu);
  }

  pass("Concurrent Wi-Fi STA, HBS/SBS, HE80/HE160, MCC ResMgr & WMI scan");
}

void test_concurrent_sta_failure_callbacks_and_awdl_continuity() {
  auto p32 = [](uint8_t *dst, uint32_t v) { std::memcpy(dst, &v, 4u); };
  MockQcaBus bus;
  SimMappedHost dma;
  qca::DpRuntime dp{};
  assert(dma.alloc(1024u, 4096u, 1ULL << 32, dp.rdp_buf));
  std::memset(dp.rdp_buf.cpu, 0, 1024u);
  auto add_ring = [&](const char *name, uint32_t id, uint32_t dw, uint32_t nent, uint32_t shadow,
                      bool is_dst) {
    qca::DpRing &r = dp.rings[dp.ring_count++];
    r.name = name;
    r.ring_id = id;
    r.entry_dw = dw;
    r.nent = nent;
    r.shadow = shadow;
    r.is_dst = is_dst;
    assert(dma.alloc(static_cast<size_t>(dw) * nent * 4u, 4096u, 1ULL << 32, r.buf));
    std::memset(r.buf.cpu, 0, r.buf.bytes);
  };
  add_ring("TCL_DATA", qca::QcaDpTxSession::kTclRingId, 8u, 64u, 12u, false);
  add_ring("WBM2SW_TXCOMP", qca::QcaDpTxSession::kTxCompRingId, 8u, 64u, 21u, true);
  add_ring("REO_CMD", qca::QcaDpTxSession::kReoCmdRingId, 12u, 16u, 8u, false);

  WcnWmi wmi{};
  qca::PostReadyContext ctx{bus, dma, dp, wmi};
  ctx.hw_mac = {0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE};
  uint32_t credits = 64u;
  ctx.wmi_credits = [&]() -> uint32_t { return credits; };
  ctx.is_fw_crashed = []() { return false; };
  ctx.diag_suffix = []() { return std::string(); };
  ctx.poll_ce = [](const std::function<void(uint32_t, std::span<const uint8_t>)> &) {};
  ctx.send_wmi = [&](uint32_t, const void *, size_t, const char *) -> bool {
    if (credits == 0u) return false;
    --credits;
    return true;
  };

  qca::QcaMonSession mon;
  qca::QcaDpTxSession dptx;
  qca::DpTxConfig dcfg{};
  dcfg.encrypt_open = true;
  dcfg.use_vht80 = true;
  dcfg.peer_type = 2u;
  std::string err;
  assert(dptx.init(ctx, 0u, 0u, dcfg, err));

  qca::DpRing *tcl = dp.find_ring(qca::QcaDpTxSession::kTclRingId);
  qca::DpRing *comp = dp.find_ring(qca::QcaDpTxSession::kTxCompRingId);
  assert(tcl && comp);
  auto drain_tcl = [&]() { *dp.rdp_slot(tcl->ring_id) = tcl->hp; };
  auto push_comp = [&](uint32_t msdu_id, uint32_t rel_src, uint32_t tqm_reason) {
    uint8_t *ent = comp->buf.cpu + static_cast<size_t>(comp->hp) * 4u;
    std::memset(ent, 0, 32u);
    p32(ent + 4u, (5u << 8) | ((msdu_id << 2) << 12));
    p32(ent + 8u, (rel_src & 7u) | (tqm_reason << 13));
    p32(ent + 20u, 0x9435u);
    comp->hp = (comp->hp + comp->entry_dw) % (comp->entry_dw * comp->nent);
    *dp.rdp_slot(comp->ring_id) = comp->hp;
  };
  auto send_htt_peer_map = [&](uint8_t vdev_id, const std::array<uint8_t, 6> &mac, uint16_t pid) {
    uint8_t pmap[16] = {};
    p32(pmap + 0u, 0x1Eu | (static_cast<uint32_t>(vdev_id) << 8) | (static_cast<uint32_t>(pid) << 16));
    const uint32_t ml = static_cast<uint32_t>(mac[0]) | (static_cast<uint32_t>(mac[1]) << 8) |
                        (static_cast<uint32_t>(mac[2]) << 16) | (static_cast<uint32_t>(mac[3]) << 24);
    const uint32_t mh = static_cast<uint32_t>(mac[4]) | (static_cast<uint32_t>(mac[5]) << 8) |
                        (static_cast<uint32_t>(pid + 10u) << 16);
    p32(pmap + 4u, ml);
    p32(pmap + 8u, mh);
    p32(pmap + 12u, pid);
    dptx.on_htt_event(pmap);
  };
  auto send_htt_peer_unmap = [&](uint16_t pid) {
    uint8_t pum[4] = {};
    p32(pum, 0x1Fu | (static_cast<uint32_t>(pid) << 16));
    dptx.on_htt_event(pum);
  };

  /* Bring up one AWDL peer on vdev=0 so we can verify AWDL keeps running after STA failures. */
  const std::array<uint8_t, 6> awdl_peer = {0x4A, 0xC8, 0xEA, 0x3B, 0xDA, 0x2C};
  const std::array<uint8_t, 6> ap_bssid = {0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
  bus.clock_ms = 500u;
  assert(!dptx.ensure_peer(awdl_peer, bus.clock_ms));
  dptx.tick(ctx, bus.clock_ms, true);
  send_htt_peer_map(0u, awdl_peer, 11u);
  for (int t = 0; t < 3; ++t) {
    credits = 64u;
    dptx.tick(ctx, bus.clock_ms, true);
  }
  {
    uint8_t ac[16] = {};
    p32(ac + 0u, (0x1B2u << 16) | 12u);
    p32(ac + 4u, 0u);
    std::memcpy(ac + 8u, awdl_peer.data(), 6u);
    dptx.on_wmi_event(0x6006u, ac);
  }
  credits = 64u;
  dptx.tick(ctx, bus.clock_ms, true);
  assert(dptx.ready_for(awdl_peer));

  std::vector<uint8_t> sta_fr(40u, 0x33u);
  sta_fr[0] = 0x08u; sta_fr[1] = 0x01u;
  std::memcpy(sta_fr.data() + 4u, ap_bssid.data(), 6u);
  std::vector<uint8_t> awdl_fr(48u, 0x5Au);
  awdl_fr[0] = 0x08u; awdl_fr[1] = 0x00u;
  std::memcpy(awdl_fr.data() + 4u, awdl_peer.data(), 6u);

  uint32_t next_slot = 0u;
  uint32_t awdl_acked = 0u;
  uint32_t awdl_noack = 0u;
  auto submit_and_verify_awdl = [&]() {
    assert(dptx.submit_ex(ctx, awdl_fr, 0u, bus.clock_ms, bus.clock_ms, err) == qca::DpSubmitResult::Ok);
    dptx.flush_doorbell(ctx);
    drain_tcl();
    push_comp(next_slot++, 0u /* TQM */, 0u /* ACKED */);
    const uint32_t done = dptx.poll_completions(
        ctx, [&](bool acked, uint32_t, uint8_t, uint32_t, uint8_t, uint64_t,
                 std::span<const uint8_t>) {
          if (acked) ++awdl_acked;
          else ++awdl_noack;
        });
    assert(done == 1u && dptx.stats().inflight == 0u);
  };

  /* 1. Config-load failure after callbacks installed + pending STA TX: detach cleanly, ignore late
   *    STA HTT & TX completions without dereferencing reset qca_sta, and keep AWDL running. */
  {
    auto qca_sta = std::make_unique<qca::QcaStation>(ctx, mon, dptx);
    assert(qca_sta->init(err));
    qca::attach_sta_dptx_callbacks(dptx, qca_sta);
    assert(dptx.submit_vdev_frame(ctx, qca::QcaStation::kStaVdevId, qca::QcaStation::kStaOpenBankId,
                                  1u, sta_fr, bus.clock_ms, err, {}, 1u) == qca::DpSubmitResult::Ok);
    dptx.flush_doorbell(ctx);
    drain_tcl();
    const uint32_t sta_slot = next_slot++;

    std::unique_ptr<WifiStation> wifi_sta;
    StaConfig loaded{};
    bool fw_crashed = true;
    assert(!qca::start_concurrent_sta_session(
        ctx, dptx, "C:\\nonexistent_windrop_selftest_sta_missing.conf", qca_sta, wifi_sta,
        loaded, fw_crashed));
    assert(!fw_crashed && !qca_sta && !wifi_sta);

    /* Deliver late STA HTT events and late STA TX completion after qca_sta was reset. */
    send_htt_peer_map(qca::QcaStation::kStaVdevId, ap_bssid, 77u);
    send_htt_peer_unmap(77u);
    push_comp(sta_slot, 3u /* FW */, 0u /* OK */);
    assert(dptx.poll_completions(ctx, [&](bool, uint32_t, uint8_t, uint32_t, uint8_t, uint64_t,
                                          std::span<const uint8_t>) { assert(false); }) == 1u);
    assert(dptx.stats().inflight == 0u);
    submit_and_verify_awdl();
    assert(awdl_acked == 1u && awdl_noack == 0u);
  }

  /* 2. WifiStation::start() failure (valid sta.conf syntax with bad PSK hex fails inside start()
   *    before touching any TAP device): temp sta.conf is removed, callbacks detached, late STA
   *    completions are harmless, and AWDL continues running. */
  {
    char tmp_dir[MAX_PATH] = {};
    assert(GetTempPathA(MAX_PATH, tmp_dir) > 0u);
    const std::string bad_conf =
        std::string(tmp_dir) + "windrop_qca_selftest_bad_psk_" +
        std::to_string(GetCurrentProcessId()) + ".conf";
    {
      std::ofstream out(bad_conf, std::ios::binary | std::ios::trunc);
      assert(out.good());
      out << "ssid=TestNet\n"
          << "bssid=02:11:22:33:44:55\n"
          << "channel=36\n"
          << "psk=not_64_hex_digits\n";
    }

    auto qca_sta = std::make_unique<qca::QcaStation>(ctx, mon, dptx);
    assert(qca_sta->init(err));
    qca::attach_sta_dptx_callbacks(dptx, qca_sta);
    assert(dptx.submit_vdev_frame(ctx, qca::QcaStation::kStaVdevId, qca::QcaStation::kStaOpenBankId,
                                  1u, sta_fr, bus.clock_ms, err, {}, 1u) == qca::DpSubmitResult::Ok);
    dptx.flush_doorbell(ctx);
    drain_tcl();
    const uint32_t sta_slot = next_slot++;

    std::unique_ptr<WifiStation> wifi_sta;
    StaConfig loaded{};
    bool fw_crashed = true;
    assert(!qca::start_concurrent_sta_session(ctx, dptx, bad_conf, qca_sta, wifi_sta, loaded,
                                              fw_crashed));
    assert(!fw_crashed && !qca_sta && !wifi_sta);
    assert(GetFileAttributesA(bad_conf.c_str()) == INVALID_FILE_ATTRIBUTES);

    /* Deliver late STA HTT events and late STA TX completion after station-start failure. */
    send_htt_peer_map(qca::QcaStation::kStaVdevId, ap_bssid, 78u);
    send_htt_peer_unmap(78u);
    push_comp(sta_slot, 0u /* TQM */, 0u /* ACKED */);
    assert(dptx.poll_completions(ctx, [&](bool, uint32_t, uint8_t, uint32_t, uint8_t, uint64_t,
                                          std::span<const uint8_t>) { assert(false); }) == 1u);
    assert(dptx.stats().inflight == 0u);
    submit_and_verify_awdl();
    assert(awdl_acked == 2u && awdl_noack == 0u);
  }

  /* 3. Defensive invocation guard: even if qca_sta is reset directly without detaching first,
   *    attached callbacks safely no-op on late completions and AWDL continues uninterrupted. */
  {
    auto qca_sta = std::make_unique<qca::QcaStation>(ctx, mon, dptx);
    assert(qca_sta->init(err));
    qca::attach_sta_dptx_callbacks(dptx, qca_sta);
    assert(dptx.submit_vdev_frame(ctx, qca::QcaStation::kStaVdevId, qca::QcaStation::kStaOpenBankId,
                                  1u, sta_fr, bus.clock_ms, err, {}, 1u) == qca::DpSubmitResult::Ok);
    dptx.flush_doorbell(ctx);
    drain_tcl();
    const uint32_t sta_slot = next_slot++;
    qca_sta.reset();

    send_htt_peer_map(qca::QcaStation::kStaVdevId, ap_bssid, 79u);
    push_comp(sta_slot, 3u /* FW */, 0u /* OK */);
    assert(dptx.poll_completions(ctx, [&](bool, uint32_t, uint8_t, uint32_t, uint8_t, uint64_t,
                                          std::span<const uint8_t>) { assert(false); }) == 1u);
    qca::detach_sta_dptx_callbacks(dptx, qca_sta);
    submit_and_verify_awdl();
    assert(awdl_acked == 3u && awdl_noack == 0u);
  }

  /* 4. AWDL vdev=0 completions with rel_src=3 (FW) must NOT be treated as ACKed (preserve retry). */
  {
    assert(dptx.submit_ex(ctx, awdl_fr, 0u, bus.clock_ms, bus.clock_ms, err) == qca::DpSubmitResult::Ok);
    dptx.flush_doorbell(ctx);
    drain_tcl();
    push_comp(next_slot++, 3u /* FW */, 0u);
    const uint32_t done = dptx.poll_completions(
        ctx, [&](bool acked, uint32_t, uint8_t, uint32_t, uint8_t, uint64_t,
                 std::span<const uint8_t>) {
          if (acked) ++awdl_acked;
          else ++awdl_noack;
        });
    assert(done == 1u && awdl_acked == 3u && awdl_noack == 1u);
  }

  dptx.teardown(ctx);
  pass("Concurrent STA nonfatal failure callback lifetime & AWDL continuity");
}

void test_wcn7850_rx_amsdu_mcc_suspend_and_shadow_coalescing() {
  auto p32 = [](uint8_t *dst, uint32_t v) { std::memcpy(dst, &v, 4u); };
  auto p16 = [](uint8_t *dst, uint16_t v) { std::memcpy(dst, &v, 2u); };
  auto p64 = [](uint8_t *dst, uint64_t v) { std::memcpy(dst, &v, 8u); };

  MockQcaBus bus;
  SimMappedHost dma;
  qca::DpRuntime dp{};
  assert(dma.alloc(1024u, 4096u, 1ULL << 32, dp.rdp_buf));
  std::memset(dp.rdp_buf.cpu, 0, 1024u);
  assert(dma.alloc(static_cast<size_t>(qca::DpRuntime::kNumSptPages) * 4096u, 4096u, 1ULL << 32,
                   dp.spt_buf));
  std::memset(dp.spt_buf.cpu, 0, dp.spt_buf.bytes);

  auto add_ring = [&](const char *name, uint32_t id, uint32_t dw, uint32_t nent, uint32_t shadow,
                      bool is_dst) -> qca::DpRing & {
    qca::DpRing &r = dp.rings[dp.ring_count++];
    r.name = name;
    r.ring_id = id;
    r.entry_dw = dw;
    r.nent = nent;
    r.shadow = shadow;
    r.is_dst = is_dst;
    assert(dma.alloc(static_cast<size_t>(dw) * nent * 4u, 4096u, 1ULL << 32, r.buf));
    std::memset(r.buf.cpu, 0, r.buf.bytes);
    return r;
  };
  qca::DpRing &reo1 = add_ring("REO_DST1", 1u, 8u, 512u, 1u, true);
  qca::DpRing &tcl = add_ring("TCL_DATA", qca::QcaDpTxSession::kTclRingId, 8u, 64u, 12u, false);
  qca::DpRing &comp =
      add_ring("WBM2SW_TXCOMP", qca::QcaDpTxSession::kTxCompRingId, 8u, 512u, 21u, true);

  WcnWmi wmi{};
  wmi.caps.tx_chain_mask = 3u;
  wmi.caps.rx_chain_mask = 3u;
  struct PendingEv {
    uint32_t id = 0;
    std::vector<uint8_t> body;
  };
  std::vector<PendingEv> pending_evs;
  std::vector<uint32_t> sent_wmi_ids;
  const std::array<uint8_t, 6> self_mac = {0x02, 0x12, 0x34, 0x56, 0x78, 0x9A};
  const std::array<uint8_t, 6> bssid = {0x00, 0x25, 0x00, 0xFF, 0x94, 0x73};

  qca::PostReadyContext ctx{bus, dma, dp, wmi};
  ctx.wmi_credits = []() { return 32u; };
  ctx.is_fw_crashed = []() { return false; };
  ctx.send_htt = [](const void *, size_t) { return true; };
  ctx.poll_ce = [&](const std::function<void(uint32_t, std::span<const uint8_t>)> &on_wmi) {
    auto evs = std::move(pending_evs);
    pending_evs.clear();
    for (const auto &ev : evs) on_wmi(ev.id, ev.body);
  };
  ctx.send_wmi = [&](uint32_t id, const void *, size_t, const char *) -> bool {
    sent_wmi_ids.push_back(id);
    if (id == 0x5003u /* VDEV_START */) {
      std::vector<uint8_t> r(20u, 0u);
      p32(r.data() + 0u, (0x28u << 16) | 16u);
      p32(r.data() + 4u, 0u); /* vdev_id */
      p32(r.data() + 16u, 0u); /* status OK */
      pending_evs.push_back({0x5001u, std::move(r)});
    } else if (id == 0x5006u /* VDEV_STOP */) {
      std::vector<uint8_t> r(8u, 0u);
      p32(r.data() + 0u, (0x29u << 16) | 4u);
      p32(r.data() + 4u, 0u); /* vdev_id */
      pending_evs.push_back({0x5002u, std::move(r)});
    } else if (id == 0x6005u /* PEER_ASSOC */) {
      std::vector<uint8_t> r(16u, 0u);
      p32(r.data() + 0u, (0x1B2u << 16) | 12u);
      p32(r.data() + 4u, 0u);
      std::memcpy(r.data() + 8u, bssid.data(), 6u);
      pending_evs.push_back({0x6006u, std::move(r)});
    }
    return true;
  };

  /* 1. Hardware RX A-MSDU first_msdu -> last_msdu metadata propagation + flush_rx_shadow. */
  qca::QcaMonSession mon;
  std::string err;
  assert(mon.setup_rx_datapath(ctx, false, false, err));
  assert(mon.setup_vdev(ctx, 149u, qca::MonVdevType::Sta, self_mac, bssid, false, false, false,
                        true, false, err, {}, 1u, true, true, true, true, 100u));

  auto build_rx_buf = [&](uint32_t buf_idx, bool first, bool last, bool encrypted,
                          uint32_t pn0, uint16_t peer_id, uint16_t freq, uint8_t tag_byte) {
    /* Resolve buffer CPU address from SPT page kRxSptFirstPage=256. */
    const uint32_t page = 256u + (buf_idx / 512u);
    const uint32_t slot = buf_idx % 512u;
    const uint64_t pa =
        *reinterpret_cast<const uint64_t *>(dp.spt_buf.cpu + static_cast<size_t>(page) * 4096u +
                                            static_cast<size_t>(slot) * 8u);
    uint8_t *buf = dma.map_pa(pa, 2048u);
    assert(buf != nullptr);
    std::memset(buf, 0, 2048u);
    constexpr uint32_t kFrameLen = 40u;
    p16(buf + 50u, first ? static_cast<uint16_t>(1u << 12) : 0u);
    p32(buf + 80u, kFrameLen);
    p32(buf + 84u, 1u << 8); /* decap = NATIVE_WIFI */
    if (first && encrypted) {
      p32(buf + 96u, (4u << 8) | (10u << 14) | (3u << 18)); /* HE MCS10 160MHz */
      p32(buf + 108u, freq);
      p32(buf + 128u, 1u << 24); /* ENCRYPT_REQUIRED */
      p32(buf + 132u, 0u);       /* DECRYPT_STATUS_CODE_OK */
      p32(buf + 164u, pn0);
      p32(buf + 180u, (6u << 2) | (0u << 15)); /* CCMP128 */
      p16(buf + 194u, peer_id);
      p32(buf + 196u, (1u << 9) | (1u << 18)); /* enc_valid | was_encrypted */
    } else if (!first) {
      /* Real WCN7850 continuation subframe layout: mpdu_start zeroed, info13=0x02100000. */
      p32(buf + 128u, 0x02100000u);
      p32(buf + 132u, 0u);
    }
    uint8_t *dot11 = buf + 400u; /* kHalRxDescBytes */
    dot11[0] = 0x88u; /* QoS Data */
    dot11[1] = encrypted ? 0x42u : 0x02u; /* FromDS (+ Protected) */
    std::memcpy(dot11 + 4u, self_mac.data(), 6u);
    std::memcpy(dot11 + 10u, bssid.data(), 6u);
    std::memcpy(dot11 + 16u, bssid.data(), 6u);
    dot11[24] = 0x80u; /* A-MSDU bit should be cleared by decoder */
    dot11[26] = tag_byte;

    uint8_t *ent = reo1.buf.cpu + static_cast<size_t>(reo1.hp) * 4u;
    std::memset(ent, 0, 32u);
    const uint32_t cookie = (page << 9) | slot;
    p32(ent + 4u, cookie << 12);
    p32(ent + 16u, (first ? 1u : 0u) | (last ? 2u : 0u));
    p64(ent + 20u, pa);
    p32(ent + 28u, (1u << 1)); /* push_reason = 1 (ROUTING_INSTRUCTION) */
    reo1.hp = (reo1.hp + reo1.entry_dw) % (reo1.entry_dw * reo1.nent);
    *dp.rdp_slot(reo1.ring_id) = reo1.hp;
  };

  build_rx_buf(0u, true, false, true, 0x04030201u, 42u, 5180u, 0xAAu);
  build_rx_buf(1u, false, true, true, 0u, 0u, 0u, 0xBBu);
  build_rx_buf(2u, true, true, false, 0u, 0u, 0u, 0xCCu);

  struct GotRx {
    bool hw_dec = false;
    uint8_t enc = 0;
    uint16_t peer_id = 0;
    uint16_t freq = 0;
    uint32_t rate = 0;
    std::array<uint8_t, 8> hdr{};
    uint8_t tag = 0;
    uint8_t qos0 = 0;
  };
  std::vector<GotRx> rx_seen;
  const uint32_t reo1_shadow_addr = qca::DpRuntime::kHalShadowBase + 4u * reo1.shadow;
  bus.regs.erase(reo1_shadow_addr);
  bus.clock_ms = 100u; /* Same ms as initial flush -> coalesced below 64-entry threshold. */
  mon.poll(ctx, [&](const qca::RxFrame &rf) {
    GotRx g{};
    g.hw_dec = rf.hw_decrypted;
    g.enc = rf.encrypt_type;
    g.peer_id = rf.peer_id;
    g.freq = rf.freq_mhz;
    g.rate = rf.rate_n_flags;
    g.hdr = rf.crypto_hdr;
    g.tag = rf.dot11[26];
    g.qos0 = rf.dot11[24];
    rx_seen.push_back(g);
  });
  assert(rx_seen.size() == 3u);
  /* Subframe 0 (first) and Subframe 1 (continuation) carry identical MPDU crypto/rate metadata. */
  assert(rx_seen[0].hw_dec && rx_seen[0].enc == 6u && rx_seen[0].peer_id == 42u &&
         rx_seen[0].freq == 5180u && rx_seen[0].rate != 0u && rx_seen[0].tag == 0xAAu &&
         (rx_seen[0].qos0 & 0x80u) == 0u);
  assert(rx_seen[1].hw_dec && rx_seen[1].enc == 6u && rx_seen[1].peer_id == 42u &&
         rx_seen[1].freq == 5180u && rx_seen[1].rate == rx_seen[0].rate &&
         rx_seen[1].hdr == rx_seen[0].hdr && rx_seen[1].tag == 0xBBu);
  /* Subframe 2 (fresh unencrypted single-MSDU) must NOT inherit stale A-MSDU state. */
  assert(!rx_seen[2].hw_dec && rx_seen[2].enc == 7u && rx_seen[2].tag == 0xCCu);
  /* flush_rx_shadow writes the exact coalesced REO_DST1 TP shadow register. */
  mon.flush_rx_shadow(ctx);
  assert(bus.regs.count(reo1_shadow_addr) == 1u && bus.regs[reo1_shadow_addr] == reo1.tp &&
         reo1.tp == 3u * reo1.entry_dw);

  /* 2. Dynamic Burst MCC suspend_vdev / resume_vdev WMI sequence & fault-free state transitions. */
  sent_wmi_ids.clear();
  assert(!mon.vdev_suspended());
  assert(mon.suspend_vdev(ctx, {}));
  assert(mon.vdev_suspended());
  assert(sent_wmi_ids.size() == 2u && sent_wmi_ids[0] == 0x5007u /* VDEV_DOWN */ &&
         sent_wmi_ids[1] == 0x5006u /* VDEV_STOP */);
  std::string fault_reason;
  assert(!mon.consume_vdev_fault(fault_reason));

  sent_wmi_ids.clear();
  assert(mon.resume_vdev(ctx, {}));
  assert(!mon.vdev_suspended());
  assert(sent_wmi_ids.size() >= 15u && sent_wmi_ids[0] == 0x5003u /* VDEV_START */ &&
         sent_wmi_ids[1] == 0x6005u /* PEER_ASSOC */ &&
         sent_wmi_ids[2] == 0x5005u /* VDEV_UP */);
  auto has_wmi = [&](uint32_t id) {
    return std::find(sent_wmi_ids.begin(), sent_wmi_ids.end(), id) != sent_wmi_ids.end();
  };
  assert(has_wmi(0x500Du) /* VDEV_SET_WMM_PARAMS */ &&
         has_wmi(0x5019u) /* VDEV_SET_CUSTOM_AGGR_SIZE */ &&
         has_wmi(0x20001u) /* TDLS_SET_STATE */);
  assert(!mon.consume_vdev_fault(fault_reason));

  /* Verify 2-channel RESMGR latency builder & 3-tier MCC priority helper. */
  {
    uint8_t lat2[28] = {};
    assert(qca::build_wmi_resmgr_set_chan_latency2(lat2, 5180u, 100u, 5745u, 30u) == 28u);
    uint32_t nch = 0u, f1 = 0u, l1 = 0u, f2 = 0u, l2 = 0u;
    std::memcpy(&nch, lat2 + 4u, 4u);
    std::memcpy(&f1, lat2 + 12u, 4u);
    std::memcpy(&l1, lat2 + 16u, 4u);
    std::memcpy(&f2, lat2 + 20u, 4u);
    std::memcpy(&l2, lat2 + 24u, 4u);
    assert(nch == 2u && f1 == 5180u && l1 == 100u && f2 == 5745u && l2 == 30u);
  }

  /* 3. DP TX sta_tx_room_slots 512-slot cap and coalesced WBM2SW_TXCOMP shadow flush. */
  qca::QcaDpTxSession dptx;
  qca::DpTxConfig dcfg{};
  dcfg.encrypt_open = true;
  assert(dptx.init(ctx, 0u, 0u, dcfg, err));
  assert(dptx.sta_tx_room_slots() == 512u);

  std::vector<uint8_t> sta_fr(40u, 0x22u);
  sta_fr[0] = 0x08u;
  sta_fr[1] = 0x01u;
  assert(dptx.submit_vdev_frame(ctx, 1u, 1u, 0x10u, sta_fr, bus.clock_ms, err, {}, 1u) ==
         qca::DpSubmitResult::Ok);
  assert(dptx.sta_tx_room_slots() == 511u);
  dptx.flush_doorbell(ctx, true);
  *dp.rdp_slot(tcl.ring_id) = tcl.hp;

  /* Complete slot 0 at t=0 (same ms as initial _comp_tp_flush_ms=0): held until flush_comp_shadow. */
  bus.clock_ms = 0u;
  const uint32_t comp_shadow_addr = qca::DpRuntime::kHalShadowBase + 4u * comp.shadow;
  bus.regs.erase(comp_shadow_addr);
  {
    uint8_t *ent = comp.buf.cpu + static_cast<size_t>(comp.hp) * 4u;
    std::memset(ent, 0, 32u);
    p32(ent + 4u, (5u << 8) | ((0u << 2) << 12));
    p32(ent + 8u, 0u);
    comp.hp = (comp.hp + comp.entry_dw) % (comp.entry_dw * comp.nent);
    *dp.rdp_slot(comp.ring_id) = comp.hp;
  }
  assert(dptx.poll_completions(ctx, {}) == 1u);
  assert(dptx.sta_tx_room_slots() == 512u);
  assert(bus.regs.count(comp_shadow_addr) == 0u); /* coalesced, not yet written */
  dptx.flush_comp_shadow(ctx);
  assert(bus.regs.count(comp_shadow_addr) == 1u && bus.regs[comp_shadow_addr] == comp.tp);

  dptx.teardown(ctx);
  mon.teardown(ctx);
  pass("WCN7850 RX A-MSDU propagation, MCC vdev suspend/resume & coalesced shadow flush");
}

void test_burst_mcc_peeks_watchdog_and_peer_bw_fallback() {
  auto p32 = [](uint8_t *dst, uint32_t v) { std::memcpy(dst, &v, 4u); };
  auto g32 = [](const uint8_t *src) -> uint32_t {
    uint32_t v = 0;
    std::memcpy(&v, src, 4u);
    return v;
  };

  /* 1. Sustained burst covering TWO periodic peeks with ZERO unicast traffic:
   *    - resume does NOT advance last_psf_tx_ms without a real send;
   *    - at least one discovery PSF leaves during BOTH peek #1 and peek #2;
   *    - multicast DataAwdl (mDNS) is blocked while suspended and allowed while awake;
   *    - peer Action frame during a peek extends the window once. */
  {
    qca::BurstMccPolicy pol{};
    uint32_t psf_sent_peek1 = 0u;
    uint32_t psf_sent_peek2 = 0u;
    bool vdev_susp = true;
    pol.on_suspend(1000u);

    /* Simulate 100 ms ticks across 36 s of continuous heavy Wi-Fi download with NO unicast AWDL. */
    uint32_t peeks_seen = 0u;
    for (uint64_t t = 1100u; t <= 36000u; t += 100u) {
      if (vdev_susp && pol.should_peek(t, 0u)) {
        const uint64_t dur = pol.on_resume(t, true);
        assert(dur == qca::BurstMccPolicy::kPeekIntervalMs);
        /* Peek #1 must NOT have pre-advanced last_psf_tx_ms. */
        if (peeks_seen == 0u) assert(pol.last_psf_tx_ms == 0u);
        vdev_susp = false;
        ++peeks_seen;
      } else if (!vdev_susp && pol.can_suspend(t)) {
        pol.on_suspend(t);
        vdev_susp = true;
      }
      /* Simulated awdld broadcast PSF every 100 ms + multicast mDNS every 500 ms. */
      const bool pace_psf = pol.should_pace_bcast_tx(true, vdev_susp, true, true, false, false, t);
      if (!pace_psf) {
        pol.note_psf_sent(t);
        if (peeks_seen == 1u) ++psf_sent_peek1;
        else if (peeks_seen == 2u) ++psf_sent_peek2;
      }
      if ((t % 500u) == 0u) {
        const bool pace_mdns =
            pol.should_pace_bcast_tx(false, vdev_susp, true, true, false, false, t);
        assert(pace_mdns == vdev_susp);
      }
    }
    assert(peeks_seen == 2u);
    assert(psf_sent_peek1 >= 3u && psf_sent_peek2 >= 3u);
    assert(pol.last_psf_tx_ms > 31500u);

    /* Even if a PSF was sent 100 ms right before suspend, peek still allows first discovery PSF,
     * and peer Action during peek extends resume_until_ms once. */
    qca::BurstMccPolicy pol2{};
    pol2.note_psf_sent(5000u);
    pol2.on_suspend(5100u);
    assert(!pol2.should_peek(20000u, 0u));
    assert(pol2.should_peek(20100u, 0u));
    assert(pol2.on_resume(20100u, true) == 15000u);
    assert(pol2.last_psf_tx_ms == 5000u);
    assert(!pol2.should_pace_bcast_tx(true, false, true, true, false, false, 20120u));
    pol2.note_psf_sent(20120u);
    assert(pol2.should_pace_bcast_tx(true, false, true, true, false, false, 20300u));
    assert(!pol2.should_pace_bcast_tx(true, false, true, true, false, false, 20650u));
    const uint64_t before_ext = pol2.resume_until_ms;
    assert(!pol2.peek_discovery_active(21000u));
    pol2.note_peek_peer_action(21000u);
    assert(pol2.resume_until_ms == 25500u && pol2.resume_until_ms > before_ext);
    assert(pol2.peek_discovery_active(25000u));
    assert(!pol2.peek_discovery_active(25500u));
    pol2.note_peek_peer_action(22500u);
    assert(pol2.resume_until_ms == 25500u); /* extended at most once per peek */
  }

  /* 2. RX watchdog excludes intentional suspension WITHOUT dropping pending firmware faults. */
  {
    /* 2a. Outstanding dp_noack_streak=8 across a 15 s intentional suspend must NOT false-trip. */
    qca::VdevRecoveryState rec{};
    rec.reset(1000u);
    uint32_t streak = 0u;
    rec.note_rx(10u, 1000u, streak);
    streak = qca::VdevRecoveryState::kDeafNoAckStreak;
    /* 1 s active deafness (1000..2000), then 15 s suspended (2000..17000). */
    rec.note_suspended_interval(15000u);
    bool is_fw = false;
    std::string why;
    assert(rec.evaluate(17000u, streak, is_fw, why) == qca::VdevRecoveryAction::None);
    /* After 7 s more of real active deafness (total 8 s active), Recover fires normally. */
    assert(rec.evaluate(23999u, streak, is_fw, why) == qca::VdevRecoveryAction::None);
    assert(rec.evaluate(24000u, streak, is_fw, why) == qca::VdevRecoveryAction::Recover && !is_fw);

    /* 2b. Prior deaf recovery (recover_without_rx=1) across 35 s suspend must NOT false FatalDeaf. */
    rec.on_clean_rebuild(24000u, true);
    assert(rec.recover_without_rx == 1u);
    rec.note_suspended_interval(35000u);
    assert(rec.evaluate(60000u, 0u, is_fw, why) == qca::VdevRecoveryAction::None);
    /* After 30 s of real active post-recovery silence, FatalDeaf still triggers. */
    assert(rec.evaluate(89000u, 0u, is_fw, why) == qca::VdevRecoveryAction::FatalDeaf);

    /* 2c. Pending firmware fault is NEVER dropped by note_suspended_interval(). */
    qca::VdevRecoveryState rec_fw{};
    rec_fw.reset(0u);
    rec_fw.note_fw_fault("unsolicited WMI_VDEV_STOPPED");
    rec_fw.note_suspended_interval(20000u);
    assert(rec_fw.pending_fw_fault);
    assert(rec_fw.evaluate(20000u, 0u, is_fw, why) == qca::VdevRecoveryAction::Recover && is_fw);
  }

  /* 3. Peer bandwidth & MCS maps derived from effective started VDEV mode across
   *    (3a) rejected VDEV_RESTART, (3b) 160->80 fallback, and (3c) ch 149 (no 160 MHz center). */
  auto run_sta_assoc_scenario = [&](uint8_t channel, uint32_t reject_mode_mask,
                                    uint32_t &started_mode_out, uint16_t &started_cf1_out,
                                    std::vector<uint8_t> &peer_assoc_out,
                                    bool send_pmf_assoc_req = false,
                                    uint32_t *peer_assoc_cnt_out = nullptr) {
    MockQcaBus bus;
    SimMappedHost dma;
    qca::DpRuntime dp{};
    assert(dma.alloc(1024u, 4096u, 1ULL << 32, dp.rdp_buf));
    std::memset(dp.rdp_buf.cpu, 0, 1024u);
    assert(dma.alloc(static_cast<size_t>(qca::DpRuntime::kNumSptPages) * 4096u, 4096u, 1ULL << 32,
                     dp.spt_buf));
    std::memset(dp.spt_buf.cpu, 0, dp.spt_buf.bytes);
    auto add_ring = [&](const char *name, uint32_t id, uint32_t dw, uint32_t nent, uint32_t shadow,
                        bool is_dst) {
      qca::DpRing &r = dp.rings[dp.ring_count++];
      r.name = name;
      r.ring_id = id;
      r.entry_dw = dw;
      r.nent = nent;
      r.shadow = shadow;
      r.is_dst = is_dst;
      assert(dma.alloc(static_cast<size_t>(dw) * nent * 4u, 4096u, 1ULL << 32, r.buf));
      std::memset(r.buf.cpu, 0, r.buf.bytes);
    };
    add_ring("TCL_DATA", qca::QcaDpTxSession::kTclRingId, 8u, 64u, 12u, false);
    add_ring("WBM2SW_TXCOMP", qca::QcaDpTxSession::kTxCompRingId, 8u, 64u, 21u, true);
    add_ring("REO_CMD", qca::QcaDpTxSession::kReoCmdRingId, 12u, 16u, 8u, false);

    WcnWmi wmi{};
    wmi.caps.tx_chain_mask = 3u;
    wmi.caps.rx_chain_mask = 3u;
    struct Ev {
      uint32_t id = 0;
      std::vector<uint8_t> body;
    };
    std::vector<Ev> evs;
    const std::array<uint8_t, 6> ap_bssid = {0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
    const std::array<uint8_t, 6> sta_mac = {0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE};
    qca::PostReadyContext ctx{bus, dma, dp, wmi};
    ctx.wmi_credits = []() { return 64u; };
    ctx.is_fw_crashed = []() { return false; };
    ctx.diag_suffix = []() { return std::string(); };
    ctx.send_htt = [](const void *, size_t) { return true; };

    qca::QcaMonSession mon;
    qca::QcaDpTxSession dptx;
    std::string err;
    qca::DpTxConfig dcfg{};
    dcfg.encrypt_open = true;
    assert(dptx.init(ctx, 0u, 0u, dcfg, err));
    qca::QcaStation sta(ctx, mon, dptx);
    assert(sta.init(err));

    ctx.poll_ce = [&](const std::function<void(uint32_t, std::span<const uint8_t>)> &on_wmi) {
      auto cur = std::move(evs);
      evs.clear();
      for (const auto &e : cur) {
        on_wmi(e.id, e.body);
        sta.on_wmi_event(e.id, e.body);
      }
    };
    ctx.send_wmi = [&](uint32_t id, const void *body, size_t len, const char *) -> bool {
      const auto *b = static_cast<const uint8_t *>(body);
      if (id == 0x6001u /* PEER_CREATE */) {
        uint8_t pmap[16] = {};
        p32(pmap + 0u, 0x1Eu | (1u << 8) | (5u << 16));
        p32(pmap + 4u, static_cast<uint32_t>(ap_bssid[0]) | (static_cast<uint32_t>(ap_bssid[1]) << 8) |
                           (static_cast<uint32_t>(ap_bssid[2]) << 16) |
                           (static_cast<uint32_t>(ap_bssid[3]) << 24));
        p32(pmap + 8u, static_cast<uint32_t>(ap_bssid[4]) | (static_cast<uint32_t>(ap_bssid[5]) << 8) |
                           (17u << 16));
        p32(pmap + 12u, 0x11u);
        sta.on_htt_event(pmap);
      } else if (id == 0x5003u /* VDEV_START */ || id == 0x5004u /* VDEV_RESTART */) {
        const uint32_t req_mode = (len >= 136u) ? (g32(b + 132u) & 0x3Fu) : 0u;
        const bool reject = (id == 0x5004u) && ((reject_mode_mask & (1u << req_mode)) != 0u);
        std::vector<uint8_t> r(20u, 0u);
        p32(r.data() + 0u, (0x28u << 16) | 16u);
        p32(r.data() + 4u, 1u);
        p32(r.data() + 16u, reject ? 1u : 0u);
        evs.push_back({0x5001u, std::move(r)});
      } else if (id == 0x6005u /* PEER_ASSOC */) {
        if (peer_assoc_cnt_out) ++(*peer_assoc_cnt_out);
        peer_assoc_out.assign(b, b + len);
        std::vector<uint8_t> r(16u, 0u);
        p32(r.data() + 0u, (0x1B2u << 16) | 12u);
        p32(r.data() + 4u, 1u);
        std::memcpy(r.data() + 8u, ap_bssid.data(), 6u);
        evs.push_back({0x6006u, std::move(r)});
      } else if (id == 0x5006u /* VDEV_STOP */) {
        std::vector<uint8_t> r(8u, 0u);
        p32(r.data() + 0u, (0x29u << 16) | 4u);
        p32(r.data() + 4u, 1u);
        evs.push_back({0x5002u, std::move(r)});
      } else if (id == 0x6002u /* PEER_DELETE */) {
        std::vector<uint8_t> r(16u, 0u);
        p32(r.data() + 0u, (0x1B1u << 16) | 12u);
        p32(r.data() + 4u, 1u);
        std::memcpy(r.data() + 8u, ap_bssid.data(), 6u);
        evs.push_back({0x6007u, std::move(r)});
        uint8_t pum[4] = {};
        p32(pum, 0x1Fu | (5u << 16));
        sta.on_htt_event(pum);
      } else if (id == 0x5002u /* VDEV_DELETE */) {
        std::vector<uint8_t> r(8u, 0u);
        p32(r.data() + 0u, (0x2Au << 16) | 4u);
        p32(r.data() + 4u, 1u);
        evs.push_back({0x5006u, std::move(r)});
      }
      return true;
    };

    StaParams sp{};
    sp.channel = channel;
    sp.width = 160u;
    sp.ht = true;
    sp.vht = true;
    sp.he = true;
    sp.mimo = true;
    sp.ap_ht_cap = 0x09EFu;
    sp.ap_vht_cap = 0x338A59F6u; /* includes VHT 160 bit (0x04) */
    sp.ap_vht_mcs = 0xFFFAu;
    sp.ap_he.cap = true;
    sp.ap_he.op = true;
    sp.ap_he.phy[0] = 0x0Cu; /* 40/80 + 160 in 5 GHz */
    sp.ap_he.phy[1] = 0x20u; /* LDPC */
    sp.ap_he.rx_mcs80 = 0xFFFAu;
    sp.ap_he.rx_mcs160 = 0xFFF5u;
    std::memcpy(sp.bssid, ap_bssid.data(), 6u);
    std::memcpy(sp.addr, sta_mac.data(), 6u);

    assert(sta.sta_join(sp));
    if (send_pmf_assoc_req) {
      /* Minimal 802.11 AssocReq (28 B hdr+fixed) + RSN IE (id=48, MFPR|MFPC=0xC0). */
      std::vector<uint8_t> areq(28u, 0u);
      areq[0] = 0x00u; /* Association Request */
      const uint8_t rsn_ie[22] = {0x30, 0x14, 0x01, 0x00, 0x00, 0x0f, 0xac, 0x04,
                                  0x01, 0x00, 0x00, 0x0f, 0xac, 0x04, 0x01, 0x00,
                                  0x00, 0x0f, 0xac, 0x08, 0xc0, 0x00};
      areq.insert(areq.end(), rsn_ie, rsn_ie + sizeof(rsn_ie));
      TxRate tr{};
      (void)sta.sta_transmit(areq.data(), areq.size(), tr, false);
    }
    assert(sta.sta_associated(4u, 1u));
    if (send_pmf_assoc_req) {
      assert(sta.sta_set_mfp(true));
    }
    started_mode_out = sta.started_phy_mode();
    started_cf1_out = sta.started_cf1();
    sta.sta_leave();
    dptx.teardown(ctx);
    mon.teardown(ctx);
  };

  /* 3a. All bandwidth restarts rejected -> VDEV stays on MODE_11NA_HT20; PEER_ASSOC matches HT20. */
  {
    uint32_t smode = 0u;
    uint16_t scf1 = 0u;
    std::vector<uint8_t> pa;
    run_sta_assoc_scenario(36u, 0xFFFFFFFFu, smode, scf1, pa);
    assert(smode == 4u /* MODE_11NA_HT20 */ && scf1 == 0u);
    assert(pa.size() >= 248u);
    const uint32_t pflags = g32(pa.data() + 24u);
    assert((pflags & 0x40000000u) == 0u); /* no WMI_PEER_160MHZ */
    assert((pflags & 0x04000000u) == 0u); /* no WMI_PEER_80MHZ */
    assert((pflags & 0x00000800u) == 0u); /* no WMI_PEER_40MHZ */
    assert((pflags & 0x02000000u) == 0u); /* no WMI_PEER_VHT */
    assert((pflags & 0x00000400u) == 0u); /* no WMI_PEER_HE */
    assert(g32(pa.data() + 60u) == 4u);   /* peer_phymode == MODE_11NA_HT20 */
    assert(g32(pa.data() + 80u) == 0u);   /* no 160 MHz BW/NSS override */
    assert(g32(pa.data() + 144u) == 0u);  /* peer_he_mcs == 0 */
  }

  /* 3b. HE160 restart rejected, fallback HE80 accepted -> PEER_ASSOC matches HE80 (no 160 flags/MCS). */
  {
    uint32_t smode = 0u;
    uint16_t scf1 = 0u;
    std::vector<uint8_t> pa;
    run_sta_assoc_scenario(36u, 1u << 20u /* reject MODE_11AX_HE160 only */, smode, scf1, pa);
    assert(smode == 18u /* MODE_11AX_HE80 */ && scf1 == 5210u);
    assert(pa.size() == 332u); /* single 80 MHz HE rate set (NOT 344 B 160 MHz layout) */
    const uint32_t pflags = g32(pa.data() + 24u);
    assert((pflags & 0x00000400u) != 0u); /* WMI_PEER_HE */
    assert((pflags & 0x04000000u) != 0u); /* WMI_PEER_80MHZ */
    assert((pflags & 0x40000000u) == 0u); /* NO WMI_PEER_160MHZ */
    assert((g32(pa.data() + 56u) & 0x0Cu) == 0u);  /* VHT 160 width bits cleared */
    assert(g32(pa.data() + 60u) == 18u);           /* peer_phymode == MODE_11AX_HE80 */
    assert(g32(pa.data() + 80u) == 0u);            /* no 160 MHz BW/NSS override */
    assert((g32(pa.data() + 132u) & 0x18u) == 0u); /* HE phy[0] 160/80+80 bits cleared */
    assert(g32(pa.data() + 144u) == 1u);           /* peer_he_mcs == 1 (80 MHz only) */
  }

  /* 3c. Channel 149 (no valid 160 MHz center) with _params.width=160 -> VDEV & peer agree on HE80. */
  {
    uint32_t smode = 0u;
    uint16_t scf1 = 0u;
    std::vector<uint8_t> pa;
    run_sta_assoc_scenario(149u, 0u, smode, scf1, pa);
    assert(smode == 18u /* MODE_11AX_HE80 */ && scf1 == 5775u);
    assert(pa.size() == 332u);
    assert((g32(pa.data() + 24u) & 0x40000000u) == 0u);
    assert(g32(pa.data() + 60u) == 18u && g32(pa.data() + 144u) == 1u);
  }

  /* 3d. WPA3-SAE / PMF AssocReq carries WMI_PEER_PMF on the single initial PEER_ASSOC,
   *     keeps WMI_PEER_AUTH withheld before 4-way handshake, and sta_set_mfp(true) does not
   *     emit a redundant post-UP PEER_ASSOC. */
  {
    uint32_t smode = 0u;
    uint16_t scf1 = 0u;
    uint32_t pa_cnt = 0u;
    std::vector<uint8_t> pa;
    run_sta_assoc_scenario(36u, 0u, smode, scf1, pa, true, &pa_cnt);
    assert(pa_cnt == 1u);
    assert(smode == 20u /* MODE_11AX_HE160 */ && scf1 == 5250u);
    const uint32_t pflags = g32(pa.data() + 24u);
    assert((pflags & 0x08000000u) != 0u); /* WMI_PEER_PMF */
    assert((pflags & 0x00000004u) != 0u); /* WMI_PEER_NEED_PTK_4_WAY */
    assert((pflags & 0x00000001u) == 0u); /* WMI_PEER_AUTH withheld until PTK install */
  }

  pass("Burst MCC dual-peek discovery, RX watchdog suspend exclusion & peer BW fallback");
}

} // namespace

int main(int argc, char **argv) {
  std::string fw_dir;
  for (int i = 1; i + 1 < argc; ++i) {
    if (std::strcmp(argv[i], "--fw-dir") == 0) fw_dir = argv[i + 1];
  }
  test_window_translation_and_sw_reset();
  test_wcn7850_pci_and_ce_layout();
  test_mhi_host_and_qrtr();
  test_wlfw_memory_plan_and_delayed_retry();
  test_awdl_classifier_and_radio_link();
  test_mon_protocol_helpers();
  test_dptx_wire_helpers();
  test_dptx_multipeer_session();
  test_serve_and_dptx_robustness();
  test_aligned_dma_large_page_free_and_trim_helpers();
  test_concurrent_sta_and_scan();
  test_concurrent_sta_failure_callbacks_and_awdl_continuity();
  test_wcn7850_rx_amsdu_mcc_suspend_and_shadow_coalescing();
  test_burst_mcc_peeks_watchdog_and_peer_bw_fallback();
  test_stage3_e2e_simulation(fw_dir);
  std::printf("qcaradio_selftest: %d suites passed\n", g_passed);
  return 0;
}
