// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <vector>
#include <memory>
#include <string>
#include "sta_wapi_cng.h"

struct StationNegotiationTest;

namespace sta_wapi {
using Bytes = std::vector<uint8_t>;
bool offers_psk(const uint8_t *ie, size_t len);
bool offers_cert(const uint8_t *ie, size_t len);
Bytes association(bool cert = false);
std::vector<Bytes> fragments(const Bytes &frame);

struct Identity {
  Bytes der, id;
  Point key{};
};
bool decode_pinned(Identity &id);
bool sign_wai(uintptr_t handle, const Bytes &body, Signature &sig);
struct Profile {
  Identity client, ap, authority;
  virtual ~Profile() = default;
  virtual bool sign(const Bytes &body, Signature &signature) = 0;
};
std::unique_ptr<Profile> machine_profile(const std::string &ssid, const uint8_t ap[6]);

class Authentication {
 public:
  explicit Authentication(std::unique_ptr<Profile> profile) : profile_(std::move(profile)) {}
  bool activate(const Bytes &activation, Bytes &body);
  bool finish(const Bytes &response, uint8_t bk[16]);
 private:
  std::unique_ptr<Profile> profile_;
  Bytes activation_, sent_;
  Agreement agreement_;
  Point ephemeral_{};
  uint8_t challenge_[32]{};
};

// One WAI security association per BSSID. Keep a pending unicast negotiation
// separate from the installed keys until the peer authenticates the transcript.
class Session {
 public:
  Session() = default;
  ~Session() { clear(); }
  Session(const Session &) = delete;
  Session &operator=(const Session &) = delete;
  void clear();
  bool begin(const uint8_t ap[6], const uint8_t sta[6], const Bytes &ie,
             const uint8_t *password, size_t len);
  bool begin_certificate(const uint8_t ap[6], const uint8_t sta[6], const Bytes &ie,
                         std::unique_ptr<Profile> profile);
  bool receive(const uint8_t *packet, size_t len, Bytes &reply);
  bool authenticating() const { return auth_ != nullptr; }
  bool ready() const { return pair_ && group_; }
  bool seal(Bytes &frame, size_t h);
  bool open(const uint8_t *frame, size_t len, size_t h, Bytes &body);

 private:
  friend struct ::StationNegotiationTest;
  bool request(const uint8_t *body, const uint8_t nonce[32], Bytes &reply);
  bool confirm(const uint8_t *body, size_t len);
  bool announce(const uint8_t *body, Bytes &reply);
  bool respond(uint8_t subtype, const Bytes &body, Bytes &reply);
  using Pn = std::array<uint8_t, 16>;
  struct Keys {
    uint8_t bk[16], bkid[16], pending[96], active[64], next_challenge[32], multicast[32];
  } keys_{};
  uint8_t addr_[12]{}, usk_ = 0, msk_ = 0;
  bool started_ = false, pair_ = false, group_ = false;
  Bytes ap_ie_, request_, response_, announcement_, ack_;
  Pn tx_{}, notification_{};
  std::array<Pn, 16> rx_{}, rx_group_{};
  uint16_t seq_ = 0;
  bool certificate_ = false;
  std::unique_ptr<Authentication> auth_;
  Bytes partial_;
  uint8_t next_ = 0, subtype_ = 0;
  uint16_t incoming_seq_ = 0;
};
} // namespace sta_wapi
