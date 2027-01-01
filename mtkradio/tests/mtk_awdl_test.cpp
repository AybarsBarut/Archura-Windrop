// SPDX-License-Identifier: GPL-2.0-only
#include "awdl_follow.h"
#include "awdl_peer_table.h"
#include "awdl_policy.h"
#include "coex_plan.h"
#include "mtk_caps.h"
#include "mtk_sniffer.h"
#include "mtk_scan.h"
#include "rx_ba_reorder.h"

#include <array>
#include <cassert>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <deque>
#include <vector>

namespace {

std::vector<uint8_t> make_awdl_action_frame(const uint8_t src[6], uint16_t aw_counter,
                                            uint16_t down_tu, const uint8_t chseq[16]) {
  std::vector<uint8_t> f(40, 0);
  f[0] = 0xd0u;
  static constexpr uint8_t kAwdlBssid[6] = {0x00, 0x25, 0x00, 0xff, 0x94, 0x73};
  std::memcpy(f.data() + 4, kAwdlBssid, 6);
  std::memcpy(f.data() + 10, src, 6);
  std::memcpy(f.data() + 16, kAwdlBssid, 6);
  f[24] = 0x7fu;
  f[25] = 0x00u;
  f[26] = 0x17u;
  f[27] = 0xf2u;
  f[28] = 0x08u;

  /* TLV 4 (Synchronization Parameters, 31 bytes). */
  f.push_back(4u);
  f.push_back(31u);
  f.push_back(0u);
  const size_t tlv4 = f.size();
  f.resize(tlv4 + 31u, 0);
  f[tlv4 + 1] = static_cast<uint8_t>(down_tu & 0xffu);
  f[tlv4 + 2] = static_cast<uint8_t>(down_tu >> 8);
  f[tlv4 + 5] = 16u; /* awPeriodTU = 16 */
  f[tlv4 + 27] = 4u; /* presence_mode = 4 */
  f[tlv4 + 29] = static_cast<uint8_t>(aw_counter & 0xffu);
  f[tlv4 + 30] = static_cast<uint8_t>(aw_counter >> 8);

  /* TLV 18 (Channel Sequence, 6 + 32 = 38 bytes, encoding=1 legacy). */
  f.push_back(18u);
  f.push_back(38u);
  f.push_back(0u);
  f.push_back(15u);   /* count - 1 */
  f.push_back(1u);    /* encoding = 1 (legacy: flags, ch) */
  f.push_back(0u);    /* duplicate_count */
  f.push_back(3u);    /* step_count */
  f.push_back(0xffu); /* fill */
  f.push_back(0xffu);
  for (int i = 0; i < 16; ++i) {
    f.push_back(0x00u);
    f.push_back(chseq[i]);
  }
  return f;
}

struct TestQueuedTx {
  std::vector<uint8_t> frame;
  uint8_t tag = 0;
};

std::vector<uint8_t> make_addba_rsp_frame(const uint8_t peer[6], uint8_t tid, uint8_t token) {
  std::vector<uint8_t> f(33, 0);
  f[0] = 0xd0u;
  std::memcpy(f.data() + 4, peer, 6);
  f[24] = 3u;
  f[25] = 1u;
  f[26] = token;
  const uint16_t params = static_cast<uint16_t>(2u | (static_cast<uint16_t>(tid) << 2) | (64u << 6));
  f[29] = static_cast<uint8_t>(params & 0xffu);
  f[30] = static_cast<uint8_t>(params >> 8);
  return f;
}

std::vector<uint8_t> make_data_frame(const uint8_t peer[6], uint16_t seq) {
  std::vector<uint8_t> f(64, 0);
  f[0] = 0x88u;
  std::memcpy(f.data() + 4, peer, 6);
  f[22] = static_cast<uint8_t>((seq << 4) & 0xf0u);
  f[23] = static_cast<uint8_t>((seq >> 4) & 0xffu);
  return f;
}

void test_multipeer_isolation_and_eviction() {
  const uint8_t iphone[6] = {0x4e, 0xa6, 0x2c, 0x07, 0x85, 0x30};
  const uint8_t neighbor[6] = {0x42, 0x8a, 0xbc, 0x79, 0xa9, 0x4d};
  const uint8_t seq_iphone[16] = {149, 149, 149, 0, 0, 0, 0, 0, 6, 0, 0, 0, 149, 149, 0, 0};
  const uint8_t seq_neighbor[16] = {149, 0, 0, 0, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0};

  awdl_tx::AwdlPeerTable table;
  const uint64_t t0 = 10000000ULL;

  auto act_i = make_awdl_action_frame(iphone, 0, 16, seq_iphone);
  auto act_n = make_awdl_action_frame(neighbor, 0, 16, seq_neighbor);

  assert(table.note_action(iphone, act_i.data(), act_i.size(), t0, 149, -43) != nullptr);
  table.note_unicast_rx(iphone, t0 + 1000, -43);

  /* Neighbor sends AWDL Action: must NOT hijack iPhone's schedule, RX activity, seq, or backoff. */
  assert(table.note_action(neighbor, act_n.data(), act_n.size(), t0 + 5000, 149, -85) != nullptr);
  assert(table.active_count() == 2);
  assert(table.has_known_schedule(iphone, t0 + 10000));
  assert(table.has_known_schedule(neighbor, t0 + 10000));
  assert(table.any_fresh(t0 + 10000));
  assert(table.peer_recently_replied(iphone, t0 + 10000));
  assert(!table.peer_recently_replied(neighbor, t0 + 10000));

  /* Per-peer QoS sequence numbers are completely independent. */
  assert(table.peek_next_qos_seq(iphone) == 1);
  table.commit_qos_seq(iphone, 1, t0 + 10000);
  assert(table.peek_next_qos_seq(iphone) == 2);
  assert(table.peek_next_qos_seq(neighbor) == 1);

  /* Per-peer TX ADDBA exponential backoff (0 -> 2 -> 8 -> 30 s) and reset on enable. */
  assert(table.can_send_tx_addba(iphone, t0 + 20000));
  table.note_tx_addba_sent(iphone, t0 + 20000);
  assert(!table.can_send_tx_addba(iphone, t0 + 20000 + 1900000ULL));
  assert(table.can_send_tx_addba(iphone, t0 + 20000 + 2000000ULL));
  assert(table.can_send_tx_addba(neighbor, t0 + 20000 + 100000ULL)); /* independent */
  table.note_tx_addba_sent(iphone, t0 + 2020000ULL);
  assert(!table.can_send_tx_addba(iphone, t0 + 2020000ULL + 7900000ULL));
  assert(table.can_send_tx_addba(iphone, t0 + 2020000ULL + 8000000ULL));
  table.note_tx_addba_sent(iphone, t0 + 10020000ULL);
  assert(!table.can_send_tx_addba(iphone, t0 + 10020000ULL + 29000000ULL));
  assert(table.can_send_tx_addba(iphone, t0 + 10020000ULL + 30000000ULL));
  table.note_tx_ba_enabled(iphone);
  assert(table.can_send_tx_addba(iphone, t0 + 10020001ULL));

  /* Full-table eviction prefers weak inactive neighbors over active close iPhone. */
  for (uint8_t k = 0; k < 7; ++k) {
    const uint8_t weak[6] = {0x42, 0x8a, 0xbc, 0x00, 0x00, static_cast<uint8_t>(k + 1)};
    auto act_w = make_awdl_action_frame(weak, 0, 16, seq_neighbor);
    table.note_action(weak, act_w.data(), act_w.size(), t0 + 20000 + k * 1000ULL, 149,
                      static_cast<int8_t>(-80 - k));
  }
  assert(table.active_count() == awdl_tx::AwdlPeerTable::kMaxPeers);
  assert(table.find(iphone) != nullptr); /* active -43 dBm iPhone survived eviction */

  /* Local MAC change keeps peer schedule/RSSI but resets session-scoped RX/seq/ADDBA state. */
  table.on_local_mac_changed();
  assert(table.find(iphone) != nullptr);
  assert(table.has_known_schedule(iphone, t0 + 50000));
  assert(!table.peer_recently_replied(iphone, t0 + 50000));
  assert(table.current_qos_seq(iphone) == 0);
}

void test_addba_response_front_dedup_and_full_eviction() {
  const uint8_t peer_a[6] = {0x4e, 0xa6, 0x2c, 0x07, 0x85, 0x30};
  const uint8_t peer_b[6] = {0x62, 0x11, 0x22, 0x33, 0x44, 0x55};
  std::deque<TestQueuedTx> q;

  /* Fill with 3 Data frames (queue max = 4). */
  q.push_back({make_data_frame(peer_a, 1), 1});
  q.push_back({make_data_frame(peer_a, 2), 2});
  q.push_back({make_data_frame(peer_b, 3), 3});

  /* Enqueue ADDBA_RSP(peer_a, tid=0, tok=10) -> goes to front ahead of Data. */
  awdl_tx::enqueue_addba_response_dedup(q, 4, {make_addba_rsp_frame(peer_a, 0, 10), 10});
  assert(q.size() == 4);
  assert(q[0].tag == 10);

  /* Queue is now full (4/4). Enqueue ADDBA_RSP(peer_b, tid=0, tok=20) -> evicts back Data frame,
   * stays behind peer_a's ADDBA_RSP (FIFO among ADDBA_RSPs) and ahead of Data. */
  awdl_tx::enqueue_addba_response_dedup(q, 4, {make_addba_rsp_frame(peer_b, 0, 20), 20});
  assert(q.size() == 4);
  assert(q[0].tag == 10);
  assert(q[1].tag == 20);
  assert(q[2].tag == 1);
  assert(q[3].tag == 2);

  /* Newer token for same (peer_a, tid=0, tok=11) replaces stale tok=10 without disturbing peer_b. */
  awdl_tx::enqueue_addba_response_dedup(q, 4, {make_addba_rsp_frame(peer_a, 0, 11), 11});
  assert(q.size() == 4);
  assert(q[0].tag == 20);
  assert(q[1].tag == 11);
  assert(q[2].tag == 1);
  assert(q[3].tag == 2);
}

void test_rx_stall_tracker_busy_vs_quiet_and_awdl_isolation() {
  using Action = awdl_tx::RxStallTracker::Action;

  /* 1. Quiet channel with heavy AWDL-only traffic (ambient_rx == 0):
   *    must NOT classify as busy; stays on conservative 10 s + 8 s thresholds. */
  awdl_tx::RxStallTracker quiet;
  uint64_t t = 1000000ULL;
  quiet.reset_baseline(t, 0, 0);
  uint64_t live = 0;
  for (int i = 0; i < 12; ++i) {
    t += 1000000ULL;
    live += 50;
    assert(quiet.poll(t, live, 0) == Action::None);
  }
  assert(!quiet.is_busy_channel());
  assert(quiet.poll(t + 3000000ULL, live, 0) == Action::None);
  assert(quiet.poll(t + 9999999ULL, live, 0) == Action::None);
  assert(quiet.poll(t + 10000000ULL, live, 0) == Action::Stage1Check);
  assert(quiet.poll(t + 17999999ULL, live, 0) == Action::None);
  assert(quiet.poll(t + 18000000ULL, live, 0) == Action::Stage2Reset);
  quiet.note_stage2_done(t + 18000000ULL, live, 0);
  assert(quiet.recovered_latched());
  /* Single-shot latch: does NOT reset again while RX remains 0. */
  assert(quiet.poll(t + 100000000ULL, live, 0) == Action::None);

  /* 2. Busy channel (>= 25 non-AWDL ambient frames across 2 consecutive 5 s buckets):
   *    triggers Stage 1 at 3 s and Stage 2 at +2 s (even right after bucket rollover). */
  awdl_tx::RxStallTracker busy;
  t = 1000000ULL;
  busy.reset_baseline(t, 0, 0);
  uint64_t amb = 0;
  live = 0;
  /* Bucket 1 (t=1s..6s): 40 ambient frames */
  t += 1000000ULL;
  amb += 40;
  live += 60;
  assert(busy.poll(t, live, amb) == Action::None);
  /* Bucket 2 (t=7s..12s): 40 ambient frames */
  t += 5500000ULL;
  amb += 40;
  live += 60;
  assert(busy.poll(t, live, amb) == Action::None);
  assert(busy.is_busy_channel());
  /* Bucket 3 rollover with just 1 ambient frame right before hardware RX lockup! */
  t += 5100000ULL;
  amb += 1;
  live += 1;
  assert(busy.poll(t, live, amb) == Action::None);
  assert(busy.is_busy_channel()); /* preserved via _bucket_prev2 + _bucket_prev + fresh _last_ambient_us */
  /* Stall starts now: Stage 1 at 3 s, Stage 2 at +2 s. */
  assert(busy.poll(t + 2999999ULL, live, amb) == Action::None);
  assert(busy.poll(t + 3000000ULL, live, amb) == Action::Stage1Check);
  assert(busy.poll(t + 4999999ULL, live, amb) == Action::None);
  assert(busy.poll(t + 5000000ULL, live, amb) == Action::Stage2Reset);
  busy.note_stage2_done(t + 5000000ULL, live, amb);

  /* Once RX resumes, latch clears, but 60 s hard-reset cooldown still applies. */
  const uint64_t t_res = t + 6000000ULL;
  live += 5;
  amb += 5;
  assert(busy.poll(t_res, live, amb) == Action::None);
  assert(!busy.recovered_latched());
}

void test_plain_data_goes_out_as_apple_qos_data() {
  /* awdld's plain Data: sequence 0x015, LLC/SNAP + AWDL header + payload. */
  std::vector<uint8_t> plain(24 + 16, 0);
  plain[0] = 0x08u;
  const uint8_t peer[6] = {0x42, 0x11, 0x22, 0x33, 0x44, 0x55};
  std::memcpy(plain.data() + 4, peer, 6);
  plain[22] = 0x50u;
  plain[23] = 0x01u;
  for (size_t i = 24; i < plain.size(); ++i) plain[i] = static_cast<uint8_t>(i);
  std::vector<uint8_t> out;

  /* Unicast: TID 0 on the per-peer sequence, body unchanged. */
  assert(awdl::build_apple_qos_data(plain.data(), plain.size(), 0x123, out) == plain.size() + 2);
  assert(out[0] == 0x88u && out[1] == 0x00u);
  assert(((out[22] | (out[23] << 8)) >> 4) == 0x123);
  assert(out[24] == 0x00u && out[25] == 0x00u);
  assert(std::memcmp(out.data() + 26, plain.data() + 24, plain.size() - 24) == 0);

  /* Multicast (33:33:00:00:00:fb, mDNS): TID 6, awdld's sequence kept. */
  const uint8_t mdns[6] = {0x33, 0x33, 0x00, 0x00, 0x00, 0xfb};
  std::memcpy(plain.data() + 4, mdns, 6);
  assert(awdl::build_apple_qos_data(plain.data(), plain.size(), 0x123, out) == plain.size() + 2);
  assert(out[0] == 0x88u && out[24] == 0x06u && out[25] == 0x00u);
  assert(((out[22] | (out[23] << 8)) >> 4) == 0x015);
  assert(std::memcmp(out.data() + 4, mdns, 6) == 0);

  /* Already QoS Data, or too short: left alone. */
  plain[0] = 0x88u;
  assert(awdl::build_apple_qos_data(plain.data(), plain.size(), 0x123, out) == 0);
  assert(awdl::build_apple_qos_data(plain.data(), 20, 0x123, out) == 0);
}

void test_chip_capabilities() {
  /* MT7922 (0x7922) */
  assert(mtk::chip_uses_infra_tx_ba(0x7922u));
  assert(mtk::chip_uses_split_rx_amsdu(0x7922u));
  assert(mtk::chip_uses_rx_stall_recovery(0x7922u));
  assert(!mtk::chip_uses_he_basic_bss(0x7922u));
  assert(!mtk::chip_uses_64k_ht_ampdu(0x7922u));
  assert(!mtk::chip_uses_long_tx_amsdu(0x7922u));
  assert(mtk::chip_uses_late_rx_delivery(0x7922u));
  assert(!mtk::chip_follows_phone(0x7922u));
  assert(mtk::chip_uses_scan_scoped_sniffer(0x7922u));

  /* MT7920 (0x7920) */
  assert(mtk::chip_uses_infra_tx_ba(0x7920u));
  assert(!mtk::chip_uses_split_rx_amsdu(0x7920u));
  assert(!mtk::chip_uses_rx_stall_recovery(0x7920u));
  assert(!mtk::chip_uses_he_basic_bss(0x7920u));
  assert(!mtk::chip_uses_64k_ht_ampdu(0x7920u));
  assert(!mtk::chip_uses_long_tx_amsdu(0x7920u));
  assert(!mtk::chip_uses_late_rx_delivery(0x7920u));
  assert(!mtk::chip_follows_phone(0x7920u));
  assert(!mtk::chip_uses_scan_scoped_sniffer(0x7920u));

  /* MT7921 / RZ608 (0x7961) */
  assert(mtk::chip_uses_infra_tx_ba(0x7961u));
  assert(mtk::chip_uses_split_rx_amsdu(0x7961u));
  assert(mtk::chip_uses_rx_stall_recovery(0x7961u));
  assert(mtk::chip_uses_he_basic_bss(0x7961u));
  assert(mtk::chip_uses_64k_ht_ampdu(0x7961u));
  assert(mtk::chip_uses_long_tx_amsdu(0x7961u));
  assert(mtk::chip_uses_late_rx_delivery(0x7961u));
  assert(mtk::chip_follows_phone(0x7961u));
  assert(!mtk::chip_uses_scan_scoped_sniffer(0x7961u));

  /* Unknown / non-Connac2 chip IDs */
  for (uint32_t id : {0x0000u, 0x7925u}) {
    assert(!mtk::chip_uses_infra_tx_ba(id));
    assert(!mtk::chip_uses_split_rx_amsdu(id));
    assert(!mtk::chip_uses_rx_stall_recovery(id));
    assert(!mtk::chip_uses_he_basic_bss(id));
    assert(!mtk::chip_uses_64k_ht_ampdu(id));
    assert(!mtk::chip_uses_long_tx_amsdu(id));
    assert(!mtk::chip_uses_late_rx_delivery(id));
    assert(!mtk::chip_follows_phone(id));
    assert(!mtk::chip_uses_scan_scoped_sniffer(id));
  }
}

void test_qos_ctrl_offset() {
  assert(mtk::qos_ctrl_offset(0x0088u) == 24u);
  assert(mtk::qos_ctrl_offset(0x0188u) == 24u);
  assert(mtk::qos_ctrl_offset(0x0288u) == 24u);
  assert(mtk::qos_ctrl_offset(0x0388u) == 30u);
}

std::vector<uint8_t> make_test_data(uint8_t fc0, const uint8_t da[6], const uint8_t sa[6],
                                    size_t payload_len, uint8_t fill) {
  const size_t hlen = ((fc0 & 0x80u) != 0u) ? 26u : 24u;
  std::vector<uint8_t> f(hlen + payload_len, 0u);
  f[0] = fc0;
  std::memcpy(f.data() + 4, da, 6);
  std::memcpy(f.data() + 10, sa, 6);
  for (size_t i = 0; i < payload_len; ++i) {
    f[hlen + i] = static_cast<uint8_t>(fill + i);
  }
  return f;
}

void test_coalesce_tx_amsdu_pair() {
  const uint8_t da[6] = {0x4e, 0xa6, 0x2c, 0x07, 0x85, 0x30};
  const uint8_t other_da[6] = {0x62, 0x11, 0x22, 0x33, 0x44, 0x55};
  const uint8_t mcast_da[6] = {0x33, 0x33, 0x00, 0x00, 0x00, 0xfb};
  const uint8_t sa[6] = {0x30, 0x03, 0xc8, 0xcb, 0xcc, 0x31};
  const uint8_t other_sa[6] = {0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff};
  std::vector<uint8_t> out;

  /* Reject small frames (< 800 B payload, e.g. TCP ACK). */
  auto small = make_test_data(0x08u, da, sa, 60u, 1u);
  auto big1 = make_test_data(0x08u, da, sa, 1400u, 0x10u);
  auto big2 = make_test_data(0x08u, da, sa, 1400u, 0x80u);
  assert(!mtk::coalesce_tx_amsdu_pair(small.data(), small.size(), big2.data(), big2.size(), 5u, out));
  assert(!mtk::coalesce_tx_amsdu_pair(big1.data(), big1.size(), small.data(), small.size(), 5u, out));

  /* Reject mismatched DA/SA, multicast DA, non-Data frame, and total > 3839 B. */
  auto bad_da = make_test_data(0x08u, other_da, sa, 1000u, 1u);
  auto bad_sa = make_test_data(0x08u, da, other_sa, 1000u, 1u);
  auto mc = make_test_data(0x08u, mcast_da, sa, 1000u, 1u);
  auto mgmt = make_test_data(0xd0u, da, sa, 1000u, 1u);
  auto huge1 = make_test_data(0x08u, da, sa, 1900u, 1u);
  auto huge2 = make_test_data(0x08u, da, sa, 1900u, 2u);
  assert(!mtk::coalesce_tx_amsdu_pair(big1.data(), big1.size(), bad_da.data(), bad_da.size(), 5u, out));
  assert(!mtk::coalesce_tx_amsdu_pair(big1.data(), big1.size(), bad_sa.data(), bad_sa.size(), 5u, out));
  assert(!mtk::coalesce_tx_amsdu_pair(mc.data(), mc.size(), mc.data(), mc.size(), 5u, out));
  assert(!mtk::coalesce_tx_amsdu_pair(mgmt.data(), mgmt.size(), big2.data(), big2.size(), 5u, out));
  assert(!mtk::coalesce_tx_amsdu_pair(huge1.data(), huge1.size(), huge2.data(), huge2.size(), 5u, out));

  /* Coalesce two 1400 B plain Data frames cleanly. */
  assert(mtk::coalesce_tx_amsdu_pair(big1.data(), big1.size(), big2.data(), big2.size(), 0x2a5u, out));
  const size_t expected_1400 = 26u + (14u + 1400u) + 2u + (14u + 1400u);
  assert(out.size() == expected_1400);
  assert(out[0] == 0x88u);
  assert(((out[22] | (out[23] << 8)) >> 4) == 0x2a5u);
  assert(out[24] == 0x80u && out[25] == 0x00u);
  assert(std::memcmp(out.data() + 26, da, 6) == 0);
  assert(std::memcmp(out.data() + 32, sa, 6) == 0);
  assert(out[38] == static_cast<uint8_t>(1400u >> 8) && out[39] == static_cast<uint8_t>(1400u & 0xffu));
  assert(std::memcmp(out.data() + 40, big1.data() + 24, 1400u) == 0);
  assert(out[1440] == 0u && out[1441] == 0u);
  const size_t sf2 = 1442u;
  assert(std::memcmp(out.data() + sf2, da, 6) == 0);
  assert(std::memcmp(out.data() + sf2 + 6, sa, 6) == 0);
  assert(out[sf2 + 12] == static_cast<uint8_t>(1400u >> 8) && out[sf2 + 13] == static_cast<uint8_t>(1400u & 0xffu));
  assert(std::memcmp(out.data() + sf2 + 14, big2.data() + 24, 1400u) == 0);

  /* Non-4-byte-aligned payload (801 B): sub1 = 815 B -> 1-byte zero pad, no trailing pad. */
  auto odd1 = make_test_data(0x08u, da, sa, 801u, 0x20u);
  auto odd2 = make_test_data(0x08u, da, sa, 803u, 0x40u);
  assert(mtk::coalesce_tx_amsdu_pair(odd1.data(), odd1.size(), odd2.data(), odd2.size(), 0x007u, out));
  assert(out.size() == 26u + (14u + 801u) + 1u + (14u + 803u));
  assert(out[26u + 14u + 801u] == 0u);
  const size_t odd_sf2 = 26u + 14u + 801u + 1u;
  assert(out[odd_sf2 + 12] == static_cast<uint8_t>(803u >> 8) &&
         out[odd_sf2 + 13] == static_cast<uint8_t>(803u & 0xffu));
  assert(std::memcmp(out.data() + odd_sf2 + 14, odd2.data() + 24, 803u) == 0);

  /* Coalesce two QoS Data frames (fc0=0x88, h1=h2=26). */
  auto q1 = make_test_data(0x88u, da, sa, 1000u, 0x33u);
  auto q2 = make_test_data(0x88u, da, sa, 1000u, 0x77u);
  assert(mtk::coalesce_tx_amsdu_pair(q1.data(), q1.size(), q2.data(), q2.size(), 0x123u, out));
  assert(out.size() == 26u + (14u + 1000u) + 2u + (14u + 1000u));
  assert(out[0] == 0x88u && out[24] == 0x80u && out[25] == 0x00u);
  assert(std::memcmp(out.data() + 40, q1.data() + 26, 1000u) == 0);
  assert(std::memcmp(out.data() + 26 + 1014 + 2 + 14, q2.data() + 26, 1000u) == 0);
}

void test_append_tx_amsdu_up_to_the_peer_mpdu() {
  const uint8_t da[6] = {0x4e, 0xa6, 0x2c, 0x07, 0x85, 0x30};
  const uint8_t other_da[6] = {0x62, 0x11, 0x22, 0x33, 0x44, 0x55};
  const uint8_t sa[6] = {0x30, 0x03, 0xc8, 0xcb, 0xcc, 0x31};
  std::vector<std::vector<uint8_t>> f;
  for (uint8_t i = 0; i < 6; ++i) f.push_back(make_test_data(0x08u, da, sa, 1501u + i, i));
  std::vector<uint8_t> out;
  assert(mtk::coalesce_tx_amsdu_pair(f[0].data(), f[0].size(), f[1].data(), f[1].size(), 9u, out));

  /* Another receiver and a small frame stay out, and leave the A-MSDU as it was. */
  const std::vector<uint8_t> pair = out;
  auto other = make_test_data(0x08u, other_da, sa, 1500u, 1u);
  auto small = make_test_data(0x08u, da, sa, 60u, 1u);
  assert(!mtk::append_tx_amsdu(other.data(), other.size(), mtk::kLongAmsduBytes, out));
  assert(!mtk::append_tx_amsdu(small.data(), small.size(), mtk::kLongAmsduBytes, out));
  assert(out == pair);

  /* Five 1500-byte packets fit in 7987 bytes, a sixth does not. */
  for (size_t i = 2; i < 5; ++i) {
    assert(mtk::append_tx_amsdu(f[i].data(), f[i].size(), mtk::kLongAmsduBytes, out));
  }
  assert(!mtk::append_tx_amsdu(f[5].data(), f[5].size(), mtk::kLongAmsduBytes, out));
  size_t off = 26, n = 0;
  for (; off < out.size(); ++n) {
    const size_t sub = (size_t(out[off + 12]) << 8) | out[off + 13];
    assert(sub == f[n].size() - 24 && std::memcmp(out.data() + off + 14, f[n].data() + 24, sub) == 0);
    off += 14 + sub;
    if (off < out.size()) off = 26 + ((off - 26 + 3) & ~size_t(3));
  }
  assert(n == 5 && off == out.size() && out.size() <= mtk::kLongAmsduBytes);
}

void test_peer_max_mpdu_from_vht_capabilities() {
  const uint8_t peer[6] = {0x4e, 0xa6, 0x2c, 0x07, 0x85, 0x30};
  uint8_t chseq[16];
  std::memset(chseq, 44, sizeof(chseq));
  std::vector<uint8_t> f = make_awdl_action_frame(peer, 1, 8, chseq);
  awdl_tx::AwdlPeerTable peers;
  peers.note_action(peer, f.data(), f.size(), 1000, 44, -40);
  assert(peers.max_mpdu(peer) == 0);

  const uint8_t vht[] = {17, 14, 0, 191, 12, 0x32, 0x01, 0x80, 0x03, 0xfa, 0xff, 0, 0, 0xfa, 0xff, 0, 0};
  f.insert(f.end(), std::begin(vht), std::end(vht));
  assert(mtk::awdl_peer_max_mpdu(f.data(), f.size()) == 11454);
  assert(mtk::awdl_peer_max_mpdu(f.data(), f.size() - 1) == 0); /* truncated */
  peers.note_action(peer, f.data(), f.size(), 2000, 44, -40);
  assert(peers.max_mpdu(peer) == 11454);

  /* Another element first, and one that runs past the TLV. */
  const size_t tlv = f.size() - sizeof(vht);
  const uint8_t ht[] = {45, 3, 0xef, 0x01, 0x17};
  f.insert(f.begin() + static_cast<ptrdiff_t>(tlv + 3), std::begin(ht), std::end(ht));
  f[tlv + 1] = 19;
  assert(mtk::awdl_peer_max_mpdu(f.data(), f.size()) == 11454);
  f[tlv + 4] = 18;
  assert(mtk::awdl_peer_max_mpdu(f.data(), f.size()) == 0);
}

/* A long A-MSDU queued before the Block Ack session ended goes; what is behind it stays. */
void test_long_amsdu_dropped_after_its_session() {
  std::deque<std::vector<uint8_t>> q;
  q.emplace_back(mtk::kLongAmsduBytes);
  q.emplace_back(mtk::kPairAmsduBytes);
  q.emplace_back(1526);
  const auto drain = [&q](bool tx_ba_active) {
    std::erase_if(q, [&](const auto &f) { return mtk::long_amsdu_stranded(f.size(), tx_ba_active); });
    return q.size();
  };
  assert(drain(true) == 3);
  assert(drain(false) == 2 && q.front().size() == mtk::kPairAmsduBytes);
}

void test_long_amsdus_pause_when_many_are_lost() {
  mtk::LongAmsduGuard g;
  /* A few at every channel move do not count, nor one in four. */
  for (int i = 0; i < 100; i++) {
    for (unsigned k = 0; k < 200; k++) g.note(k >= 8, 1000);
  }
  for (int i = 0; i < 1000; i++) g.note(i % 4 != 0, 1000);
  assert(g.allows(1000));
  for (unsigned k = 0; k < 16; k++) g.note(false, 2000);
  assert(!g.allows(2000) && !g.allows(6999) && g.allows(7000));
  g.note(false, 7000);
  assert(g.allows(7000)); /* counts from zero again */
  /* Every second one gets through. */
  for (int i = 0; i < 64; i++) g.note(i % 2 != 0, 8000);
  assert(!g.allows(8000));
}

/* An idle iPhone 13 on a router on channel 40 (2026-12-16). */
constexpr uint8_t kIdlePhone[16] = {40, 40, 149, 0, 0, 0, 0, 40, 6, 40, 44, 40, 0, 0, 0, 40};

void test_follow_phone_on_our_clock() {
  using namespace std::chrono_literals;
  constexpr auto kEntry = std::chrono::microseconds(64 * 1024);
  const uint8_t mac[6] = {0x02, 1, 2, 3, 4, 5};
  const awdl_follow::Clock::time_point t0{1h};
  awdl_follow::Phones phones;
  assert(!phones.followed(t0));
  /* AW counter 8 = entry 2, 32 TU before entry 3. */
  const auto f = make_awdl_action_frame(mac, 8, 32, kIdlePhone);
  phones.note_action(mac, f.data(), f.size(), t0, 1);
  phones.tick(t0, 1);
  const awdl_follow::Phone *p = phones.followed(t0);
  assert(p && p->channel(t0) == 149);
  assert(p->channel(t0 + kEntry * 8) == 44);

  /* Our clock runs three entries ahead of the phone's and up to a third of an entry off. */
  for (const auto off : {-20ms, 0ms, 20ms}) {
    for (int at = 0; at < 64; at += 7) {
      const auto t = t0 + std::chrono::milliseconds(at);
      const auto ours = p->on_our_clock(t, [&](int64_t us) {
        const auto since = t + std::chrono::microseconds(us) - t0 + kEntry / 2 + off;
        return static_cast<unsigned>((since / kEntry + 5) % 16);
      });
      for (unsigned k = 0; k < 16; k++) assert(ours[(k + 3) % 16] == kIdlePhone[k]);
    }
  }
  assert(!phones.followed(t0 + 5s));
}

void test_follow_the_phone_with_the_transfer() {
  using namespace std::chrono_literals;
  using awdl_follow::Phones;
  const awdl_follow::Clock::time_point t0{1h};
  Phones phones;
  int ms = 0; /* since t0 */
  const auto at = [&] { return t0 + std::chrono::milliseconds(ms); };
  const auto us = [&] { return uint64_t(ms + 1) * 1000; };
  const auto hear = [&](uint8_t id) {
    const uint8_t mac[6] = {0x02, 0, 0, 0, 0, id};
    const auto f = make_awdl_action_frame(mac, 8, 32, kIdlePhone);
    phones.note_action(mac, f.data(), f.size(), at(), us());
  };
  const auto data = [&](uint8_t id, unsigned frames) {
    const uint8_t mac[6] = {0x02, 0, 0, 0, 0, id};
    while (frames--) phones.note_data(mac, us());
  };
  const auto followed = [&] {
    phones.tick(at(), us());
    const auto *p = phones.followed(at());
    return p ? p->mac[5] : 0;
  };
  /* Idle: the one heard most, and then it stays. */
  hear(1);
  hear(2);
  hear(2);
  assert(followed() == 2);
  for (int i = 0; i < 5; i++) hear(1);
  data(1, 1); /* one frame is no transfer */
  assert(followed() == 2);

  /* A transfer takes over, among more devices than there are slots. */
  for (int i = 0; i < 20; i++, ms += 100) {
    hear(1);
    data(1, 20);
    followed();
  }
  assert(followed() == 1);
  for (int i = 0; i < 70; i++, ms += 100) { /* it stalls and is not heard for 2 s at a time */
    if (i % 20 == 0) hear(1);
    for (uint8_t other = 0; other < Phones::kMax + 4; other++) hear(uint8_t(10 + other));
    data(uint8_t(10 + i % 12), 1);
    assert(followed() == 1);
  }
  const auto *p = phones.followed(at());
  assert(p && p->transfer.active());
}

void test_map_peer_frame_to_awdl_channel() {
  const uint8_t mac[6] = {0x02, 1, 2, 3, 4, 5};
  auto f = make_awdl_action_frame(mac, 8, 32, kIdlePhone);
  const auto original = f;
  assert(!awdl_follow::map_peer_frame(f.data(), f.size(), 36, 44) && f == original);
  assert(awdl_follow::map_peer_frame(f.data(), f.size(), 40, 44));
  uint8_t seq[16];
  assert(awdl::peer_sequence(f.data(), f.size(), seq));
  for (unsigned k = 0; k < 16; k++) assert(seq[k] == (kIdlePhone[k] == 40 ? 44 : kIdlePhone[k]));

  /* Cut short, or not a 16-entry sequence: left alone. */
  f = original;
  assert(!awdl_follow::map_peer_frame(f.data(), f.size() - 1, 40, 44) && f == original);
}

void test_station_activity_ignores_periodic_unicast() {
  awdl_follow::StationActivity activity;
  uint64_t t = 1000000;
  // Discovery continues well past the old 20 s hold, before and after a transfer.
  const auto discovery = [&]() {
    for (unsigned i = 0; i < 120; i++, t += 250000) activity.note_frame(t);
    assert(!activity.moving(t));
  };
  discovery();
  for (unsigned i = 0; i < 32; i++, t += 10000) activity.note_frame(t);
  assert(activity.moving(t));
  t += 2000000;
  assert(activity.moving(t));
  for (unsigned i = 0; i < 32; i++, t += 10000) activity.note_frame(t);
  t += 2000000;
  assert(activity.moving(t));
  discovery();
}

void test_transfer_detector() {
  awdl_follow::TransferDetector d, with_station;
  uint64_t t = 1000000;
  const auto half_second = [&](unsigned frames) {
    d.tick(t);
    with_station.tick(t, true);
    for (unsigned i = 0; i < frames; i++) {
      d.note_frame(t + i * 1000);
      with_station.note_frame(t + i * 1000);
    }
    t += 500000;
    d.tick(t);
    with_station.tick(t, true);
  };
  for (int i = 0; i < 10; i++) half_second(39);
  assert(!d.active());
  half_second(200); /* one burst is not a transfer */
  half_second(0);
  assert(!d.active());
  half_second(40);
  half_second(40);
  assert(d.active() && with_station.active());
  for (int i = 0; i < 14; i++) half_second(0); /* a stall */
  assert(d.active() && with_station.active());
  for (int i = 0; i < 3; i++) half_second(2);
  assert(!with_station.active()); /* discovery alone must release the router */
  assert(d.active()); /* on demand still counts every unicast frame */
  for (int i = 0; i < 16; i++) half_second(0);
  assert(!d.active());
}

void test_second_channel_in_a_transfer() {
  /* The same iPhone in a transfer (2026-12-16). */
  constexpr uint8_t kBusy[16] = {44, 44, 149, 44, 40, 40, 40, 40, 6, 149, 44, 149, 40, 40, 40, 40};
  awdl_follow::Phone p;
  p.window.has_seq = true;
  const auto choose = [&p](const uint8_t seq[16], uint8_t awdl, uint8_t current, uint8_t refused,
                         bool unii3 = true) {
    std::memcpy(p.window.channels, seq, 16);
    awdl_follow::RefusedChannels r;
    if (refused) r.add(refused, 1000);
    return awdl_follow::second_channel(p, awdl, current, r, 2000, unii3);
  };
  assert(choose(kBusy, 44, 0, 0) == 40);
  assert(choose(kBusy, 44, 0, 40) == 149); /* the card did not tune to 40 */
  assert(choose(kBusy, 44, 0, 40, false) == 0);
  assert(choose(kIdlePhone, 44, 0, 0) == 0);  /* one entry on AWDL's channel */
  assert(choose(kIdlePhone, 44, 40, 0) == 40); /* kept while in use */
  assert(choose(kBusy, 6, 0, 0) == 0);
  uint8_t other[16];
  for (unsigned k = 0; k < 16; k++) other[k] = kBusy[k] == 40 ? 165 : kBusy[k];
  assert(choose(other, 44, 0, 0, false) == 0); /* 20 MHz only */
  for (unsigned k = 0; k < 16; k++) other[k] = kBusy[k] == 40 ? 100 : kBusy[k];
  assert(choose(other, 44, 0, 0) == 149); /* radar */
  assert(choose(other, 44, 0, 0, false) == 0); /* and no 149 in this country */
  assert(choose(other, 44, 149, 0, false) == 0);
  assert(awdl_follow::unii3_allowed("US") && awdl_follow::unii3_allowed("CN"));
  assert(awdl_follow::unii3_allowed("us") && awdl_follow::unii3_allowed("Cn"));
  for (const char *c : {"", "ZZ", "00", "DE", "de", "USA"}) assert(!awdl_follow::unii3_allowed(c));

  /* Neither of the phone's channels works: both are left alone, not tried in turn. */
  std::memcpy(p.window.channels, kBusy, 16);
  awdl_follow::RefusedChannels r;
  const auto next = [&](uint64_t t) { return awdl_follow::second_channel(p, 44, 0, r, t, true); };
  r.add(40, 1000);
  assert(next(2000) == 149);
  r.add(149, 2000);
  assert(next(3000) == 0);
  assert(next(1000 + r.kForUs) == 40);
}

void test_frames_for_a_peer_elsewhere_wait_aside() {
  /* Peer A's frames 1-4, and B's 11-13 the card can send now. */
  std::deque<int> q{1, 11, 2, 12, 3, 13, 4}, sent;
  awdl_follow::SetAside<int> aside;
  while (!q.empty()) {
    if (q.front() < 10) {
      assert(!aside.take_front(q, 4));
      continue;
    }
    sent.push_back(q.front());
    q.pop_front();
  }
  assert((sent == std::deque<int>{11, 12, 13}));
  q = {5};
  aside.give_back(q);
  assert((q == std::deque<int>{1, 2, 3, 4, 5}));
  aside.give_back(q);
  assert(q.size() == 5);
  assert(!aside.take_front(q, 1) && aside.take_front(q, 1)); /* 1 had to go */
  aside.give_back(q);
  assert((q == std::deque<int>{2, 3, 4, 5}));
}

void test_router_keeps_two_entries() {
  uint8_t away[16] = {};
  awdl_follow::keep_two_router_entries(away);
  for (uint8_t a : away) assert(!a); /* no router on another channel */
  std::memcpy(away, awdl_plan::kDataInfraIdle, 16);
  awdl_follow::keep_two_router_entries(away);
  for (unsigned k = 0; k < 16; k++) assert(away[k] == (k == 7 || k == 15));
  std::memcpy(away, awdl_plan::kDataInfraStream, 16);
  awdl_follow::keep_two_router_entries(away);
  assert(std::memcmp(away, awdl_plan::kDataInfraStream, 16) == 0);
}

void test_router_visit_ends_with_the_sleep_frame() {
  awdl_follow::RouterStay stay;
  /* The entry ends at 1 ms with a frame out until 4 ms. Frames take 2 ms to be reported, the
   * sleep frame too, and the loop comes round every 0.5 ms. */
  bool here = true, left = false;
  uint64_t pending_until = 4000, left_us = 0;
  unsigned sleeps = 0, wakes = 0;
  for (uint64_t t = 500; t < 60000 && !left; t += 500) {
    const bool planned = t < 1000, pending = t < pending_until;
    if (planned || stay.longer(planned, true, here, pending, t)) {
      if (!here) wakes++;
      here = true;
    } else if (here) {
      here = false;
      sleeps++;
      pending_until = t + 2000;
    } else if (!pending) {
      left = true;
      left_us = t;
    }
  }
  assert(left && left_us == 6000 && sleeps == 1 && wakes == 0);

  /* Frames that keep coming hold the card for 15 ms, not longer, however they are spaced. */
  assert(!stay.longer(false, false, false, false, 10000)); /* left */
  assert(stay.longer(false, true, true, true, 20000));
  assert(!stay.longer(false, true, true, false, 25000));
  assert(stay.longer(false, true, true, true, 34000));
  assert(!stay.longer(false, true, true, true, 35000));
  assert(!stay.longer(true, true, true, true, 40000)); /* the next entry starts over */
  assert(stay.longer(false, true, true, true, 50000));
}

void test_dwell_on_awdl_channel_less_often() {
  using awdl_follow::dwell_every_us;
  assert(dwell_every_us(false, 0) == 5000000 && dwell_every_us(false, 29000000) == 5000000);
  assert(dwell_every_us(false, 30000000) == 15000000);
  assert(dwell_every_us(true, 0) == 30000000);
  assert(2 * awdl_follow::kDiscoveryPassUs < dwell_every_us(false, 0));
}

void test_discovery_covers_phone_without_starving_gateway() {
  using awdl_follow::discovery_on_router;
  using awdl_follow::kDiscoveryPassUs;
  constexpr uint64_t entry_us = 64 * 1024;
  for (unsigned entry = 0; entry < 16; ++entry) {
    const bool first = discovery_on_router(kDiscoveryPassUs - 1, entry, true);
    assert(first != discovery_on_router(kDiscoveryPassUs, entry, true));
    for (bool planned : {false, true})
      assert(discovery_on_router(2 * kDiscoveryPassUs, entry, planned) == planned);
  }
  // Include both edges of discovery and vary its phase against the AWDL clock.
  // Reserve at least 50 ms for a router visit, including the two channel moves.
  for (uint64_t phase = 0; phase < 16 * entry_us; phase += entry_us / 4) {
    uint64_t last_visit = 0, on_router = 0;
    unsigned heard = 0;
    constexpr uint64_t start = 1000000;
    for (uint64_t t = 0; t < start + 2 * kDiscoveryPassUs + 1000000; t += 1000) {
      const unsigned entry = static_cast<unsigned>(((phase + t) / entry_us) % 16);
      const bool planned = entry >= 4;
      const bool router = t < start ? planned : discovery_on_router(t - start, entry, planned);
      if (!router && t >= start && t < start + 2 * kDiscoveryPassUs) heard |= 1u << entry;
      on_router = router ? on_router + 1000 : 0;
      if (on_router >= 50000) last_visit = t;
      assert(t - last_visit < 1000000);
    }
    assert(heard == 0xffffu);
  }
}

void test_station_plan() {
  const uint8_t base[16] = {0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1};
  const auto keeps = [&base](const awdl_follow::StationPlan &p) {
    return !p.following && !p.data_there && std::memcmp(p.away.data(), base, 16) == 0;
  };
  std::array<uint8_t, 16> phone{};
  std::memcpy(phone.data(), kIdlePhone, 16);
  using awdl_follow::station_plan;

  /* Idle: with the phone on AWDL's channel, on the router's otherwise. */
  auto p = station_plan(base, &phone, 44, 40, false, false, false);
  assert(p.following && !p.data_there);
  for (unsigned k = 0; k < 16; k++) assert(p.away[k] == (k != 10));
  assert(keeps(station_plan(base, nullptr, 44, 40, false, false, false)));
  assert(keeps(station_plan(base, &phone, 6, 40, false, false, false)));
  /* Never on AWDL's channel, or hardly ever on another. */
  phone[10] = 40;
  assert(keeps(station_plan(base, &phone, 44, 40, false, false, false)));
  phone.fill(44);
  assert(keeps(station_plan(base, &phone, 44, 40, false, false, false)));

  /* A transfer: data on both channels, at least two entries for the router. */
  phone = {44, 44, 149, 44, 40, 40, 40, 40, 6, 149, 44, 149, 40, 40, 40, 40};
  assert(keeps(station_plan(base, &phone, 44, 40, true, false, false)));
  p = station_plan(base, &phone, 44, 40, true, true, false);
  assert(p.following && p.data_there);
  for (unsigned k = 0; k < 16; k++)
    assert(p.away[k] == (phone[k] != 44) && p.data[k] == (phone[k] == 40));
  phone.fill(44);
  phone[3] = 40;
  assert(keeps(station_plan(base, &phone, 44, 40, true, true, true)));
  phone[4] = 149;
  assert(keeps(station_plan(base, &phone, 44, 40, true, true, false)));
  assert(station_plan(base, &phone, 44, 40, true, true, true).data_there); /* in use: kept */
  phone.fill(40);
  assert(keeps(station_plan(base, &phone, 44, 40, true, true, true)));
  phone.fill(100); /* radar */
  phone[0] = phone[1] = 44;
  assert(keeps(station_plan(base, &phone, 44, 100, true, true, false)));
}

} // namespace

