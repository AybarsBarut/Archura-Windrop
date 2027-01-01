// SPDX-License-Identifier: GPL-2.0-only
/*
 * What the Wi-Fi station (WifiStation, wifi_sta.h) needs from a radio: the
 * sta_* calls IwxDevice always had, as an interface, so another backend can
 * run the same join, WPA2/WPA3 and TAP bridge. IwxDevice itself is
 * unchanged (the kernel driver builds iwx.h): radio_main wraps it in
 * StaDeviceOf<IwxDevice>. The MediaTek radio (mtradio/) implements it with
 * host-side CCMP.
 */
#pragma once

#include <cstddef>
#include <cstdint>
#include <type_traits>
#include <utility>

#include "radio_backend.h"
#include "sta_rsn.h"

/* RxFrame::status bits WifiStation reads for a protected frame: decrypted,
 * MIC good (the Intel values, IWX_RX_MPDU_RES_STATUS_DEC_DONE and _MIC_OK).
 * A backend that decrypts on the host sets both for the frames it decrypted,
 * leaves the CCMP header in place and sets mic_stripped. */
constexpr uint16_t kStaRxMicOk = 1u << 6;
constexpr uint16_t kStaRxDecDone = 1u << 11;

class StaDevice {
public:
  virtual bool sta_join(const StaParams &p) = 0;
  virtual bool sta_associated(uint16_t aid, uint8_t dtim_period) = 0;
  /* What association agreed on (HT/VHT/width), before sta_associated. */
  virtual void sta_join_update(const StaParams &p) = 0;
  virtual bool sta_set_key(bool group, unsigned key_index, const uint8_t key[16]) = 0;
  virtual bool sta_tkip() const { return false; }
  virtual bool sta_host_bip() const { return false; }
  virtual bool sta_bip_gmac256() const { return false; }
  virtual bool sta_set_igtk256(unsigned, const uint8_t *, uint64_t) { return false; }
  virtual bool sta_gcmp() const { return false; }
  virtual bool sta_set_rsn_key(bool group, unsigned id, const uint8_t *key, sta_rsn::Pairwise suite) {
    return suite == sta_rsn::Pairwise::Ccmp128 && sta_set_key(group, id, key);
  }
  virtual bool sta_set_group_key(unsigned id, const uint8_t *key, sta_rsn::Pairwise suite, uint64_t) {
    return sta_set_rsn_key(true, id, key, suite);
  }
  virtual bool sta_set_mfp(bool on) = 0;
  /* The first 4-way handshake may install the keys before message 4 leaves:
   * only for a radio that still sends that frame in the clear when asked. */
  virtual bool sta_keys_before_m4() const { return false; }
  virtual bool sta_set_igtk(unsigned key_id, const uint8_t key[16], uint64_t rsc) = 0;
  /* Firmware rate control for the AP; afterwards sta_tlc() is true and
   * frames sent with TxRate::Auto use it. */
  virtual bool sta_rate_control() = 0;
  virtual bool sta_tlc() const = 0;
  /* `encrypt`: the keys are installed and the frame carries the protected
   * bit; the backend adds the CCMP header and MIC. */
  virtual int sta_transmit(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt) = 0;
  virtual int sta_transmit_batched(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt, bool kick) {
    (void)kick;
    return sta_transmit(frame, len, rate, encrypt);
  }
  virtual void sta_kick_tx() {}
  virtual bool sta_tx_has_room() const { return true; }
  /* Whether sta_tx_has_room() follows the real ring. Only then may unicast
   * frames wait in the host queue without TX Block Ack: a backend that cannot
   * tell numbers a frame again on every refused retry. */
  virtual bool sta_tx_reports_room() const { return false; }
  virtual bool sta_add_rx_ba(unsigned tid, uint16_t ssn, uint16_t window) = 0;
  virtual bool sta_remove_rx_ba(unsigned tid) = 0;
  /* Optional Station TX A-MPDU / Block Ack on TID 0 (gated by StaConfig::block_ack). */
  virtual bool sta_tx_agg_capable() const { return false; }
  virtual bool sta_fw_ba() const { return false; }
  // True once the firmware path is retired for this association.
  virtual bool sta_fw_ba_fallback(uint64_t /*now*/) { return false; }
  virtual bool sta_tx_agg_setup() { return false; }
  virtual bool sta_tx_agg_enable(bool /*on*/) { return false; }
  virtual bool sta_tx_agg_flush() { return false; }
  virtual bool sta_tx_agg_ready() const { return false; }
  virtual uint16_t sta_tx_agg_seq() const { return 0; }
  virtual unsigned sta_tx_agg_queued() const { return 0; }
  virtual unsigned sta_tx_agg_cap() const { return 0; }
  virtual int sta_transmit_agg(const uint8_t * /*frame*/, size_t /*len*/, bool /*encrypt*/, bool /*kick*/ = true) {
    return -1;
  }
  virtual void sta_kick_tx_agg() {}
  virtual void sta_leave() = 0;
  virtual const StaParams &sta_params() const = 0;
  /* Experimental Wi-Fi 6 station: the card and firmware can join as HE. */
  virtual bool sta_he_capable() const { return false; }
  /* Hardware RX A-MSDU de-aggregation support (safe to accept A-MSDU in ADDBA response). */
  virtual bool sta_rx_amsdu_capable() const { return false; }
  /* Maximum RX Block Ack window supported by hardware reorder engine (64 legacy, up to 256 HE). */
  virtual uint16_t sta_rx_ba_max_window() const { return 64u; }
  /* 5 GHz 160 MHz channel bandwidth support (VHT160 / HE160). */
  virtual bool sta_160mhz_capable() const { return false; }
  /* Takes the associated link off the air (true) and back (false), so the
   * radio stays on AWDL's channel; sta_transmit fails meanwhile. False:
   * the backend cannot, or the firmware refused. */
  virtual bool sta_pause(bool) { return false; }

protected:
  ~StaDevice() = default;
};

