// SPDX-License-Identifier: GPL-2.0-only
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <timeapi.h>

#include "awdl_policy.h"
#include "awdl_schedule.h"
#include "pipe_server.h"
#include "radio_link.h"
#include "rtw8922a.h"
#include "rtw89_awdl_ba.h"
#include "rtw89_radiotap.h"
#include "rx_ba_reorder.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <deque>
#include <filesystem>
#include <limits>
#include <mutex>
#include <span>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

namespace {

std::atomic<bool> g_stop{false};

bool service_stdin_available() {
    const HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
    return input != nullptr && input != INVALID_HANDLE_VALUE &&
           GetFileType(input) == FILE_TYPE_PIPE;
}

void read_service_stdin() {
    const HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
    std::string pending;
    std::array<char, 256> bytes{};
    while (!g_stop.load()) {
        DWORD available = 0;
        if (!PeekNamedPipe(input, nullptr, 0, nullptr, &available, nullptr)) break;
        if (available == 0) {
            Sleep(10);
            continue;
        }

        const DWORD requested = (std::min)(available, static_cast<DWORD>(bytes.size()));
        DWORD got = 0;
        if (!ReadFile(input, bytes.data(), requested, &got, nullptr) || got == 0) break;
        pending.append(bytes.data(), got);
        for (;;) {
            const size_t end = pending.find('\n');
            if (end == std::string::npos) break;
            std::string line = pending.substr(0, end);
            pending.erase(0, end + 1);
            if (!line.empty() && line.back() == '\r') line.pop_back();
            if (line == "quit") {
                g_stop.store(true);
                return;
            }
        }
    }
    // A service may close the redirected pipe immediately after writing a
    // command without a trailing newline.
    if (!pending.empty() && pending.back() == '\r') pending.pop_back();
    if (pending == "quit") g_stop.store(true);
}

BOOL WINAPI console_ctrl_handler(DWORD ctrl_type) {
    switch (ctrl_type) {
    case CTRL_C_EVENT:
    case CTRL_BREAK_EVENT:
    case CTRL_CLOSE_EVENT:
    case CTRL_LOGOFF_EVENT:
    case CTRL_SHUTDOWN_EVENT:
        g_stop.store(true);
        return TRUE;
    default:
        return FALSE;
    }
}

void log_line(const std::string& msg) {
    std::printf("radio: %s\n", msg.c_str());
    std::fflush(stdout);
}

int decimal_arg(const char* text) {
    if (!text || !*text) return -1;
    int value = 0;
    for (const char* p = text; *p; ++p) {
        if (*p < '0' || *p > '9') return -1;
        const int digit = *p - '0';
        if (value > ((std::numeric_limits<int>::max)() - digit) / 10) return -1;
        value = value * 10 + digit;
    }
    return value;
}

std::filesystem::path exe_directory() {
    wchar_t path[MAX_PATH]{};
    const DWORD len = GetModuleFileNameW(nullptr, path, MAX_PATH);
    if (len == 0 || len >= MAX_PATH) return L".";
    return std::filesystem::path(path).parent_path();
}

std::filesystem::path resolve_firmware_dir(const std::filesystem::path& explicit_dir) {
    if (!explicit_dir.empty()) return explicit_dir;
    const auto beside_exe = exe_directory() / L"firmware";
    std::error_code ec;
    if (std::filesystem::exists(beside_exe / L"rtw8922a_fw-4.bin", ec) ||
        std::filesystem::exists(beside_exe / L"rtw8922a_fw.bin", ec)) {
        return beside_exe;
    }
    return L"third_party/linux-firmware-rtw8922a";
}

uint64_t now_us() {
    static const auto start = std::chrono::steady_clock::now();
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(
            std::chrono::steady_clock::now() - start)
            .count());
}

struct PendingCmd {
    uint16_t type = 0;
    std::vector<uint8_t> payload;
    uint64_t at_us = 0;
};

constexpr size_t kMaxQueuedTx = 1024;

struct PeerSequenceObservation {
    rtw89::MacAddress source;
    std::array<uint8_t, 16> slots;

    bool operator==(const PeerSequenceObservation&) const = default;
};

struct PendingRxBaAction {
    enum class Kind { Addba, Delba } kind = Kind::Addba;
    awdl::AddbaRequest addba{};
    rtw89::MacAddress peer{};
    uint8_t tid = 0;
};

struct RxBaSession {
    bool active = false;
    rtw89::MacAddress peer{};
    uint8_t token = 0;
    uint16_t ssn = 0;
    uint16_t window = 0;
    bool amsdu = false;
};

int default_width_for_channel(int ch) {
    if (ch <= 14) return 20;
    return 80;
}

std::string mac_string(const rtw89::MacAddress& mac) {
    return rtw89::format_mac_address(mac);
}

} // namespace

