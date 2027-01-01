// SPDX-License-Identifier: GPL-2.0-only
/* Stage 3b-2: WCN7850 RXDMA datapath setup, monitor/AP vdev control,
 * RX ring + WMI_MGMT_RX capture, and WMI_MGMT_TX management frame injection.
 * Wire layouts cross-checked against QcProbe.c (17CB:1107) and qwz_mon.c (WCN7850). */
#pragma once

#include "qca_bringup.h"
#include "qca_dp.h"

#include <array>
#include <cstdint>
#include <functional>
#include <span>
#include <string>
#include <vector>

namespace qca {

enum class MonVdevType : uint32_t {
  Ap = 1,      /* WMI_VDEV_TYPE_AP (for TX with self-peer, matching qwz_mon.c) */
  Sta = 2,     /* WMI_VDEV_TYPE_STA (supports WMI_PEER_TYPE_TDLS direct link!) */
  Ibss = 3,    /* WMI_VDEV_TYPE_IBSS */
  Monitor = 4, /* WMI_VDEV_TYPE_MONITOR (passive monitor RX) */
  Ndi = 7,     /* WMI_VDEV_TYPE_NDI (Wi-Fi Aware / NAN Data Interface) */
};

enum class RxFrameSource : uint8_t {
  WmiMgmt = 0,
  RxdmaErr = 1,
  ReoDst = 2,
  WbmRel = 3,
};

enum class MgmtTxResult : uint8_t {
  Ok = 0,
  Busy = 1,   /* transient: MGMT TX DMA ring full or WMI transport busy */
  Reject = 2, /* permanent: invalid buffer/length or WMI command build failure */
};

struct TxSendParams {
  uint32_t d0 = 0;
  uint32_t d1 = 0;
};

inline constexpr uint32_t kAwdlTxpMc0 = 0x10104028u;
inline constexpr uint32_t kAwdlTxpUc0 = 0x4011c028u;
inline constexpr uint32_t kAwdlTxpUcNoAck0 = 0x1011c028u;
inline constexpr uint32_t kAwdlTxpData1 = 0x00108400u;

struct RxDescMeta {
  uint8_t decap = 0;        /* 0=raw, 1=native-wifi, 2=eth2, 3=802.3 */
  uint8_t encrypt_type = 7; /* HAL_ENCRYPT_TYPE_*: 6=CCMP_128, 7=OPEN, 9=GCMP_128, 10=GCMP_256 */
  bool hw_decrypted = false;
  bool decrypt_err = false;
  bool is_mcbc = false;
  uint8_t tid = 0;
  uint16_t peer_id = 0xFFFFu;
  uint16_t freq_mhz = 0;
  uint32_t rate_n_flags = 0;
  std::array<uint8_t, 8> crypto_hdr{};
};

struct RxFrame {
  std::span<const uint8_t> dot11; /* 802.11 frame without FCS */
  uint16_t freq_mhz = 0;
  int8_t rssi_dbm = 0;
  uint8_t decap = 0; /* 0=raw, 1=native-wifi, 2=eth2, 3=802.3 */
  RxFrameSource source = RxFrameSource::WmiMgmt;
  bool hw_decrypted = false;
  uint8_t encrypt_type = 7u; /* HAL_ENCRYPT_TYPE_OPEN */
  uint16_t peer_id = 0xFFFFu;
  uint32_t rate_n_flags = 0;
  std::array<uint8_t, 8> crypto_hdr{};
};

struct WmiInstallKeyComplete {
  uint32_t vdev_id = 0;
  std::array<uint8_t, 6> peer_mac{};
  uint32_t key_idx = 0;
  uint32_t key_flags = 0;
  uint32_t status = 0xFFFFFFFFu;
};

struct WmiScanEvent {
  uint32_t event_type = 0; /* BIT(0)=STARTED, BIT(1)=COMPLETED, BIT(4)=DEQUEUED, BIT(6)=START_FAILED */
  uint32_t reason = 0;
  uint32_t channel_freq = 0;
  uint32_t scan_req_id = 0;
  uint32_t scan_id = 0;
  uint32_t vdev_id = 0;
};

using RxFrameFn = std::function<void(const RxFrame &)>;

/* Callback hooks passed from run_stage3_bringup once WMI_READY + HTT_VERSION complete. */
struct PostReadyContext {
  IQcaMmio &bus;
  IDmaHost &dma;
  DpRuntime &dp;
  WcnWmi &wmi;
  uint64_t dma_limit = 1ULL << 32;
  uint32_t bhi_off = 0;
  std::array<uint8_t, 6> hw_mac{};
  std::function<bool(uint32_t cmd_id, const void *body, size_t len, const char *name)> send_wmi;
  std::function<bool(const void *body, size_t len)> send_htt;
  std::function<void(const std::function<void(uint32_t id, std::span<const uint8_t> body)> &on_wmi)>
      poll_ce;
  std::function<bool()> is_fw_crashed;
  std::function<std::string()> diag_suffix;
  std::function<uint32_t()> wmi_credits;
  std::function<void(std::span<const uint8_t> body)> on_htt_t2h;
  std::vector<HwModeCap> hw_modes;
  std::vector<MacPhyFreqCap> mac_phys;
  uint32_t sbs_lower_band_end_freq = 0;
};

struct LmacRing {
  const char *name = "";
  uint32_t ring_id = 0;
  uint32_t entry_dw = 0;
  uint32_t nent = 0;
  uint32_t wrp_idx = 0;
  uint32_t hp = 0;
  uint32_t tp = 0;
  uint8_t *va = nullptr;
  uint64_t pa = 0;
  bool is_dst = false;
};

struct RxProbeStats {
  uint32_t wmi_ev_total = 0;
  uint32_t wmi_mgmt_raw = 0;
  uint32_t wmi_mgmt_fail = 0;
  uint32_t wmi_mgmt_rx = 0;
  uint32_t rxdma_entries = 0;
  uint32_t rxdma_frames = 0;
  uint32_t reo_frames = 0;
  uint32_t reo_exc = 0;
  uint32_t wbm_rx_rel = 0;
  uint32_t wbm_rx_msdu = 0;
  uint32_t wbm_rx_cc = 0;
  uint32_t wbm_rx_decoded = 0;
  uint32_t wbm_rx_badhdr = 0;
  uint32_t wbm_rx_multi = 0;
  uint32_t wbm_rx_drop_decap = 0;
  uint32_t mon_status_used = 0;
  uint32_t beacons = 0;
  uint32_t probe_req = 0;
  uint32_t probe_resp = 0;
  uint32_t action = 0;
  uint32_t awdl_action = 0;
  uint32_t data_frames = 0;
  uint32_t awdl_data = 0;
  uint32_t ctrl_frames = 0;
  uint32_t other_frames = 0;
  uint32_t bad_cookie = 0;
  uint32_t bad_link = 0;
  uint32_t linkret_fail = 0;
  uint32_t trunc_frames = 0;
  uint32_t unique_bssids = 0;
};

struct RxProbeConfig {
  uint16_t channel = 149;
  uint32_t seconds = 5;
  MonVdevType vdev_type = MonVdevType::Monitor;
  bool send_hw_mode_dbs = true;
  bool enable_promisc = true;
  bool enable_mnt_filter = true;
  bool send_bcn_tmpl = false;
  bool send_vif_offload = true;
  bool scan_probe = false;
  bool fp_only = false;
  bool tx_test_awdl = false; /* optional safe single AWDL Action self-test via WMI_MGMT_TX */
};

/* Pure protocol helpers (unit-testable offline). */
uint16_t channel_to_freq_mhz(uint16_t channel);
uint8_t freq_mhz_to_channel(uint16_t freq_mhz);
uint16_t ht40_center_freq_mhz(uint16_t freq_mhz);
uint16_t vht80_center_freq_mhz(uint16_t freq_mhz);
uint16_t vht160_center_freq_mhz(uint16_t freq_mhz);
uint32_t ofdm_rate_code(uint32_t mbps); /* ATH12K_HW_RATE_CODE OFDM (0 if invalid) */
uint32_t build_htt_lmac_sring_setup(uint8_t out[52], const LmacRing &r, uint32_t pdev,
                                    uint32_t ht_type, uint32_t ht_id, uint64_t rdp_pa,
                                    uint64_t wrp_pa, uint32_t batch, uint32_t timer_us,
                                    uint32_t low_thresh);
uint32_t build_htt_mon_rx_filter_cfg(uint8_t out[68], uint32_t pdev, bool fp_only, bool en_rxmon);
uint32_t build_wmi_vdev_create(uint8_t *out, size_t cap, uint32_t vdev_id, MonVdevType type,
                               const std::array<uint8_t, 6> &mac, uint32_t pdev_id,
                               uint32_t tx_chains, uint32_t rx_chains);
uint32_t build_wmi_vdev_start(uint8_t *out, size_t cap, uint32_t vdev_id, uint16_t freq_mhz,
                              uint32_t phy_mode, bool is_ap, uint32_t tx_streams,
                              uint32_t rx_streams, uint16_t center_freq1_mhz = 0,
                              bool is_ibss = false, uint32_t he_ops = 0u);
std::string format_hw_mode_transition_event(std::span<const uint8_t> body);
uint32_t build_wmi_vdev_up(uint8_t out[40], uint32_t vdev_id, uint32_t aid,
                           const std::array<uint8_t, 6> &bssid);
uint32_t build_wmi_vdev_set_param(uint8_t out[16], uint32_t vdev_id, uint32_t param_id,
                                  uint32_t value);
uint32_t build_wmi_pdev_set_param(uint8_t out[16], uint32_t pdev_id, uint32_t param_id,
                                  uint32_t value);
uint32_t build_wmi_resmgr_adaptive_ocs(uint8_t out[12], uint32_t pdev_id, bool enable);
uint32_t build_wmi_resmgr_set_chan_time_quota(uint8_t out[28], uint32_t freq1_mhz,
                                              uint32_t quota1_pct, uint32_t freq2_mhz,
                                              uint32_t quota2_pct);
uint32_t build_wmi_resmgr_set_chan_latency(uint8_t out[20], uint32_t freq_mhz,
                                           uint32_t latency_ms);
uint32_t build_wmi_resmgr_set_chan_latency2(uint8_t out[28], uint32_t freq1_mhz,
                                            uint32_t lat1_ms, uint32_t freq2_mhz,
                                            uint32_t lat2_ms);
uint32_t build_wmi_vdev_down(uint8_t out[8], uint32_t vdev_id);
uint32_t build_wmi_vdev_stop(uint8_t out[8], uint32_t vdev_id);
uint32_t build_wmi_vdev_delete(uint8_t out[8], uint32_t vdev_id);
uint32_t build_wmi_sta_ps_mode(uint8_t out[12], uint32_t vdev_id, uint32_t mode);
uint32_t build_wmi_vdev_install_key(uint8_t *out, size_t cap, uint32_t vdev_id,
                                    const std::array<uint8_t, 6> &peer_mac, uint32_t key_idx,
                                    uint32_t key_flags, uint32_t key_cipher,
                                    std::span<const uint8_t> key_data,
                                    uint64_t key_rsc_counter = 0u);
uint32_t build_wmi_start_scan(uint8_t *out, size_t cap, uint32_t vdev_id, uint32_t scan_id,
                              uint32_t scan_req_id, std::span<const uint16_t> freqs_mhz,
                              std::span<const uint8_t> ssid, uint32_t dwell_active_ms,
                              uint32_t dwell_passive_ms);
uint32_t build_wmi_stop_scan(uint8_t out[24], uint32_t vdev_id, uint32_t scan_id,
                             uint32_t requestor = 1u, uint32_t req_type = 1u);
bool parse_wmi_install_key_complete(std::span<const uint8_t> body, WmiInstallKeyComplete &out);
bool parse_wmi_scan_event(std::span<const uint8_t> body, WmiScanEvent &out);
uint32_t build_wmi_vdev_set_wmm_params(uint8_t out[124], uint32_t vdev_id);
uint32_t build_wmi_vdev_set_custom_aggr_size(uint8_t out[20], uint32_t vdev_id,
                                             uint32_t tx_aggr_size, uint32_t rx_aggr_size,
                                             uint32_t enable_bitmap = 0u);
uint32_t build_wmi_tdls_set_state(uint8_t out[68], uint32_t vdev_id, uint32_t state);
uint32_t build_wmi_bcn_tmpl(uint8_t *out, size_t cap, uint32_t vdev_id, uint16_t channel,
                            const std::array<uint8_t, 6> &vdev_mac,
                            const std::array<uint8_t, 6> &bssid);
uint32_t build_wmi_mgmt_tx(uint8_t *out, size_t cap, uint32_t vdev_id, uint32_t desc_id,
                           uint64_t frame_pa, std::span<const uint8_t> frame, uint32_t freq_mhz,
                           const TxSendParams *tx_params = nullptr);
uint32_t dot11_hdr_len(const uint8_t *fc);
bool decode_rx_desc_frame_ex(std::span<const uint8_t> buf, bool strip_raw_fcs,
                             std::vector<uint8_t> &rebuilt, RxDescMeta &meta_out);
bool decode_rx_desc_frame(std::span<const uint8_t> buf, bool strip_raw_fcs,
                          std::vector<uint8_t> &rebuilt, uint8_t &decap_out);
bool parse_wbm_rxrel_entry(std::span<const uint8_t> ent, bool &cc_out, uint32_t &rel_src_out,
                           uint32_t &err_code_out, uint32_t &cookie_out, uint64_t &pa_out,
                           bool &single_msdu_out, bool &cont_out);
bool parse_wmi_mgmt_rx_event(std::span<const uint8_t> body, std::span<const uint8_t> &frame_out,
                             uint16_t &freq_mhz, int8_t &rssi_dbm,
                             uint32_t *rx_status_out = nullptr);

class QcaMonSession {
public:
  static constexpr uint32_t kRxRingBytes = 0x2D000u;
  static constexpr uint32_t kRxBufBytes = 2048u;
  static constexpr uint32_t kRxMaxBufs = 4096u;
  static constexpr uint32_t kMonBufsPerRing = 256u;
  static constexpr uint32_t kMgmtSlots = 64u;
  static constexpr uint32_t kMgmtSlotBytes = 2560u;

