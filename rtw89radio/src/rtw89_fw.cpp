// SPDX-License-Identifier: BSD-3-Clause OR GPL-2.0-only
#include "rtw89_fw.h"

#include <algorithm>
#include <array>
#include <fstream>
#include <iostream>
#include <limits>
#include <sstream>

namespace rtw89 {
namespace {

constexpr std::uint32_t kSectionTypeSecurity = 9;

[[nodiscard]] std::uint16_t le16(const std::uint8_t *p) noexcept {
  return static_cast<std::uint16_t>(p[0]) |
         static_cast<std::uint16_t>(static_cast<std::uint16_t>(p[1]) << 8);
}

[[nodiscard]] std::uint32_t le32(const std::uint8_t *p) noexcept {
  return static_cast<std::uint32_t>(p[0]) |
         (static_cast<std::uint32_t>(p[1]) << 8) |
         (static_cast<std::uint32_t>(p[2]) << 16) |
         (static_cast<std::uint32_t>(p[3]) << 24);
}

void put_le16(std::uint8_t *p, std::uint16_t value) noexcept {
  p[0] = static_cast<std::uint8_t>(value);
  p[1] = static_cast<std::uint8_t>(value >> 8);
}

[[nodiscard]] std::size_t align16(std::size_t value) noexcept {
  return (value + (kFwElementAlignment - 1)) & ~(kFwElementAlignment - 1);
}

[[nodiscard]] bool range_ok(std::size_t offset, std::size_t size,
                            std::size_t total) noexcept {
  return offset <= total && size <= total - offset;
}

void set_detail(std::string *detail, const char *message) {
  if (detail != nullptr) {
    *detail = message;
  }
}

void set_detail(std::string *detail, const std::string &message) {
  if (detail != nullptr) {
    *detail = message;
  }
}

[[nodiscard]] FirmwareError fail(FirmwareError error, std::string *detail,
                                 const char *message) {
  set_detail(detail, message);
  return error;
}

[[nodiscard]] FirmwareError fail(FirmwareError error, std::string *detail,
                                 const std::string &message) {
  set_detail(detail, message);
  return error;
}

[[nodiscard]] FirmwareType type_from_byte(std::uint8_t type) noexcept {
  return static_cast<FirmwareType>(type);
}

[[nodiscard]] bool is_normal(const MfwEntry &entry) noexcept {
  return entry.type == FirmwareType::Normal && entry.mp == 0;
}

[[nodiscard]] std::string file_name(unsigned suffix) {
  std::ostringstream name;
  name << "rtw8922a_fw";
  if (suffix != 0) {
    name << '-' << suffix;
  }
  name << ".bin";
  return name.str();
}

// Parse one standalone FWDL firmware suit located at [fw, fw + suit_size)
// inside `out.bytes`, populating header metadata, sections, and download chunks.
[[nodiscard]] FirmwareError parse_suit_in_bytes(std::size_t fw,
                                                std::size_t suit_size,
                                                FirmwareImage &out,
                                                std::string *detail) {
  const std::uint8_t *bytes = out.bytes.data();
  const std::size_t fw_end = fw + suit_size;
  if (suit_size < 32 || !range_ok(fw, suit_size, out.bytes.size())) {
    return fail(FirmwareError::BadFirmwareHeader, detail, "firmware entry is too short");
  }
  const std::uint32_t w3 = le32(bytes + fw + 12);
  out.header_version = static_cast<std::uint8_t>(w3 >> 24);
  const std::uint32_t w1 = le32(bytes + fw + 4);
  out.major_version = static_cast<std::uint8_t>(w1 & 0xffu);
  out.minor_version = static_cast<std::uint8_t>((w1 >> 8) & 0xffu);
  out.sub_version = static_cast<std::uint8_t>((w1 >> 16) & 0xffu);
  out.subindex = static_cast<std::uint8_t>((w1 >> 24) & 0xffu);
  out.commit_id = le32(bytes + fw + 8);
  const std::uint32_t w4 = le32(bytes + fw + 16);
  out.build_month = static_cast<std::uint8_t>(w4 & 0xffu);
  out.build_date = static_cast<std::uint8_t>((w4 >> 8) & 0xffu);
  out.build_hour = static_cast<std::uint8_t>((w4 >> 16) & 0xffu);
  out.build_minute = static_cast<std::uint8_t>((w4 >> 24) & 0xffu);
  const std::uint32_t w5 = le32(bytes + fw + 20);
  out.build_year = static_cast<std::uint16_t>(w5 & 0xffffu);
  out.command_version = static_cast<std::uint16_t>(w3 & 0xffffu);
  const std::uint32_t w6 = le32(bytes + fw + 24);
  const std::uint32_t w7 = le32(bytes + fw + 28);
  const std::size_t section_count = (w6 >> 8) & 0xffu;
  if (section_count == 0 || section_count > kFwdlSectionMax) {
    return fail(FirmwareError::BadFirmwareHeader, detail, "FWDL section count is invalid");
  }
  out.section_count = static_cast<std::uint8_t>(section_count);
  out.part_size = w7 & 0xffffu;
  if (out.part_size == 0) {
    out.part_size = kFwdlDefaultPartSize;
  }
  out.dynamic_header = (w7 & (1u << 16)) != 0;
  out.dsp_checksum = (out.header_version == 1) && ((w6 & (1u << 24)) != 0);

  std::size_t base_header = 0;
  if (out.header_version == 0) {
    base_header = 32 + section_count * 16;
    out.header_length = (w3 >> 16) & 0xffu;
    if (out.header_length == 0) {
      out.header_length = base_header;
    }
    out.dynamic_header_length = 0;
  } else if (out.header_version == 1) {
    if (suit_size < 48) {
      return fail(FirmwareError::BadFirmwareHeader, detail, "v1 FWDL header is truncated");
    }
    base_header = 48 + section_count * 16;
    out.header_length = (w5 >> 16) & 0xffffu;
    if (out.header_length == 0) {
      return fail(FirmwareError::BadFirmwareHeader, detail, "v1 FWDL header length is zero");
    }
    if (out.dynamic_header) {
      if (!range_ok(fw + base_header, 8, fw_end)) {
        return fail(FirmwareError::Truncated, detail, "dynamic FWDL header is truncated");
      }
      out.dynamic_header_length = le32(bytes + fw + base_header);
      if (out.dynamic_header_length < 8) {
        return fail(FirmwareError::BadFirmwareHeader, detail,
                    "dynamic FWDL header length is too small");
      }
    } else {
      out.dynamic_header_length = 0;
    }
  } else {
    return fail(FirmwareError::UnsupportedHeaderVersion, detail,
                "FWDL header version is not v0 or v1");
  }
  if (out.header_length < base_header || out.header_length > suit_size ||
      out.dynamic_header_length > out.header_length - base_header) {
    return fail(FirmwareError::BadFirmwareHeader, detail,
                "FWDL header length does not cover its section table");
  }

  out.sections.clear();
  out.sections.reserve(section_count);
  std::size_t section_payload = fw + out.header_length;
  std::size_t last_security = kNoElement;
  for (std::size_t i = 0; i < section_count; ++i) {
    const std::size_t section_header = fw + (out.header_version == 0 ? 32 : 48) + i * 16;
    if (!range_ok(section_header, 16, fw_end)) {
      return fail(FirmwareError::Truncated, detail, "FWDL section table is truncated");
    }
    const std::uint32_t section_w1 = le32(bytes + section_header + 4);
    FirmwareSection section{};
    section.type = static_cast<std::uint8_t>((section_w1 >> 24) & 0x0f);
    section.checksum = (section_w1 & (1u << 28)) != 0;
    section.redownload = (section_w1 & (1u << 29)) != 0;
    section.download_address = le32(bytes + section_header) &
                               (out.header_version == 0 ? 0x1fffffffu : 0xffffffffu);
    section.payload_size = section_w1 & 0x00ffffffu;
    if (section.checksum) {
      if (section.payload_size > std::numeric_limits<std::uint32_t>::max() -
                                    kFwdlSectionChecksumSize) {
        return fail(FirmwareError::BadSection, detail, "FWDL section size overflows");
      }
      section.payload_size += static_cast<std::uint32_t>(kFwdlSectionChecksumSize);
    }
    const std::uint32_t mssc_word = le32(bytes + section_header + 8);
    section.mssc = out.header_version == 1 ? (mssc_word & 0xffu) : mssc_word;
    if (!range_ok(section_payload, section.payload_size, fw_end)) {
      return fail(FirmwareError::BadSection, detail, "FWDL section payload is truncated");
    }
    section.payload_offset = static_cast<std::uint32_t>(section_payload);
    if (section.type == kSectionTypeSecurity && section.mssc != 0) {
      last_security = i;
    }
    out.sections.push_back(section);
    section_payload += section.payload_size;
  }

  // Matches __parse_security_section() / __parse_formatted_mssc() in fw.c:
  // account for MSS pools after security sections and mark duplicate formatted
  // security sections as ignored so header/main download skip them.
  bool secure_section_exist = false;
  if (last_security != kNoElement) {
    std::size_t cursor = fw + out.header_length;
    std::vector<std::size_t> security_indices;
    for (std::size_t i = 0; i < out.sections.size(); ++i) {
      FirmwareSection &section = out.sections[i];
      section.payload_offset = static_cast<std::uint32_t>(cursor);
      cursor += section.payload_size;
      if (section.type != kSectionTypeSecurity || section.mssc == 0) {
        continue;
      }
      security_indices.push_back(i);
      std::size_t pool_size = static_cast<std::size_t>(section.mssc) * 512u;
      if (section.mssc == 0xffu) {
        static constexpr std::array<std::uint8_t, 8> kMssSignature = {
            'M', 'S', 'S', 'K', 'P', 'O', 'O', 'L'};
        if (!range_ok(cursor, 32, fw_end) ||
            !std::equal(kMssSignature.begin(), kMssSignature.end(), bytes + cursor)) {
          return fail(FirmwareError::BadSection, detail, "formatted MSS pool is invalid");
        }
        const std::uint32_t key_raw_offset = le32(bytes + cursor + 12);
        const std::uint16_t keypair_num = le16(bytes + cursor + 22);
        if (key_raw_offset < 32) {
          return fail(FirmwareError::BadSection, detail, "formatted MSS key offset is invalid");
        }
        std::uint32_t key_sign_len = le16(bytes + section.payload_offset + 60) >> 2;
        if (key_sign_len == 0) {
          key_sign_len = 512;
        }
        if (out.dsp_checksum) {
          key_sign_len += static_cast<std::uint32_t>(kFwdlSectionChecksumSize);
        }
        pool_size = static_cast<std::size_t>(key_raw_offset) +
                    static_cast<std::size_t>(keypair_num) * key_sign_len;
        if (secure_section_exist) {
          section.ignore = true;
        } else {
          secure_section_exist = true;
        }
      } else if (out.dsp_checksum) {
        pool_size += static_cast<std::size_t>(section.mssc) * kFwdlSectionChecksumSize;
      }
      if (!range_ok(cursor, pool_size, fw_end)) {
        return fail(FirmwareError::BadSection, detail, "MSS pool extends beyond firmware entry");
      }
      section.mssc_size = static_cast<std::uint32_t>(pool_size);
      cursor += pool_size;
    }
    if (cursor < fw_end && !security_indices.empty()) {
      FirmwareSection &tail = out.sections[security_indices.back()];
      tail.mssc_size += static_cast<std::uint32_t>(fw_end - cursor);
      cursor = fw_end;
    }
    if (cursor != fw_end) {
      return fail(FirmwareError::BadSection, detail,
                  "FWDL sections and security pools do not consume the entry");
    }
  } else if (section_payload != fw_end) {
    return fail(FirmwareError::BadSection, detail,
                "FWDL sections do not consume the selected firmware entry");
  }

  out.chunks.clear();
  for (std::size_t i = 0; i < out.sections.size(); ++i) {
    const FirmwareSection &section = out.sections[i];
    if (section.ignore) {
      continue;
    }
    std::uint32_t remaining = section.payload_size;
    std::uint32_t section_offset = 0;
    while (remaining != 0) {
      const std::uint32_t chunk_size = static_cast<std::uint32_t>(
          std::min<std::size_t>(remaining, out.part_size));
      out.chunks.push_back(FwDownloadChunk{
          i, section.download_address, section_offset, section.payload_offset + section_offset,
          chunk_size});
      section_offset += chunk_size;
      remaining -= chunk_size;
    }
  }
  return FirmwareError::None;
}

} // namespace

std::span<const std::uint8_t> FirmwareImage::bytes_at(std::size_t offset,
                                                      std::size_t size) const noexcept {
  if (!range_ok(offset, size, bytes.size())) {
    return {};
  }
  return std::span<const std::uint8_t>(bytes.data() + offset, size);
}

std::span<const std::uint8_t> FirmwareImage::selected_firmware() const noexcept {
  return bytes_at(selected_offset, selected_size);
}

std::span<const std::uint8_t> FirmwareImage::section_data(std::size_t index) const noexcept {
  if (index >= sections.size()) {
    return {};
  }
  const FirmwareSection &section = sections[index];
  return bytes_at(section.payload_offset, section.payload_size);
}

std::span<const std::uint8_t> FirmwareImage::element_data(std::size_t index) const noexcept {
  if (index >= elements.size()) {
    return {};
  }
  const FirmwareElement &element = elements[index];
  return bytes_at(element.payload_offset, element.size);
}

const char *firmware_error_string(FirmwareError error) noexcept {
  switch (error) {
  case FirmwareError::None:
    return "ok";
  case FirmwareError::Empty:
    return "empty firmware";
  case FirmwareError::Truncated:
    return "truncated firmware";
  case FirmwareError::BadMfwHeader:
    return "invalid MFW header";
  case FirmwareError::NoMatchingFirmware:
    return "no firmware for requested silicon cut";
  case FirmwareError::BadFirmwareHeader:
    return "invalid FWDL header";
  case FirmwareError::UnsupportedHeaderVersion:
    return "unsupported FWDL header version";
  case FirmwareError::BadSection:
    return "invalid FWDL section";
  case FirmwareError::BadElement:
    return "invalid firmware element";
  case FirmwareError::FileOpen:
    return "could not open firmware file";
  case FirmwareError::FileRead:
    return "could not read firmware file";
  }
  return "unknown firmware error";
}

FirmwareError parse_firmware(std::span<const std::uint8_t> input,
                             std::uint8_t device_cv, FirmwareImage &out,
                             std::string *detail) {
  out = FirmwareImage{};
  out.requested_cv = device_cv;
  if (input.empty()) {
    return fail(FirmwareError::Empty, detail, "firmware buffer is empty");
  }
  if (input.size() < kMfwHeaderSize) {
    return fail(FirmwareError::Truncated, detail, "firmware is shorter than MFW header");
  }

  out.bytes.assign(input.begin(), input.end());
  const std::uint8_t *bytes = out.bytes.data();
  const std::size_t length = out.bytes.size();
  if (bytes[0] != kMfwSignature || bytes[2] != 0 || bytes[3] != 0) {
    return fail(FirmwareError::BadMfwHeader, detail, "MFW signature or reserved bytes mismatch");
  }

  const std::size_t entry_count = bytes[1];
  if (entry_count == 0 || !range_ok(kMfwHeaderSize,
                                    entry_count * kMfwInfoSize, length)) {
    return fail(FirmwareError::BadMfwHeader, detail, "MFW entry table is truncated");
  }
  out.mfw_entries.reserve(entry_count);
  for (std::size_t i = 0; i < entry_count; ++i) {
    const std::size_t offset = kMfwHeaderSize + i * kMfwInfoSize;
    MfwEntry entry{};
    entry.cv = bytes[offset];
    entry.type = type_from_byte(bytes[offset + 1]);
    entry.mp = bytes[offset + 2];
    entry.offset = le32(bytes + offset + 4);
    entry.size = le32(bytes + offset + 8);
    if (!range_ok(entry.offset, entry.size, length)) {
      return fail(FirmwareError::BadMfwHeader, detail, "MFW entry extends beyond the file");
    }
    out.mfw_entries.push_back(entry);
  }

  std::size_t chosen = out.mfw_entries.size();
  std::uint8_t chosen_cv = 0;
  for (std::size_t i = 0; i < out.mfw_entries.size(); ++i) {
    const MfwEntry &entry = out.mfw_entries[i];
    if (!is_normal(entry) || entry.cv > device_cv ||
        (chosen != out.mfw_entries.size() && entry.cv <= chosen_cv)) {
      continue;
    }
    chosen = i;
    chosen_cv = entry.cv;
  }
  if (chosen == out.mfw_entries.size()) {
    return fail(FirmwareError::NoMatchingFirmware, detail,
                "MFW has no normal entry at or below requested CV");
  }
  out.selected_mfw_entry = chosen;
  out.selected_offset = out.mfw_entries[chosen].offset;
  out.selected_size = out.mfw_entries[chosen].size;
  out.selected_cv = chosen_cv;

  const std::size_t mfw_end = static_cast<std::size_t>(
      out.mfw_entries.back().offset) + out.mfw_entries.back().size;
  out.element_offset = align16(mfw_end);
  if (out.element_offset > length) {
    return fail(FirmwareError::BadMfwHeader, detail, "ELM offset is beyond the file");
  }

  const FirmwareError suit_error =
      parse_suit_in_bytes(out.selected_offset, out.selected_size, out, detail);
  if (suit_error != FirmwareError::None) {
    return suit_error;
  }

  std::size_t element = out.element_offset;
  while (element < length) {
    if (length - element < kFwElementHeaderSize) {
      return fail(FirmwareError::BadElement, detail, "trailing ELM header is truncated");
    }
    const std::uint32_t id = le32(bytes + element);
    const std::uint32_t size = le32(bytes + element + 4);
    if (!range_ok(element + kFwElementHeaderSize, size, length)) {
      return fail(FirmwareError::BadElement, detail, "ELM payload extends beyond the file");
    }
    FirmwareElement elm{};
    elm.id = id;
    elm.offset = static_cast<std::uint32_t>(element);
    elm.size = size;
    elm.payload_offset = static_cast<std::uint32_t>(element + kFwElementHeaderSize);
    std::copy_n(bytes + element + 8, 4, elm.version);
    elm.aid = le16(bytes + element + 12);
    if ((id == 0 || id == 1) && size != 0) {
      // struct rtw89_fw_element_hdr::u.bbmcu.cv sits at byte 24 (after rsvd2).
      elm.cv = bytes[element + 24];
      if (id == 0 && out.bbmcu0_element == kNoElement && elm.cv <= device_cv) {
        // Linux's BBMCU recognizer takes the first equal-or-lower CV: these
        // elements are emitted in descending CV order by linux-firmware.
        out.bbmcu0_element = out.elements.size();
      }
    }
    out.elements.push_back(elm);
    const std::size_t unaligned_next = element + kFwElementHeaderSize + size;
    if (unaligned_next == length) {
      break;
    }
    element = align16(unaligned_next);
  }
  return FirmwareError::None;
}

FirmwareError load_firmware(const std::filesystem::path &path, std::uint8_t device_cv,
                            FirmwareImage &out, std::string *detail) {
  std::ifstream file(path, std::ios::binary);
  if (!file) {
    return fail(FirmwareError::FileOpen, detail, path.string());
  }
  file.seekg(0, std::ios::end);
  const std::streamoff end = file.tellg();
  if (end < 0 || static_cast<std::uintmax_t>(end) >
                     static_cast<std::uintmax_t>(std::numeric_limits<std::size_t>::max())) {
    return fail(FirmwareError::FileRead, detail, "firmware file size is invalid");
  }
  file.seekg(0, std::ios::beg);
  std::vector<std::uint8_t> bytes(static_cast<std::size_t>(end));
  if (!bytes.empty()) {
    file.read(reinterpret_cast<char *>(bytes.data()), static_cast<std::streamsize>(bytes.size()));
    if (!file) {
      return fail(FirmwareError::FileRead, detail, path.string());
    }
  }
  FirmwareError error = parse_firmware(bytes, device_cv, out, detail);
  if (error == FirmwareError::None) {
    out.source = path;
  }
  return error;
}

FirmwareError select_firmware(const std::filesystem::path &directory, std::uint8_t device_cv,
                              FirmwareImage &out, std::string *detail) {
  FirmwareError last = FirmwareError::NoMatchingFirmware;
  std::string last_detail;
  for (unsigned suffix = 4; suffix != 0; --suffix) {
    const std::filesystem::path path = directory / file_name(suffix);
    if (!std::filesystem::is_regular_file(path)) {
      continue;
    }
    FirmwareImage candidate;
    std::string candidate_detail;
    const FirmwareError error = load_firmware(path, device_cv, candidate, &candidate_detail);
    if (error == FirmwareError::None) {
      out = std::move(candidate);
      return FirmwareError::None;
    }
    last = error;
    last_detail = candidate_detail;
  }
  const std::filesystem::path path = directory / file_name(0);
  if (std::filesystem::is_regular_file(path)) {
    FirmwareImage candidate;
    std::string candidate_detail;
    const FirmwareError error = load_firmware(path, device_cv, candidate, &candidate_detail);
    if (error == FirmwareError::None) {
      out = std::move(candidate);
      return FirmwareError::None;
    }
    last = error;
    last_detail = candidate_detail;
  }
  if (detail != nullptr) {
    *detail = last_detail.empty() ? firmware_error_string(last) : last_detail;
  }
  return last;
}

FirmwareError build_fwdl_header(const FirmwareImage &image, std::vector<std::uint8_t> &header,
                                std::string *detail) {
  if (image.header_length == 0 || image.dynamic_header_length > image.header_length ||
      image.header_length > image.selected_size ||
      image.selected_offset > image.bytes.size() ||
      image.header_length > image.bytes.size() - image.selected_offset) {
    return fail(FirmwareError::BadFirmwareHeader, detail, "image has no complete FWDL header");
  }
  if (image.part_size > std::numeric_limits<std::uint16_t>::max()) {
    return fail(FirmwareError::BadFirmwareHeader, detail, "FWDL part size does not fit header field");
  }
  // Matches __rtw89_fw_download_hdr() in fw.c: exclude dynamic_hdr_len and
  // compact out ignored sections in v1 headers.
  const std::size_t copy_len = image.header_length - image.dynamic_header_length;
  const auto source = image.bytes_at(image.selected_offset, copy_len);
  header.assign(source.begin(), source.end());
  if (header.size() < 32) {
    return fail(FirmwareError::BadFirmwareHeader, detail, "FWDL header is shorter than w7");
  }
  put_le16(header.data() + 28, static_cast<std::uint16_t>(image.part_size));
  if (image.header_version == 1 && !image.sections.empty()) {
    const std::size_t table_offset = 48;
    std::size_t dst_sec = 0;
    for (std::size_t src_sec = 0; src_sec < image.sections.size(); ++src_sec) {
      if (image.sections[src_sec].ignore) {
        continue;
      }
      if (dst_sec != src_sec) {
        std::copy_n(header.data() + table_offset + src_sec * 16, 16,
                    header.data() + table_offset + dst_sec * 16);
      }
      ++dst_sec;
    }
    if (dst_sec < image.sections.size()) {
      header[25] = static_cast<std::uint8_t>(dst_sec); // FW_HDR_V1_W6_SEC_NUM
      header.resize(header.size() - (image.sections.size() - dst_sec) * 16);
    }
  }
  return FirmwareError::None;
}

FirmwareError parse_bbmcu0(const FirmwareImage &image, FirmwareImage &out,
                           std::string *detail) {
  out = FirmwareImage{};
  if (image.bbmcu0_element == kNoElement || image.bbmcu0_element >= image.elements.size()) {
    return fail(FirmwareError::NoMatchingFirmware, detail,
                "firmware image contains no matching BBMCU0 element");
  }
  const FirmwareElement &elm = image.elements[image.bbmcu0_element];
  const auto payload = image.element_data(image.bbmcu0_element);
  if (payload.empty()) {
    return fail(FirmwareError::BadElement, detail, "BBMCU0 element payload is empty");
  }
  out.source = image.source;
  out.bytes.assign(payload.begin(), payload.end());
  out.requested_cv = image.requested_cv;
  out.selected_cv = elm.cv;
  out.selected_offset = 0;
  out.selected_size = out.bytes.size();
  return parse_suit_in_bytes(0, out.bytes.size(), out, detail);
}

FirmwareError build_fwdl_h2c_header(const FirmwareImage &image, std::uint32_t sequence,
                                    std::vector<std::uint8_t> &packet,
                                    std::string *detail) {
  std::vector<std::uint8_t> header;
  const FirmwareError error = build_fwdl_header(image, header, detail);
  if (error != FirmwareError::None) {
    return error;
  }
  if (header.size() > 0x3fffu - 8u) {
    return fail(FirmwareError::BadFirmwareHeader, detail, "FWDL H2C header length is too large");
  }
  packet.assign(8 + header.size(), 0);
  // FIELD_PREP(H2C_HDR_CAT, 1) | FIELD_PREP(H2C_HDR_CLASS, 3), with
  // FWCMD_TYPE_H2C and FWHDR_DL function both zero.
  const std::uint32_t hdr0 = 0x0000000du | ((sequence & 0xffu) << 24);
  const std::uint32_t hdr1 = static_cast<std::uint32_t>(header.size() + 8u);
  packet[0] = static_cast<std::uint8_t>(hdr0);
  packet[1] = static_cast<std::uint8_t>(hdr0 >> 8);
  packet[2] = static_cast<std::uint8_t>(hdr0 >> 16);
  packet[3] = static_cast<std::uint8_t>(hdr0 >> 24);
  packet[4] = static_cast<std::uint8_t>(hdr1);
  packet[5] = static_cast<std::uint8_t>(hdr1 >> 8);
  packet[6] = static_cast<std::uint8_t>(hdr1 >> 16);
  packet[7] = static_cast<std::uint8_t>(hdr1 >> 24);
  std::copy(header.begin(), header.end(), packet.begin() + 8);
  return FirmwareError::None;
}

int run_firmware_selftest(const std::filesystem::path &directory) {
  int failures = 0;
  const auto check = [&failures](bool condition, const char *message) {
    if (!condition) {
      std::cout << "FAIL " << message << '\n';
      ++failures;
    } else {
      std::cout << "ok   " << message << '\n';
    }
  };

  for (unsigned suffix = 0; suffix <= 4; ++suffix) {
    const std::filesystem::path path = directory / file_name(suffix);
    FirmwareImage image;
    std::string detail;
    const FirmwareError error = load_firmware(path, 1, image, &detail);
    check(error == FirmwareError::None, ("parse " + path.filename().string()).c_str());
    if (error != FirmwareError::None) {
      std::cout << "     " << detail << '\n';
      continue;
    }
    check(image.mfw_entries.size() == (suffix == 3 || suffix == 4 ? 3u : 5u),
          "MFW entry count");
    check(!image.sections.empty() && image.part_size == kFwdlDefaultPartSize,
          "FWDL sections and part size");
    check(image.elements.size() > 0 && !image.chunks.empty(), "ELM records and FWDL chunks");
    std::size_t ignored_sections = 0;
    for (const auto &sec : image.sections) {
      if (sec.ignore) ++ignored_sections;
    }
    std::vector<std::uint8_t> header;
    check(build_fwdl_header(image, header) == FirmwareError::None &&
              header.size() == image.header_length - image.dynamic_header_length -
                                   ignored_sections * 16u,
          "FWDL header copy");
    if (!image.chunks.empty()) {
      check(image.chunks.front().size <= image.part_size &&
                image.chunks.front().payload_offset == image.sections.front().payload_offset,
            "first FWDL chunk");
    }
  }

  FirmwareImage selected;
  std::string detail;
  FirmwareError error = select_firmware(directory, 1, selected, &detail);
  check(error == FirmwareError::None && selected.source.filename() == "rtw8922a_fw-4.bin",
        "CV1 selects -4 firmware");
  error = select_firmware(directory, 2, selected, &detail);
  check(error == FirmwareError::None && selected.source.filename() == "rtw8922a_fw-4.bin" &&
            selected.selected_cv == 1,
        "CV2 selects the CV1 WCPU image in -4 firmware");
  FirmwareImage bbmcu0;
  check(parse_bbmcu0(selected, bbmcu0, &detail) == FirmwareError::None && bbmcu0.selected_cv == 1,
        "CV2 selects the CV1 BBMCU0 image in -4 firmware");
  error = select_firmware(directory, 0, selected, &detail);
  check(error == FirmwareError::None && selected.source.filename() == "rtw8922a_fw-2.bin",
        "CV0 selects newest file containing CV0");

  std::vector<std::uint8_t> malformed(31, 0);
  error = parse_firmware(malformed, 0, selected, &detail);
  check(error != FirmwareError::None, "reject truncated MFW");
  std::cout << (failures == 0 ? "rtw89 firmware selftest: PASS\n"
                              : "rtw89 firmware selftest: FAIL\n");
  return failures == 0 ? 0 : 1;
}

} // namespace rtw89
