// SPDX-License-Identifier: GPL-2.0-only
/* Stage 4: WCN7850 hardware Data-Path TX (TCL_DATA + WBM2SW_TXCOMP) for up to
 * kMaxPeers concurrent authorized TDLS/AP peers on the AWDL vdev. */
#pragma once

#include "qca_mon.h"

#include <algorithm>
#include <array>
#include <cstdint>
#include <functional>
#include <span>
#include <string>
#include <vector>

namespace qca {

struct HttpPeerMapEvent {
  bool is_unmap = false;
  uint8_t vdev_id = 0;
  uint16_t peer_id = 0;
  uint16_t hw_peer_id = 0;
  uint16_t ast_hash = 0;
  std::array<uint8_t, 6> mac{};
};

struct TclDataDesc {
  uint64_t paddr = 0;
  uint32_t data_len = 0;
  uint32_t desc_id = 0;
  uint8_t rbm_id = 5;   /* HAL_RX_BUF_RBM_SW0_BM */
  uint8_t bank_id = 0;
  uint8_t vdev_id = 0;
  uint8_t lmac_id = 0;
  uint8_t tid = 0;
  uint16_t meta_data = 1; /* TYPE=1 | vdev=0 | pdev=0 */
  uint16_t ast_hash = 0;
  uint32_t ast_idx = 0;
};

struct WbmTxComp {
  uint32_t rel_src = 0;   /* 0=TQM, 3=FW */
  uint32_t tqm_reason = 0; /* 0=FRAME_ACKED */
  uint32_t desc_id = 0;
  uint8_t mac_id = 0;
  uint32_t msdu_id = 0;
  uint8_t try_cnt = 0;
  uint8_t ack_rssi = 0;
  uint8_t first_msdu = 0;
  uint8_t last_msdu = 0;
  uint32_t tqm_sn = 0;
  uint32_t rate_stats = 0;
  uint32_t ppdu_tsf = 0;  /* offset +24: 1-us HW PPDU TSF (identical across MPDUs in 1 A-MPDU) */
};

struct Dot11AddbaReq {
  std::array<uint8_t, 6> dst{};
  std::array<uint8_t, 6> src{};
  std::array<uint8_t, 6> bssid{};
  uint8_t dialog_token = 0;
  uint8_t tid = 0;
  uint16_t buf_size = 0;
  uint16_t timeout = 0;
  uint16_t start_seq = 0;
  bool immediate = false;
  bool amsdu_supported = false;
};

enum class DpPeerState : uint8_t {
  Idle = 0,
  WaitPeerMap,
  WaitDefaultRoute,
  WaitTidSetup,
  WaitAssocConf,
  WaitAuthorize,
  Ready,
  Deleting,
  Failed,
};

enum class DpSubmitResult : uint8_t {
  Ok = 0,
  Busy = 1,   /* Temporary resource/readiness limit: caller may keep/retry */
  Reject = 2, /* Permanent frame/config rejection: caller must drop and move on */
};

struct DpTxConfig {
  bool raw_encap = false;    /* TX_ENCAP_TYPE=0 (RAW) instead of NATIVE_WIFI(1) */
  bool encrypt_open = false; /* HAL_ENCRYPT_TYPE_OPEN(7) in TX bank instead of 0 */
  bool force_11a = false;    /* MODE_11A 1SS legacy peer (celldata=1) */
  bool use_ast_hash = false; /* pass HTT ast_hash in INFO4 (false matches AP vdev) */
  bool force_qos = false;    /* promote 0x0008 -> 0x0088 QoS Data (TID 0) in RAW TX */
  bool send_addba = false;   /* send WMI_ADDBA_SEND_CMDID(0x8002, tid=0, win=64) after Ready */
  bool peer_ampdu = false;   /* send WMI_PEER_AMPDU=1 after Ready */
  bool use_vht80 = false;    /* advertise MODE_11AC_VHT80 2SS MCS0-9 (867 Mbps) */
  uint32_t peer_type = 0u;   /* 0=DEFAULT, 2=TDLS (direct link on STA), 4=NAN_DATA (on NDI) */
};

struct DpTxStats {
  uint64_t sub = 0;
  uint64_t done = 0;
  uint64_t acked = 0;
  uint64_t noack = 0;
  uint64_t other = 0;
  uint64_t sub_err = 0;
  uint64_t sub_reject = 0;
  uint64_t sub_busy = 0;
  uint32_t inflight = 0;
  uint32_t max_inflight = 0;
  uint64_t age_sum_ms = 0;
  uint32_t age_max_ms = 0;
  uint32_t age_cnt = 0;
  uint32_t min_mcs = 0xFFu;
  uint32_t max_mcs = 0;
  uint32_t ppdu_cnt = 0;
  uint32_t ampdu_frames = 0;
  uint32_t max_ampdu = 0;
  uint32_t peers_added = 0;
  uint32_t peers_removed = 0;
  uint32_t peers_unexpected_unmap = 0;
  uint32_t peer_id = 0xFFFFu;
  uint32_t last_rate = 0;
};

/* Pure protocol helpers (unit-tested in qcaradio_selftest). */
bool parse_htt_peer_map(std::span<const uint8_t> body, HttpPeerMapEvent &ev);
uint32_t build_wmi_peer_create(uint8_t *out, size_t cap, uint32_t vdev_id,
                               const std::array<uint8_t, 6> &mac, uint32_t peer_type = 0u);
uint32_t build_wmi_tdls_peer_update(uint8_t out[104], uint32_t vdev_id,
                                    const std::array<uint8_t, 6> &mac, uint32_t peer_state);
uint32_t build_wmi_peer_delete(uint8_t *out, size_t cap, uint32_t vdev_id,
                               const std::array<uint8_t, 6> &mac);
uint32_t build_wmi_peer_set_param(uint8_t *out, size_t cap, uint32_t vdev_id,
                                  const std::array<uint8_t, 6> &mac, uint32_t param_id,
                                  uint32_t value);
uint32_t build_wmi_peer_reorder_queue_setup(uint8_t *out, size_t cap, uint32_t vdev_id,
                                            const std::array<uint8_t, 6> &mac, uint32_t tid,
                                            uint64_t qdesc_pa, uint32_t ba_win_sz);
struct StaPeerAssocSpec {
  bool is_5ghz = true;
  bool new_assoc = true;
  uint32_t assoc_id = 1;
  uint32_t width_mhz = 20; /* 20, 40, or 80 */
  bool ht = false;
  bool vht = false;
  bool mimo_2ss = false;
  bool pmf = false;
  bool need_ptk_4_way = false;
  bool need_gtk_2_way = false;
  uint16_t ht_cap = 0;
  uint32_t vht_cap = 0;
  uint16_t vht_rx_mcs = 0xFFFAu;
  bool he = false;
  std::array<uint8_t, 6> he_mac{};
  std::array<uint8_t, 11> he_phy{};
  uint16_t he_rx_mcs80 = 0xFFFFu;
  uint16_t he_rx_mcs160 = 0xFFFFu;
  uint32_t he_op_params = 0u;
  std::array<uint8_t, 25> he_ppe{};
  uint8_t he_ppe_len = 0u;
};

uint32_t build_wmi_peer_assoc_ht20(uint8_t *out, size_t cap, uint32_t vdev_id,
                                   const std::array<uint8_t, 6> &mac, bool is_5ghz,
                                   uint32_t assoc_id, bool ht20 = true, bool vht80 = false);
uint32_t build_wmi_peer_assoc_sta(uint8_t *out, size_t cap, uint32_t vdev_id,
                                  const std::array<uint8_t, 6> &mac,
                                  const StaPeerAssocSpec &spec);
uint32_t build_wmi_addba_clear_resp(uint8_t out[16], uint32_t vdev_id,
                                    const std::array<uint8_t, 6> &mac);
uint32_t build_wmi_addba_send(uint8_t out[24], uint32_t vdev_id,
                              const std::array<uint8_t, 6> &mac, uint32_t tid,
                              uint32_t buf_size);
uint32_t build_dot11_addba_request(uint8_t out[33], const std::array<uint8_t, 6> &peer_mac,
                                   const std::array<uint8_t, 6> &own_mac,
                                   const std::array<uint8_t, 6> &bssid, uint8_t tid,
                                   uint8_t dialog_token, uint16_t buf_size, uint16_t start_seq);
bool parse_dot11_addba_request(std::span<const uint8_t> dot11, Dot11AddbaReq &out);
uint32_t build_dot11_addba_response(uint8_t out[33], const std::array<uint8_t, 6> &peer_mac,
                                    const std::array<uint8_t, 6> &own_mac,
                                    const std::array<uint8_t, 6> &bssid, uint8_t dialog_token,
                                    uint16_t status, uint8_t tid, uint16_t buf_size,
                                    uint16_t timeout = 0u, bool amsdu_supported = true);
std::string describe_ba_frame(std::span<const uint8_t> dot11);
void setup_reo_qdesc(void *vaddr, uint32_t tid, uint32_t ba_win_sz, uint16_t start_seq = 0xFFFFu);
void build_hal_reo_update_rx_queue(uint8_t entry[48], uint64_t qdesc_pa, uint32_t ba_win_sz,
                                   uint16_t ssn);
bool encode_nwifi_frame(std::span<const uint8_t> dot11, std::vector<uint8_t> &out);
bool encode_qos_data_frame(std::span<const uint8_t> dot11, std::vector<uint8_t> &out);
void build_tcl_data_cmd(uint8_t out[32], const TclDataDesc &d);
bool parse_wbm_txcomp_entry(const uint8_t ent[32], WbmTxComp &tc);
uint32_t compute_tx_bank_config(bool raw_encap, bool encrypt_open);
uint32_t compute_tx_bank_config_ex(bool raw_encap, uint8_t hal_encrypt_type,
                                   bool sta_index_lookup = false);
std::string format_tx_rate_stats(uint32_t rate_stats);

using DpTxDoneFn = std::function<void(bool acked, uint32_t tqm_reason, uint8_t try_cnt,
                                      uint32_t rate_stats, uint8_t retries, uint64_t first_ms,
                                      std::span<const uint8_t> orig_frame)>;

class QcaDpTxSession {
public:
  static constexpr uint32_t kMaxPeers = 4u;
  static constexpr uint32_t kNumSlots = 1024u;
  static constexpr uint32_t kFallbackSlots = 512u;
  static constexpr uint32_t kSlotBytes = 2048u;
  static constexpr uint32_t kTclRingId = 24u;
  static constexpr uint32_t kTclShadow = 12u;
  static constexpr uint32_t kReoCmdRingId = 20u;
  static constexpr uint32_t kTxCompRingId = 128u;
  static constexpr uint32_t kTxCompShadow = 21u;
  static constexpr uint32_t kRbmSw0 = 5u;
  static constexpr uint32_t kBankCfgAddr = 0x00A4408Cu;
  static constexpr uint32_t kBankCfgApNwifi = 0x00004402u; /* NATIVE_WIFI | ADDRX | VDEV_CHECK */
  static constexpr uint32_t kBankCfgApNwifiOpen = 0x0000443Au; /* + ENCRYPT_TYPE_OPEN(7) */

