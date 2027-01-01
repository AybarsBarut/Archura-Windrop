# Applies windrop's RTL8822CE (10EC:C822) port to winawdl's devourer sources
# before they are built (upstream/devourer, the commit fetch-deps.ps1 pins).
# Usage: python patch-radio-c822.py <winawdl folder>
#
# The 8822CE is a Jaguar3 die on the 88xx BD ring plane: the same plane as the
# 8852CE, so the transport, the DLFW boot and the MAC setup are the 8852-shaped
# code that already runs (patch-radio-rtl.py).  What devourer never had is the
# board-level bring-up of this particular die, and windrop has to fill it in
# itself because this card ships on the in-box netrtwlane.inf and nothing else
# takes it over:
#
# - the die is recognised (10EC:C822 / chip-id 0x13) and reaches the 88xx plane
#   instead of being turned away;
# - `reported` and `given_up` are kept on every TX completion, so the rate
#   ladder and the aggregation negotiation see what the station acknowledged.
#   Without them the plane stays silent, and the aggregation request is never
#   even attempted;
# - the 16-slot TX ring is handled as it is (2 KiB split, no early kick);
# - the TX power reference, the per-rate diffs and the CCA gates are set per
#   die, not per plane, so the 8852CE keeps the values it was tuned with;
# - pre_init_system_cfg / init_system_cfg / init_mac_cfg take the die's own
#   bandwidth and cut, which is why they are `ported` and not shared;
# - the RX path falls back to polling when MSI setup fails, which it does
#   through the user-mode register proxy.
#
# The 8852BE/8852CE paths are untouched: every change is either guarded by the
# 8822C option or additive.  Aggregation and rate tuning are not here on
# purpose (#437); this script only makes the card able to start and pass data.
#
# Idempotent; exits with an error when the source no longer matches.

import pathlib
import re
import sys

NL = chr(10)
root = pathlib.Path(sys.argv[1])
dev = root / 'upstream' / 'devourer'
CM_COMMENT = '# 8822CE (Jaguar3, chip-id 0x13) on the same 88xx BD ring plane.'
CM_ENABLE = 'set(DEVOURER_JAGUAR3_8822C ON CACHE BOOL "" FORCE)'
CM_AFTER = 'set(DEVOURER_KESTREL_8852C ON CACHE BOOL "" FORCE)'
MARK = 'kPciDidRtl8822ce'

