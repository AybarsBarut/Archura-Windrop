/* RTL8922A phase-1 attach, power and eFuse operations.
 *
 * The register names and ordering here intentionally follow the local rtw89
 * reference copy: rtw8922a.c (rtw8922a_pwr_{on,off}_func), mac_be.c
 * (rtw89_mac_{read,write}_xtal_si_be), and efuse_be.c
 * (rtw89_dump_physical_efuse_map_{ddv,be}).  This stage does not arm HAXI or
 * download firmware; init_dma() owns those operations after efuse_ready_.
 */

#include <iomanip>
#include <sstream>

namespace rtw8922a_power_detail {

// reg.h: power, HAXI and XTAL-SI registers not needed by the DMA code.
inline constexpr uint32_t kSysPwCtrl = 0x0004u;
inline constexpr uint32_t kWllpsCtrl = 0x0090u;
inline constexpr uint32_t kWlResumeCtrl = 0x0094u;
inline constexpr uint32_t kAfeOnCtrl1 = 0x0244u;
inline constexpr uint32_t kAnaParPowMac = 0x0016u;
inline constexpr uint32_t kSysAdiePadPwrCtrl = 0x0018u;
inline constexpr uint32_t kFenRstEnable = 0x0084u;
inline constexpr uint32_t kSysSdioCtrl = 0x0070u;
inline constexpr uint32_t kHciOptCtrl = 0x0074u;
inline constexpr uint32_t kSysIsoCtrl = 0x0000u;
inline constexpr uint32_t kPmcDbgCtrl2 = 0x00ccu;
inline constexpr uint32_t kWlBtPwrCtrl = 0x0068u;
inline constexpr uint32_t kWlanXtalSiCtrl = 0x0270u;
inline constexpr uint32_t kDmacFuncEn = 0x8400u;
inline constexpr uint32_t kCmacShareFuncEn = 0x0e000u;
inline constexpr uint32_t kCmacFuncEn = 0x10000u;

inline constexpr uint32_t kSysChipInfo = 0x00fcu;
inline constexpr uint32_t kChipVerMask = 0x0000f000u; // B_AX_CHIP_VER_MASK
inline constexpr uint32_t kChipIdMask = 0x000000ffu; // B_BE_HW_ID_MASK
inline constexpr uint32_t kVerifyEnvMask = 0x00000300u; // B_BE_VERIFY_ENV_MASK

inline constexpr uint32_t kAfsmWlSus = 1u << 11;
inline constexpr uint32_t kAfsmPcieSus = 1u << 12;
inline constexpr uint32_t kDisWlbtPdnSus = 1u << 18;
inline constexpr uint32_t kReadySysPwr = 1u << 17;
inline constexpr uint32_t kEnWlOn = 1u << 16;
inline constexpr uint32_t kApdmHpdn = 1u << 15;
inline constexpr uint32_t kApfmSwlps = 1u << 10;
inline constexpr uint32_t kApfmOffMac = 1u << 9;
inline constexpr uint32_t kApfnOnMac = 1u << 8;
inline constexpr uint32_t kXtalOffADie = 1u << 22;
inline constexpr uint32_t kDisWlbtLps = 1u << 1;
inline constexpr uint32_t kLpsropCmac0 = 1u << 12;
inline constexpr uint32_t kLpsropCmac1 = 1u << 13;
inline constexpr uint32_t kRegCkMonCk960m = 1u << 28;
inline constexpr uint8_t kPowPcLdoPort0 = 1u << 2;
inline constexpr uint8_t kPowPcLdoPort1 = 1u << 3;
inline constexpr uint32_t kIsoAddaP02pp = 1u << 20;
inline constexpr uint32_t kIsoAddaP12pp = 1u << 21;
inline constexpr uint32_t kPcieForceIbx = 1u << 12;
inline constexpr uint32_t kPlatformEnable = 0x0088u;
inline constexpr uint8_t kPlatformEnBit = 1u << 0;
inline constexpr uint8_t kFenBbIpRstn = 1u << 1;
inline constexpr uint8_t kFenBbPlatRstb = 1u << 0;
inline constexpr uint32_t kPadPdnRfc1 = 1u << 6;
inline constexpr uint32_t kPadPdnRfc0 = 1u << 5;
inline constexpr uint32_t kDmacFuncMask = (1u << 30) | (1u << 29) | (1u << 28) |
    (1u << 27) | (1u << 26) | (1u << 25) | (1u << 24) | (1u << 23) |
    (1u << 22) | (1u << 21) | (1u << 20) | (1u << 19) | (1u << 18) |
    (1u << 17) | (1u << 16) | (1u << 14) | (1u << 11) | (1u << 10) |
    (1u << 9) | (1u << 8);
inline constexpr uint32_t kLtrCtlEn = 1u << 7;
inline constexpr uint32_t kCmacShareMask = (1u << 30) | (1u << 2) | (1u << 1) | 1u;
inline constexpr uint32_t kCmacMask = (1u << 30) | (1u << 29) | (1u << 28) |
    (1u << 8) | (1u << 7) | (1u << 6) | (1u << 5) | (1u << 4) |
    (1u << 3) | (1u << 2) | (1u << 1) | 1u;

inline constexpr uint32_t kHciWlanIoSt = 1u << 31;
inline constexpr uint32_t kHciWlanIoEn = 1u << 28;
inline constexpr uint32_t kHaxiIoSt = 1u << 27;
inline constexpr uint32_t kHaxiBackupRestoreSt = 1u << 26;
inline constexpr uint32_t kHaxiIoEn = 1u << 24;

inline constexpr uint32_t kPwcEv2efS = 1u << 14;
inline constexpr uint32_t kPwcEv2efB = 1u << 15;
inline constexpr uint32_t kIsoEb2core = 1u << 8;
inline constexpr uint32_t kSysonDisPmcrWrmsk = 1u << 2;
inline constexpr uint32_t kBtDisnEn = 1u << 16;
inline constexpr uint32_t kWholeSysPwrSteMask = 0x03ff0000u;
inline constexpr uint32_t kMacSysActive = 0x220u << 16;

inline constexpr uint32_t kEfuseBurst = 1u << 19;
inline constexpr uint32_t kEfuseReady = 1u << 29;
inline constexpr uint32_t kEfuseAddrMask = 0xffffu;
inline constexpr uint32_t kEfuseCvAddr = 0x17c8u; // EF_FV_OFSET_BE_V1 aligned down
inline constexpr uint32_t kEfuseCvByte = 2u;
inline constexpr uint32_t kEfuseSecureSelectorAddr = 0x1580u; // EFUSE_SEC_BE_START
inline constexpr uint32_t kMacAddress = 0x3104u; // rtw8922a_read_efuse_mac_addr
inline constexpr uint32_t kEfuseVcoreAddr = 0x17d4u; // EFUSE_VCORE_PWR_BE aligned down
inline constexpr uint32_t kEfuseDswrAddr = 0x17d8u; // EFUSE_DSWR_V0_86_BE aligned down
inline constexpr size_t kPhysicalEfuseSize = 0x1300u; // rtw8922a_chip_info
inline constexpr size_t kRfLogicalSize = 0x240u; // rtw8922a_efuse_blocks[RF]
inline constexpr uint8_t kRfLogicalPage = 1u;
inline constexpr size_t kRfBoardInfoOffset = 0xc1u; // struct rtw8922a_efuse
inline constexpr size_t kRfRfeTypeOffset = 0xcau; // struct rtw8922a_efuse

inline constexpr uint32_t kXtalCmdPoll = 1u << 31;
inline constexpr uint32_t kXtalChipIdMask = 0x70000000u;
inline constexpr uint32_t kXtalModeMask = 0x03000000u;
inline constexpr uint32_t kXtalBitMask = 0x00ff0000u;
inline constexpr uint32_t kXtalDataMask = 0x0000ff00u;
inline constexpr uint32_t kXtalAddrMask = 0x000000ffu;
inline constexpr uint32_t kXtalNormalWrite = 0u;
inline constexpr uint32_t kXtalNormalRead = 1u;
inline constexpr uint8_t kXtalCv = 0x41u;
inline constexpr uint8_t kXtalChipIdLow = 0xfdu;
inline constexpr uint8_t kXtalChipIdHigh = 0xfeu;
inline constexpr uint8_t kXtalPll = 0xe0u;
inline constexpr uint8_t kXtalPll1 = 0xe1u;
inline constexpr uint8_t kXtalAnaparWl = 0x90u;
inline constexpr uint8_t kXtalWlRfcS0 = 0x80u;
inline constexpr uint8_t kXtalWlRfcS1 = 0x81u;
inline constexpr uint8_t kXtalXrefRf1 = 0x2du;
inline constexpr uint8_t kXtalXrefRf2 = 0x2eu;
inline constexpr uint8_t kXtalSramCtrl = 0xa1u;
inline constexpr uint8_t kXtalSramDis = 1u << 1;

std::string hex_value(uint32_t value, unsigned width = 0) {
    std::ostringstream out;
    out << "0x" << std::hex << std::setfill('0') << std::setw(width) << value;
    return out.str();
}

bool poll(Rtw89Proxy& proxy, uint32_t address, uint32_t mask, uint32_t expected,
          std::chrono::milliseconds timeout, const char* name, std::string& error) {
    const auto deadline = std::chrono::steady_clock::now() + timeout;
    uint32_t value = 0;
    do {
        value = proxy.read32(address);
        if (proxy.failed()) break;
        if ((value & mask) == expected) return true;
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    } while (std::chrono::steady_clock::now() < deadline);
    std::ostringstream out;
    out << name << (proxy.failed() ? " MMIO failed" : " timed out")
        << " (reg " << hex_value(address) << ", value " << hex_value(value)
        << ", mask " << hex_value(mask) << ", expected " << hex_value(expected) << ')';
    error = out.str();
    return false;
}

bool xtal_write(Rtw89Proxy& proxy, uint8_t address, uint8_t value, uint8_t mask,
                std::string& error) {
    const uint32_t command = (static_cast<uint32_t>(address) & kXtalAddrMask) |
        ((static_cast<uint32_t>(value) << 8) & kXtalDataMask) |
        ((static_cast<uint32_t>(mask) << 16) & kXtalBitMask) |
        ((kXtalNormalWrite << 24) & kXtalModeMask) |
        (0u & kXtalChipIdMask) |
        kXtalCmdPoll;
    if (!proxy.write32(kWlanXtalSiCtrl, command)) {
        error = "XTAL-SI write was refused";
        return false;
    }
    return poll(proxy, kWlanXtalSiCtrl, kXtalCmdPoll, 0, std::chrono::milliseconds(50),
                "XTAL-SI write", error);
}

bool xtal_read(Rtw89Proxy& proxy, uint8_t address, uint8_t& value, std::string& error) {
    // mac_be.c: rtw89_mac_read_xtal_si_be.
    const uint32_t command = address | (kXtalNormalRead << 24) | kXtalCmdPoll;
    if (!proxy.write32(kWlanXtalSiCtrl, command)) {
        error = "XTAL-SI read command was refused";
        return false;
    }
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(50);
    do {
        const auto result = proxy.read32(kWlanXtalSiCtrl);
        if (proxy.failed()) break;
        if (!(result & kXtalCmdPoll)) {
            value = static_cast<uint8_t>((result & kXtalDataMask) >> 8);
            return true;
        }
        std::this_thread::sleep_for(std::chrono::microseconds(50));
    } while (std::chrono::steady_clock::now() < deadline);
    error = "XTAL-SI read failed at " + hex_value(address);
    return false;
}

bool power_on_sequence(Rtw89Proxy& proxy, uint8_t cv, std::string& error) {
    using namespace rtw89_regs;
    if (!proxy.clear32(kSysPwCtrl, kAfsmWlSus | kAfsmPcieSus) ||
        !proxy.set32(kSysPwCtrl, kDisWlbtPdnSus) ||
        !proxy.set32(kWllpsCtrl, kDisWlbtLps) ||
        !proxy.clear32(kSysPwCtrl, kApdmHpdn | kApfmSwlps) ||
        !poll(proxy, kSysPwCtrl, kReadySysPwr, kReadySysPwr,
              std::chrono::milliseconds(3000), "system power ready", error) ||
        !proxy.set32(kSysPwCtrl, kEnWlOn) ||
        !proxy.set32(kWlResumeCtrl, kLpsropCmac0 | kLpsropCmac1) ||
        !proxy.set32(kSysPwCtrl, kApfnOnMac) ||
        !poll(proxy, kSysPwCtrl, kApfnOnMac, 0, std::chrono::milliseconds(3000),
              "MAC power-on", error) ||
        !proxy.clear32(kAfeOnCtrl1, kRegCkMonCk960m) ||
        !proxy.set8(kAnaParPowMac, kPowPcLdoPort0 | kPowPcLdoPort1) ||
        !proxy.clear32(kFenRstEnable, kIsoAddaP02pp | kIsoAddaP12pp) ||
        !proxy.set8(kPlatformEnable, kPlatformEnBit) ||
        !proxy.set32(kHciOptCtrl, kHaxiIoEn) ||
        !poll(proxy, kHciOptCtrl, kHaxiIoSt, kHaxiIoSt,
              std::chrono::milliseconds(3000), "HAXI IO power-on", error) ||
        !poll(proxy, kHciOptCtrl, kHaxiBackupRestoreSt, 0,
              std::chrono::milliseconds(3000), "HAXI backup restore", error) ||
        !proxy.set32(kHciOptCtrl, kHciWlanIoEn) ||
        !poll(proxy, kHciOptCtrl, kHciWlanIoSt, kHciWlanIoSt,
              std::chrono::milliseconds(3000), "WLAN IO power-on", error) ||
        !proxy.clear32(kSysSdioCtrl, kPcieForceIbx)) {
        if (error.empty()) error = "RTL8922A power-on register sequence failed";
        return false;
    }

    // rtw8922a_pwr_on_func: XTAL-SI normal writes.  CV controls the A-die
    // isolation step in the upstream implementation.
    if (!xtal_write(proxy, kXtalPll, 0x02, 0x02, error) ||
        !xtal_write(proxy, kXtalPll, 0x01, 0x01, error) ||
        !proxy.set32(kSysAdiePadPwrCtrl, kPadPdnRfc1) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x40, 0x40, error) ||
        !proxy.set32(kSysAdiePadPwrCtrl, kPadPdnRfc0) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x20, 0x20, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x04, 0x04, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x08, 0x08, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x00, 0x10, error) ||
        !xtal_write(proxy, kXtalWlRfcS0, 0xeb, 0xff, error) ||
        !xtal_write(proxy, kXtalWlRfcS1, 0xeb, 0xff, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x01, 0x01, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x02, 0x02, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x00, 0x80, error) ||
        !xtal_write(proxy, kXtalXrefRf1, 0x00, 0x40, error) ||
        !xtal_write(proxy, kXtalXrefRf2, 0x00, 0x40, error) ||
        !xtal_write(proxy, kXtalPll1, 0x40, 0x60, error) ||
        !xtal_write(proxy, kXtalSramCtrl, 0x00, kXtalSramDis, error)) {
        return false;
    }
    if (cv != 0u) {
        if (!proxy.set32(kPmcDbgCtrl2, kSysonDisPmcrWrmsk) ||
            !proxy.set16(kSysIsoCtrl, kIsoEb2core) ||
            !proxy.clear16(kSysIsoCtrl, kPwcEv2efB)) {
            error = "A-die isolation power-on sequence failed";
            return false;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
        if (!proxy.clear16(kSysIsoCtrl, kPwcEv2efS) ||
            !proxy.clear32(kPmcDbgCtrl2, kSysonDisPmcrWrmsk)) {
            error = "A-die isolation power-on sequence failed";
            return false;
        }
    }
    const uint32_t dmac_mask = kDmacFuncMask | kLtrCtlEn; // rtw8922a is PCIe.
    if (!proxy.set32(kDmacFuncEn, dmac_mask) ||
        !proxy.set32(kCmacShareFuncEn, kCmacShareMask) ||
        !proxy.set32(kCmacFuncEn, kCmacMask) ||
        !proxy.set32(kFenRstEnable, (1u << 1) | 1u)) {
        error = "MAC function-enable power-on sequence failed";
        return false;
    }
    return true;
}

