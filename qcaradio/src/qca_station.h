// SPDX-License-Identifier: GPL-2.0-only
/* Concurrent infrastructure Wi-Fi station (vdev_id = 1) on Qualcomm WCN7850
 * running beside the AWDL VDEV (vdev_id = 0) using hardware DBS / MCC and
 * hardware CCMP/GCMP encryption + REO RX Block Ack. */
#pragma once

#include "qca_dptx.h"
#include "qca_mon.h"
#include "sta_device.h"

#include <array>
#include <cstdint>
#include <span>
#include <string>
#include <vector>

namespace qca {

struct QcaStationStats {
  uint64_t tx_mgmt = 0;
  uint64_t tx_data = 0;
  uint64_t tx_acked = 0;
  uint64_t tx_failed = 0;
  uint64_t rx_mgmt = 0;
  uint64_t rx_data = 0;
  uint64_t rx_hw_dec = 0;
  uint32_t rx_ba_sessions = 0;
  uint32_t last_tx_rate = 0;
};

/* Pure protocol helpers (unit-tested in qcaradio_selftest). */
bool map_rsn_cipher_wcn7850(sta_rsn::Pairwise suite, uint32_t &wmi_cipher_out,
                            uint8_t &hal_encrypt_type_out);
bool build_pmf_mgmt_tx_frame(std::span<const uint8_t> dot11, uint64_t pn,
                             std::vector<uint8_t> &out);
bool convert_qca_rx_for_sta(const qca::RxFrame &in, uint16_t fallback_freq_mhz,
                            std::vector<uint8_t> &scratch, ::RxFrame &out);

class QcaStation final : public StaDevice {
public:
  static constexpr uint32_t kStaVdevId = 1u;
  static constexpr uint32_t kStaOpenBankId = 2u;
  static constexpr uint32_t kStaEncBankId = 1u;
  static constexpr uint32_t kReoNonQosTid = 16u;

  QcaStation(PostReadyContext &ctx, QcaMonSession &mon, QcaDpTxSession &dptx, LogFn log = {});

  /* Allocate permanent 1-peer REO queue descriptor DMA region; MUST be called
   * before ctx.dma.trim_unused(). */
  bool init(std::string &error);

  /* Event hooks fed from QcaMonSession + QcaDpTxSession. */
  void on_wmi_event(uint32_t id, std::span<const uint8_t> body);
  void on_htt_event(std::span<const uint8_t> body);
  void on_tx_done(bool acked, uint32_t tqm_reason, uint32_t rate_stats);

  /* Convert a QCA RX frame to WifiStation's ::RxFrame format (re-inserting the
   * 8-byte CCMP/GCMP header stripped by WCN7850 NATIVE_WIFI hardware decrypt). */
  bool prepare_rx(const qca::RxFrame &rf, ::RxFrame &out);

  bool active() const { return _active; }
  bool associated() const { return _associated; }
  uint16_t freq_mhz() const { return _freq_mhz; }
  uint32_t started_phy_mode() const { return _started_phy_mode; }
  uint16_t started_cf1() const { return _started_cf1; }
  uint32_t effective_width_mhz() const;
  uint16_t peer_id() const { return _peer_id; }
  bool mcc_active() const { return _mcc_active; }
  uint32_t mcc_sta_quota() const { return _mcc_sta_quota; }
  enum class MccPriority : uint8_t { Wifi, Balanced, Awdl };
  bool take_kickout();
  /* Dynamically shift 5G+5G MCC quota & channel latency across Wifi (80/20),
   * Balanced (50/50), and Awdl (20/80) modes. */
  void set_mcc_priority(MccPriority prio);
  void set_awdl_busy(bool busy) {
    set_mcc_priority(busy ? MccPriority::Balanced : MccPriority::Wifi);
  }
  void reapply_mcc_policy() {
    if (_associated && _vdev_up) apply_mcc_policy(_mcc_priority, true);
  }
  const QcaStationStats &stats() const { return _stats; }