  bool init(PostReadyContext &ctx, uint32_t vdev_id, uint32_t pdev_id, const DpTxConfig &cfg,
            std::string &error, const LogFn &log = {});
  void program_tx_bank(PostReadyContext &ctx, uint32_t bank_id, uint32_t bank_cfg);
  void set_htt_fallback_cb(std::function<void(std::span<const uint8_t>)> cb) {
    _htt_fallback_cb = std::move(cb);
  }
  void set_sta_tx_done_cb(std::function<void(bool acked, uint32_t tqm_reason, uint32_t rate_stats)> cb) {
    _sta_tx_done_cb = std::move(cb);
  }
  uint32_t sta_tx_room_slots() const {
    if (!_inited || _num_slots <= 64u) return 0u;
    const uint32_t cap = std::min<uint32_t>(_num_slots - 64u, 512u);
    return _stats.inflight < cap ? (cap - _stats.inflight) : 0u;
  }
  bool has_tx_room() const { return sta_tx_room_slots() > 0u; }
  void set_doorbell_coalesce(bool on) { _coalesce_doorbell = on; }
  uint32_t pending_doorbell() const { return _pending_doorbell; }
  DpSubmitResult submit_vdev_frame(PostReadyContext &ctx, uint32_t vdev_id, uint8_t bank_id,
                                   uint16_t ast_hash, std::span<const uint8_t> dot11_frame,
                                   uint64_t now_ms, std::string &error, const LogFn &log = {},
                                   uint32_t ast_idx = 0u);
  void on_htt_event(std::span<const uint8_t> body, const LogFn &log = {});
  void on_wmi_event(uint32_t id, std::span<const uint8_t> body, const LogFn &log = {});

