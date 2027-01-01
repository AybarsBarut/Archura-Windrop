// SPDX-License-Identifier: GPL-2.0-only
#include "rtw8922a.h"
#include "rtw89_loopback_frame.h"
#include "rtw89_mac_phy.h"
#include "rtw89_probe_frame.h"
#include "rtw89_radiotap.h"
#include <timeapi.h>

#include <array>
#include <algorithm>
#include <chrono>
#include <cstdio>
#include <fstream>
#include <iomanip>
#include <limits>
#include <sstream>
#include <string_view>
#include <thread>

namespace {

int decimal_arg(std::wstring_view text) {
    if (text.empty()) return -1;
    int value = 0;
    for (const auto ch : text) {
        if (ch < L'0' || ch > L'9') return -1;
        const auto digit = static_cast<int>(ch - L'0');
        if (value > ((std::numeric_limits<int>::max)() - digit) / 10) return -1;
        value = value * 10 + digit;
    }
    return value;
}

std::optional<rtw89::MacAddress> mac_arg(std::wstring_view text, bool locally_administered) {
    const auto hex_digit = [](wchar_t ch) {
        if (ch >= L'0' && ch <= L'9') return ch - L'0';
        if (ch >= L'a' && ch <= L'f') return ch - L'a' + 10;
        if (ch >= L'A' && ch <= L'F') return ch - L'A' + 10;
        return -1;
    };
    rtw89::MacAddress address{};
    if (text.size() != address.size() * 3 - 1) return std::nullopt;
    for (size_t i = 0; i < address.size(); ++i) {
        const auto hi = hex_digit(text[i * 3]);
        const auto lo = hex_digit(text[i * 3 + 1]);
        if (hi < 0 || lo < 0 || (i != 0 && text[i * 3 - 1] != L':')) return std::nullopt;
        address[i] = static_cast<uint8_t>((hi << 4) | lo);
    }
    if ((address.front() & 1u) || address == rtw89::MacAddress{} ||
        (locally_administered && !(address.front() & 2u))) return std::nullopt;
    return address;
}

std::optional<rtw89::MacAddress> bssid_arg(std::wstring_view text) {
    return mac_arg(text, false);
}

std::optional<std::string> ssid_arg(std::wstring_view text) {
    if (text.empty()) return std::string{};
    if (text.size() > 32) return std::nullopt;
    std::array<char, 32> bytes{};
    const auto length = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, text.data(),
                                           static_cast<int>(text.size()), bytes.data(),
                                           static_cast<int>(bytes.size()), nullptr, nullptr);
    if (!length) return std::nullopt;
    return std::string(bytes.data(), static_cast<size_t>(length));
}

std::optional<std::string> country_arg(std::wstring_view text) {
    if (text.size() != 2 || !std::ranges::all_of(text, [](wchar_t ch) {
            return static_cast<unsigned>(ch) <= 0x7fu;
        })) return std::nullopt;
    std::string country;
    country.reserve(text.size());
    for (const auto ch : text) country.push_back(static_cast<char>(ch));
    if (!rtw89::mac::valid_country_code(country)) return std::nullopt;
    return country;
}

std::string format_ssid(std::string_view ssid) {
    constexpr char hex[] = "0123456789abcdef";
    if (ssid.empty()) return "<hidden>";
    std::string escaped = "\"";
    for (const auto byte : ssid) {
        const auto ch = static_cast<unsigned char>(byte);
        if (ch >= 0x20 && ch <= 0x7e && ch != '"' && ch != '\\') {
            escaped += byte;
        } else {
            escaped += "\\x";
            escaped += hex[ch >> 4];
            escaped += hex[ch & 15];
        }
    }
    return escaped + '"';
}

