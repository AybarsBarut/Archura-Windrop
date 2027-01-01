// SPDX-License-Identifier: GPL-2.0-only
/* Qualcomm WCN7850 firmware bundle loader and QCA-ATH12K-BOARD parser.
 * Container format matches Linux ath12k_core_fetch_board_data_api_n() and
 * QcProbe-Win10-WCN785 (commit 1841fbea, BSD-3-Clause-Clear). */
#pragma once

#include <cstdint>
#include <span>
#include <string>
#include <vector>

namespace qca {

struct FirmwareBundle {
  std::vector<uint8_t> amss;    /* Full amss.bin (first 512 KiB = SBL) */
  std::vector<uint8_t> m3;      /* m3.bin */
  std::vector<uint8_t> board2;  /* board-2.bin (QCA-ATH12K-BOARD container) */
};

struct BoardEntry {
  std::string matched_name;
  std::span<const uint8_t> data;
  bool is_elf = false;
  bool used_fallback = false;
};

/* Load amss.bin, m3.bin, and board-2.bin from `fw_dir` and validate headers. */
bool load_firmware_bundle(const std::string &fw_dir, FirmwareBundle &out, std::string &error);

/* Search a QCA-ATH12K-BOARD container (ie_match: 0 = board data, 1 = regdb). */
bool find_board_entry(std::span<const uint8_t> board2, uint32_t ie_match,
                      const std::string &exact_name, std::span<const uint8_t> &data_out);

/* Build standard PCI board name used by ath12k/QcProbe. */
std::string format_board_name(uint16_t subven, uint16_t subdev, uint32_t chip_id,
                              uint32_t board_id);

/* Locate regdb (exact name -> "bus=pci") inside board-2.bin. */
bool select_regdb(std::span<const uint8_t> board2, uint16_t subven, uint16_t subdev,
                  uint32_t chip_id, uint32_t board_id, BoardEntry &out);

/* WCN7850 boards allowed for automatic takeover. Each has an exact BDF entry in
 * linux-firmware ath12k/WCN7850/hw2.0/board-2.bin (qmi-chip-id=2,qmi-board-id=255):
 *   105B:E0F7  PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B (MSI MS-7E59 / NCM865)
 *   1EAC:8000  PCI\VEN_17CB&DEV_1107&SUBSYS_80001EAC (ASUS TUF GAMING B650M-E, experimental)
 *   17AA:E0E6  PCI\VEN_17CB&DEV_1107&SUBSYS_E0E617AA (Lenovo ThinkPad T14s Gen 6 / NCM825, experimental) */
struct BoardId {
  uint16_t subven;
  uint16_t subdev;
};
constexpr BoardId kVerifiedBoards[] = {
    {0x105Bu, 0xE0F7u},
    {0x1EACu, 0x8000u},
    {0x17AAu, 0xE0E6u},
};
constexpr const char *kVerifiedBoardList = "105B:E0F7, 1EAC:8000, 17AA:E0E6";

constexpr bool is_verified_board(uint16_t subven, uint16_t subdev) {
  for (const auto &b : kVerifiedBoards) {
    if (b.subven == subven && b.subdev == subdev) return true;
  }
  return false;
}

/* Locate exact OEM BDF inside board-2.bin (exact name or exact + ",variant=").
 * Refuses silent fallback to generic reference boards or mismatched board IDs. */
bool select_bdf(std::span<const uint8_t> board2, uint16_t subven, uint16_t subdev,
                uint32_t chip_id, uint32_t board_id, BoardEntry &out);

} // namespace qca