  /* Notify that a unicast DataAwdl frame or RX ADDBA-REQ wants to reach `dst_mac`.
   * Returns true if the peer is Ready for submit(); otherwise starts/advances async setup. */
  bool ensure_peer(const std::array<uint8_t, 6> &dst_mac, uint64_t now_ms, const LogFn &log = {});
  bool ready_for(const std::array<uint8_t, 6> &dst_mac) const;
  uint64_t active_peer_gen(const std::array<uint8_t, 6> &dst_mac) const;
  uint64_t ready_peer_gen(const std::array<uint8_t, 6> &dst_mac) const;
  uint64_t begin_rx_ba_req(const std::array<uint8_t, 6> &dst_mac, uint8_t tid, uint64_t now_ms,
                           const LogFn &log = {});
  uint64_t active_rx_ba_seq(const std::array<uint8_t, 6> &dst_mac, uint8_t tid) const;
  DpSubmitResult submit_ex(PostReadyContext &ctx, std::span<const uint8_t> dot11_frame,
                           uint8_t retries, uint64_t first_ms, uint64_t now_ms, std::string &error,
                           const LogFn &log = {});
  bool submit(PostReadyContext &ctx, std::span<const uint8_t> dot11_frame, uint8_t retries,
              uint64_t first_ms, uint64_t now_ms, std::string &error, const LogFn &log = {});
  void flush_doorbell(PostReadyContext &ctx, bool force = false);
  void flush_comp_shadow(PostReadyContext &ctx);
  uint32_t poll_completions(PostReadyContext &ctx, const DpTxDoneFn &on_done,
                            const LogFn &log = {});
  bool setup_rx_ba_tid_step(PostReadyContext &ctx, const std::array<uint8_t, 6> &peer_mac,
                            uint8_t tid, uint16_t ba_win_sz, uint16_t ssn, bool &reo_done,
                            bool &wmi_done, const LogFn &log = {});
  bool setup_rx_ba_tid(PostReadyContext &ctx, const std::array<uint8_t, 6> &peer_mac, uint8_t tid,
                       uint16_t ba_win_sz, uint16_t ssn, const LogFn &log = {});
  uint32_t oldest_inflight_age_ms(uint64_t now_ms) const;
  void tick(PostReadyContext &ctx, uint64_t now_ms, bool is_5ghz, const LogFn &log = {});
  /* Deletes active peers and drains completions. Returns true ONLY when every mapped peer
   * was deleted & unmapped cleanly and zero DMA slots remain in flight. Pass `poll_wmi`
   * (e.g. mon.poll) when a QcaMonSession shares CE so WMI_MGMT_TX_COMPLETION is never lost. */
  bool reset_peer(PostReadyContext &ctx, const char *why, const LogFn &log = {},
                  const std::function<void()> &poll_wmi = {});
  void teardown(PostReadyContext &ctx, const LogFn &log = {},
                const std::function<void()> &poll_wmi = {});

