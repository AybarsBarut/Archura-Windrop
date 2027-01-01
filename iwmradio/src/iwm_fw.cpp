// SPDX-License-Identifier: GPL-2.0-only
#include "iwm_fw.h"
#include "iwmreg.h"

#include <cstring>
#include <fstream>

namespace {

constexpr uint32_t kIwlTlvMagic = 0x0A4C5749u; /* "IWL\n" */
constexpr uint32_t kTlvSecRt = 19;
constexpr uint32_t kTlvSecInit = 20;
constexpr uint32_t kTlvDefaultCalib = 22;
constexpr uint32_t kTlvPhySku = 23;
constexpr uint32_t kTlvApiChangesSet = 29;
constexpr uint32_t kTlvEnabledCapabilities = 30;
constexpr uint32_t kTlvPaging = 32; /* Wait: check actual TLV type! */

static inline uint32_t rd32(const uint8_t *p) {
  uint32_t v;
  std::memcpy(&v, p, 4);
  return v;
}

} // namespace

bool iwm_load_firmware_file(const std::string &path, IwmFwImage &out, std::string &error) {
  std::ifstream f(path, std::ios::binary | std::ios::ate);
  if (!f) {
    error = "cannot open firmware file: " + path;
    return false;
  }
  const auto sz = f.tellg();
  if (sz < 80) {
    error = "firmware file too short: " + path;
    return false;
  }
  out = IwmFwImage{};
  out.raw.resize(static_cast<size_t>(sz));
  f.seekg(0);
  if (!f.read(reinterpret_cast<char *>(out.raw.data()), sz)) {
    error = "failed reading firmware file: " + path;
    return false;
  }

  const uint8_t *buf = out.raw.data();
  const size_t len = out.raw.size();
  const uint32_t zero = rd32(buf);
  const uint32_t magic = rd32(buf + 4);
  if (zero != 0 || magic != kIwlTlvMagic) {
    error = "not a valid IWL TLV firmware image (bad magic)";
    return false;
  }

  /* Header layout: zero(4), magic(4), human_readable(64), ver(4), build(4) = 80 bytes */
  char human[65]{};
  std::memcpy(human, buf + 8, 64);
  out.version_str = human;
  const uint32_t ver = rd32(buf + 72);
  /* 9000-series core43+ ucode stores API version directly in the low byte (0x0000002E = 46). */
  out.api_ver = (ver & 0xFFFF0000u) ? ((ver >> 8) & 0xFFu) : (ver & 0xFFu);

  size_t pos = 80;
  while (pos + 8 <= len) {
    const uint32_t t = rd32(buf + pos);
    const uint32_t l = rd32(buf + pos + 4);
    pos += 8;
    if (l > len - pos) {
      error = "truncated TLV in firmware file";
      return false;
    }
    const uint8_t *v = buf + pos;

    switch (t) {
      case kTlvSecRt:
      case kTlvSecInit: {
        if (l < 4) break;
        IwmFwSect s;
        s.devoff = rd32(v);
        s.data = v + 4;
        s.len = l - 4;
        if (t == kTlvSecRt) out.regular.push_back(s);
        else out.init.push_back(s);
        break;
      }
      case kTlvDefaultCalib: {
        if (l >= 12) {
          const uint32_t utype = rd32(v);
          if (utype < 2) {
            out.calib_flow[utype] = rd32(v + 4);
            out.calib_event[utype] = rd32(v + 8);
          }
        }
        break;
      }
      case kTlvPhySku: {
        if (l >= 4) out.phy_config = rd32(v);
        break;
      }
      case kTlvApiChangesSet: {
        if (l >= 8) {
          const uint32_t idx = rd32(v);
          const uint32_t flags = rd32(v + 4);
          if (idx < out.api_bits.size()) out.api_bits[idx] |= flags;
        }
        break;
      }
      case kTlvEnabledCapabilities: {
        if (l >= 8) {
          const uint32_t idx = rd32(v);
          const uint32_t flags = rd32(v + 4);
          if (idx < out.capa_bits.size()) out.capa_bits[idx] |= flags;
        }
        break;
      }
      case 31: /* IWM_UCODE_TLV_N_SCAN_CHANNELS */ {
        if (l >= 4) {
          const uint32_t n = rd32(v);
          if (n >= 1 && n <= 52) out.n_scan_channels = n;
        }
        break;
      }
      case 32: /* IWM_UCODE_TLV_PAGING */ {
        if (l >= 4) out.paging_mem_size = rd32(v);
        break;
      }
      default:
        break;
    }

    const size_t aligned = (static_cast<size_t>(l) + 3u) & ~size_t(3u);
    if (aligned > len - pos) break;
    pos += aligned;
  }

  /* Note: if TLV 37 wasn't present, derive paging size from section after PAGING_SEPARATOR_SECTION */
  if (out.paging_mem_size == 0) {
    for (size_t i = 0; i + 2 < out.regular.size(); i++) {
      if (out.regular[i].devoff == IWM_PAGING_SEPARATOR_SECTION) {
        /* [i+1] is CSS (4 KiB), [i+2] is paging image */
        out.paging_mem_size = out.regular[i + 2].len;
        break;
      }
    }
  }

  if (out.init.empty() || out.regular.empty()) {
    error = "firmware missing INIT or REGULAR sections";
    return false;
  }
  return true;
}