static void test_scoped_sniffer() {
  mtk::ScopedSniffer s;
  assert(s.off() && !s.due(false, 0) && s.due(true, 0));
  s.result(true, true, 0);
  assert(!s.off() && !s.due(true, 1));
  s.result(false, false, 100);
  assert(!s.off() && !s.due(false, 500099));
  assert(s.due(false, 500100));
  s.result(false, true, 500100);
  assert(s.off() && !s.due(false, 500101));
  // Even a failed enter needs a confirmed leave on scan interruption.
  s.result(true, false, 600000);
  assert(!s.off() && s.due(false, 600001));
  for (unsigned i = 0; i < 3; ++i) {
    const uint64_t now = 700000 + 500000 * i;
    assert(s.due(false, now));
    s.result(false, false, now);
  }
  assert(!s.due(false, 9000000) && s.due(true, 9000000));
}

static void test_pending_addba_matching_and_dup_reject() {
  std::array<mtk::PendingAddbaEntry, 4> tbl{};
  const uint8_t peer_a[6] = {0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0x01};
  const uint8_t peer_b[6] = {0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0x02};

  /* Record request (ssn=0x345, amsdu=true) and consume once; second consume
   * (retransmitted ADDBA_RESP) must return false instead of leaving ssn=0. */
  mtk::record_pending_addba(tbl, peer_a, 0, 7, 0x345u, true, 100);
  uint16_t ssn = 0;
  bool amsdu = false; /* peer responded amsdu=0 -> negotiated amsdu stays false */
  assert(mtk::consume_pending_addba(tbl, peer_a, 0, 7, ssn, amsdu));
  assert(ssn == 0x345u && !amsdu);

  ssn = 0x111u;
  amsdu = true;
  assert(!mtk::consume_pending_addba(tbl, peer_a, 0, 7, ssn, amsdu));
  assert(ssn == 0x111u);

  /* Peer responded amsdu=1 while request had amsdu=0 -> AND produces false. */
  mtk::record_pending_addba(tbl, peer_b, 2, 9, 0x789u, false, 200);
  amsdu = true;
  assert(mtk::consume_pending_addba(tbl, peer_b, 2, 9, ssn, amsdu));
  assert(ssn == 0x789u && !amsdu);

  /* Retransmitted ADDBA_REQ with an earlier free slot must update in place
   * rather than leaving a duplicate entry that defeats dup ADDBA_RESP reject. */
  mtk::record_pending_addba(tbl, peer_a, 0, 1, 0x010u, true, 300);
  mtk::record_pending_addba(tbl, peer_b, 0, 7, 0x100u, true, 310);
  amsdu = true;
  assert(mtk::consume_pending_addba(tbl, peer_a, 0, 1, ssn, amsdu));
  mtk::record_pending_addba(tbl, peer_b, 0, 7, 0x105u, true, 320);
  amsdu = true;
  assert(mtk::consume_pending_addba(tbl, peer_b, 0, 7, ssn, amsdu));
  assert(ssn == 0x105u && amsdu);
  assert(!mtk::consume_pending_addba(tbl, peer_b, 0, 7, ssn, amsdu));

  /* Out-of-range TID (>= 8) must be rejected safely. */
  mtk::record_pending_addba(tbl, peer_a, 8, 1, 0x100u, true, 400);
  assert(!mtk::consume_pending_addba(tbl, peer_a, 8, 1, ssn, amsdu));
}

