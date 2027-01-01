// SPDX-License-Identifier: GPL-2.0-only
// Register definitions derived from Linux rtw89, copyright Realtek Corporation.
#pragma once
#include <cstdint>

namespace rtw89_regs {

inline constexpr uint32_t R_BE_BBCLK = 0x20000u;
inline constexpr uint32_t HWSI_READ_STATUS_PATH0 = 0x22c24u;
inline constexpr uint32_t HWSI_READ_STATUS_PATH1 = 0x22d24u;

inline constexpr bool invalid_mmio(uint32_t value) {
    return value == 0xdeadbeefu || value == 0xeaeaeaeau || value == 0xffffffffu;
}

inline constexpr bool invalid_phy_read(uint32_t value) {
    return invalid_mmio(value) || value == 0xeaeaea27u;
}

// reg.h, upstream register and field names retained.
inline constexpr uint32_t R_AX_SYS_CFG1 = 0x00f0u;
inline constexpr uint32_t R_AX_SYS_FUNC_EN = 0x0002u;
inline constexpr uint32_t R_BE_IC_PWR_STATE = 0x03f0u;
inline constexpr uint32_t R_BE_HAXI_INIT_CFG1 = 0xb000u;
inline constexpr uint32_t R_BE_HAXI_DMA_STOP1 = 0xb010u;
inline constexpr uint32_t B_BE_STOP_AXI_MST = 0x80u;
inline constexpr uint32_t B_BE_TXDMA_EN = 0x10u;
inline constexpr uint32_t B_BE_RXDMA_EN = 0x20u;
inline constexpr uint32_t B_BE_STOP_WPDMA = 0x80000000u;
inline constexpr uint32_t B_BE_STOP_CH0 = 0x1u;
inline constexpr uint32_t B_BE_STOP_CH12 = 0x1000u;
inline constexpr uint32_t B_BE_SET_BDRAM_BOUND = 0x10000u;
inline constexpr uint32_t B_BE_CFG_WD_PERIOD_IDLE_MASK = 0xf0000000u;
inline constexpr uint32_t B_BE_CFG_WD_PERIOD_ACTIVE_MASK = 0xf000000u;
inline constexpr uint32_t B_BE_RXQ_RXBD_MODE_MASK = 0x1800u;
inline constexpr uint32_t B_BE_MAX_RXDMA_MASK = 0xcu;
inline constexpr uint32_t B_BE_MAX_TXDMA_MASK = 0x3u;
inline constexpr uint32_t R_BE_HAXI_MST_WDT_TIMEOUT_SEL_V1 = 0xb02cu;
inline constexpr uint32_t B_BE_HAXI_MST_WDT_TIMEOUT_SEL_MASK = 0x1fu;
inline constexpr uint32_t R_BE_SYS_WL_EFUSE_CTRL = 0x000au;
inline constexpr uint32_t R_BE_EFUSE_CTRL = 0x0030u;
inline constexpr uint32_t R_BE_EFUSE_CTRL_1_V1 = 0x0034u;
inline constexpr uint32_t R_BE_EFUSE_CTRL_2_V1 = 0x00a4u;
inline constexpr uint32_t B_BE_AUTOLOAD_SUS = 0x20u;
inline constexpr uint32_t B_BE_EF_BURST = 0x80000u;
inline constexpr uint32_t B_BE_EF_RDY = 0x20000000u;
inline constexpr uint32_t B_BE_EF_ADDR_MASK = 0xffffu;
inline constexpr uint32_t R_BE_PLATFORM_ENABLE = 0x0088u;
inline constexpr uint32_t B_BE_WCPU_EN = 0x2u;
inline constexpr uint32_t B_BE_HOLD_AFTER_RESET = 0x800u;
inline constexpr uint32_t R_BE_WCPU_FW_CTRL = 0x01e0u;
inline constexpr uint32_t B_BE_RUN_ENV_MASK = 0xc0000000u;
inline constexpr uint32_t R_BE_DCPU_PLATFORM_ENABLE = 0x0888u;
inline constexpr uint32_t B_BE_DCPU_PLATFORM_EN = 0x1u;
inline constexpr uint32_t R_BE_UDM0 = 0x01f0u;
inline constexpr uint32_t R_BE_UDM1 = 0x01f4u;
inline constexpr uint32_t R_BE_UDM2 = 0x01f8u;
inline constexpr uint32_t R_BE_HALT_C2H = 0x016cu;
inline constexpr uint32_t R_BE_HALT_H2C = 0x0168u;
inline constexpr uint32_t R_BE_BOOT_DBG = 0x78f0u;
inline constexpr uint32_t R_BE_HALT_H2C_CTRL = 0x0160u;
inline constexpr uint32_t R_BE_HALT_C2H_CTRL = 0x0164u;
inline constexpr uint32_t B_BE_HALT_C2H_TRIGGER = 0x1u;
inline constexpr uint32_t R_BE_FWS1ISR = 0x019cu;
inline constexpr uint32_t B_BE_PCIE_RXI300_SLVTOUT_INDIC = 0x100000u;
inline constexpr uint32_t R_BE_HISR0 = 0x01a4u;
inline constexpr uint32_t B_BE_HALT_C2H_INT = 0x200000u;
inline constexpr uint32_t R_BE_SER_DBG_INFO = 0x8424u;
inline constexpr uint32_t R_BE_HAXI_HISR00 = 0xb0b4u;
inline constexpr uint32_t R_BE_SYS_CLK_CTRL = 0x0008u;
inline constexpr uint32_t B_BE_CPU_CLK_EN = 0x4000u;
inline constexpr uint32_t R_BE_SYS_CFG5 = 0x0170u;
inline constexpr uint32_t B_BE_WDT_WAKE_PCIE_EN = 0x400u;
inline constexpr uint32_t B_BE_WDT_WAKE_USB_EN = 0x200u;
inline constexpr uint32_t B_BE_WDT_PLT_RST_EN = 0x20000u;
inline constexpr uint32_t B_BE_WCPU_ROM_CUT_GET = 0x100u;
inline constexpr uint32_t R_BE_SECURE_BOOT_MALLOC_INFO = 0x0184u;
inline constexpr uint32_t R_BE_GPIO_MUXCFG = 0x0040u;
inline constexpr uint32_t B_BE_BOOT_MODE = 0x80000u;
inline constexpr uint32_t B_BE_WCPU_ROM_CUT_VAL_MASK = 0xf0u;
inline constexpr uint32_t R_BE_BOOT_REASON = 0x01e6u;
inline constexpr uint32_t B_BE_BOOT_REASON_MASK = 0x7u;
inline constexpr uint32_t B_BE_WLANCPU_FWDL_EN = 0x200u;
inline constexpr uint32_t B_BE_BBMCU0_FWDL_EN = 0x800u;
inline constexpr uint32_t B_BE_WCPU_FWDL_STATUS_MASK = 0x3c000000u;
inline constexpr uint32_t B_BE_H2C_PATH_RDY = 0x2u;
inline constexpr uint32_t B_BE_DLFW_PATH_RDY = 0x1u;
inline constexpr uint32_t R_BE_FW_AUTO_CAL_DELAY = 0x0188u;
inline constexpr uint32_t B_BE_WCPU_FW_DELAY_COUNT_VALID = 0x8000u;
inline constexpr uint32_t B_BE_WCPU_FW_DELAY_COUNT_MASK = 0x7fffu;

// pci.h, upstream register and field names retained.
inline constexpr uint32_t R_BE_TXBD_RWPTR_CLR1 = 0xb014u;
inline constexpr uint32_t R_BE_RXBD_RWPTR_CLR1_V1 = 0xb018u;
inline constexpr uint32_t B_BE_CLR_RPQ0_IDX = 0x2u;
inline constexpr uint32_t B_BE_CLR_RXQ0_IDX = 0x1u;
inline constexpr uint32_t R_BE_HAXI_DMA_BUSY1 = 0xb01cu;
inline constexpr uint32_t B_BE_RPQ0_BUSY_V1 = 0x20000u;
inline constexpr uint32_t B_BE_RXQ0_BUSY_V1 = 0x10000u;
inline constexpr uint32_t R_BE_HAXI_EXP_CTRL_V1 = 0xb020u;
inline constexpr uint32_t B_BE_MAX_TAG_NUM_MASK = 0xfu;
inline constexpr uint32_t R_BE_WP_ADDR_H_SEL0_3_V1 = 0xb420u;
inline constexpr uint32_t R_BE_CH0_TXBD_NUM_V1 = 0xb030u;
inline constexpr uint32_t R_BE_CH0_TXBD_IDX_V1 = 0xb100u;
inline constexpr uint32_t R_BE_CH0_TXBD_DESA_L_V1 = 0xb200u;
inline constexpr uint32_t R_BE_CH8_TXBD_NUM_V1 = 0xb040u;
inline constexpr uint32_t R_BE_CH8_TXBD_IDX_V1 = 0xb120u;
inline constexpr uint32_t R_BE_CH8_TXBD_DESA_L_V1 = 0xb240u;
inline constexpr uint32_t R_BE_CH12_TXBD_NUM_V1 = 0xb048u;
inline constexpr uint32_t R_BE_CH12_TXBD_IDX_V1 = 0xb130u;
inline constexpr uint32_t R_BE_CH12_TXBD_DESA_L_V1 = 0xb260u;
inline constexpr uint32_t B_BE_STOP_CH8 = 0x100u;

// pci.h: rtw89_pci_rpp_fmt (RTL8922A)
inline constexpr uint32_t RTW89_PCI_RPP_POLLUTED = 0x80000000u;
inline constexpr uint32_t RTW89_PCI_RPP_SEQ = 0x7fff0000u;
inline constexpr uint32_t RTW89_PCI_RPP_TX_STATUS = 0x0000e000u;
inline constexpr uint32_t RTW89_PCI_RPP_QSEL = 0x00001f00u;
inline constexpr uint32_t RTW89_PCI_RPP_MACID = 0x000000ffu;
inline constexpr uint32_t R_BE_RXQ0_RXBD_NUM_V1 = 0xb050u;
inline constexpr uint32_t R_BE_RXQ0_RXBD_IDX_V1 = 0xb160u;
inline constexpr uint32_t R_BE_RXQ0_RXBD_DESA_L_V1 = 0xb300u;
inline constexpr uint32_t R_BE_RPQ0_RXBD_NUM_V1 = 0xb052u;
inline constexpr uint32_t R_BE_RPQ0_RXBD_IDX_V1 = 0xb164u;
inline constexpr uint32_t R_BE_RPQ0_RXBD_DESA_L_V1 = 0xb308u;
inline constexpr uint32_t TXBD_HW_IDX_MASK = 0xfff0000u;
inline constexpr uint32_t TXBD_HOST_IDX_MASK = 0xfffu;
inline constexpr uint32_t RTW89_PCI_RXBD_FS = 0x8000u;
inline constexpr uint32_t RTW89_PCI_RXBD_LS = 0x4000u;
inline constexpr uint32_t RTW89_PCI_RXBD_TAG = 0x1fff0000u;
inline constexpr uint32_t RTW89_PCI_RXBD_WRITE_SIZE = 0x3fffu;
inline constexpr uint32_t RTW89_PCI_TXBD_OPT_LS = 0x4000u;
inline constexpr uint32_t RTW89_PCI_TXBD_OPT_DMA_HI = 0x3fc0u;
inline constexpr uint32_t RTW89_PCI_RXBD_OPT_DMA_HI = 0x3fc0u;

// txrx.h, upstream register and field names retained.
inline constexpr uint32_t BE_RXD_RPKT_LEN_MASK = 0x3fffu;
inline constexpr uint32_t BE_RXD_RPKT_TYPE_MASK = 0x3f000000u;
inline constexpr uint32_t BE_RXD_SHIFT_MASK = 0xc000u;
inline constexpr uint32_t BE_RXD_DRV_INFO_SZ_MASK = 0xc0000u;
inline constexpr uint32_t BE_RXD_HDR_CNV_SZ_MASK = 0x300000u;
inline constexpr uint32_t BE_RXD_PHY_RPT_SZ_MASK = 0xc00000u;
inline constexpr uint32_t BE_RXD_LONG_RXD = 0x80000000u;

// fw.h, upstream register and field names retained.
inline constexpr uint32_t H2C_HDR_REC_ACK = 0x4000u;
inline constexpr uint32_t H2C_HDR_DONE_ACK = 0x8000u;
inline constexpr uint32_t H2C_CAT_MAC = 0x1u;
inline constexpr uint32_t H2C_CL_FW_INFO = 0x0u;
inline constexpr uint32_t H2C_FUNC_LOG_CFG = 0x0u;
inline constexpr uint32_t RTW89_C2H_HDR_W1_LEN = 0x3fffu;

// reg.h B_BE_TX_STOP1_MASK and pci.h B_BE_CLR_ALL_IDX_MASK / DMA_BUSY1_CHECK_BE.
inline constexpr uint32_t B_BE_TX_STOP1_MASK = 0x7fffu;
inline constexpr uint32_t B_BE_CLR_ALL_IDX_MASK = 0x7fffu;
inline constexpr uint32_t DMA_BUSY1_CHECK_BE = 0x7fffu;

// reg.h, firmware boot and datapath setup.
inline constexpr uint32_t R_BE_HCI_FUNC_EN = 0x7880u;
inline constexpr uint32_t B_BE_HCI_TXDMA_EN = 0x1u;
inline constexpr uint32_t B_BE_HCI_RXDMA_EN = 0x2u;
inline constexpr uint32_t R_BE_DMAC_TABLE_CTRL = 0x8420u;
inline constexpr uint32_t B_BE_DMAC_ADDR_MODE = 0x1000u;
inline constexpr uint32_t B_BE_DMA_MODE_MASK = 0x700u;
inline constexpr uint32_t R_BE_DMAC_FUNC_EN = 0x8400u;
inline constexpr uint32_t B_BE_WD_RLS_EN = 0x08000000u;
inline constexpr uint32_t B_BE_DLE_WDE_EN = 0x4000000u;
inline constexpr uint32_t B_BE_DLE_PLE_EN = 0x800000u;
inline constexpr uint32_t R_BE_DMAC_CLK_EN = 0x8404u;
inline constexpr uint32_t R_BE_DLE_EMPTY0 = 0x8430u;
inline constexpr uint32_t R_BE_DLE_EMPTY1 = 0x8434u;
inline constexpr uint32_t R_BE_SER_L1_DBG_CNT_0 = 0x8440u;
inline constexpr uint32_t R_BE_SER_L1_DBG_CNT_1 = 0x8444u;
inline constexpr uint32_t R_BE_SER_L1_DBG_CNT_3 = 0x844cu;
inline constexpr uint32_t R_BE_DMAC_ERR_ISR = 0x8524u;
inline constexpr uint32_t R_BE_DISP_ERROR_ISR0 = 0x8804u;
inline constexpr uint32_t R_BE_DISP_ERROR_ISR1 = 0x8808u;
inline constexpr uint32_t R_BE_DISP_ERROR_ISR2 = 0x880cu;
inline constexpr uint32_t R_BE_WDRLS_CFG = 0x9408u;
inline constexpr uint32_t B_BE_WDRLS_MODE_MASK = 0x3u;
inline constexpr uint32_t R_BE_WDRLS_ERR_ISR = 0x9434u;
inline constexpr uint32_t R_BE_RLSRPT0_CFG0 = 0x9440u;
inline constexpr uint32_t B_BE_RLSRPT0_QID_MASK = 0x3fu;
inline constexpr uint32_t R_BE_RLSRPT0_CFG1 = 0x9444u;
inline constexpr uint32_t B_BE_RLSRPT0_FLTR_MAP_MASK = 0x0f000000u;
inline constexpr uint32_t B_BE_RLSRPT0_TO_MASK = 0x00ff0000u;
inline constexpr uint32_t B_BE_RLSRPT0_AGGNUM_MASK = 0xffu;
inline constexpr uint32_t R_BE_SS_CTRL = 0xa310u;
inline constexpr uint32_t R_BE_CH0_PAGE_INFO = 0xb750u;
inline constexpr uint32_t R_BE_PUB_PAGE_INFO1 = 0xb79cu;
inline constexpr uint32_t R_BE_PUB_PAGE_INFO2 = 0xb7a0u;
inline constexpr uint32_t R_BE_CMAC_SHARE_ACQCHK_CFG_0 = 0xe010u;
inline constexpr uint32_t R_BE_GNT_SW_CTRL = 0xe348u;
inline constexpr uint32_t R_BE_PTA_GNT_VAL = 0xe34cu;
// RTL8922A uses rtw89_phy_gen_be, with the non-V1 BB wrapper bases.
inline constexpr uint32_t R_BE_PWR_MACID_PATH_BASE = 0xe500u;
inline constexpr uint32_t R_BE_PWR_MACID_LMT_BASE = 0xed00u;
inline constexpr uint32_t R_BE_CMAC_FUNC_EN = 0x10000u;
inline constexpr uint32_t B_BE_CMAC_TXEN = 0x20000000u;
inline constexpr uint32_t R_BE_TX_SUB_BAND_VALUE = 0x10088u;
inline constexpr uint32_t R_BE_PTCL_RRSR1 = 0x10090u;
inline constexpr uint32_t R_BE_CMAC_ERR_ISR = 0x10164u;
inline constexpr uint32_t R_BE_EDCA_BCNQ_PARAM = 0x10324u;
inline constexpr uint32_t R_BE_PREBKF_CFG_0 = 0x10338u;
inline constexpr uint32_t R_BE_CCA_CFG_0 = 0x10340u;
inline constexpr uint32_t B_BE_NO_GNT_WL_EN = 0x20u;
inline constexpr uint32_t R_BE_CTN_CFG_0 = 0x1034cu;
inline constexpr uint32_t R_BE_CTN_DRV_TXEN = 0x10398u;
inline constexpr uint32_t R_BE_TB_CHK_CCA_NAV = 0x103acu;
inline constexpr uint32_t R_BE_HE_SIFS_CHK_CCA_NAV = 0x103b4u;
inline constexpr uint32_t R_BE_HE_CTN_CHK_CCA_NAV = 0x103c4u;
inline constexpr uint32_t R_BE_SCHEDULE_ERR_ISR = 0x103ecu;
inline constexpr uint32_t R_BE_PORT_CFG_P0 = 0x10400u;
inline constexpr uint32_t R_BE_PTCL_COMMON_SETTING_0 = 0x10800u;
inline constexpr uint32_t R_BE_PTCL_ISR0 = 0x108c4u;
inline constexpr uint32_t R_BE_PTCL_ISR1 = 0x108ccu;
inline constexpr uint32_t R_BE_PTCL_FSM_MON = 0x108e8u;
inline constexpr uint32_t R_BE_PTCL_TX_CTN_SEL = 0x108ecu;
inline constexpr uint32_t B_BE_PTCL_BUSY = 0x80u;
inline constexpr uint32_t R_BE_PTCL_DBG_INFO = 0x108f0u;
inline constexpr uint32_t R_BE_TX_ERROR_FLAG = 0x10c6cu;
inline constexpr uint32_t R_BE_PHYINFO_ERR_ISR = 0x110fcu;
inline constexpr uint32_t R_BE_TRXPTCL_RESP_0 = 0x11004u;
inline constexpr uint32_t R_BE_TRXPTCL_RESP_1 = 0x11008u;
inline constexpr uint32_t R_BE_MAC_LOOPBACK = 0x11020u;
inline constexpr uint32_t B_BE_MACLBK_PLCP_DLY_MASK = 0x1ff00u;
inline constexpr uint32_t S_BE_MACLBK_PLCP_DLY_DEF = 0x28u;
inline constexpr uint32_t B_BE_MACLBK_EN = 1u;
inline constexpr uint32_t R_BE_RXTRIG_TEST_USER_2 = 0x110b0u;
inline constexpr uint32_t R_BE_WMAC_ACK_BA_RESP_LEGACY = 0x11200u;
inline constexpr uint32_t R_BE_WMAC_ACK_BA_RESP_HE = 0x11204u;
inline constexpr uint32_t R_BE_WMAC_ACK_BA_RESP_EHT_LEG_PUNC = 0x11208u;
inline constexpr uint32_t R_BE_TXPWR_ERR_FLAG = 0x128e4u;
inline constexpr uint32_t R_BE_PCIE_DMA_ISR = 0x30bcu;
inline constexpr uint32_t B_BE_DLE_WDE_CLK_EN = 0x4000000u;
inline constexpr uint32_t B_BE_DLE_PLE_CLK_EN = 0x800000u;
inline constexpr uint32_t R_BE_WDE_PKTBUF_CFG = 0x8c08u;
inline constexpr uint32_t B_BE_WDE_PAGE_SEL_MASK = 0x3u;
inline constexpr uint32_t B_BE_WDE_START_BOUND_MASK = 0x7f00u;
inline constexpr uint32_t B_BE_WDE_FREE_PAGE_NUM_MASK = 0x1fff0000u;
inline constexpr uint32_t R_BE_PLE_PKTBUF_CFG = 0x9008u;
inline constexpr uint32_t B_BE_PLE_PAGE_SEL_MASK = 0x3u;
inline constexpr uint32_t B_BE_PLE_START_BOUND_MASK = 0x7f00u;
inline constexpr uint32_t B_BE_PLE_FREE_PAGE_NUM_MASK = 0x1fff0000u;
inline constexpr uint32_t R_BE_WDE_QTA0_CFG = 0x8c40u;
inline constexpr uint32_t R_BE_PLE_QTA0_CFG = 0x9040u;
inline constexpr uint32_t B_BE_WDE_Q0_MAX_SIZE_MASK = 0xfff0000u;
inline constexpr uint32_t B_BE_WDE_Q0_MIN_SIZE_MASK = 0xfffu;
inline constexpr uint32_t B_BE_PLE_Q0_MAX_SIZE_MASK = 0xfff0000u;
inline constexpr uint32_t B_BE_PLE_Q0_MIN_SIZE_MASK = 0xfffu;
inline constexpr uint32_t R_AX_WDE_INI_STATUS = 0x8d00u;
inline constexpr uint32_t B_AX_WDE_Q_MGN_INI_RDY = 0x2u;
inline constexpr uint32_t B_AX_WDE_BUF_MGN_INI_RDY = 0x1u;
inline constexpr uint32_t R_AX_WDE_DBG_FUN_INTF_CTL = 0x8d10u;
inline constexpr uint32_t R_AX_WDE_DBG_FUN_INTF_DATA = 0x8d14u;
inline constexpr uint32_t R_AX_PLE_INI_STATUS = 0x9100u;
inline constexpr uint32_t B_AX_PLE_Q_MGN_INI_RDY = 0x2u;
inline constexpr uint32_t B_AX_PLE_BUF_MGN_INI_RDY = 0x1u;
inline constexpr uint32_t R_AX_PLE_DBG_FUN_INTF_CTL = 0x9110u;
inline constexpr uint32_t R_AX_PLE_DBG_FUN_INTF_DATA = 0x9114u;
inline constexpr uint32_t B_AX_WDE_DFI_ACTIVE = 0x80000000u;
inline constexpr uint32_t B_AX_WDE_DFI_TRGSEL_MASK = 0x000f0000u;
inline constexpr uint32_t B_AX_DLE_RSV_PGNUM = 0x00000fffu;
inline constexpr uint32_t B_AX_DLE_USE_PGNUM = 0x0fff0000u;
inline constexpr uint32_t R_BE_HCI_FC_CTRL = 0xb700u;
inline constexpr uint32_t B_BE_HCI_FC_EN = 0x1u;
inline constexpr uint32_t B_BE_HCI_FC_CH12_EN = 0x8u;
inline constexpr uint32_t R_BE_CH_PAGE_CTRL = 0xb704u;
inline constexpr uint32_t B_BE_PREC_PAGE_CH12_V1_MASK = 0x3f0000u;
inline constexpr uint32_t R_BE_DMAC_SYS_CR32B = 0x842cu;
inline constexpr uint32_t B_BE_DMAC_BB_PHY0_MASK = 0xffffu;
inline constexpr uint32_t R_BE_FEN_RST_ENABLE = 0x0084u;
inline constexpr uint32_t B_BE_FEN_BB_IP_RSTN = 0x2u;
inline constexpr uint32_t B_BE_FEN_BBPLAT_RSTB = 0x1u;
inline constexpr uint32_t B_BE_BOOT_RDY0 = 0x4u;
inline constexpr uint32_t R_BE_MEM_PWR_CTRL = 0x00d0u;
inline constexpr uint32_t B_BE_MEM_BBMCU0_DS_V1 = 0x20000u;
inline constexpr uint32_t R_BE_HCI_OPT_CTRL = 0x0074u;
inline constexpr uint32_t BIT_WAKE_CTRL_V1 = 0x800000u;

// pci.h, firmware boot and datapath setup.
inline constexpr uint32_t B_BE_HAXI_MST_BUSY = 0x80000000u;
inline constexpr uint32_t R_BE_RX_APPEND_MODE = 0x8920u;

// fw.h, firmware boot and datapath setup.
inline constexpr uint32_t H2C_HDR_CAT = 0x3u;
inline constexpr uint32_t H2C_HDR_CLASS = 0xfcu;
inline constexpr uint32_t H2C_HDR_FUNC = 0xff00u;
inline constexpr uint32_t H2C_HDR_TOTAL_LEN = 0x3fffu;
inline constexpr uint32_t RTW89_C2H_HDR_W0_CATEGORY = 0x3u;
inline constexpr uint32_t RTW89_C2H_HDR_W0_CLASS = 0xfcu;
inline constexpr uint32_t RTW89_C2H_HDR_W0_FUNC = 0xff00u;
inline constexpr uint32_t RTW89_C2H_DONE_ACK_W2_H2C_RETURN = 0xff0000u;
inline constexpr uint32_t RTW89_C2H_DONE_ACK_W2_H2C_SEQ = 0xff000000u;

// reg.h, PCIe pre-init watchdog and power settings.
inline constexpr uint32_t R_BE_SYS_PW_CTRL = 0x0004u;
inline constexpr uint32_t B_BE_PSUS_OFF_CAPC_EN = 0x4000u;
inline constexpr uint32_t R_BE_SYS_PAGE_CLK_GATED = 0x000cu;
inline constexpr uint32_t B_BE_CPHY_POWER_READY_CHK = 0x1000000u;
inline constexpr uint32_t B_BE_PCIE_PRST_DEBUNC_PERIOD_MASK = 0xc00000u;
inline constexpr uint32_t B_BE_SYM_PRST_DEBUNC_SEL = 0x200000u;
inline constexpr uint32_t B_BE_CPHY_AUXCLK_OP = 0x100000u;
inline constexpr uint32_t B_BE_SOP_OFFPOOBS_PC = 0x40000u;
inline constexpr uint32_t R_BE_SYS_SDIO_CTRL = 0x0070u;
inline constexpr uint32_t B_BE_PCIE_DIS_L2__CTRL_LDO_HCI = 0x8000u;
inline constexpr uint32_t B_BE_PCIE_DIS_L2_RTK_PERST = 0x4000u;
inline constexpr uint32_t B_BE_PCIE_FORCE_IBX_EN = 0x1000u;
inline constexpr uint32_t B_BE_R_SYM_AUTOLOAD_WITH_PMC_SEL = 0x1000000u;
inline constexpr uint32_t R_BE_AON_WDT_TMR = 0x306cu;
inline constexpr uint32_t R_BE_MDIO_WDT_TMR = 0x3090u;
inline constexpr uint32_t R_BE_LA_MODE_WDT_TMR = 0x309cu;
inline constexpr uint32_t R_BE_WDT_AR_TMR = 0x3144u;
inline constexpr uint32_t R_BE_WDT_AW_TMR = 0x3150u;
inline constexpr uint32_t R_BE_WLAN_WDT_TMR = 0x3054u;
inline constexpr uint32_t R_BE_WDT_W_TMR = 0x315cu;
inline constexpr uint32_t R_BE_AXIDMA_WDT_TMR = 0x3060u;
inline constexpr uint32_t R_BE_WDT_B_TMR = 0x3164u;
inline constexpr uint32_t R_BE_WDT_R_TMR = 0x316cu;
inline constexpr uint32_t R_BE_LOCAL_WDT_TMR = 0x3084u;

// pci.h, PCIe pre-init watchdog and power settings.
inline constexpr uint32_t R_BE_PCIE_FRZ_CLK = 0x3004u;
inline constexpr uint32_t B_BE_PCIE_EN_AUX_CLK = 0x1u;
inline constexpr uint32_t R_BE_PCIE_PS_CTRL = 0x3008u;
inline constexpr uint32_t B_BE_CMAC_EXIT_L1_EN = 0x80u;
inline constexpr uint32_t R_BE_PCIE_MIX_CFG = 0x300cu;
inline constexpr uint32_t B_BE_ASPM_CTRL_L1 = 1u << 17;
inline constexpr uint32_t B_BE_L1SUB_ENABLE = 1u;
inline constexpr uint32_t R_BE_L1_CLK_CTRL = 0x3010u;
inline constexpr uint32_t B_BE_CLK_PM_EN = 1u;
inline constexpr uint32_t R_BE_PCIE_LAT_CTRL = 0x3044u;
inline constexpr uint32_t B_BE_SYM_AUX_CLK_SEL = 0x8000u;
inline constexpr uint32_t B_BE_CLK_REQ_LAT_MASK = 0xf0u;
inline constexpr uint32_t R_BE_L1_2_CTRL_HCILDO = 0x3110u;
inline constexpr uint32_t B_BE_PCIE_DIS_L1_2_CTRL_HCILDO = 0x1u;
inline constexpr uint32_t R_BE_PL1_DBG_INFO = 0x3120u;
inline constexpr uint32_t R_BE_SER_PL1_CTRL = 0x34a8u;
inline constexpr uint32_t B_BE_PL1_SER_PL1_EN = 1u << 31;
inline constexpr uint32_t B_BE_PL1_TIMER_UNIT_MASK = 7u << 17;
inline constexpr uint32_t R_BE_REG_PL1_MASK = 0x34b0u;
inline constexpr uint32_t B_BE_SER_PMU_IMR = 1u << 0;
inline constexpr uint32_t B_BE_SER_L1SUB_IMR = 1u << 1;
inline constexpr uint32_t B_BE_SER_PM_MASTER_IMR = 1u << 2;
inline constexpr uint32_t B_BE_SER_LTSSM_IMR = 1u << 3;
inline constexpr uint32_t B_BE_SER_PM_CLK_MASK = 1u << 4;
inline constexpr uint32_t B_BE_SER_PCLKREQ_ACK_MASK = 1u << 5;
inline constexpr uint32_t R_BE_REG_PL1_ISR = 0x34b4u;

// reg.h: BE CMAC0 TX power tables and TPU controls.
inline constexpr uint32_t R_BE_PWR_REF_CTRL = 0x11a20u;
inline constexpr uint32_t B_BE_PWR_OFST_LMT_DB = 0x0ff80000u;
inline constexpr uint32_t R_BE_PWR_OFST_LMTBF = 0x11a24u;
inline constexpr uint32_t B_BE_PWR_OFST_LMTBF_DB = 0x000001ffu;
inline constexpr uint32_t R_BE_PWR_FORCE_LMT = 0x11a28u;
inline constexpr uint32_t B_BE_PWR_FORCE_LMT_ON = 0x40u;
inline constexpr uint32_t R_BE_PWR_RATE_CTRL = 0x11a2cu;
inline constexpr uint32_t B_BE_PWR_OFST_BYRATE_DB = 0x1ffu;
inline constexpr uint32_t B_BE_FORCE_PWR_BY_RATE_EN = 0x80000u;
inline constexpr uint32_t B_BE_FORCE_PWR_BY_RATE_VAL = 0x1ff00000u;
inline constexpr uint32_t R_BE_PWR_RATE_OFST_CTRL = 0x11a30u;
inline constexpr uint32_t R_BE_PWR_RATE_OFST_END = 0x11a38u;
inline constexpr uint32_t R_BE_PWR_BOOST = 0x11a40u;
inline constexpr uint32_t B_BE_PWR_FORCE_RATE_ON = 0x20000000u;
inline constexpr uint32_t R_BE_PWR_OFST_RULMT = 0x11a44u;
inline constexpr uint32_t B_BE_PWR_OFST_RULMT_DB = 0x0003fe00u;
inline constexpr uint32_t B_BE_PWR_FORCE_RU_ON = 1u << 18;
inline constexpr uint32_t B_BE_PWR_FORCE_RU_ENON = 1u << 28;
inline constexpr uint32_t R_BE_PWR_FORCE_MACID = 0x11a48u;
inline constexpr uint32_t B_BE_PWR_FORCE_MACID_ALL = 0x000ffe00u;
inline constexpr uint32_t R_BE_PWR_REG_CTRL = 0x11a50u;
inline constexpr uint32_t R_BE_PWR_COEX_CTRL = 0x11a54u;
inline constexpr uint32_t B_BE_PWR_FORCE_COEX_ON = 0x38000000u;
inline constexpr uint32_t R_BE_PWR_OFST_SW = 0x11ae8u;
inline constexpr uint32_t B_BE_PWR_OFST_SW_DB = 0x0f000000u;
inline constexpr uint32_t R_BE_PWR_FTM = 0x11b00u;
inline constexpr uint32_t R_BE_PWR_FTM_SS = 0x11b04u;
inline constexpr uint32_t B_BE_PWR_BY_RATE_DBW_ON = 0x0c000000u;
inline constexpr uint32_t R_BE_PWR_BY_RATE = 0x11e00u;
inline constexpr uint32_t R_BE_PWR_BY_RATE_MAX = 0x11fa8u;
inline constexpr uint32_t R_BE_PWR_LMT = 0x11facu;
inline constexpr uint32_t R_BE_PWR_LMT_MAX = 0x12040u;
inline constexpr uint32_t R_BE_PWR_RU_LMT = 0x12048u;
inline constexpr uint32_t R_BE_PWR_RU_LMT_MAX = 0x120e4u;
}
