// SPDX-License-Identifier: GPL-2.0-only
// RTL8922A sequences derived from Linux rtw89, copyright Realtek Corporation.
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include "rtw8922a.h"
#include "rtw89_elm.h"
#include "rtw89_mac_phy.h"
#include "rtw89_phy_stage.h"
#include "rtw89_rfk.h"

#include <algorithm>
#include <bit>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <iomanip>
#include <optional>
#include <sstream>
#include <thread>
#include <utility>

static_assert(std::endian::native == std::endian::little);

namespace {
using namespace rtw89_regs;
using rtw89::read_le32;
using namespace std::chrono_literals;

uint32_t field(uint32_t value, uint32_t mask) {
    return (value << std::countr_zero(mask)) & mask;
}

uint32_t extract(uint32_t value, uint32_t mask) {
    return (value & mask) >> std::countr_zero(mask);
}

bool update32(Rtw89Proxy& proxy, uint32_t address, uint32_t mask, uint32_t value) {
    const auto old = proxy.read32(address);
    return !proxy.failed() && proxy.write32(address, (old & ~mask) | field(value, mask));
}

bool poll_reg(Rtw89Proxy& proxy, uint32_t address, uint32_t mask, uint32_t expected,
              std::chrono::milliseconds timeout, const char* name, std::string& error) {
    const auto deadline = std::chrono::steady_clock::now() + timeout;
    uint32_t value;
    do {
        value = proxy.read32(address);
        if (proxy.failed()) break;
        if (!invalid_mmio(value) && (value & mask) == expected) return true;
        std::this_thread::sleep_for(1ms);
    } while (std::chrono::steady_clock::now() < deadline);
    std::ostringstream out;
    out << name << (proxy.failed() ? " MMIO failed" : " timed out")
        << " (reg 0x" << std::hex << address << ", value 0x" << value
        << ", mask 0x" << mask << ", expected 0x" << expected << ')';
    error = out.str();
    return false;
}

struct RingRegisters { uint32_t count, index, base; };
// pci.c: rtw89_pci_ch_dma_addr_set_be. CH12 carries FWDL/H2C, CH0 carries data,
// CH8 carries management/action frames.
constexpr RingRegisters fw_regs{R_BE_CH12_TXBD_NUM_V1, R_BE_CH12_TXBD_IDX_V1, R_BE_CH12_TXBD_DESA_L_V1};
constexpr RingRegisters ch0_regs{R_BE_CH0_TXBD_NUM_V1, R_BE_CH0_TXBD_IDX_V1, R_BE_CH0_TXBD_DESA_L_V1};
constexpr RingRegisters ch8_regs{R_BE_CH8_TXBD_NUM_V1, R_BE_CH8_TXBD_IDX_V1, R_BE_CH8_TXBD_DESA_L_V1};
constexpr std::array<RingRegisters, 2> rx_regs{{
    {R_BE_RXQ0_RXBD_NUM_V1, R_BE_RXQ0_RXBD_IDX_V1, R_BE_RXQ0_RXBD_DESA_L_V1},
    {R_BE_RPQ0_RXBD_NUM_V1, R_BE_RPQ0_RXBD_IDX_V1, R_BE_RPQ0_RXBD_DESA_L_V1},
}};

constexpr uint8_t kAwDlPeerMacId = 1;
// RTL8922A places standard receive BA CAM entries after eight dynamic slots.
constexpr uint8_t kFirstStaticBaCamEntry = 8;
// Like the MediaTek backend, keep a few slots clear in a 64-frame BA window.
constexpr uint16_t kMaxAmpduInFlight = 60;

// pci.h: B_BE_HAXI_MST_BUSY. Include the master as well as all channel bits.
constexpr uint32_t dma_busy = B_BE_HAXI_MST_BUSY | DMA_BUSY1_CHECK_BE | B_BE_RXQ0_BUSY_V1 | B_BE_RPQ0_BUSY_V1;

bool setup_pcie_recovery(Rtw89Proxy& proxy) {
    // pci_be.c: rtw89_pci_set_io_rcy_be, PCIE_ENABLE / IO_RCY_ANA_TMR_DEF.
    constexpr uint32_t ana_timer = 0x800;     // PL0_TMR_ANA_172US
    constexpr uint32_t mac_timer = 0x27100;   // PL0_TMR_MAC_1MS
    constexpr uint32_t aux_timer = 0x1e848;   // PL0_TMR_AUX_1MS
    constexpr std::array ana_registers{R_BE_AON_WDT_TMR, R_BE_MDIO_WDT_TMR, R_BE_LA_MODE_WDT_TMR,
        R_BE_WDT_AR_TMR, R_BE_WDT_AW_TMR, R_BE_WDT_W_TMR, R_BE_WDT_B_TMR, R_BE_WDT_R_TMR};
    for (const auto address : ana_registers) {
        if (!proxy.write32(address, ana_timer)) return false;
    }
    return proxy.write32(R_BE_WLAN_WDT_TMR, mac_timer) &&
           proxy.write32(R_BE_AXIDMA_WDT_TMR, mac_timer) &&
           proxy.write32(R_BE_LOCAL_WDT_TMR, aux_timer);
}

bool setup_pcie_power(Rtw89Proxy& proxy, uint8_t cv) {
    // pci_be.c: rtw89_pci_debounce_be, rtw89_pci_ldo_low_pwr_be and
    // rtw89_pci_pcie_setting_be for RTL8922A. core.h: CHIP_CAV is zero.
    if (!proxy.clear32(R_BE_SYS_PAGE_CLK_GATED, B_BE_PCIE_PRST_DEBUNC_PERIOD_MASK) ||
        !proxy.set32(R_BE_SYS_PAGE_CLK_GATED, B_BE_SYM_PRST_DEBUNC_SEL) ||
        !proxy.set32(R_BE_SYS_PW_CTRL, B_BE_PSUS_OFF_CAPC_EN) ||
        !proxy.set32(R_BE_SYS_PAGE_CLK_GATED,
                     B_BE_SOP_OFFPOOBS_PC | B_BE_CPHY_AUXCLK_OP | B_BE_CPHY_POWER_READY_CHK) ||
        !proxy.clear32(R_BE_SYS_SDIO_CTRL, B_BE_PCIE_FORCE_IBX_EN |
                       B_BE_PCIE_DIS_L2_RTK_PERST | B_BE_PCIE_DIS_L2__CTRL_LDO_HCI) ||
        !proxy.clear32(R_BE_L1_2_CTRL_HCILDO, B_BE_PCIE_DIS_L1_2_CTRL_HCILDO) ||
        !proxy.set32(R_BE_PCIE_FRZ_CLK, B_BE_PCIE_EN_AUX_CLK) ||
        !proxy.clear32(R_BE_PCIE_PS_CTRL, B_BE_CMAC_EXIT_L1_EN)) return false;
    return cv == 0 || (proxy.set32(R_BE_EFUSE_CTRL_2_V1, B_BE_R_SYM_AUTOLOAD_WITH_PMC_SEL) &&
                       proxy.set32(R_BE_PCIE_LAT_CTRL, B_BE_SYM_AUX_CLK_SEL));
}

bool disable_pcie_link_power(Rtw89Proxy& proxy, std::string& warning) {
    // pci_be.c: the ASPM, L1SS and CLKREQ disable paths. The BAR proxy cannot
    // verify host PCI configuration, and a native driver can leave these enabled.
    constexpr std::array fields{
        std::pair{R_BE_PCIE_MIX_CFG, B_BE_ASPM_CTRL_L1 | B_BE_L1SUB_ENABLE},
        std::pair{R_BE_PCIE_LAT_CTRL, B_BE_CLK_REQ_LAT_MASK},
        std::pair{R_BE_L1_CLK_CTRL, B_BE_CLK_PM_EN},
    };
    std::ostringstream warn;
    for (const auto& [reg, mask] : fields) {
        const auto before = proxy.read32(reg);
        if (proxy.failed() || invalid_mmio(before)) return false;
        if (!(before & mask)) continue;
        if (!proxy.write32(reg, before & ~mask)) return false;
        const auto after = proxy.read32(reg);
        if (proxy.failed() || invalid_mmio(after)) return false;
        if (after & mask) {
            if (warn.tellp() > 0) warn << "; ";
            warn << "0x" << std::hex << reg << " before=0x" << before << " after=0x" << after;
        }
    }
    if (warn.tellp() > 0) warning = "PCIe link-power bits stayed set: " + warn.str();
    return true;
}

bool setup_pcie_ser(Rtw89Proxy& proxy, uint8_t cv, std::string& warning) {
    // pci_be.c: RTL8922A cut handling in rtw89_pci_ser_setting_be.
    if (!proxy.write32(R_BE_PL1_DBG_INFO, 0) ||
        !proxy.clear32(R_BE_SER_PL1_CTRL, B_BE_PL1_SER_PL1_EN)) return false;

    constexpr uint32_t sources = B_BE_SER_PMU_IMR | B_BE_SER_PM_MASTER_IMR |
        B_BE_SER_LTSSM_IMR | B_BE_SER_PM_CLK_MASK | B_BE_SER_PCLKREQ_ACK_MASK;
    if (cv >= 2) {
        // As on Linux, a stale ISR that fails to clear is diagnostic.
        const auto deadline = std::chrono::steady_clock::now() + 1ms;
        uint32_t isr;
        do {
            isr = proxy.read32(R_BE_REG_PL1_ISR);
            if (proxy.failed() || invalid_mmio(isr)) return false;
        } while (isr && std::chrono::steady_clock::now() < deadline);
        if (isr) {
            std::ostringstream out;
            out << "PCIe SER clear poll timed out, PL1_ISR=0x" << std::hex << isr;
            warning = out.str();
        }
    }
    if (!update32(proxy, R_BE_SER_PL1_CTRL, B_BE_PL1_TIMER_UNIT_MASK, 2)) return false;
    if (cv < 2) return proxy.clear32(R_BE_REG_PL1_MASK, sources | B_BE_SER_L1SUB_IMR);
    return proxy.set32(R_BE_SER_PL1_CTRL, B_BE_PL1_SER_PL1_EN) &&
           update32(proxy, R_BE_REG_PL1_MASK, sources | B_BE_SER_L1SUB_IMR, sources);
}

bool prepare_download(Rtw89Proxy& proxy, std::string& error) {
    // rtw8922a.c: rtw8922a_bb_preinit and bb_mcu0_init_reg.
    // phy.h: rtw89_bbmcu_write32 uses RTW89_BBMCU_ADDR_OFFSET for PHY 0.
    constexpr std::array<std::pair<uint32_t, uint32_t>, 10> bb{{
        {0x6990, 0}, {0x6994, 0}, {0x6998, 0}, {0x6820, 0xfffffffe},
        {0x6800, 0xc0000ffe}, {0x6808, 0x76543210}, {0x6814, 0xbfbfb000},
        {0x6818, 0x0478c009}, {0x6800, 0xc0000fff}, {0x6820, 0xffffffff},
    }};
    error = "failed to configure BBMCU0 and firmware download queues";
    if (!update32(proxy, R_BE_DMAC_SYS_CR32B, B_BE_DMAC_BB_PHY0_MASK, 0x7ff9) ||
        !proxy.clear32(R_BE_FEN_RST_ENABLE, B_BE_FEN_BB_IP_RSTN) ||
        !proxy.clear32(R_BE_FEN_RST_ENABLE, B_BE_FEN_BBPLAT_RSTB) ||
        !proxy.set32(R_BE_FEN_RST_ENABLE, B_BE_FEN_BB_IP_RSTN) ||
        !proxy.clear32(R_BE_FEN_RST_ENABLE, B_BE_BOOT_RDY0) ||
        !proxy.clear32(R_BE_MEM_PWR_CTRL, B_BE_MEM_BBMCU0_DS_V1)) return false;
    std::this_thread::sleep_for(1us);
    for (const auto& [address, value] : bb) {
        if (!proxy.write32(0x30000 + address, value)) return false;
    }

    // mac.c: rtw89_mac_dmac_pre_init and rtw89_mac_dle_init; rtw8922a.c:
    // rtw8922a_dle_mem_pcie[RTW89_QTA_DLFW]. Keep other TX channels stopped.
    constexpr uint32_t dle = B_BE_DLE_WDE_EN | B_BE_DLE_PLE_EN;
    if (!proxy.set32(R_BE_DMAC_TABLE_CTRL, B_BE_DMAC_ADDR_MODE) ||
        !proxy.clear32(R_BE_DMAC_FUNC_EN, dle) ||
        !proxy.set32(R_BE_DMAC_CLK_EN, B_BE_DLE_WDE_CLK_EN | B_BE_DLE_PLE_CLK_EN)) return false;

    // mac_be.c: dle_mix_cfg_be. mac.c: wde_size3_v1 / ple_size3_v1.
    if (!proxy.clear32(R_BE_WDE_PKTBUF_CFG, B_BE_WDE_PAGE_SEL_MASK |
            B_BE_WDE_START_BOUND_MASK | B_BE_WDE_FREE_PAGE_NUM_MASK)) return false;
    const auto ple = proxy.read32(R_BE_PLE_PKTBUF_CFG);
    constexpr uint32_t ple_mask = B_BE_PLE_PAGE_SEL_MASK | B_BE_PLE_START_BOUND_MASK |
                                  B_BE_PLE_FREE_PAGE_NUM_MASK;
    if (proxy.failed() || !proxy.write32(R_BE_PLE_PKTBUF_CFG, (ple & ~ple_mask) |
        field(1, B_BE_PLE_PAGE_SEL_MASK) | field(212992 / 8192, B_BE_PLE_START_BOUND_MASK) |
        field(2928, B_BE_PLE_FREE_PAGE_NUM_MASK))) return false;

    // mac_be.c: wde_quota_cfg_be and ple_quota_cfg_be. mac.c: wde_qt4,
    // wde_qt0_v1 (the SCC WCPU quota override) and ple_qt9.
    constexpr std::array<uint32_t, 5> wde_quota{0, 6, 0, 0, 0};
    constexpr std::array<uint32_t, 13> ple_quota{0, 0, 32, 256, 0, 0, 0, 0, 0, 0, 1, 0, 0};
    for (uint32_t i = 0; i < wde_quota.size(); ++i) {
        const auto quota = wde_quota[i];
        if (!proxy.write32(R_BE_WDE_QTA0_CFG + 4 * i, field(quota, B_BE_WDE_Q0_MIN_SIZE_MASK) |
                           field(quota, B_BE_WDE_Q0_MAX_SIZE_MASK))) return false;
    }
    for (uint32_t i = 0; i < ple_quota.size(); ++i) {
        const auto quota = ple_quota[i];
        if (!proxy.write32(R_BE_PLE_QTA0_CFG + 4 * i, field(quota, B_BE_PLE_Q0_MIN_SIZE_MASK) |
                           field(quota, B_BE_PLE_Q0_MAX_SIZE_MASK))) return false;
    }
    if (!proxy.set32(R_BE_DMAC_FUNC_EN, dle)) return false;
    constexpr uint32_t wde_ready = B_AX_WDE_Q_MGN_INI_RDY | B_AX_WDE_BUF_MGN_INI_RDY;
    constexpr uint32_t ple_ready = B_AX_PLE_Q_MGN_INI_RDY | B_AX_PLE_BUF_MGN_INI_RDY;
    if (!poll_reg(proxy, R_AX_WDE_INI_STATUS, wde_ready, wde_ready, 2ms, "WDE ready", error) ||
        !poll_reg(proxy, R_AX_PLE_INI_STATUS, ple_ready, ple_ready, 2ms, "PLE ready", error)) return false;

    // mac_be.c: hfc_h2c_cfg_be and hfc_func_en_be; mac.c: hfc_prec_cfg_c2.
    if (!proxy.clear32(R_BE_HCI_FC_CTRL, B_BE_HCI_FC_EN | B_BE_HCI_FC_CH12_EN) ||
        !proxy.write32(R_BE_CH_PAGE_CTRL, field(256, B_BE_PREC_PAGE_CH12_V1_MASK)) ||
        !proxy.set32(R_BE_HCI_FC_CTRL, B_BE_HCI_FC_CH12_EN)) return false;
    error.clear();
    return true;
}

bool start_firmware_cpu(Rtw89Proxy& proxy, uint8_t cv) {
    // mac_be.c: rtw89_mac_fwdl_preconfig_be, rtw89_mac_disable_cpu_be,
    // set_cpu_en and wcpu_on (RTL8922A, boot_reason = 0, include_bb = true).
    if (!proxy.clear32(R_BE_FW_AUTO_CAL_DELAY, B_BE_WCPU_FW_DELAY_COUNT_VALID |
            B_BE_WCPU_FW_DELAY_COUNT_MASK) ||
        !proxy.clear32(R_BE_PLATFORM_ENABLE, B_BE_WCPU_EN) ||
        !proxy.set32(R_BE_PLATFORM_ENABLE, B_BE_HOLD_AFTER_RESET) ||
        !proxy.set32(R_BE_PLATFORM_ENABLE, B_BE_WCPU_EN)) return false;
    const auto env = proxy.read32(R_BE_WCPU_FW_CTRL);
    if (proxy.failed() || !proxy.write32(R_BE_WCPU_FW_CTRL, env & B_BE_RUN_ENV_MASK) ||
        !proxy.set32(R_BE_DCPU_PLATFORM_ENABLE, B_BE_DCPU_PLATFORM_EN) ||
        !proxy.write32(R_BE_UDM0, 0) || !proxy.write32(R_BE_HALT_C2H, 0) ||
        !proxy.write32(R_BE_UDM2, 0) ||
        !proxy.set32(R_BE_WCPU_FW_CTRL, B_BE_WLANCPU_FWDL_EN | B_BE_BBMCU0_FWDL_EN)) return false;

    if (!proxy.write32(R_BE_UDM1, 0) || !proxy.write32(R_BE_UDM2, 0) ||
        !proxy.write32(R_BE_BOOT_DBG, 0) || !proxy.write32(R_BE_HALT_H2C, 0) ||
        !proxy.write32(R_BE_HALT_C2H, 0) || !proxy.write32(R_BE_HALT_H2C_CTRL, 0) ||
        !proxy.write32(R_BE_HALT_C2H_CTRL, 0) ||
        !proxy.write32(R_BE_HISR0, B_BE_HALT_C2H_INT) ||
        !proxy.set32(R_BE_SYS_CLK_CTRL, B_BE_CPU_CLK_EN) ||
        !proxy.clear32(R_BE_SYS_CFG5, B_BE_WDT_WAKE_PCIE_EN | B_BE_WDT_WAKE_USB_EN) ||
        !proxy.clear32(R_BE_WCPU_FW_CTRL, B_BE_WDT_PLT_RST_EN | B_BE_WCPU_ROM_CUT_GET) ||
        !proxy.write32(R_BE_SECURE_BOOT_MALLOC_INFO, 0) ||
        !proxy.clear32(R_BE_GPIO_MUXCFG, B_BE_BOOT_MODE) ||
        !update32(proxy, R_BE_WCPU_FW_CTRL, B_BE_WCPU_ROM_CUT_VAL_MASK, cv + 1u) ||
        !proxy.clear16(R_BE_BOOT_REASON, static_cast<uint16_t>(B_BE_BOOT_REASON_MASK))) return false;
    return proxy.clear32(R_BE_PLATFORM_ENABLE, B_BE_WCPU_EN) &&
           proxy.clear32(R_BE_PLATFORM_ENABLE, B_BE_HOLD_AFTER_RESET) &&
           proxy.set32(R_BE_PLATFORM_ENABLE, B_BE_WCPU_EN);
}

}

