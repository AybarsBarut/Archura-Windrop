// SPDX-License-Identifier: GPL-2.0-only
// Intel 8000/9000-series user-mode radio bring-up engine.
#pragma once

#include <array>
#include <cstdint>
#include <deque>
#include <functional>
#include <string>
#include <vector>

#include "dma.h"
#include "iwm_fw.h"
#include "iwmreg.h"
#include "proxy.h"
#include "rx_reorder.h"
#include "sta_device.h"
#include "sta_host_cipher.h"

struct IwmRxFrame {
  const uint8_t *data = nullptr;
  size_t len = 0;
  uint8_t channel = 0;
  int8_t rssi_dbm = -100;
  uint32_t rate_n_flags = 0;
  uint64_t tsf = 0;
  uint16_t status = 0; /* IWM_RX_MPDU_RES_STATUS_* */
};

struct IwmAggStats {
  uint64_t frames = 0;
  uint64_t notifs = 0;
  uint64_t txed = 0;
  uint64_t acked = 0;
  uint64_t singles = 0;
  uint64_t singles_ok = 0;
  uint64_t singles_fail = 0;
  uint16_t last_fail_status = 0;
  uint32_t last_rate = 0;
};

struct IwmOptions {
  std::string fw_path;                 /* CNVi 9560 (8086:A370) */
  std::string fw_path_9260;            /* discrete 9260 (8086:2526) */
  std::string fw_path_8265;            /* 8000-family 8265 (8086:24FD), API 36 */
  uint32_t bt_coex = IWM_BT_COEX_WIFI; /* Wi-Fi first (matches iwx default; avoids 9560 LMAC 0x3706 on BLE bursts) */
  uint16_t edca_txop_us = 0;           /* Optional EDCA BE TXOP burst limit in us (0 = single MPDU per backoff) */
  bool verbose = true;
};

class IwmDevice {
public:
  using LogFn = std::function<void(const std::string &)>;
  using RxFn = std::function<void(const IwmRxFrame &)>;

  IwmDevice(LogFn log_fn, IwmOptions opt = {});
  ~IwmDevice();

  IwmDevice(const IwmDevice &) = delete;
  IwmDevice &operator=(const IwmDevice &) = delete;

  /* Stage 1-3: open RegProxy, allocate 36-bit DMA rings, arm close ops,
   * run INIT uCode (NVM + PHY_DB calibration), then boot REGULAR uCode + paging + init_hw. */
  bool start(std::string &error);

  /* Stage 4: configure monitor/listener on given channel (e.g. 44/149) and width (20/40/80 MHz). */
  bool start_monitor(uint8_t channel, unsigned width_mhz, const uint8_t mac[6]);
  /* EXPERIMENT: STA-first bring-up (no listener). Sets PHY channel for the STA MAC,
   * mirroring PoC sta_start order (PHY MODIFY -> MAC ADD -> BINDING -> queues -> ADD_STA). */
  bool prepare_sta_first(uint8_t channel, unsigned width_mhz);
  bool set_channel(uint8_t channel, unsigned width_mhz);
  bool set_mac_address(const uint8_t mac[6]);
  bool set_country(const std::string &alpha2);

  /* Firmware UMAC scan (Wi-Fi list while the listener / station stays up). */
  bool umac_scan(const uint8_t *ssid, size_t ssid_len);
  bool scan_running() const { return _scan_running; }
  bool take_scan_complete();
  void scan_abort();

  /* RX Block Ack (ADDBA) session management and promiscuous filter toggle.
   * Must be called outside the poll() callback (sends synchronous FW commands). */
  bool add_rx_ba(const uint8_t peer[6], unsigned tid, uint16_t ssn, uint16_t window, uint8_t token);
  bool remove_rx_ba(unsigned tid, const uint8_t *peer = nullptr);
  void clear_all_rx_ba(bool send_fw_remove);
  bool set_promiscuous(bool on);
  bool promiscuous() const { return _promisc; }
  bool has_rx_ba() const { return _ba_tids != 0; }
  void note_rx_data_from(const uint8_t peer[6], uint64_t now_us);
  bool retire_idle_rx_ba(uint64_t now_us, uint64_t idle_limit_us);
  bool take_closed_rx_ba(uint8_t peer_out[6], uint8_t &tid_out);
  const RxReorder::Stats &reorder_stats() const { return _reorder.stats(); }

