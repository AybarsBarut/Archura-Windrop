// SPDX-License-Identifier: GPL-2.0-only
// Intel 9000-series (iwm-9000-46) TLV firmware parser.
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

enum class IwmUcodeType : unsigned {
  Regular = 0,
  Init = 1,
};

struct IwmFwSect {
  uint32_t devoff = 0;
  const uint8_t *data = nullptr;
  uint32_t len = 0;
};

struct IwmFwImage {
  std::vector<uint8_t> raw;
  std::string version_str;
  uint32_t api_ver = 0;
  uint32_t phy_config = 0;
  uint32_t paging_mem_size = 0;
  uint32_t n_scan_channels = 40; /* N_SCAN_CHANNELS TLV (31); 52 on 9000-series */

  std::vector<IwmFwSect> regular;
  std::vector<IwmFwSect> init;

  uint32_t calib_flow[2]{};
  uint32_t calib_event[2]{};

  std::array<uint32_t, 4> api_bits{};
  std::array<uint32_t, 4> capa_bits{};

  bool has_api(unsigned bit) const {
    return (bit < 128) && ((api_bits[bit / 32] & (1u << (bit % 32))) != 0);
  }
  bool has_capa(unsigned bit) const {
    return (bit < 128) && ((capa_bits[bit / 32] & (1u << (bit % 32))) != 0);
  }
};

bool iwm_load_firmware_file(const std::string &path, IwmFwImage &out, std::string &error);
