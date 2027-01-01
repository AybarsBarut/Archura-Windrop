// SPDX-License-Identifier: GPL-2.0-only
/* Abstract MMIO bus for WCN7850 with direct + windowed BAR0 translation and
 * RegProxy backend adapter for user-mode access through driver/regproxy. */
#pragma once

#include <cstdint>
#include <functional>
#include <string>

class RegProxy;

namespace qca {

class IQcaMmio {
public:
  virtual ~IQcaMmio() = default;
  virtual uint32_t bar_len() const = 0;
  virtual bool read32(uint32_t soc_addr, uint32_t &out) = 0;
  virtual bool write32(uint32_t soc_addr, uint32_t value) = 0;
  virtual bool arm_close_ops() = 0;
  virtual bool disarm_close_ops() { return true; }
  virtual void sleep_ms(uint32_t ms) = 0;
  virtual uint64_t now_ms() const = 0;
};

class RegProxyBus final : public IQcaMmio {
public:
  explicit RegProxyBus(RegProxy &proxy);

  uint32_t bar_len() const override;
  bool read32(uint32_t soc_addr, uint32_t &out) override;
  bool write32(uint32_t soc_addr, uint32_t value) override;
  bool arm_close_ops() override;
  bool disarm_close_ops() override;
  void sleep_ms(uint32_t ms) override;
  uint64_t now_ms() const override;

  /* Validates BAR0 >= 2 MiB and reads SOC_HW_VERSION. */
  bool probe_identity(uint32_t &hw_version, uint32_t &bhi_off, std::string &error);

private:
  RegProxy &_proxy;
  uint32_t _last_win = 0;
  bool _win_valid = false;
};

struct SwResetReport {
  bool ok = false;
  uint32_t ltssm = 0;
  uint32_t hot_rst = 0;
  uint32_t q6_cookie = 0;
  uint32_t warm_sw_entry_before = 0;
  uint32_t warm_sw_entry_after = 0;
  uint32_t reset_cause = 0;
  uint32_t soc_global_reset_after = 0;
  uint32_t mhi_status_after_reset = 0;
  uint32_t bhi_off = 0;
  uint32_t exec_env = 0;
  std::string error;
};

/* User-mode translation of ath12k_pci_sw_reset(ab, power_on=true) for WCN7850.
 * Leaves the chip in PBL (BHI_EXECENV == 0) ready for BHI SBL upload. */
SwResetReport sw_reset_power_on(IQcaMmio &bus, uint32_t pbl_timeout_ms = 2000u);

/* Optional hook to log checkpoints during bring-up. */
using LogFn = std::function<void(const std::string &)>;

} // namespace qca
