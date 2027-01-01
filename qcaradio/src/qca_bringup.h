// SPDX-License-Identifier: GPL-2.0-only
/* Complete Stage 3 WCN7850 bring-up state machine (Checkpoints 1..9):
 *   1. bus       - BAR0 >= 2 MiB, BHIOFF, TCSR_SOC_HW_VERSION, close-ops armed
 *   2. sw_reset  - ath12k_pci_sw_reset(power_on=true) -> PBL (EE == 0)
 *   3. bhi_sbl   - first 512 KiB of amss.bin via BHI -> SBL (EE == 1) + READY
 *   4. mhi_m0    - host contexts, event/cmd rings, READY -> M0, DEV_WAKE
 *   5. bhie_amss - remaining amss.bin segments via BHIe -> AMSS (EE == 2)
 *   6. qrtr_wlfw - IPCR ch20/21 start, QRTR HELLO -> NEW_SERVER (service 69)
 *   7. qmi_wlfw  - IND_REG, HOST_CAP, REQ/RESP_MEM (with 512 KiB delayed retry),
 *                  TARGET_CAP, REGDB+BDF (board-2.bin), M3_INFO, FW_READY
 *   8. ce_start  - WLAN_INI, WLAN_CFG, WLAN_MODE(MISSION), CE rings + shadows
 *   9. htc_wmi   - HTC READY, connect HTT/WMI, verify WMI_SERVICE_READY & HTT
 *
 * Uses abstract IQcaMmio + IDmaHost so the exact same code runs on real RegProxy
 * hardware and inside deterministic offline end-to-end simulation tests. */
#pragma once

#include "qca_board.h"
#include "qca_bus.h"
#include "qca_mem_plan.h"

#include <functional>
#include <cstdint>
#include <span>
#include <string>
#include <vector>

extern "C" {
#include "ce_m3a.h"
#include "mhi_host.h"
#include "qrtr_m1.h"
#include "wlfw_m2.h"
#include "wmi_m3b.h"
}

