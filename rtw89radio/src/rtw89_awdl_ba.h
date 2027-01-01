// SPDX-License-Identifier: GPL-2.0 OR BSD-3-Clause
/*
 * Small host-side TX Block Ack state machine for the RTL8922AE AWDL path.
 *
 * This deliberately owns only negotiation and sequence-number bookkeeping.
 * The caller owns the device station/queue setup, sends the returned
 * management frames, and confirms submissions.  The frame formats and the
 * retry/timeout constants are shared with the Intel path in awdl_policy.h.
 */
#pragma once

#include "awdl_policy.h"
#include "rtw89_rx.h"

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <span>
#include <vector>

namespace rtw89 {

/* One AWDL peer, TID 0 only.  A session is intentionally never implicit:
 * Accepted means that the peer answered ADDBA, SetupPending means the parent
 * still has to install its firmware station/queue, and Active is entered only
 * after confirm_setup(). */
enum class AwdlBaTxState : uint8_t {
    Idle,
    Asking,
    SetupPending,
    Active,
    Cooldown,
};

class AwdlBaTx {
public:
    using Address = MacAddress;
    static constexpr uint8_t kTid = 0;
    static constexpr size_t kManagementFrameLength = awdl::kAddbaResponseLength;

    explicit AwdlBaTx(const Address& own, const Address& peer,
                      const Address& bssid = kAwdlBssid, bool tx_amsdu = false)
        : own_(own), peer_(peer), bssid_(bssid), tx_amsdu_(tx_amsdu) {}

    AwdlBaTxState state() const { return state_; }
    bool asking() const { return state_ == AwdlBaTxState::Asking; }
    bool setup_pending() const { return state_ == AwdlBaTxState::SetupPending; }
    bool active() const { return state_ == AwdlBaTxState::Active; }
    bool cooldown() const { return state_ == AwdlBaTxState::Cooldown; }
    bool amsdu_active() const { return active() && amsdu_granted_; }
    bool bulk() const { return bulk_.bulk; }
    bool delba_pending() const { return delba_pending_; }
    bool qos_pending() const { return qos_pending_; }
    uint16_t negotiated_window() const { return window_; }
    uint16_t next_sequence() const { return tx_seq_; }
    uint16_t start_sequence() const { return start_seq_; }
    uint8_t token() const { return token_; }
    unsigned ask_count() const { return asks_; }
    uint64_t cooldown_until() const { return cooldown_until_us_; }
    const Address& own() const { return own_; }
    const Address& peer() const { return peer_; }
    const Address& bssid() const { return bssid_; }
    const awdl::BaTxBulk& bulk_detector() const { return bulk_; }

    /* Change of peer/BSSID is churn, not a new negotiation.  It clears any
     * pending QoS frame and starts fresh sequence/negotiation state. */
    void set_peer(const Address& peer, uint64_t now_us = 0) {
        if (peer == peer_) return;
        own_peer_reset(now_us);
        peer_ = peer;
    }

    void set_addresses(const Address& own, const Address& peer, const Address& bssid,
                       uint64_t now_us = 0) {
        if (own == own_ && peer == peer_ && bssid == bssid_) return;
        own_peer_reset(now_us);
        own_ = own;
        peer_ = peer;
        bssid_ = bssid;
    }

    /*
     * Feed the live payload-sized unicast frame count.  BaTxBulk supplies the
     * upstream 4/6-frame entry thresholds and quiet checks.  The return value
     * is true only when this call starts a negotiation (or, after cooldown,
     * starts a fresh one); ordinary plain sends need no special handling.
     */
    bool note_frame_count(uint64_t now_us, uint32_t frames, bool fast_entry = false) {
        const bool changed = bulk_.note(now_us, frames, fast_entry);
        if (bulk_.bulk) last_bulk_us_ = now_us;
        if (!bulk_.bulk || delba_pending_ || state_ == AwdlBaTxState::Asking ||
            state_ == AwdlBaTxState::SetupPending || state_ == AwdlBaTxState::Active)
            return false;
        if (state_ == AwdlBaTxState::Cooldown && now_us < cooldown_until_us_) return false;
        begin_asking(now_us);
        return changed || state_ == AwdlBaTxState::Asking;
    }

