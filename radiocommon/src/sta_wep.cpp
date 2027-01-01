// SPDX-License-Identifier: GPL-2.0-only
#include "sta_wep.h"
#include "awdl_fcs.h"
#include "crypto.h"
#include <windows.h>
#include <bcrypt.h>
#include <cstring>

namespace sta_wep {
Profile::~Profile() { SecureZeroMemory(key.data(), key.size()); }

Session::~Session() { clear(); }

void Session::clear() {
  if (_provider) BCryptCloseAlgorithmProvider(static_cast<BCRYPT_ALG_HANDLE>(_provider), 0);
  _provider = nullptr;
  _profile = Profile{};
  _next = _used = 0;
}

bool Session::begin(const Profile &profile) {
  if (_provider && profile.valid() && profile.length == _profile.length && profile.key == _profile.key) {
    // Reassociation or a slot change must not restart the sequence for the same key.
    _profile = profile;
    return _used < (1u << 24);
  }
  clear();
  if (!profile.valid()) return false;
  BOOLEAN fips = FALSE;
  if (BCryptGetFipsAlgorithmMode(&fips) < 0 || fips) return false;
  if (!crypto::random_bytes(reinterpret_cast<uint8_t *>(&_next), 3)) return false;
  BCRYPT_ALG_HANDLE provider = nullptr;
  if (BCryptOpenAlgorithmProvider(&provider, BCRYPT_RC4_ALGORITHM, nullptr, 0) < 0) return false;
  _provider = provider;
  _profile = profile;
  return true;
}

bool Session::transform(const uint8_t iv[3], uint8_t *data, size_t len) const {
  if (!_provider || len < 4 || len > 4096) return false;
  uint8_t material[16]{};
  std::memcpy(material, iv, 3);
  std::memcpy(material + 3, _profile.key.data(), _profile.length);
  BCRYPT_KEY_HANDLE key = nullptr;
  const auto status = BCryptGenerateSymmetricKey(static_cast<BCRYPT_ALG_HANDLE>(_provider), &key,
                                                nullptr, 0, material, 3 + _profile.length, 0);
  SecureZeroMemory(material, sizeof(material));
  if (status < 0) return false;
  ULONG done = 0;
  const ULONG n = static_cast<ULONG>(len);
  const bool ok = BCryptEncrypt(key, data, n, nullptr, nullptr, 0, data, n, &done, 0) >= 0 && done == n;
  BCryptDestroyKey(key);
  return ok;
}

bool Session::seal(std::vector<uint8_t> &f, size_t h) {
  if (!_provider || h < 24 || h >= f.size() || f.size() - h > 4092 || _used >= (1u << 24))
    return false;
  const uint32_t crc = awdl::crc32_ieee(f.data() + h, f.size() - h);
  f[1] |= 0x40;
  const uint32_t iv = _next++ & 0xffffff;
  ++_used;
  f.insert(f.begin() + h, {static_cast<uint8_t>(iv >> 16), static_cast<uint8_t>(iv >> 8),
                           static_cast<uint8_t>(iv), static_cast<uint8_t>(_profile.index << 6)});
  for (unsigned i = 0; i < 4; ++i) f.push_back(static_cast<uint8_t>(crc >> (8 * i)));
  return transform(f.data() + h, f.data() + h + 4, f.size() - h - 4);
}

bool Session::open(const uint8_t *body, size_t len, std::vector<uint8_t> &plain) const {
  plain.clear();
  if (!_provider || !body || len <= 8 || len > 4100 || body[3] != (_profile.index << 6)) return false;
  std::vector<uint8_t> bytes(body + 4, body + len);
  if (!transform(body, bytes.data(), bytes.size())) return false;
  const size_t n = bytes.size() - 4;
  const uint32_t crc = awdl::crc32_ieee(bytes.data(), n);
  uint32_t icv = 0;
  for (unsigned i = 0; i < 4; ++i) icv |= static_cast<uint32_t>(bytes[n + i]) << (8 * i);
  if (crc != icv) return false;
  bytes.resize(n);
  plain.swap(bytes);
  return true;
}
} // namespace sta_wep
