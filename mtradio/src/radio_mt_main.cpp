// SPDX-License-Identifier: GPL-2.0-only
/* windrop-radio-mt: owns a MediaTek MT7902 through the register proxy and
 * relays frames for one client (awdld) over winawdl's radio pipe
 * (radio_link.h), like windrop-radio-rtl does for the RTL8852CE.
 *
 * Usage: windrop-radio-mt <channel> [--width 20|40|80] [--country CC]
 *        [--fw-dir DIR] [--data-rate auto|MCSn|OFDMn] [--sta-config FILE]
 *        [--run-for SECONDS]
 *        windrop-radio-mt <channel> --test-rx SECONDS   (no pipe: what is heard)
 *        windrop-radio-mt <channel> --test-tx SECONDS   (probes an access point heard)
 *        windrop-radio-mt <channel> --test-switch N     (times N channel moves)
 *
 * With --sta-config the radio also runs a Wi-Fi station (Concurrent mode):
 * iwxradio's WifiStation through MtStation (mt_station.h). The card has one
 * channel at a time, so when the access point is on another channel than
 * AWDL the radio moves between the two in step with AWDL's 16-entry channel
 * sequence, naming the router's channel in the entries it spends there (the
 * coexistence plan of iwxradio's coex_plan.h). stdin takes "scan [SSID hex]"
 * and "rejoin" from the service, as the Intel radio's.
 *
 * One thread owns the card: it drains the RX rings and the client's queue.
 * Another reads the pipe. Lines starting "radio: " are for WinDropService
 * (Supervisor.OnRadioLine): "ready on channel", "bring-up failed: ", "rx: ",
 * "event: ". */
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
#include <chrono>
#include <condition_variable>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <filesystem>
#include <map>
#include <mutex>
#include <optional>
#include <set>
#include <string>
#include <thread>
#include <vector>

#include "awdl_tx_window.h"
#include "coex_plan.h"
#include "mt7902.h"
#include "mt_peer_policy.h"
#include "mt_station.h"
#include "pipe_server.h"
#include "radio_link.h"
#include "rx_ba_reorder.h"
#include "wifi_scan_policy.h"
#include "wifi_sta.h"

