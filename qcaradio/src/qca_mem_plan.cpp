// SPDX-License-Identifier: GPL-2.0-only
#include "qca_mem_plan.h"
#include "qca_regs.h"

#include "dma.h"

#include <algorithm>

namespace qca {

namespace {

size_t next_pow2_at_least(size_t v, size_t floor_align) {
  size_t a = floor_align;
  while (a < v && a < (size_t{1} << 28)) a <<= 1;
  return a;
}

} // namespace

DmaPoolAllocator::DmaPoolAllocator(DmaPool &pool) : _pool(pool) {}

bool DmaPoolAllocator::alloc(size_t bytes, size_t align, uint64_t &pa_out) {
  /* radiocommon's DmaPool::alloc caps alignment at 4096 bytes. Larger power-of-2
   * or 64 KiB alignment requests must be over-allocated and rounded up by caller
   * or handled by a dedicated aligned allocator. */
  if (!bytes || !align || (align & (align - 1u)) != 0u) return false;
  const size_t pool_align = (std::min)(align, DmaPool::kPageBytes);
  if (align <= DmaPool::kPageBytes) {
    DmaBuf b = _pool.alloc(bytes, pool_align);
    if (!b) return false;
    pa_out = b.pa;
    return true;
  }
  /* Over-allocate by (align - page) so an aligned base lies inside the contiguous run. */
  const size_t pad = align - DmaPool::kPageBytes;
  if (bytes > SIZE_MAX - pad) return false;
  DmaBuf b = _pool.alloc(bytes + pad, DmaPool::kPageBytes);
  if (!b) return false;
  const uint64_t aligned = (b.pa + (align - 1u)) & ~(static_cast<uint64_t>(align) - 1u);
  if (aligned + bytes > b.pa + b.size) return false;
  pa_out = aligned;
  return true;
}

void DmaPoolAllocator::release_all() {
  /* DmaPool owns pages for its entire lifetime (released only after chip reset). */
}

AlignPolicy default_wlfw_align_for_board(uint16_t subven, uint16_t subdev) {
  if (subven == 0x17AAu && subdev == 0xE0E6u) {
    return AlignPolicy::AlignAuto;
  }
  return AlignPolicy::Align64K;
}

size_t wlfw_segment_align(uint32_t size, AlignPolicy policy) {
  constexpr size_t k64K = 64u * 1024u;
  if (policy == AlignPolicy::Align4K) return 4096u;
  if (policy == AlignPolicy::AlignPow2) {
    return next_pow2_at_least(size, k64K);
  }
  if (policy == AlignPolicy::AlignAuto && size > kDelayedMemChunkLimit) {
    /* WCN7850 hw2.0 rejects > 512 KiB Round-1 RESPOND_MEM bases that are only
     * 64 KiB aligned (SYSERR 0x0006000D in cmnos_thread_patch.c on unfragmented
     * high-RAM hosts). Require power-of-2 alignment for > 512 KiB segments while
     * keeping <= 512 KiB target_mem_delayed chunks at 64 KiB alignment. */
    return next_pow2_at_least(size, k64K);
  }
  return k64K;
}

MemPlanResult plan_wlfw_memory(std::span<const WcnWlfwMemory> reqs, IContigAllocator &allocator,
                               AlignPolicy policy, uint64_t dma_limit, bool allow_delayed_retry,
                               bool is_retry, bool skip_caldb) {
  MemPlanResult res;
  res.dma_limit = dma_limit;

  if (reqs.empty() || reqs.size() > WlfwMaxSegments) {
    res.note = "invalid WLFW memory segment count";
    return res;
  }
  if (dma_limit == 0u) {
    res.note = "invalid DMA address ceiling";
    return res;
  }

  bool saw_large_failure = false;
  res.segments.reserve(reqs.size());

  for (size_t i = 0; i < reqs.size(); ++i) {
    const WcnWlfwMemory &req = reqs[i];
    if (req.size == 0u) {
      res.note = "zero-byte WLFW segment request at index " + std::to_string(i);
      allocator.release_all();
      res.segments.clear();
      return res;
    }
    /* Match QcProbe / ath12k supported memory types; report address 0 for others.
     * When `skip_caldb` is set, also pass address 0 for CALDB (type 4), matching
     * ath12k_qmi_assign_target_mem_chunk() when cold-boot calibration is disabled. */
    const bool wanted = (req.type == 1u || req.type == 3u ||
                         (req.type == 4u && !skip_caldb) ||
                         req.type == 8u || req.type == 9u || req.type == 0xBu);
    if (!wanted) {
      WcnWlfwMemory skipped = req;
      skipped.address = 0u;
      res.segments.push_back(skipped);
      continue;
    }
    res.total_requested_bytes += req.size;
    if (res.total_requested_bytes > WlfwMemoryBudget) {
      res.note = "total WLFW memory request exceeds 64 MiB budget";
      allocator.release_all();
      res.segments.clear();
      return res;
    }

    const size_t align = wlfw_segment_align(req.size, policy);
    uint64_t pa = 0;
    const bool ok = allocator.alloc(req.size, align, pa);
    if (!ok || (pa & (align - 1u)) != 0u || pa + req.size > dma_limit) {
      allocator.release_all();
      res.segments.clear();
      res.total_allocated_bytes = 0;
      if (allow_delayed_retry && !is_retry && req.size > kDelayedMemChunkLimit) {
        saw_large_failure = true;
        break;
      }
      res.note = "segment " + std::to_string(i) + " (" + std::to_string(req.size) +
                 " B, align " + std::to_string(align) + " B, type " +
                 std::to_string(req.type) + ") could not be placed below DMA limit";
      return res;
    }

    WcnWlfwMemory assigned = req;
    assigned.address = pa;
    res.segments.push_back(assigned);
    res.total_allocated_bytes += req.size;
  }

  if (saw_large_failure) {
    res.status = MemPlanStatus::DelayedRetry;
    res.note = "large contiguous allocation (>512 KiB) failed; emit empty 0x36 for ath12k "
               "target_mem_delayed retry";
    return res;
  }

  res.status = MemPlanStatus::Ready;
  res.note = "allocated " + std::to_string(res.segments.size()) + " WLFW segment(s)";
  return res;
}

size_t encode_wlfw_respond_body(const MemPlanResult &plan, uint8_t *out, size_t cap) {
  if (!out || cap < WlfwMaxBody) return 0;
  if (plan.status == MemPlanStatus::DelayedRetry) {
    /* Upstream wcn7850_core's WcnWlfwMemoryBody() rejects count==0; emit the exact
     * QMI_WLFW_RESPOND_MEM (0x36) empty TLV (type=0x01, len=1 LE16, count=0) directly
     * to trigger ath12k/WCN7850 target_mem_delayed retry in <= 512 KiB chunks. */
    out[0] = 0x01u;
    out[1] = 0x01u;
    out[2] = 0x00u;
    out[3] = 0x00u;
    return 4u;
  }
  if (plan.status == MemPlanStatus::Ready) {
    return WcnWlfwMemoryBody(out, plan.segments.data(), static_cast<unsigned>(plan.segments.size()));
  }
  return 0;
}

} // namespace qca