// Compare the legacy timer and the Connac2 policy on the same simulated clock.
// One callback can contain several gaps after a single AWDL receive burst.
void test_connac2_rx_deadlines() {
  constexpr uint64_t t = 1000000;
  constexpr uint8_t peer[] = {2, 0, 0, 0, 0, 1};
  std::vector<uint16_t> output;
  auto emit = [&](const uint8_t *d, size_t n, uint8_t, int8_t) {
    assert(n >= 26);
    output.push_back(static_cast<uint16_t>((d[22] | (d[23] << 8)) >> 4));
  };
  auto send = [&](mtk::RxBaReorder &r, uint16_t seq, uint64_t at) {
    std::array<uint8_t, 26> f{};
    f[0] = 0x88;
    std::memcpy(f.data() + 10, peer, 6);
    f[22] = static_cast<uint8_t>(seq << 4);
    f[23] = static_cast<uint8_t>(seq >> 4);
    assert(r.process(f.data(), f.size(), 149, -45, at, emit));
  };
  auto burst = [&](uint32_t chip, bool old) {
    mtk::RxBaReorder r;
    const bool enabled = mtk::chip_uses_late_rx_delivery(chip);
    r.set_deliver_late(old ? chip == 0x7961u : enabled);
    r.set_frame_deadlines(!old && enabled);
    output.clear();
    r.on_addba(peer, 0, 0, 64, t, emit);
    for (uint16_t i = 1; i < 8; i += 2) send(r, i, t);
    r.flush_expired(t + 39999, emit);
    assert(output.empty());
    for (unsigned step = 1; step <= 4; ++step) {
      r.flush_expired(t + step * 40000u, emit);
      if (output.size() == 4) {
        assert((output == std::vector<uint16_t>{1, 3, 5, 7}));
        return step * 40u;
      }
    }
    return 0u;
  };
  for (uint32_t chip : {0x7961u, 0x7922u}) {
    const unsigned before = burst(chip, true);
    const unsigned after = burst(chip, false);
    assert(before == 160 && after == 40);
    std::printf("PASS: %s four RX gaps, simulated final release %u -> %u ms\n",
                chip == 0x7961u ? "MT7921" : "MT7922", before, after);
  }
  assert(burst(0x7920u, false) == 160);

  mtk::RxBaReorder r;
  r.set_deliver_late(true);
  r.set_frame_deadlines(true);
  output.clear();
  // A partial drain at 39 ms must not restart the timer on buffered seq 1.
  // Seq 3 is new: it must still receive its own wait behind missing seq 2.
  r.on_addba(peer, 0, 4094, 64, t, emit);
  send(r, 4095, t);
  send(r, 1, t);
  send(r, 3, t + 38000);
  send(r, 4094, t + 39000);
  assert((output == std::vector<uint16_t>{4094, 4095}));
  r.flush_expired(t + 40000, emit);
  assert((output == std::vector<uint16_t>{4094, 4095, 1}));
  send(r, 0, t + 41000);
  send(r, 0, t + 42000);
  r.flush_expired(t + 77999, emit);
  assert(output.size() == 4 && output.back() == 0);
  assert(r.late() == 1 && r.duplicates() == 1 && r.resyncs() == 0);
  r.flush_expired(t + 78000, emit);
  assert(output.size() == 5 && output.back() == 3);
  assert(r.timeouts() == 2);

  // The existing 75%-full window policy still expedites at 20 ms.
  r.clear();
  output.clear();
  r.on_addba(peer, 0, 0, 8, t, emit);
  for (uint16_t i = 1; i < 8; ++i) if (i != 4) send(r, i, t);
  r.flush_expired(t + 19999, emit);
  assert(output.empty());
  r.flush_expired(t + 20000, emit);
  assert((output == std::vector<uint16_t>{1, 2, 3, 5, 6, 7}));
  r.clear();
  assert(r.late() == 1);
  r.on_addba(peer, 0, 4, 8, t + 30000, emit);
  send(r, 4, t + 31000);
  assert(output.size() == 7 && output.back() == 4 && r.late() == 1);
}

