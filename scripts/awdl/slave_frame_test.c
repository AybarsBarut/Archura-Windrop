/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Offline unit tests for Layer-1 Apple-compatible AWDL Slave MIF/PSF/chanseq/sync
 * formatting and Master-role safety guard (#231). */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "rx.h"
#include "state.h"
#include "sync.h"
#include "tx.h"

static int failures;

static void expect(int ok, const char *what) {
	if (!ok) {
		fprintf(stderr, "FAIL: %s\n", what);
		failures++;
	}
}

static uint16_t rd16(const uint8_t *p) {
	return (uint16_t) (p[0] | ((uint16_t) p[1] << 8));
}

static const uint8_t *find_tlv_hdr(const uint8_t *frame, int len, uint8_t want_type, uint16_t *out_len) {
	if (len < 4)
		return NULL;
	uint16_t rt_len = rd16(frame + 2);
	int off = (int) rt_len + (int) sizeof(struct ieee80211_hdr) + (int) sizeof(struct awdl_action);
	while (off + 3 <= len) {
		uint8_t t = frame[off];
		uint16_t l = rd16(frame + off + 1);
		if (off + 3 + (int) l > len)
			return NULL;
		if (t == want_type) {
			*out_len = l;
			return frame + off;
		}
		off += 3 + (int) l;
	}
	return NULL;
}

static void check_slave_channel(struct awdl_chan chan, uint8_t expected_legacy_ch) {
	struct awdl_state st;
	struct ieee80211_state i802;
	struct ether_addr self = {{0x02, 0xae, 0x11, 0x22, 0x33, 0x44}};
	struct ether_addr master = {{0x4e, 0xa6, 0x2c, 0x07, 0x85, 0x30}};
	uint64_t now = clock_time_us();

	awdl_init_state(&st, "windrop", &self, chan, now);
	ieee80211_init_state(&i802);
	st.channel.current = chan;

	/* Verify default country is valid ISO "US", never "X0" */
	expect(st.country_code[0] == 'U' && st.country_code[1] == 'S',
	       "default country_code is US, not X0");

	/* Simulate peer TLV 12 country inheritance: valid "CN" accepted, "X0" ignored */
	struct awdl_peer peer;
	memset(&peer, 0, sizeof(peer));
	const uint8_t dp_cn[] = {0x00, 0x01, 'C', 'N', 0x00}; /* FLAG_COUNTRY_CODE=0x0100 */
	const struct buf *b_cn = buf_new_const(dp_cn, sizeof(dp_cn));
	expect(awdl_handle_data_path_state_tlv(&peer, b_cn, &st) == RX_OK, "parse TLV12 CN");
	buf_free(b_cn);
	expect(st.country_code[0] == 'C' && st.country_code[1] == 'N',
	       "inherits valid peer country code CN");

	const uint8_t dp_x0[] = {0x00, 0x01, 'X', '0', 0x00};
	const struct buf *b_x0 = buf_new_const(dp_x0, sizeof(dp_x0));
	expect(awdl_handle_data_path_state_tlv(&peer, b_x0, &st) == RX_OK, "parse TLV12 X0");
	buf_free(b_x0);
	expect(st.country_code[0] == 'C' && st.country_code[1] == 'N',
	       "ignores invalid X0 country code");

	/* --- Case A: Master role (height == 0) MUST advertise truthful 5 GHz channel --- */
	uint8_t frame[2048];
	int n_master = awdl_init_full_action_frame(frame, &st, &i802, AWDL_ACTION_MIF);
	expect(n_master > 64, "master MIF builds cleanly");

	uint16_t t4_len = 0, t18_len = 0, t12_len = 0;
	const uint8_t *t4_raw = find_tlv_hdr(frame, n_master, AWDL_SYNCHRONIZATON_PARAMETERS_TLV, &t4_len);
	const uint8_t *t18_raw = find_tlv_hdr(frame, n_master, AWDL_CHAN_SEQ_TLV, &t18_len);
	const uint8_t *t12_raw = find_tlv_hdr(frame, n_master, AWDL_DATA_PATH_STATE_TLV, &t12_len);
	expect(t4_raw != NULL && t4_len >= 69, "master TLV4 present");
	expect(t18_raw != NULL && t18_len >= 38, "master TLV18 present");
	expect(t12_raw != NULL && t12_len >= 15, "master TLV12 present");
	if (!t4_raw || !t18_raw || !t12_raw) {
		awdl_peers_free(st.peers.peers);
		return;
	}

	const struct awdl_sync_params_tlv *t4 = (const struct awdl_sync_params_tlv *) t4_raw;
	const struct awdl_chanseq *t18_cs = (const struct awdl_chanseq *) (t18_raw + sizeof(struct awdl_chanseq_tlv));
	const uint8_t *t18_slots = t18_raw + sizeof(struct awdl_chanseq_tlv) + sizeof(struct awdl_chanseq);
	uint8_t own_ch = awdl_chan_num(chan, AWDL_CHAN_ENC_OPCLASS);
	expect(t4->master_channel == own_ch, "master role does NOT lie about master_channel=6");
	uint16_t rem = le16toh(t4->remaining_aw_length);
	expect(rem >= 1 && rem <= 16, "remaining_aw_length is always in 1..16");
	expect(t18_cs->encoding == AWDL_CHAN_ENC_OPCLASS && t18_slots[8 * 2] == own_ch,
	       "master TLV18 slot 8 keeps own 5GHz channel");

	/* --- Case B: Slave role (height > 0) uses Apple-compatible 5 GHz format --- */
	st.election.height = 1;
	st.election.master_addr = master;
	st.election.sync_addr = master;

	int n_slave = awdl_init_full_action_frame(frame, &st, &i802, AWDL_ACTION_MIF);
	expect(n_slave > 64, "slave MIF builds cleanly");

	t4_raw = find_tlv_hdr(frame, n_slave, AWDL_SYNCHRONIZATON_PARAMETERS_TLV, &t4_len);
	t18_raw = find_tlv_hdr(frame, n_slave, AWDL_CHAN_SEQ_TLV, &t18_len);
	t12_raw = find_tlv_hdr(frame, n_slave, AWDL_DATA_PATH_STATE_TLV, &t12_len);
	expect(t4_raw != NULL && t4_len >= 69, "slave TLV4 present");
	expect(t18_raw != NULL && t18_len >= 38, "slave TLV18 present");
	expect(t12_raw != NULL && t12_len >= 15, "slave TLV12 present");
	if (!t4_raw || !t18_raw || !t12_raw) {
		awdl_peers_free(st.peers.peers);
		return;
	}

	/* Verify single timestamp snapshot: phy_tx == target_tx */
	uint16_t rt_len = rd16(frame + 2);
	const struct awdl_action *af = (const struct awdl_action *) (frame + rt_len + sizeof(struct ieee80211_hdr));
	expect(af->phy_tx == af->target_tx, "phy_tx equals target_tx snapshot");

	t4 = (const struct awdl_sync_params_tlv *) t4_raw;
	const struct awdl_chanseq *t4_cs = (const struct awdl_chanseq *) (t4_raw + sizeof(struct awdl_sync_params_tlv));
	const uint8_t *t4_slots = t4_raw + sizeof(struct awdl_sync_params_tlv) + sizeof(struct awdl_chanseq);
	t18_cs = (const struct awdl_chanseq *) (t18_raw + sizeof(struct awdl_chanseq_tlv));
	t18_slots = t18_raw + sizeof(struct awdl_chanseq_tlv) + sizeof(struct awdl_chanseq);
	const struct awdl_data_path_state_tlv *t12 = (const struct awdl_data_path_state_tlv *) t12_raw;

	expect(le16toh(t4->flags) == 0x1000u, "slave TLV4 flags == 0x1000");
	expect(t4->master_channel == 6u, "slave TLV4 master_channel == 6");
	expect(le16toh(t4->ap_alignment) == 0u, "slave TLV4 ap_alignment == 0");
	rem = le16toh(t4->remaining_aw_length);
	expect(rem >= 1 && rem <= 16, "slave TLV4 remaining_aw_length in 1..16");
	expect(t4_cs->encoding == AWDL_CHAN_ENC_LEGACY, "slave TLV4 uses legacy chanseq encoding");
	expect(t4_slots[0 * 2] == 0x1du && t4_slots[0 * 2 + 1] == expected_legacy_ch,
	       "slave TLV4 slot 0 uses Apple 0x1d legacy 5GHz center channel");
	expect(t4_slots[8 * 2] == 0x2bu && t4_slots[8 * 2 + 1] == 0x06u,
	       "slave TLV4 slot 8 advertises ch 6 (0x2b 0x06)");

	/* TLV18 opclass chanseq: slot 8 == ch 6 (0x06 0x51), others == own 5GHz */
	expect(t18_cs->encoding == AWDL_CHAN_ENC_OPCLASS, "slave TLV18 uses opclass encoding");
	expect(t18_slots[0 * 2] == own_ch && t18_slots[0 * 2 + 1] == 0x80u,
	       "slave TLV18 slot 0 keeps own 5GHz opclass");
	expect(t18_slots[8 * 2] == 6u && t18_slots[8 * 2 + 1] == 0x51u,
	       "slave TLV18 slot 8 advertises CHAN_OPCLASS_6");

	/* Local in-memory schedule MUST remain 100% 5 GHz (never tune radio to 2.4 GHz!) */
	expect(awdl_chan_num(st.channel.sequence[8], st.channel.enc) == own_ch,
	       "local channel.sequence[8] stays on 5 GHz (BT coexistence preserved)");

	/* TLV12: inherited country code + social_channels 0x0007 */
	expect(t12->country_code[0] == 'C' && t12->country_code[1] == 'N' && t12->country_code[2] == 0,
	       "slave TLV12 carries inherited country code CN");
	expect(le16toh(t12->social_channels) == 0x0007u, "slave TLV12 declares social_channels 0x0007");

	/* --- Case C: Post-rotation Slave PSF discovery burst uses valid Apple 5 GHz TLV4/TLV12 --- */
	struct ether_addr rotated_mac = {{0x9e, 0xcd, 0x64, 0x22, 0xc2, 0xe5}};
	st.self_address = rotated_mac;
	st.election.self_addr = rotated_mac;
	int n_psf = awdl_init_full_action_frame(frame, &st, &i802, AWDL_ACTION_PSF);
	expect(n_psf > 64, "slave post-rotation PSF builds cleanly");
	uint16_t psf_rt = rd16(frame + 2);
	const struct awdl_action *psf_af = (const struct awdl_action *) (frame + psf_rt + sizeof(struct ieee80211_hdr));
	expect(psf_af->subtype == AWDL_ACTION_PSF, "post-rotation discovery frame subtype is PSF");
	const uint8_t *pt4_raw = find_tlv_hdr(frame, n_psf, AWDL_SYNCHRONIZATON_PARAMETERS_TLV, &t4_len);
	const uint8_t *pt12_raw = find_tlv_hdr(frame, n_psf, AWDL_DATA_PATH_STATE_TLV, &t12_len);
	uint16_t pt7_len = 0;
	const uint8_t *pt7_raw = find_tlv_hdr(frame, n_psf, AWDL_ENHANCED_DATA_RATE_CAPABILITIES_TLV, &pt7_len);
	expect(pt4_raw != NULL && pt12_raw != NULL, "slave PSF carries TLV4 and TLV12");
	expect(pt7_raw != NULL && pt7_len == 8, "slave PSF carries HT Capabilities TLV 7");
	if (pt4_raw && pt12_raw) {
		const struct awdl_sync_params_tlv *pt4 = (const struct awdl_sync_params_tlv *) pt4_raw;
		const struct awdl_data_path_state_tlv *pt12 = (const struct awdl_data_path_state_tlv *) pt12_raw;
		expect(le16toh(pt4->flags) == 0x1000u && pt4->master_channel == 6u,
		       "slave PSF keeps Apple-compatible TLV4 flags and master_channel=6");
		uint16_t prem = le16toh(pt4->remaining_aw_length);
		expect(prem >= 1 && prem <= 16, "slave PSF remaining_aw_length in 1..16");
		expect(memcmp(&pt12->awdl_addr, &rotated_mac, sizeof(rotated_mac)) == 0,
		       "slave PSF TLV12 advertises rotated MAC");
		expect(pt12->country_code[0] == 'C' && pt12->country_code[1] == 'N' &&
		       le16toh(pt12->social_channels) == 0x0007u,
		       "slave PSF TLV12 preserves country code and social_channels=0x0007");
	}

	awdl_peers_free(st.peers.peers);
}

int main(void) {
	/* 1. Rounded TU conversion & underflow guard */
	struct awdl_sync_state sync;
	awdl_sync_state_init(&sync, 1000000ULL);
	/* 8.6 TU (8806 us) rounds to 9 TU -> next_aw = 64 - 9 = 55 */
	expect(awdl_sync_next_aw_tu(1000000ULL + 8806ULL, &sync) == 55u,
	       "rounded TU conversion rounds 8.6 TU to 9 TU");
	/* Underflow guard: now < last_update clamps delta to 0 -> next_aw = 64 */
	expect(awdl_sync_next_aw_tu(999000ULL, &sync) == 64u,
	       "sync underflow guard handles now < last_update safely");
	expect(awdl_sync_current_aw(999000ULL, &sync) == 0u,
	       "current_aw underflow guard handles now < last_update safely");

	/* 2. Verify both 5 GHz social channels (ch 149 -> 0x97, ch 44 -> 0x2e) */
	check_slave_channel(CHAN_OPCLASS_149, 151u);
	check_slave_channel(CHAN_OPCLASS_44, 46u);

	return failures ? 1 : 0;
}
