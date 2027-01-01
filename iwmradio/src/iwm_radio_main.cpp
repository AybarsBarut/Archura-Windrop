// SPDX-License-Identifier: GPL-2.0-only
// windrop NPP-Radio v1 daemon for Intel Wireless-AC 8265, 9560 and 9260.
// Speaks winawdl's \\.\pipe\winawdl-radio + SHM protocol to awdld.exe.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <timeapi.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <filesystem>
#include <map>
#include <mutex>
#include <span>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "awdl_policy.h"
#include "awdl_schedule.h"
#include "iwm.h"
#include "wifi_sta.h"
#include "pipe_server.h"
#include "wifi_scan_policy.h"
#include "plat.h"
#include "radio_link.h"

namespace {

std::atomic<bool> g_stop{false};

/* "scan"/"scan-bg" lines from the service: handed to the device thread. */
std::mutex g_scan_mu;
bool g_scan_wanted = false;
std::vector<uint8_t> g_scan_ssid;

BOOL WINAPI ctrl_handler(DWORD) {
  g_stop.store(true);
  return TRUE;
}

bool service_stdin_available() {
  const HANDLE h = GetStdHandle(STD_INPUT_HANDLE);
  return h != nullptr && h != INVALID_HANDLE_VALUE && GetFileType(h) == FILE_TYPE_PIPE;
}

void read_service_stdin() {
  const HANDLE h = GetStdHandle(STD_INPUT_HANDLE);
  std::string pending;
  std::array<char, 256> buf{};
  while (!g_stop.load()) {
    DWORD avail = 0;
    if (!PeekNamedPipe(h, nullptr, 0, nullptr, &avail, nullptr)) break;
    if (avail == 0) {
      Sleep(10);
      continue;
    }
    const DWORD req = (std::min)(avail, static_cast<DWORD>(buf.size()));
    DWORD got = 0;
    if (!ReadFile(h, buf.data(), req, &got, nullptr) || got == 0) break;
    pending.append(buf.data(), got);
    for (;;) {
      const size_t nl = pending.find('\n');
      if (nl == std::string::npos) break;
      std::string line = pending.substr(0, nl);
      pending.erase(0, nl + 1);
      if (!line.empty() && line.back() == '\r') line.pop_back();
      if (line == "quit") {
        g_stop.store(true);
        return;
      }
      if (line.rfind("scan", 0) == 0) {
        /* "scan", "scan-bg" or "scan <SSID in hex>" (directed scan for hidden networks) */
        std::vector<uint8_t> ssid;
        if (line.size() > 4 && line[4] == ' ') {
          const auto hexv = [](char c) -> int {
            if (c >= '0' && c <= '9') return c - '0';
            if (c >= 'a' && c <= 'f') return c - 'a' + 10;
            if (c >= 'A' && c <= 'F') return c - 'A' + 10;
            return -1;
          };
          for (size_t i = 5; i + 1 < line.size() && ssid.size() < 32; i += 2) {
            const int hi = hexv(line[i]), lo = hexv(line[i + 1]);
            if (hi < 0 || lo < 0) break;
            ssid.push_back(static_cast<uint8_t>((hi << 4) | lo));
          }
        }
        std::lock_guard<std::mutex> lk(g_scan_mu);
        g_scan_ssid = std::move(ssid);
        g_scan_wanted = true;
        continue;
      }
    }
  }
  if (!pending.empty() && pending.back() == '\r') pending.pop_back();
  if (pending == "quit") g_stop.store(true);
}

void log_line(const std::string &s) {
  std::printf("radio: %s\n", s.c_str());
  std::fflush(stdout);
}

/* Networks heard in beacons and probe responses, for the client's Wi-Fi list. */
struct BssSeen {
  std::string ssid;
  uint8_t channel = 0;
  int8_t dbm = -127;
  std::string security; /* open, wep, wpa2-psk, wpa3-sae, wpa2/3-psk, owe, 802.1x */
  uint64_t seen_ms = 0;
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
    if (dot1x) return "802.1x";
    if (owe) return "owe";
    return "rsn";
  }
  return (capability & 0x0010) ? "wep" : "open";
}

std::filesystem::path exe_dir() {
  wchar_t p[MAX_PATH]{};
  const DWORD n = GetModuleFileNameW(nullptr, p, MAX_PATH);
  if (n == 0 || n >= MAX_PATH) return L".";
  return std::filesystem::path(p).parent_path();
}

std::string resolve_firmware_path(const std::string &explicit_dir, bool discrete = false, bool intel8265 = false) {
  const char *const kNames[] = {
      intel8265 ? "iwlwifi-8265-36.ucode"
                : (discrete ? "iwlwifi-9260-th-b0-jf-b0-46.ucode" : "iwlwifi-9000-pu-b0-jf-b0-46.ucode"),
      intel8265 ? "iwm-8265-36" : (discrete ? "iwm-9260-46" : "iwm-9000-46"),
  };
  std::vector<std::filesystem::path> cands;
  if (!explicit_dir.empty()) {
    const std::filesystem::path p(explicit_dir);
    for (const char *name : kNames) cands.push_back(p / name);
    cands.push_back(p);
  }
  const auto ed = exe_dir();
  for (const char *name : kNames) cands.push_back(ed / "firmware" / name);
  for (const char *name : kNames) cands.push_back(ed / name);
  cands.push_back(ed / ".." / ".." / "third_party" /
                  (intel8265 ? "linux-firmware-iwm8000" : "linux-firmware-iwm9000") / kNames[0]);
  cands.push_back(ed / ".." / ".." / "third_party" / "ForbiddenItlwm" / "itlwm" / "firmware" / kNames[1]);
  std::error_code ec;
  for (const auto &c : cands) {
    if (std::filesystem::is_regular_file(c, ec)) return c.string();
  }
  return cands.front().string();
}

uint16_t channel_to_mhz(uint8_t ch) {
  if (ch >= 1 && ch <= 13) return static_cast<uint16_t>(2407 + ch * 5);
  if (ch == 14) return 2484;
  return static_cast<uint16_t>(5000 + ch * 5);
}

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
static_assert(sizeof(MinimalRadiotap) == 14);

struct TxRadiotapInfo {
  bool no_ack = false;
  uint8_t legacy_mbps_x2 = 0; /* 0 = unspecified */
  bool has_mcs = false;
  uint8_t mcs_idx = 0;
  uint8_t mcs_bw = 0; /* 0=20, 1=40 */
  bool mcs_sgi = false;
};

bool parse_tx_radiotap(std::span<const uint8_t> pkt, std::span<const uint8_t> &frame, TxRadiotapInfo &info) {
  if (pkt.size() < 8 || pkt[0] != 0) return false;
  const uint16_t rt_len = static_cast<uint16_t>(pkt[2] | (pkt[3] << 8));
  if (rt_len < 8 || rt_len >= pkt.size()) return false;
  frame = pkt.subspan(rt_len);
  if (frame.size() < 16) return false;

  info = TxRadiotapInfo{};
  info.no_ack = (frame[4] & 1u) != 0; /* multicast/broadcast */

  auto le32 = [&](size_t off) -> uint32_t {
    return uint32_t(pkt[off]) | (uint32_t(pkt[off + 1]) << 8) |
           (uint32_t(pkt[off + 2]) << 16) | (uint32_t(pkt[off + 3]) << 24);
  };
  const uint32_t present0 = le32(4);
  size_t pos = 8;
  uint32_t cur = present0;
  while (cur & (1u << 31)) {
    if (pos + 4 > rt_len) return false;
    cur = le32(pos);
    pos += 4;
  }

  struct Field { uint8_t align, size; };
  static constexpr std::array<Field, 22> kFields{{
      {8, 8}, {1, 1}, {1, 1}, {2, 4}, {2, 2}, {1, 1}, {1, 1}, {2, 2},
      {2, 2}, {2, 2}, {1, 1}, {1, 1}, {1, 1}, {1, 1}, {2, 2}, {2, 2},
      {1, 1}, {1, 1}, {4, 8}, {1, 3}, {4, 8}, {2, 12},
  }};
  for (size_t bit = 0; bit < kFields.size(); bit++) {
    if (!(present0 & (1u << bit))) continue;
    pos = (pos + kFields[bit].align - 1) & ~size_t(kFields[bit].align - 1);
    if (pos + kFields[bit].size > rt_len) return false;
    if (bit == 2 && pkt[pos] > 0) {
      info.legacy_mbps_x2 = pkt[pos];
    } else if (bit == 15) {
      const uint16_t tx_flags = static_cast<uint16_t>(pkt[pos] | (pkt[pos + 1] << 8));
      if (tx_flags & 0x0008u) info.no_ack = true;
    } else if (bit == 19) {
      const uint8_t known = pkt[pos];
      const uint8_t flags = pkt[pos + 1];
      const uint8_t mcs = pkt[pos + 2];
      if (known & 0x02u) {
        info.has_mcs = true;
        info.mcs_idx = mcs;
        info.mcs_bw = (known & 0x01u) ? (flags & 0x03u) : 0;
        info.mcs_sgi = (known & 0x04u) && ((flags & 0x04u) != 0);
      }
    }
    pos += kFields[bit].size;
  }
  return true;
}