namespace qca {

struct PostReadyContext;
using PostReadyFn = std::function<bool(PostReadyContext &, std::string &)>;

struct DmaRegion {
  uint8_t *cpu = nullptr;
  uint64_t pa = 0;
  size_t bytes = 0;
  explicit operator bool() const { return cpu != nullptr && bytes != 0; }
};

/* Host DMA interface decoupled from DmaPool for offline simulation testing. */
class IDmaHost {
public:
  virtual ~IDmaHost() = default;
  virtual bool alloc(size_t bytes, size_t align, uint64_t dma_limit, DmaRegion &out) = 0;
  virtual void free(const DmaRegion & /*reg*/) {}
  virtual size_t trim_unused() { return 0u; }
  virtual void barrier() = 0;
};

/* Real user-mode AWE DMA backing via radiocommon's DmaPool. */
class DmaPoolHost final : public IDmaHost {
public:
  explicit DmaPoolHost(DmaPool &pool);
  bool alloc(size_t bytes, size_t align, uint64_t dma_limit, DmaRegion &out) override;
  void barrier() override;

private:
  DmaPool &_pool;
};

struct BringupConfig {
  uint16_t subven = 0x105Bu;
  uint16_t subdev = 0xE0F7u;
  uint32_t timeout_ms = 10000u;
  AlignPolicy mem_align = AlignPolicy::Align64K;
  bool mem_align_explicit = false;
  uint64_t coherent_limit = 1ULL << 32;
  bool allow_delayed_retry = true;
  bool skip_caldb = false;
  bool keep_bhie = false;
  bool skip_regdb = false;
  bool send_phy_cap = false;
  uint32_t bdf_chunk = 0; /* 0 = default WlfwBdfChunk (6144) */
  bool stop_after_fw_ready = false; /* useful for first hardware milestone */
  bool run_wmi_init = false;        /* Stage 3b-1: DP + WMI_INIT + WMI_READY + HTT_VERSION */
  PostReadyFn post_ready{};         /* optional Stage 3b-2 hook invoked after WMI_READY */
};

enum class BringupStage {
  None = 0,
  Bus,
  SwReset,
  BhiSbl,
  MhiM0,
  BhieAmss,
  QrtrWlfw,
  QmiWlfw,
  CeStart,
  HtcWmi,
  WmiReady,
  Complete,
};

struct BringupResult {
  bool ok = false;
  BringupStage stage = BringupStage::None;
  uint32_t hw_version = 0;
  uint32_t bhi_off = 0;
  uint32_t bhie_off = 0;
  uint32_t chdb_off = 0;
  uint32_t erdb_off = 0;
  uint32_t chip_id = 0;
  uint32_t board_id = 0xFFu;
  uint32_t cmem_base = 0;
  bool delayed_mem_retry_used = false;
  uint8_t htt_ep = 0;
  uint8_t wmi_ep = 0;
  uint16_t htc_credits = 0;
  uint8_t mac[6] = {};
  bool wmi_ready = false;
  uint8_t htt_major = 0;
  uint8_t htt_minor = 0;
  std::string regdb_name;
  std::string bdf_name;
  std::string error;
};

struct HwModeCap {
  uint32_t id = 0;
  uint32_t phy_map = 0;
  uint32_t cfg_type = 0; /* lower 28 bits: 0=SINGLE, 1=DBS, 2=SBS_PASSIVE, 3=SBS, 4=DBS_SBS, 5=DBS_OR_SBS */
};

struct MacPhyFreqCap {
  uint32_t hw_mode_id = 0;
  uint32_t phy_id = 0;
  uint32_t bands = 0;
  uint32_t tlv_len = 0;
  uint32_t low_2g = 0;
  uint32_t high_2g = 0;
  uint32_t low_5g = 0;
  uint32_t high_5g = 0;
};

/* Parse HW_MODE_CAPABILITIES and MAC_PHY_CAPABILITIES freq ranges from
 * WMI_SERVICE_READY_EXT_EVENT (0x4009) payload (after 4-byte event ID). */
void parse_service_ready_ext_hw_modes(std::span<const uint8_t> body,
                                      std::vector<HwModeCap> &modes_out,
                                      std::vector<MacPhyFreqCap> &phys_out);

/* Parse sbs_lower_band_end_freq (and optional hw_mode_id) from
 * WMI_SERVICE_READY_EXT2_EVENT (0x4022) payload (after 4-byte event ID). */
uint32_t parse_service_ready_ext2_sbs_freq(std::span<const uint8_t> body,
                                           uint32_t *hw_mode_id_out = nullptr);

/* Pick best advertised dual-MAC hw_mode_id for concurrent operation.
 * When `want_dual_5g` is true and `phys` advertises a multi-PHY mode where >= 2 PHYs
 * support 5 GHz (e.g. WCN7850 HBS/SBS mode 0x8 with two 5 GHz PHYs), prefer that mode
 * for simultaneous 5 GHz + 5 GHz concurrency; otherwise prefer 2G+5G DBS
 * (DBS_OR_SBS(5) > DBS_SBS(4) > DBS(1)), falling back to 1 (DBS). */
uint32_t pick_dual_mac_hw_mode(const std::vector<HwModeCap> &modes,
                               uint32_t *picked_cfg_out = nullptr,
                               const std::vector<MacPhyFreqCap> &phys = {},
                               bool want_dual_5g = false);

/* True when firmware explicitly reports that `mode_id` splits `freq_a` and `freq_b`
 * onto two distinct >=5 GHz PHYs (via sbs_lower_band_end_freq or non-overlapping
 * per-PHY 5 GHz ranges). Prevents switching away from 2G+5G DBS when both 5 GHz
 * channels share the same radio (e.g. HBS 5G+6G mode 0x8 on 5180+5745 MHz). */
bool hw_mode_splits_5g_freqs(const std::vector<MacPhyFreqCap> &phys, uint32_t mode_id,
                             uint32_t sbs_cutoff_mhz, uint16_t freq_a, uint16_t freq_b);

/* Shadow register list for WCN7850 (29 UMAC + 7 CE = 36 entries, matches ath12k/QcProbe). */
std::vector<uint32_t> build_wcn7850_shadow_list();

/* Atomically submit one HTC/WMI command on CE3_SRC (ring 5).
 * Checks CE3 slot availability BEFORE consuming HTC credits/sequence, and rolls back
 * HTC credits/sequence and CE posted index if descriptor setup or doorbell write fails. */
bool submit_ce_wmi_cmd(WcnHtc &htc, WcnCeRing &ce3_tx, uint8_t *arena_cpu, uint64_t arena_pa,
                       uint32_t cmd_id, const void *body, size_t body_len, IQcaMmio &bus,
                       IDmaHost &dma, std::string *err_out = nullptr);

/* Run Checkpoints 1..9 sequentially with stage-labelled logging. */
BringupResult run_stage3_bringup(IQcaMmio &bus, IDmaHost &dma, IContigAllocator &wlfw_alloc,
                                 const FirmwareBundle &fw, const BringupConfig &cfg,
                                 const LogFn &log = {});

} // namespace qca
