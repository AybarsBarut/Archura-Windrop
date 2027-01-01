// SPDX-License-Identifier: GPL-2.0-only
/*
 * mtkradio: user-mode MediaTek MT7922 / MT7921 radio daemon for windrop / winawdl.
 *
 * Modes:
 *   mtkradio --probe                     Safe test: open regproxy, read chip ID & driver-own
 *   mtkradio --reset                     CBTOP RGU whole-path Wi-Fi subsystem reset
 *   mtkradio --boot-test [ch] [--width]  Boot firmware, tune, sniff 802.11/AWDL frames for 10s
 *   mtkradio <channel> [--width 20|40|80] [--country CC] [--firmware DIR]
 *            [--sta-config FILE] [--run-for SECONDS] [--verbose]
 *                                        Serve \\.\pipe\winawdl-radio for awdld / windrop
 *
 * With --sta-config the radio also runs a 5 GHz Wi-Fi station beside AWDL
 * (Concurrent mode): iwxradio's WifiStation through MtkStation (mtk_station.h)
 * with mtradio's host-side CCMP. When the router is on another channel than
 * AWDL, the scheduler time-shares the single channel in step with awdld's
 * 16-entry channel sequence, naming the router's channel in the away entries
 * (iwxradio's coex_plan.h). stdin takes "scan [SSID hex]" and "rejoin" from
 * WinDropService.
 */
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <timeapi.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cctype>
#include <chrono>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <map>
#include <memory>
#include <mutex>
#include <span>
#include <string>
#include <thread>
#include <vector>

#include "awdl_follow.h"
#include "awdl_peer_table.h"
#include "awdl_policy.h"
#include "awdl_schedule.h"
#include "coex_plan.h"
#include "mtk_dev.h"
#include "mtk_sniffer.h"
#include "mtk_station.h"
#include "mtk_scan.h"
#include "pipe_server.h"
#include "plat.h"
#include "radio_link.h"
#include "rx_ba_reorder.h"
#include "wifi_scan_policy.h"
#include "wifi_sta.h"

namespace {

using Clock = std::chrono::steady_clock;

std::atomic<bool> g_stop{false};
std::atomic<bool> g_quit_requested{false};
std::atomic<bool> g_suspend_requested{false};
bool stopping() { return g_stop.load() || g_suspend_requested.load(); }

BOOL WINAPI on_console(DWORD) {
  g_quit_requested = true;
  return TRUE;
}

void log_line(const std::string &line) {
  SYSTEMTIME t;
  GetLocalTime(&t);
  std::fprintf(stderr, "%02u:%02u:%02u.%03u mtkradio: %s\n", t.wHour, t.wMinute, t.wSecond,
               t.wMilliseconds, line.c_str());
  std::fflush(stderr);
}

void log_fmt(const char *fmt, ...) {
  char buf[768];
  va_list ap;
  va_start(ap, fmt);
  std::vsnprintf(buf, sizeof(buf), fmt, ap);
  va_end(ap);
  log_line(buf);
}

std::string mac_str(const uint8_t *m) {
  char s[18];
  std::snprintf(s, sizeof(s), "%02x:%02x:%02x:%02x:%02x:%02x", m[0], m[1], m[2], m[3], m[4], m[5]);
  return s;
}

std::string exe_dir() {
  char path[MAX_PATH] = {};
  GetModuleFileNameA(nullptr, path, MAX_PATH);
  std::string s = path;
  const size_t slash = s.find_last_of("\\/");
  return slash == std::string::npos ? "." : s.substr(0, slash);
}

uint16_t channel_to_mhz(uint8_t ch) {
  if (ch >= 1 && ch <= 13) return static_cast<uint16_t>(2407 + ch * 5);
  if (ch == 14) return 2484;
  return static_cast<uint16_t>(5000 + ch * 5);
}

/* Minimal 18-byte radiotap header carrying channel + dBm signal for awdld. */
#pragma pack(push, 1)
struct MinimalRadiotap {
  uint8_t version;
  uint8_t pad;
  uint16_t length;
  uint32_t present; /* bit 3 = Channel, bit 5 = Antenna signal (dBm) */
  uint16_t freq_mhz;
  uint16_t flags;
  int8_t dbm;
  uint8_t pad2;
};
#pragma pack(pop)

void append_rx_wire(const mtk::RxFrame &f, std::vector<uint8_t> &batch) {
  MinimalRadiotap rt{};
  rt.version = 0;
  rt.length = sizeof(rt);
  rt.present = (1u << 3) | (1u << 5);
  rt.freq_mhz = channel_to_mhz(f.channel);
  rt.flags = (f.channel <= 14) ? 0x00a0u : 0x0140u; /* 2 GHz CCK/OFDM vs 5 GHz OFDM */
  rt.dbm = f.dbm;

  const radio_link_header hdr{static_cast<uint16_t>(RADIO_LINK_RX), 0,
                              static_cast<uint32_t>(sizeof(rt) + f.len)};
  const size_t old_sz = batch.size();
  batch.resize(old_sz + sizeof(hdr) + sizeof(rt) + f.len);
  uint8_t *dst = batch.data() + old_sz;
  std::memcpy(dst, &hdr, sizeof(hdr));
  std::memcpy(dst + sizeof(hdr), &rt, sizeof(rt));
  std::memcpy(dst + sizeof(hdr) + sizeof(rt), f.data, f.len);
}

/* Split an 802.11 QoS Data A-MSDU (QoS Control bit 7 = 0x80) into standard
 * non-A-MSDU QoS Data MPDUs for awdld (owl does not de-aggregate A-MSDUs). */
void append_rx_deamsdu(const mtk::RxFrame &f, std::vector<uint8_t> &batch) {
  if (f.len >= 26 && (f.data[0] & 0xfcu) == 0x88u) {
    const uint16_t fc = static_cast<uint16_t>(f.data[0] | (f.data[1] << 8));
    const size_t qos_off = ((fc & 0x0300u) == 0x0300u) ? 30u : 24u;
    const size_t hdr_len = qos_off + 2u + ((fc & 0x8000u) ? 4u : 0u);
    if (f.len > hdr_len + 14u && (f.data[qos_off] & 0x80u) != 0) {
      std::vector<uint8_t> mpdu;
      size_t off = hdr_len;
      unsigned emitted = 0;
      while (off + 14u <= f.len) {
        const size_t sub_len = (static_cast<size_t>(f.data[off + 12]) << 8) | f.data[off + 13];
        if (sub_len == 0 || off + 14u + sub_len > f.len) break;
        mpdu.resize(hdr_len + sub_len);
        std::memcpy(mpdu.data(), f.data, hdr_len);
        mpdu[qos_off] &= static_cast<uint8_t>(~0x80u); /* clear A-MSDU Present */
        std::memcpy(mpdu.data() + hdr_len, f.data + off + 14u, sub_len);
        append_rx_wire({mpdu.data(), mpdu.size(), f.dbm, f.channel}, batch);
        emitted++;
        const size_t step = (14u + sub_len + 3u) & ~size_t(3u);
        if (off + step > f.len) break;
        off += step;
      }
      if (emitted > 0) return;
    }
  }
  append_rx_wire(f, batch);
}

bool is_awdl_bssid(const uint8_t *frame, size_t len) {
  if (len < 22) return false;
  static constexpr uint8_t kAwdl[6] = {0x00, 0x25, 0x00, 0xff, 0x94, 0x73};
  return std::memcmp(frame + 16, kAwdl, 6) == 0;
}

/* Local messages alongside radio_link_type. */
constexpr uint16_t kStaEthernet = 0x100;   /* Ethernet frame from the TAP adapter */
constexpr uint16_t kScanRequest = 0x101;   /* "scan [SSID hex]" on stdin */
constexpr uint16_t kRejoinRequest = 0x102; /* "rejoin" on stdin */
constexpr uint16_t kBackgroundScan = 0x103; /* "scan-bg [SSID hex]" on stdin */

struct PendingCmd {
  uint16_t type = 0;
  std::vector<uint8_t> payload;
  uint64_t at_us = 0;
};

/* Networks heard in beacons and probe responses, for WinDropService's Wi-Fi list. */
struct BssSeen {
  std::string ssid;
  uint8_t channel = 0;
  int8_t dbm = -127;
  std::string security;
  Clock::time_point seen{};
};

std::string bss_security(const uint8_t *ies, size_t len, uint16_t capability) {
  bool psk = false, sae = false, dot1x = false, rsn = false, owe = false;
  for (size_t i = 0; i + 2 <= len;) {
    const uint8_t id = ies[i], n = ies[i + 1];
    if (i + 2 + n > len) break;
    if (id == 68)
      return sta_wapi::offers_cert(ies + i, 2 + n)
          ? (sta_wapi::offers_psk(ies + i, 2 + n) ? "wapi-mixed" : "wapi-cert")
          : (sta_wapi::offers_psk(ies + i, 2 + n) ? "wapi-psk" : "wapi-unsupported");
    if (id == 48 && n >= 8) {
      rsn = true;
      const uint8_t *r = ies + i + 2;
      size_t o = 2 + 4;
      const unsigned pc = r[o] | (r[o + 1] << 8);
      o += 2 + 4u * pc;
      if (o + 2 <= n) {
        const unsigned ac = r[o] | (r[o + 1] << 8);
        o += 2;
        for (unsigned k = 0; k < ac && o + 4 <= n; k++, o += 4) {
          if (r[o] != 0x00 || r[o + 1] != 0x0f || r[o + 2] != 0xac) continue;
          if (r[o + 3] == 2 || r[o + 3] == 6) psk = true;
          else if (r[o + 3] == 8) sae = true;
          else if (r[o + 3] == 18) owe = true;
          else if (r[o + 3] == 1 || r[o + 3] == 5 || r[o + 3] == 12) dot1x = true;
        }
      }
    }
    i += 2 + n;
  }
  if (rsn) {
    if (psk && sae) return "wpa2/3-psk";
    if (sae) return "wpa3-sae";
    if (psk) return "wpa2-psk";
    if (owe) return "owe";
    if (dot1x) return "802.1x";
    return "rsn";
  }
  return (capability & 0x10) ? "wep" : "open";
}

/* Our AWDL schedule's clock, tracked from the sync TLV (4) of outgoing awdld frames. */
struct AwClock {
  bool valid = false;
  double aw_us = 16 * 1024.0;
  double base_us = 0;
  uint64_t last_note_us = 0;

  void note(uint64_t t_us, unsigned counter, unsigned period_tu) {
    if (period_tu < 8 || period_tu > 64) return;
    aw_us = period_tu * 1024.0;
    const double candidate = static_cast<double>(t_us) - counter * aw_us;
    if (!valid || candidate < base_us || candidate - base_us > 1.5 * aw_us ||
        t_us - last_note_us > 5000000) {
      base_us = candidate;
    }
    valid = true;
    last_note_us = t_us;
  }

  /* The same from the frame's countdown to the next extended AW, which gives the boundary
   * itself; note() is late by up to one AW. */
  void note_exact(uint64_t t_us, unsigned counter, unsigned period_tu, unsigned down_tu,
                  unsigned presence) {
    if (period_tu < 8 || period_tu > 64 || presence < 1 || presence > 8 ||
        down_tu > period_tu * presence + 2) {
      note(t_us, counter, period_tu);
      return;
    }
    aw_us = period_tu * 1024.0;
    const double candidate = static_cast<double>(t_us) + down_tu * 1024.0 -
                             static_cast<double>(counter / presence + 1) * presence * aw_us;
    if (!valid || candidate < base_us || candidate - base_us > 2000.0 ||
        t_us - last_note_us > 5000000) {
      base_us = candidate;
    }
    valid = true;
    last_note_us = t_us;
  }

