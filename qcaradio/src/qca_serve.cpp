// SPDX-License-Identifier: GPL-2.0-only
#include "qca_serve.h"
#include "qca_awdl.h"
#include "qca_dptx.h"
#include "qca_station.h"

#include "pipe_server.h"
#include "plat.h"
#include "sta_wapi.h"
#include "wifi_scan_policy.h"
#include "wifi_sta.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstring>
#include <deque>
#include <map>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>

namespace qca {

namespace {

struct PipeReq {
  uint16_t type = 0;
  std::vector<uint8_t> payload;
};

void emit(const LogFn &log, const std::string &msg) {
  if (log) log(msg);
}

bool is_all_zero(const std::array<uint8_t, 6> &mac) {
  return std::all_of(mac.begin(), mac.end(), [](uint8_t b) { return b == 0u; });
}

constexpr uint64_t kRxBaTimeoutMs = 2000u;
constexpr uint16_t kAddbaStatusDeclined = 37u; /* IEEE 802.11 Status Code 37: Request declined */
constexpr uint64_t kMaxDpBusyHoldMs = 2000u;
constexpr uint16_t kMaxDpBusyRetries = 512u;
constexpr uint32_t kBriefIdleSpins = 8u;
constexpr uint32_t kDpInflightWarnMs = 5000u;
constexpr uint32_t kDpInflightStuckMs = 15000u;
constexpr uint32_t kWmiCmdStartScan = 0x3001u;
constexpr uint32_t kWmiCmdStopScan = 0x3002u;
constexpr uint32_t kWmiEvScan = 0x3001u;

struct BssSeen {
  std::array<uint8_t, 6> bssid{};
  std::string ssid;
  uint8_t channel = 0;
  int8_t dbm = -127;
  std::string security;
  uint64_t seen_ms = 0;
};

std::string mac_hex_lower(const uint8_t *m) {
  char s[18];
  std::snprintf(s, sizeof(s), "%02x:%02x:%02x:%02x:%02x:%02x",
                m[0], m[1], m[2], m[3], m[4], m[5]);
  return s;
}

std::string bytes_to_hex(const std::string &s) {
  std::string out;
  out.reserve(s.size() * 2u);
  char h[3];
  for (unsigned char c : s) {
    std::snprintf(h, sizeof(h), "%02x", c);
    out += h;
  }
  return out;
}

void record_bss_from_mgmt(std::map<std::string, BssSeen> &bss_map, const qca::RxFrame &rf,
                          uint64_t now_ms) {
  if (rf.dot11.size() < 36u) return;
  const uint8_t sub = rf.dot11[0] & 0xFCu;
  if (sub != 0x80u && sub != 0x50u) return; /* beacon or probe response */
  const std::string key = mac_hex_lower(rf.dot11.data() + 16u);
  if (bss_map.size() >= 256u && bss_map.find(key) == bss_map.end()) return;
  BssSeen &b = bss_map[key];
  std::memcpy(b.bssid.data(), rf.dot11.data() + 16u, 6u);
  const uint8_t *ies = rf.dot11.data() + 36u;
  const size_t n = rf.dot11.size() - 36u;
  uint8_t ch = freq_mhz_to_channel(rf.freq_mhz);
  for (size_t i = 0u; i + 2u <= n;) {
    const uint8_t id = ies[i], l = ies[i + 1u];
    if (i + 2u + l > n) break;
    if (id == 0u) wifi_scan::note_ssid(b.ssid, ies + i + 2u, l);
    else if ((id == 3u || id == 61u) && l >= 1u && ies[i + 2u] != 0u) ch = ies[i + 2u];
    i += 2u + l;
  }
  b.channel = ch;
  b.dbm = rf.rssi_dbm ? rf.rssi_dbm : static_cast<int8_t>(-127);
  const uint16_t cap =
      static_cast<uint16_t>(rf.dot11[34]) | (static_cast<uint16_t>(rf.dot11[35]) << 8);
  b.security = format_bss_security({ies, n}, cap);
  b.seen_ms = now_ms;
}

static constexpr uint16_t kAllScanFreqsMhz[] = {
    2412, 2417, 2422, 2427, 2432, 2437, 2442, 2447, 2452, 2457, 2462, 2467, 2472,
    5180, 5200, 5220, 5240, 5260, 5280, 5300, 5320, 5500, 5520, 5540, 5560, 5580,
    5600, 5620, 5640, 5660, 5680, 5700, 5720, 5745, 5765, 5785, 5805, 5825};

} // namespace

std::string format_bss_security(std::span<const uint8_t> ies, uint16_t capability) {
  bool psk = false, sae = false, dot1x = false, rsn = false, owe = false;
  const uint8_t *p = ies.data();
  const size_t len = ies.size();
  for (size_t i = 0u; i + 2u <= len;) {
    const uint8_t id = p[i], n = p[i + 1u];
    if (i + 2u + n > len) break;
    if (id == 68u) {
      return sta_wapi::offers_cert(p + i, 2u + n)
                 ? (sta_wapi::offers_psk(p + i, 2u + n) ? "wapi-mixed" : "wapi-cert")
                 : (sta_wapi::offers_psk(p + i, 2u + n) ? "wapi-psk" : "wapi-unsupported");
    }
    if (id == 48u && n >= 8u) {
      rsn = true;
      const uint8_t *r = p + i + 2u;
      size_t o = 6u;
      const unsigned pc = static_cast<unsigned>(r[o]) | (static_cast<unsigned>(r[o + 1u]) << 8);
      o += 2u + 4u * pc;
      if (o + 2u <= n) {
        const unsigned ac = static_cast<unsigned>(r[o]) | (static_cast<unsigned>(r[o + 1u]) << 8);
        o += 2u;
        for (unsigned k = 0u; k < ac && o + 4u <= n; ++k, o += 4u) {
          if (r[o] != 0x00u || r[o + 1u] != 0x0Fu || r[o + 2u] != 0xACu) continue;
          if (r[o + 3u] == 2u || r[o + 3u] == 6u) psk = true;
          else if (r[o + 3u] == 8u) sae = true;
          else if (r[o + 3u] == 18u) owe = true;
          else if (r[o + 3u] == 1u || r[o + 3u] == 5u || r[o + 3u] == 12u) dot1x = true;
        }
      }
    }
    i += 2u + n;
  }
  if (rsn) {
    if (psk && sae) return "wpa2/3-psk";
    if (sae) return "wpa3-sae";
    if (psk) return "wpa2-psk";
    if (owe) return "owe";
    if (dot1x) return "802.1x";
    return "rsn";
  }
  return (capability & 0x10u) ? "wep" : "open";
}

void VdevRecoveryState::reset(uint64_t now_ms) {
  last_rx_total = 0u;
  last_rx_ms = now_ms;
  last_recover_ms = 0u;
  has_recovered = false;
  recover_without_rx = 0u;
  pending_fw_fault = false;
  pending_fw_reason.clear();
}

void VdevRecoveryState::note_rx(uint64_t rx_total, uint64_t now_ms, uint32_t &dp_noack_streak) {
  if (rx_total > last_rx_total) {
    last_rx_total = rx_total;
    last_rx_ms = now_ms;
    dp_noack_streak = 0u;
    recover_without_rx = 0u;
  }
}

void VdevRecoveryState::note_suspended_interval(uint64_t duration_ms) {
  if (duration_ms == 0u) return;
  /* Exclude intentional vdev=0 burst-MCC suspension time from RX-deaf deadlines
   * without clearing pending_fw_fault or resetting recovery counters. */
  last_rx_ms += duration_ms;
  if (has_recovered && recover_without_rx >= 1u) {
    last_recover_ms += duration_ms;
  }
}

void BurstMccPolicy::on_suspend(uint64_t now_ms) {
  suspended_since_ms = now_ms;
  in_peek_window = false;
  peek_psf_sent = false;
  peek_extended = false;
}

uint64_t BurstMccPolicy::on_resume(uint64_t now_ms, bool is_peek) {
  const uint64_t dur =
      (suspended_since_ms > 0u && now_ms >= suspended_since_ms) ? (now_ms - suspended_since_ms) : 0u;
  suspended_since_ms = 0u;
  if (is_peek) {
    resume_until_ms = now_ms + kPeekWindowMs;
    in_peek_window = true;
    peek_psf_sent = false;
    peek_extended = false;
  } else {
    in_peek_window = false;
    peek_psf_sent = false;
    peek_extended = false;
  }
  return dur;
}

bool BurstMccPolicy::should_peek(uint64_t now_ms, uint32_t dp_inflight) const {
  if (suspended_since_ms == 0u || now_ms < suspended_since_ms) return false;
  const uint64_t age = now_ms - suspended_since_ms;
  return age >= kPeekIntervalMs && (dp_inflight < 64u || age >= kPeekHardMaxMs);
}

bool BurstMccPolicy::can_suspend(uint64_t now_ms) const {
  return now_ms >= resume_until_ms;
}

bool BurstMccPolicy::should_pace_bcast_tx(bool is_awdl_action, bool vdev_suspended, bool mcc_active,
                                          bool wifi_burst_now, bool awdl_data_busy,
                                          bool has_ready_peer, uint64_t now_ms) const {
  if (vdev_suspended) {
    return !awdl_data_busy && !has_ready_peer;
  }
  if (is_awdl_action && mcc_active && wifi_burst_now && !awdl_data_busy) {
    /* Guarantee at least one real discovery PSF leaves during every periodic peek
     * window; only enforce 2 Hz pacing against timestamps from actual sends. */
    if (in_peek_window && !peek_psf_sent) return false;
    if (last_psf_tx_ms > 0u && now_ms >= last_psf_tx_ms &&
        now_ms - last_psf_tx_ms < kIdlePsfPaceMs) {
      return true;
    }
  }
  return false;
}

void BurstMccPolicy::note_psf_sent(uint64_t now_ms) {
  last_psf_tx_ms = now_ms;
  if (in_peek_window) peek_psf_sent = true;
}

void BurstMccPolicy::note_peek_peer_action(uint64_t now_ms) {
  if (in_peek_window && !peek_extended && now_ms <= resume_until_ms) {
    resume_until_ms = std::max(resume_until_ms, now_ms + kPeekPeerExtendMs);
    peek_extended = true;
  }
}

void VdevRecoveryState::note_fw_fault(std::string reason) {
  pending_fw_fault = true;
  if (!reason.empty()) pending_fw_reason = std::move(reason);
}

void VdevRecoveryState::clear_pending() {
  pending_fw_fault = false;
  pending_fw_reason.clear();
}

void VdevRecoveryState::on_clean_rebuild(uint64_t now_ms, bool count_deaf_recover) {
  last_recover_ms = now_ms;
  has_recovered = true;
  pending_fw_fault = false;
  pending_fw_reason.clear();
  if (count_deaf_recover) ++recover_without_rx;
}

VdevRecoveryAction VdevRecoveryState::evaluate(uint64_t now_ms, uint32_t dp_noack_streak,
                                               bool &is_fw_fault_out,
                                               std::string &why_out) const {
  is_fw_fault_out = false;
  why_out.clear();
  const bool deaf_after_recover =
      (recover_without_rx >= 1u && has_recovered && now_ms >= last_recover_ms &&
       now_ms - last_recover_ms >= kDeafAfterRecoverMs && now_ms >= last_rx_ms &&
       now_ms - last_rx_ms >= kDeafAfterRecoverMs);
  if (deaf_after_recover) {
    why_out = "persistent RX deaf after VDEV recovery";
    return VdevRecoveryAction::FatalDeaf;
  }
  const bool deaf_transfer =
      (last_rx_total > 0u && dp_noack_streak >= kDeafNoAckStreak && now_ms >= last_rx_ms &&
       now_ms - last_rx_ms >= kDeafTransferMs);
  if (!pending_fw_fault && !deaf_transfer) return VdevRecoveryAction::None;
  const bool cooldown_ready =
      (!has_recovered || (now_ms >= last_recover_ms && now_ms - last_recover_ms >= kCooldownMs));
  if (!cooldown_ready) return VdevRecoveryAction::None;
  if (!pending_fw_fault && recover_without_rx >= 1u) {
    why_out = "rx-deaf 8s + 8x dp-noack";
    return VdevRecoveryAction::FatalDeaf;
  }
  is_fw_fault_out = pending_fw_fault;
  why_out = pending_fw_fault
                ? (pending_fw_reason.empty() ? std::string("firmware VDEV fault")
                                             : pending_fw_reason)
                : std::string("rx-deaf 8s + 8x dp-noack");
  return VdevRecoveryAction::Recover;
}

bool enqueue_rx_addba_request(QcaDpTxSession &dptx, std::span<PendingRxBaEntry> entries,
                              const Dot11AddbaReq &areq, uint64_t now_ms, const LogFn &log) {
  if (entries.empty()) return false;
  const uint64_t ba_seq = dptx.begin_rx_ba_req(areq.src, areq.tid, now_ms, log);
  const uint64_t gen = dptx.active_peer_gen(areq.src);
  if (gen == 0u || ba_seq == 0u) return false;
  PendingRxBaEntry *slot = nullptr;
  PendingRxBaEntry *oldest = &entries[0];
  for (PendingRxBaEntry &e : entries) {
    if (e.valid && e.peer == areq.src && e.tid == areq.tid) {
      slot = &e;
      break;
    }
    if (!e.valid && !slot) slot = &e;
    if (e.ts_ms < oldest->ts_ms) oldest = &e;
  }
  if (!slot) slot = oldest;
  slot->valid = true;
  slot->peer = areq.src;
  slot->bssid = areq.bssid;
  slot->token = areq.dialog_token;
  slot->tid = areq.tid;
  slot->win = std::clamp<uint16_t>(areq.buf_size ? areq.buf_size : 64u, 2u, 256u);
  slot->ssn = areq.start_seq;
  slot->amsdu = areq.amsdu_supported;
  slot->ts_ms = now_ms;
  slot->reo_done = false;
  slot->wmi_done = false;
  slot->peer_gen = gen;
  slot->ba_seq = ba_seq;
  return true;
}

uint32_t process_pending_rx_ba(PostReadyContext &ctx, QcaDpTxSession &dptx,
                               std::span<PendingRxBaEntry> entries,
                               const std::array<uint8_t, 6> &self_mac, uint64_t now_ms,
                               const std::function<void(ServeQueuedTx)> &queue_mgmt_front,
                               const LogFn &log) {
  uint32_t handled = 0u;
  for (PendingRxBaEntry &e : entries) {
    if (!e.valid) continue;
    const uint64_t act_gen = dptx.active_peer_gen(e.peer);
    const uint64_t cur_ba_seq = dptx.active_rx_ba_seq(e.peer, e.tid);
    /* Every queued RX ADDBA request must remain bound to its originating peer session and
     * per-(peer, tid) negotiation sequence; if the peer disconnected/reconnected or a newer
     * ADDBA-REQ superseded it, discard the stale negotiation immediately. */
    if (e.peer_gen == 0u || act_gen != e.peer_gen || e.ba_seq == 0u || cur_ba_seq != e.ba_seq) {
      if (log) {
        char rb[160];
        std::snprintf(rb, sizeof(rb),
                      "radio: serve: RX ADDBA cancelled (peer session changed) tok=%u tid=%u",
                      e.token, e.tid);
        log(rb);
      }
      e.valid = false;
      continue;
    }
    /* Check the 2 s negotiation deadline BEFORE attempting setup so an expired request
     * always gets declined even if credits/ring space return after the deadline. */
    const bool expired = (now_ms >= e.ts_ms && now_ms - e.ts_ms >= kRxBaTimeoutMs);
    if (expired) {
      uint8_t aresp[33] = {};
      const uint32_t rlen = build_dot11_addba_response(aresp, e.peer, self_mac, e.bssid, e.token,
                                                       kAddbaStatusDeclined, e.tid, e.win, 0u,
                                                       e.amsdu);
      if (queue_mgmt_front) {
        ServeQueuedTx rq{};
        rq.frame.assign(aresp, aresp + rlen);
        rq.enqueued_ms = now_ms;
        rq.deadline_ms = now_ms + kRxBaTimeoutMs;
        rq.require_peer = e.peer;
        rq.require_peer_gen = e.peer_gen;
        rq.require_peer_ready = false;
        rq.require_ba_tid = e.tid;
        rq.require_ba_seq = e.ba_seq;
        queue_mgmt_front(std::move(rq));
      }
      if (log) {
        char rb[176];
        std::snprintf(rb, sizeof(rb),
                      "radio: serve: RX ADDBA-RESP DECLINED (timeout) tok=%u tid=%u reo=%d wmi=%d",
                      e.token, e.tid, e.reo_done ? 1 : 0, e.wmi_done ? 1 : 0);
        log(rb);
      }
      e.valid = false;
      ++handled;
      continue;
    }
    if (dptx.ready_peer_gen(e.peer) != e.peer_gen) continue;
    if (dptx.setup_rx_ba_tid_step(ctx, e.peer, e.tid, e.win, e.ssn, e.reo_done, e.wmi_done,
                                  log)) {
      uint8_t aresp[33] = {};
      const uint32_t rlen = build_dot11_addba_response(
          aresp, e.peer, self_mac, e.bssid, e.token, 0u /* status=SUCCESS */, e.tid, e.win, 0u,
          e.amsdu);
      if (queue_mgmt_front) {
        ServeQueuedTx rq{};
        rq.frame.assign(aresp, aresp + rlen);
        rq.enqueued_ms = now_ms;
        rq.deadline_ms = e.ts_ms + kRxBaTimeoutMs;
        rq.require_peer = e.peer;
        rq.require_peer_gen = e.peer_gen;
        rq.require_peer_ready = true;
        rq.require_ba_tid = e.tid;
        rq.require_ba_seq = e.ba_seq;
        queue_mgmt_front(std::move(rq));
      }
      if (log) {
        char rb[160];
        std::snprintf(rb, sizeof(rb),
                      "radio: serve: RX ADDBA-RESP queued tok=%u tid=%u win=%u amsdu=%d ssn=%u",
                      e.token, e.tid, e.win, e.amsdu ? 1 : 0, e.ssn);
        log(rb);
      }
      e.valid = false;
      ++handled;
    }
  }
  return handled;
}

void reset_serve_queues_for_rebuild(std::span<PendingRxBaEntry> pending_rx_ba,
                                    std::deque<ServeQueuedTx> &mgmt_tx_q,
                                    std::deque<ServePendingRetry> &uc_retries,
                                    std::deque<ServeQueuedTx> &data_tx_q) {
  for (PendingRxBaEntry &e : pending_rx_ba) e.valid = false;
  mgmt_tx_q.clear();
  uc_retries.clear();
  data_tx_q.clear();
}

uint32_t drain_mgmt_tx_queue(PostReadyContext &ctx, QcaMonSession &mon, const QcaDpTxSession *dptx,
                             std::deque<ServeQueuedTx> &mgmt_tx_q, uint32_t max_send,
                             uint32_t &dropped_out, uint32_t &stale_dropped_out,
                             const LogFn &log) {
  uint32_t sent = 0u;
  const uint64_t now_ms = ctx.bus.now_ms();
  const auto &vdev_mac = mon.vdev_mac();
  const bool check_vdev_mac = !is_all_zero(vdev_mac);
  auto has_credits = [&]() -> bool { return !ctx.wmi_credits || ctx.wmi_credits() > 0u; };
  while (sent < max_send && !mgmt_tx_q.empty() && has_credits()) {
    const ServeQueuedTx &front = mgmt_tx_q.front();
    if (check_vdev_mac && front.frame.size() >= 16u &&
        std::memcmp(front.frame.data() + 10u, vdev_mac.data(), 6u) != 0) {
      mgmt_tx_q.pop_front();
      ++stale_dropped_out;
      emit(log, "radio: serve: dropped stale mgmt frame (TA != current VDEV MAC)");
      continue;
    }
    if (front.require_peer_gen != 0u) {
      const uint64_t cur_gen =
          !dptx ? 0u
                : (front.require_peer_ready ? dptx->ready_peer_gen(front.require_peer)
                                            : dptx->active_peer_gen(front.require_peer));
      if (cur_gen != front.require_peer_gen) {
        mgmt_tx_q.pop_front();
        ++stale_dropped_out;
        emit(log, "radio: serve: dropped stale RX ADDBA-RESP (peer disconnected/rebuilt)");
        continue;
      }
    }
    if (front.require_ba_seq != 0u &&
        (!dptx || dptx->active_rx_ba_seq(front.require_peer, front.require_ba_tid) !=
                      front.require_ba_seq)) {
      mgmt_tx_q.pop_front();
      ++stale_dropped_out;
      emit(log, "radio: serve: dropped superseded RX ADDBA-RESP (newer negotiation)");
      continue;
    }
    if (front.deadline_ms != 0u && now_ms >= front.deadline_ms) {
      mgmt_tx_q.pop_front();
      ++stale_dropped_out;
      emit(log, "radio: serve: dropped expired RX ADDBA-RESP (past deadline)");
      continue;
    }
    std::string terr;
    uint32_t did = 0u;
    const MgmtTxResult res = mon.submit_mgmt_tx_ex(ctx, front.frame, 0u, terr, nullptr, &did);
    if (res == MgmtTxResult::Ok) {
      mgmt_tx_q.pop_front();
      ++sent;
    } else if (res == MgmtTxResult::Busy) {
      /* MGMT TX ring full or WMI transport temporarily busy: preserve front frame for retry. */
      break;
    } else {
      mgmt_tx_q.pop_front();
      ++dropped_out;
      if (dropped_out <= 5u) emit(log, "radio: serve: tx drop: " + terr);
    }
  }
  return sent;
}

DpDrainCounters drain_dp_tx_queues(PostReadyContext &ctx, QcaDpTxSession &dptx,
                                   std::deque<ServePendingRetry> &uc_retries,
                                   std::deque<ServeQueuedTx> &data_tx_q, uint64_t now_ms,
                                   uint32_t max_burst, const LogFn &log) {
  DpDrainCounters out{};
  uint32_t dp_burst = 0u;

  while (dp_burst < max_burst && !uc_retries.empty() && uc_retries.front().due_ms <= now_ms) {
    const auto &fr = uc_retries.front().frame;
    if (fr.size() < 24u || (fr[4] & 0x01u) != 0u) break;
    std::array<uint8_t, 6> dst{};
    std::memcpy(dst.data(), fr.data() + 4u, 6u);
    if (!dptx.ready_for(dst)) break;
    ServePendingRetry pr = std::move(uc_retries.front());
    std::string derr;
    const DpSubmitResult res =
        dptx.submit_ex(ctx, pr.frame, pr.retries, pr.first_ms, now_ms, derr, log);
    if (res == DpSubmitResult::Ok) {
      uc_retries.pop_front();
      ++out.retry_sent;
      ++out.did_tx;
      ++dp_burst;
    } else if (res == DpSubmitResult::Reject) {
      uc_retries.pop_front();
      ++out.rejected;
      if (out.rejected <= 5u) emit(log, "radio: serve: dp retry rejected: " + derr);
    } else {
      ++pr.dp_busy_retries;
      const bool expired =
          (now_ms >= pr.first_ms && now_ms - pr.first_ms >= kMaxDpBusyHoldMs) ||
          pr.dp_busy_retries >= kMaxDpBusyRetries;
      if (expired) {
        uc_retries.pop_front();
        ++out.busy_dropped;
      } else {
        uc_retries.front() = std::move(pr);
        out.hold_retry = true;
        ++out.busy_holds;
        break;
      }
    }
  }

  while (dp_burst < max_burst && !data_tx_q.empty()) {
    const auto &fr = data_tx_q.front().frame;
    if (fr.size() < 24u || (fr[4] & 0x01u) != 0u) break;
    std::array<uint8_t, 6> dst{};
    std::memcpy(dst.data(), fr.data() + 4u, 6u);
    if (!dptx.ensure_peer(dst, now_ms, log)) break;
    ServeQueuedTx q = std::move(data_tx_q.front());
    std::string derr;
    const DpSubmitResult res = dptx.submit_ex(ctx, q.frame, 0u, now_ms, now_ms, derr, log);
    if (res == DpSubmitResult::Ok) {
      data_tx_q.pop_front();
      ++out.data_sent;
      ++out.did_tx;
      ++dp_burst;
    } else if (res == DpSubmitResult::Reject) {
      data_tx_q.pop_front();
      ++out.rejected;
      if (out.rejected <= 5u) emit(log, "radio: serve: dp frame rejected: " + derr);
    } else {
      ++q.dp_busy_retries;
      const bool expired =
          (q.enqueued_ms > 0u && now_ms >= q.enqueued_ms &&
           now_ms - q.enqueued_ms >= kMaxDpBusyHoldMs) ||
          q.dp_busy_retries >= kMaxDpBusyRetries;
      if (expired) {
        data_tx_q.pop_front();
        ++out.busy_dropped;
      } else {
        data_tx_q.front() = std::move(q);
        out.hold_data = true;
        ++out.busy_holds;
        break;
      }
    }
  }

  dptx.flush_doorbell(ctx);

  /* Never spill DP-eligible unicast frames into WMI_MGMT_TX when dp_burst hits max_burst. */
  if (!out.hold_retry && !uc_retries.empty() && uc_retries.front().due_ms <= now_ms) {
    const auto &fr = uc_retries.front().frame;
    if (fr.size() >= 24u && (fr[4] & 0x01u) == 0u) {
      std::array<uint8_t, 6> dst{};
      std::memcpy(dst.data(), fr.data() + 4u, 6u);
      if (dptx.ready_for(dst)) out.hold_retry = true;
    }
  }
  if (!out.hold_data && !data_tx_q.empty()) {
    const auto &fr = data_tx_q.front().frame;
    if (fr.size() >= 24u && (fr[4] & 0x01u) == 0u) {
      std::array<uint8_t, 6> dst{};
      std::memcpy(dst.data(), fr.data() + 4u, 6u);
      if (dptx.ready_for(dst)) out.hold_data = true;
    }
  }
  return out;
}

ServeWaitDecision decide_serve_wait(uint32_t poll_work, uint32_t tx_reqs, uint32_t did_tx,
                                    bool has_immediate_queue_work, bool has_pending_inflight,
                                    uint64_t next_retry_due_ms, uint64_t now_ms,
                                    uint32_t &idle_spins) {
  if (poll_work > 0u || tx_reqs > 0u || did_tx > 0u) {
    idle_spins = 0u;
    return {ServeWaitKind::None, 0u};
  }
  ++idle_spins;
  const bool retry_due_now = (next_retry_due_ms > 0u && next_retry_due_ms <= now_ms);
  if (!has_immediate_queue_work && !has_pending_inflight && !retry_due_now) {
    /* Either fully idle or only waiting on a future retry deadline: sleep bounded 1 ms. */
    return {ServeWaitKind::TimedWait, 1u};
  }
  if (idle_spins < kBriefIdleSpins) {
    return {ServeWaitKind::BriefYield, 0u};
  }
  return {ServeWaitKind::TimedWait, 1u};
}

void attach_sta_dptx_callbacks(QcaDpTxSession &dptx, std::unique_ptr<QcaStation> &qca_sta) {
  dptx.set_htt_fallback_cb([&qca_sta](std::span<const uint8_t> body) {
    if (qca_sta) qca_sta->on_htt_event(body);
  });
  dptx.set_sta_tx_done_cb([&qca_sta](bool acked, uint32_t reason, uint32_t rate_stats) {
    if (qca_sta) qca_sta->on_tx_done(acked, reason, rate_stats);
  });
}

void detach_sta_dptx_callbacks(QcaDpTxSession &dptx, std::unique_ptr<QcaStation> &qca_sta) {
  dptx.set_htt_fallback_cb({});
  dptx.set_sta_tx_done_cb({});
  qca_sta.reset();
}

bool start_concurrent_sta_session(PostReadyContext &ctx, QcaDpTxSession &dptx,
                                  const std::string &sta_config_path,
                                  std::unique_ptr<QcaStation> &qca_sta,
                                  std::unique_ptr<::WifiStation> &wifi_sta,
                                  ::StaConfig &loaded_cfg_out, bool &fw_crashed_out,
                                  const LogFn &log) {
  fw_crashed_out = false;
  StaConfig sta_cfg{};
  sta_cfg.max_width = 160u; /* WCN7850 supports 5 GHz 160 MHz unless sta.conf caps width */
  std::string cfg_err;
  const bool loaded = sta_cfg.load(sta_config_path, cfg_err);
  /* The file holds the Wi-Fi password: remove immediately once read. */
  DeleteFileA(sta_config_path.c_str());
  if (!loaded) {
    emit(log, "radio: station config: " + cfg_err);
    emit(log, "radio: event: wifi failed");
    detach_sta_dptx_callbacks(dptx, qca_sta);
    return false;
  }
  if (!qca_sta) return false;
  sta_cfg.block_ack = true;
  /* Default the STA air MAC to the card's factory MAC (distinct from AWDL's locally
   * administered self_mac) so the AP and WCN7850 MAC filter never see OpenVPN's 00:FF TAP MAC. */
  if (!sta_cfg.has_mac) {
    std::memcpy(sta_cfg.mac, ctx.hw_mac.data(), 6u);
    sta_cfg.has_mac = true;
  }
  auto sta_log = [log](const std::string &line) { emit(log, "radio: " + line); };
  wifi_sta = std::make_unique<WifiStation>(*qca_sta, sta_log);
  if (!wifi_sta->start(sta_cfg, cfg_err)) {
    emit(log, "radio: station: " + cfg_err);
    emit(log, "radio: event: wifi failed");
    wifi_sta.reset();
    detach_sta_dptx_callbacks(dptx, qca_sta);
    fw_crashed_out = ctx.is_fw_crashed && ctx.is_fw_crashed();
    return false;
  }
  loaded_cfg_out = std::move(sta_cfg);
  return true;
}

bool run_pipe_daemon(PostReadyContext &ctx, const PipeDaemonConfig &cfg,
                     std::atomic<bool> &stop_flag, std::string &error, const LogFn &log) {
  if (channel_to_freq_mhz(cfg.channel) == 0u) {
    error = "unsupported initial channel " + std::to_string(cfg.channel);
    return false;
  }

  const bool use_sta_tdls = cfg.vdev_sta_tdls;
  const bool use_ndi = cfg.vdev_ndi;
  const MonVdevType vtype = use_sta_tdls ? MonVdevType::Sta
                                         : (use_ndi ? MonVdevType::Ndi
                                                    : (cfg.vdev_ibss ? MonVdevType::Ibss
                                                                     : MonVdevType::Ap));
  /* Bring up WCN7850 RXDMA + vdev BEFORE creating/accepting pipe clients,
   * so RADIO_LINK_HELLO accurately reflects the ready radio channel.
   * For STA+TDLS / NDI, keep standard station RX filter (en_rxmon=false) so FP Action
   * (ADDBA-RESP) stays in FW and FP Data goes through REO instead of monitor rxdma_err_dst. */
  QcaMonSession mon;
  const bool use_rxmon = !(use_sta_tdls || use_ndi);
  if (!mon.setup_rx_datapath(ctx, false, use_rxmon, error, log)) return false;

  std::array<uint8_t, 6> self_mac = ctx.hw_mac;
  self_mac[0] |= 0x02u; /* locally administered AWDL address */
  const uint32_t awdl_bcn_tu = cfg.sta_config_path.empty() ? 30000u : 100u;
  if (!mon.setup_vdev(ctx, cfg.channel, vtype,
                      self_mac, kAwdlBssid, true /* DBS request */, false /* promisc */,
                      false /* mnt_filter */, true /* vif_offload */,
                      vtype == MonVdevType::Ap /* bcn_tmpl */,
                      error, log, (cfg.dp_tx && cfg.dp_raw) ? 0u : 1u,
                      cfg.dp_tx && cfg.dp_vht80, cfg.dp_tx && cfg.dp_ba_mode,
                      cfg.dp_tx && cfg.dp_wmm_aggr, use_sta_tdls, awdl_bcn_tu)) {
    mon.teardown(ctx, log);
    return false;
  }
  if (cfg.mgmt_rate_mbps != 0u) {
    mon.set_mgmt_rate(ctx, cfg.mgmt_rate_mbps, log);
  }

  QcaDpTxSession dptx;
  bool dp_tx_on = false;
  if (cfg.dp_tx) {
    std::string derr;
    DpTxConfig dcfg{};
    dcfg.raw_encap = cfg.dp_raw;
    dcfg.encrypt_open = cfg.dp_encrypt_open;
    dcfg.force_11a = cfg.dp_11a;
    dcfg.force_qos = cfg.dp_qos;
    dcfg.send_addba = cfg.dp_addba;
    /* Do NOT send WMI_PEER_AMPDU=1: FW enables A-MPDU by default, and on WCN7850
     * (WMI_TLV_SERVICE_TX_PER_PEER_AMPDU_SIZE) passing 1 clamps A-MPDU to 1 MPDU! */
    dcfg.peer_ampdu = false;
    dcfg.use_vht80 = cfg.dp_vht80;
    dcfg.peer_type = use_sta_tdls ? 2u : (use_ndi ? 4u : 0u);
    if (dptx.init(ctx, 0u, 0u, dcfg, derr, log)) {
      dp_tx_on = true;
    } else {
      emit(log, "radio: serve: dp_tx init failed (falling back to MGMT_TX): " + derr);
    }
  }

  /* Concurrent Wi-Fi station (vdev_id = 1): allocate its 1-peer REO queue descriptor DMA
   * BEFORE ctx.dma.trim_unused() releases excess AWE pages back to Windows. */
  std::unique_ptr<QcaStation> qca_sta;
  if (dp_tx_on && !cfg.sta_config_path.empty()) {
    qca_sta = std::make_unique<QcaStation>(ctx, mon, dptx, log);
    std::string serr;
    if (!qca_sta->init(serr)) {
      emit(log, "radio: station: QcaStation init failed: " + serr);
      emit(log, "radio: event: wifi failed");
      qca_sta.reset();
    }
  }

  struct ScanState {
    bool active = false;
    bool background = false;
    bool completed = false;
    bool failed = false;
    uint32_t scan_id = 0xA100u;
    uint32_t req_id = 1u;
    uint64_t started_ms = 0;
  } scan_st;
  struct HeldScan {
    bool waiting = false;
    bool background = false;
    std::vector<uint8_t> ssid;
    uint64_t asked_us = 0;
  } held_scan;
  std::map<std::string, BssSeen> bss_map;

  mon.set_wmi_event_cb([&](uint32_t id, std::span<const uint8_t> body) {
    if (dp_tx_on) dptx.on_wmi_event(id, body, log);
    if (qca_sta) qca_sta->on_wmi_event(id, body);
    if (id == kWmiEvScan) {
      WmiScanEvent sev{};
      if (parse_wmi_scan_event(body, sev) && scan_st.active && sev.scan_id == scan_st.scan_id) {
        if ((sev.event_type & (1u << 1)) != 0u || (sev.event_type & (1u << 4)) != 0u) {
          scan_st.completed = true;
        } else if ((sev.event_type & (1u << 6)) != 0u) {
          scan_st.failed = true;
          scan_st.completed = true;
        }
      }
    }
  });
  if (dp_tx_on && qca_sta) {
    attach_sta_dptx_callbacks(dptx, qca_sta);
  }

  /* All firmware, CE, DP, RX, DP-TX, and STA DMA rings are permanently allocated by this point;
   * return every unused AWE page back to Windows before entering the steady-state serve loop. */
  if (const size_t trimmed = ctx.dma.trim_unused(); trimmed > 0u) {
    emit(log, "radio: dma pool trimmed: released " + std::to_string(trimmed) + " pages (" +
                  std::to_string((trimmed * 4u) / 1024u) + " MiB)");
  }

  std::atomic<bool> loop_done{false};
  auto stopping = [&]() -> bool { return stop_flag.load() || loop_done.load(); };

  std::unique_ptr<WifiStation> wifi_sta;
  WifiStation::State published_wifi = WifiStation::State::Idle;
  uint64_t wifi_running_since_us = 0u;
  std::mutex tap_tx_mu;
  std::condition_variable tap_tx_space_cv;
  std::deque<std::vector<uint8_t>> tap_tx_q;
  std::vector<std::vector<uint8_t>> tap_tx_free;
  HANDLE tap_tx_ev = CreateEventW(nullptr, FALSE, FALSE, nullptr);
  std::thread tap_thread;

  if (!cfg.sta_config_path.empty()) {
    StaConfig sta_cfg{};
    bool sta_fw_crashed = false;
    if (!start_concurrent_sta_session(ctx, dptx, cfg.sta_config_path, qca_sta, wifi_sta,
                                      sta_cfg, sta_fw_crashed, log)) {
      if (sta_fw_crashed) {
        if (tap_tx_ev) CloseHandle(tap_tx_ev);
        error = "firmware crashed during station start" + ctx.diag_suffix();
        return false;
      }
    } else {
      char smsg[192];
      std::snprintf(smsg, sizeof(smsg),
                    "radio: station: joining \"%s\" on ch=%u beside AWDL ch=%u (%s)",
                    sta_cfg.ssid.c_str(), sta_cfg.channel, cfg.channel,
                    sta_cfg.channel <= 14u ? "DBS 2.4G+5G"
                                           : (sta_cfg.channel == cfg.channel ? "same-channel"
                                                                             : "MCC 5G+5G"));
      emit(log, smsg);
      WifiStation *sta_ptr = wifi_sta.get();
      tap_thread = std::thread([&, sta_ptr]() {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        std::vector<uint8_t> eth;
        eth.reserve(2048u);
        while (!stopping()) {
          {
            std::unique_lock<std::mutex> lk(tap_tx_mu);
            if (tap_tx_q.size() >= 512u) {
              /* Apply clean backpressure to tap-windows6 without dropping into
               * _tx_wait overflow or paying 15.6 ms Windows Sleep(1) stalls. */
              tap_tx_space_cv.wait_for(lk, std::chrono::milliseconds(2),
                                       [&]() { return stopping() || tap_tx_q.size() < 384u; });
              if (tap_tx_q.size() >= 512u) continue;
            }
          }
          if (!sta_ptr->tap().read(eth, 100u)) {
            Sleep(5u);
            continue;
          }
          if (!eth.empty()) {
            bool was_empty = false;
            {
              std::lock_guard<std::mutex> lk(tap_tx_mu);
              was_empty = tap_tx_q.empty();
              if (tap_tx_q.size() < 2048u) {
                tap_tx_q.push_back(std::move(eth));
                if (!tap_tx_free.empty()) {
                  eth = std::move(tap_tx_free.back());
                  tap_tx_free.pop_back();
                } else {
                  eth = std::vector<uint8_t>();
                  eth.reserve(2048u);
                }
              } else {
                eth.clear();
              }
            }
            if (was_empty && tap_tx_ev) SetEvent(tap_tx_ev);
          }
        }
      });
    }
  }

  PipeServer pipe(cfg.pipe_name, stopping, true /* enable_shm */);
  if (!pipe.valid()) {
    error = "cannot create pipe " + cfg.pipe_name + " (gle=" + std::to_string(GetLastError()) + ")";
    loop_done.store(true);
    tap_tx_space_cv.notify_all();
    if (tap_thread.joinable()) tap_thread.join();
    if (tap_tx_ev) CloseHandle(tap_tx_ev);
    if (wifi_sta) wifi_sta->stop();
    wifi_sta.reset();
    detach_sta_dptx_callbacks(dptx, qca_sta);
    if (dp_tx_on) dptx.teardown(ctx, log);
    mon.teardown(ctx, log);
    return false;
  }

  std::mutex inbox_mu;
  std::deque<PipeReq> inbox;
  std::atomic<uint16_t> cur_channel{cfg.channel};
  std::atomic<bool> client_connected{false};

  std::thread reader([&]() {
    std::vector<uint8_t> payload;
    while (!stopping() && pipe.wait_for_client()) {
      const uint16_t ch = cur_channel.load();
      const uint8_t width_mhz = (ch > 14u && cfg.dp_tx && cfg.dp_vht80) ? 80u : 20u;
      radio_link_hello hello{RADIO_LINK_VERSION, static_cast<uint8_t>(ch), width_mhz,
                             {pipe.shm_cap_flag(), 0u}};
      if (!pipe.send_hello(hello)) {
        pipe.drop_client();
        continue;
      }
      client_connected.store(true);
      emit(log, std::string("radio: client connected (shm=") +
                    std::to_string(pipe.shm_cap_flag()) + ")");
      emit(log, "radio: serve: client connected on " + cfg.pipe_name +
                    " (ch=" + std::to_string(ch) + " width=" + std::to_string(width_mhz) +
                    " shm=" + std::to_string(pipe.shm_cap_flag()) + ")");
      radio_link_header hdr{};
      while (!stopping() && pipe.read_exact(&hdr, sizeof(hdr))) {
        if (hdr.length > RADIO_LINK_MAX_PAYLOAD) {
          emit(log, "radio: serve: dropping client after oversized payload");
          break;
        }
        payload.resize(hdr.length);
        if (hdr.length > 0u && !pipe.read_exact(payload.data(), hdr.length)) break;
        std::lock_guard<std::mutex> lk(inbox_mu);
        if (inbox.size() < 1024u) {
          inbox.push_back({hdr.type, std::move(payload)});
          payload = std::vector<uint8_t>();
        }
      }
      client_connected.store(false);
      {
        std::lock_guard<std::mutex> lk(inbox_mu);
        inbox.push_back({RADIO_LINK_SET_BSSID_FILTER, std::vector<uint8_t>(6u, 0u)});
      }
      emit(log, "radio: client gone");
      pipe.drop_client();
    }
  });

  emit(log, std::string("radio: serve: listening on ") + cfg.pipe_name + " (ch=" +
                std::to_string(cfg.channel) + ", profile=" +
                (use_sta_tdls ? "sta+tdls+offload"
                              : (use_ndi ? "ndi+offload"
                                         : (cfg.vdev_ibss ? "ibss+offload" : "ap+offload+bcntmpl"))) +
                (cfg.tx_params_data ? "+txp" : "") +
                (cfg.sw_retry_data ? "+rt" : "") +
                (cfg.mgmt_rate_mbps ? "+r" + std::to_string(cfg.mgmt_rate_mbps) : "") +
                "+d" + std::to_string(std::clamp<uint32_t>(cfg.data_inflight, 1u, 48u)) +
                (dp_tx_on ? "+dptx" : "") +
                (dp_tx_on && cfg.dp_raw ? "+raw" : "") +
                (dp_tx_on && cfg.dp_encrypt_open ? "+open" : "") +
                (dp_tx_on && cfg.dp_11a ? "+11a" : "") +
                (dp_tx_on && cfg.dp_qos ? "+qos" : "") +
                (dp_tx_on && cfg.dp_addba ? "+addba" : "") +
                (dp_tx_on && cfg.dp_host_addba ? "+haddba" : "") +
                (dp_tx_on && cfg.dp_ba_mode ? "+bamode" : "") +
                (dp_tx_on && cfg.dp_vht80 ? "+vht80" : "") +
                (dp_tx_on && cfg.dp_wmm_aggr ? "+wmmaggr" : "") +
                (dp_tx_on && cfg.dp_rx_addba ? "+rxaddba" : "") + ")");
  if (!cfg.country.empty()) {
    emit(log, "radio: event: country " + cfg.country);
  }
  emit(log, "radio: event: channel " + std::to_string(cfg.channel) + " active");
  emit(log, "radio: ready on channel " + std::to_string(cfg.channel) + ", waiting for a client");

  bool have_filter = false;
  std::array<uint8_t, 6> bssid_filter{};
  uint64_t rx_fwd = 0, rx_drop_filt = 0, rx_data_fwd = 0, rx_to_us = 0, tx_sub = 0,
           tx_data_sub = 0, tx_ok = 0, tx_fail = 0, tx_noack = 0, tx_drop = 0, tx_qdrop = 0,
           tx_retry = 0, tx_retry_ok = 0, tx_gaveup = 0, last_data_ms = 0, dp_busy_holds_win = 0;
  uint32_t logged_rx_data = 0, logged_tx_data = 0, logged_filt = 0, logged_noack = 0,
           logged_rx_ba = 0;
  std::array<PendingRxBaEntry, 8> pending_rx_ba{};

  struct InflightUc {
    uint32_t desc_id = 0;
    uint8_t retries = 0;
    bool valid = false;
    uint64_t first_ms = 0;
    TxSendParams txp{};
    bool has_txp = false;
    std::vector<uint8_t> frame;
  };
  struct DataSlot {
    uint32_t desc_id = 0;
    uint64_t ts_ms = 0;
    bool busy = false;
  };
  std::array<InflightUc, QcaMonSession::kMgmtSlots> uc_inflight{};
  std::array<DataSlot, QcaMonSession::kMgmtSlots> data_slots{};
  std::deque<ServeQueuedTx> mgmt_tx_q;
  std::deque<ServeQueuedTx> data_tx_q;
  std::deque<ServePendingRetry> uc_retries;
  const uint32_t max_data_inflight = std::clamp<uint32_t>(cfg.data_inflight, 1u, 48u);
  constexpr size_t kMaxMgmtTxQueue = 64u;
  const size_t max_data_tx_q = dp_tx_on ? 2048u : 128u;
  constexpr uint64_t kDataSlotStaleMs = 500u;
  constexpr uint8_t kMaxUcRetries = 8u;
  constexpr uint64_t kUcRetryDelayMs = 20u;
  constexpr uint64_t kUcRetryWindowMs = 2000u;

  auto wmi_credits = [&]() -> uint32_t {
    return ctx.wmi_credits ? ctx.wmi_credits() : 1u;
  };
  auto count_data_inflight = [&](uint64_t now_ms) -> uint32_t {
    uint32_t n = 0u;
    for (DataSlot &ds : data_slots) {
      if (!ds.busy) continue;
      if (now_ms > ds.ts_ms && now_ms - ds.ts_ms >= kDataSlotStaleMs) {
        ds.busy = false;
        continue;
      }
      ++n;
    }
    return n;
  };

  mon.set_tx_done_cb([&](uint32_t desc_id, int32_t status, uint32_t /*rssi*/) {
    const uint32_t slot = desc_id % QcaMonSession::kMgmtSlots;
    if (data_slots[slot].busy && data_slots[slot].desc_id == desc_id) {
      data_slots[slot].busy = false;
    }
    InflightUc &uc = uc_inflight[slot];
    const bool ours = uc.valid && uc.desc_id == desc_id;
    if (status == 0) {
      ++tx_ok;
      if (ours && uc.retries > 0u) ++tx_retry_ok;
    } else if (status == 3) {
      ++tx_noack;
      if (ours) {
        const uint64_t now_ms = ctx.bus.now_ms();
        if (log && logged_noack < 12u) {
          ++logged_noack;
          char nb[64];
          std::snprintf(nb, sizeof(nb), "  tx-noack r=%u/%u: ", uc.retries, kMaxUcRetries);
          log(std::string(nb) + describe_awdl_data_frame(uc.frame));
        }
        if (cfg.sw_retry_data && uc.retries < kMaxUcRetries &&
            now_ms - uc.first_ms < kUcRetryWindowMs && uc_retries.size() < 512u) {
          ServePendingRetry pr{};
          pr.due_ms = now_ms + kUcRetryDelayMs;
          pr.first_ms = uc.first_ms;
          pr.retries = static_cast<uint8_t>(uc.retries + 1u);
          pr.txp = uc.txp;
          pr.has_txp = uc.has_txp;
          pr.frame = std::move(uc.frame);
          pr.frame[1] |= 0x08u; /* IEEE80211_FC1_RETRY; keeps same seq_ctrl */
          uc_retries.push_back(std::move(pr));
        } else if (cfg.sw_retry_data) {
          ++tx_gaveup;
        }
      }
    } else {
      ++tx_fail;
    }
    if (ours) uc.valid = false;
  });

  auto on_frame = [&](const RxFrame &rf) {
    if (rf.dot11.size() < 24u) return;
    if (rf.source == RxFrameSource::WmiMgmt) {
      record_bss_from_mgmt(bss_map, rf, ctx.bus.now_ms());
    }
    if (wifi_sta && qca_sta && qca_sta->active()) {
      ::RxFrame sta_rx{};
      if (qca_sta->prepare_rx(rf, sta_rx) && wifi_sta->owns(sta_rx)) {
        wifi_sta->on_frame(sta_rx);
        /* Do not flood awdld's pipe with infrastructure Wi-Fi traffic unless AWDL BSSID. */
        if (std::memcmp(rf.dot11.data() + 16u, kAwdlBssid.data(), 6u) != 0) return;
      }
    }
    if (!client_connected.load()) return;
    if (log && logged_rx_ba < 32u) {
      const std::string ba = describe_ba_frame(rf.dot11);
      if (!ba.empty()) {
        ++logged_rx_ba;
        const char *src_tag =
            rf.source == RxFrameSource::WmiMgmt
                ? "wmi"
                : (rf.source == RxFrameSource::RxdmaErr
                       ? "rxdma"
                       : (rf.source == RxFrameSource::WbmRel ? "wbm" : "reo"));
        log(std::string("  rx-ba[") + src_tag + "]: " + ba);
      }
    }
    if (cfg.dp_rx_addba && dp_tx_on) {
      Dot11AddbaReq areq{};
      if (parse_dot11_addba_request(rf.dot11, areq) && areq.dst == self_mac && areq.tid < 16u) {
        enqueue_rx_addba_request(dptx, pending_rx_ba, areq, ctx.bus.now_ms(), log);
      }
    }
    if (have_filter) {
      const bool bssid_match =
          std::memcmp(rf.dot11.data() + 16u, bssid_filter.data(), 6u) == 0;
      const bool to_us = std::memcmp(rf.dot11.data() + 4u, self_mac.data(), 6u) == 0;
      if (!bssid_match && !to_us) {
        ++rx_drop_filt;
        const bool is_bcn = (rf.dot11[0] & 0xFCu) == 0x80u;
        if (!is_bcn && log && logged_filt < 5u) {
          ++logged_filt;
          log("  rx-filt: " + describe_awdl_data_frame(rf.dot11));
        }
        return;
      }
    }
    const bool is_data = ((rf.dot11[0] >> 2) & 0x03u) == 2u;
    if (is_data && log && rf.dot11.size() >= 24u + 16u + 40u + 20u) {
      /* Log TCP SYN-ACK window scale option so we know peer's effective rwnd. */
      const size_t hlen = ((rf.dot11[0] & 0x80u) ? 26u : 24u) + 16u; /* dot11 + AWDL LLC/SNAP(8) + hdr(8) */
      if (rf.dot11.size() >= hlen + 60u && rf.dot11[hlen - 2u] == 0x86u &&
          rf.dot11[hlen - 1u] == 0xDDu && rf.dot11[hlen + 6u] == 6u) {
        const uint8_t *tcp = rf.dot11.data() + hlen + 40u;
        if ((tcp[13] & 0x12u) == 0x12u) {
          const size_t opt_end = (static_cast<size_t>(tcp[12] >> 4) * 4u);
          int ws = -1;
          for (size_t k = 20u; k < opt_end && hlen + 40u + k < rf.dot11.size();) {
            const uint8_t kind = tcp[k];
            if (kind == 0u) break;
            if (kind == 1u) { ++k; continue; }
            if (k + 1u >= opt_end || hlen + 40u + k + 1u >= rf.dot11.size()) break;
            const uint8_t olen = tcp[k + 1u];
            if (olen < 2u || k + olen > opt_end || hlen + 40u + k + olen > rf.dot11.size()) break;
            if (kind == 3u && olen == 3u) ws = (std::min)(static_cast<int>(tcp[k + 2u]), 14);
            k += olen;
          }
          char wb[96];
          const uint16_t win = static_cast<uint16_t>((tcp[14] << 8) | tcp[15]);
          const uint32_t max_rwnd = (ws >= 0 && ws <= 14) ? (65535u << ws) : win;
          std::snprintf(wb, sizeof(wb), "  rx-synack: win=%u ws=%d (max_rwnd=%u)",
                        win, ws, max_rwnd);
          log(wb);
        }
      }
    }
    if (is_data && log && logged_rx_data < 40u) {
      ++logged_rx_data;
      log(std::string("  rx-data[") +
          (rf.source == RxFrameSource::RxdmaErr
               ? "rxdma"
               : (rf.source == RxFrameSource::WbmRel ? "wbm" : "reo")) +
          "]: " + describe_awdl_data_frame(rf.dot11));
    }
    const uint16_t freq = rf.freq_mhz ? rf.freq_mhz : mon.current_freq();
    const uint8_t rate_500k = (freq < 3000u) ? 12u : 48u;
    const uint16_t ch_flags = (freq < 3000u) ? 0x00C0u : 0x0140u;
    const uint8_t rt[16] = {
        0u, 0u, 16u, 0u,
        0x2Cu, 0u, 0u, 0u, /* RATE(2) | CHANNEL(3) | DBM_ANTSIGNAL(5) */
        rate_500k, 0u,
        static_cast<uint8_t>(freq & 0xFFu), static_cast<uint8_t>(freq >> 8),
        static_cast<uint8_t>(ch_flags & 0xFFu), static_cast<uint8_t>(ch_flags >> 8),
        static_cast<uint8_t>(rf.rssi_dbm), 0u,
    };
    if (pipe.queue_rx({rt, sizeof(rt)}, rf.dot11)) {
      ++rx_fwd;
      if (std::memcmp(rf.dot11.data() + 4u, self_mac.data(), 6u) == 0) ++rx_to_us;
      if (((rf.dot11[0] >> 2) & 0x03u) == 2u) {
        ++rx_data_fwd;
        if ((rf.dot11[4] & 0x01u) == 0u) last_data_ms = ctx.bus.now_ms();
      }
    }
  };

  const uint64_t t_start = ctx.bus.now_ms();
  uint64_t t_log = t_start;
  uint64_t t_stop_check = t_start;
  uint64_t t_fw_check = t_start;
  VdevRecoveryState recovery{};
  recovery.reset(t_start);
  uint32_t dp_noack_streak = 0;
  uint32_t idle_spins = 0;
  bool dp_stuck_warned = false;
  bool mgmt_stuck_warned = false;
  const uint64_t limit_ms = static_cast<uint64_t>(cfg.run_seconds) * 1000ull;

  auto rebuild_vdev = [&](const std::array<uint8_t, 6> &mac, const char *why,
                          std::string &rerr) -> bool {
    reset_serve_queues_for_rebuild(pending_rx_ba, mgmt_tx_q, uc_retries, data_tx_q);
    for (InflightUc &uc : uc_inflight) uc.valid = false;
    dp_noack_streak = 0u;
    dp_stuck_warned = false;
    if (dp_tx_on && !dptx.reset_peer(ctx, why, log, [&]() { mon.poll(ctx, {}, log); })) {
      rerr = "DP TX peers or inflight DMA slots did not drain cleanly (infl=" +
             std::to_string(dptx.stats().inflight) + "); hardware reset required";
      return false;
    }
    mon.teardown(ctx, log);
    uc_retries.clear();
    mon.clear_vdev_fault();
    if (!mon.setup_vdev(ctx, cur_channel.load(), vtype, mac, kAwdlBssid,
                        false /* DBS already configured */, false /* promisc */,
                        false /* mnt_filter */, true /* vif_offload */,
                        vtype == MonVdevType::Ap /* bcn_tmpl */, rerr, log,
                        (cfg.dp_tx && cfg.dp_raw) ? 0u : 1u, cfg.dp_tx && cfg.dp_vht80,
                        cfg.dp_tx && cfg.dp_ba_mode, cfg.dp_tx && cfg.dp_wmm_aggr,
                        use_sta_tdls, awdl_bcn_tu)) {
      return false;
    }
    if (cfg.mgmt_rate_mbps != 0u) {
      mon.set_mgmt_rate(ctx, cfg.mgmt_rate_mbps, log);
    }
    return true;
  };
  bool ok = true;
  uint64_t last_active_ms = 0u;
  uint64_t prev_awdl_rx_cnt = 0u;
  uint64_t prev_awdl_act_cnt = 0u;
  uint64_t last_awdl_peer_rx_ms = 0u;
  uint64_t last_awdl_tx_data_ms = 0u;
  uint64_t sta_burst_sample_ms = 0u;
  uint64_t sta_burst_prev_bytes = 0u;
  uint64_t sta_burst_until_ms = 0u;
  uint32_t sta_heavy_burst_ticks = 0u;
  BurstMccPolicy burst_mcc{};
  bool vdev_suspend_disabled = false;
  uint64_t tx_psf_paced = 0u;
  auto ensure_awdl_resumed = [&](const char *why, bool is_peek = false) {
    if (!mon.vdev_suspended()) return;
    if (dp_tx_on) {
      dptx.set_doorbell_coalesce(false);
      dptx.flush_doorbell(ctx, true);
    }
    const bool resumed = mon.resume_vdev(ctx, on_frame, log);
    const uint64_t now_res = ctx.bus.now_ms();
    const uint64_t susp_dur = burst_mcc.on_resume(now_res, is_peek);
    recovery.note_suspended_interval(susp_dur);
    if (resumed) {
      if (qca_sta) qca_sta->reapply_mcc_policy();
    } else {
      emit(log, std::string("radio: serve: vdev=0 resume failed (") + why +
                    "); disabling burst MCC suspend and rebuilding VDEV");
      vdev_suspend_disabled = true;
      std::string rerr;
      if (rebuild_vdev(self_mac, "resume-fallback", rerr)) {
        if (qca_sta) qca_sta->reapply_mcc_policy();
      }
    }
  };
  std::vector<std::vector<uint8_t>> local_tap;
  local_tap.reserve(256u);
  HANDLE hi_res_timer = CreateWaitableTimerExW(
      nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
  auto sleep_1ms = [&]() {
    if (hi_res_timer) {
      LARGE_INTEGER due{};
      due.QuadPart = -10000LL; /* 1 ms relative */
      if (SetWaitableTimer(hi_res_timer, &due, 0, nullptr, nullptr, FALSE)) {
        WaitForSingleObject(hi_res_timer, 5u);
        return;
      }
    }
    ctx.bus.sleep_ms(1u);
  };

  auto start_fw_scan = [&](const std::vector<uint8_t> &ssid, bool background) {
    if (scan_st.active) return;
    ensure_awdl_resumed("scan");
    const uint64_t now_ms = ctx.bus.now_ms();
    if (background && last_data_ms > 0u && now_ms >= last_data_ms && now_ms - last_data_ms < 15000u) {
      emit(log, "radio: scan: yielded to active AirDrop traffic");
      emit(log, "radio: event: scan-interrupted air-drop");
      return;
    }
    scan_st.scan_id = 0xA100u + ((scan_st.scan_id + 1u) & 0xFFu);
    ++scan_st.req_id;
    bss_map.clear();
    uint8_t sbuf[512] = {};
    const uint32_t slen = build_wmi_start_scan(
        sbuf, sizeof(sbuf), 0u, scan_st.scan_id, scan_st.req_id,
        std::span<const uint16_t>(kAllScanFreqsMhz,
                                  sizeof(kAllScanFreqsMhz) / sizeof(kAllScanFreqsMhz[0])),
        ssid, 110u /* active ms */, 130u /* passive ms */);
    if (slen == 0u || !ctx.send_wmi(kWmiCmdStartScan, sbuf, slen, "START_SCAN(multi)")) {
      emit(log, "radio: scan: WMI_START_SCAN send failed");
      emit(log, "radio: event: scan-interrupted retune");
      return;
    }
    scan_st.active = true;
    scan_st.background = background;
    scan_st.completed = false;
    scan_st.failed = false;
    scan_st.started_ms = now_ms;
    emit(log, "radio: event: scan-started");
  };

  auto finish_fw_scan = [&]() {
    if (!scan_st.active) return;
    const bool failed = scan_st.failed;
    const uint64_t started_ms = scan_st.started_ms;
    scan_st.active = false;
    scan_st.completed = false;
    scan_st.failed = false;
    if (failed) {
      emit(log, "radio: scan: firmware reported scan start failed");
      emit(log, "radio: event: scan-interrupted retune");
      return;
    }
    uint32_t count = 0u;
    for (const auto &[bssid, b] : bss_map) {
      if (b.seen_ms < started_ms || b.ssid.empty() || b.channel == 0u) continue;
      char line[256];
      std::snprintf(line, sizeof(line), "radio: event: bss %s %u %d %s %s",
                    bssid.c_str(), b.channel, static_cast<int>(b.dbm),
                    b.security.c_str(), bytes_to_hex(b.ssid).c_str());
      emit(log, line);
      ++count;
    }
    emit(log, "radio: event: scan-done " + std::to_string(count));
  };

  while (!stop_flag.load()) {
    const uint64_t now_loop = ctx.bus.now_ms();
    if (cfg.run_seconds > 0u && now_loop - t_start >= limit_ms) break;
    if (!cfg.stop_file.empty() && now_loop - t_stop_check >= 20u) {
      t_stop_check = now_loop;
      if (GetFileAttributesA(cfg.stop_file.c_str()) != INVALID_FILE_ATTRIBUTES) {
        emit(log, "radio: serve: stop-file detected, shutting down cleanly");
        break;
      }
    }
    if (now_loop - t_fw_check >= 100u) {
      t_fw_check = now_loop;
      if (ctx.is_fw_crashed()) {
        error = "firmware crashed in serve loop" + ctx.diag_suffix();
        ok = false;
        break;
      }
    }

    /* Drain WinDropService stdin commands ("rejoin", "scan [hex]", "scan-bg [hex]"). */
    if (cfg.stdin_cmds) {
      StdinCommand sc{};
      while (cfg.stdin_cmds->pop(sc)) {
        if (sc.kind == StdinCommand::Kind::Rejoin) {
          if (wifi_sta) {
            emit(log, "radio: event: wifi-stall");
            wifi_sta->rejoin("the gateway stopped answering");
          }
        } else if (sc.kind == StdinCommand::Kind::Scan || sc.kind == StdinCommand::Kind::ScanBg) {
          if (!held_scan.waiting) held_scan.asked_us = now_us();
          held_scan.waiting = true;
          held_scan.background = (sc.kind == StdinCommand::Kind::ScanBg);
          held_scan.ssid = std::move(sc.ssid);
        }
      }
    }
    if (held_scan.waiting && !scan_st.active) {
      const bool sta_joining =
          wifi_sta && (wifi_sta->state() == WifiStation::State::Listening ||
                       wifi_sta->state() == WifiStation::State::Authenticating ||
                       wifi_sta->state() == WifiStation::State::Associating ||
                       wifi_sta->state() == WifiStation::State::Handshake);
      const bool sta_running = wifi_sta && wifi_sta->state() == WifiStation::State::Running;
      const uint64_t t_us = now_us();
      const uint64_t run_us =
          (sta_running && wifi_running_since_us > 0u && t_us >= wifi_running_since_us)
              ? (t_us - wifi_running_since_us)
              : 0u;
      const uint64_t idle_us = (last_data_ms > 0u && now_loop >= last_data_ms)
                                   ? (now_loop - last_data_ms) * 1000ull
                                   : UINT64_MAX;
      if (!wifi_scan::must_wait(sta_joining, sta_running, run_us,
                                t_us >= held_scan.asked_us ? (t_us - held_scan.asked_us) : 0u,
                                held_scan.background, idle_us)) {
        held_scan.waiting = false;
        start_fw_scan(held_scan.ssid, held_scan.background);
      }
    }
    if (scan_st.active && (scan_st.completed || now_loop - scan_st.started_ms >= 15000u)) {
      if (!scan_st.completed) {
        uint8_t stbuf[24] = {};
        const uint32_t stlen = build_wmi_stop_scan(stbuf, 0u, scan_st.scan_id, scan_st.req_id, 1u);
        ctx.send_wmi(kWmiCmdStopScan, stbuf, stlen, "STOP_SCAN(timeout)");
      }
      finish_fw_scan();
    }

    /* Drain TAP Ethernet frames into WifiStation with TX doorbell batching and
     * zero-alloc buffer recycling back to the TAP reader thread. */
    uint32_t sta_tx_work = 0u;
    if (wifi_sta) {
      local_tap.clear();
      const uint32_t tx_room =
          (qca_sta && wifi_sta->tx_wait_queued() == 0u)
              ? std::min<uint32_t>(dptx.sta_tx_room_slots(), 256u)
              : 0u;
      if (tx_room > 0u) {
        bool notify_space = false;
        {
          std::lock_guard<std::mutex> lk(tap_tx_mu);
          const bool was_high = (tap_tx_q.size() >= 384u);
          for (uint32_t k = 0u; k < tx_room && !tap_tx_q.empty(); ++k) {
            local_tap.push_back(std::move(tap_tx_q.front()));
            tap_tx_q.pop_front();
          }
          notify_space = was_high && (tap_tx_q.size() < 384u);
        }
        if (notify_space) tap_tx_space_cv.notify_one();
      }
      if (!local_tap.empty()) {
        wifi_sta->begin_tx_batch();
        for (const auto &eth : local_tap) {
          wifi_sta->on_ethernet(eth.data(), eth.size());
          ++sta_tx_work;
        }
        wifi_sta->flush_tx();
        {
          std::lock_guard<std::mutex> lk(tap_tx_mu);
          for (auto &eth : local_tap) {
            if (tap_tx_free.size() < 512u && eth.capacity() <= 4096u) {
              eth.clear();
              tap_tx_free.push_back(std::move(eth));
            }
          }
        }
        local_tap.clear();
      }
    }

    uint32_t tx_reqs = 0;
    for (int n = 0; n < 128; ++n) {
      PipeReq req{};
      bool got = false;
      {
        std::lock_guard<std::mutex> lk(inbox_mu);
        if (!inbox.empty()) {
          req = std::move(inbox.front());
          inbox.pop_front();
          got = true;
        }
      }
      if (!got && data_tx_q.size() < max_data_tx_q && pipe.pop_shm_tx(req.payload)) {
        req.type = RADIO_LINK_TX;
        got = true;
      }
      if (!got) break;
      ++tx_reqs;
      if (req.type == RADIO_LINK_SET_CHANNEL && req.payload.size() == 1u) {
        ensure_awdl_resumed("set_channel");
        const uint16_t ch = req.payload[0];
        std::string cerr;
        if (mon.change_channel(ctx, ch, cerr, log)) {
          cur_channel.store(ch);
          emit(log, "radio: event: channel " + std::to_string(ch) + " active");
          emit(log, "radio: serve: switched to ch " + std::to_string(ch));
        } else {
          emit(log, "radio: serve: channel switch failed: " + cerr);
        }
      } else if (req.type == RADIO_LINK_SET_BSSID_FILTER && req.payload.size() == 6u) {
        std::memcpy(bssid_filter.data(), req.payload.data(), 6u);
        have_filter = !is_all_zero(bssid_filter);
        if (log) {
          char fb[112];
          std::snprintf(fb, sizeof(fb),
                        "radio: serve: bssid_filter=%s (%02X:%02X:%02X:%02X:%02X:%02X)",
                        have_filter ? "on" : "off", bssid_filter[0], bssid_filter[1],
                        bssid_filter[2], bssid_filter[3], bssid_filter[4], bssid_filter[5]);
          log(fb);
        }
      } else if (req.type == RADIO_LINK_SET_ADDRESS && req.payload.size() == 6u) {
        ensure_awdl_resumed("set_address");
        std::array<uint8_t, 6> next_mac{};
        std::memcpy(next_mac.data(), req.payload.data(), 6u);
        if (next_mac != mon.vdev_mac()) {
          std::string rerr;
          if (!rebuild_vdev(next_mac, "set_address", rerr)) {
            emit(log, "radio: set_mac_address failed: " + rerr);
            error = "set_mac_address failed: " + rerr;
            ok = false;
            break;
          }
          recovery.clear_pending();
        }
        self_mac = next_mac;
        if (log) {
          char ab[96];
          std::snprintf(ab, sizeof(ab), "radio: address set to %02x:%02x:%02x:%02x:%02x:%02x",
                        self_mac[0], self_mac[1], self_mac[2], self_mac[3], self_mac[4],
                        self_mac[5]);
          log(ab);
        }
      } else if (req.type == RADIO_LINK_TX && !req.payload.empty()) {
        std::span<const uint8_t> dot11;
        std::vector<uint8_t> tx_frame;
        MontxHeader mhdr{};
        AwdlFrameKind kind = AwdlFrameKind::Other;
        if (strip_radiotap_header(req.payload, dot11) &&
            prepare_awdl_tx_frame(dot11, self_mac, tx_frame, mhdr, kind)) {
          ServeQueuedTx q{};
          q.enqueued_ms = now_loop;
          if (cfg.tx_params_data && kind == AwdlFrameKind::DataAwdl) {
            const bool is_mc = (tx_frame[4] & 0x01u) != 0u;
            q.txp.d0 = is_mc ? kAwdlTxpMc0
                             : ((mhdr.flags & kMontxFlagNoAck) ? kAwdlTxpUcNoAck0 : kAwdlTxpUc0);
            q.txp.d1 = kAwdlTxpData1;
            q.has_txp = true;
          }
          q.frame = std::move(tx_frame);
          const bool is_bcast_awdl =
              (q.frame.size() >= 10u && (q.frame[4] & 0x01u) != 0u);
          const bool is_bcast_awdl_act =
              (kind == AwdlFrameKind::ActionAwdl && is_bcast_awdl);
          const bool awdl_data_busy_now =
              (last_awdl_peer_rx_ms > 0u && now_loop >= last_awdl_peer_rx_ms &&
               now_loop - last_awdl_peer_rx_ms < 5000u) ||
              (dp_tx_on && dptx.ready_peer_count() > 0u && last_data_ms > 0u &&
               now_loop >= last_data_ms && now_loop - last_data_ms < 5000u) ||
              !data_tx_q.empty();
          const bool wifi_burst_now = (sta_burst_until_ms > now_loop);
          const bool has_ready_peer = (dp_tx_on && dptx.ready_peer_count() > 0u);
          /* In 5G+5G MCC during an active Wi-Fi burst with no active AirDrop data
           * session, drop idle broadcast/multicast AWDL frames while vdev=0 is
           * suspended, and pace broadcast PSFs to 2 Hz while awake (guaranteeing at
           * least one real PSF leaves during each periodic discovery peek window). */
          if (is_bcast_awdl &&
              burst_mcc.should_pace_bcast_tx(is_bcast_awdl_act, mon.vdev_suspended(),
                                             qca_sta && qca_sta->mcc_active(), wifi_burst_now,
                                             awdl_data_busy_now, has_ready_peer, now_loop)) {
            ++tx_psf_paced;
          } else if (kind == AwdlFrameKind::DataAwdl) {
            if (!is_bcast_awdl) last_awdl_tx_data_ms = now_loop;
            ensure_awdl_resumed("awdl-data-tx");
            if (data_tx_q.size() < max_data_tx_q) data_tx_q.push_back(std::move(q));
            else ++tx_qdrop;
          } else {
            ensure_awdl_resumed("awdl-mgmt-tx");
            if (mgmt_tx_q.size() < kMaxMgmtTxQueue) {
              mgmt_tx_q.push_back(std::move(q));
              if (is_bcast_awdl_act) burst_mcc.note_psf_sent(now_loop);
            } else {
              ++tx_qdrop;
            }
          }
        } else {
          ++tx_drop;
        }
      }
    }
    if (!ok) break;

    uint32_t did_tx = 0;
    /* Priority lane 1: management/AWDL sync Action frames (never starved by Data bursts). */
    {
      uint32_t mgmt_drop = 0u;
      uint32_t mgmt_stale = 0u;
      const uint32_t mgmt_sent = drain_mgmt_tx_queue(
          ctx, mon, dp_tx_on ? &dptx : nullptr, mgmt_tx_q, 2u, mgmt_drop, mgmt_stale, log);
      tx_sub += mgmt_sent;
      did_tx += mgmt_sent;
      tx_drop += mgmt_drop;
    }

    /* Priority lane 2: Data retries, then queued Data frames.
     * With dp_tx_on, unicast frames to the authorized peer bypass WMI via TCL_DATA. */
    const uint64_t now_tx = ctx.bus.now_ms();
    if (dp_tx_on) {
      dptx.tick(ctx, now_tx, mon.current_freq() >= 3000u, log);
      process_pending_rx_ba(
          ctx, dptx, pending_rx_ba, self_mac, now_tx,
          [&](ServeQueuedTx rq) { mgmt_tx_q.push_front(std::move(rq)); }, log);
      if (cfg.dp_host_addba && wmi_credits() > 0u) {
        std::array<uint8_t, 6> hpeer{};
        if (dptx.next_host_addba_peer(hpeer)) {
          uint8_t areq[33] = {};
          const uint32_t alen = build_dot11_addba_request(
              areq, hpeer, self_mac, kAwdlBssid, 0u, 1u, 64u, 0u);
          std::string aerr;
          if (mon.submit_mgmt_tx_async(ctx, {areq, alen}, 0u, aerr)) {
            dptx.mark_host_addba_sent(hpeer);
            emit(log, "radio: serve: host ADDBA-REQ sent (tid=0 win=64)");
          }
        }
      }
    }

    constexpr uint32_t kMaxDpBurst = 128u;
    bool dp_hold_retry = false;
    bool dp_hold_data = false;
    if (dp_tx_on) {
      const DpDrainCounters dc =
          drain_dp_tx_queues(ctx, dptx, uc_retries, data_tx_q, now_tx, kMaxDpBurst, log);
      tx_retry += dc.retry_sent;
      tx_sub += dc.data_sent;
      tx_data_sub += dc.data_sent;
      tx_drop += dc.rejected + dc.busy_dropped;
      dp_busy_holds_win += dc.busy_holds;
      did_tx += dc.did_tx;
      dp_hold_retry = dc.hold_retry;
      dp_hold_data = dc.hold_data;
    }

    uint32_t data_infl = count_data_inflight(now_tx);
    if (!dp_hold_retry && data_infl < max_data_inflight && wmi_credits() > 0u &&
        !uc_retries.empty() && uc_retries.front().due_ms <= now_tx) {
      ServePendingRetry pr = std::move(uc_retries.front());
      uc_retries.pop_front();
      std::string rerr;
      uint32_t did = 0;
      const TxSendParams *tp = pr.has_txp ? &pr.txp : nullptr;
      if (mon.submit_mgmt_tx_async(ctx, pr.frame, 0u, rerr, tp, &did)) {
        ++tx_retry;
        ++did_tx;
        const uint32_t slot = did % QcaMonSession::kMgmtSlots;
        data_slots[slot] = {did, now_tx, true};
        InflightUc &uc = uc_inflight[slot];
        uc.desc_id = did;
        uc.retries = pr.retries;
        uc.valid = true;
        uc.first_ms = pr.first_ms;
        uc.has_txp = pr.has_txp;
        uc.txp = pr.txp;
        uc.frame = std::move(pr.frame);
        ++data_infl;
      } else if (now_tx - pr.first_ms < kUcRetryWindowMs) {
        pr.due_ms = now_tx + 10u;
        uc_retries.push_back(std::move(pr));
      } else {
        ++tx_gaveup;
      }
    }
    if (!dp_hold_data && data_infl < max_data_inflight && wmi_credits() > 0u && !data_tx_q.empty()) {
      const ServeQueuedTx &front = data_tx_q.front();
      const TxSendParams *tp = front.has_txp ? &front.txp : nullptr;
      std::string terr;
      uint32_t did = 0;
      const MgmtTxResult mres = mon.submit_mgmt_tx_ex(ctx, front.frame, 0u, terr, tp, &did);
      if (mres == MgmtTxResult::Ok) {
        ServeQueuedTx q = std::move(data_tx_q.front());
        data_tx_q.pop_front();
        ++tx_sub;
        ++tx_data_sub;
        ++did_tx;
        const uint32_t slot = did % QcaMonSession::kMgmtSlots;
        data_slots[slot] = {did, now_tx, true};
        if (log && logged_tx_data < 30u) {
          ++logged_tx_data;
          log(std::string("  tx-data: ") + describe_awdl_data_frame(q.frame));
        }
        const bool is_uc = (q.frame[4] & 0x01u) == 0u;
        if (is_uc) {
          InflightUc &uc = uc_inflight[slot];
          uc.desc_id = did;
          uc.retries = 0u;
          uc.valid = true;
          uc.first_ms = now_tx;
          uc.has_txp = q.has_txp;
          uc.txp = q.txp;
          uc.frame = std::move(q.frame);
        }
      } else if (mres == MgmtTxResult::Reject) {
        data_tx_q.pop_front();
        ++tx_drop;
        if (tx_drop <= 5u) emit(log, "radio: serve: tx drop: " + terr);
      }
    }

    uint32_t poll_work = mon.poll(ctx, on_frame, log);
    if (dp_tx_on) {
      poll_work += dptx.poll_completions(
          ctx,
          [&](bool acked, uint32_t /*reason*/, uint8_t /*try_cnt*/, uint32_t /*rate_stats*/,
              uint8_t retries, uint64_t first_ms, std::span<const uint8_t> orig) {
            if (acked) {
              ++tx_ok;
              dp_noack_streak = 0u;
              if (retries > 0u) ++tx_retry_ok;
            } else {
              ++tx_noack;
              ++dp_noack_streak;
              const uint64_t now_d = ctx.bus.now_ms();
              if (cfg.sw_retry_data && retries < kMaxUcRetries &&
                  now_d - first_ms < kUcRetryWindowMs && uc_retries.size() < 512u &&
                  orig.size() >= 24u) {
                ServePendingRetry pr{};
                pr.due_ms = now_d + kUcRetryDelayMs;
                pr.first_ms = first_ms;
                pr.retries = static_cast<uint8_t>(retries + 1u);
                pr.frame.assign(orig.begin(), orig.end());
                pr.frame[1] |= 0x08u; /* IEEE80211_FC1_RETRY; keep seq_ctrl */
                uc_retries.push_back(std::move(pr));
              } else if (cfg.sw_retry_data) {
                ++tx_gaveup;
              }
            }
          },
          log);
    }
    pipe.flush_send();

    /* Drive concurrent WifiStation state machine, state events, and ADDBA / SA-Query replies. */
    if (wifi_sta && qca_sta) {
      if (!scan_st.active || wifi_sta->state() != WifiStation::State::Failed) {
        wifi_sta->tick(now_us());
      }
      if (wifi_sta->state() != published_wifi) {
        published_wifi = wifi_sta->state();
        if (published_wifi == WifiStation::State::Running) wifi_running_since_us = now_us();
        if (published_wifi == WifiStation::State::Failed && !wifi_sta->unsupported().empty()) {
          emit(log, "radio: event: wifi-unsupported " + wifi_sta->unsupported());
        }
        emit(log, std::string("radio: event: wifi ") + wifi_sta->state_name());
      }
      std::vector<uint8_t> ans;
      while (wifi_sta->take_addba(ans)) {
        TxRate r{};
        r.kind = TxRate::Legacy;
        r.mbps_x2 = 12u;
        qca_sta->sta_transmit(ans.data(), ans.size(), r, (ans.size() >= 2u && (ans[1] & 0x40u) != 0u));
        ++did_tx;
      }
      if (qca_sta->take_kickout()) {
        emit(log, "radio: station: AP kickout received; triggering WifiStation rejoin");
        wifi_sta->rejoin("firmware peer kickout");
      }
      /* Dynamically shift 5G+5G MCC airtime without mid-burst churn:
       *  - 50/50 when AWDL data/mDNS or an AirDrop transfer is active (4 s hold)
       *  - steady 80/20 (30 ms latency) whenever AWDL is idle or only passive
       *    bystander PSF beacons are heard. */
      const uint64_t now_mcc = ctx.bus.now_ms();
      const auto &mst = mon.stats();
      if (mst.awdl_data > 0u) {
        const uint64_t cur_awdl_rx_cnt = static_cast<uint64_t>(mst.awdl_data);
        if (cur_awdl_rx_cnt != prev_awdl_rx_cnt) {
          prev_awdl_rx_cnt = cur_awdl_rx_cnt;
          last_awdl_peer_rx_ms = now_mcc;
        }
      }
      if (mst.awdl_action > 0u) {
        const uint64_t cur_awdl_act_cnt = static_cast<uint64_t>(mst.awdl_action);
        if (cur_awdl_act_cnt != prev_awdl_act_cnt) {
          prev_awdl_act_cnt = cur_awdl_act_cnt;
          burst_mcc.note_peek_peer_action(now_mcc);
        }
      }
      if (sta_burst_sample_ms == 0u || now_mcc - sta_burst_sample_ms >= 100u) {
        const uint64_t cur_sta_bytes = wifi_sta->rx_bytes() + wifi_sta->tx_bytes();
        const uint64_t delta_bytes =
            (sta_burst_sample_ms != 0u && cur_sta_bytes >= sta_burst_prev_bytes)
                ? (cur_sta_bytes - sta_burst_prev_bytes)
                : 0u;
        if (delta_bytes >= 16384u) {
          sta_burst_until_ms = now_mcc + 1000u;
        }
        if (delta_bytes >= 131072u) {
          ++sta_heavy_burst_ticks;
        } else {
          sta_heavy_burst_ticks = 0u;
        }
        sta_burst_prev_bytes = cur_sta_bytes;
        sta_burst_sample_ms = now_mcc;
      }
      const bool awdl_peer_active =
          last_awdl_peer_rx_ms > 0u && now_mcc >= last_awdl_peer_rx_ms &&
          now_mcc - last_awdl_peer_rx_ms < 4000u;
      const bool awdl_tx_active =
          last_awdl_tx_data_ms > 0u && now_mcc >= last_awdl_tx_data_ms &&
          now_mcc - last_awdl_tx_data_ms < 4000u;
      bool has_uc_awdl_data = false;
      for (const ServeQueuedTx &q : data_tx_q) {
        if (q.frame.size() >= 10u && (q.frame[4] & 0x01u) == 0u) {
          has_uc_awdl_data = true;
          break;
        }
      }
      const bool awdl_busy =
          has_uc_awdl_data || awdl_tx_active || awdl_peer_active ||
          (dp_tx_on && dptx.ready_peer_count() > 0u && last_data_ms > 0u &&
           now_mcc >= last_data_ms && now_mcc - last_data_ms < 4000u);
      const bool sta_active_burst = (sta_burst_until_ms > now_mcc);
      if (mon.vdev_suspended()) {
        const bool burst_ended = !sta_active_burst;
        const bool peek_due =
            burst_mcc.should_peek(now_mcc, dp_tx_on ? dptx.stats().inflight : 0u);
        if (awdl_busy || burst_ended || peek_due || !qca_sta->mcc_active()) {
          const bool is_peek = (peek_due && !burst_ended && !awdl_busy);
          ensure_awdl_resumed(awdl_busy ? "awdl-busy" : (is_peek ? "awdl-peek" : "burst-end"),
                              is_peek);
          sta_heavy_burst_ticks = 0u;
        }
      } else {
        const bool peek_discovering = burst_mcc.peek_discovery_active(now_mcc);
        const QcaStation::MccPriority want_mcc =
            (!awdl_busy && !peek_discovering)
                ? QcaStation::MccPriority::Wifi
                : (sta_active_burst ? QcaStation::MccPriority::Balanced
                                    : QcaStation::MccPriority::Awdl);
        qca_sta->set_mcc_priority(want_mcc);
        if (!vdev_suspend_disabled && qca_sta->mcc_active() && sta_heavy_burst_ticks >= 2u &&
            !awdl_busy && !scan_st.active && mgmt_tx_q.empty() && data_tx_q.empty() &&
            mon.mgmt_inflight() == 0u && (!dp_tx_on || dptx.ready_peer_count() == 0u) &&
            burst_mcc.can_suspend(now_mcc)) {
          if (mon.suspend_vdev(ctx, on_frame, log)) {
            burst_mcc.on_suspend(now_mcc);
            if (dp_tx_on) dptx.set_doorbell_coalesce(true);
          } else {
            emit(log, "radio: serve: vdev=0 suspend failed; staying in 80/20 MCC");
            vdev_suspend_disabled = true;
          }
        }
      }
      if (dp_tx_on && dptx.pending_doorbell() > 0u) {
        dptx.flush_doorbell(ctx, false);
      }
    }

    const uint64_t now = ctx.bus.now_ms();
    const uint32_t mgmt_oldest_inflight_ms = mon.oldest_mgmt_inflight_age_ms(now);
    if (mgmt_oldest_inflight_ms >= kDpInflightWarnMs) {
      if (!mgmt_stuck_warned) {
        mgmt_stuck_warned = true;
        emit(log, "radio: serve: MGMT TX inflight age=" + std::to_string(mgmt_oldest_inflight_ms) +
                      "ms infl=" + std::to_string(mon.mgmt_inflight()));
      }
      if (mgmt_oldest_inflight_ms >= kDpInflightStuckMs) {
        emit(log, "radio: serve: MGMT TX slot stuck for " + std::to_string(mgmt_oldest_inflight_ms) +
                      "ms (infl=" + std::to_string(mon.mgmt_inflight()) +
                      "); exiting for clean hardware reset without reusing active DMA slots");
        error = "MGMT TX completion stalled";
        ok = false;
        break;
      }
    } else {
      mgmt_stuck_warned = false;
    }
    const uint32_t dp_oldest_inflight_ms = dp_tx_on ? dptx.oldest_inflight_age_ms(now) : 0u;
    if (dp_tx_on && dp_oldest_inflight_ms >= kDpInflightWarnMs) {
      if (!dp_stuck_warned) {
        dp_stuck_warned = true;
        emit(log, "radio: serve: DP TX inflight age=" + std::to_string(dp_oldest_inflight_ms) +
                      "ms infl=" + std::to_string(dptx.stats().inflight));
      }
      if (dp_oldest_inflight_ms >= kDpInflightStuckMs) {
        emit(log, "radio: serve: DP TX slot stuck for " + std::to_string(dp_oldest_inflight_ms) +
                      "ms (infl=" + std::to_string(dptx.stats().inflight) +
                      "); exiting for clean hardware reset without reusing active DMA slots");
        error = "DP TX completion stalled";
        ok = false;
        break;
      }
    } else {
      dp_stuck_warned = false;
    }
    {
      std::string vdev_fault;
      if (mon.consume_vdev_fault(vdev_fault)) {
        recovery.note_fw_fault(std::move(vdev_fault));
      }
    }
    if (!mon.vdev_suspended()) {
      const auto &st = mon.stats();
      const uint64_t cur_rx_total = static_cast<uint64_t>(st.wmi_mgmt_rx) + st.rxdma_frames +
                                    st.reo_frames + st.wbm_rx_decoded;
      recovery.note_rx(cur_rx_total, now, dp_noack_streak);
      bool is_fw_fault = false;
      std::string why;
      const VdevRecoveryAction action = recovery.evaluate(now, dp_noack_streak, is_fw_fault, why);
      if (action == VdevRecoveryAction::FatalDeaf) {
        emit(log, "radio: serve: RX remained deaf after VDEV recovery (" + why +
                      "); exiting for clean hardware reset");
        error = "persistent RX deaf after VDEV recovery";
        ok = false;
        break;
      }
      if (action == VdevRecoveryAction::Recover) {
        emit(log, "radio: serve: recovering VDEV (" + why + ") on ch=" +
                      std::to_string(cur_channel.load()));
        std::string rerr;
        if (rebuild_vdev(self_mac, "vdev-recover", rerr)) {
          recovery.on_clean_rebuild(now, !is_fw_fault);
          emit(log, "radio: serve: VDEV recovery complete on ch=" +
                        std::to_string(cur_channel.load()));
        } else {
          emit(log, "radio: serve: VDEV recovery failed: " + rerr);
          error = "VDEV recovery failed: " + rerr;
          ok = false;
          break;
        }
      }
    }
    if (log && now - t_log >= 5000u) {
      t_log = now;
      const auto &st = mon.stats();
      char dpb[320] = {};
      if (dp_tx_on) {
        const auto &ds = dptx.stats();
        const uint32_t age_avg =
            ds.age_cnt ? static_cast<uint32_t>(ds.age_sum_ms / ds.age_cnt) : 0u;
        const uint32_t m_lo = ds.min_mcs == 0xFFu ? 0u : ds.min_mcs;
        const double ampdu_avg =
            ds.ppdu_cnt ? (static_cast<double>(ds.ampdu_frames) / ds.ppdu_cnt) : 0.0;
        std::snprintf(dpb, sizeof(dpb),
                      " dp=%u/%llu/%llu/%llu/%llu/%u/%s(0x%X) p=%u age=%u/%u mi=%u m=%u..%u "
                      "ampdu=%.1f/%u rej=%llu bsy=%llu hold=%llu old=%u unm=%u",
                      static_cast<unsigned>(dptx.state()),
                      static_cast<unsigned long long>(ds.sub),
                      static_cast<unsigned long long>(ds.acked),
                      static_cast<unsigned long long>(ds.noack),
                      static_cast<unsigned long long>(ds.other), ds.inflight,
                      format_tx_rate_stats(ds.last_rate).c_str(), ds.last_rate,
                      dptx.ready_peer_count(), age_avg, ds.age_max_ms, ds.max_inflight, m_lo,
                      ds.max_mcs, ampdu_avg, ds.max_ampdu,
                      static_cast<unsigned long long>(ds.sub_reject),
                      static_cast<unsigned long long>(ds.sub_busy),
                      static_cast<unsigned long long>(dp_busy_holds_win), dp_oldest_inflight_ms,
                      ds.peers_unexpected_unmap);
        dp_busy_holds_win = 0u;
        dptx.reset_window_stats();
      }
      char sb[768];
      std::snprintf(sb, sizeof(sb),
                    "radio: serve: ch=%u client=%d rx_fwd=%llu rx_dfwd=%llu rx_filt=%llu "
                    "tx_sub=%llu tx_dsub=%llu tx_ok=%llu tx_noack=%llu tx_rt=%llu/%llu/%llu "
                    "tx_fail=%llu tx_drop=%llu tx_qdrop=%llu infl=%u dinfl=%u dq=%zu | "
                    "wmi=%u rxdma=%u reo=%u reo_exc=%u wbm=%u/%u/%u rf=%u/%u m0=%u m1=%u ms=%u nd=%u "
                    "bck=%u blnk=%u lrf=%u tr=%u bcn=%u act=%u data=%u/%u%s",
                    cur_channel.load(), client_connected.load() ? 1 : 0,
                    static_cast<unsigned long long>(rx_fwd),
                    static_cast<unsigned long long>(rx_data_fwd),
                    static_cast<unsigned long long>(rx_drop_filt),
                    static_cast<unsigned long long>(tx_sub),
                    static_cast<unsigned long long>(tx_data_sub),
                    static_cast<unsigned long long>(tx_ok),
                    static_cast<unsigned long long>(tx_noack),
                    static_cast<unsigned long long>(tx_retry),
                    static_cast<unsigned long long>(tx_retry_ok),
                    static_cast<unsigned long long>(tx_gaveup),
                    static_cast<unsigned long long>(tx_fail),
                    static_cast<unsigned long long>(tx_drop),
                    static_cast<unsigned long long>(tx_qdrop), mon.mgmt_inflight(),
                    count_data_inflight(now), data_tx_q.size(),
                    st.wmi_mgmt_rx, st.rxdma_frames, st.reo_frames, st.reo_exc,
                    st.wbm_rx_rel, st.wbm_rx_msdu, st.wbm_rx_decoded,
                    mon.refill_hp(), *ctx.dp.rdp_slot(160u), *ctx.dp.rdp_slot(161u),
                    *ctx.dp.rdp_slot(169u), st.mon_status_used, dp_noack_streak,
                    st.bad_cookie, st.bad_link, st.linkret_fail, st.trunc_frames,
                    st.beacons, st.awdl_action, st.data_frames, st.awdl_data, dpb);
      const uint64_t total_rx = static_cast<uint64_t>(st.wmi_mgmt_rx) + st.rxdma_frames +
                                st.reo_frames + st.wbm_rx_decoded;
      const uint64_t tx_failed_total = tx_fail + tx_drop + tx_gaveup;
      char std_line[160];
      std::snprintf(std_line, sizeof(std_line),
                    "radio: rx: %llu frames, %llu addressed to us, %u AWDL action frames",
                    static_cast<unsigned long long>(total_rx),
                    static_cast<unsigned long long>(rx_to_us), st.awdl_action);
      log(std_line);
      std::snprintf(std_line, sizeof(std_line),
                    "radio: tx: %llu submitted, %llu done, %llu failed",
                    static_cast<unsigned long long>(tx_sub),
                    static_cast<unsigned long long>(tx_ok),
                    static_cast<unsigned long long>(tx_failed_total));
      log(std_line);
      log(sb);
      if (wifi_sta && qca_sta) {
        const auto &ss = qca_sta->stats();
        const auto &rx = wifi_sta->rx_stats();
        const auto ws = wifi_sta->tap().write_stats();
        const uint64_t tw_avg = ws.writes ? (ws.total_us / ws.writes) : 0u;
        char wsb[420];
        std::snprintf(wsb, sizeof(wsb),
                      "radio: wifi: %s ch=%u w=%u tap_rx=%llu tap_tx=%llu "
                      "sta_tx=%llu/%llu(ack=%llu,fail=%llu) sta_rx=%llu/%llu(u=%llu,dec=%llu,undec=%llu,amsdu=%llu) "
                      "ba=%u rate=%s rx_r=m%u/b%u tap_w=%llu/%lluus(qm=%llu,drp=%llu) txd=%llu mcc=%u/%u susp=%d psf_p=%llu",
                      wifi_sta->state_name(), qca_sta->sta_params().channel,
                      qca_sta->effective_width_mhz(),
                      static_cast<unsigned long long>(wifi_sta->rx_packets()),
                      static_cast<unsigned long long>(wifi_sta->tx_packets()),
                      static_cast<unsigned long long>(ss.tx_mgmt),
                      static_cast<unsigned long long>(ss.tx_data),
                      static_cast<unsigned long long>(ss.tx_acked),
                      static_cast<unsigned long long>(ss.tx_failed),
                      static_cast<unsigned long long>(ss.rx_mgmt),
                      static_cast<unsigned long long>(ss.rx_data),
                      static_cast<unsigned long long>(rx.unicast),
                      static_cast<unsigned long long>(ss.rx_hw_dec),
                      static_cast<unsigned long long>(rx.undecrypted),
                      static_cast<unsigned long long>(rx.amsdu),
                      ss.rx_ba_sessions, format_tx_rate_stats(ss.last_tx_rate).c_str(),
                      static_cast<unsigned>(rx.last_rate_mcs),
                      static_cast<unsigned>(rx.last_rate_width),
                      static_cast<unsigned long long>(tw_avg),
                      static_cast<unsigned long long>(ws.max_us),
                      static_cast<unsigned long long>(ws.queued_max),
                      static_cast<unsigned long long>(ws.drops),
                      static_cast<unsigned long long>(wifi_sta->tx_wait_dropped()),
                      qca_sta->mcc_active() ? qca_sta->mcc_sta_quota() : 0u,
                      qca_sta->mcc_active() ? (100u - qca_sta->mcc_sta_quota()) : 0u,
                      mon.vdev_suspended() ? 1 : 0,
                      static_cast<unsigned long long>(tx_psf_paced));
        log(wsb);
      }
    }
    if (poll_work > 0u || tx_reqs > 0u || sta_tx_work > 0u || did_tx > 0u) {
      last_active_ms = now;
    }
    const bool recently_active = (last_active_ms > 0u && now >= last_active_ms && now - last_active_ms < 100u);
    const bool has_immediate_queue_work =
        !mgmt_tx_q.empty() || !data_tx_q.empty() || (wifi_sta && wifi_sta->tx_pending());
    const bool has_pending_inflight =
        (dp_tx_on && dptx.stats().inflight > 0u) || mon.mgmt_inflight() > 0u;
    const uint64_t next_retry_due_ms = uc_retries.empty() ? 0u : uc_retries.front().due_ms;
    const ServeWaitDecision wait_dec =
        decide_serve_wait(poll_work, tx_reqs + sta_tx_work, did_tx, has_immediate_queue_work,
                          has_pending_inflight, next_retry_due_ms, now, idle_spins);
    if (wait_dec.kind == ServeWaitKind::TimedWait) {
      mon.flush_rx_shadow(ctx);
      if (dp_tx_on) {
        dptx.flush_doorbell(ctx, true);
        dptx.flush_comp_shadow(ctx);
      }
      HANDLE tx_ev = pipe.shm_tx_event();
      const bool want_shm_wake = (tx_ev != nullptr && data_tx_q.size() < max_data_tx_q);
      if (hi_res_timer && (want_shm_wake || tap_tx_ev)) {
        const bool armed_shm = want_shm_wake ? pipe.arm_shm_tx_wait() : false;
        if (!want_shm_wake || armed_shm) {
          LARGE_INTEGER due{};
          if (recently_active && wait_dec.wait_ms <= 1u) {
            due.QuadPart = -2000LL; /* 200 us burst polling for low RX/ACK latency */
          } else {
            due.QuadPart = -10000LL * static_cast<LONGLONG>(wait_dec.wait_ms ? wait_dec.wait_ms : 1u);
          }
          if (SetWaitableTimer(hi_res_timer, &due, 0, nullptr, nullptr, FALSE)) {
            HANDLE waits[3]{};
            DWORD nwait = 0u;
            if (armed_shm) waits[nwait++] = tx_ev;
            if (tap_tx_ev) waits[nwait++] = tap_tx_ev;
            waits[nwait++] = hi_res_timer;
            WaitForMultipleObjects(nwait, waits, FALSE,
                                   (wait_dec.wait_ms ? wait_dec.wait_ms : 1u) + 4u);
          }
          if (armed_shm) pipe.disarm_shm_tx_wait();
        }
      } else {
        sleep_1ms();
      }
    } else if (wait_dec.kind == ServeWaitKind::BriefYield) {
      SwitchToThread();
    }
  }

  if (hi_res_timer) CloseHandle(hi_res_timer);

  loop_done.store(true);
  tap_tx_space_cv.notify_all();
  if (tap_thread.joinable()) tap_thread.join();
  if (tap_tx_ev) CloseHandle(tap_tx_ev);
  if (reader.joinable()) reader.join();
  pipe.drop_client();
  if (wifi_sta) wifi_sta->stop();
  wifi_sta.reset();
  detach_sta_dptx_callbacks(dptx, qca_sta);
  if (ok) {
    if (scan_st.active) {
      uint8_t stbuf[24] = {};
      const uint32_t stlen = build_wmi_stop_scan(stbuf, 0u, scan_st.scan_id, scan_st.req_id, 1u);
      ctx.send_wmi(kWmiCmdStopScan, stbuf, stlen, "STOP_SCAN(exit)");
    }
    if (dp_tx_on) dptx.teardown(ctx, log, [&]() { mon.poll(ctx, {}, log); });
    mon.teardown(ctx, log);
  }
  if (log) {
    const auto &st = mon.stats();
    char sb[256];
    std::snprintf(sb, sizeof(sb),
                  "radio: serve: stopped rx_fwd=%llu tx_ok=%llu tx_fail=%llu tx_drop=%llu "
                  "tx_qdrop=%llu tx_rt=%llu/%llu/%llu bcn=%u awdl_act=%u awdl_data=%u",
                  static_cast<unsigned long long>(rx_fwd),
                  static_cast<unsigned long long>(tx_ok),
                  static_cast<unsigned long long>(tx_fail),
                  static_cast<unsigned long long>(tx_drop),
                  static_cast<unsigned long long>(tx_qdrop),
                  static_cast<unsigned long long>(tx_retry),
                  static_cast<unsigned long long>(tx_retry_ok),
                  static_cast<unsigned long long>(tx_gaveup), st.beacons, st.awdl_action,
                  st.awdl_data);
    log(sb);
  }
  return ok;
}

bool run_dual_vdev_probe(PostReadyContext &ctx, uint16_t awdl_channel, std::string &error,
                         const LogFn &log) {
  if (channel_to_freq_mhz(awdl_channel) == 0u) {
    error = "unsupported AWDL channel " + std::to_string(awdl_channel);
    return false;
  }

  QcaMonSession mon;
  if (!mon.setup_rx_datapath(ctx, false, false /* normal STA filter */, error, log)) return false;

  std::array<uint8_t, 6> awdl_mac = ctx.hw_mac;
  awdl_mac[0] |= 0x02u;
  if (!mon.setup_vdev(ctx, awdl_channel, MonVdevType::Sta, awdl_mac, kAwdlBssid,
                      true /* DBS */, false, false, true, false, error, log, 1u,
                      awdl_channel > 14u, true, true, true, 100u)) {
    mon.teardown(ctx, log);
    return false;
  }

  QcaDpTxSession dptx;
  DpTxConfig dcfg{};
  dcfg.encrypt_open = true;
  dcfg.use_vht80 = (awdl_channel > 14u);
  dcfg.peer_type = 2u; /* TDLS */
  if (!dptx.init(ctx, 0u, 0u, dcfg, error, log)) {
    mon.teardown(ctx, log);
    return false;
  }

  QcaStation sta(ctx, mon, dptx, log);
  if (!sta.init(error)) {
    dptx.teardown(ctx, log);
    mon.teardown(ctx, log);
    return false;
  }

  volatile bool scan_started = false;
  volatile bool scan_done = false;
  volatile bool scan_failed = false;
  uint32_t scan_ev_count = 0u;
  constexpr uint32_t kProbeScanId = 0xA201u;

  mon.set_wmi_event_cb([&](uint32_t id, std::span<const uint8_t> body) {
    dptx.on_wmi_event(id, body, log);
    sta.on_wmi_event(id, body);
    if (id == kWmiEvScan) {
      WmiScanEvent sev{};
      if (parse_wmi_scan_event(body, sev) && sev.scan_id == kProbeScanId) {
        ++scan_ev_count;
        if ((sev.event_type & (1u << 0)) != 0u) scan_started = true;
        if ((sev.event_type & (1u << 1)) != 0u || (sev.event_type & (1u << 4)) != 0u) {
          scan_done = true;
        }
        if ((sev.event_type & (1u << 6)) != 0u) {
          scan_failed = true;
          scan_done = true;
        }
      }
    }
  });
  dptx.set_htt_fallback_cb([&](std::span<const uint8_t> body) { sta.on_htt_event(body); });
  dptx.set_sta_tx_done_cb([&](bool acked, uint32_t reason, uint32_t rate_stats) {
    sta.on_tx_done(acked, reason, rate_stats);
  });

  if (const size_t trimmed = ctx.dma.trim_unused(); trimmed > 0u) {
    emit(log, "radio: dual-probe: dma pool trimmed (" + std::to_string((trimmed * 4u) / 1024u) +
                  " MiB released)");
  }

  /* Phase A: Multi-channel firmware WMI_START_SCAN while vdev=0 is active on AWDL channel. */
  std::map<std::string, BssSeen> bss_map;
    uint32_t scan_rx_total = 0u, scan_rx_bcn = 0u, scan_rx_presp = 0u;
    auto on_scan_rx = [&](const qca::RxFrame &rf) {
      ++scan_rx_total;
      if (rf.source == RxFrameSource::WmiMgmt) {
        if (rf.dot11.size() >= 24u) {
          const uint8_t sub = rf.dot11[0] & 0xFCu;
          if (sub == 0x80u) ++scan_rx_bcn;
          else if (sub == 0x50u) ++scan_rx_presp;
        }
        record_bss_from_mgmt(bss_map, rf, ctx.bus.now_ms());
      }
    };

  uint8_t sbuf[512] = {};
  const uint32_t slen = build_wmi_start_scan(
      sbuf, sizeof(sbuf), 0u, kProbeScanId, 1u,
      std::span<const uint16_t>(kAllScanFreqsMhz,
                                sizeof(kAllScanFreqsMhz) / sizeof(kAllScanFreqsMhz[0])),
      {}, 110u, 130u);
  if (slen == 0u || !ctx.send_wmi(kWmiCmdStartScan, sbuf, slen, "START_SCAN(dual-probe)")) {
    error = "WMI_START_SCAN send failed";
    dptx.teardown(ctx, log);
    mon.teardown(ctx, log);
    return false;
  }
  const uint64_t t_scan0 = ctx.bus.now_ms();
  while (!scan_done && !ctx.is_fw_crashed() && ctx.bus.now_ms() - t_scan0 < 12000u) {
    mon.poll(ctx, on_scan_rx, log);
    ctx.bus.sleep_ms(2u);
  }
  const uint64_t scan_dt = ctx.bus.now_ms() - t_scan0;
  if (ctx.is_fw_crashed()) {
    error = "firmware crashed during WMI_START_SCAN" + ctx.diag_suffix();
    return false;
  }

  uint32_t aps_2g = 0u, aps_5g = 0u;
  const BssSeen *best_2g = nullptr;
  const BssSeen *best_5g_same = nullptr;
  const BssSeen *best_5g_cross = nullptr;
  for (const auto &[k, b] : bss_map) {
    if (b.channel == 0u) continue;
    if (b.channel <= 14u) {
      ++aps_2g;
      if (!best_2g || b.dbm > best_2g->dbm) best_2g = &b;
    } else {
      ++aps_5g;
      if (b.channel == awdl_channel) {
        if (!best_5g_same || b.dbm > best_5g_same->dbm) best_5g_same = &b;
      } else {
        if (!best_5g_cross || b.dbm > best_5g_cross->dbm) best_5g_cross = &b;
      }
    }
  }
  {
    const auto &mst = mon.stats();
    char sb[288];
    std::snprintf(sb, sizeof(sb),
                  "radio: dual-probe: SCAN %s dt=%llums evs=%u started=%d failed=%d "
                  "rx=%u(bcn=%u,presp=%u,mraw=%u,mfail=%u) total_ap=%zu (2.4G=%u, 5G=%u)",
                  scan_done ? "COMPLETE" : "TIMEOUT", static_cast<unsigned long long>(scan_dt),
                  scan_ev_count, scan_started ? 1 : 0, scan_failed ? 1 : 0, scan_rx_total,
                  scan_rx_bcn, scan_rx_presp, mst.wmi_mgmt_raw, mst.wmi_mgmt_fail, bss_map.size(),
                  aps_2g, aps_5g);
    emit(log, sb);
  }
  if (bss_map.empty() && !ctx.is_fw_crashed()) {
    /* Fallback check: test scanning via dedicated unassociated STA vdev_id=2 (ath12k scan_vdev). */
    uint8_t cv[160] = {};
    const uint32_t tx_c = ctx.wmi.caps.tx_chain_mask ? ctx.wmi.caps.tx_chain_mask : 3u;
    const uint32_t rx_c = ctx.wmi.caps.rx_chain_mask ? ctx.wmi.caps.rx_chain_mask : 3u;
    std::array<uint8_t, 6> scan_mac = ctx.hw_mac;
    scan_mac[0] |= 0x02u;
    scan_mac[5] ^= 0x01u;
    const uint32_t cvlen =
        build_wmi_vdev_create(cv, sizeof(cv), 2u, MonVdevType::Sta, scan_mac, 0u, tx_c, rx_c);
    if (cvlen > 0u && ctx.send_wmi(0x5001u, cv, cvlen, "VDEV_CREATE(scan2)")) {
      scan_started = false;
      scan_done = false;
      scan_failed = false;
      scan_ev_count = 0u;
      scan_rx_total = scan_rx_bcn = scan_rx_presp = 0u;
      const uint32_t slen2 = build_wmi_start_scan(
          sbuf, sizeof(sbuf), 2u, kProbeScanId, 2u,
          std::span<const uint16_t>(kAllScanFreqsMhz,
                                    sizeof(kAllScanFreqsMhz) / sizeof(kAllScanFreqsMhz[0])),
          {}, 110u, 130u);
      if (slen2 > 0u && ctx.send_wmi(kWmiCmdStartScan, sbuf, slen2, "START_SCAN(vdev2)")) {
        const uint64_t t2 = ctx.bus.now_ms();
        while (!scan_done && !ctx.is_fw_crashed() && ctx.bus.now_ms() - t2 < 12000u) {
          mon.poll(ctx, on_scan_rx, log);
          ctx.bus.sleep_ms(2u);
        }
        aps_2g = 0u;
        aps_5g = 0u;
        best_2g = best_5g_same = best_5g_cross = nullptr;
        for (const auto &[k, b] : bss_map) {
          if (b.channel == 0u) continue;
          if (b.channel <= 14u) {
            ++aps_2g;
            if (!best_2g || b.dbm > best_2g->dbm) best_2g = &b;
          } else {
            ++aps_5g;
            if (b.channel == awdl_channel) {
              if (!best_5g_same || b.dbm > best_5g_same->dbm) best_5g_same = &b;
            } else {
              if (!best_5g_cross || b.dbm > best_5g_cross->dbm) best_5g_cross = &b;
            }
          }
        }
        char sb2[256];
        std::snprintf(sb2, sizeof(sb2),
                      "radio: dual-probe: SCAN(vdev2) %s dt=%llums evs=%u rx=%u(bcn=%u,presp=%u) "
                      "total_ap=%zu (2.4G=%u, 5G=%u)",
                      scan_done ? "COMPLETE" : "TIMEOUT",
                      static_cast<unsigned long long>(ctx.bus.now_ms() - t2), scan_ev_count,
                      scan_rx_total, scan_rx_bcn, scan_rx_presp, bss_map.size(), aps_2g, aps_5g);
        emit(log, sb2);
      }
      uint8_t dv[8] = {};
      build_wmi_vdev_delete(dv, 2u);
      ctx.send_wmi(0x5002u, dv, 8u, "VDEV_DELETE(scan2)");
      const uint64_t td = ctx.bus.now_ms();
      while (!ctx.is_fw_crashed() && ctx.bus.now_ms() - td < 100u) {
        mon.poll(ctx, {}, log);
        ctx.bus.sleep_ms(2u);
      }
    }
  }

  /* Phase B: Test dual-VDEV STA (vdev=1) coexistence across DBS 2.4G, 5G same-ch, and 5G MCC. */
  struct ProbeTarget {
    const char *label;
    uint8_t ch;
    std::array<uint8_t, 6> bssid;
    bool real_ap;
  };
  std::vector<ProbeTarget> targets;
  if (best_2g) {
    targets.push_back({"DBS-2.4G", best_2g->channel, best_2g->bssid, true});
  } else {
    targets.push_back({"DBS-2.4G(synth)", 6u, {0x02, 0x11, 0x22, 0x33, 0x44, 0x06}, false});
  }
  if (best_5g_same) {
    targets.push_back({"SAME-5G", best_5g_same->channel, best_5g_same->bssid, true});
  } else {
    targets.push_back({"SAME-5G(synth)", static_cast<uint8_t>(awdl_channel),
                       {0x02, 0x11, 0x22, 0x33, 0x44, 0x95}, false});
  }
  if (best_5g_cross) {
    targets.push_back({"MCC-5G", best_5g_cross->channel, best_5g_cross->bssid, true});
  } else {
    const uint8_t cross_ch = (awdl_channel == 149u) ? 36u : 149u;
    targets.push_back({"MCC-5G(synth)", cross_ch, {0x02, 0x11, 0x22, 0x33, 0x44, 0x24}, false});
  }

  bool all_ok = scan_done && !scan_failed;
  for (const ProbeTarget &tgt : targets) {
    StaParams sp{};
    std::memcpy(sp.bssid, tgt.bssid.data(), 6u);
    std::memcpy(sp.addr, ctx.hw_mac.data(), 6u); /* distinct factory MAC on vdev=1 */
    sp.channel = tgt.ch;
    sp.width = 20u;

    const bool joined = sta.sta_join(sp);
    if (!joined || ctx.is_fw_crashed()) {
      emit(log, std::string("radio: dual-probe: [") + tgt.label + "] ch=" +
                    std::to_string(tgt.ch) + " sta_join FAILED");
      all_ok = false;
      if (ctx.is_fw_crashed()) {
        error = std::string("firmware crashed in dual-VDEV ") + tgt.label + ctx.diag_suffix();
        return false;
      }
      continue;
    }

    /* Send directed Probe Request on vdev=1 and an AWDL Action frame on vdev=0. */
    std::vector<uint8_t> preq(24u, 0u);
    preq[0] = 0x40u;
    std::memcpy(preq.data() + 4u, tgt.bssid.data(), 6u);
    std::memcpy(preq.data() + 10u, ctx.hw_mac.data(), 6u);
    std::memcpy(preq.data() + 16u, tgt.bssid.data(), 6u);
    preq.push_back(0u);
    preq.push_back(0u); /* wildcard SSID */
    if (tgt.ch <= 14u) {
      preq.insert(preq.end(), {1, 8, 0x82, 0x84, 0x8B, 0x96, 0x0C, 0x12, 0x18, 0x24});
    } else {
      preq.insert(preq.end(), {1, 8, 0x8C, 0x12, 0x98, 0x24, 0xB0, 0x48, 0x60, 0x6C});
    }
    TxRate mr{};
    mr.kind = TxRate::Legacy;
    mr.mbps_x2 = 12u;
    const int preq_rc = sta.sta_transmit(preq.data(), preq.size(), mr, false);

    std::vector<uint8_t> awdl_fr(44u, 0u);
    awdl_fr[0] = 0xD0u;
    std::memset(awdl_fr.data() + 4u, 0xFF, 6u);
    std::memcpy(awdl_fr.data() + 10u, awdl_mac.data(), 6u);
    std::memcpy(awdl_fr.data() + 16u, kAwdlBssid.data(), 6u);
    awdl_fr[24] = 127u; awdl_fr[25] = 0x00u; awdl_fr[26] = 0x17u;
    awdl_fr[27] = 0xF2u; awdl_fr[28] = 0x08u; awdl_fr[29] = 0x10u;
    int32_t awdl_tx_st = -1;
    std::string aerr;
    const bool awdl_tx_ok = mon.send_mgmt_tx(ctx, awdl_fr, 0u, awdl_tx_st, aerr, log, 500u);

    uint32_t bcn_from_ap = 0u, presp_from_ap = 0u, mgmt_on_sta_ch = 0u, mgmt_on_awdl_ch = 0u;
    const uint16_t sta_freq = channel_to_freq_mhz(tgt.ch);
    const uint16_t awdl_freq = channel_to_freq_mhz(awdl_channel);
    auto on_dual_rx = [&](const qca::RxFrame &rf) {
      if (rf.dot11.size() < 24u) return;
      if (rf.freq_mhz == sta_freq) ++mgmt_on_sta_ch;
      if (rf.freq_mhz == awdl_freq) ++mgmt_on_awdl_ch;
      if (std::memcmp(rf.dot11.data() + 10u, tgt.bssid.data(), 6u) == 0) {
        const uint8_t sub = rf.dot11[0] & 0xFCu;
        if (sub == 0x80u) ++bcn_from_ap;
        else if (sub == 0x50u) ++presp_from_ap;
      }
    };

    const uint64_t t_listen = ctx.bus.now_ms();
    while (!ctx.is_fw_crashed() && ctx.bus.now_ms() - t_listen < 2000u) {
      mon.poll(ctx, on_dual_rx, log);
      dptx.poll_completions(ctx, {}, log);
      ctx.bus.sleep_ms(2u);
    }
    std::string fault_why;
    const bool v0_fault = mon.consume_vdev_fault(fault_why);
    sta.sta_leave();

    char tb[256];
    std::snprintf(tb, sizeof(tb),
                  "radio: dual-probe: [%s] vdev1_ch=%u(%s) vdev0_ch=%u preq=%d awdl_tx=%d(st=%d) "
                  "ap_bcn=%u ap_presp=%u rx_sta_ch=%u rx_awdl_ch=%u v0_fault=%d%s",
                  tgt.label, tgt.ch, tgt.real_ap ? "real-AP" : "synth", awdl_channel,
                  preq_rc, awdl_tx_ok ? 1 : 0, awdl_tx_st, bcn_from_ap, presp_from_ap,
                  mgmt_on_sta_ch, mgmt_on_awdl_ch, v0_fault ? 1 : 0,
                  v0_fault ? ("(" + fault_why + ")").c_str() : "");
    emit(log, tb);
    if (ctx.is_fw_crashed() || v0_fault) {
      all_ok = false;
      if (ctx.is_fw_crashed()) {
        error = std::string("firmware crashed after dual-VDEV ") + tgt.label + ctx.diag_suffix();
        return false;
      }
    }
  }

  dptx.teardown(ctx, log, [&]() { mon.poll(ctx, {}, log); });
  mon.teardown(ctx, log);
  emit(log, std::string("radio: dual-probe: RESULT=") + (all_ok ? "PASS" : "WARN"));
  return all_ok;
}

} // namespace qca
