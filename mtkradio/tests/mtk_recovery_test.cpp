// SPDX-License-Identifier: GPL-2.0-only
#undef NDEBUG
#include "mtk_recovery.h"
#include "mtk_dev.h"
#include <cassert>
#include <chrono>
#include <cstdio>
#include <initializer_list>

namespace {
struct ProbeRegisters {
  bool owned = false;
  bool off_bus = false;
  bool fail_io = false;
  bool fail_dma_io = false;
  bool clear_succeeds = true;
  bool handshake_succeeds = true;
  bool drop_bus_on_reset = false;
  uint32_t hidden_dma = 0xdeadfeedu;
  uint32_t dma = 0;
  uint32_t remap = 0;
  unsigned own_requests = 0;
  unsigned dma_reads = 0;
  unsigned clears = 0;
  unsigned set_own_requests = 0;
  unsigned wfsys_writes = 0;
  bool read_dma_before_own = false;
  uint32_t unreadable_remap = 0;
  bool mismatch_remap_readback = false;
  unsigned remap_writes = 0;
  unsigned reset_reads = 0;
  unsigned unreadable_reset_at_read = 0;
  uint32_t unreadable_reset = UINT32_MAX;
  uint32_t reset = 0x11;
  unsigned all_writes = 0;
} probe_regs;
constexpr uint32_t kLpctlOffset = 0xe0010;
}

// The real MtkDevice::probe and driver-own handshake run against memory only.
// Firmware ownership hides WFDMA until the ordinary CLR_OWN handshake succeeds.
RegProxy::~RegProxy() = default;
bool RegProxy::open(std::string &, uint16_t, uint16_t, const std::string &) {
  _handle = this;
  _vendor = mtk::PCI_VENDOR_MEDIATEK;
  _device = 0x7961;
  _bar_len = 0x100000;
  return true;
}
void RegProxy::close() { _handle = nullptr; }
uint32_t RegProxy::read32(uint32_t offset) {
  using namespace mtk;
  if (probe_regs.off_bus) return 0xffffffffu;
  if (probe_regs.fail_io) {
    _failed = true;
    _error_code = 31;
    return 0xffffffffu;
  }
  if (offset == MT_HIF_REMAP_L1) {
    if (probe_regs.unreadable_remap) return probe_regs.unreadable_remap;
    if (probe_regs.mismatch_remap_readback && probe_regs.remap_writes) return 0;
    return probe_regs.remap;
  }
  if (offset == kLpctlOffset) return probe_regs.owned ? 0 : PCIE_LPCR_HOST_OWN_SYNC;
  if (offset == MT_WFDMA0_GLO_CFG) {
    ++probe_regs.dma_reads;
    if (probe_regs.fail_dma_io) {
      _failed = true;
      _error_code = 31;
      return 0xffffffffu;
    }
    if (!probe_regs.owned) probe_regs.read_dma_before_own = true;
    return probe_regs.owned ? probe_regs.dma : probe_regs.hidden_dma;
  }
  if (offset >= MT_HIF_REMAP_BASE_L1 && offset < MT_HIF_REMAP_BASE_L1 + 0x10000) {
    const uint32_t address = ((probe_regs.remap & MT_HIF_REMAP_L1_MASK) << 16) |
                             (offset - MT_HIF_REMAP_BASE_L1);
    if (address == MT_WFSYS_SW_RST_B) {
      if (++probe_regs.reset_reads == probe_regs.unreadable_reset_at_read) return probe_regs.unreadable_reset;
      return probe_regs.reset;
    }
    if (address == MT_HW_CHIPID) return 0x7961;
    if (address == MT_HW_REV) return 1;
  }
  return 0;
}
bool RegProxy::write32(uint32_t offset, uint32_t value) {
  ++probe_regs.all_writes;
  if (offset >= mtk::MT_HIF_REMAP_BASE_L1 && offset < mtk::MT_HIF_REMAP_BASE_L1 + 0x10000) {
    const uint32_t address = ((probe_regs.remap & mtk::MT_HIF_REMAP_L1_MASK) << 16) |
                             (offset - mtk::MT_HIF_REMAP_BASE_L1);
    if (address == mtk::MT_WFSYS_SW_RST_B) {
      ++probe_regs.wfsys_writes;
      probe_regs.reset = value;
      if (probe_regs.drop_bus_on_reset) probe_regs.off_bus = true;
    }
  }
  if (offset == mtk::MT_HIF_REMAP_L1) {
    ++probe_regs.remap_writes;
    probe_regs.remap = value;
  }
  if (offset == mtk::MT_WFDMA0_GLO_CFG) probe_regs.dma = value;
  if (offset == kLpctlOffset && value == mtk::PCIE_LPCR_HOST_SET_OWN) ++probe_regs.set_own_requests;
  if (offset == kLpctlOffset && value == mtk::PCIE_LPCR_HOST_CLR_OWN) {
    ++probe_regs.own_requests;
    probe_regs.owned = probe_regs.handshake_succeeds;
  }
  return true;
}
bool RegProxy::set_close_ops(const std::vector<RegOp> &ops) {
  assert(ops.empty());
  ++probe_regs.clears;
  if (!probe_regs.clear_succeeds) {
    _failed = true;
    _error_code = 31;
  }
  return probe_regs.clear_succeeds;
}