  /* TX A-MPDU (Block Ack transmit) on DQA queue 10 + IWM_LQ_CMD rate table.
   * Must be called outside the poll() callback. */
  bool agg_setup(const uint8_t peer[6], bool vht80, bool mimo);
  bool agg_enable(bool on);
  bool agg_pause(bool on);
  bool agg_flush();
  bool transmit_agg(const uint8_t *qos_frame, size_t len, bool kick = false);
  void kick_agg();
  uint16_t agg_seq() const { return _agg_seq; }
  uint16_t agg_queued() const { return _aggq.queued; }
  uint16_t agg_queue_cap() const { return 64; }
  uint32_t ba_epoch() const { return _ba_epoch; }
  const IwmAggStats &agg_stats() const { return _agg_stats; }

  uint32_t tx_resp_count() const { return _tx_resp_count; }
  uint32_t tx_acked_count() const { return _tx_acked_count; }
  uint32_t tx_failed_count() const { return _tx_failed_count; }
  uint16_t last_tx_status() const { return _last_tx_status; }
  uint32_t last_tx_rate() const { return _last_tx_rate; }
  uint32_t last_data_tx_rate() const { return _last_data_tx_rate; }
  uint16_t tx_queued() const { return _monq.queued; }
  uint8_t current_channel() const { return _channel; }
  unsigned current_width() const { return _width_mhz; }
  uint8_t valid_tx_ant() const;
  uint8_t valid_rx_ant() const;
  uint16_t rx_closed_rb() const;
  void dump_tx_debug();

  /* Stage 5: poll RX ring / interrupts and dispatch received 802.11 frames to cb.
   * Returns number of RX descriptors processed, or -1 on fatal FW/HW error. */
  int poll(const RxFn &on_rx);

  /* Transmit a raw 802.11 frame on the monitor inject queue (qid 2). */
  bool transmit_frame(const uint8_t *frame, size_t len, bool expect_ack, uint32_t rate_n_flags = 0);

  /* Clean hardware shutdown (stops DMA, resets card, clears close ops). */
  void stop();

  /* Fast in-process firmware recovery (reuses DMA pool & PHY_DB; ~150 ms). */
  bool recover(std::string &error);

  bool healthy() const { return !_fw_error && !_proxy.failed(); }
  /* Read CSR_INT once: FH_TX chunk flag or a fatal error (periodic health check). */
  int poll_intr_now();
  const std::array<uint8_t, 6> &hw_mac() const { return _hw_mac; }
  uint32_t hw_rev() const { return _hw_rev; }
  uint32_t hw_rf_id() const { return _hw_rf_id; }