  bool setup_rx_datapath(PostReadyContext &ctx, bool fp_only, bool en_rxmon, std::string &error,
                         const LogFn &log = {});
  bool setup_vdev(PostReadyContext &ctx, uint16_t channel, MonVdevType vdev_type,
                  const std::array<uint8_t, 6> &vdev_mac, const std::array<uint8_t, 6> &bssid,
                  bool send_hw_mode_dbs, bool enable_promisc, bool enable_mnt_filter,
                  bool send_vif_offload, bool send_bcn_tmpl, std::string &error,
                  const LogFn &log = {}, uint32_t tx_encap_type = 1u, bool use_vht80 = false,
                  bool set_ba_mode = false, bool set_wmm_aggr = false, bool enable_tdls = false,
                  uint32_t sta_beacon_interval_tu = 30000u);
  bool start_passive_scan(PostReadyContext &ctx, uint16_t channel, uint32_t dwell_ms,
                          std::string &error, const LogFn &log = {});
  bool change_channel(PostReadyContext &ctx, uint16_t channel, std::string &error,
                      const LogFn &log = {});
  /* Temporarily stop vdev=0 (VDEV_DOWN + VDEV_STOP) during sustained heavy 5G+5G
   * MCC Wi-Fi bursts so firmware grants 100% single-channel airtime to STA vdev=1,
   * and restore vdev=0 (VDEV_START + PEER_ASSOC + VDEV_UP) on burst end or AWDL need. */
  bool suspend_vdev(PostReadyContext &ctx, const RxFrameFn &on_frame = {},
                    const LogFn &log = {});
  bool resume_vdev(PostReadyContext &ctx, const RxFrameFn &on_frame = {},
                   const LogFn &log = {});
  bool vdev_suspended() const { return _vdev_suspended; }
  bool set_hw_mode(PostReadyContext &ctx, uint32_t hw_mode_id, const LogFn &log = {});
  uint32_t active_hw_mode() const { return _active_hw_mode; }
  bool set_mgmt_rate(PostReadyContext &ctx, uint32_t mbps, const LogFn &log = {});
  bool send_mgmt_tx(PostReadyContext &ctx, std::span<const uint8_t> frame, uint32_t freq_mhz,
                    int32_t &status_out, std::string &error, const LogFn &log = {},
                    uint32_t timeout_ms = 1000u, const RxFrameFn &on_frame = {});
  MgmtTxResult submit_mgmt_tx_vdev_ex(PostReadyContext &ctx, uint32_t vdev_id,
                                      std::span<const uint8_t> frame, uint32_t freq_mhz,
                                      std::string &error, const TxSendParams *tx_params = nullptr,
                                      uint32_t *desc_id_out = nullptr);
  MgmtTxResult submit_mgmt_tx_ex(PostReadyContext &ctx, std::span<const uint8_t> frame,
                                 uint32_t freq_mhz, std::string &error,
                                 const TxSendParams *tx_params = nullptr,
                                 uint32_t *desc_id_out = nullptr);
  bool submit_mgmt_tx_async(PostReadyContext &ctx, std::span<const uint8_t> frame,
                            uint32_t freq_mhz, std::string &error,
                            const TxSendParams *tx_params = nullptr,
                            uint32_t *desc_id_out = nullptr);
  void set_tx_done_cb(std::function<void(uint32_t desc_id, int32_t status, uint32_t rssi)> cb) {
    _tx_done_cb = std::move(cb);
  }
  void set_wmi_event_cb(std::function<void(uint32_t id, std::span<const uint8_t> body)> cb) {
    _wmi_event_cb = std::move(cb);
  }
  uint32_t mgmt_inflight() const { return _mgmt_inflight; }
  uint32_t oldest_mgmt_inflight_age_ms(uint64_t now_ms) const;
  uint32_t poll(PostReadyContext &ctx, const RxFrameFn &on_frame, const LogFn &log = {});
  void flush_rx_shadow(PostReadyContext &ctx);
  void teardown(PostReadyContext &ctx, const LogFn &log = {});

