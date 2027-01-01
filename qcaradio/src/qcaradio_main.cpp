// SPDX-License-Identifier: GPL-2.0-only
/* Qualcomm WCN7850 (FastConnect 7800, PCI 17CB:1107) user-mode radio daemon
 * for windrop (\\.\pipe\winawdl-radio) and hardware bring-up CLI. */
#include "qca_aligned_dma.h"
#include "qca_board.h"
#include "qca_bringup.h"
#include "qca_bus.h"
#include "qca_mon.h"
#include "qca_regs.h"
#include "qca_serve.h"

#include "dma.h"
#include "proxy.h"

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <limits>
#include <string>
#include <thread>
#include <vector>

namespace {

std::atomic<bool> g_stop_serve{false};
qca::StdinCommandQueue g_stdin_cmds;

bool service_stdin_available() {
  const HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
  return input != nullptr && input != INVALID_HANDLE_VALUE &&
         GetFileType(input) == FILE_TYPE_PIPE;
}

std::vector<uint8_t> parse_hex_ssid(const char *s) {
  std::vector<uint8_t> out;
  while (*s) {
    if (*s == ' ') {
      ++s;
      continue;
    }
    auto is_hex = [](unsigned char c) {
      return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
    };
    if (!is_hex(static_cast<unsigned char>(s[0])) || !is_hex(static_cast<unsigned char>(s[1]))) {
      break;
    }
    const char b[3] = {s[0], s[1], 0};
    if (out.size() < 32u) out.push_back(static_cast<uint8_t>(std::strtoul(b, nullptr, 16)));
    s += 2;
  }
  return out;
}

void read_service_stdin() {
  const HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
  std::string pending;
  std::array<char, 256> bytes{};
  while (!g_stop_serve.load()) {
    DWORD available = 0;
    if (!PeekNamedPipe(input, nullptr, 0, nullptr, &available, nullptr)) break;
    if (available == 0) {
      Sleep(10);
      continue;
    }
    const DWORD requested = (std::min)(available, static_cast<DWORD>(bytes.size()));
    DWORD got = 0;
    if (!ReadFile(input, bytes.data(), requested, &got, nullptr) || got == 0) break;
    pending.append(bytes.data(), got);
    for (;;) {
      const size_t end = pending.find('\n');
      if (end == std::string::npos) break;
      std::string line = pending.substr(0, end);
      pending.erase(0, end + 1);
      if (!line.empty() && line.back() == '\r') line.pop_back();
      if (line == "quit" || line == "suspend") {
        g_stop_serve.store(true);
        return;
      }
      if (line == "rejoin") {
        g_stdin_cmds.push({qca::StdinCommand::Kind::Rejoin, {}});
      } else if (line.rfind("scan-bg", 0) == 0) {
        g_stdin_cmds.push({qca::StdinCommand::Kind::ScanBg, parse_hex_ssid(line.c_str() + 7)});
      } else if (line.rfind("scan", 0) == 0) {
        g_stdin_cmds.push({qca::StdinCommand::Kind::Scan, parse_hex_ssid(line.c_str() + 4)});
      }
    }
  }
  if (!pending.empty() && pending.back() == '\r') pending.pop_back();
  g_stop_serve.store(true);
}

int decimal_arg(const char *text) {
  if (!text || !*text) return -1;
  int value = 0;
  for (const char *p = text; *p; ++p) {
    if (*p < '0' || *p > '9') return -1;
    const int digit = *p - '0';
    if (value > ((std::numeric_limits<int>::max)() - digit) / 10) return -1;
    value = value * 10 + digit;
  }
  return value;
}

bool valid_country_code(const std::string &cc) {
  if (cc.size() != 2u) return false;
  for (char c : cc) {
    const bool upper = (c >= 'A' && c <= 'Z');
    const bool lower = (c >= 'a' && c <= 'z');
    if (!upper && !lower) return false;
  }
  return true;
}

std::filesystem::path exe_directory() {
  wchar_t path[MAX_PATH]{};
  const DWORD len = GetModuleFileNameW(nullptr, path, MAX_PATH);
  if (len == 0 || len >= MAX_PATH) return L".";
  return std::filesystem::path(path).parent_path();
}

std::string resolve_firmware_dir(const std::string &explicit_dir) {
  if (!explicit_dir.empty()) return explicit_dir;
  namespace fs = std::filesystem;
  std::error_code ec;
  const fs::path exe_dir = exe_directory();
  for (const fs::path &cand : {exe_dir / L"firmware", exe_dir / L"firmware" / L"wcn7850",
                               fs::path(L"third_party") / L"linux-firmware-wcn7850"}) {
    if (fs::exists(cand / L"amss.bin", ec) && fs::exists(cand / L"m3.bin", ec) &&
        fs::exists(cand / L"board-2.bin", ec)) {
      return cand.string();
    }
  }
  return (exe_dir / L"firmware").string();
}

BOOL WINAPI on_console_ctrl(DWORD ctrl) {
  if (ctrl == CTRL_C_EVENT || ctrl == CTRL_BREAK_EVENT || ctrl == CTRL_CLOSE_EVENT ||
      ctrl == CTRL_LOGOFF_EVENT || ctrl == CTRL_SHUTDOWN_EVENT) {
    g_stop_serve.store(true);
    return TRUE;
  }
  return FALSE;
}

void print_status() {
  std::printf("windrop-radio-qca (Stage 3 user-mode bring-up engine)\n");
  std::printf("target: Qualcomm WCN7850 / FastConnect 7800 (PCI %04X:%04X)\n",
              qca::kVendorQualcomm, qca::kDeviceWcn7850);
  std::printf("bar0 minimum: 0x%X (%u MiB), window reg: 0x%X, window start: 0x%X\n",
              qca::kMinBarBytes, qca::kMinBarBytes >> 20, qca::kWindowRegAddress,
              qca::kWindowStart);
  std::printf("firmware: ath12k/WCN7850/hw2.0/{ncm865/amss.bin, ncm865/m3.bin, board-2.bin}\n");
  std::printf("dma limits: coherent=0x%llX (4 GiB), streaming=0x%llX (64 GiB), "
              "delayed-retry threshold=%u KiB\n",
              static_cast<unsigned long long>(qca::kDma32Limit),
              static_cast<unsigned long long>(qca::kDma36Limit),
              qca::kDelayedMemChunkLimit >> 10);
  const uint64_t avail = DmaPool::available_bytes();
  std::printf("host free physical RAM: %llu MiB\n",
              static_cast<unsigned long long>(avail >> 20));
  const bool priv = enable_lock_memory_privilege();
  std::printf("SeLockMemoryPrivilege: %s\n",
              priv ? "enabled" : "unavailable (run elevated/SYSTEM for AWE DMA)");
}

int run_probe_dma() {
  using Alloc2Fn = BOOL(WINAPI *)(HANDLE, PULONG_PTR, PULONG_PTR, PMEM_EXTENDED_PARAMETER, ULONG);
  const bool priv = enable_lock_memory_privilege();
  std::printf("probe-dma: SeLockMemoryPrivilege=%s free_ram=%llu MiB large_page_min=%zu KiB\n",
              priv ? "yes" : "no",
              static_cast<unsigned long long>(DmaPool::available_bytes() >> 20),
              GetLargePageMinimum() >> 10);
  if (!priv) return 1;

  auto alloc2 = reinterpret_cast<Alloc2Fn>(
      GetProcAddress(GetModuleHandleW(L"kernelbase.dll"), "AllocateUserPhysicalPages2"));
  std::printf("probe-dma: AllocateUserPhysicalPages2=%s\n", alloc2 ? "present" : "missing");
  if (!alloc2) return 2;

  auto free_large_blocks = [](const std::vector<ULONG_PTR> &bases, size_t count) {
    if (count == 0u) return;
    std::vector<uintptr_t> expanded;
    qca::expand_large_block_pfns(reinterpret_cast<const uintptr_t *>(bases.data()), count,
                                 qca::AlignedDmaPool::kPagesPerLarge, expanded);
    size_t off = 0u;
    while (off < expanded.size()) {
      const size_t chunk = (std::min)(expanded.size() - off, size_t{65536u});
      ULONG_PTR n = chunk;
      FreeUserPhysicalPages(GetCurrentProcess(), &n,
                            reinterpret_cast<PULONG_PTR>(expanded.data() + off));
      off += chunk;
    }
  };

  /* Test 1: NONPAGED_LARGE + AddressRequirements (< 4 GiB). */
  {
    MEM_ADDRESS_REQUIREMENTS req{};
    req.LowestStartingAddress = nullptr;
    req.HighestEndingAddress = reinterpret_cast<PVOID>(0xFFFFFFFFULL);
    req.Alignment = 0;
    MEM_EXTENDED_PARAMETER params[2]{};
    params[0].Type = MemExtendedParameterAttributeFlags;
    params[0].ULong64 = MEM_EXTENDED_PARAMETER_NONPAGED_LARGE;
    params[1].Type = MemExtendedParameterAddressRequirements;
    params[1].Pointer = &req;
    std::vector<ULONG_PTR> pfns(512, 0);
    ULONG_PTR got = 8;
    const BOOL ok = alloc2(GetCurrentProcess(), &got, pfns.data(), params, 2);
    const DWORD gle = ok ? 0 : GetLastError();
    std::printf("probe-dma: [LARGE+ADDR<4G] ok=%d got=%zu gle=%lu\n", ok ? 1 : 0,
                static_cast<size_t>(got), static_cast<unsigned long>(gle));
    if (ok && got > 0) {
      for (size_t i = 0; i < got && i < 8; ++i) {
        std::printf("  pfn[%zu]=0x%llX (pa=0x%llX)\n", i,
                    static_cast<unsigned long long>(pfns[i]),
                    static_cast<unsigned long long>(pfns[i]) << 12);
      }
      free_large_blocks(pfns, static_cast<size_t>(got));
    }
  }

  /* Test 2: NONPAGED_LARGE alone — ask 1 block first to check unit, then scan. */
  {
    MEM_EXTENDED_PARAMETER p{};
    p.Type = MemExtendedParameterAttributeFlags;
    p.ULong64 = MEM_EXTENDED_PARAMETER_NONPAGED_LARGE;
    std::vector<ULONG_PTR> one(512, 0);
    ULONG_PTR got1 = 1;
    const BOOL ok1 = alloc2(GetCurrentProcess(), &got1, one.data(), &p, 1);
    std::printf("probe-dma: [LARGE unit=1] ok=%d got=%zu gle=%lu pfn0=0x%llX (pa=0x%llX)\n",
                ok1 ? 1 : 0, static_cast<size_t>(got1),
                static_cast<unsigned long>(ok1 ? 0 : GetLastError()),
                static_cast<unsigned long long>(one[0]),
                static_cast<unsigned long long>(one[0]) << 12);
    if (ok1 && got1 > 0) free_large_blocks(one, static_cast<size_t>(got1));

    /* Sweep 2 MiB blocks stopping once >= 32 low blocks found. */
    constexpr size_t kLimitPfn = (1ULL << 32) / 4096u;
    constexpr size_t kBatch = 512; /* 1 GiB in 2 MiB blocks */
    const uint64_t avail0 = DmaPool::available_bytes();
    const uint64_t reserve = qca::compute_os_reserve_bytes(avail0, true);
    const size_t max_passes =
        qca::compute_large_sweep_passes(avail0, reserve, kBatch, qca::AlignedDmaPool::kLargeBytes);
    std::vector<ULONG_PTR> low, high, batch(kBatch, 0);
    size_t passes = 0;
    while (low.size() < 32 && passes < max_passes) {
      ++passes;
      const uint64_t avail = DmaPool::available_bytes();
      if (avail != 0 && avail <= reserve) break;
      ULONG_PTR ask = kBatch;
      if (avail != 0) {
        const size_t budget = static_cast<size_t>((avail - reserve) / qca::AlignedDmaPool::kLargeBytes);
        if (budget == 0) break;
        ask = (std::min)(ask, static_cast<ULONG_PTR>(budget));
      }
      if (!alloc2(GetCurrentProcess(), &ask, batch.data(), &p, 1) || ask == 0) {
        std::printf("probe-dma: [LARGE batch] stop pass=%zu gle=%lu\n", passes,
                    static_cast<unsigned long>(GetLastError()));
        break;
      }
      for (ULONG_PTR i = 0; i < ask; ++i) {
        if (batch[i] < kLimitPfn) low.push_back(batch[i]);
        else high.push_back(batch[i]);
      }
      if (ask < kBatch) break;
    }
    std::printf("probe-dma: [LARGE sweep] passes=%zu low_2m=%zu (%zu MiB) high_2m=%zu (%zu MiB)\n",
                passes, low.size(), low.size() * 2u, high.size(), high.size() * 2u);
    for (size_t i = 0; i < low.size() && i < 12; ++i) {
      std::printf("  low[%zu]: pa=0x%llX (2M_aligned=%s)\n", i,
                  static_cast<unsigned long long>(low[i]) << 12,
                  (((static_cast<uint64_t>(low[i]) << 12) & 0x1FFFFFu) == 0u) ? "yes" : "no");
    }
    free_large_blocks(high, high.size());
    high.clear();
    if (!low.empty()) {
      /* Test mapping 1st low 2 MiB block with MEM_LARGE_PAGES vs 512 4K PFNs. */
      const size_t blk_bytes = 2u * 1024u * 1024u;
      void *v1 = VirtualAlloc(nullptr, blk_bytes, MEM_RESERVE | MEM_PHYSICAL | MEM_LARGE_PAGES,
                              PAGE_READWRITE);
      BOOL m1 = v1 ? MapUserPhysicalPages(v1, 1, low.data()) : FALSE;
      DWORD g1 = m1 ? 0 : GetLastError();
      std::printf("probe-dma: [MAP LARGE 1pfn] va=%p ok=%d gle=%lu\n", v1, m1 ? 1 : 0,
                  static_cast<unsigned long>(g1));
      if (v1) {
        if (m1) MapUserPhysicalPages(v1, 1, nullptr);
        VirtualFree(v1, 0, MEM_RELEASE);
      }
      std::vector<ULONG_PTR> expanded(512, 0);
      for (size_t k = 0; k < 512; ++k) expanded[k] = low[0] + k;
      void *v2 = VirtualAlloc(nullptr, blk_bytes, MEM_RESERVE | MEM_PHYSICAL, PAGE_READWRITE);
      BOOL m2 = v2 ? MapUserPhysicalPages(v2, 512, expanded.data()) : FALSE;
      DWORD g2 = m2 ? 0 : GetLastError();
      std::printf("probe-dma: [MAP 4K 512pfn] va=%p ok=%d gle=%lu\n", v2, m2 ? 1 : 0,
                  static_cast<unsigned long>(g2));
      if (v2) {
        if (m2) MapUserPhysicalPages(v2, 512, nullptr);
        VirtualFree(v2, 0, MEM_RELEASE);
      }
      free_large_blocks(low, low.size());
      low.clear();
    }
    std::printf("probe-dma: free_ram_after=%llu MiB\n",
                static_cast<unsigned long long>(DmaPool::available_bytes() >> 20));
  }
  return 0;
}

int run_hw_probe(bool full_bringup, const std::string &fw_dir, const std::string &instance_id,
                 bool stop_after_fw_ready, qca::AlignPolicy mem_align, bool mem_align_explicit,
                 bool skip_caldb, bool keep_bhie, bool skip_regdb, bool send_phy_cap,
                 uint32_t bdf_chunk, bool run_wmi_init, bool run_rx_probe_flag,
                 const qca::RxProbeConfig &rx_cfg, bool run_serve_flag,
                 qca::PipeDaemonConfig serve_cfg, bool run_dual_probe_flag) {
  RegProxy proxy;
  std::string err;
  if (!proxy.open(err, qca::kVendorQualcomm, qca::kDeviceWcn7850, instance_id)) {
    std::fprintf(stderr, "radio: bring-up failed: open regproxy for 17CB:1107: %s\n", err.c_str());
    return 1;
  }
  if (!qca::is_verified_board(proxy.subsystem_vendor(), proxy.subsystem())) {
    std::fprintf(stderr,
                 "radio: bring-up refused: unsupported WCN7850 board subsys=%04X:%04X "
                 "(instance=%s); automatic takeover is restricted to boards with a listed exact BDF "
                 "(%s)\n",
                 proxy.subsystem_vendor(), proxy.subsystem(), proxy.instance_id().c_str(),
                 qca::kVerifiedBoardList);
    return 1;
  }
  qca::RegProxyBus bus(proxy);
  uint32_t hw_ver = 0, bhi_off = 0;
  if (!bus.probe_identity(hw_ver, bhi_off, err)) {
    std::fprintf(stderr, "radio: bring-up failed: probe_identity: %s\n", err.c_str());
    return 2;
  }
  std::printf("radio: checkpoint 1 (bus): instance=%s bar_len=0x%X subsys=%04X:%04X bhi_off=0x%X "
              "soc_hw_version=0x%08X (major=%u minor=%u)\n",
              proxy.instance_id().c_str(), proxy.bar_len(), proxy.subsystem_vendor(),
              proxy.subsystem(), bhi_off, hw_ver, (hw_ver >> 8) & 0xFu, (hw_ver >> 4) & 0xFu);
  if (!bus.arm_close_ops()) {
    std::fprintf(stderr, "radio: bring-up failed: arm_close_ops\n");
    return 3;
  }
  if (!full_bringup) {
    std::printf("radio: checkpoint 2 (close-ops armed): read-only probe complete.\n");
    return 0;
  }

  qca::FirmwareBundle fw;
  if (!qca::load_firmware_bundle(fw_dir, fw, err)) {
    std::fprintf(stderr, "radio: bring-up failed: load firmware (%s): %s\n", fw_dir.c_str(),
                 err.c_str());
    return 4;
  }

  qca::AlignedDmaPool pool;
  /* Collect lockable pages strictly below 4 GiB with exact PFN alignment matching
   * (zero +60 KiB padding waste) so all 512 KiB 64 KiB-aligned runs are usable.
   * 2M-large path caps itself to 64 MiB; 4K fallback caps to 512 MiB and
   * run_pipe_daemon trims all unused pages down to ~30 MiB once bring-up finishes. */
  if (!pool.init(131072u, 4096u, qca::kDma32Limit, err)) {
    std::fprintf(stderr, "radio: bring-up failed: AlignedDmaPool init: %s\n", err.c_str());
    return 5;
  }
  const auto st = pool.stats();
  std::printf("radio: dma pool (<4 GiB, %s): locked=%zu pages (%zu MiB) longest_run=%zu pages "
              "(%zu KiB) top=[%zuK,%zuK,%zuK,%zuK] 512k_4k=%zu 512k_64k=%zu 512k_512k=%zu 256k_64k=%zu 64k=%zu\n",
              st.backed_by_large_pages ? "2M-large" : "4K-scan",
              st.pages_locked, (st.pages_locked * 4u) / 1024u, st.longest_run_pages,
              st.longest_run_pages * 4u, st.top_runs_pages[0] * 4u, st.top_runs_pages[1] * 4u,
              st.top_runs_pages[2] * 4u, st.top_runs_pages[3] * 4u,
              st.runs_512k_4k_aligned, st.runs_512k_64k_aligned,
              st.runs_512k_512k_aligned, st.runs_256k_64k_aligned, st.runs_64k_aligned);
  qca::BringupConfig cfg;
  cfg.subven = proxy.subsystem_vendor();
  cfg.subdev = proxy.subsystem();
  cfg.mem_align = mem_align;
  cfg.mem_align_explicit = mem_align_explicit;
  cfg.skip_caldb = skip_caldb;
  cfg.keep_bhie = keep_bhie;
  cfg.skip_regdb = skip_regdb;
  cfg.send_phy_cap = send_phy_cap;
  cfg.bdf_chunk = bdf_chunk;
  cfg.stop_after_fw_ready = stop_after_fw_ready;
  cfg.run_wmi_init = run_wmi_init || run_rx_probe_flag || run_serve_flag || run_dual_probe_flag;
  auto stdout_log = [](const std::string &line) {
    std::printf("%s\n", line.c_str());
    std::fflush(stdout);
  };
  std::thread stdin_thread;
  if (run_dual_probe_flag) {
    cfg.post_ready = [&](qca::PostReadyContext &pr, std::string &post_err) -> bool {
      return qca::run_dual_vdev_probe(pr, serve_cfg.channel, post_err, stdout_log);
    };
  } else if (run_serve_flag) {
    g_stop_serve.store(false);
    serve_cfg.stdin_cmds = &g_stdin_cmds;
    SetConsoleCtrlHandler(on_console_ctrl, TRUE);
    if (service_stdin_available()) {
      stdin_thread = std::thread(read_service_stdin);
    }
    cfg.post_ready = [&](qca::PostReadyContext &pr, std::string &post_err) -> bool {
      return qca::run_pipe_daemon(pr, serve_cfg, g_stop_serve, post_err, stdout_log);
    };
  } else if (run_rx_probe_flag) {
    cfg.post_ready = [&](qca::PostReadyContext &pr, std::string &post_err) -> bool {
      qca::RxProbeStats stats{};
      return qca::run_rx_probe(pr, rx_cfg, stats, post_err, stdout_log);
    };
  }

  const auto res = qca::run_stage3_bringup(bus, pool, pool, fw, cfg, stdout_log);
  g_stop_serve.store(true);
  if (stdin_thread.joinable()) stdin_thread.join();
  /* Return WCN7850 cleanly to PBL (PCIE_SOC_GLOBAL_RESET pulsed & deasserted) before closing
   * regproxy so Qualcomm qcwlan can start cleanly after hand-back without wedging. */
  const auto reset_rep = qca::sw_reset_power_on(bus, 2000u);
  if (reset_rep.ok) {
    bus.disarm_close_ops();
  }
  if (!res.ok) {
    std::fprintf(stderr, "radio: bring-up failed: stage %d: %s\n",
                 static_cast<int>(res.stage), res.error.c_str());
    std::fflush(stderr);
    return 6;
  }
  std::printf("radio: stage3 complete: chip_id=%u board_id=%u regdb=%s bdf=%s "
              "delayed_retry=%s htt_ep=%u wmi_ep=%u credits=%u wmi_ready=%s htt=%u.%u\n",
              res.chip_id, res.board_id, res.regdb_name.c_str(), res.bdf_name.c_str(),
              res.delayed_mem_retry_used ? "yes" : "no", res.htt_ep, res.wmi_ep, res.htc_credits,
              res.wmi_ready ? "yes" : "no", res.htt_major, res.htt_minor);
  std::fflush(stdout);
  return 0;
}

} // namespace