  /* ---- Wi-Fi station backend (StaDevice contract, see sta_device.h) ---- */
  bool sta_join(const StaParams &p);
  bool sta_associated(uint16_t aid, uint8_t dtim_period);
  void sta_join_update(const StaParams &p);
  bool sta_set_key(bool group, unsigned key_index, const uint8_t key[16]);
  bool sta_host_bip() const { return true; }
  bool sta_gcmp() const { return true; }
  bool sta_set_rsn_key(bool group, unsigned id, const uint8_t *key, sta_rsn::Pairwise suite);
  bool sta_set_group_key(unsigned id, const uint8_t *key, sta_rsn::Pairwise suite, uint64_t rsc);
  bool sta_set_mfp(bool on) { _sta_pmf = on; return true; }
  bool sta_open_protected(RxFrame &rf, std::vector<uint8_t> &clear);
  /* sec_ctl is chosen per frame, so message 4 still leaves in the clear. */
  bool sta_keys_before_m4() const { return true; }
  bool sta_set_igtk(unsigned, const uint8_t[16], uint64_t) { return false; }
  bool sta_rate_control() { return false; }
  bool sta_tlc() const { return false; }
  bool sta_he_capable() const { return false; }
  void note_sta_rx_decrypted() { _sta_rx_decrypted++; }
  void note_sta_rx_dec_error() { _sta_rx_dec_errors++; }
  int sta_transmit(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt, bool kick = true);
  void sta_kick_tx();
  bool sta_tx_has_room() const;
  bool sta_add_rx_ba(unsigned tid, uint16_t ssn, uint16_t window);
  bool sta_remove_rx_ba(unsigned tid);
  /* Station TX A-MPDU on TID 0 (DQA queue 11): the host asks the AP for a TX
   * Block Ack (wifi_sta.cpp tick), then frames of the station go out as QoS
   * data through an aggregating SCD queue, so the firmware packs Windows' TCP
   * ACK stream into A-MPDUs instead of one TXOP per ACK. */
  bool sta_tx_agg_capable() const { return true; }
  bool sta_fw_ba() const { return false; }
  bool sta_tx_agg_setup();
  bool sta_tx_agg_enable(bool on);
  bool sta_tx_agg_flush();
  bool sta_tx_agg_ready() const { return _sta_agg_queue_enabled && _sta_agg_active && !_fw_error; }
  uint16_t sta_tx_agg_seq() const { return _sta_agg_seq; }
  unsigned sta_tx_agg_queued() const { return _sta_aggq.queued; }
  unsigned sta_tx_agg_cap() const { return 64; }
  int sta_transmit_agg(const uint8_t *frame, size_t len, bool encrypt, bool kick = true);
  void sta_kick_tx_agg();
  uint64_t sta_agg_submitted() const { return _sta_agg_submitted; }
  uint64_t sta_agg_txresp() const { return _sta_agg_txresp; }
  uint64_t sta_agg_notifs() const { return _sta_agg_notifs; }
  uint64_t sta_agg_txed() const { return _sta_agg_txed; }
  uint64_t sta_agg_acked() const { return _sta_agg_acked; }
  bool sta_pause(bool) { return false; }
  void sta_leave();
  void sta_service();
  bool sta_leave_pending() const { return _sta_leave_pending; }
  const StaParams &sta_params() const { return _sta_params; }
  bool sta_active() const { return _sta_active; }
  bool sta_associated_now() const { return _sta_assoc; }
  uint64_t sta_tx_acked() const { return _sta_tx_acked; }
  uint64_t sta_tx_failed() const { return _sta_tx_failed; }
  uint64_t sta_tx_submitted() const { return _sta_tx_submitted; }
  uint64_t sta_rx_decrypted() const { return _sta_rx_decrypted; }
  uint64_t sta_rx_dec_errors() const { return _sta_rx_dec_errors; }
  uint64_t sta_key_errors() const { return _sta_key_errors; }
  uint16_t sta_last_tx_status() const { return _sta_last_tx_status; }
  uint64_t rb_processed() const { return _rb_n; }
  void io_stats(uint64_t &rd_n, uint64_t &rd_us, uint64_t &wr_n, uint64_t &wr_us) const {
    rd_n = _io_rd_n;
    rd_us = _io_rd_us;
    wr_n = _io_wr_n;
    wr_us = _io_wr_us;
  }

private:
  struct TxRing {
    uint8_t qid = 0;
    DmaBuf desc;
    std::array<DmaBuf, IWM_TX_RING_COUNT> cmd_buf{};
    std::array<DmaBuf, IWM_TX_RING_COUNT> tx_payload{};
    uint16_t cur = 0;
    uint16_t tail = 0;
    uint16_t queued = 0;
  };

  struct PhyDbEntry {
    uint16_t type = 0;
    uint16_t chg_id = 0;
    std::vector<uint8_t> data;
  };

  /* MMIO / PRPH / SRAM helpers */
  uint32_t rd(uint32_t off);
  void wr(uint32_t off, uint32_t val);
  void wr8(uint32_t off, uint8_t val);
  void setb(uint32_t off, uint32_t bits);
  void clrb(uint32_t off, uint32_t bits);
  bool poll_bit(uint32_t off, uint32_t bits, uint32_t mask, unsigned timeout_us);

  bool nic_lock();
  void nic_unlock();
  uint32_t read_prph(uint32_t addr);
  void write_prph(uint32_t addr, uint32_t val);
  void write_prph64(uint32_t addr, uint64_t val);
  uint32_t read_prph_unlocked(uint32_t addr);
  void write_prph_unlocked(uint32_t addr, uint32_t val);
  void set_bits_prph(uint32_t addr, uint32_t bits);
  void clear_bits_prph(uint32_t addr, uint32_t bits);
  bool write_mem(uint32_t addr, const uint32_t *vals, unsigned dwords);
  bool read_mem(uint32_t addr, void *out, unsigned dwords);

  /* HW lifecycle */
  bool set_hw_ready();
  bool prepare_card_hw();
  bool clear_persistence_bit();
  void sw_reset();
  bool apm_init();
  void apm_stop();
  bool start_hw(std::string &error);
  void stop_device();
  void disable_interrupts();
  void enable_interrupts();
  void enable_fwload_interrupt();
  void arm_close_ops();
  void nic_config();
  bool nic_rx_mq_init();
  bool nic_rx_legacy_init();
  bool nic_tx_init();
  bool nic_init();

