// SPDX-License-Identifier: GPL-2.0-only
// RTL8922A SCC PHY0 register paths from phy.c, phy_be.c, rtw8922a.c and rtw8922a_rfk.c.
#include "rtw89_phy_stage.h"

#include "rtw89_regs.h"

#include <algorithm>
#include <array>
#include <bit>
#include <chrono>
#include <optional>
#include <sstream>
#include <thread>
#include <vector>

namespace rtw89 {
namespace {

using namespace std::chrono_literals;
using namespace rtw89_regs;

constexpr uint32_t kBb = R_BE_BBCLK;
constexpr uint32_t kRfMask = 0x000fffff;
constexpr uint32_t kRfAdsel = 0x10000;
constexpr std::array<uint32_t, 2> kRfRegisterWindow{0x2e000, 0x2f000};
constexpr std::array<uint32_t, 2> kHwsiAddress{0x22adc, 0x22bdc};
constexpr std::array<uint32_t, 2> kHwsiWrite{0x22ae0, 0x22be0};
constexpr uint32_t kHwsiBusy = 1u << 29, kHwsiReadDone = 1u << 31;

constexpr uint32_t kTxEnable = 0x10398, kTxMask = 0x3ffff;
constexpr uint32_t kPpduStat = 0x11440, kPpduEnable = 1;
constexpr uint32_t kRxCca = 0x0520, kPdControl = 0x0c3c, kReset = 0x0704;
constexpr uint32_t kAdc = 0x10fc, kTssiA = 0xe610, kTssiB = 0xe710;
constexpr uint32_t kScoreboard = 0x00ac; // R_BE_SCOREBOARD
constexpr uint32_t kBtPlt = 0x1087c; // R_BE_BT_PLT
constexpr uint32_t kWlActive = (1u << 0) | (1u << 1) | (1u << 14); // BTC_WSCB_ACTIVE/ON/BTLOG
constexpr uint32_t kWlRfk = 1u << 11; // BTC_WSCB_WLRFK
constexpr uint32_t kBtRfk = (1u << 5) | (1u << 6); // BTC_BSCB_RFK_RUN/REQ

uint32_t field(uint32_t value, uint32_t mask) {
    return (value << std::countr_zero(mask)) & mask;
}

bool write_mask(Rtw89Proxy& proxy, uint32_t reg, uint32_t mask, uint32_t value) {
    const auto old = proxy.read32(reg);
    return !proxy.failed() && proxy.write32(reg, (old & ~mask) | field(value, mask));
}

struct Setting { uint32_t address, mask, value; };

bool bb_fields(Rtw89Proxy& proxy, std::span<const Setting> fields) {
    for (const auto& entry : fields)
        if (!write_mask(proxy, kBb + entry.address, entry.mask, entry.value)) return false;
    return true;
}

void short_delay(std::chrono::microseconds delay) {
    const auto end = std::chrono::steady_clock::now() + delay;
    while (std::chrono::steady_clock::now() < end) YieldProcessor();
}

struct HwsiPoll {
    std::optional<uint32_t> first;
    uint32_t last = 0;
    unsigned count = 0;
    const char* failure = nullptr;
    DWORD win32_error = ERROR_SUCCESS;
};

bool poll_hwsi(Rtw89Proxy& proxy, uint8_t path, uint32_t mask, uint32_t wanted, HwsiPoll& poll) {
    // Give BUSY polling room for Windows scheduling gaps. Keep the read-done budget.
    const auto deadline = std::chrono::steady_clock::now() + (mask == kHwsiBusy ? 25ms : 3800us);
    poll = {};
    for (;;) {
        // A deschedule before the deadline check can hide a completed operation.
        const bool final_poll = std::chrono::steady_clock::now() >= deadline;
        ++poll.count;
        const auto status = proxy.read32(path == 0 ? HWSI_READ_STATUS_PATH0 : HWSI_READ_STATUS_PATH1);
        if (proxy.failed()) {
            poll.win32_error = GetLastError();
            poll.failure = "status-read proxy failure";
            return false;
        }
        if (!poll.first) poll.first = status;
        poll.last = status;
        if (invalid_mmio(status)) {
            poll.failure = "inaccessible MMIO";
            return false;
        }
        if ((status & mask) == wanted) return true;
        if (final_poll) {
            poll.failure = mask == kHwsiBusy ? "BUSY timeout" : "read-done timeout";
            return false;
        }
        short_delay(1us);
    }
}

uint32_t direct_rf_address(uint8_t path, uint32_t address) {
    return kRfRegisterWindow[path] + ((address & 0xff) << 2);
}

bool rf_write(Rtw89Proxy& proxy, uint8_t path, uint32_t address, uint32_t mask, uint32_t value,
              std::string& error) {
    if (address & kRfAdsel) {
        const auto reg = direct_rf_address(path, address);
        const auto before = proxy.read32(reg);
        if (!proxy.failed() && !invalid_mmio(before) &&
            proxy.write32(reg, (before & ~mask) | field(value, mask))) {
            short_delay(1us);
            return true;
        }
        std::ostringstream out;
        out << "direct RF write failed on path " << unsigned(path) << std::hex
            << " register 0x" << address << " MMIO[0x" << reg << "]=0x" << before;
        error = out.str();
        return false;
    } else {
        uint32_t data = value & kRfMask;
        if (mask != kRfMask) {
            uint32_t old = 0;
            if (!read_rf_register(proxy, path, address, old, error)) return false;
            data = (old & ~mask) | field(value, mask);
        }
        const auto start = std::chrono::steady_clock::now();
        HwsiPoll poll;
        if (poll_hwsi(proxy, path, kHwsiBusy, 0, poll)) {
            if (proxy.write32(kHwsiWrite[path], (address & 0xff) | (data << 8))) return true;
            poll.win32_error = GetLastError();
            poll.failure = "trigger-write proxy failure";
        }
        const auto elapsed = std::chrono::steady_clock::now() - start;
        std::ostringstream out;
        out << "RF write failed on path " << unsigned(path) << " register 0x"
            << std::hex << address << ": HWSI " << poll.failure << " (first=";
        if (poll.first) out << "0x" << *poll.first << ", last=0x" << poll.last;
        else out << "unavailable, last=unavailable";
        out << std::dec << ", polls=" << poll.count
            << ", elapsed_us=" << std::chrono::duration_cast<std::chrono::microseconds>(elapsed).count();
        if (proxy.failed()) out << ", GetLastError=" << poll.win32_error;
        out << ')';
        error = out.str();
        return false;
    }
}

bool reset_tssi(Rtw89Proxy& proxy) {
    constexpr std::array settings{
        Setting{0xe60c, 1u << 16, 0}, Setting{0xe60c, 1u << 16, 1},
        Setting{0xe70c, 1u << 16, 0}, Setting{0xe70c, 1u << 16, 1},
    };
    return bb_fields(proxy, settings);
}

bool set_channel_mac(Rtw89Proxy& proxy, const Channel& c) {
    // rtw8922a_set_channel_mac and rtw89_phy_get_txsb.
    const auto mode = proxy.read8(0x10010); // R_BE_WMAC_RFMOD
    const uint8_t band = c.band == Band::Ghz2 ? uint8_t{0x10} : uint8_t{3};
    const auto sifs = c.bw ? 0x41u : 0x3fu;
    const auto sifs_tb = c.bw ? 0x41u : 0x3eu;
    return !proxy.failed() && proxy.write8(0x10010, static_cast<uint8_t>((mode & ~7u) | c.bw)) &&
           proxy.write32(0x10088, tx_subband(c)) && proxy.clear8(0x10828, 0x13) &&
           proxy.set8(0x10828, band) &&
           write_mask(proxy, 0x1033c, 0x7f, sifs) &&
           write_mask(proxy, 0x10370, 0x7f0000, sifs_tb);
}

uint32_t channel_index(const Channel& c) {
    // phy.c: rtw89_encode_chan_idx and rtw89_ch_base_table.
    if (c.band == Band::Ghz2) return c.primary;
    constexpr std::array bases{36u, 100u, 132u, 149u};
    for (size_t i = bases.size(); i > 0; --i) {
        if (c.primary >= bases[i - 1])
            return (static_cast<uint32_t>(i + 1) << 4) | ((c.primary - bases[i - 1]) / 2);
    }
    return 0;
}

bool set_channel_bb(Rtw89Proxy& proxy, const Channel& c, const BeBbGain& gain,
                    const BeEfuseGain& efuse, std::string& error) {
    const bool cck = c.band == Band::Ghz2;
    // rtw8922a_ctrl_sco_cck.
    constexpr std::array barker{0x1fe4fu, 0x1ff5eu, 0x2006cu, 0x2017bu, 0x2028au, 0x20399u, 0x204a8u,
                                0x205b6u, 0x206c5u, 0x207d4u, 0x208e3u, 0x209f2u, 0x20b00u};
    constexpr std::array threshold{0x2bdacu, 0x2bf21u, 0x2c095u, 0x2c209u, 0x2c37eu, 0x2c4f2u, 0x2c666u,
                                   0x2c7dbu, 0x2c94fu, 0x2cac3u, 0x2cc38u, 0x2cdacu, 0x2cf21u};
    if (cck && (!write_mask(proxy, kBb + 0x6758, 0x7ffff, barker[c.primary - 1]) ||
                !write_mask(proxy, kBb + 0x675c, 0x7ffff, threshold[c.primary - 1]))) return false;
    if (!program_bb_gain_be(proxy, gain, c, error)) return false;
    // rtw8922a_ctrl_ch and rtw8922a_set_cck_parameters (channels below 14).
    const auto fc = c.center_freq_mhz;
    const auto inverse = ((1u << 18) + fc / 2u) / fc;
    if (!write_mask(proxy, kBb + 0x4160, 1u << 26, cck) ||
        !write_mask(proxy, kBb + 0x4560, 1u << 26, cck) ||
        !program_efuse_gain_be(proxy, efuse, c, error) ||
        !write_mask(proxy, kBb + 0x6b4c, 0x1fff, fc) ||
        !write_mask(proxy, kBb + 0x6b50, 0x7f, inverse)) return false;
    constexpr std::array coefficients{
        Setting{0x6684, 0xffffff, 0x3a63ca}, Setting{0x6688, 0xffffff, 0x2a833f},
        Setting{0x668c, 0xffffff, 0x1491f8}, Setting{0x6690, 0xffffff, 0x03c0b0},
        Setting{0x6694, 0xffffff, 0xfccff1}, Setting{0x6698, 0xffffff, 0xfccfc3},
        Setting{0x669c, 0xffffff, 0xfebfdc}, Setting{0x66a0, 0xffffff, 0xffdff7},
    };
    if (cck && !bb_fields(proxy, coefficients)) return false;

    // ctrl_bw, ctrl_cck_en, and spur_elimination (8922A has zero spur_freq).
    const std::array bandwidth{
        Setting{0x0734, 0x00ff0000, channel_index(c)},
        Setting{0x6b54, 0x7000, c.bw}, Setting{0x6b50, 0xc0000000, 0},
        Setting{0x6b54, 0xf00, c.primary_subband_index}, Setting{0x625c, 0xc0000000, 1},
        Setting{0xe44c, 1, c.bw == 2}, Setting{0xe54c, 1, c.bw == 2},
        Setting{0x6b4c, 1u << 31, c.bw == 1},
        Setting{kRxCca, 1, !cck}, Setting{0x0700, 1u << 5, cck}, Setting{0x0c80, 1u << 31, !cck},
        Setting{0x4d34, 1, 0}, Setting{0x41a0, 0x1000, 0}, Setting{0x41ac, 0x1000, 0},
        Setting{0x45a0, 0x1000, 0}, Setting{0x45ac, 0x1000, 0}, Setting{kReset, 2, 1},
    };
    return bb_fields(proxy, bandwidth) && reset_tssi(proxy);
}

bool set_channel_rf(Rtw89Proxy& proxy, const Channel& c, uint8_t cv, std::string& error) {
    // rtw8922a_ctl_band_ch_bw: read both RF banks before changing either.
    constexpr std::array addresses{0x18u, 0x10018u};
    std::array<std::array<uint32_t, 2>, 2> old{};
    for (uint8_t path = 0; path < 2; ++path)
        for (size_t i = 0; i < addresses.size(); ++i)
            if (!read_rf_register(proxy, path, addresses[i], old[path][i], error)) return false;
    const uint32_t channel_word = channel_rf18(c);
    constexpr uint32_t channel_mask = 0x31fff; // BAND1, BAND0, BW_V2 and CH.
    for (uint8_t path = 0; path < 2; ++path) {
        for (size_t i = 0; i < addresses.size(); ++i) {
            const auto value = (old[path][i] & ~channel_mask) | channel_word;
            if (!rf_write(proxy, path, addresses[i], kRfMask, value, error)) return false;
            short_delay(100us);
        }
    }
    if (cv != 0) return true; // CHIP_CAV-only LUT override.
    const uint32_t wide = c.band == Band::Ghz2 ? 0x0c990u : 0x0c190u;
    return rf_write(proxy, 0, 0xef, kRfMask, 0x80000, error) &&
           rf_write(proxy, 0, 0x33, kRfMask, 3, error) &&
           rf_write(proxy, 0, 0x3e, kRfMask, wide, error) &&
           rf_write(proxy, 0, 0x3f, kRfMask, 0xebe38, error) &&
           rf_write(proxy, 0, 0xef, kRfMask, 0, error);
}

bool reload_rfk_slot(Rtw89Proxy& proxy, std::string& error) {
    // rtw8922a_chlk_ktbl_sel, using the first slot for each SCC path.
    for (uint8_t path = 0; path < 2; ++path) {
        const auto offset = 0x100u * path;
        const auto coef = kBb + 0x8104 + offset;
        if (!write_mask(proxy, coef, 0x80000000, 1) ||
            !write_mask(proxy, coef, 0x3, 0) || !write_mask(proxy, coef, 0x300, 0) ||
            !rf_write(proxy, path, 1, 0xe0000, 4, error) ||
            !write_mask(proxy, kBb + 0x8154 + offset, 0x28, 0)) return false;
    }
    return true;
}

bool pause_phy(Rtw89Proxy& proxy, uint32_t tx) {
    // rtw8922a_hal_reset(enter=true), and rtw8922a_bb_reset_en(false).
    constexpr std::array disable{
        Setting{0x2800, 2, 0}, Setting{0x2900, 2, 0}, Setting{kTssiA, 8, 1}, Setting{kTssiB, 8, 1},
        Setting{kAdc, 0x03000000, 3},
    };
    if (!proxy.write32(kTxEnable, tx & ~kTxMask) || !proxy.clear32(kPpduStat, kPpduEnable) ||
        !bb_fields(proxy, disable)) return false;
    short_delay(40us);
    if (!proxy.set32(kBb + kRxCca, 1) || !proxy.set32(kBb + kPdControl, 1u << 9)) return false;
    short_delay(1us);
    return proxy.clear32(kBb + kReset, 2);
}

bool resume_phy(Rtw89Proxy& proxy, Band band, uint32_t tx) {
    constexpr std::array enable{
        Setting{kAdc, 0x03000000, 0}, Setting{0x2800, 2, 1}, Setting{0x2900, 2, 1},
        Setting{kTssiA, 8, 0}, Setting{kTssiB, 8, 0}, Setting{kReset, 2, 1},
    };
    // rtw89_mac_cfg_ppdu_status_be(true): forwarding was configured at MAC init.
    return proxy.set32(kPpduStat, kPpduEnable) && bb_fields(proxy, enable) &&
           (band != Band::Ghz2 || proxy.clear32(kBb + kRxCca, 1)) &&
           proxy.clear32(kBb + kPdControl, 1u << 9) &&
           write_mask(proxy, kTxEnable, kTxMask, tx & kTxMask);
}

bool write_scoreboard(Rtw89Proxy& proxy, uint32_t driver_bits) {
    // mac.c: rtw89_mac_cfg_sb preserves FW bits 30:25, toggles bit 31,
    // and sets the powered-on traffic notification in bit 24.
    const auto fw_bits = proxy.read32(kScoreboard) & 0x7e000000u;
    if (proxy.failed() || !proxy.write32(kScoreboard, fw_bits | 0x81000000u | driver_bits))
        return false;
    std::this_thread::sleep_for(1ms);
    return true;
}

bool configure_tx_reference(Rtw89Proxy& proxy, uint8_t cv, std::string& error) {
    // rtw8922a_set_txpwr_diff at zero antenna-gain difference. RF units are
    // quarter-dBm. The factory-CAV reference is 16 dBm and CBV is zero.
    const uint32_t ref = cv == 0 ? 16u << 2 : 0u;
    const std::array settings{
        Setting{0xe628, 0x1ff, ref}, Setting{0xe628, 0x3fe00, ref},
        Setting{0xe6a0, 0x3ff00000, 0x12},
        Setting{0xe728, 0x1ff, ref}, Setting{0xe728, 0x3fe00, ref},
        Setting{0xe7a0, 0x3ff00000, 0x12},
    };
    if (bb_fields(proxy, settings) && proxy.clear32(R_BE_PWR_REF_CTRL, 0x7fffe))
        return true;
    error = "configure RTL8922A PHY0 TX reference and TSSI K failed";
    return false;
}

} // namespace

bool read_rf_register(Rtw89Proxy& proxy, uint8_t path, uint32_t address, uint32_t& value,
                      std::string& error) {
    // phy.c: rtw89_phy_read_rf_v2 and rtw89_phy_read_full_rf_v2_a.
    if (path >= kRfRegisterWindow.size()) {
        error = "invalid RTL8922A RF path";
        return false;
    }
    if (address & kRfAdsel) {
        value = proxy.read32(direct_rf_address(path, address)) & kRfMask;
        if (!proxy.failed()) return true;
    } else {
        const auto reg = kHwsiAddress[path];
        HwsiPoll poll;
        const bool ok = write_mask(proxy, reg, 7, 1) &&
            poll_hwsi(proxy, path, kHwsiBusy, 0, poll) &&
            write_mask(proxy, reg, 0xff0, address) && proxy.set32(reg, 4);
        if (ok) short_delay(2us);
        const bool received = ok && poll_hwsi(proxy, path, kHwsiReadDone, kHwsiReadDone, poll);
        const bool cleared = proxy.clear32(reg, 3);
        if (received && cleared) {
            value = poll.last & kRfMask;
            return true;
        }
    }
    error = "RF read failed on path " + std::to_string(path) +
            " register " + std::to_string(address);
    return false;
}

bool apply_bb_table(Rtw89Proxy& proxy, std::span<const ElmRegister> table, std::string& error) {
    // phy.c: rtw89_phy_config_bb_reg, including the exact delay sentinels.
    std::vector<REGPROXY_OP> ops;
    ops.reserve(std::min<size_t>(table.size(), REGPROXY_MAX_OPS));
    const auto flush = [&] {
        if (ops.empty()) return true;
        const bool ok = proxy.batch(ops);
        ops.clear();
        if (!ok) error = "regproxy batch failed while loading BB/NCTL ELM";
        return ok;
    };
    constexpr std::array delays{1us, 5us, 50us, 1000us, 5000us, 50000us};
    for (const auto& entry : table) {
        if (entry.address >= 0xf9 && entry.address <= 0xfe) {
            if (!flush()) return false;
            const auto delay = delays[entry.address - 0xf9];
            if (delay < 1ms) short_delay(delay);
            else std::this_thread::sleep_for(delay);
        } else if (entry.data != 0xbabecafe) {
            if ((entry.address & 3u) || entry.address > UINT32_MAX - kBb ||
                kBb + entry.address >= proxy.bar_len()) {
                error = "invalid BB/NCTL ELM register address " + std::to_string(entry.address);
                return false;
            }
            ops.push_back({kBb + entry.address, entry.data, 4, REGPROXY_WRITE, 0});
            if (ops.size() == REGPROXY_MAX_OPS && !flush()) return false;
        }
    }
    return flush();
}

bool apply_rf_table(Rtw89Proxy& proxy, const ElmElement& table, const SendH2c& send, std::string& error) {
    // phy.c: rtw89_phy_config_rf_reg_v1 and rtw89_phy_config_rf_reg_fw.
    // HWSI writes require a hardware-ready read before each trigger. Send
    // the firmware's additional copy of ADSEL records in up to three pages.
    constexpr size_t page_words = 500, page_count = 3;
    const auto path = table.metadata.rf_path;
    if (path >= 2) {
        error = "invalid RF ELM path";
        return false;
    }
    std::vector<uint32_t> words;
    words.reserve(std::min(table.selected_entries.size(), page_words * page_count));
    std::optional<ElmRegister> last_hwsi;
    for (size_t i = 0; i < table.selected_entries.size(); ++i) {
        const auto& entry = table.selected_entries[i];
        if (entry.address == 0xfe) {
            std::this_thread::sleep_for(50ms);
            continue;
        }
        if ((entry.address & ~0x100ffu) || (entry.data & ~kRfMask)) {
            error = "RF ELM record has an invalid address or value";
            return false;
        }
        if (!rf_write(proxy, path, entry.address, kRfMask, entry.data, error)) {
            std::ostringstream detail;
            detail << " ELM" << table.metadata.id << " entry=" << (i + 1) << '/'
                   << table.selected_entries.size() << " data=0x" << std::hex << entry.data;
            if (last_hwsi)
                detail << " last_HWSI=[reg=0x" << last_hwsi->address << " data=0x" << last_hwsi->data << ']';
            error += detail.str();
            return false;
        }
        if (entry.address & kRfAdsel) words.push_back((entry.address << 20) | entry.data);
        else last_hwsi = entry;
    }
    if (words.size() > page_words * page_count) {
        error = "RF ELM exceeds the firmware's three page limit";
        return false;
    }
    for (size_t offset = 0; offset < words.size(); offset += page_words) {
        const size_t count = std::min(page_words, words.size() - offset);
        const auto* bytes = reinterpret_cast<const uint8_t*>(words.data() + offset);
        const auto cls = static_cast<uint8_t>(8 + path);
        const auto page = static_cast<uint8_t>(offset / page_words);
        if (!send({2, cls, page, {bytes, count * sizeof(uint32_t)}}, error)) return false;
    }
    return true;
}

bool bb_postinit(Rtw89Proxy& proxy, std::string& error) {
    // rtw8922a_bb_postinit. Linux's BE chip_reset_bb_rf and 8922A
    // bb_reset hook itself are no-ops.
    constexpr std::array fields{
        Setting{0x0000, 4, 1}, Setting{0x6284, 1u << 19, 0},
        Setting{0x627c, 0x000ffc00, 0x200}, Setting{0x6b6c, 0xf0000000, 0xa},
        Setting{0x6bfc, 0x78000000, 0xa}, Setting{0x6c00, 0xfff, 0xaaa},
        Setting{0x6bfc, 1u << 31, 1}, Setting{0x6c00, 1u << 31, 1},
        Setting{0x6c04, 0x00a88000, 0}, Setting{0x6c08, 2, 1},
        Setting{0x6c10, 1u << 25, 1}, Setting{0x6c10, 1u << 20, 1},
        Setting{0x6bf8, 0xff000000, 1}, Setting{0x6bf4, 0xff000000, 0xe0},
        Setting{0x6bf8, 0xffffff, 0xe0c000},
        Setting{0x6b6c, 0x3fff, 0x3fe0}, Setting{0x6b6c, 0x0fffc000, 0x3fe0},
        Setting{0x6b70, 0x7ff, 0x200}, Setting{0x0cbc, 1u << 19, 0},
        Setting{0x0cbc, 1u << 19, 1},
    };
    if (proxy.set32(R_BE_FEN_RST_ENABLE, B_BE_BOOT_RDY0) &&
        proxy.set32(R_BE_FEN_RST_ENABLE, B_BE_FEN_BBPLAT_RSTB) &&
        bb_fields(proxy, fields)) return true;
    error = "RTL8922A BB post-init failed";
    return false;
}

bool bb_sethw(Rtw89Proxy& proxy, std::string& error) {
    // rtw8922a_bb_sethw and rtw8922a_ctrl_mlo(MLO_DBCC_NOT_SUPPORT).
    constexpr std::array fields{
        Setting{0x047c, 2, 0}, Setting{0x147c, 2, 0},
        Setting{0x6b48, 1, 0}, Setting{0x703c, 1u << 12, 1},
        Setting{0x2a5c, 0xf8000000, 0xe}, Setting{0x2a60, 7, 7},
        Setting{0x2b5c, 0xf8000000, 0xe}, Setting{0x2b60, 7, 7},
        Setting{0x0044, 0x0ffff000, 0x6180}, Setting{0x0044, 0x0ffff000, 0x180},
        Setting{0x0044, 0x0ffff000, 0},
    };
    if (bb_fields(proxy, std::span(fields).first(2)) &&
        proxy.clear32(0x11a40, 1u << 16) && bb_fields(proxy, std::span(fields).subspan(2))) return true;
    error = "RTL8922A SCC BB hardware setup failed";
    return false;
}

bool initialize_tx_power(Rtw89Proxy& proxy, std::string& error) {
    // phy_be.c: rtw89_phy_bb_wrap_{tx_path,pwr}_by_macid_init and TPU
    // initialization for RTL8922A's 32 MACIDs. Channel ELMs replace the zeros.
    size_t sequence = 0;
    std::optional<uint32_t> previous;
    const auto report_failure = [&](const char* group, size_t index, uint32_t address,
                                    std::optional<uint32_t> intended,
                                    std::optional<uint32_t> original, const char* reason,
                                    const std::array<REGPROXY_OP, 4>* probes,
                                    DWORD win32_error) {
        std::ostringstream out;
        out << "initialize RTL8922A TX power failed: group=" << group << " seq=" << index
            << " offset=0x" << std::hex << address << " intended=";
        if (intended) out << "0x" << *intended;
        else out << "unavailable";
        if (original) out << " original=0x" << *original;
        if (previous) out << " prior=0x" << *previous;
        else out << " prior=none";
        out << " " << reason;
        if (probes) {
            out << " DMAC=0x" << probes->at(1).value
                << " CMAC0=0x" << probes->at(2).value
                << " BB=0x" << probes->at(3).value;
        }
        if (win32_error != ERROR_SUCCESS) out << " Win32Error=" << std::dec << win32_error;
        error = out.str();
    };

    const auto write_with_probes = [&](const char* group, size_t index, uint32_t address,
                                       uint32_t value, std::optional<uint32_t> original) {
        // The target is intentionally not read back: several table entries are
        // write-only or otherwise unreliable. The DMAC, CMAC0 and BB probes are
        // the known-good reachability reads for this one-time initialization.
        std::array<REGPROXY_OP, 4> ops{{
            {address, value, 4, REGPROXY_WRITE, 0},
            {R_BE_DMAC_SYS_CR32B, UINT32_MAX, 4, REGPROXY_READ, 0},
            {R_BE_CMAC_FUNC_EN, UINT32_MAX, 4, REGPROXY_READ, 0},
            {R_BE_BBCLK, UINT32_MAX, 4, REGPROXY_READ, 0},
        }};
        if (!proxy.batch(ops)) {
            const auto win32_error = GetLastError();
            report_failure(group, index, address, value, original, "proxy batch failed",
                           nullptr, win32_error);
            return false;
        }
        if (invalid_phy_read(ops[1].value) || invalid_phy_read(ops[2].value) ||
            invalid_phy_read(ops[3].value)) {
            report_failure(group, index, address, value, original, "reachability probe sentinel",
                           &ops, ERROR_SUCCESS);
            return false;
        }
        previous = address;
        return true;
    };

    const auto write_direct = [&](const char* group, uint32_t address, uint32_t value) {
        const auto index = sequence++;
        return write_with_probes(group, index, address, value, std::nullopt);
    };

    const auto write_masked = [&](const char* group, uint32_t address, uint32_t mask,
                                  uint32_t value) {
        const auto index = sequence++;
        const auto original = proxy.read32(address);
        if (proxy.failed()) {
            const auto win32_error = GetLastError();
            report_failure(group, index, address, std::nullopt, std::nullopt,
                           "RMW target proxy read failed", nullptr, win32_error);
            return false;
        }
        if (invalid_phy_read(original)) {
            report_failure(group, index, address, std::nullopt, original,
                           "RMW target read sentinel", nullptr, ERROR_SUCCESS);
            return false;
        }
        return write_with_probes(group, index, address, (original & ~mask) | field(value, mask),
                                 original);
    };

    for (const auto base : {R_BE_PWR_MACID_PATH_BASE, R_BE_PWR_MACID_LMT_BASE})
        for (uint32_t i = 0; i < 32; ++i)
            if (!write_direct("per-macid", base + 4 * i, 0)) return false;
    for (uint32_t reg = R_BE_PWR_BY_RATE; reg <= R_BE_PWR_RU_LMT_MAX; reg += 4)
        if (!write_direct("power-table", reg, 0)) return false;
    for (uint32_t reg = R_BE_PWR_RATE_OFST_CTRL; reg <= R_BE_PWR_RATE_OFST_END; reg += 4)
        if (!write_direct("power-table", reg, 0)) return false;
    // Linux's rtw89_phy_bb_wrap_ul_pwr writes both MACs.  SCC only enables
    // CMAC0, so keep its UL defaults in the active window and avoid CMAC1's
    // inactive +0x4000 window.
    constexpr std::array defaults{
        Setting{0x11a84, UINT32_MAX, 0x0201fe00}, Setting{0x11a78, UINT32_MAX, 0x00ffec7e},
        Setting{R_BE_PWR_REF_CTRL, 0x7fffe, 0},
        Setting{R_BE_PWR_REF_CTRL, B_BE_PWR_OFST_LMT_DB, 0},
        Setting{R_BE_PWR_OFST_LMTBF, B_BE_PWR_OFST_LMTBF_DB, 0},
        Setting{R_BE_PWR_RATE_CTRL, B_BE_PWR_OFST_BYRATE_DB | B_BE_FORCE_PWR_BY_RATE_EN |
                                    B_BE_FORCE_PWR_BY_RATE_VAL, 0},
        Setting{R_BE_PWR_OFST_SW, B_BE_PWR_OFST_SW_DB, 0},
        Setting{R_BE_PWR_FORCE_LMT, B_BE_PWR_FORCE_LMT_ON, 0},
        Setting{R_BE_PWR_OFST_RULMT, B_BE_PWR_OFST_RULMT_DB | B_BE_PWR_FORCE_RU_ON |
                                     B_BE_PWR_FORCE_RU_ENON, 0},
        Setting{R_BE_PWR_FORCE_MACID, B_BE_PWR_FORCE_MACID_ALL, 0},
        Setting{R_BE_PWR_COEX_CTRL, B_BE_PWR_FORCE_COEX_ON, 0},
        Setting{R_BE_PWR_BOOST, B_BE_PWR_FORCE_RATE_ON, 0},
        Setting{R_BE_PWR_FTM, UINT32_MAX, 0xe4e431u},
        Setting{R_BE_PWR_FTM_SS, B_BE_PWR_BY_RATE_DBW_ON, 3},
        Setting{R_BE_PWR_FTM_SS, 7u, 0},
        Setting{R_BE_PWR_REG_CTRL, 1u << 23, 0}, // B_BE_PWR_BT_EN
        Setting{R_BE_PWR_COEX_CTRL, 0x1ffu, 0},  // B_BE_PWR_BT_VAL
    };
    constexpr auto group = "phy-defaults-control";
    for (const auto& setting : defaults) {
        const bool ok = setting.mask == UINT32_MAX
            ? write_direct(group, setting.address, setting.value)
            : write_masked(group, setting.address, setting.mask, setting.value);
        if (!ok) return false;
    }
    return true;
}

bool apply_power_trim(Rtw89Proxy& proxy, const PhyCap& cap, std::string& error) {
    for (uint8_t path = 0; path < 2; ++path) {
        const auto bias = pa_pad_bias(cap, path);
        if (bias && !rf_write(proxy, path, 0x60, 0xffff, *bias, error)) return false;
    }
    return true;
}

bool initialize_coex(Rtw89Proxy& proxy, uint8_t rfe, uint8_t cv, std::string& error) {
    // rtw8922a_btc_init_cfg: RF LUT groups for standby, BT RX, and BT TX.
    for (uint8_t path = 0; path < 2; ++path) {
        if (!rf_write(proxy, path, 0xef, kRfMask, 1u << 17, error)) return false;
        const bool programmed =
            rf_write(proxy, path, 0x33, kRfMask, 0, error) &&
            rf_write(proxy, path, 0x3f, kRfMask, 0x5ff, error) &&
            rf_write(proxy, path, 0x33, kRfMask, 3, error) &&
            rf_write(proxy, path, 0x3f, kRfMask, 0x5df, error) &&
            rf_write(proxy, path, 0x33, kRfMask, 2, error) &&
            rf_write(proxy, path, 0x3f, kRfMask, coex_tx_group(rfe, cv, path), error);
        const bool closed = rf_write(proxy, path, 0xef, kRfMask, 0, error);
        if (!programmed || !closed) return false;
    }
    constexpr uint32_t priority = (1u << 23) | (1u << 22) | (1u << 17) | (1u << 10);
    if (proxy.write32(0xe324, priority) && // R_BTC_COEX_WL_REQ_BE
        proxy.write32(0xe344, 0xf0ffffff) && // R_BE_BT_BREAK_TABLE
        proxy.write32(0xe328, 0xda5a5a5a) && proxy.write32(0xe32c, 0xda5a5a5a) &&
        proxy.write32(0xe350, 0xf0ffffff)) return true; // ZB coex tables
    error = "initialize RTL8922A PTA tables failed";
    return false;
}

bool configure_coex_channel(Rtw89Proxy& proxy, Band band, CoexUpdate update, std::string& error) {
    auto bt = proxy.read32(kScoreboard);
    const bool calibrating = update == CoexUpdate::Calibration;
    if (calibrating) {
        // coex.c: _chk_wl_rfk_request gives an outstanding BT RFK priority.
        const auto deadline = std::chrono::steady_clock::now() + 100ms;
        while (!proxy.failed() && bt != 0xffffffffu && (bt & kBtRfk) &&
               std::chrono::steady_clock::now() < deadline) {
            short_delay(40us);
            bt = proxy.read32(kScoreboard);
        }
        if (bt != 0xffffffffu && (bt & kBtRfk)) {
            error = "Bluetooth RF calibration did not release the shared radio";
            return false;
        }
    }
    const auto grants = coex_grants(band, bt, calibrating);
    // coex.c: _set_btg_ctrl and rtw8922a_ctrl_btg_bt_rx. The 5 GHz
    // path uses the normal antenna/radio gain even if Bluetooth is on.
    const bool btg = band == Band::Ghz2 && bt != 0xffffffffu &&
                     (bt & 0x40000002u) == 0x40000002u;
    if (update == CoexUpdate::Refresh) {
        const auto gnt = proxy.read32(R_BE_GNT_SW_CTRL);
        const auto plt = proxy.read16(kBtPlt) & 0x1ffu;
        const bool share_b = (proxy.read32(kBb + 0x4564) & 1u) != 0;
        if (!proxy.failed() && gnt == grants.gnt_sw_ctrl && plt == grants.bt_plt &&
            share_b == btg) return true;
    }
    const std::array btg_fields{
        Setting{0x4164, 0x11, btg ? 1u : 0u},
        Setting{0x4564, 0x11, btg ? 0x11u : 0u},
        Setting{0x44b0, 0xff000000, btg ? 0x20u : 0x1au},
        Setting{0x44bc, 0xff, btg ? 0x30u : 0x2au},
        Setting{0x0980, 0x001e0000, btg ? 0u : 0xcu},
        Setting{0x6b54, 1u << 16, btg},
        Setting{0x6b50, 0x03c00000, btg ? 2u : 0u},
        Setting{0x0c6c, 1u << 21, btg},
    };
    const uint32_t zb_tbl = (band == Band::Ghz5 && !calibrating) ? 0xffffffffu : 0xda5a5a5au;
    const bool scoreboard = write_scoreboard(proxy, kWlActive | (calibrating ? kWlRfk : 0));
    const bool gnt = proxy.write32(R_BE_GNT_SW_CTRL, grants.gnt_sw_ctrl);
    const bool plt = proxy.write16(kBtPlt, grants.bt_plt);
    const bool zb = proxy.write32(0xe328, zb_tbl) && proxy.write32(0xe32c, zb_tbl);
    if (scoreboard && gnt && plt && zb && !proxy.failed() &&
        (calibrating || bb_fields(proxy, btg_fields))) return true;
    error = "configure RTL8922A channel coexistence grants failed";
    return false;
}

bool stop_coex(Rtw89Proxy& proxy, std::string& error) {
    // mac_be.c: rtw89_mac_cfg_ctrl_path_v2(false), BT high and WLAN low.
    constexpr uint32_t bt_owner = 0x02800000u | 0x003fc330u | 0x1445u;
    const bool scoreboard = write_scoreboard(proxy, 0);
    const bool grants = proxy.write32(R_BE_GNT_SW_CTRL, bt_owner);
    if (scoreboard && grants) return true;
    error = "release RTL8922A coexistence state failed";
    return false;
}

bool configure_trx_paths(Rtw89Proxy& proxy, std::string& error) {
    // rtw8922a_bb_cfg_txrx_path, RF_AB/2 NSS on PHY0.
    constexpr std::array fields{
        Setting{0x6b54, 0xf, 0}, Setting{0x6b54, 0xf, 3},
        Setting{0x6b50, 0x3c000, 3}, Setting{0x0418, 0x300, 1}, Setting{0x0418, 0x600000, 1},
        Setting{0x0480, 0x3fc0, 4}, Setting{0x0480, 0x1c000, 1}, Setting{0x0480, 0x3800000, 1},
        Setting{0x0474, 0x1c, 1}, Setting{0x0478, 0x1c000, 1}, Setting{0x0478, 0xff000000, 4},
    };
    constexpr std::array<uint32_t, 7> tx_path{
        0x21c86900, 0x00e4e433, 0x39390cc9, 0x4e433240, 0x90cc900e, 0x00240393, 0x201c8600,
    };
    const auto tx = proxy.read32(kTxEnable);
    const bool paused = !proxy.failed() && pause_phy(proxy, tx);
    bool ok = false;
    if (paused) {
        std::array<REGPROXY_OP, tx_path.size()> ops{};
        for (size_t i = 0; i < ops.size(); ++i)
            ops[i] = {0x11a00 + static_cast<uint32_t>(4 * i), tx_path[i], 4, REGPROXY_WRITE, 0};
        ok = write_mask(proxy, kBb + 0x09a4, 0xe0000, 0) && proxy.batch(ops) &&
             bb_fields(proxy, fields) && reset_tssi(proxy);
    }
    const bool resumed = resume_phy(proxy, Band::Ghz2, tx);
    if (ok && resumed) return true;
    error = "RTL8922A TX/RX path or BB reset setup failed";
    return false;
}

bool set_channel(Rtw89Proxy& proxy, const Channel& c, uint8_t cv, const BeBbGain& gain,
                 const BeEfuseGain& efuse, const std::function<bool(std::string&)>& set_tx_power,
                 std::string& error) {
    const auto tx = proxy.read32(kTxEnable);
    if (proxy.failed()) {
        error = "could not read CMAC0 scheduling state";
        return false;
    }
    // rtw8922a_set_channel_help -> set_channel_mac/BB/RF -> set_channel_help.
    const bool ok = pause_phy(proxy, tx) && set_channel_mac(proxy, c) &&
                    set_channel_bb(proxy, c, gain, efuse, error) && set_channel_rf(proxy, c, cv, error) &&
                    set_tx_power(error) && configure_tx_reference(proxy, cv, error);
    const bool resumed = resume_phy(proxy, c.band, tx);
    if (ok && resumed && reload_rfk_slot(proxy, error)) return true;
    if (error.empty()) error = "RTL8922A MAC/BB/RF retune failed";
    if (!resumed) error += ". Could not restore CMAC0/PHY0 after retune";
    return false;
}

} // namespace rtw89
