// SPDX-License-Identifier: GPL-2.0-only
// Standalone WinUSB/libusb-free PoC for validating AIC8800DC (a69c:88de)
// Gates 1-3: Boot + AWDL Monitor RX, Raw 802.11 Action/Data TX, and HW ACK.
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif

#include <windows.h>

#include <array>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iomanip>
#include <map>
#include <mutex>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

#include "aic8800dc_device.h"
#include "rwnx_proto.h"

namespace {

std::atomic<bool> g_stop{false};

BOOL WINAPI console_ctrl_handler(DWORD ctrl_type) {
  if (ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT ||
      ctrl_type == CTRL_CLOSE_EVENT) {
    g_stop.store(true);
    return TRUE;
  }
  return FALSE;
}

bool parse_mac(const std::string &s, std::array<uint8_t, 6> &out) {
  unsigned b[6] = {};
  if (std::sscanf(s.c_str(), "%x:%x:%x:%x:%x:%x",
                  &b[0], &b[1], &b[2], &b[3], &b[4], &b[5]) != 6 &&
      std::sscanf(s.c_str(), "%x-%x-%x-%x-%x-%x",
                  &b[0], &b[1], &b[2], &b[3], &b[4], &b[5]) != 6) {
    return false;
  }
  for (int i = 0; i < 6; ++i) {
    if (b[i] > 0xFFu) return false;
    out[static_cast<size_t>(i)] = static_cast<uint8_t>(b[i]);
  }
  return true;
}

std::string fmt_mac(const std::array<uint8_t, 6> &m) {
  char buf[24];
  std::snprintf(buf, sizeof(buf), "%02X:%02X:%02X:%02X:%02X:%02X",
                m[0], m[1], m[2], m[3], m[4], m[5]);
  return buf;
}

// Minimal Wireshark .pcap writer (DLT_IEEE802_11_RADIO = 127)
class PcapWriter {
 public:
  bool open(const std::string &path) {
    ofs_.open(path, std::ios::binary | std::ios::trunc);
    if (!ofs_) return false;
    uint8_t ghdr[24] = {};
    rwnx::put_u32(&ghdr[0], 0xA1B2C3D4u); // magic (microsecond)
    rwnx::put_u16(&ghdr[4], 2u);          // major
    rwnx::put_u16(&ghdr[6], 4u);          // minor
    rwnx::put_u32(&ghdr[16], 65535u);     // snaplen
    rwnx::put_u32(&ghdr[20], 127u);       // LINKTYPE_IEEE802_11_RADIO
    ofs_.write(reinterpret_cast<const char *>(ghdr), sizeof(ghdr));
    return static_cast<bool>(ofs_);
  }

  void write_frame(const rwnx::ParsedRxData &rx) {
    if (!ofs_ || !rx.frame || rx.frame_len == 0) return;
    // Minimal 14-byte Radiotap header: Flags (1B) + pad(1B) + Channel(4B) + dBm Signal(1B)
    // Present bitmask: bit1 (FLAGS) | bit3 (CHANNEL) | bit5 (DBM_ANTSIGNAL) = 0x0000002A
    uint8_t rtap[16] = {};
    rtap[0] = 0u; // version
    rtap[1] = 0u; // pad
    rwnx::put_u16(&rtap[2], 16u);
    rwnx::put_u32(&rtap[4], 0x0000002Au);
    rtap[8] = rx.fcs_err ? 0x40u : 0x00u; // FLAGS (BADFCS=0x40)
    rtap[9] = 0u;                         // pad to 2B for Channel
    rwnx::put_u16(&rtap[10], rx.prim20_freq ? rx.prim20_freq : 2437u);
    rwnx::put_u16(&rtap[12], 0x0080u); // 2 GHz spectrum
    rtap[14] = static_cast<uint8_t>(rx.best_rssi());
    rtap[15] = 0u;

    const auto now = std::chrono::system_clock::now().time_since_epoch();
    const auto us = std::chrono::duration_cast<std::chrono::microseconds>(now).count();
    const uint32_t ts_sec = static_cast<uint32_t>(us / 1000000LL);
    const uint32_t ts_usec = static_cast<uint32_t>(us % 1000000LL);
    const uint32_t cap_len = static_cast<uint32_t>(sizeof(rtap) + rx.frame_len);

    uint8_t phdr[16] = {};
    rwnx::put_u32(&phdr[0], ts_sec);
    rwnx::put_u32(&phdr[4], ts_usec);
    rwnx::put_u32(&phdr[8], cap_len);
    rwnx::put_u32(&phdr[12], cap_len);

    std::lock_guard<std::mutex> lk(mtx_);
    ofs_.write(reinterpret_cast<const char *>(phdr), sizeof(phdr));
    ofs_.write(reinterpret_cast<const char *>(rtap), sizeof(rtap));
    ofs_.write(reinterpret_cast<const char *>(rx.frame), static_cast<std::streamsize>(rx.frame_len));
  }

