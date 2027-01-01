/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Deterministic unit & randomized-sequence invariant tests for bh_watchdog.h. */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "bh_watchdog.h"

static int failures;

static void expect(int ok, const char *what) {
	if (!ok) {
		fprintf(stderr, "FAIL: %s\n", what);
		failures++;
	}
}

/* One Windows connect to an awake peer (4 of 16 slots, Action frames advancing):
 * SYNs at 0s, 1s, 3s, 7s and 15s. Returns the number of the SYN that fired, or 0. */
static int run_connect(struct bh_watchdog *wd, const uint8_t mac[6], uint64_t from, int rssi) {
	const uint64_t syn[] = {0, 1000000ULL, 3000000ULL, 7000000ULL, 15000000ULL};
	for (int i = 0; i < 5; i++)
		if (bh_watchdog_on_tx(wd, mac, from + syn[i], from + syn[i] - 50000ULL, 4, rssi))
			return i + 1;
	return 0;
}

int main(void) {
	const uint8_t peer_a[6] = {0x4e, 0xa6, 0x2c, 0x07, 0x85, 0x30};
	const uint8_t peer_b[6] = {0x62, 0x11, 0x22, 0x33, 0x44, 0x55};
	struct bh_watchdog wd;

	/* 1. Awake black hole: one connect fires at its last SYN, 15s after the first */
	bh_watchdog_init(&wd, 1);
	expect(run_connect(&wd, peer_a, 10000000ULL, -45) == 5, "last SYN of one connect fires rotation");
	expect(wd.trigger_tx == 5u && wd.trigger_elapsed_us == 15000000ULL,
	       "trigger snapshot records count and elapsed");
	bh_watchdog_note_rotated(&wd, 25000000ULL);
	expect(wd.rotate_count == 1u, "rotate_count increments on success");

	/* 1b. Idle iPhone (1 of 16 slots) with a tx every 2s for 10 min never rotates; once it
	 *     is awake and black-holed, the idle phase does not delay the rotation */
	bh_watchdog_init(&wd, 1);
	for (uint64_t t = 10000000ULL; t < 610000000ULL; t += 2000000ULL) {
		expect(bh_watchdog_on_tx(&wd, peer_a, t, t - 50000ULL, 1, -45) == 0,
		       "SYN retries to an idle iPhone never trigger rotation");
	}
	expect(run_connect(&wd, peer_a, 610000000ULL, -45) == 5,
	       "black hole after a long idle phase fires within one connect");
	/* 3 slots (deep-idle iPhone Air) count, 2 do not */
	for (int slots = 2; slots <= 3; slots++) {
		int fired = 0;
		bh_watchdog_init(&wd, 1);
		for (uint64_t t = 10000000ULL; t <= 24000000ULL; t += 1000000ULL)
			fired |= bh_watchdog_on_tx(&wd, peer_a, t, t - 50000ULL, slots, -45);
		expect(fired == (slots == 3), "3 of 16 slots count as awake, 2 do not");
	}

	/* 2. Anti-flap cooldown (30 s after two fruitless rotations): post-rotation silence does NOT re-fire */
	bh_watchdog_init(&wd, 1);
	bh_watchdog_note_rotated(&wd, 12000000ULL);
	bh_watchdog_note_rotated(&wd, 13000000ULL);
	for (uint64_t t = 14000000ULL; t <= 42000000ULL; t += 1000000ULL) {
		expect(bh_watchdog_on_tx(&wd, peer_a, t, t - 50000ULL, 4, -45) == 0,
		       "cooldown suppresses rotation for 30s");
	}
	/* After 30 s cooldown (t=43.5s), sustained unanswered TX can fire again */
	expect(bh_watchdog_on_tx(&wd, peer_a, 43500000ULL, 43450000ULL, 4, -45) == 1,
	       "rotation allowed again once 30s cooldown elapses");

	/* 3. Asleep / out-of-range peer (peer_last_action_us frozen) NEVER triggers rotation */
	bh_watchdog_init(&wd, 1);
	for (uint64_t t = 50000000ULL; t <= 70000000ULL; t += 500000ULL) {
		expect(bh_watchdog_on_tx(&wd, peer_a, t, 49900000ULL, 4, -45) == 0,
		       "frozen peer action timestamp never triggers rotation");
	}

	/* 4. Normal reply (bh_watchdog_on_rx) resets burst and protects active transfers */
	bh_watchdog_init(&wd, 1);
	bh_watchdog_on_rx(&wd, 100000000ULL);
	/* 4 TX over 4.5 s right after RX must NOT trigger (threshold is 4 TX / 14 s) */
	expect(bh_watchdog_on_tx(&wd, peer_a, 101000000ULL, 100950000ULL, 4, -48) == 0, "active tx #1");
	expect(bh_watchdog_on_tx(&wd, peer_a, 102000000ULL, 101950000ULL, 4, -48) == 0, "active tx #2");
	expect(bh_watchdog_on_tx(&wd, peer_a, 103500000ULL, 103450000ULL, 4, -48) == 0, "active tx #3");
	expect(bh_watchdog_on_tx(&wd, peer_a, 105500000ULL, 105450000ULL, 4, -48) == 0,
	       "transient 4.5s RF dip during active transfer does NOT kill socket");
	/* #478: the iPhone left the channel for 6-9 s during a transfer and came back */
	expect(bh_watchdog_on_tx(&wd, peer_a, 107300000ULL, 107250000ULL, 4, -48) == 0,
	       "6.3 s pause during a transfer does NOT change the address");
	expect(bh_watchdog_on_tx(&wd, peer_a, 112000000ULL, 111950000ULL, 4, -48) == 0,
	       "nor does an 11 s pause, though the last RX is 12 s old");
	/* Sustained 15 s + 5 TX during active session DOES heal */
	expect(bh_watchdog_on_tx(&wd, peer_a, 116100000ULL, 116050000ULL, 4, -48) == 1,
	       "sustained 15 s active-session black hole does trigger rotation");

	/* 4b. Rotations that bring no reply get rarer: 15, 30, 60, 120, 120 s; a reply resets that */
	bh_watchdog_init(&wd, 1);
	uint64_t last = 0, want[] = {0, 15, 30, 60, 120, 120};
	int seen = 0;
	for (uint64_t t = 10000000ULL; seen < 6 && t < 700000000ULL; t += 1000000ULL) {
		if (!bh_watchdog_on_tx(&wd, peer_a, t, t, 4, -31))
			continue;
		expect(last == 0 || t - last == want[seen] * 1000000ULL, "fruitless rotations back off");
		bh_watchdog_note_rotated(&wd, t);
		last = t;
		seen++;
	}
	expect(seen == 6, "a silent peer is still retried");
	/* An address lookup after the rotation is not a conversation. */
	for (int i = 0; i < 4; i++)
		bh_watchdog_on_rx(&wd, last + 1000000ULL);
	expect(bh_watchdog_cooldown_us(&wd) == 8u * BH_WD_COOLDOWN_US, "a few frames keep the backoff");
	for (int i = 0; i < 4; i++)
		bh_watchdog_on_rx(&wd, last + 2000000ULL);
	expect(bh_watchdog_cooldown_us(&wd) == BH_WD_COOLDOWN_US, "a conversation restores the 15 s cooldown");

	/* 5. Failure backoff: failed rotation does NOT consume 15s cooldown, backs off 5s */
	bh_watchdog_init(&wd, 1);
	expect(run_connect(&wd, peer_a, 8000000ULL, -50) == 5, "initial trigger");
	bh_watchdog_note_failed(&wd, 23000000ULL);
	expect(wd.rotate_count == 0u, "failed rotation does not increment rotate_count");
	expect(bh_watchdog_on_tx(&wd, peer_a, 25000000ULL, 25000000ULL, 4, -50) == 0,
	       "5s fail backoff suppresses immediate spin");
	expect(bh_watchdog_on_tx(&wd, peer_a, 28500000ULL, 28500000ULL, 4, -50) == 1,
	       "retries cleanly after 5s fail backoff");

	/* 6. Isolated sparse packets (>10 s apart) expire and NEVER false-trigger */
	bh_watchdog_init(&wd, 1);
	expect(bh_watchdog_on_tx(&wd, peer_a, 10000000ULL, 10000000ULL, 4, -45) == 0, "sparse #1");
	expect(bh_watchdog_on_tx(&wd, peer_a, 30000000ULL, 30000000ULL, 4, -45) == 0, "sparse #2");
	expect(bh_watchdog_on_tx(&wd, peer_a, 50000000ULL, 50000000ULL, 4, -45) == 0,
	       "sparse packets >10s apart never accumulate into false black hole");

	/* 6b. One counted tx, 13s idle (1 slot), then 3 quick ones as the peer wakes: no rotation */
	bh_watchdog_init(&wd, 1);
	expect(bh_watchdog_on_tx(&wd, peer_a, 10000000ULL, 9950000ULL, 4, -45) == 0, "tx before the idle phase");
	for (uint64_t t = 11000000ULL; t <= 23000000ULL; t += 1000000ULL)
		expect(bh_watchdog_on_tx(&wd, peer_a, t, t - 50000ULL, 1, -45) == 0, "tx while idle");
	for (uint64_t t = 24000000ULL; t <= 25000000ULL; t += 500000ULL)
		expect(bh_watchdog_on_tx(&wd, peer_a, t, t - 50000ULL, 4, -45) == 0,
		       "a peer that just woke up is not a black hole");

	/* 6c. A schedule that flips between 4 slots and 1 every 4s still heals */
	int flips = 0;
	bh_watchdog_init(&wd, 1);
	for (uint64_t t = 10000000ULL; t <= 26000000ULL; t += 1000000ULL)
		flips |= bh_watchdog_on_tx(&wd, peer_a, t, t - 50000ULL, (t / 4000000ULL) % 2u ? 1 : 4, -45);
	expect(flips == 1, "short idle phases do not start over");

	/* 7. Multi-peer isolation: peer_a silence + peer_b single TX never crosses state */
	bh_watchdog_init(&wd, 1);
	for (uint64_t t = 10000000ULL; t <= 23000000ULL; t += 1000000ULL)
		expect(bh_watchdog_on_tx(&wd, peer_a, t, t - 50000ULL, 4, -45) == 0, "peer_a before 14s");
	/* peer_b first TX at t=25s must NOT inherit peer_a's t=10s first_tx_us */
	expect(bh_watchdog_on_tx(&wd, peer_b, 25000000ULL, 24950000ULL, 4, -45) == 0,
	       "peer_b does not inherit peer_a elapsed time");

	/* 8. Disabled (-R) never triggers */
	bh_watchdog_init(&wd, 0);
	for (uint64_t t = 10000000ULL; t <= 30000000ULL; t += 500000ULL) {
		expect(bh_watchdog_on_tx(&wd, peer_a, t, t, 4, -45) == 0, "disabled watchdog never fires");
	}

	/* 9. Weak-signal distant peer (-84..-69 dBm, e.g. another room / neighbor fluttering
	 *    to -72 dBm) NEVER triggers global MAC rotation, while unknown RSSI (0 / -127)
	 *    and close RSSI (-68..-40) still work. */
	bh_watchdog_init(&wd, 1);
	expect(run_connect(&wd, peer_b, 10000000ULL, -84) == 0,
	       "weak -84 dBm peer never triggers global MAC rotation");
	bh_watchdog_init(&wd, 1);
	expect(run_connect(&wd, peer_b, 10000000ULL, -72) == 0,
	       "neighbor fluttering to -72 dBm never triggers global MAC rotation");
	bh_watchdog_init(&wd, 1);
	expect(run_connect(&wd, peer_b, 10000000ULL, -69) == 0,
	       "just-below-threshold -69 dBm peer never triggers global MAC rotation");
	/* Once the same peer moves into the room (-60 dBm), protection activates cleanly */
	expect(run_connect(&wd, peer_b, 30000000ULL, -60) == 5,
	       "moved-close -60 dBm peer heals cleanly");
	/* Boundary -68 dBm and unavailable RSSI (0 and -127) remain enabled */
	bh_watchdog_init(&wd, 1);
	expect(run_connect(&wd, peer_a, 10000000ULL, -68) == 5,
	       "boundary -68 dBm peer triggers rotation");
	bh_watchdog_init(&wd, 1);
	expect(run_connect(&wd, peer_a, 10000000ULL, 0) == 5,
	       "unavailable RSSI (0) still allows rotation");
	bh_watchdog_init(&wd, 1);
	expect(run_connect(&wd, peer_a, 10000000ULL, -127) == 5,
	       "unavailable RSSI (-127 sentinel) still allows rotation");

	/* 10. Randomized sequence invariant test (5000 steps):
	 *     - Never fires within 15s of previous rotation
	 *     - Never fires on a stale Action frame or fewer than 3 slots
	 *     - Never fires within 14s of unicast RX
	 *     - Never fires when peer_rssi is in (-127, -68)
	 *     - Never fires on healthy periodic RX (<1s RTT) */
	bh_watchdog_init(&wd, 1);
	uint32_t rng = 0x51a7c0deu;
	uint64_t now = 1000000ULL;
	uint64_t last_rot = 0;
	for (int step = 0; step < 5000; step++) {
		rng = rng * 1664525u + 1013904223u;
		now += 100000ULL + (rng % 900000ULL);
		const uint8_t *dst = (rng & 1u) ? peer_a : peer_b;
		if ((rng % 97u) == 0) {
			bh_watchdog_on_rx(&wd, now);
			continue;
		}
		uint64_t peer_act = ((rng >> 8) & 3u) ? (now - 30000ULL) : (now - 2500000ULL);
		int slots = (int) ((rng >> 16) % 9u);
		int rssi = ((rng >> 12) & 3u) ? -48 : -84;
		int fired = bh_watchdog_on_tx(&wd, dst, now, peer_act, slots, rssi);
		if (fired) {
			expect(last_rot == 0 || (now - last_rot) >= BH_WD_COOLDOWN_US,
			       "random invariant: respects 15s cooldown");
			expect(now - peer_act <= BH_WD_ACTION_FRESH_US && slots >= BH_WD_MIN_SLOTS,
			       "random invariant: requires an awake peer");
			expect(wd.last_rx_us == 0 || now - wd.last_rx_us >= BH_WD_MIN_ELAPSED_US,
			       "random invariant: never fires within 14s of unicast RX");
			expect(rssi >= BH_WD_MIN_RSSI_DBM, "random invariant: never fires on weak RSSI");
			bh_watchdog_note_rotated(&wd, now);
			last_rot = now;
		}
	}
	expect(wd.rotate_count > 0u, "random sequence reaches rotations");

	/* Healthy continuous ping/TCP with 200ms replies: 0 rotations over 200 steps */
	bh_watchdog_init(&wd, 1);
	now = 1000000ULL;
	for (int i = 0; i < 200; i++) {
		now += 500000ULL;
		expect(bh_watchdog_on_tx(&wd, peer_a, now, now, 4, -45) == 0, "healthy tx never rotates");
		now += 200000ULL;
		bh_watchdog_on_rx(&wd, now);
	}
	expect(wd.rotate_count == 0u, "healthy traffic produces zero rotations");

	/* 11. L4 protocol filter: TCP SYN/Keepalive-ACK & ICMPv6 Echo Request expect reply;
	 *     TCP RST, ICMPv6 NA, truncated TCP, and UDP:5353 mDNS QU do NOT. */
	uint8_t eth[76];
	memset(eth, 0, sizeof(eth));
	eth[12] = 0x86;
	eth[13] = 0xdd;
	eth[14] = 0x60; /* IPv6 */
	eth[20] = 6;    /* TCP */
	eth[67] = 0x02; /* SYN */
	expect(bh_watchdog_eth_expects_reply(eth, 74) == 1, "IPv6 TCP SYN expects reply");
	eth[67] = 0x10; /* ACK (e.g. Windows SIO_KEEPALIVE_VALS 75-byte probe) */
	expect(bh_watchdog_eth_expects_reply(eth, 75) == 1, "IPv6 TCP keepalive ACK expects reply");
	eth[67] = 0x04; /* RST */
	expect(bh_watchdog_eth_expects_reply(eth, 74) == 0, "IPv6 TCP RST excluded");
	eth[67] = 0x14; /* RST+ACK */
	expect(bh_watchdog_eth_expects_reply(eth, 74) == 0, "IPv6 TCP RST+ACK excluded");
	eth[67] = 0x02;
	expect(bh_watchdog_eth_expects_reply(eth, 60) == 0, "truncated IPv6 TCP (<68B) excluded");
	eth[20] = 58;   /* ICMPv6 */
	eth[54] = 128;  /* Echo Request */
	expect(bh_watchdog_eth_expects_reply(eth, 62) == 1, "ICMPv6 Echo Request expects reply");
	eth[54] = 136;  /* Neighbor Advertisement (unsolicited/reply) */
	expect(bh_watchdog_eth_expects_reply(eth, 62) == 0, "ICMPv6 NA does not trigger watchdog");
	eth[20] = 17;   /* UDP (e.g. mDNS QU reply on :5353) */
	expect(bh_watchdog_eth_expects_reply(eth, 62) == 0, "IPv6 UDP:5353 mDNS QU excluded");
	expect(bh_watchdog_eth_expects_reply(eth, 40) == 0, "truncated frame excluded");

	/* 12. Slave PSF wake burst gating: nearby peer wake (<=2 -> >=4 slots), multicast
	 *     Data wake, and idle outbound TCP wake; respects per-peer 15 s cooldown,
	 *     200 ms global floor, weak-RSSI suppression, and recent-RX suppression. */
	bh_watchdog_init(&wd, 1);
	expect(bh_watchdog_check_peer_psf_wake(&wd, peer_a, 10000000ULL, 0, 2, 4, 0, -82) == 0,
	       "weak -82 dBm peer does not trigger PSF wake burst");
	expect(bh_watchdog_check_peer_psf_wake(&wd, peer_a, 10000000ULL, 0, 2, 3, 0, -45) == 0,
	       "2->3 slots does not yet trigger PSF wake burst");
	expect(bh_watchdog_check_peer_psf_wake(&wd, peer_a, 10000000ULL, 0, 2, 4, 0, -45) == 1,
	       "nearby peer 2->4 slot wake triggers PSF burst");
	expect(bh_watchdog_check_peer_psf_wake(&wd, peer_a, 11000000ULL, 0, 1, 4, 0, -45) == 0,
	       "per-peer 15 s cooldown suppresses immediate repeat PSF burst");
	expect(bh_watchdog_check_peer_psf_wake(&wd, peer_b, 10100000ULL, 0, 1, 4, 0, -45) == 0,
	       "200 ms global gap throttles simultaneous peer burst");
	expect(bh_watchdog_check_peer_psf_wake(&wd, peer_b, 10300000ULL, 0, 1, 4, 0, -45) == 1,
	       "independent peer_b is not starved by peer_a cooldown after 200 ms");
	expect(bh_watchdog_check_peer_psf_wake(&wd, peer_a, 25000000ULL, 0, 2, 2, 1, -45) == 1,
	       "multicast Data after 15 s cooldown triggers PSF burst");
	/* Outbound TCP wake suppressed while burst still has > 500 ms remaining or RX is fresh */
	expect(bh_watchdog_check_tx_psf_wake(&wd, peer_b, 26000000ULL, 28000000ULL, 4, -45) == 0,
	       "tx PSF wake skipped while active PSF burst has > 500 ms left");
	expect(bh_watchdog_check_tx_psf_wake(&wd, peer_b, 26000000ULL, 26200000ULL, 4, -45) == 1,
	       "tx PSF wake tops up expiring burst after peer cooldown");
	bh_watchdog_on_rx(&wd, 30000000ULL);
	expect(bh_watchdog_check_tx_psf_wake(&wd, peer_a, 35000000ULL, 0, 4, -45) == 0,
	       "tx PSF wake suppressed when unicast RX was < 10 s ago");
	expect(bh_watchdog_check_tx_psf_wake(&wd, peer_a, 41000000ULL, 0, 4, -45) == 1,
	       "tx PSF wake fires once unicast RX has been quiet >= 10 s");

	return failures ? 1 : 0;
}