  /* DMA & Rings */
  bool alloc_rings(std::string &error);
  bool alloc_tx_ring(TxRing &ring, uint8_t qid, bool with_payload_bufs);
  void reset_tx_ring(TxRing &ring);
  void reset_rx_ring();
  void update_sched(uint8_t qid, uint16_t cur, uint8_t sta_id, uint16_t len);
  void reset_sched(uint8_t qid, uint16_t idx, uint8_t sta_id);

  /* Firmware loading & paging */
  bool load_chunk(uint32_t dst_addr, const uint8_t *data, uint32_t len);
  bool load_sect(uint32_t dst_addr, const uint8_t *data, uint32_t len);
  bool load_cpu_sections(const std::vector<IwmFwSect> &sects, int cpu, size_t &idx);
  bool load_ucode_wait_alive(IwmUcodeType type, std::string &error);
  bool post_alive();
  bool enable_ac_txq(uint8_t qid, uint8_t fifo);
  bool enable_txq(uint8_t sta_id, uint8_t qid, uint8_t fifo, uint16_t ssn, uint8_t tid, uint8_t agg);
  bool disable_txq(uint8_t sta_id, uint8_t qid, uint8_t tid);
  bool setup_and_send_paging();

  /* Host commands & RX polling */
  int send_cmd(uint32_t cmd_id, const void *data, size_t len, bool want_resp,
               std::vector<uint8_t> *resp_out = nullptr, bool async = false);
  int send_cmd_status(uint32_t cmd_id, const void *data, size_t len, uint32_t *status_out);
  int poll_once(const RxFn *on_rx);
  void handle_rx_slot(unsigned slot, const RxFn *on_rx);
  void handle_rx_mpdu(const uint8_t *payload, size_t payload_len, const RxFn *on_rx);
  void handle_rx_mpdu_legacy(const uint8_t *payload, size_t payload_len, const RxFn *on_rx);
  bool wait_for(const std::function<bool()> &pred, unsigned timeout_ms);

  /* INIT calibration, NVM, PHY_DB, MVM setup */
  bool read_nvm();
  bool nvm_read_section(uint16_t section, std::vector<uint8_t> &out);
  void store_phy_db(const iwm_calib_res_notif_phy_db *notif, size_t payload_len);
  bool send_phy_db_data();
  bool send_sf_config(uint32_t state);
  bool send_phy_cfg(IwmUcodeType type);
  bool send_tx_ant_cfg();
  bool send_bt_coex();
  bool send_soc_conf();
  bool send_dqa_enable();
  bool add_aux_sta();
  bool send_phy_ctxt(unsigned phy_id, uint8_t channel, unsigned width_mhz, uint32_t action);
  bool send_mac_ctxt(uint32_t action, const uint8_t mac[6]);
  bool send_binding(uint32_t action);
  bool add_monitor_sta();
  bool send_mcc_update(const char alpha2[2]);
  bool send_mcast_filter_pass_all();
  bool send_mac_power();
  bool send_mac_power_for(uint32_t mac_id_and_color);
  bool send_time_quota(bool with_sta_binding = false);
  bool disable_beacon_filter();
  bool send_scan_config();

  /* Wi-Fi station helpers (BSS_STA on MAC 0; shares PHY 0/binding 0 on same
   * channel or uses PHY 1/binding 1 for cross-channel concurrency). */
  bool send_mac_ctxt_sta(uint32_t action, const StaParams &p, bool associated, uint16_t aid, uint16_t bi,
                         uint8_t dtim_period);
  bool send_binding_shared(bool with_sta);
  bool send_binding_sta(uint32_t action, uint8_t channel);
  bool add_sta_self(const StaParams &p, bool associated);
  bool send_sta_protect_session();
  bool sta_unprotect_session();
  bool send_sta_lq();
  bool sta_install_key(bool group, unsigned key_index, const uint8_t key[16]);
  bool sta_do_add_rx_ba(unsigned tid, uint16_t ssn, uint16_t window);
  bool sta_do_remove_rx_ba(unsigned tid);
  uint32_t sta_tx_rate(const TxRate &rate) const;
  bool sta_tx_frame(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt, uint8_t ac, bool kick);
  void sta_teardown(bool full);

