// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string_view>
#include <utility>

namespace be201 {
enum class Priority { None, Station, Awdl };

// #695: bridge gaps between input events before dozing. PM yield still
// uses zero timeouts and skip-DTIM while AWDL has the radio.
constexpr uint32_t station_timeout_us(bool be201_card) {
  return be201_card ? 250000u : 50000u;
}

// At a 100 ms scheduling tick the generic interactive policy would
// alternate one tick of data with one tick back on the AP.
constexpr uint64_t kInputBurstUS = 1500000;
constexpr uint64_t kPeerHoldUS = 1800000;
constexpr bool peer_live(uint64_t last, uint64_t now) {
  return last && now >= last && now - last < kPeerHoldUS;
}

// PM yield leaves MAC 1's link active, so it still competes for airtime.
constexpr Priority low_latency_target(bool txagg, bool associated, bool sta_mac, bool shared,
                                      bool awdl_mac, bool transfer, bool paused) {
  if (!txagg || !associated || !sta_mac || shared) return Priority::None;
  return awdl_mac && (transfer || paused) ? Priority::Awdl : Priority::Station;
}

struct RxBaSnapshot {
  uint8_t original;
  uint8_t restorable = 0;
  uint16_t ssn[8]{}, window[8]{};

  bool needs_station() const { return restorable != 0; }
  // Include agreements whose host reorder state was already missing.
  uint8_t lost_tids(uint8_t live) const { return static_cast<uint8_t>(original & ~live); }
};

// Device-thread only. One tick can process 16 ADDBAs plus the four
// stations already present. Copy addresses before firmware slots are reused.
class PendingRxDelba {
  struct Notice {
    uint8_t addr[6]{};
    uint8_t tids = 0;
  };

public:
  static constexpr unsigned capacity = 20;

  bool record(const uint8_t peer[6], uint8_t tids) {
    if (!tids) return true;
    for (unsigned i = 0; i < count; ++i) {
      if (!std::memcmp(entries[i].addr, peer, 6)) {
        entries[i].tids |= tids;
        return true;
      }
    }
    if (count == capacity) return false;
    Notice &n = entries[count++];
    std::memcpy(n.addr, peer, 6);
    n.tids = tids;
    return true;
  }

  template<class Peers, class Emit>
  void drain(const Peers &peers, Emit emit) {
    while (count) {
      Notice &n = entries[--count];
      // A later ADDBA in the same batch may have reopened this TID.
      for (const auto &p : peers)
        if (p.used && !std::memcmp(p.addr, n.addr, 6))
          n.tids &= static_cast<uint8_t>(~p.valid);
      for (uint8_t tid = 0; tid < 8; ++tid)
        if ((n.tids >> tid) & 1) emit(n.addr, tid);
    }
  }

private:
  Notice entries[capacity]{};
  unsigned count = 0;
};

// Only the latest RX agreement state for this peer and TID may be retried.
// Keep in-flight slots until their status arrives. Recipient teardown never
// sets ends_ba, which would gate a new TX ADDBA.
template<class Queue>
void queue_rx_ba(Queue &uq, const uint8_t *frame, size_t len, uint8_t tid) {
  for (auto &old : uq) {
    if (old.rx_ba_tid == tid && !std::memcmp(old.frame.data() + 4, frame + 4, 6)) {
      old.superseded = true;
      if (old.tx.slot < 0) old.tx.abandon = true;
    }
  }
  typename Queue::value_type next{};
  next.frame.assign(frame, frame + len);
  next.rx_ba_tid = tid;
  uq.push_front(std::move(next));
}

constexpr bool eligible(bool fm, bool aggregate, unsigned device, std::string_view firmware,
                        std::string_view version,
                        unsigned mac, unsigned link, unsigned sta, unsigned scd, unsigned tlc) {
  return fm && aggregate && device == 0xa840 &&
         firmware == "iwlwifi-bz-b0-fm-c0-c107.ucode" && version.starts_with("107.") &&
         mac == 4 && link == 8 && sta == 3 && scd == 3 && tlc == 6;
}

constexpr bool valid_progress(unsigned tid, unsigned freed, unsigned queued) {
  return tid == 0 && freed && freed <= queued;
}

// A queue stays owned by firmware until both required operations complete.
// A failed REMOVE may already have run. Do not retry it on the same boot.
template<class Flush, class Remove>
bool release_queue(unsigned queued, Flush flush, Remove remove) {
  return (!queued || flush()) && remove();
}

struct CompletionWatch {
  uint64_t last_us = 0, completed = 0;
  bool pending = false;
  bool expired(uint64_t now, uint64_t frames, unsigned queued) {
    if (!pending || !queued || frames < queued || frames - queued != completed || now < last_us) {
      last_us = now;
      completed = frames >= queued ? frames - queued : 0;
    }
    pending = queued != 0;
    return pending && now - last_us >= 5000000;
  }
};

// UnicastRetry only starts its timers after a successful ring submission.
// A DELBA still waiting for its first slot must not block ADDBA indefinitely.
constexpr bool unsent_delba_expired(uint64_t now, uint64_t queued_us, unsigned attempts) {
  return !attempts && now >= queued_us && now - queued_us >= 1000000;
}

constexpr unsigned filter_port(bool concurrent) { return concurrent ? 1u : 0u; }

// Only a sustained payload burst can claim the single listener TX queue.
// Keep this history independent of RX station lifetime and background ACKs.
struct TxDemand {
  struct Peer {
    uint8_t mac[6]{};
    uint64_t start = 0, last = 0, retry = 0;
    unsigned frames = 0;
    unsigned failures = 0; /* consecutive no-BA stalls for this MAC */
  } peers[8]{};

