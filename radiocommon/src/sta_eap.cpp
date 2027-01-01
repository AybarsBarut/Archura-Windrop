// SPDX-License-Identifier: GPL-2.0-only
#include "sta_eap.h"

#include <windows.h>
#include <objbase.h>
#include <wtsapi32.h>
#include <charconv>
#include <eaphostpeerconfigapis.h>
#include <EapHostPeerTypes.h>
#include <eappapis.h>
#include <memory>
#include <cstring>

namespace sta_eap {
namespace {
struct Release {
  void operator()(IUnknown *p) const { p->Release(); }
};
struct Com {
  HRESULT hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
  ~Com() { if (SUCCEEDED(hr)) CoUninitialize(); }
};
DWORD peer_flags(bool user, bool suite192) {
  return (user ? EAP_FLAG_USER_AUTH : EAP_FLAG_MACHINE_AUTH) |
         EAP_FLAG_NON_INTERACTIVE | EAP_FLAG_SUPRESS_UI |
         EAP_FLAG_SERVER_VALIDATION_REQUIRED | EAP_FLAG_CONFG_READONLY |
         (suite192 ? EAP_FLAG_ONLY_EAP_TLS | EAP_FLAG_DISABLE_SESSION_RESUMPTION : 0);
}

struct Console {
  HANDLE primary = nullptr;
  ~Console() { if (primary) CloseHandle(primary); }

  // Never accept a session ID or a token handle from a station config.
  // Re-open only the physical console, and bind it to the same logon as
  // the profile the service observed before taking over the adapter.
  bool matches(uint64_t expected) {
    const DWORD id = WTSGetActiveConsoleSessionId();
    if (!expected || !id || id == 0xffffffff || !WTSQueryUserToken(id, &primary)) return false;
    TOKEN_STATISTICS stats{};
    DWORD n = 0;
    if (!GetTokenInformation(primary, TokenStatistics, &stats, sizeof(stats), &n) ||
        n != sizeof(stats) || WTSGetActiveConsoleSessionId() != id) return false;
    const auto &luid = stats.AuthenticationId;
    const uint64_t actual = (uint64_t(uint32_t(luid.HighPart)) << 32) | luid.LowPart;
    return expected == actual;
  }
};
struct Blob {
  DWORD size = 0;
  BYTE *bytes = nullptr;
  ~Blob() { if (bytes) EapHostPeerFreeMemory(bytes); }
};
bool config_blob(const std::string &xml, DWORD flags, EAP_METHOD_TYPE &type, Blob &blob) {
  if (xml.empty() || xml.size() > 65536 || xml.find('<') == std::string::npos ||
      xml.find("<!") != std::string::npos || xml.find(char(0)) != std::string::npos) return false;
  Com com;
  if (FAILED(com.hr) && com.hr != RPC_E_CHANGED_MODE) return false;
  IXMLDOMDocument2 *raw_doc = nullptr;
  if (FAILED(CoCreateInstance(__uuidof(DOMDocument60), nullptr, CLSCTX_INPROC_SERVER,
                              IID_PPV_ARGS(&raw_doc)))) return false;
  std::unique_ptr<IXMLDOMDocument2, Release> doc(raw_doc);
  if (FAILED(doc->put_async(VARIANT_FALSE)) || FAILED(doc->put_resolveExternals(VARIANT_FALSE)) ||
      FAILED(doc->put_validateOnParse(VARIANT_FALSE))) return false;
  const int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, xml.data(), static_cast<int>(xml.size()), nullptr, 0);
  if (!n) return false;
  BSTR input = SysAllocStringLen(nullptr, n);
  if (!input) return false;
  VARIANT_BOOL ok = VARIANT_FALSE;
  if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, xml.data(), static_cast<int>(xml.size()), input, n) == n)
    doc->loadXML(input, &ok);
  SysFreeString(input);
  IXMLDOMElement *raw_root = nullptr;
  if (!ok || FAILED(doc->get_documentElement(&raw_root)) || !raw_root) return false;
  std::unique_ptr<IXMLDOMElement, Release> root(raw_root);
  EAP_ERROR *error = nullptr;
  const DWORD status = EapHostPeerConfigXml2Blob(flags, root.get(), &blob.size, &blob.bytes, &type, &error);
  if (error) EapHostPeerFreeErrorMemory(error);
  return !status && blob.bytes && blob.size && type.eapType.dwVendorId == 0 &&
         (type.eapType.type == 13 || type.eapType.type == 25 || type.eapType.type == 21);
}
struct PeerError {
  EAP_ERROR *ptr = nullptr;
  ~PeerError() { if (ptr) EapHostPeerFreeEapError(ptr); }
};
} // namespace

bool same_console_logon(uint64_t expected) {
  return Console{}.matches(expected);
}

bool parse_user_profile(const std::string &value, uint64_t &logon, std::string &hex) {
  if (value.size() <= 17 || value[16] != ':' || value.size() > 17 + 131072 ||
      (value.size() - 17) % 2 || value.find_first_not_of("0123456789abcdefABCDEF", 17) != std::string::npos)
    return false;
  uint64_t id = 0;
  const auto last = value.data() + 16;
  const auto parsed = std::from_chars(value.data(), last, id, 16);
  if (parsed.ec != std::errc{} || parsed.ptr != last || !id) return false;
  logon = id;
  hex = value.substr(17);
  return true;
}

unsigned profile_method(const std::string &config, bool user, bool suite192) {
  EAP_METHOD_TYPE type{};
  Blob blob;
  return config_blob(config, peer_flags(user, suite192), type, blob) &&
      (!suite192 || type.eapType.type == 13) ? type.eapType.type : 0;
}

