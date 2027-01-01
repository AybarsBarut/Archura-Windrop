// SPDX-License-Identifier: GPL-2.0-only
#include "sta_eap.h"

#include <windows.h>
#include <wincrypt.h>
#include <cstring>

namespace sta_eap {
namespace {
constexpr size_t kMaxFlight = 128 * 1024;
// IANA TLS Supported Groups, not the IEEE 802.11 SAE group registry.
constexpr uint16_t kSecp384r1 = 0x0018;
size_t be16(const uint8_t *p) { return (size_t(p[0]) << 8) | p[1]; }
size_t be24(const uint8_t *p) { return (size_t(p[0]) << 16) | be16(p + 1); }

// Only TLS 1.2 exposes the certificate flight. Check public key sizes in
// addition to EAPHost's chain, server-name and trust-anchor checks.
bool certificates(const uint8_t *p, size_t n) {
  if (n <= 3 || be24(p) != n - 3) return false;
  size_t i = 3;
  while (i < n) {
    if (n - i < 3) return false;
    const auto bytes = be24(p + i);
    i += 3;
    if (!bytes || bytes > n - i) return false;
    auto cert = CertCreateCertificateContext(X509_ASN_ENCODING, p + i, static_cast<DWORD>(bytes));
    if (!cert) return false;
    auto &key = cert->pCertInfo->SubjectPublicKeyInfo;
    const auto &params = key.Algorithm.Parameters;
    constexpr uint8_t curve[] = {6, 5, 43, 129, 4, 0, 34}; // secp384r1
    const auto oid = key.Algorithm.pszObjId;
    const bool suitable = oid &&
        ((!std::strcmp(oid, szOID_RSA_RSA) && CertGetPublicKeyLength(X509_ASN_ENCODING, &key) >= 3072) ||
         (!std::strcmp(oid, szOID_ECC_PUBLIC_KEY) && params.cbData == sizeof(curve) &&
          !std::memcmp(params.pbData, curve, sizeof(curve))));
    CertFreeCertificateContext(cert);
    if (!suitable) return false;
    i += bytes;
  }
  return true;
}
} // namespace

bool SuitePolicy::hello(const uint8_t *p, size_t n) {
  if (n < 38 || be16(p) != 0x0303 || p[34] > 32) return false;
  size_t i = 35 + p[34];
  if (n - 3 < i || p[i + 2]) return false;
  const auto cipher = be16(p + i);
  i += 3;
  // TLS 1.2 ECDHE-{ECDSA,RSA}-AES256-GCM-SHA384.
  if (!retry_ && (cipher == 0xc02c || cipher == 0xc030)) {
    state_ = State::Certificate;
    return true;
  }
  if (cipher != 0x1302 || n - i < 2 || be16(p + i) != n - i - 2) return false;
  // TLS 1.3: the certificate is encrypted. Leave its verification to
  // EAPHost; check supported_versions and the server's actual key_share.
  bool tls13 = false, share = false, retry = false;
  i += 2;
  while (i < n) {
    if (n - i < 4) return false;
    const auto type = be16(p + i), len = be16(p + i + 2);
    i += 4;
    if (len > n - i) return false;
    if (type == 43) {
      if (tls13 || len != 2 || be16(p + i) != 0x0304) return false;
      tls13 = true;
    } else if (type == 51) {
      if (share || len < 2 || be16(p + i) != kSecp384r1) return false;
      retry = len == 2;
      if (!retry && (len != 101 || be16(p + i + 2) != 97 || p[i + 4] != 4)) return false;
      share = true;
    }
    i += len;
  }
  if (!tls13 || !share || (retry && retry_)) return false;
  if (retry) retry_ = true;
  else state_ = State::Ready;
  return true;
}

bool SuitePolicy::record(const uint8_t *p, size_t n) {
  if (n > kMaxFlight - handshake_.size()) return false;
  handshake_.insert(handshake_.end(), p, p + n);
  size_t offset = 0;
  while (!ready() && handshake_.size() - offset >= 4) {
    const auto *msg = handshake_.data() + offset;
    const size_t size = be24(msg + 1);
    if (size > kMaxFlight - 4) return false;
    if (size + 4 > handshake_.size() - offset) break;
    const auto *data = msg + 4;
    if (state_ == State::Hello) {
      if (msg[0] != 2 || !hello(data, size)) return false;
    } else if (state_ == State::Certificate) {
      if (msg[0] != 11 || !certificates(data, size)) return false;
      state_ = State::Exchange;
    } else if (msg[0] != 22) { // optional TLS 1.2 CertificateStatus
      if (msg[0] != 12 || size < 101 || data[0] != 3 || be16(data + 1) != kSecp384r1 ||
          data[3] != 97 || data[4] != 4) return false;
      state_ = State::Ready;
    }
    offset += 4 + size;
  }
  handshake_.erase(handshake_.begin(), handshake_.begin() + offset);
  return true;
}

bool SuitePolicy::observe(const uint8_t *p, size_t len) {
  if (!valid_request(p, len)) return false;
  if (p[4] != 1 || p[8] == 1 || p[8] == 2) return true;
  const size_t end = 4 + be16(p + 2);
  if (p[8] != 13 || end < 10) return false;
  if (ready()) return true;
  // Only count retransmitted fragments once. EAPHost still gets each one.
  if (!last_.empty() && p[5] == last_[5])
    return last_.size() == end && !std::memcmp(p, last_.data(), end);
  last_.assign(p, p + end);
  const size_t start = (p[9] & 0x80) ? 14 : 10;
  if (end < start || end - start > kMaxFlight - records_.size()) return false;
  records_.insert(records_.end(), p + start, p + end);
  size_t offset = 0;
  while (!ready() && records_.size() - offset >= 5) {
    const auto *r = records_.data() + offset;
    const auto n = be16(r + 3);
    if (n > 16384) return false;
    if (n + 5 > records_.size() - offset) break;
    if (r[0] == 22) {
      if (!record(r + 5, n)) return false;
    } else if (!(retry_ && r[0] == 20 && n == 1 && r[5] == 1)) {
      return false;
    }
    offset += 5 + n;
  }
  records_.erase(records_.begin(), records_.begin() + offset);
  return true;
}
} // namespace sta_eap
