// SPDX-License-Identifier: GPL-2.0-only
/* See mt7902.h. Function names in comments are the mt76 ones each part
 * follows, so a reader can check the port against Linux. */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <chrono>
#include <cstdarg>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iterator>

#include "mt7902.h"
#include "../../mtkradio/src/mtk_patch.h"

#include <algorithm>

#include "mt7925_nic_reply.h"

using namespace mt;

namespace {

constexpr uint64_t kDmaLimit = 1ull << 32; /* mt7921: dma_set_mask(32) */
constexpr size_t kMt7902DmaPages = 640, kMt7902DmaMinPages = 420;
constexpr size_t kMt7925DmaPages = 896, kMt7925DmaMinPages = 540;
constexpr unsigned kDrvOwnRetries = 10;
constexpr size_t kScatterChunk = 4096;
constexpr uint32_t kRxMcuBufLen = 2048;
constexpr uint32_t kMt7925RxDataBufLen = 4096;
/* RegOp kinds (proxy.h). */
constexpr uint8_t kOpRead = 0, kOpWrite = 1, kOpClear = 3;

std::string format(const char *fmt, ...) {
  char line[512];
  va_list args;
  va_start(args, fmt);
  std::vsnprintf(line, sizeof(line), fmt, args);
  va_end(args);
  return line;
}

uint32_t be32(uint32_t v) { return _byteswap_ulong(v); }

using Clock = std::chrono::steady_clock;

bool read_file(const std::string &path, std::vector<uint8_t> &out) {
  std::ifstream f(path, std::ios::binary);
  if (!f) return false;
  out.assign(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
  return !out.empty();
}

volatile Desc *desc_at(const DmaBuf &ring, unsigned i) {
  return reinterpret_cast<volatile Desc *>(ring.va) + i;
}

uint32_t ring_reg(bool tx, unsigned hw, unsigned field) {
  return (tx ? kTxRingBase : kRxRingBase) + hw * kRingRegStride + field * 4;
}
enum { kRingDescBase, kRingSize, kRingCpuIdx, kRingDmaIdx };

/* __mt7921_reg_addr's fixed windows: chip address, BAR offset, size. */
struct RegMap {
  uint32_t phys, maps, size;
};
constexpr RegMap kFixedMap[] = {
    {0x820d0000, 0x30000, 0x10000}, {0x820ed000, 0x24800, 0x00800}, {0x820e4000, 0x21000, 0x00400},
    {0x820e7000, 0x21e00, 0x00200}, {0x820eb000, 0x24200, 0x00400}, {0x820e2000, 0x20800, 0x00400},
    {0x820e3000, 0x20c00, 0x00400}, {0x820e5000, 0x21400, 0x00800}, {0x00400000, 0x80000, 0x10000},
    {0x00410000, 0x90000, 0x10000}, {0x40000000, 0x70000, 0x10000}, {0x54000000, 0x02000, 0x01000},
    {0x55000000, 0x03000, 0x01000}, {0x58000000, 0x06000, 0x01000}, {0x59000000, 0x07000, 0x01000},
    {0x7c000000, 0xf0000, 0x10000}, {0x7c020000, 0xd0000, 0x10000}, {0x7c060000, 0xe0000, 0x10000},
    {0x80020000, 0xb0000, 0x10000}, {0x81020000, 0xc0000, 0x10000}, {0x820c0000, 0x08000, 0x04000},
    {0x820c8000, 0x0c000, 0x02000}, {0x820cc000, 0x0e000, 0x01000}, {0x820cd000, 0x0f000, 0x01000},
    {0x74030000, 0x10000, 0x10000}, {0x820ce000, 0x21c00, 0x00200}, {0x820cf000, 0x22000, 0x01000},
    {0x820e0000, 0x20000, 0x00400}, {0x820e1000, 0x20400, 0x00200}, {0x820e9000, 0x23400, 0x00200},
    {0x820ea000, 0x24000, 0x00200}, {0x820ec000, 0x24600, 0x00200}, {0x820f0000, 0xa0000, 0x00400},
    {0x820f1000, 0xa0600, 0x00200}, {0x820f2000, 0xa0800, 0x00400}, {0x820f3000, 0xa0c00, 0x00400},
    {0x820f4000, 0xa1000, 0x00400}, {0x820f5000, 0xa1400, 0x00800}, {0x820f7000, 0xa1e00, 0x00200},
    {0x820f9000, 0xa3400, 0x00200}, {0x820fa000, 0xa4000, 0x00200}, {0x820fb000, 0xa4200, 0x00400},
    {0x820fc000, 0xa4600, 0x00200}, {0x820fd000, 0xa4800, 0x00800},
};

} // namespace

Mt7902::~Mt7902() { close(); }

void Mt7902::log(const std::string &line) const {
  if (_log) _log(line);
}

/* ---- Registers ---- */

uint32_t Mt7902::map_l1(uint32_t addr) { /* mt7921_reg_map_l1 */
  const uint32_t offset = addr & 0xffff, base = addr >> 16;
  const uint32_t remap = _probe_mt7925 ? mt7925::kHifRemap : kHifRemapL1;
  const uint32_t cur = _proxy.read32(remap);
  const uint32_t value = _probe_mt7925 ? (cur & 0xffffu) | (addr & 0xffff0000u)
                                     : (cur & ~0xffffu) | base;
  std::vector<RegOp> ops{{remap, value, kOpWrite}, {remap, 0, kOpRead}};
  _proxy.batch(ops);
  return (_probe_mt7925 ? mt7925::kHifWindow : kHifRemapBaseL1) + offset;
}

uint32_t Mt7902::reg_addr(uint32_t addr) { /* __mt7921_reg_addr */
  /* __mt7925_reg_addr: the 2 MiB BAR is reached directly below 0x200000
   * (the MT7927's CBInfra reset and MCU-own registers sit there). */
  if (addr < (_probe_mt7925 ? 0x200000u : 0x100000u)) return addr;
  for (const RegMap &m : kFixedMap) {
    if (addr < m.phys) continue;
    const uint32_t ofs = addr - m.phys;
    if (ofs > m.size) continue;
    return m.maps + ofs;
  }
  if ((addr >= 0x18000000 && addr < 0x18c00000) || (addr >= 0x70000000 && addr < 0x78000000) ||
      (addr >= 0x7c000000 && addr < 0x7c400000))
    return map_l1(addr);
  log(format("mt7902: unsupported register address %08x", addr));
  return 0;
}

uint32_t Mt7902::rr(uint32_t addr) { return _proxy.read32(reg_addr(addr)); }
void Mt7902::wr(uint32_t addr, uint32_t value) { _proxy.write32(reg_addr(addr), value); }

uint32_t Mt7902::rmw(uint32_t addr, uint32_t mask, uint32_t value) {
  const uint32_t at = reg_addr(addr);
  const uint32_t v = (_proxy.read32(at) & ~mask) | value;
  _proxy.write32(at, v);
  return v;
}

uint32_t Mt7902::l1_rr(uint32_t addr) { return _proxy.read32(map_l1(addr)); }
void Mt7902::l1_wr(uint32_t addr, uint32_t value) { _proxy.write32(map_l1(addr), value); }

bool Mt7902::poll(uint32_t addr, uint32_t mask, uint32_t value, unsigned timeout_ms) {
  const auto deadline = Clock::now() + std::chrono::milliseconds(timeout_ms);
  for (;;) {
    if ((rr(addr) & mask) == value) return true;
    if (_proxy.failed() || Clock::now() > deadline) return false;
    Sleep(1);
  }
}

/* ---- Bring-up ---- */

bool Mt7902::attach(std::string &error) {
  if (!_proxy.open(error)) return false;
  const uint16_t expected = _mt7927 ? 0x7927 : _probe_mt7925 ? 0x7925 : 0x7902;
  /* AMD RZ717 (14c3:0717) is the MT7925 under AMD's ID (#195). */
  const bool mt7925_id = _mt7927 ? mt7927::is_device(_proxy.device())
                                 : _proxy.device() == 0x7925 || _proxy.device() == 0x0717;
  if (_proxy.vendor() != 0x14c3 || (_probe_mt7925 && !mt7925_id)) {
    error = _probe_mt7925
                ? format("register proxy holds %04x:%04x, expected 14c3:%04x", _proxy.vendor(),
                         _proxy.device(), expected)
                : format("the register proxy holds %04x:%04x, not a MediaTek card", _proxy.vendor(),
                         _proxy.device());
    return false;
  }
  log(format("%s: register proxy open on %04x:%04x, BAR %u KiB", chip_name(), _proxy.vendor(),
             _proxy.device(), _proxy.bar_len() / 1024));
  const uint32_t minimum_bar = _probe_mt7925 ? 0x200000 : 0x100000;
  if (_proxy.bar_len() < minimum_bar) {
    error = format("the register window is smaller than %u MiB", minimum_bar >> 20);
    return false;
  }
  /* However this process ends, the card stops writing into our pages. */
  if (!_probe_mt7925) _proxy.set_close_ops({{kGloCfg, kGloTxDmaEn | kGloRxDmaEn, kOpClear}});

  /* mt792xe_mcu_fw_pmctrl, then __mt792xe_mcu_drv_pmctrl: hand the chip to
   * the firmware and take it back, which wakes it from whatever state the
   * Windows driver left. */
  unsigned i = 0;
  for (; i < kDrvOwnRetries; i++) {
    wr(kConnOnLpctl, kLpcrHostSetOwn);
    if (poll(kConnOnLpctl, kLpcrHostOwnSync, kLpcrHostOwnSync, 50)) break;
  }
  if (i == kDrvOwnRetries) log("mt7902: firmware own did not settle (continuing)");
  for (i = 0; i < kDrvOwnRetries; i++) {
    wr(kConnOnLpctl, kLpcrHostClrOwn);
    if (poll(kConnOnLpctl, kLpcrHostOwnSync, 0, 50)) break;
  }
  if (i == kDrvOwnRetries) {
    /* A firmware that asserted keeps the chip: reset the Wi-Fi subsystem
     * (mt792x_wfsys_reset, as mt792x_reset does) and ask again. */
    log(format("mt7902: driver own refused (CONN_ON_LPCTL %08x): resetting WFSYS", rr(kConnOnLpctl)));
    reset_wfsys();
    for (i = 0; i < kDrvOwnRetries; i++) {
      wr(kConnOnLpctl, kLpcrHostSetOwn);
      poll(kConnOnLpctl, kLpcrHostOwnSync, kLpcrHostOwnSync, 50);
      wr(kConnOnLpctl, kLpcrHostClrOwn);
      if (poll(kConnOnLpctl, kLpcrHostOwnSync, 0, 50)) break;
    }
  }
  if (i == kDrvOwnRetries) {
    error = format("driver own failed (CONN_ON_LPCTL %08x)", rr(kConnOnLpctl));
    return false;
  }
  const uint32_t chip = l1_rr(kHwChipId), rev = l1_rr(kHwRev);
  _chip = static_cast<uint16_t>(chip);
  _rev = static_cast<uint8_t>(rev);
  log(format("%s: ASIC %04x revision %02x (CHIPID %08x, REV %08x)", chip_name(), _chip, _rev, chip, rev));
  if (_mt7927 && _chip != expected && chip != 0xffffffffu && !_proxy.failed()) {
    /* mt7925_pci_probe: the MT7927's CHIPID does not read back as 7927 on
     * every board (6639, or 0000 before the WFSYS reset); Linux takes it as
     * the MT7927 all the same. The ownership handshake above has already
     * shown the bus answers. */
    log(format("mt7927: raw CHIPID %04x, taking it as the MT7927", _chip));
    _chip = expected;
  }
  if (_chip != expected || _proxy.failed()) {
    error = format("ASIC ID check failed: read %04x, expected %04x", _chip, expected);
    return false;
  }
  _owned = true;
  return true;
}

bool Mt7902::dma_disable(bool force) { /* mt792x_dma_disable */
  clear(kGloCfg, kGloTxDmaEn | kGloRxDmaEn | kGloDispBasePtrChainEn | kGloOmitTxInfo |
                     kGloOmitRxInfo | kGloOmitRxInfoPfet2);
  if (!poll(kGloCfg, kGloTxDmaBusy | kGloRxDmaBusy, 0, 100)) return false;
  if (_mt7927) {
    wr(kRstDtxPtr, ~0u);
    wr(mt7925::kResetRxPointers, ~0u);
  }
  clear(kGloCfgExt0, kGloCfgExt0TxDmashdlEn);
  set(kDmashdlSwControl, kDmashdlBypass);
  if (force) {
    clear(kWfdma0Rst, kWfdma0RstDmashdlAllRst | kWfdma0RstLogicRst);
    set(kWfdma0Rst, kWfdma0RstDmashdlAllRst | kWfdma0RstLogicRst);
  }
  _dma_on = false;
  return true;
}

void Mt7902::dma_enable() { /* mt792x_dma_enable, MT7902 prefetch */
  const uint32_t rx_pf[][2] = {{0, 0x0000}, {1, 0x0040}, {2, 0x0080}, {3, 0x00c0}};
  const uint32_t tx_pf[][2] = {{0, 0x0100}, {1, 0x0140}, {2, 0x0180},  {3, 0x01c0}, {4, 0x0200},
                               {5, 0x0240}, {6, 0x0280}, {15, 0x02c0}, {16, 0x0300}};
  if (_mt7927) { /* mt7927_dma_prefetch_setup */
    wr(mt7927::kPrefetchCtrl, rr(mt7927::kPrefetchCtrl));
    const uint32_t cfg[] = {0x660077, 0x1100, 0x30004f, 0x542200};
    for (unsigned i = 0; i < 4; ++i) wr(mt7927::kPrefetchCfg0 + 4 * i, cfg[i]);
    wr(rx_ring_ext_ctrl(mt7927::kRxRingData), prefetch(0x0000, 0x8));
    wr(rx_ring_ext_ctrl(mt7927::kRxRingMcu), prefetch(0x0080, 0x8));
    wr(rx_ring_ext_ctrl(mt7927::kRxRingData2), prefetch(0x0100, 0x4));
    wr(tx_ring_ext_ctrl(kTxRingFwdl), prefetch(0x0140, 0x4));
    wr(tx_ring_ext_ctrl(kTxRingMcuWm), prefetch(0x0180, 0x10));
    wr(tx_ring_ext_ctrl(kTxRingData), prefetch(0x0280, 0x4));
    wr(mt7925::kResetRxPointers, ~0u);
  } else if (_probe_mt7925) {
    for (const auto &p : rx_pf) wr(rx_ring_ext_ctrl(p[0]), prefetch(p[1], 0x4));
    for (unsigned ring = 0; ring < 4; ++ring)
      wr(tx_ring_ext_ctrl(ring), prefetch(0x100 * (ring + 1), 0x10));
    wr(tx_ring_ext_ctrl(15), prefetch(0x500, 4));
    wr(tx_ring_ext_ctrl(16), prefetch(0x540, 4));
    wr(mt7925::kResetRxPointers, ~0u);
  } else {
    for (const auto &p : rx_pf) wr(rx_ring_ext_ctrl(p[0]), prefetch(p[1], 0x4));
    for (const auto &p : tx_pf) wr(tx_ring_ext_ctrl(p[0]), prefetch(p[1], 0x4));
  }
  wr(kRstDtxPtr, ~0u);
  wr(kPriDlyIntCfg0, 0);
  set(kGloCfg, kGloTxWbDdone | kGloFifoLittleEndian | kGloClkGatDis | kGloOmitTxInfo |
                   (3u << kGloDmaSizeShift) | kGloFifoDisCheck | kGloRxWbDdone |
                   kGloDispBasePtrChainEn | kGloOmitRxInfoPfet2);
  set(kGloCfg, kGloTxDmaEn | kGloRxDmaEn);
  if (_mt7927) { /* mt7927_wfdma_setup */
    set(kGloCfg, mt7927::kGloAddrExtEn | mt7927::kGloFwDwldBypassDmashdl);
    clear(kGloCfg, mt7927::kGloCsrLbkRxQSelEn);
    set(mt7927::kGloCfgExt1, bit(28));
    set(mt7925::kRxPriority, 0x0f00);
    set(mt7925::kTxPriority, 0x7f00);
  } else if (_probe_mt7925) {
    set(mt7925::kDmaExt1, bit(28));
    set(mt7925::kRxPriority, 0x0f00);
    set(mt7925::kTxPriority, 0x7f00);
  }
  set(kWfdmaDummyCr, kWfdmaNeedReinit);
  /* No interrupts: nobody here would take them. The rings are polled. */
  wr(kHostIntEna, 0);
  _dma_on = true;
}

bool Mt7902::alloc_tx(TxRing &r, unsigned hw, unsigned n, unsigned nbufs, std::string &error) {
  r.hw = hw;
  r.n = n;
  r.desc = _pool.alloc(n * sizeof(Desc), 4096);
  for (unsigned i = 0; r.desc && i < nbufs; i++) {
    DmaBuf b = _pool.alloc_page();
    if (!b) break;
    r.bufs.push_back(b);
  }
  if (!r.desc || r.bufs.size() != nbufs) {
    error = format("out of DMA pages for TX ring %u", hw);
    return false;
  }
  reset_tx(r);
  return true;
}

bool Mt7902::alloc_rx(RxRing &r, unsigned hw, unsigned n, uint32_t buf_len, std::string &error) {
  r.hw = hw;
  r.n = n;
  r.buf_len = buf_len;
  r.desc = _pool.alloc(n * sizeof(Desc), 4096);
  for (unsigned i = 0; r.desc && i < n; i++) {
    DmaBuf b = _pool.alloc(buf_len, buf_len);
    if (!b) break;
    r.bufs.push_back(b);
  }
  if (!r.desc || r.bufs.size() != n) {
    error = format("out of DMA pages for RX ring %u", hw);
    return false;
  }
  reset_rx(r);
  return true;
}

void Mt7902::reset_tx(TxRing &r) { /* mt76_dma_queue_reset + mt76_dma_sync_idx */
  for (unsigned i = 0; i < r.n; i++) {
    volatile Desc *d = desc_at(r.desc, i);
    d->buf0 = 0;
    d->buf1 = 0;
    d->info = 0;
    d->ctrl = kDescDmaDone;
  }
  wr(ring_reg(true, r.hw, kRingCpuIdx), 0);
  wr(ring_reg(true, r.hw, kRingDmaIdx), 0);
  wr(ring_reg(true, r.hw, kRingSize), r.n);
  wr(ring_reg(true, r.hw, kRingDescBase), static_cast<uint32_t>(r.desc.pa));
  r.head = rr(ring_reg(true, r.hw, kRingDmaIdx)) % r.n;
}

void Mt7902::reset_rx(RxRing &r) { /* queue reset + mt76_dma_rx_fill */
  for (unsigned i = 0; i < r.n; i++) {
    volatile Desc *d = desc_at(r.desc, i);
    d->buf0 = static_cast<uint32_t>(r.bufs[i].pa);
    d->buf1 = 0;
    d->info = 0;
    d->ctrl = r.buf_len << kDescSdLen0Shift;
  }
  wr(ring_reg(false, r.hw, kRingDmaIdx), 0);
  wr(ring_reg(false, r.hw, kRingSize), r.n);
  wr(ring_reg(false, r.hw, kRingDescBase), static_cast<uint32_t>(r.desc.pa));
  r.tail = 0;
  /* The card owns [dma_idx, cpu_idx): all but one descriptor. */
  wr(ring_reg(false, r.hw, kRingCpuIdx), r.n - 1);
  r.partial.clear();
  r.discard_partial = false;
  r.refill_pending = false;
}

void Mt7902::mt7927_sema_read(uint32_t addr) { /* mt7927_sema_status_read */
  const uint32_t remap = rr(mt7927::kPcie2apRemapWf054);
  wr(mt7927::kPcie2apRemapWf054, (remap & ~0xffffu) | mt7927::kPcie2apRemapWf054Value);
  Sleep(1);
  (void)rr(addr);
  wr(mt7927::kPcie2apRemapWf054, remap);
  Sleep(1);
}

bool Mt7902::reset_wfsys_mt7927() { /* mt7927_wfsys_reset */
  mt7927_sema_read(mt7927::kSemaOwnSta);
  set(mt7927::kCbinfraWfReset, mt7927::kCbinfraWfResetSubsys);
  Sleep(2);
  clear(mt7927::kCbinfraWfReset, mt7927::kCbinfraWfResetSubsys);
  Sleep(10);
  wr(mt7927::kCbinfraMcuOwnSet, bit(0));
  if (!poll(mt7927::kRomcodeIndex, 0xffff, mt7927::kMcuIdleValue, 200)) {
    log(format("mt7927: WFSYS reset timeout (ROMCODE_INDEX %04x)", rr(mt7927::kRomcodeIndex) & 0xffff));
    return false;
  }
  mt7927_sema_read(mt7927::kSemaOwnStaRep);
  return true;
}

bool Mt7902::reset_wfsys() {
  if (_mt7927) return reset_wfsys_mt7927();
  const uint32_t reg = _probe_mt7925 ? mt7925::kWfsysReset : kWfsysSwRst;
  clear(reg, kWfsysSwRstB);
  Sleep(50);
  set(reg, kWfsysSwRstB);
  return poll(reg, kWfsysSwInitDone, kWfsysSwInitDone, 500);
}

bool Mt7902::reset_and_dma(std::string &error) {
  if (_probe_mt7925) set(mt7925::kEmiCtl, mt7925::kEmiSleepProtection);
  if (!reset_wfsys()) {
    error = "WFSYS reset did not finish";
    return false;
  }
  wr(kHostIntEna, 0);
  wr(kPcieMacIntEnable, 0);
  if (_probe_mt7925 && !_proxy.set_close_ops({{kGloCfg, kGloTxDmaEn | kGloRxDmaEn, kOpClear}})) {
    error = "could not register DMA cleanup with the proxy";
    return false;
  }

  const size_t dma_pages = _probe_mt7925 ? kMt7925DmaPages : kMt7902DmaPages;
  const size_t dma_min_pages = _probe_mt7925 ? kMt7925DmaMinPages : kMt7902DmaMinPages;
  if (!_pool.pages_locked() && !_pool.init(dma_pages, dma_min_pages, error, kDmaLimit)) {
    error = "DMA memory below 4 GiB: " + error;
    return false;
  }
  log(format("%s: %zu DMA pages below 4 GiB", chip_name(), _pool.pages_locked()));

  /* mt7921_dma_init with the MT7902 / MT7925 layout */
  if (!dma_disable(true)) {
    error = "WFDMA did not go idle";
    return false;
  }
  if (!alloc_tx(_tx_data, kTxRingData, 256, _probe_mt7925 ? 4 : 32, error)) return false;
  wr(tx_ring_ext_ctrl(0), 0x4);
  if (!alloc_tx(_tx_mcu, kTxRingMcuWm, 256, 16, error)) return false;
  if (!alloc_tx(_tx_fwdl, kTxRingFwdl, 128, 16, error)) return false;
  const unsigned rx_mcu_hw = _mt7927 ? mt7927::kRxRingMcu : kRxRingMcu;
  const unsigned rx_data_hw = _mt7927 ? mt7927::kRxRingData : kRxRingData;
  if (!alloc_rx(_rx_mcu, rx_mcu_hw, 256, kRxMcuBufLen, error)) return false;
  if (!alloc_rx(_rx_data, rx_data_hw, 256, _probe_mt7925 ? kMt7925RxDataBufLen : kRxMcuBufLen, error))
    return false;
  /* mt7927_dma_init: the card writes into ring 7 too, so it must be ours. */
  if (_mt7927 && !alloc_rx(_rx_data2, mt7927::kRxRingData2, 64, kRxMcuBufLen, error)) return false;
  /* TX tokens: one page per frame in flight (TXD+TXP, then the frame). */
  _deferred_rx.clear();
  _deferred_rx_dropped = 0;
  _deferred_rx_logged = 0;
  _tx_slots.clear();
  _tx_free_slots.clear();
  _tx_dirty = false;
  const uint16_t max_slots = _probe_mt7925 ? 224 : 96;
  for (uint16_t i = 0; i < max_slots; i++) {
    DmaBuf p = _pool.alloc_page();
    if (!p) break;
    _tx_slots.push_back({p});
    _tx_free_slots.push_back(i);
  }
  if (_tx_slots.size() < 32) {
    error = "out of DMA pages for TX slots";
    return false;
  }
  _pool.trim();
  dma_enable();
  const uint32_t dma = rr(kGloCfg);
  if (_probe_mt7925 && (_proxy.failed() || (dma & 5u) != 5u)) {
    error = format("WFDMA enable did not read back (GLO_CFG %08x)", dma);
    return false;
  }
  log(format("%s: WFDMA on (GLO_CFG %08x), %zu DMA pages in use, %zu TX slots", chip_name(), dma,
             _pool.pages_used(), _tx_slots.size()));
  return !_proxy.failed();
}

/* ---- Rings ---- */

bool Mt7902::tx_raw(TxRing &r, const void *data, size_t len, unsigned timeout_ms) {
  if (len > DmaPool::kPageBytes) return false;
  const auto deadline = Clock::now() + std::chrono::milliseconds(timeout_ms);
  for (;;) {
    const unsigned done = rr(ring_reg(true, r.hw, kRingDmaIdx)) % r.n;
    const unsigned outstanding = (r.head + r.n - done) % r.n;
    if (outstanding + 1 < r.bufs.size()) break;
    if (_proxy.failed() || Clock::now() > deadline) {
      log(format("mt7902: TX ring %u stuck (cpu %u, dma %u)", r.hw, r.head, done));
      return false;
    }
    Sleep(0);
  }
  const DmaBuf &b = r.bufs[r.head % r.bufs.size()];
  std::memcpy(b.va, data, len);
  volatile Desc *d = desc_at(r.desc, r.head);
  d->buf0 = static_cast<uint32_t>(b.pa);
  d->buf1 = 0;
  d->info = 0;
  d->ctrl = static_cast<uint32_t>(len) << kDescSdLen0Shift | kDescLastSec0;
  r.head = (r.head + 1) % r.n;
  MemoryBarrier();
  wr(ring_reg(true, r.hw, kRingCpuIdx), r.head);
  return !_proxy.failed();
}

// RX writeback flags follow mt76_dma_should_drop_buf().
static bool mt7925_rx_should_drop(uint32_t ctrl, uint32_t buf1, uint32_t info) {
  if (!(ctrl & bit(7))) return (ctrl & (bit(12) | bit(14))) != 0;
  switch ((buf1 >> 12) & 0xfu) {
  case 1: return true;                 // Repeat.
  case 2: return !(info & bit(9));     // Old packet, except a valid DMA fragment.
  default: return (ctrl & bit(13)) != 0;
  }
}

bool Mt7902::rx_take(RxRing &r, std::vector<uint8_t> &out, bool defer_refill) {
  out.clear();
  const bool split_rx = is_mt7925();
  if (split_rx && !r.partial.empty()) out.swap(r.partial);
  unsigned waits = 0;
  unsigned segments = 0;
  for (;;) {
    volatile Desc *d = desc_at(r.desc, r.tail);
    const uint32_t ctrl = d->ctrl;
    if (!(ctrl & kDescDmaDone)) {
      if (split_rx) {
        out.swap(r.partial);
        return false;
      }
      if (out.empty()) return false;
      /* The rest of a frame in several segments is on its way. */
      if (++waits > 100000) {
        log(format("mt7902: RX ring %u: frame cut short after %zu bytes", r.hw, out.size()));
        return true;
      }
      Sleep(0);
      continue;
    }
    MemoryBarrier();
    const uint32_t len = (ctrl >> kDescSdLen0Shift) & kDescSdLen0Mask;
    const DmaBuf &b = r.bufs[r.tail];
    if (split_rx && (mt7925_rx_should_drop(ctrl, d->buf1, d->info) ||
                     len > r.buf_len || out.size() + len > 0xffffu)) {
      r.discard_partial = true;
      out.clear();
    }
    if (!r.discard_partial) out.insert(out.end(), b.va, b.va + std::min<uint32_t>(len, r.buf_len));
    const bool last = (ctrl & kDescLastSec0) != 0;
    d->buf0 = static_cast<uint32_t>(b.pa);
    d->buf1 = 0;
    d->info = 0;
    MemoryBarrier();
    d->ctrl = r.buf_len << kDescSdLen0Shift;
    const unsigned refilled = r.tail;
    r.tail = (r.tail + 1) % r.n;
    r.refill_pending = defer_refill;
    if (!defer_refill) {
      MemoryBarrier();
      wr(ring_reg(false, r.hw, kRingCpuIdx), refilled);
    }
    if (last) {
      if (!r.discard_partial) return true;
      r.discard_partial = false;
    }
    if (split_rx && ++segments == r.n) {
      out.swap(r.partial);
      return false;
    }
  }
}

void Mt7902::flush_rx(RxRing &r) {
  if (!r.refill_pending) return;
  MemoryBarrier();
  wr(ring_reg(false, r.hw, kRingCpuIdx), (r.tail + r.n - 1) % r.n);
  r.refill_pending = false;
}

/* ---- MCU ---- */

size_t Mt7902::mcu_rx_header_size() const {
  return sizeof(McuRxd) + (_probe_mt7925 ? mt7925::kRxHeaderExtra : 0);
}

bool Mt7902::mcu_send(const Command &cmd, const void *data, size_t len, bool wait,
                      std::vector<uint8_t> *answer, unsigned timeout_ms, bool log_timeout) {
  /* mt76_connac2_mcu_fill_message */
  _seq = static_cast<uint8_t>((_seq + 1) & 0xf);
  if (!_seq) _seq = 1;
  std::vector<uint8_t> msg;
  const uint32_t header_format = _probe_mt7925 ? kHdrFormatCmd << 14
                                              : kTxd1LongFormat | kHdrFormatCmd << 16;
  if (cmd.uni) {
    McuUniTxd u{};
    msg.resize(sizeof(u) + len);
    if (msg.size() > DmaPool::kPageBytes) return false;
    u.txd[0] = static_cast<uint32_t>(msg.size()) | kTxTypeCmd << 23 | kTxMcuPortRxQ0 << 25;
    u.txd[1] = header_format;
    u.len = static_cast<uint16_t>(msg.size() - sizeof(u.txd));
    u.cid = cmd.cid;
    u.pkt_type = kMcuPktId;
    u.seq = _seq;
    u.s2d_index = kMcuS2dH2n;
    u.option = cmd.query ? kMcuCmdUniQueryAck : kMcuCmdUniExtAck;
    if (_probe_mt7925 && cmd.cid == mt7925::kChipConfig) u.option &= ~1u;
    std::memcpy(msg.data(), &u, sizeof(u));
    if (len) std::memcpy(msg.data() + sizeof(u), data, len);
  }
  if (!cmd.uni) msg.resize(sizeof(McuTxd) + len);
  if (msg.size() > DmaPool::kPageBytes) return false;
  McuTxd t{};
  t.txd[0] = static_cast<uint32_t>(msg.size()) | kTxTypeCmd << 23 | kTxMcuPortRxQ0 << 25;
  t.txd[1] = header_format;
  t.len = static_cast<uint16_t>(msg.size() - sizeof(t.txd));
  t.pq_id = static_cast<uint16_t>(kTxPortIdxMcu << 15 | kTxMcuPortRxQ0 << 10);
  t.cid = cmd.cid;
  t.pkt_type = kMcuPktId;
  t.seq = _seq;
  t.ext_cid = cmd.ext_cid;
  if (cmd.ext_cid || cmd.ce) {
    t.set_query = cmd.query ? kMcuQQuery : kMcuQSet;
    t.ext_cid_ack = cmd.ext_cid ? 1 : 0;
  } else {
    t.set_query = kMcuQNa;
  }
  t.s2d_index = kMcuS2dH2n;
  if (!cmd.uni) {
    std::memcpy(msg.data(), &t, sizeof(t));
    if (len) std::memcpy(msg.data() + sizeof(t), data, len);
  }
  if (wait && _probe_mt7925) {
    // An RX callback can enter here before poll() posts the consumed buffers.
    flush_rx(_rx_data);
    flush_rx(_rx_mcu);
    if (_mt7927) flush_rx(_rx_data2);
  }
  if (!tx_raw(_tx_mcu, msg.data(), msg.size())) return false;
  if (!wait) return true;

  const uint8_t seq = _seq;
  const auto wait_start = Clock::now();
  const auto deadline = wait_start + std::chrono::milliseconds(timeout_ms);
  std::vector<uint8_t> frame;
  std::vector<uint8_t> data_frame;
  constexpr size_t kMaxDeferredRx = 512;
  auto drain_data_ring = [&](RxRing &r) -> bool {
    if (!r.n) return false;
    bool matched = false;
    for (unsigned i = 0; i < 64; ++i) {
      if (!rx_take(r, data_frame, true)) break;
      uint32_t rxd0 = 0;
      if (data_frame.size() >= 4) std::memcpy(&rxd0, data_frame.data(), 4);
      const uint32_t pkt_type = rxd0 >> kRxd0PktTypeShift;
      const bool fw_data = pkt_type == kPktTypeRxEvent && ((rxd0 >> 16) & 15u) == 1;
      if (!cmd.wait_nic_capability && pkt_type == kPktTypeRxEvent && !fw_data &&
          data_frame.size() >= mcu_rx_header_size()) {
        const uint8_t rx_seq = data_frame[offsetof(McuRxd, seq) + mt7925::kRxHeaderExtra];
        if (rx_seq == seq) {
          if (answer) *answer = std::move(data_frame);
          matched = true;
          break;
        }
      }
      if (pkt_type == kPktTypeTxrxNotify || (pkt_type == kPktTypeRxEvent && !fw_data) ||
          _deferred_rx.size() < kMaxDeferredRx) {
        _deferred_rx.push_back(std::move(data_frame));
      } else {
        ++_deferred_rx_dropped;
      }
    }
    flush_rx(r);
    return matched;
  };
  unsigned idle = 0;
  while (Clock::now() < deadline) {
    if (!rx_take(_rx_mcu, frame)) {
      if (_probe_mt7925) {
        /* Keep the 256-slot monitor data RX ring refilled while waiting on
         * WM firmware so Connac3 WFDMA/PSE cannot backpressure MCU replies;
         * defer callbacks to poll() so _on_rx cannot re-enter mcu_send(). */
        if (drain_data_ring(_rx_data) || (_mt7927 && drain_data_ring(_rx_data2))) {
          log(format("%s: MCU reply %s%02x/%02x (seq %u) arrived on data RX ring",
                     chip_name(), cmd.uni ? "UNI " : "", cmd.cid, cmd.ext_cid, seq));
          return true;
        }
        if (Clock::now() - wait_start < std::chrono::milliseconds(4)) YieldProcessor();
        else Sleep(1);
      } else if (++idle > 64) {
        Sleep(1);
      }
      continue;
    }
    idle = 0;
    if (cmd.wait_nic_capability) {
      const auto reply = mt7925::nic_capability_reply(frame, seq);
      switch (reply.kind) {
      case mt7925::NicReplyKind::data:
        frame.resize(reply.bytes);
        if (answer) *answer = std::move(frame);
        return true;
      case mt7925::NicReplyKind::rejected:
        log(format("mt7925: firmware rejected NIC_CAPA (status %08x)", reply.status));
        return false;
      case mt7925::NicReplyKind::malformed:
        log("mt7925: malformed NIC_CAPA reply");
        return false;
      case mt7925::NicReplyKind::unrelated:
        break; // Forward through the normal unmatched-frame path below.
      case mt7925::NicReplyKind::ack:
        continue; // A successful command acknowledgement carries no capabilities.
      }
    } else if (frame.size() >= mcu_rx_header_size()) {
      const auto *rxd = reinterpret_cast<const McuRxd *>(frame.data());
      const uint8_t rx_seq = _probe_mt7925 ? frame[offsetof(McuRxd, seq) + mt7925::kRxHeaderExtra]
                                         : rxd->seq;
      const bool fw_data = _probe_mt7925 && ((rxd->rxd[0] >> 16) & 15u) == 1;
      if ((rxd->rxd[0] >> kRxd0PktTypeShift) == kPktTypeRxEvent && !fw_data && rx_seq == seq) {
        if (answer) *answer = std::move(frame);
        return true;
      }
    }
    if (_probe_mt7925 && frame.size() >= 4) {
      uint32_t rxd0 = 0;
      std::memcpy(&rxd0, frame.data(), 4);
      const uint32_t pkt_type = rxd0 >> kRxd0PktTypeShift;
      const bool fw_data = pkt_type == kPktTypeRxEvent && ((rxd0 >> 16) & 15u) == 1;
      if (fw_data || pkt_type == kPktTypeNormal || pkt_type == kPktTypeNormalMcu) {
        if (_deferred_rx.size() < kMaxDeferredRx) _deferred_rx.push_back(std::move(frame));
        else ++_deferred_rx_dropped;
        continue;
      }
    }
    handle_rx(frame);
  }
  if (!log_timeout) return false;
  log(format("%s: no answer to MCU command %s%02x/%02x (seq %u); WM ring cpu %u dma %u, event ring cpu %u dma %u tail %u, data ring cpu %u dma %u tail %u (deferred_drop %llu)",
             chip_name(), cmd.uni ? "UNI " : "", cmd.cid, cmd.ext_cid, seq, rr(ring_reg(true, _tx_mcu.hw, kRingCpuIdx)),
             rr(ring_reg(true, _tx_mcu.hw, kRingDmaIdx)), rr(ring_reg(false, _rx_mcu.hw, kRingCpuIdx)),
             rr(ring_reg(false, _rx_mcu.hw, kRingDmaIdx)), _rx_mcu.tail, rr(ring_reg(false, _rx_data.hw, kRingCpuIdx)),
             rr(ring_reg(false, _rx_data.hw, kRingDmaIdx)), _rx_data.tail,
             static_cast<unsigned long long>(_deferred_rx_dropped)));
  return false;
}

void Mt7902::poll_events() {
  std::vector<uint8_t> frame;
  while (rx_take(_rx_mcu, frame))
    handle_rx(frame);
}

int Mt7902::patch_sem(bool get) { /* mt76_connac_mcu_patch_sem_ctrl */
  const uint32_t op = get ? kPatchSemGet : kPatchSemRelease;
  std::vector<uint8_t> answer;
  Command c;
  c.cid = kMcuCmdPatchSemControl;
  if (!mcu_send(c, &op, sizeof(op), true, &answer)) return -1;
  /* mt7921_mcu_parse_response: the status byte follows the RXD less 4. */
  const size_t status = mcu_rx_header_size() - 4;
  return answer.size() > status ? answer[status] : -1;
}

bool Mt7902::init_download(uint32_t addr, uint32_t len, uint32_t mode) {
  const uint32_t req[3] = {addr, len, mode};
  Command c;
  const bool patch = addr == kMcuPatchAddress || addr == 0x900000 ||
                     (_probe_mt7925 && addr == mt7925::kPatchAddress);
  c.cid = patch ? kMcuCmdPatchStartReq : kMcuCmdTargetAddressLenReq;
  return mcu_send(c, req, sizeof(req), true);
}

bool Mt7902::send_scatter(const uint8_t *data, size_t len) { /* __mt76_mcu_send_firmware */
  while (len) {
    const size_t n = std::min(len, kScatterChunk);
    if (!tx_raw(_tx_fwdl, data, n)) return false;
    data += n;
    len -= n;
  }
  return true;
}

bool Mt7902::send_patch(const std::vector<uint8_t> &fw, std::string &error) {
  /* mt76_connac2_load_patch */
  const int sem = patch_sem(true);
  if (sem == kPatchIsDl) {
    log(format("%s: ROM patch already in place", chip_name()));
    return true;
  }
  if (sem != kPatchNotDlSemSuccess) {
    error = format("patch semaphore refused (%d)", sem);
    return false;
  }
  bool ok = false;
  do {
    if (_probe_mt7925) {
      // Check every Connac3 descriptor before sending the first section to the MCU.
      mtk_patch_image image{};
      if (!mtk_patch_open(fw.data(), fw.size(), &image)) {
        error = "MT7925 ROM patch has an invalid section table or payload range";
        break;
      }
    }
    if (fw.size() < sizeof(PatchHdr)) {
      error = "ROM patch file too short";
      break;
    }
    const auto *hdr = reinterpret_cast<const PatchHdr *>(fw.data());
    const uint32_t n_region = be32(hdr->desc.n_region);
    if (n_region > (fw.size() - sizeof(PatchHdr)) / sizeof(PatchSec)) {
      error = "ROM patch header names too many sections";
      break;
    }
    log(format("%s: ROM patch %.15s, platform %.4s, HW/SW %08x, %u sections", chip_name(), hdr->build_date,
               hdr->platform, be32(hdr->hw_sw_ver), n_region));
    bool sections_ok = true;
    for (uint32_t i = 0; i < n_region && sections_ok; i++) {
      const auto *sec = reinterpret_cast<const PatchSec *>(fw.data() + sizeof(PatchHdr) + i * sizeof(PatchSec));
      const uint32_t addr = be32(sec->addr), len = be32(sec->len), offs = be32(sec->offs);
      const uint32_t info = be32(sec->sec_key_idx);
      if ((be32(sec->type) & kPatchSecTypeMask) != kPatchSecTypeInfo || offs > fw.size() ||
          len > fw.size() - offs) {
        error = format("ROM patch section %u is malformed", i);
        sections_ok = false;
        break;
      }
      uint32_t mode = kDlModeNeedRsp; /* mt76_connac2_get_data_mode */
      if (info != kPatchSecNotSupport) {
        switch (info >> kPatchSecEncTypeShift) {
        case kPatchSecEncTypePlain:
          break;
        case kPatchSecEncTypeAes:
          mode |= kDlModeEncrypt | (((info & kPatchSecEncAesKeyMask) << kDlModeKeyIdxShift) & 0x6) |
                  kDlModeResetSecIv;
          break;
        case kPatchSecEncTypeScramble:
          mode |= kDlModeEncrypt | kDlConfigEncryModeSel | kDlModeResetSecIv;
          break;
        default:
          log("mt7902: unknown patch encryption type");
        }
      }
      log(format("%s: patch section %u: %u bytes to %08x, mode %08x", chip_name(), i, len, addr, mode));
      if (!init_download(addr, len, mode)) {
        error = format("download request for patch section %u failed", i);
        sections_ok = false;
      } else if (!send_scatter(fw.data() + offs, len)) {
        error = format("sending patch section %u failed", i);
        sections_ok = false;
      }
    }
    if (!sections_ok) break;
    const uint32_t finish = 0; /* check_crc 0 */
    Command c;
    c.cid = kMcuCmdPatchFinishReq;
    if (!mcu_send(c, &finish, sizeof(finish), true)) {
      error = "the firmware did not take the patch";
      break;
    }
    ok = true;
  } while (false);
  const int rel = patch_sem(false);
  if (rel != kPatchRelSemSuccess) {
    if (ok) error = format("patch semaphore release failed (%d)", rel);
    return false;
  }
  return ok;
}

bool Mt7902::send_ram(const std::vector<uint8_t> &fw, std::string &error) {
  /* mt76_connac2_load_ram / mt76_connac_mcu_send_ram_firmware (WM only) */
  if (fw.size() < sizeof(FwTrailer)) {
    error = "RAM firmware file too short";
    return false;
  }
  const auto *tr = reinterpret_cast<const FwTrailer *>(fw.data() + fw.size() - sizeof(FwTrailer));
  const size_t regions_at = fw.size() - sizeof(FwTrailer) - tr->n_region * sizeof(FwRegion);
  if (tr->n_region * sizeof(FwRegion) > fw.size() - sizeof(FwTrailer)) {
    error = "RAM firmware trailer names too many regions";
    return false;
  }
  _fw_version = format("%.10s-%.15s", tr->fw_ver, tr->build_date);
  log(format("%s: WM firmware %s, chip %02x eco %02x, %u regions", chip_name(), _fw_version.c_str(),
             tr->chip_id, tr->eco_code, tr->n_region));
  size_t offset = 0;
  uint32_t override = 0;
  for (unsigned i = 0; i < tr->n_region; i++) {
    const auto *region = reinterpret_cast<const FwRegion *>(fw.data() + regions_at + i * sizeof(FwRegion));
    const uint32_t len = region->len, addr = region->addr;
    if (offset + len > regions_at) {
      error = format("RAM firmware region %u runs past the data", i);
      return false;
    }
    if (!(region->feature_set & kFwFeatureNonDl)) {
      if (region->feature_set & kFwFeatureOverrideAddr) override = addr;
      uint32_t mode = kDlModeNeedRsp; /* mt76_connac_mcu_gen_dl_mode */
      if (region->feature_set & kFwFeatureSetEncrypt) mode |= kDlModeEncrypt | kDlModeResetSecIv;
      if (region->feature_set & kFwFeatureEncryMode) mode |= kDlConfigEncryModeSel;
      mode |= ((region->feature_set >> kFwFeatureSetKeyIdxShift) & 3u) << kDlModeKeyIdxShift;
      log(format("%s: firmware region %u: %u bytes to %08x, mode %08x", chip_name(), i, len, addr, mode));
      if (!init_download(addr, len, mode)) {
        error = format("download request for firmware region %u failed", i);
        return false;
      }
      if (!send_scatter(fw.data() + offset, len)) {
        error = format("sending firmware region %u failed", i);
        return false;
      }
    }
    offset += len;
  }
  const uint32_t start[2] = {override ? kFwStartOverride : 0u, override};
  Command c;
  c.cid = kMcuCmdFwStartReq;
  if (!mcu_send(c, start, sizeof(start), true)) {
    error = "the firmware did not start";
    return false;
  }
  return true;
}

bool Mt7902::load_firmware(const std::string &firmware_dir, std::string &error) {
  /* mt7921e_mcu_init: driver own through the L1 window, no L0s */
  if (_probe_mt7925) {
    wr(kConnOnLpctl, kLpcrHostSetOwn);
    if (!poll(kConnOnLpctl, kLpcrHostOwnSync, kLpcrHostOwnSync, 500)) {
      error = "MT7925 firmware ownership did not settle before download";
      return false;
    }
    wr(kConnOnLpctl, kLpcrHostClrOwn);
    if (!poll(kConnOnLpctl, kLpcrHostOwnSync, 0, 500)) {
      error = "MT7925 driver ownership did not settle before download";
      return false;
    }
  } else {
    l1_wr(kTopLpcrHostBand0, kTopLpcrHostDrvOwn);
    bool owned = false;
    for (int i = 0; i < 500 && !owned; i++) {
      owned = !(l1_rr(kTopLpcrHostBand0) & kTopLpcrHostFwOwn);
      if (!owned) Sleep(1);
    }
    if (!owned) {
      error = "timeout for driver own";
      return false;
    }
    rmw(kPcieMacPm, kPcieMacPmL0sDis, kPcieMacPmL0sDis);
    wr(kSwdefMode, 0);
  }

  std::vector<uint8_t> patch, ram;
  const std::string patch_path = firmware_dir + "\\" +
      (_mt7927 ? mt7927::kPatchFile : _probe_mt7925 ? mt7925::kPatchFile : "WIFI_MT7902_patch_mcu_1_1_hdr.bin");
  const std::string ram_path = firmware_dir + "\\" +
      (_mt7927 ? mt7927::kRamFile : _probe_mt7925 ? mt7925::kRamFile : "WIFI_RAM_CODE_MT7902_1.bin");
  if (!read_file(patch_path, patch) || !read_file(ram_path, ram)) {
    error = format("cannot read the %s firmware in %s", chip_name(), firmware_dir.c_str());
    return false;
  }

  /* mt792x_load_firmware */
  const uint8_t power[4] = {1, 0, 0, 0};
  Command restart;
  restart.cid = kMcuCmdNicPowerCtrl;
  mcu_send(restart, power, sizeof(power), false);
  if (!poll(kConnOnMisc, kTopMiscFwState, kTopMisc2FwPwrOn, 1000))
    log(format("mt7902: MCU is not ready for firmware download (MISC %08x)", rr(kConnOnMisc)));
  if (!send_patch(patch, error)) return false;
  if (!send_ram(ram, error)) return false;
  if (!poll(kConnOnMisc, kTopMisc2FwN9Rdy, kTopMisc2FwN9Rdy, 1500)) {
    error = format("timeout for initializing firmware (MISC %08x)", rr(kConnOnMisc));
    return false;
  }
  log(format("%s: firmware ready bit set", chip_name()));
  return true;
}

bool Mt7902::query_capabilities(std::string &error) { /* mt7921_mcu_get_nic_capability */
  if (_probe_mt7925) {
    const uint16_t req[] = {0, 0, mt7925::kNicCapabilityTag, 4};
    std::vector<uint8_t> response;
    Command cmd = uni_cmd(mt7925::kChipConfig);
    cmd.wait_nic_capability = true;
    if (!mcu_send(cmd, req, sizeof(req), true, &response)) {
      error = "MT7925 UNI CHIP_CONFIG NIC_CAPA request failed";
      return false;
    }
    size_t at = mcu_rx_header_size();
    const auto le16 = [&](size_t offset) {
      return static_cast<unsigned>(response[offset] | (response[offset + 1] << 8));
    };
    if (response.size() >= at + 4) {
      const unsigned elements = le16(at);
      at += 4;
      for (unsigned i = 0; i < elements && response.size() - at >= 4; ++i) {
        const unsigned tag = le16(at);
        const unsigned length = le16(at + 2);
        if (length < 4 || length > response.size() - at) break;
        if (tag == kNicCapMacAddr && length >= 10) {
          std::memcpy(_mac, &response[at + 4], sizeof(_mac));
          if (!(_mac[0] & 1u) && std::any_of(std::begin(_mac), std::end(_mac),
                                             [](uint8_t value) { return value != 0; })) {
            log(format("%s: DMA round-trip verified by NIC_CAPA (%u TLVs, valid MAC)", chip_name(), elements));
            return true;
          }
          break;
        }
        at += length;
      }
    }
    error = "MT7925 NIC_CAPA reply had no valid MAC TLV";
    return false;
  }
  Command c;
  c.cid = kMcuCeCmdGetNicCapab;
  c.ce = true;
  std::vector<uint8_t> a;
  if (!mcu_send(c, nullptr, 0, true, &a)) {
    error = "no answer to GET_NIC_CAPAB";
    return false;
  }
  size_t at = sizeof(McuRxd);
  if (a.size() < at + 4) {
    error = "short GET_NIC_CAPAB answer";
    return false;
  }
  const unsigned n = a[at] | a[at + 1] << 8;
  at += 4;
  for (unsigned i = 0; i < n && at + 8 <= a.size(); i++) {
    uint32_t type, len;
    std::memcpy(&type, &a[at], 4);
    std::memcpy(&len, &a[at + 4], 4);
    at += 8;
    if (len > a.size() - at) break;
    if (type == kNicCapMacAddr && len >= 6) std::memcpy(_mac, &a[at], 6);
    at += len;
  }
  log(format("mt7902: MAC address %02x:%02x:%02x:%02x:%02x:%02x (%u capability elements)", _mac[0],
             _mac[1], _mac[2], _mac[3], _mac[4], _mac[5], n));
  return true;
}

bool Mt7902::open(const std::string &firmware_dir, std::string &error) {
  return attach(error) && reset_and_dma(error) && load_firmware(firmware_dir, error) &&
         query_capabilities(error);
}

void Mt7902::close() {
  _deferred_rx.clear();
  _deferred_rx_dropped = 0;
  _deferred_rx_logged = 0;
  if (!_proxy.is_open() || !_owned) return;
  if (_dma_on && !dma_disable(true) && _probe_mt7925) reset_wfsys();
  /* Back to the firmware, which may then sleep. */
  wr(kConnOnLpctl, kLpcrHostSetOwn);
  _owned = false;
}
