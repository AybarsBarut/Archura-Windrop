// SPDX-License-Identifier: GPL-2.0-only
#include "sta_wapi.h"

#include <algorithm>
#include <cstring>

#include "crypto.h"

extern "C" int neko_wpi_frame(const uint8_t *, uint8_t *, size_t, size_t, int);
extern "C" int neko_wai_nmk(const uint8_t *, const uint8_t *, uint8_t *);

namespace sta_wapi {
namespace {
constexpr uint8_t kInitial[] = {0x36,0x5c,0x36,0x5c,0x36,0x5c,0x36,0x5c,
                                0x36,0x5c,0x36,0x5c,0x36,0x5c,0x36,0x5c};
constexpr char kBase[] = "preshared key expansion for authentication and key negotiation";
constexpr char kPair[] = "pairwise key expansion for unicast and additional keys and nonce";
constexpr char kGroup[] = "multicast or station key expansion for station unicast and multicast and broadcast";

void erase(void *p, size_t n) {
  auto *v = static_cast<volatile uint8_t *>(p);
  while (n--) *v++ = 0;
}

struct Scratch {
  uint8_t bytes[32]{};
  ~Scratch() { erase(bytes, sizeof(bytes)); }
};

bool equal(const uint8_t *a, const uint8_t *b, size_t n) {
  volatile unsigned diff = 0;
  for (size_t i = 0; i < n; ++i) diff = diff | (a[i] ^ b[i]);
  return diff == 0;
}

bool tag(const uint8_t *key, const uint8_t *body, size_t len, uint8_t out[32]) {
  return crypto::hmac_sha256(key, 16, body, len, out);
}

bool valid(const uint8_t *key, const uint8_t *body, size_t len) {
  Scratch mac;
  return len >= 20 && tag(key, body, len - 20, mac.bytes) && equal(mac.bytes, body + len - 20, 20);
}

bool sign(const uint8_t *key, Bytes &body) {
  Scratch mac;
  if (!tag(key, body.data(), body.size(), mac.bytes)) return false;
  body.insert(body.end(), mac.bytes, mac.bytes + 20);
  return true;
}

unsigned le(const uint8_t *p) { return p[0] | (unsigned(p[1]) << 8); }
bool suite(const uint8_t *p, uint8_t id) {
  return p[0] == 0 && p[1] == 0x14 && p[2] == 0x72 && p[3] == id;
}
} // namespace

static bool offers(const uint8_t *ie, size_t len, uint8_t akm) {
  if (!ie || len < 22 || ie[0] != 68 || ie[1] + 2u != len || le(ie + 2) != 1) return false;
  size_t i = 4;
  const auto has = [&](uint8_t id) {
    if (len - i < 2) return false;
    const unsigned n = le(ie + i);
    i += 2;
    if (n > (len - i) / 4) return false;
    bool found = false;
    for (unsigned j = 0; j < n; ++j, i += 4) found |= suite(ie + i, id);
    return found;
  };
  if (!has(akm) || !has(1) || len - i < 6 || !suite(ie + i, 1)) return false;
  i += 6; // multicast cipher and capabilities
  return i == len || (len - i >= 2 && len - i == 2 + 16 * le(ie + i));
}

bool offers_psk(const uint8_t *ie, size_t len) { return offers(ie, len, 2); }
bool offers_cert(const uint8_t *ie, size_t len) { return offers(ie, len, 1); }

Bytes association(bool cert) {
  return {68,22,1,0,1,0,0,0x14,0x72,uint8_t(cert ? 1 : 2),1,0,0,0x14,0x72,1,0,0x14,0x72,1,0,0,0,0};
}

void Session::clear() {
  erase(&keys_, sizeof(keys_));
  started_ = pair_ = group_ = false;
  seq_ = 0;
  certificate_ = false;
  auth_.reset();
  partial_.clear();
  ap_ie_.clear();
  request_.clear();
  response_.clear();
  announcement_.clear();
  ack_.clear();
}

bool Session::begin(const uint8_t ap[6], const uint8_t sta[6], const Bytes &ie,
                    const uint8_t *password, size_t len) {
  clear();
  if (!offers_psk(ie.data(), ie.size()) || !password || len < 8 || len > 63) return false;
  std::memcpy(addr_, ap, 6);
  std::memcpy(addr_ + 6, sta, 6);
  Scratch tmp;
  if (!crypto::hmac_sha256(password, len, reinterpret_cast<const uint8_t *>(kBase),
                           sizeof(kBase) - 1, tmp.bytes)) return false;
  std::memcpy(keys_.bk, tmp.bytes, 16);
  if (!tag(keys_.bk, addr_, 12, tmp.bytes)) {
    clear();
    return false;
  }
  std::memcpy(keys_.bkid, tmp.bytes, 16);
  ap_ie_ = ie;
  started_ = true;
  return true;
}

bool Session::begin_certificate(const uint8_t ap[6], const uint8_t sta[6], const Bytes &ie,
                                std::unique_ptr<Profile> profile) {
  clear();
  if (!profile || !offers_cert(ie.data(), ie.size())) return false;
  std::memcpy(addr_, ap, 6);
  std::memcpy(addr_ + 6, sta, 6);
  ap_ie_ = ie;
  certificate_ = true;
  auth_ = std::make_unique<Authentication>(std::move(profile));
  return true;
}

bool Session::respond(uint8_t subtype, const Bytes &body, Bytes &reply) {
  const size_t len = 12 + body.size();
  if (seq_ == 0xffff || len > 65535) return false;
  ++seq_;
  reply = {0,1,1,subtype,0,0,uint8_t(len >> 8),uint8_t(len),uint8_t(seq_ >> 8),uint8_t(seq_),0,0};
  reply.insert(reply.end(), body.begin(), body.end());
  return true;
}

bool Session::request(const uint8_t *b, const uint8_t nonce[32], Bytes &reply) {
  if (b[0] != (pair_ ? 0x10 : 0) || b[17] > 1 || std::memcmp(b + 18, addr_, 12) ||
      !equal(b + 1, keys_.bkid, 16)) return false;
  if (pair_ && (b[17] == usk_ || !equal(b + 30, keys_.next_challenge, 32))) return false;
  if (!request_.empty()) {
    if (std::memcmp(b, request_.data(), 62)) return false;
    return respond(9, response_, reply);
  }
  Bytes seed(b + 18, b + 62);
  seed.insert(seed.end(), nonce, nonce + 32);
  seed.insert(seed.end(), kPair, kPair + sizeof(kPair) - 1);
  auto *ptk = keys_.pending;
  if (!tag(keys_.bk, seed.data(), seed.size(), ptk) || !tag(keys_.bk, ptk, 32, ptk + 32) ||
      !tag(keys_.bk, ptk + 32, 32, ptk + 64)) return false;
  response_.assign(b, b + 30);
  response_.insert(response_.end(), nonce, nonce + 32);
  response_.insert(response_.end(), b + 30, b + 62);
  const auto ie = association(certificate_);
  response_.insert(response_.end(), ie.begin(), ie.end());
  if (!sign(ptk + 32, response_)) return false;
  request_.assign(b, b + 62);
  return respond(9, response_, reply);
}

bool Session::confirm(const uint8_t *b, size_t len) {
  if (request_.empty() || len != 62 + ap_ie_.size() + 20 ||
      !valid(keys_.pending + 32, b, len) || std::memcmp(b, response_.data(), 62) ||
      std::memcmp(b + 62, ap_ie_.data(), ap_ie_.size())) return false;
  if (!crypto::sha256(keys_.pending + 64, 32, keys_.next_challenge)) return false;
  std::memcpy(keys_.active, keys_.pending, 64);
  erase(keys_.pending, sizeof(keys_.pending));
  usk_ = b[17];
  std::copy_n(kInitial, 16, tx_.begin());
  rx_.fill(tx_);
  for (auto &pn : rx_) pn[0] |= 1;
  pair_ = true;
  request_.clear();
  response_.clear();
  announcement_.clear();
  return true;
}

bool Session::announce(const uint8_t *b, Bytes &reply) {
  if (!pair_ || b[0] || b[1] > 1 || b[2] != usk_ || std::memcmp(b + 3, addr_, 12) ||
      b[47] != 16 || !valid(keys_.active + 32, b, 84)) return false;
  if (!announcement_.empty() && !std::memcmp(announcement_.data(), b, 84)) return respond(12, ack_, reply);
  if (group_ && std::memcmp(b + 31, notification_.data(), 16) <= 0) return false;
  Scratch nmk, msk;
  std::memcpy(nmk.bytes, b + 48, 16);
  if (!neko_wai_nmk(keys_.active + 48, b + 31, nmk.bytes) ||
      !tag(nmk.bytes, reinterpret_cast<const uint8_t *>(kGroup), sizeof(kGroup) - 1, msk.bytes)) return false;
  Bytes ack(b, b + 15);
  ack.insert(ack.end(), b + 31, b + 47);
  if (!sign(keys_.active + 32, ack) || !respond(12, ack, reply)) return false;
  if (!group_ || !equal(msk.bytes, keys_.multicast, 32)) {
    std::memcpy(keys_.multicast, msk.bytes, 32);
    for (auto &pn : rx_group_) std::copy_n(b + 15, 16, pn.begin());
  }
  std::copy_n(b + 31, 16, notification_.begin());
  msk_ = b[1];
  ack_ = ack;
  announcement_.assign(b, b + 84);
  group_ = true;
  return true;
}

std::vector<Bytes> fragments(const Bytes &frame) {
  std::vector<Bytes> out;
  if (frame.size() <= 12 || frame.size() > 32780) return out;
  for (size_t i = 12; i < frame.size();) {
    const size_t end = (std::min)(frame.size(), i + 1388);
    const auto len = 12 + end - i;
    Bytes part(frame.begin(), frame.begin() + 12);
    part[6] = uint8_t(len >> 8);
    part[7] = uint8_t(len);
    part[10] = uint8_t(out.size());
    part[11] = uint8_t(end < frame.size());
    part.insert(part.end(), frame.begin() + i, frame.begin() + end);
    out.push_back(std::move(part));
    i = end;
  }
  return out;
}

bool Session::receive(const uint8_t *p, size_t len, Bytes &reply) {
  reply.clear();
  if (!p || len <= 12 || p[0] || p[1] != 1 || p[2] != 1 || p[4] || p[5] ||
      len != (size_t(p[6]) << 8 | p[7]) || p[11] > 1) return false;
  if (auth_) {
    if (p[3] != 3 && p[3] != 5) return false;
    const uint16_t seq = uint16_t(p[8] << 8 | p[9]);
    if (!p[10]) {
      partial_.clear();
      incoming_seq_ = seq;
      subtype_ = p[3];
      next_ = 0;
    } else if (partial_.empty() || incoming_seq_ != seq || subtype_ != p[3] || p[10] != next_) {
      return false;
    }
    if (p[10] >= 32 || partial_.size() + len - 12 > 32768) return false;
    partial_.insert(partial_.end(), p + 12, p + len);
    ++next_;
    if (p[11]) return true;
    Bytes message;
    message.swap(partial_);
    if (p[3] == 3) {
      Bytes out;
      return auth_->activate(message, out) && respond(4, out, reply);
    }
    Scratch derived, id;
    if (!auth_->finish(message, derived.bytes) || !tag(derived.bytes, addr_, 12, id.bytes)) return false;
    std::memcpy(keys_.bk, derived.bytes, 16);
    std::memcpy(keys_.bkid, id.bytes, 16);
    auth_.reset();
    started_ = true;
    return true;
  }
  if (!started_ || p[10] || p[11]) return false;
  if (p[3] == 8 && len == 74) {
    uint8_t nonce[32];
    return crypto::random_bytes(nonce, 32) && request(p + 12, nonce, reply);
  }
  if (p[3] == 10) return confirm(p + 12, len - 12);
  if (p[3] == 11 && len == 96) return announce(p + 12, reply);
  return false;
}

bool Session::seal(Bytes &f, size_t h) {
  if (!ready() || h != 24 || f.size() <= h || f.size() > 65535 - 34 ||
      (f[1] & 3) != 1 || std::memcmp(f.data() + 4, addr_, 12)) return false;
  auto next = tx_;
  unsigned carry = 2;
  for (auto &v : next) {
    carry += v;
    v = uint8_t(carry);
    carry >>= 8;
  }
  if (carry) return false;
  tx_ = next; // never reuse a PN, including after a failed transmit
  f.insert(f.begin() + h, 18, 0);
  f[h] = usk_;
  std::copy(tx_.begin(), tx_.end(), f.begin() + h + 2);
  f.resize(f.size() + 16);
  return neko_wpi_frame(keys_.active, f.data(), f.size(), h, 0) != 0;
}

bool Session::open(const uint8_t *f, size_t len, size_t h, Bytes &body) {
  body.clear();
  if (!ready() || (h != 24 && h != 26 && h != 30) || len <= h + 34 || len > 65535 ||
      (f[1] & 3) != 2 || std::memcmp(f + 10, addr_, 6) || (h != 24 && (f[24] & 0x80))) return false;
  const bool group = (f[4] & 1) != 0;
  if (f[h] != (group ? msk_ : usk_) || (!group && (!(f[h + 2] & 1) || std::memcmp(f + 4, addr_ + 6, 6))))
    return false;
  Pn pn;
  std::copy_n(f + h + 2, 16, pn.begin());
  auto &floor = (group ? rx_group_ : rx_)[h == 24 ? 0 : (f[24] & 15)];
  if (!std::lexicographical_compare(floor.rbegin(), floor.rend(), pn.rbegin(), pn.rend())) return false;
  Bytes wire(f, f + len);
  if (!neko_wpi_frame(group ? keys_.multicast : keys_.active, wire.data(), len, h, 1)) return false;
  floor = pn;
  body.assign(wire.begin() + h + 18, wire.end() - 16);
  return true;
}
} // namespace sta_wapi
