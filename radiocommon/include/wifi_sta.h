// SPDX-License-Identifier: GPL-2.0-only
/*
 * The Wi-Fi station that runs beside AWDL, host side: join, WPA2-PSK, and the
 * bridge between the access point and Windows' TAP adapter.
 *
 * Supported with CCMP or backend-dependent GCMP: open networks,
 * WPA2-Personal (AKM 2, with management frame protection when the network
 * requires it), WPA2-Personal SHA-256 (AKM 6), WPA3-Personal (SAE, AKM 8,
 * hunting and pecking or H2E) and Enhanced Open (OWE, AKM 18).
 * Windows EAPHost machine and console-user profiles use AKM 1/5 or EAP-TLS with AKM 12.
 * WAPI-PSK uses independent WAI/WPI keys and an explicit profile.
 * Static WEP requires an explicit Windows profile. No RSN-to-WEP fallback.
 */
#pragma once

#include <array>
#include <cstdint>
#include <deque>
#include <functional>
#include <optional>
#include <string>
#include <vector>

#include "ccmp.h"
#include "sta_device.h"
#include "sta_eap.h"
#include "sta_wep.h"
#include "sta_wapi.h"
#include "sta_wpa.h"
#include "sta_mac_nat.h"
#include "sta_tx_policy.h"
#include "sta_rsn.h"
#include "tap.h"
#include "wpa3.h"

struct StaConfig {
  std::string ssid;
  uint8_t bssid[6] = {};
  uint8_t channel = 0;
  std::string passphrase; /* 8-63 characters, or empty with `psk_hex` or `open` */
  std::string psk_hex;    /* 64 hex digits */
  bool open = false;
  std::string eap_config;
  uint64_t eap_logon = 0; // zero means machine authentication
  std::optional<sta_wep::Profile> wep;
  sta_wpa::Profile legacy = sta_wpa::Profile::None;
  bool require_eap_sha256 = false, require_suite192 = false, require_wapi = false, wapi_cert = false;
  bool require_sae = false, require_owe = false; /* preserve the selected network's authentication */
  bool windows_gcmp256 = false; /* require positive CCMP evidence before association */
  std::string tap;        /* TAP adapter name or GUID; empty: the first */
  unsigned max_width = 80;
  /* Receive Block Ack sessions with the AP. Unset: the active backend
   * chooses; sta.conf writes 0/1 from the experimental data-plane switch. */
  std::optional<bool> block_ack;
  /* 0: write TAP on the station RX thread. 2: queue and use two writer
   * threads, so the RX thread does not wait for TAP WriteFile. Same switch. */
  unsigned tap_writers = 0;
  /* Experimental Wi-Fi 6: ask an HE access point for HE (802.11ax) when the
   * card can; an AP without HE is joined as before. Off by default. */
  bool he = false;
  /* Optional air MAC address (e.g. Windows' Wi-Fi MAC, #96): used over 802.11
   * and translated at the TAP boundary so factory OUI MACs work without
   * tap-windows6 rejecting non-locally-administered NetworkAddress overrides. */
  bool has_mac = false;
  uint8_t mac[6] = {};

  /* key=value lines: ssid, bssid, channel, passphrase, psk, open, require_sae, require_owe, windows_gcmp256, tap, width, ba, tap_writers, he, mac. */
  bool load(const std::string &path, std::string &error);
};

/* Beacon and probe response fields, independent of the radio and TAP. */
struct WifiBeacon {
  void parse(const uint8_t *f, size_t len);
  bool offers_ccmp128() const { return _ap_rsn && _ap_group_cipher == 4 && _ap_pairwise == sta_rsn::Pairwise::Ccmp128; }
  bool _ap_rsn = false, _ap_ht = false, _ap_vht = false, _ap_2ss = false, _ap_wmm = false;
  sta_rsn::Pairwise _ap_pairwise = sta_rsn::Pairwise::Other;
  bool _ap_mfpc = false, _ap_mfpr = false, _ap_bip_cmac = true, _ap_bip_gmac256 = false, _ap_h2e_only = false;
  bool _ap_gcmp256 = false, _ap_wpa = false, _ap_wapi = false, _truncated_ies = false;
  bool _ap_h2e = false; /* RSNXE SAE H2E capability, distinct from the rates selector */
  bool _ap_rsn_any = false;      /* an RSN element at all, whatever its ciphers */
  uint8_t _ap_group_cipher = 0;  /* RSN group cipher suite type (2 TKIP, 4 CCMP), 0 unknown */
  uint32_t _ap_akms = 0; /* bit n: AKM 00-0F-AC:n offered */
  uint16_t _ap_rsn_caps = 0;
  std::vector<uint8_t> _ap_rsn_raw, _ap_rsnxe, _ap_wpa_raw, _ap_wapi_ie;
  bool _bad_rsnxe = false;
  uint16_t _ap_capab = 0, _beacon_int = 100;
  uint8_t _dtim = 1;
  uint8_t _dtim_count = 0; /* TIM element's DTIM count of the last beacon */
  unsigned _ap_width = 20;
  uint16_t _ap_ht_cap = 0, _ap_vht_mcs = 0xffff;
  uint8_t _ap_ampdu = 0;
  uint32_t _ap_vht_cap = 0;
  sta_he::ApHe _ap_he;   /* from the beacon */
  std::vector<uint8_t> _ap_rates;
};

