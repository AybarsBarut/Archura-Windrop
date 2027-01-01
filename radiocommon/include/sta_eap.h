// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace sta_eap {
// EAPHost owns TLS, the trust decision and all private keys. Its public
// supplicant API does not take a WLAN AKM. Check the visible negotiation
// before releasing a Suite B PMK, without editing or decrypting TLS records.
class SuitePolicy {
 public:
  bool observe(const uint8_t *eapol, size_t len);
  bool ready() const { return state_ == State::Ready; }
 private:
  enum class State { Hello, Certificate, Exchange, Ready };
  State state_ = State::Hello;
  bool record(const uint8_t *p, size_t n);
  bool hello(const uint8_t *p, size_t n);
  std::vector<uint8_t> records_, handshake_, last_;
  bool retry_ = false;
};

// EAPHost receives only a Windows EapHostConfig, never a user password or private key.
class Peer {
public:
  Peer() = default;
  Peer(const Peer &) = delete;
  Peer &operator=(const Peer &) = delete;
  ~Peer() { close(); }
  bool begin(const std::string &config, bool suite192 = false, uint64_t logon = 0);
  void close();
  enum class Action { Ignore, Reply, Accepted, Failed };
  Action process(const uint8_t *eapol, size_t len, std::vector<uint8_t> &reply, uint8_t *pmk, size_t capacity);
private:
  unsigned long _session = 0;
  void *_user = nullptr;
  bool _initialized = false, _active = false, _suite192 = false;
  SuitePolicy _policy;
};

// Verify that the installed EAP method can consume the profile without starting a session.
unsigned profile_method(const std::string &config, bool user = false, bool suite192 = false);
bool same_console_logon(uint64_t expected);
bool parse_user_profile(const std::string &value, uint64_t &logon, std::string &hex);
bool session_key(const uint8_t *send, size_t send_len, const uint8_t *receive, size_t receive_len,
                 uint8_t *pmk, size_t bytes);
bool client_key(const uint8_t *attr, size_t len, uint8_t pmk[32]);
bool valid_request(const uint8_t *packet, size_t len);
} // namespace sta_eap