namespace {

using Clock = std::chrono::steady_clock;
using Mac = std::array<uint8_t, 6>;

std::atomic<bool> g_stop{false};
std::atomic<bool> g_panel_open{false};
/* The firmware asserted or the card stopped completing frames: the daemon
 * exits so WinDropService starts a fresh radio (Supervisor's watchdog). */
std::atomic<bool> g_card_dead{false};
/* Peer stations exist: a firmware crash now is blamed on them. */
std::atomic<bool> g_stations_up{false};

/* After the firmware crashed with peer stations, the next radios run
 * without them for a while (fixed rates, no A-MPDU), so transfers finish. */
const char *crash_flag_path() { return R"(C:\ProgramData\windrop\mt7902-station-crash)"; }
bool recent_station_crash() {
  WIN32_FILE_ATTRIBUTE_DATA a{};
  if (!GetFileAttributesExA(crash_flag_path(), GetFileExInfoStandard, &a)) return false;
  FILETIME now;
  GetSystemTimeAsFileTime(&now);
  const auto t = [](FILETIME f) { return (static_cast<uint64_t>(f.dwHighDateTime) << 32) | f.dwLowDateTime; };
  return t(now) - t(a.ftLastWriteTime) < 30ull * 60 * 10000000;
}


BOOL WINAPI on_console(DWORD) {
  g_stop = true;
  return TRUE;
}

void say(const char *f, ...) {
  static const auto start = Clock::now();
  const double sec = std::chrono::duration<double>(Clock::now() - start).count();
  char line[600];
  va_list a;
  va_start(a, f);
  std::vsnprintf(line, sizeof(line), f, a);
  va_end(a);
  std::printf("[+%07.3fs] radio: %s\n", sec, line);
  std::fflush(stdout);
}

std::string mac_str(const uint8_t *m) {
  char s[18];
  std::snprintf(s, sizeof(s), "%02x:%02x:%02x:%02x:%02x:%02x", m[0], m[1], m[2], m[3], m[4], m[5]);
  return s;
}

std::string find_firmware_dir(bool mt7925 = false, bool mt7927 = false) {
  namespace fs = std::filesystem;
  std::error_code ec;
  /* Beside the program first (an installed windrop ships it), then the
   * MediaTek driver's own copy in the driver store. */
  wchar_t self[MAX_PATH];
  GetModuleFileNameW(nullptr, self, MAX_PATH);
  const fs::path local = fs::path(self).parent_path() / "firmware";
  if (mt7927) {
    if (fs::exists(local / mt::mt7927::kRamFile, ec) && fs::exists(local / mt::mt7927::kPatchFile, ec))
      return local.string();
    return {};
  }
  if (mt7925) {
    if (fs::exists(local / mt::mt7925::kRamFile, ec) &&
        fs::exists(local / mt::mt7925::kPatchFile, ec))
      return local.string();
    return {};
  }
  if (fs::exists(local / "WIFI_RAM_CODE_MT7902_1.bin", ec)) return local.string();
  fs::path best;
  fs::file_time_type best_time{};
  for (const auto &e : fs::directory_iterator(R"(C:\Windows\System32\DriverStore\FileRepository)", ec)) {
    if (!e.is_directory(ec) || e.path().filename().string().rfind("mtkwl", 0) != 0) continue;
    const fs::path ram = e.path() / "WIFI_RAM_CODE_MT7902_1.bin";
    if (!fs::exists(ram, ec) || !fs::exists(e.path() / "WIFI_MT7902_patch_mcu_1_1_hdr.bin", ec)) continue;
    const auto t = fs::last_write_time(ram, ec);
    if (best.empty() || t > best_time) {
      best = e.path();
      best_time = t;
    }
  }
  return best.string();
}

struct Options {
  uint8_t channel = 0;
  uint8_t width = 0;
  std::string country = "CN";
  std::string fw_dir;
  std::string data_rate = "auto";
  bool mt7925 = false;
  bool mt7927 = false, mt7927_dbdc = true;
  int mt7927_sniffer_band = -1;
  bool aggregate = true;
  bool he80 = false;
  bool trace_tcp = false;
  unsigned test_rx = 0, test_tx = 0, test_broadcast = 0, test_kinds = 0, test_sta = 0, test_switch = 0, run_for = 0;
  bool test_scan = false;
  int only = -1;
  std::string sta_config;
};

std::optional<Options> parse(int argc, char **argv) {
  if (argc < 2) return std::nullopt;
  Options o;
  if (const char *env = std::getenv("WINDROP_TRACE_AWDL_TCP"))
    o.trace_tcp = env[0] == '1' || env[0] == 't' || env[0] == 'T';
  const int ch = std::atoi(argv[1]);
  if (ch < 1 || ch > 177) return std::nullopt;
  o.channel = static_cast<uint8_t>(ch);
  bool agg_set = false;
  for (int i = 2; i < argc; i++) {
    const std::string a = argv[i];
    const bool more = i + 1 < argc;
    if (a == "--width" && more) o.width = static_cast<uint8_t>(std::atoi(argv[++i]));
    else if (a == "--country" && more) o.country = argv[++i];
    else if (a == "--fw-dir" && more) o.fw_dir = argv[++i];
    else if (a == "--data-rate" && more) o.data_rate = argv[++i];
    else if (a == "--mt7925") o.mt7925 = true;
    else if (a == "--mt7927") o.mt7925 = o.mt7927 = true;
    else if (a == "--mt7927-no-dbdc") o.mt7927_dbdc = false;
    else if (a == "--mt7927-sniffer-band" && more) {
      o.mt7927_sniffer_band = std::atoi(argv[++i]);
      if (o.mt7927_sniffer_band < 0 || o.mt7927_sniffer_band > 1) return std::nullopt;
    }
    else if (a == "--he80") o.he80 = true;
    else if (a == "--agg") { o.aggregate = true; agg_set = true; }
    else if (a == "--no-agg") { o.aggregate = false; agg_set = true; }
    else if (a == "--trace-awdl-tcp") o.trace_tcp = true;
    else if (a == "--test-rx" && more) o.test_rx = static_cast<unsigned>(std::atoi(argv[++i]));
    else if (a == "--test-tx" && more) o.test_tx = static_cast<unsigned>(std::atoi(argv[++i]));
    else if (a == "--test-broadcast" && more) o.test_broadcast = static_cast<unsigned>(std::atoi(argv[++i]));
    else if (a == "--test-kinds" && more) o.test_kinds = static_cast<unsigned>(std::atoi(argv[++i]));
    else if (a == "--only" && more) o.only = std::atoi(argv[++i]);
    else if (a == "--test-sta" && more) o.test_sta = static_cast<unsigned>(std::atoi(argv[++i]));
    else if (a == "--test-switch" && more) o.test_switch = static_cast<unsigned>(std::atoi(argv[++i]));
    else if (a == "--test-scan") o.test_scan = true;
    else if (a == "--run-for" && more) o.run_for = static_cast<unsigned>(std::atoi(argv[++i]));
    else if (a == "--sta-config" && more) o.sta_config = argv[++i];
    else return std::nullopt;
  }
  if (o.mt7925) {
    const bool ok5g = (o.channel >= 36 && o.channel <= 64 && (o.channel - 36) % 4 == 0) ||
                      (o.channel >= 100 && o.channel <= 144 && (o.channel - 100) % 4 == 0) ||
                      (o.channel >= 149 && o.channel <= 165 && (o.channel - 149) % 4 == 0);
    if (!ok5g || (o.width && o.width != 20 && o.width != 40 && o.width != 80))
      return std::nullopt;
    if (o.width == 0) o.width = o.channel == 165 ? 20 : 80;
    (void)agg_set;
  }
  if (o.width == 0) o.width = o.channel > 14 ? 80 : 20;
  if (o.width != 20 && o.width != 40 && o.width != 80) return std::nullopt;
  if (o.channel <= 14) o.width = 20;
  if (o.country.size() != 2) return std::nullopt;
  return o;
}

/* ---- 802.11 helpers ---- */
constexpr uint8_t kAwdlBssid[6] = {0x00, 0x25, 0x00, 0xff, 0x94, 0x73};

uint16_t fc_of(const uint8_t *f) { return static_cast<uint16_t>(f[0] | f[1] << 8); }
bool is_mgmt(uint16_t fc) { return ((fc >> 2) & 3) == 0; }
bool is_data(uint16_t fc) { return ((fc >> 2) & 3) == 2; }
bool is_action(uint16_t fc) { return (fc & 0xfc) == 0xd0; }
bool is_beacon(uint16_t fc) { return (fc & 0xfc) == 0x80; }

/* AWDL action frames: category 127 (vendor), Apple OUI 00:17:f2, type 8. */
bool is_awdl(const uint8_t *f, size_t len) {
  return len >= 30 && is_action(fc_of(f)) && f[24] == 127 && f[25] == 0x00 && f[26] == 0x17 &&
         f[27] == 0xf2 && f[28] == 0x08;
}

using AwDlTcp = awdl::TcpSegment;

std::optional<AwDlTcp> awdl_tcp(const uint8_t *frame, size_t length) {
  AwDlTcp out;
  if (!awdl::parse_awdl_tcp(frame, length, out)) return std::nullopt;
  return out;
}

/* Rates unicast data may go at, slowest first. */
struct RateLadder {
  std::vector<std::pair<std::string, uint16_t>> levels;
  size_t level = 0;
  unsigned sent = 0, failed = 0, consec_failed = 0;
  bool gentle_cliff = false;
  uint64_t up = 0, down = 0;
  void result(bool acked) {
    sent++;
    if (!gentle_cliff) {
      failed += !acked;
      if (sent < 32) return;
      if (failed * 100 / sent > 30 && level > 0) {
        level--;
        down++;
      } else if (failed * 100 / sent < 8 && level + 1 < levels.size()) {
        level++;
        up++;
      }
      sent = failed = 0;
      return;
    }
    if (acked) {
      consec_failed = 0;
    } else {
      failed++;
      if (++consec_failed >= 8u && level > 0) {
        level--;
        down++;
        sent = failed = consec_failed = 0;
        return;
      }
    }
    if (sent < 16) return;
    if (failed * 100 / sent > 25 && level > 0) {
      level--;
      down++;
    } else if (failed * 100 / sent < 10 && level + 1 < levels.size()) {
      level++;
      up++;
    }
    sent = failed = 0;
  }
};

RateLadder make_ladder(const std::string &spec, bool mt7925 = false, uint8_t width = 80) {
  RateLadder l;
  l.gentle_cliff = mt7925;
  auto named = [](const std::string &s) -> std::optional<std::pair<std::string, uint16_t>> {
    if (s.rfind("VHT2S", 0) == 0) return std::make_pair(s, Mt7902::tx_rate_vht(std::atoi(s.c_str() + 5), 2));
    if (s.rfind("VHT1S", 0) == 0) return std::make_pair(s, Mt7902::tx_rate_vht(std::atoi(s.c_str() + 5), 1));
    if (s.rfind("MCS", 0) == 0) return std::make_pair(s, Mt7902::tx_rate_ht(std::atoi(s.c_str() + 3)));
    if (s.rfind("OFDM", 0) == 0) return std::make_pair(s, Mt7902::tx_rate_ofdm(std::atoi(s.c_str() + 4)));
    return std::nullopt;
  };
  if (spec != "auto") {
    if (auto r = named(spec)) l.levels.push_back(*r);
  }
  if (l.levels.empty()) {
    if (mt7925) {
      for (const char *s : {"OFDM6", "OFDM12", "OFDM24", "OFDM36", "OFDM48", "MCS4", "MCS6", "MCS7"})
        l.levels.push_back(*named(s));
      if (width >= 80) {
        for (const char *s : {"VHT1S4", "VHT1S6", "VHT1S7", "VHT1S8", "VHT2S6", "VHT2S7", "VHT2S8"})
          l.levels.push_back(*named(s));
        l.level = 5; /* Start bulk 80 MHz transfers at MCS4 and ramp into VHT80 1SS/2SS within ~100 frames */
      } else {
        l.level = 3;
      }
    } else {
      /* What iPhones were measured to receive on other backends (winawdl's ladder). */
      for (const char *s : {"OFDM24", "MCS2", "MCS4", "MCS5", "MCS7"}) l.levels.push_back(*named(s));
      l.level = 2;
    }
  }
  return l;
}

/* Networks heard in beacons and probe responses, for the service's Wi-Fi
 * list (as iwxradio's radio_main). */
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
      const unsigned pc = r[o] | r[o + 1] << 8;
      o += 2 + 4u * pc;
      if (o + 2 <= n) {
        const unsigned ac = r[o] | r[o + 1] << 8;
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

/* Our AWDL schedule's clock, from the sync TLV (4) of the frames awdld sends:
 * the AW counter and period. Entry k of the 16-entry channel sequence spans
 * AWs 4k..4k+3 (iwxradio's coex_plan.h in_step). A frame leaves at or after
 * the start of its AW, never before, so the earliest estimate of when AW 0
 * began is kept; a counter jump (awdld adopting a peer's) starts over. */
struct AwClock {
  bool valid = false;
  double aw_us = 16 * 1024.0;
  double base_us = 0; /* when AW 0 began, on our clock */
  uint64_t last_note_us = 0;

  void note(uint64_t now_us, unsigned counter, unsigned period_tu) {
    if (period_tu < 8 || period_tu > 64) return;
    aw_us = period_tu * 1024.0;
    const double candidate = static_cast<double>(now_us) - counter * aw_us;
    if (!valid || candidate < base_us || candidate - base_us > 1.5 * aw_us || now_us - last_note_us > 5000000)
      base_us = candidate;
    valid = true;
    last_note_us = now_us;
  }
  /* The entry (0-15) at `t_us`. Without awdld's frames, our own clock. */
  unsigned entry(uint64_t t_us) const {
    const double aws = (static_cast<double>(t_us) - (valid ? base_us : 0.0)) / aw_us;
    const int64_t aw = static_cast<int64_t>(aws >= 0 ? aws : aws - 1);
    return static_cast<unsigned>(((aw / 4) % 16 + 16) % 16);
  }
};

/* The AW counter and period in an AWDL action frame's sync TLV (4). */
bool frame_sync(const uint8_t *f, size_t len, unsigned &counter, unsigned &period_tu) {
  for (size_t i = 40; i + 3 <= len;) {
    const size_t n = size_t(f[i + 1]) | size_t(f[i + 2]) << 8;
    if (i + 3 + n > len) return false;
    const uint8_t *v = f + i + 3;
    if (f[i] == 4 && n >= 31) {
      period_tu = static_cast<unsigned>(v[5] | v[6] << 8);
      counter = static_cast<unsigned>(v[29] | v[30] << 8);
      return true;
    }
    i += 3 + n;
  }
  return false;
}

uint64_t now_us() {
  return static_cast<uint64_t>(
      std::chrono::duration_cast<std::chrono::microseconds>(Clock::now().time_since_epoch()).count());
}

/* ---- The relay ---- */
struct ClientMsg {
  uint16_t type;
  std::vector<uint8_t> payload;
  Clock::time_point at = Clock::now();
};

/* Local messages, beside the pipe's radio_link types. */
constexpr uint16_t kStaEthernet = 0x100;   /* a frame from the TAP adapter */
constexpr uint16_t kScanRequest = 0x101;   /* "scan [SSID hex]" on stdin */
constexpr uint16_t kRejoinRequest = 0x102; /* "rejoin" on stdin */
constexpr uint16_t kBackgroundScan = 0x103; /* "scan-bg [SSID hex]" on stdin */

/* While AirDrop moves no data, Wi-Fi gets 12 of the 16 entries: AWDL keeps
 * the first four (a quarter second in every second) to be found. */
constexpr uint8_t kNoPeerAway[16] = {0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1};

class Relay {
public:
  Relay(Mt7902 &dev, PipeServer &pipe, RateLadder ladder, bool trace_tcp = false)
      : _dev(dev), _pipe(pipe), _ladder(std::move(ladder)), _trace_tcp(trace_tcp) {
    /* Channel moves (scans, the station's time sharing, AWDL's channel)
     * retune the RF only on MT7902; MT7925 switches via sniffer_config. */
    dev.move_sniffer = false;
    dev.move_timeout_ms = dev.is_mt7925() ? 500 : 60;
    dev.sta_cmd_timeout_ms = 500;
    dev.set_tx_batch(true);
    dev.set_rx_handler([this](const Mt7902::RxFrame &f) { on_rx(f); });
    dev.set_tx_status_handler([this](unsigned token, bool acked, unsigned tries) { on_tx_status(token, acked, tries); });
  }

  void push(ClientMsg m) {
    std::lock_guard<std::mutex> lock(_mutex);
    if (_queue.size() < 4096) _queue.push_back(std::move(m));
  }

  static constexpr unsigned kReservedSlots = 16;
  static constexpr size_t kMaxCtrlLane = 512;
  static constexpr size_t kMaxDataLane = 4096;
  static constexpr unsigned kMt7925UnicastSlots = 48;
  static constexpr unsigned kMt7925BaUnicastSlots = 60;
  static constexpr unsigned kMt7925MaxRetryInflight = 24;
  static constexpr size_t kMaxWindowRetryQueue = 256;
  static constexpr unsigned kMt7925TxAttempts = 4;
  static constexpr unsigned kMt7925StaTxAttempts = 10;
  static constexpr unsigned kMt7925RetryTxAttempts = 4;
  static constexpr unsigned kPeerRetryAttempts = 120;
  static constexpr auto kPeerRetryLifetime = std::chrono::milliseconds(3500);
  static constexpr auto kPeerRetrySpacing = std::chrono::milliseconds(4);
  static constexpr auto kMaxGateHold = std::chrono::milliseconds(540);
  static constexpr auto kGateHoldOff = std::chrono::milliseconds(25);

  /* A TX message whose frame is data to one station. */
  static bool is_unicast_data(const ClientMsg &m) {
    if (m.type != RADIO_LINK_TX || m.payload.size() < 4) return false;
    const size_t rt = m.payload[2] | static_cast<size_t>(m.payload[3]) << 8;
    if (m.payload.size() < rt + 10) return false;
    const uint8_t *f = m.payload.data() + rt;
    return is_data(fc_of(f)) && !(f[4] & 1);
  }

  static bool from_client(const ClientMsg &m) { return m.type < kStaEthernet; }

  void client_gone() {
    std::unique_lock<std::mutex> lock(_mutex);
    std::erase_if(_queue, from_client);
    _client_reset = true;
    // Let the card retire the old client's work before the reader reopens
    // the pipe and resets the shared rings for another awdld.
    _reset_done.wait(lock, [this] { return !_client_reset || g_stop.load(); });
  }

  /* Starts the Wi-Fi station beside AWDL (Concurrent mode). */
  bool start_station(StaConfig cfg) {
    /* Block Ack from the AP: MtStation reorders on the host. */
    cfg.block_ack = true;
    const auto log = [](const std::string &l) { say("%s", l.c_str()); };
    if (cfg.channel <= 14) {
      /* The card completes no frame that waits for an acknowledgement on
       * 2.4 GHz (--test-kinds), and a station's every frame does. */
      say("station: \"%s\" is on 2.4 GHz (channel %u); the %s joins only 5 GHz networks beside AirDrop",
          cfg.ssid.c_str(), cfg.channel, _dev.is_mt7925() ? "MT7925" : "MT7902");
      say("event: wifi failed");
      return false;
    }
    _sta_dev = std::make_unique<MtStation>(_dev, log);
    _sta = std::make_unique<WifiStation>(*_sta_dev, log);
    std::string err;
    if (!_sta->start(cfg, err)) {
      say("station: %s", err.c_str());
      say("event: wifi failed");
      _sta.reset();
      _sta_dev.reset();
      return false;
    }
    say("station: joining \"%s\" on channel %u, AWDL on %u%s", cfg.ssid.c_str(), cfg.channel, channel,
        cfg.channel == channel ? " (one channel for both)" : " (the card moves between the two)");
    return true;
  }
  WifiStation *station() { return _sta.get(); }

  /* The card's thread. */
  void run() {
    auto last_report = Clock::now(), last_peer_maint = last_report;
    std::deque<ClientMsg> ctrl, data, local;
    const bool mt7925 = _dev.is_mt7925();
    while (!g_stop) {
      {
        std::lock_guard<std::mutex> lock(_mutex);
        if (_client_reset) {
          ctrl.clear();
          data.clear();
          std::erase_if(local, from_client);
          clear_retry_frames();
          if (mt7925 && _sta) {
            _unicast_stall_since_us = 0;
            _unicast_ba_reset_done = false;
            _wcid_consecutive_stalls = 0;
            _aw = {};
            _last_awdl_data_us = 0;
            _rx_reorder.clear();
            _own_set = _bssid_set = false;
          }
          _client_reset = false;
          _reset_done.notify_one();
        }
        // MT7902 leaves excess work in the input queue for the next round.
        while (!_queue.empty() && (mt7925 || ctrl.size() + data.size() + local.size() < 1024)) {
          ClientMsg &m = _queue.front();
          if (m.type != RADIO_LINK_TX) {
            local.push_back(std::move(m));
          } else if (is_unicast_data(m)) {
            if (!mt7925 || data.size() < kMaxDataLane) data.push_back(std::move(m));
            else ++_tx_refused;
          } else {
            if (mt7925 && ctrl.size() >= kMaxCtrlLane) ctrl.pop_front();
            ctrl.push_back(std::move(m));
          }
          _queue.pop_front();
        }
      }
      unsigned did = 0;
      {
        ClientMsg shm_msg{RADIO_LINK_TX, {}};
        while (data.size() < kMaxDataLane && _pipe.pop_shm_tx(shm_msg.payload)) {
          shm_msg.at = Clock::now();
          if (is_unicast_data(shm_msg)) {
            data.push_back(std::move(shm_msg));
          } else {
            if (ctrl.size() >= kMaxCtrlLane) ctrl.pop_front();
            ctrl.push_back(std::move(shm_msg));
          }
          shm_msg.payload.clear();
          did++;
        }
      }
      _data_lane_busy = !data.empty();
      if (_sta && !local.empty()) _sta->begin_tx_batch();
      while (!local.empty()) {
        handle(local.front());
        local.pop_front();
        did++;
      }
      if (_sta) _sta->flush_tx();
      _dev.flush_tx();
      did += schedule();
      _dev.flush_tx();
      if (on_awdl_air()) {
        while (!ctrl.empty()) {
          if ((!_dev.is_mt7925() || _sta) && Clock::now() - ctrl.front().at > std::chrono::milliseconds(40)) {
            ctrl.pop_front();
            _tx_stale++;
            continue;
          }
          if (!handle(ctrl.front())) break;
          ctrl.pop_front();
          did++;
        }
        _dev.flush_tx();
        did += _dev.poll();
        while (data_slot_available() && retry_awake_frames()) did++;
        _dev.flush_tx();
        unsigned burst = 0;
        while (!data.empty()) {
          if (is_client_data_acked(data.front())) {
            data.pop_front();
            ++_zombie_purged;
            did++;
            continue;
          }
          const auto now = Clock::now();
          if (!data_slot_available(&data.front(), now)) break;
          if (has_earlier_flow_retry(data.front())) break;
          if (!can_send_client_data(data.front(), now)) {
            ++_window_holds;
            break;
          }
          if (!handle(data.front())) break;
          data.pop_front();
          did++;
          if (++burst >= 64) {
            _dev.flush_tx();
            burst = 0;
          }
        }
        _dev.flush_tx();
      } else {
        while (ctrl.size() > 256) {
          ctrl.pop_front();
          _tx_stale++;
        }
        did += _dev.poll();
      }
      if (_sta) {
        did += station_tick();
        _dev.flush_tx();
      }
      if (_rx_ba_sessions > 0) {
        _rx_reorder.flush_expired(now_us(), [this](const uint8_t *d, size_t l, uint8_t, int8_t dbm) {
          queue_rx_to_client(d, l, dbm);
        });
      }
      if (_pipe.connected()) _pipe.flush_send();
      if (_dev.tx_slots_free() < 16) _dev.poll();
      // A timeout cannot release a DMA buffer. Reset the radio if TX-free
      // reports stop returning and we can no longer queue work.
      if (_dev.tx_slots_free() == 0) {
        if (_stalled_since == Clock::time_point{}) _stalled_since = Clock::now();
        else if (Clock::now() - _stalled_since > std::chrono::seconds(3) && !g_card_dead) {
          say("TX stalled: no frame reported sent for 3 s; restarting the radio");
          /* Whether the DMA consumed the frames and which reports did come
           * back tells a stuck ring from missing TX-free reports (#94). */
          say("TX stalled: %s", _dev.tx_ring_state().c_str());
          std::string types;
          for (unsigned t = 0; t < 32; t++)
            if (_dev.rx_types[t]) types += " type" + std::to_string(t) + "=" + std::to_string(_dev.rx_types[t]);
          say("TX stalled: RX packets by type:%s", types.c_str());
          g_card_dead = true;
          g_stop = true;
        }
      } else {
        _stalled_since = Clock::time_point{};
      }
      // Drain productive passes immediately. Only real unicast traffic
      // renews the 80 ms window, not beacons or firmware completions (#515).
      if (!did) {
        const uint64_t t = now_us();
        const bool recent_data = _last_awdl_data_us && t - _last_awdl_data_us < 80000;
        // schedule() looks 2 ms ahead. Do not sleep across a router/AWDL switch.
        const bool switch_due = _timeshare &&
            _away[_aw.entry(t + 2000)] != _away[_aw.entry(t + 4000)];
        const bool sta_busy = mt7925 && _sta &&
            (_sta->tx_pending() || (_sta_dev && _sta_dev->inflight_count()) ||
             (_last_sta_data_us && t - _last_sta_data_us < 40000));
        const bool pending = mt7925 ? (_mt7925_unicast_inflight != 0 || sta_busy)
                                    : !data.empty() || (_sta_dev && _sta_dev->inflight_count());
        if (g_panel_open.load(std::memory_order_relaxed) || pending || recent_data || _ps_asked || switch_due)
          YieldProcessor();
        else
          Sleep(1);
      }
      const auto maint_interval = (mt7925 && !_inflight_wcid.empty())
                                      ? std::chrono::milliseconds(50)
                                      : std::chrono::milliseconds(250);
      if (Clock::now() - last_peer_maint > maint_interval) {
        if (!station_only()) maintain_peers(now_us(), data.empty());
        last_peer_maint = Clock::now();
      }
      if (Clock::now() - last_report > std::chrono::seconds(10)) {
        report();
        last_report = Clock::now();
      }
    }
    // A stop requested during a disconnect may end the loop before reset.
    std::lock_guard<std::mutex> lock(_mutex);
    _reset_done.notify_one();
  }

  void report() {
    say("rx: %llu frames, %llu awdl, %llu addressed to us (%llu%% repeats); tx: %llu sent, %llu acked, "
        "%llu failed, %llu refused; data rate %s (up %llu, down %llu); ADDBA declined %llu; "
        "stations %u, firmware-rate data %llu, A-MPDU rx sessions %llu tx sessions %llu; power-save bit on %llu",
        _rx, _rx_awdl, _rx_to_us, _rx_to_us ? _rx_to_us_retry * 100 / _rx_to_us : 0ull, _tx, _tx_acked,
        _tx_failed, _tx_refused, _ladder.levels[_ladder.level].first.c_str(), _ladder.up, _ladder.down,
        _addba_declined, static_cast<unsigned>(_peers.size()), _tx_sta, _rx_ba_sessions, _tx_ba_sessions,
        _rx_to_us_pm);
    if (_dev.is_mt7925())
      say("unicast data TX completions: %llu ACKed, %llu failed; peer-window retries %llu sent, %llu ACKed, "
          "%llu ack-purged, %llu expired; off-window holds %llu; slot-follow ch %u moves %llu (%llu us avg)",
          _unicast_acked, _unicast_failed, _window_retries, _window_retry_acked,
          _zombie_purged, _retry_expired, _window_holds, _follow_ch, _moves, _moves ? _move_us / _moves : 0ull);
    if (_sta) {
      const MtStation::Stats &s = _sta_dev->stats();
      unsigned router = 0;
      if (_timeshare) {
        for (uint8_t a : _away) router += a;
      } else if (station_only() && station_on_air() && !_scan.active) {
        router = 16;
      }
      say("wifi: %s, %llu packets in, %llu out; frames to the AP %llu sent, %llu acked, %llu failed, %llu held, "
          "%llu dropped, rate %s (%llu at it); from the AP %llu (and %llu to others), %llu opened, %llu bad MIC, "
          "%llu without key, %llu replayed, %llu repeats, %llu sent again by the AP, A-MPDU sessions %u (%llu "
          "reordered, %llu late); sleep/wake frames %llu/%llu sent, %llu/%llu acked; channel moves "
          "%llu (%llu us average, %llu us longest), %u of 16 entries on the router's channel%s, %llu%% of the time "
          "there; AWDL frames held too long %llu",
          _sta->state_name(), _sta->rx_packets(), _sta->tx_packets(), s.tx, s.tx_acked, s.tx_failed, s.tx_held,
          s.tx_dropped, _sta_dev->rate_name().c_str(), s.tx_fw, s.rx, s.rx_others, s.rx_opened, s.rx_bad_mic,
          s.rx_no_key, s.rx_replay, s.rx_repeat, s.rx_retry, s.rx_ba, s.rx_reordered, s.rx_late, s.sleep_sent,
          s.wake_sent, s.sleep_acked, s.wake_acked, _moves,
          _moves ? _move_us / _moves : 0ull, _move_us_max, router,
          _aw.valid ? "" : " (no AWDL clock yet)", _here_total_us ? _here_us * 100 / _here_total_us : 0ull, _tx_stale);
    }
  }

  uint8_t channel = 0, width = 20;
  bool aggregate = true;

private:
  /* ---- Wi-Fi station: events, answers, the channel scheduler, scans ---- */

  unsigned station_tick() {
    unsigned did = 0;
    _sta->tick(now_us());
    _sta_dev->tick();
    RxFrame late{};
    while (_sta_dev->take(late)) {
      if (late.len >= 24 && is_data(fc_of(late.data))) _last_sta_data_us = now_us();
      _sta->on_frame(late);
      did++;
    }
    if (_sta->state() != _published_wifi) {
      _published_wifi = _sta->state();
      if (_published_wifi == WifiStation::State::Running) _running_since = Clock::now();
      if (_published_wifi == WifiStation::State::Failed && !_sta->unsupported().empty())
        say("event: wifi-unsupported %s", _sta->unsupported().c_str());
      say("event: wifi %s", _sta->state_name());
    }
    std::vector<uint8_t> ans;
    while (_sta->take_addba(ans)) {
      TxRate r; /* 6 Mb/s */
      _sta_dev->sta_transmit(ans.data(), ans.size(), r, (ans[1] & 0x40) != 0);
      did++;
    }
    return did;
  }

  bool station_on_air() const { return _sta && _sta_dev->joined(); }

  bool station_only() const { return _sta && _dev.is_mt7925() && !_pipe.connected(); }

  bool on_awdl_air() const {
    if (_scan.active || station_only()) return false;
    const uint8_t at = _dev.channel();
    return at == channel || (_follow_ch != 0 && at == _follow_ch);
  }

  /* The channel the card should be on now, and moves it there. */
  unsigned schedule() {
    if (_scan.active) return scan_step();
    uint8_t want = channel, want_w = width;
    _timeshare = false;
    if (station_only()) {
      _follow_ch = 0;
      return station_on_air() ? move_to(_sta_dev->channel(), _sta_dev->width()) : 0;
    }
    if (station_on_air()) {
      _follow_ch = 0;
      const uint8_t s = _sta_dev->channel();
      const WifiStation::State st = _sta->state();
      const bool joining = st == WifiStation::State::Listening || st == WifiStation::State::Authenticating ||
                           st == WifiStation::State::Associating || st == WifiStation::State::Handshake;
      if (s == channel) {
        want_w = width;
      } else if (joining) {
        /* A join takes the card for the second or so it needs, at AWDL's
         * width (the sniffer's): the moves stay the RF switch alone. */
        want = s;
        want_w = width;
      } else if (st == WifiStation::State::Running && Clock::now() - _running_since < std::chrono::seconds(3)) {
        /* The first seconds after joining (DHCP, ARP, the router's own
         * checks) stay with the router: leaving at once got us
         * disconnected, reason 1, twice in a row. */
        want = s;
        want_w = _sta_dev->width();
      } else if (st == WifiStation::State::Running) {
        _timeshare = true;
        const uint64_t t = now_us();
        plan(t, s);
        /* A little early, so the card is there when the entry begins. */
        if (_away[_aw.entry(t + 2000)]) {
          want = s;
          want_w = _sta_dev->width();
        }
      }
    } else if (_dev.is_mt7925() && channel > 14 && _last_awdl_data_us &&
               now_us() - _last_awdl_data_us < 3000000ull && !_peer_windows.empty()) {
      const auto now = Clock::now();
      uint8_t chosen_alt = 0;
      uint8_t away[16] = {};
      awdl::PeerTxWindow active_w{};
      uint64_t best_score = 0;
      for (const auto &kv : _peer_windows) {
        const Peer *peer = find_peer_const(kv.first.data());
        if (!_peers.empty() && peer == nullptr) continue;
        awdl::PeerTxWindow w = kv.second;
        if (w.sampled == Clock::time_point{}) w.inherit_sync(_master_sync);
        if (!w.valid(now)) continue;
        uint8_t cand_away[16] = {};
        const uint8_t alt = w.secondary_5g_channel(channel, cand_away);
        if (alt == 0) continue;
        const uint64_t score = (kv.first == _last_active_peer ? (1ull << 62) : 0ull) +
                               (peer ? peer->last_active_us : 1ull);
        if (chosen_alt == 0 || score > best_score) {
          chosen_alt = alt;
          active_w = w;
          best_score = score;
          std::memcpy(away, cand_away, 16);
        }
      }
      if (chosen_alt != 0) {
        if (_follow_ch != chosen_alt) {
          _follow_ch = chosen_alt;
          say("slot-follow: dual-channel AWDL active across channels %u and %u (%u MHz)", channel, _follow_ch, width);
        }
        std::memcpy(_follow_away, away, 16);
        want = active_w.desired_channel_at(now, channel, _follow_ch);
        want_w = want == 165 ? 20 : width;
        if (want != _dev.channel() && _mt7925_unicast_inflight > 0) {
          if (_follow_drain_since == Clock::time_point{}) {
            _follow_drain_since = now;
            return 0;
          }
          if (now - _follow_drain_since < std::chrono::milliseconds(8)) return 0;
        }
        _follow_drain_since = {};
      } else {
        _follow_ch = 0;
        _follow_drain_since = {};
      }
    } else {
      _follow_ch = 0;
      _follow_drain_since = {};
    }
    return move_to(want, want > 14 ? want_w : 20);
  }

  /* Which of the 16 entries go to the router. While AirDrop moves data, the
   * plan's tables (Apple's, coex_plan.h) give AWDL most of them. Otherwise
   * Wi-Fi keeps 12: Apple's idle table (4 for the router) assumes AWDL is up
   * only while something uses it, and windrop's is up all the time, with
   * iPhones nearby talking AWDL now and then (2026-11-24: 130 KB/s). */
  void plan(uint64_t t, uint8_t s) {
    const bool moving = _last_awdl_data_us && t - _last_awdl_data_us < awdl_plan::kDataHoldUS;
    _meter.note(t, _sta->rx_packets() + _sta->tx_packets(), _sta->rx_bytes() + _sta->tx_bytes());
    uint8_t away[16];
    if (!moving || !awdl_plan::plan_entries(true, s, _sta_dev->width(), channel, true, _meter.cls, away)) {
      std::memcpy(away, kNoPeerAway, 16);
    }
    if (std::memcmp(away, _away, 16) != 0) {
      std::memcpy(_away, away, 16);
      unsigned n = 0;
      for (uint8_t a : away) n += a;
      say("timeshare: %u of 16 entries on the router's channel %u (%s)", n, s,
          moving ? "AirDrop moving data" : "AirDrop idle");
    }
  }

  unsigned move_to(uint8_t want, uint8_t w) {
    const uint8_t at = _dev.channel();
    const bool at_router = station_on_air() && at == _sta_dev->channel();
    /* Time on the router's channel while joined (the report's share). */
    const uint64_t t = now_us();
    if (_here_last_us && _sta && _sta->state() == WifiStation::State::Running) {
      _here_total_us += t - _here_last_us;
      if (at_router) _here_us += t - _here_last_us;
    }
    _here_last_us = t;
    if (want == at && w == _dev.width_mhz() && !_move_failed) {
      if (_ps_asked) {
        _ps_asked = false;
        if (at_router && _sta_dev->associated() && _sta && _sta->state() == WifiStation::State::Running)
          _sta_dev->send_null(false);
      }
      if (_sta) _sta_dev->on_channel(at_router);
      return 0;
    }
    /* Leaving the router: hold new frames so PLE SRAM drains before switching,
     * and tell the AP we sleep so it buffers downlink frames while we're away. */
    const bool running = _sta && _sta->state() == WifiStation::State::Running;
    if (want != at && at_router && _sta_dev->associated() && running) {
      if (!_ps_asked) {
        _sta_dev->on_channel(false);
        _sta_dev->send_null(true);
        _ps_asked = true;
        _ps_at = Clock::now();
        return 1;
      }
      if ((_sta_dev->inflight_count() > 0 || _sta_dev->null_pending()) &&
          Clock::now() - _ps_at < std::chrono::milliseconds(8))
        return 0;
    }
    _ps_asked = false;
    if (_sta) _sta_dev->on_channel(false);
    const auto t0 = Clock::now();
    const bool ok = _dev.set_channel(want, w);
    const uint64_t us =
        static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - t0).count());
    _moves++;
    _move_us += us;
    if (us > _move_us_max) _move_us_max = us;
    if (!ok && _move_fail_logged++ < 5) say("channel move to %u failed", want);
    /* The switch may not have happened: the next round does it once more. */
    _move_failed = !ok && !_move_failed;
    const bool to_router = station_on_air() && want == _sta_dev->channel();
    if (to_router) {
      _sta_dev->on_channel(true);
      if (_sta_dev->associated() && running && want != channel) _sta_dev->send_null(false);
    }
    return 1;
  }

