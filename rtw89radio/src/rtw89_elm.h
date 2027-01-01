// SPDX-License-Identifier: BSD-3-Clause OR GPL-2.0-only
#pragma once

#include "rtw89_fw.h"

#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace rtw89 {

// The four PHY tables and the NCTL calibration program used by RTL8922AE.
enum class ElmId : std::uint32_t {
  BbReg = 2,
  BbGain = 3,
  RadioA = 4,
  RadioB = 5,
  RfNctl = 8,
};

enum class ElmError {
  None,
  MissingElement,
  BadElement,
  InvalidRegisterTable,
  InvalidRadioIndex,
  InvalidHeadline,
  InvalidCondition,
};

[[nodiscard]] const char *elm_error_string(ElmError error) noexcept;

struct ElmParseOptions {
  // These are the values used by rtw89_phy_init_reg().
  std::uint8_t rfe_type = 0;
  std::uint8_t cv = 0;
  std::uint16_t aid = 0;
};

struct ElmRegister {
  std::uint32_t address = 0;
  std::uint32_t data = 0;
};

struct ElmMetadata {
  std::uint32_t id = 0;
  std::size_t element_index = kNoElement;
  std::uint32_t element_offset = 0;
  std::uint32_t payload_offset = 0;
  std::uint32_t payload_size = 0;
  std::array<std::uint8_t, 4> version{};
  std::uint16_t aid = 0;
  std::uint8_t radio_index = 0;
  std::uint8_t rf_path = 0;
  std::uint8_t rfe_type = 0;
  std::uint8_t cv = 0;
  std::size_t register_count = 0;

  // Linux calls the leading 0xf... records the headline.  headline_index is
  // the selected headline record; headline_target is its low 28-bit target.
  std::size_t headline_size = 0;
  std::size_t headline_index = 0;
  std::uint32_t headline_target = 0;
  std::uint32_t config_target = 0;
  bool has_headline = false;
  bool has_conditions = false;
  std::size_t conditional_record_count = 0;
};

struct ElmElement {
  ElmMetadata metadata{};
  std::vector<ElmRegister> raw_entries;
  std::vector<ElmRegister> selected_entries;
};

struct ElmImage {
  // Raw occurrences are retained in source order, including unused variants.
  std::vector<ElmElement> elements;

  // BB register, BB gain, RF radio index 0 and 1, and NCTL, respectively.
  std::array<std::size_t, 5> selected{
      {kNoElement, kNoElement, kNoElement, kNoElement, kNoElement}};

  [[nodiscard]] const ElmElement *selected_element(ElmId id) const noexcept;
  [[nodiscard]] const ElmElement *selected_radio(std::size_t radio_index) const noexcept;
};

// Parse and select RTL8922AE PHY ELMs from an already parsed MFW image.  The
// raw register vectors are copied from FirmwareImage so the result remains
// independent of any later image lifetime or mutation.
[[nodiscard]] ElmError parse_elm(const FirmwareImage &image,
                                 const ElmParseOptions &options,
                                 ElmImage &out,
                                 std::string *detail = nullptr);

// Convenience overload using the silicon cut selected by FirmwareImage.
[[nodiscard]] inline ElmError parse_elm(const FirmwareImage &image,
                                        std::uint8_t rfe_type,
                                        std::uint16_t aid,
                                        ElmImage &out,
                                        std::string *detail = nullptr) {
  return parse_elm(image, ElmParseOptions{rfe_type, image.requested_cv, aid}, out, detail);
}

// Convenience overload for the common RTL8922AE AID-agnostic path.
[[nodiscard]] inline ElmError parse_elm(const FirmwareImage &image,
                                        std::uint8_t rfe_type,
                                        ElmImage &out,
                                        std::string *detail = nullptr) {
  return parse_elm(image, ElmParseOptions{rfe_type, image.selected_cv, 0}, out, detail);
}

} // namespace rtw89