bool Peer::begin(const std::string &config, bool suite192, uint64_t logon) {
  close();
  EAP_METHOD_TYPE type{};
  Blob blob;
  const DWORD flags = peer_flags(logon != 0, suite192);
  if (!config_blob(config, flags, type, blob) || (suite192 && type.eapType.type != 13) ||
      EapHostPeerInitialize()) return false;
  _suite192 = suite192;
  _initialized = true;
  if (logon) {
    Console console;
    if (!console.matches(logon) || !DuplicateToken(console.primary, SecurityImpersonation, &_user)) {
      close();
      return false;
    }
  }
  PeerError error;
  EapAttributes attributes{};
  _active = !EapHostPeerBeginSession(flags, type, &attributes, _user, blob.size, blob.bytes,
                                    0, nullptr, 1398, nullptr, nullptr, nullptr, &_session, &error.ptr);
  if (!_active) close();
  return _active;
}

void Peer::close() {
  if (_active) {
    PeerError error;
    EapHostPeerEndSession(_session, &error.ptr);
  }
  if (_user) CloseHandle(_user);
  _user = nullptr;
  if (_initialized) EapHostPeerUninitialize();
  _active = _initialized = _suite192 = false;
  _policy = {};
  _session = 0;
}

// EAPHost client MPPE Send holds MSK[0..32], Receive holds MSK[32..64].
// AKM 12 needs both attributes, even when Windows supplies them out of order.
bool session_key(const uint8_t *send, size_t send_len, const uint8_t *receive, size_t receive_len,
                 uint8_t *pmk, size_t bytes) {
  const auto match = [](const uint8_t *p, size_t n, uint8_t type) {
    const uint8_t header[] = {0, 0, 1, 55, type, 52, 0, 0, 32};
    return p && n == 56 && !std::memcmp(p, header, sizeof(header));
  };
  if (!pmk || (bytes != 32 && bytes != 48) || !match(send, send_len, 16) ||
      (bytes == 48 && !match(receive, receive_len, 17))) return false;
  std::memcpy(pmk, send + 9, 32);
  if (bytes == 48) std::memcpy(pmk + 32, receive + 9, 16);
  return true;
}

bool client_key(const uint8_t *attr, size_t len, uint8_t pmk[32]) {
  return session_key(attr, len, nullptr, 0, pmk, 32);
}

bool valid_request(const uint8_t *p, size_t len) {
  if (!p || len < 8 || p[0] < 1 || p[0] > 3 || p[1] != 0) return false;
  const size_t n = (p[2] << 8) | p[3];
  if (n + 4 > len || n != static_cast<size_t>((p[6] << 8) | p[7])) return false;
  return p[4] == 1 ? n >= 5 : (p[4] == 3 || p[4] == 4) && n == 4;
}

Peer::Action Peer::process(const uint8_t *p, size_t len, std::vector<uint8_t> &reply, uint8_t *pmk, size_t capacity) {
  reply.clear();
  if (!_active || !valid_request(p, len)) return Action::Ignore;
  const size_t bytes = _suite192 ? 48 : 32;
  if (capacity < bytes || (_suite192 && !_policy.observe(p, len))) return Action::Failed;
  EapHostPeerResponseAction action{};
  PeerError error;
  if (EapHostPeerProcessReceivedPacket(_session, (p[2] << 8) | p[3], p + 4, &action, &error.ptr))
    return Action::Failed;
  if (p[4] == 4) return Action::Failed;
  switch (action) {
  case EapHostPeerResponseDiscard:
  case EapHostPeerResponseNone:
    return Action::Ignore;
  case EapHostPeerResponseSend: {
    DWORD n = 0;
    BYTE *packet = nullptr;
    PeerError send_error;
    if (EapHostPeerGetSendPacket(_session, &n, &packet, &send_error.ptr) ||
        !packet || n < 4 || n > 1398) return Action::Failed;
    reply = {p[0], 0, static_cast<uint8_t>(n >> 8), static_cast<uint8_t>(n)};
    reply.insert(reply.end(), packet, packet + n);
    return Action::Reply;
  }
  case EapHostPeerResponseResult: {
    EapHostPeerMethodResult result{};
    PeerError result_error;
    const DWORD status = EapHostPeerGetResult(_session, EapHostPeerMethodResultFromMethod,
                                              &result, &result_error.ptr);
    if (result.pEapError && result.pEapError != result_error.ptr) EapHostPeerFreeEapError(result.pEapError);
    if (status || !result.fIsSuccess || !result.pAttribArray || !result.pAttribArray->pAttribs)
      return Action::Failed;
    if (_suite192 && !_policy.ready()) return Action::Failed;
    const BYTE *send = nullptr, *receive = nullptr;
    for (DWORD i = 0; i < result.pAttribArray->dwNumberOfAttributes; ++i) {
      const auto &a = result.pAttribArray->pAttribs[i];
      if (a.eaType != eatVendorSpecific || !a.pValue || a.dwLength != 56 ||
          std::memcmp(a.pValue, "\x00\x00\x01\x37", 4)) continue;
      if (a.pValue[4] != 16 && a.pValue[4] != 17) continue;
      auto &slot = a.pValue[4] == 16 ? send : receive;
      if (slot) return Action::Failed;
      slot = a.pValue;
    }
    return session_key(send, 56, receive, 56, pmk, bytes) ? Action::Accepted : Action::Failed;
  }
  default:
    // No interactive certificate exceptions or credentials in the radio service.
    return Action::Failed;
  }
}
} // namespace sta_eap