  /* ---- Scans for the service's Wi-Fi list: every channel in turn ---- */
  struct Scan {
    bool active = false, ps_done = false, background = false;
    std::vector<uint8_t> channels, ssid;
    size_t next = 0;
    Clock::time_point until{}, started{};
    uint64_t frames = 0, beacons = 0;
    std::map<uint8_t, std::pair<uint64_t, uint64_t>> heard; /* channel -> frames, beacons */
  } _scan;

  bool bg_scan_must_yield() const {
    return mt_policy::awdl_busy_for_bg_scan(
        now_us(), _last_awdl_data_us, _data_lane_busy,
        _mt7925_unicast_inflight + static_cast<unsigned>(_inflight_wcid.size()),
        _window_retry_queue.size());
  }

  void start_scan(const std::vector<uint8_t> &ssid, bool background = false) {
    if (_scan.active) {
      if (!background && _scan.background) {
        _scan.background = false;
        if (ssid != _scan.ssid) {
          _scan.ssid = ssid;
          _scan.next = 0;
        }
      }
      return;
    }
    if (background && bg_scan_must_yield()) {
      say("scan: yielded to AirDrop traffic");
      say("event: scan-interrupted air-drop");
      return;
    }
    _scan = Scan{};
    _scan.active = true;
    _scan.background = background;
    _scan.ssid = ssid;
    _scan.started = Clock::now();
    for (uint8_t c = 36; c <= 64; c += 4) _scan.channels.push_back(c);
    for (uint8_t c = 100; c <= 144; c += 4) _scan.channels.push_back(c);
    for (uint8_t c = 149; c <= 165; c += 4) _scan.channels.push_back(c);
    if (!_dev.is_mt7925())
      for (uint8_t c = 1; c <= 13; c++) _scan.channels.push_back(c);
    say("event: scan-started");
  }

  unsigned scan_step() {
    if (_scan.background && bg_scan_must_yield()) {
      _scan.active = false;
      _ps_asked = false;
      say("scan: yielded to AirDrop traffic");
      say("event: scan-interrupted air-drop");
      return move_to(channel, channel > 14 ? width : 20);
    }
    const auto now = Clock::now();
    if (!_scan.ps_done) {
      const bool running = _sta && _sta->state() == WifiStation::State::Running;
      if (station_on_air() && running && _dev.channel() == _sta_dev->channel()) {
        if (!_ps_asked) {
          _sta_dev->send_null(true);
          _ps_asked = true;
          _ps_at = now;
          return 1;
        }
        if (_sta_dev->null_pending() && now - _ps_at < std::chrono::milliseconds(8)) return 0;
      }
      _ps_asked = false;
      _scan.ps_done = true;
      if (_sta) _sta_dev->on_channel(false);
    }
    if (_scan.until != Clock::time_point{} && now < _scan.until) return 0;
    if (_scan.next >= _scan.channels.size()) {
      _scan.active = false;
      std::string heard;
      for (const auto &[ch, c] : _scan.heard)
        heard += " " + std::to_string(ch) + ":" + std::to_string(c.first) + "/" + std::to_string(c.second);
      say("scan: %llu frames, %llu beacons or probe responses (channel:frames/beacons%s)", _scan.frames,
          _scan.beacons, heard.c_str());
      unsigned n = 0;
      for (const auto &[bssid, b] : _bss) {
        if (b.seen < _scan.started || b.ssid.empty()) continue;
        std::string hex;
        char h[3];
        for (unsigned char c : b.ssid) {
          std::snprintf(h, sizeof(h), "%02x", c);
          hex += h;
        }
        say("event: bss %s %u %d %s %s", bssid.c_str(), b.channel, b.dbm, b.security.c_str(), hex.c_str());
        n++;
      }
      say("event: scan-done %u", n);
      return 1;
    }
    const uint8_t ch = _scan.channels[_scan.next++];
    _dev.set_channel(ch, 20);
    const bool radar = ch >= 52 && ch <= 144;
    if (!radar) probe(ch);
    /* From when the card is there: a beacon every 102 ms, so a radar
     * channel (listening only) gets two intervals; one interval (120 ms)
     * often missed the AP when the move ran late. */
    _scan.until = Clock::now() + std::chrono::milliseconds(radar ? 250 : 150);
    return 1;
  }

  /* A broadcast probe request, for the wildcard SSID or the one asked for. */
  void probe(uint8_t ch) {
    std::vector<uint8_t> f(24, 0);
    f[0] = 0x40;
    std::memset(&f[4], 0xff, 6);
    std::memcpy(&f[10], _own_set ? _own.data() : _dev.mac_address(), 6);
    std::memset(&f[16], 0xff, 6);
    _seq = static_cast<uint16_t>((_seq + 1) & 0xfff);
    f[22] = static_cast<uint8_t>(_seq << 4);
    f[23] = static_cast<uint8_t>(_seq >> 4);
    f.push_back(0);
    f.push_back(static_cast<uint8_t>(_scan.ssid.size()));
    f.insert(f.end(), _scan.ssid.begin(), _scan.ssid.end());
    if (ch <= 14) f.insert(f.end(), {1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24});
    else f.insert(f.end(), {1, 8, 0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48, 0x60, 0x6c});
    _dev.force_no_ack = 1;
    _dev.transmit(f.data(), f.size(), Mt7902::tx_rate_ofdm(6));
    _dev.force_no_ack = -1;
  }

  void note_bss(const Mt7902::RxFrame &f) {
    const uint16_t fc = fc_of(f.data);
    const bool beacon = f.len >= 36 && ((fc & 0xfc) == 0x80 || (fc & 0xfc) == 0x50);
    if (_scan.active) {
      _scan.frames++;
      _scan.beacons += beacon;
      auto &h = _scan.heard[f.channel];
      h.first++;
      h.second += beacon;
    }
    if (!beacon) return;
    const std::string key = mac_str(f.data + 16);
    if (_bss.size() >= 256 && !_bss.count(key)) return;
    BssSeen &b = _bss[key];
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
    b.security = bss_security(ies, n, static_cast<uint16_t>(f.data[34] | f.data[35] << 8));
    b.seen = Clock::now();
  }

  bool handle(const ClientMsg &m) {
    const bool six = m.payload.size() == 6;
    if (m.type == RADIO_LINK_TX) return send_client_frame(m);
    if (m.type == kStaEthernet) {
      if (_sta) {
        _last_sta_data_us = now_us();
        _sta->on_ethernet(m.payload.data(), m.payload.size());
      }
      return true;
    }
    if (m.type == kScanRequest) {
      start_scan(m.payload, false);
      return true;
    }
    if (m.type == kBackgroundScan) {
      start_scan(m.payload, true);
      return true;
    }
    if (m.type == kRejoinRequest) {
      if (_sta) {
        say("event: wifi-stall");
        _sta->rejoin("the gateway stopped answering");
      }
      return true;
    }
    if (m.type == RADIO_LINK_SET_ADDRESS && six) {
      std::memcpy(_own.data(), m.payload.data(), 6);
      _own_set = true;
      adopt_identity();
    } else if (m.type == RADIO_LINK_SET_BSSID_FILTER && six) {
      std::memcpy(_bssid.data(), m.payload.data(), 6);
      _bssid_set = _bssid != Mac{};
      adopt_identity();
    } else if (m.type == RADIO_LINK_SET_CHANNEL && m.payload.size() == 1 && m.payload[0] != channel) {
      /* AWDL's channel: the scheduler takes the card there. */
      clear_retry_frames();
      say("channel %u -> %u", channel, m.payload[0]);
      channel = m.payload[0];
    }
    return true;
  }

  void adopt_identity() {
    if (!_own_set) return;
    clear_retry_frames();
    _rx_reorder.clear();
    _peers.clear(); /* re-adding the interface drops its stations */
    const Mac bssid = _bssid_set ? _bssid : Mac{kAwdlBssid[0], kAwdlBssid[1], kAwdlBssid[2], kAwdlBssid[3], kAwdlBssid[4], kAwdlBssid[5]};
    if (_dev.set_identity(_own.data(), bssid.data()))
      say("acknowledging frames for %s (BSSID %s)", mac_str(_own.data()).c_str(), mac_str(bssid.data()).c_str());
    else
      say("the card will not acknowledge frames for the client; peers will repeat everything they send it");
  }

  unsigned mt7925_allowed_inflight(const ClientMsg *next, Clock::time_point now) const {
    if (!_dev.is_mt7925()) return 1024;
    if (!next) return kMt7925UnicastSlots;
    const uint8_t *f = nullptr;
    size_t len = 0;
    if (!extract_client_frame(*next, f, len) || std::memcmp(f + 16, kAwdlBssid, 6) != 0)
      return kMt7925UnicastSlots;
    Mac dst{};
    std::memcpy(dst.data(), f + 4, 6);
    const Peer *peer = find_peer_const(dst.data());
    const unsigned cap = (peer && peer->tx_ba) ? kMt7925BaUnicastSlots : kMt7925UnicastSlots;
    const auto it = _peer_windows.find(dst);
    if (it == _peer_windows.end()) return cap;
    awdl::PeerTxWindow w = it->second;
    if (w.sampled == Clock::time_point{}) w.inherit_sync(_master_sync);
    const uint8_t cur_ch = _dev.channel();
    if (!w.valid(now) || !w.has_channel(cur_ch)) return cap;
    const unsigned rec = w.recommended_inflight(now, cur_ch, cap);
    if (rec == 0 && now < _hold_off_until) return 2u;
    return rec > 0 ? rec : 1u;
  }

  bool data_slot_available(const ClientMsg *next = nullptr, Clock::time_point now = Clock::now()) const {
    return _dev.tx_slots_free() > kReservedSlots &&
           (!_dev.is_mt7925() || _mt7925_unicast_inflight < mt7925_allowed_inflight(next, now));
  }

  static bool extract_client_frame(const ClientMsg &m, const uint8_t *&f, size_t &len) {
    if (m.type != RADIO_LINK_TX || m.payload.size() < 4) return false;
    const size_t rt = m.payload[2] | static_cast<size_t>(m.payload[3]) << 8;
    if (rt >= m.payload.size() || m.payload.size() - rt < 24) return false;
    f = m.payload.data() + rt;
    len = m.payload.size() - rt;
    return true;
  }

  bool has_earlier_flow_retry(const ClientMsg &m) const {
    if (_window_retry_queue.empty()) return false;
    const uint8_t *f = nullptr;
    size_t len = 0;
    AwDlTcp tcp;
    if (!extract_client_frame(m, f, len) || !awdl::parse_awdl_tcp(f, len, tcp) ||
        tcp.payload_bytes == 0)
      return false;
    const uint32_t key = awdl::TcpAckTracker::flow_key(tcp.source, tcp.destination);
    for (const auto &r : _window_retry_queue) {
      AwDlTcp pending;
      if (awdl::parse_awdl_tcp(r.bytes.data(), r.bytes.size(), pending) &&
          pending.payload_bytes > 0 && (pending.flags & 0x05u) == 0 &&
          awdl::TcpAckTracker::flow_key(pending.source, pending.destination) == key &&
          awdl::tcp_seq_gt(tcp.sequence, pending.sequence)) {
        return true;
      }
    }
    return false;
  }

  bool is_client_data_acked(const ClientMsg &m) const {
    if (!_dev.is_mt7925()) return false;
    const uint8_t *f = nullptr;
    size_t len = 0;
    return extract_client_frame(m, f, len) && _tcp_acks.is_outbound_acked(f, len);
  }

  bool can_send_client_data(const ClientMsg &m, Clock::time_point now) {
    if (!_dev.is_mt7925()) return true;
    const uint8_t *f = nullptr;
    size_t len = 0;
    if (!extract_client_frame(m, f, len)) return true;
    if (std::memcmp(f + 16, kAwdlBssid, 6) != 0) return true;
    Mac dst{};
    std::memcpy(dst.data(), f + 4, 6);
    const auto it = _peer_windows.find(dst);
    if (it == _peer_windows.end()) return true;
    awdl::PeerTxWindow w = it->second;
    if (w.sampled == Clock::time_point{}) w.inherit_sync(_master_sync);
    const uint8_t cur_ch = _dev.channel();
    if (!w.valid(now) || !w.has_channel(cur_ch)) {
      _hold_since = {};
      return true;
    }
    if (w.can_send(now, cur_ch, false)) {
      _hold_since = {};
      return true;
    }
    if (_follow_ch != 0 && w.has_channel(channel) && w.has_channel(_follow_ch)) {
      /* When dual-channel slot following is active, hold cleanly across the
       * 15 ms RF switch instead of spilling frames onto the wrong channel. */
      return false;
    }
    if (now < _hold_off_until) return true;
    if (_hold_since == Clock::time_point{}) {
      _hold_since = now;
      return false;
    }
    if (now - _hold_since >= kMaxGateHold) {
      _hold_since = {};
      _hold_off_until = now + kGateHoldOff;
      return true;
    }
    return false;
  }