bool power_off_sequence(Rtw89Proxy& proxy, std::string& error) {
    using namespace rtw89_regs;
    if (!xtal_write(proxy, kXtalAnaparWl, 0x10, 0x10, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x00, 0x08, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x00, 0x04, error) ||
        !xtal_write(proxy, kXtalWlRfcS0, 0xc6, 0xff, error) ||
        !xtal_write(proxy, kXtalWlRfcS1, 0xc6, 0xff, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x80, 0x80, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x00, 0x02, error) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x00, 0x01, error) ||
        !xtal_write(proxy, kXtalPll, 0x02, 0xff, error) ||
        !xtal_write(proxy, kXtalPll, 0x00, 0xff, error) ||
        !proxy.set32(kFenRstEnable, kIsoAddaP02pp | kIsoAddaP12pp) ||
        !proxy.clear8(kAnaParPowMac, kPowPcLdoPort0 | kPowPcLdoPort1) ||
        !proxy.set32(kSysPwCtrl, kEnWlOn) ||
        !proxy.clear8(kFenRstEnable, kFenBbIpRstn | kFenBbPlatRstb) ||
        !proxy.clear32(kSysAdiePadPwrCtrl, kPadPdnRfc0) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x00, 0x20, error) ||
        !proxy.clear32(kSysAdiePadPwrCtrl, kPadPdnRfc1) ||
        !xtal_write(proxy, kXtalAnaparWl, 0x00, 0x40, error) ||
        !proxy.clear32(kHciOptCtrl, kHaxiIoEn) ||
        !poll(proxy, kHciOptCtrl, kHaxiIoSt, 0, std::chrono::milliseconds(3000),
              "HAXI IO power-off", error) ||
        !poll(proxy, kHciOptCtrl, kHaxiBackupRestoreSt, 0,
              std::chrono::milliseconds(3000), "HAXI backup restore", error) ||
        !proxy.clear32(kHciOptCtrl, kHciWlanIoEn) ||
        !poll(proxy, kHciOptCtrl, kHciWlanIoSt, 0, std::chrono::milliseconds(3000),
              "WLAN IO power-off", error) ||
        !proxy.set32(kSysPwCtrl, kApfmOffMac) ||
        !poll(proxy, kSysPwCtrl, kApfmOffMac, 0, std::chrono::milliseconds(3000),
              "MAC power-off", error) ||
        !proxy.write32(kWllpsCtrl, 0x0000a1b2u) ||
        !proxy.clear32(kSysPwCtrl, kXtalOffADie) ||
        !proxy.set32(kSysPwCtrl, kApfmSwlps) ||
        !proxy.write32(rtw89_regs::R_BE_UDM1, 0)) {
        if (error.empty()) error = "RTL8922A power-off register sequence failed";
        return false;
    }
    return true;
}