bool capture(Rtw8922a& device, int seconds, const Rtw8922a::Logger& log, std::string& error) {
    using namespace std::chrono_literals;
    rtw89::MonitorStats stats;
    std::array<rtw89::MacAddress, 8> samples{};
    size_t sample_count = 0;
    const auto on_frame = [&](const rtw89::MonitorFrame& frame) {
        const auto subtype = (frame.frame_control >> 4) & 15;
        if (sample_count == samples.size() || !frame.bssid ||
            frame.type != rtw89::WifiFrameType::Management || (subtype != 5 && subtype != 8))
            return;
        const auto seen = std::span(samples).first(sample_count);
        if (std::ranges::find(seen, *frame.bssid) != seen.end()) return;
        samples[sample_count++] = *frame.bssid;
        std::ostringstream sample;
        sample << "BSSID " << rtw89::format_mac_address(*frame.bssid)
               << " SSID " << (frame.ssid ? format_ssid(*frame.ssid) : "<unavailable>")
               << " RSSI ";
        if (frame.rssi_dbm) sample << *frame.rssi_dbm << " dBm";
        else sample << "unavailable";
        sample << " channel " << unsigned(frame.channel) << " rate "
               << rtw89::format_rx_rate(frame.rate) << " length " << frame.length;
        log(sample.str());
    };
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(seconds);
    bool ok = true;
    do {
        ok = device.poll_rx(stats, on_frame, error);
        if (!ok || std::chrono::steady_clock::now() >= deadline) break;
        std::this_thread::sleep_for(1ms);
    } while (true);

    std::ostringstream summary;
    summary << "RX Wi-Fi " << stats.wifi << " total, " << stats.management << " management, "
            << stats.control << " control, " << stats.data << " data, " << stats.ppdu
            << " PPDU, " << stats.c2h << " C2H, " << stats.bad_fcs << " bad FCS, "
            << stats.malformed << " malformed";
    log(summary.str());
    std::ostringstream ring;
    ring << "RXQ host " << stats.rxq_host << ", hardware " << stats.rxq_hardware
         << ", expected tag " << stats.rxq_expected_tag;
    if (stats.rxq_waiting_tag) ring << ", current buffer tag " << *stats.rxq_waiting_tag;
    log(ring.str());
    if (ok) ok = device.log_rx_diagnostics(error);
    return ok;
}