  bool send_client_frame(const ClientMsg &m) {
    const std::vector<uint8_t> &msg = m.payload;
    if (msg.size() < 4) return true;
    const size_t rt = msg[2] | static_cast<size_t>(msg[3]) << 8;
    if (rt >= msg.size() || msg.size() - rt < 10) return true;
    const uint8_t *f = msg.data() + rt;
    const size_t len = msg.size() - rt;
    if (is_awdl(f, len)) {
      unsigned counter = 0, period = 0;
      if (frame_sync(f, len, counter, period)) {
        const uint64_t at = static_cast<uint64_t>(
            std::chrono::duration_cast<std::chrono::microseconds>(m.at.time_since_epoch()).count());
        _aw.note(at, counter, period);
      }
      if (_timeshare && station_on_air()) {
        /* Our channel sequence names the router where the card will be there. */
        _rewritten.assign(f, f + len);
        if (awdl_plan::rewrite_frame(_rewritten.data(), len, _away, _sta_dev->channel()))
          return send_frame(_rewritten.data(), len, false);
      } else if (_follow_ch != 0) {
        _rewritten.assign(f, f + len);
        if (awdl_plan::rewrite_frame(_rewritten.data(), len, _follow_away, _follow_ch))
          return send_frame(_rewritten.data(), len, false);
      }
    }
    return send_frame(f, len, false);
  }

  static bool is_pure_tcp_ack(const uint8_t *f, size_t len) {
    AwDlTcp tcp;
    return awdl::parse_awdl_tcp(f, len, tcp) && tcp.payload_bytes == 0 && (tcp.flags & 0x17u) == 0x10u;
  }

  /* Returns false only when the card has no room: the caller retries. */
  bool send_frame(const uint8_t *f, size_t len, bool ours) {
    if (station_only()) return true;
    const uint16_t fc = fc_of(f);
    const bool group = (f[4] & 1) != 0;
    const bool unicast_data = is_data(fc) && !group;
    if (unicast_data && !ours) _last_awdl_data_us = now_us();
    if (unicast_data && !ours && len >= 24) {
      Peer *p = (!_dev.is_mt7925() || len >= 800) ? station(f + 4) : find_peer(f + 4);
      if (p) {
        p->last_active_us = now_us();
        if (len >= 800 || p->rx_bulk > 0) _last_active_peer = p->addr;
      }
      if (p && p->sta_ok) {
        if (len >= 800) p->bulk_frames++;
        if (!_dev.is_mt7925() || len >= 800) {
          return send_to_station(*p, f, len, false);
        }
        if ((p->rx_bulk >= 2 || p->bulk_frames >= 2) && is_pure_tcp_ack(f, len)) {
          return send_to_station(*p, f, len, true);
        }
      }
    }
    const bool mt7925_unicast = _dev.is_mt7925() && unicast_data;
    bool closing_tcp = false;
    if (mt7925_unicast && !ours && len >= 24) {
      AwDlTcp tx_tcp;
      if (awdl::parse_awdl_tcp(f, len, tx_tcp)) {
        closing_tcp = (tx_tcp.flags & 0x05u) != 0;
        _tcp_acks.note_local_tx(tx_tcp);
        if (tx_tcp.payload_bytes > 0) {
          const uint32_t key = awdl::TcpAckTracker::flow_key(tx_tcp.source, tx_tcp.destination);
          _zombie_purged += std::erase_if(_window_retry_queue, [&](const RetryFrame &r) {
            AwDlTcp old_tcp;
            return awdl::parse_awdl_tcp(r.bytes.data(), r.bytes.size(), old_tcp) &&
                   old_tcp.payload_bytes > 0 &&
                   awdl::TcpAckTracker::flow_key(old_tcp.source, old_tcp.destination) == key &&
                   old_tcp.sequence == tx_tcp.sequence;
          });
        }
      }
    }
    const bool small_ctrl_pkt = _dev.is_mt7925() && len < 800;
    const uint16_t rate = (unicast_data && !small_ctrl_pkt)
                              ? _ladder.levels[_ladder.level].second
                              : Mt7902::tx_rate_ofdm(6);
    _dev.force_no_ack = channel <= 14 ? 1 : -1;
    const int token = _dev.transmit(f, len, rate, 0, mt7925_unicast ? kMt7925TxAttempts : 15u);
    if (token < 0) {
      if (_dev.tx_slots_free() == 0) return false;
      _tx_refused++;
      return true;
    }
    _tx++;
    _inflight[static_cast<unsigned>(token)] = unicast_data;
    if (unicast_data && !small_ctrl_pkt) _ladder_tokens.insert(static_cast<unsigned>(token));
    if (mt7925_unicast) ++_mt7925_unicast_inflight;
    if (mt7925_unicast && !ours && len >= 24 &&
        std::memcmp(f + 16, kAwdlBssid, 6) == 0) {
      Mac dst{};
      std::memcpy(dst.data(), f + 4, 6);
      awdl::PeerTxWindow sched{};
      if (const auto w = _peer_windows.find(dst); w != _peer_windows.end()) sched = w->second;
      sched.inherit_sync(_master_sync);
      const bool unestablished_probe = find_peer_const(dst.data()) == nullptr;
      const auto life = (closing_tcp || unestablished_probe) ? std::chrono::milliseconds(180) : kPeerRetryLifetime;
      const unsigned tries = (closing_tcp || unestablished_probe) ? 4u : kPeerRetryAttempts;
      _retry_candidates.emplace(static_cast<unsigned>(token),
          RetryFrame{{f, f + len}, Clock::now() + life, {}, {}, sched, tries, 0, ++_retry_enqueue_seq});
    }
    trace_tx(static_cast<unsigned>(token), f, len, unicast_data);
    (void)ours;
    return true;
  }

  void on_tx_status(unsigned token, bool acked, unsigned tries) {
    if (_sta_dev && _sta_dev->on_tx_status(token, acked)) return;
    auto it = _inflight.find(token);
    const bool unicast_data = it != _inflight.end() && it->second;
    if (it != _inflight.end()) _inflight.erase(it);
    const bool was_wcid = _inflight_wcid.erase(token) > 0;
    const bool flushed_wcid = _flushing_stalled_wcid && was_wcid;
    if (was_wcid && !flushed_wcid) ++_wcid_tx_done;
    if (_dev.is_mt7925() && unicast_data && _mt7925_unicast_inflight > 0) --_mt7925_unicast_inflight;
    const bool effective_acked = flushed_wcid ? false : acked;
    effective_acked ? _tx_acked++ : _tx_failed++;
    if (_trace_tokens.erase(token))
      say("awdl-tcp TX complete token=%u acked=%u tries=%u%s", token, acked ? 1u : 0u, tries,
          flushed_wcid ? " (wcid-flushed)" : "");
    const bool was_retry = _retry_tokens.erase(token) > 0;
    if (was_retry && effective_acked) ++_window_retry_acked;
    if (auto candidate = _retry_candidates.extract(token); candidate && !effective_acked &&
        candidate.mapped().attempts_left &&
        Clock::now() < candidate.mapped().expires) {
      if (_tcp_acks.is_outbound_acked(candidate.mapped().bytes.data(), candidate.mapped().bytes.size()))
        ++_zombie_purged;
      else if (flushed_wcid) {
        candidate.mapped().retry_after = {};
        candidate.mapped().awake_until = {};
        _flushed_requeue.push_back(std::move(candidate.mapped()));
      } else if (_window_retry_queue.size() < kMaxWindowRetryQueue) {
        if (was_retry)
          _window_retry_queue.push_front(std::move(candidate.mapped()));
        else
          _window_retry_queue.push_back(std::move(candidate.mapped()));
      }
    }
    const bool ladder_sample = _ladder_tokens.erase(token) > 0;
    if (unicast_data) {
      effective_acked ? _unicast_acked++ : _unicast_failed++;
      if (!_dev.is_mt7925() || ladder_sample) _ladder.result(effective_acked);
    }
  }

  void trace_tx(unsigned token, const uint8_t *frame, size_t size, bool unicast) {
    if (!_trace_tcp || !unicast || _trace_count >= 4096) return;
    if (const auto tcp = awdl_tcp(frame, size)) {
      _trace_tokens.insert(token);
      trace_tcp_packet("TX", token, *tcp);
    }
  }

  struct RetryFrame {
    std::vector<uint8_t> bytes;
    Clock::time_point expires, awake_until, retry_after;
    awdl::PeerTxWindow schedule;
    unsigned attempts_left;
    uint8_t sta_wcid = 0;
    uint64_t enqueue_order = 0;
  };

  void clear_retry_frames() {
    _retry_candidates.clear();
    _retry_tokens.clear();
    _window_retry_queue.clear();
    _flushed_requeue.clear();
    _peer_windows.clear();
    _last_active_peer = {};
    _master_sync = {};
    _hold_since = {};
    _hold_off_until = {};
    for (Peer &p : _peers) p.last_pm_us = 0;
    _tcp_acks.clear();
  }

  void purge_acked_retries() {
    _zombie_purged += std::erase_if(_window_retry_queue, [this](const RetryFrame &r) {
      return _tcp_acks.is_outbound_acked(r.bytes.data(), r.bytes.size());
    });
    for (auto it = _retry_candidates.begin(); it != _retry_candidates.end();) {
      if (_tcp_acks.is_outbound_acked(it->second.bytes.data(), it->second.bytes.size())) {
        it = _retry_candidates.erase(it);
        ++_zombie_purged;
      } else {
        ++it;
      }
    }
  }

  unsigned retry_awake_frames() {
    if (_window_retry_queue.empty()) return 0;
    const auto now = Clock::now();
    _retry_expired += std::erase_if(_window_retry_queue, [now](const RetryFrame &r) { return now >= r.expires; });
    _zombie_purged += std::erase_if(_window_retry_queue, [this](const RetryFrame &r) {
      return _tcp_acks.is_outbound_acked(r.bytes.data(), r.bytes.size());
    });
    if (_window_retry_queue.empty() || !_pipe.connected() ||
        _retry_tokens.size() >= kMt7925MaxRetryInflight || !data_slot_available())
      return 0;
    const auto ready = std::find_if(_window_retry_queue.begin(), _window_retry_queue.end(),
                                    [this, now](const RetryFrame &r) {
                                      if (r.retry_after > now) return false;
                                      if (now < r.awake_until) return true;
                                      awdl::PeerTxWindow w = r.schedule;
                                      if (w.sampled == Clock::time_point{}) w.inherit_sync(_master_sync);
                                      const uint8_t cur_ch = _dev.channel();
                                      if (w.valid(now) && w.has_channel(cur_ch))
                                        return w.can_send(now, cur_ch, false);
                                      return _follow_ch == 0;
                                    });
    if (ready == _window_retry_queue.end()) return 0;
    auto &frame = ready->bytes;
    frame[1] |= 0x08;
    const unsigned tried = kPeerRetryAttempts > ready->attempts_left
                               ? (kPeerRetryAttempts - ready->attempts_left)
                               : 0u;
    int id = -1;
    uint8_t used_wcid = 0;
    const Peer *peer = frame.size() >= 10 ? find_peer_const(frame.data() + 4) : nullptr;
    if (ready->sta_wcid != 0 && tried < 8 && (fc_of(frame.data()) & 0x80u) &&
        peer && peer->sta_ok && peer->wcid == ready->sta_wcid && !peer->tx_ba) {
      id = _dev.transmit_sta(frame.data(), frame.size(), ready->sta_wcid, 0, false, 6u);
      used_wcid = ready->sta_wcid;
    } else {
      const uint16_t retry_rate = (frame.size() < 800 || tried >= 10)
                                      ? Mt7902::tx_rate_ofdm(6)
                                      : (tried < 2 ? Mt7902::tx_rate_ht(2)
                                                   : (tried < 5 ? Mt7902::tx_rate_ofdm(24)
                                                                : Mt7902::tx_rate_ofdm(12)));
      id = _dev.transmit(frame.data(), frame.size(), retry_rate, 0, kMt7925RetryTxAttempts);
    }
    if (id < 0) return 0;
    const auto token = static_cast<unsigned>(id);
    _inflight[token] = true;
    if (used_wcid != 0) _inflight_wcid[token] = used_wcid;
    ++_mt7925_unicast_inflight;
    trace_tx(token, frame.data(), frame.size(), true);
    _retry_tokens.insert(token);
    --ready->attempts_left;
    awdl::PeerTxWindow check = ready->schedule;
    check.inherit_sync(_master_sync);
    const auto spacing = (check.valid(now) && check.has_channel(channel))
                             ? kPeerRetrySpacing
                             : std::chrono::milliseconds(15);
    ready->retry_after = now + spacing;
    ready->awake_until = {};
    if (ready->attempts_left) _retry_candidates.emplace(token, std::move(*ready));
    _window_retry_queue.erase(ready);
    ++_tx;
    ++_window_retries;
    return 1;
  }

  void trace_tcp_packet(const char *direction, unsigned token, const AwDlTcp &tcp) {
    ++_trace_count;
    say("awdl-tcp %s token=%u ports=%u>%u flags=%02x seq=%u ack=%u bytes=%u",
        direction, token, tcp.source, tcp.destination, tcp.flags, tcp.sequence,
        tcp.acknowledgment, tcp.payload_bytes);
  }

  void on_rx(const Mt7902::RxFrame &f) {
    _rx++;
    if (f.len < 10) return;
    if (_own_set && f.len >= 16 && std::memcmp(f.data + 10, _own.data(), 6) == 0) return;
    const uint16_t fc = fc_of(f.data);
    const auto now = Clock::now();
    note_bss(f);
    if (station_on_air() && f.len >= 20) {
      const RxFrame r{f.data, f.len, f.dbm, f.channel, 0, 0, false};
      const bool bar = (f.data[0] & 0xfc) == 0x84 && std::memcmp(f.data + 10, _sta_dev->ap(), 6) == 0;
      if (bar || _sta->owns(r)) {
        _sta_dev->receive(f);
        RxFrame opened{};
        while (_sta_dev->take(opened)) _sta->on_frame(opened);
        return;
      }
    }
    if (station_only()) return;
    if (is_awdl(f.data, f.len)) {
      _rx_awdl++;
      if (!_peer_heard_here && f.channel == channel && channel > 14) {
        _peer_heard_here = true;
        say("AWDL peer heard on channel %u: transmitting allowed here", channel);
      }
      uint8_t seq[16];
      if (awdl::peer_sequence(f.data, f.len, seq) && std::memcmp(seq, _peer_seq, 16) != 0) {
        std::memcpy(_peer_seq, seq, 16);
        const unsigned ch = awdl::peer_channel(seq);
        if (ch && ch != _peer5g) {
          _peer5g = ch;
          say("event: peer-channel %u", ch);
        }
      }
      char c[3];
      if (awdl::peer_country(f.data, f.len, c) && _peer_country.note(c)) say("event: peer-country %s", _peer_country.confirmed);
      if (_dev.is_mt7925() && f.len >= 24 && f.channel == _dev.channel()) {
        _master_sync.parse_tlv4(f.data, f.len, now);
        Mac src{};
        std::memcpy(src.data(), f.data + 10, 6);
        auto &sched = _peer_windows[src];
        sched.note_frame(f.data, f.len, now);
        if (sched.sampled == Clock::time_point{}) sched.inherit_sync(_master_sync);
        if (sched.valid(now)) {
          for (auto &retry : _window_retry_queue)
            if (std::memcmp(retry.bytes.data() + 4, src.data(), 6) == 0) retry.schedule = sched;
          for (auto &candidate : _retry_candidates)
            if (std::memcmp(candidate.second.bytes.data() + 4, src.data(), 6) == 0) candidate.second.schedule = sched;
        }
      }
    }
    const bool to_us = _own_set && std::memcmp(f.data + 4, _own.data(), 6) == 0;
    if (_dev.is_mt7925() && f.len >= 16 && (f.data[1] & 0x10u) != 0) {
      if (Peer *pm_peer = find_peer(f.data + 10)) pm_peer->last_pm_us = now_us();
    }
    if (_dev.is_mt7925() && to_us && is_data(fc) && f.len >= 24 && f.channel == _dev.channel() &&
        std::memcmp(f.data + 16, kAwdlBssid, 6) == 0) {
      const bool pm = (f.data[1] & 0x10) != 0;
      Mac src{};
      std::memcpy(src.data(), f.data + 10, 6);
      _peer_windows[src].note_data_rx(now, pm);
      for (auto &retry : _window_retry_queue) {
        if (std::memcmp(retry.bytes.data() + 4, f.data + 10, 6) == 0) {
          retry.schedule.note_data_rx(now, pm);
          if (!pm) retry.awake_until = now + std::chrono::milliseconds(4);
        }
      }
      for (auto &candidate : _retry_candidates) {
        if (std::memcmp(candidate.second.bytes.data() + 4, f.data + 10, 6) == 0) {
          candidate.second.schedule.note_data_rx(now, pm);
          if (!pm) candidate.second.awake_until = now + std::chrono::milliseconds(4);
        }
      }
    }
    if (to_us && is_data(fc)) {
      const uint64_t rx_now = now_us();
      if (std::memcmp(f.data + 16, kAwdlBssid, 6) == 0) {
        std::memcpy(_last_active_peer.data(), f.data + 10, 6);
        if (Peer *p = find_peer(f.data + 10)) p->last_active_us = rx_now;
      }
      if (_dev.is_mt7925() && f.len >= 600 && std::memcmp(f.data + 16, kAwdlBssid, 6) == 0) {
        if (Peer *p = station(f.data + 10)) {
          p->rx_bulk++;
          p->last_active_us = rx_now;
        }
      }
      if (_dev.is_mt7925() && _tcp_acks.note_peer_rx(f.data, f.len)) purge_acked_retries();
      if (_trace_tcp && _trace_count < 4096)
        if (const auto tcp = awdl_tcp(f.data, f.len)) trace_tcp_packet("RX", 0, *tcp);
      _rx_to_us++;
      _last_awdl_data_us = rx_now;
      if (f.data[1] & 0x08) _rx_to_us_retry++;
      if (f.data[1] & 0x10) _rx_to_us_pm++; /* the peer says it is going to sleep */
    }
    if (to_us && is_action(fc) && f.len >= 24 + 4 && f.data[24] == 3) {
      block_ack_action(f);
      return;
    }
    if (is_awdl(f.data, f.len)) learn_caps(f);
    if (to_us && _rx_ba_sessions > 0 && f.len >= 20 && (f.data[0] & 0xfcu) == 0x84u) {
      _rx_reorder.on_bar(f.data, f.len, now_us(), [this](const uint8_t *d, size_t l, uint8_t, int8_t dbm) {
        queue_rx_to_client(d, l, dbm);
      });
      return;
    }
    if (f.len < 24 || !_pipe.connected()) return;
    if (_bssid_set && std::memcmp(f.data + 16, _bssid.data(), 6) != 0) return;
    if (to_us && _rx_ba_sessions > 0 &&
        _rx_reorder.process(f.data, f.len, f.channel, f.dbm, now_us(),
                            [this](const uint8_t *d, size_t l, uint8_t, int8_t dbm) {
                              queue_rx_to_client(d, l, dbm);
                            })) {
      return;
    }
    queue_rx_to_client(f.data, f.len, f.dbm);
  }

