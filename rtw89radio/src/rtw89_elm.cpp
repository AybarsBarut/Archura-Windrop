// SPDX-License-Identifier: BSD-3-Clause OR GPL-2.0-only
#include "rtw89_elm.h"

#include <algorithm>
#include <utility>

namespace rtw89 {
namespace {

constexpr std::uint32_t kElmFirst = static_cast<std::uint32_t>(ElmId::BbReg);
constexpr std::uint32_t kElmLast = static_cast<std::uint32_t>(ElmId::RadioB);
constexpr std::size_t kNctlSlot = 4;
constexpr std::size_t kRadioFirstSlot = 2;
constexpr std::uint32_t kTargetMask = 0x0fffffffu;
constexpr std::uint32_t kRfeMask = 0x00ff0000u;
constexpr std::uint32_t kCvMask = 0x000000ffu;
constexpr std::uint8_t kHeadlineValid = 0xf;
constexpr std::uint8_t kCondBranchIf = 0x8;
constexpr std::uint8_t kCondBranchElif = 0x9;
constexpr std::uint8_t kCondBranchElse = 0xa;
constexpr std::uint8_t kCondBranchEnd = 0xb;
constexpr std::uint8_t kCondCheck = 0x4;
constexpr std::uint8_t kCondDontCare = 0xff;

[[nodiscard]] std::uint32_t le32(const std::uint8_t *p) noexcept {
  return static_cast<std::uint32_t>(p[0]) |
         (static_cast<std::uint32_t>(p[1]) << 8) |
         (static_cast<std::uint32_t>(p[2]) << 16) |
         (static_cast<std::uint32_t>(p[3]) << 24);
}

void set_detail(std::string *detail, const char *message) {
  if (detail != nullptr) *detail = message;
}

[[nodiscard]] ElmError fail(ElmError error, std::string *detail, const char *message) {
  set_detail(detail, message);
  return error;
}

[[nodiscard]] bool is_supported_id(std::uint32_t id) noexcept {
  return (id >= kElmFirst && id <= kElmLast) || id == static_cast<std::uint32_t>(ElmId::RfNctl);
}

[[nodiscard]] std::size_t slot_for_id(std::uint32_t id, std::uint8_t radio_index) noexcept {
  if (id == static_cast<std::uint32_t>(ElmId::RfNctl)) return kNctlSlot;
  if (id >= static_cast<std::uint32_t>(ElmId::RadioA)) return kRadioFirstSlot + radio_index;
  return static_cast<std::size_t>(id - kElmFirst);
}

[[nodiscard]] std::uint8_t condition(std::uint32_t address) noexcept {
  return static_cast<std::uint8_t>(address >> 28);
}

[[nodiscard]] std::uint32_t target(std::uint32_t address) noexcept {
  return address & kTargetMask;
}

[[nodiscard]] std::uint32_t compare(std::uint8_t rfe, std::uint8_t cv) noexcept {
  return (static_cast<std::uint32_t>(rfe) << 16) | cv;
}

// This is rtw89_phy_sel_headline() from phy.c.  The last matching entry wins
// in fallback cases, just as Linux's >= cv_max comparison does.
[[nodiscard]] bool select_headline(const std::vector<ElmRegister> &records,
                                   std::uint8_t rfe, std::uint8_t cv,
                                   ElmMetadata &metadata) {
  std::size_t headline_size = 0;
  while (headline_size < records.size() &&
         condition(records[headline_size].address) == kHeadlineValid) {
    ++headline_size;
  }
  metadata.headline_size = headline_size;
  metadata.has_headline = headline_size != 0;
  metadata.headline_index = 0;
  metadata.headline_target = 0;
  if (headline_size == 0) return true;

  const auto find_target = [&](std::uint32_t wanted) {
    for (std::size_t i = 0; i < headline_size; ++i) {
      if (target(records[i].address) == wanted) {
        metadata.headline_index = i;
        metadata.headline_target = wanted;
        return true;
      }
    }
    return false;
  };
  if (find_target(compare(rfe, cv)) || find_target(compare(rfe, kCondDontCare))) {
    return true;
  }

  bool matched = false;
  std::uint8_t cv_max = 0;
  for (std::size_t i = 0; i < headline_size; ++i) {
    const std::uint32_t address = records[i].address;
    const std::uint8_t rfe_parameter = static_cast<std::uint8_t>((address & kRfeMask) >> 16);
    const std::uint8_t cv_parameter = static_cast<std::uint8_t>(address & kCvMask);
    if (rfe_parameter == rfe && cv_parameter >= cv_max) {
      cv_max = cv_parameter;
      metadata.headline_index = i;
      metadata.headline_target = target(address);
      matched = true;
    }
  }
  if (matched) return true;

  for (std::size_t i = 0; i < headline_size; ++i) {
    const std::uint32_t address = records[i].address;
    const std::uint8_t rfe_parameter = static_cast<std::uint8_t>((address & kRfeMask) >> 16);
    const std::uint8_t cv_parameter = static_cast<std::uint8_t>(address & kCvMask);
    if (rfe_parameter == kCondDontCare && cv_parameter >= cv_max) {
      cv_max = cv_parameter;
      metadata.headline_index = i;
      metadata.headline_target = target(address);
      matched = true;
    }
  }
  return matched;
}

[[nodiscard]] ElmError filter_records(ElmElement &element, std::uint8_t rfe,
                                      std::uint8_t cv, std::string *detail) {
  element.metadata.rfe_type = rfe;
  element.metadata.cv = cv;
  if (!select_headline(element.raw_entries, rfe, cv, element.metadata)) {
    return fail(ElmError::InvalidHeadline, detail,
                "PHY ELM has no headline matching RFE type or silicon cut");
  }

  const std::size_t first_config = element.metadata.headline_size;
  const std::uint32_t config_target = element.raw_entries.empty()
                                          ? 0
                                          : target(element.raw_entries[element.metadata.headline_index].address);
  element.metadata.config_target = config_target;
  bool is_matched = true;
  bool target_found = false;
  bool branch_active = false;
  std::uint32_t branch_target = 0;

  for (std::size_t i = first_config; i < element.raw_entries.size(); ++i) {
    const ElmRegister &record = element.raw_entries[i];
    const std::uint8_t cond = condition(record.address);
    switch (cond) {
    case kCondBranchIf:
    case kCondBranchElif:
      element.metadata.has_conditions = true;
      ++element.metadata.conditional_record_count;
      branch_target = target(record.address);
      branch_active = true;
      break;
    case kCondBranchElse:
      element.metadata.has_conditions = true;
      ++element.metadata.conditional_record_count;
      if (!branch_active || !target_found) {
        return fail(ElmError::InvalidCondition, detail,
                    "PHY ELM ELSE appears before a matching CHECK");
      }
      is_matched = false;
      break;
    case kCondBranchEnd:
      element.metadata.has_conditions = true;
      ++element.metadata.conditional_record_count;
      is_matched = true;
      target_found = false;
      branch_active = false;
      break;
    case kCondCheck:
      element.metadata.has_conditions = true;
      ++element.metadata.conditional_record_count;
      if (!branch_active) {
        return fail(ElmError::InvalidCondition, detail,
                    "PHY ELM CHECK appears outside a conditional branch");
      }
      if (target_found) {
        is_matched = false;
      } else if (branch_target == config_target) {
        is_matched = true;
        target_found = true;
      } else {
        is_matched = false;
        target_found = false;
      }
      break;
    default:
      if (is_matched) element.selected_entries.push_back(record);
      break;
    }
  }
  return ElmError::None;
}

} // namespace

const char *elm_error_string(ElmError error) noexcept {
  switch (error) {
  case ElmError::None:
    return "ok";
  case ElmError::MissingElement:
    return "required PHY ELM is missing";
  case ElmError::BadElement:
    return "invalid PHY ELM";
  case ElmError::InvalidRegisterTable:
    return "PHY ELM register table is not a sequence of 8-byte records";
  case ElmError::InvalidRadioIndex:
    return "PHY ELM radio index is outside RTL8922AE range";
  case ElmError::InvalidHeadline:
    return "PHY ELM headline is invalid or has no matching case";
  case ElmError::InvalidCondition:
    return "PHY ELM conditional record sequence is invalid";
  }
  return "unknown PHY ELM error";
}

const ElmElement *ElmImage::selected_element(ElmId id) const noexcept {
  const auto numeric = static_cast<std::uint32_t>(id);
  if (!is_supported_id(numeric)) return nullptr;
  if (id == ElmId::RadioA || id == ElmId::RadioB) {
    for (std::size_t i = 0; i < 2; ++i) {
      const auto *radio = selected_radio(i);
      if (radio && radio->metadata.id == numeric) return radio;
    }
    return nullptr;
  }
  const std::size_t selected_index = selected[slot_for_id(numeric, 0)];
  if (selected_index == kNoElement || selected_index >= elements.size()) return nullptr;
  return &elements[selected_index];
}

const ElmElement *ElmImage::selected_radio(std::size_t radio_index) const noexcept {
  if (radio_index >= 2) return nullptr;
  const auto index = selected[kRadioFirstSlot + radio_index];
  return index < elements.size() ? &elements[index] : nullptr;
}

ElmError parse_elm(const FirmwareImage &image, const ElmParseOptions &options,
                  ElmImage &out, std::string *detail) {
  ElmImage parsed;
  for (std::size_t element_index = 0; element_index < image.elements.size(); ++element_index) {
    const FirmwareElement &source = image.elements[element_index];
    if (!is_supported_id(source.id)) continue;

    const auto payload = image.element_data(element_index);
    if (payload.empty() && source.size != 0) {
      return fail(ElmError::BadElement, detail, "PHY ELM payload is outside FirmwareImage");
    }
    if (source.size == 0) {
      return fail(ElmError::BadElement, detail, "PHY ELM payload is empty");
    }
    if (source.size % (sizeof(std::uint32_t) * 2) != 0) {
      return fail(ElmError::InvalidRegisterTable, detail,
                  "PHY ELM payload size is not divisible by a register pair");
    }

    ElmElement element;
    element.metadata.id = source.id;
    element.metadata.element_index = element_index;
    element.metadata.element_offset = source.offset;
    element.metadata.payload_offset = source.payload_offset;
    element.metadata.payload_size = source.size;
    std::copy_n(source.version, element.metadata.version.size(), element.metadata.version.begin());
    element.metadata.aid = source.aid;
    element.metadata.register_count = source.size / (sizeof(std::uint32_t) * 2);
    element.raw_entries.reserve(element.metadata.register_count);
    for (std::size_t i = 0; i < element.metadata.register_count; ++i) {
      const std::size_t offset = i * sizeof(std::uint32_t) * 2;
      element.raw_entries.push_back(ElmRegister{le32(payload.data() + offset),
                                                le32(payload.data() + offset + sizeof(std::uint32_t))});
    }

    if (source.id == static_cast<std::uint32_t>(ElmId::RadioA) ||
        source.id == static_cast<std::uint32_t>(ElmId::RadioB)) {
      // fw.h: u.reg2.idx is the first private header byte. fw.c puts
      // the table in that slot, but takes its RF path from the element ID.
      const auto header = image.bytes_at(source.offset, kFwElementHeaderSize);
      if (header.size() != kFwElementHeaderSize) {
        return fail(ElmError::BadElement, detail, "radio PHY ELM header is truncated");
      }
      element.metadata.radio_index = header[24];
      element.metadata.rf_path = static_cast<std::uint8_t>(source.id - static_cast<std::uint32_t>(ElmId::RadioA));
      if (element.metadata.radio_index > 1) {
        return fail(ElmError::InvalidRadioIndex, detail,
                    "radio PHY ELM index is outside RTL8922AE's two RF paths");
      }
    }

    const std::size_t parsed_index = parsed.elements.size();
    parsed.elements.push_back(std::move(element));
    const std::size_t slot = slot_for_id(source.id, parsed.elements.back().metadata.radio_index);
    // Linux keeps the first AID-compatible occurrence for each destination.
    if (parsed.selected[slot] == kNoElement && (source.aid == 0 || source.aid == options.aid)) {
      ElmElement &selected = parsed.elements[parsed_index];
      const ElmError filter_error =
          filter_records(selected, options.rfe_type, options.cv, detail);
      if (filter_error != ElmError::None) {
        if (detail) *detail += " (ELM " + std::to_string(source.id) + ", RFE " +
                               std::to_string(options.rfe_type) + ", CV " +
                               std::to_string(options.cv) + ')';
        return filter_error;
      }
      parsed.selected[slot] = parsed_index;
    }
  }

  // BB gain is optional in Linux. The pinned RTL8922A image includes it.
  for (const auto slot : {std::size_t{0}, kRadioFirstSlot, kRadioFirstSlot + 1}) {
    if (parsed.selected[slot] == kNoElement) {
      return fail(ElmError::MissingElement, detail,
                  "firmware has no AID-compatible BB/RF PHY ELM for RTL8922AE");
    }
  }
  out = std::move(parsed);
  return ElmError::None;
}

} // namespace rtw89