  DpPeerState state() const;
  uint32_t ready_peer_count() const;
  bool next_host_addba_peer(std::array<uint8_t, 6> &mac_out) const;
  void mark_host_addba_sent(const std::array<uint8_t, 6> &mac);
  const std::array<uint8_t, 6> &peer_mac() const;
  const DpTxStats &stats() const { return _stats; }
  void reset_window_stats() {
    _stats.max_inflight = _stats.inflight;
    _stats.age_sum_ms = 0;
    _stats.age_max_ms = 0;
    _stats.age_cnt = 0;
    _stats.min_mcs = 0xFFu;
    _stats.max_mcs = 0;
    _stats.ppdu_cnt = 0;
    _stats.ampdu_frames = 0;
    _stats.max_ampdu = 0;
    _cur_ampdu_run = 0;
    _have_ppdu_tsf = false;
  }

private:
  struct Slot {
    bool busy = false;
    uint8_t vdev_id = 0;
    uint8_t retries = 0;
    uint64_t first_ms = 0;
    uint64_t ts_ms = 0;
    std::vector<uint8_t> orig;
  };

  struct PeerEntry {
    DpPeerState state = DpPeerState::Idle;
    std::array<uint8_t, 6> mac{};
    uint64_t peer_gen = 0;
    uint64_t state_ts_ms = 0;
    uint64_t last_tx_ms = 0;
    uint64_t fail_cooldown_until_ms = 0;
    uint32_t next_tid = 0;
    uint16_t peer_id = 0xFFFFu;
    uint16_t hw_peer_id = 0;
    uint16_t ast_hash = 0;
    bool peer_mapped = false;
    bool assoc_conf = false;
    uint32_t assoc_status = 0xFFFFFFFFu;
    bool kickout = false;
    bool ampdu_sent = false;
    bool tdls_peering_sent = false;
    bool tdls_connected_sent = false;
    bool addba_clear_sent = false;
    bool addba_sent = false;
    bool host_addba_sent = false;
    std::array<uint64_t, 16> rx_ba_seq{};
  };