  void queue_one_rx_mpdu(const uint8_t *data, size_t len, int8_t dbm) {
    /* Radiotap: FLAGS and DBM_ANTSIGNAL only, as winawdl's radio. */
    _msg.assign(10, 0);
    _msg[2] = 10;
    const uint32_t present = (1u << 1) | (1u << 5);
    std::memcpy(&_msg[4], &present, 4);
    _msg[9] = static_cast<uint8_t>(dbm);
    _msg.insert(_msg.end(), data, data + len);
    if (_msg.size() <= RADIO_LINK_MAX_PAYLOAD)
      _pipe.queue_send(RADIO_LINK_RX, {_msg.data(), _msg.size()});
  }

  void queue_rx_to_client(const uint8_t *data, size_t len, int8_t dbm) {
    if (len < 24 || !_pipe.connected()) return;
    if (_bssid_set && std::memcmp(data + 16, _bssid.data(), 6) != 0) return;
    /* Split QoS Data A-MSDUs (QoS Control bit 7 = 0x80) into standard MPDUs for awdld. */
    if (_dev.is_mt7925() && len >= 26 && (data[0] & 0x8cu) == 0x88u) {
      const uint16_t fc = fc_of(data);
      const size_t qos_off = ((fc & 0x0300u) == 0x0300u) ? 30u : 24u;
      const size_t hdr_len = qos_off + 2u + ((fc & 0x8000u) ? 4u : 0u);
      if (len > hdr_len + 14u && (data[qos_off] & 0x80u) != 0) {
        size_t off = hdr_len;
        unsigned emitted = 0;
        while (off + 14u <= len) {
          const size_t sub_len = (static_cast<size_t>(data[off + 12]) << 8) | data[off + 13];
          if (sub_len == 0 || off + 14u + sub_len > len) break;
          const uint8_t *sub_ptr = data + off + 14u;
          size_t clean_len = sub_len;
          size_t skip = 0, inner_len = 0;
          if (awdl::unwrap_rfc1042_awdl(sub_ptr, sub_len, skip, inner_len)) {
            sub_ptr += skip;
            clean_len = inner_len;
          }
          _amsdu_mpdu.resize(hdr_len + clean_len);
          std::memcpy(_amsdu_mpdu.data(), data, hdr_len);
          _amsdu_mpdu[qos_off] &= static_cast<uint8_t>(~0x80u);
          std::memcpy(_amsdu_mpdu.data() + hdr_len, sub_ptr, clean_len);
          if (_tcp_acks.note_peer_rx(_amsdu_mpdu.data(), _amsdu_mpdu.size()))
            purge_acked_retries();
          queue_one_rx_mpdu(_amsdu_mpdu.data(), _amsdu_mpdu.size(), dbm);
          emitted++;
          const size_t step = (14u + sub_len + 3u) & ~size_t(3u);
          if (off + step > len) break;
          off += step;
        }
        if (emitted > 0) return;
      } else if (len > hdr_len + 16u) {
        size_t skip = 0, inner_len = 0;
        if (awdl::unwrap_rfc1042_awdl(data + hdr_len, len - hdr_len, skip, inner_len)) {
          _amsdu_mpdu.resize(hdr_len + inner_len);
          std::memcpy(_amsdu_mpdu.data(), data, hdr_len);
          std::memcpy(_amsdu_mpdu.data() + hdr_len, data + hdr_len + skip, inner_len);
          if (_tcp_acks.note_peer_rx(_amsdu_mpdu.data(), _amsdu_mpdu.size()))
            purge_acked_retries();
          queue_one_rx_mpdu(_amsdu_mpdu.data(), _amsdu_mpdu.size(), dbm);
          return;
        }
      }
    }
    queue_one_rx_mpdu(data, len, dbm);
  }

  /* ---- Peer stations and Block Ack (A-MPDU) ----
   * A peer we exchange unicast data with on 5 GHz gets a STA record: the
   * firmware then picks the rate (VHT at 80 MHz included) and the MAC keeps
   * Block Ack sessions, set up from the ADDBA handshake: the peer's requests
   * are accepted once the card is told (iPhone to PC in A-MPDUs), and we ask
   * the peer ourselves for TID 0 (PC to iPhone). Data to a station goes as
   * QoS data, TID 0, with our own sequence numbers. Anything failing falls
   * back to the fixed-rate path. */
  struct Peer {
    Mac addr{};
    uint8_t wcid = 0;
    bool sta_ok = false;
    bool ba_fallback = false;
    mt_policy::StaAddRetry sta_retry{};
    Mt7902::PeerCaps caps;
    uint16_t seq = 0;     /* TID 0 sequence number, last used */
    uint16_t ack_seq = 0; /* TID 6 sequence number for pure TCP ACKs */
    uint64_t data = 0, bulk_frames = 0, rx_bulk = 0;
    uint64_t last_tx_ba_us = 0, tx_ba_agreed_us = 0, last_active_us = 0, last_pm_us = 0;
    bool tx_ba = false, addba_pending = false;
    unsigned addba_tries = 0;
    uint16_t addba_ssn = 0;
    uint8_t dialog = 0;
    Clock::time_point addba_at{};
  };

  Peer *find_peer(const uint8_t *mac) {
    for (Peer &p : _peers)
      if (std::memcmp(p.addr.data(), mac, 6) == 0) return &p;
    return nullptr;
  }

  const Peer *find_peer_const(const uint8_t *mac) const {
    for (const Peer &p : _peers)
      if (std::memcmp(p.addr.data(), mac, 6) == 0) return &p;
    return nullptr;
  }

  /* Retries sta_add() with bounded backoff from maintain_peers() (never on the
   * TX/RX hot path) after removing any stale firmware STA record first. */
  bool maybe_retry_sta_add(Peer &p) {
    if (p.sta_ok) return false;
    const uint64_t t = now_us();
    if (!p.sta_retry.can_retry(t)) return false;
    const bool was_slow = p.sta_retry.in_slow_backoff();
    if (auto caps = _caps.find(mac_str(p.addr.data())); caps != _caps.end()) p.caps = caps->second;
    (void)_dev.sta_remove(p.wcid, p.addr.data());
    p.sta_ok = _dev.sta_add(p.wcid, p.addr.data(), p.caps);
    if (p.sta_ok) {
      p.sta_retry.note_ok();
      p.ba_fallback = false;
      p.addba_tries = 0;
      g_stations_up = true;
      say("station %s: wcid %u restored (firmware rate control)", mac_str(p.addr.data()).c_str(), p.wcid);
    } else {
      p.sta_retry.note_failed(now_us());
      if (!was_slow && p.sta_retry.in_slow_backoff()) {
        say("station %s: wcid %u sta_add still failing after %u tries; backing off to %llu s retries",
            mac_str(p.addr.data()).c_str(), p.wcid, p.sta_retry.fail_count,
            static_cast<unsigned long long>(p.sta_retry.cooldown_us() / 1000000ull));
      } else if (p.sta_retry.fail_count <= 3) {
        say("station %s: wcid %u sta_add retry #%u failed; retrying in %llu ms", mac_str(p.addr.data()).c_str(),
            p.wcid, p.sta_retry.fail_count, static_cast<unsigned long long>(p.sta_retry.cooldown_us() / 1000ull));
      }
    }
    return true;
  }

  /* The peer's station, set up on first use; nullptr where not possible. */
  Peer *station(const uint8_t *mac) {
    if (!aggregate || channel <= 14) return nullptr;
    if (Peer *p = find_peer(mac)) return p;
    uint8_t free_wcid = 0;
    for (uint8_t w = Mt7902::kFirstPeerWcid; w <= Mt7902::kLastPeerWcid; ++w) {
      const bool taken = std::any_of(_peers.begin(), _peers.end(), [w](const Peer &e) { return e.wcid == w; });
      if (!taken) {
        free_wcid = w;
        break;
      }
    }
    if (!free_wcid) return nullptr;
    Peer p;
    std::memcpy(p.addr.data(), mac, 6);
    p.wcid = free_wcid;
    p.last_active_us = now_us();
    auto caps = _caps.find(mac_str(mac));
    if (caps != _caps.end()) p.caps = caps->second;
    p.sta_ok = _dev.sta_add(p.wcid, mac, p.caps);
    if (p.sta_ok) {
      p.sta_retry.note_ok();
      g_stations_up = true;
    } else {
      p.sta_retry.note_failed(now_us());
    }
    say("station %s: wcid %u, %s (HT cap %04x, A-MPDU params %02x)", mac_str(mac).c_str(), p.wcid,
        p.sta_ok ? "firmware rate control" : "not accepted, fixed rates", p.caps.ht_cap, p.caps.ampdu_params);
    _peers.push_back(p);
    return &_peers.back();
  }

  /* AWDL TLV 7 (enhanced data rate capabilities): the sender's HT
   * capabilities, A-MPDU parameters and MCS set (OWL's frame.h). */
  void learn_caps(const Mt7902::RxFrame &f) {
    for (size_t i = 40; i + 3 <= f.len;) {
      const size_t value = size_t(f.data[i + 1]) | size_t(f.data[i + 2]) << 8;
      if (i + 3 + value > f.len) return;
      if (f.data[i] == 7 && value >= 6) {
        Mt7902::PeerCaps c;
        c.ht_cap = static_cast<uint16_t>(f.data[i + 5] | f.data[i + 6] << 8);
        c.ampdu_params = f.data[i + 7];
        c.rx_mcs[0] = f.data[i + 8];
        if (value >= 7 && f.data[i + 9] == 0) {
          c.rx_mcs[1] = 0;
          c.vht_mcs = 0xfffe;
          c.nss = 1;
        }
        _caps[mac_str(f.data + 10)] = c;
        return;
      }
      i += 3 + value;
    }
  }

  bool send_to_station(Peer &p, const uint8_t *f, size_t len, bool pure_ack = false) {
    const uint16_t fc = fc_of(f);
    const size_t hdr = 24;
    if ((fc & 0x0300) || len > 3800) return send_frame(f, len, true); /* 4-address or oversized */
    /* QoS data: TID 0 for bulk/BA traffic, TID 6 for pure TCP ACKs so they
     * never punch non-BA sequence holes in an active TID 0 A-MPDU session. */
    const uint8_t tid = (_dev.is_mt7925() && pure_ack) ? 6u : 0u;
    _qos.assign(f, f + hdr);
    _qos[0] = static_cast<uint8_t>(_qos[0] | 0x80);
    if (fc & 0x80) {
      _qos.insert(_qos.end(), f + hdr, f + len);
      _qos[hdr] = static_cast<uint8_t>((_qos[hdr] & 0xf0) | tid); /* normal ack */
    } else {
      _qos.push_back(tid);
      _qos.push_back(0);
      _qos.insert(_qos.end(), f + hdr, f + len);
    }
    const uint16_t seq = static_cast<uint16_t>(((tid == 6u ? p.ack_seq : p.seq) + 1) & 0xfff);
    _qos[22] = static_cast<uint8_t>(seq << 4);
    _qos[23] = static_cast<uint8_t>(seq >> 4);
    bool closing_tcp = false;
    if (_dev.is_mt7925() && !pure_ack) {
      AwDlTcp tx_tcp;
      if (awdl::parse_awdl_tcp(_qos.data(), _qos.size(), tx_tcp)) {
        closing_tcp = (tx_tcp.flags & 0x05u) != 0;
        _tcp_acks.note_local_tx(tx_tcp);
        if (tx_tcp.payload_bytes > 0) {
          const uint32_t key = awdl::TcpAckTracker::flow_key(tx_tcp.source, tx_tcp.destination);
          _zombie_purged += std::erase_if(_window_retry_queue, [&](const RetryFrame &r) {
            AwDlTcp old_tcp;
            return awdl::parse_awdl_tcp(r.bytes.data(), r.bytes.size(), old_tcp) &&
                   old_tcp.payload_bytes > 0 &&
                   awdl::TcpAckTracker::flow_key(old_tcp.source, old_tcp.destination) == key &&
                   old_tcp.sequence == tx_tcp.sequence;
          });
        }
      }
    }
    const unsigned attempts = _dev.is_mt7925() ? (pure_ack ? 6u : kMt7925StaTxAttempts) : 15u;
    const int token = _dev.transmit_sta(_qos.data(), _qos.size(), p.wcid, 0, !pure_ack && p.tx_ba, attempts);
    if (token < 0) {
      if (_dev.tx_slots_free() == 0) return false;
      _tx_refused++;
      return true;
    }
    if (tid == 6u) p.ack_seq = seq;
    else p.seq = seq;
    const uint64_t t_now = now_us();
    p.last_active_us = t_now;
    if (!pure_ack) {
      p.data++;
      if (p.tx_ba) p.last_tx_ba_us = t_now;
    }
    _tx++;
    _tx_sta++;
    const auto tok = static_cast<unsigned>(token);
    if (_dev.is_mt7925()) {
      _inflight[tok] = true;
      _inflight_wcid[tok] = p.wcid;
      ++_mt7925_unicast_inflight;
      if (!pure_ack && std::memcmp(f + 16, kAwdlBssid, 6) == 0) {
        awdl::PeerTxWindow sched{};
        if (const auto w = _peer_windows.find(p.addr); w != _peer_windows.end()) sched = w->second;
        sched.inherit_sync(_master_sync);
        const auto life = closing_tcp ? std::chrono::milliseconds(180) : kPeerRetryLifetime;
        const unsigned tries = closing_tcp ? 4u : kPeerRetryAttempts;
        _retry_candidates.emplace(
            tok, RetryFrame{_qos, Clock::now() + life, {}, {}, sched, tries, p.wcid, ++_retry_enqueue_seq});
      }
      trace_tx(tok, _qos.data(), _qos.size(), true);
    } else {
      _inflight[tok] = false;
    }
    if (!pure_ack) maybe_ask_aggregation(p);
    return true;
  }

  /* We ask the peer to take A-MPDUs on TID 0 once bulk data flows (skipping tiny /Discover TLS handshakes). */
  void maybe_ask_aggregation(Peer &p) {
    if (!_dev.is_mt7925()) {
      if (p.tx_ba || p.data < 8 || p.addba_tries >= 5) return;
      const auto now = Clock::now();
      if (p.addba_pending && now - p.addba_at < std::chrono::seconds(2)) return;
      p.addba_pending = true;
      p.addba_tries++;
      p.addba_at = now;
      p.dialog = static_cast<uint8_t>(p.dialog == 255 ? 1 : p.dialog + 1);
      p.addba_ssn = static_cast<uint16_t>((p.seq + 1) & 0xfff);
      uint8_t r[24 + 9] = {};
      mgmt_header(r, p.addr.data());
      r[24] = 3;
      r[25] = 0;
      r[26] = p.dialog;
      const uint16_t params = static_cast<uint16_t>(1u << 1 | 64u << 6);
      r[27] = static_cast<uint8_t>(params);
      r[28] = static_cast<uint8_t>(params >> 8);
      r[31] = static_cast<uint8_t>(p.addba_ssn << 4);
      r[32] = static_cast<uint8_t>(p.addba_ssn >> 4);
      send_frame(r, sizeof(r), true);
      return;
    }
    if (p.tx_ba || p.ba_fallback || p.bulk_frames < 8u || p.addba_tries >= 8 || !_window_retry_queue.empty())
      return;
    const auto now = Clock::now();
    if (p.addba_pending && now - p.addba_at < std::chrono::milliseconds(200)) return;
    if (_dev.is_mt7925()) {
      const uint8_t cur_ch = _dev.channel();
      const auto it = _peer_windows.find(p.addr);
      if (it != _peer_windows.end()) {
        awdl::PeerTxWindow w = it->second;
        if (w.sampled == Clock::time_point{}) w.inherit_sync(_master_sync);
        if (w.valid(now) && w.has_channel(cur_ch) &&
            w.remaining_open(now, cur_ch, false) < std::chrono::milliseconds(4))
          return;
      }
    }
    p.addba_pending = true;
    p.addba_tries++;
    p.addba_at = now;
    p.dialog = static_cast<uint8_t>(p.dialog == 255 ? 1 : p.dialog + 1);
    p.addba_ssn = static_cast<uint16_t>((p.seq + 1) & 0xfff);
    uint8_t r[24 + 9] = {};
    mgmt_header(r, p.addr.data());
    r[24] = 3; /* Block Ack */
    r[25] = 0; /* ADDBA request */
    r[26] = p.dialog;
    const uint16_t params = static_cast<uint16_t>(1u << 1 | 64u << 6); /* immediate, TID 0, 64 frames */
    r[27] = static_cast<uint8_t>(params);
    r[28] = static_cast<uint8_t>(params >> 8);
    r[31] = static_cast<uint8_t>(p.addba_ssn << 4);
    r[32] = static_cast<uint8_t>(p.addba_ssn >> 4);
    send_frame(r, sizeof(r), true);
  }

