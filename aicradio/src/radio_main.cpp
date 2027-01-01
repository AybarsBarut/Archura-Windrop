// SPDX-License-Identifier: GPL-2.0-only
#include "pipe_server.h"
#include "awdl_fcs.h"
#include "awdl_policy.h"
#include "awdl_tx_window.h"
#include "aic8800dc_device.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstring>
#include <deque>
#include <filesystem>
#include <map>
#include <mutex>
#include <span>
#include <string>
#include <thread>
#include <vector>

using Mac = std::array<uint8_t, 6>;
using Clock = std::chrono::steady_clock;

static std::atomic<bool> stopping{false};
static BOOL WINAPI stop_handler(DWORD) { stopping = true; return TRUE; }

static std::span<const uint8_t> mpdu(std::span<const uint8_t> p) {
  if (p.size() < 8 || p[0] != 0) return {};
  size_t n = p[2] + 256u * p[3];
  // 12-bit AIC USB length including the host descriptor and alignment.
  if (n < 8 || n > p.size() || p.size() - n < 24 || p.size() - n > 4056) return {};
  return p.subspan(n);
}

static std::array<uint8_t, 33> build_addba_decline(const awdl::AddbaRequest &req, const Mac &own,
                                                   uint16_t seq) {
  std::array<uint8_t, 33> r{};
  r[0] = 0xD0u;
  std::memcpy(r.data() + 4, req.peer, 6);
  std::memcpy(r.data() + 10, own.data(), 6);
  std::memcpy(r.data() + 16, req.bssid, 6);
  const uint16_t sc = static_cast<uint16_t>((seq & 0x0FFFu) << 4);
  r[22] = static_cast<uint8_t>(sc & 0xFFu);
  r[23] = static_cast<uint8_t>(sc >> 8);
  r[24] = 3u;  // Category: Block Ack
  r[25] = 1u;  // Action: ADDBA Response
  r[26] = req.token;
  r[27] = 37u; // Status: Request declined
  r[28] = 0u;
  const uint16_t params = static_cast<uint16_t>((req.immediate ? 2u : 0u) |
                                                ((req.tid & 0x0Fu) << 2) |
                                                ((req.window & 0x3FFu) << 6));
  r[29] = static_cast<uint8_t>(params & 0xFFu);
  r[30] = static_cast<uint8_t>(params >> 8);
  return r;
}

static void dump_nxmac_regs(Aic8800DcDevice &dev, const char *tag, const Mac &want) {
  uint32_t ver1 = 0, mlo = 0, mhi = 0, mmlo = 0, mmhi = 0, blo = 0, bhi = 0, c1 = 0, rxc = 0;
  std::string e;
  const bool ok =
      dev.read_reg(0x40320004u, ver1, e) &&
      dev.read_reg(0x40320010u, mlo, e) &&
      dev.read_reg(0x40320014u, mhi, e) &&
      dev.read_reg(0x40320018u, mmlo, e) &&
      dev.read_reg(0x4032001Cu, mmhi, e) &&
      dev.read_reg(0x40320020u, blo, e) &&
      dev.read_reg(0x40320024u, bhi, e) &&
      dev.read_reg(0x4032004Cu, c1, e) &&
      dev.read_reg(0x40320060u, rxc, e);
  if (!ok) {
    std::printf("nxmac(%s): read failed: %s\n", tag, e.c_str());
    return;
  }
  std::printf(
      "nxmac(%s): want=%02x:%02x:%02x:%02x:%02x:%02x ver1=0x%08x "
      "mac=%02x:%02x:%02x:%02x:%02x:%02x mask=%08x/%04x bssid=%08x/%04x "
      "cntrl1=0x%08x(disResp=0x%x) rxcntrl=0x%08x\n",
      tag,
      want[0], want[1], want[2], want[3], want[4], want[5],
      ver1,
      mlo & 0xFFu, (mlo >> 8) & 0xFFu, (mlo >> 16) & 0xFFu, (mlo >> 24) & 0xFFu,
      mhi & 0xFFu, (mhi >> 8) & 0xFFu,
      mmlo, mmhi & 0xFFFFu, blo, bhi & 0xFFFFu,
      c1, (c1 >> 8) & 7u, rxc);
}

static bool is_unicast_awdl_data(const std::vector<uint8_t> &f) {
  return f.size() >= 24u && (f[0] & 0x0Cu) == 0x08u && (f[4] & 1u) == 0u &&
         std::memcmp(f.data() + 16, rwnx::kAwdlBssid.data(), 6) == 0;
}