  unsigned entry(uint64_t t_us) const {
    const double aws = (static_cast<double>(t_us) - (valid ? base_us : 0.0)) / aw_us;
    const int64_t aw = static_cast<int64_t>(aws >= 0 ? aws : aws - 1);
    return static_cast<unsigned>(((aw / 4) % 16 + 16) % 16);
  }
};

bool frame_sync(const uint8_t *f, size_t len, unsigned &counter, unsigned &period_tu,
                unsigned &down_tu, unsigned &presence) {
  for (size_t i = 40; i + 3 <= len;) {
    const size_t n = static_cast<size_t>(f[i + 1]) | (static_cast<size_t>(f[i + 2]) << 8);
    if (i + 3 + n > len) return false;
    const uint8_t *v = f + i + 3;
    if (f[i] == 4 && n >= 31) {
      down_tu = static_cast<unsigned>(v[1] | (v[2] << 8));
      period_tu = static_cast<unsigned>(v[5] | (v[6] << 8));
      presence = v[27] ? v[27] : 4u;
      counter = static_cast<unsigned>(v[29] | (v[30] << 8));
      return true;
    }
    i += 3 + n;
  }
  return false;
}

/* While AirDrop moves no data, Wi-Fi gets 12 of 16 entries (AWDL keeps 4 to stay discoverable). */
constexpr uint8_t kNoPeerAway[16] = {0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1};

} // namespace