Rtw8922a::Rtw8922a(Logger logger) : logger_(std::move(logger)) {}
Rtw8922a::~Rtw8922a() { close(); }

void Rtw8922a::log(const std::string& message) {
    if (logger_) logger_(message);
}

#include "rtw8922a_power.inc"

namespace {

std::string tx_trace_hex(std::span<const uint8_t> bytes) {
    std::ostringstream out;
    out << std::hex << std::setfill('0');
    for (const auto byte : bytes) out << std::setw(2) << unsigned(byte);
    return out.str();
}

bool init_rfk_pll(Rtw89Proxy& proxy, std::string& error) {
    using namespace rtw8922a_power_detail;
    // rtw8922a_rfk.c: rtw8922a_rfk_pll_init; mac.h: XTAL_SI_*.
    uint8_t value = 0;
    return xtal_read(proxy, kXtalPll1, value, error) &&
           xtal_write(proxy, kXtalPll1, static_cast<uint8_t>(value | 0xf8), 0xff, error) &&
           xtal_read(proxy, 0xd1, value, error) &&
           xtal_write(proxy, 0xd1, static_cast<uint8_t>(value & ~0x60), 0xff, error) &&
           xtal_read(proxy, 0x16, value, error) &&
           xtal_write(proxy, 0x16, static_cast<uint8_t>(value | 0x38), 0xff, error);
}

struct NctlRmw { uint32_t address, before; };
enum class BusProbes : size_t { Dmac = 1, Bb = 2, Rf = 4 };

// Read these before TX-power setup and again on failure, without acknowledging
// interrupts or accessing the unused CMAC1 register window.
constexpr std::array kBringupMarkers{
    std::pair{"SYS_PW_CTRL", R_BE_SYS_PW_CTRL}, std::pair{"IC_PWR_STATE", R_BE_IC_PWR_STATE},
    std::pair{"FEN_RST_ENABLE", R_BE_FEN_RST_ENABLE}, std::pair{"SYS_CLK_CTRL", R_BE_SYS_CLK_CTRL},
    std::pair{"DMAC_FUNC_EN", R_BE_DMAC_FUNC_EN}, std::pair{"DMAC_CLK_EN", R_BE_DMAC_CLK_EN},
    std::pair{"CMAC0_FUNC_EN", R_BE_CMAC_FUNC_EN},
    std::pair{"FWS1ISR", R_BE_FWS1ISR}, std::pair{"HISR0", R_BE_HISR0},
    std::pair{"HAXI_HISR00", R_BE_HAXI_HISR00}, std::pair{"PCIE_DMA_ISR", R_BE_PCIE_DMA_ISR},
    std::pair{"WCPU_FW_CTRL", R_BE_WCPU_FW_CTRL}, std::pair{"HALT_C2H_CTRL", R_BE_HALT_C2H_CTRL},
    std::pair{"HALT_C2H", R_BE_HALT_C2H},
};

bool append_bringup_markers(Rtw89Proxy& proxy, std::ostringstream& out) {
    std::array<REGPROXY_OP, kBringupMarkers.size()> reads{};
    for (size_t i = 0; i < reads.size(); ++i)
        reads[i] = {kBringupMarkers[i].second, 0, 4, REGPROXY_READ, 0};
    if (!proxy.batch(reads)) {
        out << " markers=unavailable Win32=" << std::dec << GetLastError();
        return false;
    }
    out << std::hex;
    uint32_t halt_ctrl = 0;
    std::optional<uint32_t> halt;
    for (size_t i = 0; i < reads.size(); ++i) {
        const auto address = reads[i].offset;
        const auto value = reads[i].value;
        out << ' ' << kBringupMarkers[i].first << "=0x" << value;
        if (invalid_phy_read(value)) continue;
        if (address == R_BE_FWS1ISR && (value & B_BE_PCIE_RXI300_SLVTOUT_INDIC))
            out << "[PCIe RXI300 slave timeout]";
        if (address == R_BE_HALT_C2H_CTRL) halt_ctrl = value;
        if (address == R_BE_HALT_C2H) halt = value;
    }
    if (halt && (halt_ctrl & B_BE_HALT_C2H_TRIGGER))
        out << " halt_reason=[" << rtw89::firmware_halt_reason(*halt) << ']';
    return true;
}

bool check_mac_phy_bus(Rtw89Proxy& proxy, const char* stage, std::string& error,
                       BusProbes scope, bool stage_ok = true,
                       std::optional<NctlRmw> nctl_rmw = {}) {
    // One read-only proxy request per checkpoint. Read the debug snapshot only on failure.
    std::array<REGPROXY_OP, 4> probes{{
        {R_BE_DMAC_SYS_CR32B, 0, 4, REGPROXY_READ, 0},
        {R_BE_BBCLK, 0, 4, REGPROXY_READ, 0},
        {HWSI_READ_STATUS_PATH0, 0, 4, REGPROXY_READ, 0},
        {HWSI_READ_STATUS_PATH1, 0, 4, REGPROXY_READ, 0},
    }};
    const auto active = std::span(probes).first(static_cast<size_t>(scope));
    const bool probes_read = proxy.batch(active);
    if (stage_ok && probes_read && !proxy.failed() &&
        std::ranges::none_of(active, [](const auto& op) { return invalid_phy_read(op.value); }))
        return true;

    std::ostringstream diagnostic;
    diagnostic << (stage_ok ? "DMAC/BB bus check failed" : "MAC/PHY operation failed")
               << " stage=" << stage << std::hex;
    if (!stage_ok && !error.empty()) diagnostic << " detail=[" << error << ']';
    if ((probes_read && scope == BusProbes::Rf) || proxy.batch(probes)) {
        diagnostic << " 0x842c=0x" << probes[0].value;
        diagnostic << " 0x20000=0x" << probes[1].value
                   << " HWSI0=0x" << probes[2].value << " HWSI1=0x" << probes[3].value;
    } else {
        if (probes_read) diagnostic << " 0x842c=0x" << probes[0].value;
        diagnostic << " full_probes=unavailable";
    }
    if (nctl_rmw)
        diagnostic << " read[0x" << nctl_rmw->address << "]=0x" << nctl_rmw->before;

    append_bringup_markers(proxy, diagnostic);
    diagnostic << std::hex;
    constexpr std::array registers{
        std::pair{"HCI_OPT_CTRL", R_BE_HCI_OPT_CTRL}, std::pair{"WLLPS_CTRL", rtw8922a_power_detail::kWllpsCtrl},
        std::pair{"HAXI_INIT", R_BE_HAXI_INIT_CFG1}, std::pair{"HAXI_STOP", R_BE_HAXI_DMA_STOP1},
        std::pair{"HAXI_BUSY", R_BE_HAXI_DMA_BUSY1},
        std::pair{"WDE_INI_STATUS", R_AX_WDE_INI_STATUS},
        std::pair{"PLE_INI_STATUS", R_AX_PLE_INI_STATUS},
        std::pair{"PCIE_PS_CTRL", R_BE_PCIE_PS_CTRL}, std::pair{"PCIE_MIX_CFG", R_BE_PCIE_MIX_CFG},
        std::pair{"L1_CLK_CTRL", R_BE_L1_CLK_CTRL}, std::pair{"PCIE_LAT_CTRL", R_BE_PCIE_LAT_CTRL},
        std::pair{"PL1_DBG_INFO", R_BE_PL1_DBG_INFO}, std::pair{"SER_PL1_CTRL", R_BE_SER_PL1_CTRL},
        std::pair{"PL1_MASK", R_BE_REG_PL1_MASK}, std::pair{"PL1_ISR", R_BE_REG_PL1_ISR},
        std::pair{"UDM0", R_BE_UDM0}, std::pair{"UDM1", R_BE_UDM1}, std::pair{"UDM2", R_BE_UDM2},
        std::pair{"SER_DBG_INFO", R_BE_SER_DBG_INFO}, std::pair{"DMAC_ERR_ISR", R_BE_DMAC_ERR_ISR},
        std::pair{"CMAC0_ERR_ISR", R_BE_CMAC_ERR_ISR}, std::pair{"TXPWR_ERR_FLAG", R_BE_TXPWR_ERR_FLAG},
        std::pair{"CLK_GCK", R_BE_BBCLK + 0x1008u}, std::pair{"IQK_DPK_RST", R_BE_BBCLK + 0x0c6cu},
        std::pair{"TXRFC", R_BE_BBCLK + 0x0c7cu}, std::pair{"NCTL_CFG", R_BE_BBCLK + 0x8000u},
        std::pair{"NCTL_RW", R_BE_BBCLK + 0x8080u},
    };
    std::array<REGPROXY_OP, registers.size()> snapshot{};
    for (size_t i = 0; i < snapshot.size(); ++i)
        snapshot[i] = {registers[i].second, 0, 4, REGPROXY_READ, 0};
    if (proxy.batch(snapshot)) {
        for (size_t i = 0; i < snapshot.size(); ++i)
            diagnostic << ' ' << registers[i].first << "=0x" << snapshot[i].value;
    } else {
        diagnostic << " snapshot=unavailable";
    }
    error = diagnostic.str();
    return false;
}

bool init_rf_nctl(Rtw89Proxy& proxy, const rtw89::ElmElement& nctl, std::string& error) {
    // phy_be.c: SCC branch of rtw89_phy_preinit_rf_nctl_be.
    constexpr uint32_t R_CLK_GCK = 0x1008, R_IQK_DPK_RST = 0x0c6c, R_TXRFC = 0x0c7c;
    struct Field { uint32_t address, mask, value; };
    constexpr std::array settings{
        Field{0xe464, 0x18000000, 3},  // R_GOTX_IQKDPK_C0
        Field{0xe564, 0x18000000, 3},  // R_GOTX_IQKDPK_C1
        Field{0x2ab8, 0x10000000, 1},  // R_IQKDPK_HC
        Field{R_CLK_GCK, 0x01ffffff, 0x00fffff},
        Field{0x0c60, 0x00000003, 3},  // R_IOQ_IQK_DPK
        Field{R_IQK_DPK_RST, 0x00000001, 1},
        Field{0xe4ac, 0x08000000, 1},  // R_IQK_DPK_PRST
        Field{0xe5ac, 0x08000000, 1},  // R_IQK_DPK_PRST_C1
        Field{R_TXRFC, 0x00e00000, 1},
        Field{0x0c70, 0x00000200, 1},  // B_RX_CFIR_PATH_EN
        Field{0x0c70, 0x00000060, 3},  // B_RX_CFIR_PATH
    };
    if (!check_mac_phy_bus(proxy, "nctl-preinit-before", error, BusProbes::Rf)) return false;
    for (const auto& setting : settings) {
        const auto address = R_BE_BBCLK + setting.address;
        const auto before = proxy.read32(address);
        const NctlRmw rmw{address, before};
        if (proxy.failed() || invalid_phy_read(before))
            return check_mac_phy_bus(proxy, "nctl-preinit-read", error, BusProbes::Rf, false, rmw);
        const auto value = (before & ~setting.mask) | field(setting.value, setting.mask);
        const bool wrote = proxy.write32(address, value);
        if (!check_mac_phy_bus(proxy, "nctl-preinit-write", error, BusProbes::Rf, wrote, rmw))
            return false;
    }
    // phy_be.c: rtw89_phy_preinit_rf_nctl_check_be. Require the readback
    // before loading the calibration table or letting the radio start.
    constexpr uint32_t cfg = R_BE_BBCLK + 0x8000, rw = R_BE_BBCLK + 0x8080;
    constexpr uint32_t check = 4;
    if (!proxy.write32(cfg, 8))
        return check_mac_phy_bus(proxy, "nctl-check-config", error, BusProbes::Rf, false);
    const auto deadline = std::chrono::steady_clock::now() + 100ms;
    uint32_t value;
    unsigned polls = 0;
    do {
        if (!proxy.write32(rw, check))
            return check_mac_phy_bus(proxy, "nctl-check-write", error, BusProbes::Rf, false);
        const auto settled = std::chrono::steady_clock::now() + 10us;
        while (std::chrono::steady_clock::now() < settled) YieldProcessor();
        value = proxy.read32(rw);
        ++polls;
        if (proxy.failed() || invalid_phy_read(value))
            return check_mac_phy_bus(proxy, "nctl-check-read", error, BusProbes::Rf, false,
                                     NctlRmw{rw, value});
    } while (value != check && std::chrono::steady_clock::now() < deadline);
    if (value != check) {
        error = "RF NCTL readiness check timed out after " + std::to_string(polls) + " reads";
        return check_mac_phy_bus(proxy, "nctl-check-timeout", error, BusProbes::Rf, false,
                                 NctlRmw{rw, value});
    }
    const bool loaded = rtw89::apply_bb_table(proxy, nctl.selected_entries, error);
    return check_mac_phy_bus(proxy, "nctl-table", error, BusProbes::Rf, loaded);
}

} // namespace