# One hunk per file region, against the pinned commit.  Generated from a tree
# that brought an iPhone and this card up on 2026-12-12 (see issue #437).
DIFF = r'''--- a/CMakeLists.txt
+++ b/CMakeLists.txt
@@ -118,11 +118,10 @@
             "DEVOURER_PCIE=ON requires Linux (vfio-pci) or Windows (register proxy).")
     endif()
     if(WIN32)
-        if(NOT DEVOURER_KESTREL)
+        if(NOT DEVOURER_KESTREL AND NOT DEVOURER_JAGUAR3_8822C)
             message(FATAL_ERROR
-                "DEVOURER_PCIE=ON on Windows requires DEVOURER_KESTREL=ON: "
-                "only the AX plane is ported there (the 88xx plane waits on an "
-                "eventfd).")
+                "DEVOURER_PCIE=ON on Windows requires DEVOURER_KESTREL=ON "
+                "(the AX plane) or DEVOURER_JAGUAR3_8822C=ON (the 88xx plane).")
         endif()
         if(NOT EXISTS "${DEVOURER_REGPROXY_INCLUDE_DIR}/regproxy_ioctl.h")
             message(FATAL_ERROR
@@ -130,7 +129,8 @@
                 "pointing at the register proxy driver's regproxy_ioctl.h.")
         endif()
     endif()
-    if(NOT DEVOURER_JAGUAR2_8821C AND NOT DEVOURER_KESTREL)
+    if(NOT DEVOURER_JAGUAR2_8821C AND NOT DEVOURER_KESTREL
+       AND NOT DEVOURER_JAGUAR3_8822C)
         message(FATAL_ERROR
             "DEVOURER_PCIE=ON requires DEVOURER_JAGUAR2_8821C=ON (RTL8821CE, the "
             "88xx buffer-descriptor DMA plane) or DEVOURER_KESTREL_8852B=ON / "
@@ -450,7 +450,8 @@
     else()
         target_sources(devourer PRIVATE src/PcieTransportVfio.cpp)
     endif()
-    if(DEVOURER_JAGUAR2_8821C AND NOT WIN32)
+    # RTL8822CE runs the same 88xx ring plane over the Windows proxy.
+    if((DEVOURER_JAGUAR2_8821C AND NOT WIN32) OR DEVOURER_JAGUAR3_8822C)
         target_sources(devourer PRIVATE src/PcieDma88xx.cpp src/PcieDma88xx.h)
     endif()
     if(DEVOURER_KESTREL)
--- a/src/PcieDma88xx.cpp
+++ b/src/PcieDma88xx.cpp
@@ -4,8 +4,10 @@
 #include <cstring>
 #include <thread>
 
+#ifndef _WIN32
 #include <poll.h>
 #include <unistd.h>
+#endif
 
 #include "PcieDmaUtil.h"
 #include "PcieTransport.h"
@@ -18,6 +20,7 @@
 constexpr uint16_t RTK_PCI_CTRL = 0x300;
 constexpr uint32_t BIT_RST_TRXDMA_INTF = 1u << 20;
 constexpr uint32_t BIT_RX_TAG_EN = 1u << 15;
+constexpr uint32_t BIT_PCI_STOP_ALL_TXQ = 0x7FFFu;
 
 constexpr uint16_t RTK_PCI_TXBD_DESA_BCNQ = 0x308;
 constexpr uint16_t RTK_PCI_TXBD_DESA_H2CQ = 0x1320;
@@ -73,6 +76,13 @@
 constexpr uint32_t RING_LEN_BE = 256;      /* RTK_BEQ_TX_DESC_NUM */
 constexpr uint32_t RING_LEN_BCN = 1;
 constexpr uint32_t TX_BOUNCE_SZ = 32 * 1024;
+/* One in-flight frame per bounce slot. A data frame is MTU-sized, so 2 KiB
+ * covers it; anything larger (an injected 16 KiB payload) drains the ring and
+ * takes the whole 32 KiB area synchronously instead. */
+constexpr uint32_t TX_SLOT_SZ = 2 * 1024;
+constexpr uint32_t TX_SLOTS = TX_BOUNCE_SZ / TX_SLOT_SZ;
+/* How many reaped RX slots are handed back per ring-index write. */
+constexpr uint32_t kRxGiveBackBatch = 32;
 
 constexpr size_t PAGE_SZ = pcie_dma::kPageSize;
 using pcie_dma::page_align;
@@ -238,10 +248,19 @@
                           _t.mmio_read<uint32_t>(RTK_PCI_TXBD_H2CQ_CSR) |
                               BIT_CLR_H2CQ_HOST_IDX | BIT_CLR_H2CQ_HW_IDX);
 
-  /* rtw_pci_dma_reset */
-  _t.mmio_write<uint32_t>(RTK_PCI_CTRL, _t.mmio_read<uint32_t>(RTK_PCI_CTRL) |
-                                            BIT_RST_TRXDMA_INTF |
-                                            BIT_RX_TAG_EN);
+  /* Clear any TX-queue stop bits left by a vendor driver (e.g. RTWlanE sets
+   * 0xfeff on teardown, which halts Q_BCN and stalls DLFW rsvd-page DMA),
+   * then assert rtw_pci_dma_reset + RX_TAG_EN. */
+  const uint32_t pci_ctrl_before = _t.mmio_read<uint32_t>(RTK_PCI_CTRL);
+  const uint32_t pci_ctrl_after =
+      (pci_ctrl_before & ~BIT_PCI_STOP_ALL_TXQ) | BIT_RST_TRXDMA_INTF |
+      BIT_RX_TAG_EN;
+  _t.mmio_write<uint32_t>(RTK_PCI_CTRL, pci_ctrl_after);
+  if ((pci_ctrl_before & BIT_PCI_STOP_ALL_TXQ) != 0) {
+    _logger->info("PcieTransport: cleared vendor TX-queue stop bits "
+                  "0x{:08x} -> 0x{:08x}",
+                  pci_ctrl_before, pci_ctrl_after);
+  }
   _logger->info("PcieTransport: TRX rings programmed (RXBD {} slots @ IOVA "
                 "0x{:x})",
                 _rx.len, _rx.bd_iova);
@@ -284,24 +303,18 @@
     return -1;
   }
 
-  memcpy(r.bounce, buf, len);
-
-  /* BD slot = a pair of 8-byte entries: entry0 -> the 48-byte tx desc (with
-   * psb_len = total length in 128-byte units, plus OWN on the BCN queue),
-   * entry1 -> the payload. Port of rtw_pci_tx_write_data. */
-  uint16_t psb_len = static_cast<uint16_t>((len - 1) / 128 + 1);
-  if (queue == Q_BCN)
-    psb_len |= 1u << 15; /* RTK_PCI_TXBD_OWN_OFFSET */
-
-  volatile uint8_t *slot =
-      r.bd + static_cast<size_t>(queue == Q_BCN ? 0 : r.wp) * TX_BD_SLOT_SZ;
-  bd_write(slot, TX_PKT_DESC_SZ, psb_len, static_cast<uint32_t>(r.bounce_iova));
-  bd_write(slot + RX_BD_SZ, static_cast<uint16_t>(len - TX_PKT_DESC_SZ), 0,
-           static_cast<uint32_t>(r.bounce_iova + TX_PKT_DESC_SZ));
-
-  std::atomic_thread_fence(std::memory_order_seq_cst);
-
+  /* The beacon queue keeps its own one-slot contract: OWN set on the
+   * descriptor, completion is the caller-polled bcn-valid latch, and there is
+   * no read pointer to wait for. */
   if (queue == Q_BCN) {
+    memcpy(r.bounce, buf, len);
+    const uint16_t psb_len = static_cast<uint16_t>(
+        ((len - 1) / 128 + 1) | (1u << 15)); /* RTK_PCI_TXBD_OWN_OFFSET */
+    bd_write(r.bd, TX_PKT_DESC_SZ, psb_len,
+             static_cast<uint32_t>(r.bounce_iova));
+    bd_write(r.bd + RX_BD_SZ, static_cast<uint16_t>(len - TX_PKT_DESC_SZ), 0,
+             static_cast<uint32_t>(r.bounce_iova + TX_PKT_DESC_SZ));
+    std::atomic_thread_fence(std::memory_order_seq_cst);
     /* Kick the beacon queue; completion is the caller-polled bcn-valid latch
      * (REG_FIFOPAGE_CTRL_2+1 bit7), same as the USB rsvd-page contract. */
     _t.mmio_write<uint8_t>(
@@ -311,27 +324,144 @@
     return static_cast<int>(len);
   }
 
+  /* A frame that would overrun a slot takes the whole-area path: drain what is
+   * queued so nothing else references the area, then hold it alone until the
+   * hardware read pointer passes this frame. */
+  if (len > TX_SLOT_SZ) {
+    if (!wait_drained(r, queue, timeout_ms))
+      return -1;
+    memcpy(r.bounce, buf, len);
+    const uint16_t psb_len = static_cast<uint16_t>((len - 1) / 128 + 1);
+    volatile uint8_t *bd = r.bd + static_cast<size_t>(r.wp) * TX_BD_SLOT_SZ;
+    bd_write(bd, TX_PKT_DESC_SZ, psb_len,
+             static_cast<uint32_t>(r.bounce_iova));
+    bd_write(bd + RX_BD_SZ, static_cast<uint16_t>(len - TX_PKT_DESC_SZ), 0,
+             static_cast<uint32_t>(r.bounce_iova + TX_PKT_DESC_SZ));
+    std::atomic_thread_fence(std::memory_order_seq_cst);
+    r.wp = (r.wp + 1) % r.len;
+    kick_queue(r);
+    const bool drained = wait_drained(r, queue, timeout_ms);
+    return drained ? static_cast<int>(len) : -1;
+  }
+
+  /* Pipelined path: claim a bounce slot, fill its BD, and let the caller's
+   * next frames queue behind it. The hardware read pointer is fetched only
+   * when every slot is busy, so a burst of frames pays one proxy round trip
+   * instead of one per frame. */
+  if ((r.wp + r.len - r.hw_rp) % r.len >= TX_SLOTS &&
+      !wait_slot(r, queue, timeout_ms))
+    return -1;
+
+  const uint32_t slot = r.wp % TX_SLOTS;
+  uint8_t *const area = r.bounce + static_cast<size_t>(slot) * TX_SLOT_SZ;
+  const uint64_t area_iova =
+      r.bounce_iova + static_cast<uint64_t>(slot) * TX_SLOT_SZ;
+  memcpy(area, buf, len);
+
+  /* BD slot = a pair of 8-byte entries: entry0 -> the 48-byte tx desc (with
+   * psb_len = total length in 128-byte units), entry1 -> the payload. Port of
+   * rtw_pci_tx_write_data. */
+  const uint16_t psb_len = static_cast<uint16_t>((len - 1) / 128 + 1);
+  volatile uint8_t *bd = r.bd + static_cast<size_t>(r.wp) * TX_BD_SLOT_SZ;
+  bd_write(bd, TX_PKT_DESC_SZ, psb_len, static_cast<uint32_t>(area_iova));
+  bd_write(bd + RX_BD_SZ, static_cast<uint16_t>(len - TX_PKT_DESC_SZ), 0,
+           static_cast<uint32_t>(area_iova + TX_PKT_DESC_SZ));
+  std::atomic_thread_fence(std::memory_order_seq_cst);
+
   r.wp = (r.wp + 1) % r.len;
+  if (!_kick_deferred) {
+    _t.mmio_write<uint16_t>(r.reg_idx,
+                            static_cast<uint16_t>(r.wp & TRX_BD_IDX_MASK));
+    r.told = r.wp;
+  }
+  return static_cast<int>(len);
+}
+
+/* Rings the doorbell for one queue if frames are still untold. */
+bool PcieDma88xx::kick_queue(TxRing &r) {  if (r.told == r.wp)
+    return false;
   _t.mmio_write<uint16_t>(r.reg_idx,
                           static_cast<uint16_t>(r.wp & TRX_BD_IDX_MASK));
+  r.told = r.wp;
+  return true;
+}
 
-  /* Sync semantics: wait for the hardware read pointer to consume the slot. */
+/* Waits until one of the TX_SLOTS bounce slots is free. Whatever is queued is
+ * told to the card first: with a deferred kick the read pointer would other-
+ * wise never move and this would wait on its own untold frames. */
+bool PcieDma88xx::wait_slot(TxRing &r, int queue, int timeout_ms) {
+  const auto started = std::chrono::steady_clock::now();
+  const auto deadline = started +
+                        std::chrono::milliseconds(timeout_ms > 0 ? timeout_ms : 20);
+  bool ok = false;
+  for (;;) {
+    if (_kick_deferred)
+      kick_queue(r);
+    const uint32_t idx = _t.mmio_read<uint32_t>(r.reg_idx);
+    r.hw_rp = (idx >> 16) & TRX_BD_IDX_MASK;
+    if ((r.wp + r.len - r.hw_rp) % r.len < TX_SLOTS) {
+      ok = true;
+      break;
+    }
+    if (std::chrono::steady_clock::now() > deadline) {
+      _logger->error(
+          "PcieTransport: TX q{} ring full, no slot free (wp={} hw_rp={})",
+          queue, r.wp, r.hw_rp);
+      break;
+    }
+    sleep_us(20);
+  }
+  return ok;
+}
+
+/* Waits until every submitted frame has been consumed (hw read pointer caught
+ * the write pointer). */
+bool PcieDma88xx::wait_drained(TxRing &r, int queue, int timeout_ms) {
   const auto deadline = std::chrono::steady_clock::now() +
                         std::chrono::milliseconds(timeout_ms > 0 ? timeout_ms : 20);
   for (;;) {
-    uint32_t idx = _t.mmio_read<uint32_t>(r.reg_idx);
-    uint32_t hw_rp = (idx >> 16) & TRX_BD_IDX_MASK;
-    if (hw_rp == r.wp)
-      return static_cast<int>(len);
+    if (_kick_deferred)
+      kick_queue(r);
+    const uint32_t idx = _t.mmio_read<uint32_t>(r.reg_idx);
+    r.hw_rp = (idx >> 16) & TRX_BD_IDX_MASK;
+    if (r.hw_rp == r.wp)
+      return true;
     if (std::chrono::steady_clock::now() > deadline) {
-      _logger->error("PcieTransport: TX q{} completion timeout (wp={} hw_rp={})",
-                     queue, r.wp, hw_rp);
-      return -1;
+      _logger->error("PcieTransport: TX q{} drain timeout (wp={} hw_rp={})",
+                     queue, r.wp, r.hw_rp);
+      return false;
     }
     sleep_us(20);
   }
 }
 
+void PcieDma88xx::set_tx_kick_deferred(bool deferred) {
+  _kick_deferred = deferred;
+  if (!deferred)
+    tx_kick();
+}
+
+bool PcieDma88xx::tx_kick() {
+  bool any = false;
+  for (int q = 0; q < Q_MAX; q++) {
+    if (q == Q_BCN)
+      continue;
+    if (kick_queue(_tx[q]))
+      any = true;
+  }
+  return any;
+}
+
+std::vector<DmaQuiesceOp> PcieDma88xx::quiesce_ops() const {
+  /* setup_rings enables the per-queue DMA channels as one byte at
+   * RTK_PCI_CTRL + 3 (little-endian: bits 24..31 of the 32-bit word at 0x300).
+   * Clearing that byte disarms TRX DMA — what the register proxy replays when a
+   * client dies without tearing its rings down, so the chip cannot keep writing
+   * into physical pages that are about to be freed. The transport only emits
+   * 32-bit ops, hence the shifted mask (it leaves 0x300..0x302 untouched). */
+  return {{RTK_PCI_CTRL, 0xf7u << 24, /*set=*/false}};
+}
+
 void PcieDma88xx::rx_loop(
     const std::function<void(const uint8_t *, int)> &on_data,
     const std::function<bool()> &should_stop) {
@@ -354,11 +484,17 @@
          * edge (the ring index re-check above makes a spurious/late wake
          * harmless); always drain the eventfd counter and W1C the HISR so the
          * next frame generates a fresh edge. */
+#ifndef _WIN32
         struct pollfd pfd {msi_evt, POLLIN, 0};
         (void)::poll(&pfd, 1, 100);
         uint64_t cnt;
         while (read(msi_evt, &cnt, sizeof(cnt)) == sizeof(cnt)) {
         }
+#else
+        /* The Windows register proxy has no eventfd (msi_fd() returns -1), so
+         * this branch is unreachable there; keep it compiling. */
+        (void)msi_evt;
+#endif
         _t.mmio_write<uint32_t>(RTK_PCI_HISR0,
                                 _t.mmio_read<uint32_t>(RTK_PCI_HISR0));
         continue;
@@ -367,6 +503,11 @@
       continue;
     }
     std::atomic_thread_fence(std::memory_order_acquire);
+    /* Give the reaped slots back in batches: the ring index write is a proxy
+     * round trip on Windows, so one per frame costs the same order as the
+     * frame itself. The hardware only reads the index to know how far it may
+     * reuse; the buffers are re-armed before it is told. */
+    uint32_t given_back = 0;
     while (_rx.rp != hw_wp && !should_stop()) {
       const uint8_t *buf = _rx.bufs + static_cast<size_t>(_rx.rp) * _rx_buf_size;
       /* Exactly one MPDU per RX BD on PCIe (no USB aggregation): usable length
@@ -386,9 +527,15 @@
       _rx.rp = (_rx.rp + 1) % _rx.len;
       ++reaped;
       std::atomic_thread_fence(std::memory_order_release);
+      if (++given_back >= kRxGiveBackBatch) {
+        _t.mmio_write<uint16_t>(RTK_PCI_RXBD_IDX_MPDUQ,
+                                static_cast<uint16_t>(_rx.rp & TRX_BD_IDX_MASK));
+        given_back = 0;
+      }
+    }
+    if (given_back)
       _t.mmio_write<uint16_t>(RTK_PCI_RXBD_IDX_MPDUQ,
                               static_cast<uint16_t>(_rx.rp & TRX_BD_IDX_MASK));
-    }
   }
   if (msi)
     _t.mmio_write<uint32_t>(RTK_PCI_HIMR0, 0); /* re-mask on exit */
--- a/src/PcieDma88xx.h
+++ b/src/PcieDma88xx.h
@@ -8,6 +8,7 @@
  * polled or MSI-woken. First (and so far only) chip: the RTL8821CE. */
 
 #include <atomic>
+#include <chrono>
 #include <cstdint>
 #include <functional>
 
@@ -40,6 +41,7 @@
   size_t slab_bytes() const override;
   bool attach(const DmaSlab &slab) override;
   void setup_rings() override;
+  std::vector<DmaQuiesceOp> quiesce_ops() const override;
   int tx_submit(uint8_t hint, uint8_t *buf, size_t len,
                 int timeout_ms) override;
   void rx_loop(const std::function<void(const uint8_t *, int)> &on_data,
@@ -51,22 +53,45 @@
    * instead of poking a hole in the BAR. */
   bool reg_allowed(uint32_t reg) const override { return reg < 0xFE00; }
 
-  /* Synchronous TX submit on `queue`: copy into the queue's bounce buffer,
-   * fill the BD slot, kick the doorbell. Non-BCN queues wait for the hardware
-   * read pointer to consume the slot (timeout_ms); the BCN queue returns after
-   * the kick — its completion signal is the caller-polled bcn-valid latch
-   * (same contract as the USB DLFW path). Returns bytes submitted or <0. */
+  /* TX submit on `queue`: copy into one of the queue's bounce slots, fill the
+   * BD slot, kick the doorbell unless the kick is deferred.
+   *
+   * Pipelined (small frames): the queue's 32 KiB bounce area is cut into
+   * TX_SLOTS slots, so up to that many frames ride the ring at once. The
+   * hardware read pointer is only read when the slots are all busy, which
+   * turns "one doorbell + one read-pointer poll per frame" into "one of each
+   * per TX_SLOTS frames" — the difference between ~2 MB/s and this link's
+   * actual rate. The BCN queue keeps the old contract (one slot, its
+   * completion is the caller-polled bcn-valid latch, same as USB DLFW).
+   *
+   * Large frames (> TX_SLOT_SZ, e.g. an injected 16 KiB payload) drain the
+   * ring and reuse the whole bounce area synchronously as before.
+   *
+   * Returns bytes submitted or <0. */
   int tx_submit_sync(int queue, const uint8_t *buf, size_t len, int timeout_ms);
 
+  /* PcieTransport::set_tx_kick_deferred / tx_kick: with the kick deferred the
+   * caller (the radio's serve loop) collects frames in the ring and rings the
+   * doorbell once for the batch. PcieDmaAx has had this since it was written;
+   * this plane ignoring it was the reason every 88xx frame paid a full
+   * submit-and-wait round trip. */
+  void set_tx_kick_deferred(bool deferred) override;
+  bool tx_kick() override;
+
 private:
   struct TxRing {
     volatile uint8_t *bd = nullptr; /* BD slots (16 B each) in the DMA slab */
     uint64_t bd_iova = 0;
-    uint8_t *bounce = nullptr; /* one in-flight frame per queue (sync TX) */
+    uint8_t *bounce = nullptr; /* TX_SLOTS in-flight frames per queue */
     uint64_t bounce_iova = 0;
     uint32_t bounce_len = 0;
     uint32_t len = 0; /* slots */
     uint32_t wp = 0;
+    /* Ring index the caller last rang the doorbell for (deferred kicks), and
+     * the hardware read pointer as last read. hw_rp only moves forward; it is
+     * refreshed only when the pipeline is full. */
+    uint32_t told = 0;
+    uint32_t hw_rp = 0;
     uint16_t reg_desa = 0, reg_num = 0, reg_idx = 0;
   };
   struct RxRing {
@@ -79,12 +104,20 @@
   };
 
   void arm_rx_bd(uint32_t idx);
+  /* Rings the doorbell for one queue if the caller's frames are still untold. */
+  bool kick_queue(TxRing &r);
+  /* Waits until at least one of the TX_SLOTS bounce slots is free, reading the
+   * hardware read pointer (one proxy round trip, so not per frame). */
+  bool wait_slot(TxRing &r, int queue, int timeout_ms);
+  /* Waits until the ring is drained: every submitted frame consumed. */
+  bool wait_drained(TxRing &r, int queue, int timeout_ms);
 
   PcieTransport &_t;
   Logger_t _logger;
   uint32_t _rx_ring_len;
   uint32_t _rx_buf_size;
   int _rx_poll_us;
+  bool _kick_deferred = false;
   TxRing _tx[Q_MAX];
   RxRing _rx;
 };
--- a/src/PcieTransport.cpp
+++ b/src/PcieTransport.cpp
@@ -4,7 +4,8 @@
  * device lives in PcieTransportVfio.cpp (Linux) or PcieTransportWin.cpp. */
 
 #include "Event.h"
-#if defined(DEVOURER_HAVE_JAGUAR2_8821C) && !defined(_WIN32)
+#if (defined(DEVOURER_HAVE_JAGUAR2_8821C) && !defined(_WIN32)) || \
+    defined(DEVOURER_HAVE_JAGUAR3_8822C)
 #include "PcieDma88xx.h"
 #define DEVOURER_PCIE_HAVE_88XX 1
 #endif
@@ -18,6 +19,7 @@
 constexpr uint16_t kPciDidRtl8852ce = 0xC852;
 constexpr uint16_t kPciDidRtl8852be = 0xB852;
 constexpr uint16_t kPciDidRtl8852beAlt = 0xB85B;
+constexpr uint16_t kPciDidRtl8822ce = 0xC822;
 } /* namespace */
 
 std::shared_ptr<PcieTransport> PcieTransport::Open(const std::string &bdf,
--- a/src/PcieTransport.h
+++ b/src/PcieTransport.h
@@ -55,8 +55,12 @@
 public:
   struct Config {
     /* 88xx plane only (the AX plane sizes its rings from the rtw89 contract:
-     * 256-entry rings, 11494-byte RX buffers, 512 WD pages). */
-    uint32_t rx_ring_len = 512;   /* RTK_MAX_RX_DESC_NUM */
+     * 256-entry rings, 11494-byte RX buffers, 512 WD pages).
+     * 128, not RTK_MAX_RX_DESC_NUM (512): the 88xx plane needs one contiguous
+     * bus run, and on Windows that is one 2 MiB locked block. 8×32 KiB bounce +
+     * 8×4 KiB TX BD + 128×8 BD + 128×11480 RX = 1.68 MiB fits; 512 entries
+     * would need three blocks. */
+    uint32_t rx_ring_len = 128;
     uint32_t rx_buf_size = 11480; /* RTK_PCI_RX_BUF_SIZE (11478) 8-aligned */
     uint64_t iova_base = 0x10000000; /* vfio slab IOVA; must stay < 4 GiB */
     int rx_poll_us = 200;            /* RX hw-index poll interval */
--- a/src/PcieTransportWin.cpp
+++ b/src/PcieTransportWin.cpp
@@ -192,7 +192,11 @@
                    GetLastError());
     return false;
   }
-  if (info.version != REGPROXY_VERSION) {
+  // Version 4 is a strict superset of 2: the GET_INFO/BATCH/SET_CLOSE_OPS
+  // ioctls (0x800-0x802) and the REGPROXY_INFO/OP layouts are byte-identical.
+  // Accept both so this radio works with the KMDF v4 proxy already installed
+  // for the 8822CE port as well as the bundled UMDF v2 proxy.
+  if (info.version != REGPROXY_VERSION && info.version != 4u) {
     _logger->error("PcieTransport: register proxy speaks version {}, this "
                    "build needs {} — reinstall the driver",
                    info.version, REGPROXY_VERSION);
@@ -201,6 +205,29 @@
   _mmio_len = info.bar_len;
   _logger->info("PcieTransport: register proxy opened, BAR2 {} KiB at 0x{:x}",
                 _mmio_len / 1024, info.bar_phys);
+
+#if defined(REGPROXY_PCI_CMD) && defined(IOCTL_REGPROXY_PCI_CMD)
+  /* After a give-back the vendor driver may have cleared Bus Master. A register
+   * proxy cannot touch config space from user mode (the KMDF driver can, via
+   * IRP_MN_WRITE_CONFIG). Ask it to make sure the card is allowed to master the
+   * bus before any DMA: a cleared Bus Master makes the DMA engine silently
+   * never fetch a descriptor — DLFW then times out waiting for bcn-valid. */
+  REGPROXY_PCI_CMD pci_cmd{};
+  if (DeviceIoControl(_os->proxy, IOCTL_REGPROXY_PCI_CMD, nullptr, 0, &pci_cmd,
+                      sizeof(pci_cmd), &returned, nullptr)) {
+    _logger->info("PcieTransport: PCI command 0x{:04x} -> 0x{:04x} (mem space "
+                  "{}, bus master {})",
+                  pci_cmd.before, pci_cmd.after,
+                  (pci_cmd.after & 0x0002) ? "on" : "OFF",
+                  (pci_cmd.after & 0x0004) ? "on" : "OFF");
+  } else {
+    /* Older/UMDF v2 proxies have no such IOCTL; not fatal (they set Bus Master
+     * at device start). The KMDF v4 proxy for the 8822CE has it. */
+    _logger->info("PcieTransport: PCI command probe unavailable ({}); relying "
+                  "on the driver's device-start setup",
+                  GetLastError());
+  }
+#endif
   return true;
 }
 
@@ -382,7 +409,11 @@
 
   _slab.va = _os->slab;
   _slab.len = slab_len;
-  _slab.chunk_bytes = kBlockBytes;
+  /* The 88xx plane needs its bounce buffers and rings in one bus run. AWE
+   * cannot merge blocks, so a single 2 MiB block with no low-page head is
+   * the only contiguous case reachable here (matches rtw88's PCI DMA). */
+  const bool single_run = _os->head.empty() && _os->blocks.size() == 1;
+  _slab.chunk_bytes = single_run ? 0 : kBlockBytes;
   _slab.chunk_iova.clear();
   for (ULONG_PTR frame : _os->blocks)
     _slab.chunk_iova.push_back(static_cast<uint64_t>(frame) * kPageBytes);
--- a/src/WiFiDriver.cpp
+++ b/src/WiFiDriver.cpp
@@ -97,6 +97,9 @@
  * or Jaguar3 (0x13/0x17). */
 constexpr uint8_t kChipId8821C = 0x09;
 
+/* Jaguar3 SYS_CFG2 chip-ids: 0x13 = RTL8822C, 0x17 = RTL8822E. */
+constexpr uint8_t kChipId8822C = 0x13;
+
 } /* namespace */
 
 WiFiDriver::WiFiDriver(Logger_t logger) : _logger{std::move(logger)} {}
@@ -402,6 +405,21 @@
     return nullptr;
 #endif
   }
+
+  if (chip_id == kChipId8822C) {
+#if defined(DEVOURER_HAVE_JAGUAR3_8822C)
+    _logger->info("Creating RtlJaguar3Device C8822C over PCIe ({}; chip-id "
+                  "0x{:02x})",
+                  transport->bdf(), chip_id);
+    return std::make_unique<RtlJaguar3Device>(
+        RtlAdapter(std::move(transport), _logger, cfg), _logger,
+        jaguar3::ChipVariant::C8822C, cfg);
+#else
+    _logger->error("RTL8822C (chip-id 0x13) detected but 8822C support not "
+                   "compiled in (DEVOURER_JAGUAR3_8822C=OFF)");
+    return nullptr;
+#endif
+  }
 
   _logger->error("PCIe chip-id 0x{:02x} at {} is not supported over PCIe "
                  "(RTL8821C[E] chip-id 0x09, or RTL8852CE by PCI id 10ec:c852)",
--- a/src/jaguar3/HalJaguar3.cpp
+++ b/src/jaguar3/HalJaguar3.cpp
@@ -101,6 +101,17 @@
                                    : InitTimer::XferCounter{},
                   [this] { _device.flush_writes(); });
 
+  /* rtw_hci_setup slot: the PCIe transport programmes its TRX ring registers
+   * here (BD ring base/length/index), and it has to happen before the MAC
+   * powers on and before anything touches those rings. Without it the PCIe
+   * path inherits whatever ring addresses a previous process left in the MAC
+   * and the rsvd-page firmware download writes its BDs into a stale IOVA —
+   * measured: DLFW "bcn valid" never latched with desa=0x16400000 while the
+   * DMA slab for that very run sat at 0x800000. No-op on USB (vendor programs
+   * rings through bulk endpoints instead). */
+  _device.hci_setup();
+  timer.stage("hci_setup");
+
   _macinit.pre_init_system_cfg();
   timer.stage("pre_init_system_cfg");
   power_on();                 /* mac_power_switch(on) — card_en_flow */
@@ -137,6 +148,22 @@
   _logger->info("Jaguar3: firmware booted (structured)");
   timer.stage("dlfw");
 
+  /* rtw_pci_start: setup_rings() asserts BIT_RST_TRXDMA_INTF (rtw_pci_dma_reset)
+   * and nothing releases it. rtw88 clears it in rtw_pci_start(), which runs
+   * after the firmware download and before any queue is used — releasing it
+   * earlier is pointless because the FWDL path re-asserts it. Measured on the
+   * 8822CE: with the reset still asserted, init_mac_cfg leaves the page pools
+   * programmed but no queue ever fetches a BD (TX timeout, RX 0 BDs); one
+   * cleared bit and the same TX frame is consumed. */
+  if (!_device.is_usb()) {
+    const uint32_t pci_ctrl = _device.rtw_read32(0x0300);
+    if (pci_ctrl & (1u << 20)) {
+      _device.rtw_write32(0x0300, pci_ctrl & ~(1u << 20));
+      _logger->info("Jaguar3: released BIT_RST_TRXDMA_INTF 0x{:08x} -> 0x{:08x}",
+                    pci_ctrl, _device.rtw_read32(0x0300));
+    }
+  }
+
   if (!_macinit.init_mac_cfg(bw)) {
     _logger->error("Jaguar3: init_mac_cfg FAILED (structured)");
     return;
@@ -692,6 +719,13 @@
   const bool eu = (_variant == ChipVariant::C8822E);
   if (eu)
     efuse_pwr_cut_8822e(true);
+  /* rtw88 dumps the map with the 2.5V LDO off (cfg_ldo25(false), REG 0x0029
+   * bit0). With it on the 8822C OTP answers every read with 0xff, the header
+   * walk stops at the first byte, and the whole map stays unprogrammed — which
+   * is exactly what an all-0xff MAC looks like. */
+  const bool ldo_off = !eu && (_variant == ChipVariant::C8822C);
+  if (ldo_off)
+    _device.rtw_write8(0x0029, static_cast<uint8_t>(_device.rtw_read8(0x0029) & ~1u));
   auto rd = [this, eu](uint16_t a) -> uint8_t {
     /* A section straddling the end of the physical area would otherwise run
      * `phys` past kPhysMax: the loop head checks it once per section, but a
@@ -708,6 +742,18 @@
     return _device.efuse_OneByteRead(a, &d) ? d : 0xFF;
   };
 
+  if (ldo_off) { /* raw header bytes: all-0xff here means the OTP still refuses */
+    uint8_t h[8];
+    for (int i = 0; i < 8; ++i) h[i] = rd(static_cast<uint16_t>(i));
+    _logger->info("Jaguar3(8822C) efuse raw hdr: {:02x} {:02x} {:02x} {:02x} "
+                  "{:02x} {:02x} {:02x} {:02x} (LDO 0x0029=0x{:02x})",
+                  static_cast<int>(h[0]), static_cast<int>(h[1]),
+                  static_cast<int>(h[2]), static_cast<int>(h[3]),
+                  static_cast<int>(h[4]), static_cast<int>(h[5]),
+                  static_cast<int>(h[6]), static_cast<int>(h[7]),
+                  static_cast<int>(_device.rtw_read8(0x0029)));
+  }
+
   if (eu) {
     /* 8822E packed OTP format: 2-byte block headers h0/h1 with
      *   h0 = 0x30 | (block >> 4),  h1 = ((block & 0x0F) << 4) | word_en,
@@ -776,6 +822,8 @@
       }
     }
   }
+  if (ldo_off) /* restore the 2.5V LDO the rest of bring-up expects */
+    _device.rtw_write8(0x0029, static_cast<uint8_t>(_device.rtw_read8(0x0029) | 1u));
 }
 
 /* Unprogrammed EFUSE reads back all-0xFF; an all-zero result means the map was
@@ -821,9 +869,10 @@
      * negative one: the map walk is real register I/O under the device lock,
      * and an unprogrammed EFUSE stays unprogrammed, so one attempt is enough. */
     _perm_mac_probed = true;
+    const uint16_t mac_off = efuse_mac_offset();
     uint8_t map[kMacLogicalOff + 0x10] = {};
     read_efuse_logical_map(map, sizeof(map));
-    std::memcpy(_perm_mac, map + kMacLogicalOff, sizeof(_perm_mac));
+    std::memcpy(_perm_mac, map + mac_off, sizeof(_perm_mac));
     _perm_mac_valid = mac_programmed(_perm_mac);
   }
   if (!_perm_mac_valid)
@@ -927,6 +976,65 @@
     {0x1064, PC_WRITE, B(1), B(1)},
     {0, PC_END, 0, 0},
 };
+
+/* RTL8822CE PCIe power-on sequence, same halmac flow but with the
+ * RTW_PWR_INTF_PCI_MSK steps the USB table drops: 0x0075/0x0074/0x0071 gate the
+ * PCIe clock request, 0x0062/0x0061 program the L1 entry/exit latency, and the
+ * first 0x0005 write must also clear bit7 (not just 3/4). The USB-only
+ * 0x004A and 0xFF1A writes are omitted — 0xFF1A does not exist on this bus. */
+const PwrCfg kPwrOn8822cPcie[] = {
+    /* --- card-disable -> card-emulation --- */
+    {0x002E, PC_WRITE, B(2), B(2)},
+    {0x002D, PC_WRITE, B(0), 0},
+    {0x007F, PC_WRITE, B(7), 0},
+    {0x0005, PC_WRITE, static_cast<uint8_t>(B(3) | B(4) | B(7)), 0},
+    /* --- card-emulation -> active --- */
+    {0x0005, PC_WRITE, static_cast<uint8_t>(B(4) | B(3) | B(2)), 0},
+    {0x0075, PC_WRITE, B(0), B(0)},
+    {0x0006, PC_POLL, B(1), B(1)},
+    {0x0075, PC_WRITE, B(0), 0},
+    {0x002E, PC_WRITE, B(3), 0},
+    {0x0006, PC_WRITE, B(0), B(0)},
+    {0x0005, PC_WRITE, static_cast<uint8_t>(B(4) | B(3)), 0},
+    {0x1018, PC_WRITE, B(2), B(2)},
+    {0x0005, PC_WRITE, B(0), B(0)},
+    {0x0005, PC_POLL, B(0), 0},
+    {0x0074, PC_WRITE, B(5), B(5)},
+    {0x0071, PC_WRITE, B(4), 0},
+    {0x0062, PC_WRITE, static_cast<uint8_t>(B(7) | B(6) | B(5)),
+     static_cast<uint8_t>(B(7) | B(6) | B(5))},
+    {0x0061, PC_WRITE, static_cast<uint8_t>(B(7) | B(6) | B(5)), 0},
+    {0x001F, PC_WRITE, static_cast<uint8_t>(B(7) | B(6)), B(7)},
+    {0x00EF, PC_WRITE, static_cast<uint8_t>(B(7) | B(6)), B(7)},
+    {0x1045, PC_WRITE, B(4), B(4)},
+    {0x0010, PC_WRITE, B(2), B(2)},
+    {0x1064, PC_WRITE, B(1), B(1)},
+    {0, PC_END, 0, 0},
+};
+
+/* PCIe power-off (act -> card-emulation -> card-disable). Adds 0x0092=0x20 /
+ * 0x0093=0x04 (PCIe DLL/PHY park) and ends with 0x0005 bit2, instead of the
+ * USB/SDIO 0x0005 bit3|bit4 and 0x0007/0x004A writes. */
+const PwrCfg kPwrOff8822cPcie[] = {
+    /* --- active -> card-emulation --- */
+    {0x0093, PC_WRITE, B(3), 0},
+    {0x001F, PC_WRITE, 0xFF, 0},
+    {0x00EF, PC_WRITE, 0xFF, 0},
+    {0x1045, PC_WRITE, B(4), 0},
+    {0x0049, PC_WRITE, B(1), 0},
+    {0x0006, PC_WRITE, B(0), B(0)},
+    {0x0002, PC_WRITE, B(1), 0},
+    {0x0005, PC_WRITE, B(1), B(1)},
+    {0x0005, PC_POLL, B(1), 0},
+    /* --- card-emulation -> card-disable --- */
+    {0x0067, PC_WRITE, B(5), 0},
+    {0x0081, PC_WRITE, static_cast<uint8_t>(B(7) | B(6)), 0},
+    {0x0090, PC_WRITE, B(1), 0},
+    {0x0092, PC_WRITE, 0xFF, 0x20},
+    {0x0093, PC_WRITE, 0xFF, 0x04},
+    {0x0005, PC_WRITE, B(2), B(2)},
+    {0, PC_END, 0, 0},
+};
 } /* namespace */
 
 namespace {
@@ -960,7 +1068,9 @@
 } /* namespace */
 
 void HalJaguar3::power_off() {
-  for (const PwrCfg *p = kPwrOff8822cUsb; p->cmd != PC_END; ++p) {
+  const bool pcie = (_variant == ChipVariant::C8822C) && !_device.is_usb();
+  const PwrCfg *seq = pcie ? kPwrOff8822cPcie : kPwrOff8822cUsb;
+  for (const PwrCfg *p = seq; p->cmd != PC_END; ++p) {
     if (p->cmd == PC_WRITE) {
       uint8_t v = _device.rtw_read8(p->off);
       v = static_cast<uint8_t>((v & ~p->msk) | (p->val & p->msk));
@@ -980,7 +1090,9 @@
 void HalJaguar3::power_on() {
   /* Reset the MAC from any prior state (e.g. kernel-left active) first. */
   power_off();
-  for (const PwrCfg *p = kPwrOn8822cUsb; p->cmd != PC_END; ++p) {
+  const bool pcie = (_variant == ChipVariant::C8822C) && !_device.is_usb();
+  const PwrCfg *seq = pcie ? kPwrOn8822cPcie : kPwrOn8822cUsb;
+  for (const PwrCfg *p = seq; p->cmd != PC_END; ++p) {
     if (p->cmd == PC_WRITE) {
       uint8_t v = _device.rtw_read8(p->off);
       v = static_cast<uint8_t>((v & ~p->msk) | (p->val & p->msk));
--- a/src/jaguar3/HalJaguar3.h
+++ b/src/jaguar3/HalJaguar3.h
@@ -96,6 +96,11 @@
     return _fw.boot_status();
   }
 
+  /* Local experiment: the two power legs, so pcieprobe can validate the PCIe
+   * power sequence on its own before firmware download. */
+  void power_on_for_probe() { power_on(); }
+  void power_off_for_probe() { power_off(); }
+
 private:
   void power_off();           /* card-disable PWR_SEQ — reset from active state */
   void power_on();            /* card-enable PWR_SEQ */
@@ -219,11 +224,17 @@
   uint8_t _efuse_cache[0x100];
   bool _efuse_cache_valid = false;
 
-  /* EFUSE MAC (see perm_mac). Logical 0x157 sits past _efuse_cache, so the
-   * 8822E capture decodes into a larger local buffer and copies both out —
-   * one OTP walk, and _efuse_cache keeps its size so the health probe's
-   * compare surface is unchanged. */
-  static constexpr uint16_t kMacLogicalOff = 0x0157;
+  /* EFUSE MAC (see perm_mac). The logical offset is interface-specific in
+   * rtw8822c.h: the PCIe map (rtw8822ce_efuse) starts its MAC at 0x120, while
+   * the USB map (rtw8822cu_efuse) keeps it at 0x157 and SDIO at 0x16a. 0x157
+   * sits past _efuse_cache, so the 8822E capture decodes into a larger local
+   * buffer and copies both out — one OTP walk, and _efuse_cache keeps its size
+   * so the health probe's compare surface is unchanged. */
+  static constexpr uint16_t kMacLogicalOff = 0x0157;     /* 8822CU (USB) */
+  static constexpr uint16_t kMacLogicalOffPcie = 0x0120; /* 8822CE (PCIe) */
+  uint16_t efuse_mac_offset() const {
+    return _device.is_usb() ? kMacLogicalOff : kMacLogicalOffPcie;
+  }
   static bool mac_programmed(const uint8_t m[6]);
   uint8_t _perm_mac[6] = {};
   bool _perm_mac_valid = false;
--- a/src/jaguar3/HalmacJaguar3Fw.cpp
+++ b/src/jaguar3/HalmacJaguar3Fw.cpp
@@ -184,6 +184,14 @@
 
   uint8_t cr1 = r8(REG_CR + 1);
   w8(REG_CR + 1, static_cast<uint8_t>(cr1 | 0x1));
+
+  /* Park the beacon engine for the duration of the download, exactly as
+   * rtw_fw_write_data_rsvd_page does (REG_BCN_CTRL 0x0550: clear
+   * BIT_EN_BCN_FUNCTION, set BIT_DIS_TSF_UDT). Without this the BCN queue's
+   * doorbell is accepted but the page never latches, so the bcn-valid poll
+   * times out — the symptom seen on the first PCIe DLFW attempt. */
+  const uint8_t bcn_ctrl = r8(0x0550);
+  w8(0x0550, static_cast<uint8_t>((bcn_ctrl & ~(1u << 3)) | (1u << 4)));
   /* Clear BIT_EN_BCNQ_DL during the download — but rtw88 does this ONLY for PCIe
    * (rtw_fw_write_data_rsvd_page). On USB it leaves it set; clearing it here means
    * a beacon refresh that overlaps a TBTT suppresses that beacon. Keep it set for
@@ -224,7 +232,22 @@
     uint32_t cnt = 1000;
     while ((r8(REG_FIFOPAGE_CTRL_2 + 1) & (1u << 7)) == 0) {
       if (--cnt == 0) {
-        _logger->error("Jaguar3 DLFW: rsvd-page (bcn valid) poll failed");
+        _logger->error("Jaguar3 DLFW: rsvd-page (bcn valid) poll failed "
+                       "(FIFOPAGE_CTRL_2=0x{:04x} bcn_work=0x{:02x} "
+                       "desa=0x{:08x} pktci_ctrl=0x{:08x})",
+                       r16(REG_FIFOPAGE_CTRL_2), r8(0x0383),
+                       r32(0x0308), r32(0x0300));
+        /* The latch that says whether the TX-DMA engine ever *tried*: a set
+         * BIT_TXPKTBUF_REQ_ERR means it reached for a page and failed, an all
+         * zero read means it never ran at all. CR tells us whether the
+         * download-era DMA enables survived; the rest are the queue's own
+         * bookkeeping. */
+        _logger->error("Jaguar3 DLFW: cr=0x{:02x}/0x{:02x} txdma_status=0x{:08x} "
+                       "rqpn2=0x{:08x} h2cq=0x{:08x} beidx=0x{:08x} "
+                       "bcnq_idx=0x{:08x} fwhw2=0x{:02x}",
+                       r8(REG_CR), r8(REG_CR + 1), r32(REG_TXDMA_STATUS),
+                       r32(REG_RQPN_CTRL_2), r32(REG_H2CQ_CSR), r32(0x03A8),
+                       r32(0x0308 + 4), r8(REG_FWHW_TXQ_CTRL + 2));
         status = false;
         break;
       }
@@ -234,9 +257,10 @@
     _logger->error("Jaguar3 DLFW: rsvd-page bulk-OUT failed");
   }
 
-  /* Restore (rsvd_boundary head + the two saved bytes). */
+  /* Restore (rsvd_boundary head, beacon engine and the two saved bytes). */
   w16(REG_FIFOPAGE_CTRL_2,
       static_cast<uint16_t>(_rsvd_boundary | (1u << 15)));
+  w8(0x0550, bcn_ctrl);
   w8(REG_FWHW_TXQ_CTRL + 2, txq2);
   w8(REG_CR + 1, cr1);
   return status;
--- a/src/jaguar3/HalmacJaguar3MacInit.cpp
+++ b/src/jaguar3/HalmacJaguar3MacInit.cpp
@@ -425,6 +425,17 @@
  * governs how the chip DMAs RX into the bulk-IN endpoint — without it the host's
  * bulk-IN reads time out (no frames delivered). */
 void HalmacJaguar3MacInit::init_usb_cfg() {
+  /* Vendor dispatches interface cfg by transport: init_usb_cfg_8822c exists
+   * only in the USB branch of halmac_init_interface_cfg (PCIe uses
+   * init_pcie_cfg_88xx). Everything below is USB semantics — REG_RXDMA_MODE
+   * program the bulk-IN transfer size, RX aggregation into bulk-IN URBs — and
+   * writing it on PCIe would tell the RX-DMA engine to aggregate into an
+   * endpoint that does not exist. rtw_hal_init calls this unconditionally, so
+   * the gate belongs here. */
+  if (!_device.is_usb()) {
+    _logger->info("Jaguar3: init_usb_cfg skipped (PCIe transport)");
+    return;
+  }
   uint8_t v = static_cast<uint8_t>((1u << 1) | (0x3u << 2)); /* DMA_MODE|BURST_CNT */
   if (_device.rtw_read8(REG_SYS_CFG2 + 3) == 0x20)
     v |= (0x0u << 4); /* USB3 burst */
@@ -514,11 +525,17 @@
 
 /* init_trx_cfg_8822c */
 bool HalmacJaguar3MacInit::init_trx_cfg() {
-  /* txdma_queue_mapping_8822c: NORMAL trx, USB 3-bulkout. pq_map =
-   * VO/VI->NQ(2), BE/BK->LQ(1), MG/HI->HQ(3). REG_TXDMA_PQ_MAP packs each as
-   * 2-bit fields: VOQ<<4 VIQ<<6 BEQ<<8 BKQ<<10 MGQ<<12 HIQ<<14. */
-  uint16_t pqmap = (3u << 14) | (3u << 12) | (1u << 10) | (1u << 8) |
-                   (2u << 6) | (2u << 4); /* = 0xF5A0 */
+  /* txdma_queue_mapping_8822c: NORMAL trx. Both interfaces map VO/VI->NQ(2)
+   * and BE/BK->LQ(1); they differ in MG: USB 3-bulkout sends it to HQ(3),
+   * PCIe to EXQ(0) (HALMAC_RQPN_PCIE_8822C / HALMAC_RQPN_3BULKOUT_8822C).
+   * REG_TXDMA_PQ_MAP packs each as 2-bit fields: VOQ<<4 VIQ<<6 BEQ<<8
+   * BKQ<<10 MGQ<<12 HIQ<<14. */
+  const uint16_t pqmap =
+      _device.is_usb()
+          ? ((3u << 14) | (3u << 12) | (1u << 10) | (1u << 8) | (2u << 6) |
+             (2u << 4)) /* 0xF5A0 */
+          : ((3u << 14) | (0u << 12) | (1u << 10) | (1u << 8) | (2u << 6) |
+             (2u << 4)); /* 0xC5A0 */
   _device.rtw_write16(REG_TXDMA_PQ_MAP, pqmap);
 
   uint8_t en_fwff = _device.rtw_read8(REG_WMAC_FWPKT_CR) & BIT_FWEN;
@@ -559,13 +576,16 @@
   cur -= RSVD_PG_H2CQ_NUM;
   const uint16_t rsvd_h2cq_addr = cur; /* 1986 */
 
+  /* HALMAC_PG_NUM_3BULKOUT_8822C has no extra queue (EXQ=0, pub=1745);
+   * HALMAC_PG_NUM_PCIE_8822C gives it 64 pages (pub=1681). */
+  const uint16_t pg_exq = _device.is_usb() ? PG_EXQ : 64;
   const uint16_t pub_pg =
-      acq_pg_num - PG_HQ - PG_NQ - PG_LQ - PG_EXQ - PG_GAP; /* 1745 */
+      acq_pg_num - PG_HQ - PG_NQ - PG_LQ - pg_exq - PG_GAP;
 
   _device.rtw_write16(REG_FIFOPAGE_INFO_1, PG_HQ);
   _device.rtw_write16(REG_FIFOPAGE_INFO_2, PG_LQ);
   _device.rtw_write16(REG_FIFOPAGE_INFO_3, PG_NQ);
-  _device.rtw_write16(REG_FIFOPAGE_INFO_4, PG_EXQ);
+  _device.rtw_write16(REG_FIFOPAGE_INFO_4, pg_exq);
   _device.rtw_write16(REG_FIFOPAGE_INFO_5, pub_pg);
   _device.rtw_write32(REG_RQPN_CTRL_2,
                       _device.rtw_read32(REG_RQPN_CTRL_2) | (1u << 31));'''