int main(int argc, char **argv) {
  SetConsoleCtrlHandler(on_console, TRUE);
  timeBeginPeriod(1);

  bool probe_only = false;
  bool verify_cleanup = false;
  bool reset_only = false;
  bool boot_test = false;
  bool no_block_ack = false;
  bool he80 = false;
  uint8_t channel = 149;
  unsigned width = 80;
  unsigned run_for = 0;
  std::string sta_config_path;
  std::string stated_country; /* empty when the service does not know it */
  mtk::MtkDevice::Options dev_opts;
  dev_opts.firmware_dir = exe_dir() + "\\firmware";

  for (int i = 1; i < argc; i++) {
    const std::string a = argv[i];
    const auto next_val = [&]() -> std::string { return (i + 1 < argc) ? argv[++i] : ""; };
    if (a == "--probe") {
      probe_only = true;
    } else if (a == "--verify-cleanup") {
      verify_cleanup = true;
    } else if (a == "--reset") {
      reset_only = true;
    } else if (a == "--boot-test") {
      boot_test = true;
    } else if (a == "--width") {
      width = static_cast<unsigned>(std::atoi(next_val().c_str()));
    } else if (a == "--firmware" || a == "--fw-dir") {
      dev_opts.firmware_dir = next_val();
    } else if (a == "--country") {
      dev_opts.country = stated_country = next_val();
    } else if (a == "--sta-config") {
      sta_config_path = next_val();
    } else if (a == "--run-for") {
      run_for = static_cast<unsigned>(std::atoi(next_val().c_str()));
    } else if (a == "--verbose") {
      dev_opts.verbose = true;
    } else if (a == "--no-block-ack") {
      no_block_ack = true;
    } else if (a == "--he80") {
      he80 = true;
    } else if (a == "--tap" || a == "--profile" || a == "--mac" || a == "--pipe") {
      (void)next_val(); /* accepted for compatibility with WinDropService */
    } else if (!a.empty() && a[0] >= '0' && a[0] <= '9') {
      const int ch = std::atoi(a.c_str());
      if (ch > 0 && ch <= 233) channel = static_cast<uint8_t>(ch);
    }
  }
  if (channel <= 14) width = 20;

  mtk::MtkDevice dev(log_line);
  dev.set_stop_check(stopping);
  std::string err;

  if (probe_only) {
    if (!dev.probe(err, verify_cleanup)) {
      log_line("PROBE FAILED: " + err);
      return 1;
    }
    log_line(verify_cleanup ? "PROBE RECOVERY OK! MTK cleanup verified."
                            : "PROBE OK! MTK chip ready for bring-up.");
    return 0;
  }

  if (reset_only) {
    if (!dev.hard_reset(err)) {
      log_line("RESET FAILED: " + err);
      return 1;
    }
    return 0;
  }

  if (!dev.open(dev_opts, err)) {
    log_line("bring-up failed: " + err);
    return 1;
  }

  /* Default locally-administered MAC until awdld sends RADIO_LINK_SET_ADDRESS. */
  const uint8_t default_mac[6] = {0x02, 0x79, 0x22, 0xaa, 0xbb, 0xcc};
  if (!dev.start_monitor(channel, width, default_mac)) {
    log_line("bring-up failed: start_monitor failed on ch " + std::to_string(channel));
    return 1;
  }

  if (boot_test) {
    log_line("boot-test: sniffing ch " + std::to_string(channel) + " for 10 seconds...");
    const uint8_t test_awdl_frame[36] = {
        0xd0, 0x00, 0x00, 0x00,                         /* Action (No-Ack) */
        0x00, 0x25, 0x00, 0xff, 0x94, 0x73,             /* DA: AWDL multicast */
        0x02, 0x79, 0x22, 0xaa, 0xbb, 0xcc,             /* SA: our local MAC */
        0x00, 0x25, 0x00, 0xff, 0x94, 0x73,             /* BSSID: AWDL BSSID */
        0x10, 0x00,                                     /* SeqCtl = 1 */
        0x7f, 0x00, 0x17, 0xf2, 0x08, 0x00, 0x00, 0x00, /* Apple AWDL OUI header */
        0x00, 0x00, 0x00, 0x00};
    const bool tx_ok = dev.transmit(test_awdl_frame, sizeof(test_awdl_frame), 6);
    if (dev_opts.verbose) {
      log_line(std::string("test TX injection: ") + (tx_ok ? "queued OK" : "FAILED"));
    }
    uint64_t rx_total = 0, rx_awdl = 0;
    const uint64_t end_ms = GetTickCount64() + 10000;
    while (!stopping() && GetTickCount64() < end_ms) {
      const size_t n = dev.poll([&](const mtk::RxFrame &f) {
        rx_total++;
        if (is_awdl_bssid(f.data, f.len)) rx_awdl++;
      });
      if (n == 0) Sleep(1);
    }
    log_line("boot-test done: total_80211=" + std::to_string(rx_total) +
             " awdl_frames=" + std::to_string(rx_awdl));
    dev.close();
    return 0;
  }

  /* Full winawdl radio link daemon mode */
  PipeServer pipe(RADIO_LINK_PIPE_NAME, stopping, 1u << 19);
  if (!pipe.valid()) {
    log_line("bring-up failed: cannot create named pipe " RADIO_LINK_PIPE_NAME);
    dev.close();
    return 1;
  }

  /* Runtime channel moves and STA record commands use bounded timeouts so
   * timesharing and scans never stall the radio for seconds. MT7921 (0x7961)
   * needs > 500 ms when entering a new 80 MHz calibration subband (e.g. ch 36 /
   * 52 / 100 / 116 / 132), and timing out early causes overlapping switches (#72). */
  const bool is_mt7921 = (dev.chip_id() == 0x7961 || dev.chip_id() == 0x7920);
  dev.move_timeout_ms = is_mt7921 ? 1500u : 500u;
  dev.sta_cmd_timeout_ms = is_mt7921 ? 1000u : 500u;

  std::mutex cmd_mu;
  std::deque<PendingCmd> cmds;
  auto push_cmd = [&](PendingCmd m) {
    std::lock_guard<std::mutex> lk(cmd_mu);
    if (cmds.size() < 4096) cmds.push_back(std::move(m));
  };

  std::array<uint8_t, 6> bssid_filter{};
  bool filter_active = false;
  uint8_t awdl_channel = channel;

  std::thread reader([&]() {
    while (!stopping()) {
      if (!pipe.wait_for_client()) continue;
      log_line("awdld client connected");

      radio_link_hello hello{RADIO_LINK_VERSION, awdl_channel,
                             static_cast<uint8_t>(awdl_channel <= 14 ? 20 : width),
                             {pipe.shm_cap_flag(), 0}};
      pipe.send(RADIO_LINK_HELLO,
                std::span<const uint8_t>(reinterpret_cast<const uint8_t *>(&hello), sizeof(hello)));

      while (!stopping() && pipe.connected()) {
        radio_link_header hdr{};
        if (!pipe.read_exact(&hdr, sizeof(hdr))) break;
        if (hdr.length > RADIO_LINK_MAX_PAYLOAD) break;
        std::vector<uint8_t> payload(hdr.length);
        if (hdr.length && !pipe.read_exact(payload.data(), hdr.length)) break;
        push_cmd({hdr.type, std::move(payload), now_us()});
      }
      log_line("awdld client disconnected");
      pipe.drop_client();
    }
  });

  log_line("ready on channel " + std::to_string(channel) + ", waiting for a client");

  /* Concurrent Wi-Fi station (optional --sta-config). */
  std::unique_ptr<MtkStation> sta_dev;
  std::unique_ptr<WifiStation> sta;
  WifiStation::State published_wifi = WifiStation::State::Idle;
  Clock::time_point running_since{};
  std::thread tap_thread;

  uint64_t awdl_tx_acked = 0, awdl_tx_failed = 0;
  dev.set_tx_status_handler([&](unsigned token, bool acked, unsigned) {
    if (sta_dev && sta_dev->on_tx_status(token, acked)) return;
    if (acked) awdl_tx_acked++;
    else awdl_tx_failed++;
  });

  if (!sta_config_path.empty()) {
    StaConfig cfg;
    std::string cfg_err;
    const bool loaded = cfg.load(sta_config_path, cfg_err);
    /* The file holds the Wi-Fi password: remove once read. */
    DeleteFileA(sta_config_path.c_str());
    if (!loaded) {
      log_line("station config: " + cfg_err);
      log_line("event: wifi failed");
    } else if (cfg.channel <= 14) {
      log_fmt("station: \"%s\" is on 2.4 GHz (channel %u); MT7922/MT7921 Concurrent mode joins only 5 GHz networks beside AirDrop",
              cfg.ssid.c_str(), cfg.channel);
      log_line("event: wifi failed");
    } else {
      cfg.block_ack = true;
      sta_dev = std::make_unique<MtkStation>(dev, log_line);
      sta = std::make_unique<WifiStation>(*sta_dev, log_line);
      if (!sta->start(cfg, cfg_err)) {
        log_line("station: " + cfg_err);
        log_line("event: wifi failed");
        sta.reset();
        sta_dev.reset();
      } else {
        log_fmt("station: joining \"%s\" on channel %u, AWDL on %u%s", cfg.ssid.c_str(),
                cfg.channel, awdl_channel,
                cfg.channel == awdl_channel ? " (one channel for both)"
                                            : " (the card moves between the two)");
        WifiStation *sta_ptr = sta.get();
        tap_thread = std::thread([&push_cmd, sta_ptr] {
          std::vector<uint8_t> eth;
          while (!stopping()) {
            if (!sta_ptr->tap().read(eth, 200)) {
              Sleep(20);
              continue;
            }
            if (!eth.empty()) push_cmd({kStaEthernet, std::move(eth), now_us()});
          }
        });
      }
    }
  }

  /* Service commands on stdin: "scan[-bg] [SSID hex]", "rejoin", and "quit". */
  std::thread([&push_cmd] {
    char line[128];
    while (!stopping() && std::fgets(line, sizeof(line), stdin)) {
      if (std::strcmp(line, "suspend\n") == 0 || std::strcmp(line, "suspend\r\n") == 0) {
        g_suspend_requested = true;
        g_quit_requested = true;
        break;
      }
      if (std::strncmp(line, "quit", 4) == 0) {
        g_quit_requested = true;
        break;
      }
      if (std::strncmp(line, "rejoin", 6) == 0) {
        push_cmd({kRejoinRequest, {}, now_us()});
        continue;
      }
      if (std::strncmp(line, "scan", 4) != 0) continue;
      const bool background = std::strncmp(line + 4, "-bg", 3) == 0;
      std::vector<uint8_t> ssid;
      for (const char *h = line + (background ? 7 : 4); *h;) {
        if (*h == ' ') {
          h++;
          continue;
        }
        if (!std::isxdigit(static_cast<unsigned char>(h[0])) ||
            !std::isxdigit(static_cast<unsigned char>(h[1]))) {
          break;
        }
        const char b[3] = {h[0], h[1], 0};
        if (ssid.size() < 32) ssid.push_back(static_cast<uint8_t>(std::strtoul(b, nullptr, 16)));
        h += 2;
      }
      push_cmd({background ? kBackgroundScan : kScanRequest, std::move(ssid), now_us()});
    }
  }).detach();

  std::thread timer;
  if (run_for) {
    timer = std::thread([secs = run_for] {
      const auto end = Clock::now() + std::chrono::seconds(secs);
      while (!stopping() && Clock::now() < end) Sleep(100);
      if (!stopping()) g_quit_requested = true;
    });
  }

  std::array<uint8_t, 6> own_mac{};
  std::memcpy(own_mac.data(), default_mac, 6);
  uint16_t mgmt_seq = 0;

  /* Per-peer AWDL schedule, QoS sequence, RX activity, and BA state (up to 8 peers). */
  awdl_tx::AwdlPeerTable peers;
  uint8_t peer_seq[16] = {};
  unsigned peer5g = 0;
  awdl::PeerCountry peer_country;

  /* Concurrent Wi-Fi timesharing & scan state. */
  AwClock aw_clock;
  awdl_plan::InfraMeter infra_meter;
  uint8_t away[16] = {};
  bool timeshare = false;
  bool ps_asked = false;
  Clock::time_point ps_at{};
  uint64_t last_awdl_data_us = 0;
  uint64_t here_us = 0, here_total_us = 0, here_last_us = 0;
  uint64_t moves = 0, move_us = 0, move_us_max = 0, tx_stale = 0;

  /* Following the iPhone (awdl_follow.h): the second channel AWDL data uses during a transfer
   * (0 = none), and our entries there. */
  const bool follow_phone = mtk::chip_follows_phone(dev.chip_id());
  constexpr uint64_t kLeaveLeadUs = 5000;
  awdl_follow::Phones phones;
  uint8_t alt_ch = 0;
  awdl_follow::RefusedChannels alt_refused;
  std::array<uint8_t, 16> alt_entry{};
  std::array<uint8_t, 6> alt_mac{}; /* the phone followed there */
  /* What the card may hold of a transfer that it leaves the channel in, and how long it may finish
   * before it moves: what is left would go out where the phone is not. */
  constexpr unsigned kMaxInFlight = 96;
  constexpr uint64_t kDrainUs = 8000;
  uint64_t drain_since_us = 0;
  std::vector<uint8_t> mapped;

  /* The station beside an AirDrop transfer on the same chips. The plan's table leaves an
   * idle router one entry of 16, about 50 ms a second: too little for the service's gateway
   * check, whose rejoin then lost the phone in mid-transfer. So the router gets two entries,
   * AWDL data stops shortly before one, and a visit lasts until the frames for the AP are out. */
  awdl_follow::StationActivity station_activity;
  constexpr uint64_t kYieldRepeatUs = 20000000; /* the service holds its check 30 s per event */
  bool sharing = false;
  awdl_follow::RouterStay router_stay;
  uint64_t yield_said_us = 0;

  /* Periodic discovery also covers entries missed by the idle plan. */
  uint64_t dwell_us = 0, unheard_since_us = 0, last_awdl_rx_us = 0;
  bool dwell_said = false, plan_moving = false, plan_following = false;
  unsigned move_fail_logged = 0;
  bool move_failed = false;
  Clock::time_point move_retry_at{};
  std::vector<uint8_t> rewritten;
  std::map<std::string, BssSeen> bss_map;

  struct Scan {
    bool active = false, background = false;
    mtk::ScanVisit visit = mtk::ScanVisit::Start;
    bool calibration_bypassed = false;
    std::vector<uint8_t> channels, ssid;
    size_t next = 0;
    unsigned visits = 0, home_visits = 0, station_visits = 0;
    Clock::time_point until{}, started{};
    uint64_t frames = 0, beacons = 0, mgmt = 0, ctrl = 0, data = 0;
    std::map<uint8_t, std::pair<uint64_t, uint64_t>> heard;
  } scan;

  /* A scan asked for while the station is joining (see wifi_scan::must_wait). */
  struct {
    bool waiting = false, background = false;
    std::vector<uint8_t> ssid;
    uint64_t asked_us = 0;
  } held_scan;

  /* The MT7922 firmware passes beacons and probe responses to the host only in
   * sniffer mode, which is on for scans alone. Without it a join waited 3 s for a
   * beacon it could not hear and then asked for neither HT nor VHT: 54 Mb/s at
   * most, no A-MPDU (#496, #503). */
  mtk::ScopedSniffer sniffer;
  auto set_sniffer = [&](bool want) {
    const bool ok = dev.set_sniffer(want);
    if (dev.uses_scan_scoped_sniffer()) sniffer.result(want, ok, now_us());
    return ok;
  };

  auto station_on_air = [&]() -> bool { return sta && sta_dev && sta_dev->joined(); };

  auto note_bss = [&](const mtk::RxFrame &f) {
    if (f.len < 2) return;
    const uint16_t fc = static_cast<uint16_t>(f.data[0] | (f.data[1] << 8));
    const bool beacon = f.len >= 36 && ((fc & 0xfcu) == 0x80u || (fc & 0xfcu) == 0x50u);
    if (scan.active) {
      scan.frames++;
      scan.beacons += beacon;
      const uint8_t ftype = static_cast<uint8_t>((fc >> 2) & 0x3u);
      if (ftype == 0) scan.mgmt++;
      else if (ftype == 1) scan.ctrl++;
      else if (ftype == 2) scan.data++;
      auto &h = scan.heard[f.channel];
      h.first++;
      h.second += beacon;
    }
    if (!beacon) return;
    const std::string key = mac_str(f.data + 16);
    if (bss_map.size() >= 256 && !bss_map.count(key)) return;
    BssSeen &b = bss_map[key];
    const uint8_t *ies = f.data + 36;
    const size_t n = f.len - 36;
    uint8_t ch = f.channel;
    for (size_t i = 0; i + 2 <= n;) {
      const uint8_t id = ies[i], l = ies[i + 1];
      if (i + 2 + l > n) break;
      if (id == 0) wifi_scan::note_ssid(b.ssid, ies + i + 2, l);
      else if ((id == 3 || id == 61) && l >= 1 && ies[i + 2]) ch = ies[i + 2];
      i += 2 + l;
    }
    b.channel = ch;
    b.dbm = f.dbm;
    b.security = bss_security(ies, n, static_cast<uint16_t>(f.data[34] | (f.data[35] << 8)));
    b.seen = Clock::now();
  };

  auto send_probe = [&](uint8_t ch) {
    std::vector<uint8_t> f(24, 0);
    f[0] = 0x40;
    std::memset(&f[4], 0xff, 6);
    std::memcpy(&f[10], own_mac.data(), 6);
    std::memset(&f[16], 0xff, 6);
    mgmt_seq = static_cast<uint16_t>((mgmt_seq + 1) & 0xfff);
    f[22] = static_cast<uint8_t>(mgmt_seq << 4);
    f[23] = static_cast<uint8_t>(mgmt_seq >> 4);
    f.push_back(0);
    f.push_back(static_cast<uint8_t>(scan.ssid.size()));
    f.insert(f.end(), scan.ssid.begin(), scan.ssid.end());
    if (ch <= 14) f.insert(f.end(), {1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24});
    else f.insert(f.end(), {1, 8, 0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48, 0x60, 0x6c});
    (void)dev.transmit_raw(f.data(), f.size(), mtk::MtkDevice::tx_rate_ofdm(6), 0, true, true);
  };

  auto start_scan = [&](const std::vector<uint8_t> &ssid, bool background) {
    if (scan.active || g_quit_requested) return;
    scan = Scan{};
    scan.active = true;
    scan.background = background;
    scan.ssid = ssid;
    scan.started = Clock::now();
    for (uint8_t c = 36; c <= 64; c += 4) scan.channels.push_back(c);
    for (uint8_t c = 100; c <= 144; c += 4) scan.channels.push_back(c);
    for (uint8_t c = 149; c <= 165; c += 4) scan.channels.push_back(c);
    // The MT792x Concurrent station can join only 5 GHz; probing 2.4 GHz
    // here would waste off-channel time producing results the service discards.
    if (!set_sniffer(true)) {
      scan.active = false;
      log_line("scan: firmware did not acknowledge sniffer mode");
      log_line("event: scan-interrupted retune");
      return;
    }
    log_line("event: scan-started");
  };

  auto station_joining = [&]() -> bool {
    if (!station_on_air()) return false;
    const WifiStation::State st = sta->state();
    return st == WifiStation::State::Listening || st == WifiStation::State::Authenticating ||
           st == WifiStation::State::Associating || st == WifiStation::State::Handshake;
  };

  auto start_held_scan = [&]() {
    if (!held_scan.waiting || scan.active) return;
    const bool running = station_on_air() && sta->state() == WifiStation::State::Running;
    const uint64_t running_for = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - running_since).count());
    const auto now = now_us();
    const uint64_t idle_us = last_awdl_data_us && now >= last_awdl_data_us
        ? now - last_awdl_data_us : UINT64_MAX;
    if (wifi_scan::must_wait(station_joining(), running, running_for, now - held_scan.asked_us,
                             held_scan.background, idle_us))
      return;
    held_scan.waiting = false;
    start_scan(held_scan.ssid, held_scan.background);
  };

  auto update_listen_sniffer = [&]() {
    if (!dev.uses_scan_scoped_sniffer() || scan.active) return;
    const bool want = station_on_air() && sta->state() == WifiStation::State::Listening;
    if (!sniffer.due(want, now_us())) return;
    if (!set_sniffer(want))
      log_fmt("station: firmware did not %s sniffer mode", want ? "enter" : "leave");
  };

  auto restore_awdl_channel = [&]() {
    const unsigned home_width = awdl_channel <= 14 ? 20u : width;
    if (!scan.calibration_bypassed && !move_failed &&
        dev.channel() == awdl_channel && dev.width_mhz() == home_width) return true;
    dev.kick_tx();
    // A return after a scan can require calibration. Let this command finish
    // before the service tears down AWDL or resets WFSYS.
    const unsigned runtime_timeout = dev.move_timeout_ms;
    dev.move_timeout_ms = 3000;
    const bool restored = dev.set_channel(awdl_channel, home_width);
    dev.move_timeout_ms = runtime_timeout;
    move_failed = !restored;
    move_retry_at = restored ? Clock::time_point{} : Clock::now() + std::chrono::seconds(1);
    if (restored) scan.calibration_bypassed = false;
    else log_fmt("scan: could not return to AWDL channel %u", awdl_channel);
    return restored;
  };

  auto finish_scan = [&]() {
    const bool restored = restore_awdl_channel();
    const bool sniffer_stopped = set_sniffer(false);
    if (!sniffer_stopped) log_line("scan: firmware did not leave sniffer mode");
    scan.active = false;
    return restored && sniffer_stopped;
  };

  auto set_alt = [&](uint8_t ch) {
    if (ch == alt_ch) return;
    alt_ch = ch;
    if (ch) log_fmt("awdl: AirDrop data on channels %u and %u, following the iPhone", awdl_channel,
                    ch);
    else log_fmt("awdl: AirDrop data on channel %u only", awdl_channel);
  };

  /* The followed phone's channels in our 16 entries. */
  auto phone_channels = [&](const awdl_follow::Phone &p, Clock::time_point at, uint64_t t) {
    return p.on_our_clock(at, [&](int64_t us) {
      return aw_clock.entry(static_cast<uint64_t>(static_cast<int64_t>(t) + us));
    });
  };

  /* Without a station. */
  auto update_alt = [&](uint64_t t) {
    const Clock::time_point at = Clock::now();
    const awdl_follow::Phone *p = aw_clock.valid ? phones.followed(at) : nullptr;
    if (!p || !p->transfer.active()) return set_alt(0);
    /* The service put AWDL itself on 149 or not. */
    const bool unii3 = awdl_channel >= 149 || awdl_follow::unii3_allowed(stated_country);
    set_alt(awdl_follow::second_channel(*p, awdl_channel, alt_ch, alt_refused, t, unii3));
    if (!alt_ch) return;
    alt_mac = p->mac;
    alt_entry = awdl_follow::entries_on(phone_channels(*p, at, t), alt_ch);
  };

  auto update_plan = [&](uint64_t t, uint8_t s) {
    const bool moving = follow_phone ? station_activity.moving(t)
                                     : last_awdl_data_us && t - last_awdl_data_us < awdl_plan::kDataHoldUS;
    infra_meter.note(t, sta->rx_packets() + sta->tx_packets(), sta->rx_bytes() + sta->tx_bytes());
    uint8_t next_away[16];
    if (!moving ||
        !awdl_plan::plan_entries(true, s, sta_dev->width(), awdl_channel, true, infra_meter.cls,
                                 next_away)) {
      std::memcpy(next_away, kNoPeerAway, 16);
    } else if (follow_phone) {
      awdl_follow::keep_two_router_entries(next_away);
    }
    sharing = follow_phone && moving;
    bool following = false;
    if (follow_phone) {
      const Clock::time_point at = Clock::now();
      const awdl_follow::Phone *p = aw_clock.valid ? phones.followed(at) : nullptr;
      std::array<uint8_t, 16> phone{};
      if (p) phone = phone_channels(*p, at, t);
      const auto plan = awdl_follow::station_plan(
          next_away, p ? &phone : nullptr, awdl_channel, s, moving,
          p && p->transfer.active() && sta_dev->width() >= width, alt_ch == s);
      std::memcpy(next_away, plan.away.data(), 16);
      following = plan.following;
      set_alt(plan.data_there ? s : uint8_t{0});
      alt_entry = plan.data;
      if (p) alt_mac = p->mac;
    }
    if (std::memcmp(next_away, away, 16) != 0) {
      std::memcpy(away, next_away, 16);
      unsigned n = 0;
      for (uint8_t a : away) n += a;
      /* A followed sequence changes often: only starting and stopping is news. */
      if (!following || !plan_following || moving != plan_moving) {
        log_fmt("timeshare: %u of 16 entries on the router's channel %u (%s%s)", n, s,
                moving ? "AirDrop moving data" : "AirDrop idle",
                following ? ", following the iPhone" : "");
      }
      plan_moving = moving;
      plan_following = following;
    }
  };

  auto move_to = [&](uint8_t want, unsigned w, uint8_t flags = 0) -> bool {
    const uint8_t at = dev.channel();
    const bool at_router = station_on_air() && at == sta_dev->channel();
    const uint64_t t = now_us();
    if (here_last_us && sta && sta->state() == WifiStation::State::Running) {
      here_total_us += t - here_last_us;
      if (at_router) here_us += t - here_last_us;
    }
    here_last_us = t;
    if (want == at && w == dev.width_mhz() && !move_failed &&
        (!scan.calibration_bypassed || flags != 0)) {
      // A missing sniffer acknowledgement is not proof of an off-channel
      // radio. Keep the router TX queue independent of the retry budget.
      if (follow_phone && ps_asked && at_router && flags == 0) {
        /* Told the AP we sleep, but stay after all. */
        ps_asked = false;
        sta_dev->send_null(false);
      }
      if (sta_dev) sta_dev->on_channel(at_router && flags == 0);
      return false;
    }
    if (move_failed && Clock::now() < move_retry_at) {
      return false;
    }
    const bool running = sta && sta->state() == WifiStation::State::Running;
    if ((want != at || flags != 0) && at_router && sta_dev->associated() && running) {
      if (!ps_asked) {
        sta_dev->send_null(true);
        ps_asked = true;
        ps_at = Clock::now();
        /* A frame sent after this one would tell the AP we are awake again. */
        if (follow_phone) sta_dev->on_channel(false);
        return true;
      }
      if (sta_dev->null_pending() && Clock::now() - ps_at < std::chrono::milliseconds(8)) {
        return false;
      }
    }
    ps_asked = false;
    if (sta_dev) sta_dev->on_channel(false);
    dev.kick_tx();
    const auto t0 = Clock::now();
    const bool ok = dev.set_channel(want, w, flags);
    const uint64_t us = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - t0).count());
    moves++;
    move_us += us;
    if (us > move_us_max) move_us_max = us;
    if (!ok && move_fail_logged++ < 5) log_fmt("channel move to %u failed", want);
    const bool second_failed = !ok && want == alt_ch && !station_on_air();
    if (second_failed) {
      alt_refused.add(want, now_us());
      set_alt(0);
    }
    if (ok) {
      move_failed = false;
      move_retry_at = {};
      scan.calibration_bypassed = flags != 0;
    } else {
      move_failed = true;
      /* From the second channel straight back to AWDL's. */
      move_retry_at =
          Clock::now() + std::chrono::milliseconds(second_failed ? 0 : 1000);
    }
    const bool to_router = ok && flags == 0 && station_on_air() && want == sta_dev->channel();
    if (to_router) {
      const bool wake = sta_dev->associated() && running && want != awdl_channel;
      /* The wake frame first, so the AP starts on what it buffered behind our held frames. */
      if (wake && follow_phone) sta_dev->send_null(false);
      sta_dev->on_channel(true);
      if (wake && !follow_phone) sta_dev->send_null(false);
    }
    return true;
  };

  auto scan_step = [&]() -> bool {
    const auto now = Clock::now();
    // A 9.6 s uninterrupted scan expired the AWDL peer in under 3 s, and
    // cut active uploads in both directions (#54, #56). Yield background scans
    // for 15 s after AWDL data or while an active peer sync is fresh (#66, #87).
    const uint64_t t = now_us();
    if (scan.background && (scan.next == 0 || scan.visit == mtk::ScanVisit::Awdl ||
                            scan.visit == mtk::ScanVisit::Station) &&
        ((last_awdl_data_us && t - last_awdl_data_us < 15000000u) || peers.any_fresh(t) ||
         (follow_phone && station_on_air() && last_awdl_rx_us && t - last_awdl_rx_us < 15000000u))) {
      const bool moved = move_to(awdl_channel, awdl_channel <= 14 ? 20u : width);
      if (!move_failed && (dev.channel() != awdl_channel || scan.calibration_bypassed))
        return moved;
      if (finish_scan()) {
        log_line("scan: yielded to AirDrop traffic");
        log_line("event: scan-interrupted air-drop");
      } else {
        log_line("event: scan-interrupted retune");
      }
      return true;
    }
    if (scan.until != Clock::time_point{} && now < scan.until) return false;
    const bool running = station_on_air() && sta->state() == WifiStation::State::Running;
    const auto visit = mtk::next_scan_visit(scan.visit, running, scan.next == 0,
                                           scan.next >= scan.channels.size(), scan.visits);
    if (visit == mtk::ScanVisit::Done) {
      const bool moved = move_to(awdl_channel, awdl_channel <= 14 ? 20u : width);
      if (!move_failed && (dev.channel() != awdl_channel || scan.calibration_bypassed))
        return moved;
      if (!finish_scan()) {
        log_line("event: scan-interrupted retune");
        return true;
      }
      std::string heard;
      for (const auto &[ch, c] : scan.heard) {
        heard += " " + std::to_string(ch) + ":" + std::to_string(c.first) + "/" +
                 std::to_string(c.second);
      }
      log_fmt("scan: %llu frames (%llu mgmt, %llu ctrl, %llu data), %llu beacons or probe responses, %u AWDL home visits, %u router visits (channel:frames/beacons%s)",
              static_cast<unsigned long long>(scan.frames),
              static_cast<unsigned long long>(scan.mgmt),
              static_cast<unsigned long long>(scan.ctrl),
              static_cast<unsigned long long>(scan.data),
              static_cast<unsigned long long>(scan.beacons), scan.home_visits, scan.station_visits,
              heard.c_str());
      unsigned n = 0;
      for (const auto &[bssid, b] : bss_map) {
        if (b.seen < scan.started || b.ssid.empty()) continue;
        std::string hex;
        char h[3];
        for (unsigned char c : b.ssid) {
          std::snprintf(h, sizeof(h), "%02x", c);
          hex += h;
        }
        log_fmt("event: bss %s %u %d %s %s", bssid.c_str(), b.channel, b.dbm, b.security.c_str(),
                hex.c_str());
        n++;
      }
      log_fmt("event: scan-done %u", n);
      return true;
    }
    const bool router = visit == mtk::ScanVisit::Station;
    const bool awdl = visit == mtk::ScanVisit::Awdl;
    const uint8_t ch = router ? sta_dev->channel() : awdl ? awdl_channel : scan.channels[scan.next];
    const unsigned w = router ? sta_dev->width() : awdl ? (awdl_channel <= 14 ? 20u : width) : 20u;
    const bool moved = move_to(ch, w, router || awdl ? 0 : mtk::CH_SWITCH_SCAN_BYPASS_DPD);
    if (move_failed) {
      finish_scan();
      log_line("event: scan-interrupted retune");
      return true;
    }
    if (dev.channel() != ch || dev.width_mhz() != w ||
        ((router || awdl) && scan.calibration_bypassed)) return moved;
    scan.visit = visit;
    if (awdl) {
      scan.visits = 0;
      scan.home_visits++;
      scan.until = Clock::now() + std::chrono::milliseconds(200);
      return true;
    }
    if (router) {
      scan.station_visits++;
      scan.until = Clock::now() + std::chrono::milliseconds(100);
      return true;
    }
    scan.visits++;
    scan.next++;
    const bool radar = ch >= 52 && ch <= 144;
    if (!radar) send_probe(ch);
    scan.until = Clock::now() + std::chrono::milliseconds(radar ? 250 : 150);
    return true;
  };

  auto schedule = [&]() -> bool {
    sharing = false;
    bool dwelling = false;
    if (follow_phone) phones.tick(Clock::now(), now_us(), station_on_air());
    if (scan.active) {
      timeshare = false;
      drain_since_us = 0;
      set_alt(0);
      return scan_step();
    }
    uint8_t want = awdl_channel;
    unsigned want_w = width;
    timeshare = false;
    if (follow_phone && !station_on_air()) {
      const uint64_t t = now_us();
      update_alt(t);
      if (alt_ch && alt_entry[aw_clock.entry(t + 2000)]) want = alt_ch;
    } else if (station_on_air()) {
      const uint8_t s = sta_dev->channel();
      const WifiStation::State st = sta->state();
      const bool joining = station_joining();
      if (s == awdl_channel) {
        want_w = width;
      } else if (joining) {
        want = s;
        want_w = width;
      } else if (st == WifiStation::State::Running &&
                 Clock::now() - running_since < std::chrono::seconds(3)) {
        want = s;
        want_w = sta_dev->width();
      } else if (st == WifiStation::State::Running) {
        timeshare = true;
        const uint64_t t = now_us();
        update_plan(t, s);
        const unsigned entry = aw_clock.entry(t + 2000);
        bool to_router = away[entry] != 0;
        if (follow_phone && !sharing) {
          dwelling = true;
          const bool heard = phones.followed(Clock::now()) != nullptr;
          if (heard) unheard_since_us = 0;
          else if (!unheard_since_us) unheard_since_us = t;
          if (t - dwell_us >= awdl_follow::dwell_every_us(heard, t - unheard_since_us)) dwell_us = t;
          if (dwell_us) to_router = awdl_follow::discovery_on_router(t - dwell_us, entry, to_router);
          if (!heard && !dwell_said) {
            log_fmt("timeshare: no iPhone heard; interleaving discovery on channel %u every 5 s, after "
                    "30 s every 15 s",
                    awdl_channel);
          }
          dwell_said = !heard;
        }
        if (router_stay.longer(to_router, dev.channel() == s, sta_dev->here(),
                               sta_dev->tx_pending(), t))
          to_router = sharing;
        if (to_router) {
          want = s;
          want_w = sta_dev->width();
        }
      }
      if (!timeshare) set_alt(0);
    }
    if (!dwelling) unheard_since_us = 0; /* the short interval again next time */
    const bool draining = (alt_ch || sharing) && want != dev.channel() && dev.tx_ba_in_flight();
    if (draining) {
      const uint64_t t = now_us();
      if (!drain_since_us) drain_since_us = t; /* once per departure, sleep frame included */
      if (t - drain_since_us < kDrainUs) return false;
    }
    if (!sharing || !draining) drain_since_us = 0;
    return move_to(want, want > 14 ? want_w : 20u);
  };

  struct QueuedTx {
    std::vector<uint8_t> frame;
    mtk::TxParams params;
  };
  const bool is_mt7920 = (dev.chip_id() == 0x7920);
  const size_t kUnicastQueueMax = is_mt7920 ? 512u : 256u;
  std::deque<QueuedTx> unicast_q;
  std::deque<PendingCmd> awdl_tx_q;
  awdl_follow::SetAside<PendingCmd> set_aside;
  bool aside_at_router = false; /* some of them while no data went out there */

  std::vector<uint8_t> rx_batch;
  rx_batch.reserve(128 * 1024);
  mtk::RxBaReorder ba_reorder;
  const bool bounded_rx = mtk::chip_uses_late_rx_delivery(dev.chip_id());
  ba_reorder.set_deliver_late(bounded_rx);
  ba_reorder.set_frame_deadlines(bounded_rx);
  std::vector<std::array<uint8_t, 33>> addba_responses;
  uint64_t last_active_us = 0;
  constexpr uint64_t kSpinWindowUs = 5000; /* 5 ms active spin before Sleep(1) */
  auto last_report = Clock::now();
  uint64_t rx_total = 0, rx_awdl = 0, rx_to_us = 0, rx_self = 0, rx_ambient = 0;
  awdl_tx::RxStallTracker rx_stall;
  rx_stall.reset_baseline(now_us(), 0, 0);
  uint8_t tx_addba_token = 0;
  std::array<uint8_t, 6> prev_own_mac{};
  bool has_prev_mac = false;

  while (!g_quit_requested) {
    size_t tx_sent = 0;
    bool did_local = false;

    /* Separate local commands (TAP Ethernet, scans, rejoins, radio settings)
     * from AWDL TX so station traffic and scans never wait behind AWDL frames. */
    std::deque<PendingCmd> local_q;
    {
      std::lock_guard<std::mutex> lk(cmd_mu);
      while (!cmds.empty() && local_q.size() + awdl_tx_q.size() < 1024) {
        PendingCmd &m = cmds.front();
        if (m.type == RADIO_LINK_TX) awdl_tx_q.push_back(std::move(m));
        else local_q.push_back(std::move(m));
        cmds.pop_front();
      }
    }
    {
      PendingCmd shm_tx;
      shm_tx.type = RADIO_LINK_TX;
      const uint64_t t_now = now_us();
      while (awdl_tx_q.size() < 1024 && pipe.pop_shm_tx(shm_tx.payload)) {
        shm_tx.at_us = t_now;
        awdl_tx_q.push_back(std::move(shm_tx));
        shm_tx.payload.clear();
      }
    }

    for (const auto &c : local_q) {
      if (g_quit_requested) break;
      did_local = true;
      if (c.type == kStaEthernet) {
        if (sta) sta->on_ethernet(c.payload.data(), c.payload.size());
      } else if (c.type == kScanRequest || c.type == kBackgroundScan) {
        if (!held_scan.waiting) held_scan.asked_us = now_us();
        held_scan.waiting = true;
        held_scan.background = c.type == kBackgroundScan;
        held_scan.ssid = c.payload;
      } else if (c.type == kRejoinRequest) {
        if (sta && sharing) {
          /* It takes the card to the router for seconds; the service asks again if need be. */
          log_line("wifi: not rejoining during an AirDrop transfer");
        } else if (sta) {
          log_line("event: wifi-stall");
          sta->rejoin("the gateway stopped answering");
        }
      } else if (c.type == RADIO_LINK_SET_CHANNEL && c.payload.size() >= 1) {
        const uint8_t ch = c.payload[0];
        if (ch != awdl_channel) {
          log_fmt("channel %u -> %u", awdl_channel, ch);
          awdl_channel = ch;
          dev.set_awdl_channel(ch, width);
          set_alt(0);
          peers.reset_all();
          unicast_q.clear();
          rx_stall.reset_baseline(now_us(), rx_total - rx_self, rx_ambient);
        }
      } else if (c.type == RADIO_LINK_SET_ADDRESS && c.payload.size() >= 6) {
        const bool had_mac = (own_mac[0] | own_mac[1] | own_mac[2] |
                              own_mac[3] | own_mac[4] | own_mac[5]) != 0;
        const bool mac_changed = std::memcmp(own_mac.data(), c.payload.data(), 6) != 0;
        dev.kick_tx();
        if (had_mac && mac_changed) {
          prev_own_mac = own_mac;
          has_prev_mac = true;
          /* In-place AWDL MAC rotation (#231): drop retired-MAC queued TX and
           * reset per-MAC Block Ack / sequence state before updating firmware. */
          for (auto it = awdl_tx_q.begin(); it != awdl_tx_q.end();) {
            const uint8_t *f = nullptr;
            size_t fl = 0;
            mtk::TxParams tp{};
            if (mtk::parse_tx_radiotap(it->payload.data(), it->payload.size(), f, fl, tp) &&
                fl >= 16 && std::memcmp(f + 10, prev_own_mac.data(), 6) == 0) {
              it = awdl_tx_q.erase(it);
            } else {
              ++it;
            }
          }
          unicast_q.clear();
          addba_responses.clear();
          ba_reorder.clear();
          /* Per-peer sequence / BA / gate state: peers.on_local_mac_changed() below. */
        }
        std::memcpy(own_mac.data(), c.payload.data(), 6);
        dev.set_address(own_mac.data());
        if (mac_changed) {
          peers.on_local_mac_changed();
        }
      } else if (c.type == RADIO_LINK_SET_BSSID_FILTER && c.payload.size() >= 6) {
        std::memcpy(bssid_filter.data(), c.payload.data(), 6);
        filter_active = false;
        for (uint8_t b : bssid_filter) {
          if (b != 0) filter_active = true;
        }
      }
    }

    if (g_quit_requested) break;
    start_held_scan();
    if (schedule()) did_local = true;
    if (g_quit_requested) break;
    /* The service holds its gateway check while the station has only a few entries. */
    if (sharing != (yield_said_us != 0) || (sharing && now_us() - yield_said_us > kYieldRepeatUs)) {
      yield_said_us = sharing ? now_us() : 0;
      log_line(std::string("event: wifi-yield ") + (sharing ? "on" : "off"));
    }

    static constexpr uint8_t kAwdlBssid[6] = {0x00, 0x25, 0x00, 0xff, 0x94, 0x73};
    std::vector<uint8_t> qos_buf;

    /* Send AWDL TX on its own channel, including the scan's home windows. */
    const bool on_awdl_ch = !move_failed && dev.channel() == awdl_channel &&
                            (!scan.active || scan.visit == mtk::ScanVisit::Awdl ||
                             scan.visit == mtk::ScanVisit::Station);
    /* On the second channel while the phone is there too. The card comes 2 ms early. */
    const bool on_alt_ch = alt_ch && !on_awdl_ch && !move_failed && !scan.active &&
                           dev.channel() == alt_ch &&
                           (alt_entry[aw_clock.entry(now_us())] ||
                            alt_entry[aw_clock.entry(now_us() + 3000)]);
    const bool awdl_data_here = on_awdl_ch || on_alt_ch;
    /* Unicast data stops a little before the card leaves, or its A-MPDUs would go out on the
     * other channel, ahead of the frames for the AP. */
    bool leaving_soon = false;
    if ((sharing || alt_ch) && awdl_data_here) {
      const unsigned next = aw_clock.entry(now_us() + kLeaveLeadUs);
      leaving_soon = on_awdl_ch ? (timeshare ? away[next] : alt_entry[next]) != 0 : !alt_entry[next];
    }
    /* Only the followed phone is known to be on the second channel. */
    const auto elsewhere = [&](const uint8_t *dst) {
      return on_alt_ch && std::memcmp(dst, alt_mac.data(), 6) != 0;
    };
    /* Room in the card for the phone's data: less and less towards the end of its entries. */
    const auto tx_room = [&]() {
      if (!alt_ch) return !sharing || dev.tx_ba_in_flight() < kMaxInFlight;
      const Clock::time_point at = Clock::now();
      const awdl_follow::Phone *p = phones.followed(at);
      return !p || dev.tx_ba_in_flight() <
                       p->window.recommended_inflight(at, dev.channel(), kMaxInFlight);
    };
    const bool at_router = follow_phone && timeshare && !awdl_data_here && !move_failed &&
                           dev.channel() == sta_dev->channel();
    /* The phone listens for AWDL on the router's channel too while its sequence names it, so
     * sync frames and Bonjour go out there as well. Not on a radar channel. */
    bool meets_at_router = false;
    if (at_router && awdl_plan::fixed_channel(dev.channel()) && away[aw_clock.entry(now_us())]) {
      const Clock::time_point at = Clock::now();
      const awdl_follow::Phone *p = phones.followed(at);
      meets_at_router = p && p->channel(at) == dev.channel() &&
                        p->channel(at + std::chrono::milliseconds(3)) == dev.channel();
    }
    /* Block Ack handshakes and reordering count wherever the phone may be. */
    const bool awdl_rx_here = awdl_data_here || at_router;
    if (on_awdl_ch || (on_alt_ch && aside_at_router)) {
      set_aside.give_back(awdl_tx_q);
      aside_at_router = false;
    }
    if (awdl_data_here || meets_at_router) {
      const uint64_t now = now_us();
      while (!awdl_tx_q.empty()) {
        const PendingCmd &c = awdl_tx_q.front();
        const uint8_t *frame = nullptr;
        size_t flen = 0;
        mtk::TxParams tx_params{};
        if (mtk::parse_tx_radiotap(c.payload.data(), c.payload.size(), frame, flen, tx_params)) {
          if (flen >= 16 &&
              (own_mac[0] | own_mac[1] | own_mac[2] | own_mac[3] | own_mac[4] | own_mac[5]) != 0 &&
              std::memcmp(frame + 10, own_mac.data(), 6) != 0) {
            if (has_prev_mac && std::memcmp(frame + 10, prev_own_mac.data(), 6) == 0) {
              /* Stale frame emitted right before MAC rotation; drop immediately. */
              awdl_tx_q.pop_front();
              continue;
            }
            /* Post-rotation SHM TX arrived slightly ahead of Named Pipe SET_ADDRESS;
             * yield briefly (<= 50 ms) so the control command lands before transmitting. */
            if (now >= c.at_us && now - c.at_us < 50000u) {
              break;
            }
          }
          const bool is_data = (frame[0] & 0x0cu) == 0x08u;
          const bool is_unicast = flen >= 10 && (frame[4] & 1u) == 0;
          if (!is_data && now > c.at_us && now - c.at_us > 40000) {
            /* Held while off channel: AWDL sync timestamps are stale. */
            tx_stale++;
            awdl_tx_q.pop_front();
            continue;
          }
          if (is_unicast && (!awdl_data_here || elsewhere(frame + 4))) {
            aside_at_router |= !awdl_data_here;
            if (set_aside.take_front(awdl_tx_q, awdl_data_here ? kUnicastQueueMax : 1024u)) tx_stale++;
            continue;
          }
          if (!awdl_data_here) tx_params = mtk::TxParams{}; /* 6 Mb/s */
          if (is_unicast && is_data &&
              (leaving_soon || (!peers.has_known_schedule(frame + 4, now) && !tx_room())))
            break;
          bool assigned_qos_seq = false;
          uint16_t next_qos_seq = (is_unicast && flen >= 10) ? peers.current_qos_seq(frame + 4) : 0u;
          if (is_data && is_unicast) {
            last_awdl_data_us = now;
            if (!no_block_ack && dev.uses_infra_tx_ba() && flen >= 24) {
              const bool peer_ba_now = dev.peer_tx_ba_active(frame + 4, 0);
              if (peer_ba_now) {
                peers.note_tx_ba_enabled(frame + 4);
              } else if (peers.peer_recently_replied(frame + 4, now) &&
                         peers.can_send_tx_addba(frame + 4, now)) {
                /* Proactively send TX ADDBA Request for awdld (which does not initiate TX BA),
                 * gated per peer with exponential backoff (0 -> 2 -> 8 -> 30 s) so unreachable
                 * or declining peers are never spammed. */
                std::array<uint8_t, awdl::kAddbaResponseLength> req{};
                const uint16_t ssn = peers.peek_next_qos_seq(frame + 4);
                const size_t rlen = awdl::build_addba_request(
                    req.data(), frame + 4, own_mac.data(), kAwdlBssid, ++tx_addba_token, 0, 64,
                    ssn, static_cast<uint16_t>((++mgmt_seq) & 0x0fffu),
                    dev.uses_infra_tx_ba());
                const bool to_sched_addba = peers.has_known_schedule(frame + 4, now);
                bool queued_addba = false;
                if (to_sched_addba && unicast_q.size() < kUnicastQueueMax) {
                  mtk::TxParams mp{};
                  mp.rate_mbps = 6u;
                  unicast_q.push_back({std::vector<uint8_t>(req.data(), req.data() + rlen), mp});
                  queued_addba = true;
                } else if (!to_sched_addba && dev.transmit(req.data(), rlen, 6u, false)) {
                  tx_sent++;
                  queued_addba = true;
                }
                if (queued_addba) {
                  peers.note_tx_addba_sent(frame + 4, now);
                }
              }
              /* Coalesce consecutive unicast Data frames to the same peer into an 802.11 QoS
               * A-MSDU when HW TX BA is active and the peer negotiated A-MSDU support: two
               * (<= 3839 B), or as many as fit 7987 B for a 5 GHz peer that takes them, where
               * the radio can send that. Zero added latency: only combines frames already queued. */
              size_t amsdu_frames = 0;
              if (dev.uses_infra_tx_ba() && dev.peer_tx_ba_amsdu(frame + 4, 0) &&
                  awdl_tx_q.size() >= 2) {
                const uint8_t *f2 = nullptr;
                size_t l2 = 0;
                mtk::TxParams p2{};
                const PendingCmd &c2 = awdl_tx_q[1];
                if (mtk::parse_tx_radiotap(c2.payload.data(), c2.payload.size(), f2, l2, p2)) {
                  const uint16_t candidate_seq = peers.peek_next_qos_seq(frame + 4);
                  if (mtk::coalesce_tx_amsdu_pair(frame, flen, f2, l2, candidate_seq, qos_buf)) {
                    amsdu_frames = 2;
                    const bool long_amsdu =
                        awdl_channel > 14 &&
                        dev.use_long_tx_amsdu(frame + 4, peers.max_mpdu(frame + 4));
                    while (long_amsdu && amsdu_frames < awdl_tx_q.size()) {
                      const PendingCmd &cn = awdl_tx_q[amsdu_frames];
                      if (!mtk::parse_tx_radiotap(cn.payload.data(), cn.payload.size(), f2, l2, p2) ||
                          !mtk::append_tx_amsdu(f2, l2, mtk::kLongAmsduBytes, qos_buf)) {
                        break;
                      }
                      amsdu_frames++;
                    }
                    next_qos_seq = candidate_seq;
                    frame = qos_buf.data();
                    flen = qos_buf.size();
                    assigned_qos_seq = true;
                  }
                }
              }
              /* Upgrade single plain 802.11 Data from awdld to QoS Data TID 0. */
              if (!amsdu_frames && frame[0] == 0x08u) {
                next_qos_seq = peers.peek_next_qos_seq(frame + 4);
                const size_t qlen = awdl::build_qos_data(frame, flen, 0, next_qos_seq, qos_buf);
                if (qlen > 0) {
                  frame = qos_buf.data();
                  flen = qlen;
                  assigned_qos_seq = true;
                }
              }
              /* ADDBA proves aggregation support, not VHT80 or two receive streams. */
              if (peer_ba_now && !tx_params.is_vht && awdl_channel > 14) {
                tx_params = dev.peer_tx_params(frame + 4, tx_params, true);
              }
              if (amsdu_frames) {
                if (peers.has_known_schedule(frame + 4, now)) {
                  if (unicast_q.size() >= kUnicastQueueMax) break;
                  unicast_q.push_back({std::vector<uint8_t>(frame, frame + flen), tx_params});
                } else {
                  if (!dev.transmit(frame, flen, tx_params, false)) break;
                  tx_sent++;
                }
                peers.commit_qos_seq(frame + 4, next_qos_seq, now);
                if (timeshare && follow_phone) station_activity.note_frame(now);
                phones.note_data(frame + 4, now);
                for (size_t i = 0; i < amsdu_frames; i++) awdl_tx_q.pop_front();
                continue;
              }
            }
          }
          /* awdld's plain Data that nothing above upgraded (all of it on MT7921, and
           * multicast on every chip) goes out as QoS Data the way Apple sends it:
           * iPadOS 26.4 on Apple N1 drops plain Data, so it never saw our mDNS or our
           * TCP replies. Unicast takes the per-peer sequence, as the path above does. */
          if (is_data && frame[0] == 0x08u) {
            const uint16_t seq = is_unicast ? peers.peek_next_qos_seq(frame + 4) : 0u;
            const size_t qlen = awdl::build_apple_qos_data(frame, flen, seq, qos_buf);
            if (qlen > 0) {
              frame = qos_buf.data();
              flen = qlen;
              if (is_unicast) {
                next_qos_seq = seq;
                assigned_qos_seq = true;
              }
            }
          }
          if (awdl::is_awdl_action(frame, flen)) {
            unsigned counter = 0, period = 0, down = 0, presence = 0;
            if (frame_sync(frame, flen, counter, period, down, presence)) {
              if (follow_phone) aw_clock.note_exact(c.at_us, counter, period, down, presence);
              else aw_clock.note(c.at_us, counter, period);
            }
            if (timeshare && station_on_air()) {
              rewritten.assign(frame, frame + flen);
              if (awdl_plan::rewrite_frame(rewritten.data(), flen, away, sta_dev->channel())) {
                frame = rewritten.data();
              }
            } else if (alt_ch) {
              rewritten.assign(frame, frame + flen);
              if (awdl_plan::rewrite_frame(rewritten.data(), flen, alt_entry.data(), alt_ch)) {
                frame = rewritten.data();
              }
            }
          }
          const bool to_sched_peer =
              !no_block_ack && is_data && is_unicast && peers.has_known_schedule(frame + 4, now);
          if (to_sched_peer) {
            if (unicast_q.size() >= kUnicastQueueMax) {
              if (dev.uses_infra_tx_ba()) break; /* a dropped frame would leave a Block Ack gap */
              unicast_q.pop_front();
            }
            unicast_q.push_back({std::vector<uint8_t>(frame, frame + flen), tx_params});
          } else {
            if (!dev.transmit(frame, flen, tx_params, false)) break;
            tx_sent++;
          }
          if (assigned_qos_seq) peers.commit_qos_seq(frame + 4, next_qos_seq, now);
          if (is_data && is_unicast) {
            if (timeshare && follow_phone) station_activity.note_frame(now);
            phones.note_data(frame + 4, now);
          }
        }
        awdl_tx_q.pop_front();
      }
      dev.kick_tx();
    } else {
      /* While away from AWDL's channel, bound the backlog and drop stale frames. During a
       * transfer on two channels the card is back within a few entries: keep the data. */
      while (!alt_ch && awdl_tx_q.size() > kUnicastQueueMax) {
        awdl_tx_q.pop_front();
        tx_stale++;
      }
    }

    addba_responses.clear();
    std::vector<std::array<uint8_t, 30>> delba_frames;
    rx_batch.clear();
    size_t rx_data_got = 0;
    (void)dev.poll([&](const mtk::RxFrame &f) {
      rx_total++;
      if (f.len >= 24 && (f.data[0] & 0x0cu) == 0x08u) rx_data_got++;
      note_bss(f);
      if (station_on_air() && f.len >= 20) {
        const RxFrame r{f.data, f.len, f.dbm, f.channel, 0, 0, false};
        /* Block Ack Request (control subtype 8) from the AP for reorder windows. */
        const bool bar =
            (f.data[0] & 0xfcu) == 0x84u && std::memcmp(f.data + 10, sta_dev->ap(), 6) == 0;
        if (bar || sta->owns(r)) {
          sta_dev->receive(f);
          RxFrame opened{};
          while (sta_dev->take(opened)) sta->on_frame(opened);
          return;
        }
      }

      /* Our own transmissions heard back (#137): taken as a peer, they made
       * the node sync to itself and announce its own channel as the peer's,
       * which moved the radio (a full WFSYS reset each time) and kept the
       * real peers' frames out of the schedule. Nothing we sent is news. */
      if (f.len >= 16 && std::memcmp(f.data + 10, own_mac.data(), 6) == 0) {
        rx_self++;
        return;
      }
      if (!is_awdl_bssid(f.data, f.len)) {
        rx_ambient++;
      }
      const uint64_t heard = now_us();
      dev.note_peer_caps(f.data, f.len);
      /* awdld and the send gate see the second channel as AWDL's in the phone's sequence. */
      mtk::RxFrame seen = f;
      if (alt_ch && awdl::is_awdl_action(f.data, f.len) &&
          std::memcmp(f.data + 10, alt_mac.data(), 6) == 0) {
        mapped.assign(f.data, f.data + f.len);
        if (awdl_follow::map_peer_frame(mapped.data(), mapped.size(), alt_ch, awdl_channel))
          seen.data = mapped.data();
      }
      if (!no_block_ack && f.len >= 16 &&
          ((on_awdl_ch && f.channel == awdl_channel) || (on_alt_ch && f.channel == alt_ch))) {
        const uint8_t *from = f.data + 10;
        if (awdl::is_awdl_action(f.data, f.len)) {
          peers.note_action(from, seen.data, seen.len, heard, awdl_channel, f.dbm);
        } else {
          peers.note_other_frame(from, heard, f.dbm);
        }
      }
      if (awdl::is_awdl_action(f.data, f.len)) {
        rx_awdl++;
        last_awdl_rx_us = heard;
        if (follow_phone) phones.note_action(f.data + 10, f.data, f.len, Clock::now(), heard);
        uint8_t seq[16];
        if (awdl::peer_sequence(f.data, f.len, seq) && std::memcmp(seq, peer_seq, 16) != 0) {
          std::memcpy(peer_seq, seq, 16);
          const unsigned ch = awdl::peer_channel(seq);
          if (ch && ch != peer5g) {
            peer5g = ch;
            log_line("event: peer-channel " + std::to_string(ch));
          }
        }
        char cc[3];
        if (awdl::peer_country(f.data, f.len, cc) && peer_country.note(cc)) {
          log_line("event: peer-country " + std::string(peer_country.confirmed));
        }
      }

      if (f.len >= 24 && (f.data[0] & 0x0cu) == 0x08u &&
          std::memcmp(f.data + 4, own_mac.data(), 6) == 0) {
        rx_to_us++;
        last_awdl_data_us = heard;
        if (timeshare && follow_phone && is_awdl_bssid(f.data, f.len))
          station_activity.note_frame(heard);
        peers.note_unicast_rx(f.data + 10, heard, f.dbm);
        phones.note_data(f.data + 10, heard);
      }

      /* Auto-answer 802.11 ADDBA Request (awdld/OWL does not send ADDBA Response,
       * so without this MT7922 never activates HW RX BlockAck / A-MPDU). */
      if (!no_block_ack && awdl_rx_here && f.len >= 33 && (f.data[0] & 0xfcu) == 0xd0u &&
          std::memcmp(f.data + 4, own_mac.data(), 6) == 0 && f.data[24] == 3u &&
          f.data[25] == 0u) {
        const uint8_t token = f.data[26];
        const uint16_t req_params = static_cast<uint16_t>(f.data[27] | (f.data[28] << 8));
        const uint16_t seqctl = static_cast<uint16_t>(f.data[31] | (f.data[32] << 8));
        const bool immediate = (req_params & 2u) != 0;
        if (immediate && addba_responses.size() < 8) {
          /* With Connac2 _split_amsdu reassembly in mtk_dev.cpp, --he80 can safely
           * accept RX A-MSDUs (amsdu=1) and append_rx_deamsdu splits after reorder. */
          const uint16_t amsdu = (he80 && dev.uses_split_rx_amsdu()) ? 1u : 0u;
          const uint8_t tid = static_cast<uint8_t>((req_params >> 2) & 0x0fu);
          uint16_t win = static_cast<uint16_t>((req_params >> 6) & 0x03ffu);
          if (win == 0 || win > 64) win = 64;
          const uint16_t ssn = static_cast<uint16_t>((seqctl >> 4) & 0x0fffu);
          ba_reorder.on_addba(f.data + 10, tid, ssn, win, heard,
                              [&](const uint8_t *d, size_t n, uint8_t ch, int8_t rssi) {
                                if (pipe.connected()) append_rx_deamsdu({d, n, rssi, ch}, rx_batch);
                              });
          std::array<uint8_t, 33> resp{};
          resp[0] = 0xd0u;
          std::memcpy(resp.data() + 4, f.data + 10, 6);
          std::memcpy(resp.data() + 10, own_mac.data(), 6);
          std::memcpy(resp.data() + 16, f.data + 16, 6);
          const uint16_t sc = static_cast<uint16_t>((++mgmt_seq) << 4);
          resp[22] = static_cast<uint8_t>(sc & 0xffu);
          resp[23] = static_cast<uint8_t>(sc >> 8);
          resp[24] = 3u;
          resp[25] = 1u;
          resp[26] = token;
          const uint16_t rsp_params =
              static_cast<uint16_t>(amsdu | 2u | (static_cast<uint16_t>(tid) << 2) | (win << 6));
          resp[29] = static_cast<uint8_t>(rsp_params & 0xffu);
          resp[30] = static_cast<uint8_t>(rsp_params >> 8);
          addba_responses.push_back(resp);
        }
        return;
      } else if (!no_block_ack && awdl_rx_here && f.len >= 28 && (f.data[0] & 0xfcu) == 0xd0u &&
                 std::memcmp(f.data + 4, own_mac.data(), 6) == 0 && f.data[24] == 3u &&
                 f.data[25] == 2u) {
        const uint16_t params = static_cast<uint16_t>(f.data[26] | (f.data[27] << 8));
        if ((params >> 11) & 1u) {
          const uint8_t tid = static_cast<uint8_t>((params >> 12) & 0x0fu);
          ba_reorder.on_delba(f.data + 10, tid,
                              [&](const uint8_t *d, size_t n, uint8_t ch, int8_t rssi) {
                                if (pipe.connected()) append_rx_deamsdu({d, n, rssi, ch}, rx_batch);
                              });
        }
        return;
      } else if (!no_block_ack && awdl_rx_here && f.len >= 20 && f.data[0] == 0x84u &&
                 std::memcmp(f.data + 4, own_mac.data(), 6) == 0) {
        ba_reorder.on_bar(f.data, f.len, heard,
                          [&](const uint8_t *d, size_t n, uint8_t ch, int8_t rssi) {
                            if (pipe.connected()) append_rx_deamsdu({d, n, rssi, ch}, rx_batch);
                          });
        return;
      }

      if (!pipe.connected()) return;
      /* Drop 802.11 Control frames (ACK/CTS/RTS/BA, < 24 B or type==1) before awdld. */
      if (f.len < 24 || (f.data[0] & 0x0cu) == 0x04u) return;
      if (filter_active && std::memcmp(f.data + 16, bssid_filter.data(), 6) != 0) {
        return;
      }
      if (!no_block_ack && awdl_rx_here && f.len >= 26 && (f.data[0] & 0xfcu) == 0x88u &&
          std::memcmp(f.data + 4, own_mac.data(), 6) == 0) {
        /* If the peer is reusing a stale RX BA session across a radio restart,
         * send a recipient DELBA so it immediately re-sends ADDBA Request.
         * Skip if we already answered an ADDBA Request for this (peer, tid) in
         * the same poll batch (dev.peer_rx_ba_active is not enabled until the
         * ADDBA Response is transmitted right below). */
        const uint8_t tid = static_cast<uint8_t>(f.data[24] & 0x07u);
        bool addba_pending_this_poll = false;
        for (const auto &resp : addba_responses) {
          const uint16_t rsp_params = static_cast<uint16_t>(resp[29] | (resp[30] << 8));
          const uint8_t rsp_tid = static_cast<uint8_t>((rsp_params >> 2) & 0x0fu);
          if (rsp_tid == tid && std::memcmp(resp.data() + 4, f.data + 10, 6) == 0) {
            addba_pending_this_poll = true;
            break;
          }
        }
        bool delba_pending_this_poll = false;
        for (const auto &df : delba_frames) {
          if (std::memcmp(df.data() + 4, f.data + 10, 6) == 0) {
            delba_pending_this_poll = true;
            break;
          }
        }
        if (dev.uses_infra_tx_ba() && !addba_pending_this_poll &&
            !delba_pending_this_poll && !dev.peer_rx_ba_active(f.data + 10, tid) &&
            delba_frames.size() < 4 && peers.can_send_rx_delba(f.data + 10, heard, 3000000u)) {
          std::array<uint8_t, 30> delba{};
          delba[0] = 0xd0u;
          std::memcpy(delba.data() + 4, f.data + 10, 6);
          std::memcpy(delba.data() + 10, own_mac.data(), 6);
          std::memcpy(delba.data() + 16, kAwdlBssid, 6);
          const uint16_t sc = static_cast<uint16_t>((++mgmt_seq) << 4);
          delba[22] = static_cast<uint8_t>(sc & 0xffu);
          delba[23] = static_cast<uint8_t>(sc >> 8);
          delba[24] = 3u;  /* Block Ack */
          delba[25] = 2u;  /* DELBA */
          const uint16_t dparams = static_cast<uint16_t>(tid) << 12; /* initiator=0 (recipient) */
          delba[26] = static_cast<uint8_t>(dparams & 0xffu);
          delba[27] = static_cast<uint8_t>(dparams >> 8);
          delba[28] = 39u; /* reason: timeout */
          delba[29] = 0u;
          delba_frames.push_back(delba);
        }
        if (ba_reorder.process(f.data, f.len, f.channel, f.dbm, heard,
                               [&](const uint8_t *d, size_t n, uint8_t ch, int8_t rssi) {
                                 append_rx_deamsdu({d, n, rssi, ch}, rx_batch);
                               })) {
          return;
        }
      }
      append_rx_deamsdu(seen, rx_batch);
    });

    if (pipe.connected() && !no_block_ack) {
      ba_reorder.flush_expired(now_us(),
                               [&](const uint8_t *d, size_t n, uint8_t ch, int8_t rssi) {
                                 append_rx_deamsdu({d, n, rssi, ch}, rx_batch);
                               });
    }

    if (!rx_batch.empty()) pipe.send_raw(rx_batch);
    if (awdl_rx_here && (!addba_responses.empty() || !delba_frames.empty())) {
      const uint64_t mgmt_now = now_us();
      bool kicked_any = false;
      for (const auto &resp : addba_responses) {
        mtk::TxParams mp{};
        mp.rate_mbps = 6u;
        const bool to_sched_rsp = elsewhere(resp.data() + 4) ||
                                  peers.has_known_schedule(resp.data() + 4, mgmt_now);
        if (to_sched_rsp) {
          awdl_tx::enqueue_addba_response_dedup(
              unicast_q, kUnicastQueueMax,
              QueuedTx{std::vector<uint8_t>(resp.begin(), resp.end()), mp});
        } else if (dev.transmit(resp.data(), resp.size(), 6u, false)) {
          tx_sent++;
          kicked_any = true;
        } else {
          awdl_tx::enqueue_addba_response_dedup(
              unicast_q, kUnicastQueueMax,
              QueuedTx{std::vector<uint8_t>(resp.begin(), resp.end()), mp});
        }
      }
      for (const auto &delba : delba_frames) {
        const bool to_sched_delba = elsewhere(delba.data() + 4) ||
                                    peers.has_known_schedule(delba.data() + 4, mgmt_now);
        if (to_sched_delba && unicast_q.size() < kUnicastQueueMax) {
          mtk::TxParams mp{};
          mp.rate_mbps = 6u;
          unicast_q.push_back({std::vector<uint8_t>(delba.begin(), delba.end()), mp});
          peers.note_rx_delba_sent(delba.data() + 4, mgmt_now);
        } else if (dev.transmit(delba.data(), delba.size(), 6u, false)) {
          tx_sent++;
          kicked_any = true;
          peers.note_rx_delba_sent(delba.data() + 4, mgmt_now);
        }
      }
      if (kicked_any) dev.kick_tx();
    }

    /* Station timers, reorder timeouts, state events, and ADDBA answers. */
    if (sta && sta_dev) {
      /* A join begun during a scan would go unanswered too: a failed station
       * starts again once the scan is over. */
      if (!scan.active || sta->state() != WifiStation::State::Failed) sta->tick(now_us());
    }
    // Clean up an interrupted scan even with no station. Never issue MCU
    // commands from inside the RX callback.
    update_listen_sniffer();
    if (sta && sta_dev) {
      sta_dev->tick();
      RxFrame late{};
      while (sta_dev->take(late)) {
        sta->on_frame(late);
        did_local = true;
      }
      if (sta->state() != published_wifi) {
        published_wifi = sta->state();
        if (published_wifi == WifiStation::State::Running) running_since = Clock::now();
        if (published_wifi == WifiStation::State::Failed && !sta->unsupported().empty())
          log_fmt("event: wifi-unsupported %s", sta->unsupported().c_str());
        log_fmt("event: wifi %s", sta->state_name());
      }
      std::vector<uint8_t> ans;
      while (sta->take_addba(ans)) {
        TxRate r; /* 6 Mb/s */
        sta_dev->sta_transmit(ans.data(), ans.size(), r, (ans[1] & 0x40) != 0);
        did_local = true;
      }
    }

    /* Drain queued unicast AWDL frames per peer (strict per-peer FIFO; an Away
     * peer does not block frames addressed to another Open peer). */
    if (awdl_data_here && !leaving_soon && !unicast_q.empty()) {
      const uint64_t now = now_us();
      std::array<std::array<uint8_t, 6>, awdl_tx::AwdlPeerTable::kMaxPeers> blocked_peers{};
      size_t blocked_count = 0;
      auto is_blocked = [&](const uint8_t mac[6]) -> bool {
        for (size_t b = 0; b < blocked_count; ++b) {
          if (std::memcmp(blocked_peers[b].data(), mac, 6) == 0) return true;
        }
        return false;
      };
      bool drained_any = false;
      for (size_t idx = 0; idx < unicast_q.size();) {
        const auto &q = unicast_q[idx];
        const uint8_t *dst = (q.frame.size() >= 10) ? (q.frame.data() + 4) : nullptr;
        if (dst) {
          if (is_blocked(dst)) {
            ++idx;
            continue;
          }
          if (!tx_room()) break;
          if (elsewhere(dst) || !peers.is_gate_open(dst, now)) {
            if (blocked_count < blocked_peers.size()) {
              std::memcpy(blocked_peers[blocked_count++].data(), dst, 6);
            }
            ++idx;
            continue;
          }
        }
        /* Drop a queued recipient DELBA if HW RX BA already became active for (peer, tid). */
        if (q.frame.size() >= 28 && (q.frame[0] & 0xfcu) == 0xd0u &&
            q.frame[24] == 3u && q.frame[25] == 2u) {
          const uint16_t dp = static_cast<uint16_t>(q.frame[26] | (q.frame[27] << 8));
          const bool init = ((dp >> 11) & 1u) != 0;
          const uint8_t dtid = static_cast<uint8_t>((dp >> 12) & 0x0fu);
          if (!init && dev.peer_rx_ba_active(q.frame.data() + 4, dtid)) {
            unicast_q.erase(unicast_q.begin() + static_cast<ptrdiff_t>(idx));
            continue;
          }
        }
        if (dst && mtk::long_amsdu_stranded(q.frame.size(), dev.peer_tx_ba_active(dst, 0))) {
          tx_stale++;
          unicast_q.erase(unicast_q.begin() + static_cast<ptrdiff_t>(idx));
          continue;
        }
        if (!dev.transmit(q.frame.data(), q.frame.size(), q.params, false)) break;
        unicast_q.erase(unicast_q.begin() + static_cast<ptrdiff_t>(idx));
        tx_sent++;
        drained_any = true;
      }
      if (drained_any) dev.kick_tx();
    }

    if (Clock::now() - last_report > std::chrono::seconds(10)) {
      char reasm_s[48] = "";
      if (dev.reasm_ring_drops() || dev.reasm_split_overwrites()) {
        std::snprintf(reasm_s, sizeof(reasm_s), " reasm=%llu/%llu",
                      static_cast<unsigned long long>(dev.reasm_ring_drops()),
                      static_cast<unsigned long long>(dev.reasm_split_overwrites()));
      }
      char rxv0_s[24] = "";
      if (dev.last_rxv0()) {
        std::snprintf(rxv0_s, sizeof(rxv0_s), " rxv0=0x%08x", dev.last_rxv0());
      }
      char late_s[32] = "";
      if (ba_reorder.late()) {
        std::snprintf(late_s, sizeof(late_s), " late=%llu",
                      static_cast<unsigned long long>(ba_reorder.late()));
      }
      log_fmt("rx: %llu frames, %llu awdl, %llu addressed to us, %llu our own echoes, "
              "ba=%llu/%llu/%llu/%llu%s%s%s; tx: %llu acked, %llu failed",
              static_cast<unsigned long long>(rx_total), static_cast<unsigned long long>(rx_awdl),
              static_cast<unsigned long long>(rx_to_us), static_cast<unsigned long long>(rx_self),
              static_cast<unsigned long long>(ba_reorder.duplicates()),
              static_cast<unsigned long long>(ba_reorder.timeouts()),
              static_cast<unsigned long long>(ba_reorder.reordered()),
              static_cast<unsigned long long>(ba_reorder.resyncs()), reasm_s, rxv0_s, late_s,
              static_cast<unsigned long long>(awdl_tx_acked),
              static_cast<unsigned long long>(awdl_tx_failed));
      if (sta && sta_dev) {
        const MtkStation::Stats &s = sta_dev->stats();
        unsigned router = 0;
        for (uint8_t a : away) router += a;
        log_fmt("wifi: %s, %llu packets in, %llu out; frames to the AP %llu sent, %llu acked, "
                "%llu failed, %llu held, %llu dropped, rate %s (%llu at it); from the AP %llu "
                "(and %llu to others), %llu opened, %llu bad MIC, %llu without key, %llu "
                "replayed, %llu repeats, %llu sent again by the AP, A-MPDU sessions %u (%llu "
                "reordered, %llu late); sleep/wake frames %llu/%llu sent, %llu/%llu acked; "
                "channel moves %llu (%llu us average, %llu us longest), %u of 16 entries on the "
                "router's channel%s, %llu%% of the time there; AWDL frames held too long %llu",
                sta->state_name(), static_cast<unsigned long long>(sta->rx_packets()),
                static_cast<unsigned long long>(sta->tx_packets()),
                static_cast<unsigned long long>(s.tx), static_cast<unsigned long long>(s.tx_acked),
                static_cast<unsigned long long>(s.tx_failed),
                static_cast<unsigned long long>(s.tx_held),
                static_cast<unsigned long long>(s.tx_dropped), sta_dev->rate_name().c_str(),
                static_cast<unsigned long long>(s.tx_fw), static_cast<unsigned long long>(s.rx),
                static_cast<unsigned long long>(s.rx_others),
                static_cast<unsigned long long>(s.rx_opened),
                static_cast<unsigned long long>(s.rx_bad_mic),
                static_cast<unsigned long long>(s.rx_no_key),
                static_cast<unsigned long long>(s.rx_replay),
                static_cast<unsigned long long>(s.rx_repeat),
                static_cast<unsigned long long>(s.rx_retry), s.rx_ba,
                static_cast<unsigned long long>(s.rx_reordered),
                static_cast<unsigned long long>(s.rx_late),
                static_cast<unsigned long long>(s.sleep_sent),
                static_cast<unsigned long long>(s.wake_sent),
                static_cast<unsigned long long>(s.sleep_acked),
                static_cast<unsigned long long>(s.wake_acked),
                static_cast<unsigned long long>(moves),
                static_cast<unsigned long long>(moves ? move_us / moves : 0ull),
                static_cast<unsigned long long>(move_us_max), timeshare ? router : 0u,
                aw_clock.valid ? "" : " (no AWDL clock yet)",
                static_cast<unsigned long long>(here_total_us ? here_us * 100 / here_total_us
                                                              : 0ull),
                static_cast<unsigned long long>(tx_stale));
      }
      last_report = Clock::now();
    }

    const bool sta_inactive = !station_on_air() &&
                              (!sta || sta->state() == WifiStation::State::Idle ||
                               sta->state() == WifiStation::State::Failed);
    const uint64_t liveness_rx = rx_total - rx_self;
    if (dev.uses_rx_stall_recovery() && on_awdl_ch && !scan.active && sta_inactive) {
      /* Adaptive two-stage mid-session MT7922 silent RX lockup recovery (only
       * after real air traffic was received and while no concurrent Wi-Fi
       * session/scan is active):
       *   Busy channel (>= 25 non-AWDL ambient frames in 2x5 s buckets): 3 s + 2 s.
       *   Quiet channel: 10 s + 8 s, single-shot latch until RX resumes. */
      const uint64_t stall_now = now_us();
      const bool was_busy = rx_stall.is_busy_channel();
      const auto act = rx_stall.poll(stall_now, liveness_rx, rx_ambient);
      if (act == awdl_tx::RxStallTracker::Action::Stage1Check) {
        log_fmt("rx-stall stage-1: 0 frames for %us (%s ch %u); re-arming RX path",
                was_busy ? 3u : 10u, was_busy ? "busy" : "quiet", awdl_channel);
        dev.refresh_rx_path();
      } else if (act == awdl_tx::RxStallTracker::Action::Stage2Reset) {
        log_fmt("rx-stall stage-2: still 0 frames %us after re-arm; running in-process WFSYS recovery",
                was_busy ? 2u : 8u);
        std::string rec_err;
        if (dev.recover_from_rx_stall(rec_err)) {
          sniffer = {};
          log_fmt("rx-stall stage-2: recovered cleanly on ch %u", awdl_channel);
          ba_reorder.clear();
          peers.reset_all();
          unicast_q.clear();
          rx_stall.note_stage2_done(now_us(), liveness_rx, rx_ambient);
        } else {
          log_fmt("rx-stall stage-2: recovery failed (%s)", rec_err.c_str());
          rx_stall.note_stage2_done(now_us(), liveness_rx, rx_ambient);
        }
      }
    } else if (dev.uses_rx_stall_recovery()) {
      rx_stall.reset_baseline(now_us(), liveness_rx, rx_ambient);
    }

    /* Spin briefly only during active Data bursts, local commands, or a pre-hop
     * TX BA drain; idle 25 Hz AWDL beacons sleep immediately instead of spinning. */
    if (rx_data_got > 0 || did_local || tx_sent > 0) {
      last_active_us = now_us();
    } else if (drain_since_us != 0 || now_us() - last_active_us < kSpinWindowUs) {
      SwitchToThread();
    } else {
      Sleep(1);
    }
  }

  // Ordinary quits finish a scan or failed channel move at a command boundary.
  // Suspend must stop DMA before Windows removes power and skips MCU recovery.
  const bool suspend = g_suspend_requested.load();
  const bool channel_restored = suspend || (scan.active ? finish_scan() : !move_failed || restore_awdl_channel());
  g_stop = true;
  /* Halt WFDMA and reset WFSYS immediately on shutdown (before joining worker
   * threads) so DMA is guaranteed idle well before process exit frees AWE pages (#72). */
  log_line(suspend ? "suspending MTK radio (DMA stop only)" : "closing MTK radio (WFSYS reset)");
  const bool reset = dev.close(suspend);
  if (reader.joinable()) reader.join();
  if (tap_thread.joinable()) tap_thread.join();
  if (timer.joinable()) timer.join();
  if (sta) sta->stop();
  timeEndPeriod(1);
  return channel_restored && reset ? 0 : 1;
}