bool Rtw8922a::stop_dma(std::string& error) {
    auto ops = build_close_ops();
    if (!proxy_.batch(ops)) {
        error = "could not stop HAXI DMA through regproxy";
        return false;
    }
    return poll_reg(proxy_, R_BE_HAXI_DMA_BUSY1, dma_busy, 0, 100ms, "HAXI idle", error);
}

bool Rtw8922a::init_dma(std::string& error) {
    if (!efuse_ready_ || dma_armed_) {
        error = "DMA requires a completed eFuse stage and a fresh DMA session";
        return false;
    }
    std::string link_power_warning;
    if (!disable_pcie_link_power(proxy_, link_power_warning)) {
        error = "could not disable endpoint PCIe ASPM L1, L1SS and CLKREQ";
        return false;
    }
    if (!link_power_warning.empty()) log(link_power_warning);
    const auto close_ops = build_close_ops();
    if (!proxy_.set_close_ops(close_ops)) {
        error = "could not arm regproxy HAXI shutdown";
        return false;
    }
    dma_armed_ = true;
    if (!stop_dma(error)) return false;

    // pci.h TXBD/RXBD carry eight high address bits; pci.c programs
    // rtw89_pci_init_wp_16sel. Restrict all buffers below 4 GiB.
    // 2 * 64 RX buffers + 2 * (64 TX payloads + 2 TXWD pages) + small rings + command buffer.
    pool_ = std::make_unique<DmaPool>();
    constexpr size_t pages = 2 * ring_size + 2 * (ring_size + txwd_pages_per_ring) + 3;
    if (!pool_->init(pages, pages, error, 1ull << 32)) return false;
    fw_ring_ = pool_->alloc(ring_size * sizeof(TxBd), 256);
    command_buffer_ = pool_->alloc_page();
    for (auto& ring : rx_) ring.descriptors = pool_->alloc(ring_size * sizeof(RxBd), 256);

    tx_[0] = {};
    tx_[0].ch_dma = static_cast<uint8_t>(rtw89::TxChannel::Ach0);
    tx_[0].count_reg = ch0_regs.count;
    tx_[0].index_reg = ch0_regs.index;
    tx_[0].base_reg = ch0_regs.base;
    tx_[1] = {};
    tx_[1].ch_dma = static_cast<uint8_t>(rtw89::TxChannel::Ch8MgmtB0);
    tx_[1].count_reg = ch8_regs.count;
    tx_[1].index_reg = ch8_regs.index;
    tx_[1].base_reg = ch8_regs.base;

    for (auto& txr : tx_) {
        txr.descriptors = pool_->alloc(ring_size * sizeof(TxBd), 256);
        if (!txr.descriptors) {
            error = "could not allocate HAXI TXBD ring";
            return false;
        }
        // Each TXBD points to its TXWD directly. The backing pages can be physically disjoint.
        for (auto& page : txr.txwd_pages) {
            page = pool_->alloc_page();
            if (!page) {
                error = "could not allocate HAXI TXWD page";
                return false;
            }
        }
        for (auto& buf : txr.payloads) {
            buf = pool_->alloc_page();
            if (!buf) {
                error = "could not allocate HAXI TX payload page";
                return false;
            }
        }
    }

    if (!fw_ring_ || !command_buffer_ || !rx_[0].descriptors || !rx_[1].descriptors) {
        error = "could not allocate HAXI descriptor rings and the command buffer";
        return false;
    }
    for (auto& ring : rx_) {
        for (size_t i = 0; i < ring.buffers.size(); ++i) {
            auto& buffer = ring.buffers[i];
            buffer = pool_->alloc_page();
            if (!buffer) {
                error = "could not allocate HAXI RX buffer";
                return false;
            }
            const auto bd = pack_rxbd(static_cast<uint16_t>(buffer.size), buffer.pa);
            std::memcpy(ring.descriptors.va + i * sizeof(bd), &bd, sizeof(bd));
        }
    }
    pool_->trim();

    // pci_be.c: rtw89_pci_mode_op_be, rtw89_pci_clr_idx_all_be,
    // rtw89_pci_rst_bdram_be; settings from rtw8922ae.c: rtw8922a_pci_info.
    // Normal packet RX, TX 256B / RX 128B bursts, 256ns WD intervals, eight tags.
    constexpr uint32_t mode_mask = B_BE_RXQ_RXBD_MODE_MASK | B_BE_MAX_TXDMA_MASK |
        B_BE_MAX_RXDMA_MASK | B_BE_CFG_WD_PERIOD_IDLE_MASK | B_BE_CFG_WD_PERIOD_ACTIVE_MASK | B_BE_DMA_MODE_MASK;
    const auto mode = field(2, B_BE_MAX_TXDMA_MASK) | field(1, B_BE_MAX_RXDMA_MASK) |
        field(1, B_BE_CFG_WD_PERIOD_IDLE_MASK) | field(1, B_BE_CFG_WD_PERIOD_ACTIVE_MASK);
    const auto init = proxy_.read32(R_BE_HAXI_INIT_CFG1);
    if (proxy_.failed() ||
        !setup_pcie_recovery(proxy_) ||
        !proxy_.set32(R_BE_HCI_OPT_CTRL, BIT_WAKE_CTRL_V1) ||
        !proxy_.set32(R_BE_HAXI_DMA_STOP1, B_BE_STOP_WPDMA) ||
        !proxy_.write32(R_BE_HAXI_INIT_CFG1, (init & ~mode_mask) | mode) ||
        !update32(proxy_, R_BE_HAXI_EXP_CTRL_V1, B_BE_MAX_TAG_NUM_MASK, 7) ||
        !proxy_.write32(R_BE_TXBD_RWPTR_CLR1, B_BE_CLR_ALL_IDX_MASK) ||
        !proxy_.write32(R_BE_RXBD_RWPTR_CLR1_V1, B_BE_CLR_RXQ0_IDX | B_BE_CLR_RPQ0_IDX)) {
        error = "could not configure HAXI ring mode";
        return false;
    }

    // pci.c: rtw89_pci_reset_trx_rings for group_bd_addr = false.
    const auto program = [&](RingRegisters regs, DmaBuf buf) {
        return proxy_.write16(regs.count, ring_size) &&
               proxy_.write32(regs.base, static_cast<uint32_t>(buf.pa)) &&
               proxy_.write32(regs.base + 4, 0);
    };
    if (!program(fw_regs, fw_ring_) ||
        !program({tx_[0].count_reg, tx_[0].index_reg, tx_[0].base_reg}, tx_[0].descriptors) ||
        !program({tx_[1].count_reg, tx_[1].index_reg, tx_[1].base_reg}, tx_[1].descriptors)) {
        error = "could not program HAXI TX rings";
        return false;
    }
    for (size_t i = 0; i < rx_.size(); ++i) {
        if (!program(rx_regs[i], rx_[i].descriptors) || !proxy_.write16(rx_regs[i].index, ring_size - 1)) {
            error = "could not program HAXI RX rings";
            return false;
        }
    }
    for (uint32_t i = 0; i < 16; i += 4) {
        if (!proxy_.write32(R_BE_WP_ADDR_H_SEL0_3_V1 + i,
             i | ((i + 1) << 8) | ((i + 2) << 16) | ((i + 3) << 24))) {
            error = "could not configure HAXI high address selectors";
            return false;
        }
    }
    if (!proxy_.set32(R_BE_HAXI_INIT_CFG1, B_BE_SET_BDRAM_BOUND)) {
        error = "could not initiate HAXI BDRAM reset";
        return false;
    }
    if (!poll_reg(proxy_, R_BE_HAXI_INIT_CFG1, B_BE_SET_BDRAM_BOUND, 0, 500ms, "HAXI BDRAM reset", error)) {
        return false;
    }

    const auto stopped = proxy_.read32(R_BE_HAXI_INIT_CFG1);
    std::string ser_warning;
    if (proxy_.failed() || !setup_pcie_power(proxy_, cv_) ||
        !setup_pcie_ser(proxy_, cv_, ser_warning)) {
        error = "could not configure RTL8922AE PCIe power and SER";
        return false;
    }
    if (!ser_warning.empty()) log(ser_warning);
    MemoryBarrier();
    if (!proxy_.set32(R_BE_HCI_FUNC_EN, B_BE_HCI_TXDMA_EN | B_BE_HCI_RXDMA_EN) ||
        !proxy_.clear32(R_BE_HAXI_DMA_STOP1, B_BE_STOP_CH12) ||
        !update32(proxy_, R_BE_HAXI_MST_WDT_TIMEOUT_SEL_V1, B_BE_HAXI_MST_WDT_TIMEOUT_SEL_MASK, 4) ||
        !proxy_.write32(R_BE_HAXI_INIT_CFG1,
             (stopped & ~B_BE_STOP_AXI_MST) | B_BE_RXDMA_EN | B_BE_TXDMA_EN)) {
        error = "could not enable HAXI command and RX DMA";
        return false;
    }
    dma_ready_ = true;
    log("HAXI FWDL/H2C (CH12), CH0, CH8, RXQ and RPQ rings programmed below 4 GiB");
    return true;
}

bool Rtw8922a::submit_command(std::span<const uint8_t> packet, bool download, std::string& error) {
    // pci.c: rtw89_pci_fwcmd_submit and rtw89_pci_tx_bd_ring_update.
    // One in-flight command allows one page to be reused after hardware consumption.
    if (packet.empty() || packet.size() + sizeof(FwTxd) > command_buffer_.size) {
        error = "invalid HAXI firmware command length";
        return false;
    }
    const auto txd = pack_fw_txd(static_cast<uint16_t>(packet.size()), download);
    const auto bd = pack_txbd(static_cast<uint16_t>(packet.size() + sizeof(txd)), command_buffer_.pa);
    std::memcpy(command_buffer_.va, &txd, sizeof(txd));
    std::memcpy(command_buffer_.va + sizeof(txd), packet.data(), packet.size());
    std::memcpy(fw_ring_.va + fw_write_ * sizeof(bd), &bd, sizeof(bd));
    MemoryBarrier();
    fw_write_ = static_cast<uint16_t>((fw_write_ + 1) % ring_size);
    if (!proxy_.write16(fw_regs.index, fw_write_)) {
        error = "could not advance HAXI CH12 producer index";
        return false;
    }
    return poll_reg(proxy_, fw_regs.index, TXBD_HW_IDX_MASK, field(fw_write_, TXBD_HW_IDX_MASK),
                    1000ms, "HAXI CH12 completion", error);
}