  void mgmt_header(uint8_t *r, const uint8_t *to) {
    r[0] = 0xd0;
    std::memcpy(r + 4, to, 6);
    std::memcpy(r + 10, _own.data(), 6);
    const Mac bssid = _bssid_set ? _bssid : Mac{kAwdlBssid[0], kAwdlBssid[1], kAwdlBssid[2], kAwdlBssid[3], kAwdlBssid[4], kAwdlBssid[5]};
    std::memcpy(r + 16, bssid.data(), 6);
    _seq = static_cast<uint16_t>((_seq + 1) & 0xfff);
    r[22] = static_cast<uint8_t>(_seq << 4);
    r[23] = static_cast<uint8_t>(_seq >> 4);
  }

  void end_peer_tx_ba(Peer &p, const char *why) {
    if (!p.tx_ba) return;
    _dev.sta_ba(p.wcid, p.addr.data(), 0, 0, 0, true, false);
    uint8_t delba[awdl::kDelbaLength] = {};
    const Mac bssid = _bssid_set ? _bssid : Mac{kAwdlBssid[0], kAwdlBssid[1], kAwdlBssid[2], kAwdlBssid[3], kAwdlBssid[4], kAwdlBssid[5]};
    _seq = static_cast<uint16_t>((_seq + 1) & 0xfff);
    awdl::build_delba(delba, p.addr.data(), _own.data(), bssid.data(), 0, true, _seq);
    send_frame(delba, sizeof(delba), true);
    p.tx_ba = false;
    p.addba_pending = false;
    p.addba_tries = 0;
    p.ba_fallback = false;
    p.bulk_frames = 0;
    say("A-MPDU to %s ended (%s)", mac_str(p.addr.data()).c_str(), why);
  }

  void recover_stalled_peers() {
    std::set<uint8_t> target_wcids;
    for (const auto &kv : _inflight_wcid) target_wcids.insert(kv.second);
    const auto targeted = [&](const Peer &p) { return target_wcids.empty() || target_wcids.count(p.wcid) != 0; };
    for (Peer &p : _peers) {
      if (targeted(p) && p.tx_ba) end_peer_tx_ba(p, "tx-stall");
    }
    _dev.flush_tx();
    _flushing_stalled_wcid = true;
    _flushed_requeue.clear();
    for (Peer &p : _peers) {
      if (targeted(p) && p.sta_ok) {
        _dev.sta_remove(p.wcid, p.addr.data());
        p.sta_ok = false;
      }
    }
    const auto drain_deadline = Clock::now() + std::chrono::milliseconds(20);
    do {
      _dev.poll();
      if (_inflight_wcid.empty()) break;
      Sleep(1);
    } while (Clock::now() < drain_deadline);
    _flushing_stalled_wcid = false;
    unsigned requeued = 0;
    if (!_flushed_requeue.empty()) {
      std::sort(_flushed_requeue.begin(), _flushed_requeue.end(),
                [](const RetryFrame &a, const RetryFrame &b) { return a.enqueue_order < b.enqueue_order; });
      for (auto it = _flushed_requeue.rbegin(); it != _flushed_requeue.rend(); ++it) {
        if (_window_retry_queue.size() < kMaxWindowRetryQueue &&
            !_tcp_acks.is_outbound_acked(it->bytes.data(), it->bytes.size())) {
          _window_retry_queue.push_front(std::move(*it));
          ++requeued;
        }
      }
      _flushed_requeue.clear();
    }
    for (Peer &p : _peers) {
      if (!targeted(p)) continue;
      p.tx_ba = false;
      p.addba_pending = false;
      p.addba_tries = 0;
      p.bulk_frames = 0;
      p.last_pm_us = 0;
      p.sta_ok = _dev.sta_add(p.wcid, p.addr.data(), p.caps);
      if (p.sta_ok) {
        p.sta_retry.note_ok();
      } else {
        p.sta_retry.note_ok();
        p.sta_retry.note_failed(now_us());
        say("station %s: wcid %u sta_add failed during stall recovery; will retry", mac_str(p.addr.data()).c_str(),
            p.wcid);
      }
    }
    say("reset stalled WCID TX queues (inflight=%zu/%u, requeued=%u, free=%u)",
        _inflight_wcid.size(), _mt7925_unicast_inflight, requeued, _dev.tx_slots_free());
  }

  void maintain_peers(uint64_t t, bool queue_empty) {
    if (!_dev.is_mt7925()) return;
    {
      const bool wcid_inflight = !_inflight_wcid.empty();
      const bool heavy = !queue_empty || _inflight_wcid.size() >= 16u;
      if (!wcid_inflight || _wcid_tx_done != _last_wcid_done) {
        if (_wcid_tx_done != _last_wcid_done) _wcid_consecutive_stalls = 0;
        _last_wcid_done = _wcid_tx_done;
        _unicast_stall_since_us = 0;
        _unicast_ba_reset_done = false;
      } else if (!_unicast_stall_since_us) {
        _unicast_stall_since_us = t;
      } else {
        const uint64_t inflight_pm_us = mt_policy::latest_inflight_pm_us(_peers, _inflight_wcid);
        const uint64_t flush_us =
            awdl::wcid_stall_flush_threshold_us(_inflight_wcid.size(), queue_empty, t, inflight_pm_us);
        if (!_unicast_ba_reset_done && flush_us > 0 && mt_policy::elapsed_at_least(t, _unicast_stall_since_us, flush_us)) {
          _unicast_ba_reset_done = true;
          const bool pm_recent = flush_us == awdl::kWcidStallFlushPmUS;
          say("TX BA queue stalled (%zu wcid / %u inflight%s, %s); flushing WCID",
              _inflight_wcid.size(), _mt7925_unicast_inflight, pm_recent ? ", peer PM" : "",
              _dev.tx_ring_state().c_str());
          recover_stalled_peers();
          t = now_us();
          if (_inflight_wcid.empty()) {
            _last_wcid_done = _wcid_tx_done;
            _unicast_stall_since_us = 0;
            _unicast_ba_reset_done = false;
            ++_wcid_consecutive_stalls;
            if (heavy && _wcid_consecutive_stalls >= 8u && !g_card_dead) {
              say("TX WCID stalled %u times in a row with no completions (%s); restarting radio",
                  _wcid_consecutive_stalls, _dev.tx_ring_state().c_str());
              g_card_dead = true;
              g_stop = true;
              return;
            }
          }
        } else if (mt_policy::elapsed_at_least(t, _unicast_stall_since_us, 2500000ull) &&
                   (heavy || _dev.tx_slots_free() < 64u) && !g_card_dead) {
          say("TX unicast queue wedged (%zu wcid / %u inflight for 2.5 s, %s); restarting radio",
              _inflight_wcid.size(), _mt7925_unicast_inflight, _dev.tx_ring_state().c_str());
          g_card_dead = true;
          g_stop = true;
          return;
        }
      }
    }
    for (Peer &p : _peers) {
      if (p.tx_ba &&
          awdl::ba_tx_session_idle(false, _window_retry_queue.size(), queue_empty ? 0u : 1u,
                                   p.last_tx_ba_us, p.tx_ba_agreed_us, t)) {
        end_peer_tx_ba(p, "idle");
      }
    }
    // sta_remove/sta_add synchronously wait for firmware. Even a fixed-rate
    // peer can have data in flight that does not appear in _inflight_wcid.
    const bool data_idle = queue_empty && _window_retry_queue.empty() &&
                           _mt7925_unicast_inflight == 0 && _inflight_wcid.empty();
    if (data_idle && _inflight.empty() && on_awdl_air() && !_scan.active) {
      for (Peer &p : _peers) {
        if (!p.sta_ok && maybe_retry_sta_add(p)) {
          t = now_us();
          break;
        }
      }
    }
    if (data_idle) {
      for (auto it = _peers.begin(); it != _peers.end();) {
        if (!it->tx_ba && mt_policy::peer_idle_expired(it->last_active_us, t)) {
          for (uint8_t tid = 0; tid < 8; ++tid) {
            _rx_reorder.on_delba(it->addr.data(), tid, [this](const uint8_t *d, size_t l, uint8_t, int8_t dbm) {
              queue_rx_to_client(d, l, dbm);
            });
          }
          if (it->sta_ok) _dev.sta_remove(it->wcid, it->addr.data());
          if (_last_active_peer == it->addr) _last_active_peer = {};
          say("station %s: wcid %u evicted after idle", mac_str(it->addr.data()).c_str(), it->wcid);
          it = _peers.erase(it);
        } else {
          ++it;
        }
      }
    }
  }

  void block_ack_action(const Mt7902::RxFrame &f) {
    const uint8_t action = f.data[25];
    const uint8_t *from = f.data + 10;
    if (action == 0 && f.len >= 24 + 9) { /* ADDBA request */
      Peer *p = station(from);
      if (!p || !p->sta_ok) return decline_addba(f);
      const uint64_t t_now = now_us();
      p->last_active_us = t_now;
      if (p->tx_ba && mt_policy::elapsed_at_least(t_now, p->last_tx_ba_us, 1000000ull)) {
        end_peer_tx_ba(*p, "peer restarted session");
      }
      const uint16_t params = static_cast<uint16_t>(f.data[27] | f.data[28] << 8);
      const uint8_t tid = static_cast<uint8_t>((params >> 2) & 0xf);
      uint16_t win = static_cast<uint16_t>(params >> 6);
      if (!win || win > 64) win = 64;
      const uint16_t ssn = static_cast<uint16_t>((f.data[31] | f.data[32] << 8) >> 4);
      const bool allow_amsdu = _dev.is_mt7925() && _dev.he80 && (params & 1u) != 0;
      if (!_dev.sta_ba(p->wcid, from, tid, ssn, win, false, true, 0, allow_amsdu)) return decline_addba(f);
      _rx_reorder.on_addba(from, tid, ssn, win, t_now, [this](const uint8_t *d, size_t l, uint8_t, int8_t dbm) {
        queue_rx_to_client(d, l, dbm);
      });
      uint8_t r[24 + 9] = {};
      mgmt_header(r, from);
      r[24] = 3;
      r[25] = 1;          /* ADDBA response */
      r[26] = f.data[26]; /* dialog token */
      const uint16_t out =
          static_cast<uint16_t>((allow_amsdu ? 1u : 0u) | 1u << 1 | static_cast<unsigned>(tid) << 2 | win << 6);
      r[29] = static_cast<uint8_t>(out);
      r[30] = static_cast<uint8_t>(out >> 8);
      send_frame(r, sizeof(r), true);
      _rx_ba_sessions++;
      say("A-MPDU from %s accepted: TID %u, window %u, amsdu %u", mac_str(from).c_str(), tid, win,
          allow_amsdu ? 1u : 0u);
    } else if (action == 1 && f.len >= 24 + 9) { /* ADDBA response */
      Peer *p = find_peer(from);
      if (!p || !p->addba_pending || f.data[26] != p->dialog) return;
      p->addba_pending = false;
      const uint16_t status = static_cast<uint16_t>(f.data[27] | f.data[28] << 8);
      const uint16_t params = static_cast<uint16_t>(f.data[29] | f.data[30] << 8);
      uint16_t win = static_cast<uint16_t>(params >> 6);
      if (!win || win > 64) win = 64;
      const uint16_t live_ssn = _dev.is_mt7925() ? static_cast<uint16_t>((p->seq + 1) & 0xfff) : p->addba_ssn;
      if (status == 0 && _dev.sta_ba(p->wcid, from, 0, live_ssn, win, true, true)) {
        p->tx_ba = true;
        p->tx_ba_agreed_us = p->last_tx_ba_us = p->last_active_us = now_us();
        _tx_ba_sessions++;
        say("A-MPDU to %s agreed: window %u", mac_str(from).c_str(), win);
      } else {
        if (_dev.is_mt7925()) p->ba_fallback = true;
        say("A-MPDU to %s refused (status %u)", mac_str(from).c_str(), status);
      }
    } else if (action == 2 && f.len >= 24 + 6) { /* DELBA */
      Peer *p = find_peer(from);
      if (!p) return;
      const uint16_t params = static_cast<uint16_t>(f.data[26] | f.data[27] << 8);
      const bool peer_was_originator = (params & 0x0800) != 0;
      const uint8_t tid = static_cast<uint8_t>(params >> 12);
      _dev.sta_ba(p->wcid, from, tid, 0, 0, !peer_was_originator, false);
      if (peer_was_originator) {
        _rx_reorder.on_delba(from, tid, [this](const uint8_t *d, size_t l, uint8_t, int8_t dbm) {
          queue_rx_to_client(d, l, dbm);
        });
      }
      if (!peer_was_originator && tid == 0) {
        p->tx_ba = false;
        p->addba_tries = 0;
        p->bulk_frames = 0;
      }
      say("A-MPDU with %s ended by the peer (TID %u)", mac_str(from).c_str(), tid);
    }
  }

  /* Without a station for the peer: decline, so it sends single frames,
   * which the card acknowledges. Status 37: request declined. */
  void decline_addba(const Mt7902::RxFrame &f) {
    uint8_t r[24 + 9] = {};
    r[0] = 0xd0;
    std::memcpy(r + 4, f.data + 10, 6); /* to the sender */
    std::memcpy(r + 10, _own.data(), 6);
    std::memcpy(r + 16, f.data + 16, 6);
    _seq = static_cast<uint16_t>((_seq + 1) & 0xfff);
    r[22] = static_cast<uint8_t>(_seq << 4);
    r[23] = static_cast<uint8_t>(_seq >> 4);
    r[24] = 3;              /* Block Ack */
    r[25] = 1;              /* ADDBA response */
    r[26] = f.data[26];     /* dialog token */
    r[27] = 37;             /* status: declined */
    r[28] = 0;
    r[29] = f.data[27];     /* the parameter set asked for */
    r[30] = f.data[28];
    send_frame(r, sizeof(r), true);
    _addba_declined++;
  }

  Mt7902 &_dev;
  PipeServer &_pipe;
  RateLadder _ladder;
  std::mutex _mutex;
  std::deque<ClientMsg> _queue;
  std::map<unsigned, bool> _inflight;
  std::map<unsigned, uint8_t> _inflight_wcid;
  std::vector<uint8_t> _msg;
  Mac _own{}, _bssid{};
  bool _own_set = false, _bssid_set = false;
  uint16_t _seq = 0;
  bool _peer_heard_here = false;
  uint8_t _peer_seq[16] = {};
  unsigned _peer5g = 0;
  awdl::PeerCountry _peer_country;
  uint64_t _rx = 0, _rx_awdl = 0, _rx_to_us = 0, _rx_to_us_retry = 0;
  uint64_t _tx = 0, _tx_acked = 0, _tx_failed = 0, _tx_refused = 0, _addba_declined = 0;
  std::vector<Peer> _peers;
  std::map<std::string, Mt7902::PeerCaps> _caps;
  std::vector<uint8_t> _qos;
  std::vector<uint8_t> _amsdu_mpdu;
  uint64_t _tx_sta = 0, _rx_ba_sessions = 0, _tx_ba_sessions = 0;
  Clock::time_point _stalled_since{};
  uint64_t _rx_to_us_pm = 0;

  /* The Wi-Fi station (Concurrent mode); _sta drives _sta_dev, so it goes first. */
  std::unique_ptr<MtStation> _sta_dev;
  std::unique_ptr<WifiStation> _sta;
  WifiStation::State _published_wifi = WifiStation::State::Idle;
  std::vector<uint8_t> _rewritten;
  std::map<std::string, BssSeen> _bss;
  AwClock _aw;
  awdl_plan::InfraMeter _meter;
  uint8_t _away[16] = {};
  uint8_t _follow_away[16] = {};
  uint8_t _follow_ch = 0;
  Clock::time_point _follow_drain_since{};
  bool _timeshare = false, _ps_asked = false, _data_lane_busy = false;
  Clock::time_point _ps_at{}, _running_since{};
  uint64_t _last_awdl_data_us = 0, _last_sta_data_us = 0;
  uint64_t _here_us = 0, _here_total_us = 0, _here_last_us = 0;
  uint64_t _moves = 0, _move_us = 0, _move_us_max = 0, _tx_stale = 0;
  unsigned _move_fail_logged = 0;
  bool _move_failed = false;

  std::condition_variable _reset_done;
  bool _client_reset = false;
  bool _trace_tcp = false;
  unsigned _mt7925_unicast_inflight = 0;
  unsigned _trace_count = 0;
  std::set<unsigned> _trace_tokens, _retry_tokens, _ladder_tokens;
  std::map<unsigned, RetryFrame> _retry_candidates;
  std::deque<RetryFrame> _window_retry_queue;
  std::map<Mac, awdl::PeerTxWindow> _peer_windows;
  Mac _last_active_peer{};
  awdl::SyncAnchor _master_sync;
  awdl::TcpAckTracker _tcp_acks;
  mtk::RxBaReorder _rx_reorder;
  Clock::time_point _hold_since{}, _hold_off_until{};
  uint64_t _unicast_acked = 0, _unicast_failed = 0, _wcid_tx_done = 0, _last_wcid_done = 0, _unicast_stall_since_us = 0;
  bool _unicast_ba_reset_done = false, _flushing_stalled_wcid = false;
  unsigned _wcid_consecutive_stalls = 0;
  uint64_t _retry_enqueue_seq = 0;
  std::vector<RetryFrame> _flushed_requeue;
  uint64_t _window_retries = 0, _window_retry_acked = 0, _zombie_purged = 0, _retry_expired = 0, _window_holds = 0;
};

/* ---- Self tests on the air ---- */