static bool is_multicast_awdl_data(const std::vector<uint8_t> &f) {
  return f.size() >= 24u && (f[0] & 0x0Cu) == 0x08u && (f[4] & 1u) != 0u &&
         std::memcmp(f.data() + 16, rwnx::kAwdlBssid.data(), 6) == 0;
}

int main(int argc, char **argv) {
  if (argc == 2 && std::string(argv[1]) == "--self-test") {
    std::array<uint8_t, 32> p{};
    if (!mpdu(p).empty()) return 1;
    p[2] = 8;
    if (mpdu(p).size() != 24) return 1;
    p[2] = 33;
    if (!mpdu(p).empty()) return 1;
    awdl::AddbaRequest req{};
    req.token = 7;
    req.tid = 0;
    req.immediate = true;
    req.window = 64;
    const Mac own = {0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
    const auto decl = build_addba_decline(req, own, 42);
    if (decl[0] != 0xD0u || decl[24] != 3u || decl[25] != 1u || decl[26] != 7u || decl[27] != 37u) {
      return 1;
    }
    std::vector<uint8_t> u(32, 0u);
    u[0] = 0x88u; u[4] = 0x02u;
    std::memcpy(u.data() + 16, rwnx::kAwdlBssid.data(), 6);
    if (!is_unicast_awdl_data(u) || is_multicast_awdl_data(u)) return 1;
    u[4] = 0x33u;
    if (is_unicast_awdl_data(u) || !is_multicast_awdl_data(u)) return 1;
    return 0;
  }
  if (argc != 4 && argc != 6) return 2;
  if (std::string(argv[1]) != "6" || std::string(argv[2]) != "--width" ||
      std::string(argv[3]) != "20") return 2;
  std::string selected_instance_id;
  if (argc == 6) {
    if (std::string(argv[4]) != "--instance" || argv[5][0] == '\0') return 2;
    selected_instance_id = argv[5];
  }

  setvbuf(stdout, nullptr, _IONBF, 0);
  SetConsoleCtrlHandler(stop_handler, TRUE);
  PipeServer pipe(RADIO_LINK_PIPE_NAME, [] { return stopping.load(); }, false);
  if (!pipe.valid()) { puts("bring-up failed: radio pipe unavailable"); return 1; }

  constexpr uint8_t kChannel = 6u;
  constexpr unsigned kMaxRetryAttempts = 20u;
  constexpr size_t kMaxRetryQueue = 64u;
  constexpr auto kRetryLifetime = std::chrono::milliseconds(1600);
  constexpr auto kRetrySpacing = std::chrono::milliseconds(10);

  std::mutex lock;
  Mac filter = rwnx::kAwdlBssid;

  std::atomic<unsigned long long> rx{0}, addressed{0}, actions{0}, duplicates{0}, truncated{0};
  std::atomic<unsigned long long> rx_self{0}, to_us_data{0}, to_us_qos_null{0}, to_us_addba{0};
  std::atomic<unsigned long long> to_us_other{0}, to_us_retry{0}, to_us_pm{0};
  std::atomic<unsigned long long> to_us_amsdu{0}, to_us_rfc1042{0}, addba_declined{0};
  const bool trace_tcp = [] {
    const char *v = std::getenv("WINDROP_AIC_TRACE_TCP");
    return v && v[0] == '1';
  }();
  std::atomic<unsigned> tcp_trace_count{0};

  struct Seen {
    Mac sender{};
    uint16_t sequence = 0;
    uint8_t tid = 0;
    ULONGLONG when = 0;
  };
  std::array<Seen, 256> history{};
  Seen last_addba{};

  struct TxItem {
    std::vector<uint8_t> frame;
    bool internal_mgmt = false;
    bool is_retry = false;
  };
  struct RetryEntry {
    std::vector<uint8_t> frame;
    Mac dst{};
    Clock::time_point expires{};
    Clock::time_point retry_after{};
    Clock::time_point awake_until{};
    unsigned attempts_left = 0;
  };
  struct McastPending {
    std::vector<uint8_t> frame;
    Clock::time_point expires{};
    bool valid = false;
  };

  std::mutex tx_q_mtx;
  std::condition_variable tx_q_cv;
  std::deque<TxItem> tx_q;
  std::deque<RetryEntry> retry_q;
  std::deque<McastPending> mcast_replays;
  Clock::time_point peer_seen_awake_until{};
  Clock::time_point last_mcast_replay_at{};
  awdl::SyncAnchor master_sync{};
  std::map<Mac, awdl::PeerTxWindow> peer_windows;
  std::map<Mac, std::array<uint8_t, 16>> logged_slots;
  awdl::TcpAckTracker tcp_acks{};

  std::mutex dev_mtx;
  std::atomic<uint16_t> local_seq{1};

  std::atomic<unsigned long long> tx{0}, done{0};
  std::atomic<unsigned long long> tx_u_sent{0}, tx_u_ack{0}, tx_u_noack{0};
  std::atomic<unsigned long long> tx_u_retry_sent{0}, tx_u_retry_ack{0}, tx_u_expired{0};
  std::atomic<unsigned long long> tx_mcast_replayed{0}, tx_g_sent{0};
  std::atomic<uint32_t> last_u_status{0};

  Aic8800DcDevice dev;
  AicOpenOptions opts;
  opts.instance_id = selected_instance_id;
  wchar_t path[MAX_PATH];
  auto count = GetModuleFileNameW(nullptr, path, MAX_PATH);
  if (!count || count >= MAX_PATH) return 1;
  const auto exe_dir = std::filesystem::path(path).parent_path();
  const auto flat_fw = exe_dir / "firmware";
  const auto nested_fw = flat_fw / "aic8800DC";
  if (std::filesystem::is_regular_file(flat_fw / "fmacfw_patch_8800dc_u02.bin")) {
    opts.fw_dir = flat_fw.string();
  } else if (std::filesystem::is_regular_file(nested_fw / "fmacfw_patch_8800dc_u02.bin")) {
    opts.fw_dir = nested_fw.string();
  } else {
    opts.fw_dir = flat_fw.string();
  }
  std::string error;
  if (!dev.open_and_init(opts, error)) {
    std::printf("bring-up failed: %s\n", error.c_str());
    return 1;
  }

  Mac address = dev.info().efuse_mac;
  address[0] = (address[0] | 2u) & 0xFEu;
  if (!dev.start_monitor(kChannel, address, true, rwnx::kRxFilterMonitorPromisc, error)) {
    std::printf("bring-up failed: %s\n", error.c_str());
    return 1;
  }
  dump_nxmac_regs(dev, "init", address);

  auto emit_rx_frame = [&](const uint8_t *frame, size_t n, int8_t rssi) {
    if (n < 24 || n > RADIO_LINK_MAX_PAYLOAD - 10) return;
    std::vector<uint8_t> msg(n + 10);
    msg[2] = 10;
    msg[4] = 0x22;
    msg[9] = static_cast<uint8_t>(rssi);
    std::memcpy(msg.data() + 10, frame, n);
    if (pipe.send(RADIO_LINK_RX, msg)) ++rx;
  };

  auto emit_rx_with_amsdu_unwrap = [&](const uint8_t *frame, size_t n, int8_t rssi, bool to_us) {
    if (n >= 26 && (frame[0] & 0x8Cu) == 0x88u) {
      const uint16_t fc = rwnx::get_u16(frame);
      const size_t qos_off = ((fc & 0x0300u) == 0x0300u) ? 30u : 24u;
      const size_t hdr_len = qos_off + 2u + ((fc & 0x8000u) ? 4u : 0u);
      if (n > hdr_len + 14u && (frame[qos_off] & 0x80u) != 0) {
        if (to_us) ++to_us_amsdu;
        size_t off = hdr_len;
        unsigned emitted = 0;
        std::vector<uint8_t> mpdu_buf;
        while (off + 14u <= n) {
          const size_t sub_len = (static_cast<size_t>(frame[off + 12]) << 8) | frame[off + 13];
          if (sub_len == 0 || off + 14u + sub_len > n) break;
          const uint8_t *sub_ptr = frame + off + 14u;
          size_t clean_len = sub_len;
          size_t skip = 0, inner_len = 0;
          if (awdl::unwrap_rfc1042_awdl(sub_ptr, sub_len, skip, inner_len)) {
            if (to_us) ++to_us_rfc1042;
            sub_ptr += skip;
            clean_len = inner_len;
          }
          mpdu_buf.resize(hdr_len + clean_len);
          std::memcpy(mpdu_buf.data(), frame, hdr_len);
          mpdu_buf[qos_off] &= static_cast<uint8_t>(~0x80u);
          std::memcpy(mpdu_buf.data() + hdr_len, sub_ptr, clean_len);
          emit_rx_frame(mpdu_buf.data(), mpdu_buf.size(), rssi);
          ++emitted;
          const size_t step = (14u + sub_len + 3u) & ~size_t(3u);
          if (off + step > n) break;
          off += step;
        }
        if (emitted > 0) return;
      } else if (n > hdr_len + 16u) {
        size_t skip = 0, inner_len = 0;
        if (awdl::unwrap_rfc1042_awdl(frame + hdr_len, n - hdr_len, skip, inner_len)) {
          if (to_us) ++to_us_rfc1042;
          std::vector<uint8_t> mpdu_buf(hdr_len + inner_len);
          std::memcpy(mpdu_buf.data(), frame, hdr_len);
          std::memcpy(mpdu_buf.data() + hdr_len, frame + hdr_len + skip, inner_len);
          emit_rx_frame(mpdu_buf.data(), mpdu_buf.size(), rssi);
          return;
        }
      }
    }
    emit_rx_frame(frame, n, rssi);
  };

  std::mutex err_mtx;
  std::string rx_error;
  dev.set_error_callback([&](const std::string &msg) {
    {
      std::lock_guard elk(err_mtx);
      if (rx_error.empty()) rx_error = msg;
    }
    stopping = true;
    tx_q_cv.notify_all();
  });

  dev.set_rx_callback([&](const rwnx::ParsedRxData &r) {
    if (!pipe.connected() || !r.frame || r.fcs_err || r.frame_len < 24 ||
        r.frame_len > RADIO_LINK_MAX_PAYLOAD - 10) return;
    if (r.frame_len != r.frm_len) { ++truncated; return; }

    size_t n = awdl::strip_valid_fcs(r.frame, r.frame_len);
    if (n < 24) return;

    const auto now_tp = Clock::now();
    Mac own_copy{};
    bool to_us = false;
    bool wake_tx = false;
    {
      std::lock_guard guard(lock);
      own_copy = address;
      if (std::memcmp(own_copy.data(), r.frame + 10, 6) == 0) { ++rx_self; return; }
      if (filter != Mac{} && std::memcmp(filter.data(), r.frame + 16, 6) != 0) return;
      to_us = (std::memcmp(own_copy.data(), r.frame + 4, 6) == 0);
      if (to_us) {
        ++addressed;
        if (r.frame[1] & 0x08u) ++to_us_retry;
        if (r.frame[1] & 0x10u) ++to_us_pm;
      }

      // Decline incoming ADDBA requests immediately (status 37) so iPhone stays on single MPDUs.
      if (to_us) {
        awdl::AddbaRequest req{};
        if (awdl::parse_addba_request(r.frame, n, own_copy.data(), &req)) {
          ++to_us_addba;
          uint16_t seq = rwnx::get_u16(r.frame + 22);
          Mac peer_mac{};
          std::memcpy(peer_mac.data(), req.peer, 6);
          auto now_ms = GetTickCount64();
          if ((r.frame[1] & 8u) && last_addba.when && now_ms - last_addba.when < 500 &&
              last_addba.sequence == seq && last_addba.sender == peer_mac &&
              last_addba.tid == req.token) {
            ++duplicates;
            return;
          }
          last_addba = {peer_mac, seq, req.token, now_ms};
          auto decl = build_addba_decline(req, own_copy, local_seq.fetch_add(1u));
          {
            std::lock_guard qlk(tx_q_mtx);
            if (tx_q.size() < 256) {
              tx_q.push_front(TxItem{std::vector<uint8_t>(decl.begin(), decl.end()), true, false});
            }
          }
          tx_q_cv.notify_one();
          ++addba_declined;
          return;
        }
      }

      const uint8_t type = (r.frame[0] >> 2) & 0x03u;
      const uint8_t subtype = (r.frame[0] >> 4) & 0x0Fu;
      auto summary = rwnx::classify_80211_frame(r.frame, n);

      if (summary.cls == rwnx::FrameClass::AwdlPsf || summary.cls == rwnx::FrameClass::AwdlMif) {
        ++actions;
        std::lock_guard qlk(tx_q_mtx);
        master_sync.parse_tlv4(r.frame, n, now_tp);
        if (peer_windows.size() >= 64u && peer_windows.find(summary.addr2) == peer_windows.end()) {
          std::erase_if(peer_windows, [&](const auto &kv) { return !kv.second.valid(now_tp); });
          if (peer_windows.size() >= 64u) peer_windows.erase(peer_windows.begin());
        }
        auto &w = peer_windows[summary.addr2];
        w.note_frame(r.frame, n, now_tp);
        if (w.sampled == Clock::time_point{}) w.inherit_sync(master_sync);
        // Peer just transmitted on channel 6 -> awake right now!
        peer_seen_awake_until = now_tp + std::chrono::milliseconds(10);
        for (auto &re : retry_q) {
          if (re.dst == summary.addr2) {
            re.awake_until = now_tp + std::chrono::milliseconds(10);
            re.retry_after = std::min(re.retry_after, now_tp);
            wake_tx = true;
          }
        }
        if (!mcast_replays.empty()) {
          wake_tx = true;
        }
        uint8_t seq_arr[16]{};
        if (awdl::peer_sequence(r.frame, n, seq_arr)) {
          std::array<uint8_t, 16> cur{};
          std::memcpy(cur.data(), seq_arr, 16);
          auto it = logged_slots.find(summary.addr2);
          if (it == logged_slots.end() || it->second != cur) {
            if (logged_slots.size() >= 64u && it == logged_slots.end()) {
              logged_slots.erase(logged_slots.begin());
            }
            logged_slots[summary.addr2] = cur;
            unsigned ch6_cnt = 0;
            for (uint8_t c : cur) if (c == kChannel) ++ch6_cnt;
            std::printf("awdl-peer %02x:%02x:%02x:%02x:%02x:%02x ch6_slots=%u/16 "
                        "slots=%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u rssi=%d\n",
                        summary.addr2[0], summary.addr2[1], summary.addr2[2],
                        summary.addr2[3], summary.addr2[4], summary.addr2[5], ch6_cnt,
                        cur[0], cur[1], cur[2], cur[3], cur[4], cur[5], cur[6], cur[7],
                        cur[8], cur[9], cur[10], cur[11], cur[12], cur[13], cur[14], cur[15],
                        static_cast<int>(r.best_rssi()));
          }
        }
      }

      if (to_us) {
        if (type == 2u && (subtype == 0x0Cu || subtype == 0x04u)) {
          ++to_us_qos_null;
        } else if (type == 2u) {
          ++to_us_data;
        } else {
          ++to_us_other;
        }
      }

      if (summary.cls == rwnx::FrameClass::AwdlData) {
        if (to_us) {
          const bool pm = (r.frame[1] & 0x10u) != 0u;
          std::lock_guard qlk(tx_q_mtx);
          peer_windows[summary.addr2].note_data_rx(now_tp, pm);
          if (tcp_acks.note_peer_rx(r.frame, n)) {
            std::erase_if(retry_q, [&](const RetryEntry &re) {
              return tcp_acks.is_outbound_acked(re.frame.data(), re.frame.size());
            });
          }
          if (!pm) {
            for (auto &re : retry_q) {
              if (re.dst == summary.addr2) {
                re.awake_until = now_tp + std::chrono::milliseconds(8);
                re.retry_after = std::min(re.retry_after, now_tp);
                wake_tx = true;
              }
            }
          }
        }
        // Only suppress explicit retries, keyed by transmitter, sequence/fragment and QoS TID.
        uint16_t seq = rwnx::get_u16(r.frame + 22);
        uint8_t tid = (r.frame[0] & 0x80u) && n >= 26 ? r.frame[24] & 15u : 16u;
        auto &last = history[(seq >> 4) % history.size()];
        auto now_ms = GetTickCount64();
        if ((r.frame[1] & 8u) && last.when && now_ms - last.when < 500 && last.sequence == seq &&
            last.sender == summary.addr2 && last.tid == tid) {
          ++duplicates;
          if (wake_tx) tx_q_cv.notify_one();
          return;
        }
        last = {summary.addr2, seq, tid, now_ms};
        if (to_us && trace_tcp) {
          awdl::TcpSegment seg{};
          if (awdl::parse_awdl_tcp(r.frame, n, seg)) {
            const unsigned c = tcp_trace_count.fetch_add(1u);
            if (c < 50u) {
              std::printf("awdl-tcp RX ports=%u>%u flags=0x%02x seq=%u ack=%u bytes=%u fc=0x%02x retry=%u pm=%u rssi=%d\n",
                          seg.source, seg.destination, seg.flags, seg.sequence, seg.acknowledgment,
                          seg.payload_bytes, r.frame[0], (r.frame[1] >> 3) & 1u, (r.frame[1] >> 4) & 1u,
                          static_cast<int>(r.best_rssi()));
            }
          }
        }
      }
    }

    if (wake_tx) tx_q_cv.notify_one();
    emit_rx_with_amsdu_unwrap(r.frame, n, r.best_rssi(), to_us);
  });

  auto stats = [&] {
    const auto tx_sub = tx.load();
    const auto tx_ok = done.load();
    std::printf(
        "rx: %llu frames, %llu addressed to us, %llu AWDL action frames, %llu forwarded, %llu duplicates, %llu truncated\n",
        dev.total_rx_data_pkts(), addressed.load(), actions.load(), rx.load(), duplicates.load(), truncated.load());
    std::printf(
        "rx-detail: data=%llu qos_null=%llu addba=%llu(decl=%llu) other=%llu retry=%llu pm=%llu amsdu=%llu rfc1042=%llu self=%llu\n",
        to_us_data.load(), to_us_qos_null.load(), to_us_addba.load(), addba_declined.load(),
        to_us_other.load(), to_us_retry.load(), to_us_pm.load(),
        to_us_amsdu.load(), to_us_rfc1042.load(), rx_self.load());
    std::printf("tx: %llu submitted, %llu done, %llu failed\n", tx_sub, tx_ok, tx_sub - tx_ok);
    std::printf(
        "tx-detail: unicast=%llu(ack=%llu noack=%llu retry=%llu/%llu exp=%llu last_st=0x%08x) group=%llu(mcast_rep=%llu)\n",
        tx_u_sent.load(), tx_u_ack.load(), tx_u_noack.load(),
        tx_u_retry_ack.load(), tx_u_retry_sent.load(), tx_u_expired.load(),
        last_u_status.load(), tx_g_sent.load(), tx_mcast_replayed.load());
  };

  std::string tx_error;
  std::thread tx_worker([&] {
    auto last_stats = Clock::now();
    while (!stopping.load()) {
      TxItem item{};
      RetryEntry active_retry{};
      bool has_retry_meta = false;

      {
        std::unique_lock qlk(tx_q_mtx);
        auto now_tp = Clock::now();

        auto pick_work = [&]() -> bool {
          now_tp = Clock::now();
          // Purge expired / already-TCP-acked retries
          tx_u_expired.fetch_add(std::erase_if(retry_q, [&](const RetryEntry &re) {
            return now_tp >= re.expires;
          }));
          std::erase_if(retry_q, [&](const RetryEntry &re) {
            return tcp_acks.is_outbound_acked(re.frame.data(), re.frame.size());
          });

          if (!tx_q.empty()) {
            item = std::move(tx_q.front());
            tx_q.pop_front();
            return true;
          }

          // Check window-ready unicast retries
          for (auto it = retry_q.begin(); it != retry_q.end(); ++it) {
            if (it->retry_after > now_tp) continue;
            bool ready = (now_tp < it->awake_until);
            if (!ready) {
              auto pw = peer_windows.find(it->dst);
              if (pw != peer_windows.end()) {
                awdl::PeerTxWindow w = pw->second;
                if (w.sampled == Clock::time_point{}) w.inherit_sync(master_sync);
                if (w.valid(now_tp) && w.has_channel(kChannel)) {
                  ready = w.can_send(now_tp, kChannel, false);
                } else {
                  ready = true;
                }
              } else {
                ready = true;
              }
            }
            if (ready) {
              active_retry = std::move(*it);
              retry_q.erase(it);
              item.frame = active_retry.frame;
              item.is_retry = true;
              has_retry_meta = true;
              return true;
            }
          }

          // Replay stashed multicast mDNS data as soon as a peer is awake on ch 6.
          std::erase_if(mcast_replays, [&](const McastPending &m) {
            return now_tp >= m.expires;
          });
          if (!mcast_replays.empty() &&
              now_tp - last_mcast_replay_at >= std::chrono::milliseconds(15)) {
            bool any_open = (now_tp < peer_seen_awake_until);
            if (!any_open) {
              for (auto &[pmac, w_ref] : peer_windows) {
                awdl::PeerTxWindow w = w_ref;
                if (w.sampled == Clock::time_point{}) w.inherit_sync(master_sync);
                if (w.valid(now_tp) && w.can_send(now_tp, kChannel, false)) {
                  any_open = true;
                  break;
                }
              }
            }
            if (any_open) {
              item.frame = std::move(mcast_replays.front().frame);
              item.internal_mgmt = true;
              mcast_replays.pop_front();
              last_mcast_replay_at = now_tp;
              tx_mcast_replayed.fetch_add(1u);
              return true;
            }
          }
          return false;
        };

        if (!pick_work()) {
          tx_q_cv.wait_for(qlk, std::chrono::milliseconds(8), [&] {
            return stopping.load() || !tx_q.empty();
          });
          if (stopping.load()) break;
          if (!pick_work()) {
            const auto now = Clock::now();
            if (now - last_stats >= std::chrono::seconds(5)) {
              last_stats = now;
              qlk.unlock();
              stats();
            }
            continue;
          }
        }
      }

      // Track outbound TCP seq & supersede stale retries for same TCP seq
      const bool is_unicast = item.frame.size() >= 10u && (item.frame[4] & 1u) == 0u;
      const bool u_data = is_unicast_awdl_data(item.frame);
      if (u_data && !item.is_retry) {
        awdl::TcpSegment tx_tcp{};
        if (awdl::parse_awdl_tcp(item.frame.data(), item.frame.size(), tx_tcp)) {
          std::lock_guard qlk(tx_q_mtx);
          tcp_acks.note_local_tx(tx_tcp);
          if (tx_tcp.payload_bytes > 0) {
            const uint32_t key = awdl::TcpAckTracker::flow_key(tx_tcp.source, tx_tcp.destination);
            std::erase_if(retry_q, [&](const RetryEntry &re) {
              awdl::TcpSegment old_tcp{};
              return awdl::parse_awdl_tcp(re.frame.data(), re.frame.size(), old_tcp) &&
                     old_tcp.payload_bytes > 0 &&
                     awdl::TcpAckTracker::flow_key(old_tcp.source, old_tcp.destination) == key &&
                     old_tcp.sequence == tx_tcp.sequence;
            });
          }
        }
      }

      // If multicast AWDL data (mDNS) is sent while all known peers are off channel 6,
      // stash one copy to replay as soon as a peer's channel-6 slot opens.
      if (!item.internal_mgmt && is_multicast_awdl_data(item.frame)) {
        std::lock_guard qlk(tx_q_mtx);
        const auto now_tp = Clock::now();
        bool any_peer = false, any_open = false;
        for (auto &[pmac, w_ref] : peer_windows) {
          awdl::PeerTxWindow w = w_ref;
          if (w.sampled == Clock::time_point{}) w.inherit_sync(master_sync);
          if (w.valid(now_tp) && w.has_channel(kChannel)) {
            any_peer = true;
            if (w.can_send(now_tp, kChannel, false)) any_open = true;
          }
        }
        if (any_peer && !any_open) {
          if (mcast_replays.size() >= 4u) mcast_replays.pop_front();
          mcast_replays.push_back(
              McastPending{item.frame, now_tp + std::chrono::milliseconds(1500), true});
        }
      }

      AicTxResult result{};
      {
        std::lock_guard dlk(dev_mtx);
        result = dev.send_raw_frame(item.frame.data(), item.frame.size(), rwnx::TxPathMode::CfmRing,
                                    rwnx::kTxuCntrlMgmt | rwnx::kTxuCntrlMgmtNoCck, 0, 100);
      }
      if (!result.usb_ok) {
        tx_error = result.error;
        stopping = true;
        break;
      }
      const auto ntx = tx.fetch_add(1u) + 1u;
      if (result.cfm_received && result.cfm.tx_done()) done.fetch_add(1u);

      if (is_unicast) {
        tx_u_sent.fetch_add(1u);
        if (item.is_retry) tx_u_retry_sent.fetch_add(1u);
        const bool acked = result.cfm_received && result.cfm.acknowledged();
        if (result.cfm_received) last_u_status.store(result.cfm.status);
        if (acked) {
          tx_u_ack.fetch_add(1u);
          if (item.is_retry) tx_u_retry_ack.fetch_add(1u);
        } else {
          tx_u_noack.fetch_add(1u);
          // Re-enqueue unacked unicast AWDL data for the peer's next channel-6 window.
          if (u_data) {
            const auto now_tp = Clock::now();
            std::lock_guard qlk(tx_q_mtx);
            if (!tcp_acks.is_outbound_acked(item.frame.data(), item.frame.size())) {
              if (retry_q.size() < kMaxRetryQueue) {
                if (has_retry_meta) {
                  if (active_retry.attempts_left > 1 && now_tp < active_retry.expires) {
                    --active_retry.attempts_left;
                    active_retry.retry_after = now_tp + kRetrySpacing;
                    active_retry.awake_until = {};
                    retry_q.push_front(std::move(active_retry));
                  } else {
                    tx_u_expired.fetch_add(1u);
                  }
                } else {
                  RetryEntry re{};
                  re.frame = item.frame;
                  re.frame[1] |= 0x08u; // 802.11 Retry bit
                  std::memcpy(re.dst.data(), re.frame.data() + 4, 6);
                  re.expires = now_tp + kRetryLifetime;
                  re.retry_after = now_tp + kRetrySpacing;
                  re.attempts_left = kMaxRetryAttempts;
                  retry_q.push_back(std::move(re));
                }
              } else {
                tx_u_expired.fetch_add(1u);
              }
            }
          }
        }
        if (trace_tcp) {
          awdl::TcpSegment seg{};
          if (awdl::parse_awdl_tcp(item.frame.data(), item.frame.size(), seg)) {
            const unsigned c = tcp_trace_count.fetch_add(1u);
            if (c < 50u) {
              std::printf("awdl-tcp TX%s ports=%u>%u flags=0x%02x seq=%u ack=%u bytes=%u cfm=%u st=0x%08x acked=%u lat=%.1fms\n",
                          item.is_retry ? "(R)" : "",
                          seg.source, seg.destination, seg.flags, seg.sequence, seg.acknowledgment,
                          seg.payload_bytes, result.cfm_received ? 1u : 0u, result.cfm.status,
                          acked ? 1u : 0u, result.latency_ms);
            }
          }
        }
      } else {
        tx_g_sent.fetch_add(1u);
      }

      const auto now = Clock::now();
      if (ntx == 1 || ntx % 100 == 0 || now - last_stats >= std::chrono::seconds(5)) {
        last_stats = now;
        stats();
      }
    }
  });

  puts("ready on channel 6, waiting for a client");
  if (stopping.load() || !pipe.wait_for_client() ||
      !pipe.send_hello({RADIO_LINK_VERSION, kChannel, 20, {0, 0}})) {
    stopping = true;
    tx_q_cv.notify_all();
    tx_worker.join();
    dev.close();
    std::lock_guard elk(err_mtx);
    if (!rx_error.empty()) {
      std::printf("radio failed: %s\n", rx_error.c_str());
    }
    return 1;
  }
  puts("client connected");

  radio_link_header h{};
  while (!stopping && pipe.read_exact(&h, sizeof h)) {
    if (h.length > RADIO_LINK_MAX_PAYLOAD) break;
    std::vector<uint8_t> p(h.length);
    if (h.length && !pipe.read_exact(p.data(), h.length)) break;
    if (h.type == RADIO_LINK_SET_BSSID_FILTER && p.size() == 6) {
      std::lock_guard guard(lock);
      std::memcpy(filter.data(), p.data(), 6);
    } else if (h.type == RADIO_LINK_SET_ADDRESS && p.size() == 6) {
      Mac next{};
      std::memcpy(next.data(), p.data(), 6);
      if (next == address || next == Mac{} || (next[0] & 1u)) continue;
      {
        std::lock_guard dlk(dev_mtx);
        if (!dev.start_monitor(kChannel, next, true, rwnx::kRxFilterMonitorPromisc, error)) break;
        dump_nxmac_regs(dev, "set-address", next);
      }
      {
        std::lock_guard guard(lock);
        address = next;
      }
      {
        std::lock_guard qlk(tx_q_mtx);
        retry_q.clear();
        mcast_replays.clear();
        tcp_acks.clear();
      }
      puts("monitor address configured");
    } else if (h.type == RADIO_LINK_SET_CHANNEL && p.size() == 1) {
      if (p[0] != kChannel) { error = "only channel 6 is supported"; break; }
    } else if (h.type == RADIO_LINK_TX) {
      auto f = mpdu(p);
      if (f.empty()) continue;
      {
        std::lock_guard qlk(tx_q_mtx);
        if (tx_q.size() < 256) {
          tx_q.push_back(TxItem{std::vector<uint8_t>(f.begin(), f.end()), false, false});
        }
      }
      tx_q_cv.notify_one();
    }
  }

  stopping = true;
  tx_q_cv.notify_all();
  if (tx_worker.joinable()) tx_worker.join();
  pipe.drop_client();
  dev.close();
  stats();
  if (error.empty()) {
    std::lock_guard elk(err_mtx);
    if (!rx_error.empty()) error = rx_error;
  }
  if (error.empty() && !tx_error.empty()) error = tx_error;
  if (!error.empty()) {
    std::printf("radio failed: %s\n", error.c_str());
    return 1;
  }
  return 0;
}