  uint32_t rx_nbufs() const { return _rx_nbufs; }
  uint32_t refill_hp() const { return _lring[0].hp; }
  uint16_t current_freq() const { return _cur_freq; }
  const std::array<uint8_t, 6> &vdev_mac() const { return _vdev_mac; }
  const RxProbeStats &stats() const { return _stats; }
  bool consume_vdev_fault(std::string &reason_out) {
    if (!_vdev_fault) return false;
    reason_out = std::move(_vdev_fault_reason);
    _vdev_fault_reason.clear();
    _vdev_fault = false;
    return true;
  }
  void clear_vdev_fault() {
    _vdev_fault = false;
    _vdev_fault_reason.clear();
  }

private:
  void init_lring(PostReadyContext &ctx, size_t idx, const char *name, uint32_t ring_id,
                  uint32_t off, uint32_t entry_dw, uint32_t nent, bool is_dst);
  volatile uint32_t *wrp_slot(uint32_t wrp_idx) const;
  void put_lring_buf(LmacRing &r, uint64_t pa, uint32_t cookie, uint32_t rbm);
  bool return_link_desc(PostReadyContext &ctx, const uint32_t *buf_addr_info,
                        DpRing *&rel_out);
  uint32_t poll_rxdma_err(PostReadyContext &ctx, const RxFrameFn &on_frame, const LogFn &log);
  uint32_t poll_reo_dst(PostReadyContext &ctx, const RxFrameFn &on_frame, const LogFn &log);
  uint32_t poll_wbm_rxrel(PostReadyContext &ctx, const RxFrameFn &on_frame, const LogFn &log);
  void handle_wmi_event(uint32_t id, std::span<const uint8_t> body, const RxFrameFn &on_frame,
                        const LogFn &log);
  void account_frame(const RxFrame &f);
  void poll_until(PostReadyContext &ctx, const volatile bool &flag, uint32_t timeout_ms,
                  const RxFrameFn &on_frame = {}, const LogFn &log = {});