int main(int argc, char** argv) {
    if (argc < 2) {
        std::fputs("usage: windrop-radio-rtw89 <channel> [--width 20|40|80] [--country XX] "
                   "[--fw-dir DIR] [--aggregate] [--no-tx-amsdu] [--no-rx-block-ack]\n",
                   stderr);
        return 2;
    }

    const int initial_ch = decimal_arg(argv[1]);
    if (initial_ch <= 0 || initial_ch > 165) {
        std::fputs("windrop-radio-rtw89: invalid initial channel\n", stderr);
        return 2;
    }

    int width = default_width_for_channel(initial_ch);
    int width_5ghz = 80;
    std::string country;
    bool aggregate = true;
    bool tx_amsdu = true;
    bool rx_block_ack = true;
    std::filesystem::path fw_dir_arg;
    for (int i = 2; i < argc; ++i) {
        const std::string_view arg(argv[i]);
        if (arg == "--width" && i + 1 < argc) {
            width = decimal_arg(argv[++i]);
            if (width != 20 && width != 40 && width != 80) {
                std::fputs("windrop-radio-rtw89: invalid --width\n", stderr);
                return 2;
            }
            width_5ghz = width;
        } else if (arg == "--country" && i + 1 < argc) {
            country = argv[++i];
            if (!rtw89::mac::valid_country_code(country)) {
                std::fputs("windrop-radio-rtw89: invalid --country\n", stderr);
                return 2;
            }
            for (char& c : country)
                if (c >= 'a' && c <= 'z') c = static_cast<char>(c - 'a' + 'A');
        } else if (arg == "--aggregate") {
            aggregate = true;
        } else if (arg == "--no-tx-amsdu") {
            tx_amsdu = false;
        } else if (arg == "--no-rx-block-ack") {
            rx_block_ack = false;
        } else if (arg == "--fw-dir" && i + 1 < argc) {
            fw_dir_arg = argv[++i];
        } else {
            std::fprintf(stderr, "windrop-radio-rtw89: unknown option %s\n", argv[i]);
            return 2;
        }
    }

    const auto band = initial_ch <= 13 ? rtw89::Band::Ghz2 : rtw89::Band::Ghz5;
    const auto init_chan = rtw89::make_channel(band, initial_ch, 0, width);
    if (!init_chan) {
        std::fputs("windrop-radio-rtw89: unsupported channel and width\n", stderr);
        return 2;
    }

    SetConsoleCtrlHandler(console_ctrl_handler, TRUE);
    const bool hires = timeBeginPeriod(1) == TIMERR_NOERROR;

    Rtw8922a device([](const std::string& s) { log_line(s); });
    std::thread service_reader;
    if (service_stdin_available()) service_reader = std::thread(read_service_stdin);
    auto shutdown = [&](bool failed) {
        g_stop.store(true);
        if (service_reader.joinable()) service_reader.join();
        std::string close_error;
        if (!device.close(close_error)) {
            log_line("cleanup failed: " + close_error);
            failed = true;
        }
        if (hires) timeEndPeriod(1);
        return failed ? 1 : 0;
    };

    const auto fw_dir = resolve_firmware_dir(fw_dir_arg);
    std::string err;
    if (!device.attach(err) ||
        !device.power_on_and_efuse(err) ||
        !device.init_dma(err) ||
        !device.load_firmware(fw_dir, err) ||
        !device.start_mac_phy(err) ||
        !device.set_regulatory_domain(rtw89::mac::regulatory_domain_for_country(country), err) ||
        !device.set_channel(init_chan->band, init_chan->primary, init_chan->center,
                            init_chan->width_mhz, err) ||
        !device.set_monitor_rx(true, err)) {
        log_line("bring-up failed: " + err);
        return shutdown(true);
    }

    // A service may request stop while the card is still being brought up,
    // before the named-pipe reader exists.
    if (g_stop.load()) return shutdown(false);

    if (!country.empty()) {
        log_line("event: country " + country);
    }

    auto stopping = []() -> bool { return g_stop.load(); };
    PipeServer pipe(RADIO_LINK_PIPE_NAME, stopping, 1u << 19);
    if (!pipe.valid()) {
        log_line("bring-up failed: cannot create named pipe " RADIO_LINK_PIPE_NAME);
        return shutdown(true);
    }

    // Synchronize HELLO and reconnects with the main loop's data-plane access.
    std::mutex pipe_mu;
    uint64_t pipe_session = 0;
    bool hello_sent = false;
    std::deque<PendingCmd> cmds;

    uint8_t active_ch = static_cast<uint8_t>(initial_ch);
    uint8_t active_width = static_cast<uint8_t>(width);
    rtw89::MacAddress own_mac = device.mac_address();
    rtw89::MacAddress bssid_filter{};
    bool filter_active = false;

    log_line("event: channel " + std::to_string(active_ch) + " active");
    log_line("ready on channel " + std::to_string(active_ch) + ", waiting for a client");

    std::thread reader([&]() {
        while (!stopping()) {
            if (!pipe.wait_for_client()) continue;
            {
                std::lock_guard lk(pipe_mu);
                const radio_link_hello hello{RADIO_LINK_VERSION, active_ch, active_width,
                                             {pipe.shm_cap_flag(), 0}};
                if (!pipe.send(RADIO_LINK_HELLO, {reinterpret_cast<const uint8_t*>(&hello), sizeof(hello)})) {
                    pipe.drop_client();
                    continue;
                }
                ++pipe_session;
                hello_sent = true;
                log_line("client connected (" + std::string(pipe.shm_cap_flag() ? "shm=1" : "shm=0") + ")");
            }

            while (!stopping() && pipe.connected()) {
                radio_link_header hdr{};
                if (!pipe.read_exact(&hdr, sizeof(hdr))) break;
                if (hdr.length > RADIO_LINK_MAX_PAYLOAD) break;
                std::vector<uint8_t> payload(hdr.length);
                if (hdr.length && !pipe.read_exact(payload.data(), hdr.length)) break;
                std::lock_guard lk(pipe_mu);
                if (cmds.size() == 4096) break;
                cmds.push_back({hdr.type, std::move(payload), now_us()});
            }
            {
                std::lock_guard lk(pipe_mu);
                hello_sent = false;
                cmds.clear();
                pipe.drop_client();
                log_line("client gone");
            }
        }
    });

    awdl::PeerCountry peer_country;
    std::array<uint8_t, 16> peer_seq{};
    unsigned peer_5g = 0;
    std::array<PeerSequenceObservation, 16> peer_observations{};
    size_t peer_observations_logged = 0;

    uint64_t rx_total = 0;
    uint64_t rx_self = 0;
    uint64_t rx_awdl = 0;
    uint64_t rx_data = 0;
    uint64_t rx_awdl_data = 0;
    uint64_t rx_awdl_group = 0;
    uint64_t rx_awdl_to_us = 0;
    uint64_t rx_awdl_a1_match = 0;
    uint64_t rx_to_us = 0;
    uint64_t rx_a1_match = 0;
    uint64_t rx_crc = 0;
    uint64_t rx_icv = 0;
    uint64_t rx_converted = 0;
    uint64_t tx_sent = 0;
    uint64_t tx_data_sent = 0;
    uint64_t tx_stale = 0;
    uint64_t tx_invalid = 0;

    std::deque<PendingCmd> tx_q;
    std::deque<PendingCmd> local_q;
    std::vector<uint8_t> rx_batch;
    auto last_report = std::chrono::steady_clock::now();
    uint64_t last_bulk_report = 0;
    uint64_t session = 0;
    bool client_address_set = false;
    bool failed = false;
    std::optional<rtw89::AwdlBaTx> ba;
    mtk::RxBaReorder rx_reorder;
    std::array<RxBaSession, 8> rx_ba_sessions{};
    std::deque<PendingRxBaAction> rx_ba_actions;
    uint16_t rx_ba_mgmt_seq = 0;
    uint64_t rx_ba_frames = 0;
    uint16_t rx_ba_last_rate = rtw89::HwRateV1::Ofdm6;
    uint64_t last_rx_ba_report = 0;
    bool rx_ba_aggregate_logged = false;
    awdl_sched::PeerSchedule ba_schedule{};
    ba_schedule.assumeZero = true;
    std::optional<rtw89::MacAddress> ba_schedule_peer;
    uint32_t ba_payload_frames = 0;
    uint64_t ba_received = 0;
    bool ba_configured = false;
    std::vector<uint8_t> qos_frame;

    const auto reset_rx_ba = [&] {
        rx_reorder.clear();
        rx_ba_sessions = {};
        rx_ba_actions.clear();
        rx_ba_aggregate_logged = false;
    };

    while (!stopping()) {
        local_q.clear();
        bool session_changed = false;
        {
            std::lock_guard lk(pipe_mu);
            const uint64_t next_session = hello_sent ? pipe_session : 0;
            if (session != next_session) {
                session_changed = true;
                session = next_session;
                tx_q.clear();
                client_address_set = false;
                filter_active = false;
            }
            local_q.swap(cmds);
        }
        if (session_changed) {
            reset_rx_ba();
            ba.reset();
            ba_schedule.reset();
            ba_schedule_peer.reset();
            ba_payload_frames = 0;
            ba_configured = false;
            if (!device.end_all_ba(err)) {
                log_line("Block Ack teardown failed: " + err);
                failed = true;
                break;
            }
        }

        for (auto& c : local_q) {
            if (c.type == RADIO_LINK_TX) {
                if (tx_q.size() < kMaxQueuedTx) tx_q.push_back(std::move(c));
            } else if (c.type == RADIO_LINK_SET_CHANNEL && c.payload.size() == 1) {
                const int next_ch = c.payload[0];
                // A zero AWDL schedule entry is idle, so stay on the current channel.
                if (next_ch != 0 && next_ch != active_ch) {
                    const int next_w = next_ch <= 13 ? 20 : width_5ghz;
                    const auto next_b = next_ch <= 13 ? rtw89::Band::Ghz2 : rtw89::Band::Ghz5;
                    if (const auto ch_obj = rtw89::make_channel(next_b, next_ch, 0, next_w)) {
                        if (!device.set_channel(ch_obj->band, ch_obj->primary, ch_obj->center,
                                                ch_obj->width_mhz, err)) {
                            log_line("channel move to " + std::to_string(next_ch) + " failed: " + err);
                            failed = true;
                            break;
                        } else {
                            ba.reset();
                            ba_schedule.reset();
                            ba_schedule_peer.reset();
                            ba_payload_frames = 0;
                            ba_configured = false;
                            reset_rx_ba();
                            tx_q.clear();
                            std::lock_guard lk(pipe_mu);
                            active_ch = static_cast<uint8_t>(next_ch);
                            active_width = static_cast<uint8_t>(next_w);
                            log_line("event: channel " + std::to_string(active_ch) + " active");
                        }
                    } else {
                        log_line("unsupported channel " + std::to_string(next_ch));
                    }
                }
            } else if (c.type == RADIO_LINK_SET_ADDRESS && c.payload.size() == own_mac.size()) {
                rtw89::MacAddress mac;
                std::ranges::copy(c.payload, mac.begin());
                if (!device.set_mac_address(mac, err)) {
                    log_line("set_mac_address failed: " + err);
                    failed = true;
                    break;
                }
                own_mac = mac;
                ba.reset();
                ba_payload_frames = 0;
                ba_configured = false;
                reset_rx_ba();
                client_address_set = true;
                log_line("address set to " + mac_string(own_mac));
            } else if (c.type == RADIO_LINK_SET_BSSID_FILTER && c.payload.size() == bssid_filter.size()) {
                std::ranges::copy(c.payload, bssid_filter.begin());
                filter_active = std::any_of(bssid_filter.begin(), bssid_filter.end(),
                                            [](uint8_t b) { return b != 0; });
            }
        }
        if (failed) break;

        // awdld sends SET_ADDRESS over the pipe before it publishes TX in SHM.
        // Wait for the new MAC to take effect before sending that client's frames.
        if (client_address_set) {
            std::lock_guard lk(pipe_mu);
            if (hello_sent && session == pipe_session) {
                PendingCmd shm_tx{RADIO_LINK_TX, {}, now_us()};
                while (tx_q.size() < kMaxQueuedTx && pipe.pop_shm_tx(shm_tx.payload)) {
                    tx_q.push_back(std::move(shm_tx));
                    shm_tx.payload.clear();
                }
            }
        }

        const uint64_t now = now_us();
        const auto tuned = device.current_channel();
        if (ba) {
            const auto& stats = device.tx_stats();
            ba->note_frame_count(now, ba_payload_frames);
            const bool asking = ba->asking();
            const unsigned asks = ba->ask_count();
            ba->tick(now, tx_q.size(), !device.tx_idle());
            if (asking && ba->cooldown())
                log_line("TX Block Ack: no response after " + std::to_string(asks) + " requests");
            if (ba->setup_pending()) {
                if (device.begin_tx_ba(ba->peer(), ba->negotiated_window(), err)) {
                    ba->confirm_setup(now, stats.ampdu_submitted, stats.ampdu_acked);
                    ba_configured = true;
                    log_line("TX Block Ack negotiated, window " + std::to_string(ba->negotiated_window()) +
                             ", A-MSDU=" + std::to_string(ba->amsdu_active()));
                } else {
                    log_line("TX Block Ack peer setup failed: " + err);
                    ba->request_delba(now, true);
                    ba_configured = true; // Complete any partial firmware teardown.
                }
            }
            if (ba->tx_stalled(stats.ampdu_submitted, stats.ampdu_acked)) {
                log_line("TX Block Ack made no progress, returning to single frames");
                ba->request_delba(now, true);
            }
            if (ba_configured && !ba->active()) {
                if (!device.end_tx_ba(err)) {
                    log_line("TX Block Ack teardown failed: " + err);
                    failed = true;
                    break;
                }
                ba_configured = false;
            }
            std::array<uint8_t, rtw89::AwdlBaTx::kManagementFrameLength> action{};
            size_t len = 0;
            const bool peer_away = ba_schedule_peer == ba->peer() && ba_schedule.shouldPause(now);
            if (ba->delba_pending()) {
                if (!peer_away) len = ba->build_delba(action.data(), action.size());
            } else if (ba->ask_count() == 0 || !peer_away) {
                len = ba->build_addba_request(action, now);
            }
            if (len) {
                const auto result = device.transmit(std::span(action).first(len), rtw89::HwRateV1::Ofdm12,
                                                    0, false, err);
                if (result == Rtw8922a::TxResult::Failed) {
                    log_line("TX Block Ack action failed: " + err);
                    failed = true;
                    break;
                }
                if (ba->delba_pending()) ba->confirm_delba_submitted(result == Rtw8922a::TxResult::Submitted);
                else if (ba->ask_count() == 1 && result == Rtw8922a::TxResult::Submitted)
                    log_line("TX Block Ack requested");
            }
        }
        while (client_address_set && !tx_q.empty()) {
            const auto& c = tx_q.front();
            std::span<const uint8_t> frame;
            rtw89::radiotap::TxParams tx_params{};
            if (rtw89::radiotap::parse_tx_radiotap(c.payload, frame, tx_params) &&
                frame.size() >= 24 &&
                std::memcmp(frame.data() + 10, own_mac.data(), own_mac.size()) == 0 &&
                tuned && tx_params.matches_primary(tuned->bw, tuned->primary_subband_index)) {
                const bool is_data = (frame[0] & 0x0cu) == 0x08u;
                if (!is_data && now > c.at_us && now - c.at_us > 40000) {
                    ++tx_stale;
                    tx_q.pop_front();
                    continue;
                }
                const auto rt_len = static_cast<uint16_t>(c.payload.size() - frame.size());
                const bool ba_candidate = aggregate && tuned->width_mhz == 80 && frame.size() >= 1200 &&
                    frame[0] == 0x08 && (frame[1] & 3u) == 0 && !(frame[4] & 1u) && !tx_params.no_ack &&
                    tx_params.hw_rate == rtw89::HwRateV1::Ofdm12 &&
                    std::memcmp(frame.data() + 16, rtw89::kAwdlBssid.data(), rtw89::kAwdlBssid.size()) == 0;
                if (ba_candidate) {
                    rtw89::MacAddress peer{};
                    std::memcpy(peer.data(), frame.data() + 4, peer.size());
                    if (!ba) ba.emplace(own_mac, peer, rtw89::kAwdlBssid, tx_amsdu);
                    else if (ba->peer() != peer && !ba_configured && !ba->asking() &&
                             !ba->setup_pending() && !ba->delba_pending()) {
                        ba->set_peer(peer, now);
                        ba_payload_frames = 0;
                    }
                }
                const bool ba_peer = ba_candidate &&
                    std::memcmp(frame.data() + 4, ba->peer().data(), ba->peer().size()) == 0;
                if (ba_peer && ba->active() && ba_schedule_peer == ba->peer() &&
                    ba_schedule.shouldPause(now_us())) break;
                bool amsdu = false;
                if (ba_peer && ba->amsdu_active() && tx_q.size() >= 2) {
                    // Use only the next queued frame so pairing adds no wait or reordering.
                    std::span<const uint8_t> next_frame;
                    rtw89::radiotap::TxParams next_params{};
                    if (rtw89::radiotap::parse_tx_radiotap(tx_q[1].payload, next_frame, next_params) &&
                        next_frame.size() >= 1200 && !next_params.no_ack &&
                        next_params.hw_rate == tx_params.hw_rate && next_params.bw == tx_params.bw &&
                        next_params.gi_ltf == tx_params.gi_ltf &&
                        next_params.matches_primary(tuned->bw, tuned->primary_subband_index)) {
                        amsdu = ba->prepare_amsdu_data(frame, next_frame, qos_frame);
                    }
                }
                const bool qos = amsdu || (ba_peer && ba->prepare_qos_data(frame, qos_frame));
                const auto sent = device.transmit(qos ? std::span<const uint8_t>(qos_frame) : frame,
                                                  tx_params.hw_rate, tx_params.bw,
                                                  tx_params.no_ack, err, tx_params.gi_ltf, rt_len,
                                                  Rtw8922a::TxPublish::BatchData,
                                                  qos ? Rtw8922a::TxRatePolicy::AggregateBulk :
                                                        Rtw8922a::TxRatePolicy::AdaptiveBulk);
                if (qos) ba->confirm_qos_submission(sent == Rtw8922a::TxResult::Submitted, now);
                if (sent == Rtw8922a::TxResult::Busy) break;
                if (qos && sent == Rtw8922a::TxResult::InvalidFrame) {
                    log_line("TX Block Ack frame rejected, returning to single frames: " + err);
                    ba->request_delba(now, true);
                    break; // Retain the original frame for the single-frame path.
                }
                if (sent == Rtw8922a::TxResult::Failed) {
                    log_line("TX failed: " + err);
                    failed = true;
                    break;
                }
                if (sent == Rtw8922a::TxResult::Submitted) {
                    ++tx_sent;
                    if (is_data) ++tx_data_sent;
                    if (ba_peer) ba_payload_frames += amsdu ? 2u : 1u;
                    if (amsdu) tx_q.pop_front(); // One extra dequeue for the paired MSDU.
                }
                if (sent == Rtw8922a::TxResult::InvalidFrame) ++tx_invalid;
            } else {
                ++tx_invalid;
            }
            tx_q.pop_front();
        }
        if (failed) break;
        // Publish queued data before polling for completions, even when the ring filled.
        if (!device.flush_tx(err)) {
            log_line("TX flush failed: " + err);
            failed = true;
            break;
        }

        rx_batch.clear();
        uint64_t got = 0;
        bool country_confirmed = false;
        const bool ok = device.poll_raw(
            [&](std::span<const uint8_t> raw, const rtw89::RxDescInfo& desc) {
                ++got;
                if (desc.crc32_err) { ++rx_crc; return; }
                if (desc.icv_err) { ++rx_icv; return; }
                if (desc.hdr_cnv_size) { ++rx_converted; return; }
                const auto f = rtw89::radiotap::strip_fcs(raw, true);
                if (f.size() < 10) return;
                if (ba && ba->active() && f.size() >= 16 && f[0] == 0x94 &&
                    std::memcmp(f.data() + 4, own_mac.data(), own_mac.size()) == 0 &&
                    std::memcmp(f.data() + 10, ba->peer().data(), ba->peer().size()) == 0)
                    ++ba_received;

                ++rx_total;
                const bool addressed_to_us = f.size() >= 16 &&
                    std::memcmp(f.data() + 4, own_mac.data(), own_mac.size()) == 0;
                if (ba) {
                    const auto t = now_us();
                    if (ba->on_addba_answer(f, t))
                        log_line(ba->setup_pending() ? "TX Block Ack accepted by peer" :
                                                         "TX Block Ack declined by peer");
                    ba->on_delba(f.data(), f.size(), t);
                }
                if (rx_block_ack && addressed_to_us) {
                    awdl::AddbaRequest request{};
                    if (awdl::parse_addba_request(f.data(), f.size(), own_mac.data(), &request)) {
                        if (rx_ba_actions.size() < 16) {
                            PendingRxBaAction action{};
                            action.kind = PendingRxBaAction::Kind::Addba;
                            action.addba = request;
                            std::ranges::copy(request.peer, action.peer.begin());
                            action.tid = request.tid;
                            rx_ba_actions.push_back(action);
                        }
                    } else if (f.size() >= 33 && f[0] == 0xd0 && f[24] == 3 && f[25] == 0 &&
                               ((f[27] | (f[28] << 8)) >> 2 & 0xfu) >= 8) {
                        // awdl::parse_addba_request intentionally rejects TIDs 8..15;
                        // retain enough fields to return the required decline status.
                        const uint16_t params = static_cast<uint16_t>(f[27] | (f[28] << 8));
                        const uint16_t seqctl = static_cast<uint16_t>(f[31] | (f[32] << 8));
                        request.tid = static_cast<uint8_t>((params >> 2) & 0xfu);
                        request.token = f[26];
                        request.immediate = (params & 2u) != 0;
                        request.amsdu = (params & 1u) != 0;
                        const uint16_t asked = static_cast<uint16_t>(params >> 6);
                        request.window = !asked || asked > awdl::kBaWindowMax ?
                            awdl::kBaWindowMax : asked;
                        request.ssn = static_cast<uint16_t>((seqctl >> 4) & 0xfffu);
                        std::memcpy(request.peer, f.data() + 10, 6);
                        std::memcpy(request.bssid, f.data() + 16, 6);
                        if (rx_ba_actions.size() < 16) {
                            PendingRxBaAction action{};
                            action.kind = PendingRxBaAction::Kind::Addba;
                            action.addba = request;
                            std::ranges::copy(request.peer, action.peer.begin());
                            action.tid = request.tid;
                            rx_ba_actions.push_back(action);
                        }
                    }

                    bool peer_was_sender = false;
                    uint8_t tid = 0;
                    if (awdl::parse_delba(f.data(), f.size(), own_mac.data(), &peer_was_sender, &tid) &&
                        peer_was_sender && rx_ba_actions.size() < 16) {
                        PendingRxBaAction action{};
                        action.kind = PendingRxBaAction::Kind::Delba;
                        std::memcpy(action.peer.data(), f.data() + 10, action.peer.size());
                        action.tid = tid;
                        rx_ba_actions.push_back(action);
                    }
                }

                // BAR is a control frame and wifi_addresses() intentionally rejects it.
                if (rx_block_ack && addressed_to_us && f.size() >= 20 && f[0] == 0x84u) {
                    rx_reorder.on_bar(f.data(), f.size(), now_us(),
                                      [&](const uint8_t* d, size_t n, uint8_t ch, int8_t dbm) {
                                          if (client_address_set)
                                              rtw89::radiotap::append_rx_wire(std::span<const uint8_t>(d, n), dbm, ch, rx_batch);
                                      });
                    return;
                }
                if (f.size() >= 16 && std::memcmp(f.data() + 10, own_mac.data(), own_mac.size()) == 0) {
                    ++rx_self;
                    return;
                }
                const auto addresses = rtw89::wifi_addresses(f);
                if (!addresses) return;
                const bool data = (f[0] & 0x0cu) == 0x08u;
                if (data) {
                    ++rx_data;
                    if (addresses->bssid == rtw89::kAwdlBssid) {
                        ++rx_awdl_data;
                        if (addresses->receiver[0] & 1u) ++rx_awdl_group;
                        if (addresses->receiver == own_mac) {
                            ++rx_awdl_to_us;
                            if (desc.addr1_match) ++rx_awdl_a1_match;
                        }
                    }
                    if (addresses->receiver == own_mac) {
                        ++rx_to_us;
                        if (desc.addr1_match) ++rx_a1_match;
                    }
                }
                if (filter_active && addresses->bssid != bssid_filter) return;
                const bool awdl_action = awdl::is_awdl_action(f.data(), f.size());
                if (aggregate) {
                    const auto heard = now_us();
                    const bool tracked = ba_schedule_peer == addresses->source;
                    const bool want = ba ? ba->peer() == addresses->source :
                                           tracked || !ba_schedule.fresh(heard);
                    if (want && awdl_action) {
                        awdl_sched::PeerSyncInfo sync{};
                        bool bad_sequence = false;
                        if (awdl_sched::peerSyncFromAction(f.data(), f.size(), &sync, &bad_sequence)) {
                            if (!tracked) {
                                ba_schedule.reset();
                                ba_schedule_peer = addresses->source;
                            }
                            ba_schedule.notePeerFrame(heard);
                            ba_schedule.note(sync, heard, active_ch);
                        } else if (tracked) {
                            if (bad_sequence) ba_schedule.invalidate();
                            else ba_schedule.notePeerFrame(heard);
                        }
                    } else if (tracked) {
                        ba_schedule.notePeerFrame(heard);
                    }
                }
                if (awdl_action) {
                    ++rx_awdl;
                    const auto vht = rtw89::awdl_vht_rx_capabilities(f);
                    const auto ht = rtw89::awdl_ht_rx_capabilities(f);
                    const uint8_t vht_streams = vht ? vht->rx_spatial_streams : 0;
                    const bool ht_rates = ht && (ht->rx_mcs & 0xb0u) == 0xb0u;
                    if ((vht_streams || ht_rates) &&
                        device.note_awdl_peer_rates(addresses->source, ht_rates, vht_streams,
                                                   ht ? ht->ampdu_density : 0)) {
                        log_line("AWDL peer RX capabilities: HT MCS 4/5/7 " + std::to_string(ht_rates) +
                                 ", VHT streams " + std::to_string(vht_streams));
                    }
                    PeerSequenceObservation observed{addresses->source, {}};
                    if (awdl::peer_sequence(f.data(), f.size(), observed.slots.data())) {
                        if (observed.slots != peer_seq) {
                            peer_seq = observed.slots;
                            const unsigned ch = awdl::peer_channel(peer_seq.data());
                            if (ch && ch != peer_5g) {
                                peer_5g = ch;
                                log_line("event: peer-channel " + std::to_string(ch));
                            }
                        }
                        const auto logged = std::span(peer_observations).first(peer_observations_logged);
                        if (peer_observations_logged < peer_observations.size() &&
                            std::ranges::find(logged, observed) == logged.end()) {
                            peer_observations[peer_observations_logged++] = observed;
                            std::string slots;
                            slots.reserve(47);
                            for (size_t i = 0; i < observed.slots.size(); ++i) {
                                if (i) slots += ',';
                                slots += std::to_string(observed.slots[i]);
                            }
                            const bool rssi_valid = desc.rssi > 1 && (desc.rssi >> 2) <= 110;
                            const std::string rssi = rssi_valid
                                ? std::to_string(static_cast<int>(desc.rssi >> 2) - 110)
                                : "unknown";
                            log_line("awdl-peer source=" + mac_string(observed.source) +
                                     " rx-channel=" + std::to_string(active_ch) +
                                     " slots=" + slots + " rssi=" + rssi +
                                     " hw-a1=" + std::to_string(desc.addr1_match ? 1 : 0) +
                                     " rate=" + rtw89::format_rx_rate(desc.data_rate));
                        }
                    }
                    char cc[3]{};
                    if (awdl::peer_country(f.data(), f.size(), cc) && peer_country.note(cc)) {
                        log_line("event: peer-country " + std::string(peer_country.confirmed));
                        country_confirmed = true;
                    }
                }
                if (!client_address_set) return;
                int dbm = -60;
                if (desc.rssi > 1 && (desc.rssi >> 2) <= 110) {
                    dbm = static_cast<int>(desc.rssi >> 2) - 110;
                }
                const bool qos_data = rx_block_ack && data &&
                    addresses->receiver == own_mac && (f[1] & 3u) == 0 &&
                    (f[0] & 0x8cu) == 0x88u && (f[0] & 0xfcu) != 0xc8u;
                if (qos_data && rx_reorder.process(
                        f.data(), f.size(), active_ch,
                        static_cast<int8_t>(std::clamp(dbm, -110, 0)), now_us(),
                        [&](const uint8_t* d, size_t n, uint8_t ch, int8_t rssi) {
                            rtw89::radiotap::append_rx_wire(std::span<const uint8_t>(d, n), rssi, ch, rx_batch);
                        })) {
                    ++rx_ba_frames;
                    rx_ba_last_rate = desc.data_rate;
                    if (desc.ampdu && !rx_ba_aggregate_logged) {
                        log_line("RX Block Ack aggregate: rate=" + rtw89::format_rx_rate(desc.data_rate));
                        rx_ba_aggregate_logged = true;
                    }
                    return;
                }
                // Owl decodes A-MSDUs and uses each subframe's source and destination.
                rtw89::radiotap::append_rx_wire(f, static_cast<int8_t>(std::clamp(dbm, -110, 0)),
                                               active_ch, rx_batch);
            },
            err);
        if (!ok) {
            log_line("poll_raw failed: " + err);
            failed = true;
            break;
        }
        if (rx_block_ack) {
            const auto emit_reordered = [&](const uint8_t* d, size_t n, uint8_t ch, int8_t dbm) {
                if (client_address_set)
                    rtw89::radiotap::append_rx_wire(std::span<const uint8_t>(d, n), dbm, ch, rx_batch);
            };
            constexpr bool kRxBaAmsduSupported = true; // OWL splits A-MSDU on this raw path.
            while (!rx_ba_actions.empty()) {
                PendingRxBaAction action = std::move(rx_ba_actions.front());
                rx_ba_actions.pop_front();
                if (action.kind == PendingRxBaAction::Kind::Delba) {
                    if (action.tid >= rx_ba_sessions.size()) continue;
                    auto& rx_session = rx_ba_sessions[action.tid];
                    if (!rx_session.active || rx_session.peer != action.peer) continue;
                    const auto peer = rx_session.peer;
                    if (!device.end_rx_ba(action.tid, err)) {
                        log_line("RX Block Ack DELBA failed TID " + std::to_string(action.tid) + ": " + err);
                        continue;
                    }
                    rx_reorder.on_delba(peer.data(), action.tid, emit_reordered);
                    rx_session = {};
                    continue;
                }

                const auto& request = action.addba;
                auto& rx_session = request.tid < rx_ba_sessions.size()
                    ? rx_ba_sessions[request.tid] : rx_ba_sessions[0];
                const bool duplicate = request.tid < rx_ba_sessions.size() && rx_session.active &&
                    rx_session.peer == action.peer && rx_session.token == request.token &&
                    rx_session.ssn == request.ssn && rx_session.window == request.window &&
                    rx_session.amsdu == request.amsdu;
                uint16_t status = 0;
                std::string reason;
                if (request.tid >= rx_ba_sessions.size()) {
                    status = awdl::kAddbaDeclined;
                    reason = "unsupported TID";
                } else if (!request.immediate) {
                    status = awdl::kAddbaDeclined;
                    reason = "non-immediate policy";
                } else if (!duplicate) {
                    if (rx_session.active && rx_session.peer != action.peer) {
                        status = awdl::kAddbaDeclined;
                        reason = "TID reserved by another peer";
                    } else if (rx_session.active) {
                        const auto old_peer = rx_session.peer;
                        if (!device.end_rx_ba(request.tid, err)) {
                            status = awdl::kAddbaDeclined;
                            reason = "old session teardown: " + err;
                        } else {
                            rx_reorder.on_delba(old_peer.data(), request.tid, emit_reordered);
                            rx_session = {};
                        }
                    }
                    if (!status && !device.begin_rx_ba(action.peer, request.tid, request.ssn,
                                                       request.window, err)) {
                        status = awdl::kAddbaDeclined;
                        reason = "hardware setup: " + err;
                        rx_session = {};
                    }
                    if (!status) {
                        rx_session.active = true;
                        rx_session.peer = action.peer;
                        rx_session.token = request.token;
                        rx_session.ssn = request.ssn;
                        rx_session.window = request.window;
                        rx_session.amsdu = request.amsdu;
                        rx_reorder.on_addba(request.peer, request.tid, request.ssn, request.window,
                                            now_us(), emit_reordered);
                    }
                }
                std::array<uint8_t, awdl::kAddbaResponseLength> response{};
                awdl::build_addba_response(response.data(), request, own_mac.data(),
                                            rx_ba_mgmt_seq++ & 0x0fffu,
                                            kRxBaAmsduSupported && status == 0, status);
                const auto sent = device.transmit(response, rtw89::HwRateV1::Ofdm12, 0, false, err);
                if (sent == Rtw8922a::TxResult::Failed) {
                    log_line("RX Block Ack response failed: " + err);
                    failed = true;
                    break;
                }
                if (sent != Rtw8922a::TxResult::Submitted) {
                    log_line(std::string("RX Block Ack response not submitted (") +
                             (sent == Rtw8922a::TxResult::Busy ? "busy" : "invalid") + ")");
                }
                if (!duplicate || status != 0) {
                    if (status == 0) {
                        log_line("RX Block Ack accepted peer=" + mac_string(action.peer) +
                                 " TID=" + std::to_string(request.tid) +
                                 " window=" + std::to_string(request.window) +
                                 " A-MSDU=" + std::to_string(request.amsdu ? 1 : 0));
                    } else {
                        log_line("RX Block Ack declined peer=" + mac_string(action.peer) +
                                 " TID=" + std::to_string(request.tid) + " (" + reason + ")");
                    }
                }
            }
            if (failed) break;
            rx_reorder.flush_expired(now_us(), emit_reordered);
        }
        // Wait until poll_raw releases the RX ring before a power refresh drains pending TX.
        if (country.empty() && country_confirmed &&
            !device.set_regulatory_domain(
                rtw89::mac::regulatory_domain_for_country(peer_country.confirmed), err)) {
            log_line("TX power refresh failed: " + err);
            failed = true;
            break;
        }
        if (!rx_batch.empty()) {
            std::lock_guard lk(pipe_mu);
            if (hello_sent && session == pipe_session) pipe.send_raw(rx_batch);
        }

        const auto tp = std::chrono::steady_clock::now();
        if (tp - last_report >= std::chrono::seconds(5)) {
            const auto& st = device.tx_stats();
            std::printf("radio: rx: %llu frames (%llu self, %llu AWDL action, %llu data, "
                        "%llu AWDL data [%llu group, %llu to us, %llu AWDL hardware A1 matches]), "
                        "%llu addressed to us (%llu hardware A1 matches) "
                        "(tx %llu [%llu CH0 data], ok %llu [%llu ACK requested, %llu no ACK], retry_fail %llu, "
                        "drop %llu, invalid %llu, unexpected RPQ %llu, firmware halts %llu) "
                        "RX discarded [CRC %llu, ICV %llu, header conversion %llu] "
                        "producer-index writes %llu\n",
                        static_cast<unsigned long long>(rx_total),
                        static_cast<unsigned long long>(rx_self),
                        static_cast<unsigned long long>(rx_awdl),
                        static_cast<unsigned long long>(rx_data),
                        static_cast<unsigned long long>(rx_awdl_data),
                        static_cast<unsigned long long>(rx_awdl_group),
                        static_cast<unsigned long long>(rx_awdl_to_us),
                        static_cast<unsigned long long>(rx_awdl_a1_match),
                        static_cast<unsigned long long>(rx_to_us),
                        static_cast<unsigned long long>(rx_a1_match),
                        static_cast<unsigned long long>(tx_sent),
                        static_cast<unsigned long long>(tx_data_sent),
                        static_cast<unsigned long long>(st.ok),
                        static_cast<unsigned long long>(st.ack_requested_ok),
                        static_cast<unsigned long long>(st.no_ack_ok),
                        static_cast<unsigned long long>(st.retry_fail),
                        static_cast<unsigned long long>(st.lifetime_drop + st.macid_drop + st.other_fail + tx_stale),
                        static_cast<unsigned long long>(tx_invalid),
                        static_cast<unsigned long long>(st.unexpected_rpp),
                        static_cast<unsigned long long>(device.firmware_halt_reports()),
                        static_cast<unsigned long long>(rx_crc),
                        static_cast<unsigned long long>(rx_icv),
                        static_cast<unsigned long long>(rx_converted),
                        static_cast<unsigned long long>(st.producer_index_writes));
            if (st.bulk_submitted != last_bulk_report) {
                std::printf("radio: bulk TX rate %s (frames %llu, above 12 Mb/s %llu, "
                            "retry failures %llu, upshifts %llu, fallbacks %llu, VHT80 %llu/%llu acked, "
                            "A-MPDU %llu/%llu acked, Block Ack frames %llu, A-MSDU %llu/%llu acked)\n",
                            rtw89::format_rx_rate(st.bulk_current_rate).c_str(),
                            static_cast<unsigned long long>(st.bulk_submitted),
                            static_cast<unsigned long long>(st.bulk_elevated_submitted),
                            static_cast<unsigned long long>(st.bulk_retry_fail),
                            static_cast<unsigned long long>(st.bulk_rate_upshifts),
                            static_cast<unsigned long long>(st.bulk_rate_fallbacks),
                            static_cast<unsigned long long>(st.bulk_vht_acked),
                            static_cast<unsigned long long>(st.bulk_vht_submitted),
                            static_cast<unsigned long long>(st.ampdu_acked),
                            static_cast<unsigned long long>(st.ampdu_submitted),
                            static_cast<unsigned long long>(ba_received),
                            static_cast<unsigned long long>(st.amsdu_acked),
                            static_cast<unsigned long long>(st.amsdu_submitted));
                last_bulk_report = st.bulk_submitted;
            }
            if (rx_ba_frames != last_rx_ba_report) {
                std::printf("radio: RX Block Ack frames %llu, rate %s\n",
                            static_cast<unsigned long long>(rx_ba_frames),
                            rtw89::format_rx_rate(rx_ba_last_rate).c_str());
                last_rx_ba_report = rx_ba_frames;
            }
            std::fflush(stdout);
            last_report = tp;
        }

        if (got == 0) {
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
        }
    }

    g_stop.store(true);
    if (reader.joinable()) reader.join();
    return shutdown(failed);
}