  /* Peer RX & TX Block Ack helpers (stations 3..8, bound to listener MAC 0) */
  static constexpr unsigned kPeerSlots = 6;
  static constexpr uint8_t peer_sta_id(unsigned slot) { return static_cast<uint8_t>(3u + slot); }
  int peer_station(const uint8_t peer[6], bool for_tx_agg = false);
  bool peer_drop(unsigned slot, bool emit_delba);
  bool send_peer_lq_cmd(uint8_t sta_id, bool vht80, bool mimo);
  void recount_ba();
  void deliver_rx_frame(const RxFrame &rf);
  void drain_deferred_rx();

  void dump_fw_error();

  LogFn _log;
  IwmOptions _opt;
  RegProxy _proxy;
  DmaPool _dma;
  IwmFwImage _fw;

  uint32_t _hw_rev_raw = 0;
  uint32_t _hw_rev = 0;
  uint32_t _hw_rf_id = 0;
  int _nic_locks = 0;
  bool _started = false;
  bool _fw_error = false;
  bool _rfkill = false;

  /* NVM / hardware identity */
  std::array<uint8_t, 6> _hw_mac{0x02, 0x95, 0x60, 0x00, 0x00, 0x01};
  uint8_t _nvm_tx_ant = 0;
  uint8_t _nvm_rx_ant = 0;
  bool _nvm_lar_enabled = true;

  /* Queues & DMA buffers */
  uint8_t _cmdqid = IWM_DQA_CMD_QUEUE;
  uint8_t _auxqid = IWM_DQA_AUX_QUEUE;
  uint8_t _monqid = IWM_DQA_INJECT_MONITOR_QUEUE;
  uint8_t _aggqid = IWM_FIRST_AGG_TX_QUEUE;
  uint8_t _sta_aggqid = static_cast<uint8_t>(IWM_FIRST_AGG_TX_QUEUE + 1);
  TxRing _cmdq;
  TxRing _auxq;
  TxRing _monq;
  TxRing _aggq;
  TxRing _sta_aggq; /* station TX A-MPDU queue (qid 11, TID 0) */
  std::array<TxRing, IWM_AC_NUM> _sta_q{};

  DmaBuf _kw_dma;
  DmaBuf _sched_dma;
  DmaBuf _fw_dma;
  DmaBuf _large_cmd_dma;

  /* FW paging */
  std::vector<DmaBuf> _paging_blocks;
  uint32_t _num_paging_blk = 0;
  uint32_t _num_pages_last_blk = 0;

  /* MQ-RX ring */
  DmaBuf _rx_free;
  DmaBuf _rx_used;
  DmaBuf _rx_stat;
  std::array<DmaBuf, IWM_RX_MQ_RING_COUNT> _rx_bufs{};
  unsigned _rx_cur = 0;
  unsigned _last_rx_doorbell = 0;
  iwm_rx_phy_info _last_rx_phy_info{};
  bool _last_rx_phy_valid = false;

  /* Firmware runtime addresses (from ALIVE) */
  uint32_t _sched_base = 0;
  uint32_t _lmac_err_ptr = 0;
  uint32_t _umac_err_ptr = 0;

  /* Synchronization flags for polling state machine */
  bool _fw_chunk_done = false;
  bool _intr_poll = false;
  bool _alive_seen = false;
  bool _alive_ok = false;
  bool _init_complete = false;
  bool _cmd_waiting = false;
  uint8_t _cmd_wait_idx = 0;
  bool _cmd_done = false;
  bool _cmd_failed = false;
  std::vector<uint8_t> _cmd_resp;
  std::vector<PhyDbEntry> _phy_db;

  /* Active monitor state */
  uint8_t _channel = 149;
  unsigned _width_mhz = 80;
  std::array<uint8_t, 6> _mon_mac{};
  std::string _country;
  uint32_t _tx_resp_count = 0;
  uint32_t _tx_acked_count = 0;
  uint32_t _tx_failed_count = 0;
  uint16_t _last_tx_status = 0;
  uint32_t _last_tx_rate = 0;
  uint32_t _last_data_tx_rate = 0;

  struct TxTrace {
    uint16_t idx = 0;
    uint16_t len = 0;
    uint8_t hdrlen = 0;
    uint8_t fc0 = 0;
    uint8_t fc1 = 0;
    uint8_t tb1_len = 0;
    uint32_t rate_n_flags = 0;
    uint32_t tx_flags = 0;
    uint8_t da[6]{};
    bool valid = false;
  };
  std::array<TxTrace, 8> _tx_trace{};
  unsigned _tx_trace_pos = 0;