enum class TxRateMode {
  Ht2ss,    /* HT MCS 15, 2SS ANT_AB, 20 MHz, SGI (0xE10F = 144.4 Mbps) */
  Ht2ssLgi, /* HT MCS 15, 2SS ANT_AB, 20 MHz, LGI (0xC10F = 130.0 Mbps) */
  Ht1ss,    /* HT MCS 7,  1SS ANT_A,  20 MHz, SGI (0x6107 = 72.2 Mbps)  */
  Ht40,     /* HT MCS 15, 2SS ANT_AB, 40 MHz, SGI (0xE90F = 300.0 Mbps) */
  Vht80,    /* VHT MCS 7, 2SS ANT_AB, 80 MHz, SGI+LDPC (0x0C00F017 = 650 Mbps) */
};

const char *tx_rate_mode_name(TxRateMode m) {
  switch (m) {
    case TxRateMode::Ht2ss: return "ht2ss (0xE10F, 144M)";
    case TxRateMode::Ht2ssLgi: return "ht2ss-lgi (0xC10F, 130M)";
    case TxRateMode::Ht1ss: return "ht1ss (0x6107, 72M)";
    case TxRateMode::Ht40: return "ht40 (0xE90F, 300M)";
    case TxRateMode::Vht80: return "vht80 (0x0C00F017, 650M)";
  }
  return "ht2ss";
}

uint32_t choose_iwm_rate(uint8_t ch, uint8_t active_width, uint8_t valid_ant, TxRateMode mode,
                         bool is_data, bool is_unicast, const TxRadiotapInfo &info) {
  const uint32_t single_ant = (valid_ant & 1u) ? IWM_RATE_MCS_ANT_A_MSK : IWM_RATE_MCS_ANT_B_MSK;
  const bool has_2ss = (valid_ant & 3u) == 3u;
  if (ch <= 14) {
    /* 2.4 GHz: 6 Mbps OFDM for AWDL actions, 24 Mbps OFDM for unicast data */
    if (is_data && is_unicast) return 0x09u | single_ant; /* 24 Mbps OFDM */
    return 0x0Du | single_ant; /* 6 Mbps OFDM (AWDL always uses OFDM even on Ch 6) */
  }
  /* 5 GHz */
  if (!is_data || !is_unicast) {
    /* AWDL PSF/MIF Action frames & multicast: 6 Mbps OFDM (rock solid!) */
    return 0x0Du | single_ant;
  }
  /* Unicast 5 GHz Data: ignore awdld's legacy radiotap rate hint (awdld stamps 12 Mbps
   * on every frame; iwxradio likewise overrides it with its HT/VHT data rate). */
  (void)info;
  if (has_2ss) {
    switch (mode) {
      case TxRateMode::Vht80:
        if (active_width >= 80) {
          return 0x07u | (1u << IWM_RATE_VHT_MCS_NSS_POS) | IWM_RATE_MCS_VHT_MSK |
                 IWM_RATE_MCS_LDPC_MSK | IWM_RATE_MCS_CHAN_WIDTH_80 | IWM_RATE_MCS_SGI_MSK |
                 IWM_RATE_MCS_ANT_AB_MSK;
        }
        [[fallthrough]];
      case TxRateMode::Ht40:
        if (active_width >= 40) {
          return 0x0Fu | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_CHAN_WIDTH_40 |
                 IWM_RATE_MCS_SGI_MSK | IWM_RATE_MCS_ANT_AB_MSK;
        }
        [[fallthrough]];
      case TxRateMode::Ht2ss:
        return 0x0Fu | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_SGI_MSK | IWM_RATE_MCS_ANT_AB_MSK;
      case TxRateMode::Ht2ssLgi:
        return 0x0Fu | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_ANT_AB_MSK;
      case TxRateMode::Ht1ss:
        break;
    }
  }
  return 0x07u | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_SGI_MSK | single_ant; /* HT MCS 7 SGI (72 Mbps) */
}

struct PendingCmd {
  uint16_t type = 0;
  std::vector<uint8_t> payload;
  uint64_t at_us = 0;
};

std::string mac_fmt(const uint8_t m[6]) {
  char buf[24];
  std::snprintf(buf, sizeof(buf), "%02x:%02x:%02x:%02x:%02x:%02x",
                m[0], m[1], m[2], m[3], m[4], m[5]);
  return buf;
}

} // namespace

