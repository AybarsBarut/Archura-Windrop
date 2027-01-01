// SPDX-License-Identifier: GPL-2.0-only
/* Canonical user-mode client of driver/regproxy's register window.
 * Shared across Intel (iwxradio), MediaTek (mtradio/mtkradio), Realtek (rtw89radio),
 * and any NPP-Radio v1 PCIe driver plugin. */
#pragma once

#include <cstdint>
#include <span>
#include <string>
#include <vector>

struct _REGPROXY_OP;
typedef struct _REGPROXY_OP REGPROXY_OP;

struct RegOp {
  uint32_t offset;
  uint32_t value;
  uint8_t kind; /* 0 read, 1 write, 2 set bits, 3 clear bits */
};

struct ProxyCandidate {
  std::string instance_id;
  std::string device_path;
  uint16_t vendor = 0;
  uint16_t device = 0;
  uint32_t subsystem_id = 0;
};

/* Selects the single matching RegProxy candidate.
 * - When `expect_instance_id` is non-empty, requires a unique case-insensitive
 *   exact match (plus any non-zero vendor/device filters); fails closed if missing
 *   or duplicated, never falling back to another adapter.
 * - When `expect_instance_id` is empty, fails closed on ambiguity when multiple
 *   interfaces match `expect_vendor`/`expect_device`. */
bool select_proxy_candidate(std::span<const ProxyCandidate> candidates,
                            uint16_t expect_vendor, uint16_t expect_device,
                            const std::string &expect_instance_id,
                            size_t &selected_index, std::string &error);

class RegProxy {
public:
  RegProxy() = default;
  ~RegProxy();
  RegProxy(const RegProxy &) = delete;
  RegProxy &operator=(const RegProxy &) = delete;

  /* Opens a card bound to driver/regproxy. When expect_vendor/expect_device are
   * non-zero, only a matching PCI device is considered; when expect_instance_id is
   * non-empty, only that exact PnP device instance is opened (fail-closed if absent).
   * Fails closed on ambiguity if multiple matching interfaces exist without an instance ID. */
  bool open(std::string &error, uint16_t expect_vendor = 0, uint16_t expect_device = 0,
            const std::string &expect_instance_id = {});
  void close();
  bool is_open() const { return _handle != nullptr; }

  const std::string &instance_id() const { return _instance_id; }

  uint16_t vendor() const { return _vendor; }
  uint16_t device() const { return _device; }
  uint16_t subsystem() const { return _subsystem; }
  uint16_t subsystem_vendor() const { return _subsystem_vendor; }
  uint32_t subsystem_id() const {
    return (static_cast<uint32_t>(_subsystem) << 16) | _subsystem_vendor;
  }
  uint32_t bar_len() const { return _bar_len; }
  bool failed() const { return _failed; }
  /* First Windows I/O error since open; independent of the thread's GetLastError. */
  uint32_t error_code() const { return _error_code; }

  uint8_t read8(uint32_t off);
  uint16_t read16(uint32_t off);
  uint32_t read32(uint32_t off);

  bool write8(uint32_t off, uint8_t value);
  bool write16(uint32_t off, uint16_t value);
  bool write32(uint32_t off, uint32_t value);

  bool set8(uint32_t off, uint8_t bits);
  bool set16(uint32_t off, uint16_t bits);
  bool set32(uint32_t off, uint32_t bits);
  bool clear8(uint32_t off, uint8_t bits);
  bool clear16(uint32_t off, uint16_t bits);
  bool clear32(uint32_t off, uint32_t bits);

  /* Convenience aliases used by Intel/MediaTek backends. */
  void set_bits(uint32_t off, uint32_t bits);
  void clear_bits(uint32_t off, uint32_t bits);

  /* Runs wire-format ops in one IOCTL; reads return in-place. */
  bool batch_raw(std::span<REGPROXY_OP> ops);
  /* Convenience 32-bit batch wrapper; reads return in `ops[i].value`. */
  bool batch(std::vector<RegOp> &ops);

  /* Replayed by the driver when the handle closes (even on crash). Empty clears. */
  bool set_close_ops_raw(std::span<const REGPROXY_OP> ops);
  bool set_close_ops(const std::vector<RegOp> &ops);

  /* Reopens the same PCI card after a UMDF host restart and re-arms close ops. */
  bool reopen(unsigned timeout_ms);

private:
  bool fail(uint32_t error);
  bool one(uint32_t off, uint32_t value, uint8_t width, uint8_t kind, uint32_t *read_value);

  void *_handle = nullptr;
  std::string _instance_id;
  uint16_t _vendor = 0, _device = 0, _subsystem = 0, _subsystem_vendor = 0;
  uint32_t _bar_len = 0;
  bool _failed = false;
  uint32_t _error_code = 0;
  std::vector<uint8_t> _close_wire;
  std::vector<uint8_t> _wire;
};