  int find_peer_idx(const std::array<uint8_t, 6> &mac) const;
  int find_ready_peer_idx(const std::array<uint8_t, 6> &mac) const;
  void refresh_stats_peer_id();
  bool start_delete_peer(PostReadyContext &ctx, uint32_t slot_idx, const char *why, uint64_t now_ms,
                         const LogFn &log);
  void tick_peer(PostReadyContext &ctx, uint32_t slot_idx, uint64_t now_ms, bool is_5ghz,
                 uint32_t &burst_sent, const LogFn &log);

  bool _inited = false;
  DpTxConfig _cfg{};
  uint32_t _logged_sub = 0;
  uint32_t _logged_done = 0;
  uint32_t _logged_other = 0;
  uint32_t _logged_gaps = 0;
  uint32_t _vdev_id = 0;
  uint32_t _pdev_id = 0;
  uint32_t _bank_id = 0;
  DmaRegion _tx_buf{};
  DmaRegion _reo_qdesc_buf{};
  uint32_t _qdesc_off[17]{};
  uint32_t _peer_qdesc_stride = 0;
  std::array<Slot, kNumSlots> _slots{};
  uint32_t _num_slots = kNumSlots;
  std::vector<uint8_t> _xform_scratch;
  uint32_t _cur = 0;
  uint32_t _pending_doorbell = 0;
  bool _coalesce_doorbell = false;
  uint64_t _last_tcl_flush_us = 0;
  uint32_t _comp_tp_pending = 0;
  uint64_t _comp_tp_flush_ms = 0;

  std::array<PeerEntry, kMaxPeers> _peers{};
  uint64_t _next_peer_gen = 1;
  uint64_t _next_rx_ba_seq = 1;
  uint64_t _last_done_ms = 0;
  uint32_t _last_ppdu_tsf = 0;
  uint32_t _cur_ampdu_run = 0;
  bool _have_ppdu_tsf = false;
  uint32_t _logged_wmi_extra = 0;
  std::function<void(std::span<const uint8_t>)> _htt_fallback_cb;
  std::function<void(bool acked, uint32_t tqm_reason, uint32_t rate_stats)> _sta_tx_done_cb;
  DpTxStats _stats{};
};

} // namespace qca