bool Rtw8922a::load_firmware(const std::filesystem::path& fw_dir, std::string& error) {
    if (!dma_ready_) {
        error = "firmware download requires a completed DMA stage";
        return false;
    }
    if (fw_started_) {
        error = "firmware download was already started in this DMA session";
        return false;
    }
    // efuse_be.c: rtw89_efuse_read_fw_secure_be. A programmed selector
    // needs hardware-specific signature selection from the firmware's MSS pool.
    if (secure_selector_ != 0xffff) {
        error = "firmware download with a programmed secure-boot selector is unsupported";
        return false;
    }

    rtw89::FirmwareImage image;
    if (rtw89::select_firmware_for_cv(fw_dir, cv_, image, &error) != rtw89::FirmwareError::None) {
        return false;
    }
    rtw89::FirmwareImage bb;
    if (rtw89::parse_bbmcu0(image, bb, &error) != rtw89::FirmwareError::None) return false;
    fw_started_ = true;
    if (!prepare_download(proxy_, error)) return false;
    if (!start_firmware_cpu(proxy_, cv_)) {
        error = "could not enable RTL8922A firmware download mode";
        return false;
    }

    // fw.c: __rtw89_fw_download, rtw89_fw_download_suit and
    // rtw89_fw_download_hdr/main. The header travels as H2C, then raw section
    // slices use the FWDL packet type on the same TX ring.
    const auto download = [&](const rtw89::FirmwareImage& suit, uint32_t done_mask, const char* cpu) {
        if (!poll_reg(proxy_, R_BE_WCPU_FW_CTRL, B_BE_H2C_PATH_RDY, B_BE_H2C_PATH_RDY,
                      1000ms, "WCPU H2C path", error)) return false;
        std::vector<uint8_t> header;
        if (rtw89::build_fwdl_h2c_header(suit, 0, header, &error) != rtw89::FirmwareError::None ||
            !submit_command(header, false, error) ||
            !poll_reg(proxy_, R_BE_WCPU_FW_CTRL, B_BE_DLFW_PATH_RDY, B_BE_DLFW_PATH_RDY,
                      1000ms, "WCPU FWDL path", error)) return false;
        if (!proxy_.write32(R_BE_HALT_H2C_CTRL, 0) || !proxy_.write32(R_BE_HALT_C2H_CTRL, 0)) {
            error = "could not clear firmware halt controls";
            return false;
        }
        for (const auto& chunk : suit.chunks) {
            if (!submit_command(suit.bytes_at(chunk.payload_offset, chunk.size), true, error)) return false;
        }
        return poll_reg(proxy_, R_BE_WCPU_FW_CTRL, done_mask, 0, 1000ms, cpu, error);
    };
    // fw.c: rtw89_fw_download_suit, RTL8922A normal firmware only.
    if (!proxy_.write32(R_BE_SECURE_BOOT_MALLOC_INFO, 0x20248000)) {
        error = "could not configure RTL8922A firmware download allocation";
        return false;
    }
    if (!download(image, B_BE_WLANCPU_FWDL_EN, "WCPU firmware download") ||
        !download(bb, B_BE_BBMCU0_FWDL_EN, "BBMCU0 firmware download")) return false;
    std::this_thread::sleep_for(5ms);
    // mac_be.c: fwdl_get_status_be, raw status 3 is WCPU firmware init ready.
    if (!poll_reg(proxy_, R_BE_WCPU_FW_CTRL, B_BE_WCPU_FWDL_STATUS_MASK,
                  field(3, B_BE_WCPU_FWDL_STATUS_MASK), 1000ms, "WCPU firmware init", error)) return false;
    std::ostringstream out;
    out << image.source.filename().string() << " WCPU firmware "
        << unsigned(image.major_version) << '.' << unsigned(image.minor_version) << '.'
        << unsigned(image.sub_version) << '.' << unsigned(image.subindex)
        << " (commit " << std::hex << image.commit_id << std::dec
        << ", command version " << image.command_version << ", CV " << unsigned(image.selected_cv) << ')';
    log(out.str());
    if (!wait_for_log_ack(error)) return false;
    firmware_ = std::move(image);
    return true;
}

bool Rtw8922a::wait_for_log_ack(std::string& error) {
    // fw.c: rtw89_fw_h2c_fw_log. Keep firmware log components disabled.
    constexpr std::array<uint8_t, 12> payload{4, 2};
    if (!send_h2c({H2C_CAT_MAC, H2C_CL_FW_INFO, H2C_FUNC_LOG_CFG, payload, false, true}, error))
        return false;
    log("matched MAC log-config C2H done ACK on RXQ (HAXI DMA round-trip)");
    return true;
}

bool Rtw8922a::send_h2c(const rtw89::H2cCommand& command, std::string& error) {
    // fw.c: rtw89_h2c_pkt_set_hdr; fw.h: fwcmd_hdr, rtw89_c2h_{rev,done}_ack.
    constexpr uint32_t seq_mask = 0xff000000;
    constexpr uint32_t command_mask = H2C_HDR_CAT | H2C_HDR_CLASS | H2C_HDR_FUNC;
    constexpr uint32_t receive_seq_mask = 0xff0000;
    constexpr size_t header_size = 8;
    if (command.payload.size() > H2C_HDR_TOTAL_LEN - header_size ||
        command.payload.size() + header_size + sizeof(FwTxd) > command_buffer_.size) {
        error = "H2C payload exceeds the CH12 command buffer";
        return false;
    }
    const auto id = field(command.category, H2C_HDR_CAT) | field(command.cls, H2C_HDR_CLASS) |
                    field(command.function, H2C_HDR_FUNC);
    const auto seq = h2c_seq_++;
    std::vector<uint8_t> packet(header_size + command.payload.size());
    const std::array header{id | field(seq, seq_mask),
        static_cast<uint32_t>(packet.size()) | (command.receive_ack ? H2C_HDR_REC_ACK : 0u) |
        (command.done_ack ? H2C_HDR_DONE_ACK : 0u)};
    std::memcpy(packet.data(), header.data(), header_size);
    std::ranges::copy(command.payload, packet.begin() + header_size);
    const auto name = [&] {
        std::ostringstream msg;
        msg << "H2C " << std::hex << unsigned(command.category) << '/' << unsigned(command.cls)
            << '/' << unsigned(command.function) << std::dec << " seq " << unsigned(seq);
        return msg.str();
    };
    bool received = !command.receive_ack;
    bool done = !command.done_ack;
    bool responded = !command.response;
    uint8_t status = 0;
    const C2hHandler handler = [&](std::span<const uint8_t> c2h) {
        if (status) return;
        const auto info = read_le32(c2h.data());
        constexpr auto info_class = RTW89_C2H_HDR_W0_CATEGORY | RTW89_C2H_HDR_W0_CLASS;
        if ((info & info_class) == H2C_CAT_MAC && c2h.size() >= 12) {
            const auto ack = read_le32(c2h.data() + 8);
            const auto func = extract(info, RTW89_C2H_HDR_W0_FUNC);
            if ((ack & command_mask) == id) {
                if (func == 0 && extract(ack, receive_seq_mask) == seq) received = true;
                if (func == 1 && extract(ack, RTW89_C2H_DONE_ACK_W2_H2C_SEQ) == seq) {
                    done = true;
                    status = static_cast<uint8_t>(extract(ack, RTW89_C2H_DONE_ACK_W2_H2C_RETURN));
                }
            }
        }
        if (!responded && !status) {
            if (const auto result = command.response(c2h)) {
                responded = true;
                status = *result;
            }
        }
    };

    // Start the firmware-response clock after CH12 accepts the descriptor.
    if (!submit_command(packet, false, error)) {
        error = name() + ": " + error;
        return false;
    }
    const auto deadline = std::chrono::steady_clock::now() + command.timeout;
    while (!received || !done || !responded) {
        if (!drain_rx(nullptr, {}, {}, handler, error)) return false;
        if (status || (received && done && responded)) break;
        if (std::chrono::steady_clock::now() >= deadline) {
            error = "timed out waiting for " + name();
            return false;
        }
        std::this_thread::sleep_for(1ms);
    }
    if (status) {
        error = name() + " returned status " + std::to_string(status);
        return false;
    }
    return true;
}

bool Rtw8922a::release_tx_rpp(const rtw89::RppInfo& rpp) {
    // pci.c correlates releases by DMA channel (from QSEL) and PCIe WP sequence.
    const auto ring_index = rtw89::tx_release_ring(rpp.qsel);
    if (!ring_index) return false;
    auto& ring = tx_[*ring_index];
    if (!ring.releases.release(rpp.seq)) return false;
    const auto bulk = ring.bulk[rpp.seq];

    ++tx_stats_.released;
    switch (rpp.tx_status) {
    case 0:
        ++tx_stats_.ok;
        if (ring.no_ack[rpp.seq]) ++tx_stats_.no_ack_ok;
        else ++tx_stats_.ack_requested_ok;
        break;
    case 1: ++tx_stats_.retry_fail; break;
    case 2: ++tx_stats_.lifetime_drop; break;
    case 3: ++tx_stats_.macid_drop; break;
    default: ++tx_stats_.other_fail; break;
    }
    if (bulk.generation) {
        if (rpp.tx_status == 1) ++tx_stats_.bulk_retry_fail;
        tx_stats_.bulk_vht_acked += bulk.vht && rpp.tx_status == 0;
        tx_stats_.ampdu_acked += bulk.ampdu && rpp.tx_status == 0;
        const auto previous_rate = bulk_rate_.rate();
        bulk_rate_.note(bulk.generation, rpp.tx_status == 0);
        tx_stats_.bulk_current_rate = bulk_rate_.rate();
        tx_stats_.bulk_rate_upshifts += bulk_rate_.rate() > previous_rate;
        tx_stats_.bulk_rate_fallbacks += bulk_rate_.rate() < previous_rate;
    }
    tx_stats_.amsdu_acked += bulk.amsdu && rpp.tx_status == 0;
    return true;
}

void Rtw8922a::reset_bulk_rate() {
    bulk_peer_.reset();
    bulk_rate_.reset();
    tx_stats_.bulk_current_rate = bulk_rate_.rate();
}

bool Rtw8922a::note_awdl_peer_rates(const rtw89::MacAddress& peer, bool ht_rates, uint8_t vht_streams,
                                   uint8_t ampdu_density) {
    auto entry = std::ranges::find(peer_rates_, peer, &PeerRates::address);
    if (entry == peer_rates_.end()) {
        entry = peer_rates_.begin() + next_peer_rates_;
        next_peer_rates_ = (next_peer_rates_ + 1) % peer_rates_.size();
    } else {
        // Separate AWDL actions can advertise different capability TLVs.
        ht_rates = ht_rates || entry->ht_rates;
        vht_streams = std::max(vht_streams, entry->vht_streams);
        ampdu_density = std::max(ampdu_density, entry->ampdu_density);
        if (entry->ht_rates == ht_rates && entry->vht_streams == vht_streams &&
            entry->ampdu_density == ampdu_density) return false;
    }
    *entry = {peer, ht_rates, vht_streams, ampdu_density};
    if (bulk_peer_ == peer && channel_) {
        bulk_rate_.set_peer_modes(ht_rates, channel_->width_mhz == 80 ? vht_streams : 0);
        tx_stats_.bulk_current_rate = bulk_rate_.rate();
    }
    return true;
}

bool Rtw8922a::bulk_frame_candidate(std::span<const uint8_t> frame,
                                    const rtw89::TxDescInfo& info) const {
    return frame.size() >= 1000 && channel_->band == rtw89::Band::Ghz5 &&
           info.ch_dma == static_cast<uint8_t>(rtw89::TxChannel::Ach0) &&
           info.data_rate == rtw89::HwRateV1::Ofdm12 && !info.no_ack &&
           (frame[1] & 3u) == 0 && bssid_ == rtw89::kAwdlBssid &&
           std::memcmp(frame.data() + 10, mac_addr_.data(), mac_addr_.size()) == 0 &&
           std::memcmp(frame.data() + 16, bssid_.data(), bssid_.size()) == 0;
}

bool Rtw8922a::begin_tx_ba(const rtw89::MacAddress& peer, uint16_t window, std::string& error) {
    using namespace rtw89::mac;
    if (!channel_ || channel_->width_mhz != 80 || !window || tx_ba_window_) {
        error = "TX Block Ack requires an idle peer role on an AWDL 80 MHz channel";
        return false;
    }
    const auto caps = std::ranges::find(peer_rates_, peer, &PeerRates::address);
    if (caps == peer_rates_.end() || (!caps->ht_rates && !caps->vht_streams)) {
        error = "the peer did not advertise a supported HT or VHT data rate";
        return false;
    }
    if (!wait_for_tx_idle("TX Block Ack setup", error)) return false;
    if (!ensure_ba_peer(peer, error)) return false;

    const auto ampdu = build_ampdu_cmac_tbl_g7(kAwDlPeerMacId, window);
    if (!send_h2c({1, 5, 0x11, ampdu, false, true}, error)) {
        std::string cleanup_error;
        if (!release_unused_ba_peer(cleanup_error)) error += "; peer role cleanup: " + cleanup_error;
        return false;
    }
    tx_ba_density_ = caps->ampdu_density;
    tx_ba_min_rate_ = caps->ht_rates ? rtw89::HwRateV1::HtMcs0 + awdl::kRateMcs[1] :
                                      rtw89::HwRateV1::VhtNss1Mcs0;
    tx_ba_window_ = std::min(window, kMaxAmpduInFlight);
    return true;
}

bool Rtw8922a::ensure_ba_peer(const rtw89::MacAddress& peer, std::string& error) {
    using namespace rtw89::mac;
    if (!mac_phy_ready_ || !channel_ || channel_->band != rtw89::Band::Ghz5 ||
        bssid_ != rtw89::kAwdlBssid || (peer[0] & 1u) || peer == mac_addr_) {
        error = "Block Ack requires a unicast AWDL peer on 5 GHz";
        return false;
    }
    // TX and RX agreements for one peer use the same address CAM and MACID.
    if (ba_peer_) {
        if (ba_peer_ready_ && *ba_peer_ == peer) return true;
        error = "the firmware Block Ack peer role is already occupied";
        return false;
    }

    const auto pause = build_macid_pause_sleep_h2c(kAwDlPeerMacId, false);
    const auto role = build_role_maintain_h2c(kAwDlPeerMacId, false, NetType::AdHoc);
    const auto cmac = build_default_cmac_tbl_g7(kAwDlPeerMacId, true);
    const auto dmac = build_default_dmac_tbl_v2(kAwDlPeerMacId);
    const auto join = build_join_info_v1_h2c(kAwDlPeerMacId, false, NetType::AdHoc);
    const auto cam = build_peer_addr_cam_v0_h2c(mac_addr_, peer, bssid_, true);
    if (!send_h2c({1, 9, 0x28, pause, true, false}, error) ||
        !send_h2c({1, 8, 4, role, false, true}, error)) return false;
    ba_peer_ = peer;
    if (!send_h2c({1, 5, 0x11, cmac, false, true}, error) ||
        !send_h2c({1, 5, 0x0c, dmac, false, false}, error) ||
        !send_h2c({1, 8, 0, join, false, true}, error) ||
        !send_h2c({1, 6, 0, cam, false, true}, error)) {
        std::string cleanup_error;
        if (!release_unused_ba_peer(cleanup_error)) error += "; peer role cleanup: " + cleanup_error;
        return false;
    }
    ba_peer_ready_ = true;
    return true;
}

