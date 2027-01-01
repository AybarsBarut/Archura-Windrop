// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <array>
#include <cstdint>
#include <cstddef>
#include <vector>

namespace sta_wep {
// Only for a Windows association that explicitly selected static WEP.
struct Profile {
  std::array<uint8_t, 13> key{};
  unsigned length = 0, index = 0;
  bool shared = false;
  bool valid() const { return (length == 5 || length == 13) && index < 4; }
  ~Profile();
};

class Session {
public:
  Session() = default;
  ~Session();
  Session(const Session &) = delete;
  Session &operator=(const Session &) = delete;
  bool begin(const Profile &profile);
  void clear();
  bool seal(std::vector<uint8_t> &frame, size_t header);
  bool open(const uint8_t *body, size_t len, std::vector<uint8_t> &plain) const;
private:
  bool transform(const uint8_t iv[3], uint8_t *data, size_t len) const;
  Profile _profile;
  uint32_t _next = 0, _used = 0;
  void *_provider = nullptr;
};
} // namespace sta_wep
