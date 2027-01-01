// SPDX-License-Identifier: GPL-2.0-only
// Offline unit tests for AIC8800DC wire protocol framing, RX parsing,
// TX hostdesc bit31/bit30 encoding, and AWDL Action/Data frame codecs.
#include <array>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "aic8800dc_tables.h"
#include "rwnx_proto.h"
#include "winusb_transport.h"

namespace {

int g_failures = 0;

void check(bool cond, const char *msg) {
  if (!cond) {
    std::fprintf(stderr, "[FAIL] %s\n", msg);
    ++g_failures;
  } else {
    std::printf("[PASS] %s\n", msg);
  }
}

void test_usb_cmd_framing() {
  uint8_t param[4] = {};
  rwnx::put_u32(param, 0x40500000u);
  auto pkt = rwnx::build_usb_cmd_packet(rwnx::kDbgMemReadReq, rwnx::kTaskDbg,
                                        rwnx::kDrvTaskId, param, 4u);
  check(pkt.size() == 20u, "A2E DBG_MEM_READ_REQ total wire size == 20");
  // lmac_len = 8 + 4 = 12; usb_len_field = 12 + 4 = 16
  check(rwnx::get_u16(&pkt[0]) == 16u, "A2E usb_len_field == 16");
  check(pkt[2] == 0x11u && pkt[3] == 0x00u, "A2E type == 0x11, rsvd == 0x00");
  check(rwnx::get_u32(&pkt[4]) == 0u, "A2E dummy word == 0");
  check(rwnx::get_u16(&pkt[8]) == 0x0400u, "A2E msg.id == DBG_MEM_READ_REQ (0x0400)");
  check(rwnx::get_u16(&pkt[10]) == 1u, "A2E msg.dest_id == TASK_DBG (1)");
  check(rwnx::get_u16(&pkt[12]) == 100u, "A2E msg.src_id == DRV_TASK_ID (100)");
  check(rwnx::get_u16(&pkt[14]) == 4u, "A2E msg.param_len == 4");
  check(rwnx::get_u32(&pkt[16]) == 0x40500000u, "A2E param payload == 0x40500000");

  std::vector<uint8_t> max_param(rwnx::kMaxUsbCmdParamLen, 0x5Au);
  auto max_pkt = rwnx::build_usb_cmd_packet(rwnx::kDbgMemBlockWriteReq, rwnx::kTaskDbg,
                                            rwnx::kDrvTaskId, max_param.data(),
                                            static_cast<uint16_t>(max_param.size()));
  check(!max_pkt.empty() && rwnx::get_u16(&max_pkt[0]) == rwnx::kMaxUsbLenField,
        "A2E accepts exact 12-bit boundary param_len (4083 -> usb_len=0x0FFF)");
  std::vector<uint8_t> over_param(rwnx::kMaxUsbCmdParamLen + 1u, 0x5Au);
  auto over_pkt = rwnx::build_usb_cmd_packet(rwnx::kDbgMemBlockWriteReq, rwnx::kTaskDbg,
                                             rwnx::kDrvTaskId, over_param.data(),
                                             static_cast<uint16_t>(over_param.size()));
  check(over_pkt.empty(), "A2E rejects param_len exceeding 12-bit framing limit");
  check(rwnx::build_usb_cmd_packet(rwnx::kDbgMemReadReq, rwnx::kTaskDbg,
                                   rwnx::kDrvTaskId, nullptr, 4u).empty(),
        "A2E rejects null param with non-zero param_len");
}

void test_usb_rx_cmd_rsp_and_tx_cfm() {
  // Simulate E2A DBG_MEM_READ_CFM (pattern 0xADDEDE2A at offset 12, param at offset 16)
  std::vector<uint8_t> rsp(24u, 0u);
  rwnx::put_u16(&rsp[0], 20u);
  rsp[2] = 0x11u;
  rwnx::put_u16(&rsp[4], rwnx::kDbgMemReadCfm);
  rwnx::put_u16(&rsp[10], 8u);
  rwnx::put_u32(&rsp[12], rwnx::kIpcMsgE2aValidPattern);
  rwnx::put_u32(&rsp[16], 0x40500000u);
  rwnx::put_u32(&rsp[20], 0x00C31234u);

  auto p = rwnx::parse_usb_rx_packet(rsp.data(), rsp.size());
  check(p.kind == rwnx::UsbRxKind::CmdRsp, "E2A parsed as CmdRsp");
  check(p.cmd_rsp.id == rwnx::kDbgMemReadCfm, "E2A id == DBG_MEM_READ_CFM");
  check(p.cmd_rsp.pattern == rwnx::kIpcMsgE2aValidPattern, "E2A valid pattern 0xADDEDE2A");
  check(p.cmd_rsp.param_len == 8u && rwnx::get_u32(&p.cmd_rsp.param[4]) == 0x00C31234u,
        "E2A memdata decoded at offset 16+4");

  // Simulate USB_TYPE_CFG_DATA_CFM (0x12)
  uint8_t cfm[12] = {};
  rwnx::put_u16(&cfm[0], 8u);
  cfm[2] = 0x12u;
  rwnx::put_u32(&cfm[4], 0x00000009u); // tx_done (1) | acked (8)
  rwnx::put_u32(&cfm[8], 42u);         // used_idx = 42
  auto pc = rwnx::parse_usb_rx_packet(cfm, sizeof(cfm));
  check(pc.kind == rwnx::UsbRxKind::DataCfm, "DataCfm parsed");
  check(pc.data_cfm.tx_done() && pc.data_cfm.acknowledged() && !pc.data_cfm.retry_required(),
        "DataCfm bit flags (0x9 -> done=1, ack=1)");
  check(pc.data_cfm.used_idx == 42u, "DataCfm used_idx == 42");
}

void test_usb_raw_tx_and_awdl_frames() {
  const std::array<uint8_t, 6> sa = {0x02, 0xA1, 0xC8, 0x80, 0x0D, 0xC1};
  auto act = rwnx::build_test_awdl_action_frame(sa, 123u, 9999u);
  auto sum_act = rwnx::classify_80211_frame(act.data(), act.size());
  check(sum_act.cls == rwnx::FrameClass::AwdlPsf, "Crafted AWDL Action classifies as AwdlPsf");
  check(sum_act.seq == 123u && sum_act.addr2 == sa && sum_act.addr3 == rwnx::kAwdlBssid,
        "Crafted AWDL Action seq/SA/BSSID match");

  // Wrap into USB TX with bit31 confirmation ring
  auto tx_cfm = rwnx::build_usb_raw_tx_packet(
      act.data(), act.size(), /*vif_idx=*/0u, rwnx::TxPathMode::CfmRing,
      /*ring_idx=*/7u, /*rate_cfg=*/0u, rwnx::kTxuCntrlMgmt | rwnx::kTxuCntrlMgmtNoCck);
  check((tx_cfm.size() % 4u) == 0u, "USB TX buffer is 4-byte aligned");
  check(rwnx::get_u16(&tx_cfm[0]) == tx_cfm.size(), "USB TX header length matches aligned size");
  check(tx_cfm[2] == 0x01u, "USB TX header type == 0x01");
  check(rwnx::get_u16(&tx_cfm[4]) == act.size(), "hostdesc.packet_len == frame_len");
  check(rwnx::get_u32(&tx_cfm[8]) == (0x80000000u | 7u), "hostdesc.status_desc_addr uses bit31 | ring_idx");
  check(tx_cfm[26] == rwnx::kHwqVo && tx_cfm[27] == 0xFFu && tx_cfm[28] == 0u && tx_cfm[29] == 0xFFu,
        "hostdesc ac=VO(3), tid=0xFF, vif_idx=0, staid=0xFF");
  check(rwnx::get_u16(&tx_cfm[30]) == (rwnx::kTxuCntrlMgmt | rwnx::kTxuCntrlMgmtNoCck),
        "hostdesc.flags == TXU_CNTRL_MGMT | TXU_CNTRL_MGMT_NO_CCK");
  check(std::memcmp(&tx_cfm[32], act.data(), act.size()) == 0,
        "Raw 802.11 payload starts at byte offset 32");

  // Also test FixedRate mode (bit30) + QoS Data frame
  const uint16_t rate_6m = rwnx::encode_rate_config(rwnx::kFormatModNonHt, rwnx::kPhyChnlBw20, rwnx::kHwRate6Mbps);
  check(rate_6m == 0x0004u, "6Mbps OFDM 20MHz rate_config == 0x0004");

  auto dat = rwnx::build_test_awdl_data_frame(rwnx::kBroadcastMac, sa, 456u, true, 0u);
  auto sum_dat = rwnx::classify_80211_frame(dat.data(), dat.size());
  check(sum_dat.cls == rwnx::FrameClass::AwdlData && sum_dat.fc0 == 0x88u && sum_dat.seq == 456u,
        "Crafted AWDL QoS Data classifies as AwdlData (FC=0x88)");

  auto tx_fix = rwnx::build_usb_raw_tx_packet(
      dat.data(), dat.size(), 1u, rwnx::TxPathMode::FixedRate, 0u, rate_6m, rwnx::kTxuCntrlMgmt);
  check(rwnx::get_u32(&tx_fix[8]) == (0x40000000u | 0x0004u),
        "FixedRate mode sets status_desc_addr = (1<<30) | rate_config");

  std::vector<uint8_t> max_frame(rwnx::kMaxUsbRawTxFrameLen, 0xA5u);
  auto tx_max = rwnx::build_usb_raw_tx_packet(
      max_frame.data(), max_frame.size(), 0u, rwnx::TxPathMode::CfmRing, 1u, 0u, rwnx::kTxuCntrlMgmt);
  check(!tx_max.empty() && tx_max.size() == 0x0FFCu && rwnx::get_u16(&tx_max[0]) == 0x0FFCu,
        "USB TX accepts exact 12-bit aligned max frame_len (4060 -> 0x0FFC)");
  std::vector<uint8_t> over_frame(rwnx::kMaxUsbRawTxFrameLen + 1u, 0xA5u);
  check(rwnx::build_usb_raw_tx_packet(over_frame.data(), over_frame.size(), 0u,
                                      rwnx::TxPathMode::CfmRing, 1u, 0u, rwnx::kTxuCntrlMgmt).empty(),
        "USB TX rejects frame_len exceeding 12-bit length field");
  check(rwnx::build_usb_raw_tx_packet(dat.data(), 0u, 0u,
                                      rwnx::TxPathMode::CfmRing, 1u, 0u, rwnx::kTxuCntrlMgmt).empty(),
        "USB TX rejects empty frame");
  check(rwnx::build_usb_raw_tx_packet(nullptr, 24u, 0u,
                                      rwnx::TxPathMode::CfmRing, 1u, 0u, rwnx::kTxuCntrlMgmt).empty(),
        "USB TX rejects null frame pointer");
}

void test_usb_rx_60b_monitor_frame() {
  const std::array<uint8_t, 6> peer = {0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF};
  auto awdl = rwnx::build_test_awdl_action_frame(peer, 777u, 12345u);
  awdl[30] = 0x03u; // MIF subtype

  std::vector<uint8_t> rx(rwnx::kRxHwHdrLen + awdl.size(), 0u);
  rwnx::put_u16(&rx[0], static_cast<uint16_t>(awdl.size())); // hwvect.len
  rx[2] = 0x00u;                                             // USB_TYPE_DATA
  rx[17] = static_cast<uint8_t>(static_cast<int8_t>(-48));   // rssi1 = -48 dBm
  rwnx::put_u32(&rx[36], (1u << 13));                        // frm_successful_rx=1, fcs_err=0
  rx[40] = rwnx::kPhyBand2G4;
  rwnx::put_u16(&rx[42], 2437u);                             // ch 6
  rwnx::put_u32(&rx[48], (1u << 7) | (0u << 8));             // is_monitor_vif=1, vif_idx=0
  std::memcpy(&rx[rwnx::kRxHwHdrLen], awdl.data(), awdl.size());

  auto p = rwnx::parse_usb_rx_packet(rx.data(), rx.size());
  check(p.kind == rwnx::UsbRxKind::Data, "60B RX packet parsed as UsbRxKind::Data");
  check(p.data.is_monitor_vif && p.data.prim20_freq == 2437u && p.data.best_rssi() == -48 && !p.data.fcs_err,
        "60B RX header metadata (mon=1, freq=2437, rssi1 fallback=-48, fcs_err=0)");
  rx[14] = static_cast<uint8_t>(static_cast<int8_t>(-53)); // 11ax modem populates rssi_leg at offset 14
  rx[17] = 0u;
  auto p_ax = rwnx::parse_usb_rx_packet(rx.data(), rx.size());
  check(p_ax.data.best_rssi() == -53, "11ax modem rssi_leg (offset 14) preferred by best_rssi()");
  auto sum = rwnx::classify_80211_frame(p.data.frame, p.data.frame_len);
  check(sum.cls == rwnx::FrameClass::AwdlMif && sum.addr2 == peer && sum.seq == 777u,
        "802.11 payload at offset 60 decoded as AwdlMif from peer");
}

void test_hardware_tables_sanity() {
  check(sizeof(aic8800dc_tables::ldpc_cfg_ram) > 512u, "ldpc_cfg_ram extracted (>512B)");
  check(sizeof(aic8800dc_tables::agc_cfg_ram) > 512u, "agc_cfg_ram extracted (>512B)");
  check(sizeof(aic8800dc_tables::txgain_map) == 96u * 4u, "txgain_map == 384 bytes");
  check(sizeof(aic8800dc_tables::wifi_txgain_table_24g_8800dcdw) == 128u, "txgain_24g == 128 bytes");
  check(sizeof(aic8800dc_tables::wifi_rxgain_table_24g_20m_8800dcdw) == 256u, "rxgain_20m == 256 bytes");
  check(rwnx::channel_24g_to_freq(6u) == 2437u, "channel 6 -> 2437 MHz");
}

void test_rx_error_handling_and_disconnects() {
  constexpr uint32_t kErrGenFailure = 31u;          // ERROR_GEN_FAILURE
  constexpr uint32_t kErrDeviceNotConnected = 1167u; // ERROR_DEVICE_NOT_CONNECTED
  constexpr uint32_t kErrIoDevice = 1117u;          // ERROR_IO_DEVICE

  // 1. Immediate WinUsb_ReadPipe ERROR_GEN_FAILURE terminates immediately without pipe resets.
  {
    std::atomic<bool> running{true};
    std::atomic<bool> failed{false};
    int read_calls = 0;
    int reset_calls = 0;
    int sleep_calls = 0;
    int err_calls = 0;
    uint32_t reported_err = 0;
    std::string reported_msg;

    aic_rx::run_rx_loop(
        0x81u, 64u, running, failed,
        [&](uint8_t *, size_t) -> aic_rx::ReadResult {
          ++read_calls;
          return {false, 0u, kErrGenFailure, "WinUsb_ReadPipe"};
        },
        [&](uint32_t &) {
          ++reset_calls;
          return true;
        },
        [&](uint32_t) { ++sleep_calls; },
        nullptr,
        [&](uint8_t ep, uint32_t ec, const std::string &msg) {
          ++err_calls;
          reported_err = ec;
          reported_msg = msg;
          check(ep == 0x81u, "Immediate ERROR_GEN_FAILURE reports matching endpoint 0x81");
        });

    check(read_calls == 1 && reset_calls == 0 && sleep_calls == 0,
          "Immediate ERROR_GEN_FAILURE stops on first read without resetting pipe");
    check(failed.load() && err_calls == 1 && reported_err == kErrGenFailure &&
              reported_msg.find("WinUsb_ReadPipe") != std::string::npos,
          "Immediate ERROR_GEN_FAILURE surfaces terminal RX error once");
  }

  // 2. Overlapped WinUsb_GetOverlappedResult ERROR_GEN_FAILURE is handled identically.
  {
    std::atomic<bool> running{true};
    std::atomic<bool> failed{false};
    int read_calls = 0;
    int reset_calls = 0;
    int err_calls = 0;
    std::string reported_msg;

    aic_rx::run_rx_loop(
        0x82u, 64u, running, failed,
        [&](uint8_t *, size_t) -> aic_rx::ReadResult {
          ++read_calls;
          return {false, 0u, kErrGenFailure, "WinUsb_GetOverlappedResult"};
        },
        [&](uint32_t &) {
          ++reset_calls;
          return true;
        },
        [](uint32_t) {},
        nullptr,
        [&](uint8_t, uint32_t ec, const std::string &msg) {
          ++err_calls;
          reported_msg = msg;
          check(ec == kErrGenFailure, "Overlapped ERROR_GEN_FAILURE preserves error code");
        });

    check(read_calls == 1 && reset_calls == 0 && failed.load() && err_calls == 1 &&
              reported_msg.find("WinUsb_GetOverlappedResult") != std::string::npos,
          "Overlapped ERROR_GEN_FAILURE terminates consistently on first error");
  }

  // 3. Persistent transient pipe errors stop after kMaxConsecutiveRxErrors and notify daemon.
  {
    std::atomic<bool> running{true};
    std::atomic<bool> failed{false};
    unsigned read_calls = 0;
    unsigned reset_calls = 0;
    unsigned sleep_calls = 0;
    int err_calls = 0;
    std::string reported_msg;

    aic_rx::run_rx_loop(
        0x81u, 64u, running, failed,
        [&](uint8_t *, size_t) -> aic_rx::ReadResult {
          ++read_calls;
          return {false, 0u, kErrIoDevice, "WinUsb_ReadPipe"};
        },
        [&](uint32_t &) {
          ++reset_calls;
          return true;
        },
        [&](uint32_t) { ++sleep_calls; },
        nullptr,
        [&](uint8_t, uint32_t ec, const std::string &msg) {
          ++err_calls;
          reported_msg = msg;
          check(ec == kErrIoDevice, "Bounded retry cap reports last transient error code");
        });

    check(read_calls == aic_rx::kMaxConsecutiveRxErrors &&
              reset_calls == aic_rx::kMaxConsecutiveRxErrors - 1u &&
              sleep_calls == aic_rx::kMaxConsecutiveRxErrors - 1u,
          "Persistent transient pipe errors stop at kMaxConsecutiveRxErrors");
    check(failed.load() && err_calls == 1 &&
              reported_msg.find("10 consecutive errors") != std::string::npos,
          "Persistent transient pipe errors notify upper layer once");
  }

  // 4. Fatal error during WinUsb_ResetPipe terminates immediately.
  {
    std::atomic<bool> running{true};
    std::atomic<bool> failed{false};
    int read_calls = 0;
    int err_calls = 0;
    uint32_t reported_err = 0;
    std::string reported_msg;

    aic_rx::run_rx_loop(
        0x81u, 64u, running, failed,
        [&](uint8_t *, size_t) -> aic_rx::ReadResult {
          ++read_calls;
          return {false, 0u, kErrIoDevice, "WinUsb_ReadPipe"};
        },
        [&](uint32_t &err_out) {
          err_out = kErrDeviceNotConnected;
          return false;
        },
        [](uint32_t) {},
        nullptr,
        [&](uint8_t, uint32_t ec, const std::string &msg) {
          ++err_calls;
          reported_err = ec;
          reported_msg = msg;
        });

    check(read_calls == 1 && failed.load() && err_calls == 1 &&
              reported_err == kErrDeviceNotConnected &&
              reported_msg.find("WinUsb_ResetPipe") != std::string::npos,
          "Fatal WinUsb_ResetPipe error terminates immediately and surfaces error");
  }

  // 5. Transient errors followed by a good packet reset the error streak and exit cleanly on stop.
  {
    std::atomic<bool> running{true};
    std::atomic<bool> failed{false};
    int step = 0;
    int pkts = 0;
    int err_calls = 0;

    aic_rx::run_rx_loop(
        0x81u, 64u, running, failed,
        [&](uint8_t *buf, size_t) -> aic_rx::ReadResult {
          ++step;
          if (step <= 2 || (step >= 4 && step <= 5)) {
            return {false, 0u, kErrIoDevice, "WinUsb_ReadPipe"};
          }
          if (step == 3) {
            buf[0] = 0xAAu;
            return {true, 1u, 0u, "WinUsb_ReadPipe"};
          }
          running.store(false);
          return {false, 0u, 995u, "WinUsb_ReadPipe"};
        },
        [](uint32_t &) { return true; },
        [](uint32_t) {},
        [&](const uint8_t *, size_t len, uint8_t) {
          if (len == 1u) ++pkts;
        },
        [&](uint8_t, uint32_t, const std::string &) { ++err_calls; });

    check(pkts == 1 && !failed.load() && err_calls == 0,
          "Successful read resets transient error streak and clean stop emits no error");
  }
}

void test_stop_capture_with_callback_in_flight() {
  // Mirrors probe_main.cpp shutdown: clear callback -> stop & join RX -> close pcap -> lock stats.
  std::atomic<bool> running{true};
  std::atomic<bool> failed{false};

  std::mutex cb_mtx;
  RxPacketCallback active_cb;

  std::mutex stats_mtx;
  uint64_t captured_packets = 0u;

  std::atomic<bool> pcap_closed{false};
  std::atomic<uint64_t> pcap_writes{0u};
  std::atomic<uint64_t> pcap_writes_after_close{0u};

  std::mutex sync_mtx;
  std::condition_variable sync_cv;
  bool cb_in_flight = false;
  bool main_entered_shutdown = false;

  active_cb = [&](const uint8_t *, size_t, uint8_t) {
    {
      std::lock_guard<std::mutex> lk(sync_mtx);
      cb_in_flight = true;
    }
    sync_cv.notify_one();

    // Hold the callback in flight until the main thread begins shutdown (clear cb + stop_rx).
    {
      std::unique_lock<std::mutex> lk(sync_mtx);
      sync_cv.wait_for(lk, std::chrono::seconds(2), [&]() { return main_entered_shutdown; });
    }

    // Exercise both capture file write and stats.mtx acquisition while shutdown is in progress.
    if (pcap_closed.load()) {
      pcap_writes_after_close.fetch_add(1u);
    } else {
      pcap_writes.fetch_add(1u);
    }
    {
      std::lock_guard<std::mutex> lk(stats_mtx);
      ++captured_packets;
    }
  };

  auto dispatch_cb = [&](const uint8_t *data, size_t len, uint8_t ep) {
    RxPacketCallback copy;
    {
      std::lock_guard<std::mutex> lk(cb_mtx);
      copy = active_cb;
    }
    if (copy) copy(data, len, ep);
  };

  std::thread rx_thread([&]() {
    aic_rx::run_rx_loop(
        0x81u, 64u, running, failed,
        [&](uint8_t *buf, size_t) -> aic_rx::ReadResult {
          if (!running.load()) return {false, 0u, 995u, "WinUsb_ReadPipe"};
          buf[0] = 0x55u;
          return {true, 1u, 0u, "WinUsb_ReadPipe"};
        },
        [](uint32_t &) { return true; },
        [](uint32_t) {},
        dispatch_cb,
        nullptr);
  });

  // Wait until RX callback is definitely in flight.
  bool saw_in_flight = false;
  {
    std::unique_lock<std::mutex> lk(sync_mtx);
    saw_in_flight = sync_cv.wait_for(lk, std::chrono::seconds(2), [&]() { return cb_in_flight; });
  }
  check(saw_in_flight, "Capture shutdown test observed RX callback in flight");

  // Exact probe_main.cpp shutdown order: clear callback, stop & join RX, close pcap, then lock stats.
  {
    std::lock_guard<std::mutex> lk(cb_mtx);
    active_cb = nullptr;
  }
  running.store(false);
  {
    std::lock_guard<std::mutex> lk(sync_mtx);
    main_entered_shutdown = true;
  }
  sync_cv.notify_all();

  rx_thread.join();
  pcap_closed.store(true);

  uint64_t final_count = 0u;
  {
    std::lock_guard<std::mutex> lk(stats_mtx);
    final_count = captured_packets;
  }

  check(!failed.load() && final_count >= 1u && pcap_writes.load() >= 1u &&
            pcap_writes_after_close.load() == 0u,
        "Stopping capture with callback in flight joins cleanly with zero deadlock and zero post-close writes");
}

void test_winusb_device_selection() {
  using aic_usb::EnumeratedDevice;
  using aic_usb::select_winusb_device;
  constexpr uint16_t kVid = rwnx::kVidAic;
  constexpr uint16_t kPid = rwnx::kPidAic8800DcWifiOnly;

  const EnumeratedDevice stock{R"(USB\VID_A69C&PID_88DE\00000001)", "aicusbwifi"};
  const EnumeratedDevice winusb_a{R"(USB\VID_A69C&PID_88DE\00000002)", "WinUSB"};
  const EnumeratedDevice winusb_b{R"(USB\VID_A69C&PID_88DE\00000003)", "WinUSB"};

  // 1. Two identical VID/PID adapters (one stock, one WinUSB) in both enumeration orders.
  for (const auto &order : std::vector<std::vector<EnumeratedDevice>>{{stock, winusb_a}, {winusb_a, stock}}) {
    const auto auto_sel = select_winusb_device(order, kVid, kPid, "");
    check(auto_sel.ok && order[auto_sel.index].instance_id == winusb_a.instance_id,
          "Auto selection picks the sole WinUSB 88DE regardless of stock-driver enumeration order");

    const auto by_inst = select_winusb_device(order, kVid, kPid, R"(usb\vid_a69c&pid_88de\00000002)");
    check(by_inst.ok && order[by_inst.index].instance_id == winusb_a.instance_id,
          "Explicit --instance selects the matching WinUSB 88DE case-insensitively in both orders");

    const auto wrong_drv = select_winusb_device(order, kVid, kPid, stock.instance_id);
    check(!wrong_drv.ok && wrong_drv.error.find("aicusbwifi") != std::string::npos,
          "Selecting the stock-driver 88DE fails closed without falling back to the WinUSB sibling");
  }

  // 2. Two identical VID/PID adapters both on WinUSB in both enumeration orders.
  for (const auto &order : std::vector<std::vector<EnumeratedDevice>>{{winusb_a, winusb_b}, {winusb_b, winusb_a}}) {
    const auto ambig = select_winusb_device(order, kVid, kPid, "");
    check(!ambig.ok && ambig.error.find("Multiple WinUSB") != std::string::npos,
          "Two WinUSB 88DE adapters without --instance fail closed as ambiguous");

    const auto sel_a = select_winusb_device(order, kVid, kPid, winusb_a.instance_id);
    const auto sel_b = select_winusb_device(order, kVid, kPid, winusb_b.instance_id);
    check(sel_a.ok && order[sel_a.index].instance_id == winusb_a.instance_id &&
              sel_b.ok && order[sel_b.index].instance_id == winusb_b.instance_id,
          "Two WinUSB 88DE adapters bind to the exact requested --instance in both orders");
  }

  // 3. Selected instance missing while another WinUSB 88DE is present must fail closed.
  {
    const auto missing = select_winusb_device({winusb_a}, kVid, kPid, R"(USB\VID_A69C&PID_88DE\99999999)");
    check(!missing.ok && missing.error.find("99999999") != std::string::npos,
          "Missing selected --instance fails closed even when another WinUSB 88DE exists");
  }

  // 4. Stock-only and absent/CD-ROM cases return clear errors.
  {
    const auto stock_only = select_winusb_device({stock}, kVid, kPid, "");
    check(!stock_only.ok && stock_only.error.find("aicusbwifi") != std::string::npos,
          "Single stock-driver 88DE reports the bound service name");
    const auto cdrom = select_winusb_device({}, kVid, kPid, "", true);
    check(!cdrom.ok && cdrom.error.find("CD-ROM") != std::string::npos,
          "Absent 88DE with AIC CD-ROM present surfaces the eject hint");
  }
}

void test_firmware_dir(const std::filesystem::path &fw_dir) {
  constexpr const char *kFiles[3] = {
      "fmacfw_patch_8800dc_u02.bin",
      "fmacfw_patch_tbl_8800dc_u02.bin",
      "fmacfw_calib_8800dc_u02.bin",
  };
  for (const char *name : kFiles) {
    const auto full = fw_dir / name;
    std::ifstream ifs(full, std::ios::binary | std::ios::ate);
    const bool open_ok = static_cast<bool>(ifs);
    const auto sz = open_ok ? static_cast<std::streamoff>(ifs.tellg()) : std::streamoff(0);
    const std::string label = std::string("firmware file present & non-empty: ") + name;
    check(open_ok && sz > 0, label.c_str());
    if (open_ok && std::strcmp(name, "fmacfw_patch_tbl_8800dc_u02.bin") == 0) {
      check(sz >= 128 && (sz % 4) == 0, "patch table >= 128 bytes and 4-byte aligned");
    }
  }
}

} // namespace

int main(int argc, char **argv) {
  test_usb_cmd_framing();
  test_usb_rx_cmd_rsp_and_tx_cfm();
  test_usb_raw_tx_and_awdl_frames();
  test_usb_rx_60b_monitor_frame();
  test_hardware_tables_sanity();
  test_rx_error_handling_and_disconnects();
  test_stop_capture_with_callback_in_flight();
  test_winusb_device_selection();

  for (int i = 1; i + 1 < argc; ++i) {
    if (std::strcmp(argv[i], "--fw-dir") == 0) {
      test_firmware_dir(argv[i + 1]);
      ++i;
    }
  }

  if (g_failures > 0) {
    std::fprintf(stderr, "\nSelf-test FAILED (%d failures)\n", g_failures);
    return 1;
  }
  std::printf("\nAll AIC8800DC offline self-tests PASSED.\n");
  return 0;
}