class WifiStation : private WifiBeacon {
  friend struct StationNegotiationTest;
public:
  using Logger = std::function<void(const std::string &)>;
  enum class State { Idle, Listening, Authenticating, Associating, Handshake, Running, Failed };

  WifiStation(StaDevice &dev, Logger log) : _dev(dev), _log(std::move(log)) {}
  ~WifiStation() { clear_link_keys(true); }

  bool start(const StaConfig &cfg, std::string &error);
  /* Whether a received frame belongs to the station (our BSS). */
  bool owns(const RxFrame &f) const;
  void on_frame(const RxFrame &f);
  /* An Ethernet frame Windows sent on the TAP adapter. */
  void on_ethernet(const uint8_t *frame, size_t len);
  /* Batch TAP TX doorbells across a single inbox drain. */
  void begin_tx_batch() {
    _tx_batching = true;
    _tx_batch_dirty = false;
    _tx_sta_dirty = false;
  }
  bool flush_tx();
  bool tx_pending() const {
    const bool wait_ready = !_tx_wait.empty() &&
                            (tid0_queue_ready()
                                 ? (_dev.sta_tx_agg_queued() < _dev.sta_tx_agg_cap())
                                 : (!_dev.sta_tx_reports_room() || _dev.sta_tx_has_room()));
    /* Nothing is sent on a retired aggregation queue, so frames stuck there
     * must not keep the radio loop busy for the rest of the association. */
    return sta_tx::pending(_state == State::Running, _yield, _yield_paused, wait_ready,
                           _tx_ba_state == TxBaState::Failed ? 0 : _dev.sta_tx_agg_queued());
  }
  bool tx_ba_active() const { return _tx_ba_state == TxBaState::Active; }
  bool tx_ba_firmware() const { return _tx_ba_state == TxBaState::Firmware; }
  /* Timers: call every few milliseconds from the device thread. */
  /* host_only keeps buffering TAP frames during a pending pause but leaves the
   * firmware running to complete in-flight TX. All other timers still run. */
  void tick(uint64_t now_us, bool host_only = false);
  void stop();

