// SPDX-License-Identifier: GPL-2.0-only
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif

#include "winusb_transport.h"

#include <windows.h>
#include <objbase.h>
#include <initguid.h>
#include <cfgmgr32.h>
#include <setupapi.h>
#include <usbiodef.h>
#include <winusb.h>

#include <algorithm>
#include <cstdio>
#include <cwctype>
#include <sstream>

namespace {

std::string wide_to_utf8(const std::wstring &w) {
  if (w.empty()) return {};
  int n = WideCharToMultiByte(CP_UTF8, 0, w.c_str(), static_cast<int>(w.size()),
                              nullptr, 0, nullptr, nullptr);
  if (n <= 0) return {};
  std::string out(static_cast<size_t>(n), '\0');
  WideCharToMultiByte(CP_UTF8, 0, w.c_str(), static_cast<int>(w.size()),
                      out.data(), n, nullptr, nullptr);
  return out;
}

std::wstring to_upper(std::wstring s) {
  for (wchar_t &c : s) c = static_cast<wchar_t>(std::towupper(c));
  return s;
}

std::string to_upper_ascii(std::string s) {
  for (char &c : s) {
    const unsigned char uc = static_cast<unsigned char>(c);
    if (uc >= 'a' && uc <= 'z') c = static_cast<char>(uc - ('a' - 'A'));
  }
  return s;
}

bool instance_matches_vid_pid(const std::string &inst_upper, const std::string &prefix) {
  if (inst_upper.size() <= prefix.size()) return false;
  if (inst_upper.compare(0, prefix.size(), prefix) != 0) return false;
  const char next = inst_upper[prefix.size()];
  return next == '\\' || next == '&';
}

std::string win32_err_str(DWORD code) {
  char buf[256] = {};
  DWORD n = FormatMessageA(FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
                           nullptr, code, 0, buf, sizeof(buf) - 1, nullptr);
  while (n > 0 && (buf[n - 1] == '\r' || buf[n - 1] == '\n' || buf[n - 1] == ' ')) {
    buf[--n] = '\0';
  }
  std::ostringstream oss;
  oss << "Win32 error " << code << " (0x" << std::hex << code << std::dec << ")";
  if (n > 0) oss << ": " << buf;
  return oss.str();
}

bool parse_guid_w(const std::wstring &s, GUID &out) {
  return SUCCEEDED(CLSIDFromString(s.c_str(), &out));
}

std::vector<GUID> read_device_interface_guids(HDEVINFO devs, SP_DEVINFO_DATA &dev_info) {
  std::vector<GUID> guids;
  HKEY hk = SetupDiOpenDevRegKey(devs, &dev_info, DICS_FLAG_GLOBAL, 0, DIREG_DEV, KEY_READ);
  if (hk == INVALID_HANDLE_VALUE) return guids;

  auto try_val = [&](const wchar_t *name) {
    DWORD type = 0, cb = 0;
    if (RegQueryValueExW(hk, name, nullptr, &type, nullptr, &cb) != ERROR_SUCCESS || cb == 0) {
      return;
    }
    std::vector<wchar_t> buf(cb / sizeof(wchar_t) + 2, L'\0');
    if (RegQueryValueExW(hk, name, nullptr, &type,
                         reinterpret_cast<BYTE *>(buf.data()), &cb) != ERROR_SUCCESS) {
      return;
    }
    if (type == REG_MULTI_SZ) {
      const wchar_t *p = buf.data();
      while (*p) {
        GUID g{};
        if (parse_guid_w(p, g)) guids.push_back(g);
        p += wcslen(p) + 1;
      }
    } else if (type == REG_SZ) {
      GUID g{};
      if (parse_guid_w(buf.data(), g)) guids.push_back(g);
    }
  };

  try_val(L"DeviceInterfaceGUIDs");
  try_val(L"DeviceInterfaceGUID");
  RegCloseKey(hk);
  return guids;
}

std::wstring get_dev_reg_prop_str(HDEVINFO devs, SP_DEVINFO_DATA &dev_info, DWORD prop) {
  DWORD type = 0, cb = 0;
  SetupDiGetDeviceRegistryPropertyW(devs, &dev_info, prop, &type, nullptr, 0, &cb);
  if (cb == 0) return {};
  std::vector<wchar_t> buf(cb / sizeof(wchar_t) + 2, L'\0');
  if (!SetupDiGetDeviceRegistryPropertyW(devs, &dev_info, prop, &type,
                                         reinterpret_cast<BYTE *>(buf.data()), cb, nullptr)) {
    return {};
  }
  return std::wstring(buf.data());
}

std::wstring find_interface_path_for_instance(const GUID &guid, const std::wstring &want_instance_upper) {
  HDEVINFO if_devs = SetupDiGetClassDevsW(&guid, nullptr, nullptr,
                                          DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
  if (if_devs == INVALID_HANDLE_VALUE) return {};

  std::wstring found;
  SP_DEVICE_INTERFACE_DATA if_data{};
  if_data.cbSize = sizeof(if_data);
  for (DWORD idx = 0; SetupDiEnumDeviceInterfaces(if_devs, nullptr, &guid, idx, &if_data); ++idx) {
    DWORD req = 0;
    SetupDiGetDeviceInterfaceDetailW(if_devs, &if_data, nullptr, 0, &req, nullptr);
    if (req == 0) continue;

    std::vector<uint8_t> detail_buf(req, 0);
    auto *detail = reinterpret_cast<SP_DEVICE_INTERFACE_DETAIL_DATA_W *>(detail_buf.data());
    detail->cbSize = sizeof(SP_DEVICE_INTERFACE_DETAIL_DATA_W);

    SP_DEVINFO_DATA dev_info{};
    dev_info.cbSize = sizeof(dev_info);
    if (!SetupDiGetDeviceInterfaceDetailW(if_devs, &if_data, detail, req, nullptr, &dev_info)) {
      continue;
    }

    wchar_t inst_id[MAX_DEVICE_ID_LEN] = {};
    if (CM_Get_Device_IDW(dev_info.DevInst, inst_id, MAX_DEVICE_ID_LEN, 0) == CR_SUCCESS) {
      if (to_upper(inst_id) == want_instance_upper) {
        found = detail->DevicePath;
        break;
      }
    }
  }
  SetupDiDestroyDeviceInfoList(if_devs);
  return found;
}

} // namespace

namespace aic_usb {

SelectResult select_winusb_device(const std::vector<EnumeratedDevice> &devices,
                                  uint16_t vid, uint16_t pid,
                                  const std::string &selected_instance_id,
                                  bool found_cdrom_mode) {
  char prefix_buf[64] = {};
  std::snprintf(prefix_buf, sizeof(prefix_buf), "USB\\VID_%04X&PID_%04X", vid, pid);
  const std::string target_prefix(prefix_buf);

  std::vector<size_t> matching;
  for (size_t i = 0; i < devices.size(); ++i) {
    if (instance_matches_vid_pid(to_upper_ascii(devices[i].instance_id), target_prefix)) {
      matching.push_back(i);
    }
  }

  if (!selected_instance_id.empty()) {
    const std::string want_upper = to_upper_ascii(selected_instance_id);
    for (size_t idx : matching) {
      if (to_upper_ascii(devices[idx].instance_id) == want_upper) {
        if (to_upper_ascii(devices[idx].service) != "WINUSB") {
          std::ostringstream oss;
          oss << "Selected AIC8800DC instance '" << devices[idx].instance_id
              << "' is currently bound to service '" << devices[idx].service
              << "', NOT 'WinUSB'. Bind WinUSB to the selected adapter first.";
          return {false, 0, oss.str()};
        }
        return {true, idx, {}};
      }
    }
    std::ostringstream oss;
    oss << "Selected USB device instance '" << selected_instance_id << "' (" << std::hex << vid
        << ":" << pid << std::dec << ") not found.";
    if (found_cdrom_mode) {
      oss << " Found AIC virtual CD-ROM (A69C:5721/5722): eject the virtual drive first so it switches to Wi-Fi mode.";
    }
    return {false, 0, oss.str()};
  }

  if (matching.empty()) {
    std::ostringstream oss;
    oss << "USB device " << std::hex << vid << ":" << pid << std::dec << " not found.";
    if (found_cdrom_mode) {
      oss << " Found AIC virtual CD-ROM (A69C:5721/5722): eject the virtual drive first so it switches to Wi-Fi mode.";
    }
    return {false, 0, oss.str()};
  }

  std::vector<size_t> winusb_matches;
  for (size_t idx : matching) {
    if (to_upper_ascii(devices[idx].service) == "WINUSB") {
      winusb_matches.push_back(idx);
    }
  }

  if (winusb_matches.empty()) {
    std::ostringstream oss;
    oss << "AIC8800DC is currently bound to service '" << devices[matching[0]].service
        << "', NOT 'WinUSB'. "
        << "Bind WinUSB first (e.g. via Zadig -> select Ugreen USB WiFi / AIC8800DC -> WinUSB), "
        << "and run restore-vendor.ps1 afterwards to return to aicusbwifi.";
    return {false, 0, oss.str()};
  }

  if (winusb_matches.size() > 1u) {
    std::ostringstream oss;
    oss << "Multiple WinUSB devices match " << std::hex << vid << ":" << pid << std::dec << " (";
    for (size_t k = 0; k < winusb_matches.size(); ++k) {
      if (k > 0u) oss << ", ";
      oss << devices[winusb_matches[k]].instance_id;
    }
    oss << "); pass --instance <pnp_instance_id> to select one.";
    return {false, 0, oss.str()};
  }

  return {true, winusb_matches[0], {}};
}

} // namespace aic_usb

WinUsbTransport::~WinUsbTransport() { close(); }

bool WinUsbTransport::open(uint16_t vid, uint16_t pid, std::string &err,
                           const std::string &selected_instance_id) {
  close();

  char prefix_buf[64] = {};
  std::snprintf(prefix_buf, sizeof(prefix_buf), "USB\\VID_%04X&PID_%04X", vid, pid);
  const std::string target_prefix(prefix_buf);

  HDEVINFO devs = SetupDiGetClassDevsW(nullptr, L"USB", nullptr, DIGCF_ALLCLASSES | DIGCF_PRESENT);
  if (devs == INVALID_HANDLE_VALUE) {
    err = "SetupDiGetClassDevsW(USB) failed: " + win32_err_str(GetLastError());
    return false;
  }

  std::vector<aic_usb::EnumeratedDevice> candidates;
  std::vector<std::wstring> candidate_insts;
  std::vector<std::vector<GUID>> candidate_guids_list;
  bool found_cdrom_mode = false;

  SP_DEVINFO_DATA dev_info{};
  dev_info.cbSize = sizeof(dev_info);
  for (DWORD idx = 0; SetupDiEnumDeviceInfo(devs, idx, &dev_info); ++idx) {
    wchar_t inst_buf[MAX_DEVICE_ID_LEN] = {};
    if (CM_Get_Device_IDW(dev_info.DevInst, inst_buf, MAX_DEVICE_ID_LEN, 0) != CR_SUCCESS) {
      continue;
    }
    const std::string inst_utf8 = wide_to_utf8(inst_buf);
    const std::string inst_upper = to_upper_ascii(inst_utf8);
    if (inst_upper.find("VID_A69C&PID_5721") != std::string::npos ||
        inst_upper.find("VID_A69C&PID_5722") != std::string::npos) {
      found_cdrom_mode = true;
    }
    if (!instance_matches_vid_pid(inst_upper, target_prefix)) {
      continue;
    }
    const std::wstring svc_w = get_dev_reg_prop_str(devs, dev_info, SPDRP_SERVICE);
    candidates.push_back({inst_utf8, wide_to_utf8(svc_w)});
    candidate_insts.push_back(inst_buf);
    candidate_guids_list.push_back(read_device_interface_guids(devs, dev_info));
  }
  SetupDiDestroyDeviceInfoList(devs);

  const auto sel = aic_usb::select_winusb_device(
      candidates, vid, pid, selected_instance_id, found_cdrom_mode);
  if (!sel.ok) {
    err = sel.error;
    return false;
  }

  const std::wstring &matched_inst = candidate_insts[sel.index];
  std::vector<GUID> candidate_guids = std::move(candidate_guids_list[sel.index]);
  instance_id_ = candidates[sel.index].instance_id;

  // Fallback GUIDs in case registry property wasn't readable
  // 1. Windrop's WinUSB GUID; 2. Generic USB device interface GUID
  GUID windrop_guid{};
  if (parse_guid_w(L"{F1524FB8-F010-49B1-908D-EAAEF1A5261C}", windrop_guid)) {
    candidate_guids.push_back(windrop_guid);
  }
  candidate_guids.push_back(GUID_DEVINTERFACE_USB_DEVICE);

  std::wstring if_path;
  const std::wstring inst_upper = to_upper(matched_inst);
  for (const GUID &g : candidate_guids) {
    if_path = find_interface_path_for_instance(g, inst_upper);
    if (!if_path.empty()) break;
  }

  if (if_path.empty()) {
    err = "WinUSB service is bound to " + instance_id_ +
          ", but no active WinUSB DeviceInterfaceGUID path was found. Re-bind with Zadig (WinUSB) or check DeviceInterfaceGUIDs in registry.";
    return false;
  }

  device_path_ = wide_to_utf8(if_path);
  HANDLE h = CreateFileW(if_path.c_str(), GENERIC_READ | GENERIC_WRITE,
                         FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_EXISTING,
                         FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED, nullptr);
  if (h == INVALID_HANDLE_VALUE) {
    err = "CreateFileW(" + device_path_ + ") failed: " + win32_err_str(GetLastError()) +
          " (try running from an Administrator terminal)";
    return false;
  }

  WINUSB_INTERFACE_HANDLE wh = nullptr;
  if (!WinUsb_Initialize(h, &wh)) {
    DWORD ec = GetLastError();
    CloseHandle(h);
    err = "WinUsb_Initialize failed: " + win32_err_str(ec);
    return false;
  }

  dev_handle_ = h;
  winusb_handle_ = wh;

  USB_INTERFACE_DESCRIPTOR iface_desc{};
  if (!WinUsb_QueryInterfaceSettings(wh, 0, &iface_desc)) {
    err = "WinUsb_QueryInterfaceSettings failed: " + win32_err_str(GetLastError());
    close();
    return false;
  }

  eps_ = WinUsbEndpoints{};
  for (UCHAR i = 0; i < iface_desc.bNumEndpoints; ++i) {
    WINUSB_PIPE_INFORMATION pipe_info{};
    if (!WinUsb_QueryPipe(wh, 0, i, &pipe_info)) continue;
    if (pipe_info.PipeType != UsbdPipeTypeBulk) continue;
    const bool is_in = USB_ENDPOINT_DIRECTION_IN(pipe_info.PipeId) != 0;
    if (is_in) {
      if (eps_.bulk_in == 0) {
        eps_.bulk_in = pipe_info.PipeId;
        eps_.bulk_in_max_pkt = pipe_info.MaximumPacketSize;
      } else if (eps_.msg_in == 0) {
        eps_.msg_in = pipe_info.PipeId;
        eps_.msg_in_max_pkt = pipe_info.MaximumPacketSize;
      }
    } else {
      if (eps_.bulk_out == 0) {
        eps_.bulk_out = pipe_info.PipeId;
        eps_.bulk_out_max_pkt = pipe_info.MaximumPacketSize;
      } else if (eps_.msg_out == 0) {
        eps_.msg_out = pipe_info.PipeId;
        eps_.msg_out_max_pkt = pipe_info.MaximumPacketSize;
      }
    }
  }

  if (eps_.bulk_in == 0 || eps_.bulk_out == 0) {
    err = "Missing required Bulk IN or Bulk OUT endpoint on interface 0";
    close();
    return false;
  }

  // Resetting healthy pipes at open broke the first register read on A69C:88DE.
  // Leave pipe resets to error recovery. Enable ZLP as in CONFIG_USE_USB_ZERO_PACKET.
  auto cfg_out_pipe = [&](uint8_t ep) {
    if (ep == 0) return;
    UCHAR zlp = TRUE;
    WinUsb_SetPipePolicy(wh, ep, SHORT_PACKET_TERMINATE, sizeof(zlp), &zlp);
    ULONG to_ms = 5000;
    WinUsb_SetPipePolicy(wh, ep, PIPE_TRANSFER_TIMEOUT, sizeof(to_ms), &to_ms);
  };
  auto cfg_in_pipe = [&](uint8_t ep) {
    if (ep == 0) return;
    UCHAR raw = FALSE;
    WinUsb_SetPipePolicy(wh, ep, RAW_IO, sizeof(raw), &raw);
  };

  cfg_out_pipe(eps_.bulk_out);
  cfg_out_pipe(eps_.msg_out);
  cfg_in_pipe(eps_.bulk_in);
  cfg_in_pipe(eps_.msg_in);
  rx_failed_.store(false);

  return true;
}

void WinUsbTransport::close() {
  stop_rx();
  if (winusb_handle_) {
    WinUsb_Free(static_cast<WINUSB_INTERFACE_HANDLE>(winusb_handle_));
    winusb_handle_ = nullptr;
  }
  if (dev_handle_) {
    CloseHandle(static_cast<HANDLE>(dev_handle_));
    dev_handle_ = nullptr;
  }
  eps_ = WinUsbEndpoints{};
  rx_failed_.store(false);
}

bool WinUsbTransport::start_rx(RxPacketCallback cb, std::string &err, RxErrorCallback err_cb) {
  if (!winusb_handle_) {
    err = "Transport not open";
    return false;
  }
  if (rx_running_.load()) return true;

  rx_cb_ = std::move(cb);
  rx_err_cb_ = std::move(err_cb);
  rx_failed_.store(false);
  rx_running_.store(true);
  bulk_in_thread_ = std::thread(&WinUsbTransport::rx_loop, this, eps_.bulk_in, size_t{16384});
  if (eps_.msg_in != 0) {
    msg_in_thread_ = std::thread(&WinUsbTransport::rx_loop, this, eps_.msg_in, size_t{2048});
  }
  return true;
}

void WinUsbTransport::stop_rx() {
  if (!rx_running_.exchange(false)) return;
  if (winusb_handle_) {
    auto wh = static_cast<WINUSB_INTERFACE_HANDLE>(winusb_handle_);
    if (eps_.bulk_in) WinUsb_AbortPipe(wh, eps_.bulk_in);
    if (eps_.msg_in) WinUsb_AbortPipe(wh, eps_.msg_in);
  }
  if (dev_handle_) {
    CancelIoEx(static_cast<HANDLE>(dev_handle_), nullptr);
  }
  if (bulk_in_thread_.joinable()) bulk_in_thread_.join();
  if (msg_in_thread_.joinable()) msg_in_thread_.join();
  rx_cb_ = nullptr;
  rx_err_cb_ = nullptr;
}

void WinUsbTransport::rx_loop(uint8_t ep, size_t buf_size) {
  auto wh = static_cast<WINUSB_INTERFACE_HANDLE>(winusb_handle_);
  auto hdev = static_cast<HANDLE>(dev_handle_);
  HANDLE ev = CreateEventW(nullptr, TRUE, FALSE, nullptr);
  if (!ev) {
    const DWORD ec = GetLastError();
    if (rx_running_.load() && !rx_failed_.exchange(true) && rx_err_cb_) {
      rx_err_cb_(ep, static_cast<uint32_t>(ec),
                 aic_rx::format_rx_error(ep, "CreateEventW", static_cast<uint32_t>(ec), 1u));
    }
    return;
  }

  auto read_fn = [&](uint8_t *data, size_t cap) -> aic_rx::ReadResult {
    ResetEvent(ev);
    OVERLAPPED ov{};
    ov.hEvent = ev;
    ULONG transferred = 0;

    BOOL ok = WinUsb_ReadPipe(wh, ep, data, static_cast<ULONG>(cap), &transferred, &ov);
    if (!ok) {
      const DWORD ec = GetLastError();
      if (ec == ERROR_IO_PENDING) {
        DWORD wr = WaitForSingleObject(ev, 250);
        while (wr == WAIT_TIMEOUT && rx_running_.load()) {
          wr = WaitForSingleObject(ev, 250);
        }
        if (wr != WAIT_OBJECT_0) {
          const DWORD wec = (wr == WAIT_FAILED) ? GetLastError() : ERROR_OPERATION_ABORTED;
          CancelIoEx(hdev, &ov);
          WinUsb_GetOverlappedResult(wh, &ov, &transferred, TRUE);
          return {false, 0u, static_cast<uint32_t>(wec), "WaitForSingleObject"};
        }
        if (!WinUsb_GetOverlappedResult(wh, &ov, &transferred, FALSE)) {
          return {false, 0u, static_cast<uint32_t>(GetLastError()), "WinUsb_GetOverlappedResult"};
        }
      } else {
        return {false, 0u, static_cast<uint32_t>(ec), "WinUsb_ReadPipe"};
      }
    }
    return {true, static_cast<size_t>(transferred), 0u, "WinUsb_ReadPipe"};
  };

  auto reset_pipe_fn = [&](uint32_t &err_out) -> bool {
    if (WinUsb_ResetPipe(wh, ep)) return true;
    err_out = static_cast<uint32_t>(GetLastError());
    return false;
  };

  auto sleep_fn = [](uint32_t ms) { Sleep(ms); };

  aic_rx::run_rx_loop(ep, buf_size, rx_running_, rx_failed_,
                      read_fn, reset_pipe_fn, sleep_fn, rx_cb_, rx_err_cb_);

  CloseHandle(ev);
}

namespace aic_rx {

bool is_fatal_usb_rx_error(uint32_t code) {
  switch (code) {
    case ERROR_OPERATION_ABORTED:
    case ERROR_DEVICE_NOT_CONNECTED:
    case ERROR_GEN_FAILURE:
    case ERROR_BAD_COMMAND:
    case ERROR_INVALID_HANDLE:
    case ERROR_NO_SUCH_DEVICE:
    case ERROR_FILE_NOT_FOUND:
      return true;
    default:
      return false;
  }
}

std::string format_rx_error(uint8_t ep, const char *stage, uint32_t code, unsigned attempts) {
  char ep_buf[8];
  std::snprintf(ep_buf, sizeof(ep_buf), "0x%02x", ep);
  std::ostringstream oss;
  oss << stage << "(ep=" << ep_buf << ") failed";
  if (attempts > 1u) {
    oss << " after " << attempts << " consecutive errors";
  }
  oss << ": " << win32_err_str(static_cast<DWORD>(code));
  return oss.str();
}

void run_rx_loop(uint8_t ep,
                 size_t buf_size,
                 std::atomic<bool> &running,
                 std::atomic<bool> &failed,
                 const std::function<ReadResult(uint8_t *buf, size_t cap)> &read_fn,
                 const std::function<bool(uint32_t &err_out)> &reset_pipe_fn,
                 const std::function<void(uint32_t ms)> &sleep_fn,
                 const RxPacketCallback &rx_cb,
                 const RxErrorCallback &err_cb) {
  std::vector<uint8_t> buf(buf_size, 0u);
  unsigned consecutive_errors = 0u;

  while (running.load()) {
    const ReadResult r = read_fn(buf.data(), buf.size());
    if (!r.ok) {
      if (!running.load()) break;
      ++consecutive_errors;
      const char *stage = r.stage ? r.stage : "WinUsb_ReadPipe";
      if (is_fatal_usb_rx_error(r.error_code) || consecutive_errors >= kMaxConsecutiveRxErrors) {
        if (running.load() && !failed.exchange(true) && err_cb) {
          err_cb(ep, r.error_code, format_rx_error(ep, stage, r.error_code, consecutive_errors));
        }
        break;
      }
      uint32_t rec = 0u;
      if (reset_pipe_fn && !reset_pipe_fn(rec)) {
        if (!running.load()) break;
        if (is_fatal_usb_rx_error(rec)) {
          if (running.load() && !failed.exchange(true) && err_cb) {
            err_cb(ep, rec, format_rx_error(ep, "WinUsb_ResetPipe", rec, consecutive_errors));
          }
          break;
        }
      }
      if (sleep_fn) sleep_fn(10u);
      continue;
    }

    consecutive_errors = 0u;
    if (r.transferred > 0u && rx_cb) {
      rx_cb(buf.data(), r.transferred, ep);
    }
  }
}

} // namespace aic_rx

bool WinUsbTransport::write_pipe_sync(uint8_t ep, uint16_t /*max_pkt*/,
                                      const uint8_t *data, size_t len,
                                      uint32_t timeout_ms, std::string &err) {
  if (!winusb_handle_) {
    err = "Transport not open";
    return false;
  }
  auto wh = static_cast<WINUSB_INTERFACE_HANDLE>(winusb_handle_);
  auto hdev = static_cast<HANDLE>(dev_handle_);

  HANDLE ev = CreateEventW(nullptr, TRUE, FALSE, nullptr);
  if (!ev) {
    err = "CreateEventW failed";
    return false;
  }

  OVERLAPPED ov{};
  ov.hEvent = ev;
  ULONG written = 0;
  BOOL ok = WinUsb_WritePipe(wh, ep, const_cast<PUCHAR>(data), static_cast<ULONG>(len),
                             &written, &ov);
  if (!ok) {
    DWORD ec = GetLastError();
    if (ec != ERROR_IO_PENDING) {
      CloseHandle(ev);
      err = "WinUsb_WritePipe(ep=0x" + ([&]() {
        char b[8];
        snprintf(b, sizeof(b), "%02x", ep);
        return std::string(b);
      })() + ") failed: " + win32_err_str(ec);
      return false;
    }
    DWORD wr = WaitForSingleObject(ev, timeout_ms);
    if (wr != WAIT_OBJECT_0) {
      CancelIoEx(hdev, &ov);
      WinUsb_AbortPipe(wh, ep);
      WinUsb_GetOverlappedResult(wh, &ov, &written, TRUE);
      WinUsb_ResetPipe(wh, ep);
      CloseHandle(ev);
      err = "WinUsb_WritePipe timed out after " + std::to_string(timeout_ms) + " ms";
      return false;
    }
    if (!WinUsb_GetOverlappedResult(wh, &ov, &written, FALSE)) {
      DWORD gec = GetLastError();
      CloseHandle(ev);
      err = "WinUsb_GetOverlappedResult(write) failed: " + win32_err_str(gec);
      return false;
    }
  }
  CloseHandle(ev);

  if (written != len) {
    err = "Short USB write: sent " + std::to_string(written) + " of " + std::to_string(len);
    return false;
  }
  return true;
}

bool WinUsbTransport::write_msg(const uint8_t *data, size_t len, uint32_t timeout_ms,
                                std::string &err) {
  std::lock_guard<std::mutex> lk(msg_tx_mtx_);
  const uint8_t ep = (eps_.msg_out != 0) ? eps_.msg_out : eps_.bulk_out;
  const uint16_t mp = (eps_.msg_out != 0) ? eps_.msg_out_max_pkt : eps_.bulk_out_max_pkt;
  return write_pipe_sync(ep, mp, data, len, timeout_ms, err);
}

bool WinUsbTransport::write_data(const uint8_t *data, size_t len, uint32_t timeout_ms,
                                 std::string &err) {
  std::lock_guard<std::mutex> lk(data_tx_mtx_);
  return write_pipe_sync(eps_.bulk_out, eps_.bulk_out_max_pkt, data, len, timeout_ms, err);
}
