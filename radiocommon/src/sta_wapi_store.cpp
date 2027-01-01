// SPDX-License-Identifier: GPL-2.0-only
#include "sta_wapi.h"
#include "crypto.h"

#include <windows.h>
#include <wincrypt.h>
#include <ncrypt.h>
#include <cstring>

namespace sta_wapi {
namespace {
struct Store {
  HCERTSTORE handle = nullptr;
  ~Store() { if (handle) CertCloseStore(handle, 0); }
};
struct Context {
  PCCERT_CONTEXT cert = nullptr;
  ~Context() { if (cert) CertFreeCertificateContext(cert); }
};
struct SigningKey {
  HCRYPTPROV_OR_NCRYPT_KEY_HANDLE handle = 0;
  BOOL owned = FALSE;
  ~SigningKey() { if (owned && handle) NCryptFreeObject(handle); }
};

// The administrator pins three public certificates, not private-key blobs.
// The only key operation allowed here is a silent signature by the matching
// LocalMachine certificate. Neither discovery nor UI reads the key.
class Machine final : public Profile {
 public:
  bool sign(const Bytes &body, Signature &sig) override {
    Store store;
    store.handle = CertOpenStore(CERT_STORE_PROV_SYSTEM_W, 0, 0,
        CERT_SYSTEM_STORE_LOCAL_MACHINE | CERT_STORE_OPEN_EXISTING_FLAG | CERT_STORE_READONLY_FLAG, L"MY");
    if (!store.handle) return false;
    Context wanted{CertCreateCertificateContext(X509_ASN_ENCODING, client.der.data(), DWORD(client.der.size()))};
    if (!wanted.cert) return false;
    Context found{CertFindCertificateInStore(store.handle, X509_ASN_ENCODING, 0,
        CERT_FIND_EXISTING, wanted.cert, nullptr)};
    if (!found.cert || found.cert->cbCertEncoded != client.der.size() ||
        std::memcmp(found.cert->pbCertEncoded, client.der.data(), client.der.size())) return false;
    SigningKey key;
    DWORD spec = 0;
    constexpr DWORD flags = CRYPT_ACQUIRE_ONLY_NCRYPT_KEY_FLAG | CRYPT_ACQUIRE_SILENT_FLAG |
                            CRYPT_ACQUIRE_NO_HEALING;
    if (!CryptAcquireCertificatePrivateKey(found.cert, flags, nullptr, &key.handle, &spec, &key.owned)
        || spec != CERT_NCRYPT_KEY_SPEC) return false;
    return sign_wai(key.handle, body, sig);
  }
};

std::wstring hex(const uint8_t *p, size_t n) {
  std::wstring out;
  constexpr wchar_t digits[] = L"0123456789ABCDEF";
  for (size_t i = 0; i < n; ++i) {
    out.push_back(digits[p[i] >> 4]);
    out.push_back(digits[p[i] & 15]);
  }
  return out;
}

bool load(const std::wstring &path, LPCWSTR name, Identity &id) {
  id.der.resize(8192);
  DWORD n = DWORD(id.der.size());
  if (RegGetValueW(HKEY_LOCAL_MACHINE, path.c_str(), name, RRF_RT_REG_BINARY | RRF_SUBKEY_WOW6464KEY,
                   nullptr, id.der.data(), &n) != ERROR_SUCCESS || !n) return false;
  id.der.resize(n);
  return decode_pinned(id);
}
} // namespace

bool sign_wai(uintptr_t handle, const Bytes &body, Signature &sig) {
  DWORD n = 0;
  wchar_t curve[64]{};
  if (NCryptGetProperty(handle, NCRYPT_ECC_CURVE_NAME_PROPERTY, reinterpret_cast<PBYTE>(curve),
          sizeof(curve), &n, NCRYPT_SILENT_FLAG) != ERROR_SUCCESS ||
      n != sizeof(BCRYPT_ECC_CURVE_EC192WAPI) ||
      std::memcmp(curve, BCRYPT_ECC_CURVE_EC192WAPI, n)) return false;
  uint8_t hash[32]{};
  return crypto::sha256(body.data(), body.size(), hash) &&
      NCryptSignHash(handle, nullptr, hash, sizeof(hash), sig.data(), DWORD(sig.size()),
                     &n, NCRYPT_SILENT_FLAG) == ERROR_SUCCESS && n == sig.size();
}

bool decode_pinned(Identity &id) {
  if (id.der.empty() || id.der.size() > 8192) return false;
  const DWORD n = DWORD(id.der.size());
  Context ctx{CertCreateCertificateContext(X509_ASN_ENCODING, id.der.data(), n)};
  if (!ctx.cert || ctx.cert->cbCertEncoded != n || CertVerifyTimeValidity(nullptr, ctx.cert->pCertInfo)) return false;
  const auto &info = *ctx.cert->pCertInfo;
  const auto &pub = info.SubjectPublicKeyInfo;
  constexpr uint8_t named[]{6,9,0x2a,0x81,0x1c,0xd7,0x63,1,1,2,1};
  if (!pub.Algorithm.pszObjId ||
      (std::strcmp(pub.Algorithm.pszObjId, "1.2.156.11235.1.1.1") &&
       std::strcmp(pub.Algorithm.pszObjId, "1.2.840.10045.2.1")) ||
      pub.Algorithm.Parameters.cbData != sizeof(named) ||
      std::memcmp(pub.Algorithm.Parameters.pbData, named, sizeof(named)) ||
      pub.PublicKey.cUnusedBits || pub.PublicKey.cbData != 49 || pub.PublicKey.pbData[0] != 4)
    return false;
  std::memcpy(id.key.data(), pub.PublicKey.pbData, 49);
  const auto &sn = info.SerialNumber;
  if (!info.Subject.cbData || !info.Issuer.cbData || !sn.cbData || sn.cbData > 21) return false;
  id.id.assign(info.Subject.pbData, info.Subject.pbData + info.Subject.cbData);
  id.id.insert(id.id.end(), info.Issuer.pbData, info.Issuer.pbData + info.Issuer.cbData);
  // Windows exposes serials in little-endian order; restore positive DER INTEGER.
  DWORD len = sn.cbData;
  while (len > 1 && !sn.pbData[len-1]) --len;
  const bool pad = (sn.pbData[len-1] & 0x80) != 0;
  id.id.push_back(2);
  id.id.push_back(uint8_t(len + pad));
  if (pad) id.id.push_back(0);
  while (len) id.id.push_back(sn.pbData[--len]);
  return id.id.size() <= 2048;
}

std::unique_ptr<Profile> machine_profile(const std::string &ssid, const uint8_t ap[6]) {
  if (ssid.empty() || ssid.size() > 32) return {};
  const auto path = L"SOFTWARE\\windrop\\WAPI\\" +
      hex(reinterpret_cast<const uint8_t *>(ssid.data()), ssid.size()) + L"\\" + hex(ap, 6);
  auto p = std::make_unique<Machine>();
  if (!load(path, L"ClientCertificate", p->client) || !load(path, L"AccessPointCertificate", p->ap) ||
      !load(path, L"AuthorityCertificate", p->authority) || p->client.key == p->ap.key ||
      p->client.key == p->authority.key || p->ap.key == p->authority.key) return {};
  return p;
}
} // namespace sta_wapi