void test_scan_keeps_the_connected_router_serviced() {
  using V = mtk::ScanVisit;
  for (bool connected : {false, true}) {
    V previous = V::Start;
    unsigned probes = 0, since_awdl = 0, router_visits = 0, awdl_visits = 0;
    unsigned away_ms = 0, longest_away_ms = 0;
    for (unsigned steps = 0; steps < 100; ++steps) {
      const auto next = mtk::next_scan_visit(previous, connected, probes == 0, probes == 25,
                                            since_awdl);
      if (next == V::Done) break;
      if (connected && previous == V::Probe) assert(next == V::Station);
      if (next == V::Probe) {
        ++probes;
        ++since_awdl;
        away_ms += 250; // Worst passive dwell; HTTPS must not wait for the whole scan.
      } else if (next == V::Station) {
        ++router_visits;
        if (away_ms > longest_away_ms) longest_away_ms = away_ms;
        away_ms = 0;
      } else {
        ++awdl_visits;
        since_awdl = 0;
        away_ms += 200;
      }
      previous = next;
    }
    assert(probes == 25 && awdl_visits == 8);
    assert(router_visits == (connected ? 26u : 0u));
    if (connected) assert(longest_away_ms <= 450);
  }
  // Losing the association during a router visit still completes the scan.
  assert(mtk::next_scan_visit(V::Station, false, false, false, 2) == V::Probe);
  assert(mtk::next_scan_visit(V::Probe, false, false, true, 1) == V::Done);
  assert(mtk::next_scan_visit(V::Start, true, true, true, 0) == V::Done);
}