bool Rtw8922a::release_unused_ba_peer(std::string& error) {
    using namespace rtw89::mac;
    if (!ba_peer_ || tx_ba_window_ || std::ranges::any_of(rx_ba_tids_, [](bool active) { return active; }))
        return true;
    ba_peer_ready_ = false;

    const auto join = build_join_info_v1_h2c(kAwDlPeerMacId, true, NetType::AdHoc);
    const auto cam = build_peer_addr_cam_v0_h2c(mac_addr_, *ba_peer_, bssid_, false);
    const auto role = build_role_maintain_h2c(kAwDlPeerMacId, true, NetType::AdHoc);
    if (!send_h2c({1, 8, 0, join, false, true}, error) ||
        !send_h2c({1, 6, 0, cam, false, true}, error) ||
        !send_h2c({1, 8, 4, role, false, true}, error)) return false;
    ba_peer_.reset();
    return true;
}

bool Rtw8922a::end_tx_ba(std::string& error) {
    if (tx_ba_window_) {
        if (!wait_for_tx_idle("TX Block Ack teardown", error)) return false;
        tx_ba_window_ = 0;
    }
    return release_unused_ba_peer(error);
}

bool Rtw8922a::begin_rx_ba(const rtw89::MacAddress& peer, uint8_t tid, uint16_t ssn,
                           uint16_t window, std::string& error) {
    if (tid >= rx_ba_tids_.size() || !window || window > 64 || ssn >= 4096) {
        error = "unsupported RX Block Ack parameters";
        return false;
    }
    if (!ensure_ba_peer(peer, error)) return false;
    const auto cam = rtw89::mac::build_rx_ba_cam_v1(
        kAwDlPeerMacId, kFirstStaticBaCamEntry + tid, tid, ssn, window, true);
    if (!send_h2c({1, 0x0c, 1, cam, false, true}, error)) {
        std::string cleanup_error;
        if (!release_unused_ba_peer(cleanup_error)) error += "; peer role cleanup: " + cleanup_error;
        return false;
    }
    rx_ba_tids_[tid] = true;
    return true;
}

bool Rtw8922a::end_rx_ba(uint8_t tid, std::string& error) {
    if (tid >= rx_ba_tids_.size() || !rx_ba_tids_[tid]) return true;
    const auto cam = rtw89::mac::build_rx_ba_cam_v1(
        kAwDlPeerMacId, kFirstStaticBaCamEntry + tid, tid, 0, 0, false);
    if (!send_h2c({1, 0x0c, 1, cam, false, true}, error)) return false;
    rx_ba_tids_[tid] = false;
    return release_unused_ba_peer(error);
}

bool Rtw8922a::end_all_ba(std::string& error) {
    if (!end_tx_ba(error)) return false;
    for (uint8_t tid = 0; tid < rx_ba_tids_.size(); ++tid) {
        if (!end_rx_ba(tid, error)) return false;
    }
    return true;
}

bool Rtw8922a::service_firmware_halt(uint32_t control, std::string& error) {
    if (proxy_.failed()) {
        error = "could not read WCPU halt mailbox control";
        return false;
    }
    if (!(control & B_BE_HALT_C2H_TRIGGER)) return true;

    // Capture the fault before releasing the firmware-owned mailbox, as in
    // rtw89_mac_get_err_status and rtw89_pci_recognize_intrs_v2.
    constexpr std::array addresses{R_BE_HALT_C2H, R_BE_UDM0, R_BE_UDM1, R_BE_UDM2,
                                   R_BE_SER_DBG_INFO, R_BE_HISR0, R_BE_HAXI_HISR00, R_BE_PCIE_DMA_ISR};
    constexpr std::array labels{"HALT_C2H", "UDM0", "UDM1", "UDM2", "SER_DBG_INFO", "HISR0",
                                "HAXI_HISR00", "PCIE_DMA_ISR"};
    std::array<REGPROXY_OP, addresses.size()> reads{};
    for (size_t i = 0; i < reads.size(); ++i)
        reads[i] = {addresses[i], 0, 4, REGPROXY_READ, 0};
    if (!proxy_.batch(reads)) {
        error = "could not read WCPU halt mailbox diagnostics";
        return false;
    }
    ++firmware_halt_reports_;
    std::ostringstream line;
    line << "WCPU halt report " << firmware_halt_reports_ << " ("
         << rtw89::firmware_halt_reason(reads.front().value) << ") HALT_C2H_CTRL=0x"
         << std::hex << control;
    for (size_t i = 0; i < reads.size(); ++i)
        line << ' ' << labels[i] << "=0x" << reads[i].value;
    log(line.str());

    // W1C the interrupt and zero the BE payload before enabling the next report.
    if (proxy_.write32(R_BE_HISR0, B_BE_HALT_C2H_INT) &&
        proxy_.write32(R_BE_HALT_C2H, 0) && proxy_.write32(R_BE_HALT_C2H_CTRL, 0)) return true;
    error = "could not acknowledge WCPU halt mailbox";
    return false;
}

bool Rtw8922a::drain_rx(rtw89::MonitorStats* stats, const rtw89::FrameHandler& frame,
                       const RawRxHandler& raw_rx, const C2hHandler& c2h, std::string& error) {
    using namespace rtw89;
    const auto dispatch = [&](const RxDescInfo& desc, std::span<const uint8_t> packet) {
        switch (static_cast<RxPktType>(desc.pkt_type)) {
        case RxPktType::Wifi:
            if (raw_rx) {
                raw_rx(packet, desc);
                if (!stats) break;
            }
            if (!stats || !channel_) break;
            if (desc.crc32_err) {
                ++stats->bad_fcs;
                break;
            }
            if (const auto decoded = decode_wifi(packet, desc, *channel_, true)) {
                ++stats->wifi;
                switch (decoded->type) {
                case WifiFrameType::Management: ++stats->management; break;
                case WifiFrameType::Control: ++stats->control; break;
                case WifiFrameType::Data: ++stats->data; break;
                case WifiFrameType::Extension: break;
                }
                if (frame) frame(*decoded);
            } else {
                ++stats->malformed;
            }
            break;
        case RxPktType::PpduStat:
            if (stats) ++stats->ppdu;
            break;
        case RxPktType::C2h:
            if (stats) ++stats->c2h;
            if (c2h && packet.size() >= 8) {
                const size_t len = read_le32(packet.data() + 4) & RTW89_C2H_HDR_W1_LEN;
                if (len >= 8 && len <= packet.size()) c2h(packet.first(len));
            }
            break;
        case RxPktType::TxReport:
            ++tx_stats_.rxq_tx_report;
            break;
        case RxPktType::TxRelHost:
            ++tx_stats_.rxq_tx_release;
            break;
        default:
            break;
        }
    };

    // pci.c: rtw89_pci_rxbd_deliver_skbs and rtw89_pci_get_rx_skb_idx.
    // RTL8922AE starts at (host + 1) % count and has no RXQ first-segment bit.
    std::array<REGPROXY_OP, 5> indices{{{rx_regs[0].index, 0, 4, REGPROXY_READ, 0},
                                       {rx_regs[1].index, 0, 4, REGPROXY_READ, 0},
                                       {ch0_regs.index, 0, 4, REGPROXY_READ, 0},
                                       {ch8_regs.index, 0, 4, REGPROXY_READ, 0},
                                       {R_BE_HALT_C2H_CTRL, 0, 4, REGPROXY_READ, 0}}};
    if (!proxy_.batch(indices)) {
        error = "could not read HAXI TX/RX indices";
        return false;
    }
    if (!service_firmware_halt(indices.back().value, error)) return false;
    // pci.c: TXWD reuse requires both TXBD consumption and an RPQ release.
    for (size_t i = 0; i < tx_.size(); ++i) {
        auto& ring = tx_[i];
        const auto hardware = static_cast<uint16_t>(extract(indices[rx_.size() + i].value, TXBD_HW_IDX_MASK));
        if (!ring.releases.consume(hardware)) {
            error = "invalid HAXI TX consumer index on channel " + std::to_string(ring.ch_dma);
            return false;
        }
    }
    if (stats) stats->rxq_waiting_tag.reset();
    for (size_t i = 0; i < rx_.size(); ++i) {
        auto& ring = rx_[i];
        const auto producer = extract(indices[i].value, TXBD_HW_IDX_MASK);
        if (producer >= ring_size) {
            error = "invalid HAXI RX hardware index " + std::to_string(producer);
            return false;
        }
        auto returned = static_cast<uint16_t>(extract(indices[i].value, TXBD_HOST_IDX_MASK));
        bool consumed = false;
        while (ring.cursor.next != producer) {
            MemoryBarrier();
            const auto& buffer = ring.buffers[ring.cursor.next];
            const auto bd = read_le32(buffer.va);
            // Hardware may publish the index before the tag lands in host RAM.
            if (!ring.cursor.matches(bd)) {
                if (i == 0 && stats)
                    stats->rxq_waiting_tag = static_cast<uint16_t>(extract(bd, RTW89_PCI_RXBD_TAG));
                break;
            }
            if (i == 0) {
                const auto packet = ring.packets.push({buffer.va, buffer.size}, bd);
                if (packet.status == RxQueueAssembler::Status::Complete)
                    dispatch(ring.packets.descriptor(), packet.payload);
                else if (packet.status == RxQueueAssembler::Status::Malformed && stats)
                    ++stats->malformed;
            } else {
                if (const auto reports = rpq_report_payload({buffer.va, buffer.size}, bd)) {
                    for (size_t off = 0; off < reports->size(); off += sizeof(uint32_t)) {
                        const auto rpp = parse_rpp_v0(read_le32(reports->data() + off));
                        if (!release_tx_rpp(rpp) && ++tx_stats_.unexpected_rpp == 1) {
                            log("unexpected RPQ release: QSEL " + std::to_string(rpp.qsel) +
                                ", MACID " + std::to_string(rpp.mac_id) +
                                ", status " + std::to_string(rpp.tx_status) +
                                ", slot " + std::to_string(rpp.seq));
                        }
                    }
                } else if (++tx_stats_.unexpected_rpp == 1) {
                    log("malformed RPQ descriptor");
                }
            }
            returned = ring.cursor.advance(ring_size);
            consumed = true;
        }
        if (consumed) {
            // Return the entire consumed run with one 16-bit host-index write.
            MemoryBarrier();
            if (!proxy_.write16(rx_regs[i].index, returned)) {
                error = "could not return HAXI RX buffers to hardware";
                return false;
            }
        }
        if (i == 0 && stats) {
            stats->rxq_host = returned;
            stats->rxq_hardware = static_cast<uint16_t>(producer);
            stats->rxq_expected_tag = ring.cursor.tag;
        }
    }
    return true;
}