    /* True when the next ADDBA request may be emitted.  tick() should still be
     * called periodically to expire a request series when no frame is due. */
    bool addba_due(uint64_t now_us) {
        if (state_ != AwdlBaTxState::Asking) return false;
        if (asking_expired(now_us)) {
            enter_cooldown(now_us);
            return false;
        }
        return !asked_once_ ||
               (now_us >= last_ask_us_ && now_us - last_ask_us_ >= awdl::kBaTxAskIntervalUS);
    }

    /* Build the next request, or return zero if it is not due.  Every retry
     * reuses the same token for this request series; start_seq_ intentionally
     * does not change until the answer is accepted. */
    size_t build_addba_request(uint8_t* out, size_t capacity, uint64_t now_us) {
        if (!out || capacity < kManagementFrameLength || !addba_due(now_us)) return 0;
        if (!asked_once_) {
            ask_started_us_ = now_us;
            start_seq_ = tx_seq_;
            token_ = next_token();
        }
        last_ask_us_ = now_us;
        asked_once_ = true;
        ++asks_;
        return awdl::build_addba_request(out, peer_.data(), own_.data(), bssid_.data(), token_, kTid,
                                         awdl::kBaWindowMax, start_seq_, mgmt_seq_++ & 0x0fffu,
                                         tx_amsdu_ && !amsdu_declined_);
    }

    size_t build_addba_request(std::array<uint8_t, kManagementFrameLength>& out, uint64_t now_us) {
        return build_addba_request(out.data(), out.size(), now_us);
    }

    /*
     * Consume a raw ADDBA response.  Unrelated frames and stale-token
     * responses return false and do not affect state.  A matching but refused
     * or malformed negotiation is consumed and enters cooldown, preventing a
     * retry loop.  A successful response waits for confirm_setup().
     */
    bool on_addba_answer(const uint8_t* frame, size_t length, uint64_t now_us) {
        if (state_ != AwdlBaTxState::Asking || !frame || length < kManagementFrameLength ||
            !addresses_match(frame))
            return false;
        awdl::AddbaAnswer answer{};
        if (!awdl::parse_addba_answer(frame, length, own_.data(), &answer)) return false;
        if (answer.token != token_) return false;
        if (answer.tid != kTid || answer.status != 0 || !answer.immediate) {
            // Give a peer that rejects the request a chance to negotiate ordinary Block Ack.
            if (answer.tid == kTid && answer.status != 0 && tx_amsdu_) amsdu_declined_ = true;
            enter_cooldown(now_us);
            return true;
        }
        window_ = answer.window ? (std::min)(answer.window, awdl::kBaWindowMax) : awdl::kBaWindowMax;
        amsdu_granted_ = tx_amsdu_ && !amsdu_declined_ && answer.amsdu;
        state_ = AwdlBaTxState::SetupPending;
        agreed_us_ = now_us;
        qos_pending_ = false;
        return true;
    }

    bool on_addba_answer(std::span<const uint8_t> frame, uint64_t now_us) {
        return on_addba_answer(frame.data(), frame.size(), now_us);
    }

    /* The parent calls this only after its firmware station and queue setup
     * succeeded.  The wire answer alone never enables QoS data. */
    bool confirm_setup(uint64_t now_us, uint64_t submitted = 0, uint64_t acked = 0) {
        if (state_ != AwdlBaTxState::SetupPending) return false;
        state_ = AwdlBaTxState::Active;
        agreed_us_ = now_us;
        last_activity_us_ = now_us;
        tx_seq_ = start_seq_;
        last_progress_submitted_ = submitted;
        last_acked_ = acked;
        return true;
    }

