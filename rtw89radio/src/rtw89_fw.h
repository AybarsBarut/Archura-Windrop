// SPDX-License-Identifier: BSD-3-Clause OR GPL-2.0-only
#pragma once

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <span>
#include <string>
#include <string_view>
#include <vector>

namespace rtw89 {

// mac.h: RTW89_ERROR_SCENARIO and MAC_AX_ERR_L2_ERR_AH_HCI.
constexpr std::string_view firmware_halt_reason(uint32_t report) {
  switch (report >> 28) {
  case 1:
    if ((report & 0x0fffffffu) == 0x2010u) return "RXI300 / HCI address hole";
    return "RXI300";
  case 2: return "WCPU CPU exception";
  case 3: return "WCPU assertion";
  default: return "SER";
  }
}

constexpr std::uint8_t kMfwSignature = 0xff;
constexpr std::uint8_t kBoardElementSignature = 0xfe;
constexpr std::size_t kMfwInfoSize = 16;
constexpr std::size_t kMfwHeaderSize = 16;
constexpr std::size_t kFwElementHeaderSize = 32;
constexpr std::size_t kFwElementAlignment = 16;
constexpr std::size_t kFwdlSectionMax = 10;
constexpr std::size_t kFwdlSectionChecksumSize = 8;
constexpr std::size_t kFwdlDefaultPartSize = 2020;
constexpr std::size_t kNoElement = static_cast<std::size_t>(-1);

enum class FirmwareType : std::uint8_t {
  Normal = 1,
  Wowlan = 3,
  NormalCe = 5,
  NormalB = 14,
  WowlanB = 15,
  Bbmcu0 = 64,
  Bbmcu1 = 65,
  LogFormat = 255,
};

enum class FirmwareError {
  None,
  Empty,
  Truncated,
  BadMfwHeader,
  NoMatchingFirmware,
  BadFirmwareHeader,
  UnsupportedHeaderVersion,
  BadSection,
  BadElement,
  FileOpen,
  FileRead,
};

struct MfwEntry {
  std::uint8_t cv = 0;
  FirmwareType type = FirmwareType::Normal;
  std::uint8_t mp = 0;
  std::uint32_t offset = 0;
  std::uint32_t size = 0;
};

struct FirmwareSection {
  std::uint8_t type = 0;
  bool checksum = false;
  bool redownload = false;
  bool ignore = false;
  std::uint32_t download_address = 0;
  std::uint32_t payload_offset = 0;
  std::uint32_t payload_size = 0;
  std::uint32_t mssc_size = 0;
  std::uint32_t mssc = 0;
};

struct FirmwareElement {
  std::uint32_t id = 0;
  std::uint32_t offset = 0;
  std::uint32_t size = 0;
  std::uint32_t payload_offset = 0;
  std::uint8_t version[4]{};
  std::uint16_t aid = 0;
  // BBMCU elements carry the silicon cut at the beginning of their payload.
  std::uint8_t cv = 0;
};

struct FwDownloadChunk {
  std::size_t section_index = 0;
  std::uint32_t download_address = 0;
  std::uint32_t section_offset = 0;
  std::uint32_t payload_offset = 0;
  std::uint32_t size = 0;
};

struct FirmwareImage {
  std::filesystem::path source;
  std::vector<std::uint8_t> bytes;
  std::vector<MfwEntry> mfw_entries;
  std::vector<FirmwareSection> sections;
  std::vector<FirmwareElement> elements;
  std::vector<FwDownloadChunk> chunks;
  std::size_t selected_mfw_entry = 0;
  std::size_t selected_offset = 0;
  std::size_t selected_size = 0;
  std::size_t element_offset = 0;
  std::size_t bbmcu0_element = kNoElement;
  std::size_t header_length = 0;
  std::size_t dynamic_header_length = 0;
  std::size_t part_size = kFwdlDefaultPartSize;
  std::uint8_t requested_cv = 0;
  std::uint8_t selected_cv = 0;
  std::uint8_t header_version = 0;
  std::uint8_t section_count = 0;
  bool dynamic_header = false;
  bool dsp_checksum = false;
  std::uint8_t major_version = 0;
  std::uint8_t minor_version = 0;
  std::uint8_t sub_version = 0;
  std::uint8_t subindex = 0;
  std::uint32_t commit_id = 0;
  std::uint16_t build_year = 0;
  std::uint8_t build_month = 0;
  std::uint8_t build_date = 0;
  std::uint8_t build_hour = 0;
  std::uint8_t build_minute = 0;
  std::uint16_t command_version = 0;

  [[nodiscard]] std::span<const std::uint8_t> selected_firmware() const noexcept;
  [[nodiscard]] std::span<const std::uint8_t> bytes_at(std::size_t offset,
                                                       std::size_t size) const noexcept;
  [[nodiscard]] std::span<const std::uint8_t> section_data(std::size_t index) const noexcept;
  [[nodiscard]] std::span<const std::uint8_t> element_data(std::size_t index) const noexcept;
};

[[nodiscard]] const char *firmware_error_string(FirmwareError error) noexcept;

// Parse one complete linux-firmware rtw8922a container. The output owns a
// copy of bytes so section and element views remain valid for its lifetime.
[[nodiscard]] FirmwareError parse_firmware(std::span<const std::uint8_t> bytes,
                                           std::uint8_t device_cv,
                                           FirmwareImage &out,
                                           std::string *detail = nullptr);

[[nodiscard]] FirmwareError load_firmware(const std::filesystem::path &path,
                                          std::uint8_t device_cv,
                                          FirmwareImage &out,
                                          std::string *detail = nullptr);

// Select the newest usable file in the order used by the Phase 1 bring-up:
// rtw8922a_fw-4.bin ... rtw8922a_fw-1.bin, then rtw8922a_fw.bin.
[[nodiscard]] FirmwareError select_firmware(const std::filesystem::path &directory,
                                            std::uint8_t device_cv,
                                            FirmwareImage &out,
                                            std::string *detail = nullptr);

[[nodiscard]] inline FirmwareError select_firmware_for_cv(
    const std::filesystem::path &directory, std::uint8_t device_cv, FirmwareImage &out,
    std::string *detail = nullptr) {
  return select_firmware(directory, device_cv, out, detail);
}

// Build the header packet consumed by the FWDL H2C path. It copies the
// selected v0/v1 header and sets the Linux reference part-size field.
[[nodiscard]] FirmwareError build_fwdl_header(const FirmwareImage &image,
                                              std::vector<std::uint8_t> &header,
                                              std::string *detail = nullptr);

// Same header as build_fwdl_header, prefixed by the 8-byte FWDL H2C command
// header from fw.c (FWCMD_TYPE_H2C, MAC, FWDL, FWHDR_DL).
[[nodiscard]] FirmwareError build_fwdl_h2c_header(const FirmwareImage &image,
                                                  std::uint32_t sequence,
                                                  std::vector<std::uint8_t> &packet,
                                                  std::string *detail = nullptr);

// Parse the selected BBMCU0 element from an already-parsed FirmwareImage
// into a standalone FirmwareImage ready for FWDL.
[[nodiscard]] FirmwareError parse_bbmcu0(const FirmwareImage &image,
                                         FirmwareImage &out,
                                         std::string *detail = nullptr);

// Run the no-hardware parser and descriptor checks. Returns zero on success;
// failures are printed to stdout for use by the CMake/CTest executable.
int run_firmware_selftest(const std::filesystem::path &firmware_directory);

} // namespace rtw89