  static constexpr uint64_t cooldown_us(unsigned failures) {
    return failures >= 3 ? 30000000ull : failures == 2 ? 10000000ull : 2500000ull;
  }

  Peer *existing(const uint8_t *mac) {
    for (auto &p : peers)
      if (!std::memcmp(mac, p.mac, 6)) return &p;
    return nullptr;
  }

  Peer &find(const uint8_t *mac) {
    Peer *oldest = peers;
    for (auto &p : peers) {
      if (!std::memcmp(mac, p.mac, 6)) return p;
      if (p.last < oldest->last) oldest = &p;
    }
    *oldest = {};
    std::memcpy(oldest->mac, mac, 6);
    return *oldest;
  }

  bool note(const uint8_t *mac, size_t len, uint64_t now) {
    if (len < 1200) return false;
    auto &p = find(mac);
    if (now < p.last) {
      p.frames = 0;
      p.retry = 0;
    }
    p.last = now;
    if (now < p.retry) return false;
    if (!p.frames || now - p.start > 100000) {
      p.frames = 0;
      p.start = now;
    }
    if (p.frames < 24) ++p.frames;
    return p.frames >= 24;
  }

  void failed(const uint8_t *mac, uint64_t now) {
    auto &p = find(mac);
    p.frames = 0;
    p.last = now;
    if (p.failures < 3) ++p.failures;
    const auto delay = cooldown_us(p.failures);
    p.retry = now > UINT64_MAX - delay ? UINT64_MAX : now + delay;
  }

  // A peer that stayed silent during an HE80 attempt is retried at VHT80
  // immediately. This is not a failed aggregation backoff: the VHT80 retry
  // must be the first attempt counted against this MAC's failure sequence.
  void retry_now(const uint8_t *mac, uint64_t now) {
    auto &p = find(mac);
    p.failures = 0;
    p.frames = 24;
    p.start = p.last = p.retry = now;
  }

  void acked(const uint8_t *mac) {
    if (Peer *p = existing(mac)) {
      p->failures = 0;
      p->retry = 0;
    }
  }
};

// Per-MAC TX-TLC capability cache. New peers try HE80 (mode 3, MCS 4..11).
// A peer that completes no Block Ack under HE80 is remembered as VHT80-only
// (mode 2, MCS 4..9) until eviction or device reset. A real Block Ack under HE80
// locks the peer to HE80 so a later transient stall cannot downgrade it.
struct TlcCache {
  static constexpr unsigned kEntries = 16;
  struct Entry {
    uint8_t mac[6]{};
    uint64_t last_us = 0;
    bool used = false;
    bool vht_only = false;
    bool he_ok = false;
  } entries[kEntries]{};

  const Entry *find(const uint8_t *mac) const {
    for (const auto &e : entries)
      if (e.used && !std::memcmp(e.mac, mac, 6)) return &e;
    return nullptr;
  }

  Entry &touch(const uint8_t *mac, uint64_t now) {
    Entry *free_slot = nullptr;
    Entry *oldest = &entries[0];
    for (auto &e : entries) {
      if (e.used && !std::memcmp(e.mac, mac, 6)) {
        e.last_us = now;
        return e;
      }
      if (!e.used && !free_slot) free_slot = &e;
      if (e.used && e.last_us < oldest->last_us) oldest = &e;
    }
    Entry &e = free_slot ? *free_slot : *oldest;
    e = {};
    std::memcpy(e.mac, mac, 6);
    e.used = true;
    e.last_us = now;
    return e;
  }

  bool prefer_he(const uint8_t *mac, uint64_t now) { return !touch(mac, now).vht_only; }

  void note_ba(const uint8_t *mac, uint64_t now, bool used_he) {
    if (!used_he) return;
    Entry &e = touch(mac, now);
    e.he_ok = true;
    e.vht_only = false;
  }

