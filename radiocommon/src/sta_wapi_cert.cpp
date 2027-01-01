// SPDX-License-Identifier: GPL-2.0-only
#include "sta_wapi.h"
#include "crypto.h"

#include <algorithm>
#include <cstring>

namespace sta_wapi {
namespace {
// Accept only the provisioned single-ASU X.509 profile. Match fixed encodings,
// including lengths, instead of interpreting certificates supplied by the air.
const Bytes parameters{1,0,11, 6,9,0x2a,0x81,0x1c,0xd7,0x63,1,1,2,1};

void append(Bytes &out, const Bytes &v) { out.insert(out.end(), v.begin(), v.end()); }
void word(Bytes &out, size_t n) { out.push_back(uint8_t(n >> 8)); out.push_back(uint8_t(n)); }
void x509(Bytes &out, const Bytes &value) {
  word(out, 1);
  word(out, value.size());
  append(out, value);
}
void point(Bytes &out, const Point &key) {
  out.push_back(49);
  out.insert(out.end(), key.begin(), key.end());
}
void signature_header(Bytes &out, const Identity &id) {
  out.push_back(1);
  word(out, 4 + id.id.size() + 18 + 2 + 48);
  x509(out, id.id);
  word(out, 16);
  out.push_back(1); // SHA-256
  out.push_back(1); // ECDSA
  append(out, parameters);
  word(out, 48);
}
bool check(const Bytes &wire, Bytes &expected, const Identity &id, size_t from) {
  const size_t end = expected.size();
  signature_header(expected, id);
  Signature sig{};
  if (wire.size() < expected.size() + sig.size() ||
      !std::equal(expected.begin(), expected.end(), wire.begin())) return false;
  std::memcpy(sig.data(), wire.data() + expected.size(), sig.size());
  if (!verify(id.key, wire.data() + from, end - from, sig)) return false;
  expected.insert(expected.end(), sig.begin(), sig.end());
  return true;
}
} // namespace

bool Authentication::activate(const Bytes &in, Bytes &out) {
  if (!activation_.empty()) {
    if (in != activation_) return false;
    out = sent_;
    return true;
  }
  if (in.size() < 33 || in[0] != 0) return false;
  const auto &p = *profile_;
  Bytes expected(in.begin(), in.begin() + 33);
  x509(expected, p.authority.id);
  x509(expected, p.ap.der);
  append(expected, parameters);
  if (expected != in || !crypto::random_bytes(challenge_, 32) || !agreement_.start(ephemeral_)) return false;

  Bytes body(in.begin(), in.begin() + 33);
  body[0] = 4; // request mutual authentication
  body.insert(body.end(), challenge_, challenge_ + 32);
  point(body, ephemeral_);
  x509(body, p.ap.id);
  x509(body, p.client.der);
  append(body, parameters);
  Signature sig{};
  if (!profile_->sign(body, sig) || !verify(p.client.key, body.data(), body.size(), sig)) return false;
  signature_header(body, p.client);
  body.insert(body.end(), sig.begin(), sig.end());
  activation_ = in;
  sent_ = body;
  out = std::move(body);
  return true;
}

bool Authentication::finish(const Bytes &in, uint8_t bk[16]) {
  if (activation_.empty() || in.size() < 166 || (in[0] & ~4) != 8) return false;
  const auto &p = *profile_;
  const auto *ae_nonce = in.data() + 33;
  Point peer{};
  std::memcpy(peer.data(), in.data() + 117, peer.size());
  if (peer.front() != 4) return false;
  Bytes expected{in[0]};
  expected.insert(expected.end(), challenge_, challenge_ + 32);
  expected.insert(expected.end(), ae_nonce, ae_nonce + 32);
  expected.push_back(0); // access permitted
  point(expected, ephemeral_);
  point(expected, peer);
  x509(expected, p.ap.id);
  x509(expected, p.client.id);

  const size_t result = expected.size();
  expected.push_back(2);
  word(expected, 64 + 2 + 8 + p.client.der.size() + p.ap.der.size());
  expected.insert(expected.end(), ae_nonce, ae_nonce + 32);
  expected.insert(expected.end(), challenge_, challenge_ + 32);
  expected.push_back(0);
  x509(expected, p.client.der);
  expected.push_back(0);
  x509(expected, p.ap.der);
  // The ASU signs only the result attribute. The AP additionally signs
  // the challenges, both ephemeral keys, identities and ASU signature.
  return check(in, expected, p.authority, result) && check(in, expected, p.ap, 0) &&
      in.size() == expected.size() && agreement_.derive(peer, ae_nonce, challenge_, bk);
}
} // namespace sta_wapi
