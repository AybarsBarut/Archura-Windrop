// SPDX-License-Identifier: GPL-2.0-only
#include "qca_bringup.h"
#include "qca_dp.h"
#include "qca_mon.h"
#include "qca_regs.h"

#include "dma.h"

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstring>

extern "C" {
#include "bhie.h"
#include "boot_protocol.h"
}

namespace qca {

namespace {

constexpr uint32_t kMhiCfgOff = 0x10u;
constexpr uint32_t kMhiNumEvRings = 2u;
constexpr uint32_t kBhiTxVecAddrLow = 0x2Cu;
constexpr uint32_t kBhiTxVecAddrHigh = 0x30u;
constexpr uint32_t kBhiTxVecSize = 0x34u;
constexpr uint32_t kBhiTxVecDb = 0x3Cu;
constexpr uint32_t kBhiTxVecStatus = 0x44u;
constexpr uint32_t kHalShadowBase = 0x8FCu;
constexpr uint32_t kCeSrcBase0 = 0x01B80000u;
constexpr uint32_t kCeDstBase0 = 0x01B81000u;
constexpr uint32_t kCeRxBufSz = 2048u;
constexpr uint32_t kCeTxSlots = 16u;
constexpr uint32_t kCeRxPost = 32u;
constexpr uint32_t kIpcrRxBufs = 8u;
constexpr uint32_t kIpcrRxBufLen = 8192u;
constexpr uint32_t kHtcSvcWmi = 0x100u;
constexpr uint32_t kHtcSvcHtt = 0x300u;
constexpr uint32_t kMhiStateM0 = 2u;

void put16_le(uint8_t *p, uint16_t v) {
  p[0] = static_cast<uint8_t>(v & 0xFFu);
  p[1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
}

void put32_le(uint8_t *p, uint32_t v) {
  for (int i = 0; i < 4; ++i) p[i] = static_cast<uint8_t>((v >> (i * 8)) & 0xFFu);
}

void put64_le(uint8_t *p, uint64_t v) {
  put32_le(p, static_cast<uint32_t>(v & 0xFFFFFFFFu));
  put32_le(p + 4, static_cast<uint32_t>(v >> 32));
}

uint16_t get16_le(const uint8_t *p) {
  return static_cast<uint16_t>(p[0]) | (static_cast<uint16_t>(p[1]) << 8);
}

uint32_t get32_le(const uint8_t *p) {
  return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
         (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
}

uint64_t get64_le(const uint8_t *p) {
  return static_cast<uint64_t>(get32_le(p)) | (static_cast<uint64_t>(get32_le(p + 4)) << 32);
}

void write_db64(IQcaMmio &bus, uint32_t off, uint64_t val) {
  bus.write32(off, static_cast<uint32_t>(val & 0xFFFFFFFFu));
  bus.write32(off + 4u, static_cast<uint32_t>(val >> 32));
}

void emit(const LogFn &log, const std::string &msg) {
  if (log) log(msg);
}

struct BootIoCtx {
  IQcaMmio *bus;
  uint32_t bhi_off;
  uint32_t bhie_off;
};

int boot_io_read(void *ctx, WcnBootBlock blk, uint32_t off, uint32_t *val) {
  auto *c = static_cast<BootIoCtx *>(ctx);
  const uint32_t base = (blk == WcnBhi) ? c->bhi_off : c->bhie_off;
  return c->bus->read32(base + off, *val) ? 1 : 0;
}

int boot_io_write(void *ctx, WcnBootBlock blk, uint32_t off, uint32_t val) {
  auto *c = static_cast<BootIoCtx *>(ctx);
  const uint32_t base = (blk == WcnBhi) ? c->bhi_off : c->bhie_off;
  return c->bus->write32(base + off, val) ? 1 : 0;
}

/* Lightweight QMI TLV finder over a full QMI message body (7-byte header + TLVs). */
bool qmi_find_tlv(std::span<const uint8_t> msg, uint8_t tag, std::span<const uint8_t> &val_out) {
  size_t off = 7;
  while (off + 3 <= msg.size()) {
    const uint8_t t = msg[off];
    const uint16_t l = get16_le(msg.data() + off + 1);
    if (off + 3 + l > msg.size()) return false;
    if (t == tag) {
      val_out = msg.subspan(off + 3, l);
      return true;
    }
    off += 3 + l;
  }
  return false;
}

/* Manages IPCR channel 20/21 + event-ring polling during QRTR/QMI bring-up. */
class IpcrSession {
public:
  IQcaMmio &bus;
  IDmaHost &dma;
  WcnHost host{};
  uint32_t chdb_off = 0;
  uint32_t erdb_off = 0;
  DmaRegion tx_ring{};
  DmaRegion rx_ring{};
  DmaRegion tx_buf{};
  DmaRegion rx_bufs{};
  uint32_t tx_wp = 0;
  uint32_t rx_wp = 0;
  uint32_t rx_rd = 0;
  uint32_t resume_slot = 0;
  uint32_t rx_slot_buf[WcnIpcrSlots] = {};
  WcnWlfwEndpoint wlfw{};
  bool wlfw_found = false;
  uint16_t txn_id = 1;
  uint16_t resp_msg = 0;
  uint16_t resp_txn = 0;
  uint16_t last_qmi_result = 0;
  uint16_t last_qmi_error = 0;
  bool last_qmi_timed_out = false;
  bool resp_ready = false;
  std::vector<uint8_t> resp_bytes;
  bool ind_mem_req = false;
  std::vector<uint8_t> mem_req_bytes;
  bool ind_mem_ready = false;
  bool ind_fw_ready = false;
  bool syserr = false;
  uint32_t last_ev0_ctrl = 0;
  uint32_t last_ev0_data = 0;
  uint32_t last_ev1_ctrl = 0;
  uint32_t last_ev1_data = 0;
  uint32_t ev1_total = 0;
  uint32_t ev1_dropped = 0;
  uint32_t qrtr_dropped = 0;
  uint32_t last_rx_len = 0;
  uint16_t last_resp_msg = 0;
  uint16_t last_resp_txn = 0;
  uint64_t pending_cmd = 0;
  bool cmd_done = false;

  bool trace_qrtr = false;
  std::function<void(const std::string &)> log_fn;
  IpcrSession(IQcaMmio &b, IDmaHost &d) : bus(b), dma(d) {}

  void drain_events() {
    for (unsigned r = 0; r < kMhiNumEvRings; ++r) {
      const size_t er_off = 15872u + r * 44u; /* EventTable in mhi_host.c */
      for (int iter = 0; iter < 64; ++iter) {
        dma.barrier();
        const uint64_t producer = get64_le(host.cpu + er_off + 28u); /* RP */
        WcnEvent ev{};
        const WcnResult rc = WcnTakeEvent(&host, r, producer, &ev);
        if (rc != WcnOk) break;
        write_db64(bus, erdb_off + 8u * r, WcnEventDoorbell(&host, r));
        handle_event(r, ev);
      }
    }
  }

  void handle_event(unsigned ring, const WcnEvent &ev) {
    if (ring == 0) {
      last_ev0_ctrl = ev.control;
      last_ev0_data = ev.data;
      if (WcnMhiControlEventIsSysErr(&ev)) {
        syserr = true;
        return;
      }
      if (pending_cmd != 0 && WcnIpcrCommandDone(&ev, pending_cmd) == WcnOk) {
        cmd_done = true;
      }
      return;
    }
    ++ev1_total;
    last_ev1_ctrl = ev.control;
    last_ev1_data = ev.data;
    const unsigned ev_type = (ev.control >> 16) & 0xFFu;
    const unsigned ev_ch = ev.control >> 24;
    const unsigned ev_code = ev.data >> 24;
    const unsigned len = ev.data & 0xFFFFu;
    if (ev_type != 0x22u || ev_ch != WcnIpcrRx || ev.pointer < rx_ring.pa) {
      ++ev1_dropped;
      return;
    }
    const uint64_t off = ev.pointer - rx_ring.pa;
    if ((off % WcnMhiTreBytes) != 0u || off >= WcnIpcrRingBytes) {
      ++ev1_dropped;
      return;
    }
    const unsigned slot = static_cast<unsigned>(off / WcnMhiTreBytes);
    const unsigned buf_idx = rx_slot_buf[slot] % kIpcrRxBufs;
    if (ev_code == 2u && len > 0u && len <= kIpcrRxBufLen) {
      last_rx_len = len;
      const uint8_t *pkt = rx_bufs.cpu + buf_idx * kIpcrRxBufLen;
      handle_qrtr(pkt, len);
    } else {
      ++ev1_dropped;
    }
    rx_rd = (slot + 1u) % WcnIpcrSlots;
    /* Re-post the recycled buffer at the ring's advancing WP. */
    rx_slot_buf[rx_wp % WcnIpcrSlots] = buf_idx;
    uint8_t *tre = rx_ring.cpu + (rx_wp % WcnIpcrSlots) * WcnMhiTreBytes;
    WcnIpcrWriteTre(tre, rx_bufs.pa + buf_idx * kIpcrRxBufLen, kIpcrRxBufLen);
    rx_wp = (rx_wp + 1u) % WcnIpcrSlots;
    dma.barrier();
    write_db64(bus, chdb_off + 8u * WcnIpcrRx, rx_ring.pa + rx_wp * WcnMhiTreBytes);
  }

  void handle_qrtr(const uint8_t *buf, size_t len) {
    WcnQrtrPacket pkt{};
    if (WcnDecodeQrtr(buf, len, &pkt) != 1) {
      ++qrtr_dropped;
      if (trace_qrtr && log_fn) {
        char tb[96];
        std::snprintf(tb, sizeof(tb), "  qrtr-drop len=%zu b0..3=%02X %02X %02X %02X", len,
                      len > 0 ? buf[0] : 0, len > 1 ? buf[1] : 0, len > 2 ? buf[2] : 0,
                      len > 3 ? buf[3] : 0);
        log_fn(tb);
      }
      return;
    }
    if (trace_qrtr && log_fn) {
      char tb[128];
      if (pkt.type == WcnQrtrData && pkt.size >= 7) {
        std::snprintf(tb, sizeof(tb),
                      "  qrtr-rx type=%u sz=%zu qmi_t=%u id=0x%X txn=%u c=%d",
                      pkt.type, pkt.size, pkt.payload[0],
                      static_cast<unsigned>(get16_le(pkt.payload + 3)),
                      static_cast<unsigned>(get16_le(pkt.payload + 1)), pkt.confirm ? 1 : 0);
      } else {
        std::snprintf(tb, sizeof(tb), "  qrtr-rx type=%u sz=%zu n=%u p=%u c=%d", pkt.type, pkt.size,
                      pkt.node, pkt.port, pkt.confirm ? 1 : 0);
      }
      log_fn(tb);
    }
    if (pkt.confirm) {
      /* QRTR confirm_rx flow control (matches QcProbe QcQrtrResumeTx): send RESUME_TX
       * from dedicated tail slots in tx_buf (7680 + 4*64 <= 8192) so in-flight requests
       * at offset 0 are never overwritten. */
      uint8_t resume[WcnM1FrameBytes] = {};
      const size_t rlen = WcnEncodeResume(resume, &pkt);
      if (rlen > 0 && rlen <= 64u) {
        const size_t roff = 7680u + 64u * (resume_slot++ & 3u);
        if (roff + rlen <= tx_buf.bytes) {
          std::memcpy(tx_buf.cpu + roff, resume, rlen);
          uint8_t *tre = tx_ring.cpu + (tx_wp % WcnIpcrSlots) * WcnMhiTreBytes;
          if (WcnIpcrWriteTre(tre, tx_buf.pa + roff, static_cast<unsigned>(rlen)) == WcnOk) {
            if (trace_qrtr && log_fn) {
              char rb[96];
              std::snprintf(rb, sizeof(rb), "  qrtr-tx-resume slot=%u dst=%u:%u", tx_wp, pkt.node,
                            pkt.port);
              log_fn(rb);
            }
            tx_wp = (tx_wp + 1u) % WcnIpcrSlots;
            dma.barrier();
            write_db64(bus, chdb_off + 8u * WcnIpcrTx, tx_ring.pa + tx_wp * WcnMhiTreBytes);
          }
        }
      }
    }
    if (pkt.type == WcnQrtrNewServer) {
      WcnWlfwEndpoint ep{};
      if (WcnDecodeWlfw(&pkt, &ep) == 1) {
        wlfw = ep;
        wlfw_found = true;
      }
      return;
    }
    if (pkt.type != WcnQrtrData || !wlfw_found) return;
    WcnWlfwMessage msg{};
    if (!WcnWlfwDecode(&pkt, wlfw, &msg)) return;
    if (msg.type == 2u) { /* response */
      resp_msg = msg.id;
      resp_txn = msg.txn;
      last_resp_msg = msg.id;
      last_resp_txn = msg.txn;
      resp_bytes.assign(pkt.payload, pkt.payload + pkt.size);
      resp_ready = true;
    } else if (msg.type == 4u) { /* indication */
      if (msg.id == WlfwRequestMemory) {
        mem_req_bytes.assign(pkt.payload, pkt.payload + pkt.size);
        ind_mem_req = true;
      } else if (msg.id == WlfwMemoryReady) {
        ind_mem_ready = true;
      } else if (msg.id == WlfwFwInitDone || msg.id == WlfwFwReady) {
        ind_fw_ready = true;
      }
    }
  }

  bool send_frame(const uint8_t *data, size_t len) {
    if (len == 0 || len > 7680u || len > tx_buf.bytes) return false;
    if (trace_qrtr && log_fn) {
      char tb[160];
      if (len >= 39) {
        std::snprintf(tb, sizeof(tb),
                      "  qrtr-tx slot=%u len=%zu msg=0x%X txn=%u qlen=%u b[39..45]=%02X%02X%02X%02X%02X%02X%02X",
                      tx_wp, len, static_cast<unsigned>(get16_le(data + 35)),
                      static_cast<unsigned>(get16_le(data + 33)),
                      static_cast<unsigned>(get16_le(data + 37)),
                      len > 39 ? data[39] : 0, len > 40 ? data[40] : 0, len > 41 ? data[41] : 0,
                      len > 42 ? data[42] : 0, len > 43 ? data[43] : 0, len > 44 ? data[44] : 0,
                      len > 45 ? data[45] : 0);
      } else {
        std::snprintf(tb, sizeof(tb), "  qrtr-tx slot=%u len=%zu", tx_wp, len);
      }
      log_fn(tb);
    }
    std::memcpy(tx_buf.cpu, data, len);
    uint8_t *tre = tx_ring.cpu + (tx_wp % WcnIpcrSlots) * WcnMhiTreBytes;
    if (WcnIpcrWriteTre(tre, tx_buf.pa, static_cast<unsigned>(len)) != WcnOk) return false;
    tx_wp = (tx_wp + 1u) % WcnIpcrSlots;
    dma.barrier();
    write_db64(bus, chdb_off + 8u * WcnIpcrTx, tx_ring.pa + tx_wp * WcnMhiTreBytes);
    return true;
  }

  bool start_channel(unsigned ch, uint64_t ring_pa, uint32_t timeout_ms) {
    cmd_done = false;
    if (WcnIpcrStartCommand(&host, ch, ring_pa, &pending_cmd) != WcnOk) return false;
    dma.barrier();
    write_db64(bus, kMhiCrdbLow, pending_cmd + WcnMhiTreBytes);
    const uint64_t t0 = bus.now_ms();
    while (!cmd_done && !syserr && bus.now_ms() - t0 < timeout_ms) {
      drain_events();
      bus.sleep_ms(2);
    }
    return cmd_done && !syserr;
  }

  bool qmi_txn(uint16_t msg_id, const uint8_t *tlvs, size_t tlv_len, uint32_t timeout_ms,
               uint16_t *err_out = nullptr, bool allow_err = false) {
    const uint16_t tx = txn_id++;
    std::vector<uint8_t> frame((39u + tlv_len + 3u) & ~size_t{3}, 0);
    const size_t n = WcnEncodeQmiRequest(frame.data(), frame.size(), wlfw, tx, msg_id, tlvs,
                                         tlv_len);
    if (n == 0) return false;
    resp_ready = false;
    last_qmi_result = 0;
    last_qmi_error = 0;
    last_qmi_timed_out = false;
    if (!send_frame(frame.data(), n)) return false;

    const uint64_t t0 = bus.now_ms();
    while (bus.now_ms() - t0 < timeout_ms) {
      drain_events();
      if (syserr) return false;
      if (resp_ready && resp_msg == msg_id && resp_txn == tx) {
        WcnQrtrPacket fake{};
        fake.type = WcnQrtrData;
        fake.node = wlfw.node;
        fake.port = wlfw.port;
        fake.dst_node = WcnQrtrLocalNode;
        fake.dst_port = WcnQrtrClientPort;
        fake.payload = resp_bytes.data();
        fake.size = resp_bytes.size();
        WcnWlfwMessage m{};
        if (!WcnWlfwDecode(&fake, wlfw, &m)) return false;
        uint16_t res = 0, err = 0;
        if (!WcnWlfwResult(&m, &res, &err)) return false;
        last_qmi_result = res;
        last_qmi_error = err;
        if (err_out) *err_out = err;
        return (res == 0) || allow_err;
      }
      bus.sleep_ms(2);
    }
    last_qmi_timed_out = true;
    return false;
  }

  bool wait_ind(bool &flag, uint32_t timeout_ms) {
    const uint64_t t0 = bus.now_ms();
    while (!flag && !syserr && bus.now_ms() - t0 < timeout_ms) {
      drain_events();
      bus.sleep_ms(2);
    }
    return flag && !syserr;
  }
};

/* Minimal CE RX/TX manager for Checkpoint 8-9 (HTC/WMI/HTT handshake). */
struct CeRuntime {
  DmaRegion arena{};
  WcnCeLayout layout{};
  std::vector<uint32_t> shadows;
  uint8_t seq[8] = {};

  bool init(IQcaMmio &bus, IDmaHost &dma, std::string &err) {
    WcnCeMakeLayout(&layout);
    if (!dma.alloc(layout.bytes, WcnCeAlignment, 1ULL << 32, arena)) {
      err = "failed allocating CE ring arena (" + std::to_string(layout.bytes) + " B)";
      return false;
    }
    WcnMappedBuffer mb{arena.cpu, arena.bytes, arena.pa};
    if (!WcnCePrepare(&layout, mb)) {
      err = "WcnCePrepare failed";
      return false;
    }
    shadows = build_wcn7850_shadow_list();
    /* Write CE host ring addresses & SRNG params (matches QcProbe QcSrngSrcHwInit/DstHwInit). */
    static const uint32_t kRingId[WcnCeRingCount] = {64, 82, 101, 83, 102, 67, 68};
    static const uint32_t kSrcIx0[WcnCeRingCount] = {4u, 1024u << 16, 0u, 1024u << 16, 0u, 4u, 0u};
    static const uint32_t kSrcIx1[WcnCeRingCount] = {0u, (512u - 3u) * 2u, 0u, (64u - 3u) * 2u, 0u,
                                                     0u, 0u};
    for (unsigned i = 0; i < WcnCeRingCount; ++i) {
      const WcnCeRing &r = layout.rings[i];
      const uint64_t ring_pa = arena.pa + r.descriptors;
      const uint64_t wb_pa = arena.pa + r.writeback;
      if (!bus.write32(r.base + 0x00u, static_cast<uint32_t>(ring_pa)) ||
          !bus.write32(r.base + 0x04u, static_cast<uint32_t>((ring_pa >> 32) & 0xFFu) |
                                           ((r.words * r.slots) << 8))) {
        err = "CE SRNG register programming failed on ring " + std::to_string(i);
        return false;
      }
      put32_le(arena.cpu + r.writeback, 0u);
      bus.write32(r.head + 0u, 0u);
      bus.write32(r.head + 4u, 0u);
      if (r.kind == WcnCeStatus) {
        bus.write32(r.base + 0x08u, (kRingId[i] << 8) | r.words);
        bus.write32(r.base + 0x24u, ((0x1000u >> 3) << 16) | 4u);
        bus.write32(r.base + 0x14u, static_cast<uint32_t>(wb_pa));
        bus.write32(r.base + 0x18u, static_cast<uint32_t>(wb_pa >> 32));
        bus.write32(r.base + 0x10u, 1u << 6); /* SRNG_ENABLE */
      } else {
        bus.write32(r.base + 0x08u, r.words);
        bus.write32(r.base + 0x30u, kSrcIx0[i]);
        bus.write32(r.base + 0x34u, kSrcIx1[i]);
        bus.write32(r.base + 0x1Cu, static_cast<uint32_t>(wb_pa));
        bus.write32(r.base + 0x20u, static_cast<uint32_t>(wb_pa >> 32));
        bus.write32(r.base + 0x10u, (1u << 1) | (1u << 6)); /* MSI_LOOPCNT_DISABLE | ENABLE */
      }
    }
    /* Set DEST_CTRL max length = 2048 on CE1/CE2 (base + p*0x2000) and post initial RX heads
     * matching WcnCeMakeLayout::posted (510 on CE1, 62 on CE2). */
    for (unsigned p = 1; p <= 2; ++p) {
      const uint32_t a = kCeDstBase0 + p * 0x2000u + 0xB0u;
      uint32_t v = 0;
      if (bus.read32(a, v)) bus.write32(a, (v & ~0xFFFFu) | kCeRxBufSz);
    }
    dma.barrier();
    /* Post CE1/CE2 DST shadow heads (indices 30 and 32 in shadow list). */
    bus.write32(kHalShadowBase + 4u * 30u, layout.rings[1].posted * 2u);
    bus.write32(kHalShadowBase + 4u * 32u, layout.rings[3].posted * 2u);
    return true;
  }

  uint32_t rx_invalid_logged = 0;

  bool poll_rx(unsigned pipe, const uint8_t *&pkt, unsigned &len, size_t &rx_idx,
               size_t &st_idx, const LogFn *log = nullptr) {
    rx_idx = (pipe == 1) ? 1u : 3u;
    st_idx = (pipe == 1) ? 2u : 4u;
    const auto &rx = layout.rings[rx_idx];
    const auto &st = layout.rings[st_idx];
    const uint32_t producer =
        *reinterpret_cast<const volatile uint32_t *>(arena.cpu + st.writeback);
    std::atomic_thread_fence(std::memory_order_acquire);
    const WcnResult rc = WcnCePollRx(&rx, &st, arena.cpu, producer, &len, &pkt);
    if (rc == WcnInvalid && log && *log && rx_invalid_logged < 8u) {
      ++rx_invalid_logged;
      const uint8_t *ent =
          arena.cpu + st.descriptors + static_cast<size_t>(st.consumer) * st.words * 4u;
      char eb[176];
      std::snprintf(eb, sizeof(eb),
                    "radio: ce: poll_rx INVALID pipe=%u prod=%u st_c=%u rx_c=%u rx_p=%u len=%u",
                    pipe, producer, st.consumer, rx.consumer, rx.posted, get16_le(ent + 2u));
      (*log)(eb);
    }
    return rc == WcnOk;
  }

  void recycle_rx(size_t rx_idx, size_t st_idx, IQcaMmio &bus) {
    WcnCeRecycle(&layout.rings[rx_idx], &layout.rings[st_idx]);
    const uint32_t sh_dst = (rx_idx == 1u) ? 30u : 32u;
    const uint32_t sh_st = (rx_idx == 1u) ? 31u : 33u;
    bus.write32(kHalShadowBase + 4u * sh_dst, layout.rings[rx_idx].posted * 2u);
    bus.write32(kHalShadowBase + 4u * sh_st, layout.rings[st_idx].consumer * 4u);
  }

  bool send_htc(unsigned ce_idx, uint8_t eid, const uint8_t *body, size_t body_len,
                IQcaMmio &bus, IDmaHost &dma) {
    if (body_len + 8u > kCeRxBufSz) return false;
    auto &tx = layout.rings[ce_idx];
    const uint32_t wb = get32_le(arena.cpu + tx.writeback);
    size_t pay_off = 0;
    if (WcnCeTxSlot(&tx, wb, &pay_off) != WcnOk) return false;
    const uint8_t saved_seq = seq[eid & 7u];
    const unsigned saved_posted = tx.posted;
    uint8_t *dst = arena.cpu + pay_off;
    put32_le(dst, static_cast<uint32_t>(eid) | (static_cast<uint32_t>(body_len) << 16));
    put32_le(dst + 4, static_cast<uint32_t>(seq[eid & 7u]++) << 8);
    if (body_len > 0) std::memcpy(dst + 8, body, body_len);
    if (WcnCeTxDescriptor(&tx, arena.cpu, arena.pa + pay_off, static_cast<unsigned>(body_len + 8u)) !=
        WcnOk) {
      seq[eid & 7u] = saved_seq;
      tx.posted = saved_posted;
      return false;
    }
    dma.barrier();
    const uint32_t sh = (ce_idx == 0u) ? 29u : (ce_idx == 5u ? 34u : 35u);
    if (!bus.write32(kHalShadowBase + 4u * sh, tx.posted * tx.words)) {
      seq[eid & 7u] = saved_seq;
      tx.posted = saved_posted;
      return false;
    }
    return true;
  }
};

} // namespace

DmaPoolHost::DmaPoolHost(DmaPool &pool) : _pool(pool) {}

bool DmaPoolHost::alloc(size_t bytes, size_t align, uint64_t dma_limit, DmaRegion &out) {
  if (!bytes || !align || (align & (align - 1u)) != 0u) return false;
  const size_t pad = (align > DmaPool::kPageBytes) ? (align - DmaPool::kPageBytes) : 0u;
  const size_t pool_align = (std::min)(align, DmaPool::kPageBytes);
  if (bytes > SIZE_MAX - pad) return false;
  DmaBuf b = _pool.alloc(bytes + pad, pool_align);
  if (!b) return false;
  const uint64_t aligned = (b.pa + (align - 1u)) & ~(static_cast<uint64_t>(align) - 1u);
  if (aligned + bytes > b.pa + b.size || aligned + bytes > dma_limit) return false;
  out.cpu = b.va + (aligned - b.pa);
  out.pa = aligned;
  out.bytes = bytes;
  std::memset(out.cpu, 0, bytes);
  return true;
}

void DmaPoolHost::barrier() { std::atomic_thread_fence(std::memory_order_seq_cst); }

std::vector<uint32_t> build_wcn7850_shadow_list() {
  std::vector<uint32_t> out;
  out.reserve(36);
  for (uint32_t i = 0; i < 8; ++i) out.push_back(0xA38000u + 0x3048u + 8u * i + 4u); /* REO_DST */
  out.push_back(0xA38000u + 0x3088u + 4u);                                           /* REO_EXC */
  out.push_back(0xA38000u + 0x3028u);                                                /* REO_REINJ */
  out.push_back(0xA38000u + 0x3020u);                                                /* REO_CMD */
  out.push_back(0xA38000u + 0x30A8u + 4u);                                           /* REO_STS */
  for (uint32_t i = 0; i < 5; ++i) out.push_back(0xA44000u + 0x2000u + 8u * i);     /* TCL_DATA */
  out.push_back(0xA44000u + 0x2028u);                                                /* TCL_CMD */
  out.push_back(0xA44000u + 0x2048u + 4u);                                           /* TCL_STS */
  out.push_back(0xA34000u + 0x30B8u);                                                /* WBM_IDLE */
  out.push_back(0xA34000u + 0x3010u);                                                /* SW2WBM */
  for (uint32_t i = 0; i < 8; ++i) out.push_back(0xA34000u + 0x30C8u + 8u * i + 4u); /* WBM2SW */
  out.push_back(kCeSrcBase0 + 0x400u);
  out.push_back(kCeDstBase0 + 1u * 0x2000u + 0x400u);
  out.push_back(kCeDstBase0 + 1u * 0x2000u + 0x408u + 4u);
  out.push_back(kCeDstBase0 + 2u * 0x2000u + 0x400u);
  out.push_back(kCeDstBase0 + 2u * 0x2000u + 0x408u + 4u);
  out.push_back(kCeSrcBase0 + 3u * 0x2000u + 0x400u);
  out.push_back(kCeSrcBase0 + 4u * 0x2000u + 0x400u);
  return out;
}

bool submit_ce_wmi_cmd(WcnHtc &htc, WcnCeRing &ce3_tx, uint8_t *arena_cpu, uint64_t arena_pa,
                       uint32_t cmd_id, const void *body, size_t body_len, IQcaMmio &bus,
                       IDmaHost &dma, std::string *err_out) {
  if (!arena_cpu || htc.wmi >= WcnHtcEndpoints || body_len + 4u + 8u > kCeRxBufSz) {
    if (err_out) *err_out = "invalid WMI command parameters";
    return false;
  }
  /* Verify CE3_SRC slot availability BEFORE consuming HTC credits or sequence numbers. */
  const uint32_t wb = get32_le(arena_cpu + ce3_tx.writeback);
  size_t pay_off = 0;
  if (WcnCeTxSlot(&ce3_tx, wb, &pay_off) != WcnOk) {
    if (err_out) *err_out = "CE3_SRC ring full";
    return false;
  }
  WcnHtcEndpoint &ep = htc.endpoints[htc.wmi];
  const uint16_t saved_credits = ep.credits;
  const uint8_t saved_seq = ep.sequence;
  const unsigned saved_posted = ce3_tx.posted;

  uint8_t tx_pkt[kCeRxBufSz] = {};
  if (WcnHtcHeaderWrite(&htc, htc.wmi, body_len + 4u, tx_pkt) != WcnOk) {
    if (err_out) *err_out = "no HTC WMI credits";
    return false;
  }
  put32_le(tx_pkt + 8u, cmd_id & 0xFFFFFFu);
  if (body_len > 0u) std::memcpy(tx_pkt + 12u, body, body_len);
  std::memcpy(arena_cpu + pay_off, tx_pkt, body_len + 12u);
  if (WcnCeTxDescriptor(&ce3_tx, arena_cpu, arena_pa + pay_off,
                        static_cast<unsigned>(body_len + 12u)) != WcnOk) {
    ep.credits = saved_credits;
    ep.sequence = saved_seq;
    ce3_tx.posted = saved_posted;
    if (err_out) *err_out = "CE3_SRC descriptor write failed";
    return false;
  }
  dma.barrier();
  if (!bus.write32(kHalShadowBase + 4u * 34u, ce3_tx.posted * ce3_tx.words)) {
    ep.credits = saved_credits;
    ep.sequence = saved_seq;
    ce3_tx.posted = saved_posted;
    if (err_out) *err_out = "CE3_SRC doorbell write failed";
    return false;
  }
  return true;
}

void parse_service_ready_ext_hw_modes(std::span<const uint8_t> body,
                                      std::vector<HwModeCap> &modes_out,
                                      std::vector<MacPhyFreqCap> &phys_out) {
  modes_out.clear();
  phys_out.clear();
  size_t off = 0u;
  unsigned array_idx = 0u;
  while (off + 4u <= body.size()) {
    const uint32_t hdr = get32_le(body.data() + off);
    const uint32_t tag = hdr >> 16;
    const uint32_t len = hdr & 0xFFFFu;
    if ((len & 3u) != 0u || off + 4u + len > body.size()) break;
    const uint8_t *v = body.data() + off + 4u;
    if (tag == WcnWmiTagArrayStruct) {
      if (array_idx == 0u) {
        size_t sub = 0u;
        while (sub + 4u <= len) {
          const uint32_t sh = get32_le(v + sub);
          const uint32_t stag = sh >> 16;
          const uint32_t slen = sh & 0xFFFFu;
          if ((slen & 3u) != 0u || sub + 4u + slen > len) break;
          if (stag == WcnWmiTagHwMode && slen >= 12u) {
            HwModeCap m{};
            m.id = get32_le(v + sub + 4u);
            m.phy_map = get32_le(v + sub + 8u);
            m.cfg_type = get32_le(v + sub + 12u) & 0x0FFFFFFFu;
            modes_out.push_back(m);
          }
          sub += 4u + slen;
        }
      } else if (array_idx == 1u) {
        size_t sub = 0u;
        while (sub + 4u <= len) {
          const uint32_t sh = get32_le(v + sub);
          const uint32_t stag = sh >> 16;
          const uint32_t slen = sh & 0xFFFFu;
          if ((slen & 3u) != 0u || sub + 4u + slen > len) break;
          if (stag == WcnWmiTagMacPhyCaps && slen >= 88u) {
            const uint8_t *mp = v + sub + 4u;
            MacPhyFreqCap p{};
            p.hw_mode_id = get32_le(mp + 0u);
            p.phy_id = get32_le(mp + 8u);
            p.bands = get32_le(mp + 16u);
            p.tlv_len = slen;
            if (slen >= 232u) {
              p.low_2g = get32_le(mp + 216u);
              p.high_2g = get32_le(mp + 220u);
              p.low_5g = get32_le(mp + 224u);
              p.high_5g = get32_le(mp + 228u);
            }
            phys_out.push_back(p);
          }
          sub += 4u + slen;
        }
      }
      ++array_idx;
    }
    off += 4u + len;
  }
}

uint32_t parse_service_ready_ext2_sbs_freq(std::span<const uint8_t> body,
                                           uint32_t *hw_mode_id_out) {
  if (hw_mode_id_out) *hw_mode_id_out = 0u;
  size_t off = 0u;
  unsigned array_idx = 0u;
  while (off + 4u <= body.size()) {
    const uint32_t hdr = get32_le(body.data() + off);
    const uint32_t tag = hdr >> 16;
    const uint32_t len = hdr & 0xFFFFu;
    if ((len & 3u) != 0u || off + 4u + len > body.size()) break;
    const uint8_t *v = body.data() + off + 4u;
    if (tag == WcnWmiTagArrayStruct) {
      /* 8th ARRAY_STRUCT (0-indexed #7) in WMI_SERVICE_READY_EXT2_EVENT carries
       * ath12k_wmi_dbs_or_sbs_cap_params { hw_mode_id, sbs_lower_band_end_freq }. */
      if (array_idx == 7u && len >= 8u) {
        uint32_t mode_id = 0u;
        uint32_t cutoff = 0u;
        if (len >= 12u && (get32_le(v) & 0xFFFFu) >= 8u && (get32_le(v) >> 16) != 0u &&
            4u + (get32_le(v) & 0xFFFFu) <= len) {
          mode_id = get32_le(v + 4u);
          cutoff = get32_le(v + 8u);
        } else {
          mode_id = get32_le(v + 0u);
          cutoff = get32_le(v + 4u);
        }
        /* Reject implausible cutoffs outside the 5 GHz band so firmware TLV layout
         * shifts can never silently enable a bogus 5G+5G SBS split. */
        if (cutoff >= 5000u && cutoff <= 6000u) {
          if (hw_mode_id_out) *hw_mode_id_out = mode_id;
          return cutoff;
        }
        return 0u;
      }
      ++array_idx;
    }
    off += 4u + len;
  }
  return 0u;
}

uint32_t pick_dual_mac_hw_mode(const std::vector<HwModeCap> &modes, uint32_t *picked_cfg_out,
                               const std::vector<MacPhyFreqCap> &phys, bool want_dual_5g) {
  auto count_5g_phys = [&](uint32_t mode_id) -> unsigned {
    unsigned n = 0u;
    for (const MacPhyFreqCap &p : phys) {
      if (p.hw_mode_id == mode_id && (p.bands & WcnWmiWlan5gCap) != 0u) ++n;
    }
    return n;
  };
  auto has_dbs_2g_5g_phys = [&](uint32_t mode_id) -> bool {
    unsigned n2 = 0u, n5 = 0u;
    for (const MacPhyFreqCap &p : phys) {
      if (p.hw_mode_id != mode_id) continue;
      if ((p.bands & WcnWmiWlan2gCap) != 0u) ++n2;
      if ((p.bands & WcnWmiWlan5gCap) != 0u) ++n5;
    }
    return n2 >= 1u && n5 >= 1u;
  };

  if (want_dual_5g) {
    /* First prefer any advertised multi-PHY mode where >= 2 PHYs both support 5 GHz
     * (e.g. WCN7850 HBS/SBS mode 0x8: phy0=5G, phy1=5G). */
    for (const HwModeCap &m : modes) {
      if (count_5g_phys(m.id) >= 2u) {
        if (picked_cfg_out) *picked_cfg_out = m.cfg_type;
        return m.id;
      }
    }
  } else if (!phys.empty()) {
    /* When 2.4 GHz + 5 GHz DBS is requested (default startup / 2.4 GHz scans & STA),
     * prefer a multi-PHY mode that actually exposes both a 2.4 GHz and a 5 GHz PHY. */
    auto dbs_rank = [](uint32_t cfg_type) -> int {
      switch (cfg_type) {
        case WcnWmiHwModeDbsOrSbs: return 0;
        case WcnWmiHwModeDbsSbs: return 1;
        case WcnWmiHwModeDbs: return 2;
        default: return 10;
      }
    };
    int best_r = 99;
    uint32_t best_id = 0u, best_cfg = 0u;
    for (const HwModeCap &m : modes) {
      if (m.phy_map <= 1u || !has_dbs_2g_5g_phys(m.id)) continue;
      const int r = dbs_rank(m.cfg_type);
      if (r < best_r) {
        best_r = r;
        best_id = m.id;
        best_cfg = m.cfg_type;
      }
    }
    if (best_r < 99) {
      if (picked_cfg_out) *picked_cfg_out = best_cfg;
      return best_id;
    }
  }

  auto rank = [&](uint32_t cfg_type) -> int {
    if (want_dual_5g) {
      switch (cfg_type) {
        case WcnWmiHwModeSbs: return 0;
        case WcnWmiHwModeDbsOrSbs: return 1;
        case WcnWmiHwModeDbsSbs: return 2;
        case WcnWmiHwModeDbs: return 3;
        default: return 99;
      }
    }
    switch (cfg_type) {
      case WcnWmiHwModeDbsOrSbs: return 0; /* 5: supports both DBS (2G+5G) and HBS/SBS (5G+5G) */
      case WcnWmiHwModeDbsSbs: return 1;   /* 4: 3-PHY DBS+SBS */
      case WcnWmiHwModeSbs: return 2;      /* 3: 5G+5G SBS */
      case WcnWmiHwModeDbs: return 3;      /* 1: 2G+5G DBS */
      default: return 99;
    }
  };
  int best_rank = 99;
  uint32_t best_id = WcnWmiHwModeDbs;
  uint32_t best_cfg = WcnWmiHwModeDbs;
  for (const HwModeCap &m : modes) {
    const int r = rank(m.cfg_type);
    if (r < best_rank) {
      best_rank = r;
      best_id = m.id;
      best_cfg = m.cfg_type;
    }
  }
  if (picked_cfg_out) *picked_cfg_out = best_cfg;
  return best_id;
}

bool hw_mode_splits_5g_freqs(const std::vector<MacPhyFreqCap> &phys, uint32_t mode_id,
                             uint32_t sbs_cutoff_mhz, uint16_t freq_a, uint16_t freq_b) {
  if (freq_a < 5000u || freq_b < 5000u || freq_a == freq_b) return false;
  const uint32_t lo = std::min(freq_a, freq_b);
  const uint32_t hi = std::max(freq_a, freq_b);
  if (sbs_cutoff_mhz >= 5000u && lo <= sbs_cutoff_mhz && hi > sbs_cutoff_mhz) {
    return true;
  }
  int phy_a = -1, phy_b = -1;
  for (const MacPhyFreqCap &p : phys) {
    if (p.hw_mode_id != mode_id || (p.bands & WcnWmiWlan5gCap) == 0u) continue;
    if (p.low_5g == 0u || p.high_5g == 0u) continue;
    if (freq_a >= p.low_5g && freq_a <= p.high_5g && phy_a < 0) phy_a = static_cast<int>(p.phy_id);
    if (freq_b >= p.low_5g && freq_b <= p.high_5g && phy_b < 0) phy_b = static_cast<int>(p.phy_id);
  }
  return phy_a >= 0 && phy_b >= 0 && phy_a != phy_b;
}

BringupResult run_stage3_bringup(IQcaMmio &bus, IDmaHost &dma, IContigAllocator &wlfw_alloc,
                                 const FirmwareBundle &fw, const BringupConfig &cfg,
                                 const LogFn &log) {
  BringupResult res;

  /* --- Checkpoint 1: bus --- */
  res.stage = BringupStage::Bus;
  if (bus.bar_len() < kMinBarBytes) {
    res.error = "BAR0 smaller than 2 MiB";
    return res;
  }
  if (!bus.read32(kMhiBhiOff, res.bhi_off) || !bus.read32(kMhiBhieOff, res.bhie_off) ||
      !bus.read32(kMhiChDbOff, res.chdb_off) || !bus.read32(kMhiErDbOff, res.erdb_off) ||
      !bus.read32(kTcsrSocHwVersion, res.hw_version)) {
    res.error = "reading initial MHI/TCSR registers failed";
    return res;
  }
  if (!bus.arm_close_ops()) {
    res.error = "arming close_ops failed";
    return res;
  }
  {
    char hex[32];
    std::snprintf(hex, sizeof(hex), "0x%08X", res.hw_version);
    emit(log, std::string("radio: checkpoint 1 (bus): ok hw_ver=") + hex);
  }

  /* --- Checkpoint 2: sw_reset --- */
  res.stage = BringupStage::SwReset;
  const SwResetReport sw = sw_reset_power_on(bus, cfg.timeout_ms);
  if (!sw.ok) {
    res.error = "sw_reset: " + sw.error;
    return res;
  }
  res.bhi_off = sw.bhi_off;
  emit(log, "radio: checkpoint 2 (sw_reset): PBL reached");

  /* --- Checkpoint 3: BHI SBL load --- */
  res.stage = BringupStage::BhiSbl;
  if (fw.amss.size() <= kSblSize) {
    res.error = "amss.bin too small for SBL + BHIe";
    return res;
  }
  DmaRegion sbl{};
  if (!dma.alloc(kSblSize, 4096u, cfg.coherent_limit, sbl)) {
    res.error = "allocating 512 KiB SBL DMA buffer failed";
    return res;
  }
  std::memcpy(sbl.cpu, fw.amss.data(), kSblSize);
  dma.barrier();

  BootIoCtx io_ctx{&bus, res.bhi_off, res.bhie_off};
  WcnBootIo bio{&io_ctx, boot_io_read, boot_io_write};
  if (!WcnBhiD1Submit(&bio, sbl.pa, kSblSize, 1u)) {
    res.error = "BHI SBL submit failed";
    return res;
  }
  {
    const uint64_t t0 = bus.now_ms();
    bool sbl_ok = false;
    while (bus.now_ms() - t0 < cfg.timeout_ms) {
      uint32_t st = 0, ee = 0, mh = 0;
      if (!bus.read32(res.bhi_off + kBhiStatus, st) ||
          !bus.read32(res.bhi_off + kBhiExecEnv, ee) || !bus.read32(kMhiStatus, mh)) {
        res.error = "reading BHI/MHI status during SBL failed";
        return res;
      }
      const WcnBootResult br = WcnBhiD1Observe(st, ee, mh, 0, 0);
      if (br == WcnComplete && ee == WcnEeSbl && (mh & kMhiStatusReadyBit)) {
        sbl_ok = true;
        break;
      }
      if (br != WcnProgress && br != WcnComplete) {
        res.error = "BHI SBL transfer error";
        return res;
      }
      bus.sleep_ms(10);
    }
    if (!sbl_ok) {
      res.error = "timed out waiting for SBL EE=1 + READY";
      return res;
    }
  }
  emit(log, "radio: checkpoint 3 (bhi_sbl): SBL running and READY");

  /* --- Checkpoint 4: MHI contexts & READY -> M0 --- */
  res.stage = BringupStage::MhiM0;
  DmaRegion mhi_ctrl{};
  if (!dma.alloc(WCN_HOST_BYTES, 4096u, cfg.coherent_limit, mhi_ctrl)) {
    res.error = "allocating MHI control buffer failed";
    return res;
  }
  IpcrSession ipcr(bus, dma);
  ipcr.chdb_off = res.chdb_off;
  ipcr.erdb_off = res.erdb_off;
  ipcr.trace_qrtr = static_cast<bool>(log);
  ipcr.log_fn = log;
  WcnMappedBuffer mb{mhi_ctrl.cpu, mhi_ctrl.bytes, mhi_ctrl.pa};
  if (WcnHostInit(&ipcr.host, mb, 1u, 2u) != WcnOk || WcnHostPrime(&ipcr.host) != WcnOk) {
    res.error = "WcnHostInit/Prime failed";
    return res;
  }
  dma.barrier();

  const uint64_t cc = WcnChannelContext(&ipcr.host);
  const uint64_t ec = WcnEventContext(&ipcr.host);
  const uint64_t cr = WcnCommandContext(&ipcr.host);
  write_db64(bus, kMhiCcabapLow, cc);
  write_db64(bus, kMhiEcabapLow, ec);
  write_db64(bus, kMhiCrcbapLow, cr);
  write_db64(bus, kMhiCtrlBaseLow, 0u);
  write_db64(bus, kMhiCtrlLimitLow, 0xFFFFFFFFULL);
  write_db64(bus, kMhiDataBaseLow, 0u);
  write_db64(bus, kMhiDataLimitLow, 0xFFFFFFFFULL);

  uint32_t mhicfg = 0;
  bus.read32(kMhiCfgOff, mhicfg);
  mhicfg = (mhicfg & ~0xFFFF0000u) | (kMhiNumEvRings << 16);
  bus.write32(kMhiCfgOff, mhicfg);

  for (unsigned r = 0; r < kMhiNumEvRings; ++r) {
    write_db64(bus, res.erdb_off + 8u * r, WcnEventDoorbell(&ipcr.host, r));
  }
  uint32_t mhictrl = 0;
  bus.read32(kMhiCtrl, mhictrl);
  bus.write32(kMhiCtrl, (mhictrl & ~0x0000FF00u) | (kMhiStateM0 << 8));

  {
    const uint64_t t0 = bus.now_ms();
    bool m0_ok = false;
    while (bus.now_ms() - t0 < cfg.timeout_ms) {
      ipcr.drain_events();
      uint32_t mh = 0;
      if (!bus.read32(kMhiStatus, mh)) break;
      if (((mh >> 8) & 0xFFu) == kMhiStateM0) {
        m0_ok = true;
        break;
      }
      if (mh & kMhiStatusSysErrBit) break;
      bus.sleep_ms(10);
    }
    if (!m0_ok) {
      res.error = "device failed to reach MHI M0";
      return res;
    }
  }
  write_db64(bus, res.chdb_off + 8u * kMhiDevWakeDb, 1u);
  emit(log, "radio: checkpoint 4 (mhi_m0): M0 active, wake asserted");

  /* --- Checkpoint 5: BHIe full amss.bin upload -> AMSS (EE == 2) --- */
  res.stage = BringupStage::BhieAmss;
  struct VecPair {
    uint64_t pa;
    uint64_t len;
  };
  constexpr size_t kMaxBhieVecs = 128u;
  std::vector<VecPair> vec_entries;
  std::vector<DmaRegion> seg_regs;

  /* Entry 0 reuses the already-populated 512 KiB SBL DMA buffer verbatim. */
  vec_entries.push_back({sbl.pa, kSblSize});
  size_t off = kSblSize;
  size_t min_seg = kSblSize;
  size_t max_seg = kSblSize;

  while (off < fw.amss.size()) {
    if (vec_entries.size() >= kMaxBhieVecs) {
      res.error = "BHIe vector count exceeded 128 under fragmented <4 GiB DMA pool";
      return res;
    }
    const size_t rem = fw.amss.size() - off;
    DmaRegion seg{};
    size_t got = 0;
    for (size_t try_sz : {size_t{512u * 1024u}, size_t{256u * 1024u}, size_t{128u * 1024u},
                          size_t{64u * 1024u}}) {
      const size_t need = std::min(rem, try_sz);
      if (dma.alloc(need, 4096u, cfg.coherent_limit, seg)) {
        got = need;
        break;
      }
      if (rem <= try_sz) continue;
    }
    if (got == 0) {
      res.error = "allocating BHIe segment at offset " + std::to_string(off) + " (" +
                  std::to_string(rem) + " B left) failed";
      return res;
    }
    std::memcpy(seg.cpu, fw.amss.data() + off, got);
    vec_entries.push_back({seg.pa, got});
    seg_regs.push_back(seg);
    min_seg = std::min(min_seg, got);
    max_seg = std::max(max_seg, got);
    off += got;
  }

  const size_t vec_bytes = vec_entries.size() * 16u;
  DmaRegion vec_reg{};
  if (!dma.alloc(vec_bytes, 4096u, cfg.coherent_limit, vec_reg)) {
    res.error = "allocating BHIe vector table failed";
    return res;
  }
  for (size_t i = 0; i < vec_entries.size(); ++i) {
    put64_le(vec_reg.cpu + i * 16u, vec_entries[i].pa);
    put64_le(vec_reg.cpu + i * 16u + 8u, vec_entries[i].len);
  }
  dma.barrier();
  emit(log, "radio: checkpoint 5 (bhie_amss): uploading " + std::to_string(fw.amss.size()) +
                " B in " + std::to_string(vec_entries.size()) + " segs (min=" +
                std::to_string(min_seg >> 10) + " KiB max=" + std::to_string(max_seg >> 10) +
                " KiB)");

  uint32_t bhie_id = 0;
  if (!WcnBhieStart(&bio, vec_reg.pa, static_cast<uint32_t>(vec_bytes), &bhie_id)) {
    res.error = "WcnBhieStart failed";
    return res;
  }
  {
    const uint64_t t0 = bus.now_ms();
    bool amss_ok = false;
    uint32_t last_txst = 0, last_ee = 0, last_mh = 0;
    while (bus.now_ms() - t0 < cfg.timeout_ms) {
      ipcr.drain_events();
      uint32_t txst = 0, ee = 0, mh = 0;
      if (!bus.read32(res.bhie_off + kBhiTxVecStatus, txst) ||
          !bus.read32(res.bhi_off + kBhiExecEnv, ee) || !bus.read32(kMhiStatus, mh)) {
        res.error = "reading BHIe status failed";
        return res;
      }
      last_txst = txst;
      last_ee = ee;
      last_mh = mh;
      int acked = 0;
      const WcnBootResult br = WcnBhieObserve(bhie_id, txst, ee, mh, 0, &acked);
      if (br == WcnComplete && ee == WcnEeAmss) {
        amss_ok = true;
        break;
      }
      if (br != WcnProgress && br != WcnComplete) {
        uint32_t bhi_ec = 0, d1 = 0, d2 = 0, d3 = 0;
        bus.read32(res.bhi_off + kBhiErrCode, bhi_ec);
        bus.read32(res.bhi_off + 0x34u, d1);
        bus.read32(res.bhi_off + 0x38u, d2);
        bus.read32(res.bhi_off + 0x3Cu, d3);
        char buf[192];
        std::snprintf(buf, sizeof(buf),
                      "BHIe AMSS transfer error (txst=0x%08X ee=%u mh=0x%08X err=0x%08X "
                      "dbg=0x%08X/0x%08X/0x%08X)",
                      txst, ee, mh, bhi_ec, d1, d2, d3);
        res.error = buf;
        return res;
      }
      bus.sleep_ms(10);
    }
    if (!amss_ok) {
      char buf[128];
      std::snprintf(buf, sizeof(buf),
                    "timed out waiting for AMSS EE=2 (txst=0x%08X ee=%u mh=0x%08X)",
                    last_txst, last_ee, last_mh);
      res.error = buf;
      return res;
    }
  }
  emit(log, "radio: checkpoint 5 (bhie_amss): AMSS mission mode active");

  /* Equivalent to Linux mhi_free_bhie_table(): once EE == AMSS, firmware resides on-chip,
   * so recycle SBL, BHIe segment buffers, and vector table back into the DMA pool for
   * QMI WLFW memory requests (~15 MiB in <= 512 KiB chunks) and M3. */
  if (!cfg.keep_bhie) {
    dma.free(vec_reg);
    for (const auto &seg : seg_regs) dma.free(seg);
    dma.free(sbl);
    seg_regs.clear();
    vec_reg = {};
    sbl = {};
  }

  /* --- Checkpoint 6: IPCR ch20/21 + QRTR -> WLFW NEW_SERVER --- */
  res.stage = BringupStage::QrtrWlfw;
  if (!dma.alloc(WcnIpcrRingBytes, WcnIpcrRingBytes, cfg.coherent_limit, ipcr.tx_ring) ||
      !dma.alloc(WcnIpcrRingBytes, WcnIpcrRingBytes, cfg.coherent_limit, ipcr.rx_ring) ||
      !dma.alloc(kIpcrRxBufLen, 4096u, cfg.coherent_limit, ipcr.tx_buf) ||
      !dma.alloc(kIpcrRxBufs * kIpcrRxBufLen, 4096u, cfg.coherent_limit, ipcr.rx_bufs)) {
    res.error = "allocating IPCR rings/buffers failed";
    return res;
  }
  if (!ipcr.start_channel(WcnIpcrTx, ipcr.tx_ring.pa, cfg.timeout_ms) ||
      !ipcr.start_channel(WcnIpcrRx, ipcr.rx_ring.pa, cfg.timeout_ms)) {
    res.error = "starting IPCR channels 20/21 failed";
    return res;
  }
  for (unsigned i = 0; i < kIpcrRxBufs; ++i) {
    ipcr.rx_slot_buf[i] = i;
    uint8_t *tre = ipcr.rx_ring.cpu + i * WcnMhiTreBytes;
    WcnIpcrWriteTre(tre, ipcr.rx_bufs.pa + i * kIpcrRxBufLen, kIpcrRxBufLen);
  }
  ipcr.rx_wp = kIpcrRxBufs;
  dma.barrier();
  write_db64(bus, res.chdb_off + 8u * WcnIpcrRx, ipcr.rx_ring.pa + ipcr.rx_wp * WcnMhiTreBytes);

  uint8_t hello[WcnM1FrameBytes] = {};
  const size_t hlen = WcnEncodeHello(hello, WcnQwzWlanNode);
  if (!ipcr.send_frame(hello, hlen)) {
    res.error = "sending QRTR HELLO failed";
    return res;
  }
  if (!ipcr.wait_ind(ipcr.wlfw_found, cfg.timeout_ms)) {
    res.error = "timed out waiting for QRTR WLFW NEW_SERVER (service 69)";
    return res;
  }
  emit(log, "radio: checkpoint 6 (qrtr_wlfw): discovered WLFW node=" +
                std::to_string(ipcr.wlfw.node) + " port=" + std::to_string(ipcr.wlfw.port));

  /* --- Checkpoint 7: QMI WLFW handshake --- */
  res.stage = BringupStage::QmiWlfw;
  uint8_t body[WlfwMaxBody];
  /* Optional PHY_CAP (0x57) + HOST_CAP bit 0x08 (PCIE_GLOBAL_RESET) matching ath12k/QcProbe. */
  if (cfg.send_phy_cap) {
    if (!ipcr.qmi_txn(WcnPhyCapability, nullptr, 0, cfg.timeout_ms)) {
      emit(log, "radio: checkpoint 7 (qmi_wlfw): PHY_CAP (0x57) failed (continuing)");
    } else {
      emit(log, "radio: checkpoint 7 (qmi_wlfw): PHY_CAP (0x57) ok");
    }
  }
  size_t blen = WcnWlfwRegisterBody(body);
  if (!ipcr.qmi_txn(WlfwRegister, body, blen, cfg.timeout_ms)) {
    res.error = "QMI WLFW IND_REGISTER failed";
    return res;
  }
  blen = WcnWlfwHostBody(body);
  if (cfg.send_phy_cap) {
    /* Patch TLV 0x13 (nm_modem) from 0x06 to 0x0E (add PLATFORM_CAP_PCIE_GLOBAL_RESET = 0x08). */
    size_t hoff = 0;
    while (hoff + 3 <= blen) {
      const uint8_t t = body[hoff];
      const uint16_t l = get16_le(body + hoff + 1);
      if (t == 0x13u && l == 1u && hoff + 4 <= blen) {
        body[hoff + 3] = 0x0Eu;
        break;
      }
      hoff += 3 + l;
    }
  }
  if (!ipcr.qmi_txn(WlfwHostCap, body, blen, cfg.timeout_ms)) {
    res.error = "QMI WLFW HOST_CAP failed";
    return res;
  }

  /* REQUEST_MEM (0x35) -> RESPOND_MEM (0x36), supporting target_mem_delayed retry. */
  bool is_retry = false;
  for (int round = 0; round < 3 && !ipcr.ind_mem_ready; ++round) {
    if (!ipcr.ind_mem_req && !ipcr.wait_ind(ipcr.ind_mem_req, cfg.timeout_ms)) {
      if (ipcr.ind_mem_ready) break;
      res.error = "timed out waiting for QMI REQUEST_MEM (0x35)";
      return res;
    }
    if (ipcr.ind_mem_ready) break;
    WcnQrtrPacket fake{};
    fake.type = WcnQrtrData;
    fake.node = ipcr.wlfw.node;
    fake.port = ipcr.wlfw.port;
    fake.dst_node = WcnQrtrLocalNode;
    fake.dst_port = WcnQrtrClientPort;
    fake.payload = ipcr.mem_req_bytes.data();
    fake.size = ipcr.mem_req_bytes.size();
    WcnWlfwMessage req_msg{};
    WcnWlfwMemory segs[WlfwMaxSegments]{};
    unsigned count = WlfwMaxSegments;
    if (!WcnWlfwDecode(&fake, ipcr.wlfw, &req_msg) ||
        !WcnWlfwMemoryRequest(&req_msg, segs, &count)) {
      res.error = "malformed QMI REQUEST_MEM indication";
      return res;
    }
    ipcr.ind_mem_req = false;
    size_t req_total = 0;
    std::vector<std::pair<std::pair<uint32_t, uint32_t>, unsigned>> hist;
    for (unsigned s = 0; s < count; ++s) {
      req_total += segs[s].size;
      const auto key = std::make_pair(segs[s].type, segs[s].size);
      bool found = false;
      for (auto &kv : hist) {
        if (kv.first == key) {
          ++kv.second;
          found = true;
          break;
        }
      }
      if (!found) hist.push_back({key, 1u});
    }
    std::string hstr;
    for (const auto &kv : hist) {
      if (!hstr.empty()) hstr += ", ";
      hstr += "t" + std::to_string(kv.first.first) + ":" + std::to_string(kv.first.second >> 10) +
              "Kx" + std::to_string(kv.second);
    }
    /* Dump raw TLV 0x01 layout count (if firmware specifies sub-region constraints) for diagnostics. */
    std::span<const uint8_t> mem_tlv;
    unsigned max_layouts = 0;
    if (qmi_find_tlv(ipcr.mem_req_bytes, 0x01u, mem_tlv) && mem_tlv.size() >= 1) {
      size_t p = 1;
      const unsigned nseg = mem_tlv[0];
      for (unsigned si = 0; si < nseg && p + 9 <= mem_tlv.size(); ++si) {
        const unsigned ncfg = mem_tlv[p + 8];
        max_layouts = std::max(max_layouts, ncfg);
        p += 9 + static_cast<size_t>(ncfg) * 13u;
      }
    }
    emit(log, "radio: checkpoint 7 (qmi_wlfw): REQUEST_MEM round=" + std::to_string(round + 1) +
                  " count=" + std::to_string(count) + " total=" +
                  std::to_string(req_total >> 10) + " KiB max_cfg=" +
                  std::to_string(max_layouts) + " [" + hstr + "]");
    const AlignPolicy effective_align =
        cfg.mem_align_explicit ? cfg.mem_align
                               : default_wlfw_align_for_board(cfg.subven, cfg.subdev);
    const MemPlanResult plan =
        plan_wlfw_memory(std::span<const WcnWlfwMemory>(segs, count), wlfw_alloc, effective_align,
                         cfg.coherent_limit, cfg.allow_delayed_retry, is_retry, cfg.skip_caldb);
    if (plan.status == MemPlanStatus::Failed) {
      res.error = "WLFW memory plan failed: " + plan.note;
      return res;
    }
    if (plan.status == MemPlanStatus::Ready) {
      for (size_t si = 0; si < plan.segments.size(); ++si) {
        if (si < 6u || si + 2u >= plan.segments.size() || (plan.segments[si].address & 0x7FFFFu) != 0u) {
          char sbuf[128];
          std::snprintf(sbuf, sizeof(sbuf),
                        "  mem[%zu]: type=%u size=%u pa=0x%llX",
                        si, plan.segments[si].type, plan.segments[si].size,
                        static_cast<unsigned long long>(plan.segments[si].address));
          emit(log, sbuf);
        }
      }
    }
    blen = encode_wlfw_respond_body(plan, body, sizeof(body));
    uint16_t err_code = 0;
    const bool expect_delayed = (plan.status == MemPlanStatus::DelayedRetry);
    if (!ipcr.qmi_txn(WlfwRespondMemory, body, blen, cfg.timeout_ms, &err_code, expect_delayed)) {
      uint32_t mh = 0, ee = 0, bhi_ec = 0, d1 = 0, d2 = 0, d3 = 0;
      bus.read32(kMhiStatus, mh);
      bus.read32(res.bhi_off + kBhiExecEnv, ee);
      bus.read32(res.bhi_off + kBhiErrCode, bhi_ec);
      bus.read32(res.bhi_off + 0x34u, d1);
      bus.read32(res.bhi_off + 0x38u, d2);
      bus.read32(res.bhi_off + 0x3Cu, d3);
      char ebuf[320];
      std::snprintf(ebuf, sizeof(ebuf),
                    "QMI RESPOND_MEM (0x36) failed (round=%d blen=%zu qmi_res=%u qmi_err=%u "
                    "timeout=%d syserr=%d ee=%u mh=0x%08X ev0=0x%08X/0x%08X "
                    "err=0x%08X dbg=0x%08X/0x%08X/0x%08X)",
                    round + 1, blen, ipcr.last_qmi_result, ipcr.last_qmi_error,
                    ipcr.last_qmi_timed_out ? 1 : 0, ipcr.syserr ? 1 : 0, ee, mh,
                    ipcr.last_ev0_ctrl, ipcr.last_ev0_data, bhi_ec, d1, d2, d3);
      res.error = ebuf;
      return res;
    }
    if (expect_delayed) {
      if (err_code != 0) {
        res.error = "delayed RESPOND_MEM returned unexpected error " + std::to_string(err_code);
        return res;
      }
      res.delayed_mem_retry_used = true;
      is_retry = true;
      continue;
    }
    if (!ipcr.wait_ind(ipcr.ind_mem_ready, cfg.timeout_ms)) {
      uint32_t mh = 0, ee = 0, bhi_ec = 0, d1 = 0, d2 = 0, d3 = 0;
      bus.read32(kMhiStatus, mh);
      bus.read32(res.bhi_off + kBhiExecEnv, ee);
      bus.read32(res.bhi_off + kBhiErrCode, bhi_ec);
      bus.read32(res.bhi_off + 0x34u, d1);
      bus.read32(res.bhi_off + 0x38u, d2);
      bus.read32(res.bhi_off + 0x3Cu, d3);
      char tbuf[256];
      std::snprintf(tbuf, sizeof(tbuf),
                    "timed out waiting for QMI FW_MEM_READY (0x37) (syserr=%d ee=%u mh=0x%08X "
                    "ev0=0x%08X/0x%08X err=0x%08X dbg=0x%08X/0x%08X/0x%08X)",
                    ipcr.syserr ? 1 : 0, ee, mh, ipcr.last_ev0_ctrl, ipcr.last_ev0_data,
                    bhi_ec, d1, d2, d3);
      res.error = tbuf;
      return res;
    }
  }
  if (!ipcr.ind_mem_ready) {
    res.error = "FW_MEM_READY not received after memory negotiation";
    return res;
  }

  auto diag_suffix = [&]() -> std::string {
    uint32_t mh = 0, ee = 0, bhi_ec = 0, d1 = 0, d2 = 0, d3 = 0;
    bus.read32(kMhiStatus, mh);
    bus.read32(res.bhi_off + kBhiExecEnv, ee);
    bus.read32(res.bhi_off + kBhiErrCode, bhi_ec);
    bus.read32(res.bhi_off + 0x34u, d1);
    bus.read32(res.bhi_off + 0x38u, d2);
    bus.read32(res.bhi_off + 0x3Cu, d3);
    const uint64_t ch20_rp = get64_le(ipcr.host.cpu + 10240u + 20u * 44u + 28u);
    const uint64_t ch21_rp = get64_le(ipcr.host.cpu + 10240u + 21u * 44u + 28u);
    const uint64_t er1_rp = get64_le(ipcr.host.cpu + 15872u + 44u + 28u);
    const uint64_t tx_slot_rp =
        (ch20_rp >= ipcr.tx_ring.pa) ? (ch20_rp - ipcr.tx_ring.pa) / WcnMhiTreBytes : 9999u;
    const uint64_t rx_slot_rp =
        (ch21_rp >= ipcr.rx_ring.pa) ? (ch21_rp - ipcr.rx_ring.pa) / WcnMhiTreBytes : 9999u;
    char dbuf[420];
    std::snprintf(dbuf, sizeof(dbuf),
                  " (qmi_res=%u qmi_err=%u timeout=%d syserr=%d ee=%u mh=0x%08X "
                  "ev0=0x%08X/0x%08X ev1=0x%08X/0x%08X ev1_n=%u drop=%u qdrop=%u "
                  "tx=%llu/%u rx=%llu/%u er1_rp=0x%llX lrx=%u lresp=0x%X/%u "
                  "err=0x%08X dbg=0x%08X/0x%08X/0x%08X)",
                  ipcr.last_qmi_result, ipcr.last_qmi_error,
                  ipcr.last_qmi_timed_out ? 1 : 0, ipcr.syserr ? 1 : 0, ee, mh,
                  ipcr.last_ev0_ctrl, ipcr.last_ev0_data, ipcr.last_ev1_ctrl, ipcr.last_ev1_data,
                  ipcr.ev1_total, ipcr.ev1_dropped, ipcr.qrtr_dropped,
                  static_cast<unsigned long long>(tx_slot_rp), ipcr.tx_wp,
                  static_cast<unsigned long long>(rx_slot_rp), ipcr.rx_wp,
                  static_cast<unsigned long long>(er1_rp), ipcr.last_rx_len,
                  ipcr.last_resp_msg, ipcr.last_resp_txn, bhi_ec, d1, d2, d3);
    return std::string(dbuf);
  };

  /* TARGET_CAP (0x24). */
  if (!ipcr.qmi_txn(WlfwTargetCap, nullptr, 0, cfg.timeout_ms)) {
    res.error = "QMI TARGET_CAP (0x24) failed" + diag_suffix();
    return res;
  }
  {
    std::span<const uint8_t> tlv;
    if (qmi_find_tlv(ipcr.resp_bytes, 0x10u, tlv) && tlv.size() >= 4) {
      res.chip_id = get32_le(tlv.data());
    }
    if (qmi_find_tlv(ipcr.resp_bytes, 0x11u, tlv) && tlv.size() >= 4) {
      res.board_id = get32_le(tlv.data());
    }
    if (qmi_find_tlv(ipcr.resp_bytes, 0x1Cu, tlv) && tlv.size() >= 16) {
      res.cmem_base = static_cast<uint32_t>(get64_le(tlv.data()));
    }
  }
  emit(log, "radio: checkpoint 7 (qmi_wlfw): FW_MEM_READY + TARGET_CAP chip_id=" +
                std::to_string(res.chip_id) + " board_id=" + std::to_string(res.board_id) +
                " cmem_base=" + std::to_string(res.cmem_base));

  /* REGDB + BDF download from board-2.bin. */
  BoardEntry regdb{}, bdf{};
  if (!select_regdb(fw.board2, cfg.subven, cfg.subdev, res.chip_id, res.board_id, regdb)) {
    res.error = "regdb not found in board-2.bin";
    return res;
  }
  if (!select_bdf(fw.board2, cfg.subven, cfg.subdev, res.chip_id, res.board_id, bdf)) {
    char berr[224];
    std::snprintf(berr, sizeof(berr),
                  "unsupported board subsys=%04X:%04X (chip_id=%u board_id=%u): "
                  "no exact BDF in board-2.bin (refusing generic fallback)",
                  static_cast<unsigned>(cfg.subven), static_cast<unsigned>(cfg.subdev),
                  res.chip_id, res.board_id);
    res.error = berr;
    return res;
  }
  res.regdb_name = regdb.matched_name;
  res.bdf_name = bdf.matched_name;
  emit(log, "radio: checkpoint 7 (qmi_wlfw): regdb=" + regdb.matched_name + " (" +
                std::to_string(regdb.data.size()) + " B) bdf=" + bdf.matched_name + " (" +
                std::to_string(bdf.data.size()) + " B, elf=" + (bdf.is_elf ? "yes" : "no") +
                ")");

  auto send_bdf = [&](const BoardEntry &entry, uint8_t bdf_type, const char *what) -> bool {
    uint32_t rem = static_cast<uint32_t>(entry.data.size());
    uint32_t seg = 0;
    size_t off = 0;
    const uint32_t chunk_cap = (cfg.bdf_chunk > 0 && cfg.bdf_chunk < WlfwBdfChunk)
                                   ? cfg.bdf_chunk
                                   : WlfwBdfChunk;
    while (rem > 0) {
      uint32_t sent = 0;
      size_t n = 0;
      if (chunk_cap == WlfwBdfChunk) {
        n = WcnWlfwBdfBody(body, entry.data.data() + off, rem, seg, res.board_id,
                           bdf_type, &sent);
      } else {
        sent = std::min(rem, chunk_cap);
        uint8_t *p = body;
        *p++ = 0x01u; put16_le(p, 1u); p += 2; *p++ = 1u;
        *p++ = 0x10u; put16_le(p, 4u); p += 2; put32_le(p, res.board_id); p += 4;
        *p++ = 0x11u; put16_le(p, 4u); p += 2; put32_le(p, rem); p += 4;
        *p++ = 0x12u; put16_le(p, 4u); p += 2; put32_le(p, seg); p += 4;
        *p++ = 0x13u; put16_le(p, static_cast<uint16_t>(sent + 2u)); p += 2;
        put16_le(p, static_cast<uint16_t>(sent)); p += 2;
        std::memcpy(p, entry.data.data() + off, sent); p += sent;
        *p++ = 0x14u; put16_le(p, 1u); p += 2; *p++ = (sent == rem) ? 1u : 0u;
        *p++ = 0x15u; put16_le(p, 1u); p += 2; *p++ = bdf_type;
        n = static_cast<size_t>(p - body);
      }
      if (n == 0 || sent == 0 || !ipcr.qmi_txn(WlfwBdf, body, n, cfg.timeout_ms)) {
        res.error = std::string(what) + " download failed at seg " + std::to_string(seg) +
                    " (type=" + std::to_string(bdf_type) + " rem=" + std::to_string(rem) +
                    " n=" + std::to_string(n) + ")" + diag_suffix();
        return false;
      }
      rem -= sent;
      off += sent;
      ++seg;
    }
    emit(log, std::string("radio: checkpoint 7 (qmi_wlfw): ") + what + " uploaded in " +
                  std::to_string(seg) + " segs");
    return true;
  };
  if (!cfg.skip_regdb) {
    if (!send_bdf(regdb, WlfwRegDb, "REGDB")) return res;
  } else {
    emit(log, "radio: checkpoint 7 (qmi_wlfw): REGDB skipped (diagnostic)");
  }
  if (!send_bdf(bdf, bdf.is_elf ? WlfwBoardFile : 0u, "BDF")) return res;

  /* M3_INFO (0x3C). */
  DmaRegion m3_reg{};
  if (!dma.alloc(fw.m3.size(), 4096u, cfg.coherent_limit, m3_reg)) {
    res.error = "allocating M3 DMA buffer failed";
    return res;
  }
  std::memcpy(m3_reg.cpu, fw.m3.data(), fw.m3.size());
  dma.barrier();
  blen = WcnWlfwM3Body(body, m3_reg.pa, static_cast<uint32_t>(fw.m3.size()));
  if (!ipcr.qmi_txn(WlfwM3, body, blen, cfg.timeout_ms)) {
    res.error = "QMI M3_INFO (0x3C) failed" + diag_suffix();
    return res;
  }

  if (!ipcr.wait_ind(ipcr.ind_fw_ready, cfg.timeout_ms)) {
    res.error = "timed out waiting for QMI FW_READY (0x38)" + diag_suffix();
    return res;
  }
  emit(log, "radio: checkpoint 7 (qmi_wlfw): FW_READY (chip_id=" + std::to_string(res.chip_id) +
                " board_id=" + std::to_string(res.board_id) +
                (res.delayed_mem_retry_used ? " delayed_retry=yes" : "") + ")");
  if (cfg.stop_after_fw_ready) {
    res.ok = true;
    res.stage = BringupStage::Complete;
    return res;
  }

  /* --- Checkpoint 8: WLAN_INI/CFG/MODE(MISSION) + Copy Engines --- */
  res.stage = BringupStage::CeStart;
  CeRuntime ce;
  WcnCeMakeLayout(&ce.layout);
  blen = WcnWlfwWlanBody(body, WlfwWlanIni, &ce.layout);
  if (!blen || !ipcr.qmi_txn(WlfwWlanIni, body, blen, cfg.timeout_ms)) {
    res.error = "QMI WLAN_INI (0x2F) failed" + diag_suffix();
    return res;
  }
  /* Encode WLAN_CFG (0x23) with the full 36-entry shadow list (29 UMAC + 7 CE)
   * so CE shadow indices 29..35 match CeRuntime and ath12k/QcProbe 1:1. */
  {
    static const uint32_t kTgtCe[9][5] = {
        {0, 2, 32, 2048, 0},  {1, 1, 32, 2048, 0},  {2, 1, 32, 2048, 0},
        {3, 2, 32, 2048, 0},  {4, 2, 256, 256, 8},  {5, 1, 32, 2048, 0},
        {6, 3, 32, 16384, 0}, {7, 4, 0, 0, 8},      {8, 3, 32, 16384, 0},
    };
    static const uint32_t kSvcMap[14][3] = {
        {0x104, 2, 3}, {0x104, 1, 2}, {0x102, 2, 3}, {0x102, 1, 2}, {0x101, 2, 3},
        {0x101, 1, 2}, {0x103, 2, 3}, {0x103, 1, 2}, {0x100, 2, 3}, {0x100, 1, 2},
        {0x001, 2, 0}, {0x001, 1, 2}, {0x300, 2, 4}, {0x300, 1, 1},
    };
    const auto shadows = build_wcn7850_shadow_list();
    uint8_t *p = body;
    *p++ = 0x10u;
    put16_le(p, 3u);
    p += 2;
    std::memcpy(p, "WIN", 3);
    p += 3;
    *p++ = 0x11u;
    put16_le(p, static_cast<uint16_t>(1u + 9u * 20u));
    p += 2;
    *p++ = 9u;
    for (int i = 0; i < 9; ++i) {
      for (int k = 0; k < 5; ++k, p += 4) put32_le(p, kTgtCe[i][k]);
    }
    *p++ = 0x12u;
    put16_le(p, static_cast<uint16_t>(1u + 14u * 12u));
    p += 2;
    *p++ = 14u;
    for (int i = 0; i < 14; ++i) {
      for (int k = 0; k < 3; ++k, p += 4) put32_le(p, kSvcMap[i][k]);
    }
    *p++ = 0x17u;
    put16_le(p, static_cast<uint16_t>(1u + shadows.size() * 4u));
    p += 2;
    *p++ = static_cast<uint8_t>(shadows.size());
    for (uint32_t reg : shadows) {
      put32_le(p, reg);
      p += 4;
    }
    blen = static_cast<size_t>(p - body);
  }
  if (!blen || !ipcr.qmi_txn(WlfwWlanCfg, body, blen, cfg.timeout_ms)) {
    res.error = "QMI WLAN_CFG (0x23) failed" + diag_suffix();
    return res;
  }
  blen = WcnWlfwModeBody(body, WlfwModeNormal);
  if (!blen || !ipcr.qmi_txn(WlfwWlanMode, body, blen, cfg.timeout_ms)) {
    res.error = "QMI WLAN_MODE(MISSION) (0x22) failed" + diag_suffix();
    return res;
  }
  if (!ce.init(bus, dma, res.error)) return res;
  emit(log, "radio: checkpoint 8 (ce_start): CE rings and 36 shadows programmed");

  /* --- Checkpoint 9: HTC READY + connect HTT & WMI_CONTROL --- */
  res.stage = BringupStage::HtcWmi;
  auto wait_htc_ctrl = [&](WcnHtcReady *ready_out, uint8_t *ctrl_out, size_t *ctrl_len) -> bool {
    const uint64_t t0 = bus.now_ms();
    while (bus.now_ms() - t0 < cfg.timeout_ms) {
      for (unsigned pipe : {1u, 2u}) {
        const uint8_t *pkt = nullptr;
        unsigned plen = 0;
        size_t rx_idx = 0, st_idx = 0;
        if (!ce.poll_rx(pipe, pkt, plen, rx_idx, st_idx)) continue;
        if (plen >= 8 && pkt[0] == 0u) {
          if (ready_out) {
            if (WcnDecodeHtcReady(pkt, plen, ready_out) == WcnOk) {
              ce.recycle_rx(rx_idx, st_idx, bus);
              return true;
            }
          } else if (ctrl_out && ctrl_len) {
            const size_t avail = std::min<size_t>(plen - 8u, *ctrl_len);
            std::memcpy(ctrl_out, pkt + 8, avail);
            *ctrl_len = avail;
            ce.recycle_rx(rx_idx, st_idx, bus);
            return true;
          }
        }
        ce.recycle_rx(rx_idx, st_idx, bus);
      }
      bus.sleep_ms(2);
    }
    return false;
  };

  WcnHtcReady htc_ready{};
  if (!wait_htc_ctrl(&htc_ready, nullptr, nullptr)) {
    const uint32_t ce1_wb = get32_le(ce.arena.cpu + ce.layout.rings[2].writeback);
    const uint32_t ce2_wb = get32_le(ce.arena.cpu + ce.layout.rings[4].writeback);
    const uint32_t ce0_wb = get32_le(ce.arena.cpu + ce.layout.rings[0].writeback);
    char cbuf[128];
    std::snprintf(cbuf, sizeof(cbuf), " ce1_sts_wb=%u ce2_sts_wb=%u ce0_tp_wb=%u", ce1_wb, ce2_wb,
                  ce0_wb);
    res.error = "timed out waiting for HTC READY on CE1/CE2" + std::string(cbuf) + diag_suffix();
    return res;
  }
  res.htc_credits = htc_ready.credits;

  auto connect_svc = [&](unsigned svc, unsigned credits, uint8_t &ep_out,
                         const char *name) -> bool {
    uint8_t req[8] = {};
    const size_t rlen = WcnHtcConnectBody(req, svc, credits);
    if (rlen == 0 || !ce.send_htc(0u, 0u, req, rlen, bus, dma)) {
      res.error = std::string("HTC connect send failed for ") + name;
      return false;
    }
    uint8_t rsp[64] = {};
    size_t rsp_len = sizeof(rsp);
    if (!wait_htc_ctrl(nullptr, rsp, &rsp_len) || rsp_len < 8 || get16_le(rsp) != 3u ||
        rsp[4] != 0u) {
      res.error = std::string("HTC connect failed for ") + name;
      return false;
    }
    // Endpoint zero is HTC control. Check both limits before publishing
    // a service id, even when bring-up stops before WMI initialization.
    const unsigned ep = rsp[5];
    if (get16_le(rsp + 2) != svc || ep == 0u || ep >= WcnHtcEndpoints ||
        ep >= htc_ready.endpoints || (svc == kHtcSvcWmi && ep == res.htt_ep)) {
      res.error = std::string("invalid HTC endpoint for ") + name;
      return false;
    }
    ep_out = rsp[5];
    return true;
  };

  if (!connect_svc(kHtcSvcHtt, 0u, res.htt_ep, "HTT")) return res;
  if (!connect_svc(kHtcSvcWmi, res.htc_credits, res.wmi_ep, "WMI_CONTROL")) return res;

  emit(log, "radio: checkpoint 9 (htc_wmi): HTC READY credits=" + std::to_string(res.htc_credits) +
                " htt_ep=" + std::to_string(res.htt_ep) +
                " wmi_ep=" + std::to_string(res.wmi_ep));
  if (!cfg.run_wmi_init) {
    res.ok = true;
    res.stage = BringupStage::Complete;
    return res;
  }

  /* --- Checkpoint 10–11 (Stage 3b-1): DP setup, WMI_INIT -> WMI_READY (MAC) + HTT_VERSION --- */
  res.stage = BringupStage::WmiReady;
  DpRuntime dp;
  if (!dp.setup_common(bus, dma, res.cmem_base, cfg.coherent_limit, res.error, log)) return res;

  WcnHtc htc{};
  WcnHtcStart(&htc, htc_ready);
  {
    /* Register connected HTT and WMI endpoints inside WcnHtc using the real limits. */
    htc.endpoints[res.htt_ep].connected = 1;
    htc.endpoints[res.htt_ep].limit = 256;
    htc.endpoints[res.htt_ep].flow = 0;
    htc.endpoints[res.htt_ep].tx_pipe = 4;
    htc.endpoints[res.htt_ep].rx_pipe = 1;
    htc.htt = res.htt_ep;

    htc.endpoints[res.wmi_ep].connected = 1;
    htc.endpoints[res.wmi_ep].limit = 2048;
    htc.endpoints[res.wmi_ep].flow = 1;
    htc.endpoints[res.wmi_ep].tx_pipe = 3;
    htc.endpoints[res.wmi_ep].rx_pipe = 2;
    htc.endpoints[res.wmi_ep].credits = htc_ready.credits;
    htc.wmi = res.wmi_ep;
  }

  /* HTC SETUP_COMPLETE_EX on ep 0 (CE0_SRC). */
  {
    uint8_t complete[12] = {};
    complete[0] = 5u;
    if (!ce.send_htc(0u, 0u, complete, sizeof(complete), bus, dma)) {
      res.error = "HTC SETUP_COMPLETE_EX send failed";
      return res;
    }
    emit(log, "radio: checkpoint 10 (wmi_init): HTC SETUP_COMPLETE_EX sent");
  }

  WcnWmi wmi{};
  std::vector<HwModeCap> hw_modes;
  std::vector<MacPhyFreqCap> mac_phys;
  uint32_t sbs_lower_band_end_freq = 0u;
  uint32_t sbs_hw_mode_id = 0u;
  std::vector<std::pair<uint32_t, std::vector<uint8_t>>> pending_wmi;
  std::vector<std::vector<uint8_t>> pending_htt;
  std::function<void(std::span<const uint8_t>)> *active_htt_cb = nullptr;
  uint32_t htc_invalid_logged = 0u;
  auto poll_ce_htc = [&](bool &saw_htt_ver, bool &saw_wmi_ready,
                         const std::function<void(uint32_t, std::span<const uint8_t>)> *on_wmi,
                         bool quiet_wmi) {
    for (unsigned pipe : {1u, 2u}) {
      const uint8_t *pkt = nullptr;
      unsigned plen = 0;
      size_t rx_idx = 0, st_idx = 0;
      while (ce.poll_rx(pipe, pkt, plen, rx_idx, st_idx, log ? &log : nullptr)) {
        /* Copy packet and recycle the CE RX slot BEFORE invoking any WMI/HTT callback.
         * Callbacks (e.g. WifiStation assoc/deauth -> QcaStation send_wmi/poll_until)
         * re-enter poll_ce_htc; recycling after the callback would double-process and
         * double-recycle the same slot, advancing consumer past producer permanently. */
        uint8_t pkt_copy[kCeRxBufSz];
        const unsigned copy_len = std::min<unsigned>(plen, kCeRxBufSz);
        if (copy_len > 0u) std::memcpy(pkt_copy, pkt, copy_len);
        WcnHtcPacket hp{};
        const WcnResult hr = WcnHtcReceive(&htc, pipe, pkt_copy, copy_len, &hp);
        ce.recycle_rx(rx_idx, st_idx, bus);
        if (hr != WcnOk && log && htc_invalid_logged < 16u) {
          ++htc_invalid_logged;
          char hb[160];
          std::snprintf(hb, sizeof(hb),
                        "radio: htc: rx INVALID pipe=%u len=%u hdr=%02X %02X %02X %02X %02X %02X %02X %02X cred=%u",
                        pipe, copy_len,
                        copy_len > 0 ? pkt_copy[0] : 0, copy_len > 1 ? pkt_copy[1] : 0,
                        copy_len > 2 ? pkt_copy[2] : 0, copy_len > 3 ? pkt_copy[3] : 0,
                        copy_len > 4 ? pkt_copy[4] : 0, copy_len > 5 ? pkt_copy[5] : 0,
                        copy_len > 6 ? pkt_copy[6] : 0, copy_len > 7 ? pkt_copy[7] : 0,
                        htc.endpoints[htc.wmi].credits);
          log(hb);
        }
        if (hr == WcnOk && hp.bytes > 0) {
          if (hp.endpoint == htc.wmi) {
            if (on_wmi) {
              if (hp.bytes >= 4u) {
                const uint32_t ev_id = get32_le(hp.body) & 0xFFFFFFu;
                (*on_wmi)(ev_id, std::span<const uint8_t>(hp.body + 4u, hp.bytes - 4u));
              }
            } else if (quiet_wmi) {
              if (hp.bytes >= 4u) {
                const uint32_t ev_id = get32_le(hp.body) & 0xFFFFFFu;
                pending_wmi.emplace_back(
                    ev_id, std::vector<uint8_t>(hp.body + 4u, hp.body + hp.bytes));
              }
            } else {
              uint32_t ev_id = 0;
              const WcnResult wr = WcnWmiEvent(&wmi, hp.body, hp.bytes, &ev_id);
              if (ev_id == WcnWmiServiceExt && wr == WcnOk && hp.bytes > 4u) {
                parse_service_ready_ext_hw_modes(
                    std::span<const uint8_t>(hp.body + 4u, hp.bytes - 4u), hw_modes, mac_phys);
              } else if (ev_id == WcnWmiServiceExt2 && wr == WcnOk && hp.bytes > 4u) {
                sbs_lower_band_end_freq = parse_service_ready_ext2_sbs_freq(
                    std::span<const uint8_t>(hp.body + 4u, hp.bytes - 4u), &sbs_hw_mode_id);
              } else if (ev_id == WcnWmiReady && wr == WcnOk) {
                saw_wmi_ready = true;
              }
              if (log) {
                char eb[128];
                std::snprintf(eb, sizeof(eb),
                              "  wmi-ev id=0x%X len=%zu rc=%d sr=%d ext=%d ext2=%d cnt=%u",
                              ev_id, hp.bytes, static_cast<int>(wr), wmi.service_ready, wmi.ext,
                              wmi.ext2, wmi.count);
                log(eb);
              }
            }
          } else if (hp.endpoint == htc.htt) {
            if (!saw_htt_ver) {
              uint8_t maj = 0, min = 0;
              const WcnResult hvr = WcnHttVersion(hp.body, hp.bytes, &maj, &min);
              if (hvr == WcnOk) {
                res.htt_major = maj;
                res.htt_minor = min;
                saw_htt_ver = true;
              }
            }
            if (active_htt_cb && *active_htt_cb) {
              if (on_wmi) {
                (*active_htt_cb)(std::span<const uint8_t>(hp.body, hp.bytes));
              } else if (quiet_wmi) {
                pending_htt.emplace_back(hp.body, hp.body + hp.bytes);
              }
            }
          }
        }
      }
    }
  };

  bool saw_htt_ver = false;
  bool saw_wmi_ready = false;
  {
    const uint64_t t0 = bus.now_ms();
    while (!WcnWmiCanInit(&wmi) && bus.now_ms() - t0 < cfg.timeout_ms) {
      ipcr.drain_events();
      if (ipcr.syserr) break;
      poll_ce_htc(saw_htt_ver, saw_wmi_ready, nullptr, false);
      if (wmi.service_ready && wmi.count > 0) break;
      bus.sleep_ms(2);
    }
  }
  if (!WcnWmiCanInit(&wmi)) {
    char wbuf[160];
    std::snprintf(wbuf, sizeof(wbuf),
                  "WMI_SERVICE_READY incomplete (sr=%d ext=%d ext2=%d count=%u state=%d)",
                  wmi.service_ready, wmi.ext, wmi.ext2, wmi.count, static_cast<int>(wmi.caps.state));
    res.error = std::string(wbuf) + diag_suffix();
    return res;
  }
  if (!dp.setup_pre_init(bus, dma, cfg.coherent_limit, res.error, log)) return res;
  {
    uint32_t ee_chk = 0, mh_chk = 0;
    bus.read32(res.bhi_off + kBhiExecEnv, ee_chk);
    bus.read32(kMhiStatus, mh_chk);
    emit(log, "radio: checkpoint 10 (pre_wmi_init): ee=" + std::to_string(ee_chk) +
                  " mh=" + std::to_string(mh_chk) + " chains=" + std::to_string(wmi.rx_chains) +
                  " meta=" + std::to_string(wmi.peer_metadata) +
                  " reg_cc_ext=" + std::to_string(WcnWmiHasService(&wmi, WcnWmiServiceRegCcExt) ? 1 : 0) +
                  " meta_v1=" + std::to_string(WcnWmiHasService(&wmi, WcnWmiServicePeerMetadataV1) ? 1 : 0) +
                  " bands=" + std::to_string(wmi.caps.supported_bands));
  }

  /* Send WMI_INIT (cmd 0x1) on CE3_SRC (WMI endpoint, credit-flowed). */
  {
    uint8_t init_buf[512] = {};
    const size_t ilen = WcnWmiInitBody(&wmi, init_buf, sizeof(init_buf));
    if (ilen == 0) {
      res.error = "WcnWmiInitBody failed";
      return res;
    }
    /* Match QcProbe/ath12k WCN7850 flags2 (word 67 of RESOURCE_CONFIG, byte offset 40+67*4=308):
     * include bit 18 in addition to wmi_m3b.c's defaults. Keep bmiss/roam offload counts non-zero
     * as WCN7850 FW asserts (ee=3) during STA VDEV_CREATE/VDEV_START if those pools are 0. */
    if (ilen >= 312u) {
      uint32_t f2 = get32_le(init_buf + 308u);
      f2 |= (1u << 18);
      put32_le(init_buf + 308u, f2);
      char fbuf[96];
      std::snprintf(fbuf, sizeof(fbuf), "radio: checkpoint 10 (wmi_init): flags2=0x%08X", f2);
      emit(log, fbuf);
    }
    auto &tx = ce.layout.rings[5]; /* CE3_SRC */
    const uint32_t wb = get32_le(ce.arena.cpu + tx.writeback);
    size_t pay_off = 0;
    if (WcnCeTxSlot(&tx, wb, &pay_off) != WcnOk) {
      res.error = "CE3_SRC TX ring full for WMI_INIT";
      return res;
    }
    const uint16_t saved_credits = htc.endpoints[htc.wmi].credits;
    const uint8_t saved_seq = htc.endpoints[htc.wmi].sequence;
    const unsigned saved_posted = tx.posted;
    uint8_t tx_pkt[512 + 8] = {};
    const WcnResult hdr_rc = WcnHtcHeaderWrite(&htc, htc.wmi, ilen, tx_pkt);
    if (hdr_rc != WcnOk) {
      res.error = "WcnHtcHeaderWrite for WMI_INIT failed (rc=" +
                  std::to_string(static_cast<int>(hdr_rc)) + ")";
      return res;
    }
    std::memcpy(tx_pkt + 8, init_buf, ilen);
    std::memcpy(ce.arena.cpu + pay_off, tx_pkt, ilen + 8u);
    if (WcnCeTxDescriptor(&tx, ce.arena.cpu, ce.arena.pa + pay_off,
                          static_cast<unsigned>(ilen + 8u)) != WcnOk) {
      htc.endpoints[htc.wmi].credits = saved_credits;
      htc.endpoints[htc.wmi].sequence = saved_seq;
      tx.posted = saved_posted;
      res.error = "CE3_SRC descriptor write failed for WMI_INIT";
      return res;
    }
    dma.barrier();
    if (!bus.write32(kHalShadowBase + 4u * 34u, tx.posted * tx.words)) {
      htc.endpoints[htc.wmi].credits = saved_credits;
      htc.endpoints[htc.wmi].sequence = saved_seq;
      tx.posted = saved_posted;
      res.error = "CE3_SRC doorbell write failed for WMI_INIT";
      return res;
    }
    emit(log, "radio: checkpoint 10 (wmi_init): WMI_INIT sent (" + std::to_string(ilen) + " B)");
  }

  /* Wait for WMI_READY BEFORE sending HTT_VERSION_REQ (matching QcProbe ordering). */
  {
    const uint64_t t0 = bus.now_ms();
    while (!saw_wmi_ready && bus.now_ms() - t0 < cfg.timeout_ms) {
      ipcr.drain_events();
      if (ipcr.syserr) break;
      poll_ce_htc(saw_htt_ver, saw_wmi_ready, nullptr, false);
      bus.sleep_ms(2);
    }
  }
  if (!saw_wmi_ready) {
    res.error = "timed out waiting for WMI_READY (0x2)" + diag_suffix();
    return res;
  }

  /* Send HTT_H2T_MSG_TYPE_VERSION_REQ (4 zero bytes) on CE4_SRC (HTT endpoint). */
  {
    const uint8_t ver_req[4] = {};
    if (!ce.send_htc(6u, res.htt_ep, ver_req, sizeof(ver_req), bus, dma)) {
      res.error = "HTT VERSION_REQ send failed";
      return res;
    }
    const uint64_t t0 = bus.now_ms();
    while (!saw_htt_ver && bus.now_ms() - t0 < 3000u) {
      ipcr.drain_events();
      if (ipcr.syserr) break;
      poll_ce_htc(saw_htt_ver, saw_wmi_ready, nullptr, false);
      bus.sleep_ms(2);
    }
    if (!saw_htt_ver) {
      res.error = "timed out waiting for HTT_T2H_VERSION_CONF" + diag_suffix();
      return res;
    }
  }
  std::memcpy(res.mac, wmi.mac, 6);
  res.wmi_ready = true;
  if (log) {
    char mbuf[160];
    std::snprintf(mbuf, sizeof(mbuf),
                  "radio: checkpoint 11 (wmi_ready): MAC=%02X:%02X:%02X:%02X:%02X:%02X "
                  "htt=%u.%u bands=0x%X radios=%u chains=%u/%u",
                  res.mac[0], res.mac[1], res.mac[2], res.mac[3], res.mac[4], res.mac[5],
                  res.htt_major, res.htt_minor, wmi.caps.supported_bands, wmi.caps.radios,
                  wmi.caps.tx_chain_mask, wmi.caps.rx_chain_mask);
    log(mbuf);
    if (!hw_modes.empty() || sbs_lower_band_end_freq != 0u) {
      std::string hm = "radio: checkpoint 11 (hw_modes):";
      for (const HwModeCap &m : hw_modes) {
        char tb[48];
        std::snprintf(tb, sizeof(tb), " [id=0x%X phy=0x%X cfg=%u]", m.id, m.phy_map, m.cfg_type);
        hm += tb;
      }
      if (sbs_lower_band_end_freq != 0u) {
        char sb[64];
        std::snprintf(sb, sizeof(sb), " sbs_cutoff=%uMHz(mode=0x%X)",
                      sbs_lower_band_end_freq, sbs_hw_mode_id);
        hm += sb;
      }
      log(hm);
    }
    if (!mac_phys.empty()) {
      std::string mp = "radio: checkpoint 11 (mac_phys):";
      for (const MacPhyFreqCap &p : mac_phys) {
        char tb[112];
        std::snprintf(tb, sizeof(tb), " [m=0x%X p=%u b=0x%X len=%u 2g=%u-%u 5g=%u-%u]",
                      p.hw_mode_id, p.phy_id, p.bands, p.tlv_len,
                      p.low_2g, p.high_2g, p.low_5g, p.high_5g);
        mp += tb;
      }
      log(mp);
    }
  }
  if (cfg.post_ready) {
    PostReadyContext pr{bus, dma, dp, wmi, cfg.coherent_limit, res.bhi_off, {}, {}, {}, {}, {}, {},
                        {}, {}};
    pr.hw_modes = hw_modes;
    pr.mac_phys = mac_phys;
    pr.sbs_lower_band_end_freq = sbs_lower_band_end_freq;
    std::memcpy(pr.hw_mac.data(), wmi.mac, 6u);
    active_htt_cb = &pr.on_htt_t2h;
    pr.is_fw_crashed = [&]() -> bool {
      uint32_t ee_now = 0;
      bus.read32(res.bhi_off + kBhiExecEnv, ee_now);
      return ipcr.syserr || ee_now == 3u;
    };
    pr.diag_suffix = diag_suffix;
    pr.wmi_credits = [&]() -> uint32_t { return htc.endpoints[htc.wmi].credits; };
    pr.poll_ce = [&](const std::function<void(uint32_t, std::span<const uint8_t>)> &on_wmi) {
      ipcr.drain_events();
      if (!pending_wmi.empty()) {
        auto queued = std::move(pending_wmi);
        pending_wmi.clear();
        for (const auto &ev : queued) {
          on_wmi(ev.first, std::span<const uint8_t>(ev.second.data(), ev.second.size()));
        }
      }
      if (!pending_htt.empty() && pr.on_htt_t2h) {
        auto qh = std::move(pending_htt);
        pending_htt.clear();
        for (const auto &ev : qh) {
          pr.on_htt_t2h(std::span<const uint8_t>(ev.data(), ev.size()));
        }
      }
      poll_ce_htc(saw_htt_ver, saw_wmi_ready, &on_wmi, true);
    };
    pr.send_htt = [&](const void *body, size_t len) -> bool {
      return ce.send_htc(6u, res.htt_ep, static_cast<const uint8_t *>(body), len, bus, dma);
    };
    pr.send_wmi = [&](uint32_t cmd_id, const void *body, size_t len, const char *name) -> bool {
      if (len + 4u + 8u > kCeRxBufSz) return false;
      auto &tx = ce.layout.rings[5]; /* CE3_SRC */
      const size_t wmi_bytes = len + 4u;
      const size_t need_credits =
          (htc.endpoints[htc.wmi].flow && htc.ready.credit_size > 0u)
              ? ((wmi_bytes + WcnHtcHeader + htc.ready.credit_size - 1u) / htc.ready.credit_size)
              : 0u;
      auto ce_slot_ready = [&]() -> bool {
        size_t dummy = 0;
        return WcnCeTxSlot(&tx, get32_le(ce.arena.cpu + tx.writeback), &dummy) == WcnOk;
      };
      const uint64_t t0 = bus.now_ms();
      while ((htc.endpoints[htc.wmi].credits < need_credits || !ce_slot_ready()) &&
             bus.now_ms() - t0 < 3000u) {
        ipcr.drain_events();
        if (ipcr.syserr) return false;
        poll_ce_htc(saw_htt_ver, saw_wmi_ready, nullptr, true);
        bus.sleep_ms(2u);
      }
      std::string serr;
      if (!submit_ce_wmi_cmd(htc, tx, ce.arena.cpu, ce.arena.pa, cmd_id, body, len, bus, dma,
                             &serr)) {
        const auto &ce2_rx = ce.layout.rings[3];
        const auto &ce2_st = ce.layout.rings[4];
        char db[160];
        std::snprintf(db, sizeof(db), " (cred=%u/%zu ce3=%u/%u/%u ce2=%u/%u/%u)",
                      htc.endpoints[htc.wmi].credits, need_credits, tx.posted, tx.consumer,
                      get32_le(ce.arena.cpu + tx.writeback), ce2_rx.posted, ce2_st.consumer,
                      get32_le(ce.arena.cpu + ce2_st.writeback));
        emit(log, std::string("radio: wmi: ") + serr + " for " + (name ? name : "cmd") + db);
        return false;
      }
      return true;
    };
    if (!cfg.post_ready(pr, res.error)) {
      return res;
    }
  }
  res.ok = true;
  res.stage = BringupStage::Complete;
  return res;
}

} // namespace qca