    // Count failed transmission attempts since the latest acknowledged
    // progress. Like the Intel path, allow two BA windows before falling back.
    bool tx_stalled(uint64_t submitted, uint64_t acked) {
        if (!active()) return false;
        if (acked != last_acked_) {
            last_acked_ = acked;
            last_progress_submitted_ = submitted;
        }
        return submitted - last_progress_submitted_ >= awdl::kBaTxNoBaFallbackFrames;
    }


    /* Hardware/device feedback can invalidate a station without a DELBA. */
    void on_device_feedback(uint64_t now_us, bool setup_or_queue_healthy) {
        if (setup_or_queue_healthy) return;
        enter_cooldown(now_us);
    }

    /* A parent may explicitly end a draining session and then transmit the
     * returned DELBA.  No device operation is performed here. */
    void request_delba(uint64_t now_us, bool backoff = false) {
        if (state_ == AwdlBaTxState::Active || state_ == AwdlBaTxState::SetupPending) {
            delba_pending_ = true;
            enter_cooldown(now_us, backoff);
        }
    }

    size_t build_delba(uint8_t* out, size_t capacity) const {
        if (!delba_pending_ || !out || capacity < awdl::kDelbaLength) return 0;
        return awdl::build_delba(out, peer_.data(), own_.data(), bssid_.data(), kTid, true,
                                 mgmt_seq_++ & 0x0fffu);
    }

    size_t build_delba(std::array<uint8_t, awdl::kDelbaLength>& out) const {
        return build_delba(out.data(), out.size());
    }

    /* Confirm the parent really submitted the DELBA.  Failure leaves it
     * pending so the parent can retry without changing state. */
    bool confirm_delba_submitted(bool submitted = true) {
        if (!delba_pending_) return false;
        if (submitted) delba_pending_ = false;
        return submitted;
    }

    /* A matching peer DELBA ends the session without sending a reply. */
    bool on_delba(const uint8_t* frame, size_t length, uint64_t now_us) {
        if (!frame || length < 28 || !addresses_match(frame)) return false;
        bool peer_was_sender = false;
        uint8_t tid = 0;
        if (state_ != AwdlBaTxState::Active && state_ != AwdlBaTxState::SetupPending) return false;
        if (!awdl::parse_delba(frame, length, own_.data(), &peer_was_sender, &tid) ||
            peer_was_sender || tid != kTid)
            return false;
        delba_pending_ = false;
        enter_cooldown(now_us, false);
        return true;
    }

    /*
     * Prepare QoS data with the shared byte helper.  The sequence is reserved
     * but not advanced until confirm_qos_submission(true).  This makes a
     * Busy/Failed parent submission retry the same sequence number.
     */
    bool prepare_qos_data(const uint8_t* plain, size_t length, std::vector<uint8_t>& out) {
        if (state_ != AwdlBaTxState::Active || qos_pending_ || !plain || length < 24 ||
            !plain_data_addresses_match(plain))
            return false;
        const size_t built = awdl::build_qos_data(plain, length, kTid, tx_seq_, out);
        if (!built) return false;
        qos_pending_ = true;
        pending_seq_ = tx_seq_;
        return true;
    }

    bool prepare_qos_data(std::span<const uint8_t> plain, std::vector<uint8_t>& out) {
        return prepare_qos_data(plain.data(), plain.size(), out);
    }