bool transmit_probe(Rtw8922a& device, int count, const std::optional<rtw89::MacAddress>& bssid,
                    bool broadcast, std::string_view ssid, size_t pad_len,
                    const std::optional<rtw89::MacAddress>& spoof_mac,
                    uint16_t rate, bool qos_null, const Rtw8922a::Logger& log,
                    std::string& error) {
    using namespace std::chrono_literals;
    using namespace rtw89_regs;

    uint64_t c2h_count = 0;
    const Rtw8922a::C2hHandler on_c2h = [&](std::span<const uint8_t> packet) {
        if (++c2h_count > 16) return;
        const auto header = rtw89::read_le32(packet.data());
        const auto category = header & RTW89_C2H_HDR_W0_CATEGORY;
        const auto cls = (header & RTW89_C2H_HDR_W0_CLASS) >> 2;
        const auto func = (header & RTW89_C2H_HDR_W0_FUNC) >> 8;
        std::ostringstream line;
        line << "TX C2H " << std::hex << category << '/' << cls << '/' << func << std::dec
             << " length=" << packet.size();
        if (packet.size() >= 12)
            line << " first_payload_word=0x" << std::hex << rtw89::read_le32(packet.data() + 8);
        log(line.str());
    };
    const auto log_failure_state = [&] {
        std::string detail;
        if (!device.log_tx_diagnostics("failure", detail)) log(detail);
        return false;
    };

    constexpr rtw89::MacAddress broadcast_address{0xff, 0xff, 0xff, 0xff, 0xff, 0xff};
    const bool probe_mode = bssid || broadcast;
    const bool no_ack = !bssid;
    const auto radio_mac = device.mac_address();
    const auto self = spoof_mac.value_or(radio_mac);
    const auto band = device.current_channel()->band;
    if (probe_mode) {
        // Program the source MAC in the address CAM. For broadcast, the
        // Directed/NoLink filter accepts A1 matches with BSSID CAM gating off.
        const auto& filter_bssid = broadcast ? broadcast_address : *bssid;
        if (!device.set_mac_address(self, error, filter_bssid)) return false;
        const std::string frame_detail = qos_null ? " on CH0"
            : (ssid.empty() ? " SSID <wildcard>" : " SSID " + format_ssid(ssid));
        log(std::string(broadcast ? "broadcast Probe Request to "
                                  : (qos_null ? "directed To-DS QoS Null to "
                                              : "directed Probe Request to ")) +
            rtw89::format_mac_address(filter_bssid) +
            " from " + rtw89::format_mac_address(self) +
            frame_detail +
            (pad_len ? " with --pad-len " + std::to_string(pad_len) : "") +
            " at " + std::to_string(rate == rtw89::HwRateV1::Ofdm12 ? 12 : 6) +
            " Mb/s OFDM, 20 MHz, " + (broadcast ? "no ACK requested" : "ACK requested"));
    }
    if (!device.log_tx_diagnostics("before", error)) return false;

    rtw89::MonitorStats rx_stats{};
    uint64_t matched = 0, to_self = 0, from_ap = 0, hardware_a1 = 0;
    uint64_t ack_frames = 0, ack_a1_match = 0, probe_responses = 0, directed_responses = 0,
             response_a1 = 0, broadcast_responses = 0, broadcast_response_a1 = 0,
             broadcast_ssid_matches = 0;
    const auto on_frame = [&](const rtw89::MonitorFrame& frame) {
        const bool to_us = frame.receiver == self;
        const bool from_target = bssid && frame.source == bssid;
        if (!to_us && !from_target) return;
        ++matched;
        if (to_us) ++to_self;
        if (from_target) ++from_ap;
        if (frame.addr1_match) ++hardware_a1;
        const auto subtype = (frame.frame_control >> 4) & 15u;
        const bool response = !qos_null && frame.type == rtw89::WifiFrameType::Management &&
                              subtype == 5;
        const bool ack = frame.type == rtw89::WifiFrameType::Control && subtype == 13;
        if (ack && to_us) {
            ++ack_frames;
            if (frame.addr1_match) ++ack_a1_match;
        }
        if (response) {
            ++probe_responses;
            if (to_us && from_target) {
                ++directed_responses;
                if (frame.addr1_match) ++response_a1;
            }
            if (broadcast && to_us) {
                ++broadcast_responses;
                const bool ssid_match = ssid.empty() ||
                    (frame.ssid && *frame.ssid == ssid);
                if (ssid_match) ++broadcast_ssid_matches;
                if (frame.addr1_match && ssid_match) ++broadcast_response_a1;
            }
        }
        if (matched > 16 && (!response || probe_responses > 10)) return;

        std::ostringstream line;
        line << "RX " << (response ? "Probe Response" : ack ? "ACK" : "matching frame")
             << " FC=0x" << std::hex << frame.frame_control << std::dec;
        if (frame.receiver) line << " A1=" << rtw89::format_mac_address(*frame.receiver);
        if (frame.source) line << " SA=" << rtw89::format_mac_address(*frame.source);
        if (frame.bssid) line << " BSSID=" << rtw89::format_mac_address(*frame.bssid);
        line << " hw_A1=" << frame.addr1_match << " RSSI=";
        if (frame.rssi_dbm) line << *frame.rssi_dbm << " dBm";
        else line << "unavailable";
        line << " rate=" << rtw89::format_rx_rate(frame.rate);
        if (response || frame.ssid)
            line << " SSID=" << (frame.ssid ? format_ssid(*frame.ssid) : "<unavailable>");
        log(line.str());
    };
    const auto poll = [&] {
        return probe_mode ? device.poll_rx(rx_stats, on_frame, error, on_c2h)
                     : device.poll_tx(on_c2h, error);
    };

    // Construct a minimal broadcast 802.11 Management Action frame (CH8) and a
    // Data broadcast frame (ACH0) with zero-filled body.
    std::array<uint8_t, 38> mgmt{};
    mgmt[0] = 0xd0; // Action
    std::fill_n(mgmt.begin() + 4, 6, uint8_t{0xff});
    std::ranges::copy(self, mgmt.begin() + 10);
    mgmt[16] = 0x00; mgmt[17] = 0x25; mgmt[18] = 0x00;
    mgmt[19] = 0xff; mgmt[20] = 0x94; mgmt[21] = 0x73;
    mgmt[24] = 127; mgmt[25] = 0x00; mgmt[26] = 0x17; mgmt[27] = 0xf2; mgmt[28] = 0x08;

    std::array<uint8_t, 44> data{};
    data[0] = 0x08; // Data
    std::fill_n(data.begin() + 4, 6, uint8_t{0xff});
    std::ranges::copy(self, data.begin() + 10);
    std::fill_n(data.begin() + 16, 6, uint8_t{0xff});

    auto deadline = std::chrono::steady_clock::now() + 1s;
    int i = 0;
    while (i < count) {
        const auto seq = static_cast<uint16_t>(i & 0xfff);
        auto pkt = (i % 5 == 4) ? std::span<uint8_t>(data) : std::span<uint8_t>(mgmt);
        std::vector<uint8_t> request;
        if (probe_mode) {
            if (qos_null) {
                request = rtw89::build_qos_null(*bssid, self, seq);
                pkt = request;
            } else {
                const auto& target = broadcast ? broadcast_address : *bssid;
                request = rtw89::build_probe_request(target, self, ssid, band, seq, pad_len);
                pkt = request;
            }
        } else {
            const auto seq_control = seq << 4;
            pkt[22] = static_cast<uint8_t>(seq_control);
            pkt[23] = static_cast<uint8_t>(seq_control >> 8);
        }
        // A legacy OFDM packet occupies the primary 20 MHz even on a wider channel.
        const auto sent = device.transmit(pkt, rate, 0, no_ack, error);
        if (sent == Rtw8922a::TxResult::Submitted) {
            ++i;
            deadline = std::chrono::steady_clock::now() + 1s;
            if (probe_mode && !poll()) return log_failure_state();
            continue;
        }
        if (sent != Rtw8922a::TxResult::Busy || !poll()) return log_failure_state();
        if (std::chrono::steady_clock::now() >= deadline) break;
        std::this_thread::sleep_for(2ms);
    }

    const auto expected = static_cast<uint64_t>(count);
    while (std::chrono::steady_clock::now() < deadline) {
        if (!poll()) return log_failure_state();
        if (device.tx_idle()) break;
        std::this_thread::sleep_for(2ms);
    }
    if (probe_mode) {
        const auto rx_deadline = std::chrono::steady_clock::now() + 500ms;
        do {
            if (!poll()) return log_failure_state();
            std::this_thread::sleep_for(2ms);
        } while (std::chrono::steady_clock::now() < rx_deadline);
    }
    const auto& st = device.tx_stats();
    const auto hardware_completions = no_ack ? st.no_ack_ok : st.ack_requested_ok;
    std::ostringstream out;
    out << "TX probe submitted " << st.submitted
        << " (ack_requested " << st.ack_requested_submitted
        << ", no_ack " << st.no_ack_submitted << ") released " << st.released
        << " ok " << st.ok << " retry_fail " << st.retry_fail
        << " lifetime " << st.lifetime_drop << " macid_drop " << st.macid_drop
        << " other_fail " << st.other_fail << " unexpected_rpp " << st.unexpected_rpp
        << " ack_requested_ok " << st.ack_requested_ok << " no_ack_ok " << st.no_ack_ok
        << " hardware_completion_ok " << hardware_completions
        << " C2H " << c2h_count;
    log(out.str());
    if (probe_mode) {
        std::ostringstream received;
        received << "RX " << (qos_null ? "qos-null" : "probe") << " Wi-Fi "
                 << rx_stats.wifi << " matched " << matched
                 << " A1_ours " << to_self << " SA_target " << from_ap
                 << " hardware_A1_matches " << hardware_a1 << " ACK_frames " << ack_frames
                 << " ACK_hw_A1_matches " << ack_a1_match
                 << " probe_responses " << probe_responses;
        if (broadcast) {
            received << " responses_to_us " << broadcast_responses
                     << " responses_matching_ssid " << broadcast_ssid_matches
                     << " responses_matching_ssid_hw_A1 " << broadcast_response_a1;
        } else {
            received << " target_responses_to_us " << directed_responses
                     << " target_responses_hw_A1 " << response_a1;
        }
        received << " bad_fcs " << rx_stats.bad_fcs << " malformed " << rx_stats.malformed;
        log(received.str());
    }
    if (!device.log_tx_diagnostics("after", error)) return false;
    const auto halts = device.firmware_halt_reports();
    log("WCPU halt reports " + std::to_string(halts));
    if (!device.tx_idle() || st.submitted != expected || st.released != expected ||
        hardware_completions != expected || st.unexpected_rpp) {
        error = no_ack ? "TX probe did not receive one successful no-ACK completion per frame"
                       : "TX probe did not receive one successful ACK-requested completion per frame";
        return false;
    }
    if (broadcast && broadcast_response_a1 == 0) {
        error = ssid.empty()
            ? "broadcast probe hardware completion succeeded, but no hardware-A1 Probe Response was addressed to this station"
            : "broadcast probe hardware completion succeeded, but no hardware-A1 Probe Response matching the requested SSID was addressed to this station";
        return false;
    }
    if (halts) {
        error = "WCPU reported a halt during the radio session";
        return false;
    }
    return true;
}

