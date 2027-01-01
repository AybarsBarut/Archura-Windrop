// SPDX-License-Identifier: GPL-2.0-only
#undef NDEBUG
#include <cassert>
#include <algorithm>
#include <cstdio>
#include <cstring>
#include <windows.h>
#include <bcrypt.h>
#include <ncrypt.h>
#include "sta_wapi.h"
#include "crypto.h"

namespace {
using namespace sta_wapi;
struct TestSigner {
  BCRYPT_ALG_HANDLE alg = nullptr;
  BCRYPT_KEY_HANDLE key = nullptr;
  Point pub{};
  TestSigner() {
    wchar_t curve[] = BCRYPT_ECC_CURVE_EC192WAPI;
    assert(BCryptOpenAlgorithmProvider(&alg, BCRYPT_ECDSA_ALGORITHM, nullptr, 0) >= 0);
    assert(BCryptSetProperty(alg, BCRYPT_ECC_CURVE_NAME, reinterpret_cast<PUCHAR>(curve), sizeof(curve), 0) >= 0);
    assert(BCryptGenerateKeyPair(alg, &key, 0, 0) >= 0);
    assert(BCryptFinalizeKeyPair(key, 0) >= 0);
    uint8_t blob[56];
    ULONG n = 0;
    assert(BCryptExportKey(key, nullptr, BCRYPT_ECCPUBLIC_BLOB, blob, sizeof(blob), &n, 0) >= 0 && n == 56);
    pub[0] = 4;
    std::memcpy(pub.data()+1, blob+8, 48);
  }
  Signature sign(const uint8_t *data, size_t len) {
    uint8_t hash[32];
    assert(crypto::sha256(data, len, hash));
    Signature sig{};
    ULONG n = 0;
    assert(BCryptSignHash(key, nullptr, hash, sizeof(hash), sig.data(), 48, &n, 0) >= 0 && n == 48);
    return sig;
  }
  ~TestSigner() { BCryptDestroyKey(key); BCryptCloseAlgorithmProvider(alg,0); }
};

struct Fixture : Profile {
  TestSigner signer;
  bool sign(const Bytes &data, Signature &sig) override {
    sig = signer.sign(data.data(), data.size());
    return true;
  }
};

void put(Bytes &dst, const Bytes &src) { dst.insert(dst.end(), src.begin(), src.end()); }
void length(Bytes &dst, size_t n) { put(dst, {uint8_t(n >> 8), uint8_t(n)}); }
void field(Bytes &dst, const Bytes &v) {
  put(dst, {0,1});
  length(dst, v.size());
  put(dst, v);
}
const Bytes curve_id{1,0,11,6,9,42,129,28,215,99,1,1,2,1};

void signed_by(Bytes &out, size_t off, const Identity &id, TestSigner &key) {
  const auto sig = key.sign(out.data() + off, out.size() - off);
  Bytes attr;
  field(attr, id.id);
  put(attr, {0,16,1,1});
  put(attr, curve_id);
  length(attr, sig.size());
  attr.insert(attr.end(), sig.begin(), sig.end());
  out.push_back(1);
  length(out, attr.size());
  put(out, attr);
}
Bytes packet(uint8_t type, const Bytes &payload) {
  Bytes out{0,1,1,type,0,0};
  length(out, payload.size()+12);
  put(out, {0,type,0,0});
  put(out, payload);
  return out;
}
// Only transient, unnamed KSP keys. No certificate store, network or registry.
void provider_profile() {
  NCRYPT_PROV_HANDLE provider{};
  NCRYPT_KEY_HANDLE key{};
  assert(NCryptOpenStorageProvider(&provider, MS_KEY_STORAGE_PROVIDER, 0) == ERROR_SUCCESS);
  assert(NCryptCreatePersistedKey(provider, &key, NCRYPT_ECDSA_ALGORITHM, nullptr, 0, 0) == ERROR_SUCCESS);
  wchar_t curve[] = BCRYPT_ECC_CURVE_EC192WAPI;
  assert(NCryptSetProperty(key, NCRYPT_ECC_CURVE_NAME_PROPERTY, reinterpret_cast<PBYTE>(curve),
                           sizeof(curve), 0) == ERROR_SUCCESS);
  assert(NCryptFinalizeKey(key, NCRYPT_SILENT_FLAG) == ERROR_SUCCESS);
  DWORD n = 0;
  uint8_t blob[56]{};
  assert(NCryptExportKey(key, 0, BCRYPT_ECCPUBLIC_BLOB, nullptr, blob, sizeof(blob), &n, 0) == ERROR_SUCCESS);
  assert(n == sizeof(blob));
  const Bytes body{5,9,8,7,1};
  Signature sig{};
  assert(sign_wai(key, body, sig));
  NCryptFreeObject(key);
  NCryptFreeObject(provider);

  // Synthetic DER container for the pinned-public-key reader. The outer
  // signature field is a placeholder: trust here comes from the explicit pin.
  auto seq = [](const Bytes &data) {
    assert(data.size() < 256);
    Bytes out{0x30};
    if (data.size() >= 128) out.push_back(0x81);
    out.push_back(uint8_t(data.size()));
    put(out, data);
    return out;
  };
  const Bytes alg = seq({6,8,42,134,72,206,61,4,3,2});
  const Bytes name = seq({0x31,10,0x30,8,6,3,85,4,3,12,1,'X'});
  const Bytes serial{2,2,0,0x81};
  Bytes tbs = serial;
  put(tbs, alg);
  put(tbs, name);
  Bytes validity;
  for (const std::string date : {"200101000000Z","490101000000Z"}) {
    put(validity, {23,13});
    validity.insert(validity.end(), date.begin(), date.end());
  }
  put(tbs, seq(validity));
  put(tbs, name);
  Bytes oid{6,7,42,134,72,206,61,2,1};
  oid.insert(oid.end(), curve_id.begin()+3, curve_id.end());
  Bytes spki = seq(oid);
  put(spki, {3,50,0,4});
  spki.insert(spki.end(), blob+8, blob+56);
  put(tbs, seq(spki));
  Bytes cert = seq(tbs);
  put(cert, alg);
  put(cert, {3,2,0,1});
  Identity pinned;
  pinned.der = seq(cert);
  assert(decode_pinned(pinned));
  Bytes expected = name;
  put(expected, name);
  put(expected, serial);
  assert(pinned.id == expected);
  assert(verify(pinned.key, body.data(), body.size(), sig));
  auto at = std::search(pinned.der.begin(), pinned.der.end(), oid.begin(), oid.end());
  assert(at != pinned.der.end());
  at[oid.size()-1] ^= 1;
  assert(!decode_pinned(pinned));
  std::puts("PASS: WAPI-CERT transient Windows KSP, pinned X.509 identity and curve binding");
}

void transcript() {
  TestSigner server, access;
  auto profile = std::make_unique<Fixture>();
  const Identity asu = profile->authority = {{1}, {2,3}, server.pub};
  const Identity ap = profile->ap = {Bytes(1540, 7), {4,5}, access.pub};
  const Identity client = profile->client = {Bytes(1500, 8), {6,7}, profile->signer.pub};
  uint8_t addr[12]{2,0,0,0,0,1,2,0,0,0,0,2};
  Session session;
  auto ie = association(true);
  assert(!offers_psk(ie.data(), ie.size()) && offers_cert(ie.data(), ie.size()));
  assert(session.begin_certificate(addr, addr+6, ie, std::move(profile)));
  assert(session.authenticating());
  Bytes act(33, 0x19), reply;
  act[0] = 0;
  field(act, asu.id);
  field(act, ap.der);
  put(act, curve_id);
  const auto receive = [&](const Bytes &p) { return session.receive(p.data(), p.size(), reply); };
  assert(!receive(packet(8, Bytes(62))));
  auto bad = act;
  bad[100] ^= 1;
  assert(!receive(packet(3, bad)));
  auto parts = fragments(packet(3, act));
  assert(parts.size() == 2 && !receive(parts.back()));
  assert(receive(parts[0]) && reply.empty());
  auto other = parts[1];
  other[9]++;
  assert(!receive(other));
  assert(receive(parts[1]) && reply.size() > 1400 && reply[3] == 4);
  const Bytes req(reply.begin()+12, reply.end());
  assert(receive(packet(3, act)) && std::equal(req.begin(), req.end(), reply.begin()+12));
  assert(req[0] == 4 && req[65] == 49);
  Signature client_sig{};
  std::memcpy(client_sig.data(), req.data()+req.size()-48, 48);
  assert(verify(client.key, req.data(), 115+4+ap.id.size()+4+client.der.size()+14, client_sig));

  Agreement remote;
  Point pub{}, peer{};
  assert(remote.start(pub));
  std::memcpy(peer.data(), req.data()+66, 49);
  const Bytes nae(32, 0x51);
  Bytes rsp{12};
  rsp.insert(rsp.end(), req.begin()+33, req.begin()+65);
  put(rsp, nae);
  rsp.push_back(0);
  rsp.insert(rsp.end(), req.begin()+65, req.begin()+115);
  rsp.push_back(49);
  rsp.insert(rsp.end(), pub.begin(), pub.end());
  field(rsp, ap.id);
  field(rsp, client.id);
  Bytes result = nae;
  result.insert(result.end(), req.begin()+33, req.begin()+65);
  result.push_back(0);
  field(result, client.der);
  result.push_back(0);
  field(result, ap.der);
  const auto offset = rsp.size();
  rsp.push_back(2);
  length(rsp, result.size());
  put(rsp, result);
  signed_by(rsp, offset, asu, server);
  auto wrong = rsp;
  wrong.back() ^= 1;
  signed_by(wrong, 0, ap, access);
  assert(!receive(packet(5, wrong)));
  signed_by(rsp, 0, ap, access);
  wrong = rsp;
  wrong.back() ^= 1;
  assert(!receive(packet(5, wrong)));
  wrong = rsp;
  wrong[1] ^= 1;
  assert(!receive(packet(5, wrong)));
  assert(!receive(packet(8, Bytes(62))));
  for (const auto &frag : fragments(packet(5, rsp))) assert(receive(frag) && reply.empty());
  assert(!session.authenticating());
  assert(!receive(packet(5, rsp)) && !session.ready());
  uint8_t bk[16]{}, id[32]{};
  assert(remote.derive(peer, nae.data(), req.data()+33, bk));
  assert(crypto::hmac_sha256(bk, 16, addr, 12, id));
  Bytes unicast(62, 1);
  unicast[0] = unicast[17] = 0;
  std::memcpy(unicast.data()+1, id, 16);
  std::memcpy(unicast.data()+18, addr, 12);
  assert(receive(packet(8, unicast)) && reply[3] == 9);
  assert(std::equal(ie.begin(), ie.end(), reply.begin()+12+94));
  std::puts("PASS: WAPI-CERT pinned activation, fragmented WAI, mutual signatures, BKID and unicast handoff");
}
} // namespace

void test_wapi_certificate() {
  provider_profile();
  transcript();
  Agreement a, b;
  Point ap{}, sta{};
  assert(a.start(ap) && b.start(sta) && ap != sta);
  uint8_t n1[32]{1}, n2[32]{2}, first[16]{}, second[16]{};
  assert(a.derive(sta, n1, n2, first) && b.derive(ap, n1, n2, second));
  assert(!std::memcmp(first, second, 16));
  assert(b.derive(ap, n2, n1, second) && std::memcmp(first, second, 16));
  a.clear();
  assert(!a.derive(sta, n1, n2, first));
  TestSigner asu;
  auto sig = asu.sign(n1, sizeof(n1));
  assert(verify(asu.pub, n1, sizeof(n1), sig));
  assert(!verify(asu.pub, n2, sizeof(n2), sig));
  std::puts("PASS: Windows CNG ec192wapi provider, ECDH agreement, ECDSA signature and nonce binding");
}
