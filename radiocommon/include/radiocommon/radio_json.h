// SPDX-License-Identifier: GPL-2.0-only
/* NPP-Radio v1 structured JSON-Lines event emitter & stdin command parser.
 * Zero external JSON library dependencies so third-party C++ radio plugins can
 * emit service-consumable events and accept both JSON and legacy text commands. */
#pragma once

#include <cstdint>
#include <cstdio>
#include <optional>
#include <span>
#include <string>
#include <string_view>

namespace radiocommon::npp {

inline std::string json_escape(std::string_view s) {
  std::string out;
  out.reserve(s.size() + 8);
  for (unsigned char c : s) {
    switch (c) {
      case '"': out += "\\\""; break;
      case '\\': out += "\\\\"; break;
      case '\b': out += "\\b"; break;
      case '\f': out += "\\f"; break;
      case '\n': out += "\\n"; break;
      case '\r': out += "\\r"; break;
      case '\t': out += "\\t"; break;
      default:
        if (c < 0x20) {
          char hex[8];
          std::snprintf(hex, sizeof(hex), "\\u%04x", static_cast<unsigned>(c));
          out += hex;
        } else {
          out.push_back(static_cast<char>(c));
        }
        break;
    }
  }
  return out;
}

inline std::string event_ready(int channel, std::string_view mac = {}) {
  std::string s = "{\"npp\":1,\"event\":\"ready\",\"channel\":" + std::to_string(channel);
  if (!mac.empty()) s += ",\"mac\":\"" + json_escape(mac) + "\"";
  s += "}";
  return s;
}

inline std::string event_client(bool attached, bool shm) {
  return std::string("{\"npp\":1,\"event\":\"client\",\"attached\":") +
         (attached ? "true" : "false") + ",\"shm\":" + (shm ? "true" : "false") + "}";
}

inline std::string event_stats(uint64_t rx, uint64_t awdl, uint64_t to_us,
                               uint64_t tx_submitted, uint64_t tx_done, uint64_t tx_failed) {
  return "{\"npp\":1,\"event\":\"stats\",\"rx\":" + std::to_string(rx) +
         ",\"awdl\":" + std::to_string(awdl) +
         ",\"to_us\":" + std::to_string(to_us) +
         ",\"tx_submitted\":" + std::to_string(tx_submitted) +
         ",\"tx_done\":" + std::to_string(tx_done) +
         ",\"tx_failed\":" + std::to_string(tx_failed) + "}";
}

inline std::string event_peer(std::optional<int> channel, std::string_view country = {},
                              std::span<const uint8_t> sequence = {}) {
  std::string s = "{\"npp\":1,\"event\":\"peer\"";
  if (channel.has_value()) s += ",\"channel\":" + std::to_string(*channel);
  if (country.size() == 2) s += ",\"country\":\"" + json_escape(country) + "\"";
  if (!sequence.empty()) {
    s += ",\"sequence\":[";
    for (size_t i = 0; i < sequence.size(); ++i) {
      if (i > 0) s.push_back(',');
      s += std::to_string(static_cast<unsigned>(sequence[i]));
    }
    s += "]";
  }
  s += "}";
  return s;
}

inline std::string event_channel(int channel, bool active) {
  return "{\"npp\":1,\"event\":\"channel\",\"channel\":" + std::to_string(channel) +
         ",\"state\":\"" + (active ? "active" : "passive") + "\"}";
}

inline std::string event_wifi(std::string_view state, std::string_view reason = {}) {
  std::string s = "{\"npp\":1,\"event\":\"wifi\",\"state\":\"" + json_escape(state) + "\"";
  if (!reason.empty()) s += ",\"reason\":\"" + json_escape(reason) + "\"";
  s += "}";
  return s;
}

inline std::string event_wifi_yield(bool on) {
  return std::string("{\"npp\":1,\"event\":\"wifi_yield\",\"on\":") + (on ? "true" : "false") + "}";
}

inline std::string event_bss(std::string_view bssid, int channel, int dbm,
                             std::string_view security, std::string_view ssid) {
  return "{\"npp\":1,\"event\":\"bss\",\"bssid\":\"" + json_escape(bssid) +
         "\",\"channel\":" + std::to_string(channel) +
         ",\"dbm\":" + std::to_string(dbm) +
         ",\"security\":\"" + json_escape(security) +
         "\",\"ssid\":\"" + json_escape(ssid) + "\"}";
}

inline std::string event_scan(std::string_view state, int count = -1, std::string_view reason = {}) {
  std::string s = "{\"npp\":1,\"event\":\"scan\",\"state\":\"" + json_escape(state) + "\"";
  if (count >= 0) s += ",\"count\":" + std::to_string(count);
  if (!reason.empty()) s += ",\"reason\":\"" + json_escape(reason) + "\"";
  s += "}";
  return s;
}

inline std::string event_fault(std::string_view kind, std::string_view detail) {
  return "{\"npp\":1,\"event\":\"fault\",\"kind\":\"" + json_escape(kind) +
         "\",\"detail\":\"" + json_escape(detail) + "\"}";
}

enum class CommandKind {
  None,
  Quit,
  Rejoin,
  Scan,
  ScanBg,
  PanelOpen,
  PanelClosed,
};

struct StdinCommand {
  CommandKind kind = CommandKind::None;
  std::string arg; /* optional SSID hex / SSID */
};

namespace detail {
inline std::string_view trim(std::string_view s) {
  while (!s.empty() && (s.front() == ' ' || s.front() == '\t' || s.front() == '\r' || s.front() == '\n'))
    s.remove_prefix(1);
  while (!s.empty() && (s.back() == ' ' || s.back() == '\t' || s.back() == '\r' || s.back() == '\n'))
    s.remove_suffix(1);
  return s;
}

inline std::optional<std::string> extract_json_string(std::string_view json, std::string_view key) {
  const std::string needle = "\"" + std::string(key) + "\"";
  const size_t pos = json.find(needle);
  if (pos == std::string_view::npos) return std::nullopt;
  size_t i = pos + needle.size();
  while (i < json.size() && (json[i] == ' ' || json[i] == '\t' || json[i] == ':')) ++i;
  if (i >= json.size() || json[i] != '"') return std::nullopt;
  ++i;
  std::string out;
  while (i < json.size() && json[i] != '"') {
    if (json[i] == '\\' && i + 1 < json.size()) {
      ++i;
      switch (json[i]) {
        case '"': out.push_back('"'); break;
        case '\\': out.push_back('\\'); break;
        case 'n': out.push_back('\n'); break;
        case 'r': out.push_back('\r'); break;
        case 't': out.push_back('\t'); break;
        default: out.push_back(json[i]); break;
      }
    } else {
      out.push_back(json[i]);
    }
    ++i;
  }
  if (i >= json.size() || json[i] != '"') return std::nullopt;
  return out;
}

inline std::optional<bool> extract_json_bool(std::string_view json, std::string_view key) {
  const std::string needle = "\"" + std::string(key) + "\"";
  const size_t pos = json.find(needle);
  if (pos == std::string_view::npos) return std::nullopt;
  size_t i = pos + needle.size();
  while (i < json.size() && (json[i] == ' ' || json[i] == '\t' || json[i] == ':')) ++i;
  if (json.substr(i, 4) == "true") return true;
  if (json.substr(i, 5) == "false") return false;
  return std::nullopt;
}
} // namespace detail

/* Parses both NPP-Radio v1 JSON stdin commands and legacy plain-text commands. */
inline StdinCommand parse_command(std::string_view raw) {
  const std::string_view line = detail::trim(raw);
  if (line.empty()) return {};

  if (line.front() == '{') {
    const auto cmd = detail::extract_json_string(line, "cmd");
    if (!cmd) return {};
    if (*cmd == "quit") return {CommandKind::Quit, {}};
    if (*cmd == "rejoin") return {CommandKind::Rejoin, {}};
    if (*cmd == "panel") {
      const auto open = detail::extract_json_bool(line, "open").value_or(false);
      return {open ? CommandKind::PanelOpen : CommandKind::PanelClosed, {}};
    }
    if (*cmd == "scan") {
      const bool bg = detail::extract_json_bool(line, "bg").value_or(false);
      const auto arg = detail::extract_json_string(line, "ssid").value_or("");
      return {bg ? CommandKind::ScanBg : CommandKind::Scan, arg};
    }
    return {};
  }

  if (line == "quit") return {CommandKind::Quit, {}};
  if (line == "rejoin") return {CommandKind::Rejoin, {}};
  if (line == "panel-open") return {CommandKind::PanelOpen, {}};
  if (line == "panel-closed") return {CommandKind::PanelClosed, {}};
  if (line == "scan") return {CommandKind::Scan, {}};
  if (line == "scan-bg") return {CommandKind::ScanBg, {}};
  if (line.rfind("scan ", 0) == 0)
    return {CommandKind::Scan, std::string(detail::trim(line.substr(5)))};
  if (line.rfind("scan-bg ", 0) == 0)
    return {CommandKind::ScanBg, std::string(detail::trim(line.substr(8)))};
  return {};
}

} // namespace radiocommon::npp