  void close() {
    std::lock_guard<std::mutex> lk(mtx_);
    if (ofs_) ofs_.close();
  }

 private:
  std::mutex mtx_;
  std::ofstream ofs_;
};

void print_usage() {
  std::printf(
      "aic8800dc_poc - AIC8800DC (a69c:88de) WinUSB Gate 1-3 Verification Tool\n\n"
      "Usage:\n"
      "  aic8800dc_poc.exe <mode> [options]\n\n"
      "Modes:\n"
      "  --probe                 Boot & query chip_id, FW version, eFuse MAC, 5G flag (no TX)\n"
      "  --sniff [ch]            Gate 1: Monitor RX on 2.4G ch (default 6), count & print AWDL PSF/MIF\n"
      "  --tx-action [ch]        Gate 2A: Inject crafted AWDL Action (0xD0) frames & check TX CFM\n"
      "  --tx-data [ch]          Gate 2B: Inject unassociated AWDL QoS Data (0x88) / Data (0x08) frames\n"
      "  --ack-test [ch]         Gate 3: Monitor with custom MAC + auto_reply=1, log matching unicast RX\n\n"
      "Common options:\n"
      "  --fw-dir <path>         Firmware directory (default: fw\\aic8800DC)\n"
      "  --vid <hex>             USB VID (default: a69c)\n"
      "  --pid <hex>             USB PID (default: 88de)\n"
      "  --seconds <N>           Duration for --sniff / --ack-test (default: 20, 0=until Ctrl+C)\n"
      "  --pcap <file.pcap>      Save received frames in Wireshark radiotap pcap (--sniff / --ack-test)\n"
      "  --count <N>             Number of frames for --tx-action / --tx-data (default: 10)\n"
      "  --interval-ms <N>       Interval between TX frames in ms (default: 200)\n"
      "  --tx-path <cfm|fixed|zero>  TX status_desc_addr path (default: cfm = bit31 ring)\n"
      "  --no-cck <1|0>          Set TXU_CNTRL_MGMT_NO_CCK for 6Mbps OFDM (default: 1)\n"
      "  --qos <1|0>             Use QoS Data (0x88) vs plain Data (0x08) in --tx-data (default: 1)\n"
      "  --mac <XX:XX:..>        Source/monitor MAC (default: 02:A1:C8:80:0D:C1)\n"
      "  --da <XX:XX:..>         Dest MAC for --tx-data (default: FF:FF:FF:FF:FF:FF)\n"
      "  --auto-reply <1|0>      ME_CONFIG_MONITOR_REQ.auto_reply (default: 1 in --ack-test, 0 in --sniff)\n"
      "  --skip-boot             Skip patch/DPD/bootrom start (warm-state experiment)\n"
      "  --skip-dpd              Skip DPD calibration step\n"
      "  --verbose               Print raw A2E/E2A/TX_CFM/FW debug logs\n");
}

struct SniffStats {
  std::mutex mtx;
  uint64_t total = 0;
  uint64_t fcs_err = 0;
  uint64_t beacon = 0;
  uint64_t probe = 0;
  uint64_t awdl_psf = 0;
  uint64_t awdl_mif = 0;
  uint64_t awdl_other = 0;
  uint64_t awdl_data = 0;
  uint64_t data_other = 0;
  uint64_t unicast_to_us = 0;
  std::map<std::string, uint64_t> awdl_peers;
};

std::string resolve_default_fw_dir() {
  auto dir_exists = [](const std::string &p) -> bool {
    DWORD a = GetFileAttributesA(p.c_str());
    return (a != INVALID_FILE_ATTRIBUTES) && ((a & FILE_ATTRIBUTE_DIRECTORY) != 0);
  };
  if (dir_exists("firmware")) return "firmware";
  if (dir_exists("third_party\\aic8800dc-firmware")) return "third_party\\aic8800dc-firmware";
  char exe_path[MAX_PATH] = {};
  DWORD n = GetModuleFileNameA(nullptr, exe_path, MAX_PATH);
  if (n > 0 && n < MAX_PATH) {
    std::string dir(exe_path, n);
    size_t pos = dir.find_last_of("\\/");
    if (pos != std::string::npos) {
      dir.resize(pos);
      for (const char *rel : {"\\firmware", "\\firmware\\aic8800DC", "\\..\\..\\third_party\\aic8800dc-firmware"}) {
        std::string c = dir + rel;
        if (dir_exists(c)) return c;
      }
    }
  }
  return "firmware";
}

} // namespace