  State state() const { return _state; }
  const char *state_name() const;
  /* Why the network's security cannot be joined ("" when it can or is not
   * known yet): "tkip-group" (WPA/WPA2 mixed: CCMP pairwise, TKIP group),
   * "gcmp-256" (requires GCMP-256), "no-ccmp" (no usable CCMP) or "wep-or-wpa" (no RSN element: WEP or WPA1). */
  const std::string &unsupported() const { return _unsupported; }
  TapAdapter &tap() { return _tap; }
  uint64_t rx_packets() const { return _rx_packets; }
  uint64_t tx_packets() const { return _tx_packets; }
  /* Bytes of those packets, for the router's traffic class (--coex-plan). */
  uint64_t rx_bytes() const { return _rx_bytes; }
  uint64_t tx_bytes() const { return _tx_bytes; }
  uint64_t rx_unicast_bytes() const { return _rx_unicast_bytes; }
  uint64_t tx_unicast_bytes() const { return _tx_unicast_bytes; }
  /* Unicast only: Windows' multicast (mDNS, SSDP, LLMNR) never gets answers. */
  uint64_t tx_unicast() const { return _tx_unicast; }
  /* Bytes Windows handed to the station, whether they went out yet or are
   * waiting in _tx_wait: what the user is actually trying to send. */
  uint64_t tx_offered_bytes() const { return _tx_offered; }
  uint64_t tx_wait_dropped() const { return _tx_wait_dropped; }
  unsigned tx_wait_queued() const { return static_cast<unsigned>(_tx_wait.size()); }
  uint64_t rx_unicast() const { return _rx.unicast; }
  /* Receive Block Ack requests from the AP, answered like AWDL's. */
  bool take_addba(std::vector<uint8_t> &answer);
  void requeue_addba(std::vector<uint8_t> &&answer);
  /* Data frames from the AP and why some never reached Windows. */
  struct RxStats {
    uint64_t data = 0, unicast = 0, undecrypted = 0, not_llc = 0, amsdu = 0, tap_failed = 0;
    /* Last data frame's firmware rate flags, for the health line: width bits
     * 11-13, VHT/HT MCS in the low bits. */
    uint32_t last_rate = 0;
    uint8_t last_rate_width = 0, last_rate_mcs = 0;
    /* Unicast-only link view (multicast/broadcast at the basic rate would
     * otherwise dominate the last-rate snapshot): last unicast rate flags,
     * last unicast RSSI, and how many unicast frames came at legacy/HT/VHT. */
    uint32_t last_unicast_rate = 0;
    int8_t last_dbm = -127;
    uint64_t uni_legacy = 0, uni_ht = 0, uni_vht = 0;
  };
  const RxStats &rx_stats() const { return _rx; }
  /* Off the AP's channel while AWDL carries a transfer (sta_yield.h): a null
   * frame with the power-management bit asks the AP to buffer, then the
   * backend pauses the link; false brings it back and clears the bit.
   * Windows frames wait in the bounded host queue. False if the backend cannot. */
  bool set_yield(bool on, bool defer_pm = false);
  bool yielded() const { return _yield; }
  bool yield_paused() const { return _yield_paused; }
  bool yield_pm_sent() const { return _yield && _yield_pm_sent; }
  uint64_t pending_yield_deadline() const { return _yield && !_yield_paused ? _yield_at : 0; }
  uint64_t yield_dropped() const { return _yield_dropped; }
  uint64_t yield_buffered() const { return _yield_buffered; }
  /* Leaves and joins again in 5 s (the radio's stall watchdog). */
  void rejoin(const std::string &why) {
    if (_state != State::Idle && _state != State::Failed) fail(why);
  }

private:
  friend struct MaYieldTest;
  void send_probe();
  void send_auth();
  void send_assoc();
  void handle_mgmt(const RxFrame &f);
  void handle_data(const RxFrame &f);
  void deliver(const uint8_t *da, const uint8_t *sa, const uint8_t *body, size_t len, bool encrypted);
  void eap_result(sta_eap::Peer::Action action, const std::vector<uint8_t> &reply);
  void handle_eapol(const uint8_t *body, size_t len, bool encrypted);
  bool send_eapol(const std::vector<uint8_t> &eapol, bool protect);
  void clear_link_keys(bool clear_master);
  void reset_join_state();
  /* Key management for this join, from the beacon's RSN element: "" or why not. */
  std::string choose_akm();
  std::vector<uint8_t> rsn_ie() const;
  bool wpa1() const { return sta_wpa::wpa1(_cfg.legacy); }
  bool tkip() const { return _pairwise == sta_rsn::Pairwise::Tkip; }
  bool legacy_requested() const {
    return _cfg.legacy != sta_wpa::Profile::None &&
           (_cfg.legacy != sta_wpa::Profile::RsnCcmpAllowTkipGroup || _ap_group_cipher == 2);
  }
  bool wapi() const { return _akm == Akm::Wapi; }
  bool wep() const { return _akm == Akm::Wep; }
  bool suite192() const { return _akm == Akm::Suite192; }
  bool enterprise() const { return _akm == Akm::Eap || _akm == Akm::EapSha256 || suite192(); }
  // IEEE 802.11 AKM 12 extends both EAPOL-Key and the PTK. GCMP alone does not.
  size_t kck_bytes() const { return suite192() ? 24 : 16; }
  size_t kek_bytes() const { return suite192() ? 32 : 16; }
  size_t key_header() const { return 81 + kck_bytes() + 2; }
  const uint8_t *tk() const { return _ptk + kck_bytes() + kek_bytes(); }
  bool plain() const { return _akm == Akm::None; }
  /* EAPOL-Key descriptor version: 2 (AKM 2), 3 (AKM 6), 0 (AKM-defined: SAE, OWE). */
  uint16_t key_version() const { return tkip() ? 1 : (_akm == Akm::PskSha256 || _akm == Akm::EapSha256) ? 3 : (_akm == Akm::Sae || _akm == Akm::Owe || suite192()) ? 0 : 2; }
  bool compute_mic(const uint8_t *key, const uint8_t *data, size_t len, uint8_t *out) const;
  const char *akm_name() const;
  void sae_send_commit();
  void sae_send_confirm();
  void handle_sae(uint16_t seq, uint16_t status, const uint8_t *body, size_t len);
  bool install_igtk();
  bool verify_group_mgmt(const uint8_t *frame, size_t len);
  bool install_gtk();
  void learn_beacon(const uint8_t *f, size_t len);
  void fail(const std::string &why);
  bool send_data(const uint8_t *da, uint16_t ethertype, const uint8_t *payload, size_t len, bool protect,
                 bool kick = true);
  bool send_null(bool power_save);
  bool derive_ptk(const uint8_t anonce[32], uint8_t *out);
  /* The KCK (and KEK at +16) of the handshake in progress: the pending PTK
   * during a rekey, else the one in use. */
  const uint8_t *kck() const { return _rekey ? _tptk : _ptk; }
  /* The GTK KDE from unwrapped key data: a 16-byte CCMP key, else false. */
  bool take_gtk(const std::vector<uint8_t> &plain);
  /* The IGTK KDE (PMF), if the key data carries one. */
  void take_igtk(const std::vector<uint8_t> &plain);
  bool mic_ok(const uint8_t *eapol, size_t len, const uint8_t *key = nullptr);
  bool add_mic(std::vector<uint8_t> &eapol, const uint8_t *key = nullptr);

