// SPDX-License-Identifier: BSD-3-Clause OR GPL-2.0-only
#include "rtw89_gain.h"

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <utility>

namespace rtw89 {
namespace {

constexpr std::uint32_t kPhy0 = 0x20000;
struct RegMask {
    std::uint32_t address;
    std::uint32_t mask;
};

// Tables copied from rtw8922a_set_lna_tia_gain()/set_rpl_gain().  The first
// register in each pair is the 2G (g) table and the second is 5G (a).
constexpr std::array<std::array<std::uint32_t, 2>, kBeLnaGainCount> kLnaReg{{
    {{0x409c, 0x406c}}, {{0x409c, 0x406c}}, {{0x40a0, 0x4070}},
    {{0x40a0, 0x4070}}, {{0x40a4, 0x4074}}, {{0x40a4, 0x4074}},
    {{0x40a8, 0x4078}},
}};
constexpr std::array<std::array<std::uint32_t, 2>, kBeLnaGainCount> kLnaMask{{
    {{0xff00, 0xff}}, {{0xff000000, 0xff0000}}, {{0xff00, 0xff}},
    {{0xff000000, 0xff0000}}, {{0xff00, 0xff}}, {{0xff000000, 0xff0000}},
    {{0xff00, 0xff}},
}};

constexpr std::array<std::array<std::uint32_t, 2>, kBeTiaGainCount> kTiaReg{{
    {{0x4054, 0x4054}}, {{0x4058, 0x4054}},
}};
constexpr std::array<std::array<std::uint32_t, 2>, kBeTiaGainCount> kTiaMask{{
    {{0x07fc0000, 0x1ff}}, {{0x1ff, 0x3fe00}},
}};

constexpr std::array<std::array<std::uint32_t, 2>, kBeLnaGainCount> kLnaOpReg{{
    {{0x40ac, 0x4078}}, {{0x40ac, 0x407c}}, {{0x40ac, 0x407c}},
    {{0x40b0, 0x407c}}, {{0x40b0, 0x407c}}, {{0x40b0, 0x4080}},
    {{0x40b0, 0x4080}},
}};
constexpr std::array<std::array<std::uint32_t, 2>, kBeLnaGainCount> kLnaOpMask{{
    {{0xff00, 0xff000000}}, {{0xff0000, 0xff}}, {{0xff000000, 0xff00}},
    {{0xff, 0xff0000}}, {{0xff00, 0xff000000}}, {{0xff0000, 0xff}},
    {{0xff000000, 0xff00}},
}};

constexpr std::array<std::array<std::uint32_t, 2>, kBeLnaGainCount + 1> kTiaLnaOpReg{{
    {{0x40b4, 0x4080}}, {{0x40b4, 0x4084}}, {{0x40b8, 0x4084}},
    {{0x40b8, 0x4084}}, {{0x40b8, 0x4084}}, {{0x40b8, 0x4088}},
    {{0x40bc, 0x4088}}, {{0x40bc, 0x4088}},
}};
constexpr std::array<std::array<std::uint32_t, 2>, kBeLnaGainCount + 1> kTiaLnaOpMask{{
    {{0xff0000, 0xff000000}}, {{0xff000000, 0xff}}, {{0xff, 0xff00}},
    {{0xff00, 0xff0000}}, {{0xff0000, 0xff000000}}, {{0xff000000, 0xff}},
    {{0xff, 0xff00}}, {{0xff00, 0xff0000}},
}};

constexpr std::array<RegMask, kBeRpl160Count> kRpl160{{
    {0x41e8, 0xff00}, {0x41e8, 0xff0000}, {0x41e8, 0xff000000},
    {0x41ec, 0xff}, {0x41ec, 0xff00}, {0x41ec, 0xff0000},
    {0x41ec, 0xff000000}, {0x41f0, 0xff},
}};
constexpr std::array<RegMask, kBeRpl80Count> kRpl80{{
    {0x41f4, 0xff}, {0x41f4, 0xff00}, {0x41f4, 0xff0000},
    {0x41f4, 0xff000000},
}};
constexpr std::array<RegMask, kBeRpl40Count> kRpl40{{
    {0x41f0, 0xff0000}, {0x41f0, 0xff000000},
}};
constexpr std::array<RegMask, kBeRpl20Count> kRpl20{{{0x41f0, 0xff00}}};

constexpr std::size_t kRxGainAOffset = 0xd4;
constexpr std::size_t kRxGainBOffset = 0xd9;
constexpr std::size_t kRxGain6GAOffset = 0x100 + 4 * (32 + 10);
constexpr std::size_t kRxGain6GBOffset = kRxGain6GAOffset + 8;

std::uint32_t mask_value(std::int32_t value, std::uint32_t mask) {
    if (mask == 0) return 0;
    unsigned shift = 0;
    while (((mask >> shift) & 1u) == 0u) ++shift;
    return (static_cast<std::uint32_t>(value) << shift) & mask;
}

bool masked_write(Rtw89Proxy &proxy, std::uint32_t address,
                  std::uint32_t mask, std::int32_t value) {
    const auto old = proxy.read32(address);
    if (proxy.failed()) return false;
    return proxy.write32(address, (old & ~mask) | mask_value(value, mask));
}

std::int8_t byte_as_s8(std::uint32_t value) {
    return static_cast<std::int8_t>(static_cast<std::uint8_t>(value));
}

bool valid_channel(const Channel &channel, std::string &error) {
    if (channel.band != Band::Ghz2 && channel.band != Band::Ghz5) {
        error = "RTL8922AE BB gain supports only 2.4/5 GHz";
        return false;
    }
    if (channel.band == Band::Ghz2 && channel.width_mhz != 20) {
        error = "RTL8922AE BB gain supports only 2.4 GHz 20 MHz";
        return false;
    }
    if (channel.band == Band::Ghz5 && channel.width_mhz != 20 &&
        channel.width_mhz != 40 && channel.width_mhz != 80) {
        error = "RTL8922AE BB gain supports 5 GHz 20/40/80 MHz";
        return false;
    }
    return true;
}

std::size_t gain_band(const Channel &channel) {
    if (channel.band == Band::Ghz2) return 0;
    if (channel.subband == 1 || (channel.subband == 0 && channel.primary < 100)) return 1;
    if (channel.subband == 3 || (channel.subband == 0 && channel.primary < 149)) return 2;
    return 3;
}

std::size_t bw_type(const Channel &channel) {
    return channel.width_mhz <= 40 ? 0 : 1;
}

template <std::size_t N>
bool write_rpl(Rtw89Proxy &proxy, std::uint32_t path_offset,
               const std::array<RegMask, N> &regs,
               const std::array<std::int8_t, N> &values,
               std::string &error) {
    for (std::size_t i = 0; i < N; ++i) {
        if (!masked_write(proxy, kPhy0 + path_offset + regs[i].address,
                          regs[i].mask, values[i])) {
            error = "could not program RTL8922AE BE RPL gain register";
            return false;
        }
    }
    return true;
}

std::int8_t clamp_s8(std::int32_t value) {
    return static_cast<std::int8_t>(std::clamp(value, -128, 127));
}

std::size_t normal_gain_band(const Channel &channel) {
    if (channel.band == Band::Ghz2) return 1; // 2G OFDM
    return gain_band(channel) + 1; // 5G low/mid/high are offsets 2..4
}

bool apply_normal_cck(Rtw89Proxy &proxy, const BeEfuseGain &efuse, std::size_t path,
                      std::string &error) {
    const auto value = static_cast<int8_t>(-efuse.offset[path][0]);
    const auto fraction = static_cast<std::uint32_t>(value) & 0x3u;
    if (!masked_write(proxy, kPhy0 + 0x672c, 0x0f,
                      fraction ? static_cast<std::int32_t>((0x4u - fraction) << 1) : 0) ||
        !masked_write(proxy, kPhy0 + 0x672c, 0xf0,
                      fraction ? static_cast<std::int32_t>((0x4u - fraction) << 1) : 0)) {
        error = "could not program RTL8922AE CCK gain bias";
        return false;
    }
    const auto shifted = value >> 2;
    const auto rpl = shifted + (fraction ? 1 + 0xdc : 0xdc);
    if (!masked_write(proxy, kPhy0 + 0x6750, 0xff, rpl)) {
        error = "could not program RTL8922AE CCK RPL offset";
        return false;
    }
    return true;
}

bool apply_normal_ofdm(Rtw89Proxy &proxy, const Channel &channel,
                       const BeEfuseGain &efuse, std::size_t path,
                       std::string &error) {
    const auto band = normal_gain_band(channel);
    std::int32_t value = efuse.offset[path][band];
    const std::array<std::uint32_t, 2> rssi_offset{0x40c8, 0x44c8};
    const std::array<std::uint32_t, 2> rssi_tb_bias{0x41f8, 0x45f8};
    const std::array<std::uint32_t, 2> rssi_tb_ext{0x4208, 0x4608};
    const std::array<std::uint32_t, 2> rpl_bias{0x41e8, 0x45e8};
    const std::array<std::uint32_t, 2> rpl_ext{0x41f8, 0x45f8};
    if (!masked_write(proxy, kPhy0 + rssi_offset[path], 0xff000000, value + 0xf8)) {
        error = "could not program RTL8922AE OFDM RSSI offset";
        return false;
    }
    value *= -4;
    const auto v1 = clamp_s8(value);
    value -= v1;
    const auto v2 = clamp_s8(value);
    value -= v2;
    const auto v3 = clamp_s8(value);
    if (!masked_write(proxy, kPhy0 + rpl_bias[path], 0xff, v1) ||
        !masked_write(proxy, kPhy0 + rpl_ext[path], 0xff, v2) ||
        !masked_write(proxy, kPhy0 + rpl_ext[path], 0xff00, v3) ||
        !masked_write(proxy, kPhy0 + rssi_tb_bias[path], 0xff0000, v1) ||
        !masked_write(proxy, kPhy0 + rssi_tb_ext[path], 0xff0000, v2) ||
        !masked_write(proxy, kPhy0 + rssi_tb_ext[path], 0xff000000, v3)) {
        error = "could not program RTL8922AE OFDM RPL/RSSI compensation";
        return false;
    }
    return true;
}

} // namespace

bool decode_bb_gain_be(std::span<const ElmRegister> records, BeBbGain &out,
                       std::string &error) {
    BeBbGain decoded{};
    for (const auto &record : records) {
        const std::uint8_t type = static_cast<std::uint8_t>(record.address);
        const std::uint8_t path_bw = static_cast<std::uint8_t>(record.address >> 8);
        const std::uint8_t path = path_bw & 0x0f;
        const std::uint8_t bw = path_bw >> 4;
        const std::uint8_t band = static_cast<std::uint8_t>(record.address >> 16);
        const std::uint8_t cfg = static_cast<std::uint8_t>(record.address >> 24);
        if (path >= kBeRfPathCount || bw >= kBeGainBwCount || band >= kBeGainBandCount) {
            // This is the same guard as rtw89_phy_config_bb_gain_be(); a bad
            // encoded record is ignored and can never become an MMIO offset.
            continue;
        }
        switch (cfg) {
        case 0:
            if (type == 0) {
                for (std::size_t i = 0; i < 4; ++i)
                    decoded.lna_gain[band][bw][path][i] = byte_as_s8(record.data >> (8 * i));
            } else if (type == 1) {
                for (std::size_t i = 0; i < 3; ++i)
                    decoded.lna_gain[band][bw][path][i + 4] =
                        byte_as_s8(record.data >> (8 * i));
            } else if (type == 2) {
                for (std::size_t i = 0; i < 2; ++i)
                    decoded.tia_gain[band][bw][path][i] = byte_as_s8(record.data >> (8 * i));
            }
            break;
        case 1: {
            const std::uint8_t sub0 = type & 0x0f;
            const std::uint8_t sub1 = type >> 4;
            if (sub1 == 0) {
                decoded.rpl_ofst_20[band][path][0] = byte_as_s8(record.data);
            } else if (sub1 == 1) {
                for (std::size_t i = 0; i < 2; ++i)
                    decoded.rpl_ofst_40[band][path][i] = byte_as_s8(record.data >> (8 * i));
            } else if (sub1 == 2) {
                for (std::size_t i = 0; i < 4; ++i)
                    decoded.rpl_ofst_80[band][path][i] = byte_as_s8(record.data >> (8 * i));
            } else if (sub1 == 3) {
                const std::size_t offset = sub0 == 0 ? 0 : kBeRpl80Count;
                for (std::size_t i = 0; i < kBeRpl80Count; ++i)
                    decoded.rpl_ofst_160[band][path][offset + i] =
                        byte_as_s8(record.data >> (8 * i));
            }
            break;
        }
        case 3:
            if (type == 0) {
                for (std::size_t i = 0; i < 4; ++i)
                    decoded.lna_op1db[band][bw][path][i] = byte_as_s8(record.data >> (8 * i));
            } else if (type == 1) {
                for (std::size_t i = 0; i < 3; ++i)
                    decoded.lna_op1db[band][bw][path][i + 4] =
                        byte_as_s8(record.data >> (8 * i));
            } else if (type == 2) {
                for (std::size_t i = 0; i < 4; ++i)
                    decoded.tia_lna_op1db[band][bw][path][i] =
                        byte_as_s8(record.data >> (8 * i));
            } else if (type == 3) {
                for (std::size_t i = 0; i < 4; ++i)
                    decoded.tia_lna_op1db[band][bw][path][i + 4] =
                        byte_as_s8(record.data >> (8 * i));
            }
            break;
        case 15:
            decoded.direct_writes.push_back({record.address & 0xfffff, record.data});
            break;
        case 2: // BB gain bypass is deliberately ignored by Linux.
        case 4: // eFEM-only extension; no eFEM is selected in this stage.
        default:
            break;
        }
    }
    out = std::move(decoded);
    error.clear();
    return true;
}

bool decode_efuse_gain_be(std::span<const std::uint8_t> rf_logical,
                          BeEfuseGain &out, std::string &error) {
    if (rf_logical.size() < kRxGain6GBOffset + 8) {
        error = "RTL8922AE RF eFuse logical map is too short for RX gain";
        return false;
    }
    BeEfuseGain decoded{};
    bool all_ff = true;
    bool all_zero = true;
    for (std::size_t path = 0; path < kBeRfPathCount; ++path) {
        const auto base = path == 0 ? kRxGainAOffset : kRxGainBOffset;
        // Linux's struct fields are {2g_ofdm, 2g_cck, 5g_low, 5g_mid,
        // 5g_high}; the eight 6G fields follow at fixed struct offsets.
        for (std::size_t i = 0; i < 5; ++i) {
            const auto raw = rf_logical[base + i];
            all_ff = all_ff && raw == 0xff;
            all_zero = all_zero && raw == 0;
            decoded.offset[path][i == 0 ? 1 : i == 1 ? 0 : i] =
                static_cast<std::int8_t>((raw & 0x80u) ? ((raw ^ 0x7fu) + 1u) : raw);
        }
        const auto six_g_base = path == 0 ? kRxGain6GAOffset : kRxGain6GBOffset;
        for (std::size_t i = 0; i < 8; ++i) {
            const auto raw = rf_logical[six_g_base + i];
            all_ff = all_ff && raw == 0xff;
            all_zero = all_zero && raw == 0;
            decoded.offset[path][5 + i] =
                static_cast<std::int8_t>((raw & 0x80u) ? ((raw ^ 0x7fu) + 1u) : raw);
        }
    }
    decoded.offset_valid = !all_ff && !all_zero;
    out = decoded;
    error.clear();
    return true;
}

bool program_bb_gain_be(Rtw89Proxy &proxy, const BeBbGain &gain,
                        const Channel &channel,
                        std::string &error) {
    error.clear();
    if (!valid_channel(channel, error)) return false;
    const auto band = gain_band(channel);
    const auto bw = bw_type(channel);
    const bool is_2g = channel.band == Band::Ghz2;
    for (std::size_t path = 0; path < kBeRfPathCount; ++path) {
        const auto path_offset = static_cast<std::uint32_t>(path * 0x400);
        const auto band_reg = is_2g ? 0u : 1u;
        // Keep Linux's set_lna_tia_gain order: all LNA, all TIA, all LNA
        // op1dB, then all TIA/LNA op1dB.
        for (std::size_t i = 0; i < kBeLnaGainCount; ++i) {
            if (!masked_write(proxy, kPhy0 + path_offset + kLnaReg[i][band_reg],
                              kLnaMask[i][band_reg], gain.lna_gain[band][bw][path][i])) {
                error = "could not program RTL8922AE LNA gain registers";
                return false;
            }
        }
        for (std::size_t i = 0; i < kBeTiaGainCount; ++i) {
            if (!masked_write(proxy, kPhy0 + path_offset + kTiaReg[i][band_reg],
                              kTiaMask[i][band_reg], gain.tia_gain[band][bw][path][i])) {
                error = "could not program RTL8922AE TIA gain registers";
                return false;
            }
        }
        for (std::size_t i = 0; i < kBeLnaGainCount; ++i) {
            if (!masked_write(proxy, kPhy0 + path_offset + kLnaOpReg[i][band_reg],
                              kLnaOpMask[i][band_reg], gain.lna_op1db[band][bw][path][i])) {
                error = "could not program RTL8922AE LNA op1dB registers";
                return false;
            }
        }
        for (std::size_t i = 0; i < kBeLnaGainCount + 1; ++i) {
            if (!masked_write(proxy, kPhy0 + path_offset + kTiaLnaOpReg[i][band_reg],
                              kTiaLnaOpMask[i][band_reg],
                              gain.tia_lna_op1db[band][bw][path][i])) {
                error = "could not program RTL8922AE TIA/LNA op1dB registers";
                return false;
            }
        }
        if (!write_rpl(proxy, path_offset, kRpl160,
                       gain.rpl_ofst_160[band][path], error) ||
            !write_rpl(proxy, path_offset, kRpl80,
                       gain.rpl_ofst_80[band][path], error) ||
            !write_rpl(proxy, path_offset, kRpl40,
                       gain.rpl_ofst_40[band][path], error) ||
            !write_rpl(proxy, path_offset, kRpl20,
                       gain.rpl_ofst_20[band][path], error)) return false;
    }

    return true;
}

bool program_efuse_gain_be(Rtw89Proxy &proxy, const BeEfuseGain &efuse,
                           const Channel &channel, std::string &error) {
    if (!efuse.offset_valid) return true;
    for (std::size_t path = 0; path < kBeRfPathCount; ++path) {
        if (channel.band == Band::Ghz2 && !apply_normal_cck(proxy, efuse, path, error)) return false;
        if (!apply_normal_ofdm(proxy, channel, efuse, path, error)) {
            if (error.empty()) error = "could not program RTL8922AE OFDM gain";
            return false;
        }
    }
    return true;
}

} // namespace rtw89
