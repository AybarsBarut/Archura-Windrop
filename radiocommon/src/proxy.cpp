// SPDX-License-Identifier: GPL-2.0-only
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <cfgmgr32.h>
#include <setupapi.h>
#include <winioctl.h>

#include <cstring>
#include <cwchar>
#include <limits>
#include <string>
#include <vector>

#include "proxy.h"
#include "regproxy_ioctl.h"

namespace {

uint16_t id_field(const wchar_t *instance, const wchar_t *key) {
  const size_t key_len = std::wcslen(key);
  for (const wchar_t *at = instance; *at != L'\0'; ++at) {
    if (_wcsnicmp(at, key, key_len) != 0) continue;
    wchar_t *end = nullptr;
    const unsigned long value = std::wcstoul(at + key_len, &end, 16);
    if (end != at + key_len) return static_cast<uint16_t>(value);
  }
  return 0;
}

uint32_t parse_subsystem_id(const wchar_t *instance) {
  constexpr auto hex_digits = L"0123456789ABCDEFabcdef";
  for (const wchar_t *at = instance; *at != L'\0'; ++at) {
    if (_wcsnicmp(at, L"SUBSYS_", 7) != 0) continue;
    const wchar_t *digits = at + 7;
    if (std::wcsspn(digits, hex_digits) != 8) continue;
    if (digits[8] && digits[8] != L'&' && digits[8] != L'\\') continue;
    return static_cast<uint32_t>(std::wcstoul(digits, nullptr, 16));
  }
  return 0;
}

std::string hex4(uint16_t v) {
  char buf[8];
  std::snprintf(buf, sizeof(buf), "%04X", static_cast<unsigned>(v));
  return buf;
}

bool ascii_iequals(const std::string &a, const std::string &b) {
  if (a.size() != b.size()) return false;
  for (size_t i = 0; i < a.size(); ++i) {
    unsigned char ca = static_cast<unsigned char>(a[i]);
    unsigned char cb = static_cast<unsigned char>(b[i]);
    if (ca >= 'A' && ca <= 'Z') ca = static_cast<unsigned char>(ca - 'A' + 'a');
    if (cb >= 'A' && cb <= 'Z') cb = static_cast<unsigned char>(cb - 'A' + 'a');
    if (ca != cb) return false;
  }
  return true;
}

std::string wide_to_utf8(const wchar_t *src) {
  if (!src || !*src) return {};
  const int needed = WideCharToMultiByte(CP_UTF8, 0, src, -1, nullptr, 0, nullptr, nullptr);
  if (needed <= 1) return {};
  std::string out(static_cast<size_t>(needed - 1), '\0');
  WideCharToMultiByte(CP_UTF8, 0, src, -1, out.data(), needed, nullptr, nullptr);
  return out;
}

} // namespace

bool select_proxy_candidate(std::span<const ProxyCandidate> candidates,
                            uint16_t expect_vendor, uint16_t expect_device,
                            const std::string &expect_instance_id,
                            size_t &selected_index, std::string &error) {
  error.clear();
  std::vector<size_t> matches;
  for (size_t i = 0; i < candidates.size(); ++i) {
    const ProxyCandidate &c = candidates[i];
    if (expect_vendor != 0 && c.vendor != expect_vendor) continue;
    if (expect_device != 0 && c.device != expect_device) continue;
    if (!expect_instance_id.empty() && !ascii_iequals(c.instance_id, expect_instance_id)) continue;
    matches.push_back(i);
  }
  if (matches.empty()) {
    if (!expect_instance_id.empty()) {
      error = "target register-proxy instance not found: " + expect_instance_id;
    } else if (expect_vendor != 0 || expect_device != 0) {
      error = "no register-proxy interface for PCI " + hex4(expect_vendor) + ":" +
              hex4(expect_device);
    } else {
      error = "no register-proxy interface found";
    }
    return false;
  }
  if (matches.size() > 1u) {
    if (!expect_instance_id.empty()) {
      error = "ambiguous register-proxy instance: " + expect_instance_id;
    } else if (expect_vendor != 0 || expect_device != 0) {
      error = "multiple (" + std::to_string(matches.size()) +
              ") register-proxy interfaces match PCI " + hex4(expect_vendor) + ":" +
              hex4(expect_device) + "; specify --instance";
    } else {
      error = "multiple (" + std::to_string(matches.size()) +
              ") register-proxy interfaces present; specify --instance";
    }
    return false;
  }
  selected_index = matches[0];
  return true;
}

