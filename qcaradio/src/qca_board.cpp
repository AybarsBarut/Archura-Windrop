// SPDX-License-Identifier: GPL-2.0-only
#include "qca_board.h"
#include "qca_regs.h"

#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>

namespace qca {

namespace {

constexpr const char kBoardMagic[] = "QCA-ATH12K-BOARD";
constexpr size_t kBoardMagicLen = 17; /* includes trailing NUL */
constexpr size_t kBoardHeaderLen = 20; /* 17 aligned to 4 */
constexpr size_t kMaxBdfBytes = 256u * 1024u;

uint32_t read_u32_le(const uint8_t *p) {
  return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
         (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
}

bool is_elf(std::span<const uint8_t> d) {
  return d.size() >= 4 && d[0] == 0x7Fu && d[1] == 'E' && d[2] == 'L' && d[3] == 'F';
}

bool read_file_bytes(const std::filesystem::path &path, std::vector<uint8_t> &out,
                     std::string &error) {
  std::ifstream in(path, std::ios::binary | std::ios::ate);
  if (!in) {
    error = "cannot open " + path.string();
    return false;
  }
  const auto sz = in.tellg();
  if (sz <= 0 || sz > 64 * 1024 * 1024) {
    error = "invalid size for " + path.string();
    return false;
  }
  out.resize(static_cast<size_t>(sz));
  in.seekg(0, std::ios::beg);
  if (!in.read(reinterpret_cast<char *>(out.data()), sz)) {
    error = "failed reading " + path.string();
    out.clear();
    return false;
  }
  return true;
}

} // namespace

bool load_firmware_bundle(const std::string &fw_dir, FirmwareBundle &out, std::string &error) {
  namespace fs = std::filesystem;
  const fs::path base(fw_dir);

  if (!read_file_bytes(base / "amss.bin", out.amss, error)) return false;
  if (out.amss.size() <= kSblSize || !is_elf(out.amss)) {
    error = "amss.bin must be an ELF image larger than 512 KiB";
    return false;
  }

  if (!read_file_bytes(base / "m3.bin", out.m3, error)) return false;
  if (!is_elf(out.m3)) {
    error = "m3.bin is not a valid ELF image";
    return false;
  }

  if (!read_file_bytes(base / "board-2.bin", out.board2, error)) return false;
  if (out.board2.size() < kBoardHeaderLen ||
      std::memcmp(out.board2.data(), kBoardMagic, kBoardMagicLen) != 0) {
    error = "board-2.bin does not start with QCA-ATH12K-BOARD header";
    return false;
  }
  return true;
}

bool find_board_entry(std::span<const uint8_t> board2, uint32_t ie_match,
                      const std::string &exact_name, std::span<const uint8_t> &data_out) {
  if (board2.size() < kBoardHeaderLen ||
      std::memcmp(board2.data(), kBoardMagic, kBoardMagicLen) != 0) {
    return false;
  }
  size_t pos = kBoardHeaderLen;
  while (pos + 8 <= board2.size()) {
    const uint32_t id = read_u32_le(board2.data() + pos);
    const uint32_t len = read_u32_le(board2.data() + pos + 4);
    const size_t sub_start = pos + 8;
    if (len > board2.size() - sub_start) return false;
    const size_t sub_end = sub_start + len;

    if (id == ie_match) {
      size_t sub = sub_start;
      bool matched = false;
      while (sub + 8 <= sub_end) {
        const uint32_t sid = read_u32_le(board2.data() + sub);
        const uint32_t sl = read_u32_le(board2.data() + sub + 4);
        const size_t sd = sub + 8;
        if (sl > sub_end - sd) break;
        if (sid == 0u) {
          /* An IE may list multiple sid=0 aliases before its shared sid=1 blob;
           * keep a match sticky until sid=1 is emitted. */
          if (!matched && sl == exact_name.size() &&
              std::memcmp(board2.data() + sd, exact_name.data(), sl) == 0) {
            matched = true;
          }
        } else if (sid == 1u && matched) {
          data_out = board2.subspan(sd, sl);
          return true;
        }
        const size_t padded = (static_cast<size_t>(sl) + 3u) & ~size_t{3};
        if (padded > sub_end - sd) break;
        sub = sd + padded;
      }
    }
    const size_t padded = (static_cast<size_t>(len) + 3u) & ~size_t{3};
    if (padded > board2.size() - sub_start) break;
    pos = sub_start + padded;
  }
  return false;
}

std::string format_board_name(uint16_t subven, uint16_t subdev, uint32_t chip_id,
                              uint32_t board_id) {
  char buf[200];
  std::snprintf(buf, sizeof(buf),
                "bus=pci,vendor=17cb,device=1107,subsystem-vendor=%04x,subsystem-device=%04x,"
                "qmi-chip-id=%u,qmi-board-id=%u",
                static_cast<unsigned>(subven), static_cast<unsigned>(subdev), chip_id, board_id);
  return std::string(buf);
}

bool select_regdb(std::span<const uint8_t> board2, uint16_t subven, uint16_t subdev,
                  uint32_t chip_id, uint32_t board_id, BoardEntry &out) {
  const std::string exact = format_board_name(subven, subdev, chip_id, board_id);
  std::span<const uint8_t> data;
  if (find_board_entry(board2, 1u, exact, data)) {
    out = {exact, data, is_elf(data), false};
    return true;
  }
  if (find_board_entry(board2, 1u, "bus=pci", data)) {
    out = {"bus=pci", data, is_elf(data), true};
    return true;
  }
  return false;
}

bool select_bdf(std::span<const uint8_t> board2, uint16_t subven, uint16_t subdev,
                uint32_t chip_id, uint32_t board_id, BoardEntry &out) {
  if (subven == 0u || subdev == 0u) return false;
  const std::string exact = format_board_name(subven, subdev, chip_id, board_id);
  const std::string exact_v = exact + ",variant=";
  std::span<const uint8_t> data;
  /* linux-firmware WCN7850/hw2.0 matches either exact name or exact name with empty ",variant=".
   * Never silently fall back to generic reference boards or mismatched board IDs. */
  for (const auto &cand : {exact, exact_v}) {
    if (find_board_entry(board2, 0u, cand, data)) {
      if (data.size() > kMaxBdfBytes) return false;
      out = {cand, data, is_elf(data), false};
      return true;
    }
  }
  return false;
}

} // namespace qca
