// SPDX-License-Identifier: GPL-2.0-only
// RTL8922A SCC RFK from fw.c, fw.h, phy.c and rtw8922a.c.
#include "rtw89_rfk.h"
#include "rtw89_phy_stage.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <thread>

namespace rtw89 {
namespace {
using namespace std::chrono_literals;

constexpr uint8_t kOutsrc = 2;
constexpr uint8_t kRfkClass = 0xb;
constexpr uint8_t kRfAb = 3;
constexpr uint32_t kScc = 1;  // MLO_DBCC_NOT_SUPPORT.
constexpr uint32_t kTxEnable = 0x10398;  // R_BE_CTN_DRV_TXEN.
constexpr uint32_t kTxMask = 0x3ffff;   // B_BE_CTN_TXEN_ALL_MASK.

enum class RfkOp : uint8_t { Tssi = 0, Iqk = 1, Dpk = 3, Txgapk = 4, Dack = 5, Rxdck = 6, PreNotify = 8 };

bool at_least(const FirmwareImage& image, unsigned sub) {
    return std::array<unsigned, 3>{image.major_version, image.minor_version, image.sub_version} >=
           std::array{0u, 35u, sub};
}

std::optional<uint8_t> rfk_result(std::span<const uint8_t> report) {
    // fw.h: rtw89_c2h_rfk_report. phy.h: RFK_REPORT class 9, STATE func 0.
    if (report.size() < 10 || report[0] != (kOutsrc | (9u << 2)) || report[1] != 0)
        return std::nullopt;
    const auto state = report[8];
    return state == 1 ? uint8_t{0} : state ? state : uint8_t{0xff};
}

bool send_rfk(const SendH2c& send, RfkOp op, std::span<const uint8_t> payload,
              std::chrono::milliseconds timeout, const char* name, std::string& error) {
    if (send({kOutsrc, kRfkClass, static_cast<uint8_t>(op), payload,
              false, false, rfk_result, timeout}, error)) return true;
    error = std::string("RFK ") + name + ": " + error;
    return false;
}

template <size_t N>
void put_u32(std::array<uint8_t, N>& buffer, size_t offset, uint32_t word) {
    for (unsigned byte = 0; byte < 4; ++byte)
        buffer[offset + byte] = static_cast<uint8_t>(word >> (byte * 8));
}

bool pre_notify(Rtw89Proxy& proxy, const FirmwareImage& image, uint8_t rfe,
                const Channel* channel, const SendH2c& send, std::string& error) {
    const uint32_t center = channel ? channel->center : 0u;
    const uint32_t band = channel ? static_cast<uint8_t>(channel->band) : 0u;
    const uint32_t bw = channel ? channel->bw : 0u;
    const uint32_t rf18 = channel ? channel_rf18(*channel) : 0u;
    // fw.c firmware feature thresholds for RTL8922A.
    if (!at_least(image, 84)) {
        // fw.h: rtw89_fw_h2c_rfk_pre_info_{v0,v1,v2}. Common starts
        // with ch[2][3], band[2][3], mode, cur_ch[2], cur_band[2], phy.
        std::array<uint8_t, 128> payload{};
        for (size_t path = 0; path < 2; ++path) {
            put_u32(payload, path * 12, center);
            put_u32(payload, 24 + path * 12, band);
            put_u32(payload, 52 + path * 4, center);
            put_u32(payload, 60 + path * 4, band);
        }
        put_u32(payload, 48, kScc);
        size_t length = 76;
        if (at_least(image, 49)) {
            put_u32(payload, 76, bw);
            put_u32(payload, 80, bw);
            length = 84;
        } else if (!at_least(image, 31)) {
            uint32_t rf_a = 0, rf_b = 0;
            const auto coef_a = proxy.read32(0x28104);
            const auto coef_b = proxy.read32(0x28204);
            if (!read_rf_register(proxy, 0, 0x18, rf_a, error) ||
                !read_rf_register(proxy, 1, 0x18, rf_b, error) || proxy.failed()) return false;
            put_u32(payload, 72, band);
            put_u32(payload, 76, bw);
            put_u32(payload, 80, center);
            put_u32(payload, 84, coef_a & 3);
            put_u32(payload, 88, coef_b & 3);
            put_u32(payload, 92, rf_a);
            put_u32(payload, 96, rf_b);
            put_u32(payload, 104, rfe);
            length = payload.size();
        }
        if (!send_rfk(send, RfkOp::PreNotify, std::span(payload).first(length), 5ms, "PRE_NOTIFY", error))
            return false;
    }

    // RF_MCC_INFO sends table state after PRE_NOTIFY without a C2H wait.
    if (!at_least(image, 49)) return true;
    if (at_least(image, 84)) {
        std::array<uint8_t, 30> payload{};  // rtw89_fw_h2c_rfk_pre_info_mcc_v1
        put_u32(payload, 0, rf18);
        put_u32(payload, 12, rf18);
        put_u32(payload, 16, rf18);
        put_u32(payload, 20, kScc);
        return send({kOutsrc, 0xa, 0xf, payload}, error);
    }
    std::array<uint8_t, 36> payload{};  // rtw89_fw_h2c_rfk_pre_info_mcc_v0
    for (size_t path = 0; path < 2; ++path) {
        put_u32(payload, path * 4, rf18);
        put_u32(payload, 24 + path * 4, rf18);
    }
    put_u32(payload, 32, kScc);
    return send({kOutsrc, 0xa, 0xf, payload}, error);
}

bool rxdck(const FirmwareImage& image, const Channel& c, bool channel_calibration,
           const SendH2c& send, std::chrono::milliseconds timeout, std::string& error) {
    const uint8_t length = at_least(image, 42) ? 9 : 8;
    const std::array<uint8_t, 9> payload{
        length, 0, 0, kRfAb, static_cast<uint8_t>(c.band), c.bw, c.center,
        0, static_cast<uint8_t>(channel_calibration),
    };
    return send_rfk(send, RfkOp::Rxdck, std::span(payload).first(length), timeout, "RXDCK", error);
}

struct TrackingCurves {
    // Each type contains one, three, or four 30-byte subband curves.
    std::array<std::span<const uint8_t>, 16> curve;
};

bool read_tracking(const FirmwareImage& image, uint16_t aid, TrackingCurves& curves, std::string& error) {
    for (size_t i = 0; i < image.elements.size(); ++i) {
        const auto& elm = image.elements[i];
        if (elm.id != 18 || (elm.aid && elm.aid != aid)) continue;  // RTW89_FW_ELEMENT_ID_TXPWR_TRK
        const auto bitmap = image.bytes_at(static_cast<size_t>(elm.offset) + 24, 4);
        auto entries = image.element_data(i);
        if (bitmap.size() != 4 || (bitmap[0] & 0xf0) != 0xf0 || bitmap[1] != 0xff) break;
        for (size_t type = 0; type < curves.curve.size(); ++type) {
            if (!(bitmap[type / 8] & (1u << (type % 8)))) continue;
            const size_t bytes = 30 * (type < 4 ? 4 : type < 8 ? 3 : 1);
            if (entries.size() < bytes) {
                error = "truncated PHY TXPWR_TRK element";
                return false;
            }
            curves.curve[type] = entries.first(bytes);
            entries = entries.subspan(bytes);
        }
        return true;
    }
    error = "missing or invalid PHY TXPWR_TRK element for TSSI";
    return false;
}

size_t cck_group(uint8_t ch) {
    // phy.c: phy_tssi_get_cck_group defaults to group zero outside 2.4 GHz.
    if (ch > 14) return 0;
    return ch == 14 ? 5u : ch / 3u;
}

int efuse_ofdm(std::span<const uint8_t> efuse, size_t base, uint8_t ch) {
    if (ch <= 14) return static_cast<int8_t>(efuse[base + 6 + std::min(cck_group(ch), size_t{4})]);
    constexpr std::array first{36, 44, 52, 60, 100, 108, 116, 124, 132, 140, 149, 157, 165, 173};
    for (size_t group = 0; group < first.size(); ++group) {
        const int delta = ch - first[group];
        const auto current = static_cast<int8_t>(efuse[base + 18 + group]);
        if (delta >= 0 && delta <= 4) return current;
        if (delta >= 5 && delta <= 7 && group + 1 < first.size() &&
            first[group + 1] - first[group] == 8)
            return (current + static_cast<int8_t>(efuse[base + 19 + group])) / 2;
    }
    return static_cast<int8_t>(efuse[base + 6]);
}

bool tssi(const FirmwareImage& image, uint8_t cv, uint8_t rfe, uint16_t aid, std::span<const uint8_t> efuse,
          const Channel& c, bool scan, const SendH2c& send, std::string& error) {
    if (efuse.size() <= 0xd1) {
        error = "TSSI requires the RTL8922A logical RF eFuse block";
        return false;
    }
    TrackingCurves tracking{};
    if (!read_tracking(image, aid, tracking, error)) return false;
    // fw.h: rtw89_h2c_rf_tssi. Arrays are interleaved A/B except ftable[2][128].
    constexpr size_t length = 300;
    std::array<uint8_t, length> payload{};
    payload[0] = length & 0xff;
    payload[1] = length >> 8;
    payload[3] = c.center;
    payload[4] = c.bw;
    payload[5] = static_cast<uint8_t>(c.band);
    payload[6] = 1;  // RTL8922A hwtx_en.
    payload[7] = cv;
    payload[298] = scan ? 1 : 0;
    payload[299] = rfe;
    const size_t subband = c.subband < 3 ? 0 : c.subband - 2;
    for (size_t path = 0; path < 2; ++path) {
        // rtw8922a.h: TSSI A/B offsets are 42-byte records, starting at 0x10.
        const size_t base = 0x10 + path * 42;
        const auto ofdm = static_cast<uint8_t>(efuse_ofdm(efuse, base, c.center));
        const auto cck = efuse[base + cck_group(c.center)];
        for (const auto offset : {10u, 12u, 14u}) payload[offset + path] = cck;
        for (const auto offset : {18u, 20u, 22u, 24u, 26u, 28u}) payload[offset + path] = ofdm;

        const auto thermal = efuse[0xd0 + path];  // path_a_therm, path_b_therm
        payload[40 + path] = thermal == 0xff ? 0x38 : thermal;
        if (thermal == 0xff) continue;
        const size_t negative = (c.band == Band::Ghz2 ? 10u : 6u) - 2 * path;
        const size_t curve_offset = subband * 30;
        const auto down = tracking.curve[negative].subspan(curve_offset, 30);
        const auto up = tracking.curve[negative + 1].subspan(curve_offset, 30);
        // phy.c reverses each four-byte group in the firmware thermal table.
        for (size_t i = 0; i < 64; ++i) {
            payload[42 + path * 128 + (i ^ 3)] = up[std::min(i, size_t{29})];
            const auto delta = down[std::min(i + 1, size_t{29})];
            payload[42 + path * 128 + ((127 - i) ^ 3)] = static_cast<uint8_t>(-delta);
        }
    }
    return send_rfk(send, RfkOp::Tssi, payload, scan ? 6ms : 20ms, "TSSI", error);
}

bool wait_rx_mode(Rtw89Proxy& proxy, std::string& error) {
    // rtw8922a.c: _wait_rx_mode polls RR_MOD_MASK until TX mode (2) clears.
    for (uint8_t path = 0; path < 2; ++path) {
        const auto deadline = std::chrono::steady_clock::now() + 5ms;
        uint32_t mode = 0;
        do {
            if (!read_rf_register(proxy, path, 0, mode, error)) return false;
            if ((mode >> 16) != 2) break;
            std::this_thread::sleep_for(2us);
        } while (std::chrono::steady_clock::now() < deadline);
        if ((mode >> 16) == 2) {
            error = "RF path did not leave TX mode before channel calibration";
            return false;
        }
    }
    return true;
}

} // namespace

bool calibrate_initial(Rtw89Proxy& proxy, const FirmwareImage& image, uint8_t rfe,
                       const Channel& channel, const SendH2c& send, std::string& error) {
    constexpr std::array<uint8_t, 3> dack{3, 0, 0};
    return pre_notify(proxy, image, rfe, nullptr, send, error) &&
           send_rfk(send, RfkOp::Dack, dack, 58ms, "DACK", error) &&
           rxdck(image, channel, false, send, 128ms, error);
}

bool run_channel_rfk_commands(Rtw89Proxy& proxy, const FirmwareImage& image, uint8_t cv,
                              uint8_t rfe, uint16_t aid, std::span<const uint8_t> efuse,
                              const Channel& channel, const SendH2c& send, std::string& error) {
    // rtw8922a_rfk_channel: TXGAPK, IQK, TSSI, DPK and channel RXDCK.
    const auto band = static_cast<uint8_t>(channel.band);
    const std::array<uint8_t, 8> txgapk{8, 2, 0, kRfAb, band, channel.bw, channel.center, cv};
    const std::array<uint8_t, 8> iqk{8, 0, 0, kRfAb, band, channel.bw, channel.center, cv};
    const std::array<uint8_t, 8> iqk_v0{};
    const std::array<uint8_t, 8> dpk{8, 0, 1, kRfAb, band, channel.bw, channel.center, 0};
    return pre_notify(proxy, image, rfe, &channel, send, error) &&
        send_rfk(send, RfkOp::Txgapk, txgapk, 54ms, "TXGAPK", error) &&
        send_rfk(send, RfkOp::Iqk, at_least(image, 28) ? iqk : iqk_v0, 84ms, "IQK", error) &&
        tssi(image, cv, rfe, aid, efuse, channel, false, send, error) &&
        send_rfk(send, RfkOp::Dpk, dpk, 34ms, "DPK", error) &&
        rxdck(image, channel, true, send, 32ms, error);
}

bool calibrate_channel(Rtw89Proxy& proxy, const FirmwareImage& image, uint8_t cv,
                       uint8_t rfe, uint16_t aid, std::span<const uint8_t> efuse, const Channel& channel,
                       bool band_changed, const SendH2c& send, std::string& error) {
    if (band_changed && !tssi(image, cv, rfe, aid, efuse, channel, true, send, error)) return false;
    const auto tx = proxy.read32(kTxEnable);
    if (proxy.failed() || !proxy.clear32(kTxEnable, kTxMask)) {
        error = "could not pause CMAC0 scheduling for RFK";
        return false;
    }
    const bool ok = wait_rx_mode(proxy, error) &&
        run_channel_rfk_commands(proxy, image, cv, rfe, aid, efuse, channel, send, error);
    const auto current = proxy.read32(kTxEnable);
    const bool restored = proxy.write32(kTxEnable, (current & ~kTxMask) | (tx & kTxMask));
    if (!restored || proxy.failed()) {
        if (ok) error = "could not restore CMAC0 scheduling after RFK";
        else error += ". Could not restore CMAC0 scheduling after RFK";
        return false;
    }
    return ok;
}

} // namespace rtw89