bool read_efuse_word(Rtw89Proxy& proxy, uint32_t address, uint32_t& data,
                     std::string& error) {
    const uint32_t command = address & kEfuseAddrMask;
    if (!proxy.write32(rtw89_regs::R_BE_EFUSE_CTRL, command & ~kEfuseReady) ||
        !poll(proxy, rtw89_regs::R_BE_EFUSE_CTRL, kEfuseReady, kEfuseReady,
              std::chrono::milliseconds(1000), "eFuse read", error)) {
        return false;
    }
    data = proxy.read32(rtw89_regs::R_BE_EFUSE_CTRL_1_V1);
    if (proxy.failed()) {
        error = "eFuse data MMIO read failed";
        return false;
    }
    return true;
}

bool read_rf_logical_map(Rtw89Proxy& proxy, std::array<uint8_t, kRfLogicalSize>& logical,
                         std::string& error) {
    std::array<uint8_t, kPhysicalEfuseSize> physical{};
    physical.fill(0xffu);
    for (size_t address = 0; address < physical.size(); address += 4) {
        uint32_t word = 0;
        if (!read_efuse_word(proxy, static_cast<uint32_t>(address), word, error)) return false;
        physical[address] = static_cast<uint8_t>(word);
        physical[address + 1] = static_cast<uint8_t>(word >> 8);
        physical[address + 2] = static_cast<uint8_t>(word >> 16);
        physical[address + 3] = static_cast<uint8_t>(word >> 24);
    }

    // efuse_be.c: rtw89_eeprom_parser_be, with sec_ctrl_efuse_size = 4
    // and the RF block at page 1, offset 0, size 0x240.
    logical.fill(0xffu);
    size_t physical_index = 4;
    while (physical_index + 2 < physical.size()) {
        const uint32_t header = (static_cast<uint32_t>(physical[physical_index]) << 16) |
            (static_cast<uint32_t>(physical[physical_index + 1]) << 8) |
            physical[physical_index + 2];
        if (physical[physical_index] == 0xffu || physical[physical_index + 1] == 0xffu ||
            physical[physical_index + 2] == 0xffu) break;
        physical_index += 3;
        const uint8_t page = static_cast<uint8_t>((header >> 17) & 0x7u);
        const uint16_t block = static_cast<uint16_t>((header >> 4) & 0x1fffu);
        const uint8_t word_enable = static_cast<uint8_t>(header & 0xfu);
        for (unsigned word = 0; word < 4; ++word) {
            if ((word_enable & (1u << word)) != 0u) continue;
            if (physical_index + 1 >= physical.size()) break;
            const size_t logical_index = static_cast<size_t>(block) * 8u + word * 2u;
            if (page == kRfLogicalPage && logical_index < logical.size()) {
                logical[logical_index] = physical[physical_index];
                if (logical_index + 1 < logical.size()) logical[logical_index + 1] = physical[physical_index + 1];
            }
            physical_index += 2;
        }
    }
    return true;
}

} // namespace rtw8922a_power_detail