bool run_loopback(Rtw8922a& device, uint16_t rate, int rate_mbps,
                  const Rtw8922a::Logger& log, std::string& error) {
    using namespace std::chrono_literals;
    // The caller enabled monitor polling. Install the AWDL filter after it.
    if (!device.set_mac_address(rtw89::kLoopbackMac, error, rtw89::kAwdlBssid) ||
        !device.set_mac_loopback(true, error)) return false;

    bool all_clean = true;
    size_t overall_unexpected_rts = 0;
    for (const auto& frame : rtw89::build_loopback_frames()) {
        std::ostringstream tx;
        tx << "Loopback TX " << frame.name << ' ' << frame.mpdu.size()
           << " bytes at " << rate_mbps << " Mb/s OFDM, 20 MHz, no ACK";
        log(tx.str());
        if (device.transmit(frame.mpdu, rate, 0, true, error) != Rtw8922a::TxResult::Submitted)
            return false;

        size_t matched = 0, clean = 0, discarded = 0, addr1_matches = 0;
        size_t unexpected_rts = 0;
        const auto on_raw = [&](std::span<const uint8_t> raw, const rtw89::RxDescInfo& desc) {
            const auto mpdu = rtw89::radiotap::strip_fcs(raw, true);
            const bool is_unexpected_rts = !desc.hdr_cnv_size && mpdu.size() >= 2 && mpdu[0] == 0xb4;
            if (is_unexpected_rts) {
                ++unexpected_rts;
                ++overall_unexpected_rts;
                std::ostringstream rts;
                const unsigned fc = (unsigned(mpdu[1]) << 8) | mpdu[0];
                rts << "RX unexpected RTS FC=0x" << std::hex << std::setfill('0') << std::setw(4)
                    << fc << " rate=0x" << desc.data_rate << std::dec
                    << " pkt_size=" << desc.pkt_size << " stripped_len=" << mpdu.size();
                if (mpdu.size() >= 16) {
                    rtw89::MacAddress ra{}, ta{};
                    std::ranges::copy(mpdu.subspan(4, ra.size()), ra.begin());
                    std::ranges::copy(mpdu.subspan(10, ta.size()), ta.begin());
                    rts << " RA=" << rtw89::format_mac_address(ra)
                        << " TA=" << rtw89::format_mac_address(ta);
                }
                log(rts.str());
                return;
            }
            const bool match = rtw89::matches_loopback_frame(mpdu);
            const bool discard = desc.crc32_err || desc.icv_err || desc.hdr_cnv_size;
            if (!match && !discard) return;
            if (discard) ++discarded;
            std::ostringstream rx;
            rx << (discard ? "RX Discard" : "RX matched");
            if (discard && match) rx << " (matched)";
            rx << " pkt_size=" << desc.pkt_size << " stripped_len=" << mpdu.size()
               << " crc32_err=" << desc.crc32_err << " icv_err=" << desc.icv_err
               << " hdr_cnv_size=" << unsigned(desc.hdr_cnv_size)
               << " data_rate=0x" << std::hex << desc.data_rate << std::dec
               << " bw=" << unsigned(desc.bw) << " addr1_match=" << desc.addr1_match;
            if (match) {
                ++matched;
                if (desc.addr1_match) ++addr1_matches;
                rx << " | ";
                if (rtw89::write_mpdu_diff(rx, frame.mpdu, mpdu) && !discard) ++clean;
            }
            log(rx.str());
        };
        const auto deadline = std::chrono::steady_clock::now() + 200ms;
        do {
            if (!device.poll_raw(on_raw, error)) return false;
            std::this_thread::sleep_for(1ms);
        } while (std::chrono::steady_clock::now() < deadline);

        log("Loopback RX matched=" + std::to_string(matched) +
            " clean_exact=" + std::to_string(clean) +
            " discarded=" + std::to_string(discarded) +
            " addr1_matches=" + std::to_string(addr1_matches) +
            " addr1_required=" + std::to_string(frame.require_addr1_match ? 1 : 0) +
            " unexpected_rts=" + std::to_string(unexpected_rts));
        const bool addr1_ok = !frame.require_addr1_match ||
                              (matched != 0 && addr1_matches == matched);
        all_clean &= matched != 0 && clean == matched && addr1_ok && unexpected_rts == 0;
    }
    log("Loopback RX overall unexpected_rts=" + std::to_string(overall_unexpected_rts));
    if (overall_unexpected_rts != 0)
        error = "loopback observed unexpected RTS control frames";
    else if (!all_clean)
        error = "one or more TX windows lacked a clean match, hardware A1 match, or showed RX differences";
    return all_clean;
}

} // namespace