/* A backend that already has the sta_* calls (IwxDevice), as a StaDevice. */
template <class Dev>
class StaDeviceOf final : public StaDevice {
public:
  explicit StaDeviceOf(Dev &dev) : _dev(dev) {}
  bool sta_join(const StaParams &p) override { return _dev.sta_join(p); }
  bool sta_associated(uint16_t aid, uint8_t dtim_period) override { return _dev.sta_associated(aid, dtim_period); }
  void sta_join_update(const StaParams &p) override { _dev.sta_join_update(p); }
  bool sta_set_key(bool group, unsigned key_index, const uint8_t key[16]) override {
    return _dev.sta_set_key(group, key_index, key);
  }
  bool sta_tkip() const override {
    if constexpr (requires { _dev.sta_tkip(); }) return _dev.sta_tkip();
    return false;
  }
  bool sta_host_bip() const override {
    if constexpr (requires { _dev.sta_host_bip(); }) return _dev.sta_host_bip();
    return false;
  }
  bool sta_set_group_key(unsigned id, const uint8_t *key, sta_rsn::Pairwise suite, uint64_t rsc) override {
    if constexpr (requires { _dev.sta_set_group_key(id, key, suite, rsc); })
      return _dev.sta_set_group_key(id, key, suite, rsc);
    return StaDevice::sta_set_group_key(id, key, suite, rsc);
  }
  bool sta_bip_gmac256() const override {
    if constexpr (requires { _dev.sta_bip_gmac256(); }) return _dev.sta_bip_gmac256();
    return false;
  }
  bool sta_set_igtk256(unsigned id, const uint8_t *key, uint64_t rsc) override {
    if constexpr (requires { _dev.sta_set_igtk256(id, key, rsc); }) return _dev.sta_set_igtk256(id, key, rsc);
    return false;
  }
  bool sta_gcmp() const override {
    if constexpr (requires { _dev.sta_gcmp(); }) return _dev.sta_gcmp();
    return false;
  }
  bool sta_set_rsn_key(bool group, unsigned id, const uint8_t *key, sta_rsn::Pairwise suite) override {
    if constexpr (requires { _dev.sta_set_rsn_key(group, id, key, suite); })
      return _dev.sta_set_rsn_key(group, id, key, suite);
    return StaDevice::sta_set_rsn_key(group, id, key, suite);
  }
  bool sta_set_mfp(bool on) override { return _dev.sta_set_mfp(on); }
  bool sta_keys_before_m4() const override { return keys_before_m4_impl(_dev, 0); }
  bool sta_set_igtk(unsigned key_id, const uint8_t key[16], uint64_t rsc) override {
    return _dev.sta_set_igtk(key_id, key, rsc);
  }
  bool sta_rate_control() override { return _dev.sta_rate_control(); }
  bool sta_tlc() const override { return _dev.sta_tlc(); }
  int sta_transmit(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt) override {
    return _dev.sta_transmit(frame, len, rate, encrypt);
  }
  int sta_transmit_batched(const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt, bool kick) override {
    return tx_batched_impl(_dev, frame, len, rate, encrypt, kick, 0);
  }
  void sta_kick_tx() override { kick_tx_impl(_dev, 0); }
  bool sta_tx_has_room() const override { return has_room_impl(_dev, 0); }
  bool sta_tx_reports_room() const override { return reports_room_impl<Dev>(0); }
  bool sta_add_rx_ba(unsigned tid, uint16_t ssn, uint16_t window) override {
    return _dev.sta_add_rx_ba(tid, ssn, window);
  }
  bool sta_remove_rx_ba(unsigned tid) override { return _dev.sta_remove_rx_ba(tid); }
  bool sta_tx_agg_capable() const override { return _dev.sta_tx_agg_capable(); }
  bool sta_fw_ba() const override { return fw_ba_impl(_dev, 0); }
  bool sta_fw_ba_fallback(uint64_t now) override { return fw_ba_fallback_impl(_dev, now, 0); }
  bool sta_tx_agg_setup() override { return _dev.sta_tx_agg_setup(); }
  bool sta_tx_agg_enable(bool on) override { return _dev.sta_tx_agg_enable(on); }
  bool sta_tx_agg_flush() override { return _dev.sta_tx_agg_flush(); }
  bool sta_tx_agg_ready() const override { return _dev.sta_tx_agg_ready(); }
  uint16_t sta_tx_agg_seq() const override { return _dev.sta_tx_agg_seq(); }
  unsigned sta_tx_agg_queued() const override { return _dev.sta_tx_agg_queued(); }
  unsigned sta_tx_agg_cap() const override { return _dev.sta_tx_agg_cap(); }
  int sta_transmit_agg(const uint8_t *frame, size_t len, bool encrypt, bool kick = true) override {
    return _dev.sta_transmit_agg(frame, len, encrypt, kick);
  }
  void sta_kick_tx_agg() override { _dev.sta_kick_tx_agg(); }
  void sta_leave() override { _dev.sta_leave(); }
  const StaParams &sta_params() const override { return _dev.sta_params(); }
  bool sta_he_capable() const override { return _dev.sta_he_capable(); }
  bool sta_rx_amsdu_capable() const override { return rx_amsdu_impl(_dev, 0); }
  uint16_t sta_rx_ba_max_window() const override { return rx_ba_max_win_impl(_dev, 0); }
  bool sta_160mhz_capable() const override { return width160_impl(_dev, 0); }
  bool sta_pause(bool pause) override { return _dev.sta_pause(pause); }

private:
  template <class D>
  static auto rx_amsdu_impl(const D &d, int) -> decltype(d.sta_rx_amsdu_capable()) {
    return d.sta_rx_amsdu_capable();
  }
  template <class D>
  static bool rx_amsdu_impl(const D &, long) {
    return false;
  }
  template <class D>
  static auto rx_ba_max_win_impl(const D &d, int) -> decltype(d.sta_rx_ba_max_window()) {
    return d.sta_rx_ba_max_window();
  }
  template <class D>
  static uint16_t rx_ba_max_win_impl(const D &, long) {
    return 64u;
  }
  template <class D>
  static auto width160_impl(const D &d, int) -> decltype(d.sta_160mhz_capable()) {
    return d.sta_160mhz_capable();
  }
  template <class D>
  static bool width160_impl(const D &, long) {
    return false;
  }
  template <class D>
  static auto keys_before_m4_impl(const D &d, int) -> decltype(d.sta_keys_before_m4()) { return d.sta_keys_before_m4(); }
  template <class D>
  static bool keys_before_m4_impl(const D &, long) { return false; }
  template <class D>
  static auto fw_ba_impl(const D &d, int) -> decltype(d.sta_fw_ba()) { return d.sta_fw_ba(); }
  template <class D>
  static bool fw_ba_impl(const D &, long) { return false; }
  template <class D>
  static auto fw_ba_fallback_impl(D &d, uint64_t now, int) -> decltype(d.sta_fw_ba_fallback(now)) {
    return d.sta_fw_ba_fallback(now);
  }
  template <class D>
  static bool fw_ba_fallback_impl(D &, uint64_t, long) { return false; }
  template <class D>
  static auto tx_batched_impl(D &d, const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt, bool kick, int)
      -> decltype(d.sta_transmit(frame, len, rate, encrypt, kick)) {
    return d.sta_transmit(frame, len, rate, encrypt, kick);
  }
  template <class D>
  static int tx_batched_impl(D &d, const uint8_t *frame, size_t len, const TxRate &rate, bool encrypt, bool, long) {
    return d.sta_transmit(frame, len, rate, encrypt);
  }
  template <class D>
  static auto kick_tx_impl(D &d, int) -> decltype(d.sta_kick_tx()) {
    d.sta_kick_tx();
  }
  template <class D>
  static void kick_tx_impl(D &, long) {}
  template <class D>
  static auto has_room_impl(const D &d, int) -> decltype(d.sta_tx_has_room()) {
    return d.sta_tx_has_room();
  }
  template <class D>
  static bool has_room_impl(const D &, long) {
    return true;
  }
  template <class D>
  static auto reports_room_impl(int) -> decltype(std::declval<const D &>().sta_tx_has_room()) {
    return true;
  }
  template <class D>
  static bool reports_room_impl(long) {
    return false;
  }
  Dev &_dev;
};