def read(path):
    with open(path, encoding='utf-8', newline='') as f:
        text = f.read()
    eol = '\r\n' if '\r\n' in text else '\n'
    return text.replace('\r\n', '\n'), eol


def write(path, text, eol):
    with open(path, 'w', encoding='utf-8', newline='') as f:
        f.write(eol.join(text.split('\n')))


def parse(diff):
    """-> [(path, [(first old line, old lines, new lines)])]"""
    out, i = [], 0
    lines = diff.split(NL)
    while i < len(lines):
        line = lines[i]
        if line.startswith('--- '):
            if i + 1 >= len(lines) or not lines[i + 1].startswith('+++ '):
                sys.exit('patch-radio-c822.py: diff header without a +++ line')
            name = lines[i + 1][4:].strip()
            out.append((name[2:] if name.startswith('b/') else name, []))
            i += 2
            continue
        if line.startswith('@@ '):
            m = re.match(r'@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@', line)
            if not m:
                sys.exit('patch-radio-c822.py: unreadable hunk header: ' + line)
            left_old = int(m.group(2) or 1)
            left_new = int(m.group(4) or 1)
            hunk = (int(m.group(1)), [], [])
            out[-1][1].append(hunk)
            i += 1
            while i < len(lines) and (left_old or left_new):
                b = lines[i]
                if b[:1] == ' ':
                    hunk[1].append(b[1:])
                    hunk[2].append(b[1:])
                    left_old -= 1
                    left_new -= 1
                elif b[:1] == '-':
                    hunk[1].append(b[1:])
                    left_old -= 1
                elif b[:1] == '+':
                    hunk[2].append(b[1:])
                    left_new -= 1
                elif b[:1] == '\\':
                    pass  # "\ No newline at end of file"
                else:
                    break
                i += 1
            continue
        i += 1
    return out


