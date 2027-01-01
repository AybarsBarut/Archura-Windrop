// SPDX-License-Identifier: GPL-2.0-only
#include "qca_dp.h"

#include <cstdio>
#include <cstring>

namespace qca {

namespace {

struct RingSpec {
  const char *name;
  uint32_t ring_id;
  uint32_t entry_dw;
  uint32_t nent;
  uint32_t r0;
  uint32_t r2;
  uint32_t shadow;
  bool dst;
  uint32_t batch;
  uint32_t timer_us;
};

void put32(uint8_t *p, uint32_t v) {
  for (int i = 0; i < 4; ++i) p[i] = static_cast<uint8_t>((v >> (i * 8)) & 0xFFu);
}

void write_shadow(IQcaMmio &bus, uint32_t idx, uint32_t val) {
  bus.write32(DpRuntime::kHalShadowBase + 4u * idx, val);
}

void srng_src_hw_init(IQcaMmio &bus, const DpRuntime &dp, const DpRing &r, uint32_t ix0,
                      uint32_t ix1) {
  const uint64_t tp_pa = dp.rdp_buf.pa + 4ull * r.ring_id;
  bus.write32(r.r0 + 0x00u, static_cast<uint32_t>(r.buf.pa));
  bus.write32(r.r0 + 0x04u,
              static_cast<uint32_t>((r.buf.pa >> 32) & 0xFFu) | ((r.entry_dw * r.nent) << 8));
  bus.write32(r.r0 + 0x08u, r.entry_dw);
  bus.write32(r.r0 + 0x30u, ix0);
  bus.write32(r.r0 + 0x34u, ix1);
  bus.write32(r.r0 + 0x1Cu, static_cast<uint32_t>(tp_pa));
  bus.write32(r.r0 + 0x20u, static_cast<uint32_t>(tp_pa >> 32));
  bus.write32(r.r2 + 0x00u, 0u);
  bus.write32(r.r2 + 0x04u, 0u);
  put32(dp.rdp_buf.cpu + 4u * r.ring_id, 0u);
  bus.write32(r.r0 + 0x10u, (1u << 1) | (1u << 6)); /* MSI_LOOPCNT_DISABLE | SRNG_ENABLE */
}

void srng_dst_hw_init(IQcaMmio &bus, const DpRuntime &dp, const DpRing &r, uint32_t prod_int) {
  const uint64_t hp_pa = dp.rdp_buf.pa + 4ull * r.ring_id;
  bus.write32(r.r0 + 0x00u, static_cast<uint32_t>(r.buf.pa));
  bus.write32(r.r0 + 0x04u,
              static_cast<uint32_t>((r.buf.pa >> 32) & 0xFFu) | ((r.entry_dw * r.nent) << 8));
  bus.write32(r.r0 + 0x08u, (r.ring_id << 8) | r.entry_dw);
  bus.write32(r.r0 + 0x24u, prod_int);
  bus.write32(r.r0 + 0x14u, static_cast<uint32_t>(hp_pa));
  bus.write32(r.r0 + 0x18u, static_cast<uint32_t>(hp_pa >> 32));
  bus.write32(r.r2 + 0x00u, 0u);
  bus.write32(r.r2 + 0x04u, 0u);
  put32(dp.rdp_buf.cpu + 4u * r.ring_id, 0u);
  bus.write32(r.r0 + 0x10u, 1u << 6); /* SRNG_ENABLE */
}

bool setup_ring(DpRuntime &dp, IQcaMmio &bus, IDmaHost &dma, uint64_t dma_limit,
                const RingSpec &s, std::string &error) {
  if (dp.ring_count >= DpRuntime::kMaxRings || s.ring_id >= 256u) {
    error = "DP ring table overflow";
    return false;
  }
  DpRing &r = dp.rings[dp.ring_count];
  r.name = s.name;
  r.ring_id = s.ring_id;
  r.entry_dw = s.entry_dw;
  r.nent = s.nent;
  r.r0 = s.r0;
  r.r2 = s.r2;
  r.shadow = s.shadow;
  r.is_dst = s.dst;
  r.hp = 0;
  r.tp = 0;

  const size_t bytes = static_cast<size_t>(s.entry_dw) * 4u * s.nent;
  if (!dma.alloc(bytes, 4096u, dma_limit, r.buf)) {
    error = std::string("DP ring alloc failed for ") + s.name + " (" + std::to_string(bytes) +
            " B)";
    return false;
  }
  std::memset(r.buf.cpu, 0, bytes);

  if (s.dst) {
    srng_dst_hw_init(bus, dp, r, ((s.timer_us >> 3) << 16) | (s.batch * s.entry_dw));
  } else if (s.ring_id == 120u) {
    /* WBM_IDLE_LINK: no TP writeback address, MSI_RING_ID_DISABLE | LOOPCNT_DISABLE | ENABLE */
    bus.write32(r.r0 + 0x00u, static_cast<uint32_t>(r.buf.pa));
    bus.write32(r.r0 + 0x04u,
                static_cast<uint32_t>((r.buf.pa >> 32) & 0xFFu) | ((r.entry_dw * r.nent) << 8));
    bus.write32(r.r0 + 0x08u, r.entry_dw);
    bus.write32(r.r0 + 0x30u, (s.timer_us << 16) | (s.batch * s.entry_dw));
    bus.write32(r.r0 + 0x34u, 0u);
    bus.write32(r.r2 + 0x00u, 0u);
    bus.write32(r.r2 + 0x04u, 0u);
    put32(dp.rdp_buf.cpu + 4u * r.ring_id, 0u);
    bus.write32(r.r0 + 0x10u, (1u << 0) | (1u << 1) | (1u << 6));
  } else {
    srng_src_hw_init(bus, dp, r, (s.timer_us << 16) | (s.batch * s.entry_dw), 0u);
  }
  ++dp.ring_count;
  return true;
}

} // namespace

volatile uint32_t *DpRuntime::rdp_slot(uint32_t ring_id) const {
  return reinterpret_cast<volatile uint32_t *>(rdp_buf.cpu) + ring_id;
}

DpRing *DpRuntime::find_ring(uint32_t ring_id) {
  for (uint32_t i = 0; i < ring_count; ++i) {
    if (rings[i].buf && rings[i].ring_id == ring_id) return &rings[i];
  }
  return nullptr;
}

bool DpRuntime::setup_common(IQcaMmio &bus, IDmaHost &dma, uint32_t cmem_base_addr,
                             uint64_t dma_limit, std::string &error, const LogFn &log) {
  if (common_ready) return true;
  if (cmem_base_addr == 0u) {
    error = "CMEM base from TARGET_CAP is zero";
    return false;
  }
  cmem_base = cmem_base_addr;
  ring_count = 0;

  if (!dma.alloc(4096u, 4096u, dma_limit, rdp_buf)) {
    error = "allocating DP RDP writeback page failed";
    return false;
  }
  std::memset(rdp_buf.cpu, 0, 4096u);

  /* WBM_IDLE_LINK + 3 link descriptor banks (32768 * 128 B + 128 B split). */
  const RingSpec idle_spec = {"WBM_IDLE_LINK", 120, 2, 32768, kWbmBase + 0xD3Cu,
                              kWbmBase + 0x30B8u, 19, false, 1, 256};
  if (!setup_ring(*this, bus, dma, dma_limit, idle_spec, error)) return false;

  static const size_t kBankSize[3] = {0x200000u, 0x200000u, 640u};
  for (int b = 0; b < 3; ++b) {
    if (!dma.alloc(kBankSize[b], 4096u, dma_limit, link_bank[b])) {
      error = "allocating WBM link descriptor bank " + std::to_string(b) + " failed";
      return false;
    }
    std::memset(link_bank[b].cpu, 0, kBankSize[b]);
  }
  DpRing &idle = rings[0];
  uint32_t filled = 0;
  for (uint32_t b = 0; b < 3; ++b) {
    uint64_t pa = link_bank[b].pa;
    uint32_t n_ent = static_cast<uint32_t>(kBankSize[b] / 128u);
    while (n_ent > 0) {
      const uint32_t ring_words = idle.entry_dw * idle.nent;
      const uint32_t next = (idle.hp + idle.entry_dw) % ring_words;
      if (next == idle.tp) break;
      uint8_t *e = idle.buf.cpu + static_cast<size_t>(idle.hp) * 4u;
      const uint32_t cookie = ((n_ent + 0x4000u) << 3) | b;
      put32(e, static_cast<uint32_t>(pa));
      put32(e + 4, static_cast<uint32_t>((pa >> 32) & 0xFFu) | (1u << 8) | (cookie << 12));
      idle.hp = next;
      --n_ent;
      pa += 128u;
      ++filled;
    }
  }
  dma.barrier();
  write_shadow(bus, idle.shadow, idle.hp);

  /* SPT pages + PPT entries in CMEM. */
  if (!dma.alloc(kNumSptPages * 4096u, 4096u, dma_limit, spt_buf)) {
    error = "allocating DP SPT pages failed";
    return false;
  }
  std::memset(spt_buf.cpu, 0, kNumSptPages * 4096u);
  for (uint32_t i = 0; i < kNumSptPages; ++i) {
    bus.write32(cmem_base + 4u * i, static_cast<uint32_t>((spt_buf.pa + 4096ull * i) >> 12));
  }

  /* Common DP rings (matching QcProbe QcDpSetup). */
  const RingSpec sw2wbm = {"SW2WBM_RELEASE", 121, 8, 512, kWbmBase + 0x37Cu,
                           kWbmBase + 0x3010u, 20, false, 1, 256};
  if (!setup_ring(*this, bus, dma, dma_limit, sw2wbm, error)) return false;

  static const uint32_t kWbmRing[3] = {0, 2, 4};
  for (uint32_t i = 0; i < 3; ++i) {
    const uint32_t w = kWbmRing[i];
    const RingSpec tcl = {"TCL_DATA", 24u + i, 8, 1024, kTclBase + 0x900u + 0x78u * i,
                          kTclBase + 0x2000u + 8u * i, 12u + i, false, 1, 256};
    const RingSpec comp = {"WBM2SW_TXCOMP", 128u + w, 8, 32768, kWbmBase + 0xE08u + 0x78u * w,
                           kWbmBase + 0x30C8u + 8u * w, 21u + w, true, 256, 1000};
    if (!setup_ring(*this, bus, dma, dma_limit, tcl, error) ||
        !setup_ring(*this, bus, dma, dma_limit, comp, error)) {
      return false;
    }
  }

  const RingSpec rest[] = {
      {"REO_REINJECT", 16, 8, 32, kReoBase + 0x304u, kReoBase + 0x3028u, 9, false, 1, 256},
      {"WBM2SW_RXREL", 131, 8, 16384, kWbmBase + 0xE08u + 0x78u * 3u,
       kWbmBase + 0x30C8u + 8u * 3u, 24, true, 1, 256},
      {"REO_EXCEPTION", 0, 8, 128, kReoBase + 0x8A4u, kReoBase + 0x3088u, 8, true, 1, 256},
      {"REO_CMD", 20, 12, 256, kReoBase + 0x28Cu, kReoBase + 0x3020u, 10, false, 1, 256},
      {"REO_STATUS", 21, 28, 2048, kReoBase + 0xA84u, kReoBase + 0x30A8u, 11, true, 1, 256},
  };
  for (const auto &spec : rest) {
    if (!setup_ring(*this, bus, dma, dma_limit, spec, error)) return false;
    if (spec.ring_id == 20u) {
      /* REO_CMD command numbers (1..Nent) matching ath12k_wifi7_hal_reo_init_cmd_ring_tlv64. */
      DpRing &cmd = rings[ring_count - 1u];
      for (uint32_t i = 0; i < cmd.nent; ++i) {
        put32(cmd.buf.cpu + static_cast<size_t>(i) * 48u + 8u, (i + 1u) & 0xFFFFu);
      }
    }
  }

  /* ath12k_wifi7_hal_reo_hw_setup(ring_hash_map) */
  uint32_t v = 0;
  if (!bus.read32(kReoBase + 0x0u, v)) {
    error = "failed reading REO_GEN_ENABLE during DP setup";
    return false;
  }
  bus.write32(kReoBase + 0x0u, v | (1u << 2) | (1u << 3));
  if (!bus.read32(kReoBase + 0xB7Cu, v)) {
    error = "failed reading REO_MISC_CTRL during DP setup";
    return false;
  }
  v &= ~((0xFu << 17) | (0xFu << 21));
  bus.write32(kReoBase + 0xB7Cu, v);
  bus.write32(kReoBase + 0xB08u, 100000u);
  bus.write32(kReoBase + 0xB0Cu, 100000u);
  bus.write32(kReoBase + 0xB10u, 100000u);
  bus.write32(kReoBase + 0xB14u, 40000u);
  bus.write32(kReoBase + 0xCu, 0x43214321u);
  bus.write32(kReoBase + 0x10u, 0x43214321u);
  dma.barrier();

  common_ready = true;
  if (log) {
    char buf[160];
    std::snprintf(buf, sizeof(buf),
                  "radio: checkpoint 10 (dp_common): %u rings, %u link descs, %u CMEM PPTs "
                  "(cmem=0x%X)",
                  ring_count, filled, kNumSptPages, cmem_base);
    log(buf);
  }
  return true;
}

bool DpRuntime::setup_pre_init(IQcaMmio &bus, IDmaHost &dma, uint64_t dma_limit,
                               std::string &error, const LogFn &log) {
  if (!common_ready) {
    error = "DP common setup must run before pre-init";
    return false;
  }
  /* Cookie conversion registers (ath12k_wifi7_hal_cc_config). */
  bus.write32(kReoBase + 0x50u, cmem_base);
  bus.write32(kReoBase + 0x54u, 0x10u | (19u << 8) | (8u << 13) | (1u << 18) | (1u << 19) | (1u << 20));
  bus.write32(kWbmBase + 0x40u, cmem_base);
  bus.write32(kWbmBase + 0x44u, 0x10u | (19u << 8) | (8u << 13) | (1u << 18));
  uint32_t v = 0;
  if (bus.read32(kWbmBase + 0x90u, v)) {
    bus.write32(kWbmBase + 0x90u, v | (1u << 0) | (1u << 1) | (1u << 3));
  }
  if (bus.read32(kWbmBase + 0x94u, v)) {
    /* Match qwz.c:2621: keep HW cookie-conversion ON for WBM2SW3 (RXREL ring 131) only,
     * so WBM2SW0/2/4 (TXCOMP rings 128/130/132) return SW-cookie desc_id directly. */
    bus.write32(kWbmBase + 0x94u, (v & ~0x3Eu) | (1u << 8) | (1u << 4));
  }

  /* 8 REO destination rings (DP_REO_DST_RING_MAX). */
  for (uint32_t i = 0; i < 8; ++i) {
    const RingSpec reo_dst = {"REO_DST", 1u + i, 8, 2048, kReoBase + 0x4E4u + 0x78u * i,
                              kReoBase + 0x3048u + 8u * i, i, true, 128, 200};
    if (!setup_ring(*this, bus, dma, dma_limit, reo_dst, error)) return false;
  }
  dma.barrier();
  pre_init_ready = true;
  if (log) {
    log("radio: checkpoint 10 (dp_pre_init): cookie conversion + 8 REO_DST rings ready");
  }
  return true;
}

} // namespace qca
