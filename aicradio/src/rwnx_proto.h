// SPDX-License-Identifier: GPL-2.0-only
// Byte-accurate wire protocol helpers for AICSemi AIC8800DC / AIC8800DW USB
// (derived from idawnlight/AIC8800DC & ggorbi99-dev/aic8800-monitor-injection).
//
// IMPORTANT: Never cast MSVC C/C++ bitfield structs onto wire buffers (MSVC
// packs mixed-type bitfields differently from GCC __packed). All serialization
// and parsing here uses explicit little-endian byte offsets.
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <vector>

namespace rwnx {

// ---- USB IDs & framing constants ----
constexpr uint16_t kVidAic = 0xA69Cu;
constexpr uint16_t kPidAic8800Dc = 0x88DCu;
constexpr uint16_t kPidAic8800Dw = 0x88DDu;
// UGREEN CM760 / AIC8800DC Wi-Fi only (upstream Linux macro: USB_PRODUCT_ID_AIC8800FC_U2)
constexpr uint16_t kPidAic8800DcWifiOnly = 0x88DEu;
constexpr uint16_t kPidAicCdrom1 = 0x5721u;
constexpr uint16_t kPidAicCdrom2 = 0x5722u;

constexpr uint8_t kUsbTypeData = 0x00u;
constexpr uint8_t kUsbTypeDataTx = 0x01u;
constexpr uint8_t kUsbTypeCfg = 0x10u;
constexpr uint8_t kUsbTypeCfgCmd = 0x11u;
constexpr uint8_t kUsbTypeCfgCmdRsp = 0x11u;
constexpr uint8_t kUsbTypeCfgDataCfm = 0x12u;
constexpr uint8_t kUsbTypeCfgPrint = 0x13u;

constexpr uint32_t kIpcMsgE2aValidPattern = 0xADDEDE2Au;
constexpr size_t kRxHwHdrLen = 60u;    // sizeof(hw_rxhdr)=56 + 4B USB/SDIO word alignment
constexpr size_t kTxHostDescLen = 28u; // sizeof(struct hostdesc) with FULLMAC=1, MUMIMO=0
constexpr size_t kTxUsbHdrLen = 4u;
constexpr size_t kTxAlignment = 4u;
constexpr size_t kMaxUsbLenField = 0x0FFFu;
constexpr size_t kMaxUsbCmdParamLen = kMaxUsbLenField - 12u; // lmac_len (8 + param_len) + 4 <= 0x0FFF
constexpr size_t kMaxUsbRawTxFrameLen =
    (kMaxUsbLenField & ~(kTxAlignment - 1u)) - (kTxUsbHdrLen + kTxHostDescLen); // 4060 bytes

// ---- Chip memory addresses (AIC8800DC / DW) ----
constexpr uint32_t kRamLmacFwAddr = 0x00150000u;
constexpr uint32_t kRomFmacFwAddr = 0x00010000u;
constexpr uint32_t kRomFmacPatchAddr = 0x00180000u;
constexpr uint32_t kRomFmacCalibAddr = 0x00130000u;
constexpr uint32_t kCalibEntryAddr = 0x00130009u;
constexpr uint32_t kCfgBaseAddr = 0x00010164u;
constexpr uint32_t kPatchVarGrpMagic = 0x47564150u;
constexpr uint8_t kChipIdHMask = 0xC0u;

// ---- Boot types for DBG_START_APP_REQ ----
constexpr uint32_t kHostStartAppAuto = 1u;
constexpr uint32_t kHostStartAppFncall = 4u;
constexpr uint32_t kHostStartAppDummy = 5u;

// ---- LMAC Task IDs ----
constexpr uint16_t kTaskMm = 0u;
constexpr uint16_t kTaskDbg = 1u;
constexpr uint16_t kTaskMe = 5u;
constexpr uint16_t kDrvTaskId = 100u;

constexpr uint16_t first_msg(uint16_t task) { return static_cast<uint16_t>(task << 10); }

// ---- MM Message IDs (TASK_MM = 0) ----
constexpr uint16_t kMmResetReq = first_msg(kTaskMm) + 0;
constexpr uint16_t kMmResetCfm = first_msg(kTaskMm) + 1;
constexpr uint16_t kMmStartReq = first_msg(kTaskMm) + 2;
constexpr uint16_t kMmStartCfm = first_msg(kTaskMm) + 3;
constexpr uint16_t kMmVersionReq = first_msg(kTaskMm) + 4;
constexpr uint16_t kMmVersionCfm = first_msg(kTaskMm) + 5;
constexpr uint16_t kMmAddIfReq = first_msg(kTaskMm) + 6;
constexpr uint16_t kMmAddIfCfm = first_msg(kTaskMm) + 7;
constexpr uint16_t kMmRemoveIfReq = first_msg(kTaskMm) + 8;
constexpr uint16_t kMmRemoveIfCfm = first_msg(kTaskMm) + 9;
constexpr uint16_t kMmSetFilterReq = first_msg(kTaskMm) + 14;
constexpr uint16_t kMmSetFilterCfm = first_msg(kTaskMm) + 15;
constexpr uint16_t kMmSetChannelReq = first_msg(kTaskMm) + 16;
constexpr uint16_t kMmSetChannelCfm = first_msg(kTaskMm) + 17;
constexpr uint16_t kMmSetCoexReq = first_msg(kTaskMm) + 101;
constexpr uint16_t kMmSetCoexCfm = first_msg(kTaskMm) + 102;
constexpr uint16_t kMmSetRfConfigReq = first_msg(kTaskMm) + 103;
constexpr uint16_t kMmSetRfConfigCfm = first_msg(kTaskMm) + 104;
constexpr uint16_t kMmSetRfCalibReq = first_msg(kTaskMm) + 105;
constexpr uint16_t kMmSetRfCalibCfm = first_msg(kTaskMm) + 106;
constexpr uint16_t kMmGetMacAddrReq = first_msg(kTaskMm) + 115;
constexpr uint16_t kMmGetMacAddrCfm = first_msg(kTaskMm) + 116;
constexpr uint16_t kMmSetTxpwrIdxLvlReq = first_msg(kTaskMm) + 119;
constexpr uint16_t kMmSetTxpwrIdxLvlCfm = first_msg(kTaskMm) + 120;
constexpr uint16_t kMmSetTxpwrOfstReq = first_msg(kTaskMm) + 121;
constexpr uint16_t kMmSetTxpwrOfstCfm = first_msg(kTaskMm) + 122;
constexpr uint16_t kMmSetStackStartReq = first_msg(kTaskMm) + 123;
constexpr uint16_t kMmSetStackStartCfm = first_msg(kTaskMm) + 124;
constexpr uint16_t kMmGetFwVersionReq = first_msg(kTaskMm) + 128;
constexpr uint16_t kMmGetFwVersionCfm = first_msg(kTaskMm) + 129;

// ---- DBG Message IDs (TASK_DBG = 1) ----
constexpr uint16_t kDbgMemReadReq = first_msg(kTaskDbg) + 0;
constexpr uint16_t kDbgMemReadCfm = first_msg(kTaskDbg) + 1;
constexpr uint16_t kDbgMemWriteReq = first_msg(kTaskDbg) + 2;
constexpr uint16_t kDbgMemWriteCfm = first_msg(kTaskDbg) + 3;
constexpr uint16_t kDbgMemBlockWriteReq = first_msg(kTaskDbg) + 11;
constexpr uint16_t kDbgMemBlockWriteCfm = first_msg(kTaskDbg) + 12;
constexpr uint16_t kDbgStartAppReq = first_msg(kTaskDbg) + 13;
constexpr uint16_t kDbgStartAppCfm = first_msg(kTaskDbg) + 14;
constexpr uint16_t kDbgMemMaskWriteReq = first_msg(kTaskDbg) + 17;
constexpr uint16_t kDbgMemMaskWriteCfm = first_msg(kTaskDbg) + 18;

// ---- ME Message IDs (TASK_ME = 5) ----
constexpr uint16_t kMeConfigReq = first_msg(kTaskMe) + 0;
constexpr uint16_t kMeConfigCfm = first_msg(kTaskMe) + 1;
constexpr uint16_t kMeChanConfigReq = first_msg(kTaskMe) + 2;
constexpr uint16_t kMeChanConfigCfm = first_msg(kTaskMe) + 3;
constexpr uint16_t kMeConfigMonitorReq = first_msg(kTaskMe) + 17;
constexpr uint16_t kMeConfigMonitorCfm = first_msg(kTaskMe) + 18;

// ---- VIF types (MM_ADD_IF_REQ.type) ----
constexpr uint8_t kMmSta = 0u;
constexpr uint8_t kMmIbss = 1u;
constexpr uint8_t kMmAp = 2u;
constexpr uint8_t kMmMeshPoint = 3u;
constexpr uint8_t kMmMonitor = 4u;

// ---- PHY Band & BW ----
constexpr uint8_t kPhyBand2G4 = 0u;
constexpr uint8_t kPhyBand5G = 1u;
constexpr uint8_t kPhyChnlBw20 = 0u;
constexpr uint8_t kPhyChnlBw40 = 1u;
constexpr uint8_t kPhyChnlBw80 = 2u;

// ---- TXU Control Flags (hostdesc.flags) ----
constexpr uint16_t kTxuCntrlRetry = (1u << 0);
constexpr uint16_t kTxuCntrlMoreData = (1u << 2);
constexpr uint16_t kTxuCntrlMgmt = (1u << 3);
constexpr uint16_t kTxuCntrlMgmtNoCck = (1u << 4);
constexpr uint16_t kTxuCntrlMgmtRobust = (1u << 7);

// ---- HW Queue indices (hostdesc.ac) ----
constexpr uint8_t kHwqBk = 0u;
constexpr uint8_t kHwqBe = 1u;
constexpr uint8_t kHwqVi = 2u;
constexpr uint8_t kHwqVo = 3u;
constexpr uint8_t kHwqBcmc = 4u;

// ---- TX Rate Control encoding (hal_desc.h) ----
constexpr uint8_t kFormatModNonHt = 0u;
constexpr uint8_t kFormatModHtMf = 2u;
constexpr uint8_t kFormatModVht = 4u;
constexpr uint8_t kFormatModHeSu = 5u;

constexpr uint8_t kHwRate1Mbps = 0u;
constexpr uint8_t kHwRate6Mbps = 4u;
constexpr uint8_t kHwRate12Mbps = 6u;
constexpr uint8_t kHwRate24Mbps = 8u;
constexpr uint8_t kHwRate54Mbps = 11u;

constexpr uint16_t encode_rate_config(uint8_t format_mod, uint8_t bw, uint8_t rate_idx, bool short_gi = false) {
  return static_cast<uint16_t>(((format_mod & 0x7u) << 11) |
                               ((short_gi ? 1u : 0u) << 9) |
                               ((bw & 0x3u) << 7) |
                               (rate_idx & 0x7Fu));
}

// ---- RX Filter register bits (reg_access.h) ----
constexpr uint32_t kNxmacAcceptMulticast = (1u << 2);
constexpr uint32_t kNxmacAcceptBroadcast = (1u << 3);
constexpr uint32_t kNxmacAcceptOtherBssid = (1u << 4);
constexpr uint32_t kNxmacAcceptErrorFrames = (1u << 5);
constexpr uint32_t kNxmacAcceptUnicast = (1u << 6);
constexpr uint32_t kNxmacAcceptMyUnicast = (1u << 7);
constexpr uint32_t kNxmacAcceptProbeReq = (1u << 8);
constexpr uint32_t kNxmacAcceptProbeResp = (1u << 9);
constexpr uint32_t kNxmacAcceptBeacon = (1u << 10);
constexpr uint32_t kNxmacAcceptAllBeacon = (1u << 13);
constexpr uint32_t kNxmacAcceptOtherMgmt = (1u << 15);
constexpr uint32_t kNxmacAcceptBar = (1u << 16);
constexpr uint32_t kNxmacAcceptBa = (1u << 17);
constexpr uint32_t kNxmacAcceptPsPoll = (1u << 18);
constexpr uint32_t kNxmacAcceptAck = (1u << 21);
constexpr uint32_t kNxmacAcceptData = (1u << 24);
constexpr uint32_t kNxmacAcceptQData = (1u << 26);
constexpr uint32_t kNxmacAcceptQosNull = (1u << 28);
constexpr uint32_t kNxmacAcceptOtherData = (1u << 29);

constexpr uint32_t kRxFilterNotChangeable =
    kNxmacAcceptQosNull | kNxmacAcceptQData | kNxmacAcceptData |
    kNxmacAcceptOtherMgmt | kNxmacAcceptMyUnicast | kNxmacAcceptBroadcast |
    kNxmacAcceptBeacon | kNxmacAcceptProbeResp;

constexpr uint32_t kRxFilterMonitorPromisc =
    kRxFilterNotChangeable | kNxmacAcceptOtherBssid | kNxmacAcceptMulticast |
    kNxmacAcceptUnicast | kNxmacAcceptAllBeacon | kNxmacAcceptProbeReq |
    kNxmacAcceptPsPoll | kNxmacAcceptBa | kNxmacAcceptBar | kNxmacAcceptOtherData;

// ---- AWDL constants ----
constexpr std::array<uint8_t, 6> kAwdlBssid = {0x00, 0x25, 0x00, 0xFF, 0x94, 0x73};
constexpr std::array<uint8_t, 6> kBroadcastMac = {0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF};
constexpr std::array<uint8_t, 3> kAppleOui = {0x00, 0x17, 0xF2};

// ---- Little-endian helpers ----
inline void put_u16(uint8_t *p, uint16_t v) {
  p[0] = static_cast<uint8_t>(v & 0xFFu);
  p[1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
}
inline void put_u32(uint8_t *p, uint32_t v) {
  p[0] = static_cast<uint8_t>(v & 0xFFu);
  p[1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
  p[2] = static_cast<uint8_t>((v >> 16) & 0xFFu);
  p[3] = static_cast<uint8_t>((v >> 24) & 0xFFu);
}
inline uint16_t get_u16(const uint8_t *p) {
  return static_cast<uint16_t>(p[0] | (static_cast<uint16_t>(p[1]) << 8));
}
inline uint32_t get_u32(const uint8_t *p) {
  return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
         (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
}
inline int8_t get_i8(const uint8_t *p) { return static_cast<int8_t>(p[0]); }

inline uint16_t channel_24g_to_freq(uint8_t ch) {
  if (ch >= 1 && ch <= 13) return static_cast<uint16_t>(2407u + ch * 5u);
  if (ch == 14) return 2484u;
  return 0u;
}

// ---- USB A2E command packet builder (rwnx_cmds.c:aicwf_set_cmd_tx) ----
inline std::vector<uint8_t> build_usb_cmd_packet(uint16_t msg_id,
                                                 uint16_t dest_id,
                                                 uint16_t src_id,
                                                 const uint8_t *param,
                                                 uint16_t param_len) {
  if (param_len > kMaxUsbCmdParamLen || (param_len > 0u && !param)) {
    return {};
  }
  const uint16_t lmac_len = static_cast<uint16_t>(8u + param_len);
  const uint16_t usb_len_field = static_cast<uint16_t>(lmac_len + 4u);
  std::vector<uint8_t> buf(16u + param_len, 0u);
  buf[0] = static_cast<uint8_t>(usb_len_field & 0xFFu);
  buf[1] = static_cast<uint8_t>((usb_len_field >> 8) & 0x0Fu);
  buf[2] = kUsbTypeCfgCmd; // 0x11
  buf[3] = 0x00u;
  // Bytes 4..7: dummy word (0)
  put_u16(&buf[8], msg_id);
  put_u16(&buf[10], dest_id);
  put_u16(&buf[12], src_id);
  put_u16(&buf[14], param_len);
  if (param && param_len > 0) {
    std::memcpy(&buf[16], param, param_len);
  }
  return buf;
}

// ---- USB TX Raw 802.11 packet builder ----
enum class TxPathMode {
  CfmRing,   // status_desc_addr = (1 << 31) | ring_idx (recommended; required by D80/DC FW)
  FixedRate, // status_desc_addr = (1 << 30) | rate_config (A/B test path)
  AutoZero,  // status_desc_addr = 0 (A/B test path)
};

inline std::vector<uint8_t> build_usb_raw_tx_packet(const uint8_t *frame,
                                                    size_t frame_len,
                                                    uint8_t vif_idx,
                                                    TxPathMode mode,
                                                    uint32_t ring_idx,
                                                    uint16_t rate_config,
                                                    uint16_t txu_flags,
                                                    uint8_t ac = kHwqVo,
                                                    uint8_t tid = 0xFFu,
                                                    uint8_t staid = 0xFFu) {
  if (!frame || frame_len == 0u || frame_len > kMaxUsbRawTxFrameLen) {
    return {};
  }
  const size_t raw_total = kTxUsbHdrLen + kTxHostDescLen + frame_len;
  const size_t aligned_total = (raw_total + (kTxAlignment - 1u)) & ~(kTxAlignment - 1u);
  if (aligned_total > kMaxUsbLenField) {
    return {};
  }
  std::vector<uint8_t> buf(aligned_total, 0u);

  // [0..3] USB Data TX header (aicwf_usb.c:1777-1781)
  buf[0] = static_cast<uint8_t>(aligned_total & 0xFFu);
  buf[1] = static_cast<uint8_t>((aligned_total >> 8) & 0x0Fu);
  buf[2] = kUsbTypeDataTx; // 0x01
  buf[3] = 0x00u;

  // [4..31] struct hostdesc (28 bytes, ipc_shared.h:131-173, FULLMAC=y, MUMIMO=n)
  uint8_t *hd = &buf[4];
  put_u16(&hd[0], static_cast<uint16_t>(frame_len)); // packet_len
  put_u16(&hd[2], 0u);                               // flags_ext
  uint32_t status_desc_addr = 0u;
  if (mode == TxPathMode::CfmRing) {
    status_desc_addr = (1u << 31) | (ring_idx & 0x3FFFFFFFu);
  } else if (mode == TxPathMode::FixedRate) {
    status_desc_addr = (1u << 30) | static_cast<uint32_t>(rate_config);
  }
  put_u32(&hd[4], status_desc_addr);
  // [8..13] eth_dest_addr (0), [14..19] eth_src_addr (0), [20..21] ethertype (0)
  hd[22] = ac;
  hd[23] = tid;
  hd[24] = vif_idx;
  hd[25] = staid;
  put_u16(&hd[26], txu_flags);

  // [32..32+frame_len-1] raw 802.11 MPDU (no radiotap, no FCS)
  if (frame && frame_len > 0) {
    std::memcpy(&buf[32], frame, frame_len);
  }
  return buf;
}

// ---- USB RX packet parser ----
enum class UsbRxKind {
  Invalid,
  Data,
  CmdRsp,
  DataCfm,
  FwPrint,
};

struct ParsedRxData {
  uint16_t frm_len = 0;
  uint64_t tsf = 0;
  uint8_t format_mod = 0;
  uint8_t ch_bw = 0;
  int8_t rssi_leg = -127;
  int8_t rssi1 = -127;
  // On Wi-Fi 6 / 11ax modems (__MDM_MAJOR_VERSION(phy_2) > 0), firmware populates
  // rssi_leg (offset 14) and Linux copies rssi1 = rssi_leg in rwnx_rx_vector_convert().
  int8_t best_rssi() const { return (rssi_leg < 0) ? rssi_leg : rssi1; }
  bool fcs_err = false;
  bool phy_err = false;
  bool frm_successful_rx = false;
  uint8_t band = 0;
  uint16_t prim20_freq = 0;
  bool is_monitor_vif = false;
  bool flags_upload = false;
  uint8_t vif_idx = 0xFFu;
  const uint8_t *frame = nullptr;
  size_t frame_len = 0;
};

struct ParsedCmdRsp {
  uint16_t id = 0;
  uint16_t dest_id = 0;
  uint16_t src_id = 0;
  uint16_t param_len = 0;
  uint32_t pattern = 0;
  const uint8_t *param = nullptr;
};

struct ParsedDataCfm {
  uint32_t status = 0;
  uint32_t used_idx = 0;
  bool tx_done() const { return (status & 0x1u) != 0u; }
  bool retry_required() const { return (status & 0x2u) != 0u; }
  bool sw_retry_required() const { return (status & 0x4u) != 0u; }
  bool acknowledged() const { return (status & 0x8u) != 0u; }
};

struct ParsedUsbRx {
  UsbRxKind kind = UsbRxKind::Invalid;
  ParsedRxData data{};
  ParsedCmdRsp cmd_rsp{};
  ParsedDataCfm data_cfm{};
  std::string fw_print;
};

inline ParsedUsbRx parse_usb_rx_packet(const uint8_t *buf, size_t len) {
  ParsedUsbRx out{};
  if (!buf || len < 4u) return out;

  const uint16_t pkt_len = get_u16(&buf[0]);
  const uint8_t type_byte = buf[2];

  if ((type_byte & kUsbTypeCfg) != kUsbTypeCfg) {
    // USB_TYPE_DATA: 60-byte hw_rxhdr + alignment pad, followed by 802.11 frame
    if (len < kRxHwHdrLen) return out;
    out.kind = UsbRxKind::Data;
    auto &d = out.data;
    d.frm_len = pkt_len;
    d.tsf = static_cast<uint64_t>(get_u32(&buf[4])) |
            (static_cast<uint64_t>(get_u32(&buf[8])) << 32);
    d.format_mod = buf[12] & 0x0Fu;
    d.ch_bw = (buf[12] >> 4) & 0x07u;
    d.rssi_leg = get_i8(&buf[14]);
    d.rssi1 = get_i8(&buf[17]);

    const uint32_t st = get_u32(&buf[36]);
    d.phy_err = ((st >> 7) & 1u) != 0u;
    d.fcs_err = ((st >> 8) & 1u) != 0u;
    d.frm_successful_rx = ((st >> 13) & 1u) != 0u;

    d.band = buf[40];
    d.prim20_freq = get_u16(&buf[42]);

    const uint32_t flags = get_u32(&buf[48]);
    d.flags_upload = ((flags >> 6) & 1u) != 0u;
    d.is_monitor_vif = ((flags >> 7) & 1u) != 0u;
    d.vif_idx = static_cast<uint8_t>((flags >> 8) & 0xFFu);

    const size_t avail = len - kRxHwHdrLen;
    d.frame = &buf[kRxHwHdrLen];
    d.frame_len = (d.frm_len <= avail) ? static_cast<size_t>(d.frm_len) : avail;
    return out;
  }

  const uint8_t cfg_type = type_byte & 0x7Fu;
  if (cfg_type == kUsbTypeCfgCmdRsp) {
    if (len < 16u) return out;
    out.kind = UsbRxKind::CmdRsp;
    out.cmd_rsp.id = get_u16(&buf[4]);
    out.cmd_rsp.dest_id = get_u16(&buf[6]);
    out.cmd_rsp.src_id = get_u16(&buf[8]);
    out.cmd_rsp.param_len = get_u16(&buf[10]);
    out.cmd_rsp.pattern = get_u32(&buf[12]);
    if (len >= 16u + out.cmd_rsp.param_len) {
      out.cmd_rsp.param = &buf[16];
    } else {
      out.cmd_rsp.param_len = static_cast<uint16_t>(len - 16u);
      out.cmd_rsp.param = &buf[16];
    }
    return out;
  }

  if (cfg_type == kUsbTypeCfgDataCfm) {
    if (len < 12u) return out;
    out.kind = UsbRxKind::DataCfm;
    out.data_cfm.status = get_u32(&buf[4]);
    out.data_cfm.used_idx = get_u32(&buf[8]);
    return out;
  }

  if (cfg_type == kUsbTypeCfgPrint) {
    out.kind = UsbRxKind::FwPrint;
    const size_t n = (len > 4u) ? ((pkt_len < len - 4u) ? pkt_len : (len - 4u)) : 0u;
    out.fw_print.assign(reinterpret_cast<const char *>(&buf[4]), n);
    return out;
  }

  return out;
}

// ---- 802.11 & AWDL frame classification ----
enum class FrameClass {
  Other,
  Beacon,
  ProbeReq,
  ProbeResp,
  ActionOther,
  AwdlPsf,
  AwdlMif,
  AwdlActionOther,
  AwdlData,
  DataOther,
  ControlAck,
  ControlOther,
};

struct FrameSummary {
  FrameClass cls = FrameClass::Other;
  uint8_t fc0 = 0;
  uint8_t fc1 = 0;
  uint16_t seq = 0;
  bool has_addr1 = false;
  bool has_addr2 = false;
  bool has_addr3 = false;
  std::array<uint8_t, 6> addr1{};
  std::array<uint8_t, 6> addr2{};
  std::array<uint8_t, 6> addr3{};
  uint8_t awdl_subtype = 0xFFu;
};

inline FrameSummary classify_80211_frame(const uint8_t *f, size_t len) {
  FrameSummary s{};
  if (!f || len < 10u) return s;
  s.fc0 = f[0];
  s.fc1 = f[1];
  const uint8_t type = (s.fc0 >> 2) & 0x03u;
  const uint8_t subtype = (s.fc0 >> 4) & 0x0Fu;

  s.has_addr1 = true;
  std::memcpy(s.addr1.data(), &f[4], 6u);
  if (len >= 16u) {
    s.has_addr2 = true;
    std::memcpy(s.addr2.data(), &f[10], 6u);
  }
  if (len >= 24u) {
    s.has_addr3 = true;
    std::memcpy(s.addr3.data(), &f[16], 6u);
    s.seq = static_cast<uint16_t>((get_u16(&f[22]) >> 4) & 0x0FFFu);
  }

  if (type == 1u) { // Control
    s.cls = (subtype == 0x0Du) ? FrameClass::ControlAck : FrameClass::ControlOther;
    return s;
  }

  if (type == 0u) { // Management
    if (subtype == 0x08u) { s.cls = FrameClass::Beacon; return s; }
    if (subtype == 0x04u) { s.cls = FrameClass::ProbeReq; return s; }
    if (subtype == 0x05u) { s.cls = FrameClass::ProbeResp; return s; }
    if (subtype == 0x0Du) { // Action (0xD0)
      if (len >= 32u &&
          s.addr3 == kAwdlBssid &&
          f[24] == 0x7Fu && // Vendor-Specific Action
          f[25] == kAppleOui[0] && f[26] == kAppleOui[1] && f[27] == kAppleOui[2] &&
          f[28] == 0x08u) { // AWDL type
        // AWDL Action Header: [24]=0x7F, [25..27]=00:17:F2, [28]=0x08 (type),
        // [29]=version (0x10), [30]=subtype (0x00=PSF, 0x03=MIF), [31]=reserved
        s.awdl_subtype = f[30];
        if (s.awdl_subtype == 0x00u) s.cls = FrameClass::AwdlPsf;
        else if (s.awdl_subtype == 0x03u) s.cls = FrameClass::AwdlMif;
        else s.cls = FrameClass::AwdlActionOther;
        return s;
      }
      s.cls = FrameClass::ActionOther;
      return s;
    }
    return s;
  }

  if (type == 2u) { // Data
    if (s.has_addr3 && s.addr3 == kAwdlBssid) {
      s.cls = FrameClass::AwdlData;
    } else {
      s.cls = FrameClass::DataOther;
    }
    return s;
  }

  return s;
}

// ---- Test frame builders for Gate 2 (Over-the-Air TX verification) ----
// Crafts a valid AWDL PSF Action frame (FC=0xD0) decodable by Wireshark/OWL.
inline std::vector<uint8_t> build_test_awdl_action_frame(const std::array<uint8_t, 6> &sa,
                                                         uint16_t seq,
                                                         uint32_t phy_time_us = 0u) {
  std::vector<uint8_t> f;
  f.reserve(64);
  // 802.11 Management Action header (24 bytes)
  f.push_back(0xD0u); // FC0: Management (0) | Action (13)
  f.push_back(0x00u); // FC1
  f.push_back(0x00u); f.push_back(0x00u); // Duration
  f.insert(f.end(), kBroadcastMac.begin(), kBroadcastMac.end()); // Addr1 (DA)
  f.insert(f.end(), sa.begin(), sa.end());                       // Addr2 (SA)
  f.insert(f.end(), kAwdlBssid.begin(), kAwdlBssid.end());       // Addr3 (BSSID)
  const uint16_t sc = static_cast<uint16_t>((seq & 0x0FFFu) << 4);
  f.push_back(static_cast<uint8_t>(sc & 0xFFu));
  f.push_back(static_cast<uint8_t>((sc >> 8) & 0xFFu));

  // AWDL Action Fixed Header (12 bytes: [24..35])
  f.push_back(0x7Fu); // Category: Vendor-Specific
  f.insert(f.end(), kAppleOui.begin(), kAppleOui.end()); // OUI 00:17:F2
  f.push_back(0x08u); // AWDL Type = 8
  f.push_back(0x10u); // AWDL Version = 1.0
  f.push_back(0x00u); // Subtype = 0 (PSF)
  f.push_back(0x00u); // Reserved
  uint8_t ts[8] = {};
  put_u32(&ts[0], phy_time_us);
  put_u32(&ts[4], phy_time_us);
  f.insert(f.end(), ts, ts + 8); // PHY Tx Time + Target Tx Time

  // Minimal Vendor/Test TLV (Type 0x15 = Version, len 2: ver=0x10, devclass=0x01)
  f.push_back(0x15u); f.push_back(0x02u); f.push_back(0x00u);
  f.push_back(0x10u); f.push_back(0x01u);

  // Recognizable PoC marker TLV (Type 0xFE, len 12: "AIC8800DC-TX")
  const char tag[] = "AIC8800DC-TX";
  f.push_back(0xFEu); f.push_back(12u); f.push_back(0x00u);
  f.insert(f.end(), tag, tag + 12);
  return f;
}

// Crafts an unassociated AWDL QoS Data (0x88) or plain Data (0x08) frame.
inline std::vector<uint8_t> build_test_awdl_data_frame(const std::array<uint8_t, 6> &da,
                                                       const std::array<uint8_t, 6> &sa,
                                                       uint16_t seq,
                                                       bool qos = true,
                                                       uint8_t tid = 0u) {
  std::vector<uint8_t> f;
  f.reserve(80);
  f.push_back(qos ? 0x88u : 0x08u); // QoS Data (0x88) or Data (0x08)
  f.push_back(0x00u);               // ToDS=0, FromDS=0
  f.push_back(0x00u); f.push_back(0x00u);
  f.insert(f.end(), da.begin(), da.end());                 // Addr1 (DA)
  f.insert(f.end(), sa.begin(), sa.end());                 // Addr2 (SA)
  f.insert(f.end(), kAwdlBssid.begin(), kAwdlBssid.end()); // Addr3 (BSSID)
  const uint16_t sc = static_cast<uint16_t>((seq & 0x0FFFu) << 4);
  f.push_back(static_cast<uint8_t>(sc & 0xFFu));
  f.push_back(static_cast<uint8_t>((sc >> 8) & 0xFFu));
  if (qos) {
    f.push_back(tid & 0x0Fu); // QoS Control lo
    f.push_back(0x00u);       // QoS Control hi
  }
  // AWDL LLC/SNAP + AWDL Data Header (8 + 8 bytes)
  const uint8_t llc_snap[8] = {0xAA, 0xAA, 0x03, 0x00, 0x17, 0xF2, 0x08, 0x00};
  f.insert(f.end(), llc_snap, llc_snap + 8);
  const uint8_t awdl_data_hdr[8] = {0x04, 0x03, 0x00, 0x00, 0x00, 0x00, 0x86, 0xDD}; // IPv6 ethertype
  f.insert(f.end(), awdl_data_hdr, awdl_data_hdr + 8);
  const char payload[] = "WINDROP-AIC8800DC-DATA-TEST";
  f.insert(f.end(), payload, payload + sizeof(payload) - 1);
  return f;
}

} // namespace rwnx
