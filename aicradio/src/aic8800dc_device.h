// SPDX-License-Identifier: GPL-2.0-only
// User-mode AIC8800DC / AIC8800DW (a69c:88de) bring-up, monitor RX, and raw TX.
#pragma once

#include <array>
#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <deque>
#include <functional>
#include <mutex>
#include <string>
#include <vector>

#include "rwnx_proto.h"
#include "winusb_transport.h"

struct AicDeviceInfo {
  uint8_t chip_id = 0;
  uint8_t chip_sub_id = 0;
  uint8_t chip_mcu_id = 0;
  bool is_chip_h = false;
  uint8_t is_5g_support = 0;
  uint8_t vendor_info = 0;
  std::string fw_version;
  uint32_t version_lmac = 0;
  uint32_t version_machw_1 = 0;
  uint32_t version_phy_1 = 0;
  uint32_t version_phy_2 = 0;
  uint32_t features = 0;
  std::array<uint8_t, 6> efuse_mac{};
  uint8_t monitor_vif_idx = 0xFFu;
  uint8_t monitor_chan_idx = 0xFFu;
  uint16_t monitor_freq_mhz = 0;
};

struct AicOpenOptions {
  uint16_t vid = rwnx::kVidAic;
  uint16_t pid = rwnx::kPidAic8800DcWifiOnly;
  std::string instance_id;
  std::string fw_dir = "fw\\aic8800DC";
  bool skip_boot = false; // If true, skip ROM patch/DPD/bootrom start (warm-state test)
  bool skip_dpd = false;  // If true, skip DPD calibration even if misc_ram invalid
  bool verbose = false;
};

struct AicTxResult {
  bool usb_ok = false;
  bool cfm_received = false;
  rwnx::ParsedDataCfm cfm{};
  double latency_ms = 0.0;
  std::string error;
};

using MonitorRxCallback = std::function<void(const rwnx::ParsedRxData &rx)>;
using DeviceErrorCallback = std::function<void(const std::string &msg)>;

class Aic8800DcDevice {
 public:
  Aic8800DcDevice() = default;
  ~Aic8800DcDevice();

  Aic8800DcDevice(const Aic8800DcDevice &) = delete;
  Aic8800DcDevice &operator=(const Aic8800DcDevice &) = delete;

  // Steps [1/8]..[7/8]: opens WinUSB, boots ROM patch/DPD/RF, resets & starts MAC.
  bool open_and_init(const AicOpenOptions &opts, std::string &err);

  // Step [8/8]: adds MM_MONITOR VIF with `mac`, tunes channel, sets auto_reply & RX filter.
  bool start_monitor(uint8_t channel, const std::array<uint8_t, 6> &mac,
                     bool auto_reply, uint32_t rx_filter, std::string &err);

  // Updates monitor channel & auto_reply on an active monitor VIF.
  bool set_monitor_channel(uint8_t channel, bool auto_reply, std::string &err);

  void set_rx_callback(MonitorRxCallback cb);
  void set_error_callback(DeviceErrorCallback cb);
  bool transport_failed() const { return transport_failed_.load(); }

  // Transmits one raw 802.11 frame (no radiotap, no FCS) over the monitor VIF.
  // When mode == CfmRing, waits up to `cfm_timeout_ms` for USB_TYPE_CFG_DATA_CFM.
  AicTxResult send_raw_frame(const uint8_t *frame, size_t len,
                             rwnx::TxPathMode mode,
                             uint16_t txu_flags,
                             uint16_t rate_config,
                             uint32_t cfm_timeout_ms = 2000u);

  // Cleanly removes monitor VIF (if created), stops RX threads, closes WinUSB.
  void close();

  bool read_reg(uint32_t addr, uint32_t &val, std::string &err) { return dbg_mem_read(addr, val, err); }
  bool write_reg(uint32_t addr, uint32_t val, std::string &err) { return dbg_mem_write(addr, val, err); }
  bool mask_write_reg(uint32_t addr, uint32_t mask, uint32_t val, std::string &err) {
    return dbg_mem_mask_write(addr, mask, val, err);
  }
  bool add_if_raw(uint8_t vif_type, const std::array<uint8_t, 6> &mac, uint8_t &vif_idx, std::string &err);
  bool remove_if_raw(uint8_t vif_idx, std::string &err);
  bool set_filter_raw(uint32_t rx_filter, std::string &err);

  const AicDeviceInfo &info() const { return info_; }
  const WinUsbEndpoints &endpoints() const { return usb_.endpoints(); }
  uint64_t total_rx_usb_pkts() const { return rx_usb_pkts_.load(); }
  uint64_t total_rx_data_pkts() const { return rx_data_pkts_.load(); }
  uint64_t total_tx_cfm_pkts() const { return tx_cfm_pkts_.load(); }

 private:
  void on_usb_rx(const uint8_t *buf, size_t len, uint8_t ep);
  void on_usb_error(uint8_t ep, uint32_t win32_err, const std::string &msg);

  bool send_cmd_wait_cfm(uint16_t req_id, uint16_t dest_id,
                         const uint8_t *param, uint16_t param_len,
                         uint16_t expect_cfm_id,
                         std::vector<uint8_t> *out_cfm_param,
                         uint32_t timeout_ms, std::string &err);

  // Low-level DBG memory helpers
  bool dbg_mem_read(uint32_t addr, uint32_t &val, std::string &err);
  bool dbg_mem_write(uint32_t addr, uint32_t val, std::string &err);
  bool dbg_mem_mask_write(uint32_t addr, uint32_t mask, uint32_t val, std::string &err);
  bool dbg_mem_block_write(uint32_t addr, const uint8_t *data, uint32_t len, std::string &err);
  bool dbg_start_app(uint32_t boot_addr, uint32_t boot_type, std::string &err);
  bool upload_bin_file(uint32_t target_addr, const std::string &filename, std::string &err);

  // Init sub-stages
  bool stage_usb_and_sys_config(std::string &err);
  bool stage_patch_load_and_config(std::string &err);
  bool stage_dpd_calib(std::string &err);
  bool stage_boot_and_rf(std::string &err);
  bool stage_mac_stack_init(std::string &err);

  WinUsbTransport usb_;
  AicOpenOptions opts_{};
  AicDeviceInfo info_{};
  bool stack_started_ = false;

  // Pending command synchronization (one command in flight at a time, matching rwnx_cmds)
  std::mutex cmd_op_mtx_;
  std::mutex cfm_mtx_;
  std::condition_variable cfm_cv_;
  bool waiting_cfm_ = false;
  uint16_t expected_cfm_id_ = 0;
  bool got_cfm_ = false;
  std::vector<uint8_t> cfm_payload_;

  // TX confirmation ring waiter
  std::mutex tx_cfm_mtx_;
  std::condition_variable tx_cfm_cv_;
  std::deque<rwnx::ParsedDataCfm> tx_cfm_queue_;
  std::atomic<uint32_t> tx_ring_idx_{0};

  // Monitor RX & fatal transport error callbacks
  std::mutex rx_cb_mtx_;
  MonitorRxCallback rx_cb_;
  DeviceErrorCallback err_cb_;

  std::atomic<bool> transport_failed_{false};
  std::string transport_error_; // guarded by cfm_mtx_

  std::atomic<uint64_t> rx_usb_pkts_{0};
  std::atomic<uint64_t> rx_data_pkts_{0};
  std::atomic<uint64_t> tx_cfm_pkts_{0};
};