int test_rx(Mt7902 &dev, unsigned seconds) {
  uint64_t total = 0, beacons = 0, awdl = 0, data = 0, mgmt = 0, ctrl = 0;
  std::map<std::string, std::pair<int, std::string>> aps; /* bssid -> (dbm, ssid) */
  std::set<std::string> awdl_peers;
  std::map<uint8_t, uint64_t> channels;
  dev.set_rx_handler([&](const Mt7902::RxFrame &f) {
    total++;
    channels[f.channel]++;
    const uint16_t fc = fc_of(f.data);
    if (is_data(fc)) data++;
    else if (is_mgmt(fc)) mgmt++;
    else ctrl++;
    if (f.len >= 38 && is_beacon(fc)) {
      beacons++;
      std::string ssid;
      if (f.data[36] == 0 && f.data[37] <= 32 && 38u + f.data[37] <= f.len)
        ssid.assign(reinterpret_cast<const char *>(f.data + 38), f.data[37]);
      aps[mac_str(f.data + 16)] = {f.dbm, ssid};
    }
    if (is_awdl(f.data, f.len)) {
      awdl++;
      awdl_peers.insert(mac_str(f.data + 10));
    }
  });
  const auto end = Clock::now() + std::chrono::seconds(seconds);
  while (Clock::now() < end && !g_stop) {
    if (!dev.poll()) Sleep(1);
  }
  say("test-rx: %llu frames in %u s on channel %u: %llu mgmt (%llu beacons, %llu AWDL), %llu data, %llu control",
      total, seconds, dev.channel(), mgmt, beacons, awdl, data, ctrl);
  for (const auto &c : channels) say("test-rx: %llu frames reported on channel %u", c.second, c.first);
  int shown = 0;
  for (const auto &ap : aps) {
    if (shown++ >= 12) break;
    say("test-rx: AP %s %d dBm \"%s\"", ap.first.c_str(), ap.second.first, ap.second.second.c_str());
  }
  for (const auto &p : awdl_peers) say("test-rx: AWDL peer %s", p.c_str());
  return total ? 0 : 3;
}

/* Unicast probe requests to an access point heard on the channel: it
 * acknowledges each one it hears, so the TX reports say whether the frames
 * left the antenna at all. */
int test_tx(Mt7902 &dev, unsigned seconds) {
  std::optional<Mac> ap;
  int best = -128;
  dev.set_rx_handler([&](const Mt7902::RxFrame &f) {
    if (f.len >= 24 && is_beacon(fc_of(f.data)) && f.dbm > best) {
      best = f.dbm;
      Mac m;
      std::memcpy(m.data(), f.data + 16, 6);
      ap = m;
    }
  });
  const auto listen_end = Clock::now() + std::chrono::seconds(3);
  while (Clock::now() < listen_end && !g_stop)
    if (!dev.poll()) Sleep(1);
  if (!ap) {
    say("test-tx: no access point heard on channel %u", dev.channel());
    return 4;
  }
  say("test-tx: probing %s (%d dBm)", mac_str(ap->data()).c_str(), best);
  uint64_t sent = 0, acked = 0, failed = 0;
  dev.set_tx_status_handler([&](unsigned, bool ok, unsigned) { ok ? acked++ : failed++; });
  const uint8_t *me = dev.mac_address();
  /* The access point's probe responses come to our address: if the card
   * acknowledges them, almost none is a retry. */
  uint64_t responses = 0, retried = 0;
  dev.set_rx_handler([&](const Mt7902::RxFrame &f) {
    if (f.len >= 24 && (fc_of(f.data) & 0xfc) == 0x50 && std::memcmp(f.data + 4, me, 6) == 0) {
      responses++;
      retried += (f.data[1] & 0x08) != 0;
    }
  });
  const auto end = Clock::now() + std::chrono::seconds(seconds);
  uint16_t seq = 0;
  auto next = Clock::now();
  while (Clock::now() < end && !g_stop) {
    if (Clock::now() >= next) {
      uint8_t f[24 + 2 + 8] = {0x40, 0x00};
      std::memcpy(f + 4, ap->data(), 6);
      std::memcpy(f + 10, me, 6);
      std::memcpy(f + 16, ap->data(), 6);
      seq = static_cast<uint16_t>((seq + 1) & 0xfff);
      f[22] = static_cast<uint8_t>(seq << 4);
      f[23] = static_cast<uint8_t>(seq >> 4);
      f[24] = 0; f[25] = 0;                     /* wildcard SSID */
      const uint8_t rates[] = {1, 6, 0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48}; /* 6,9,12,18,24,36 */
      std::memcpy(f + 26, rates, sizeof(rates));
      if (dev.transmit(f, sizeof(f), Mt7902::tx_rate_ofdm(6)) >= 0) sent++;
      next = Clock::now() + std::chrono::milliseconds(20);
    }
    if (!dev.poll()) Sleep(1);
  }
  const auto drain = Clock::now() + std::chrono::milliseconds(500);
  while (Clock::now() < drain) if (!dev.poll()) Sleep(1);
  say("test-tx: %llu probe requests sent, %llu acknowledged, %llu not", sent, acked, failed);
  say("test-tx: %llu probe responses to us, %llu of them retries (%llu%%)", responses, retried,
      responses ? retried * 100 / responses : 0ull);
  say("test-tx: %s", dev.tx_ring_state().c_str());
  std::string types;
  for (unsigned t = 0; t < 32; t++)
    if (dev.rx_types[t]) types += " type" + std::to_string(t) + "=" + std::to_string(dev.rx_types[t]);
  say("test-tx: RX packets by type:%s", types.c_str());
  return acked ? 0 : 5;
}

/* A broadcast Wi-Fi probe request checks WFDMA and TX completions even on
 * channels where no nearby AP sends beacons. */
int test_broadcast(Mt7902 &dev, unsigned seconds) {
  constexpr uint8_t broadcast[] = {0xff, 0xff, 0xff, 0xff, 0xff, 0xff};
  uint8_t frame[34] = {0x40, 0};
  std::memcpy(frame + 4, broadcast, 6);
  std::memcpy(frame + 10, dev.mac_address(), 6);
  std::memcpy(frame + 16, broadcast, 6);
  constexpr uint8_t ies[] = {0, 0, 1, 6, 0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48};
  std::memcpy(frame + 24, ies, sizeof(ies));
  unsigned sent = 0, completed = 0, success = 0, responses = 0;
  dev.set_tx_status_handler([&](unsigned, bool ok, unsigned) {
    ++completed;
    if (ok) ++success;
  });
  dev.set_rx_handler([&](const Mt7902::RxFrame &f) {
    if (f.len >= 24 && (fc_of(f.data) & 0xfc) == 0x50 &&
        std::memcmp(f.data + 4, dev.mac_address(), 6) == 0) ++responses;
  });
  const auto end = Clock::now() + std::chrono::seconds(seconds);
  auto next = Clock::now();
  while (Clock::now() < end && !g_stop) {
    if (Clock::now() >= next) {
      const uint16_t seq = static_cast<uint16_t>((sent & 0xfff) << 4);
      std::memcpy(frame + 22, &seq, sizeof(seq));
      if (dev.transmit(frame, sizeof(frame), Mt7902::tx_rate_ofdm(6)) >= 0) ++sent;
      next = Clock::now() + std::chrono::milliseconds(250);
    }
    if (!dev.poll()) Sleep(1);
  }
  const auto drain = Clock::now() + std::chrono::milliseconds(500);
  while (Clock::now() < drain) if (!dev.poll()) Sleep(1);
  say("test-broadcast: %u queued, %u TX completions (%u success), %u AP replies; %s",
      sent, completed, success, responses, dev.tx_ring_state().c_str());
  return success ? 0 : 5;
}

/* Which kinds of frame the card completes: group action frames (as awdld
 * sends AWDL), with and without NO_ACK, and unicast data on the AC and ALTX
 * queues, to an access point heard here. */
int test_kinds(Mt7902 &dev, unsigned per_kind, int only) {
  std::optional<Mac> ap;
  int best = -128;
  dev.set_rx_handler([&](const Mt7902::RxFrame &f) {
    if (f.len >= 24 && is_beacon(fc_of(f.data)) && f.dbm > best) {
      best = f.dbm;
      Mac m;
      std::memcpy(m.data(), f.data + 16, 6);
      ap = m;
    }
  });
  const auto listen_end = Clock::now() + std::chrono::milliseconds(1500);
  while (Clock::now() < listen_end && !g_stop)
    if (!dev.poll()) Sleep(1);
  dev.set_rx_handler(nullptr);
  if (!ap) {
    if (!dev.is_mt7925()) {
      say("test-kinds: no access point heard");
      return 4;
    }
    ap = Mac{0x02, 0x00, 0x00, 0x00, 0x00, 0x01};
    say("test-kinds: no AP heard on channel %u; using synthetic peer %s to measure queue latency",
        dev.channel(), mac_str(ap->data()).c_str());
  } else {
    say("test-kinds: target AP %s (%d dBm)", mac_str(ap->data()).c_str(), best);
  }
  struct Kind {
    const char *name;
    bool group;
    bool data;
    int no_ack;
    int altx;
    uint16_t rate;
    size_t payload;
    uint64_t sent = 0, ok = 0, bad = 0, total_us = 0, max_us = 0;
  };
  Kind kinds[] = {
      {"group action, NO_ACK", true, false, 1, 1, Mt7902::tx_rate_ofdm(6), 16},
      {"group action, no NO_ACK", true, false, 0, 1, Mt7902::tx_rate_ofdm(6), 16},
      {"unicast data, AC queue", false, true, 0, 0, Mt7902::tx_rate_ofdm(6), 16},
      {"unicast data, ALTX OFDM6", false, true, 0, 1, Mt7902::tx_rate_ofdm(6), 16},
      {"unicast data, ALTX OFDM24", false, true, 0, 1, Mt7902::tx_rate_ofdm(24), 1400},
      {"unicast data, ALTX MCS4", false, true, 0, 1, Mt7902::tx_rate_ht(4), 1400},
      {"unicast data, ALTX VHT1S4", false, true, 0, 1, Mt7902::tx_rate_vht(4, 1), 1400},
      {"unicast data, ALTX VHT1S7", false, true, 0, 1, Mt7902::tx_rate_vht(7, 1), 1400},
      {"unicast data, ALTX VHT2S7", false, true, 0, 1, Mt7902::tx_rate_vht(7, 2), 1400},
      {"unicast action, ALTX", false, false, 0, 1, Mt7902::tx_rate_ofdm(6), 16},
  };
  struct PendingKind {
    int kind;
    Clock::time_point at;
  };
  std::map<unsigned, PendingKind> owner;
  dev.set_tx_status_handler([&](unsigned token, bool ok, unsigned) {
    auto it = owner.find(token);
    if (it == owner.end()) return;
    Kind &K = kinds[it->second.kind];
    const auto us = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - it->second.at).count());
    K.total_us += us;
    if (us > K.max_us) K.max_us = us;
    ok ? K.ok++ : K.bad++;
    owner.erase(it);
  });
  const uint8_t *me = dev.mac_address();
  uint16_t seq = 0;
  constexpr int kNumKinds = static_cast<int>(sizeof(kinds) / sizeof(kinds[0]));
  for (int k = 0; k < kNumKinds; k++) {
    if (only >= 0 && k != only) continue;
    Kind &K = kinds[k];
    dev.force_no_ack = K.no_ack;
    dev.force_altx = K.altx;
    for (unsigned i = 0; i < per_kind && !g_stop; i++) {
      std::vector<uint8_t> f(24 + 8 + K.payload, 0);
      f[0] = K.data ? 0x08 : 0xd0;
      if (K.data) f[1] = 0x01; /* to DS */
      if (K.group) {
        std::memcpy(f.data() + 4, kAwdlBssid, 6);
        f[4] = 0x01;
      } else {
        std::memcpy(f.data() + 4, ap->data(), 6);
      }
      std::memcpy(f.data() + 10, me, 6);
      std::memcpy(f.data() + 16, ap->data(), 6);
      seq = static_cast<uint16_t>((seq + 1) & 0xfff);
      f[22] = static_cast<uint8_t>(seq << 4);
      f[23] = static_cast<uint8_t>(seq >> 4);
      if (K.data) {
        const uint8_t llc[8] = {0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0x8e};
        std::memcpy(f.data() + 24, llc, 8);
      } else {
        f[24] = 127;
        f[25] = 0x00;
        f[26] = 0x17;
        f[27] = 0xf2;
        f[28] = 0x08;
      }
      const auto sent_at = Clock::now();
      const int t = dev.transmit(f.data(), f.size(), K.rate, 0, dev.is_mt7925() ? 3u : 15u);
      if (t >= 0) {
        owner[static_cast<unsigned>(t)] = {k, sent_at};
        K.sent++;
      }
      const auto gap = Clock::now() + std::chrono::milliseconds(15);
      while (Clock::now() < gap)
        if (!dev.poll()) Sleep(0);
    }
    const auto drain = Clock::now() + std::chrono::milliseconds(2600);
    while (Clock::now() < drain && (K.ok + K.bad) < K.sent)
      if (!dev.poll()) Sleep(0);
    const uint64_t done = K.ok + K.bad;
    const uint64_t avg_us = done ? K.total_us / done : 0;
    say("test-kinds: %-26s sent %llu, ok %llu, failed %llu, unreported %llu, avg %llu us, max %llu us",
        K.name, K.sent, K.ok, K.bad, K.sent - done, avg_us, K.max_us);
  }
  dev.force_no_ack = dev.force_altx = -1;
  say("test-kinds: %s", dev.tx_ring_state().c_str());
  return 0;
}

/* The station path against an access point heard here: a STA record for
 * it, QoS data through it at the firmware's rate, and the Block Ack
 * commands accepted (the AP never agreed to one, so they are undone). */
int test_sta(Mt7902 &dev, unsigned frames) {
  std::optional<Mac> ap;
  int best = -128;
  dev.set_rx_handler([&](const Mt7902::RxFrame &f) {
    if (f.len >= 24 && is_beacon(fc_of(f.data)) && f.dbm > best) {
      best = f.dbm;
      Mac m;
      std::memcpy(m.data(), f.data + 16, 6);
      ap = m;
    }
  });
  const auto listen_end = Clock::now() + std::chrono::seconds(3);
  while (Clock::now() < listen_end && !g_stop)
    if (!dev.poll()) Sleep(1);
  dev.set_rx_handler(nullptr);
  if (!ap) {
    say("test-sta: no access point heard");
    return 4;
  }
  Mt7902::PeerCaps caps;
  const bool added = dev.sta_add(1, ap->data(), caps);
  say("test-sta: STA record for %s (%d dBm): %s", mac_str(ap->data()).c_str(), best, added ? "accepted" : "refused");
  if (!added) return 6;
  uint64_t sent = 0, ok = 0, bad = 0;
  dev.set_tx_status_handler([&](unsigned, bool acked, unsigned) { acked ? ok++ : bad++; });
  const uint8_t *me = dev.mac_address();
  for (unsigned i = 0; i < frames && !g_stop; i++) {
    uint8_t f[26 + 8 + 1200] = {};
    f[0] = 0x88; /* QoS data */
    f[1] = 0x01; /* to DS */
    std::memcpy(f + 4, ap->data(), 6);
    std::memcpy(f + 10, me, 6);
    std::memcpy(f + 16, ap->data(), 6);
    const uint16_t seq = static_cast<uint16_t>(i + 1);
    f[22] = static_cast<uint8_t>(seq << 4);
    f[23] = static_cast<uint8_t>(seq >> 4);
    const uint8_t llc[8] = {0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0x8e};
    std::memcpy(f + 26, llc, 8);
    if (dev.transmit_sta(f, sizeof(f), 1, 0, false) >= 0) sent++;
    const auto gap = Clock::now() + std::chrono::milliseconds(10);
    while (Clock::now() < gap) if (!dev.poll()) Sleep(1);
  }
  const auto drain = Clock::now() + std::chrono::milliseconds(800);
  while (Clock::now() < drain) if (!dev.poll()) Sleep(1);
  say("test-sta: %llu QoS data frames at the firmware's rate, %llu acknowledged, %llu not, %llu unreported", sent, ok,
      bad, sent - ok - bad);
  {
    uint64_t b_sent = 0, b_ok = 0, b_bad = 0;
    dev.set_tx_status_handler([&](unsigned, bool acked, unsigned) { acked ? b_ok++ : b_bad++; });
    dev.set_tx_batch(true);
    const auto b_t0 = Clock::now();
    for (unsigned i = 0; i < 64 && !g_stop; i++) {
      uint8_t f[26 + 8 + 1200] = {};
      f[0] = 0x88;
      f[1] = 0x01;
      std::memcpy(f + 4, ap->data(), 6);
      std::memcpy(f + 10, me, 6);
      std::memcpy(f + 16, ap->data(), 6);
      const uint16_t seq = static_cast<uint16_t>(frames + i + 1);
      f[22] = static_cast<uint8_t>(seq << 4);
      f[23] = static_cast<uint8_t>(seq >> 4);
      const uint8_t llc[8] = {0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0x8e};
      std::memcpy(f + 26, llc, 8);
      if (dev.transmit_sta(f, sizeof(f), 1, 0, false, 8) >= 0) b_sent++;
    }
    dev.flush_tx();
    const auto q_us = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - b_t0).count());
    const auto b_deadline = Clock::now() + std::chrono::milliseconds(800);
    while (b_ok + b_bad < b_sent && Clock::now() < b_deadline && !g_stop)
      if (!dev.poll()) YieldProcessor();
    const auto b_us = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - b_t0).count());
    dev.set_tx_batch(false);
    say("test-sta: %llu-frame batched AC00 burst queued in %llu us, completed in %llu us (%llu us/frame), %llu acknowledged, %llu not, %llu unreported",
        b_sent, q_us, b_us, b_sent ? b_us / b_sent : 0ull, b_ok, b_bad, b_sent - b_ok - b_bad);
    dev.set_tx_status_handler(nullptr);
  }
  const bool rx_ba = dev.sta_ba(1, ap->data(), 0, 1, 64, false, true) && dev.sta_ba(1, ap->data(), 0, 0, 0, false, false);
  const bool tx_ba = dev.sta_ba(1, ap->data(), 0, static_cast<uint16_t>(frames + 65), 64, true, true) && dev.sta_ba(1, ap->data(), 0, 0, 0, true, false);
  say("test-sta: Block Ack commands: receive %s, send %s", rx_ba ? "accepted" : "refused", tx_ba ? "accepted" : "refused");
  say("test-sta: station removed: %s", dev.sta_remove(1, ap->data()) ? "yes" : "no");
  return ok ? 0 : 7;
}

