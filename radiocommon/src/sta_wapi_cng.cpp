// SPDX-License-Identifier: GPL-2.0-only
#include "sta_wapi_cng.h"
#include "crypto.h"
#include <windows.h>
#include <bcrypt.h>
#include <algorithm>
#include <cstring>

namespace sta_wapi {
namespace {
// The WAPI curve is a named Windows provider curve, not NIST P-192.
// Never accept a different curve or explicit parameters from a frame.
bool provider(BCRYPT_ALG_HANDLE &alg, LPCWSTR operation) {
  wchar_t curve[] = BCRYPT_ECC_CURVE_EC192WAPI;
  return BCryptOpenAlgorithmProvider(&alg, operation, nullptr, 0) >= 0 &&
      BCryptSetProperty(alg, BCRYPT_ECC_CURVE_NAME, reinterpret_cast<PUCHAR>(curve), sizeof(curve), 0) >= 0;
}

struct Public {
  BCRYPT_ECCKEY_BLOB header{};
  uint8_t coordinates[48]{};
};
static_assert(sizeof(Public) == 56);
struct Key {
  BCRYPT_KEY_HANDLE handle = nullptr;
  ~Key() { if (handle) BCryptDestroyKey(handle); }
  bool load(BCRYPT_ALG_HANDLE alg, const Point &p, ULONG magic) {
    if (p.front() != 4) return false;
    Public blob{{magic, 24}};
    std::memcpy(blob.coordinates, p.data()+1, 48);
    return BCryptImportKeyPair(alg, nullptr, BCRYPT_ECCPUBLIC_BLOB, &handle,
        reinterpret_cast<PUCHAR>(&blob), sizeof(blob), 0) >= 0;
  }
};
struct Secret {
  BCRYPT_SECRET_HANDLE handle = nullptr;
  uint8_t shared[24]{}, digest[32]{};
  ~Secret() {
    if (handle) BCryptDestroySecret(handle);
    SecureZeroMemory(shared, sizeof(shared));
    SecureZeroMemory(digest, sizeof(digest));
  }
};
} // namespace

void Agreement::clear() {
  if (key_) BCryptDestroyKey(key_);
  if (alg_) BCryptCloseAlgorithmProvider(alg_, 0);
  key_ = alg_ = nullptr;
}
bool Agreement::start(Point &pub) {
  clear();
  Public blob{};
  ULONG done = 0;
  if (!provider(alg_, BCRYPT_ECDH_ALGORITHM) || BCryptGenerateKeyPair(alg_, &key_, 0, 0) < 0 ||
      BCryptFinalizeKeyPair(key_, 0) < 0 ||
      BCryptExportKey(key_, nullptr, BCRYPT_ECCPUBLIC_BLOB, reinterpret_cast<PUCHAR>(&blob),
                      sizeof(blob), &done, 0) < 0 || done != sizeof(blob) ||
      blob.header.dwMagic != BCRYPT_ECDH_PUBLIC_GENERIC_MAGIC || blob.header.cbKey != 24) {
    clear();
    return false;
  }
  pub[0] = 4;
  std::memcpy(pub.data()+1, blob.coordinates, 48);
  return true;
}
bool Agreement::derive(const Point &peer, const uint8_t ae_nonce[32], const uint8_t sta_nonce[32], uint8_t bk[16]) {
  Key remote;
  Secret secret;
  ULONG n = 0;
  if (!key_ || !remote.load(alg_, peer, BCRYPT_ECDH_PUBLIC_GENERIC_MAGIC) ||
      BCryptSecretAgreement(key_, remote.handle, &secret.handle, 0) < 0 ||
      BCryptDeriveKey(secret.handle, BCRYPT_KDF_RAW_SECRET, nullptr, secret.shared, 24, &n, 0) < 0 ||
      n != 24) return false;
  // CNG supplies the shared secret little-endian; WAI takes network order.
  std::reverse(secret.shared, secret.shared + 24);
  constexpr char label[] = "base key expansion for key and additional nonce";
  uint8_t context[64 + sizeof(label) - 1];
  std::memcpy(context, ae_nonce, 32);
  std::memcpy(context+32, sta_nonce, 32);
  std::memcpy(context+64, label, sizeof(label)-1);
  if (!crypto::hmac_sha256(secret.shared, 24, context, sizeof(context), secret.digest)) return false;
  std::memcpy(bk, secret.digest, 16);
  return true;
}
bool verify(const Point &signer, const uint8_t *data, size_t len, const Signature &signature) {
  BCRYPT_ALG_HANDLE alg = nullptr;
  bool ok = false;
  if (provider(alg, BCRYPT_ECDSA_ALGORITHM)) {
    Key public_key;
    uint8_t hash[32]{};
    ok = public_key.load(alg, signer, BCRYPT_ECDSA_PUBLIC_GENERIC_MAGIC) &&
        crypto::sha256(data, len, hash) &&
        BCryptVerifySignature(public_key.handle, nullptr, hash, sizeof(hash),
                              const_cast<PUCHAR>(signature.data()), 48, 0) >= 0;
  }
  if (alg) BCryptCloseAlgorithmProvider(alg, 0);
  return ok;
}
} // namespace sta_wapi