bool Rtw8922a::attach(std::string& error) {
    using namespace rtw8922a_power_detail;
    if (attached_) {
        error = "RTL8922AE is already attached";
        return false;
    }
    if (!proxy_.open(error)) return false;
    if (proxy_.vendor() != 0x10ecu || proxy_.device() != 0x8922u) {
        std::ostringstream out;
        out << "register proxy holds " << hex_value(proxy_.vendor(), 4) << ':'
            << hex_value(proxy_.device(), 4) << ", expected 10ec:8922";
        error = out.str();
        return false;
    }
    constexpr uint32_t kMinimumBar = 0x100000u;
    if (proxy_.bar_len() < kMinimumBar) {
        error = "RTL8922AE BAR0 is smaller than 1 MiB";
        return false;
    }
    const uint32_t chip_info = proxy_.read32(kSysChipInfo);
    const uint32_t chip_ver = proxy_.read32(rtw89_regs::R_AX_SYS_CFG1);
    const uint32_t power = proxy_.read32(kSysPwCtrl);
    const uint32_t ic_power = proxy_.read32(rtw89_regs::R_BE_IC_PWR_STATE);
    const uint32_t haxi = proxy_.read32(kHciOptCtrl);
    const uint32_t haxi_init = proxy_.read32(rtw89_regs::R_BE_HAXI_INIT_CFG1);
    const uint32_t haxi_stop = proxy_.read32(rtw89_regs::R_BE_HAXI_DMA_STOP1);
    const uint32_t haxi_busy = proxy_.read32(rtw89_regs::R_BE_HAXI_DMA_BUSY1);
    if (proxy_.failed()) {
        error = "RTL8922AE identity/status MMIO read failed";
        return false;
    }
    cv_ = static_cast<uint8_t>((chip_ver & kChipVerMask) >> 12);
    std::ostringstream out;
    out << "rtw8922a: PCI " << hex_value(proxy_.vendor(), 4) << ':'
        << hex_value(proxy_.device(), 4) << " subsystem "
        << hex_value(proxy_.subsystem(), 4) << " BAR0 " << (proxy_.bar_len() / 1024)
        << " KiB chip " << hex_value(chip_info & kChipIdMask, 2)
        << " verify-env " << hex_value((chip_info & kVerifyEnvMask) >> 8, 1)
        << " CV " << static_cast<unsigned>(cv_) << " power " << hex_value(power)
        << " ic-power " << hex_value(ic_power)
        << " HAXI " << hex_value(haxi) << " init " << hex_value(haxi_init)
        << " stop " << hex_value(haxi_stop) << " busy " << hex_value(haxi_busy);
    log(out.str());
    attached_ = true;
    return true;
}