/* How long a channel move takes, between the given channel and the other
 * 5 GHz block (the station/AWDL time sharing pays it twice an entry). */
int test_switch(Mt7902 &dev, unsigned moves) {
  const uint8_t a = dev.channel();
  const uint8_t b = dev.is_mt7925() ? (a == 48 ? 149 : 48) : (a == 100 ? 44 : 100);
  const uint8_t wa = dev.width_mhz();
  /* Frames heard after each move, and on which channel the card says. */
  uint64_t heard = 0, heard_there = 0;
  uint8_t target = 0;
  std::optional<Mac> best_ap_a, best_ap_b;
  int best_dbm_a = -128, best_dbm_b = -128;
  dev.set_rx_handler([&](const Mt7902::RxFrame &f) {
    heard++;
    heard_there += f.channel == target;
    if (f.len >= 24 && is_beacon(fc_of(f.data)) && f.channel == target) {
      if (target == a && f.dbm > best_dbm_a) {
        best_dbm_a = f.dbm;
        Mac m;
        std::memcpy(m.data(), f.data + 16, 6);
        best_ap_a = m;
      } else if (target == b && f.dbm > best_dbm_b) {
        best_dbm_b = f.dbm;
        Mac m;
        std::memcpy(m.data(), f.data + 16, 6);
        best_ap_b = m;
      }
    }
  });
  struct Way {
    const char *name;
    bool sniffer, wait;
  };
  const Way ways_all[] = {{"switch + sniffer, waiting", true, true},
                          {"switch only, waiting", false, true},
                          {"switch + sniffer, not waiting", true, false},
                          {"switch only, not waiting", false, false}};
  const Way ways_7925[] = {{"rlm + sniffer, waiting", true, true},
                           {"rlm + sniffer, not waiting", true, false}};
  const size_t nways = dev.is_mt7925() ? 2 : 4;
  const Way *ways = dev.is_mt7925() ? ways_7925 : ways_all;
  for (size_t wi = 0; wi < nways; ++wi) {
    const Way &w = ways[wi];
    dev.move_sniffer = w.sniffer;
    dev.move_wait = w.wait;
    std::vector<uint64_t> total;
    uint64_t steps[3] = {}, failed = 0;
    heard = heard_there = 0;
    for (unsigned i = 0; i < moves && !g_stop; i++) {
      target = i % 2 ? a : b;
      const auto t0 = Clock::now();
      if (!dev.set_channel(target, target > 14 ? wa : 20)) failed++;
      total.push_back(static_cast<uint64_t>(
          std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - t0).count()));
      for (int k = 0; k < 3; k++) steps[k] += dev.last_move_us[k];
      const auto listen = Clock::now() + std::chrono::milliseconds(120);
      while (Clock::now() < listen)
        if (!dev.poll()) Sleep(1);
    }
    std::sort(total.begin(), total.end());
    const size_t n = total.size();
    say("test-switch: %-30s %zu moves %u<->%u: median %llu us, 90%% %llu us, longest %llu us (RLM/RF %llu, sniffer %llu, "
        "timing %llu us average); %llu frames heard after the moves, %llu%% on the channel moved to; %llu failed",
        w.name, n, a, b, n ? total[n / 2] : 0ull, n ? total[n * 9 / 10] : 0ull, n ? total[n - 1] : 0ull,
        n ? steps[0] / n : 0ull, n ? steps[1] / n : 0ull, n ? steps[2] / n : 0ull, heard,
        heard ? heard_there * 100 / heard : 0ull, failed);
  }
  dev.move_sniffer = dev.move_wait = true;
  dev.set_rx_handler(nullptr);
  if (dev.is_mt7925() && (best_ap_a || best_ap_b)) {
    const bool use_b = best_ap_b && (!best_ap_a || best_dbm_b > best_dbm_a);
    const uint8_t ap_ch = use_b ? b : a;
    const uint8_t alt_ch = use_b ? a : b;
    const Mac ap = use_b ? *best_ap_b : *best_ap_a;
    const int ap_dbm = use_b ? best_dbm_b : best_dbm_a;
    dev.set_channel(ap_ch, wa);
    Mt7902::PeerCaps caps;
    if (dev.sta_add(1, ap.data(), caps)) {
      auto send_batch = [&](unsigned count, uint16_t base_seq) -> uint64_t {
        uint64_t ok = 0, done = 0;
        dev.set_tx_status_handler([&](unsigned, bool acked, unsigned) {
          if (acked) ok++;
          done++;
        });
        dev.set_tx_batch(true);
        for (unsigned i = 0; i < count; ++i) {
          uint8_t f[26 + 8 + 1200] = {};
          f[0] = 0x88;
          f[1] = 0x01;
          std::memcpy(f + 4, ap.data(), 6);
          std::memcpy(f + 10, dev.mac_address(), 6);
          std::memcpy(f + 16, ap.data(), 6);
          const uint16_t seq = static_cast<uint16_t>(base_seq + i);
          f[22] = static_cast<uint8_t>(seq << 4);
          f[23] = static_cast<uint8_t>(seq >> 4);
          const uint8_t llc[8] = {0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0x8e};
          std::memcpy(f + 26, llc, 8);
          dev.transmit_sta(f, sizeof(f), 1, 0, false, 8);
        }
        dev.flush_tx();
        const auto dl = Clock::now() + std::chrono::milliseconds(400);
        while (done < count && Clock::now() < dl)
          if (!dev.poll()) YieldProcessor();
        dev.set_tx_batch(false);
        dev.set_tx_status_handler(nullptr);
        return ok;
      };
      const uint64_t ok_before = send_batch(8, 1);
      for (int hop = 0; hop < 4; ++hop) {
        dev.set_channel(hop % 2 == 0 ? alt_ch : ap_ch, wa);
      }
      dev.set_channel(ap_ch, wa);
      const uint64_t ok_after = send_batch(16, 17);
      say("test-switch: STA_REC across 4x %u<->%u hops on ch %u (%s, %d dBm): before %llu/8 acked, after %llu/16 acked",
          ap_ch, alt_ch, ap_ch, mac_str(ap.data()).c_str(), ap_dbm, ok_before, ok_after);
      dev.sta_remove(1, ap.data());
    }
  }
  dev.set_channel(a, wa);
  return 0;
}

/* What the card hears while it visits channels as a Wi-Fi scan does: as
 * brought up, then with AWDL's identity set (as awdld does), each with and
 * without a probe request after every move. */
int test_scan(Mt7902 &dev) {
  const uint8_t home = dev.channel(), home_w = dev.width_mhz();
  const uint8_t chans[] = {36, 44, 100, 108, 149, 157, 1, 6};
  uint64_t frames = 0, beacons = 0, wrong = 0;
  uint8_t target = 0;
  dev.set_rx_handler([&](const Mt7902::RxFrame &f) {
    frames++;
    beacons += f.len >= 36 && ((fc_of(f.data) & 0xfc) == 0x80 || (fc_of(f.data) & 0xfc) == 0x50);
    wrong += f.channel != target;
  });
  const auto visit = [&](const char *name, bool probe) {
    frames = beacons = wrong = 0;
    std::string per;
    for (uint8_t ch : chans) {
      const uint64_t before = frames;
      target = ch;
      dev.set_channel(ch, 20);
      if (probe) {
        uint8_t f[24 + 2 + 10] = {0x40};
        std::memset(f + 4, 0xff, 6);
        std::memcpy(f + 10, dev.mac_address(), 6);
        std::memset(f + 16, 0xff, 6);
        f[24] = 0;
        f[25] = 0;
        const uint8_t rates[] = {1, 8, 0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48, 0x60, 0x6c};
        std::memcpy(f + 26, rates, sizeof(rates));
        dev.force_no_ack = 1;
        dev.transmit(f, sizeof(f), Mt7902::tx_rate_ofdm(6));
        dev.force_no_ack = -1;
      }
      const auto end = Clock::now() + std::chrono::milliseconds(150);
      while (Clock::now() < end)
        if (!dev.poll()) Sleep(1);
      per += " " + std::to_string(ch) + ":" + std::to_string(frames - before);
    }
    dev.set_channel(home, home_w);
    say("test-scan: %-34s %llu frames, %llu beacons, %llu on another channel (per channel:%s)", name, frames, beacons,
        wrong, per.c_str());
  };
  visit("as brought up, listening only", false);
  visit("as brought up, probing", true);
  uint8_t own[6] = {0x42, 0x9a, 0xa1, 0x2c, 0x2f, 0xc5};
  say("test-scan: AWDL identity set: %s", dev.set_identity(own, kAwdlBssid) ? "yes" : "no");
  visit("with AWDL's identity, listening only", false);
  visit("with AWDL's identity, probing", true);
  dev.move_wait = false;
  visit("identity, probing, not waiting", true);
  dev.move_wait = true;
  return 0;
}

} // namespace

int main(int argc, char **argv) {
  const auto opt = parse(argc, argv);
  if (!opt) {
    std::fprintf(stderr,
                 "usage: %s <channel> [--width 20|40|80] [--country CC] [--fw-dir DIR] "
                 "[--mt7925|--mt7927 [--mt7927-no-dbdc] [--mt7927-sniffer-band 0|1]] "
                 "[--data-rate auto|MCSn|OFDMn] [--test-rx S] [--test-tx S]\n",
                 argv[0]);
    return 2;
  }
  SetConsoleCtrlHandler(on_console, TRUE);
  timeBeginPeriod(1);
  if (opt->mt7925) {
    SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
    PROCESS_POWER_THROTTLING_STATE pts{};
    pts.Version = PROCESS_POWER_THROTTLING_CURRENT_VERSION;
    pts.ControlMask = PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    pts.StateMask = 0;
    SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &pts, sizeof(pts));
  } else {
    SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS);
  }

  Mt7902 dev(opt->mt7925, opt->mt7927);
  dev.he80 = opt->he80;
  dev.mt7927_dbdc = opt->mt7927_dbdc;
  dev.mt7927_sniffer_band = opt->mt7927_sniffer_band;
  dev.set_logger([](const std::string &l) { std::printf("radio: %s\n", l.c_str()); std::fflush(stdout); });
  dev.set_event_handler([mt7925 = opt->mt7925](const uint8_t *d, size_t len) {
    /* Unsolicited firmware events (and answers nobody waited for). */
    const size_t offset = mt7925 ? mt::mt7925::kRxHeaderExtra : 0;
    const size_t header = sizeof(mt::McuRxd) + offset;
    if (len < header) return;
    const auto *r = reinterpret_cast<const mt::McuRxd *>(d + offset);
    if (r->eid == 0xf0 && !g_card_dead) {
      const std::string text(reinterpret_cast<const char *>(d) + header, len - header);
      if (text.find("ASSERT") != std::string::npos) {
        say("firmware crashed (%.100s): restarting the radio", text.c_str());
        if (g_stations_up) {
          if (FILE *flag = std::fopen(crash_flag_path(), "w")) std::fclose(flag);
          say("peer stations off for 30 minutes after this crash");
        }
        g_card_dead = true;
        g_stop = true;
      }
    }
    static unsigned shown = 0;
    if (shown++ < 60) {
      std::string text;
      for (size_t i = header; i < len && text.size() < 160; i++)
        text += (d[i] >= 32 && d[i] < 127) ? static_cast<char>(d[i]) : '.';
      say("fw-event: eid %02x ext %02x seq %u option %02x len %zu %s", r->eid, r->ext_eid, r->seq, r->option, len,
          text.c_str());
    }
  });
  const std::string fw = opt->fw_dir.empty() ? find_firmware_dir(opt->mt7925, opt->mt7927) : opt->fw_dir;
  std::string error;
  if (fw.empty())
    error = opt->mt7927   ? "no MT7927 firmware found"
            : opt->mt7925 ? "no MT7925 firmware found"
                          : "no MT7902 firmware found (WIFI_RAM_CODE_MT7902_1.bin)";
  else if (!dev.open(fw, error)) {}
  else if (!dev.radio_start(opt->channel, opt->width, opt->country, error)) {}
  if (!error.empty()) {
    say("bring-up failed: %s", error.c_str());
    dev.close();
    return 1;
  }
  say("MT%04X firmware %s, MAC %s", dev.chip_id(), dev.firmware_version().c_str(), mac_str(dev.mac_address()).c_str());

  int rc = 0;
  if (opt->test_rx) rc = test_rx(dev, opt->test_rx);
  else if (opt->test_tx) rc = test_tx(dev, opt->test_tx);
  else if (opt->test_broadcast) rc = test_broadcast(dev, opt->test_broadcast);
  else if (opt->test_kinds) rc = test_kinds(dev, opt->test_kinds, opt->only);
  else if (opt->test_sta) rc = test_sta(dev, opt->test_sta);
  else if (opt->test_switch) rc = test_switch(dev, opt->test_switch);
  else if (opt->test_scan) rc = test_scan(dev);
  else {
    PipeServer pipe(RADIO_LINK_PIPE_NAME, [] { return g_stop.load(); }, dev.is_mt7925());
    if (!pipe.valid()) {
      say("bring-up failed: cannot create %s (%lu): already running?", RADIO_LINK_PIPE_NAME, GetLastError());
      dev.close();
      return 1;
    }
    Relay relay(dev, pipe, make_ladder(opt->data_rate, opt->mt7925, dev.width_mhz()), opt->trace_tcp);
    relay.channel = opt->channel;
    relay.width = dev.width_mhz();
    relay.aggregate = opt->aggregate;
    if (relay.aggregate && recent_station_crash()) {
      relay.aggregate = false;
      say("peer stations off: the firmware crashed with one less than 30 minutes ago");
    }
    std::thread reader([&] {
      while (!g_stop && pipe.wait_for_client()) {
        const uint8_t shm_flag = pipe.shm_cap_flag();
        radio_link_hello hello{RADIO_LINK_VERSION, relay.channel, relay.width, {shm_flag, 0}};
        if (!pipe.send_hello(hello)) {
          pipe.drop_client();
          continue;
        }
        say("client connected (shm=%u)", static_cast<unsigned>(shm_flag));
        radio_link_header h{};
        while (!g_stop && pipe.read_exact(&h, sizeof(h))) {
          if (h.length > RADIO_LINK_MAX_PAYLOAD) break;
          ClientMsg m{h.type, std::vector<uint8_t>(h.length)};
          if (h.length && !pipe.read_exact(m.payload.data(), h.length)) break;
          relay.push(std::move(m));
        }
        pipe.drop_client();
        relay.client_gone();
        say("client gone");
      }
    });
    say("ready on channel %u, waiting for a client", opt->channel);
    /* The Wi-Fi station (Concurrent mode). */
    std::thread tap_thread;
    if (!opt->sta_config.empty()) {
      StaConfig cfg;
      std::string err;
      const bool loaded = cfg.load(opt->sta_config, err);
      /* The file holds the Wi-Fi password: gone once read. */
      DeleteFileA(opt->sta_config.c_str());
      if (!loaded) {
        say("station config: %s", err.c_str());
        say("event: wifi failed");
      } else if (relay.start_station(cfg)) {
        WifiStation *sta = relay.station();
        tap_thread = std::thread([&relay, sta] {
          std::vector<uint8_t> eth;
          while (!g_stop) {
            if (!sta->tap().read(eth, 25)) {
              Sleep(20);
              continue;
            }
            if (!eth.empty()) relay.push({kStaEthernet, std::move(eth)});
          }
        });
      }
    }
    /* The service's Wi-Fi scans and rejoins, as the Intel radio takes them. */
    std::thread([&relay] {
      char line[128];
      while (!g_stop && std::fgets(line, sizeof(line), stdin)) {
        line[std::strcspn(line, "\r\n")] = 0;
        if (std::strcmp(line, "quit") == 0) {
          g_stop = true;
          break;
        }
        if (std::strcmp(line, "panel-open") == 0 || std::strcmp(line, "panel-closed") == 0) {
          g_panel_open.store(std::strcmp(line, "panel-open") == 0, std::memory_order_relaxed);
          continue;
        }
        if (std::strncmp(line, "rejoin", 6) == 0) {
          relay.push({kRejoinRequest, {}});
          continue;
        }
        std::vector<uint8_t> ssid;
        const auto scan_cmd = mt_policy::parse_scan_command(line, ssid);
        if (scan_cmd == mt_policy::ScanCommand::Background) {
          relay.push({kBackgroundScan, ssid});
        } else if (scan_cmd == mt_policy::ScanCommand::Foreground) {
          relay.push({kScanRequest, ssid});
        }
      }
    }).detach();
    std::thread timer;
    if (opt->run_for)
      timer = std::thread([secs = opt->run_for] {
        const auto end = Clock::now() + std::chrono::seconds(secs);
        while (!g_stop && Clock::now() < end) Sleep(100);
        g_stop = true;
      });
    relay.run();
    relay.report();
    g_stop = true;
    reader.join();
    if (tap_thread.joinable()) tap_thread.join();
    if (timer.joinable()) timer.join();
    if (WifiStation *sta = relay.station()) sta->stop();
  }
  dev.close();
  timeEndPeriod(1);
  return g_card_dead ? 3 : rc;
}