bool Rtw8922a::start_mac_phy(std::string& error) {
    if (firmware_.bytes.empty() || mac_phy_started_) {
        error = "MAC/PHY init requires a fresh, completed WCPU/BBMCU0 firmware stage";
        return false;
    }

    // core.c: rtw89_read_chip_ver. The ELM AID selects table variants.
    using namespace rtw8922a_power_detail;
    uint8_t analog_cut = 0, aid_low = 0, aid_high = 0;
    if (!xtal_read(proxy_, kXtalCv, analog_cut, error) ||
        !xtal_read(proxy_, kXtalChipIdLow, aid_low, error) ||
        !xtal_read(proxy_, kXtalChipIdHigh, aid_high, error)) return false;
    acv_ = analog_cut & 15;
    aid_ = static_cast<uint16_t>(aid_low | (aid_high << 8));

    rtw89::ElmImage tables;
    if (rtw89::parse_elm(firmware_, {rfe_type_, cv_, aid_}, tables, &error) != rtw89::ElmError::None)
        return false;
    const auto* nctl = tables.selected_element(rtw89::ElmId::RfNctl);
    if (!nctl) {
        error = "firmware has no AID-compatible RF NCTL element";
        return false;
    }
    if (const auto* gain = tables.selected_element(rtw89::ElmId::BbGain)) {
        if (!rtw89::decode_bb_gain_be(gain->selected_entries, bb_gain_, error)) return false;
    }
    if (!rtw89::decode_efuse_gain_be(rf_efuse_, efuse_gain_, error)) return false;
    std::ostringstream table_log;
    table_log << "PHY ELM CV " << unsigned(cv_) << " ACV " << unsigned(acv_)
              << " AID " << aid_ << " RFE " << unsigned(rfe_type_)
              << " board " << unsigned(board_info_);
    for (const auto& table : tables.elements) {
        if (table.selected_entries.empty()) continue;
        table_log << " ELM" << table.metadata.id << ' ' << table.selected_entries.size()
                  << '/' << table.raw_entries.size();
    }
    log(table_log.str());
    mac_phy_started_ = true;

    const rtw89::SendH2c send = [this](const rtw89::H2cCommand& cmd, std::string& detail) {
        return send_h2c(cmd, detail);
    };
    const auto mac_phy_started_at = std::chrono::steady_clock::now();
    const auto checkpoint = [&](const char* stage, bool ok, BusProbes scope) {
        if (check_mac_phy_bus(proxy_, stage, error, scope, ok)) return true;
        const auto elapsed = std::chrono::steady_clock::now() - mac_phy_started_at;
        const auto elapsed_ms = std::chrono::duration_cast<std::chrono::milliseconds>(elapsed).count();
        error += " mac_phy_elapsed_ms=" + std::to_string(elapsed_ms);
        return false;
    };
    // BBCLK is programmed in bb_postinit. HWSI is first exercised by the
    // RF tables. Check DMAC alone while those blocks are still coming up.
    if (!checkpoint("mac-enable-bb-rf", rtw89::mac::mac_enable_bb_rf(proxy_, error), BusProbes::Dmac) ||
        !checkpoint("sys-init", rtw89::mac::sys_init_be(proxy_, error), BusProbes::Dmac) ||
        !checkpoint("trx-init", rtw89::mac::trx_init_be(proxy_, cv_, error), BusProbes::Dmac))
        return false;
    constexpr std::array<uint8_t, 8> ofld{0x09, 0, 0, 0, 0x5e};
    if (!checkpoint("dmac-cmac0-haxi-post-init", rtw89::mac::mac_post_init_be(proxy_, error),
                    BusProbes::Dmac) ||
        !checkpoint("ofld-h2c", send_h2c({1, 9, 0x14, ofld, false, true}, error), BusProbes::Dmac))
        return false;
    log("SCC DMAC/CMAC0 and HAXI post-init ready");

    // mac.h: rtw89_chip_reset_bb_rf is a no-op on BE. Phase 1 ran
    // rtw8922a_bb_preinit before BBMCU0 firmware download.
    const auto* bb = tables.selected_element(rtw89::ElmId::BbReg);
    if (!checkpoint("bb-table", rtw89::apply_bb_table(proxy_, bb->selected_entries, error),
                    BusProbes::Dmac) ||
        !checkpoint("bb-table-gain", rtw89::apply_bb_table(proxy_, bb_gain_.direct_writes, error),
                    BusProbes::Dmac) ||
        !checkpoint("bb-post-init", rtw89::bb_postinit(proxy_, error), BusProbes::Bb)) return false;
    for (size_t index = 0; index < 2; ++index) {
        const auto& table = *tables.selected_radio(index);
        // The firmware determines load order independently of RF path number.
        const auto stage = "rf-table-path" + std::to_string(table.metadata.rf_path);
        if (!checkpoint(stage.c_str(), rtw89::apply_rf_table(proxy_, table, send, error),
                        index == 0 ? BusProbes::Bb : BusProbes::Rf)) return false;
    }
    if (!checkpoint("coex", rtw89::initialize_coex(proxy_, rfe_type_, cv_, error), BusProbes::Rf) ||
        !checkpoint("bb-sethw", rtw89::bb_sethw(proxy_, error), BusProbes::Rf)) return false;

    std::ostringstream tx_power_baseline;
    tx_power_baseline << "before TX-power setup";
    const bool markers_read = append_bringup_markers(proxy_, tx_power_baseline);
    log(tx_power_baseline.str());
    if (!checkpoint("before-tx-power", markers_read, BusProbes::Rf) ||
        !checkpoint("tx-power", rtw89::initialize_tx_power(proxy_, error), BusProbes::Rf)) return false;
    log("CMAC0 TX-power setup complete");

    if (!checkpoint("xtal-si-rfk-pll", init_rfk_pll(proxy_, error), BusProbes::Rf) ||
        !init_rf_nctl(proxy_, *nctl, error) ||
        !checkpoint("power-trim", rtw89::apply_power_trim(proxy_, phycap_, error), BusProbes::Rf) ||
        !checkpoint("trx-paths", rtw89::configure_trx_paths(proxy_, error), BusProbes::Rf) ||
        !checkpoint("rx-reports", rtw89::mac::configure_rx_reports(proxy_, true, error), BusProbes::Rf))
        return false;
    // core.c: rtw89_get_default_chandef selects 2.4 GHz channel 1.
    constexpr auto initial = *rtw89::make_channel(rtw89::Band::Ghz2, 1, 1, 20);
    coex_started_ = true;
    if (!checkpoint("coex-channel", rtw89::configure_coex_channel(proxy_, initial.band, rtw89::CoexUpdate::Channel,
                                                                  error), BusProbes::Rf) ||
        !checkpoint("initial-calibration", rtw89::calibrate_initial(proxy_, firmware_, rfe_type_, initial, send,
                                                                    error), BusProbes::Rf)) return false;
    log("PHY0 BB, RF, NCTL and late RFK ready");

    // core.c: core_start initializes the BA CAM after late RFK. mac.c:
    // vif_init installs the runtime role, address CAM and control tables.
    constexpr std::array<uint8_t, 4> ba_cam0{1, 0, 0, 0};
    constexpr std::array<uint8_t, 4> ba_cam1{1, 0x40, 0, 1};
    const auto pause_cmd = rtw89::mac::build_macid_pause_sleep_h2c(0, false);
    const auto role_cmd = rtw89::mac::build_role_maintain_h2c(0, false);
    const auto join_cmd = rtw89::mac::build_join_info_v1_h2c(0, true);
    const auto cam_cmd = rtw89::mac::build_addr_cam_v0_h2c(mac_addr_, rtw89::kAwdlBssid, 0, true);
    const auto cmac_cmd = rtw89::mac::build_default_cmac_tbl_g7(0, true);
    const auto dmac_cmd = rtw89::mac::build_default_dmac_tbl_v2(0);
    if (!send_h2c({1, 0x0c, 2, ba_cam0, false, true}, error) ||
        !send_h2c({1, 0x0c, 2, ba_cam1, false, true}, error) ||
        !rtw89::mac::configure_port0(proxy_, error) ||
        !send_h2c({1, 9, 0x28, pause_cmd, true, false}, error) ||
        !send_h2c({1, 8, 4, role_cmd, false, true}, error) ||
        !send_h2c({1, 8, 0, join_cmd, false, true}, error) ||
        !send_h2c({1, 6, 0, cam_cmd, false, true}, error) ||
        !send_h2c({1, 5, 0x11, cmac_cmd, false, true}, error) ||
        !send_h2c({1, 5, 0x0c, dmac_cmd, false, false}, error)) return false;
    mac_phy_ready_ = true;
    log("MACID 0 role and address CAM configured (eFuse MAC " +
        rtw89::format_mac_address(mac_addr_) + ')');
    return true;
}

bool Rtw8922a::wait_for_tx_idle(const char* operation, std::string& error) {
    // HAXI can only complete descriptors that have been published.
    if (!flush_tx(error)) return false;
    const auto tx_idle_deadline = std::chrono::steady_clock::now() + 250ms;
    while (!tx_idle()) {
        if (!drain_rx(nullptr, {}, {}, {}, error)) return false;
        if (tx_idle()) break;
        if (std::chrono::steady_clock::now() >= tx_idle_deadline) {
            error = std::string("pending TX did not complete before ") + operation;
            return false;
        }
        std::this_thread::sleep_for(1ms);
    }
    return true;
}

bool Rtw8922a::publish_tx_ring(TxRing& ring, std::string& error) {
    if (!ring.releases.unpublished()) return true;

    // Like Linux rtw89's PCI TX queue, publish the prepared descriptors with
    // a single producer-index write after their descriptors and payloads are visible.
    MemoryBarrier();
    if (!proxy_.write16(ring.index_reg, ring.releases.producer())) {
        error = "could not advance HAXI TX producer index";
        return false;
    }
    ring.releases.mark_published();
    ++tx_stats_.producer_index_writes;
    return true;
}

bool Rtw8922a::flush_tx(std::string& error) {
    for (auto& ring : tx_) {
        if (!publish_tx_ring(ring, error)) return false;
    }
    return true;
}

void Rtw8922a::log_tx_power(const rtw89::Channel& channel, const rtw89::mac::TxPowerBeConfig& power) {
    std::ostringstream message;
    message << "TX power ch " << unsigned(channel.primary)
            << " regd=" << rtw89::mac::regulatory_domain_name(power.active_regd);
    if (power.active_regd != requested_regd_)
        message << " (requested " << rtw89::mac::regulatory_domain_name(requested_regd_) << ')';
    message << " OFDM limit=" << std::fixed << std::setprecision(1)
            << static_cast<int8_t>(power.limit[1] & 0xffu) / 2.0 << " dBm";
    log(message.str());
}

bool Rtw8922a::set_regulatory_domain(rtw89::mac::RegulatoryDomain domain, std::string& error) {
    if (domain == requested_regd_) return true;
    if (channel_) {
        rtw89::mac::TxPowerBeConfig power;
        if (!rtw89::mac::build_tx_power_be(firmware_, aid_, rfe_type_, *channel_, power, error, domain))
            return false;
        if (power.active_regd != active_regd_) {
            if (!wait_for_tx_idle("TX power refresh", error)) return false;
            if (!rtw89::mac::configure_tx_power_be(proxy_, power, error)) {
                // A failed register batch can leave the page partially programmed.
                channel_.reset();
                return false;
            }
            active_regd_ = power.active_regd;
        }
        requested_regd_ = domain;
        log_tx_power(*channel_, power);
    } else {
        requested_regd_ = domain;
    }
    return true;
}

bool Rtw8922a::set_channel(rtw89::Band band, int primary, int center, int width_mhz,
                          std::string& error) {
    if (!mac_phy_ready_) {
        error = "channel switching requires a completed MAC/PHY stage";
        return false;
    }
    const auto next = rtw89::make_channel(band, primary, center, width_mhz);
    if (!next) {
        error = "unsupported primary/center channel and bandwidth";
        return false;
    }
    if (channel_ && channel_->primary == next->primary && channel_->center == next->center &&
        channel_->width_mhz == next->width_mhz && channel_->band == next->band) return true;
    rtw89::mac::TxPowerBeConfig power;
    if (!rtw89::mac::build_tx_power_be(firmware_, aid_, rfe_type_, *next, power, error, requested_regd_) ||
        !end_all_ba(error) || !wait_for_tx_idle("channel change", error)) return false;
    const bool band_changed = !channel_ || channel_->band != band;
    channel_.reset();
    const rtw89::SendH2c send = [this](const rtw89::H2cCommand& cmd, std::string& detail) {
        return send_h2c(cmd, detail);
    };
    const auto set_tx_power = [&](std::string& detail) {
        return rtw89::mac::configure_tx_power_be(proxy_, power, detail);
    };
    if (!rtw89::set_channel(proxy_, *next, cv_, bb_gain_, efuse_gain_, set_tx_power, error) ||
        !rtw89::configure_coex_channel(proxy_, band, rtw89::CoexUpdate::Channel, error)) return false;
    const bool acquired = rtw89::configure_coex_channel(proxy_, band, rtw89::CoexUpdate::Calibration, error);
    const bool calibrated = acquired && rtw89::calibrate_channel(
        proxy_, firmware_, cv_, rfe_type_, aid_, rf_efuse_, *next, band_changed, send, error);
    std::string coex_error;
    if (!rtw89::configure_coex_channel(proxy_, band, rtw89::CoexUpdate::Channel, coex_error)) {
        if (!error.empty()) error += ". ";
        error += coex_error;
        return false;
    }
    if (!calibrated || !drain_rx(nullptr, {}, {}, {}, error)) return false;
    channel_ = next;
    reset_bulk_rate();
    peer_rates_ = {};
    next_peer_rates_ = 0;
    active_regd_ = power.active_regd;
    next_coex_check_ = std::chrono::steady_clock::now() + 250ms;
    std::ostringstream tuned;
    tuned << "channel " << primary << " (" << next->primary_freq_mhz
          << " MHz), center " << unsigned(next->center) << " (" << next->center_freq_mhz
          << " MHz), " << width_mhz << " MHz";
    log(tuned.str());
    log_tx_power(*next, power);
    return true;
}

bool Rtw8922a::set_mac_address(const rtw89::MacAddress& mac, std::string& error,
                             const rtw89::MacAddress& bssid) {
    if (!mac_phy_ready_) {
        error = "set_mac_address requires completed MAC/PHY init";
        return false;
    }
    if (!end_all_ba(error) || !flush_tx(error)) return false;
    const auto filter = bssid == rtw89::kAwdlBssid ? rtw89::mac::RxFilter::Awdl
                                                : rtw89::mac::RxFilter::Directed;
    const auto net_type = filter == rtw89::mac::RxFilter::Awdl ? rtw89::mac::NetType::AdHoc
                                                                : rtw89::mac::NetType::NoLink;
    const auto cam_cmd = rtw89::mac::build_addr_cam_v0_h2c(mac, bssid, 0, true, net_type);
    if (!send_h2c({1, 6, 0, cam_cmd, false, true}, error) ||
        !rtw89::mac::configure_port0(proxy_, error, net_type) ||
        !rtw89::mac::configure_receive_filter(proxy_, filter, error))
        return false;
    mac_addr_ = mac;
    bssid_ = bssid;
    reset_bulk_rate();
    return true;
}

bool Rtw8922a::set_monitor_rx(bool enable, std::string& error) {
    if (!mac_phy_ready_ || (enable && !channel_)) {
        error = "monitor RX requires MAC/PHY init and a tuned channel";
        return false;
    }
    const auto filter = enable ? rtw89::mac::RxFilter::Monitor : rtw89::mac::RxFilter::Default;
    if (!rtw89::mac::configure_receive_filter(proxy_, filter, error)) return false;
    monitor_enabled_ = enable;
    return true;
}

bool Rtw8922a::set_mac_loopback(bool enable, std::string& error) {
    if (!mac_phy_ready_) {
        error = "MAC loopback requires completed MAC/PHY init";
        return false;
    }
    // trxptcl_init_be already sets the PLCP delay and enables the PHY interface.
    // Mark an attempted enable so close() clears the bit even after a failed write.
    if (enable) mac_loopback_enabled_ = true;
    if (!(enable ? proxy_.set32(R_BE_MAC_LOOPBACK, B_BE_MACLBK_EN)
                 : proxy_.clear32(R_BE_MAC_LOOPBACK, B_BE_MACLBK_EN))) {
        error = enable ? "could not enable CMAC0 loopback" : "could not disable CMAC0 loopback";
        return false;
    }
    mac_loopback_enabled_ = enable;
    return true;
}

bool Rtw8922a::poll_rx(rtw89::MonitorStats& stats, const rtw89::FrameHandler& frame,
                      std::string& error, const C2hHandler& c2h) {
    if (!monitor_enabled_ || !channel_) {
        error = "poll_rx requires an enabled monitor and a tuned channel";
        return false;
    }
    return refresh_coex(error) && drain_rx(&stats, frame, {}, c2h, error);
}

bool Rtw8922a::poll_raw(const RawRxHandler& on_raw, std::string& error) {
    if (!monitor_enabled_ || !channel_) {
        error = "poll_raw requires an enabled monitor and a tuned channel";
        return false;
    }
    return refresh_coex(error) && drain_rx(nullptr, {}, on_raw, {}, error);
}