int main() {
  test_scan_keeps_the_connected_router_serviced();
  test_connac2_rx_deadlines();
  test_scoped_sniffer();
  test_pending_addba_matching_and_dup_reject();
  test_multipeer_isolation_and_eviction();
  test_addba_response_front_dedup_and_full_eviction();
  test_rx_stall_tracker_busy_vs_quiet_and_awdl_isolation();
  test_plain_data_goes_out_as_apple_qos_data();
  test_chip_capabilities();
  test_qos_ctrl_offset();
  test_coalesce_tx_amsdu_pair();
  test_append_tx_amsdu_up_to_the_peer_mpdu();
  test_peer_max_mpdu_from_vht_capabilities();
  test_long_amsdu_dropped_after_its_session();
  test_long_amsdus_pause_when_many_are_lost();
  test_follow_phone_on_our_clock();
  test_follow_the_phone_with_the_transfer();
  test_map_peer_frame_to_awdl_channel();
  test_transfer_detector();
  test_station_activity_ignores_periodic_unicast();
  test_second_channel_in_a_transfer();
  test_frames_for_a_peer_elsewhere_wait_aside();
  test_router_keeps_two_entries();
  test_router_visit_ends_with_the_sleep_frame();
  test_dwell_on_awdl_channel_less_often();
  test_discovery_covers_phone_without_starving_gateway();
  test_station_plan();
  std::puts("mtk_awdl_test: all tests passed");
  return 0;
}