  StaDevice &_dev;
  Logger _log;
  TapAdapter _tap;
  StaConfig _cfg;
  sta_wep::Session _wep;
  sta_wapi::Session _wapi;
  std::vector<uint8_t> _wep_challenge;
  sta_eap::Peer _eap;
  bool _eap_ready = false;
  uint64_t _reauth_until = 0; // active EAP, then awaiting a fresh pairwise key
  unsigned _eap_starts = 0;
  uint64_t _next_logon_check = 0;
  std::array<uint8_t, 6> _addr{};
  std::array<uint8_t, 6> _tap_mac{};
  bool _mac_nat = false;
  sta_mac_nat::DhcpBroadcastFallback _dhcp_bcast;
  State _state = State::Idle;
  uint64_t _now = 0, _state_since = 0, _last_try = 0;
  unsigned _tries = 0, _joins = 0;
  /* set_yield: the null frame goes first, the link pauses at _yield_at. */
  bool _yield = false, _yield_paused = false, _yield_pm_sent = false, _yield_unsupported = false;
  uint64_t _yield_at = 0, _yield_dropped = 0, _yield_buffered = 0;
  /* Silence watchdog: the last frame from the AP, armed once one arrived
   * while connected; a directed probe at 20 s of silence, a rejoin at 60 s. */
  uint64_t _ap_heard_us = 0, _silence_probe_us = 0;
  bool _ap_heard_running = false;
  /* TAP media watchdog: tap_failed count at the last re-assert attempt. */
  uint64_t _tap_reassert_failed = 0;
  uint64_t _tap_reassert_wfail = 0;
  uint64_t _tap_reassert_at = 0;
  unsigned _action_logged = 0; /* the AP's action frames, logged for the first few */

  /* Key management: AKM suite type in 00-0F-AC (0 = none, an open network). */
  enum class Akm : uint8_t { None = 0, Eap = 1, Psk = 2, EapSha256 = 5, PskSha256 = 6, Sae = 8, Suite192 = 12, Owe = 18, Wapi = 254, Wep = 255 };
  Akm _akm = Akm::Psk;
  // Fixed at join. Subsequent beacons must not change the negotiated key lengths.
  sta_rsn::Pairwise _pairwise = sta_rsn::Pairwise::Ccmp128, _group = sta_rsn::Pairwise::Ccmp128;
  bool _pmf = false; /* management frame protection negotiated */

  bool _beacon_seen = false;
  uint64_t _beacon_tsf = 0; /* TSF on air of the last beacon heard */
  std::string _unsupported;