  struct RxTrace {
    uint16_t len = 0;
    uint8_t fc0 = 0;
    uint8_t fc1 = 0;
    uint8_t ch = 0;
    uint32_t rate_n_flags = 0;
    uint8_t da[6]{};
    uint8_t sa[6]{};
    bool valid = false;
  };
  std::array<RxTrace, 4> _rx_trace{};
  unsigned _rx_trace_pos = 0;
  uint32_t _other_notif_logged = 0;

  /* RX Block Ack peer stations, MQ-RX reorder buffer & deferred frames */
  struct PeerBaSlot {
    bool used = false;
    uint8_t addr[6]{};
    uint8_t valid = 0;
    uint8_t token[8]{};
    uint8_t baid[8]{0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff};
    uint64_t open_us = 0;
    uint64_t last_rx_us = 0;
  };
  struct ClosedRxBa {
    uint8_t addr[6]{};
    uint8_t tid = 0;
  };
  struct DeferredRx {
    bool is_release = false;
    uint8_t rel_baid = 0;
    uint16_t rel_nssn = 0;
    std::vector<uint8_t> bytes;
    RxFrame meta{};
    uint32_t reorder_data = 0;
    bool amsdu = false;
    bool last_subframe = false;
  };
  std::array<PeerBaSlot, kPeerSlots> _peers{};
  std::deque<ClosedRxBa> _closed_rx_ba;
  std::deque<DeferredRx> _deferred_rx;
  RxReorder _reorder;
  const RxFn *_active_rx_cb = nullptr;
  bool _mac_added = false;
  bool _sta_first_mode = false;
  bool _promisc = true;
  bool _ba_station = false;
  uint8_t _ba_tids = 0;

  /* TX A-MPDU aggregation state (DQA queue 10, TID 0) */
  bool _agg_queue_enabled = false;
  bool _agg_active = false;
  uint8_t _agg_sta_id = 0;
  uint16_t _agg_seq = 0;
  uint32_t _ba_epoch = 0;
  IwmAggStats _agg_stats{};

  /* Wi-Fi station state */
  StaParams _sta_params{};
  bool _sta_active = false;
  bool _sta_assoc = false;
  bool _scan_running = false;
  bool _scan_done = false;
  uint32_t _scan_uid = 0;
  bool _sta_mac_added = false;
  bool _sta_binding_added = false;
  bool _sta_shared_binding = false;
  bool _sta_leave_pending = false;
  struct PendingStaBa { bool add = false; unsigned tid = 0; uint16_t ssn = 0, window = 0; };
  std::deque<PendingStaBa> _sta_ba_pending;
  bool _sta_time_event_active = false;
  uint32_t _sta_time_event_uid = 0;
  uint8_t _sta_ba_tids = 0;
  uint8_t _sta_baid[8]{0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff};
  bool _sta_pmf = false;
  StaHostCipher _sta_pair, _sta_group;
  std::vector<uint8_t> _sta_sealed;
  uint8_t _sta_ptk[16]{};
  uint8_t _sta_gtk[16]{};
  uint8_t _sta_gtk_idx = 1;
  bool _sta_ptk_valid = false;
  bool _sta_gtk_valid = false;
  uint64_t _sta_ptk_pn = 0;
  uint64_t _sta_gtk_pn = 0;
  uint64_t _sta_tx_submitted = 0;
  uint64_t _sta_tx_acked = 0;
  uint64_t _sta_tx_failed = 0;
  uint64_t _sta_rx_decrypted = 0;
  uint64_t _sta_rx_dec_errors = 0;
  uint64_t _sta_key_errors = 0;
  uint16_t _sta_last_tx_status = 0;
  uint8_t _sta_tx_kick_mask = 0;
  /* Station TX aggregation state (DQA queue 11, TID 0) */
  bool _sta_agg_queue_enabled = false;
  bool _sta_agg_active = false;
  uint16_t _sta_agg_seq = 0;
  uint64_t _sta_agg_submitted = 0;
  uint64_t _sta_agg_txresp = 0;
  uint64_t _sta_agg_notifs = 0;
  uint64_t _sta_agg_txed = 0;
  uint64_t _sta_agg_acked = 0;
  uint64_t _io_rd_n = 0, _io_rd_us = 0, _io_wr_n = 0, _io_wr_us = 0;
  uint64_t _rb_n = 0;
};