bool Rtw8922a::refresh_coex(std::string& error) {
    const auto now = std::chrono::steady_clock::now();
    if (now >= next_coex_check_) {
        if (!rtw89::configure_coex_channel(proxy_, channel_->band, rtw89::CoexUpdate::Refresh, error))
            return false;
        next_coex_check_ = now + 250ms;
    }
    return true;
}

bool Rtw8922a::poll_tx(const C2hHandler& c2h, std::string& error) {
    if (!mac_phy_ready_ || !channel_) {
        error = "poll_tx requires MAC/PHY init and a tuned channel";
        return false;
    }
    return drain_rx(nullptr, {}, {}, c2h, error);
}

Rtw8922a::TxResult Rtw8922a::transmit(std::span<const uint8_t> frame, uint16_t data_rate,
                                     uint8_t bw, bool no_ack, std::string& error, uint8_t gi_ltf,
                                     uint16_t radiotap_len, TxPublish publish,
                                     TxRatePolicy rate_policy) {
    if (!mac_phy_ready_ || !channel_) {
        error = "TX requires MAC/PHY init and a tuned channel";
        return TxResult::Failed;
    }
    const bool aggregate = rate_policy == TxRatePolicy::AggregateBulk;
    const bool amsdu = aggregate && frame.size() >= 26 && frame[24] == rtw89::kQosAmsduPresent;
    auto info = rtw89::build_tx_mpdu_desc(frame, data_rate, bw, no_ack, gi_ltf, amsdu);
    if (!info || info->data_bw > channel_->bw ||
        (channel_->band == rtw89::Band::Ghz5 && data_rate < rtw89::HwRateV1::Ofdm6)) {
        error = "invalid 802.11 TX frame, rate, or bandwidth";
        return TxResult::InvalidFrame;
    }

    const bool data_ring = info->ch_dma == static_cast<uint8_t>(rtw89::TxChannel::Ach0);
    auto& ring = tx_[data_ring ? 0 : 1];
    if (aggregate && (!tx_ba_window_ || !data_ring || info->no_ack || frame[0] != 0x88 ||
                      (frame[24] != 0 && !amsdu) ||
                      std::memcmp(frame.data() + 4, ba_peer_->data(), ba_peer_->size()) != 0)) {
        error = "frame does not match the active TX Block Ack session";
        return TxResult::InvalidFrame;
    }
    if (aggregate && ring.releases.pending() >= tx_ba_window_) return TxResult::Busy;
    const bool deferred_data = data_ring && publish == TxPublish::BatchData;
    // Publish earlier ACH0 data before submitting a CH8 management frame.
    if (!data_ring && !publish_tx_ring(tx_[0], error)) return TxResult::Failed;
    const auto free_slot = ring.releases.next_slot();
    if (!free_slot) {
        ++tx_stats_.ring_full;
        error = "TX ring full";
        return TxResult::Busy;
    }
    const auto slot = *free_slot;
    const auto& payload = ring.payloads[slot];
    if (frame.size() > payload.size) {
        error = "TX frame exceeds DMA page";
        return TxResult::InvalidFrame;
    }
    const bool bulk = rate_policy != TxRatePolicy::Fixed && bulk_frame_candidate(frame, *info);
    if (bulk) {
        rtw89::MacAddress peer{};
        std::memcpy(peer.data(), frame.data() + 4, peer.size());
        if (bulk_peer_ != peer) {
            reset_bulk_rate();
            bulk_peer_ = peer;
            const auto caps = std::ranges::find(peer_rates_, peer, &PeerRates::address);
            if (caps != peer_rates_.end())
                bulk_rate_.set_peer_modes(caps->ht_rates, channel_->width_mhz == 80 ? caps->vht_streams : 0);
        }
        info->data_rate = info->data_retry_lowest_rate = bulk_rate_.rate();
        if (bulk_rate_.vht()) info->data_bw = 2; // VHT80 spans the tuned 80 MHz block.
    }
    if (aggregate) {
        if (info->data_rate < tx_ba_min_rate_) {
            info->data_rate = info->data_retry_lowest_rate = tx_ba_min_rate_;
            info->data_bw = tx_ba_min_rate_ >= rtw89::HwRateV1::VhtNss1Mcs0 ? 2 : 0;
        }
        info->mac_id = kAwDlPeerMacId;
        info->agg_en = true;
        info->ampdu_num = static_cast<uint8_t>(tx_ba_window_ - 1);
        info->ampdu_density = tx_ba_density_;
    }
    const auto& txwd_page = ring.txwd_pages[slot / txwd_slots_per_page];
    const size_t txwd_offset = (slot % txwd_slots_per_page) * txwd_slot_stride;
    auto txwd = std::span<uint8_t>(txwd_page.va + txwd_offset, txwd_slot_stride);
    const auto bd = pack_mpdu_dma(frame, *info, slot, payload.pa,
                                  txwd_page.pa + txwd_offset,
                                  std::span<uint8_t>(payload.va, payload.size), txwd);
    if (!bd) {
        error = "could not assemble TX DMA payload and descriptor";
        return TxResult::Failed;
    }
    std::memcpy(ring.descriptors.va + ring.releases.producer() * sizeof(*bd), &*bd, sizeof(*bd));
    ring.no_ack[slot] = info->no_ack;
    const bool vht = info->data_rate >= rtw89::HwRateV1::VhtNss1Mcs0 &&
                     info->data_rate < rtw89::HwRateV1::HeNss1Mcs0;
    ring.bulk[slot] = bulk ? TxRing::BulkTx{bulk_rate_.generation(), vht, aggregate, amsdu} : TxRing::BulkTx{};
    ring.releases.commit(slot);
    if (!deferred_data && !publish_tx_ring(ring, error)) {
        return TxResult::Failed;
    }
    // The daemon supplies a nonzero radiotap length to opt into this bounded
    // capture. Probe/self-test callers retain the default and stay quiet.
    if (radiotap_len != 0) {
        const uint16_t fc = static_cast<uint16_t>(frame[0] | (frame[1] << 8));
        const bool action = info->ch_dma == static_cast<uint8_t>(rtw89::TxChannel::Ch8MgmtB0) &&
                            (fc & 0x00fcu) == 0x00d0u;
        const bool data = info->ch_dma == static_cast<uint8_t>(rtw89::TxChannel::Ach0) &&
                          (fc & 0x000cu) == 0x0008u;
        uint8_t *count = nullptr;
        if (action) count = &tx_trace_action_;
        if (data) count = info->is_bmc ? &tx_trace_group_data_ : &tx_trace_unicast_data_;
        if (count && *count < 2) {
            rtw89::MacAddress a1{}, a2{}, a3{};
            std::memcpy(a1.data(), payload.va + 4, a1.size());
            std::memcpy(a2.data(), payload.va + 10, a2.size());
            std::memcpy(a3.data(), payload.va + 16, a3.size());
            const size_t mac_header_len = data ? info->hdr_llc_len * 2u : 24u;
            const size_t body_len = std::min<size_t>(16, frame.size() - mac_header_len);
            std::ostringstream line;
            line << "TXTRACE " << (action ? "CH8 Action" : "CH0 Data")
                 << " rt_len=" << std::dec << radiotap_len
                 << " mpdu_len=" << frame.size()
                 << " ch=" << unsigned(channel_->primary)
                 << " seq=" << info->seq
                 << " wp_slot=" << slot
                 << " FC=0x" << std::hex << std::setw(4) << std::setfill('0') << fc
                 << " A1=" << rtw89::format_mac_address(a1)
                 << " A2=" << rtw89::format_mac_address(a2)
                 << " A3=" << rtw89::format_mac_address(a3)
                 << " rate=0x" << std::setw(3) << info->data_rate
                 << " bw=" << std::dec << (20u << info->data_bw)
                 << " no_ack=" << unsigned(info->no_ack)
                 << " body16=" << tx_trace_hex(std::span<const uint8_t>(payload.va + mac_header_len,
                                                                          body_len))
                 << " TXBD_len=" << bd->length;
            const size_t wd_len = rtw89::txwd_size(*info);
            for (size_t word = 0; word < wd_len / sizeof(uint32_t); ++word) {
                line << " w" << std::dec << word << "=0x" << std::hex << std::setw(8)
                     << std::setfill('0') << rtw89::read_le32(txwd.data() + word * sizeof(uint32_t));
            }
            line << " WP/ADDR=" << tx_trace_hex(txwd.subspan(wd_len, bd->length - wd_len));
            log(line.str());
            ++*count;
        }
    }
    ++tx_stats_.submitted;
    tx_stats_.ampdu_submitted += aggregate;
    tx_stats_.amsdu_submitted += amsdu;
    if (bulk) {
        ++tx_stats_.bulk_submitted;
        tx_stats_.bulk_elevated_submitted += info->data_rate != rtw89::HwRateV1::Ofdm12;
        tx_stats_.bulk_vht_submitted += vht;
    }
    if (info->no_ack) ++tx_stats_.no_ack_submitted;
    else ++tx_stats_.ack_requested_submitted;
    return TxResult::Submitted;
}