int main(int argc, char **argv) {
  bool want_status = false;
  bool want_probe_dma = false;
  bool want_probe = false;
  bool want_bringup = false;
  bool allow_hw = false;
  bool stop_fw_ready = false;
  bool skip_caldb = false;
  bool keep_bhie = false;
  bool skip_regdb = false;
  bool send_phy_cap = false;
  bool run_wmi_init = false;
  bool run_rx_probe_flag = false;
  bool run_serve_flag = false;
  bool run_dual_probe_flag = false;
  qca::RxProbeConfig rx_cfg;
  qca::PipeDaemonConfig serve_cfg;
  uint32_t bdf_chunk = 0;
  qca::AlignPolicy mem_align = qca::AlignPolicy::Align64K;
  bool mem_align_explicit = false;
  std::string fw_dir;
  std::string instance_id;
  int start_idx = 1;
  bool service_daemon_mode = false;
  int width_arg = 80;

  /* Windrop service launch grammar:
   *   windrop-radio-qca <channel> [--width 20|40|80] [--country XX] [--fw-dir DIR]
   * Runs the verified high-speed WCN7850 STA+TDLS+DP-TX+VHT80+WMM+RX-ADDBA profile. */
  if (argc >= 2 && argv[1][0] != '-') {
    const int ch = decimal_arg(argv[1]);
    if (ch <= 0 || ch > 165 || qca::channel_to_freq_mhz(static_cast<uint16_t>(ch)) == 0u) {
      std::fprintf(stderr, "windrop-radio-qca: invalid initial channel: %s\n", argv[1]);
      return 2;
    }
    service_daemon_mode = true;
    want_bringup = true;
    allow_hw = true;
    keep_bhie = true;
    run_serve_flag = true;
    run_wmi_init = true;
    serve_cfg.channel = static_cast<uint16_t>(ch);
    serve_cfg.vdev_sta_tdls = true;
    serve_cfg.dp_tx = true;
    serve_cfg.dp_encrypt_open = true;
    serve_cfg.dp_wmm_aggr = true;
    serve_cfg.dp_rx_addba = true;
    serve_cfg.mgmt_rate_mbps = 54u;
    serve_cfg.data_inflight = 16u;
    width_arg = (ch <= 14) ? 20 : 80;
    start_idx = 2;
  }

  for (int i = start_idx; i < argc; ++i) {
    if (std::strcmp(argv[i], "--width") == 0 && i + 1 < argc) {
      const int w = decimal_arg(argv[++i]);
      if (w != 20 && w != 40 && w != 80) {
        std::fprintf(stderr, "windrop-radio-qca: invalid --width: %s\n", argv[i]);
        return 2;
      }
      width_arg = w;
    } else if (std::strcmp(argv[i], "--country") == 0 && i + 1 < argc) {
      std::string cc = argv[++i];
      if (!valid_country_code(cc)) {
        std::fprintf(stderr, "windrop-radio-qca: invalid --country: %s\n", cc.c_str());
        return 2;
      }
      for (char &c : cc) {
        if (c >= 'a' && c <= 'z') c = static_cast<char>(c - 'a' + 'A');
      }
      serve_cfg.country = std::move(cc);
    } else if (std::strcmp(argv[i], "--status") == 0) {
      want_status = true;
    } else if (std::strcmp(argv[i], "--probe-dma") == 0) {
      want_probe_dma = true;
    } else if (std::strcmp(argv[i], "--probe-hw") == 0) {
      want_probe = true;
    } else if (std::strcmp(argv[i], "--bringup") == 0) {
      want_bringup = true;
    } else if (std::strcmp(argv[i], "--allow-hw-probe") == 0) {
      allow_hw = true;
    } else if (std::strcmp(argv[i], "--stop-after-fw-ready") == 0) {
      stop_fw_ready = true;
    } else if (std::strcmp(argv[i], "--skip-caldb") == 0) {
      skip_caldb = true;
    } else if (std::strcmp(argv[i], "--keep-bhie") == 0) {
      keep_bhie = true;
    } else if (std::strcmp(argv[i], "--skip-regdb") == 0) {
      skip_regdb = true;
    } else if (std::strcmp(argv[i], "--phy-cap") == 0) {
      send_phy_cap = true;
    } else if (std::strcmp(argv[i], "--wmi-init") == 0) {
      run_wmi_init = true;
    } else if (std::strcmp(argv[i], "--rx-probe") == 0) {
      run_rx_probe_flag = true;
      run_wmi_init = true;
    } else if (std::strcmp(argv[i], "--serve") == 0) {
      run_serve_flag = true;
      run_wmi_init = true;
    } else if (std::strcmp(argv[i], "--dual-vdev-probe") == 0) {
      run_dual_probe_flag = true;
      run_wmi_init = true;
      want_bringup = true;
      keep_bhie = true;
    } else if (std::strcmp(argv[i], "--sta-config") == 0 && i + 1 < argc) {
      serve_cfg.sta_config_path = argv[++i];
    } else if ((std::strcmp(argv[i], "--tap") == 0 || std::strcmp(argv[i], "--mac") == 0 ||
                std::strcmp(argv[i], "--pipe") == 0 || std::strcmp(argv[i], "--profile") == 0) &&
               i + 1 < argc) {
      ++i; /* accepted for compatibility with WinDropService */
    } else if (std::strcmp(argv[i], "--he80") == 0 || std::strcmp(argv[i], "--verbose") == 0) {
      /* accepted for compatibility with WinDropService */
    } else if (std::strcmp(argv[i], "--serve-seconds") == 0 && i + 1 < argc) {
      serve_cfg.run_seconds = static_cast<uint32_t>(std::strtoul(argv[++i], nullptr, 10));
    } else if (std::strcmp(argv[i], "--tx-params") == 0) {
      serve_cfg.tx_params_data = true;
    } else if (std::strcmp(argv[i], "--no-tx-retry") == 0) {
      serve_cfg.sw_retry_data = false;
    } else if (std::strcmp(argv[i], "--mgmt-rate") == 0 && i + 1 < argc) {
      serve_cfg.mgmt_rate_mbps = static_cast<uint32_t>(std::strtoul(argv[++i], nullptr, 10));
    } else if (std::strcmp(argv[i], "--data-inflight") == 0 && i + 1 < argc) {
      serve_cfg.data_inflight = static_cast<uint32_t>(std::strtoul(argv[++i], nullptr, 10));
    } else if (std::strcmp(argv[i], "--dp-tx") == 0) {
      serve_cfg.dp_tx = true;
    } else if (std::strcmp(argv[i], "--dp-raw") == 0) {
      serve_cfg.dp_raw = true;
    } else if (std::strcmp(argv[i], "--dp-encrypt-open") == 0) {
      serve_cfg.dp_encrypt_open = true;
    } else if (std::strcmp(argv[i], "--dp-11a") == 0) {
      serve_cfg.dp_11a = true;
    } else if (std::strcmp(argv[i], "--dp-qos") == 0) {
      serve_cfg.dp_qos = true;
    } else if (std::strcmp(argv[i], "--dp-addba") == 0) {
      serve_cfg.dp_addba = true;
    } else if (std::strcmp(argv[i], "--dp-host-addba") == 0) {
      serve_cfg.dp_host_addba = true;
    } else if (std::strcmp(argv[i], "--dp-ba-mode") == 0) {
      serve_cfg.dp_ba_mode = true;
    } else if (std::strcmp(argv[i], "--dp-vht80") == 0) {
      serve_cfg.dp_vht80 = true;
    } else if (std::strcmp(argv[i], "--dp-wmm-aggr") == 0) {
      serve_cfg.dp_wmm_aggr = true;
    } else if (std::strcmp(argv[i], "--dp-rx-addba") == 0) {
      serve_cfg.dp_rx_addba = true;
    } else if (std::strcmp(argv[i], "--vdev-ibss") == 0) {
      serve_cfg.vdev_ibss = true;
    } else if (std::strcmp(argv[i], "--vdev-sta-tdls") == 0) {
      serve_cfg.vdev_sta_tdls = true;
    } else if (std::strcmp(argv[i], "--vdev-ndi") == 0) {
      serve_cfg.vdev_ndi = true;
    } else if (std::strcmp(argv[i], "--stop-file") == 0 && i + 1 < argc) {
      serve_cfg.stop_file = argv[++i];
    } else if (std::strcmp(argv[i], "--pipe-name") == 0 && i + 1 < argc) {
      serve_cfg.pipe_name = argv[++i];
    } else if (std::strcmp(argv[i], "--channel") == 0 && i + 1 < argc) {
      const uint16_t ch = static_cast<uint16_t>(std::strtoul(argv[++i], nullptr, 10));
      rx_cfg.channel = ch;
      serve_cfg.channel = ch;
    } else if (std::strcmp(argv[i], "--seconds") == 0 && i + 1 < argc) {
      rx_cfg.seconds = static_cast<uint32_t>(std::strtoul(argv[++i], nullptr, 10));
    } else if (std::strcmp(argv[i], "--vdev-type") == 0 && i + 1 < argc) {
      const char *vt = argv[++i];
      if (std::strcmp(vt, "monitor") == 0) rx_cfg.vdev_type = qca::MonVdevType::Monitor;
      else if (std::strcmp(vt, "ap") == 0) rx_cfg.vdev_type = qca::MonVdevType::Ap;
      else if (std::strcmp(vt, "sta") == 0) rx_cfg.vdev_type = qca::MonVdevType::Sta;
      else { std::fprintf(stderr, "invalid --vdev-type: %s\n", vt); return 2; }
    } else if (std::strcmp(argv[i], "--fp-only") == 0) {
      rx_cfg.fp_only = true;
    } else if (std::strcmp(argv[i], "--no-dbs") == 0) {
      rx_cfg.send_hw_mode_dbs = false;
    } else if (std::strcmp(argv[i], "--no-promisc") == 0) {
      rx_cfg.enable_promisc = false;
    } else if (std::strcmp(argv[i], "--no-mnt-filter") == 0) {
      rx_cfg.enable_mnt_filter = false;
    } else if (std::strcmp(argv[i], "--bcn-tmpl") == 0) {
      rx_cfg.send_bcn_tmpl = true;
    } else if (std::strcmp(argv[i], "--no-vif-offload") == 0) {
      rx_cfg.send_vif_offload = false;
    } else if (std::strcmp(argv[i], "--scan-probe") == 0) {
      rx_cfg.scan_probe = true;
    } else if (std::strcmp(argv[i], "--tx-test-awdl") == 0) {
      rx_cfg.tx_test_awdl = true;
    } else if (std::strcmp(argv[i], "--bdf-chunk") == 0 && i + 1 < argc) {
      bdf_chunk = static_cast<uint32_t>(std::strtoul(argv[++i], nullptr, 10));
    } else if (std::strcmp(argv[i], "--mem-align") == 0 && i + 1 < argc) {
      const char *m = argv[++i];
      if (std::strcmp(m, "auto") == 0) mem_align = qca::AlignPolicy::AlignAuto;
      else if (std::strcmp(m, "4k") == 0) mem_align = qca::AlignPolicy::Align4K;
      else if (std::strcmp(m, "64k") == 0) mem_align = qca::AlignPolicy::Align64K;
      else if (std::strcmp(m, "pow2") == 0) mem_align = qca::AlignPolicy::AlignPow2;
      else { std::fprintf(stderr, "invalid --mem-align: %s\n", m); return 2; }
      mem_align_explicit = true;
    } else if (std::strcmp(argv[i], "--instance") == 0 && i + 1 < argc) {
      instance_id = argv[++i];
      if (instance_id.empty()) {
        std::fprintf(stderr, "windrop-radio-qca: invalid empty --instance\n");
        return 2;
      }
    } else if (std::strcmp(argv[i], "--fw-dir") == 0 && i + 1 < argc) {
      fw_dir = argv[++i];
    } else if (std::strcmp(argv[i], "--help") == 0 || std::strcmp(argv[i], "-h") == 0) {
      std::printf("Usage: windrop-radio-qca <channel> [--width 20|40|80] [--country XX] "
                  "[--instance <pnp_instance_id>] [--fw-dir <dir>]\n"
                  "       windrop-radio-qca [--status] [--probe-dma] [--probe-hw|--bringup "
                  "--allow-hw-probe [--instance <pnp_instance_id>] [--fw-dir <dir>] "
                  "[--stop-after-fw-ready] [--mem-align auto|4k|64k|pow2] [--skip-caldb]]\n");
      return 0;
    } else {
      std::fprintf(stderr, "unknown option: %s\n", argv[i]);
      return 2;
    }
  }

  if (service_daemon_mode) {
    serve_cfg.width_mhz = static_cast<uint16_t>(serve_cfg.channel <= 14u ? 20 : width_arg);
    serve_cfg.dp_vht80 = (width_arg >= 80);
  }
  const std::string resolved_fw_dir = resolve_firmware_dir(fw_dir);

  if (want_probe_dma) {
    return run_probe_dma();
  }

  if (want_probe || want_bringup) {
    if (!allow_hw) {
      std::fprintf(stderr, "refusing hardware access without explicit --allow-hw-probe\n");
      return 2;
    }
    return run_hw_probe(want_bringup, resolved_fw_dir, instance_id, stop_fw_ready, mem_align,
                        mem_align_explicit, skip_caldb, keep_bhie, skip_regdb, send_phy_cap,
                        bdf_chunk, run_wmi_init, run_rx_probe_flag, rx_cfg, run_serve_flag,
                        serve_cfg, run_dual_probe_flag);
  }

  if (want_status || argc == 1) {
    print_status();
    return 0;
  }
  return 0;
}
