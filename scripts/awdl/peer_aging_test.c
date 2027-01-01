/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Offline unit tests for peer aging (windrop): a peer that stops sending Action
 * frames for a few seconds stays in the table while it keeps sending Data, and
 * only peers heard in the last 2 s take part in the election. */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "election.h"
#include "peers.h"
#include "rx.h"
#include "state.h"
#include "wire.h"

static int failures;

static void expect(int ok, const char *what) {
	if (!ok) {
		fprintf(stderr, "FAIL: %s\n", what);
		failures++;
	}
}

static int present(awdl_peers_t peers, const struct ether_addr *addr) {
	return awdl_peer_get(peers, addr, NULL) == PEERS_OK;
}

static struct awdl_peer *make_valid(awdl_peers_t peers, const struct ether_addr *addr, uint64_t when) {
	struct awdl_peer *peer = NULL;
	awdl_peer_add(peers, addr, when, NULL, NULL);
	awdl_peer_get(peers, addr, &peer);
	peer->sent_mif = 1;
	peer->devclass = 1;
	peer->version = 0x3e;
	awdl_peer_add(peers, addr, when, NULL, NULL); /* turns valid */
	return peer;
}

static void test_aging(void) {
	struct awdl_peer_state ps;
	awdl_peer_state_init(&ps);
	expect(ps.timeout == 10000000ULL, "peers stay 10 s after the last frame");

	const struct ether_addr talking = {{0x0a, 0x11, 0x22, 0x33, 0x44, 0x55}};
	const struct ether_addr silent = {{0x0e, 0x66, 0x77, 0x88, 0x99, 0xaa}};
	const uint64_t t0 = 100000000ULL;
	struct awdl_peer *p = make_valid(ps.peers, &talking, t0);
	make_valid(ps.peers, &silent, t0);

	/* 9 s without any frame: both still there (they were dropped after 2 s). */
	awdl_peers_remove(ps.peers, t0 + 9000000ULL - ps.timeout, NULL, NULL);
	expect(present(ps.peers, &talking) && present(ps.peers, &silent),
	       "a peer silent for 9 s is kept");

	/* One keeps sending Data, no Action frames; the other sends nothing. */
	p->last_data = t0 + 5000000ULL;
	awdl_peers_remove(ps.peers, t0 + 11000000ULL - ps.timeout, NULL, NULL);
	expect(present(ps.peers, &talking), "a peer sending Data is kept past 10 s of no Action frame");
	expect(!present(ps.peers, &silent), "a peer that sent nothing for 11 s is removed");

	awdl_peers_remove(ps.peers, t0 + 16000000ULL - ps.timeout, NULL, NULL);
	expect(!present(ps.peers, &talking), "a peer silent 11 s after its last Data is removed");

	awdl_peers_free(ps.peers);
}

static void test_election_skips_stale_peers(void) {
	struct awdl_peer_state ps;
	awdl_peer_state_init(&ps);
	const struct ether_addr self = {{0x02, 0x00, 0x00, 0x00, 0x00, 0x01}};
	const struct ether_addr master = {{0x0a, 0x11, 0x22, 0x33, 0x44, 0x55}};
	const uint64_t t0 = 100000000ULL;
	struct awdl_peer *p = make_valid(ps.peers, &master, t0);
	p->election.master_addr = master;
	p->election.sync_addr = master;
	p->election.height = 0;
	p->election.master_metric = p->election.self_metric = 532;
	p->election.master_counter = p->election.self_counter = 71;

	struct awdl_election_state me;
	awdl_election_state_init(&me, &self);

	ps.sync_after = t0 - 1000000ULL; /* heard within the last 2 s */
	awdl_election_run(&me, &ps);
	expect(!compare_ether_addr(&me.sync_addr, &master) && me.height == 1,
	       "a peer heard within 2 s is followed");

	ps.sync_after = t0 + 1000000ULL; /* last Action frame 3 s ago */
	awdl_election_run(&me, &ps);
	expect(!compare_ether_addr(&me.sync_addr, &self) && me.height == 0,
	       "a peer not heard for 3 s is no longer followed, though still in the table");
	expect(present(ps.peers, &master), "the stale peer stays in the table");

	awdl_peers_free(ps.peers);
}

static void test_data_refreshes_peer(void) {
	struct awdl_state st;
	const struct ether_addr self = {{0x02, 0x00, 0x00, 0x00, 0x00, 0x01}};
	const struct ether_addr known = {{0x0e, 0x66, 0x77, 0x88, 0x99, 0xaa}};
	const struct ether_addr stranger = {{0x12, 0xbb, 0xcc, 0xdd, 0xee, 0xff}};
	uint64_t now = clock_time_us();
	awdl_init_state(&st, "windrop", &self, CHAN_OPCLASS_149, now);
	struct awdl_peer *p = make_valid(st.peers.peers, &known, now - 5000000ULL);

	/* LLC/SNAP (Apple OUI, AWDL), AWDL data header with EtherType IPv6, 4 payload bytes. */
	static const uint8_t body[] = {0xaa, 0xaa, 0x03, 0x00, 0x17, 0xf2, 0x08, 0x00,
				       0x03, 0x04, 0x12, 0x00, 0x00, 0x00, 0x86, 0xdd,
				       0x60, 0x00, 0x00, 0x00};
	struct buf *slots[2] = {NULL, NULL};
	struct awdl_rx_frames out = {slots, slots + 2};

	const struct buf *frame = buf_new_const(body, sizeof(body));
	int rc = awdl_rx_data(frame, &out, &known, &self, &st);
	buf_free(frame);
	expect(rc == RX_OK && out.next == slots + 1, "Data from a known peer is delivered");
	expect(p->last_data >= now && p->last_update == now - 5000000ULL,
	       "Data refreshes last_data and leaves last_update (Action frames) alone");

	frame = buf_new_const(body, sizeof(body));
	rc = awdl_rx_data(frame, &out, &stranger, &self, &st);
	buf_free(frame);
	expect(rc == RX_IGNORE_PEER && out.next == slots + 1, "Data from an unknown address is still ignored");

	if (slots[0])
		buf_free(slots[0]);
	awdl_peers_free(st.peers.peers);
}

int main(void) {
	test_aging();
	test_election_skips_stale_peers();
	test_data_refreshes_peer();
	if (!failures)
		printf("peer_aging_test: all passed\n");
	return failures ? 1 : 0;
}