int main(int argc, char **argv) {
  if (argc < 2) {
    std::fputs("usage: windrop-radio-iwm <channel> [--width 20|40|80] [--country XX] [--fw-dir DIR] [--bt-coex 1|2|3] [--tx-rate ht2ss|ht2ss-lgi|ht1ss|ht40|vht80] [--txop US] [--no-rx-ba] [--no-tx-agg]\n", stderr);
    return 2;
  }

  int init_ch = std::atoi(argv[1]);
  if (init_ch <= 0 || init_ch > 165) {
    std::fputs("windrop-radio-iwm: invalid channel\n", stderr);
    return 2;
  }

  int width = (init_ch <= 14) ? 20 : 80;
  int width_5g = 80;
  std::string country;
  std::string fw_dir;
  std::string sta_config_path;
  uint32_t bt_coex = IWM_BT_COEX_NW; /* Balanced network coex (enabled_modules=0, matches iwx; avoids starving BT/AirPods) */
  TxRateMode tx_rate_mode = TxRateMode::Ht2ss;
  uint16_t edca_txop_us = 3008; /* 3 ms BE TXOP burst (matches ForbiddenItlwm-iwm 9560 tuning; --txop 0 disables) */
  bool rx_ba_enabled = true;
  bool tx_agg_enabled = true;

  for (int i = 2; i < argc; i++) {
    const std::string_view a(argv[i]);
    if (a == "--width" && i + 1 < argc) {
      width = std::atoi(argv[++i]);
      if (width != 20 && width != 40 && width != 80) width = (init_ch <= 14) ? 20 : 80;
      if (init_ch > 14) width_5g = width;
    } else if (a == "--country" && i + 1 < argc) {
      country = argv[++i];
      for (char &c : country) if (c >= 'a' && c <= 'z') c = static_cast<char>(c - 'a' + 'A');
    } else if (a == "--fw-dir" && i + 1 < argc) {
      fw_dir = argv[++i];
    } else if (a == "--sta-config" && i + 1 < argc) {
      sta_config_path = argv[++i];
    } else if (a == "--bt-coex" && i + 1 < argc) {
      bt_coex = static_cast<uint32_t>(std::atoi(argv[++i]));
      if (bt_coex > 3) bt_coex = IWM_BT_COEX_WIFI;
    } else if (a == "--tx-rate" && i + 1 < argc) {
      const std::string_view v(argv[++i]);
      if (v == "ht2ss") tx_rate_mode = TxRateMode::Ht2ss;
      else if (v == "ht2ss-lgi") tx_rate_mode = TxRateMode::Ht2ssLgi;
      else if (v == "ht1ss") tx_rate_mode = TxRateMode::Ht1ss;
      else if (v == "ht40") tx_rate_mode = TxRateMode::Ht40;
      else if (v == "vht80") tx_rate_mode = TxRateMode::Vht80;
    } else if (a == "--txop" && i + 1 < argc) {
      const int v = std::atoi(argv[++i]);
      if (v >= 0 && v <= 8160) edca_txop_us = static_cast<uint16_t>(v);
    } else if (a == "--no-rx-ba") {
      rx_ba_enabled = false;
    } else if (a == "--no-tx-agg") {
      tx_agg_enabled = false;
    } else if (a == "--he80" || a == "--json-events" || a == "--aggregate" ||
               a == "--fast-unlock" || a == "--coex-plan") {
      /* Accepted and ignored cleanly */
    } else if ((a == "--tx-window" || a == "--sta-config" || a == "--family") && i + 1 < argc) {
      i++; /* Accepted and ignored cleanly */
    }
  }

  SetConsoleCtrlHandler(ctrl_handler, TRUE);
  const bool hires = (timeBeginPeriod(1) == TIMERR_NOERROR);

  std::thread stdin_thread;
  if (service_stdin_available()) stdin_thread = std::thread(read_service_stdin);

  IwmOptions opt;
  opt.fw_path = resolve_firmware_path(fw_dir);
  opt.fw_path_9260 = resolve_firmware_path(fw_dir, true);
  opt.fw_path_8265 = resolve_firmware_path(fw_dir, false, true);
  opt.bt_coex = bt_coex;
  opt.edca_txop_us = edca_txop_us;
  opt.verbose = false;

  IwmDevice dev([](const std::string &s) { log_line(s); }, opt);
  std::unique_ptr<WifiStation> sta;
  std::thread sta_tap_thread;

  auto shutdown = [&](bool failed) {
    g_stop.store(true);
    if (sta_tap_thread.joinable()) sta_tap_thread.join();
    if (sta) sta->stop();
    if (stdin_thread.joinable()) stdin_thread.join();
    dev.stop();
    if (hires) timeEndPeriod(1);
    return failed ? 1 : 0;
  };

  std::string err;
  if (!dev.start(err)) {
    log_line("firmware/DMA error: " + err);
    return shutdown(true);
  }
  if (g_stop.load()) return shutdown(false);

  if (country.size() == 2 && country != "ZZ" && country != "00") {
    dev.set_country(country);
    log_line("event: country " + country);
  }

  std::array<uint8_t, 6> own_mac = dev.hw_mac();
  own_mac[0] = (own_mac[0] | 0x02u) & ~0x01u;

  const bool sta_first_mode = std::getenv("WINDROP_STA_FIRST") != nullptr;
  if (sta_first_mode) {
    if (!dev.prepare_sta_first(static_cast<uint8_t>(init_ch), static_cast<unsigned>(width))) {
      log_line("firmware/DMA error: prepare_sta_first failed");
      return shutdown(true);
    }
  } else if (!dev.start_monitor(static_cast<uint8_t>(init_ch), static_cast<unsigned>(width), own_mac.data())) {
    log_line("firmware/DMA error: start_monitor failed");
    return shutdown(true);
  }
  if (g_stop.load()) return shutdown(false);

  auto stopping = []() -> bool { return g_stop.load(); };
  std::unique_ptr<StaDeviceOf<IwmDevice>> sta_dev;
  std::vector<uint8_t> sta_clear;
  std::mutex sta_tap_mu;
  std::deque<std::pair<std::vector<uint8_t>, uint64_t>> sta_tap_q;
  WifiStation::State published_sta_state = WifiStation::State::Idle;
  if (!sta_config_path.empty()) {
    StaConfig sc;
    std::string serr;
    if (!sc.load(sta_config_path, serr)) {
      log_line("station: " + serr);
    } else {
      sta_dev = std::make_unique<StaDeviceOf<IwmDevice>>(dev);
      sta = std::make_unique<WifiStation>(*sta_dev, [](const std::string &line) { log_line(line); });
      if (!sta->start(sc, serr)) {
        log_line("station: " + serr);
        log_line("event: wifi failed");
        sta.reset();
        sta_dev.reset();
      } else {
        published_sta_state = sta->state();
        log_line("station: config loaded, waiting for beacon");
        if (std::getenv("WINDROP_STA_IMMEDIATE_AUTH")) {
          const StaParams &sp = dev.sta_params();
          uint8_t auth[32]{};
          auth[0] = 0xB0;
          std::memcpy(auth + 4, sp.bssid, 6);
          std::memcpy(auth + 10, sp.addr, 6);
          std::memcpy(auth + 16, sp.bssid, 6);
          auth[26] = 1; /* PoC-style 32-byte AUTH, sent before any beacon is processed */
          TxRate r{};
          const int rc = dev.sta_transmit(auth, sizeof(auth), r, false);
          log_line("station: IMMEDIATE-AUTH (32B pre-beacon) submit rc=" + std::to_string(rc));
        }
        sta_tap_thread = std::thread([&]() {
          std::vector<uint8_t> eth;
          eth.reserve(2048);
          while (!stopping()) {
            if (!sta->tap().read(eth, 200)) { Sleep(20); continue; }
            if (eth.empty()) continue;
            bool queued = false;
            {
              std::lock_guard lk(sta_tap_mu);
              if (sta_tap_q.size() < 4096) {
                sta_tap_q.emplace_back(eth, now_us());
                queued = true;
              }
            }
            if (queued) {
              eth.clear();
              eth.reserve(2048);
            } else {
              /* Queue full: drop this frame and yield instead of spinning
               * while the consumer drains the backlog. */
              Sleep(10);
            }
          }
        });
      }
    }
  }
  PipeServer pipe(RADIO_LINK_PIPE_NAME, stopping, 1u << 19);
  if (!pipe.valid()) {
    log_line("cannot create named pipe " RADIO_LINK_PIPE_NAME);
    return shutdown(true);
  }

  std::mutex pipe_mu;
  uint64_t pipe_session = 0;
  bool hello_sent = false;
  std::deque<PendingCmd> cmds;

  uint8_t active_ch = static_cast<uint8_t>(init_ch);
  uint8_t active_width = static_cast<uint8_t>(width);
  std::array<uint8_t, 6> bssid_filter{};
  bool filter_active = false;

  log_line("event: channel " + std::to_string(active_ch) + " active");
  log_line("tx-rate mode=" + std::string(tx_rate_mode_name(tx_rate_mode)) +
           " tx_ant=" + std::to_string(dev.valid_tx_ant()) +
           " edca_txop=" + std::to_string(edca_txop_us) + "us" +
           " rx_ba=" + (rx_ba_enabled ? "on" : "off") +
           " tx_agg=" + (tx_agg_enabled ? "on" : "off"));
  log_line("ready on channel " + std::to_string(active_ch) + ", waiting for a client");

  std::thread reader([&]() {
    while (!stopping()) {
      if (!pipe.wait_for_client()) continue;
      {
        std::lock_guard lk(pipe_mu);
        const radio_link_hello hello{RADIO_LINK_VERSION, active_ch, active_width,
                                     {pipe.shm_cap_flag(), 0}};
        if (!pipe.send_hello(hello)) {
          pipe.drop_client();
          continue;
        }
        ++pipe_session;
        hello_sent = true;
        log_line(std::string("client connected (shm=") + (pipe.shm_cap_flag() ? "1)" : "0)"));
      }
      while (!stopping() && pipe.connected()) {
        radio_link_header hdr{};
        if (!pipe.read_exact(&hdr, sizeof(hdr))) break;
        if (hdr.length > RADIO_LINK_MAX_PAYLOAD) break;
        std::vector<uint8_t> payload(hdr.length);
        if (hdr.length && !pipe.read_exact(payload.data(), hdr.length)) break;
        std::lock_guard lk(pipe_mu);
        if (cmds.size() >= 4096) break;
        cmds.push_back({hdr.type, std::move(payload), now_us()});
      }
      {
        std::lock_guard lk(pipe_mu);
        hello_sent = false;
        cmds.clear();
        pipe.drop_client();
        log_line("client gone");
      }
    }
  });

  awdl::PeerCountry peer_country;
  std::array<uint8_t, 16> peer_seq{};
  unsigned peer_5g = 0;

  std::deque<PendingCmd> tx_q;
  std::deque<PendingCmd> local_q;
  struct PendingDelba {
    uint8_t peer[6]{};
    uint8_t tid = 0;
  };
  std::deque<awdl::AddbaRequest> addba_pending;
  std::deque<PendingDelba> delba_pending;
  uint16_t mgmt_seq = 0;
  uint64_t last_ba_check_us = 0;
  uint64_t rx_addba_ok = 0, rx_addba_fail = 0, rx_delba = 0;

  /* TX A-MPDU + PeerSchedule state (mirrors iwxradio/src/radio_main.cpp) */
  struct TxAggState {
    enum Step { Off, Asking, Agreed } step = Off;
    uint8_t dest[6]{};
    bool have_dest = false;
    uint32_t dest_frames = 0;
    awdl::BaTxBulk bulk{};
    uint8_t peer[6]{};
    uint32_t epoch = 0;
    uint8_t token = 0;
    uint16_t peer_window = awdl::kBaWindowMax;
    unsigned asks = 0;
    uint64_t ask_started_us = 0, last_ask_us = 0, agreed_us = 0, last_agg_us = 0, last_peer_us = 0, retry_us = 0;
    uint64_t agree_frames = 0, agree_notifs = 0, agree_singles = 0;
    uint32_t stalls = 0, agreements = 0, refusals = 0, delbas = 0;
    bool answered = false, refused = false, delba = false;
    std::deque<std::vector<uint8_t>> wait;
    awdl_sched::PeerSchedule sched{};
    awdl_sched::PeerPauseState pause{};
    awdl_sched::PeerBulkState peer_bulk{};
    uint8_t sched_peer[6]{};
    bool have_sched_peer = false;
    unsigned resume_failures = 0;
  } agg;
  agg.sched.assumeZero = true;

  auto stop_tx_agg = [&](const char *why) {
    if (agg.step == TxAggState::Agreed) {
      dev.agg_enable(false);
      dev.agg_flush();
    }
    if (agg.pause.paused) dev.agg_pause(false);
    agg.pause = awdl_sched::PeerPauseState{};
    while (!agg.wait.empty()) {
      /* Move remaining frames back to front of monitor TX queue with minimal radiotap */
      std::vector<uint8_t> raw = std::move(agg.wait.back());
      agg.wait.pop_back();
      std::vector<uint8_t> wrapped(8 + raw.size(), 0);
      wrapped[2] = 8;
      std::memcpy(wrapped.data() + 8, raw.data(), raw.size());
      tx_q.push_front({RADIO_LINK_TX, std::move(wrapped), now_us()});
    }
    agg.step = TxAggState::Off;
    agg.answered = agg.refused = agg.delba = false;
    agg.dest_frames = 0;
    agg.bulk = {};
    if (!dev.has_rx_ba() && !dev.promiscuous()) dev.set_promiscuous(true);
    log_line(std::string("aggregate: stopped (") + why + ")");
  };

  uint64_t session = 0;
  bool client_addr_set = false;
  bool failed = false;

  uint64_t rx_total = 0, rx_awdl = 0, rx_fwd = 0, tx_sent = 0;
  /* Main-loop time accounting, printed with the 10 s stats line. */
  uint64_t prof_loops = 0, prof_poll_us = 0, prof_sta_us = 0, prof_wait_us = 0;
  uint64_t tapq_sum_us = 0, tapq_max_us = 0, tapq_frames = 0;
  uint64_t last_busy_us = now_us();
  uint64_t tx_boot_base = 0;
  uint64_t tx_hold_until_us = 0;
  unsigned recoveries = 0;
  auto last_recovery = std::chrono::steady_clock::now();
  auto last_stat = std::chrono::steady_clock::now();

  /* Wi-Fi list: firmware UMAC scan driven by the service's "scan" stdin lines. */
  std::map<std::string, BssSeen> bss_seen;
  bool scan_started = false;
  uint64_t scan_started_ms = 0;

  while (!stopping()) {
    const uint64_t prof_t0 = now_us();
    const uint64_t prof_tx_prev = tx_sent;
    const uint64_t prof_stx_prev = dev.sta_tx_submitted();
    prof_loops++;
    local_q.clear();
    {
      std::lock_guard lk(pipe_mu);
      const uint64_t next_s = hello_sent ? pipe_session : 0;
      if (session != next_s) {
        session = next_s;
        if (agg.step != TxAggState::Off) stop_tx_agg("client disconnected");
        agg.wait.clear();
        agg.have_dest = false;
        agg.dest_frames = 0;
        agg.bulk = {};
        tx_q.clear();
        addba_pending.clear();
        delba_pending.clear();
        client_addr_set = false;
        filter_active = false;
      }
      local_q.swap(cmds);
    }

    for (auto &c : local_q) {
      if (c.type == RADIO_LINK_TX) {
        if (tx_q.size() < 4096) tx_q.push_back(std::move(c));
      } else if (c.type == RADIO_LINK_SET_CHANNEL && c.payload.size() == 1) {
        const uint8_t next_ch = c.payload[0];
        if (next_ch != 0 && next_ch != active_ch) {
          if (agg.step != TxAggState::Off) stop_tx_agg("channel change");
          const uint8_t next_w = static_cast<uint8_t>(next_ch <= 14 ? 20 : width_5g);
          if (!dev.set_channel(next_ch, next_w)) {
            log_line("channel move to " + std::to_string(next_ch) + " skipped (staying on " + std::to_string(active_ch) + ")");
          } else {
            tx_q.clear();
            agg.wait.clear();
            agg.sched.reset();
            agg.have_sched_peer = false;
            addba_pending.clear();
            delba_pending.clear();
            std::lock_guard lk(pipe_mu);
            active_ch = next_ch;
            active_width = next_w;
            log_line("event: channel " + std::to_string(active_ch) + " active");
          }
        }
      } else if (c.type == RADIO_LINK_SET_ADDRESS && c.payload.size() == 6) {
        if (agg.step != TxAggState::Off) stop_tx_agg("address change");
        std::memcpy(own_mac.data(), c.payload.data(), 6);
        addba_pending.clear();
        delba_pending.clear();
        if (!dev.set_mac_address(own_mac.data())) {
          log_line("set_mac_address failed");
        } else {
          client_addr_set = true;
          log_line("address set to " + mac_fmt(own_mac.data()));
        }
      } else if (c.type == RADIO_LINK_SET_BSSID_FILTER && c.payload.size() == 6) {
        std::memcpy(bssid_filter.data(), c.payload.data(), 6);
        filter_active = std::any_of(bssid_filter.begin(), bssid_filter.end(),
                                    [](uint8_t b) { return b != 0; });
      }
    }

    if (client_addr_set) {
      std::lock_guard lk(pipe_mu);
      if (hello_sent && session == pipe_session) {
        PendingCmd shm_tx{RADIO_LINK_TX, {}, now_us()};
        while (tx_q.size() < 4096 && pipe.pop_shm_tx(shm_tx.payload)) {
          tx_q.push_back(std::move(shm_tx));
          shm_tx.payload.clear();
        }
      }
    }

    const uint64_t now = now_us();
    const uint64_t boot_acks = (dev.tx_acked_count() + dev.tx_failed_count() >= tx_boot_base)
                                   ? (dev.tx_acked_count() + dev.tx_failed_count() - tx_boot_base)
                                   : 0;
    const uint16_t max_inflight = (boot_acks < 25) ? 1u : 32u;
    if (now >= tx_hold_until_us) {
      while (client_addr_set && !tx_q.empty()) {
        const auto &c = tx_q.front();
        std::span<const uint8_t> frame;
        TxRadiotapInfo rt_info;
        const bool parsed = parse_tx_radiotap(c.payload, frame, rt_info) && frame.size() >= 24;
        if (!parsed) {
          tx_q.pop_front();
          continue;
        }
        const bool is_data = (frame[0] & 0x0Cu) == 0x08u;
        const bool is_unicast = (frame[4] & 1u) == 0;
        if (!is_data && now > c.at_us && (now - c.at_us) > 40000) {
          tx_q.pop_front();
          continue;
        }
        /* Detect sustained unicast bulk send (payload-sized >= 1200 B only, matching iwxradio,
         * so incoming RX TCP ACK/SACK bursts never falsely trigger TX A-MPDU). */
        if (tx_agg_enabled && is_data && is_unicast && frame.size() >= 1200) {
          if (!agg.have_dest || std::memcmp(agg.dest, frame.data() + 4, 6) != 0) {
            std::memcpy(agg.dest, frame.data() + 4, 6);
            agg.have_dest = true;
            agg.dest_frames = 0;
            agg.bulk = {};
          }
          agg.dest_frames++;
          if (agg.step != TxAggState::Off && std::memcmp(agg.peer, frame.data() + 4, 6) == 0) {
            agg.last_peer_us = now;
          }
        }
        /* Divert plain unicast Data frames for the agreed A-MPDU peer to agg.wait */
        if (tx_agg_enabled && agg.step == TxAggState::Agreed && frame[0] == 0x08 && is_unicast &&
            std::memcmp(frame.data() + 4, agg.peer, 6) == 0 && agg.wait.size() < 2048) {
          agg.wait.emplace_back(frame.data(), frame.data() + frame.size());
          agg.last_peer_us = now;
          tx_q.pop_front();
          continue;
        }
        if (dev.tx_queued() >= max_inflight) break;
        const uint32_t rate = choose_iwm_rate(active_ch, active_width, dev.valid_tx_ant(),
                                              tx_rate_mode, is_data, is_unicast, rt_info);
        const bool expect_ack = is_unicast && !rt_info.no_ack;
        if (dev.transmit_frame(frame.data(), frame.size(), expect_ack, rate)) {
          tx_sent++;
        }
        tx_q.pop_front();
      }
    }

    bool any_rx = false;
    const int n = dev.poll([&](const IwmRxFrame &f) {
      rx_total++;
      if (f.len < 24) return;
      /* Beacons / probe responses heard on any channel (including the firmware
       * scan's off-channel dwells) feed the Wi-Fi list the service asks for. */
      if (f.len >= 36 && (f.data[0] == 0x80 || f.data[0] == 0x50)) {
        char key[18];
        std::snprintf(key, sizeof(key), "%02x:%02x:%02x:%02x:%02x:%02x", f.data[16], f.data[17],
                      f.data[18], f.data[19], f.data[20], f.data[21]);
        if (!bss_seen.count(key) && bss_seen.size() >= 256) {
          auto oldest = bss_seen.begin();
          for (auto it = bss_seen.begin(); it != bss_seen.end(); ++it)
            if (it->second.seen_ms < oldest->second.seen_ms) oldest = it;
          bss_seen.erase(oldest);
        }
        BssSeen &b = bss_seen[key];
        const uint8_t *ies = f.data + 36;
        const size_t ies_len = f.len - 36;
        uint8_t ch = f.channel;
        for (size_t i = 0; i + 2 <= ies_len;) {
          const uint8_t id = ies[i], n = ies[i + 1];
          if (i + 2 + n > ies_len) break;
          if (id == 0) wifi_scan::note_ssid(b.ssid, ies + i + 2, n);
          else if ((id == 3 || id == 61) && n >= 1 && ies[i + 2]) ch = ies[i + 2];
          i += 2 + n;
        }
        b.channel = ch;
        b.dbm = f.rssi_dbm;
        b.security = bss_security(ies, ies_len, static_cast<uint16_t>(f.data[34] | (f.data[35] << 8)));
        b.seen_ms = GetTickCount64();
      }
      if (sta) {
        RxFrame rf{};
        rf.data = f.data;
        rf.len = f.len;
        rf.channel = f.channel;
        rf.dbm = f.rssi_dbm;
        rf.rate_n_flags = f.rate_n_flags;
        rf.status = f.status;
        rf.tsf = f.tsf;
        /* 9560 firmware decrypts CCMP and strips the MIC (iwlwifi mvm/rxmq.c:
         * RX_FLAG_DECRYPTED | RX_FLAG_MIC_STRIPPED): the frame ends at the
         * IP payload itself (DHCP OFFER: IP total length 328 = 336 - LLC 8),
         * so WifiStation must not cut 8 more bytes. */
        rf.mic_stripped = true;
        if (sta->owns(rf)) {
          // Only authenticated firmware CCM or host-opened frames get
          // DEC_DONE + MIC_OK, never an unknown firmware cipher.
          const bool prot = (f.data[1] & 0x40) != 0;
          if (prot && !dev.sta_open_protected(rf, sta_clear)) {
            // Raw WPI and WEP frames are opened inside WifiStation.
            rf.status &= ~(kStaRxDecDone | kStaRxMicOk);
            dev.note_sta_rx_dec_error();
          } else if (prot) dev.note_sta_rx_decrypted();
          sta->on_frame(rf);
          return;
        }
      }
      /* Drop own transmitted frames */
      if (std::memcmp(f.data + 10, own_mac.data(), 6) == 0) return;

      /* Optional BSSID filter (addr3) */
      if (filter_active && std::memcmp(f.data + 16, bssid_filter.data(), 6) != 0) return;

      if (awdl::is_awdl_action(f.data, f.len)) {
        rx_awdl++;
        /* Track peer AWDL schedule for TX A-MPDU off-channel pause/drain */
        if (tx_agg_enabled) {
          awdl_sched::PeerSyncInfo sync{};
          if (awdl_sched::peerSyncFromAction(f.data, f.len, &sync)) {
            const uint8_t *src_mac = f.data + 10;
            const bool is_target = (agg.step != TxAggState::Off && std::memcmp(src_mac, agg.peer, 6) == 0) ||
                                   (agg.step == TxAggState::Off && agg.have_dest && std::memcmp(src_mac, agg.dest, 6) == 0) ||
                                   !agg.have_sched_peer;
            if (is_target) {
              if (!agg.have_sched_peer || std::memcmp(agg.sched_peer, src_mac, 6) != 0) {
                std::memcpy(agg.sched_peer, src_mac, 6);
                agg.have_sched_peer = true;
                agg.sched.reset();
              }
              agg.sched.note(sync, now_us(), active_ch);
            }
          }
        }
        std::array<uint8_t, 16> slots{};
        if (awdl::peer_sequence(f.data, f.len, slots.data()) && slots != peer_seq) {
          peer_seq = slots;
          const unsigned pch = awdl::peer_channel(peer_seq.data());
          if (pch && pch != peer_5g) {
            peer_5g = pch;
            log_line("event: peer-channel " + std::to_string(pch));
          }
        }
        char cc[3]{};
        if (awdl::peer_country(f.data, f.len, cc) && peer_country.note(cc)) {
          log_line("event: peer-country " + std::string(peer_country.confirmed));
          /* Do NOT call dev.set_country() recursively inside dev.poll()!
           * Calling send_cmd(MCC_UPDATE) re-enters poll_once() and asserts LMAC on 9560. */
        }
      }

      if (client_addr_set) {
        const uint64_t t_rx = now_us();
        if (rx_ba_enabled && (f.data[0] & 0x0Cu) == 0x08u && !(f.data[4] & 1u) &&
            std::memcmp(f.data + 4, own_mac.data(), 6) == 0) {
          dev.note_rx_data_from(f.data + 10, t_rx);
        }
        awdl::AddbaRequest req{};
        awdl::AddbaAnswer ans{};
        bool sender = false;
        uint8_t tid = 0;
        if (rx_ba_enabled && awdl::parse_addba_request(f.data, f.len, own_mac.data(), &req)) {
          if (addba_pending.size() < 16) addba_pending.push_back(req);
        } else if (awdl::parse_delba(f.data, f.len, own_mac.data(), &sender, &tid)) {
          if (sender && rx_ba_enabled && delba_pending.size() < 16) {
            PendingDelba d{};
            std::memcpy(d.peer, f.data + 10, 6);
            d.tid = tid;
            delba_pending.push_back(d);
          } else if (!sender && tx_agg_enabled && agg.step != TxAggState::Off && tid == 0 &&
                     std::memcmp(f.data + 10, agg.peer, 6) == 0) {
            agg.delba = true;
          }
        } else if (tx_agg_enabled && agg.step == TxAggState::Asking &&
                   awdl::parse_addba_answer(f.data, f.len, own_mac.data(), &ans) &&
                   std::memcmp(f.data + 10, agg.peer, 6) == 0 && ans.token == agg.token && ans.tid == 0) {
          if (ans.status == 0 && ans.immediate) {
            agg.peer_window = (ans.window && ans.window < awdl::kBaWindowMax) ? ans.window : awdl::kBaWindowMax;
            agg.answered = true;
          } else {
            agg.refused = true;
          }
        }
      }

      if (!client_addr_set) return;

      MinimalRadiotap rt{};
      rt.version = 0;
      rt.length = sizeof(rt);
      rt.present = (1u << 3) | (1u << 5);
      rt.freq_mhz = channel_to_mhz(f.channel ? f.channel : active_ch);
      rt.flags = (active_ch <= 14) ? 0x0080u : 0x0100u;
      rt.dbm = f.rssi_dbm;

      if (pipe.queue_rx({reinterpret_cast<const uint8_t *>(&rt), sizeof(rt)},
                        {f.data, f.len})) {
        rx_fwd++;
        any_rx = true;
      }
    });

    prof_poll_us += now_us() - prof_t0;
    const uint64_t prof_sta_t0 = now_us();
    dev.sta_service();
    if (sta) {
      {
        std::deque<std::pair<std::vector<uint8_t>, uint64_t>> local;
        {
          std::lock_guard lk(sta_tap_mu);
          local.swap(sta_tap_q);
        }
        if (!local.empty()) {
          const uint64_t tnow = now_us();
          for (auto &e : local) {
            const uint64_t age = tnow - e.second;
            tapq_sum_us += age;
            if (age > tapq_max_us) tapq_max_us = age;
            tapq_frames++;
          }
          sta->begin_tx_batch();
          for (auto &e : local)
            if (e.first.size() >= 14) sta->on_ethernet(e.first.data(), e.first.size());
          sta->flush_tx();
        }
      }
      sta->tick(now_us());
      if (sta->state() != published_sta_state) {
        published_sta_state = sta->state();
        if (published_sta_state == WifiStation::State::Failed && !sta->unsupported().empty())
          log_line("event: wifi-unsupported " + sta->unsupported());
        log_line(std::string("event: wifi ") + sta->state_name());
      }
      std::vector<uint8_t> ans;
      while (sta->take_addba(ans)) {
        TxRate r{};
        const bool prot = ans.size() > 1 && (ans[1] & 0x40) != 0;
        if (dev.sta_transmit(ans.data(), ans.size(), r, prot) < 0) {
          sta->requeue_addba(std::move(ans));
          break;
        }
      }
    }
    prof_sta_us += now_us() - prof_sta_t0;
    /* CSR_INT is not read in the hot path (see IwmDevice::poll_once); check
     * fatal interrupt bits once per 100 ms instead. */
    {
      static uint64_t intr_check_us = 0;
      if (now_us() - intr_check_us >= 100000ull) {
        intr_check_us = now_us();
        dev.poll_intr_now();
      }
    }
    if (n < 0 || !dev.healthy()) {
      const auto err_tp = std::chrono::steady_clock::now();
      if (std::chrono::duration_cast<std::chrono::seconds>(err_tp - last_recovery).count() >= 15) {
        recoveries = 0;
      }
      if (recoveries < 8) {
        recoveries++;
        last_recovery = err_tp;
        agg.step = TxAggState::Off;
        agg.answered = agg.refused = agg.delba = false;
        agg.dest_frames = 0;
        agg.bulk = {};
        agg.wait.clear();
        agg.pause = awdl_sched::PeerPauseState{};
        tx_q.clear();
        addba_pending.clear();
        delba_pending.clear();
        std::string rec_err;
        if (dev.recover(rec_err)) {
          /* Discard stale TX frames that piled up in SHM/pipe during recovery,
           * then let the freshly booted LMAC settle 150 ms before resuming TX. */
          {
            std::lock_guard lk(pipe_mu);
            std::vector<uint8_t> junk;
            while (pipe.pop_shm_tx(junk)) junk.clear();
            cmds.erase(std::remove_if(cmds.begin(), cmds.end(),
                                      [](const PendingCmd &pc) { return pc.type == RADIO_LINK_TX; }),
                       cmds.end());
          }
          tx_boot_base = dev.tx_acked_count() + dev.tx_failed_count();
          tx_hold_until_us = now_us() + 150000;
          scan_started = false;
          scan_started_ms = 0;
          if (sta) sta->rejoin("firmware recovery");
          continue;
        }
        log_line("firmware/DMA error: recovery failed: " + rec_err);
      } else {
        log_line("firmware/DMA error: device unhealthy");
      }
      failed = true;
      break;
    }
    if (any_rx) pipe.flush_send();
    dev.sta_service();

    /* Firmware UMAC scan: answer the service's "scan" with bss + scan-done lines.
     * Runs outside dev.poll() because the scan commands are synchronous. */
    {
      const uint64_t t_ms = GetTickCount64();
      if (scan_started) {
        const bool notified = dev.take_scan_complete();
        const bool running = dev.scan_running();
        const bool timed_out = t_ms - scan_started_ms > 15000;
        if (notified || (!running && t_ms - scan_started_ms > 300) || timed_out) {
          if (timed_out && running) dev.scan_abort();
          scan_started = false;
          unsigned n = 0;
          for (const auto &[bssid, b] : bss_seen) {
            if (t_ms - b.seen_ms > 120000 || b.ssid.empty()) continue;
            std::string hex;
            char h[3];
            for (unsigned char c : b.ssid) {
              std::snprintf(h, sizeof(h), "%02x", c);
              hex += h;
            }
            log_line("event: bss " + bssid + " " + std::to_string(b.channel) + " " +
                     std::to_string(int(b.dbm)) + " " + b.security + " " + hex);
            n++;
          }
          log_line("event: scan-done " + std::to_string(n));
        }
      }
      if (!scan_started) {
        bool want = false;
        std::vector<uint8_t> want_ssid;
        {
          std::lock_guard<std::mutex> lk(g_scan_mu);
          if (g_scan_wanted) {
            want = true;
            want_ssid = std::move(g_scan_ssid);
            g_scan_wanted = false;
          }
        }
        if (want) {
          if (dev.umac_scan(want_ssid.data(), want_ssid.size())) {
            scan_started = true;
            scan_started_ms = GetTickCount64();
            log_line("event: scan-started");
          } else {
            log_line("event: scan-done 0");
          }
        }
      }
    }

    /* Process queued RX Block Ack ADDBA / DELBA actions OUTSIDE dev.poll() so
     * synchronous firmware commands (ADD_STA, MAC_CONTEXT_CMD) never re-enter poll_once(). */
    if (rx_ba_enabled && client_addr_set && dev.healthy()) {
      const uint32_t mgmt_rate =
          choose_iwm_rate(active_ch, active_width, dev.valid_tx_ant(), tx_rate_mode, false, true, {});
      while (!addba_pending.empty()) {
        const awdl::AddbaRequest r = addba_pending.front();
        addba_pending.pop_front();
        const bool ok = r.immediate && dev.add_rx_ba(r.peer, r.tid, r.ssn, r.window, r.token);
        if (ok) {
          rx_addba_ok++;
          /* Intel firmware only transmits hardware Block ACKs for peer A-MPDUs
           * when IN_PROMISC is cleared (ForbiddenItlwm PR #57). Keep promiscuous
           * ON while waiting for a TX ADDBA response so it is never dropped. */
          if (!(tx_agg_enabled && agg.step == TxAggState::Asking) && dev.promiscuous()) {
            dev.set_promiscuous(false);
          }
        } else {
          rx_addba_fail++;
        }
        uint8_t answer[awdl::kAddbaResponseLength]{};
        /* 4 KiB RX buffers -> allow_amsdu=false so peers don't exceed RB size. */
        awdl::build_addba_response(answer, r, own_mac.data(), ++mgmt_seq, false,
                                   ok ? 0 : awdl::kAddbaDeclined);
        dev.transmit_frame(answer, sizeof(answer), true, mgmt_rate);
      }
      while (!delba_pending.empty()) {
        const PendingDelba d = delba_pending.front();
        delba_pending.pop_front();
        dev.remove_rx_ba(d.tid, d.peer);
        rx_delba++;
      }
      const uint64_t t_ba = now_us();
      if (t_ba - last_ba_check_us >= 1000000ull) {
        last_ba_check_us = t_ba;
        if (dev.retire_idle_rx_ba(t_ba, awdl::kBaRxIdleEndUS)) {
          static constexpr uint8_t kAwdlBssid[6] = {0x00, 0x25, 0x00, 0xFF, 0x94, 0x73};
          uint8_t ev_peer[6]{};
          uint8_t ev_tid = 0;
          while (dev.take_closed_rx_ba(ev_peer, ev_tid)) {
            uint8_t delba[awdl::kDelbaLength]{};
            awdl::build_delba(delba, ev_peer, own_mac.data(), kAwdlBssid, ev_tid, false, ++mgmt_seq);
            dev.transmit_frame(delba, sizeof(delba), true, mgmt_rate);
            rx_delba++;
          }
          log_line("Block Ack: retired idle RX session(s) after 60 s");
        }
        if (!dev.has_rx_ba() && agg.step != TxAggState::Agreed && !dev.promiscuous() && !sta) {
          dev.set_promiscuous(true);
        }
      }
    }

    /* TX A-MPDU (Block Ack transmit) state machine — runs OUTSIDE dev.poll() */
    if (tx_agg_enabled && client_addr_set && dev.healthy()) {
      const uint64_t t = now_us();
      const uint32_t mgmt_rate =
          choose_iwm_rate(active_ch, active_width, dev.valid_tx_ant(), tx_rate_mode, false, true, {});
      static constexpr uint8_t kAwdlBssid[6] = {0x00, 0x25, 0x00, 0xFF, 0x94, 0x73};

      if (agg.step != TxAggState::Off && dev.ba_epoch() != agg.epoch) {
        stop_tx_agg("peer station replaced");
      }
      agg.bulk.note(t, agg.dest_frames, agg.step == TxAggState::Agreed);

      if (agg.step == TxAggState::Off && agg.bulk.bulk && agg.have_dest && t >= agg.retry_us) {
        if (dev.agg_setup(agg.dest, active_ch > 14 && active_width >= 80, true)) {
          std::memcpy(agg.peer, agg.dest, 6);
          agg.epoch = dev.ba_epoch();
          agg.step = TxAggState::Asking;
          agg.asks = 0;
          agg.token++;
          agg.peer_window = awdl::kBaWindowMax;
          agg.ask_started_us = t;
          agg.last_ask_us = 0;
          agg.last_peer_us = t;
          agg.answered = agg.refused = agg.delba = false;
          if (!dev.promiscuous()) dev.set_promiscuous(true);
          log_line("aggregate: bulk send to " + mac_fmt(agg.peer) + "; asking for TX Block Ack");
        } else {
          agg.retry_us = t + 10000000ull;
          log_line("aggregate: agg_setup failed; retrying in 10 s");
        }
      }

      if (agg.step == TxAggState::Asking) {
        if (agg.answered) {
          agg.answered = false;
          if (dev.agg_enable(true)) {
            const auto &a = dev.agg_stats();
            agg.step = TxAggState::Agreed;
            agg.agreed_us = t;
            agg.last_agg_us = t;
            agg.agreements++;
            agg.resume_failures = 0;
            agg.agree_frames = a.frames;
            agg.agree_notifs = a.notifs;
            agg.agree_singles = a.singles;
            if (dev.promiscuous()) dev.set_promiscuous(false);
            log_line("aggregate: peer agreed (window " + std::to_string(agg.peer_window) + "); sending TX A-MPDUs");
          } else {
            agg.retry_us = t + 10000000ull;
            stop_tx_agg("firmware refused agg_enable");
          }
        } else if (agg.refused) {
          agg.refused = false;
          agg.refusals++;
          agg.retry_us = t + awdl::kBaTxFailBackoffUS;
          stop_tx_agg("peer refused TX Block Ack");
        } else if (!agg.bulk.bulk && t - agg.last_peer_us > 15000000ull) {
          stop_tx_agg("peer idle during ADDBA negotiation");
        } else if (agg.asks >= awdl::kBaTxAskMax ||
                   (agg.ask_started_us && t - agg.ask_started_us >= awdl::kBaTxAskTimeoutUS)) {
          agg.retry_us = t + awdl::kBaTxFailBackoffUS;
          stop_tx_agg("no ADDBA answer after max asks");
        } else if (!agg.last_ask_us || t - agg.last_ask_us >= awdl::kBaTxAskIntervalUS) {
          uint8_t ask[awdl::kAddbaResponseLength]{};
          awdl::build_addba_request(ask, agg.peer, own_mac.data(), kAwdlBssid, agg.token, 0, 64,
                                    dev.agg_seq(), ++mgmt_seq);
          dev.transmit_frame(ask, sizeof(ask), true, mgmt_rate);
          agg.asks++;
          agg.last_ask_us = t;
        }
      }

      if (agg.step == TxAggState::Agreed && agg.delba) {
        agg.delba = false;
        agg.delbas++;
        stop_tx_agg("peer sent DELBA");
        agg.retry_us = t + 1000000ull;
      }

      if (agg.step == TxAggState::Agreed) {
        const auto &a = dev.agg_stats();
        const bool moving = agg.peer_bulk.note(t, static_cast<uint32_t>(a.frames)) || agg.bulk.bulk ||
                            (agg.last_agg_us && t - agg.last_agg_us < 500000ull);
        const bool have_peer_sched = agg.have_sched_peer && std::memcmp(agg.sched_peer, agg.peer, 6) == 0;
        const bool active_flow = moving || dev.agg_queued() > 0 || !agg.wait.empty();
        const bool want_pause = active_flow && have_peer_sched && agg.sched.shouldPause(t);
        const auto before_pause = agg.pause;
        const int change = agg.pause.step(want_pause, t, agg.sched.pauseLimitUS(t));
        if (change && !dev.agg_pause(change > 0)) {
          agg.pause = before_pause;
          if (change < 0 && ++agg.resume_failures >= 5) stop_tx_agg("firmware failed to resume paused peer");
        } else if (change < 0) {
          agg.resume_failures = 0;
        }

        const bool draining = active_flow && have_peer_sched && agg.sched.shouldDrain(t, dev.agg_queued());
        const unsigned hw_cap = dev.agg_queue_cap();
        const unsigned limit = (agg.peer_window < awdl::kBaWindowMax && agg.peer_window < hw_cap)
                                   ? agg.peer_window
                                   : hw_cap;
        const unsigned agg_cap = nd_agg_depth(
            limit, have_peer_sched ? agg.sched.remainingHereUS(t) : UINT64_MAX, agg.stalls, 0u);
        bool agg_sent = false;
        std::vector<uint8_t> qos;
        while (agg.step == TxAggState::Agreed && !agg.wait.empty() && !agg.pause.paused && !draining &&
               dev.agg_queued() < agg_cap) {
          if (!awdl::build_qos_data(agg.wait.front().data(), agg.wait.front().size(), 0, dev.agg_seq(), qos)) {
            agg.wait.pop_front();
            continue;
          }
          if (!dev.transmit_agg(qos.data(), qos.size(), false)) break;
          agg.wait.pop_front();
          agg.last_agg_us = t;
          tx_sent++;
          agg_sent = true;
        }
        if (agg_sent) dev.kick_agg();

        if (agg.step == TxAggState::Agreed && !agg.pause.paused &&
            awdl::ba_tx_session_idle(agg.bulk.bulk, agg.wait.size(), dev.agg_queued(),
                                     agg.last_agg_us, agg.agreed_us, t, awdl::kBaTxIdleEndUS)) {
          uint8_t delba[awdl::kDelbaLength]{};
          awdl::build_delba(delba, agg.peer, own_mac.data(), kAwdlBssid, 0, true, ++mgmt_seq);
          stop_tx_agg("bulk send finished");
          agg.stalls = 0;
          dev.transmit_frame(delba, sizeof(delba), true, mgmt_rate);
        } else if (agg.step == TxAggState::Agreed &&
                   awdl::ba_tx_stalled_as_singles(a.frames - agg.agree_frames,
                                                  a.notifs - agg.agree_notifs,
                                                  a.singles - agg.agree_singles)) {
          uint8_t delba[awdl::kDelbaLength]{};
          awdl::build_delba(delba, agg.peer, own_mac.data(), kAwdlBssid, 0, true, ++mgmt_seq);
          agg.retry_us = awdl::ba_tx_retry_us(++agg.stalls, t);
          stop_tx_agg("no Block Acks on TX agg queue; falling back");
          dev.transmit_frame(delba, sizeof(delba), true, mgmt_rate);
        }
      }
    }

    const auto now_tp = std::chrono::steady_clock::now();
    if (std::chrono::duration_cast<std::chrono::seconds>(now_tp - last_stat).count() >= 10) {
      last_stat = now_tp;
      const auto &rs = dev.reorder_stats();
      const auto &as = dev.agg_stats();
      char rbuf[256];
      std::snprintf(rbuf, sizeof(rbuf),
                    " data_rnf=0x%08X last_st=0x%04X ba_ok=%llu ba_in=%llu ba_rel=%llu promisc=%d"
                    " agg_st=%d agg_f=%llu agg_ba=%llu agg_ack=%llu agg_s=%llu agg_rnf=0x%08X",
                    dev.last_data_tx_rate(), dev.last_tx_status(),
                    static_cast<unsigned long long>(rx_addba_ok),
                    static_cast<unsigned long long>(rs.in_order),
                    static_cast<unsigned long long>(rs.released),
                    dev.promiscuous() ? 1 : 0,
                    static_cast<int>(agg.step),
                    static_cast<unsigned long long>(as.frames),
                    static_cast<unsigned long long>(as.notifs),
                    static_cast<unsigned long long>(as.acked),
                    static_cast<unsigned long long>(as.singles),
                    as.last_rate);
      char stbuf[512];
      stbuf[0] = 0;
      if (sta) {
        const auto &xs = sta->rx_stats();
        std::snprintf(stbuf, sizeof(stbuf),
                      " st_data=%llu st_unic=%llu st_undec=%llu st_notllc=%llu st_tapfail=%llu"
                      " st_rxpkt=%llu st_dec=%llu st_decerr=%llu st_txok=%llu st_txfail=%llu"
                      " st_rate=0x%08X st_rw=%u st_rmcs=%u st_urate=0x%08X st_dbm=%d"
                      " st_ul=%llu st_uh=%llu st_uv=%llu",
                      static_cast<unsigned long long>(xs.data), static_cast<unsigned long long>(xs.unicast),
                      static_cast<unsigned long long>(xs.undecrypted), static_cast<unsigned long long>(xs.not_llc),
                      static_cast<unsigned long long>(xs.tap_failed), static_cast<unsigned long long>(sta->rx_packets()),
                      static_cast<unsigned long long>(dev.sta_rx_decrypted()),
                      static_cast<unsigned long long>(dev.sta_rx_dec_errors()),
                      static_cast<unsigned long long>(dev.sta_tx_acked()),
                      static_cast<unsigned long long>(dev.sta_tx_failed()),
                      xs.last_rate, unsigned(xs.last_rate_width), unsigned(xs.last_rate_mcs),
                      xs.last_unicast_rate, int(xs.last_dbm),
                      static_cast<unsigned long long>(xs.uni_legacy),
                      static_cast<unsigned long long>(xs.uni_ht),
                      static_cast<unsigned long long>(xs.uni_vht));
      }
      if (sta) {
        uint64_t rn = 0, rus = 0, wn = 0, wus = 0;
        dev.io_stats(rn, rus, wn, wus);
        static uint64_t last_rn = 0, last_rus = 0, last_wn = 0, last_wus = 0;
        {
          static uint64_t last_rb = 0;
          const uint64_t rb = dev.rb_processed();
          log_line("rb: n=" + std::to_string(rb - last_rb));
          last_rb = rb;
          log_line("tapq: n=" + std::to_string(tapq_frames) +
                   " avg_us=" + std::to_string(tapq_frames ? tapq_sum_us / tapq_frames : 0) +
                   " max_us=" + std::to_string(tapq_max_us));
          tapq_sum_us = tapq_max_us = tapq_frames = 0;
        }
        log_line("prof: loops=" + std::to_string(prof_loops) +
                 " poll_ms=" + std::to_string(prof_poll_us / 1000) +
                 " sta_ms=" + std::to_string(prof_sta_us / 1000) +
                 " wait_ms=" + std::to_string(prof_wait_us / 1000) +
                 " io_rd=" + std::to_string(rn - last_rn) + "/" +
                 std::to_string((rus - last_rus) / 1000) + "ms" +
                 " io_wr=" + std::to_string(wn - last_wn) + "/" +
                 std::to_string((wus - last_wus) / 1000) + "ms");
        last_rn = rn; last_rus = rus; last_wn = wn; last_wus = wus;
        prof_loops = prof_poll_us = prof_sta_us = prof_wait_us = 0;
      }
      if (sta) {
        const auto tw = sta->tap().write_stats();
        static uint64_t tw_w_prev = 0, tw_t_prev = 0;
        const uint64_t dw = tw.writes - tw_w_prev, dt = tw.total_us - tw_t_prev;
        tw_w_prev = tw.writes;
        tw_t_prev = tw.total_us;
        log_line("tap: writes=" + std::to_string(dw) + " avg_us=" + std::to_string(dw ? dt / dw : 0) +
                 " max_us=" + std::to_string(tw.max_us) + " qmax=" + std::to_string(tw.queued_max) +
                 " drops=" + std::to_string(tw.drops) + " failed=" + std::to_string(tw.failed));
      }
      log_line("stats ch=" + std::to_string(active_ch) + " rx=" + std::to_string(rx_total) +
               " awdl=" + std::to_string(rx_awdl) + " fwd=" + std::to_string(rx_fwd) +
               " tx=" + std::to_string(tx_sent) + " ack=" + std::to_string(dev.tx_acked_count()) +
               " fail=" + std::to_string(dev.tx_failed_count()) + rbuf + stbuf);
      if (sta)
        log_line("sagg: sub=" + std::to_string(dev.sta_agg_submitted()) +
               " txresp=" + std::to_string(dev.sta_agg_txresp()) +
               " ba=" + std::to_string(dev.sta_agg_notifs()) +
               " txed=" + std::to_string(dev.sta_agg_txed()) +
               " acked=" + std::to_string(dev.sta_agg_acked()) +
               " q=" + std::to_string(dev.sta_tx_agg_queued()) +
               " on=" + std::string(dev.sta_tx_agg_ready() ? "1" : "0"));
    }

    if (n > 0 || tx_sent != prof_tx_prev || dev.sta_tx_submitted() != prof_stx_prev) last_busy_us = now_us();
    if (n == 0 && tx_q.empty()) {
      const uint64_t w0 = now_us();
      /* Spin briefly while traffic is flowing; once idle for 20 ms block in
       * Sleep(1) (timeBeginPeriod(1) is active) instead of burning a core. */
      if (w0 - last_busy_us < 1000) delay_us(200);
      else Sleep(1);
      prof_wait_us += now_us() - w0;
    }
  }

  g_stop.store(true);
  if (reader.joinable()) reader.join();
  if (sta_tap_thread.joinable()) sta_tap_thread.join();
  if (sta) sta->stop();
  return shutdown(failed);
}
