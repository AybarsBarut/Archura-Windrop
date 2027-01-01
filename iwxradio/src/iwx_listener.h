// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>

namespace iwx_listener {

// The real AP owns port 0 independently of the lifetime of the listener.
struct StationMulticast {
  bool installed = false;

  template<class Program>
  int update(bool associate, Program program) {
    if (!associate && !installed) return 0;
    const int err = program(0u);
    if (!err) installed = associate;
    return err;
  }
};

/* Armed once before the radio accepts clients. The pipe thread admits the
 * first SET_ADDRESS even under load. Only the device thread owns the timer. */
struct InitialAddress {
  std::atomic<bool> pending{false};
  uint64_t deadline_ms = 0;

  bool admit(bool valid_address, std::size_t queued) {
    if (valid_address && pending.exchange(false)) return true;
    return queued <= 4096;
  }

  bool timed_out(bool associated, bool connected, uint64_t now_ms) {
    if (!pending || !associated || !connected) deadline_ms = 0;
    else if (!deadline_ms) deadline_ms = now_ms + 15000;
    return deadline_ms && now_ms >= deadline_ms;
  }
};

// Stop at the first uncertain command. Never remove an associated AP or
// reuse its station ID while the management queue still belongs to it.
template <class Disassociate, class RemoveQueue, class RemoveSta>
bool drop_dummy(bool &associated, bool &queue, bool &station,
                Disassociate disassociate, RemoveQueue remove_queue, RemoveSta remove_sta) {
  if (associated && !disassociate()) return false;
  associated = false;
  if (queue && !remove_queue()) return false;
  queue = false;
  if (station && !remove_sta()) return false;
  station = false;
  return true;
}

enum class State { Absent, PhyOnly, Up };
enum class SuspendAction { Proceed, Teardown, RequestRestart };

/* Any remaining listener object, even after a partial teardown, blocks a
 * client activation. Only PHY 0 may coexist with that transition. */
constexpr State state(bool phy, bool listener_objects) {
  return listener_objects ? State::Up : phy ? State::PhyOnly : State::Absent;
}

constexpr bool may_activate_client(State listener) { return listener != State::Up; }

constexpr bool may_create(bool late, bool station_beside, bool spent) {
  return !(late && station_beside && spent);
}

constexpr SuspendAction suspend_action(bool late, bool station_beside, bool spent, State listener, bool concur = false) {
  // BE201 cleans up its virtual association before a rejoin. Keep the FM
  // one-creation guard for the subsequent activation (docs/BE200.md §6).
  if (concur && late && listener == State::Up) return SuspendAction::Teardown;
  if (!may_create(late, station_beside, spent)) return SuspendAction::RequestRestart;
  if (late && !may_activate_client(listener)) return SuspendAction::Teardown;
  return SuspendAction::Proceed;
}

} // namespace iwx_listener
