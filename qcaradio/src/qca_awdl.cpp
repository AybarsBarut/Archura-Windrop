// SPDX-License-Identifier: GPL-2.0-only
#include "qca_awdl.h"

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <string>

namespace qca {

namespace {

void append_u16_le(std::vector<uint8_t> &out, uint16_t v) {
  out.push_back(static_cast<uint8_t>(v & 0xFFu));
  out.push_back(static_cast<uint8_t>((v >> 8) & 0xFFu));
}

void append_u32_le(std::vector<uint8_t> &out, uint32_t v) {
  for (int i = 0; i < 4; ++i) out.push_back(static_cast<uint8_t>((v >> (i * 8)) & 0xFFu));
}

uint16_t read_u16_le(const uint8_t *p) {
  return static_cast<uint16_t>(p[0]) | (static_cast<uint16_t>(p[1]) << 8);
}

uint32_t read_u32_le(const uint8_t *p) {
  return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
         (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
}

} // namespace

AwdlFrameKind classify_awdl_frame(std::span<const uint8_t> frame,
                                  const std::array<uint8_t, 6> *self_addr) {
  if (frame.size() < 2) return AwdlFrameKind::Other;
  if ((frame[0] & 0x03u) != 0u) return AwdlFrameKind::Other; /* protocol version 0 only */
  const uint8_t type = static_cast<uint8_t>((frame[0] >> 2) & 0x03u);

  if (type == 0u) {
    /* Action (0xD0) or Action No-Ack (0xE0): vendor category 127, Apple OUI 00:17:F2, type 8. */
    const uint8_t fc_hi = static_cast<uint8_t>(frame[0] & 0xF0u);
    if (fc_hi != 0xD0u && fc_hi != 0xE0u) return AwdlFrameKind::Other;
    if (frame.size() < kAwdlActionMin) return AwdlFrameKind::Other;
    if (frame[24] == 127u && frame[25] == 0x00u && frame[26] == 0x17u && frame[27] == 0xF2u &&
        frame[28] == 0x08u) {
      return AwdlFrameKind::ActionAwdl;
    }
    return AwdlFrameKind::Other;
  }

  if (type == 2u) {
    if (frame.size() < kAwdlMgmtMin) return AwdlFrameKind::Other;
    if (std::memcmp(frame.data() + 16, kAwdlBssid.data(), kAwdlBssid.size()) == 0) {
      return AwdlFrameKind::DataAwdl;
    }
    if (self_addr && std::memcmp(frame.data() + 4, self_addr->data(), self_addr->size()) == 0) {
      return AwdlFrameKind::DataAwdl;
    }
  }
  return AwdlFrameKind::Other;
}

bool prepare_awdl_tx_frame(std::span<const uint8_t> engine_frame,
                           const std::array<uint8_t, 6> &self_addr,
                           std::vector<uint8_t> &out_frame, MontxHeader &hdr,
                           AwdlFrameKind &kind) {
  if (engine_frame.size() < 2 || engine_frame.size() > kAwdlMaxFrame) return false;
  if ((engine_frame[0] & 0x03u) != 0u) return false;

  const uint8_t type = static_cast<uint8_t>((engine_frame[0] >> 2) & 0x03u);
  if (type == 0u) {
    if (engine_frame.size() < kAwdlMgmtMin) return false;
    kind = AwdlFrameKind::ActionAwdl;
  } else if (type == 2u) {
    if (engine_frame.size() < kAwdlDataMin) return false;
    kind = AwdlFrameKind::DataAwdl;
  } else {
    return false;
  }

  out_frame.assign(engine_frame.begin(), engine_frame.end());
  std::memcpy(out_frame.data() + 10, self_addr.data(), self_addr.size());
  std::memcpy(out_frame.data() + 16, kAwdlBssid.data(), kAwdlBssid.size());
  hdr.flags = (out_frame[4] & 0x01u) ? kMontxFlagNoAck : 0u;
  hdr.rate = 0u;
  hdr.pad = 0u;
  return true;
}

std::vector<uint8_t> build_radio_link_hello(uint8_t channel, uint8_t width_mhz) {
  std::vector<uint8_t> msg;
  msg.reserve(sizeof(radio_link_header) + sizeof(radio_link_hello));
  append_u16_le(msg, RADIO_LINK_HELLO);
  append_u16_le(msg, 0);
  append_u32_le(msg, static_cast<uint32_t>(sizeof(radio_link_hello)));
  append_u32_le(msg, RADIO_LINK_VERSION);
  msg.push_back(channel);
  msg.push_back(width_mhz);
  msg.push_back(0);
  msg.push_back(0);
  return msg;
}

std::vector<uint8_t> build_radio_link_rx(std::span<const uint8_t> dot11_no_fcs,
                                         const RadiotapRxMeta &meta) {
  /* Radiotap: version(1), pad(1), len(2), present(4), rate(1), pad(1), freq(2), flags(2), dbm(1), pad(1) = 16 bytes. */
  constexpr uint16_t kRtLen = 16;
  constexpr uint32_t kRtPresent = (1u << 2) | (1u << 3) | (1u << 5); /* RATE | CHANNEL | DBM_ANTSIGNAL */
  const uint32_t payload_len = static_cast<uint32_t>(kRtLen + dot11_no_fcs.size());
  std::vector<uint8_t> msg;
  msg.reserve(sizeof(radio_link_header) + payload_len);
  append_u16_le(msg, RADIO_LINK_RX);
  append_u16_le(msg, 0);
  append_u32_le(msg, payload_len);
  /* radiotap */
  msg.push_back(0);
  msg.push_back(0);
  append_u16_le(msg, kRtLen);
  append_u32_le(msg, kRtPresent);
  msg.push_back(meta.rate_500kbps);
  msg.push_back(0);
  append_u16_le(msg, meta.freq_mhz);
  append_u16_le(msg, meta.freq_mhz < 3000u ? 0x00C0u : 0x0140u); /* 2.4 GHz or 5 GHz + OFDM */
  msg.push_back(static_cast<uint8_t>(meta.rssi_dbm));
  msg.push_back(0);
  msg.insert(msg.end(), dot11_no_fcs.begin(), dot11_no_fcs.end());
  return msg;
}

bool parse_radio_link_message(std::span<const uint8_t> wire, radio_link_header &hdr,
                              std::span<const uint8_t> &payload) {
  if (wire.size() < sizeof(radio_link_header)) return false;
  hdr.type = read_u16_le(wire.data());
  hdr.reserved = read_u16_le(wire.data() + 2);
  hdr.length = read_u32_le(wire.data() + 4);
  if (hdr.length > RADIO_LINK_MAX_PAYLOAD) return false;
  if (wire.size() < sizeof(radio_link_header) + hdr.length) return false;
  payload = wire.subspan(sizeof(radio_link_header), hdr.length);
  return true;
}

bool strip_radiotap_header(std::span<const uint8_t> payload, std::span<const uint8_t> &dot11) {
  if (payload.size() < 8 || payload[0] != 0) return false;
  const uint16_t rt_len = read_u16_le(payload.data() + 2);
  if (rt_len < 8 || rt_len > payload.size()) return false;
  dot11 = payload.subspan(rt_len);
  return !dot11.empty();
}

namespace {

uint16_t read_u16_be(const uint8_t *p) {
  return static_cast<uint16_t>((static_cast<uint16_t>(p[0]) << 8) | p[1]);
}

std::string fmt_mac(const uint8_t *m) {
  char b[20];
  std::snprintf(b, sizeof(b), "%02X:%02X:%02X:%02X:%02X:%02X",
                m[0], m[1], m[2], m[3], m[4], m[5]);
  return b;
}

std::string dns_name_at(const uint8_t *dns, size_t len, size_t off, size_t *end_out) {
  std::string out;
  size_t cur = off;
  bool jumped = false;
  for (int steps = 0; steps < 32 && cur < len; ++steps) {
    const uint8_t n = dns[cur];
    if (n == 0u) {
      if (!jumped && end_out) *end_out = cur + 1u;
      return out;
    }
    if ((n & 0xC0u) == 0xC0u) {
      if (cur + 1u >= len) break;
      if (!jumped && end_out) *end_out = cur + 2u;
      jumped = true;
      cur = (static_cast<size_t>(n & 0x3Fu) << 8) | dns[cur + 1u];
      continue;
    }
    if (n > 63u || cur + 1u + n > len) break;
    if (!out.empty()) out.push_back('.');
    for (uint8_t i = 0; i < n; ++i) {
      const char ch = static_cast<char>(dns[cur + 1u + i]);
      out.push_back((ch >= 32 && ch < 127) ? ch : '?');
    }
    cur += 1u + n;
  }
  if (!jumped && end_out) *end_out = cur;
  return out;
}

} // namespace

std::string describe_awdl_data_frame(std::span<const uint8_t> dot11) {
  if (dot11.size() < 24u) return "short";
  const uint16_t fc = read_u16_le(dot11.data());
  const uint16_t seq = read_u16_le(dot11.data() + 22u) >> 4;
  size_t hdr = ((fc & 0x0300u) == 0x0300u) ? 30u : 24u;
  if ((fc & 0x0080u) != 0u) hdr += 2u; /* QoS */
  if ((fc & 0x8000u) != 0u) hdr += 4u; /* HT control */

  char head[144];
  std::snprintf(head, sizeof(head), "fc=0x%04X seq=%u len=%zu a1=%s a2=%s",
                fc, seq, dot11.size(), fmt_mac(dot11.data() + 4u).c_str(),
                fmt_mac(dot11.data() + 10u).c_str());
  std::string out(head);
  if (dot11.size() < hdr + 8u) return out + " trunc_llc";

  size_t off = hdr;
  /* Unwrap inner RFC 1042 LLC/SNAP A-MSDU bridge header if present. */
  if (dot11.size() >= off + 16u && dot11[off] == 0xAAu && dot11[off + 1u] == 0xAAu &&
      dot11[off + 2u] == 0x03u && dot11[off + 3u] == 0x00u &&
      dot11[off + 4u] == 0x00u && dot11[off + 5u] == 0x00u) {
    const size_t inner = read_u16_be(dot11.data() + off + 6u);
    if (inner >= 16u && inner < 0x0600u && off + 8u + inner <= dot11.size()) {
      if (dot11[off + 8u] == 0xAAu && dot11[off + 9u] == 0xAAu) {
        off += 8u;
        out += " snap";
      } else if (inner >= 30u && dot11[off + 22u] == 0xAAu && dot11[off + 23u] == 0xAAu) {
        off += 22u;
        out += " amsdu";
      }
    }
  }
  if (dot11.size() < off + 8u) return out + " short_llc";
  const bool is_awdl_llc = (dot11[off] == 0xAAu && dot11[off + 1u] == 0xAAu &&
                            dot11[off + 2u] == 0x03u && dot11[off + 3u] == 0x00u &&
                            dot11[off + 4u] == 0x17u && dot11[off + 5u] == 0xF2u &&
                            dot11[off + 6u] == 0x08u && dot11[off + 7u] == 0x00u);
  if (!is_awdl_llc) {
    char hb[48];
    std::snprintf(hb, sizeof(hb), " llc=%02X:%02X:%02X:%02X:%02X:%02X:%02X:%02X",
                  dot11[off], dot11[off + 1u], dot11[off + 2u], dot11[off + 3u],
                  dot11[off + 4u], dot11[off + 5u], dot11[off + 6u], dot11[off + 7u]);
    return out + hb;
  }
  off += 8u;
  if (dot11.size() < off + 8u) return out + " short_awdl";
  const uint16_t et = read_u16_be(dot11.data() + off + 6u);
  off += 8u;
  char eb[32];
  std::snprintf(eb, sizeof(eb), " et=0x%04X", et);
  out += eb;
  if (et != 0x86DDu || dot11.size() < off + 40u) return out;

  const uint8_t *ip = dot11.data() + off;
  const uint8_t nh = ip[6];
  const uint16_t plen = read_u16_be(ip + 4u);
  char ib[96];
  std::snprintf(ib, sizeof(ib), " nh=%u ip_len=%u dst=%02x%02x::%02x%02x",
                nh, plen, ip[24], ip[25], ip[38], ip[39]);
  out += ib;
  const size_t l4 = off + 40u;
  if ((nh == 17u || nh == 6u) && dot11.size() >= l4 + 8u) {
    const uint16_t sp = read_u16_be(dot11.data() + l4);
    const uint16_t dp = read_u16_be(dot11.data() + l4 + 2u);
    char pb[96];
    if (nh == 6u && dot11.size() >= l4 + 20u) {
      const uint8_t tf = dot11[l4 + 13u];
      const uint16_t win = read_u16_be(dot11.data() + l4 + 14u);
      const uint16_t sq = read_u16_be(dot11.data() + l4 + 6u);
      const uint16_t ak = read_u16_be(dot11.data() + l4 + 10u);
      char fl[8];
      int k = 0;
      if (tf & 0x02u) fl[k++] = 'S';
      if (tf & 0x10u) fl[k++] = 'A';
      if (tf & 0x08u) fl[k++] = 'P';
      if (tf & 0x01u) fl[k++] = 'F';
      if (tf & 0x04u) fl[k++] = 'R';
      fl[k] = '\0';
      std::snprintf(pb, sizeof(pb), " tcp %u->%u [%s] s=%u a=%u w=%u",
                    sp, dp, fl, sq, ak, win);
    } else {
      std::snprintf(pb, sizeof(pb), " %s %u->%u", nh == 17u ? "udp" : "tcp", sp, dp);
    }
    out += pb;
    if (nh == 17u && (sp == 5353u || dp == 5353u) && dot11.size() >= l4 + 20u) {
      const uint8_t *dns = dot11.data() + l4 + 8u;
      const size_t dlen = dot11.size() - (l4 + 8u);
      const uint16_t flags = read_u16_be(dns + 2u);
      const uint16_t qd = read_u16_be(dns + 4u);
      const uint16_t an = read_u16_be(dns + 6u);
      char db[48];
      std::snprintf(db, sizeof(db), " mdns(f=0x%04X q=%u a=%u)", flags, qd, an);
      out += db;
      size_t p = 12u;
      const uint16_t show = static_cast<uint16_t>(std::min<uint32_t>(qd + an, 2u));
      for (uint16_t i = 0; i < show && p < dlen; ++i) {
        size_t next = p;
        const std::string nm = dns_name_at(dns, dlen, p, &next);
        if (!nm.empty()) {
          out += (i == 0u ? " " : ",");
          out += nm;
        }
        p = next + (i < qd ? 4u : 10u);
        if (i >= qd && p <= dlen) p += read_u16_be(dns + next + 8u);
      }
    }
  }
  return out;
}

} // namespace qca