bool Rtw8922a::log_tx_diagnostics(std::string_view sample, std::string& error) {
    if (!mac_phy_ready_) {
        error = "TX diagnostics require MAC/PHY init";
        return false;
    }
    constexpr std::array ring_indices{ch0_regs.index, ch8_regs.index, fw_regs.index,
                                      rx_regs[0].index, rx_regs[1].index};
    constexpr std::array ring_names{"CH0", "CH8", "CH12", "RXQ", "RPQ"};
    struct Register { const char* name; uint32_t address; };
    constexpr Register blocks[][10] = {
        {{"HAXI_INIT", R_BE_HAXI_INIT_CFG1}, {"HAXI_EXP", R_BE_HAXI_EXP_CTRL_V1},
         {"STOP1", R_BE_HAXI_DMA_STOP1}, {"BUSY1", R_BE_HAXI_DMA_BUSY1},
         {"HCI_FUNC_EN", R_BE_HCI_FUNC_EN}, {"PCIE_DMA_ISR", R_BE_PCIE_DMA_ISR},
         {"RXQ/RPQ_BD_NUM", R_BE_RXQ0_RXBD_NUM_V1},
         {"RPQ_BD_BASE_L", R_BE_RPQ0_RXBD_DESA_L_V1}, {"RPQ_BD_BASE_H", R_BE_RPQ0_RXBD_DESA_L_V1 + 4}},
        {{"WDRLS_CFG", R_BE_WDRLS_CFG}, {"RLSRPT0_CFG0", R_BE_RLSRPT0_CFG0},
         {"RLSRPT0_CFG1", R_BE_RLSRPT0_CFG1}, {"DLE_EMPTY0", R_BE_DLE_EMPTY0},
         {"DLE_EMPTY1", R_BE_DLE_EMPTY1}, {"SER_CNT0", R_BE_SER_L1_DBG_CNT_0},
         {"SER_CNT1", R_BE_SER_L1_DBG_CNT_1}, {"SER_CNT3", R_BE_SER_L1_DBG_CNT_3},
         {"WDRLS_ERR", R_BE_WDRLS_ERR_ISR}},
        {{"HCI_FC", R_BE_HCI_FC_CTRL}, {"CH0_PAGES", R_BE_CH0_PAGE_INFO},
         {"CH8_PAGES", R_BE_CH0_PAGE_INFO + 8 * 4}, {"PUBLIC_USED", R_BE_PUB_PAGE_INFO1},
         {"PUBLIC_AVAIL", R_BE_PUB_PAGE_INFO2},
         {"WDE_INIT", R_AX_WDE_INI_STATUS}, {"PLE_INIT", R_AX_PLE_INI_STATUS},
         {"DMAC_FUNC_EN", R_BE_DMAC_FUNC_EN}, {"DMAC_CLK_EN", R_BE_DMAC_CLK_EN}, {"SS_CTRL", R_BE_SS_CTRL}},
        {{"CMAC_FUNC_EN", R_BE_CMAC_FUNC_EN}, {"TXEN", R_BE_CTN_DRV_TXEN},
         {"PORT0", R_BE_PORT_CFG_P0}, {"PTCL_MODE", R_BE_PTCL_COMMON_SETTING_0},
         {"PTCL_STATUS", R_BE_PTCL_TX_CTN_SEL}, {"PTCL_DBG", R_BE_PTCL_DBG_INFO},
         {"PTCL_FSM", R_BE_PTCL_FSM_MON}, {"MACID_ACQCHK", R_BE_CMAC_SHARE_ACQCHK_CFG_0},
         {"CCA_CFG", R_BE_CCA_CFG_0}, {"R_BE_GNT_SW_CTRL", R_BE_GNT_SW_CTRL}},
        {{"DMAC_ERR", R_BE_DMAC_ERR_ISR}, {"DISP_ERR0", R_BE_DISP_ERROR_ISR0},
         {"DISP_ERR1", R_BE_DISP_ERROR_ISR1}, {"DISP_ERR2", R_BE_DISP_ERROR_ISR2},
         {"CMAC_ERR", R_BE_CMAC_ERR_ISR}, {"SCH_ERR", R_BE_SCHEDULE_ERR_ISR},
         {"PTCL_ISR0", R_BE_PTCL_ISR0}, {"PTCL_ISR1", R_BE_PTCL_ISR1},
         {"TX_ERROR", R_BE_TX_ERROR_FLAG}, {"PHYINTF_ERR", R_BE_PHYINFO_ERR_ISR}},
        {{"WCPU_FW_CTRL", R_BE_WCPU_FW_CTRL}, {"HALT_C2H_CTRL", R_BE_HALT_C2H_CTRL},
         {"HALT_C2H", R_BE_HALT_C2H}, {"UDM0", R_BE_UDM0}, {"UDM1", R_BE_UDM1}},
        // reg.h: CMAC0 RX filters, CAM control, and coexistence pinmux/state.
        {{"R_BE_RX_FLTR_OPT", 0x11420}, {"CTRL_FLTR", 0x11424}, {"MGNT_FLTR", 0x11428},
         {"DATA_FLTR", 0x1142c}, {"ADDR_CAM_CTRL", 0x11434}, {"MPDU_PROC", 0x9c00},
         {"SCOREBOARD", 0x00ac}, {"BT_PLT", 0x1087c}, {"GPIO_EXT_CTRL", 0x0060},
         {"GPIO8_15_FUNC_SEL", 0x02d4}},
        // Live grants from the RTL8922A coexistence monitor register list.
        {{"PTA_GNT_VAL", R_BE_PTA_GNT_VAL}},
        {{"R_BE_TX_SUB_BAND_VALUE", R_BE_TX_SUB_BAND_VALUE}, {"TXRATE_CHK", 0x10828},
         {"R_BE_PWR_REF_CTRL", R_BE_PWR_REF_CTRL}, {"R_BE_PWR_FORCE_LMT", R_BE_PWR_FORCE_LMT},
         {"R_BE_PWR_RATE_CTRL", R_BE_PWR_RATE_CTRL}, {"R_BE_PWR_FORCE_MACID", R_BE_PWR_FORCE_MACID},
         {"R_BE_PWR_REG_CTRL", R_BE_PWR_REG_CTRL}, {"R_BE_PWR_COEX_CTRL", R_BE_PWR_COEX_CTRL},
         {"R_BE_PWR_BOOST", R_BE_PWR_BOOST}, {"TXPWR_ERR_FLAG", R_BE_TXPWR_ERR_FLAG}},
        {{"R_BE_PWR_BY_RATE_OFDM_6_TO_18", R_BE_PWR_BY_RATE + 4},
         {"R_BE_PWR_RATE_OFST_CTRL", R_BE_PWR_RATE_OFST_CTRL},
         {"R_BE_PWR_LMT_OFDM", R_BE_PWR_LMT + 4}, {"R_BE_PWR_FTM_SS", R_BE_PWR_FTM_SS},
         {"MACID0_TX_PATH", R_BE_PWR_MACID_PATH_BASE}, {"MACID0_TX_LIMIT", R_BE_PWR_MACID_LMT_BASE},
         {"TX_PATH_COM0", 0x11a00}, {"TX_PATH_COM1", 0x11a04},
         {"TX_PATH_COM2", 0x11a08}, {"TX_PATH_COM6", 0x11a18}},
        // BB addresses include the 0x20000 BE CR base used by phy_be.c.
        {{"BB_MAC_SEL", 0x209a4}, {"BB_ANT_CHBW", 0x26b54}, {"BB_BEDGE3", 0x26c04},
         {"BB_AFEDAC0_A", 0x22a5c}, {"BB_AFEDAC1_A", 0x22a60},
         {"BB_AFEDAC0_B", 0x22b5c}, {"BB_AFEDAC1_B", 0x22b60},
         {"BB_PATH0_TXPWR", 0x2ee0c}, {"BB_PATH1_TXPWR", 0x2ef0c}},
        {{"BB_TSSI_PWR_A", 0x2e610}, {"BB_TXPWR_RST_A", 0x2e60c}, {"BB_TXPWR_MAX_A", 0x2e61c},
         {"BB_TSSI_MAP_OFST_A", 0x2e620}, {"BB_TXAGC_REF_A", 0x2e628}, {"BB_TSSI_K_A", 0x2e6a0},
         {"BB_TXAGC_BB_A", 0x21c60}, {"BB_TSSI_CWRPT_A", 0x21c18}},
        {{"BB_TSSI_PWR_B", 0x2e710}, {"BB_TXPWR_RST_B", 0x2e70c}, {"BB_TXPWR_MAX_B", 0x2e71c},
         {"BB_TSSI_MAP_OFST_B", 0x2e720}, {"BB_TXAGC_REF_B", 0x2e728}, {"BB_TSSI_K_B", 0x2e7a0},
         {"BB_TXAGC_BB_B", 0x23c60}},
        {{"BB_SEG0R_PD_V2", 0x26a74}, {"BB_BMODE_PDTH_EN_V2", 0x26718},
         {"BB_LNA_INIT_A", 0x2472c}, {"BB_TIA_INIT_A", 0x2473c}, {"BB_RXB_INIT_A", 0x246a8},
         {"BB_LNA_INIT_B", 0x24a80}, {"BB_TIA_INIT_B", 0x24aa8}, {"BB_RXB_INIT_B", 0x24a5c}},
    };
    std::vector<REGPROXY_OP> reads;
    for (const auto address : ring_indices) reads.push_back({address, 0, 4, REGPROXY_READ, 0});
    for (const auto& block : blocks) {
        for (const auto& reg : block) {
            if (reg.name) reads.push_back({reg.address, 0, 4, REGPROXY_READ, 0});
        }
    }
    if (!proxy_.batch(reads)) {
        error = "could not read RTL8922A TX diagnostics";
        return false;
    }
    std::ostringstream line;
    line << "TX " << sample << " rings (host/hardware)";
    for (size_t i = 0; i < ring_indices.size(); ++i) {
        line << ' ' << ring_names[i] << '=' << extract(reads[i].value, TXBD_HOST_IDX_MASK)
             << '/' << extract(reads[i].value, TXBD_HW_IDX_MASK);
    }
    const auto& rpq = rx_[1];
    line << " RPQ_next=" << rpq.cursor.next << " RPQ_expected_tag=" << rpq.cursor.tag
         << " pending_CH0=" << tx_[0].releases.pending() << " pending_CH8=" << tx_[1].releases.pending()
         << " RXQ_TX_RPT=" << tx_stats_.rxq_tx_report << " RXQ_TX_REL_HOST=" << tx_stats_.rxq_tx_release
         << " TX_PRODUCER_WRITES=" << tx_stats_.producer_index_writes;
    MemoryBarrier();
    line << " RPQ_next_bd=0x" << std::hex << rtw89::read_le32(rpq.buffers[rpq.cursor.next].va);
    log(line.str());
    size_t index = ring_indices.size();
    for (const auto& block : blocks) {
        std::ostringstream registers;
        registers << "TX " << sample << std::hex;
        for (const auto& reg : block) {
            if (!reg.name) continue;
            const auto value = reads[index++].value;
            registers << ' ' << reg.name << "=0x" << value;
            if (reg.address == R_BE_PTCL_TX_CTN_SEL)
                registers << " PTCL_BUSY=" << ((value & B_BE_PTCL_BUSY) != 0);
            if (reg.address == R_BE_DMAC_FUNC_EN)
                registers << " WD_RLS_EN=" << ((value & B_BE_WD_RLS_EN) != 0);
            if (reg.address == R_BE_CMAC_FUNC_EN)
                registers << " CMAC_TX_EN=" << ((value & B_BE_CMAC_TXEN) != 0);
        }
        log(registers.str());
    }

    // RR_MOD mode bits [19:16]: 1 standby, 2 TX, 3 RX. These snapshots
    // read the current state, which normally changes between packets.
    constexpr Register rf_registers[] = {
        {"RR_MOD", 0x00}, {"RR_MODOPT", 0x01}, {"RR_WLSEL", 0x02}, {"RR_BTG_CONTROL", 0x04},
        {"RR_CFGCH", 0x18}, {"RR_CFGCH_V1", 0x10018}, {"RR_TXAGC", 0x10001},
        {"RR_TXG1", 0x51}, {"RR_TXG2", 0x52}, {"RR_POW", 0xa0},
        {"RR_TXGA", 0x55}, {"RR_BIASA", 0x60}, {"RR_TXVBUF", 0x7c}, {"RR_TXPOW", 0x7f},
    };
    for (uint8_t path = 0; path < 2; ++path) {
        std::ostringstream registers;
        registers << "TX " << sample << " RF path " << (path == 0 ? 'A' : 'B') << std::hex;
        for (const auto& reg : rf_registers) {
            uint32_t value = 0;
            std::string detail;
            registers << ' ' << reg.name << '=';
            if (rtw89::read_rf_register(proxy_, path, reg.address, value, detail)) {
                registers << "0x" << value;
                if (reg.address == 0) registers << "(mode=" << (value >> 16) << ')';
            } else {
                registers << "unavailable";
                if (proxy_.failed()) {
                    log(registers.str());
                    error = detail;
                    return false;
                }
            }
        }
        log(registers.str());
    }

    // mac.c: rtw89_mac_dle_dfi_{quota,qempty}_cfg. A set qempty bit marks an empty queue.
    struct DfiQuery { const char* name; bool wde; uint32_t id; };
    constexpr DfiQuery quotas[] = {{"WDE_HIF", true, 0}, {"WDE_PKTIN", true, 3},
                                   {"PLE_B0_TXPL", false, 0}, {"PLE_MPDU", false, 5},
                                   {"PLE_WDRLS", false, 9}, {"PLE_TXRPT", false, 11}};
    constexpr DfiQuery groups[] = {{"WDE_AC0", true, 0}, {"WDE_MGQ", true, 4}, {"PLE_GRP0", false, 0}};
    std::ostringstream pages;
    pages << "TX " << sample << " DLE pages (reserved/used)";
    constexpr uint32_t dfi_quota = 1, dfi_qempty = 7;
    const auto read_dfi = [&](const DfiQuery& query, uint32_t target) {
        const auto ctl = query.wde ? R_AX_WDE_DBG_FUN_INTF_CTL : R_AX_PLE_DBG_FUN_INTF_CTL;
        const auto data = query.wde ? R_AX_WDE_DBG_FUN_INTF_DATA : R_AX_PLE_DBG_FUN_INTF_DATA;
        if (!proxy_.write32(ctl, B_AX_WDE_DFI_ACTIVE | field(target, B_AX_WDE_DFI_TRGSEL_MASK) | query.id)) {
            error = "could not request DLE diagnostics";
            return false;
        }
        std::string detail;
        pages << ' ' << query.name << '=';
        if (!poll_reg(proxy_, ctl, B_AX_WDE_DFI_ACTIVE, 0, 1ms, "DLE diagnostic query", detail)) {
            if (proxy_.failed()) {
                error = detail;
                return false;
            }
            pages << "timeout";
            return true;
        }
        const auto value = proxy_.read32(data);
        if (proxy_.failed()) {
            error = "could not read DLE diagnostics";
            return false;
        }
        if (target == dfi_quota)
            pages << extract(value, B_AX_DLE_RSV_PGNUM) << '/' << extract(value, B_AX_DLE_USE_PGNUM);
        else
            pages << "0x" << std::hex << value << std::dec;
        return true;
    };
    for (const auto& quota : quotas)
        if (!read_dfi(quota, dfi_quota)) return false;
    pages << " DLE empty masks";
    for (const auto& group : groups)
        if (!read_dfi(group, dfi_qempty)) return false;
    log(pages.str());
    return service_firmware_halt(proxy_.read32(R_BE_HALT_C2H_CTRL), error);
}

bool Rtw8922a::log_rx_diagnostics(std::string& error) {
    if (!mac_phy_ready_) {
        error = "RX diagnostics require MAC/PHY init";
        return false;
    }
    // reg.h, phy_be.c: BE BB MMIO registers are offset by 0x20000.
    constexpr std::array names{"WCPU_FW_CTRL", "DMAC_FUNC_EN", "CMAC_FUNC_EN", "RX_FLTR_OPT",
                               "PPDU_STAT", "RSTB_ASYNC", "FC0", "ANT_CHBW"};
    constexpr std::array addresses{R_BE_WCPU_FW_CTRL, R_BE_DMAC_FUNC_EN, 0x10000u, 0x11420u,
                                   0x11440u, 0x20704u, 0x26b4cu, 0x26b54u};
    std::array<REGPROXY_OP, names.size()> reads{};
    for (size_t i = 0; i < reads.size(); ++i)
        reads[i] = {addresses[i], 0, 4, REGPROXY_READ, 0};
    if (!proxy_.batch(reads)) {
        error = "could not read RTL8922A MAC/BB diagnostics";
        return false;
    }
    std::ostringstream line;
    line << "MAC/BB";
    for (size_t i = 0; i < reads.size(); ++i)
        line << ' ' << names[i] << "=0x" << std::hex << reads[i].value;
    log(line.str());
    return true;
}

bool Rtw8922a::close(std::string& error) {
    bool idle = true;
    bool ok = true;
    if (dma_armed_) {
        idle = stop_dma(error);
        ok = idle;
        if (!proxy_.clear32(R_BE_HCI_OPT_CTRL, BIT_WAKE_CTRL_V1)) {
            if (!error.empty()) error += "; ";
            error += "could not clear PCIe power-wake control";
            ok = false;
        }
    }
    if (mac_loopback_enabled_) {
        std::string loopback_error;
        if (!set_mac_loopback(false, loopback_error)) {
            if (!error.empty()) error += ". ";
            error += loopback_error;
            ok = false;
        }
    }
    if (powered_) {
        std::string power_error;
        if (coex_started_ && !rtw89::stop_coex(proxy_, power_error)) {
            if (!error.empty()) error += ". ";
            error += power_error;
            power_error.clear();
            ok = false;
        }
        if (!power_off(power_error)) {
            if (!error.empty()) error += "; ";
            error += power_error;
            ok = false;
        } else {
            idle = true;
        }
    }
    if (dma_armed_ && idle && !proxy_.set_close_ops({})) {
        if (!error.empty()) error += "; ";
        error += "could not clear regproxy shutdown operations";
        ok = false;
    }
    proxy_.close();
    // If neither the HAXI idle check nor power-off succeeded, keep the AWE
    // pages locked for the rest of the process lifetime.
    if (!idle) static_cast<void>(pool_.release());
    pool_.reset();
    attached_ = powered_ = efuse_ready_ = dma_armed_ = dma_ready_ = fw_started_ = false;
    mac_phy_started_ = coex_started_ = mac_phy_ready_ = monitor_enabled_ = false;
    mac_loopback_enabled_ = false;
    fw_write_ = 0;
    h2c_seq_ = cv_ = rfe_type_ = board_info_ = acv_ = 0;
    aid_ = 0;
    mac_addr_ = {};
    bssid_ = rtw89::kAwdlBssid;
    rf_efuse_ = {};
    phycap_ = {};
    firmware_ = {};
    bb_gain_ = {};
    efuse_gain_ = {};
    channel_.reset();
    requested_regd_ = active_regd_ = rtw89::mac::RegulatoryDomain::Worldwide;
    secure_selector_ = 0xffff;
    rx_ = {};
    tx_ = {};
    bulk_peer_.reset();
    bulk_rate_ = {};
    peer_rates_ = {};
    next_peer_rates_ = 0;
    ba_peer_.reset();
    ba_peer_ready_ = false;
    rx_ba_tids_ = {};
    tx_ba_window_ = 0;
    tx_ba_density_ = 0;
    tx_stats_ = {};
    firmware_halt_reports_ = 0;
    return ok;
}

void Rtw8922a::close() {
    std::string error;
    close(error);
}