  /* StaDevice interface. */
  bool sta_join(const StaParams &p) override;
  bool sta_associated(uint16_t aid, uint8_t dtim_period) override;
  void sta_join_update(const StaParams &p) override { _params = p; }
  bool sta_set_key(bool group, unsigned key_index, const uint8_t key[16]) override;
  bool sta_gcmp() const override { return true; }
  bool sta_host_bip() const override { return true; }
  bool sta_bip_gmac256() const override { return true; }
  bool sta_set_rsn_key(bool group, unsigned id, const uint8_t *key,
                       sta_rsn::Pairwise suite) override;
  bool sta_set_group_key(unsigned id, const uint8_t *key, sta_rsn::Pairwise suite,
                         uint64_t rsc) override;
  bool sta_set_mfp(bool on) override;
  bool sta_set_igtk(unsigned key_id, const uint8_t key[16], uint64_t rsc) override {
    (void)key_id;
    (void)key;
    (void)rsc;
    return false;
  }
  bool sta_set_igtk256(unsigned key_id, const uint8_t *key, uint64_t rsc) override {
    (void)key_id;
    (void)key;
    (void)rsc;
    return false;
  }
  bool sta_rate_control() override { return true; }
  bool sta_tlc() const override { return true; }
  int sta_transmit(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt) override;
  int sta_transmit_batched(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt,
                           bool kick) override;
  void sta_kick_tx() override;
  bool sta_tx_has_room() const override;
  bool sta_tx_reports_room() const override { return true; }
  bool sta_add_rx_ba(unsigned tid, uint16_t ssn, uint16_t window) override;
  bool sta_remove_rx_ba(unsigned tid) override;
  void sta_leave() override;
  const StaParams &sta_params() const override { return _params; }
  bool sta_he_capable() const override { return true; }
  /* WCN7850 REO hardware-deaggregates A-MSDUs with MPDU crypto metadata propagated from first_msdu. */
  bool sta_rx_amsdu_capable() const override { return true; }
  /* WCN7850 REO queue descriptors hold 1 base + 3 ext blocks supporting full 256-frame HE RX BA. */
  uint16_t sta_rx_ba_max_window() const override { return 256u; }
  bool sta_160mhz_capable() const override { return true; }

private:
  struct PendingGtk {
    bool valid = false;
    unsigned key_idx = 0;
    sta_rsn::Pairwise suite = sta_rsn::Pairwise::Ccmp128;
    uint64_t rsc = 0;
    std::array<uint8_t, 32> key{};
    size_t key_len = 0;
  };

  void log_msg(const std::string &msg) const;
  bool send_vdev_param(uint32_t param_id, uint32_t value, const char *name);
  bool send_peer_assoc(bool new_assoc);
  void ensure_peer_authorized();
  bool install_key_hw(bool group, unsigned key_idx, std::span<const uint8_t> key_data,
                      sta_rsn::Pairwise suite, uint64_t rsc);
  bool update_rx_ba_hw(unsigned tid, uint16_t ssn, uint16_t window);
  void poll_until(const volatile bool &flag, uint32_t timeout_ms);
  void choose_phy_mode(uint16_t freq_mhz, uint32_t &phy_mode_out, uint16_t &cf1_out) const;
  void apply_mcc_policy(MccPriority prio, bool initial);

  PostReadyContext &_ctx;
  QcaMonSession &_mon;
  QcaDpTxSession &_dptx;
  LogFn _log;

  bool _inited = false;
  DmaRegion _reo_qdesc_buf{};
  uint32_t _qdesc_off[17]{};

  StaParams _params{};
  std::array<uint8_t, 6> _bssid{};
  std::array<uint8_t, 6> _own_mac{};
  uint16_t _freq_mhz = 0;
  uint32_t _started_phy_mode = 0;
  uint16_t _started_cf1 = 0;
  uint32_t _cur_hw_mode = 0xFFFFFFFFu;
  uint16_t _aid = 0;

  bool _active = false;
  bool _vdev_created = false;
  bool _peer_created = false;
  bool _vdev_started = false;
  bool _vdev_up = false;
  bool _associated = false;
  bool _peer_authorized = false;
  bool _need_ptk_4_way = false;
  bool _need_gtk_2_way = false;
  bool _mfp = false;
  bool _pairwise_installed = false;
  uint8_t _pairwise_hal_enc = 6u; /* HAL_ENCRYPT_TYPE_CCMP_128 */
  uint64_t _mgmt_tx_pn = 0;
  PendingGtk _pending_gtk{};

  uint16_t _peer_id = 0xFFFFu;
  uint16_t _hw_peer_id = 0;
  uint16_t _ast_hash = 0;
  bool _peer_mapped = false;
  bool _peer_unmapped = false;
  bool _kicked_out = false;
  bool _mcc_active = false;
  MccPriority _mcc_priority = MccPriority::Wifi;
  uint32_t _mcc_sta_quota = 50u;
  uint16_t _mcc_awdl_freq = 0u;

  volatile bool _vdev_start_resp = false;
  uint32_t _vdev_start_status = 0xFFFFFFFFu;
  volatile bool _vdev_stopped = false;
  volatile bool _vdev_deleted = false;
  volatile bool _peer_assoc_conf = false;
  volatile bool _peer_deleted = false;
  volatile bool _install_key_resp = false;
  uint32_t _install_key_status = 0xFFFFFFFFu;

  std::vector<uint8_t> _rx_scratch;
  std::vector<uint8_t> _pmf_scratch;
  QcaStationStats _stats{};
};

} // namespace qca