bool Rtw8922a::power_on_and_efuse(std::string& error) {
    using namespace rtw8922a_power_detail;
    if (!attached_) {
        error = "RTL8922AE eFuse stage requires attach";
        return false;
    }
    if (powered_ || efuse_ready_) {
        error = "RTL8922AE power/eFuse stage has already run";
        return false;
    }
    const uint32_t current_power = proxy_.read32(rtw89_regs::R_BE_IC_PWR_STATE);
    if (proxy_.failed()) {
        error = "RTL8922AE IC power-state read failed";
        return false;
    }
    // rtw89_mac_pwr_switch() first drops a warm handoff left by Windows.
    if ((current_power & kWholeSysPwrSteMask) == kMacSysActive &&
        !power_off_sequence(proxy_, error)) {
        return false;
    }
    if (!power_on_sequence(proxy_, cv_, error)) {
        // mac.c: rtw89_mac_pwr_on retries once after power-off for warm handoff.
        log(std::string("rtw8922a: initial power-on failed (") + error +
            "), attempting power-off and retry");
        std::string ignored;
        (void)power_off_sequence(proxy_, ignored);
        error.clear();
        if (!power_on_sequence(proxy_, cv_, error)) {
            const std::string second_error = error;
            std::string off_error;
            const bool powered_off = power_off_sequence(proxy_, off_error);
            error = second_error;
            if (!powered_off && !off_error.empty()) error += "; cleanup: " + off_error;
            return false;
        }
    }
    powered_ = true;

    // efuse_be.c: rtw89_cnv_efuse_state_be(false), then the DDV power-cut
    // setup used by rtw89_dump_physical_efuse_map_ddv_be.
    const auto leave_efuse_mode = [&]() {
        bool ok = true;
        if (cv_ != 0u) {
            const bool iso = proxy_.set16(kSysIsoCtrl, kIsoEb2core);
            const bool back = proxy_.clear16(kSysIsoCtrl, kPwcEv2efB);
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
            const bool side = proxy_.clear16(kSysIsoCtrl, kPwcEv2efS);
            ok = iso && back && side && ok;
        }
        const bool mask = proxy_.clear8(kPmcDbgCtrl2, static_cast<uint8_t>(kSysonDisPmcrWrmsk));
        const bool burst = proxy_.clear32(rtw89_regs::R_BE_EFUSE_CTRL_2_V1, kEfuseBurst);
        const bool bt = proxy_.set32(kWlBtPwrCtrl, kBtDisnEn);
        return mask && burst && bt && ok;
    };
    bool setup_ok = proxy_.clear32(kWlBtPwrCtrl, kBtDisnEn);
    if (setup_ok)
        setup_ok = poll(proxy_, rtw89_regs::R_BE_IC_PWR_STATE, kWholeSysPwrSteMask,
                        kMacSysActive, std::chrono::milliseconds(5), "eFuse state", error);
    if (setup_ok)
        setup_ok = proxy_.set8(kPmcDbgCtrl2, static_cast<uint8_t>(kSysonDisPmcrWrmsk));
    if (setup_ok && cv_ != 0u) {
        setup_ok = proxy_.set16(kSysIsoCtrl, kPwcEv2efS);
        if (setup_ok) {
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
            setup_ok = proxy_.set16(kSysIsoCtrl, kPwcEv2efB) &&
                       proxy_.clear16(kSysIsoCtrl, kIsoEb2core);
        }
    }
    if (setup_ok) setup_ok = proxy_.set32(rtw89_regs::R_BE_EFUSE_CTRL_2_V1, kEfuseBurst);
    if (!setup_ok) {
        const bool restored = leave_efuse_mode();
        if (error.empty()) error = "could not enter RTL8922A eFuse read mode";
        if (!restored) error += "; eFuse cleanup failed";
        std::string ignored;
        const bool powered_off = power_off_sequence(proxy_, ignored);
        if (!powered_off) {
            powered_ = true;
            if (!ignored.empty()) error += "; cleanup: " + ignored;
        } else {
            powered_ = false;
        }
        return false;
    }
    uint32_t cv_word = 0;
    uint32_t secure_word = 0;
    uint32_t vcore_word = 0;
    uint32_t dswr_word = 0;
    std::array<uint8_t, kRfLogicalSize> rf_logical{};
    bool read_ok = read_rf_logical_map(proxy_, rf_logical, error) &&
        read_efuse_word(proxy_, kEfuseSecureSelectorAddr, secure_word, error) &&
        read_efuse_word(proxy_, kEfuseCvAddr, cv_word, error) &&
        read_efuse_word(proxy_, kEfuseVcoreAddr, vcore_word, error) &&
        read_efuse_word(proxy_, kEfuseDswrAddr, dswr_word, error);
    // efuse_be.c: rtw89_parse_phycap_map_be reads the physical DDV region.
    for (size_t offset = 0; read_ok && offset < phycap_.size(); offset += sizeof(uint32_t)) {
        uint32_t word = 0;
        read_ok = read_efuse_word(proxy_, rtw89::kPhyCapAddress + static_cast<uint32_t>(offset),
                                  word, error);
        if (read_ok) std::memcpy(phycap_.data() + offset, &word, sizeof(word));
    }
    const bool restore_ok = leave_efuse_mode();
    if (!read_ok || !restore_ok) {
        if (error.empty()) error = "could not restore RTL8922A eFuse read mode";
        std::string ignored;
        const bool powered_off = power_off_sequence(proxy_, ignored);
        if (!powered_off) {
            powered_ = true;
            if (!ignored.empty()) error += "; cleanup: " + ignored;
        } else {
            powered_ = false;
        }
        return false;
    }

    const uint8_t efuse_cv = static_cast<uint8_t>((cv_word >> (kEfuseCvByte * 8 + 4)) & 0x0fu);
    cv_ = efuse_cv != 0x0fu ? efuse_cv : cv_;
    secure_selector_ = static_cast<uint16_t>(secure_word >> 16);
    std::array<uint8_t, 6> mac{};
    for (size_t i = 0; i < mac.size(); i += 2) {
        const uint16_t value = proxy_.read16(kMacAddress + static_cast<uint32_t>(i));
        mac[i] = static_cast<uint8_t>(value & 0xffu);
        mac[i + 1] = static_cast<uint8_t>(value >> 8);
    }
    if (proxy_.failed()) {
        error = "RTL8922A eFuse MAC MMIO read failed";
        return false;
    }
    mac_addr_ = mac;
    board_info_ = rf_logical[kRfBoardInfoOffset];
    rfe_type_ = rf_logical[kRfRfeTypeOffset];
    std::copy(rf_logical.begin(), rf_logical.end(), rf_efuse_.begin());
    std::ostringstream out;
    out << "rtw8922a: eFuse CV " << static_cast<unsigned>(cv_)
        << " MAC " << std::hex << std::setfill('0') << std::setw(2)
        << static_cast<unsigned>(mac[0]);
    for (size_t i = 1; i < mac.size(); ++i)
        out << ':' << std::setw(2) << static_cast<unsigned>(mac[i]);
    out << " RFE " << hex_value(rf_logical[kRfRfeTypeOffset], 2)
        << " board " << hex_value(rf_logical[kRfBoardInfoOffset], 2)
        << " secure-selector " << hex_value(secure_selector_, 4)
        << " VCORE " << hex_value(vcore_word) << " DSWR " << hex_value(dswr_word);
    log(out.str());
    efuse_ready_ = true;
    return true;
}

bool Rtw8922a::power_off(std::string& error) {
    if (!attached_) {
        error = "RTL8922AE power-off requires attach";
        return false;
    }
    if (!powered_) return true;
    if (!rtw8922a_power_detail::power_off_sequence(proxy_, error)) return false;
    powered_ = false;
    efuse_ready_ = false;
    return true;
}
