// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <cstdint>

// One probe per association. Only the So/GF station queue uses this policy.
class SoGfBaProbe {
public:
  enum class State { Sampling, Waiting, Draining, Confirmed, Host, Singles };
  State state() const { return phase; }
  bool retired() const { return phase == State::Host || phase == State::Singles; }

  void submitted() {
    if (phase == State::Sampling && frames < kSample) ++frames;
  }

  void progress(unsigned tid, unsigned freed, unsigned done) {
    if (tid != 0 || !freed || !done) return;
    // A late BA can still win while outstanding descriptors drain.
    if (phase == State::Sampling || phase == State::Waiting || phase == State::Draining)
      phase = State::Confirmed;
  }

  // Called before every tick. Ticks stop while the station is paused for
  // AirDrop; that time is not on the access point's channel, so it must not
  // use up a deadline.
  void resume(uint64_t now) {
    if (seen && deadline && now - seen > kPauseUs) deadline += now - seen;
    seen = now;
  }

  // Stop admitting QoS frames before handing TID 0 to the host. Never flush
  // a live ring or start host ADDBA if disabling aggregation was refused.
  template <class Disable>
  void tick(uint64_t now, unsigned queued, Disable disable) {
    if (phase == State::Sampling) {
      if (!frames) return;
      if (!deadline) deadline = now + kSampleUs;
      if (now > deadline) {
        frames = 0;
        deadline = 0;
      } else if (frames >= kSample) {
        phase = State::Waiting;
        deadline = now + kGraceUs;
      }
    } else if (phase == State::Waiting && now >= deadline) {
      phase = State::Draining;
      deadline = now + kDrainUs;
    }
    if (phase == State::Draining) {
      if (!queued) phase = disable() ? State::Host : State::Singles;
      else if (now >= deadline) phase = State::Singles;
    }
  }

private:
  // A burst of 64 TID 0 frames in one second arms the three-second grace
  // period. Quiet connections and occasional small packets never arm it.
  static constexpr unsigned kSample = 64;
  static constexpr uint64_t kSampleUs = 1000000, kGraceUs = 3000000, kDrainUs = 1000000;
  static constexpr uint64_t kPauseUs = 100000;
  State phase = State::Sampling;
  unsigned frames = 0;
  uint64_t deadline = 0;
  uint64_t seen = 0;
};
