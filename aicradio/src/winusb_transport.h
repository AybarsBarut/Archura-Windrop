// SPDX-License-Identifier: GPL-2.0-only
// Native Windows WinUSB transport for AIC8800DC (no external libusb DLL needed).
#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

struct WinUsbEndpoints {
  uint8_t bulk_in = 0;
  uint16_t bulk_in_max_pkt = 512;
  uint8_t msg_in = 0;
  uint16_t msg_in_max_pkt = 512;
  uint8_t bulk_out = 0;
  uint16_t bulk_out_max_pkt = 512;
  uint8_t msg_out = 0;
  uint16_t msg_out_max_pkt = 512;
};

using RxPacketCallback = std::function<void(const uint8_t *data, size_t len, uint8_t ep)>;
using RxErrorCallback = std::function<void(uint8_t ep, uint32_t win32_err, const std::string &msg)>;

namespace aic_rx {

constexpr unsigned kMaxConsecutiveRxErrors = 10u;

struct ReadResult {
  bool ok = false;
  size_t transferred = 0;
  uint32_t error_code = 0;
  const char *stage = "WinUsb_ReadPipe";
};

bool is_fatal_usb_rx_error(uint32_t code);
std::string format_rx_error(uint8_t ep, const char *stage, uint32_t code, unsigned attempts);

// Runs the RX read/retry/error state machine used by WinUsbTransport::rx_loop and unit tests.
void run_rx_loop(uint8_t ep,
                 size_t buf_size,
                 std::atomic<bool> &running,
                 std::atomic<bool> &failed,
                 const std::function<ReadResult(uint8_t *buf, size_t cap)> &read_fn,
                 const std::function<bool(uint32_t &err_out)> &reset_pipe_fn,
                 const std::function<void(uint32_t ms)> &sleep_fn,
                 const RxPacketCallback &rx_cb,
                 const RxErrorCallback &err_cb);

} // namespace aic_rx

namespace aic_usb {

struct EnumeratedDevice {
  std::string instance_id;
  std::string service;
};

struct SelectResult {
  bool ok = false;
  size_t index = 0;
  std::string error;
};

// Selects the WinUSB device for vid:pid. When selected_instance_id is non-empty,
// binds strictly to that PnP instance (case-insensitive) and fails closed if missing
// or not on WinUSB. When empty, requires exactly one WinUSB-bound matching device
// (ignoring stock-driver siblings and failing closed if multiple WinUSB devices match).
SelectResult select_winusb_device(const std::vector<EnumeratedDevice> &devices,
                                  uint16_t vid, uint16_t pid,
                                  const std::string &selected_instance_id,
                                  bool found_cdrom_mode = false);

} // namespace aic_usb

class WinUsbTransport {
 public:
  WinUsbTransport() = default;
  ~WinUsbTransport();

  WinUsbTransport(const WinUsbTransport &) = delete;
  WinUsbTransport &operator=(const WinUsbTransport &) = delete;

  // Discovers the present USB device matching vid:pid, reads its registered
  // WinUSB DeviceInterfaceGUID(s) (works with both Zadig and custom INF),
  // opens the device, and enumerates Bulk IN/OUT endpoints.
  bool open(uint16_t vid, uint16_t pid, std::string &err,
            const std::string &selected_instance_id = {});
  void close();

  bool is_open() const { return winusb_handle_ != nullptr; }
  bool rx_failed() const { return rx_failed_.load(); }
  const WinUsbEndpoints &endpoints() const { return eps_; }
  const std::string &device_path() const { return device_path_; }
  const std::string &instance_id() const { return instance_id_; }

  // Starts background reader thread(s) for bulk_in (and msg_in if present).
  bool start_rx(RxPacketCallback cb, std::string &err, RxErrorCallback err_cb = {});
  void stop_rx();

  // Synchronous Bulk OUT writes (with ZLP enabled on pipe).
  bool write_msg(const uint8_t *data, size_t len, uint32_t timeout_ms, std::string &err);
  bool write_data(const uint8_t *data, size_t len, uint32_t timeout_ms, std::string &err);

 private:
  bool write_pipe_sync(uint8_t ep, uint16_t max_pkt, const uint8_t *data, size_t len,
                       uint32_t timeout_ms, std::string &err);
  void rx_loop(uint8_t ep, size_t buf_size);

  void *dev_handle_ = nullptr;    // HANDLE (INVALID_HANDLE_VALUE when closed)
  void *winusb_handle_ = nullptr; // WINUSB_INTERFACE_HANDLE
  WinUsbEndpoints eps_{};
  std::string device_path_;
  std::string instance_id_;

  std::mutex msg_tx_mtx_;
  std::mutex data_tx_mtx_;

  std::atomic<bool> rx_running_{false};
  std::atomic<bool> rx_failed_{false};
  RxPacketCallback rx_cb_;
  RxErrorCallback rx_err_cb_;
  std::thread bulk_in_thread_;
  std::thread msg_in_thread_;
};
