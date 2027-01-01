/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Unicast black-hole watchdog for Apple N1 / iOS 26 AWDL peers.
 *
 * Apple N1 firmware can silently drop all unicast frames from a cached peer
 * MAC after HW ACK (acked=1, 0 replies) while continuing to transmit AWDL
 * Action frames (MIF/PSF) every ~65 ms. Once wedged, the state persists per
 * source MAC until the peer ages out (>12 s) or a fresh source MAC triggers a
 * clean PEER_ADD entry.
 *
 * This header-only state machine detects that signature conservatively:
 *   1. Only unicast TX to a peer that can hear it counts: it advertises our channel
 *      in at least 3 of its 16 slots and sent an Action frame within the last
 *      2 s. An idle iPhone advertises 1 slot and often does not answer a TCP SYN
 *      or its retries (#537); a deep-idle iPhone Air advertises 3 (#231).
 *   2. 4 such TX over 14 s with zero unicast RX replies from any peer: longer
 *      than an iPhone leaves the channel in the middle of a transfer, which a
 *      new MAC address would end (#478), and short enough for the fifth SYN of
 *      a send's connect (0, 1, 3, 7, 15 s) to trigger. /Discover gives up after
 *      10 s, so it takes a second one within 10 s of the last SYN. A longer gap
 *      starts over: the peer may have been away, and its silence then would
 *      count against it as soon as it is back.
 *   3. Rate-limited by a 15 s anti-flap cooldown (and 5 s backoff on local
 *      rotation failure). While rotations do not get a conversation going, the
 *      cooldown doubles up to 2 min: the old address was not the reason, and
 *      every rotation ends the connection attempts in progress. A few frames
 *      are no conversation: an iPhone looks the new address up (1 to 4 frames)
 *      and still does not answer the connection (#478).
 */
#pragma once

#include <stdint.h>
#include <string.h>

#define BH_WD_PEERS 4
#define BH_WD_MIN_TX 4u
#define BH_WD_MIN_ELAPSED_US 14000000ULL
#define BH_WD_MIN_SLOTS 3
#define BH_WD_ACTION_FRESH_US 2000000ULL
/* SYNs of one connect are up to 8 s apart, plus the wait for a shared slot. */
#define BH_WD_BURST_RESET_US 10000000ULL
#define BH_WD_COOLDOWN_US 15000000ULL
#define BH_WD_MAX_COOLDOWN_SHIFT 3u
#define BH_WD_FRUITFUL_RX 8u
#define BH_WD_FAIL_BACKOFF_US 5000000ULL
/* Suppress global MAC rotation for distant/weak-signal peers (e.g. -85..-72 dBm
 * in another room or neighbor apartment) whose unanswered TCP SYNs are RF loss
 * (acked=0) rather than an Apple N1 black hole (acked=1). Values 0 or <= -127
 * mean "RSSI unavailable" and are not suppressed. */
#define BH_WD_MIN_RSSI_DBM (-68)
/* Throttled Slave PSF wake bursts for nearby peers when no recent unicast RX
 * has occurred (so Apple N1 / iOS executes PEER_ADD promptly instead of waiting
 * 10-20 s on MIF alone). Cooldown is tracked per peer with a 200 ms global floor. */
#define BH_WD_WAKE_PSF_COOLDOWN_US 15000000ULL
#define BH_WD_WAKE_GLOBAL_GAP_US 200000ULL
#define BH_WD_WAKE_RX_SILENCE_US 10000000ULL
#define BH_WD_WAKE_TOPUP_US 500000ULL
#define BH_WD_WAKE_IDLE_SLOTS_MAX 2
#define BH_WD_WAKE_ACTIVE_SLOTS_MIN 4

struct bh_peer_slot {
	uint8_t mac[6];
	uint32_t tx_count;
	uint64_t first_tx_us;
	uint64_t last_tx_us;
};

struct bh_wake_slot {
	uint8_t mac[6];
	uint64_t last_wake_us;
};

struct bh_watchdog {
	int enabled;
	uint64_t last_rx_us;
	uint64_t last_rotate_us;
	uint64_t last_fail_us;
	uint32_t rotate_count;
	uint32_t fruitless; /* rotations since the last conversation */
	uint32_t rx_since_rotate;
	uint64_t last_wake_global_us;
	struct bh_wake_slot wake_slots[BH_WD_PEERS];
	struct bh_peer_slot slots[BH_WD_PEERS];
	/* Snapshot populated whenever bh_watchdog_on_tx returns 1 (for logging). */
	uint32_t trigger_tx;
	uint64_t trigger_elapsed_us;
};

static inline void bh_watchdog_init(struct bh_watchdog *wd, int enabled) {
	memset(wd, 0, sizeof(*wd));
	wd->enabled = enabled ? 1 : 0;
}

static inline void bh_watchdog_clear_slots(struct bh_watchdog *wd) {
	memset(wd->slots, 0, sizeof(wd->slots));
}

/* Any over-the-air unicast Data RX resets pending unanswered TX bursts across
 * all peers so we never rotate our local MAC while any peer transfer is live. */
static inline void bh_watchdog_on_rx(struct bh_watchdog *wd, uint64_t now_us) {
	wd->last_rx_us = now_us;
	if (wd->rx_since_rotate < BH_WD_FRUITFUL_RX)
		wd->rx_since_rotate++;
	if (wd->rx_since_rotate >= BH_WD_FRUITFUL_RX)
		wd->fruitless = 0;
	bh_watchdog_clear_slots(wd);
}

static inline uint64_t bh_watchdog_cooldown_us(const struct bh_watchdog *wd) {
	uint32_t shift = wd->fruitless > 1u ? wd->fruitless - 1u : 0u;
	return BH_WD_COOLDOWN_US << (shift > BH_WD_MAX_COOLDOWN_SHIFT ? BH_WD_MAX_COOLDOWN_SHIFT : shift);
}

/* Call ONLY after MAC + Wintun IPv6 rotation has actually succeeded. */
static inline void bh_watchdog_note_rotated(struct bh_watchdog *wd, uint64_t now_us) {
	wd->last_rotate_us = now_us;
	wd->last_fail_us = 0;
	wd->rotate_count++;
	wd->fruitless++;
	wd->rx_since_rotate = 0;
	wd->last_wake_global_us = 0;
	memset(wd->wake_slots, 0, sizeof(wd->wake_slots));
	bh_watchdog_clear_slots(wd);
}

static inline struct bh_wake_slot *bh_watchdog_wake_slot(struct bh_watchdog *wd,
							 const uint8_t peer_mac[6]) {
	int empty_idx = -1;
	int oldest_idx = 0;
	for (int i = 0; i < BH_WD_PEERS; i++) {
		if (wd->wake_slots[i].last_wake_us != 0 &&
		    memcmp(wd->wake_slots[i].mac, peer_mac, 6) == 0)
			return &wd->wake_slots[i];
		if (wd->wake_slots[i].last_wake_us == 0 && empty_idx < 0)
			empty_idx = i;
		if (wd->wake_slots[i].last_wake_us < wd->wake_slots[oldest_idx].last_wake_us)
			oldest_idx = i;
	}
	int idx = (empty_idx >= 0) ? empty_idx : oldest_idx;
	memset(&wd->wake_slots[idx], 0, sizeof(wd->wake_slots[idx]));
	memcpy(wd->wake_slots[idx].mac, peer_mac, 6);
	return &wd->wake_slots[idx];
}

/* Returns 1 iff a nearby peer waking from deep-idle (<=2 -> >=4 matching slots)
 * or emitting multicast Data while unicast RX has been quiet (>=10 s) should
 * trigger a throttled 3.5 s Slave PSF burst for fast Apple PEER_ADD. */
static inline int bh_watchdog_check_peer_psf_wake(struct bh_watchdog *wd,
						  const uint8_t peer_mac[6],
						  uint64_t now_us,
						  uint64_t psf_burst_until_us,
						  int prev_slots,
						  int cur_slots,
						  int is_mcast_data,
						  int peer_rssi) {
	if (!peer_mac)
		return 0;
	if (peer_rssi > -127 && peer_rssi < BH_WD_MIN_RSSI_DBM)
		return 0;
	if (wd->last_rx_us != 0 && now_us >= wd->last_rx_us &&
	    (now_us - wd->last_rx_us) < BH_WD_WAKE_RX_SILENCE_US)
		return 0;
	int woke = (prev_slots >= 0 && prev_slots <= BH_WD_WAKE_IDLE_SLOTS_MAX &&
		    cur_slots >= BH_WD_WAKE_ACTIVE_SLOTS_MIN);
	int active_mcast = (is_mcast_data && cur_slots >= 1 &&
			    (psf_burst_until_us == 0 ||
			     now_us + BH_WD_WAKE_TOPUP_US >= psf_burst_until_us));
	if (!woke && !active_mcast)
		return 0;
	if (wd->last_wake_global_us != 0 && now_us >= wd->last_wake_global_us &&
	    (now_us - wd->last_wake_global_us) < BH_WD_WAKE_GLOBAL_GAP_US)
		return 0;
	struct bh_wake_slot *ws = bh_watchdog_wake_slot(wd, peer_mac);
	if (ws->last_wake_us != 0 && now_us >= ws->last_wake_us &&
	    (now_us - ws->last_wake_us) < BH_WD_WAKE_PSF_COOLDOWN_US)
		return 0;
	ws->last_wake_us = now_us;
	wd->last_wake_global_us = now_us;
	return 1;
}

/* Returns 1 iff initiating reply-expecting unicast TX to a nearby peer after
 * >= 10 s of unicast RX silence should arm a throttled 3.5 s Slave PSF burst. */
static inline int bh_watchdog_check_tx_psf_wake(struct bh_watchdog *wd,
						const uint8_t peer_mac[6],
						uint64_t now_us,
						uint64_t psf_burst_until_us,
						int cur_slots,
						int peer_rssi) {
	if (!peer_mac || cur_slots < 1)
		return 0;
	if (peer_rssi > -127 && peer_rssi < BH_WD_MIN_RSSI_DBM)
		return 0;
	if (wd->last_rx_us != 0 && now_us >= wd->last_rx_us &&
	    (now_us - wd->last_rx_us) < BH_WD_WAKE_RX_SILENCE_US)
		return 0;
	if (psf_burst_until_us != 0 &&
	    now_us + BH_WD_WAKE_TOPUP_US < psf_burst_until_us)
		return 0;
	if (wd->last_wake_global_us != 0 && now_us >= wd->last_wake_global_us &&
	    (now_us - wd->last_wake_global_us) < BH_WD_WAKE_GLOBAL_GAP_US)
		return 0;
	struct bh_wake_slot *ws = bh_watchdog_wake_slot(wd, peer_mac);
	if (ws->last_wake_us != 0 && now_us >= ws->last_wake_us &&
	    (now_us - ws->last_wake_us) < BH_WD_WAKE_PSF_COOLDOWN_US)
		return 0;
	ws->last_wake_us = now_us;
	wd->last_wake_global_us = now_us;
	return 1;
}

/* Call when a rotation attempt failed so we back off instead of spinning. */
static inline void bh_watchdog_note_failed(struct bh_watchdog *wd, uint64_t now_us) {
	wd->last_fail_us = now_us;
}

/* Returns 1 iff Ethernet frame `eth` carries an IPv6 payload that expects a
 * unicast reply from the peer: TCP (Next Header 6, excluding RST) or ICMPv6
 * Echo Request (Next Header 58, Type 128). Excludes fire-and-forget UDP (e.g.
 * mDNS QU replies on UDP:5353), ICMPv6 NA, and TCP RST so healthy browsing and
 * socket teardown never trigger false rotations. */
static inline int bh_watchdog_eth_expects_reply(const uint8_t *eth, int len) {
	if (!eth || len < 54)
		return 0;
	if (eth[12] != 0x86u || eth[13] != 0xddu)
		return 0;
	if ((eth[14] >> 4) != 6u)
		return 0;
	uint8_t next_hdr = eth[20];
	if (next_hdr == 6u) { /* TCP (14B Eth + 40B IPv6 + >=14B TCP flags at byte 67) */
		if (len < 68)
			return 0;
		return (eth[67] & 0x04u) == 0u; /* Exclude TCP RST / RST+ACK */
	}
	if (next_hdr == 58u && len >= 55 && eth[54] == 128u) /* ICMPv6 Echo Request */
		return 1;
	return 0;
}

/* Records one unicast Data TX to `dst_mac`. Returns 1 iff MAC rotation should
 * fire now; caller must then call bh_watchdog_note_rotated() or
 * bh_watchdog_note_failed() based on the real outcome.
 * `peer_slots` is how many of the peer's 16 advertised slots are on our channel.
 * `peer_rssi` is the peer's latest Action-frame RSSI in dBm (0 or <= -127 if
 * unavailable). */
static inline int bh_watchdog_on_tx(struct bh_watchdog *wd, const uint8_t dst_mac[6],
				    uint64_t now_us, uint64_t peer_last_action_us,
				    int peer_slots, int peer_rssi) {
	if (!wd->enabled)
		return 0;
	if (peer_rssi > -127 && peer_rssi < BH_WD_MIN_RSSI_DBM)
		return 0;
	if (peer_slots < BH_WD_MIN_SLOTS || now_us > peer_last_action_us + BH_WD_ACTION_FRESH_US)
		return 0;

	int idx = -1;
	int empty_idx = -1;
	int oldest_idx = 0;
	for (int i = 0; i < BH_WD_PEERS; i++) {
		if (wd->slots[i].tx_count > 0 && memcmp(wd->slots[i].mac, dst_mac, 6) == 0) {
			idx = i;
			break;
		}
		if (wd->slots[i].tx_count == 0 && empty_idx < 0)
			empty_idx = i;
		if (wd->slots[i].last_tx_us < wd->slots[oldest_idx].last_tx_us)
			oldest_idx = i;
	}
	if (idx < 0) {
		idx = (empty_idx >= 0) ? empty_idx : oldest_idx;
		memset(&wd->slots[idx], 0, sizeof(wd->slots[idx]));
		memcpy(wd->slots[idx].mac, dst_mac, 6);
	}

	struct bh_peer_slot *s = &wd->slots[idx];
	if (s->tx_count == 0 || now_us < s->last_tx_us ||
	    (now_us - s->last_tx_us) > BH_WD_BURST_RESET_US) {
		s->first_tx_us = now_us;
		s->tx_count = 1u;
	} else {
		s->tx_count++;
	}
	s->last_tx_us = now_us;

	if (now_us < s->first_tx_us)
		return 0;
	uint64_t elapsed = now_us - s->first_tx_us;

	if (s->tx_count < BH_WD_MIN_TX || elapsed < BH_WD_MIN_ELAPSED_US)
		return 0;
	if (wd->last_rotate_us != 0 && now_us >= wd->last_rotate_us &&
	    (now_us - wd->last_rotate_us) < bh_watchdog_cooldown_us(wd))
		return 0;
	if (wd->last_fail_us != 0 && now_us >= wd->last_fail_us &&
	    (now_us - wd->last_fail_us) < BH_WD_FAIL_BACKOFF_US)
		return 0;

	wd->trigger_tx = s->tx_count;
	wd->trigger_elapsed_us = elapsed;
	return 1;
}