int wmain(int argc, wchar_t** argv) {
    constexpr std::array steps{L"id", L"efuse", L"dma", L"fw", L"rx", L"tx", L"loopback"};
    constexpr std::array names{"nothing", "id", "efuse", "dma", "fw", "rx", "tx", "loopback"};
    constexpr std::array ofdm_rates{6, 9, 12, 18, 24, 36, 48, 54};
    size_t target = 1;
    bool has_stage = false;
    bool radio_option = false;
    bool broadcast = false;
    int ch = 6;
    int width = 20;
    int seconds = 4;
    int count = 10;
    bool ch_set = false;
    bool width_set = false;
    bool seconds_set = false;
    bool count_set = false;
    std::optional<rtw89::MacAddress> bssid;
    std::optional<rtw89::MacAddress> spoof_mac;
    std::optional<std::string> ssid;
    std::optional<std::string> country;
    std::optional<int> rate_mbps;
    std::optional<size_t> pad_len;
    bool qos_null = false;
    bool fw_dir_set = false;
    std::filesystem::path fw_dir = L"third_party/linux-firmware-rtw8922a";
    std::filesystem::path log_path;
    const auto usage = [] {
        std::fputs("usage: rtw89probe [id|efuse|dma|fw|rx|tx] [--fw-dir DIR] [--log FILE]\n"
                   "       rtw89probe rx [--ch N] [--width 20|40|80] [--sec N] [--fw-dir DIR] [--log FILE]\n"
                   "       rtw89probe tx [--ch N] [--width 20|40|80] [--count N]\n"
                   "                    [--bssid aa:bb:cc:dd:ee:ff [--qos-null | --ssid NAME]\n"
                   "                     | --broadcast [--ssid NAME]]\n"
                   "                    [--spoof-mac 02:..:..:..:..:..] [--rate 6|12]\n"
                   "                    [--country CC]\n"
                   "                    [--pad-len BYTES] (Probe Requests only, max 1500)\n"
                   "                    [--fw-dir DIR] [--log FILE]\n"
                   "       rtw89probe loopback [--ch N] [--width 20|40|80]\n"
                   "                          [--rate 6|9|12|18|24|36|48|54] [--country CC]\n"
                   "                          --fw-dir DIR [--log FILE]\n",
                   stderr);
        return 2;
    };
    for (int i = 1; i < argc; ++i) {
        const std::wstring_view arg(argv[i]);
        if (arg == L"--fw-dir" || arg == L"--log") {
            if (++i == argc || std::wstring_view(argv[i]).starts_with(L"--")) return usage();
            (arg == L"--fw-dir" ? fw_dir : log_path) = argv[i];
            if (arg == L"--fw-dir") fw_dir_set = true;
            continue;
        }
        if (arg == L"--bssid") {
            if (bssid || broadcast || ++i == argc || !(bssid = bssid_arg(argv[i]))) return usage();
            continue;
        }
        if (arg == L"--broadcast") {
            if (broadcast || bssid) return usage();
            broadcast = true;
            continue;
        }
        if (arg == L"--spoof-mac") {
            if (spoof_mac || ++i == argc ||
                !(spoof_mac = mac_arg(argv[i], true))) return usage();
            continue;
        }
        if (arg == L"--ssid") {
            if (ssid || ++i == argc || !(ssid = ssid_arg(argv[i]))) return usage();
            continue;
        }
        if (arg == L"--country") {
            if (country || ++i == argc || !(country = country_arg(argv[i]))) return usage();
            radio_option = true;
            continue;
        }
        if (arg == L"--qos-null") {
            if (qos_null) return usage();
            qos_null = true;
            continue;
        }
        if (arg == L"--rate") {
            if (rate_mbps || ++i == argc) return usage();
            const auto value = decimal_arg(argv[i]);
            if (std::ranges::find(ofdm_rates, value) == ofdm_rates.end()) return usage();
            rate_mbps = value;
            radio_option = true;
            continue;
        }
        if (arg == L"--pad-len") {
            if (pad_len || ++i == argc) return usage();
            const auto value = decimal_arg(argv[i]);
            if (value < 0 || static_cast<size_t>(value) > rtw89::kMaxProbePadLen) return usage();
            pad_len = static_cast<size_t>(value);
            continue;
        }
        if (arg == L"--ch" || arg == L"--width" || arg == L"--sec" || arg == L"--count") {
            if (++i == argc) return usage();
            const auto value = decimal_arg(argv[i]);
            if (value <= 0) return usage();
            if (arg == L"--ch") { ch = value; ch_set = true; }
            else if (arg == L"--width") { width = value; width_set = true; }
            else if (arg == L"--sec") { seconds = value; seconds_set = true; }
            else { count = value; count_set = true; }
            radio_option = true;
            continue;
        }
        if (has_stage) return usage();
        for (size_t n = 0; n < steps.size(); ++n) {
            if (arg == steps[n]) {
                target = n + 1;
                has_stage = true;
                break;
            }
        }
        if (!has_stage) return usage();
    }
    constexpr size_t rx_stage = 5;
    constexpr size_t tx_stage = 6;
    constexpr size_t loopback_stage = 7;
    const bool loopback = target == loopback_stage;
    const bool needs_channel = target == rx_stage || target == tx_stage || loopback;
    if (target == tx_stage || loopback) {
        if (!ch_set) ch = 149;
        if (!width_set) width = ch <= 13 ? 20 : 80;
    }
    if ((radio_option && !needs_channel) ||
        (seconds_set && target != rx_stage) || ((count_set || bssid || broadcast) && target != tx_stage) ||
        (ssid && !(bssid || broadcast)) || (spoof_mac && !(bssid || broadcast)) ||
        (country && target != tx_stage && !loopback) ||
        (qos_null && (!bssid || ssid)) ||
        (pad_len && (target != tx_stage || !(bssid || broadcast) || qos_null)) ||
        (loopback && !fw_dir_set) ||
        (rate_mbps && !loopback && (target != tx_stage || !(bssid || broadcast) ||
                                   (*rate_mbps != 6 && *rate_mbps != 12)))) return usage();
    const auto band = ch <= 13 ? rtw89::Band::Ghz2 : rtw89::Band::Ghz5;
    const auto channel = rtw89::make_channel(band, ch, 0, width);
    if (needs_channel && !channel) {
        std::fputs("rtw89probe: unsupported primary channel and bandwidth combination\n", stderr);
        return usage();
    }
    const std::string_view probe_ssid = ssid ? std::string_view(*ssid) : std::string_view{};
    if (pad_len && rtw89::build_probe_request({}, {}, probe_ssid, band, 0, *pad_len).empty()) {
        std::fputs("rtw89probe: --pad-len needs at least 5 extra bytes to fit a vendor IE\n", stderr);
        return usage();
    }
    const auto mbps = rate_mbps.value_or(loopback ? 12 : 6);
    const auto hw_rate = static_cast<uint16_t>(
        rtw89::HwRateV1::Ofdm6 + (std::ranges::find(ofdm_rates, mbps) - ofdm_rates.begin()));

    std::ofstream log_file;
    if (!log_path.empty()) {
        log_file.open(log_path, std::ios::app);
        if (!log_file) {
            std::fputs("rtw89probe: could not open the requested log file\n", stderr);
            return 2;
        }
    }
    const auto started = std::chrono::steady_clock::now();
    const auto log = [&](const std::string& line) {
        const double seconds = std::chrono::duration<double>(std::chrono::steady_clock::now() - started).count();
        char stamp[32];
        std::snprintf(stamp, sizeof(stamp), "[%8.3f] ", seconds);
        std::printf("%s%s\n", stamp, line.c_str());
        std::fflush(stdout);
        if (log_file) log_file << stamp << line << std::endl;
    };
    const bool high_resolution = target > 1 && timeBeginPeriod(1) == TIMERR_NOERROR;
    Rtw8922a device(log);
    size_t stage = 0;
    std::string error;
    bool ok = device.attach(error);
    if (ok) stage = 1;
    if (ok && target >= 2) {
        ok = device.power_on_and_efuse(error);
        if (ok) stage = 2;
    }
    if (ok && target >= 3) {
        ok = device.init_dma(error);
        if (ok) stage = 3;
    }
    if (ok && target >= 4) {
        ok = device.load_firmware(fw_dir, error);
        if (ok) stage = 4;
    }
    if (ok && needs_channel) {
        ok = device.start_mac_phy(error) &&
             (!country || device.set_regulatory_domain(
                 rtw89::mac::regulatory_domain_for_country(*country), error)) &&
             device.set_channel(channel->band, channel->primary, channel->center, channel->width_mhz, error) &&
             device.set_monitor_rx(true, error);
        if (ok) {
            if (target == rx_stage) ok = capture(device, seconds, log, error);
            else if (loopback) ok = run_loopback(device, hw_rate, mbps, log, error);
            else ok = transmit_probe(device, count, bssid, broadcast, probe_ssid, pad_len.value_or(0),
                                     spoof_mac, hw_rate, qos_null, log, error);
        }
        if (ok) stage = target;
    }
    std::string close_error;
    if (!device.close(close_error)) {
        if (!error.empty()) error += ". ";
        error += "cleanup: " + close_error;
        ok = false;
    }
    if (high_resolution) timeEndPeriod(1);
    if (ok) log(std::string("RESULT ok: reached ") + names[stage]);
    else log(std::string("RESULT failed after ") + names[stage] + ": " + error);
    return ok ? 0 : 1;
}