int main(int argc, char **argv) {
  SetConsoleCtrlHandler(console_ctrl_handler, TRUE);

  if (argc < 2) {
    print_usage();
    return 2;
  }

  std::string mode;
  uint8_t channel = 6u;
  AicOpenOptions open_opts{};
  bool fw_dir_explicit = false;
  int seconds = 20;
  int tx_count = 10;
  int interval_ms = 200;
  rwnx::TxPathMode tx_path = rwnx::TxPathMode::CfmRing;
  bool no_cck = true;
  bool qos_data = true;
  bool auto_reply_explicit = false;
  bool auto_reply = false;
  std::string pcap_path;
  std::array<uint8_t, 6> custom_mac = {0x02, 0xA1, 0xC8, 0x80, 0x0D, 0xC1};
  std::array<uint8_t, 6> dest_mac = rwnx::kBroadcastMac;

  auto is_number = [](const char *s) -> bool {
    if (!s || !*s) return false;
    for (const char *p = s; *p; ++p) {
      if (*p < '0' || *p > '9') return false;
    }
    return true;
  };

  for (int i = 1; i < argc; ++i) {
    const std::string a = argv[i];
    if (a == "-h" || a == "--help") {
      print_usage();
      return 0;
    } else if (a == "--probe" || a == "--sniff" || a == "--tx-action" ||
               a == "--tx-data" || a == "--ack-test" || a == "--reg-diff" || a == "--ap-ack-test") {
      mode = a;
      if (a != "--probe" && a != "--reg-diff" && i + 1 < argc && is_number(argv[i + 1])) {
        channel = static_cast<uint8_t>(std::atoi(argv[++i]));
      }
    } else if (a == "--fw-dir" && i + 1 < argc) {
      open_opts.fw_dir = argv[++i];
      fw_dir_explicit = true;
    } else if (a == "--vid" && i + 1 < argc) {
      open_opts.vid = static_cast<uint16_t>(std::strtoul(argv[++i], nullptr, 16));
    } else if (a == "--pid" && i + 1 < argc) {
      open_opts.pid = static_cast<uint16_t>(std::strtoul(argv[++i], nullptr, 16));
    } else if (a == "--instance" && i + 1 < argc) {
      open_opts.instance_id = argv[++i];
    } else if (a == "--seconds" && i + 1 < argc) {
      seconds = std::atoi(argv[++i]);
    } else if (a == "--pcap" && i + 1 < argc) {
      pcap_path = argv[++i];
    } else if (a == "--count" && i + 1 < argc) {
      tx_count = std::atoi(argv[++i]);
    } else if (a == "--interval-ms" && i + 1 < argc) {
      interval_ms = std::atoi(argv[++i]);
    } else if (a == "--tx-path" && i + 1 < argc) {
      const std::string v = argv[++i];
      if (v == "cfm") tx_path = rwnx::TxPathMode::CfmRing;
      else if (v == "fixed") tx_path = rwnx::TxPathMode::FixedRate;
      else if (v == "zero") tx_path = rwnx::TxPathMode::AutoZero;
      else {
        std::fprintf(stderr, "Invalid --tx-path '%s' (expected cfm|fixed|zero)\n", v.c_str());
        return 2;
      }
    } else if (a == "--no-cck" && i + 1 < argc) {
      no_cck = (std::atoi(argv[++i]) != 0);
    } else if (a == "--qos" && i + 1 < argc) {
      qos_data = (std::atoi(argv[++i]) != 0);
    } else if (a == "--auto-reply" && i + 1 < argc) {
      auto_reply = (std::atoi(argv[++i]) != 0);
      auto_reply_explicit = true;
    } else if (a == "--mac" && i + 1 < argc) {
      if (!parse_mac(argv[++i], custom_mac)) {
        std::fprintf(stderr, "Invalid --mac format\n");
        return 2;
      }
    } else if (a == "--da" && i + 1 < argc) {
      if (!parse_mac(argv[++i], dest_mac)) {
        std::fprintf(stderr, "Invalid --da format\n");
        return 2;
      }
    } else if (a == "--skip-boot") {
      open_opts.skip_boot = true;
    } else if (a == "--skip-dpd") {
      open_opts.skip_dpd = true;
    } else if (a == "--verbose") {
      open_opts.verbose = true;
    } else {
      std::fprintf(stderr, "Unknown argument: %s\n", a.c_str());
      print_usage();
      return 2;
    }
  }

  if (mode.empty()) {
    std::fprintf(stderr, "Please specify a mode (--probe, --sniff, --tx-action, --tx-data, --ack-test)\n");
    return 2;
  }

  if (!fw_dir_explicit) {
    open_opts.fw_dir = resolve_default_fw_dir();
  }
  if (!auto_reply_explicit) {
    auto_reply = (mode == "--ack-test");
  }

  Aic8800DcDevice dev;
  std::string err;
  if (!dev.open_and_init(open_opts, err)) {
    std::fflush(stdout);
    std::fprintf(stderr, "\n[FAIL] Bring-up failed: %s\n", err.c_str());
    return 1;
  }

  const auto &info = dev.info();
  std::printf("\n=== AIC8800DC Ready ===\n"
              "  chip_id=0x%02x (H=%d) sub_id=%u mcu_id=%u is_5g=%u\n"
              "  fw=%s | LMAC=0x%08x PHY2=0x%08x | eFuse MAC=%s\n\n",
              info.chip_id, info.is_chip_h ? 1 : 0, info.chip_sub_id, info.chip_mcu_id,
              info.is_5g_support, info.fw_version.c_str(), info.version_lmac,
              info.version_phy_2, fmt_mac(info.efuse_mac).c_str());

  if (mode == "--probe") {
    std::printf("[PASS] Probe complete.\n");
    dev.close();
    return 0;
  }

  if (mode == "--reg-diff") {
    auto dump = [&](const char *label) {
      std::printf("\n=== NXMAC DUMP [%s] ===\n", label);
      for (uint32_t off = 0x00u; off <= 0x80u; off += 4u) {
        uint32_t v = 0;
        std::string re;
        if (dev.read_reg(0x40320000u + off, v, re)) {
          if (v != 0u || off == 0x10u || off == 0x14u || off == 0x4Cu || off == 0x60u) {
            std::printf("  +0x%02x = 0x%08x\n", off, v);
          }
        }
      }
    };
    dump("0_post_start");
    uint8_t vif = 0xFFu;
    if (dev.add_if_raw(rwnx::kMmSta, custom_mac, vif, err)) {
      dump("1_mm_sta");
      dev.remove_if_raw(vif, err);
    } else {
      std::printf("add MM_STA failed: %s\n", err.c_str());
    }
    if (dev.add_if_raw(rwnx::kMmIbss, custom_mac, vif, err)) {
      dump("2_mm_ibss");
      dev.remove_if_raw(vif, err);
    } else {
      std::printf("add MM_IBSS failed: %s\n", err.c_str());
    }
    if (dev.start_monitor(channel, custom_mac, false, rwnx::kRxFilterMonitorPromisc, err)) {
      dump("3_mon_ar0_after_filter");
      if (dev.set_monitor_channel(channel, true, err)) {
        dump("4_mon_ar1_before_filter");
      }
      if (dev.set_filter_raw(rwnx::kRxFilterMonitorPromisc, err)) {
        dump("5_mon_ar1_after_filter");
      }
    } else {
      std::printf("start_monitor failed: %s\n", err.c_str());
    }
    dev.close();
    return 0;
  }

  if (mode == "--ap-ack-test") {
    if (!dev.start_monitor(channel, custom_mac, false, rwnx::kRxFilterMonitorPromisc, err)) {
      std::fprintf(stderr, "start_monitor failed: %s\n", err.c_str());
      dev.close();
      return 1;
    }
    std::mutex ap_mtx;
    std::array<uint8_t, 6> ap_bssid{};
    int best_rssi = -128;
    uint64_t bcn_cnt = 0;
    dev.set_rx_callback([&](const rwnx::ParsedRxData &rx) {
      if (!rx.frame || rx.fcs_err || rx.frame_len < 24u) return;
      if (rx.frame[0] == 0x80u) {
        std::lock_guard<std::mutex> lk(ap_mtx);
        ++bcn_cnt;
        if (rx.best_rssi() > best_rssi) {
          best_rssi = rx.best_rssi();
          std::memcpy(ap_bssid.data(), rx.frame + 16, 6);
        }
      }
    });
    std::this_thread::sleep_for(std::chrono::seconds(2));
    dev.set_rx_callback(nullptr);
    if (best_rssi == -128) {
      std::printf("No AP beacon found on ch %u (bcn=%llu)\n", channel, bcn_cnt);
      dev.close();
      return 1;
    }
    std::printf("Target AP on ch %u: BSSID=%s (%d dBm, beacons=%llu)\n",
                channel, fmt_mac(ap_bssid).c_str(), best_rssi, bcn_cnt);

    auto run_trial = [&](const char *name, const std::array<uint8_t, 6> &mac,
                         bool clear_disresp, bool set_bssid, bool set_bssid_mask, bool clear_bsstype,
                         bool clear_mac_mask) {
      if (!dev.start_monitor(channel, mac, false, rwnx::kRxFilterMonitorPromisc, err)) {
        std::printf("[%s] start_monitor failed: %s\n", name, err.c_str());
        return;
      }
      if (clear_disresp) dev.mask_write_reg(0x4032004Cu, 0x00000700u, 0u, err);
      if (clear_bsstype) dev.mask_write_reg(0x4032004Cu, 0x00000001u, 0u, err);
      if (clear_mac_mask) {
        dev.mask_write_reg(0x40320018u, 0xFFFFFFFFu, 0u, err);
        dev.mask_write_reg(0x4032001Cu, 0xFFFFFFFFu, 0u, err);
      }
      if (set_bssid) {
        const uint32_t lo = rwnx::get_u32(ap_bssid.data());
        const uint32_t hi = rwnx::get_u16(ap_bssid.data() + 4);
        dev.mask_write_reg(0x40320020u, 0xFFFFFFFFu, lo, err);
        dev.mask_write_reg(0x40320024u, 0x0000FFFFu, hi, err);
      }
      if (set_bssid_mask) {
        dev.mask_write_reg(0x40320028u, 0xFFFFFFFFu, 0xFFFFFFFFu, err);
        dev.mask_write_reg(0x4032002Cu, 0x0000FFFFu, 0x0000FFFFu, err);
      }
      uint32_t c1 = 0, blo = 0, bhi = 0, bmlo = 0, bmhi = 0, mmlo = 0, mmhi = 0;
      dev.read_reg(0x4032004Cu, c1, err);
      dev.read_reg(0x40320020u, blo, err);
      dev.read_reg(0x40320024u, bhi, err);
      dev.read_reg(0x40320028u, bmlo, err);
      dev.read_reg(0x4032002Cu, bmhi, err);
      dev.read_reg(0x40320018u, mmlo, err);
      dev.read_reg(0x4032001Cu, mmhi, err);

      std::atomic<uint64_t> auth_total{0}, auth_retry{0}, other_to_us{0};
      dev.set_rx_callback([&](const rwnx::ParsedRxData &rx) {
        if (!rx.frame || rx.fcs_err || rx.frame_len < 24u) return;
        if (std::memcmp(rx.frame + 4, mac.data(), 6) == 0) {
          if ((rx.frame[0] & 0xFCu) == 0xB0u) {
            auth_total.fetch_add(1u);
            if (rx.frame[1] & 0x08u) auth_retry.fetch_add(1u);
          } else {
            other_to_us.fetch_add(1u);
          }
        }
      });

      uint32_t tx_ok = 0, tx_ack = 0, tx_noack = 0;
      // 802.11 Open System Authentication Request (FC=0xB0, algo=0, seq=1, status=0)
      uint8_t auth[30] = {0xB0u, 0x00u};
      std::memcpy(auth + 4, ap_bssid.data(), 6);
      std::memcpy(auth + 10, mac.data(), 6);
      std::memcpy(auth + 16, ap_bssid.data(), 6);
      auth[24] = 0u; auth[25] = 0u; // Open System
      auth[26] = 1u; auth[27] = 0u; // Auth seq 1
      auth[28] = 0u; auth[29] = 0u; // Status 0
      for (uint16_t s = 1; s <= 10; ++s) {
        const uint16_t sc = static_cast<uint16_t>(s << 4);
        auth[22] = static_cast<uint8_t>(sc & 0xFFu);
        auth[23] = static_cast<uint8_t>(sc >> 8);
        auto res = dev.send_raw_frame(auth, sizeof(auth), rwnx::TxPathMode::CfmRing,
                                      rwnx::kTxuCntrlMgmt | rwnx::kTxuCntrlMgmtNoCck, 0, 200);
        if (res.usb_ok && res.cfm_received && res.cfm.tx_done()) {
          ++tx_ok;
          if (res.cfm.acknowledged()) ++tx_ack;
          else ++tx_noack;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(60));
      }
      std::this_thread::sleep_for(std::chrono::milliseconds(200));
      dev.set_rx_callback(nullptr);
      const auto rt = auth_total.load();
      const auto rr = auth_retry.load();
      std::printf("[%s] c1=0x%08x bssid=%08x/%04x bmask=%08x/%04x mmask=%08x/%04x | "
                  "tx=%u/10(ack=%u noack=%u) | auth_resp=%llu retry=%llu (%llu%%) other=%llu\n",
                  name, c1, blo, bhi & 0xFFFFu, bmlo, bmhi & 0xFFFFu, mmlo, mmhi & 0xFFFFu,
                  tx_ok, tx_ack, tx_noack, rt, rr, rt ? (rr * 100u / rt) : 0ull, other_to_us.load());
    };

    run_trial("A_default_c7e1",   {0x02, 0xA1, 0xC8, 0x80, 0x0E, 0x11}, false, false, false, false, false);
    run_trial("B_clear_700",      {0x02, 0xA1, 0xC8, 0x80, 0x0E, 0x22}, true,  false, false, false, true);
    run_trial("C_c0e1_bssid",     {0x02, 0xA1, 0xC8, 0x80, 0x0E, 0x33}, true,  true,  false, false, true);
    run_trial("D_c0e1_bmask_all", {0x02, 0xA1, 0xC8, 0x80, 0x0E, 0x44}, true,  false, true,  false, true);
    run_trial("E_c0e0_ibss_bit",  {0x02, 0xA1, 0xC8, 0x80, 0x0E, 0x55}, true,  false, false, true,  true);
    run_trial("F_c0e0_bssid",     {0x02, 0xA1, 0xC8, 0x80, 0x0E, 0x66}, true,  true,  false, true,  true);

    dev.close();
    return 0;
  }

  if (!dev.start_monitor(channel, custom_mac, auto_reply, rwnx::kRxFilterMonitorPromisc, err)) {
    std::fflush(stdout);
    std::fprintf(stderr, "\n[FAIL] start_monitor(ch=%u) failed: %s\n", channel, err.c_str());
    dev.close();
    return 1;
  }

  if (mode == "--sniff" || mode == "--ack-test") {
    PcapWriter pcap;
    if (!pcap_path.empty()) {
      if (pcap.open(pcap_path)) {
        std::printf("Writing Wireshark radiotap capture to: %s\n", pcap_path.c_str());
      } else {
        std::fprintf(stderr, "[WARN] Failed to open pcap output: %s\n", pcap_path.c_str());
      }
    }

    SniffStats stats{};
    std::atomic<bool> rx_transport_failed{false};
    dev.set_error_callback([&](const std::string &msg) {
      std::fprintf(stderr, "\n[ERROR] USB RX lost: %s\n", msg.c_str());
      rx_transport_failed.store(true);
      g_stop.store(true);
    });
    dev.set_rx_callback([&](const rwnx::ParsedRxData &rx) {
      pcap.write_frame(rx);
      const auto sum = rwnx::classify_80211_frame(rx.frame, rx.frame_len);
      bool log_awdl = false;
      bool log_unicast = false;
      {
        std::lock_guard<std::mutex> lk(stats.mtx);
        stats.total++;
        if (rx.fcs_err) stats.fcs_err++;
        switch (sum.cls) {
          case rwnx::FrameClass::Beacon: stats.beacon++; break;
          case rwnx::FrameClass::ProbeReq:
          case rwnx::FrameClass::ProbeResp: stats.probe++; break;
          case rwnx::FrameClass::AwdlPsf:
            stats.awdl_psf++;
            stats.awdl_peers[fmt_mac(sum.addr2)]++;
            log_awdl = (stats.awdl_psf <= 20u || (stats.awdl_psf % 25u) == 0u);
            break;
          case rwnx::FrameClass::AwdlMif:
            stats.awdl_mif++;
            stats.awdl_peers[fmt_mac(sum.addr2)]++;
            log_awdl = (stats.awdl_mif <= 20u || (stats.awdl_mif % 25u) == 0u);
            break;
          case rwnx::FrameClass::AwdlActionOther:
            stats.awdl_other++;
            log_awdl = true;
            break;
          case rwnx::FrameClass::AwdlData:
            stats.awdl_data++;
            log_awdl = (stats.awdl_data <= 20u);
            break;
          case rwnx::FrameClass::DataOther:
            stats.data_other++;
            break;
          default: break;
        }
        if (mode == "--ack-test" && sum.has_addr1 && sum.addr1 == custom_mac) {
          stats.unicast_to_us++;
          log_unicast = true;
        }
      }
      if (log_awdl) {
        const char *tag = (sum.cls == rwnx::FrameClass::AwdlPsf) ? "AWDL-PSF"
                        : (sum.cls == rwnx::FrameClass::AwdlMif) ? "AWDL-MIF"
                        : (sum.cls == rwnx::FrameClass::AwdlData) ? "AWDL-DATA"
                                                                  : "AWDL-ACT";
        std::printf("  [%s] sa=%s seq=%u len=%zu rssi=%d dBm freq=%u mon=%d\n",
                    tag, fmt_mac(sum.addr2).c_str(), sum.seq, rx.frame_len,
                    static_cast<int>(rx.best_rssi()), rx.prim20_freq, rx.is_monitor_vif ? 1 : 0);
      }
      if (log_unicast) {
        std::printf("  [TO-OUR-MAC] fc=0x%02x%02x sa=%s seq=%u len=%zu rssi=%d dBm (auto_reply=%d)\n",
                    sum.fc0, sum.fc1, fmt_mac(sum.addr2).c_str(), sum.seq,
                    rx.frame_len, static_cast<int>(rx.best_rssi()), auto_reply ? 1 : 0);
      }
    });

    if (mode == "--ack-test") {
      std::printf("Gate 3 ACK test listening on ch %u for DA=%s (auto_reply=%d)... Press Ctrl+C to stop.\n",
                  channel, fmt_mac(custom_mac).c_str(), auto_reply ? 1 : 0);
    } else {
      std::printf("Gate 1 Sniffing on ch %u (%u MHz) for %s... Open AirDrop on iPhone/Mac nearby.\n",
                  channel, rwnx::channel_24g_to_freq(channel),
                  seconds > 0 ? (std::to_string(seconds) + " s").c_str() : "unlimited (Ctrl+C)");
    }

    const auto t_start = std::chrono::steady_clock::now();
    int sec_tick = 0;
    while (!g_stop.load()) {
      std::this_thread::sleep_for(std::chrono::seconds(1));
      ++sec_tick;
      {
        std::lock_guard<std::mutex> lk(stats.mtx);
        std::printf("[t=%3ds] rx=%llu (bcn=%llu prb=%llu | AWDL: psf=%llu mif=%llu data=%llu | data=%llu fcs_err=%llu%s)\n",
                    sec_tick, stats.total, stats.beacon, stats.probe,
                    stats.awdl_psf, stats.awdl_mif, stats.awdl_data, stats.data_other, stats.fcs_err,
                    mode == "--ack-test"
                        ? (" | to_us=" + std::to_string(stats.unicast_to_us)).c_str()
                        : "");
      }
      if (seconds > 0) {
        auto elapsed = std::chrono::duration_cast<std::chrono::seconds>(
                           std::chrono::steady_clock::now() - t_start)
                           .count();
        if (elapsed >= seconds) break;
      }
    }

    dev.set_rx_callback(nullptr);
    dev.set_error_callback(nullptr);
    dev.close();
    pcap.close();

    {
      std::lock_guard<std::mutex> lk(stats.mtx);
      std::printf("\n=== Sniff Summary ===\n"
                  "  total_80211=%llu, beacons=%llu, awdl_psf=%llu, awdl_mif=%llu, awdl_data=%llu, fcs_err=%llu\n",
                  stats.total, stats.beacon, stats.awdl_psf, stats.awdl_mif, stats.awdl_data, stats.fcs_err);
      for (const auto &kv : stats.awdl_peers) {
        std::printf("  AWDL peer: %s (%llu frames)\n", kv.first.c_str(), kv.second);
      }
    }
    return rx_transport_failed.load() ? 1 : 0;
  }

  // Gate 2A (--tx-action) or Gate 2B (--tx-data)
  const uint16_t txu_flags = static_cast<uint16_t>(
      rwnx::kTxuCntrlMgmt | (no_cck ? rwnx::kTxuCntrlMgmtNoCck : 0u));
  const uint16_t rate_cfg = rwnx::encode_rate_config(
      rwnx::kFormatModNonHt, rwnx::kPhyChnlBw20, rwnx::kHwRate6Mbps);

  const char *path_name = (tx_path == rwnx::TxPathMode::CfmRing) ? "cfm-ring (bit31)"
                        : (tx_path == rwnx::TxPathMode::FixedRate) ? "fixed-rate (bit30)"
                                                                   : "auto-zero (0)";
  std::printf("Gate 2 TX test (%s) on ch %u: count=%d, interval=%d ms, path=%s, flags=0x%04x, SA=%s",
              mode.c_str(), channel, tx_count, interval_ms, path_name, txu_flags,
              fmt_mac(custom_mac).c_str());
  if (mode == "--tx-data") {
    std::printf(", DA=%s, fc=0x%02x", fmt_mac(dest_mac).c_str(), qos_data ? 0x88u : 0x08u);
  }
  std::printf("\nVerify over-the-air reception on a second sniffer on ch %u!\n\n", channel);

  int usb_ok_cnt = 0;
  int cfm_ok_cnt = 0;
  int done_cnt = 0;
  int ack_cnt = 0;

  for (int i = 0; i < tx_count && !g_stop.load(); ++i) {
    const uint16_t seq = static_cast<uint16_t>(100 + i); // non-zero incrementing seq
    std::vector<uint8_t> frame =
        (mode == "--tx-action")
            ? rwnx::build_test_awdl_action_frame(custom_mac, seq, static_cast<uint32_t>(i * 1000))
            : rwnx::build_test_awdl_data_frame(dest_mac, custom_mac, seq, qos_data, 0u);

    const auto r = dev.send_raw_frame(frame.data(), frame.size(), tx_path, txu_flags, rate_cfg, 2000u);
    if (r.usb_ok) ++usb_ok_cnt;
    if (r.cfm_received) {
      ++cfm_ok_cnt;
      if (r.cfm.tx_done()) ++done_cnt;
      if (r.cfm.acknowledged()) ++ack_cnt;
    }

    std::printf("  [%2d/%2d] seq=%u len=%zu usb=%s",
                i + 1, tx_count, seq, frame.size(), r.usb_ok ? "OK" : "FAIL");
    if (tx_path == rwnx::TxPathMode::CfmRing) {
      if (r.cfm_received) {
        std::printf(" cfm=0x%08x (done=%d retry=%d sw_retry=%d ack=%d) %.2f ms\n",
                    r.cfm.status, r.cfm.tx_done() ? 1 : 0, r.cfm.retry_required() ? 1 : 0,
                    r.cfm.sw_retry_required() ? 1 : 0, r.cfm.acknowledged() ? 1 : 0, r.latency_ms);
      } else {
        std::printf(" cfm=TIMEOUT (%s)\n", r.error.c_str());
      }
    } else {
      std::printf(" (no cfm requested) %.2f ms %s\n", r.latency_ms, r.error.c_str());
    }

    if (!r.usb_ok) {
      std::fprintf(stderr, "  [ABORT] USB write failed (possible firmware crash / reset): %s\n",
                   r.error.c_str());
      break;
    }
    if (i + 1 < tx_count && interval_ms > 0) {
      std::this_thread::sleep_for(std::chrono::milliseconds(interval_ms));
    }
  }

  std::printf("\n=== TX Summary ===\n"
              "  usb_ok=%d/%d, cfm_received=%d/%d, tx_done=%d, acked=%d\n"
              "  NOTE: tx_done=1 alone does NOT prove over-the-air TX; confirm on a 2nd radio!\n",
              usb_ok_cnt, tx_count, cfm_ok_cnt, tx_count, done_cnt, ack_cnt);

  dev.close();
  return (usb_ok_cnt == tx_count) ? 0 : 1;
}