  // Returns true when this no-BA stall is an HE80 incompatibility that must
  // be retried immediately at VHT80.
  bool note_no_ba(const uint8_t *mac, uint64_t now, bool used_he, uint64_t ba_acked) {
    if (!used_he) return false;
    Entry &e = touch(mac, now);
    if (ba_acked) {
      e.he_ok = true;
      e.vht_only = false;
      return false;
    }
    if (e.he_ok || e.vht_only) return false;
    e.vht_only = true;
    return true;
  }

  bool vht_only(const uint8_t *mac) const {
    const Entry *e = find(mac);
    return e && e->vht_only;
  }

  bool he_ok(const uint8_t *mac) const {
    const Entry *e = find(mac);
    return e && e->he_ok;
  }

  // FLUSH and REMOVE poll RX too. Read the live counter again after both
  // commands before committing a downgrade, even on a timed-out drain.
  template<class Retire>
  bool finish_stall(const uint8_t *mac, uint64_t now, bool he, const uint64_t &acked, Retire retire,
                    uint64_t kept_acked = 0) {
    // Every stalled station needs STA_REMOVE, regardless of its rate mode.
    // A kept session already proved its mode before this burst.
    if (acked == kept_acked && !retire()) return false;
    if (kept_acked) return false;
    return note_no_ba(mac, now, he, acked);
  }
};

// Let a stopped queue drain naturally. If responses are lost, the next
// setup must flush and remove that queue before reusing its DMA ring.
inline bool can_setup(uint64_t stopped_us, uint64_t now, unsigned queued) {
  return !queued || (stopped_us && now >= stopped_us && now - stopped_us >= 1000000);
}

inline bool can_switch(uint64_t idle_us, unsigned queued, size_t waiting) {
  return idle_us >= 500000 && !queued && !waiting;
}

// Reset the aggregation counters for a new TX session only after the previous
// session's queue has completely drained.
template<class Stats>
inline bool begin_session(Stats &stats, unsigned queued) {
  if (queued) return false;
  stats = {};
  return true;
}

// HE80 peers are judged after 64 completed frames; VHT80 peers keep
// the original 128-frame threshold. A real Block Ack (acked > 0) is never a
// stall.
inline bool stalled(bool he, uint64_t completed, uint64_t acked) {
  return !acked && completed >= (he ? 64u : 128u);
}

template<class Peers>
int eviction_slot(const Peers &peers, bool pinned, int queue_owner) {
  int oldest = -1;
  int i = 0;
  for (const auto &p : peers) {
    if (p.used && !(pinned && i == 0) && i != queue_owner &&
        (oldest < 0 || p.last_us < peers[oldest].last_us)) oldest = i;
    ++i;
  }
  return oldest;
}

constexpr unsigned kProbeAsks = 4;

// Allow the final request a full response interval. A refusal is never silence.
inline bool probe_direct(unsigned asks, bool interval_elapsed, bool answered, bool refused) {
  return asks >= kProbeAsks && interval_elapsed && !answered && !refused;
}

// Peer slots still holding a firmware TLC slot other than `keep_slot`. A
// firmware TLC slot is only returned by STA_REMOVE, not SCD_QUEUE_CONFIG REMOVE.
template<class Peers>
unsigned tlc_slots_to_retire(const Peers &peers, int keep_slot, unsigned *out, unsigned max) {
  unsigned n = 0;
  const unsigned count = static_cast<unsigned>(sizeof(peers) / sizeof(peers[0]));
  for (unsigned i = 0; i < count; i++) {
    if (static_cast<int>(i) == keep_slot || !peers[i].used || !peers[i].tlc_active) continue;
    if (out && n < max) out[n] = i;
    ++n;
  }
  return n;
}

// An HE80 -> VHT80 downgrade keeps the same peer address, but the firmware
// still holds its stalled HE TLC context in both UMAC and LMAC until
// STA_REMOVE. Return the active peer slot to retire before rebuilding that
// peer at VHT80, or -1 when no downgrade or peer slot is active.
template<class Peers>
int downgrade_retire_slot(const Peers &peers, int active_slot, bool downgraded) {
  if (!downgraded || active_slot < 0) return -1;
  const unsigned slot = static_cast<unsigned>(active_slot);
  const unsigned count = static_cast<unsigned>(sizeof(peers) / sizeof(peers[0]));
  if (slot >= count || !peers[slot].used) return -1;
  return active_slot;
}

// Refresh only an existing RX peer's activity stamp; never creates a station.
template<class Peers>
bool note_rx_peer(Peers &peers, const uint8_t *mac, uint64_t now) {
  for (auto &p : peers) {
    if (p.used && !std::memcmp(p.addr, mac, 6)) {
      p.last_us = now;
      return true;
    }
  }
  return false;
}

// RX A-MSDU can only be advertised when the 8 KiB DMA receive buffers exist.
inline bool rx_amsdu_supported(bool he80, size_t rx_buf_bytes) {
  return he80 && rx_buf_bytes >= 8192;
}
} // namespace be201
