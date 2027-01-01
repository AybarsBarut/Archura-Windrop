// SPDX-License-Identifier: GPL-2.0-only
/* A TAP-Windows (tap0901) Ethernet adapter: how the station's traffic reaches
 * Windows. Windows runs DHCP, ARP and IPv6 on it as on any wired adapter; the
 * station uses the adapter's MAC address as its own on the air, so nothing in
 * the frames needs rewriting. */
#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <array>
#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <deque>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

class TapAdapter {
public:
  ~TapAdapter();
  /* Opens the first tap0901 adapter, or the one whose name or GUID is given. */
  bool open(const std::string &wanted, std::string &error);
  /* 0: write on the caller (station RX) thread, the original path. >=1: queue
   * to a single FIFO writer thread so the RX thread never blocks on TAP
   * WriteFile while preserving strict in-order TCP packet delivery. */
  void set_write_threads(unsigned threads) {
    _write_threads = threads > kWriterThreads ? kWriterThreads : threads;
  }
  bool is_open() const { return _handle != nullptr; }
  const std::array<uint8_t, 6> &mac() const { return _mac; }
  const std::string &name() const { return _name; }
  /* Marks the cable plugged in or out, which is what starts Windows' DHCP. */
  bool set_connected(bool up);
  /* Win32 error of the last failed TAP write / media-status ioctl (0 = none yet). */
  unsigned long last_error() const { return _last_err.load(std::memory_order_relaxed); }
  unsigned long last_ctl_error() const { return _last_ctl_err.load(std::memory_order_relaxed); }
  /* Blocks up to `timeout_ms` for one Ethernet frame. Empty on timeout. */
  bool read(std::vector<uint8_t> &frame, unsigned timeout_ms);
  bool write(const uint8_t *frame, size_t len);
  /* Build the Ethernet header in the reusable write buffer and enqueue it.
   * A dedicated writer thread does the blocking TAP WriteFile call, so the
   * radio's receive thread never waits 40+ us per frame for the TAP driver. */
  bool write_eth(const uint8_t *da, const uint8_t *sa, uint16_t ethertype,
                 const uint8_t *payload, size_t len);
  struct WriteStats {
    uint64_t writes = 0, total_us = 0, max_us = 0, queued_max = 0, drops = 0, failed = 0;
  };
  WriteStats write_stats() const {
    return {
        _stat_writes.load(std::memory_order_relaxed),
        _stat_total_us.load(std::memory_order_relaxed),
        _stat_max_us.load(std::memory_order_relaxed),
        _stat_queued_max.load(std::memory_order_relaxed),
        _stat_drops.load(std::memory_order_relaxed),
        _stat_failed.load(std::memory_order_relaxed),
    };
  }

private:
  static constexpr size_t kMaxQueue = 4096;
  static constexpr size_t kFreePoolMax = 512;
  static constexpr unsigned kWriterThreads = 1;
  struct PendingOp {
    OVERLAPPED ov{};
    HANDLE event = nullptr;
    std::vector<uint8_t> buf;
    ~PendingOp() {
      if (event) CloseHandle(event);
    }
  };
  struct WriteCtx {
    std::unique_ptr<PendingOp> op;
  };
  std::vector<uint8_t> acquire_buf(size_t size);
  void recycle_buf(std::vector<uint8_t> &&buf);
  bool submit_buf(std::vector<uint8_t> &&frame);
  void write_loop(unsigned index);
  bool write_one(std::vector<uint8_t> &&frame, WriteCtx &ctx,
                 std::vector<std::vector<uint8_t>> *reclaimed = nullptr);
  void *_handle = nullptr;
  void *_read_event = nullptr;
  bool _read_pending = false;
  std::vector<uint8_t> _read_buf;
  std::array<uint8_t, 6> _mac{};
  std::string _name;
  alignas(8) unsigned char _read_ov[64] = {};
  unsigned _write_threads = 0;

  std::array<std::thread, kWriterThreads> _writers;
  std::array<WriteCtx, kWriterThreads> _write_ctx{};
  std::mutex _write_mutex;
  std::condition_variable _write_cv;
  std::deque<std::vector<uint8_t>> _write_queue;
  std::vector<std::vector<uint8_t>> _free_pool;
  bool _write_stop = false;
  std::atomic<uint64_t> _stat_writes{0}, _stat_total_us{0}, _stat_max_us{0},
      _stat_queued_max{0}, _stat_drops{0}, _stat_failed{0};
  std::atomic<unsigned long> _last_err{0}, _last_ctl_err{0};
};