    /*
     * Pack two raw AWDL data MPDUs into one QoS A-MSDU.  Only a peer that
     * explicitly echoed the requested A-MSDU bit in its ADDBA response may
     * reach this path.  The sequence is reserved exactly like QoS data and is
     * advanced only by confirm_qos_submission(true).
     */
    bool prepare_amsdu_data(const uint8_t* first, size_t first_length,
                            const uint8_t* second, size_t second_length,
                            std::vector<uint8_t>& out) {
        if (!amsdu_active() || qos_pending_ ||
            !amsdu_plain_data_eligible(first, first_length) ||
            !amsdu_plain_data_eligible(second, second_length))
            return false;

        const size_t first_msdu_length = first_length - 24;
        const size_t second_msdu_length = second_length - 24;
        const size_t first_subframe_length = 14 + first_msdu_length;
        const size_t first_padding = (4 - first_subframe_length % 4) % 4;
        const size_t aggregate_length = 26 + first_subframe_length + first_padding +
                                        14 + second_msdu_length;
        if (aggregate_length > kTxAmsduMaxMpduBytes) return false;

        out.assign(first, first + 24);
        out[0] = 0x88; // QoS data, no DS.
        const uint16_t sc = static_cast<uint16_t>(tx_seq_ << 4);
        out[22] = static_cast<uint8_t>(sc);
        out[23] = static_cast<uint8_t>(sc >> 8);
        out.push_back(static_cast<uint8_t>(kQosAmsduPresent | kTid));
        out.push_back(0);
        append_amsdu_subframe(out, first, first_msdu_length);
        out.insert(out.end(), first_padding, 0);
        append_amsdu_subframe(out, second, second_msdu_length);
        qos_pending_ = true;
        pending_seq_ = tx_seq_;
        return true;
    }

    bool prepare_amsdu_data(std::span<const uint8_t> first,
                            std::span<const uint8_t> second,
                            std::vector<uint8_t>& out) {
        return prepare_amsdu_data(first.data(), first.size(), second.data(), second.size(), out);
    }

    bool confirm_qos_submission(bool submitted, uint64_t now_us = 0) {
        if (!qos_pending_) return false;
        if (submitted) {
            tx_seq_ = static_cast<uint16_t>((pending_seq_ + 1u) & 0x0fffu);
            last_activity_us_ = now_us;
        }
        qos_pending_ = false;
        return true;
    }

    /*
     * Expire negotiation, and end an agreed session after the upstream idle
     * interval.  waiting/queued are the parent's ordinary and firmware queue
     * counts.  last_aggregate_us may be supplied when firmware reports its
     * own aggregate timestamp; zero uses the helper's confirmed-submission
     * timestamp.
     */
    bool tick(uint64_t now_us, size_t waiting = 0, unsigned queued = 0,
              uint64_t last_aggregate_us = 0) {
        if (state_ == AwdlBaTxState::Asking || state_ == AwdlBaTxState::SetupPending) {
            if (asking_expired(now_us)) {
                enter_cooldown(now_us);
                return true;
            }
            return false;
        }
        if (state_ != AwdlBaTxState::Active) return false;
        const uint64_t last_agg = last_aggregate_us ? last_aggregate_us : last_activity_us_;
        if (awdl::ba_tx_session_idle(bulk_.bulk, waiting, queued, last_agg, agreed_us_, now_us)) {
            request_delba(now_us);
            return true;
        }
        return false;
    }

    /* Stop immediately on parent teardown.  A device failure does not need a
     * management reply, but request_delba() is available for normal draining. */
    void stop(uint64_t now_us) { enter_cooldown(now_us, false); }

private:
    static constexpr size_t kAmsduMaxMsduBytes = 2304;

    static bool address_at(const uint8_t* frame, size_t offset, const Address& address) {
        return std::memcmp(frame + offset, address.data(), address.size()) == 0;
    }

    bool addresses_match(const uint8_t* frame) const {
        return address_at(frame, 4, own_) && address_at(frame, 10, peer_);
    }

    bool plain_data_addresses_match(const uint8_t* frame) const {
        return frame[0] == 0x08 && address_at(frame, 4, peer_) && address_at(frame, 10, own_) &&
               address_at(frame, 16, bssid_);
    }

    bool amsdu_plain_data_eligible(const uint8_t* frame, size_t length) const {
        // More Data is also excluded: carrying it from one raw MPDU into a
        // packed MPDU would describe the wrong queue boundary to the peer.
        constexpr uint8_t kRejectedFrameFlags = 0x03u | 0x04u | 0x08u | 0x20u | 0x40u | 0x80u;
        constexpr size_t kAmsduLlcSnapBytes = 8;
        return frame && length >= 24 + kAmsduLlcSnapBytes && length - 24 <= kAmsduMaxMsduBytes &&
               plain_data_addresses_match(frame) && !(frame[1] & kRejectedFrameFlags) &&
               !(frame[22] & 0x0fu) && !(frame[4] & 1u);
    }