RegProxy::~RegProxy() { close(); }

bool RegProxy::fail(uint32_t error) {
  if (!_failed) _error_code = error;
  _failed = true;
  SetLastError(error);
  return false;
}

void RegProxy::close() {
  if (!_handle) return;
  if (!CloseHandle(reinterpret_cast<HANDLE>(_handle))) fail(GetLastError());
  _handle = nullptr;
}

bool RegProxy::open(std::string &error, uint16_t expect_vendor, uint16_t expect_device,
                    const std::string &expect_instance_id) {
  close();
  _instance_id.clear();
  _vendor = 0;
  _device = 0;
  _subsystem = 0;
  _subsystem_vendor = 0;
  _bar_len = 0;
  _failed = false;
  _error_code = 0;
  error.clear();

  const GUID *iface = &GUID_DEVINTERFACE_WINAWDL_REGPROXY;
  HDEVINFO set = SetupDiGetClassDevsW(iface, nullptr, nullptr,
                                      DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
  if (set == INVALID_HANDLE_VALUE) {
    error = "register-proxy interface enumeration failed (error " +
            std::to_string(GetLastError()) + ")";
    _failed = true;
    return false;
  }

  std::vector<ProxyCandidate> candidates;
  std::vector<std::wstring> paths_w;
  DWORD enum_error = ERROR_FILE_NOT_FOUND;
  for (DWORD index = 0;; ++index) {
    SP_DEVICE_INTERFACE_DATA data{};
    data.cbSize = sizeof(data);
    if (!SetupDiEnumDeviceInterfaces(set, nullptr, iface, index, &data)) {
      const DWORD err = GetLastError();
      if (err != ERROR_NO_MORE_ITEMS && enum_error == ERROR_FILE_NOT_FOUND)
        enum_error = err;
      break;
    }

    DWORD size = 0;
    SetupDiGetDeviceInterfaceDetailW(set, &data, nullptr, 0, &size, nullptr);
    if (size < sizeof(SP_DEVICE_INTERFACE_DETAIL_DATA_W)) continue;

    std::vector<uint8_t> storage(size);
    auto *detail = reinterpret_cast<SP_DEVICE_INTERFACE_DETAIL_DATA_W *>(storage.data());
    detail->cbSize = sizeof(*detail);
    SP_DEVINFO_DATA devinfo{};
    devinfo.cbSize = sizeof(devinfo);
    wchar_t instance[MAX_DEVICE_ID_LEN] = {};
    if (!SetupDiGetDeviceInterfaceDetailW(set, &data, detail, size, nullptr, &devinfo) ||
        !SetupDiGetDeviceInstanceIdW(set, &devinfo, instance, MAX_DEVICE_ID_LEN, nullptr)) {
      enum_error = GetLastError();
      continue;
    }

    ProxyCandidate cand{};
    cand.instance_id = wide_to_utf8(instance);
    cand.device_path = wide_to_utf8(detail->DevicePath);
    cand.vendor = id_field(instance, L"VEN_");
    cand.device = id_field(instance, L"DEV_");
    cand.subsystem_id = parse_subsystem_id(instance);
    candidates.push_back(std::move(cand));
    paths_w.emplace_back(detail->DevicePath);
  }
  SetupDiDestroyDeviceInfoList(set);

  size_t selected = 0;
  if (!select_proxy_candidate(candidates, expect_vendor, expect_device, expect_instance_id,
                              selected, error)) {
    if (candidates.empty() && enum_error != ERROR_FILE_NOT_FOUND) {
      error += " (enum error " + std::to_string(enum_error) + ")";
    }
    _failed = true;
    return false;
  }

  const ProxyCandidate &chosen = candidates[selected];
  HANDLE handle = CreateFileW(paths_w[selected].c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr,
                              OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (handle == INVALID_HANDLE_VALUE) {
    const DWORD open_error = GetLastError();
    _failed = true;
    error = "register proxy not openable for " + chosen.instance_id + " (error " +
            std::to_string(open_error) +
            "): is the driver bound to the card, the process elevated, and no other radio running?";
    return false;
  }

  REGPROXY_INFO info{};
  DWORD returned = 0;
  if (!DeviceIoControl(handle, IOCTL_REGPROXY_GET_INFO, nullptr, 0, &info, sizeof(info),
                       &returned, nullptr)) {
    const DWORD ioctl_error = GetLastError();
    CloseHandle(handle);
    _failed = true;
    error = "register proxy IOCTL_REGPROXY_GET_INFO failed for " + chosen.instance_id +
            " (error " + std::to_string(ioctl_error) + ")";
    return false;
  }
  if (returned < sizeof(info)) {
    CloseHandle(handle);
    _failed = true;
    error = "register proxy info truncated for " + chosen.instance_id;
    return false;
  }
  if (info.version != REGPROXY_VERSION) {
    CloseHandle(handle);
    _failed = true;
    error = "register proxy version mismatch for " + chosen.instance_id;
    return false;
  }

  _instance_id = chosen.instance_id;
  _vendor = chosen.vendor;
  _device = chosen.device;
  _subsystem = static_cast<uint16_t>(chosen.subsystem_id >> 16);
  _subsystem_vendor = static_cast<uint16_t>(chosen.subsystem_id & 0xffffu);
  _bar_len = info.bar_len;
  _handle = handle;
  return true;
}

bool RegProxy::batch_raw(std::span<REGPROXY_OP> ops) {
  if (!_handle) {
    return fail(ERROR_INVALID_HANDLE);
  }
  if (ops.empty() || ops.size() > REGPROXY_MAX_OPS ||
      ops.size_bytes() > (std::numeric_limits<DWORD>::max)()) {
    return fail(ERROR_INVALID_PARAMETER);
  }
  const DWORD bytes = static_cast<DWORD>(ops.size_bytes());
  DWORD returned = 0;
  if (!DeviceIoControl(reinterpret_cast<HANDLE>(_handle), IOCTL_REGPROXY_BATCH,
                       ops.data(), bytes, ops.data(), bytes, &returned, nullptr)) {
    return fail(GetLastError());
  }
  if (returned != bytes) {
    return fail(ERROR_BAD_LENGTH);
  }
  return true;
}

bool RegProxy::batch(std::vector<RegOp> &ops) {
  if (!_handle || ops.empty()) return false;
  const size_t bytes_sz = ops.size() * sizeof(REGPROXY_OP);
  _wire.resize(bytes_sz);
  auto *wire = reinterpret_cast<REGPROXY_OP *>(_wire.data());
  for (size_t i = 0; i < ops.size(); i++) {
    wire[i].offset = ops[i].offset;
    wire[i].value = ops[i].value;
    wire[i].width = 4;
    wire[i].kind = ops[i].kind;
    wire[i].reserved = 0;
  }
  if (!batch_raw(std::span<REGPROXY_OP>(wire, ops.size()))) return false;
  for (size_t i = 0; i < ops.size(); i++) ops[i].value = wire[i].value;
  return true;
}

bool RegProxy::one(uint32_t off, uint32_t value, uint8_t width, uint8_t kind,
                   uint32_t *read_value) {
  REGPROXY_OP op{};
  op.offset = off;
  op.value = value;
  op.width = width;
  op.kind = kind;
  if (!batch_raw(std::span<REGPROXY_OP>(&op, 1))) return false;
  if (read_value) *read_value = op.value;
  return true;
}

uint8_t RegProxy::read8(uint32_t off) {
  uint32_t v = UINT8_MAX;
  one(off, 0, 1, REGPROXY_READ, &v);
  return static_cast<uint8_t>(v);
}

uint16_t RegProxy::read16(uint32_t off) {
  uint32_t v = UINT16_MAX;
  one(off, 0, 2, REGPROXY_READ, &v);
  return static_cast<uint16_t>(v);
}

uint32_t RegProxy::read32(uint32_t off) {
  uint32_t v = UINT32_MAX;
  one(off, 0, 4, REGPROXY_READ, &v);
  return v;
}

bool RegProxy::write8(uint32_t off, uint8_t value) { return one(off, value, 1, REGPROXY_WRITE, nullptr); }
bool RegProxy::write16(uint32_t off, uint16_t value) { return one(off, value, 2, REGPROXY_WRITE, nullptr); }
bool RegProxy::write32(uint32_t off, uint32_t value) { return one(off, value, 4, REGPROXY_WRITE, nullptr); }
bool RegProxy::set8(uint32_t off, uint8_t bits) { return one(off, bits, 1, REGPROXY_SET_BITS, nullptr); }
bool RegProxy::set16(uint32_t off, uint16_t bits) { return one(off, bits, 2, REGPROXY_SET_BITS, nullptr); }
bool RegProxy::set32(uint32_t off, uint32_t bits) { return one(off, bits, 4, REGPROXY_SET_BITS, nullptr); }
bool RegProxy::clear8(uint32_t off, uint8_t bits) { return one(off, bits, 1, REGPROXY_CLEAR_BITS, nullptr); }
bool RegProxy::clear16(uint32_t off, uint16_t bits) { return one(off, bits, 2, REGPROXY_CLEAR_BITS, nullptr); }
bool RegProxy::clear32(uint32_t off, uint32_t bits) { return one(off, bits, 4, REGPROXY_CLEAR_BITS, nullptr); }
void RegProxy::set_bits(uint32_t off, uint32_t bits) { (void)set32(off, bits); }
void RegProxy::clear_bits(uint32_t off, uint32_t bits) { (void)clear32(off, bits); }

bool RegProxy::set_close_ops_raw(std::span<const REGPROXY_OP> ops) {
  if (!_handle) return fail(ERROR_INVALID_HANDLE);
  if (ops.size() > REGPROXY_MAX_CLOSE_OPS ||
      ops.size_bytes() > (std::numeric_limits<DWORD>::max)()) {
    return fail(ERROR_INVALID_PARAMETER);
  }
  const size_t nbytes = ops.size_bytes();
  _close_wire.resize(nbytes);
  if (nbytes > 0) std::memcpy(_close_wire.data(), ops.data(), nbytes);
  DWORD returned = 0;
  if (!DeviceIoControl(reinterpret_cast<HANDLE>(_handle), IOCTL_REGPROXY_SET_CLOSE_OPS,
                       nbytes > 0 ? _close_wire.data() : nullptr,
                       static_cast<DWORD>(nbytes), nullptr, 0, &returned, nullptr)) {
    return fail(GetLastError());
  }
  return true;
}

bool RegProxy::set_close_ops(const std::vector<RegOp> &ops) {
  std::vector<REGPROXY_OP> wire(ops.size());
  for (size_t i = 0; i < ops.size(); i++) {
    wire[i].offset = ops[i].offset;
    wire[i].value = ops[i].value;
    wire[i].width = 4;
    wire[i].kind = ops[i].kind;
    wire[i].reserved = 0;
  }
  return set_close_ops_raw(std::span<const REGPROXY_OP>(wire.data(), wire.size()));
}

bool RegProxy::reopen(unsigned timeout_ms) {
  const uint16_t vendor = _vendor, device = _device;
  const uint32_t subsystem = subsystem_id();
  const std::string saved_instance = _instance_id;
  const std::vector<uint8_t> saved_close = _close_wire;
  close();
  const uint64_t end = GetTickCount64() + timeout_ms;
  for (;;) {
    std::string error;
    if (open(error, vendor, device, saved_instance)) {
      _failed = false;
      if (_vendor == vendor && _device == device && subsystem_id() == subsystem) {
        const auto *ops = reinterpret_cast<const REGPROXY_OP *>(saved_close.data());
        const size_t count = saved_close.size() / sizeof(REGPROXY_OP);
        if (set_close_ops_raw(std::span<const REGPROXY_OP>(ops, count))) return true;
      }
      close();
    }
    if (GetTickCount64() >= end) break;
    Sleep(50);
  }
  _failed = true;
  return false;
}