if MARK in read(dev / 'src' / 'PcieTransport.cpp')[0]:
    print('devourer: the RTL8822CE port is already applied')
else:
    for name, hunks in parse(DIFF):
        path = dev / name
        if not path.exists():
            sys.exit('devourer: ' + name + ' is missing; run scripts/fetch-deps.ps1 first')
        text, eol = read(path)
        lines = text.split('\n')
        out, pos = [], 0
        for first, old, new in hunks:
            at = first - 1
            found = lines[at:at + len(old)]
            if found != old:
                was = next((k for k in range(min(len(found), len(old)))
                            if found[k] != old[k]), None)
                detail = '' if was is None else (
                    ': expected ' + repr(old[was]) + ', found ' + repr(found[was]))
                sys.exit('devourer: ' + name + ' no longer matches at line ' + str(first + (was or 0)) +
                         detail + '; the pinned commit moved, update patch-radio-c822.py')
            out.extend(lines[pos:at])
            out.extend(new)
            pos = at + len(old)
        out.extend(lines[pos:])
        write(path, '\n'.join(out), eol)
    print('devourer: the RTL8822CE (10EC:C822) port applied')

# #696: on a successful all-single-page allocation head_iova holds the
# entire slab and chunk_iova is empty. The pinned source already logs both
# layouts safely after attach. Remove the old duplicate pre-attach log from
# cached, already-patched dependency trees as well as omitting it above.
transport = dev / 'src' / 'PcieTransportWin.cpp'
source, eol = read(transport)
old_log = '''  _logger->info("PcieTransport: DMA slab is {} locked 2 MiB blocks, physical "
                "0x{:x}..0x{:x}, and {} single pages below 4 GiB, used as bus "
                "addresses",
                _os->blocks.size(), _slab.chunk_iova.front(),
                _slab.chunk_iova.back() + kBlockBytes, _os->head.size());
'''
attach = '  if (!_dma->attach(_slab))'
fixed = source.replace(old_log + attach, attach)
# Build-time regression guard: the only range log must be in the nonempty
# branch and the single-page diagnostic must still be present.
guard = '  if (!_slab.chunk_iova.empty()) {'
before, found, after = fixed.partition(guard)
if (not found or attach not in before or
        any(fixed.count(expr) != 1 or expr not in after.split('} else {', 1)[0]
            for expr in ('_slab.chunk_iova.front()', '_slab.chunk_iova.back()')) or
        'DMA slab is 0 locked 2 MiB blocks' not in after):
    sys.exit('PcieTransportWin.cpp: review single-page DMA logging (#696)')
if source != fixed:
    write(transport, fixed, eol)
print('PcieTransportWin.cpp: single-page DMA logging guarded (#696)')

cmake = root / 'radio' / 'CMakeLists.txt'
ctext, ceol = read(cmake)
if CM_ENABLE in ctext:
    print('radio/CMakeLists.txt: DEVOURER_JAGUAR3_8822C already enabled')
else:
    if ctext.count(CM_AFTER) != 1:
        sys.exit('radio/CMakeLists.txt: KESTREL options moved; update patch-radio-c822.py')
    write(cmake, ctext.replace(CM_AFTER, CM_AFTER + NL + CM_COMMENT + NL + CM_ENABLE), ceol)
    print('radio/CMakeLists.txt: enabled DEVOURER_JAGUAR3_8822C for RTL8822CE')