    static void append_amsdu_subframe(std::vector<uint8_t>& out, const uint8_t* frame,
                                      size_t msdu_length) {
        out.insert(out.end(), frame + 4, frame + 10); // DA
        out.insert(out.end(), frame + 10, frame + 16); // SA
        out.push_back(static_cast<uint8_t>(msdu_length >> 8));
        out.push_back(static_cast<uint8_t>(msdu_length));
        out.insert(out.end(), frame + 24, frame + 24 + msdu_length); // LLC/SNAP and payload
    }

    uint8_t next_token() {
        token_ = static_cast<uint8_t>(token_ + 1u);
        if (!token_) token_ = 1;
        return token_;
    }

    void begin_asking(uint64_t now_us) {
        if (state_ == AwdlBaTxState::Cooldown && now_us < cooldown_until_us_) return;
        state_ = AwdlBaTxState::Asking;
        ask_started_us_ = now_us;
        last_ask_us_ = 0;
        asks_ = 0;
        asked_once_ = false;
        start_seq_ = tx_seq_;
        window_ = awdl::kBaWindowMax;
        delba_pending_ = false;
        qos_pending_ = false;
        amsdu_granted_ = false;
    }

    bool asking_expired(uint64_t now_us) const {
        return asks_ >= awdl::kBaTxAskMax ||
               (asked_once_ && now_us >= ask_started_us_ &&
                now_us - ask_started_us_ >= awdl::kBaTxAskTimeoutUS);
    }

    void own_peer_reset(uint64_t now_us) {
        (void)now_us;
        state_ = AwdlBaTxState::Idle;
        bulk_ = {};
        asks_ = 0;
        asked_once_ = false;
        ask_started_us_ = last_ask_us_ = agreed_us_ = last_activity_us_ = last_bulk_us_ = 0;
        window_ = awdl::kBaWindowMax;
        delba_pending_ = false;
        qos_pending_ = false;
        amsdu_granted_ = false;
        amsdu_declined_ = false;
    }

    void enter_cooldown(uint64_t now_us, bool backoff = true) {
        state_ = AwdlBaTxState::Cooldown;
        cooldown_until_us_ = backoff ? now_us + awdl::kBaTxFailBackoffUS : now_us;
        asks_ = 0;
        asked_once_ = false;
        ask_started_us_ = last_ask_us_ = agreed_us_ = last_activity_us_ = 0;
        window_ = awdl::kBaWindowMax;
        qos_pending_ = false;
        amsdu_granted_ = false;
        /* Do not carry a previous bulk transition through the cooldown. */
        bulk_ = {};
    }

    Address own_{};
    Address peer_{};
    Address bssid_ = kAwdlBssid;
    AwdlBaTxState state_ = AwdlBaTxState::Idle;
    awdl::BaTxBulk bulk_{};
    uint16_t tx_seq_ = 0;
    uint16_t start_seq_ = 0;
    uint16_t pending_seq_ = 0;
    uint16_t window_ = awdl::kBaWindowMax;
    mutable uint16_t mgmt_seq_ = 0;
    uint8_t token_ = 0;
    unsigned asks_ = 0;
    bool asked_once_ = false;
    uint64_t ask_started_us_ = 0;
    uint64_t last_ask_us_ = 0;
    uint64_t agreed_us_ = 0;
    uint64_t last_activity_us_ = 0;
    uint64_t last_bulk_us_ = 0;
    uint64_t cooldown_until_us_ = 0;
    uint64_t last_progress_submitted_ = 0;
    uint64_t last_acked_ = 0;
    bool delba_pending_ = false;
    bool qos_pending_ = false;
    bool tx_amsdu_ = false;
    bool amsdu_declined_ = false;
    bool amsdu_granted_ = false;
};

} // namespace rtw89