namespace mtk {
struct MtkRecoveryTest {
  static bool power_state(MtkDevice &dev) { return dev.log_power_state("test"); }
  static bool reset(MtkDevice &dev, std::string &error) {
    assert(dev._proxy.open(error));
    return dev.wfsys_reset(error);
  }
  static void prepare_shutdown(MtkDevice &dev) {
    std::string error;
    assert(dev._proxy.open(error));
    probe_regs.owned = true;
    // No physical DMA memory is allocated; only the real close path is armed.
    dev._dma_running = true;
    dev._rings_ready = true;
  }
};
}

struct Registers {
  uint32_t dma;
  bool io_failed = false;
  bool cleanup_succeeds = true;
  unsigned clears = 0;
  uint32_t dma_config() { return dma; }
  bool failed() const { return io_failed; }
  bool clear_close_ops() {
    ++clears;
    if (!cleanup_succeeds) io_failed = true;
    return cleanup_succeeds;
  }
};

int main() {
  using namespace mtk;
  for (uint32_t value : {UINT32_MAX, 0xdeadfeedu}) {
    probe_regs = {};
    probe_regs.unreadable_remap = value;
    bool off_bus_reported = false;
    MtkDevice dev([&](const std::string &line) {
      off_bus_reported |= line == "the card stopped answering on PCIe (every register reads 0xffffffff)";
    });
    std::string error;
    assert(!dev.probe(error));
    assert(error.find("register mapping is unreadable") != std::string::npos);
    assert(probe_regs.all_writes == 0);
    assert(!MtkRecoveryTest::power_state(dev));
    assert(!off_bus_reported && probe_regs.all_writes == 0 && probe_regs.clears == 0);
    probe_regs.off_bus = true;
    assert(!MtkRecoveryTest::power_state(dev));
    assert(off_bus_reported && probe_regs.all_writes == 0);
  }
  probe_regs = {};
  probe_regs.mismatch_remap_readback = true;
  {
    MtkDevice dev([](const std::string &) {});
    std::string error;
    assert(!dev.probe(error));
    assert(error.find("register mapping is unreadable") != std::string::npos);
    assert(probe_regs.remap_writes == 1 && probe_regs.all_writes == 1);
  }
  for (uint32_t value : {UINT32_MAX, 0xdeadfeedu}) {
    for (unsigned read : {1u, 2u}) {
      probe_regs = {};
      probe_regs.unreadable_reset_at_read = read;
      probe_regs.unreadable_reset = value;
      MtkDevice dev([](const std::string &) {});
      std::string error;
      assert(!MtkRecoveryTest::reset(dev, error));
      assert(error.find("invalid WFSYS reset register") != std::string::npos);
      assert(probe_regs.wfsys_writes == read - 1);
      const unsigned writes = probe_regs.all_writes;
      dev.wr(MT_PCIE_MAC_PM, 0);
      dev.set(MT_WFSYS_SW_RST_B, WFSYS_SW_RST_B);
      dev.l1_wr(MT_WFSYS_SW_RST_B, 0);
      assert(probe_regs.all_writes == writes); // No later writes after the critical failure.
      const auto start = std::chrono::steady_clock::now();
      assert(!dev.poll_reg(MT_WFSYS_SW_RST_B, WFSYS_SW_INIT_DONE, WFSYS_SW_INIT_DONE, 10000));
      assert(std::chrono::steady_clock::now() - start < std::chrono::seconds(1));
    }
  }
  for (const uint32_t dma : {MT_WFDMA0_GLO_CFG_TX_DMA_EN, MT_WFDMA0_GLO_CFG_RX_DMA_EN,
                            MT_WFDMA0_GLO_CFG_TX_DMA_BUSY, MT_WFDMA0_GLO_CFG_RX_DMA_BUSY}) {
    Registers regs{dma};
    assert(verify_recovery_cleanup(regs) == RecoveryCleanup::DmaActive);
    assert(regs.clears == 0);
  }
  for (const uint32_t dma : {0xffffffffu, 0xdeadfeedu}) {
    Registers regs{dma};
    assert(verify_recovery_cleanup(regs) == RecoveryCleanup::Unreadable);
    assert(regs.clears == 0);
  }
  Registers failed_read{0, true};
  assert(verify_recovery_cleanup(failed_read) == RecoveryCleanup::RegisterIo);
  assert(failed_read.clears == 0);
  Registers failed_cleanup{0, false, false};
  assert(verify_recovery_cleanup(failed_cleanup) == RecoveryCleanup::CloseOpsFailed);
  assert(failed_cleanup.clears == 1);
  Registers recovered{MT_WFDMA0_GLO_CFG_CLK_GAT_DIS};
  assert(verify_recovery_cleanup(recovered) == RecoveryCleanup::Verified);
  assert(recovered.clears == 1);

  for (uint32_t hidden : {0xdeadfeedu, 0xffffffffu}) {
    probe_regs = {};
    probe_regs.hidden_dma = hidden;
    MtkDevice dev([](const std::string &) {});
    std::string error;
    const bool ok = dev.probe(error, true);
    if (!ok) std::fprintf(stderr, "firmware-owned recovery rejected: %s\n", error.c_str());
    assert(ok);
    assert(probe_regs.own_requests == 1 && probe_regs.dma_reads > 0);
    assert(!probe_regs.read_dma_before_own && probe_regs.clears == 1);
  }

  for (uint32_t active : {MT_WFDMA0_GLO_CFG_TX_DMA_EN, MT_WFDMA0_GLO_CFG_RX_DMA_EN,
                         MT_WFDMA0_GLO_CFG_TX_DMA_BUSY, MT_WFDMA0_GLO_CFG_RX_DMA_BUSY}) {
    probe_regs = {};
    probe_regs.dma = active;
    MtkDevice dev([](const std::string &) {});
    std::string error;
    assert(!dev.probe(error, true));
    assert(error.find("enabled or busy") != std::string::npos);
    assert(probe_regs.own_requests == 1 && probe_regs.clears == 0);
    assert(!probe_regs.read_dma_before_own);
  }

  for (bool off_bus : {false, true}) {
    probe_regs = {};
    probe_regs.off_bus = off_bus;
    probe_regs.fail_io = !off_bus;
    MtkDevice dev([](const std::string &) {});
    std::string error;
    assert(!dev.probe(error, true));
    assert(error.find(off_bus ? "stopped answering on PCIe" : "register proxy I/O failed") !=
           std::string::npos);
    assert(probe_regs.own_requests == 0 && probe_regs.dma_reads == 0 && probe_regs.clears == 0);
  }

  for (uint32_t unreadable : {0xdeadfeedu, 0xffffffffu}) {
    probe_regs = {};
    probe_regs.dma = unreadable;
    MtkDevice dev([](const std::string &) {});
    std::string error;
    assert(!dev.probe(error, true));
    assert(error.find("DMA state is unreadable") != std::string::npos);
    assert(probe_regs.owned && probe_regs.clears == 0);
  }

  probe_regs = {};
  probe_regs.fail_dma_io = true;
  {
    MtkDevice dev([](const std::string &) {});
    std::string error;
    assert(!dev.probe(error, true));
    assert(error.find("register proxy I/O failed") != std::string::npos);
    assert(probe_regs.owned && probe_regs.clears == 0);
  }

  probe_regs = {};
  probe_regs.clear_succeeds = false;
  {
    MtkDevice dev([](const std::string &) {});
    std::string error;
    assert(!dev.probe(error, true));
    assert(error.find("could not verify emergency close operation cleanup") != std::string::npos);
    assert(probe_regs.owned && probe_regs.clears == 1);
  }

  probe_regs = {};
  probe_regs.owned = true;
  {
    MtkDevice dev([](const std::string &) {});
    std::string error;
    assert(dev.probe(error, true));
    assert(probe_regs.own_requests == 0 && probe_regs.clears == 1);
  }

  probe_regs = {};
  probe_regs.dma = MT_WFDMA0_GLO_CFG_TX_DMA_EN;
  {
    MtkDevice dev([](const std::string &) {});
    std::string error;
    assert(dev.probe(error));
    assert(probe_regs.dma_reads == 0 && probe_regs.clears == 0);
  }

  unsigned shutdown_failures = 0;
  probe_regs = {};
  {
    MtkDevice dev([](const std::string &) {});
    MtkRecoveryTest::prepare_shutdown(dev);
    assert(dev.close(true));
    assert(probe_regs.wfsys_writes == 0 && probe_regs.clears == 1);
    assert((probe_regs.dma & (MT_WFDMA0_GLO_CFG_TX_DMA_EN | MT_WFDMA0_GLO_CFG_RX_DMA_EN)) == 0);
  }
  probe_regs = {};
  probe_regs.dma = MT_WFDMA0_GLO_CFG_TX_DMA_BUSY;
  {
    MtkDevice dev([](const std::string &) {});
    MtkRecoveryTest::prepare_shutdown(dev);
    assert(!dev.close(true));
    assert(probe_regs.wfsys_writes == 0 && probe_regs.clears == 0);
  }
  probe_regs = {};
  probe_regs.clear_succeeds = false;
  {
    MtkDevice dev([](const std::string &) {});
    MtkRecoveryTest::prepare_shutdown(dev);
    assert(!dev.close(true));
    assert(probe_regs.wfsys_writes == 0 && probe_regs.clears == 1);
  }
  probe_regs = {};
  probe_regs.handshake_succeeds = false;
  {
    MtkDevice dev([](const std::string &) {});
    std::string error;
    assert(!dev.probe(error, true));
    if (!(probe_regs.own_requests > 0 && probe_regs.set_own_requests == 0 &&
          probe_regs.wfsys_writes == 0 && probe_regs.clears == 0)) {
      std::fputs("recovery handshake escalated to unsafe recovery writes\n", stderr);
      ++shutdown_failures;
    }
  }

  probe_regs = {};
  probe_regs.dma = MT_WFDMA0_GLO_CFG_TX_DMA_BUSY;
  {
    bool recovery_fault = false;
    MtkDevice dev([&](const std::string &line) {
      recovery_fault |= line == "shutdown: DMA stop could not be verified";
    });
    MtkRecoveryTest::prepare_shutdown(dev);
    assert(!dev.close());
    assert(recovery_fault);
    if (!(probe_regs.wfsys_writes == 0 && probe_regs.clears == 0)) {
      std::fputs("busy shutdown reset WFSYS or cleared emergency operations\n", stderr);
      ++shutdown_failures;
    }
  }

  probe_regs = {};
  probe_regs.drop_bus_on_reset = true;
  {
    MtkDevice dev([](const std::string &) {});
    MtkRecoveryTest::prepare_shutdown(dev);
    assert(!dev.close());
    assert(probe_regs.off_bus && probe_regs.wfsys_writes > 0);
    if (probe_regs.clears != 1) {
      std::fputs("shutdown off-bus after reset kept emergency operations armed\n", stderr);
      ++shutdown_failures;
    }
  }
  for (uint32_t unreadable : {UINT32_MAX, 0xdeadfeedu}) {
    for (unsigned read : {4u, 5u}) {
      probe_regs = {};
      // The first three reads are the before-DMA, off-bus and after-DMA
      // samples. Fail assertion/release while direct PCIe registers remain
      // readable: this is uncertain I/O, not proof that the card left the bus.
      probe_regs.unreadable_reset_at_read = read;
      probe_regs.unreadable_reset = unreadable;
      MtkDevice dev([](const std::string &) {});
      MtkRecoveryTest::prepare_shutdown(dev);
      assert(!dev.close());
      assert(!probe_regs.off_bus && probe_regs.wfsys_writes == read - 4);
      if (probe_regs.clears != 0) {
        std::fputs("shutdown with unreadable reset cleared emergency operations\n", stderr);
        ++shutdown_failures;
      }
    }
  }
  assert(shutdown_failures == 0);
}