  /* SAE (WPA3-Personal) */
  enum class SaeStep : uint8_t { None, Committed, Confirmed };
  bool _sae_h2e = false;
  wpa3::Sae _sae;
  SaeStep _sae_step = SaeStep::None;
  std::vector<uint8_t> _sae_token;
  uint16_t _sae_sc = 0;
  unsigned _sae_tokens = 0;
  /* OWE */
  wpa3::Owe _owe;
  /* PMF: the integrity group key */
  uint8_t _igtk[32] = {}, _igtk_in_fw[32] = {};
  unsigned _igtk_id = 4;
  uint64_t _igtk_ipn = 0;
  ccmp::Key _bip_gmac;
  uint64_t _bip_ipn = 0;
  unsigned _bip_id = 0;
  bool _igtk_valid = false, _igtk_in_fw_valid = false;
  bool _he_asked = false; /* the last association request carried HE Capabilities */
  bool _he_active = false; /* the AP agreed to HE in its Association Response */

  /* WPA2 */
  uint8_t _pmk[48] = {};
  uint8_t _ptk[88] = {}; /* KCK 16/24 | KEK 16/32 | TK 16/32 */
  uint8_t _tptk[88] = {}; /* a rekey's PTK until it is installed */
  bool _rekey = false, _ptk_installed = false;
  uint64_t _rekey_since = 0;
  uint8_t _gtk_in_fw[32] = {}, _gtk_in_fw_idx = 0;
  bool _gtk_in_fw_valid = false;
  uint8_t _ba_token[8] = {}, _ba_token_valid = 0;
  uint16_t _ba_ssn[8] = {}, _ba_window[8] = {};
  bool _m4_unsent = false; /* 4/4 could not be queued; its keys wait for the resend */
  /* The last EAPOL reply, sent again when the AP repeats its message. */
  std::vector<uint8_t> _last_reply;
  bool _last_reply_protect = false;
  uint8_t _last_reply_replay[8] = {};
  unsigned _declined_ba = 0;
  uint8_t _snonce[32] = {}, _anonce[32] = {};
  uint8_t _replay[8] = {};
  bool _replay_valid = false, _keys_installed = false, _ptk_ready = false;
  uint64_t _install_at = 0;
  uint8_t _gtk[32] = {};
  unsigned _gtk_len = 0, _gtk_index = 1;
  std::vector<uint8_t> _rsn_ie, _join_rsnxe, _join_ap_ie;
  uint64_t _tkip_rx[2][17] = {}, _group_rsc = 0;
  bool matches_rsnxe(const std::vector<uint8_t> &key_data) const;

  std::deque<std::vector<uint8_t>> _addba_answers;
  /* Station TX Block Ack (TID 0, A-MPDU) gated by _cfg.block_ack. */
  enum class TxBaState : uint8_t { Idle, Asking, Active, Firmware, Failed };
  bool tid0_queue_ready() const { return (tx_ba_active() || tx_ba_firmware()) && _dev.sta_tx_agg_ready(); }
  TxBaState _tx_ba_state = TxBaState::Idle;
  uint8_t _tx_ba_token = 0;
  unsigned _tx_ba_tries = 0;
  uint64_t _tx_ba_last_ask = 0;
  /* #88: what the TX Block Ack negotiation saw, printed once when it fails. A
   * card whose requests leave but whose answer never arrives cannot be told from
   * one whose requests are never acknowledged without these counts. */
  unsigned _ap_ba_requests = 0;   /* ADDBA requests the AP sent us */
  unsigned _ap_ba_answers = 0;    /* ADDBA answers the AP sent us */
  unsigned _our_ba_answers = 0;   /* our answers actually handed to the radio */
  bool _tx_batching = false, _tx_batch_dirty = false, _tx_sta_dirty = false;
  uint64_t _tx_wait_dropped = 0;
  std::vector<uint8_t> _tx_frame, _tx_translated;
  struct PendingEth { std::vector<uint8_t> frame; bool protect = false; };
  std::deque<PendingEth> _tx_wait;
  bool transmit_qos_agg(const uint8_t *da, uint16_t ethertype, const uint8_t *payload, size_t len, bool protect, bool kick);
  uint16_t _mgmt_seq = 0, _qos_seq = 0;
  uint64_t _rx_packets = 0, _tx_packets = 0, _tx_unicast = 0, _rx_bytes = 0, _tx_bytes = 0;
  unsigned _dhcp_rx_log = 0, _dhcp_tx_log = 0;
  uint64_t _rx_unicast_bytes = 0, _tx_unicast_bytes = 0;
  uint64_t _tx_offered = 0;
  RxStats _rx;
};