  DmaRegion _rx_ring_buf{};
  DmaRegion _rx_data_buf{};
  DmaRegion _mon_data_buf{};
  DmaRegion _mgmt_tx_buf{};
  LmacRing _lring[6]{};
  uint32_t _rx_nbufs = 0;
  bool _rx_ready = false;
  bool _mon_status_enabled = false;
  bool _vdev_created = false;
  bool _self_peer_created = false;
  bool _vdev_started = false;
  bool _vdev_up = false;
  bool _vdev_suspended = false;
  bool _enable_tdls = false;
  uint32_t _sta_bcn_tu = 100u;
  MonVdevType _vdev_type = MonVdevType::Monitor;
  std::array<uint8_t, 6> _vdev_mac{};
  std::array<uint8_t, 6> _bssid{};
  std::array<uint8_t, 6> _self_peer_mac{};
  bool _send_bcn_tmpl = false;
  bool _use_vht80 = false;
  bool _set_ba_mode = false;
  bool _set_wmm_aggr = false;
  uint16_t _cur_freq = 0;
  uint32_t _mgmt_rate_mbps = 0;
  uint32_t _mgmt_cur = 1;
  uint32_t _mgmt_inflight = 0;
  uint64_t _mgmt_slot_ts[kMgmtSlots]{};
  uint32_t _mgmt_slot_id[kMgmtSlots]{};
  uint16_t _mgmt_slot_seq[kMgmtSlots]{};
  bool _mgmt_slot_busy[kMgmtSlots]{};
  uint32_t _mgmt_wait_id = 0;
  uint8_t _mgmt_compl_ready = 0;
  int32_t _mgmt_compl_status = -1;
  uint32_t _mgmt_ack_rssi = 0;
  std::function<void(uint32_t desc_id, int32_t status, uint32_t rssi)> _tx_done_cb;
  std::function<void(uint32_t id, std::span<const uint8_t> body)> _wmi_event_cb;
  bool _hw_mode_resp = false;
  uint32_t _hw_mode_status = 0xFFFFFFFFu;
  uint32_t _hw_mode_configured = 0xFFFFFFFFu;
  uint32_t _active_hw_mode = 0xFFFFFFFFu;
  bool _vdev_start_resp = false;
  uint32_t _vdev_start_status = 0xFFFFFFFFu;
  bool _bss_assoc_conf = false;
  bool _vdev_stopped = false;
  bool _self_peer_deleted = false;
  bool _vdev_deleted = false;
  bool _vdev_fault = false;
  std::string _vdev_fault_reason;
  uint32_t _logged_wmi_evs = 0;
  uint32_t _logged_crit_wmi_evs = 0;
  uint32_t _logged_mgmt_fail = 0;
  uint32_t _logged_wbm_frames = 0;
  uint32_t _logged_reo_frames = 0;
  uint32_t _logged_reo_exc = 0;
  uint32_t _reo_tp_pending[9]{};
  uint64_t _reo_tp_flush_ms[9]{};
  struct AmsduMpduState {
    bool active = false;
    bool hw_decrypted = false;
    uint8_t encrypt_type = 7u;
    uint16_t peer_id = 0xFFFFu;
    uint16_t freq_mhz = 0u;
    uint32_t rate_n_flags = 0u;
    std::array<uint8_t, 8> crypto_hdr{};
  };
  AmsduMpduState _reo_mpdu[9]{};
  RxProbeStats _stats{};
  std::vector<uint8_t> _rebuilt_scratch;
  std::vector<std::array<uint8_t, 6>> _seen_bssids;
};

/* Convenience runner used by --rx-probe after Checkpoints 1..11 complete. */
bool run_rx_probe(PostReadyContext &ctx, const RxProbeConfig &cfg, RxProbeStats &stats_out,
                  std::string &error, const LogFn &log = {});

} // namespace qca
