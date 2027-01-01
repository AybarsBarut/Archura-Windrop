// SPDX-License-Identifier: GPL-2.0-only
#include "qca_mon.h"
#include "qca_awdl.h"
#include "qca_dptx.h"

#include <algorithm>
#include <cstdio>
#include <cstring>

namespace qca {

namespace {

constexpr uint32_t kWmiCmdPdevSetParam = 0x4003u;
constexpr uint32_t kWmiCmdPdevSetHwMode = 0x401Eu;
constexpr uint32_t kWmiCmdPdevSetPromisc = 0x4033u;
constexpr uint32_t kWmiPdevParamDynamicBw = 0x0Au;
constexpr uint32_t kWmiCmdStartScan = 0x3001u;
constexpr uint32_t kWmiCmdStopScan = 0x3002u;
constexpr uint32_t kWmiCmdScanChanList = 0x3003u;
constexpr uint32_t kWmiCmdVdevCreate = 0x5001u;
constexpr uint32_t kWmiCmdVdevDelete = 0x5002u;
constexpr uint32_t kWmiCmdVdevStart = 0x5003u;
constexpr uint32_t kWmiCmdVdevRestart = 0x5004u;
constexpr uint32_t kWmiCmdVdevUp = 0x5005u;
constexpr uint32_t kWmiCmdVdevStop = 0x5006u;
constexpr uint32_t kWmiCmdVdevDown = 0x5007u;
constexpr uint32_t kWmiCmdVdevSetParam = 0x5008u;
constexpr uint32_t kWmiCmdVdevInstallKey = 0x5009u;
constexpr uint32_t kWmiCmdVdevSetWmmParams = 0x500Du;
constexpr uint32_t kWmiCmdVdevSetCustomAggrSize = 0x5019u;
constexpr uint32_t kWmiCmdPeerCreate = 0x6001u;
constexpr uint32_t kWmiCmdPeerDelete = 0x6002u;
constexpr uint32_t kWmiCmdPeerSetParam = 0x6004u;
constexpr uint32_t kWmiCmdPeerAssoc = 0x6005u;
constexpr uint32_t kWmiCmdBcnTmpl = 0x7003u;
constexpr uint32_t kWmiCmdMgmtTxSend = 0x7008u;
constexpr uint32_t kWmiCmdStaPowersaveMode = 0x9001u;
constexpr uint32_t kWmiCmdTdlsSetState = 0x20001u;
constexpr uint32_t kWmiCmdMntFilter = 0x39001u;

constexpr uint32_t kWmiEvScan = 0x3001u;
constexpr uint32_t kWmiEvHwModeResp = 0x4010u;
constexpr uint32_t kWmiEvVdevStartResp = 0x5001u;
constexpr uint32_t kWmiEvVdevStopped = 0x5002u;
constexpr uint32_t kWmiEvVdevInstallKeyComplete = 0x5003u;
constexpr uint32_t kWmiEvVdevDeleteResp = 0x5006u;
constexpr uint32_t kWmiEvPeerKickout = 0x6001u;
constexpr uint32_t kWmiEvPeerAssocConf = 0x6006u;
constexpr uint32_t kWmiEvPeerDeleteResp = 0x6007u;
constexpr uint32_t kWmiEvMgmtRx = 0x7001u;
constexpr uint32_t kWmiEvMgmtTxCompl = 0x7006u;
constexpr uint32_t kWmiEvMgmtTxBundleCompl = 0x700Bu;
constexpr uint32_t kWmiEvRoam = 0xB001u; /* WMI_ROAM_EVENTID = WMI_TLV_CMD(WMI_GRP_ROAM=0xB) */
constexpr uint32_t kWmiEvDiagData = 0x1D00Au;
constexpr uint32_t kWmiEvDiag = 0x1D011u;
constexpr uint32_t kWmiEvTdlsPeer = 0x20001u;

constexpr uint32_t kWmiTagArrayU32 = 0x10u;
constexpr uint32_t kWmiTagArrayByte = 0x11u;
constexpr uint32_t kWmiTagArrayStruct = 0x12u;
constexpr uint32_t kWmiTagArrayFixedStruct = 0x13u;
constexpr uint32_t kWmiTagScanEvent = 0x24u;
constexpr uint32_t kWmiTagVdevStartResp = 0x28u;
constexpr uint32_t kWmiTagVdevInstallKeyComplete = 0x2Au;
constexpr uint32_t kWmiTagMgmtRxHdr = 0x2Cu;
constexpr uint32_t kWmiTagStartScan = 0x4Du;
constexpr uint32_t kWmiTagStopScan = 0x4Eu;
constexpr uint32_t kWmiTagScanChanList = 0x4Fu;
constexpr uint32_t kWmiTagChannel = 0x50u;
constexpr uint32_t kWmiTagPdevSetParam = 0x52u;
constexpr uint32_t kWmiTagVdevCreate = 0x56u;
constexpr uint32_t kWmiTagVdevDelete = 0x57u;
constexpr uint32_t kWmiTagVdevStart = 0x58u;
constexpr uint32_t kWmiTagVdevUp = 0x5Cu;
constexpr uint32_t kWmiTagVdevStop = 0x5Du;
constexpr uint32_t kWmiTagVdevDown = 0x5Eu;
constexpr uint32_t kWmiTagVdevSetParam = 0x5Fu;
constexpr uint32_t kWmiTagVdevInstallKey = 0x60u;
constexpr uint32_t kWmiTagPeerCreate = 0x61u;
constexpr uint32_t kWmiTagPeerDelete = 0x62u;
constexpr uint32_t kWmiTagPeerSetParam = 0x64u;
constexpr uint32_t kWmiTagBcnTmplCmd = 0x67u;
constexpr uint32_t kWmiTagBcnPrbInfo = 0x69u;
constexpr uint32_t kWmiTagStaPowersaveMode = 0x6Cu;
constexpr uint32_t kWmiTagVdevSetWmmParams = 0xC7u;
constexpr uint32_t kWmiTagTdlsSetState = 0xC8u;
constexpr uint32_t kWmiTagResmgrAdaptiveOcs = 0xCFu;
constexpr uint32_t kWmiTagResmgrChanTimeQuota = 0xD0u;
constexpr uint32_t kWmiTagResmgrChanLatency = 0xD1u;
constexpr uint32_t kWmiTagVdevTxrxStreams = 0x19Bu;
constexpr uint32_t kWmiTagMgmtTxSend = 0x1A6u;
constexpr uint32_t kWmiTagMgmtTxCompl = 0x1A7u;
constexpr uint32_t kWmiTagHwModeCmd = 0x203u;
constexpr uint32_t kWmiTagVdevSetCustomAggrSize = 0x20Eu;
constexpr uint32_t kWmiTagMntFilterCmd = 0x235u;
constexpr uint32_t kWmiTagTxSendParams = 0x284u; /* qwzreg.h 0x288 - 4 alias shift; qwz.c:20491 */
constexpr uint32_t kWmiTagPdevSetPromiscCmd = 0x2BAu;
constexpr uint32_t kWmiTagMloPeerCreateParams = 0x3D5u;

constexpr uint32_t kWmiVdevParamBeaconInterval = 0x03u;
constexpr uint32_t kWmiVdevParamBmissCountMax = 0x11u;
constexpr uint32_t kWmiVdevParamBmissFirstBcnt = 0x12u;
constexpr uint32_t kWmiVdevParamBmissFinalBcnt = 0x13u;
constexpr uint32_t kWmiVdevParamStaQuickKickout = 0x18u;
constexpr uint32_t kWmiVdevParamEarlyRxAdjustEnable = 0x32u;
constexpr uint32_t kWmiVdevParamRoamFwOffload = 0x3Au;
constexpr uint32_t kWmiVdevParamIsPowerCollapseAllowed = 0x43u;
constexpr uint32_t kWmiVdevParamIsAwakeOnTxrxEnabled = 0x44u;
constexpr uint32_t kWmiVdevParamAmpduPerAc = 0x63u;
constexpr uint32_t kWmiVdevParamBaMode = 0x7Eu;
constexpr uint32_t kWmiPeerParamAuthorize = 0x03u;
constexpr uint32_t kWmiPeerAuthorizeModeOpen = 2u;

constexpr uint32_t kPhyMode11naHt20 = 4u;
constexpr uint32_t kPhyMode11ngHt20 = 5u;
constexpr uint32_t kPhyMode11acVht80 = 10u;

constexpr uint32_t kHttRxFpMgmt0 = 0x09249249u;
constexpr uint32_t kHttRxMoMgmt0 = 0x24924924u;
constexpr uint32_t kHttRxFpMgmt1 = 0x00009249u;
constexpr uint32_t kHttRxMoMgmt1 = 0x00024924u;
constexpr uint32_t kHttRxFpCtrl2 = 0x09249249u;
constexpr uint32_t kHttRxMoCtrl2 = 0x24924924u;
constexpr uint32_t kHttRxFp3 = 0x01249249u;
constexpr uint32_t kHttRxMo3 = 0x04924924u;
constexpr uint32_t kHttRxMonDestTlv = 0x00003F7Fu;

constexpr uint32_t kHalRxDescBytes = 400u;
constexpr uint32_t kHalRxPktHdrPayloadOff = 272u + 16u; /* pkt_hdr_tlv.rx_pkt_hdr */
constexpr uint32_t kRxSptFirstPage = 256u;
constexpr uint32_t kSptEntries = 512u;
constexpr uint32_t kRbmSw1Bm = 6u;

inline void put8(uint8_t *&p, uint8_t v) { *p++ = v; }
inline void put16(uint8_t *&p, uint16_t v) {
  p[0] = static_cast<uint8_t>(v & 0xFFu);
  p[1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
  p += 2;
}
inline void put32(uint8_t *&p, uint32_t v) {
  for (int i = 0; i < 4; ++i) p[i] = static_cast<uint8_t>((v >> (i * 8)) & 0xFFu);
  p += 4;
}
inline void put32_at(uint8_t *p, uint32_t v) {
  for (int i = 0; i < 4; ++i) p[i] = static_cast<uint8_t>((v >> (i * 8)) & 0xFFu);
}
inline uint16_t get16(const uint8_t *p) {
  return static_cast<uint16_t>(p[0]) | (static_cast<uint16_t>(p[1]) << 8);
}
inline uint32_t get32(const uint8_t *p) {
  return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) |
         (static_cast<uint32_t>(p[2]) << 16) | (static_cast<uint32_t>(p[3]) << 24);
}
inline uint64_t get64(const uint8_t *p) {
  return static_cast<uint64_t>(get32(p)) | (static_cast<uint64_t>(get32(p + 4)) << 32);
}
inline void emit(const LogFn &log, const std::string &msg) {
  if (log) log(msg);
}

bool send_scan_chan_list(PostReadyContext &ctx, const LogFn &log) {
  static constexpr uint16_t kChans[] = {
      2412, 2417, 2422, 2427, 2432, 2437, 2442, 2447, 2452, 2457, 2462, 2467, 2472,
      5180, 5200, 5220, 5240, 5260, 5280, 5300, 5320, 5500, 5520, 5540, 5560, 5580,
      5600, 5620, 5640, 5660, 5680, 5700, 5720, 5745, 5765, 5785, 5805, 5825};
  constexpr uint32_t kTotal = static_cast<uint32_t>(sizeof(kChans) / sizeof(kChans[0]));
  for (uint32_t band = 0; band < 2; ++band) {
    const uint32_t first = band ? 13u : 0u;
    const uint32_t cnt = band ? (kTotal - 13u) : 13u;
    uint8_t buf[1000] = {};
    uint8_t *p = buf;
    put32(p, (kWmiTagScanChanList << 16) | 12u);
    put32(p, cnt);
    put32(p, band ? 1u : 0u);
    put32(p, 0u); /* pdev_id = 0 (single_pdev_only) */
    put32(p, (kWmiTagArrayStruct << 16) | (cnt * 28u));
    for (uint32_t k = first; k < first + cnt; ++k) {
      const uint32_t f = kChans[k];
      const bool dfs = (f >= 5260u && f <= 5720u);
      const uint32_t info = (f < 3000u ? 1u : 0u) | (1u << 17) |
                            (dfs ? ((1u << 7) | (1u << 10)) : 0u);
      put32(p, (kWmiTagChannel << 16) | 24u);
      put32(p, f);
      put32(p, f);
      put32(p, 0u);
      put32(p, info);
      put32(p, (40u << 8) | (40u << 16));
      put32(p, (40u << 8));
    }
    if (!ctx.send_wmi(kWmiCmdScanChanList, buf, static_cast<size_t>(p - buf),
                      band ? "SCAN_CHAN_LIST(5G)" : "SCAN_CHAN_LIST(2G)")) {
      emit(log, "radio: mon: SCAN_CHAN_LIST send failed");
      return false;
    }
  }
  return true;
}

} // namespace

uint16_t channel_to_freq_mhz(uint16_t channel) {
  if (channel >= 1u && channel <= 13u) return static_cast<uint16_t>(2407u + 5u * channel);
  if (channel == 14u) return 2484u;
  if (channel >= 36u && channel <= 177u) return static_cast<uint16_t>(5000u + 5u * channel);
  return 0u;
}

uint8_t freq_mhz_to_channel(uint16_t freq_mhz) {
  if (freq_mhz == 2484u) return 14u;
  if (freq_mhz >= 2412u && freq_mhz <= 2472u && ((freq_mhz - 2407u) % 5u) == 0u) {
    return static_cast<uint8_t>((freq_mhz - 2407u) / 5u);
  }
  if (freq_mhz >= 5180u && freq_mhz <= 5885u && ((freq_mhz - 5000u) % 5u) == 0u) {
    return static_cast<uint8_t>((freq_mhz - 5000u) / 5u);
  }
  return 0u;
}

uint16_t ht40_center_freq_mhz(uint16_t freq_mhz) {
  if (freq_mhz >= 2412u && freq_mhz <= 2442u) return static_cast<uint16_t>(freq_mhz + 10u);
  if (freq_mhz >= 2447u && freq_mhz <= 2472u) return static_cast<uint16_t>(freq_mhz - 10u);
  if (freq_mhz < 5180u || ((freq_mhz - 5000u) % 5u) != 0u) return 0u;
  const int chan = (static_cast<int>(freq_mhz) - 5000) / 5;
  switch (chan) {
    case 36: case 40: return 5190u;
    case 44: case 48: return 5230u;
    case 52: case 56: return 5270u;
    case 60: case 64: return 5310u;
    case 100: case 104: return 5510u;
    case 108: case 112: return 5550u;
    case 116: case 120: return 5590u;
    case 124: case 128: return 5630u;
    case 132: case 136: return 5670u;
    case 140: case 144: return 5710u;
    case 149: case 153: return 5755u;
    case 157: case 161: return 5795u;
    default: return 0u;
  }
}

uint16_t vht80_center_freq_mhz(uint16_t freq_mhz) {
  if (freq_mhz < 5180u || ((freq_mhz - 5000u) % 5u) != 0u) return 0u;
  const int chan = (static_cast<int>(freq_mhz) - 5000) / 5;
  if (chan >= 36 && chan <= 48) return 5210u;
  if (chan >= 52 && chan <= 64) return 5290u;
  if (chan >= 100 && chan <= 112) return 5530u;
  if (chan >= 116 && chan <= 128) return 5610u;
  if (chan >= 132 && chan <= 144) return 5690u;
  if (chan >= 149 && chan <= 161) return 5775u;
  return 0u;
}

uint16_t vht160_center_freq_mhz(uint16_t freq_mhz) {
  if (freq_mhz < 5180u || ((freq_mhz - 5000u) % 5u) != 0u) return 0u;
  const int chan = (static_cast<int>(freq_mhz) - 5000) / 5;
  if (chan >= 36 && chan <= 64) return 5250u;
  if (chan >= 100 && chan <= 128) return 5570u;
  return 0u;
}

uint32_t ofdm_rate_code(uint32_t mbps) {
  /* enum ath12k_hw_rate_ofdm (qwzreg.h:10999); ATH12K_HW_RATE_CODE(idx, 0, OFDM=0). */
  uint32_t idx = 0xFFFFFFFFu;
  switch (mbps) {
    case 48u: idx = 0u; break;
    case 24u: idx = 1u; break;
    case 12u: idx = 2u; break;
    case 6u: idx = 3u; break;
    case 54u: idx = 4u; break;
    case 36u: idx = 5u; break;
    case 18u: idx = 6u; break;
    case 9u: idx = 7u; break;
    default: return 0u;
  }
  return (1u << 28) | idx;
}

uint32_t build_htt_lmac_sring_setup(uint8_t out[52], const LmacRing &r, uint32_t pdev,
                                    uint32_t ht_type, uint32_t ht_id, uint64_t rdp_pa,
                                    uint64_t wrp_pa, uint32_t batch, uint32_t timer_us,
                                    uint32_t low_thresh) {
  uint8_t *p = out;
  const uint64_t hp = r.is_dst ? rdp_pa : wrp_pa;
  const uint64_t tp = r.is_dst ? wrp_pa : rdp_pa;
  put32(p, 0x0Bu | (pdev << 8) | (ht_id << 16) | (ht_type << 24));
  put32(p, static_cast<uint32_t>(r.pa));
  put32(p, static_cast<uint32_t>((r.pa >> 32) & 0xFFu));
  put32(p, (r.entry_dw << 16) | ((r.nent * r.entry_dw) & 0xFFFFu) |
               (ht_type == 1u ? (1u << 25) : 0u));
  put32(p, static_cast<uint32_t>(hp));
  put32(p, static_cast<uint32_t>(hp >> 32));
  put32(p, static_cast<uint32_t>(tp));
  put32(p, static_cast<uint32_t>(tp >> 32));
  put32(p, 0u);
  put32(p, 0u);
  put32(p, 0u);
  put32(p, ((batch * r.entry_dw) & 0x7FFFu) | ((timer_us >> 3) << 16));
  put32(p, low_thresh & 0xFFFFu);
  return static_cast<uint32_t>(p - out);
}

uint32_t build_htt_mon_rx_filter_cfg(uint8_t out[68], uint32_t pdev, bool fp_only, bool en_rxmon) {
  std::memset(out, 0, 68u);
  uint8_t *p = out;
  if (!en_rxmon) {
    /* Exact mirror of qwz_dp_rxdma_ring_sel_config_wcn7850 (qwz.c:15770):
     * keeps FP Action (e.g. ADDBA-RESP) in FW and FP Data in REO_DST. */
    /* info0: msg=0x0C, pdev, ring_id=0 (RXDMA_HOST_BUF), OFFSET_VALID(26) only */
    put32(p, 0x0Cu | (pdev << 8) | (1u << 26));
    /* info1: buf_size=2048, conf_len=0 */
    put32(p, 0x800u);
    put32(p, 0u);                                    /* flags0: no MGMT hijack */
    put32(p, 0u);                                    /* flags1: no Action hijack */
    put32(p, 1u << 24);                              /* flags2: FP_CTRL BAR only */
    put32(p, (1u << 18) | (1u << 21) | (1u << 24));  /* flags3: HTT_RX_FP_DATA_FILTER_FLASG3 */
    put32(p, (1u << 0) | (1u << 2) | (1u << 3));     /* MPDU_START | RX_PACKET | MSDU_END */
    put32(p, kHalRxDescBytes | (272u << 16));
    put32(p, 144u << 16);
    return 68u;
  }
  const uint32_t f0 = fp_only ? kHttRxFpMgmt0 : (kHttRxFpMgmt0 | kHttRxMoMgmt0);
  const uint32_t f1 = fp_only ? kHttRxFpMgmt1 : (kHttRxFpMgmt1 | kHttRxMoMgmt1);
  const uint32_t f2 = fp_only ? kHttRxFpCtrl2 : (kHttRxFpCtrl2 | kHttRxMoCtrl2);
  const uint32_t f3 = fp_only ? kHttRxFp3 : (kHttRxFp3 | kHttRxMo3);
  /* info0: msg=0x0C, ring_id=0 (RXDMA_HOST_BUF), OFFSET_VALID(26), DROP_THRES_VAL(27), EN_RXMON(28) */
  put32(p, 0x0Cu | (pdev << 8) | (1u << 26) | (1u << 27) | (1u << 28));
  /* info1: buf_size=2048, conf_len mgmt/ctrl/data = 7 (full DMA length) */
  put32(p, 0x800u | (7u << 16) | (7u << 19) | (7u << 22));
  put32(p, f0);
  put32(p, f1);
  put32(p, f2);
  put32(p, f3);
  put32(p, kHttRxMonDestTlv);
  put32(p, kHalRxDescBytes | (272u << 16));
  put32(p, 144u << 16);
  put32(p, 0u);
  put32(p, 0u);
  /* info2: drop_threshold=32, EN_LOG_MGMT(17) | EN_LOG_CTRL(18) | EN_LOG_DATA(19) */
  put32(p, 32u | (1u << 17) | (1u << 18) | (1u << 19));
  put32(p, 0u);
  put32(p, 0u);
  put32(p, 0u);
  put32(p, 0u);
  /* info3: EN_TLV_PKT_OFFSET(0) | PKT_TLV_OFFSET=1 (bits 14:1) */
  put32(p, 1u | (1u << 1));
  return static_cast<uint32_t>(p - out);
}

uint32_t build_wmi_vdev_create(uint8_t *out, size_t cap, uint32_t vdev_id, MonVdevType type,
                               const std::array<uint8_t, 6> &mac, uint32_t pdev_id,
                               uint32_t tx_chains, uint32_t rx_chains) {
  if (cap < 84u) return 0u;
  uint8_t *p = out;
  put32(p, (kWmiTagVdevCreate << 16) | (48u - 4u));
  put32(p, vdev_id);
  put32(p, static_cast<uint32_t>(type));
  put32(p, 0u); /* WMI_VDEV_SUBTYPE_NONE */
  for (uint8_t b : mac) put8(p, b);
  put16(p, 0u);
  put32(p, 2u); /* num_cfg_txrx_streams */
  put32(p, pdev_id);
  put32(p, type == MonVdevType::Ap ? 1u : 0u); /* WMI_VDEV_MBSSID_FLAGS_NON_MBSSID_AP */
  put32(p, 0u);
  put32(p, 1u); /* vdev_stats_id_valid */
  put32(p, vdev_id);
  put32(p, (kWmiTagArrayStruct << 16) | (2u * 16u));
  for (uint32_t band = 0; band < 2u; ++band) {
    put32(p, (kWmiTagVdevTxrxStreams << 16) | 12u);
    put32(p, band);
    put32(p, tx_chains ? tx_chains : 2u);
    put32(p, rx_chains ? rx_chains : 2u);
  }
  return static_cast<uint32_t>(p - out);
}

uint32_t build_wmi_vdev_start(uint8_t *out, size_t cap, uint32_t vdev_id, uint16_t freq_mhz,
                              uint32_t phy_mode, bool is_ap, uint32_t tx_streams,
                              uint32_t rx_streams, uint16_t center_freq1_mhz, bool /*is_ibss*/,
                              uint32_t he_ops) {
  if (cap < 152u) return 0u;
  uint8_t *p = out;
  std::memset(out, 0, 152u);
  /* Only AP sends BCN_TMPL; setting beacon_interval>0 on IBSS without BCN_TMPL crashes FW on UP. */
  put32(p, (kWmiTagVdevStart << 16) | (116u - 4u));
  put32(p, vdev_id);
  put32(p, 0u);                     /* requestor_id */
  put32(p, is_ap ? 100u : 0u);      /* beacon_interval */
  put32(p, is_ap ? 1u : 0u);        /* dtim_period */
  uint32_t flags = (1u << 3);       /* WMI_VDEV_START_LDPC_RX_ENABLED */
  if (is_ap) flags |= (1u << 0);    /* WMI_VDEV_START_HIDDEN_SSID */
  put32(p, flags);
  if (is_ap) {
    put32(p, 6u);
    const char ssid[6] = {'n', 'k', 'a', 'w', 'd', 'l'};
    std::memcpy(p, ssid, 6u);
    p += 32u;
  } else {
    p += 36u;
  }
  put32(p, 0u); /* bcn_tx_rate */
  put32(p, 0u); /* bcn_txpower */
  put32(p, 0u); /* num_noa_descriptors */
  put32(p, 0u); /* disable_hw_ack */
  put32(p, tx_streams ? tx_streams : 2u);
  put32(p, rx_streams ? rx_streams : 2u);
  put32(p, he_ops); /* he_ops */
  put32(p, 0u); /* cac_duration_ms */
  put32(p, 0u); /* regdomain */
  put32(p, 0u); /* min_data_rate */
  put32(p, is_ap ? 1u : 0u); /* WMI_VDEV_MBSSID_FLAGS_NON_MBSSID_AP */
  put32(p, 0u); /* mbssid_tx_vdev_id */
  put32(p, 0u); /* eht_ops */
  put32(p, 0xFFFFFFFFu); /* punct_bitmap = ~0 */
  const bool dfs = (freq_mhz >= 5260u && freq_mhz <= 5720u);
  const uint32_t ch_info = (phy_mode & 0x3Fu) | (dfs ? (1u << 7) : 0u);
  const uint16_t cf1 = center_freq1_mhz ? center_freq1_mhz : freq_mhz;
  put32(p, (kWmiTagChannel << 16) | 24u);
  put32(p, freq_mhz);
  put32(p, cf1);
  put32(p, center_freq1_mhz ? 0u : freq_mhz);
  put32(p, ch_info);
  put32(p, (20u << 8) | (20u << 16));
  put32(p, (20u << 8));
  put32(p, (kWmiTagArrayStruct << 16) | 0u);
  return static_cast<uint32_t>(p - out);
}

uint32_t build_wmi_vdev_up(uint8_t out[40], uint32_t vdev_id, uint32_t aid,
                           const std::array<uint8_t, 6> &bssid) {
  std::memset(out, 0, 40u);
  uint8_t *p = out;
  put32(p, (kWmiTagVdevUp << 16) | 36u);
  put32(p, vdev_id);
  put32(p, aid);
  for (uint8_t b : bssid) put8(p, b);
  return 40u;
}

uint32_t build_wmi_vdev_set_param(uint8_t out[16], uint32_t vdev_id, uint32_t param_id,
                                  uint32_t value) {
  uint8_t *p = out;
  put32(p, (kWmiTagVdevSetParam << 16) | 12u);
  put32(p, vdev_id);
  put32(p, param_id);
  put32(p, value);
  return 16u;
}

uint32_t build_wmi_pdev_set_param(uint8_t out[16], uint32_t pdev_id, uint32_t param_id,
                                  uint32_t value) {
  uint8_t *p = out;
  put32(p, (kWmiTagPdevSetParam << 16) | 12u);
  put32(p, pdev_id);
  put32(p, param_id);
  put32(p, value);
  return 16u;
}

uint32_t build_wmi_resmgr_adaptive_ocs(uint8_t out[12], uint32_t pdev_id, bool enable) {
  uint8_t *p = out;
  put32(p, (kWmiTagResmgrAdaptiveOcs << 16) | 8u);
  put32(p, enable ? 1u : 0u);
  put32(p, pdev_id);
  return 12u;
}

uint32_t build_wmi_resmgr_set_chan_time_quota(uint8_t out[28], uint32_t freq1_mhz,
                                              uint32_t quota1_pct, uint32_t freq2_mhz,
                                              uint32_t quota2_pct) {
  uint8_t *p = out;
  put32(p, (kWmiTagResmgrChanTimeQuota << 16) | 4u);
  put32(p, 2u); /* num_chans */
  put32(p, (kWmiTagArrayByte << 16) | 16u);
  put32(p, freq1_mhz);
  put32(p, quota1_pct);
  put32(p, freq2_mhz);
  put32(p, quota2_pct);
  return 28u;
}

uint32_t build_wmi_resmgr_set_chan_latency(uint8_t out[20], uint32_t freq_mhz,
                                           uint32_t latency_ms) {
  uint8_t *p = out;
  put32(p, (kWmiTagResmgrChanLatency << 16) | 4u);
  put32(p, 1u); /* num_chans */
  put32(p, (kWmiTagArrayByte << 16) | 8u);
  put32(p, freq_mhz);
  put32(p, latency_ms);
  return 20u;
}

uint32_t build_wmi_resmgr_set_chan_latency2(uint8_t out[28], uint32_t freq1_mhz,
                                            uint32_t lat1_ms, uint32_t freq2_mhz,
                                            uint32_t lat2_ms) {
  uint8_t *p = out;
  put32(p, (kWmiTagResmgrChanLatency << 16) | 4u);
  put32(p, 2u); /* num_chans */
  put32(p, (kWmiTagArrayByte << 16) | 16u);
  put32(p, freq1_mhz);
  put32(p, lat1_ms);
  put32(p, freq2_mhz);
  put32(p, lat2_ms);
  return 28u;
}

uint32_t build_wmi_vdev_down(uint8_t out[8], uint32_t vdev_id) {
  uint8_t *p = out;
  put32(p, (kWmiTagVdevDown << 16) | 4u);
  put32(p, vdev_id);
  return 8u;
}

uint32_t build_wmi_vdev_stop(uint8_t out[8], uint32_t vdev_id) {
  uint8_t *p = out;
  put32(p, (kWmiTagVdevStop << 16) | 4u);
  put32(p, vdev_id);
  return 8u;
}

uint32_t build_wmi_vdev_delete(uint8_t out[8], uint32_t vdev_id) {
  uint8_t *p = out;
  put32(p, (kWmiTagVdevDelete << 16) | 4u);
  put32(p, vdev_id);
  return 8u;
}

uint32_t build_wmi_sta_ps_mode(uint8_t out[12], uint32_t vdev_id, uint32_t mode) {
  uint8_t *p = out;
  put32(p, (kWmiTagStaPowersaveMode << 16) | 8u);
  put32(p, vdev_id);
  put32(p, mode);
  return 12u;
}

uint32_t build_wmi_vdev_install_key(uint8_t *out, size_t cap, uint32_t vdev_id,
                                    const std::array<uint8_t, 6> &peer_mac, uint32_t key_idx,
                                    uint32_t key_flags, uint32_t key_cipher,
                                    std::span<const uint8_t> key_data,
                                    uint64_t key_rsc_counter) {
  /* Matches ath12k struct wmi_vdev_install_key_cmd (104 B) + WMI_TAG_ARRAY_BYTE key payload. */
  constexpr uint32_t kFixedBytes = 104u;
  const uint32_t key_len = static_cast<uint32_t>(key_data.size());
  const uint32_t aligned_key = (key_len + 3u) & ~3u;
  const uint32_t total = kFixedBytes + 4u + aligned_key;
  if (cap < total) return 0u;
  std::memset(out, 0, total);
  uint8_t *p = out;
  put32(p, (kWmiTagVdevInstallKey << 16) | (kFixedBytes - 4u));
  put32(p, vdev_id);
  for (uint8_t b : peer_mac) put8(p, b);
  put16(p, 0u);
  put32(p, key_idx);
  put32(p, key_flags);  /* 0=WMI_KEY_PAIRWISE, 1=WMI_KEY_GROUP */
  put32(p, key_cipher); /* 0=NONE, 4=AES_CCM, 9=AES_GCM */
  put32(p, static_cast<uint32_t>(key_rsc_counter & 0xFFFFFFFFu));
  put32(p, static_cast<uint32_t>(key_rsc_counter >> 32));
  /* key_global_rsc_counter(8), key_tsc_counter(8), wpi_rsc(16), wpi_tsc(16) = 48 zero bytes */
  p += 48u;
  put32(p, key_len);
  put32(p, 0u); /* key_txmic_len */
  put32(p, 0u); /* key_rxmic_len */
  put32(p, 0u); /* is_group_key_id_valid */
  put32(p, 0u); /* group_key_id */
  put32(p, (kWmiTagArrayByte << 16) | aligned_key);
  if (key_len > 0u) std::memcpy(p, key_data.data(), key_len);
  return total;
}

uint32_t build_wmi_start_scan(uint8_t *out, size_t cap, uint32_t vdev_id, uint32_t scan_id,
                              uint32_t scan_req_id, std::span<const uint16_t> freqs_mhz,
                              std::span<const uint8_t> ssid, uint32_t dwell_active_ms,
                              uint32_t dwell_passive_ms) {
  /* Exact match to Linux ath12k struct wmi_start_scan_cmd (160 B: 22 dwords +
   * mac_addr(8) + mac_mask(8) + ie_bitmap[8](32) + 6 tail dwords) followed by
   * ARRAY_UINT32(chans) + ARRAY_FIXED_STRUCT(ssids) + ARRAY_FIXED_STRUCT(bssids) +
   * ARRAY_BYTE(extra_ie=0). */
  constexpr uint32_t kFixedBytes = 160u;
  const uint32_t num_chan = static_cast<uint32_t>(freqs_mhz.size());
  const bool active = (dwell_active_ms > 0u);
  const bool has_ssid = !ssid.empty() && ssid.size() <= 32u;
  /* Active scan with empty SSID carries 1 wildcard SSID {len=0} matching nl80211/ath12k. */
  const uint32_t num_ssids = (has_ssid || active) ? 1u : 0u;
  const uint32_t num_bssid = 1u;
  const uint32_t total = kFixedBytes + (4u + num_chan * 4u) + (4u + num_ssids * 36u) +
                         (4u + num_bssid * 8u) + 4u;
  if (num_chan == 0u || cap < total) return 0u;
  std::memset(out, 0, total);
  uint8_t *p = out;
  const uint32_t active_ms = dwell_active_ms;
  const uint32_t passive_ms = dwell_passive_ms ? dwell_passive_ms : 110u;
  const uint32_t max_scan_ms = std::max<uint32_t>(
      15000u, num_chan * std::max<uint32_t>(active_ms, passive_ms) + 5000u);
  /* WMI_SCAN_FLAG_PASSIVE=0x1, ADD_BCAST_PROBE_REQ=0x2, ADD_CCK_RATES=0x4,
   * ADD_OFDM_RATES=0x8, CHAN_STAT_EVENT=0x10 (ath12k wmi.h:3610-3614). */
  const uint32_t ctrl_flags =
      active ? (0x02u | 0x04u | 0x08u | 0x10u) : (0x01u | 0x10u);
  put32(p, (kWmiTagStartScan << 16) | (kFixedBytes - 4u));
  put32(p, scan_id);
  put32(p, scan_req_id);
  put32(p, vdev_id);
  put32(p, 1u);       /* WMI_SCAN_PRIORITY_LOW */
  put32(p, 0x1FFu);   /* notify STARTED|COMPLETED|BSS|FOREIGN|DEQUEUED|PREEMPTED|START_FAILED */
  put32(p, active_ms);
  put32(p, passive_ms);
  put32(p, 50u);      /* min_rest_time */
  put32(p, 500u);     /* max_rest_time */
  put32(p, 0u);       /* repeat_probe_time */
  put32(p, 0u);       /* probe_spacing_time */
  put32(p, 0u);       /* idle_time */
  put32(p, max_scan_ms);
  put32(p, 5u);       /* probe_delay */
  put32(p, ctrl_flags);
  put32(p, 0u);       /* burst_duration */
  put32(p, num_chan);
  put32(p, num_bssid);
  put32(p, num_ssids);
  put32(p, 0u);       /* ie_len */
  put32(p, active ? 2u : 0u); /* n_probes */
  /* mac_addr(8) + mac_mask(8) + ie_bitmap[8](32) = 48 zero bytes (12 dwords). */
  for (int i = 0; i < 12; ++i) put32(p, 0u);
  put32(p, 0u);       /* num_vendor_oui */
  put32(p, 0u);       /* scan_ctrl_flags_ext */
  put32(p, active_ms); /* dwell_active_2g */
  put32(p, 0u);       /* dwell_active_6g */
  put32(p, 70u);      /* dwell_passive_6g */
  put32(p, 0u);       /* scan_start_offset */

  put32(p, (kWmiTagArrayU32 << 16) | (num_chan * 4u));
  for (uint16_t f : freqs_mhz) put32(p, f);

  put32(p, (kWmiTagArrayFixedStruct << 16) | (num_ssids * 36u));
  if (num_ssids > 0u) {
    put32(p, has_ssid ? static_cast<uint32_t>(ssid.size()) : 0u);
    if (has_ssid) std::memcpy(p, ssid.data(), ssid.size());
    p += 32u;
  }

  put32(p, (kWmiTagArrayFixedStruct << 16) | (num_bssid * 8u));
  for (int i = 0; i < 6; ++i) put8(p, 0xFFu);
  put16(p, 0u);

  put32(p, (kWmiTagArrayByte << 16) | 0u);
  return static_cast<uint32_t>(p - out);
}

uint32_t build_wmi_stop_scan(uint8_t out[24], uint32_t vdev_id, uint32_t scan_id,
                             uint32_t requestor, uint32_t req_type) {
  uint8_t *p = out;
  put32(p, (kWmiTagStopScan << 16) | 20u);
  put32(p, requestor);
  put32(p, scan_id);
  put32(p, req_type); /* 1=ONE, 2=VAP_ALL, 3=ALL */
  put32(p, vdev_id);
  put32(p, 0u); /* pdev_id */
  return 24u;
}

bool parse_wmi_install_key_complete(std::span<const uint8_t> body, WmiInstallKeyComplete &out) {
  out = {};
  size_t off = 0;
  while (off + 4u <= body.size()) {
    const uint32_t t = get32(body.data() + off);
    const uint32_t tag = t >> 16;
    const uint32_t len = t & 0xFFFFu;
    if (off + 4u + len > body.size()) break;
    const uint8_t *v = body.data() + off + 4u;
    if ((tag == kWmiTagVdevInstallKeyComplete || off == 0u) && len >= 24u) {
      out.vdev_id = get32(v + 0u);
      std::memcpy(out.peer_mac.data(), v + 4u, 6u);
      out.key_idx = get32(v + 12u);
      out.key_flags = get32(v + 16u);
      out.status = get32(v + 20u);
      return true;
    }
    off += 4u + len;
  }
  return false;
}

bool parse_wmi_scan_event(std::span<const uint8_t> body, WmiScanEvent &out) {
  out = {};
  size_t off = 0;
  while (off + 4u <= body.size()) {
    const uint32_t t = get32(body.data() + off);
    const uint32_t tag = t >> 16;
    const uint32_t len = t & 0xFFFFu;
    if (off + 4u + len > body.size()) break;
    const uint8_t *v = body.data() + off + 4u;
    if ((tag == kWmiTagScanEvent || off == 0u) && len >= 24u) {
      out.event_type = get32(v + 0u);
      out.reason = get32(v + 4u);
      out.channel_freq = get32(v + 8u);
      out.scan_req_id = get32(v + 12u);
      out.scan_id = get32(v + 16u);
      out.vdev_id = get32(v + 20u);
      return true;
    }
    off += 4u + len;
  }
  return false;
}

uint32_t build_wmi_vdev_set_wmm_params(uint8_t out[124], uint32_t vdev_id) {
  /* Standard 802.11a/n/ac EDCA params (0=BE, 1=BK, 2=VI, 3=VO) matching qca_wmi_tlv.c:5560. */
  struct AcSpec {
    uint32_t cwmin;
    uint32_t cwmax;
    uint32_t aifs;
    uint32_t txop;
  };
  static constexpr AcSpec kAc[4] = {
      {15u, 1023u, 3u, 0u},  /* BE */
      {15u, 1023u, 7u, 0u},  /* BK */
      {7u, 15u, 2u, 3008u},  /* VI */
      {3u, 7u, 2u, 1504u},   /* VO */
  };
  std::memset(out, 0, 124u);
  uint8_t *p = out;
  put32(p, (kWmiTagVdevSetWmmParams << 16) | 120u);
  put32(p, vdev_id);
  for (int ac = 0; ac < 4; ++ac) {
    put32(p, (kWmiTagVdevSetWmmParams << 16) | 24u);
    put32(p, kAc[ac].cwmin);
    put32(p, kAc[ac].cwmax);
    put32(p, kAc[ac].aifs);
    put32(p, kAc[ac].txop);
    put32(p, 0u); /* acm */
    put32(p, 0u); /* no_ack */
  }
  put32(p, 0u); /* WMM_PARAM_TYPE_LEGACY */
  return 124u;
}

uint32_t build_wmi_vdev_set_custom_aggr_size(uint8_t out[20], uint32_t vdev_id,
                                             uint32_t tx_aggr_size, uint32_t rx_aggr_size,
                                             uint32_t enable_bitmap) {
  std::memset(out, 0, 20u);
  uint8_t *p = out;
  put32(p, (kWmiTagVdevSetCustomAggrSize << 16) | 16u);
  put32(p, vdev_id);
  put32(p, tx_aggr_size);
  put32(p, rx_aggr_size);
  put32(p, enable_bitmap);
  return 20u;
}

uint32_t build_wmi_tdls_set_state(uint8_t out[68], uint32_t vdev_id, uint32_t state) {
  std::memset(out, 0, 68u);
  uint8_t *p = out;
  put32(p, (kWmiTagTdlsSetState << 16) | 64u);
  put32(p, vdev_id);
  put32(p, state); /* 1 = WMI_TDLS_ENABLE_PASSIVE */
  return 68u;
}

uint32_t build_wmi_bcn_tmpl(uint8_t *out, size_t cap, uint32_t vdev_id, uint16_t channel,
                            const std::array<uint8_t, 6> &vdev_mac,
                            const std::array<uint8_t, 6> &bssid) {
  uint8_t bcn[96] = {};
  uint8_t *bp = bcn;
  bp[0] = 0x80u;
  std::memset(bp + 4u, 0xFF, 6u);
  std::memcpy(bp + 10u, vdev_mac.data(), 6u);
  std::memcpy(bp + 16u, bssid.data(), 6u);
  bp += 24u + 8u;
  put16(bp, 100u);   /* beacon interval TU */
  put16(bp, 0x0001u); /* ESS */
  *bp++ = 0u;
  *bp++ = 0u; /* hidden SSID */
  static const uint8_t kRates[8] = {0x82, 0x84, 0x8B, 0x96, 0x0C, 0x12, 0x18, 0x24};
  *bp++ = 1u;
  *bp++ = 8u;
  std::memcpy(bp, kRates, 8u);
  bp += 8u;
  *bp++ = 3u;
  *bp++ = 1u;
  *bp++ = static_cast<uint8_t>(channel);
  const uint32_t tim_off = static_cast<uint32_t>(bp - bcn);
  *bp++ = 5u;
  *bp++ = 4u;
  *bp++ = 0u;
  *bp++ = 1u;
  *bp++ = 0u;
  *bp++ = 0u;
  const uint32_t blen = static_cast<uint32_t>(bp - bcn);
  const uint32_t aligned = (blen + 3u) & ~3u;
  const uint32_t total = 56u + 12u + 4u + aligned;
  if (cap < total) return 0u;
  std::memset(out, 0, total);
  uint8_t *p = out;
  put32(p, (kWmiTagBcnTmplCmd << 16) | 52u);
  put32(p, vdev_id);
  put32(p, tim_off);
  put32(p, blen);
  p += 40u; /* 10 remaining fields = 0 */
  put32(p, (kWmiTagBcnPrbInfo << 16) | 8u);
  put32(p, 0u);
  put32(p, 0u);
  put32(p, (kWmiTagArrayByte << 16) | aligned);
  std::memcpy(p, bcn, blen);
  return total;
}

uint32_t build_wmi_mgmt_tx(uint8_t *out, size_t cap, uint32_t vdev_id, uint32_t desc_id,
                           uint64_t frame_pa, std::span<const uint8_t> frame, uint32_t freq_mhz,
                           const TxSendParams *tx_params) {
  const uint32_t inl = static_cast<uint32_t>(std::min<size_t>(frame.size(), 64u));
  const uint32_t inl_pad = (inl + 3u) & ~3u;
  const bool use_txp = (tx_params != nullptr && tx_params->d0 != 0u && tx_params->d1 != 0u);
  const uint32_t total = 40u + inl_pad + (use_txp ? 12u : 0u);
  if (cap < total) return 0u;
  uint8_t *p = out;
  put32(p, (kWmiTagMgmtTxSend << 16) | (36u - 4u));
  put32(p, vdev_id);
  put32(p, desc_id);
  put32(p, freq_mhz); /* 0 = current vdev channel */
  put32(p, static_cast<uint32_t>(frame_pa));
  put32(p, static_cast<uint32_t>(frame_pa >> 32));
  put32(p, static_cast<uint32_t>(frame.size()));
  put32(p, inl);
  put32(p, use_txp ? 1u : 0u); /* tx_params_valid */
  put32(p, (kWmiTagArrayByte << 16) | inl_pad);
  for (uint32_t i = 0; i < inl_pad; ++i) put8(p, i < inl ? frame[i] : 0u);
  if (use_txp) {
    put32(p, (kWmiTagTxSendParams << 16) | 8u);
    put32(p, tx_params->d0);
    put32(p, tx_params->d1);
  }
  return static_cast<uint32_t>(p - out);
}

uint32_t dot11_hdr_len(const uint8_t *fc) {
  const uint8_t type = fc[0] & 0x0Cu;
  const uint8_t sub = fc[0] & 0xF0u;
  if (type == 0x04u) return (sub == 0xC0u || sub == 0xD0u) ? 10u : 16u;
  if (type == 0x08u) {
    uint32_t n = ((fc[1] & 0x03u) == 0x03u) ? 30u : 24u;
    if (sub & 0x80u) n += 2u;
    return n;
  }
  return 24u;
}

bool decode_rx_desc_frame_ex(std::span<const uint8_t> buf, bool strip_raw_fcs,
                             std::vector<uint8_t> &rebuilt, RxDescMeta &meta_out) {
  meta_out = {};
  if (buf.size() < kHalRxDescBytes + 10u) return false;
  const uint32_t mlen = get32(buf.data() + 80u) & 0x3FFFu;
  const uint32_t l3pad = (get16(buf.data() + 50u) & 0x0C00u) >> 10;
  const uint8_t decap = static_cast<uint8_t>((get32(buf.data() + 84u) >> 8) & 0x03u);
  meta_out.decap = decap;
  if (kHalRxDescBytes + l3pad >= buf.size()) return false;
  const size_t avail = buf.size() - kHalRxDescBytes - l3pad;
  if (mlen == 0u || mlen > avail) return false;
  const uint8_t *payload = buf.data() + kHalRxDescBytes + l3pad;
  if (decap == 0u) {
    /* RAW: full 802.11 frame, trailing 4-byte FCS included. */
    size_t n = mlen;
    if (strip_raw_fcs) {
      if (n <= 4u) return false;
      n -= 4u;
    }
    if (n < 10u) return false;
    rebuilt.assign(payload, payload + n);
  } else if (decap == 1u) {
    /* NATIVE_WIFI on WCN7850 already starts with the 802.11 header at buf+400+l3pad
     * (no FCS), matching QcProbe.c:2358/2379 and qwz_mon.c:3838. Hardware also
     * deaggregates A-MSDUs into individual MSDU buffers; clear QoS A-MSDU bit if set. */
    if (mlen < 24u) return false;
    rebuilt.assign(payload, payload + mlen);
    if ((rebuilt[0] & 0x8Cu) == 0x88u) {
      const size_t qos_off = ((rebuilt[1] & 0x03u) == 0x03u) ? 30u : 24u;
      if (rebuilt.size() >= qos_off + 2u) rebuilt[qos_off] &= static_cast<uint8_t>(~0x80u);
    }
  } else {
    return false;
  }

  /* Extract WCN7850 msdu_end (base +8) & mpdu_start (base +152) crypto & rate metadata.
   * Exact field offsets verified against Linux ath12k wifi7/hal_rx_desc.h + hal_wcn7850.c. */
  const uint16_t info5 = get16(buf.data() + 50u);
  const bool first_msdu = (info5 & (1u << 12)) != 0u; /* RX_MSDU_END_INFO5_FIRST_MSDU */
  const uint32_t info12 = get32(buf.data() + 96u);
  const uint32_t phy_meta = get32(buf.data() + 108u);
  const uint32_t info13 = get32(buf.data() + 128u);
  const uint32_t info14 = get32(buf.data() + 132u);
  const uint32_t pn0 = get32(buf.data() + 164u);
  const uint32_t pn1 = get32(buf.data() + 168u);
  const uint32_t mpdu_info2 = get32(buf.data() + 180u);
  const uint16_t sw_peer_id = get16(buf.data() + 194u);
  const uint32_t mpdu_info4 = get32(buf.data() + 196u);
  const uint32_t mpdu_info5 = get32(buf.data() + 200u);

  meta_out.peer_id = sw_peer_id;
  meta_out.tid = static_cast<uint8_t>((mpdu_info2 >> 15) & 0x0Fu);
  meta_out.is_mcbc = (info13 & (1u << 2)) != 0u;
  meta_out.decrypt_err =
      (info13 & ((1u << 28) | (1u << 29) | (1u << 30) | (1u << 31))) != 0u;
  if (phy_meta >= 2412u && phy_meta <= 5885u) {
    meta_out.freq_mhz = static_cast<uint16_t>(phy_meta);
  }
  const bool enc_valid = (mpdu_info4 & (1u << 9)) != 0u;
  const uint8_t enc_type =
      enc_valid ? static_cast<uint8_t>((mpdu_info2 >> 2) & 0x0Fu) : 7u /* OPEN */;
  meta_out.encrypt_type = enc_type;
  const uint32_t decrypt_code = (info14 >> 10) & 0x07u; /* 0 = RX_DESC_DECRYPT_STATUS_CODE_OK */
  const bool enc_required = (info13 & (1u << 24)) != 0u; /* RX_MSDU_END_INFO13_ENCRYPT_REQUIRED */
  const bool fc_protected = (rebuilt.size() >= 2u && (rebuilt[1] & 0x40u) != 0u);
  const bool was_encrypted = ((mpdu_info4 & (1u << 18)) != 0u) || fc_protected;
  /* On WCN7850 hardware-deaggregated A-MSDUs, mpdu_start (enc_valid/enc_type) is only
   * populated on first_msdu; continuation subframes carry ENCRYPT_REQUIRED and
   * DECRYPT_STATUS_CODE_OK in msdu_end (matching ath12k_hal_rx_h_is_decrypted_wcn7850). */
  const bool amsdu_cont_dec = (!first_msdu && !enc_valid && decap == 1u &&
                               fc_protected && enc_required);
  if (((was_encrypted && enc_type != 7u) || amsdu_cont_dec) &&
      !meta_out.decrypt_err && decrypt_code == 0u) {
    meta_out.hw_decrypted = true;
    const uint8_t key_id = enc_valid ? static_cast<uint8_t>(mpdu_info5 & 0x03u) : 0u;
    meta_out.crypto_hdr[0] = static_cast<uint8_t>(pn0 & 0xFFu);
    meta_out.crypto_hdr[1] = static_cast<uint8_t>((pn0 >> 8) & 0xFFu);
    meta_out.crypto_hdr[2] = 0u;
    meta_out.crypto_hdr[3] = static_cast<uint8_t>(0x20u | (key_id << 6));
    meta_out.crypto_hdr[4] = static_cast<uint8_t>((pn0 >> 16) & 0xFFu);
    meta_out.crypto_hdr[5] = static_cast<uint8_t>((pn0 >> 24) & 0xFFu);
    meta_out.crypto_hdr[6] = static_cast<uint8_t>(pn1 & 0xFFu);
    meta_out.crypto_hdr[7] = static_cast<uint8_t>((pn1 >> 8) & 0xFFu);
  }
  /* Synthesize WifiStation-compatible rate_n_flags (bit 26=VHT, bit 8=HT, bits 11..13=bw, 0..3=mcs). */
  const uint32_t pkt_type = (info12 >> 8) & 0x0Fu;
  const uint32_t rate_mcs = (info12 >> 14) & 0x0Fu;
  const uint32_t recv_bw = (info12 >> 18) & 0x07u;
  uint32_t rf = (rate_mcs & 0x0Fu) | ((recv_bw & 0x07u) << 11);
  if (pkt_type == 3u || pkt_type == 4u) rf |= (1u << 26); /* VHT / HE */
  else if (pkt_type == 2u) rf |= (1u << 8);               /* HT */
  meta_out.rate_n_flags = rf;
  return true;
}

std::string format_hw_mode_transition_event(std::span<const uint8_t> body) {
  uint32_t old_mode = 0u, new_mode = 0u, num_entries = 0u;
  std::string vmap;
  std::string tlvs;
  size_t off = 0u;
  while (off + 4u <= body.size()) {
    const uint32_t hdr = get32(body.data() + off);
    const uint32_t tag = hdr >> 16;
    const uint32_t len = hdr & 0xFFFFu;
    if ((len & 3u) != 0u || off + 4u + len > body.size()) break;
    const uint8_t *v = body.data() + off + 4u;
    char tb[48];
    std::snprintf(tb, sizeof(tb), "%s0x%X:%u", tlvs.empty() ? "" : ",", tag, len);
    tlvs += tb;
    if ((tag == 0x207u || tag == 0x19Au) && len >= 12u) {
      old_mode = get32(v + 0u);
      new_mode = get32(v + 4u);
      num_entries = get32(v + 8u);
    } else if (tag == kWmiTagArrayStruct) {
      size_t sub = 0u;
      while (sub + 4u <= len) {
        const uint32_t sh = get32(v + sub);
        const uint32_t stag = sh >> 16;
        const uint32_t slen = sh & 0xFFFFu;
        if ((slen & 3u) != 0u || sub + 4u + slen > len) break;
        const uint8_t *sv = v + sub + 4u;
        if ((stag == 0x208u || stag == 0x19Cu) && slen >= 12u) {
          /* wmi_pdev_set_hw_mode_response_vdev_mac_entry: pdev_id, vdev_id, mac_id. */
          char mb[48];
          std::snprintf(mb, sizeof(mb), "%sp%u/v%u->m%u", vmap.empty() ? "" : ",",
                        get32(sv + 0u), get32(sv + 4u), get32(sv + 8u));
          vmap += mb;
        } else if ((stag == 0x208u || stag == 0x19Cu) && slen >= 8u) {
          char mb[48];
          std::snprintf(mb, sizeof(mb), "%sv%u->m%u", vmap.empty() ? "" : ",",
                        get32(sv + 0u), get32(sv + 4u));
          vmap += mb;
        }
        sub += 4u + slen;
      }
    }
    off += 4u + len;
  }
  char head[192];
  std::snprintf(head, sizeof(head),
                "  mon-wmi-ev id=0x4011 (HW_MODE_TRANSITION) len=%zu old=0x%X new=0x%X entries=%u",
                body.size(), old_mode, new_mode, num_entries);
  std::string out(head);
  if (!vmap.empty()) out += " map=[" + vmap + "]";
  if (!tlvs.empty()) out += " tlvs=[" + tlvs + "]";
  return out;
}

bool decode_rx_desc_frame(std::span<const uint8_t> buf, bool strip_raw_fcs,
                          std::vector<uint8_t> &rebuilt, uint8_t &decap_out) {
  RxDescMeta meta{};
  const bool ok = decode_rx_desc_frame_ex(buf, strip_raw_fcs, rebuilt, meta);
  decap_out = meta.decap;
  return ok;
}

bool parse_wbm_rxrel_entry(std::span<const uint8_t> ent, bool &cc_out, uint32_t &rel_src_out,
                           uint32_t &err_code_out, uint32_t &cookie_out, uint64_t &pa_out,
                           bool &single_msdu_out, bool &cont_out) {
  if (ent.size() < 32u) return false;
  const uint32_t info0 = get32(ent.data() + 8u);
  const uint32_t desc_type = (info0 >> 6) & 7u;
  if (desc_type != 0u) return false; /* HAL_WBM_REL_DESC_TYPE_REL_MSDU */
  const uint32_t rel_src = info0 & 7u;
  const bool cc = (info0 & (1u << 16)) != 0u; /* HAL_WBM_RELEASE_RX_INFO0_CC_STATUS */
  const uint32_t msdu_info = get32(ent.data() + 20u);
  const bool first = (msdu_info & 1u) != 0u;
  const bool last = (msdu_info & 2u) != 0u;
  const bool cont = (msdu_info & 4u) != 0u;
  cc_out = cc;
  rel_src_out = rel_src;
  err_code_out = (rel_src == 2u) ? ((info0 >> 26) & 0x1Fu) : ((info0 >> 19) & 0x1Fu);
  single_msdu_out = (first && last && !cont);
  cont_out = cont;
  if (cc) {
    /* hal_wbm_release_ring_cc_rx: cookie at info1[27:8], buf_va holds SPT entry value (PA). */
    cookie_out = (get32(ent.data() + 28u) >> 8) & 0xFFFFFu;
    pa_out = get64(ent.data());
  } else {
    /* hal_wbm_release_ring_rx: buf_addr_info = pa_lo + (pa_hi[7:0] | rbm[11:8] | cookie[31:12]). */
    const uint32_t info1 = get32(ent.data() + 4u);
    cookie_out = (info1 >> 12) & 0xFFFFFu;
    pa_out = static_cast<uint64_t>(get32(ent.data())) |
             (static_cast<uint64_t>(info1 & 0xFFu) << 32);
  }
  return true;
}

bool parse_wmi_mgmt_rx_event(std::span<const uint8_t> body, std::span<const uint8_t> &frame_out,
                             uint16_t &freq_mhz, int8_t &rssi_dbm, uint32_t *rx_status_out) {
  const uint8_t *hdr = nullptr;
  const uint8_t *frame = nullptr;
  uint32_t frame_len = 0;
  size_t off = 0;
  while (off + 4u <= body.size()) {
    const uint32_t t = get32(body.data() + off);
    const uint32_t tag = t >> 16;
    const uint32_t len = t & 0xFFFFu;
    if (off + 4u + len > body.size()) break;
    const uint8_t *v = body.data() + off + 4u;
    if (tag == kWmiTagMgmtRxHdr && len >= 68u) {
      hdr = v;
    } else if (tag == kWmiTagArrayByte && frame == nullptr) {
      frame = v;
      frame_len = len;
    }
    off += 4u + len;
  }
  if (!hdr || !frame) return false;
  const uint32_t buf_len = get32(hdr + 16u);
  const uint32_t fl = std::min(buf_len, frame_len);
  if (fl < 24u) return false;
  if (rx_status_out) *rx_status_out = get32(hdr + 20u);
  const int32_t rssi = static_cast<int32_t>(get32(hdr + 44u));
  freq_mhz = static_cast<uint16_t>(get32(hdr + 64u) & 0xFFFFu);
  rssi_dbm = static_cast<int8_t>(std::clamp<int32_t>(rssi, -127, 127));
  frame_out = std::span<const uint8_t>(frame, fl);
  return true;
}

volatile uint32_t *QcaMonSession::wrp_slot(uint32_t wrp_idx) const {
  return reinterpret_cast<volatile uint32_t *>(_rx_ring_buf.cpu) + wrp_idx;
}

void QcaMonSession::init_lring(PostReadyContext &ctx, size_t idx, const char *name,
                               uint32_t ring_id, uint32_t off, uint32_t entry_dw, uint32_t nent,
                               bool is_dst) {
  LmacRing &r = _lring[idx];
  r.name = name;
  r.ring_id = ring_id;
  r.entry_dw = entry_dw;
  r.nent = nent;
  r.wrp_idx = ring_id - 160u;
  r.hp = 0u;
  r.tp = 0u;
  r.va = _rx_ring_buf.cpu + off;
  r.pa = _rx_ring_buf.pa + off;
  r.is_dst = is_dst;
  std::memset(r.va, 0, static_cast<size_t>(entry_dw) * 4u * nent);
  *ctx.dp.rdp_slot(ring_id) = 0u;
  *wrp_slot(r.wrp_idx) = 0u;
}

void QcaMonSession::put_lring_buf(LmacRing &r, uint64_t pa, uint32_t cookie, uint32_t rbm) {
  uint8_t *e = r.va + static_cast<size_t>(r.hp) * 4u;
  put32_at(e, static_cast<uint32_t>(pa));
  put32_at(e + 4u, static_cast<uint32_t>((pa >> 32) & 0xFFu) | ((rbm & 0xFu) << 8) |
                       ((cookie & 0xFFFFFu) << 12));
  r.hp = (r.hp + r.entry_dw) % (r.entry_dw * r.nent);
}

bool QcaMonSession::setup_rx_datapath(PostReadyContext &ctx, bool fp_only, bool en_rxmon,
                                      std::string &error, const LogFn &log) {
  if (!ctx.dma.alloc(kRxRingBytes, 4096u, ctx.dma_limit, _rx_ring_buf)) {
    error = "allocating RX LMAC ring arena failed";
    return false;
  }
  _rx_nbufs = 0u;
  for (uint32_t n = kRxMaxBufs; n >= 1024u; n /= 2u) {
    if (ctx.dma.alloc(static_cast<size_t>(n) * kRxBufBytes, 4096u, ctx.dma_limit, _rx_data_buf)) {
      _rx_nbufs = n;
      break;
    }
  }
  if (_rx_nbufs == 0u) {
    error = "allocating RX data buffer pool failed (tried 4096..1024 x 2048 B)";
    return false;
  }
  _mon_status_enabled = en_rxmon;
  if (_mon_status_enabled) {
    if (!ctx.dma.alloc(2u * kMonBufsPerRing * kRxBufBytes, 4096u, ctx.dma_limit, _mon_data_buf)) {
      error = "allocating monitor status buffer pool failed";
      return false;
    }
  }
  if (!ctx.dma.alloc(kMgmtSlots * kMgmtSlotBytes, 4096u, ctx.dma_limit, _mgmt_tx_buf)) {
    error = "allocating WMI MGMT TX DMA buffer failed";
    return false;
  }
  std::memset(_rx_ring_buf.cpu, 0, kRxRingBytes);
  std::memset(_rx_data_buf.cpu, 0, static_cast<size_t>(_rx_nbufs) * kRxBufBytes);
  if (_mon_status_enabled) {
    std::memset(_mon_data_buf.cpu, 0, 2u * kMonBufsPerRing * kRxBufBytes);
  }
  std::memset(_mgmt_tx_buf.cpu, 0, kMgmtSlots * kMgmtSlotBytes);
  _rebuilt_scratch.reserve(kRxBufBytes);

  init_lring(ctx, 0, "rx_refill_buf", 160u, 0x01000u, 2u, 8192u, false);
  init_lring(ctx, 1, "rx_mac_buf0", 161u, 0x11000u, 2u, 4096u, false);
  init_lring(ctx, 2, "rx_mac_buf1", 169u, 0x19000u, 2u, 4096u, false);
  init_lring(ctx, 3, "rxdma_err_dst", 186u, 0x21000u, 8u, 1024u, true);
  if (_mon_status_enabled) {
    init_lring(ctx, 4, "rx_mon_status0", 185u, 0x29000u, 2u, 1024u, false);
    init_lring(ctx, 5, "rx_mon_status1", 193u, 0x2B000u, 2u, 1024u, false);
  }

  auto *spt = reinterpret_cast<uint64_t *>(ctx.dp.spt_buf.cpu);
  for (uint32_t i = 0; i < _rx_nbufs; ++i) {
    const uint32_t page = kRxSptFirstPage + i / kSptEntries;
    const uint32_t slot = i % kSptEntries;
    const uint64_t pa = _rx_data_buf.pa + static_cast<uint64_t>(i) * kRxBufBytes;
    spt[page * kSptEntries + slot] = pa;
    put_lring_buf(_lring[0], pa, (page << 9) | slot, kRbmSw1Bm);
  }
  if (_mon_status_enabled) {
    /* Populate ALL r.nent slots (including slot nent-1) so advancing hp on wrap never
     * exposes a zeroed PA=0 descriptor to RXDMA hardware. */
    for (uint32_t i = 0; i < 2u; ++i) {
      LmacRing &r = _lring[4u + i];
      for (uint32_t s = 0; s < r.nent; ++s) {
        const uint64_t pa = _mon_data_buf.pa +
                            static_cast<uint64_t>(i * kMonBufsPerRing + (s % kMonBufsPerRing)) *
                                kRxBufBytes;
        uint8_t *e = r.va + static_cast<size_t>(s) * r.entry_dw * 4u;
        put32_at(e, static_cast<uint32_t>(pa));
        put32_at(e + 4u, static_cast<uint32_t>((pa >> 32) & 0xFFu) |
                             ((kRbmSw1Bm & 0xFu) << 8) | ((s & 0xFFFFFu) << 12));
      }
      r.hp = (r.nent - 1u) * r.entry_dw;
    }
  }
  ctx.dma.barrier();
  const uint32_t ring_cnt = _mon_status_enabled ? 6u : 4u;
  for (uint32_t i = 0; i < ring_cnt; ++i) *wrp_slot(_lring[i].wrp_idx) = _lring[i].hp;

  auto send_sring = [&](const LmacRing &r, uint32_t pdev, uint32_t ht_type, uint32_t ht_id,
                        uint32_t batch, uint32_t timer_us, uint32_t low_thresh) -> bool {
    uint8_t msg[52] = {};
    const uint64_t rdp_pa = ctx.dp.rdp_buf.pa + 4ull * r.ring_id;
    const uint64_t wrp_pa = _rx_ring_buf.pa + 4ull * r.wrp_idx;
    const uint32_t n = build_htt_lmac_sring_setup(msg, r, pdev, ht_type, ht_id, rdp_pa, wrp_pa,
                                                  batch, timer_us, low_thresh);
    if (!ctx.send_htt(msg, n)) {
      error = std::string("HTT SRING_SETUP failed for ") + r.name;
      return false;
    }
    return true;
  };
  if (!send_sring(_lring[0], 0u, 2u, 5u, 0u, 200u, (8192u >> 3) * 2u) ||
      !send_sring(_lring[1], 1u, 1u, 0u, 0u, 200u, (4096u >> 3) * 2u) ||
      !send_sring(_lring[2], 2u, 1u, 0u, 0u, 200u, (4096u >> 3) * 2u) ||
      !send_sring(_lring[3], 1u, 0u, 7u, 1u, 256u, 0u)) {
    return false;
  }
  if (_mon_status_enabled &&
      (!send_sring(_lring[4], 1u, 1u, 1u, 1u, 200u, (1024u >> 3) * 2u) ||
       !send_sring(_lring[5], 2u, 1u, 1u, 1u, 200u, (1024u >> 3) * 2u))) {
    return false;
  }

  for (uint32_t pdev = 1u; pdev <= 2u; ++pdev) {
    uint8_t msg[68] = {};
    const uint32_t n = build_htt_mon_rx_filter_cfg(msg, pdev, fp_only, en_rxmon);
    if (!ctx.send_htt(msg, n)) {
      error = "HTT RX_RING_SELECTION_CFG failed for pdev " + std::to_string(pdev);
      return false;
    }
  }
  _rx_ready = true;
  const uint64_t t0 = ctx.bus.now_ms();
  while (ctx.bus.now_ms() - t0 < 250u) {
    poll(ctx, {}, log);
    ctx.bus.sleep_ms(5u);
  }
  if (log) {
    char buf[160];
    std::snprintf(buf, sizeof(buf),
                  "radio: checkpoint 12 (rx_dp): %u bufs, refill_tp=%u (fw took %u), "
                  "mac0_tp=%u mac1_tp=%u rx_promisc_svc=%d mon=%s fp_only=%s",
                  _rx_nbufs, *ctx.dp.rdp_slot(160u), *ctx.dp.rdp_slot(160u) / 2u,
                  *ctx.dp.rdp_slot(161u), *ctx.dp.rdp_slot(169u),
                  WcnWmiHasService(&ctx.wmi, 145u) ? 1 : 0, en_rxmon ? "yes" : "no",
                  fp_only ? "yes" : "no");
    log(buf);
  }
  return true;
}

void QcaMonSession::handle_wmi_event(uint32_t id, std::span<const uint8_t> body,
                                     const RxFrameFn &on_frame, const LogFn &log) {
  ++_stats.wmi_ev_total;
  const bool noisy_ev = (id == kWmiEvMgmtRx || id == kWmiEvMgmtTxCompl ||
                         id == kWmiEvMgmtTxBundleCompl || id == kWmiEvDiag ||
                         id == kWmiEvDiagData);
  const bool crit_ev = (id == kWmiEvVdevStopped || id == kWmiEvPeerKickout ||
                        id == kWmiEvRoam || (id >> 12) == 0xBu || id == kWmiEvTdlsPeer ||
                        (id >> 12) == 0x4u);
  if (log && !noisy_ev &&
      (_logged_wmi_evs < 128u || (crit_ev && _logged_crit_wmi_evs < 64u))) {
    if (_logged_wmi_evs < 128u) ++_logged_wmi_evs;
    if (crit_ev && _logged_crit_wmi_evs < 64u) ++_logged_crit_wmi_evs;
    char eb[160];
    if (id == 0x601Au && body.size() >= 20u) {
      std::snprintf(eb, sizeof(eb), "  mon-wmi-ev id=0x601A (PEER_CREATE_CONF) vdev=%u status=%u",
                    get32(body.data() + 4u), get32(body.data() + 16u));
    } else if (id == kWmiEvRoam && body.size() >= 16u) {
      std::snprintf(eb, sizeof(eb),
                    "  mon-wmi-ev id=0xB001 (ROAM_EVENT) vdev=%u reason=%u rssi=%d",
                    get32(body.data() + 4u), get32(body.data() + 8u),
                    static_cast<int32_t>(get32(body.data() + 12u)));
    } else if (id == kWmiEvPeerKickout && body.size() >= 12u) {
      /* wmi_peer_sta_kickout_event: +0 TLV hdr, +4 wmi_mac_addr (8 B), +12 reason, +16 rssi. */
      std::snprintf(eb, sizeof(eb),
                    "  mon-wmi-ev id=0x6001 (PEER_STA_KICKOUT) mac=%02X:%02X:%02X:%02X:%02X:%02X rsn=%u rssi=%d",
                    body[4], body[5], body[6], body[7], body[8], body[9],
                    body.size() >= 16u ? get32(body.data() + 12u) : 0u,
                    body.size() >= 20u ? static_cast<int32_t>(get32(body.data() + 16u)) : 0);
    } else if (id == kWmiEvVdevStopped) {
      std::snprintf(eb, sizeof(eb), "  mon-wmi-ev id=0x5002 (VDEV_STOPPED) vdev=%u vdev_up=%d",
                    body.size() >= 8u ? get32(body.data() + 4u) : 0u, _vdev_up ? 1 : 0);
    } else if (id == kWmiEvTdlsPeer && body.size() >= 24u) {
      std::snprintf(eb, sizeof(eb),
                    "  mon-wmi-ev id=0x20001 (TDLS_PEER_EV) mac=%02X:%02X:%02X:%02X:%02X:%02X st=%u rsn=%u vdev=%u",
                    body[4], body[5], body[6], body[7], body[8], body[9],
                    get32(body.data() + 12u), get32(body.data() + 16u), get32(body.data() + 20u));
    } else if (id == 0x4011u && body.size() >= 16u) {
      log(format_hw_mode_transition_event(body));
      eb[0] = '\0';
    } else {
      std::snprintf(eb, sizeof(eb), "  mon-wmi-ev id=0x%X len=%zu w0=0x%X w1=0x%X",
                    id, body.size(), body.size() >= 8u ? get32(body.data() + 4u) : 0u,
                    body.size() >= 12u ? get32(body.data() + 8u) : 0u);
    }
    if (eb[0] != '\0') log(eb);
  }
  if (_vdev_up) {
    /* Log WMI_ROAM_EVENT(BMISS) above for visibility, but do not tear down the VDEV on it:
     * WCN7850 STA VDEV continues forwarding AWDL RX/TX after BMISS on a non-beaconing BSSID,
     * whereas rebuilding VDEV mid-transfer deletes the active TDLS peer and RX-BA session. */
    if (id == kWmiEvPeerKickout && body.size() >= 10u && _self_peer_created &&
        std::memcmp(body.data() + 4u, _self_peer_mac.data(), 6u) == 0) {
      _vdev_fault = true;
      _vdev_fault_reason = "self BSS PEER_STA_KICKOUT";
    }
  }
  if (id == kWmiEvMgmtRx) {
    ++_stats.wmi_mgmt_raw;
    std::span<const uint8_t> fr;
    uint16_t freq = 0;
    int8_t rssi = 0;
    uint32_t mgmt_status = 0;
    if (parse_wmi_mgmt_rx_event(body, fr, freq, rssi, &mgmt_status)) {
      ++_stats.wmi_mgmt_rx;
      RxFrame rf{fr, freq, rssi, 0u, RxFrameSource::WmiMgmt};
      /* Mark protected WMI management frames hardware-decrypted only when firmware
       * reported clean RX status (no CRC/decrypt/MIC/key-cache-miss error bits). */
      if (fr.size() >= 2u && (fr[1] & 0x40u) != 0u && mgmt_status == 0u) rf.hw_decrypted = true;
      account_frame(rf);
      if (on_frame) on_frame(rf);
    } else {
      ++_stats.wmi_mgmt_fail;
      if (log && _logged_mgmt_fail < 3u) {
        ++_logged_mgmt_fail;
        std::string dump = "  mon-mgmt-parse-fail len=" + std::to_string(body.size()) + " tlvs=";
        size_t o = 0;
        while (o + 4u <= body.size()) {
          const uint32_t t = get32(body.data() + o);
          char tb[32];
          std::snprintf(tb, sizeof(tb), "0x%X:%u ", t >> 16, t & 0xFFFFu);
          dump += tb;
          if (o + 4u + (t & 0xFFFFu) > body.size()) break;
          o += 4u + (t & 0xFFFFu);
        }
        log(dump);
      }
    }
    return;
  }
  size_t off = 0;
  while (off + 4u <= body.size()) {
    const uint32_t t = get32(body.data() + off);
    const uint32_t tag = t >> 16;
    const uint32_t len = t & 0xFFFFu;
    if (off + 4u + len > body.size()) break;
    const uint8_t *v = body.data() + off + 4u;
    if (id == kWmiEvHwModeResp && len >= 12u) {
      /* wmi_pdev_set_hw_mode_response_event_fixed_param: pdev_id, status, cfgd_hw_mode_index. */
      const uint32_t pdev_id = get32(v + 0u);
      const uint32_t status = get32(v + 4u);
      const uint32_t mode = get32(v + 8u);
      _hw_mode_status = status;
      _hw_mode_configured = mode;
      if (status == 0u) _active_hw_mode = mode;
      _hw_mode_resp = true;
      if (log) {
        char b[128];
        std::snprintf(b, sizeof(b), "radio: mon: SET_HW_MODE_RESP pdev=%u status=%u mode=0x%X",
                      pdev_id, status, mode);
        log(b);
      }
      return;
    }
    if (id == kWmiEvVdevStartResp && tag == kWmiTagVdevStartResp && len >= 16u) {
      const uint32_t ev_vdev = get32(v);
      const uint32_t ev_status = get32(v + 12u);
      if (log) {
        char b[112];
        std::snprintf(b, sizeof(b), "radio: mon: VDEV_START_RESP vdev=%u status=%u chains=0x%X",
                      ev_vdev, ev_status, len >= 20u ? get32(v + 16u) : 0u);
        log(b);
      }
      if (ev_vdev == 0u) {
        _vdev_start_status = ev_status;
        _vdev_start_resp = true;
        return;
      }
      break;
    }
    if (id == kWmiEvVdevStopped && len >= 4u) {
      const uint32_t ev_vdev = get32(v);
      if (ev_vdev == 0u) {
        _vdev_stopped = true;
        if (_vdev_up) {
          _vdev_fault = true;
          _vdev_fault_reason = "unsolicited WMI_VDEV_STOPPED";
        }
        return;
      }
      break;
    }
    if (id == kWmiEvVdevDeleteResp && len >= 4u) {
      const uint32_t ev_vdev = get32(v);
      if (ev_vdev == 0u) {
        _vdev_deleted = true;
        return;
      }
      break;
    }
    if (id == kWmiEvPeerDeleteResp && !_self_peer_created && body.size() >= 14u &&
        get32(v) == 0u && std::memcmp(body.data() + 8u, _self_peer_mac.data(), 6u) == 0) {
      _self_peer_deleted = true;
      return;
    }
    if (id == kWmiEvPeerAssocConf && !_vdev_up && len >= 4u && get32(v) == 0u) {
      _bss_assoc_conf = true;
      return;
    }
    if (id == kWmiEvMgmtTxCompl && tag == kWmiTagMgmtTxCompl && len >= 8u) {
      const uint32_t desc_id = get32(v + 0u) & 0xFFFFu;
      const int32_t st = static_cast<int32_t>(get32(v + 4u));
      const uint32_t rssi = (len >= 20u) ? get32(v + 16u) : 0u;
      const uint32_t slot = desc_id % kMgmtSlots;
      if (_mgmt_slot_busy[slot] && _mgmt_slot_id[slot] == desc_id) {
        _mgmt_slot_busy[slot] = false;
        if (_mgmt_inflight > 0u) --_mgmt_inflight;
      }
      if (desc_id == _mgmt_wait_id) {
        _mgmt_compl_status = st;
        _mgmt_ack_rssi = rssi;
        _mgmt_compl_ready = 1u;
      }
      if (_tx_done_cb) _tx_done_cb(desc_id, st, rssi);
      return;
    }
    off += 4u + len;
  }
  if (_wmi_event_cb) _wmi_event_cb(id, body);
}

void QcaMonSession::poll_until(PostReadyContext &ctx, const volatile bool &flag,
                               uint32_t timeout_ms, const RxFrameFn &on_frame,
                               const LogFn &log) {
  const uint64_t t0 = ctx.bus.now_ms();
  while (!flag && !ctx.is_fw_crashed() && ctx.bus.now_ms() - t0 < timeout_ms) {
    poll(ctx, on_frame, log);
    ctx.bus.sleep_ms(2u);
  }
}

bool QcaMonSession::return_link_desc(PostReadyContext &ctx, const uint32_t *buf_addr_info,
                                     DpRing *&rel_out) {
  if (!rel_out) rel_out = ctx.dp.find_ring(121u); /* SW2WBM_RELEASE */
  DpRing *rel = rel_out;
  if (!rel) { ++_stats.linkret_fail; return false; }
  const uint32_t words = rel->entry_dw * rel->nent;
  const uint32_t tp = *ctx.dp.rdp_slot(rel->ring_id) % words;
  const uint32_t next = (rel->hp + rel->entry_dw) % words;
  if (next == tp) { ++_stats.linkret_fail; return false; }
  uint8_t *dst = rel->buf.cpu + static_cast<size_t>(rel->hp) * 4u;
  std::memset(dst, 0, rel->entry_dw * 4u);
  put32_at(dst + 0u, buf_addr_info[0]);
  put32_at(dst + 4u, buf_addr_info[1]);
  /* SRC_MODULE_SW(4) | BM_ACTION_PUT_IN_IDLE(0<<3) | DESC_TYPE_MSDU_LINK(1<<6) */
  put32_at(dst + 8u, 4u | (1u << 6));
  rel->hp = next;
  return true;
}

uint32_t QcaMonSession::poll_rxdma_err(PostReadyContext &ctx, const RxFrameFn &on_frame,
                                       const LogFn &log) {
  LmacRing &r = _lring[3]; /* rxdma_err_dst (186) */
  const uint32_t words = r.entry_dw * r.nent;
  const uint32_t hp = *ctx.dp.rdp_slot(r.ring_id) % words;
  uint32_t refilled = 0, returned = 0, processed = 0;
  DpRing *rel = nullptr;
  std::vector<uint8_t> &rebuilt = _rebuilt_scratch;
  int budget = 256;
  while (r.tp != hp && budget-- > 0) {
    ++processed;
    const uint8_t *ent = r.va + static_cast<size_t>(r.tp) * 4u;
    uint32_t cur_info[2] = {get32(ent), get32(ent + 4u)};
    uint64_t paddr = static_cast<uint64_t>(cur_info[0]) |
                     (static_cast<uint64_t>(cur_info[1] & 0xFFu) << 32);
    uint32_t cookie = (cur_info[1] >> 12) & 0xFFFFFu;
    uint32_t msdu_cnt = get32(ent + 8u) & 0xFFu;
    ++_stats.rxdma_entries;

    uint64_t last_pa = 0;
    int links = 0;
    while (paddr != 0u && paddr != last_pa && links++ < 8) {
      last_pa = paddr;
      const uint32_t bank_idx = cookie & 0x7u;
      if (bank_idx >= 3u) { ++_stats.bad_link; break; }
      const DmaRegion &bank = ctx.dp.link_bank[bank_idx];
      if (!bank || bank.bytes < 128u || paddr < bank.pa || paddr - bank.pa > bank.bytes - 128u) {
        ++_stats.bad_link;
        break;
      }
      const uint8_t *link = bank.cpu + (paddr - bank.pa);
      const uint32_t next_info[2] = {get32(link + 4u), get32(link + 8u)};
      for (int i = 0; i < 6; ++i) {
        const uint8_t *d = link + 32u + static_cast<size_t>(i) * 16u;
        const uint32_t pa_lo = get32(d);
        if (pa_lo == 0u) break;
        const uint32_t info1 = get32(d + 4u);
        const uint32_t minfo = get32(d + 8u);
        const bool cont = (minfo & (1u << 2)) != 0u;
        if (!cont && msdu_cnt > 0u) --msdu_cnt;
        uint32_t mcookie = (info1 >> 12) & 0xFFFFFu;
        uint32_t idx = _rx_nbufs;
        const uint32_t page = mcookie >> 9;
        const uint32_t slot = mcookie & 0x1FFu;
        if (page >= kRxSptFirstPage && page < kRxSptFirstPage + 8u) {
          const uint32_t cand = (page - kRxSptFirstPage) * kSptEntries + slot;
          if (cand < _rx_nbufs) idx = cand;
        }
        if (idx >= _rx_nbufs) {
          const uint64_t mpa =
              static_cast<uint64_t>(pa_lo) | (static_cast<uint64_t>(info1 & 0xFFu) << 32);
          if (mpa >= _rx_data_buf.pa &&
              mpa < _rx_data_buf.pa + static_cast<uint64_t>(_rx_nbufs) * kRxBufBytes &&
              ((mpa - _rx_data_buf.pa) % kRxBufBytes) == 0u) {
            idx = static_cast<uint32_t>((mpa - _rx_data_buf.pa) / kRxBufBytes);
            mcookie = ((kRxSptFirstPage + idx / kSptEntries) << 9) | (idx % kSptEntries);
          } else {
            ++_stats.bad_cookie;
            continue;
          }
        }
        const uint8_t *buf = _rx_data_buf.cpu + static_cast<size_t>(idx) * kRxBufBytes;
        const uint64_t buf_pa = _rx_data_buf.pa + static_cast<uint64_t>(idx) * kRxBufBytes;
        if (!cont) {
          RxDescMeta meta{};
          if (decode_rx_desc_frame_ex(std::span<const uint8_t>(buf, kRxBufBytes), true, rebuilt,
                                      meta)) {
            ++_stats.rxdma_frames;
            RxFrame rf{rebuilt, meta.freq_mhz ? meta.freq_mhz : _cur_freq, 0, meta.decap,
                       RxFrameSource::RxdmaErr, meta.hw_decrypted, meta.encrypt_type, meta.peer_id,
                       meta.rate_n_flags, meta.crypto_hdr};
            account_frame(rf);
            if (on_frame) on_frame(rf);
          } else {
            ++_stats.trunc_frames;
          }
        }
        put_lring_buf(_lring[0], buf_pa, mcookie, kRbmSw1Bm);
        ++refilled;
      }
      if (return_link_desc(ctx, cur_info, rel)) ++returned;
      cur_info[0] = next_info[0];
      cur_info[1] = next_info[1];
      paddr = static_cast<uint64_t>(cur_info[0]) |
              (static_cast<uint64_t>(cur_info[1] & 0xFFu) << 32);
      cookie = (cur_info[1] >> 12) & 0xFFFFFu;
      if (msdu_cnt == 0u) break;
    }
    r.tp = (r.tp + r.entry_dw) % words;
  }
  if (refilled > 0u || returned > 0u) {
    ctx.dma.barrier();
    if (refilled > 0u) *wrp_slot(_lring[0].wrp_idx) = _lring[0].hp;
    if (returned > 0u && rel) {
      ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * rel->shadow, rel->hp);
    }
  }
  if (processed > 0u) *wrp_slot(r.wrp_idx) = r.tp;
  (void)log;
  return processed;
}

uint32_t QcaMonSession::poll_reo_dst(PostReadyContext &ctx, const RxFrameFn &on_frame,
                                     const LogFn &log) {
  std::vector<uint8_t> &rebuilt = _rebuilt_scratch;
  uint32_t processed = 0;
  DpRing *rel = nullptr;
  auto resolve_buf_idx = [&](uint32_t &cookie_io, uint64_t va_or_pa) -> uint32_t {
    const uint32_t page = cookie_io >> 9;
    const uint32_t slot = cookie_io & 0x1FFu;
    if (page >= kRxSptFirstPage && page < kRxSptFirstPage + 8u) {
      const uint32_t cand = (page - kRxSptFirstPage) * kSptEntries + slot;
      if (cand < _rx_nbufs) return cand;
    }
    if (va_or_pa >= _rx_data_buf.pa &&
        va_or_pa < _rx_data_buf.pa + static_cast<uint64_t>(_rx_nbufs) * kRxBufBytes &&
        ((va_or_pa - _rx_data_buf.pa) % kRxBufBytes) == 0u) {
      const uint32_t idx = static_cast<uint32_t>((va_or_pa - _rx_data_buf.pa) / kRxBufBytes);
      cookie_io = ((kRxSptFirstPage + idx / kSptEntries) << 9) | (idx % kSptEntries);
      return idx;
    }
    return _rx_nbufs;
  };
  for (uint32_t rid = 0u; rid <= 8u; ++rid) {
    DpRing *s = ctx.dp.find_ring(rid);
    if (!s) continue;
    const uint32_t words = s->entry_dw * s->nent;
    const uint32_t hp = *ctx.dp.rdp_slot(s->ring_id) % words;
    uint32_t refilled = 0, returned = 0, ring_proc = 0;
    int budget = 1024;
    while (s->tp != hp && budget-- > 0) {
      ++ring_proc;
      const uint8_t *d = s->buf.cpu + static_cast<size_t>(s->tp) * 4u;
      const uint32_t info0 = get32(d + 28u);
      const uint32_t buf_type = info0 & 1u; /* 0=MSDU, 1=LINK_DESC */
      const uint32_t push_reason = (info0 >> 1) & 3u;
      const uint32_t err_code = (info0 >> 3) & 0x1Fu;
      if (rid == 0u) {
        ++_stats.reo_exc;
        if (log && _logged_reo_exc < 5u) {
          ++_logged_reo_exc;
          char eb[192];
          std::snprintf(eb, sizeof(eb),
                        "  reo-exc[%u]: bt=%u push=%u err=%u w0=0x%08X w1=0x%08X w4=0x%08X w7=0x%08X",
                        _logged_reo_exc, buf_type, push_reason, err_code, get32(d), get32(d + 4u),
                        get32(d + 16u), info0);
          log(eb);
        }
        if (buf_type == 1u) {
          /* Link descriptor chain on REO_EXCEPTION: reclaim MSDUs and return link descs. */
          uint32_t cur_info[2] = {get32(d), get32(d + 4u)};
          uint64_t paddr = static_cast<uint64_t>(cur_info[0]) |
                           (static_cast<uint64_t>(cur_info[1] & 0xFFu) << 32);
          uint32_t lcookie = (cur_info[1] >> 12) & 0xFFFFFu;
          uint64_t last_pa = 0;
          int links = 0;
          while (paddr != 0u && paddr != last_pa && links++ < 8) {
            last_pa = paddr;
            const uint32_t bank_idx = lcookie & 0x7u;
            if (bank_idx >= 3u) { ++_stats.bad_link; break; }
            const DmaRegion &bank = ctx.dp.link_bank[bank_idx];
            if (!bank || bank.bytes < 128u || paddr < bank.pa || paddr - bank.pa > bank.bytes - 128u) {
              ++_stats.bad_link;
              break;
            }
            const uint8_t *link = bank.cpu + (paddr - bank.pa);
            const uint32_t next_info[2] = {get32(link + 4u), get32(link + 8u)};
            for (int i = 0; i < 6; ++i) {
              const uint8_t *md = link + 32u + static_cast<size_t>(i) * 16u;
              if (get32(md) == 0u) break;
              uint32_t mcookie = (get32(md + 4u) >> 12) & 0xFFFFFu;
              const uint32_t idx = resolve_buf_idx(mcookie, 0u);
              if (idx < _rx_nbufs) {
                const uint8_t *buf = _rx_data_buf.cpu + static_cast<size_t>(idx) * kRxBufBytes;
                const uint64_t buf_pa = _rx_data_buf.pa + static_cast<uint64_t>(idx) * kRxBufBytes;
                const bool cont = (get32(md + 8u) & (1u << 2)) != 0u;
                if (!cont) {
                  RxDescMeta meta{};
                  if (decode_rx_desc_frame_ex(std::span<const uint8_t>(buf, kRxBufBytes), true,
                                              rebuilt, meta)) {
                    ++_stats.reo_frames;
                    RxFrame rf{rebuilt, meta.freq_mhz ? meta.freq_mhz : _cur_freq, 0, meta.decap,
                               RxFrameSource::ReoDst, meta.hw_decrypted, meta.encrypt_type,
                               meta.peer_id, meta.rate_n_flags, meta.crypto_hdr};
                    account_frame(rf);
                    if (on_frame) on_frame(rf);
                  }
                }
                put_lring_buf(_lring[0], buf_pa, mcookie, kRbmSw1Bm);
                ++refilled;
              } else {
                ++_stats.bad_cookie;
              }
            }
            if (return_link_desc(ctx, cur_info, rel)) ++returned;
            cur_info[0] = next_info[0];
            cur_info[1] = next_info[1];
            paddr = static_cast<uint64_t>(cur_info[0]) |
                    (static_cast<uint64_t>(cur_info[1] & 0xFFu) << 32);
            lcookie = (cur_info[1] >> 12) & 0xFFFFFu;
          }
        } else {
          uint32_t cookie = (get32(d + 4u) >> 12) & 0xFFFFFu;
          const uint32_t idx = resolve_buf_idx(cookie, get64(d + 20u));
          if (idx < _rx_nbufs) {
            const uint8_t *buf = _rx_data_buf.cpu + static_cast<size_t>(idx) * kRxBufBytes;
            const uint64_t buf_pa = _rx_data_buf.pa + static_cast<uint64_t>(idx) * kRxBufBytes;
            const bool cont = (get32(d + 16u) & (1u << 2)) != 0u;
            if (!cont) {
              RxDescMeta meta{};
              if (decode_rx_desc_frame_ex(std::span<const uint8_t>(buf, kRxBufBytes), true, rebuilt,
                                          meta)) {
                ++_stats.reo_frames;
                RxFrame rf{rebuilt, meta.freq_mhz ? meta.freq_mhz : _cur_freq, 0, meta.decap,
                           RxFrameSource::ReoDst, meta.hw_decrypted, meta.encrypt_type,
                           meta.peer_id, meta.rate_n_flags, meta.crypto_hdr};
                account_frame(rf);
                if (on_frame) on_frame(rf);
              }
            }
            put_lring_buf(_lring[0], buf_pa, cookie, kRbmSw1Bm);
            ++refilled;
          } else {
            ++_stats.bad_cookie;
          }
        }
      } else {
        uint32_t cookie = (get32(d + 4u) >> 12) & 0xFFFFFu;
        const uint64_t va_or_pa = get64(d + 20u);
        const uint32_t idx = resolve_buf_idx(cookie, va_or_pa);
        if (idx < _rx_nbufs) {
          const uint8_t *buf = _rx_data_buf.cpu + static_cast<size_t>(idx) * kRxBufBytes;
          const uint64_t buf_pa = _rx_data_buf.pa + static_cast<uint64_t>(idx) * kRxBufBytes;
          const uint32_t msdu_info = get32(d + 16u);
          const bool first_msdu = (msdu_info & 1u) != 0u;
          const bool last_msdu = (msdu_info & 2u) != 0u;
          const bool cont = (msdu_info & (1u << 2)) != 0u;
          AmsduMpduState &mpdu = _reo_mpdu[rid];
          if (!cont && push_reason == 1u) {
            RxDescMeta meta{};
            if (decode_rx_desc_frame_ex(std::span<const uint8_t>(buf, kRxBufBytes), true, rebuilt,
                                        meta)) {
              /* Propagate MPDU-level rx_mpdu_start crypto & rate metadata from first_msdu
               * across continuation subframes of a hardware-deaggregated A-MSDU (matching
               * Linux ath12k dp_rx.c: rx_mpdu_start is populated only on first_msdu). */
              if (first_msdu) {
                if (!last_msdu) {
                  mpdu.active = true;
                  mpdu.hw_decrypted = meta.hw_decrypted;
                  mpdu.encrypt_type = meta.encrypt_type;
                  mpdu.peer_id = meta.peer_id;
                  mpdu.freq_mhz = meta.freq_mhz;
                  mpdu.rate_n_flags = meta.rate_n_flags;
                  mpdu.crypto_hdr = meta.crypto_hdr;
                } else {
                  mpdu.active = false;
                }
              } else if (mpdu.active) {
                if (!meta.freq_mhz) meta.freq_mhz = mpdu.freq_mhz;
                if (!meta.rate_n_flags) meta.rate_n_flags = mpdu.rate_n_flags;
                if (meta.peer_id == 0xFFFFu || meta.peer_id == 0u) meta.peer_id = mpdu.peer_id;
                if (mpdu.hw_decrypted && !meta.decrypt_err && !meta.hw_decrypted) {
                  meta.hw_decrypted = true;
                  meta.encrypt_type = mpdu.encrypt_type;
                  meta.crypto_hdr = mpdu.crypto_hdr;
                }
                if (last_msdu) mpdu.active = false;
              }
              ++_stats.reo_frames;
              RxFrame rf{rebuilt, meta.freq_mhz ? meta.freq_mhz : _cur_freq, 0, meta.decap,
                         RxFrameSource::ReoDst, meta.hw_decrypted, meta.encrypt_type,
                         meta.peer_id, meta.rate_n_flags, meta.crypto_hdr};
              account_frame(rf);
              if (log && _logged_reo_frames < 5u && rebuilt.size() >= 24u) {
                ++_logged_reo_frames;
                char rb[160];
                std::snprintf(rb, sizeof(rb),
                              "  reo-rx[r%u]: decap=%u dec=%d enc=%u len=%zu fc=0x%02X%02X a1=%02X:%02X:%02X:%02X:%02X:%02X",
                              rid, meta.decap, meta.hw_decrypted ? 1 : 0, meta.encrypt_type,
                              rebuilt.size(), rebuilt[1], rebuilt[0],
                              rebuilt[4], rebuilt[5], rebuilt[6], rebuilt[7], rebuilt[8], rebuilt[9]);
                log(rb);
              }
              if (on_frame) on_frame(rf);
            } else {
              if (last_msdu) mpdu.active = false;
              ++_stats.trunc_frames;
              if (log && _logged_reo_frames < 5u) {
                ++_logged_reo_frames;
                char rb[160];
                std::snprintf(rb, sizeof(rb),
                              "  reo-skip[r%u]: f=%d l=%d decap=%u mlen=%u l3pad=%u push=%u err=%u",
                              rid, first_msdu ? 1 : 0, last_msdu ? 1 : 0,
                              static_cast<unsigned>((get32(buf + 84u) >> 8) & 0x03u),
                              get32(buf + 80u) & 0x3FFFu, (get16(buf + 50u) & 0x0C00u) >> 10,
                              push_reason, err_code);
                log(rb);
              }
            }
          } else if (last_msdu) {
            mpdu.active = false;
          }
          put_lring_buf(_lring[0], buf_pa, cookie, kRbmSw1Bm);
          ++refilled;
          if ((refilled & 63u) == 0u) {
            ctx.dma.barrier();
            *wrp_slot(_lring[0].wrp_idx) = _lring[0].hp;
          }
        } else {
          ++_stats.bad_cookie;
        }
      }
      s->tp = (s->tp + s->entry_dw) % words;
    }
    if (refilled > 0u || returned > 0u) {
      ctx.dma.barrier();
      if (refilled > 0u) *wrp_slot(_lring[0].wrp_idx) = _lring[0].hp;
      if (returned > 0u && rel) {
        ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * rel->shadow, rel->hp);
      }
    }
    if (ring_proc > 0u) {
      processed += ring_proc;
      _reo_tp_pending[rid] += ring_proc;
    }
    if (_reo_tp_pending[rid] > 0u) {
      const uint32_t thresh = std::min<uint32_t>(64u, std::max<uint32_t>(1u, s->nent / 8u));
      const uint64_t now_f = ctx.bus.now_ms();
      if (_reo_tp_pending[rid] >= thresh || now_f > _reo_tp_flush_ms[rid]) {
        ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * s->shadow, s->tp);
        _reo_tp_pending[rid] = 0u;
        _reo_tp_flush_ms[rid] = now_f;
      }
    }
  }
  return processed;
}

void QcaMonSession::flush_rx_shadow(PostReadyContext &ctx) {
  const uint64_t now_f = ctx.bus.now_ms();
  for (uint32_t rid = 0u; rid < 9u; ++rid) {
    if (_reo_tp_pending[rid] == 0u) continue;
    DpRing *s = ctx.dp.find_ring(rid);
    if (s) {
      ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * s->shadow, s->tp);
    }
    _reo_tp_pending[rid] = 0u;
    _reo_tp_flush_ms[rid] = now_f;
  }
}

uint32_t QcaMonSession::poll_wbm_rxrel(PostReadyContext &ctx, const RxFrameFn &on_frame,
                                       const LogFn &log) {
  DpRing *s = ctx.dp.find_ring(131u);
  if (!s || s->entry_dw < 8u) return 0u;
  const uint32_t words = s->entry_dw * s->nent;
  const uint32_t hp = *ctx.dp.rdp_slot(s->ring_id) % words;
  uint32_t refilled = 0, processed = 0;
  std::vector<uint8_t> &rebuilt = _rebuilt_scratch;
  int budget = 128;
  while (s->tp != hp && budget-- > 0) {
    ++processed;
    const uint8_t *d = s->buf.cpu + static_cast<size_t>(s->tp) * 4u;
    ++_stats.wbm_rx_rel;
    bool cc = false, single_msdu = false, cont = false;
    uint32_t rel_src = 0, err_code = 0, cookie = 0;
    uint64_t pa = 0;
    if (parse_wbm_rxrel_entry(std::span<const uint8_t>(d, s->entry_dw * 4u), cc, rel_src, err_code,
                              cookie, pa, single_msdu, cont)) {
      ++_stats.wbm_rx_msdu;
      if (cc) ++_stats.wbm_rx_cc;
      uint32_t idx = _rx_nbufs;
      const uint32_t page = cookie >> 9;
      const uint32_t slot = cookie & 0x1FFu;
      if (page >= kRxSptFirstPage && page < kRxSptFirstPage + 8u) {
        const uint32_t cand = (page - kRxSptFirstPage) * kSptEntries + slot;
        if (cand < _rx_nbufs) idx = cand;
      }
      if (idx >= _rx_nbufs && !cc && pa >= _rx_data_buf.pa &&
          pa < _rx_data_buf.pa + static_cast<uint64_t>(_rx_nbufs) * kRxBufBytes &&
          ((pa - _rx_data_buf.pa) % kRxBufBytes) == 0u) {
        idx = static_cast<uint32_t>((pa - _rx_data_buf.pa) / kRxBufBytes);
        cookie = ((kRxSptFirstPage + idx / kSptEntries) << 9) | (idx % kSptEntries);
      }
      if (idx < _rx_nbufs) {
        const uint8_t *buf = _rx_data_buf.cpu + static_cast<size_t>(idx) * kRxBufBytes;
        const uint64_t buf_pa = _rx_data_buf.pa + static_cast<uint64_t>(idx) * kRxBufBytes;
        if (single_msdu) {
          RxDescMeta meta{};
          if (decode_rx_desc_frame_ex(std::span<const uint8_t>(buf, kRxBufBytes), true, rebuilt,
                                      meta)) {
            ++_stats.wbm_rx_decoded;
            RxFrame rf{rebuilt, meta.freq_mhz ? meta.freq_mhz : _cur_freq, 0, meta.decap,
                       RxFrameSource::WbmRel, meta.hw_decrypted, meta.encrypt_type,
                       meta.peer_id, meta.rate_n_flags, meta.crypto_hdr};
            account_frame(rf);
            if (log && _logged_wbm_frames < 5u && rebuilt.size() >= 24u) {
              ++_logged_wbm_frames;
              char wb[192];
              std::snprintf(wb, sizeof(wb),
                            "  wbm-rx src=%u err=%u cc=%d decap=%u dec=%d enc=%u len=%zu fc=0x%02X "
                            "a1=%02X:%02X:%02X:%02X:%02X:%02X a3=%02X:%02X:%02X:%02X:%02X:%02X",
                            rel_src, err_code, cc ? 1 : 0, meta.decap, meta.hw_decrypted ? 1 : 0,
                            meta.encrypt_type, rebuilt.size(), rebuilt[0],
                            rebuilt[4], rebuilt[5], rebuilt[6], rebuilt[7], rebuilt[8], rebuilt[9],
                            rebuilt[16], rebuilt[17], rebuilt[18], rebuilt[19], rebuilt[20],
                            rebuilt[21]);
              log(wb);
            }
            if (on_frame) on_frame(rf);
          } else {
            const uint8_t decap = meta.decap;
            if (decap == 2u || decap == 3u) ++_stats.wbm_rx_drop_decap;
            else ++_stats.wbm_rx_badhdr;
            if (log && _logged_wbm_frames < 5u) {
              ++_logged_wbm_frames;
              char wb[160];
              std::snprintf(wb, sizeof(wb),
                            "  wbm-skip src=%u err=%u cc=%d decap=%u mlen=%u",
                            rel_src, err_code, cc ? 1 : 0, decap, get32(buf + 80u) & 0x3FFFu);
              log(wb);
            }
          }
        } else {
          ++_stats.wbm_rx_multi;
        }
        put_lring_buf(_lring[0], buf_pa, cookie, kRbmSw1Bm);
        ++refilled;
      } else {
        ++_stats.bad_cookie;
      }
    }
    s->tp = (s->tp + s->entry_dw) % words;
  }
  if (refilled > 0u) {
    ctx.dma.barrier();
    *wrp_slot(_lring[0].wrp_idx) = _lring[0].hp;
  }
  if (processed > 0u) ctx.bus.write32(DpRuntime::kHalShadowBase + 4u * s->shadow, s->tp);
  return processed;
}

void QcaMonSession::account_frame(const RxFrame &f) {
  if (f.dot11.size() < 2u) return;
  const uint8_t type = (f.dot11[0] >> 2) & 0x03u;
  const uint8_t sub = f.dot11[0] & 0xF0u;
  if (type == 0u) {
    if (sub == 0x80u) {
      ++_stats.beacons;
      if (f.dot11.size() >= 22u && _seen_bssids.size() < 256u) {
        std::array<uint8_t, 6> bssid{};
        std::memcpy(bssid.data(), f.dot11.data() + 16u, 6u);
        if (std::find(_seen_bssids.begin(), _seen_bssids.end(), bssid) == _seen_bssids.end()) {
          _seen_bssids.push_back(bssid);
          _stats.unique_bssids = static_cast<uint32_t>(_seen_bssids.size());
        }
      }
    } else if (sub == 0x40u) {
      ++_stats.probe_req;
    } else if (sub == 0x50u) {
      ++_stats.probe_resp;
    } else if (sub == 0xD0u || sub == 0xE0u) {
      ++_stats.action;
      if (classify_awdl_frame(f.dot11) == AwdlFrameKind::ActionAwdl) ++_stats.awdl_action;
    } else {
      ++_stats.other_frames;
    }
  } else if (type == 1u) {
    ++_stats.ctrl_frames;
  } else if (type == 2u) {
    ++_stats.data_frames;
    if (classify_awdl_frame(f.dot11) == AwdlFrameKind::DataAwdl) ++_stats.awdl_data;
  } else {
    ++_stats.other_frames;
  }
}

uint32_t QcaMonSession::poll(PostReadyContext &ctx, const RxFrameFn &on_frame, const LogFn &log) {
  ctx.poll_ce([&](uint32_t id, std::span<const uint8_t> body) {
    handle_wmi_event(id, body, on_frame, log);
  });
  if (!_rx_ready) return 0u;
  uint32_t work = 0u;
  if (_mon_status_enabled) {
    for (size_t k = 4; k < 6; ++k) {
      LmacRing &r = _lring[k];
      const uint32_t words = r.entry_dw * r.nent;
      const uint32_t tp = *ctx.dp.rdp_slot(r.ring_id) % words;
      const uint32_t want = (tp + words - r.entry_dw) % words;
      if (tp != r.tp) {
        const uint32_t n = ((tp + words - r.tp) % words) / r.entry_dw;
        _stats.mon_status_used += n;
        work += n;
        r.tp = tp;
      }
      if (want != r.hp) {
        r.hp = want;
        ctx.dma.barrier();
        *wrp_slot(r.wrp_idx) = r.hp;
      }
    }
  }
  work += poll_rxdma_err(ctx, on_frame, log);
  work += poll_reo_dst(ctx, on_frame, log);
  work += poll_wbm_rxrel(ctx, on_frame, log);
  return work;
}

bool QcaMonSession::set_hw_mode(PostReadyContext &ctx, uint32_t hw_mode_id, const LogFn &log) {
  uint8_t b[16] = {};
  uint8_t *p = b;
  put32(p, (kWmiTagHwModeCmd << 16) | 12u);
  put32(p, 0u);         /* WMI_PDEV_ID_SOC */
  put32(p, hw_mode_id);
  put32(p, 0u);
  _hw_mode_resp = false;
  _hw_mode_status = 0xFFFFFFFFu;
  _hw_mode_configured = 0xFFFFFFFFu;
  if (log) {
    char mb[112];
    std::snprintf(mb, sizeof(mb), "radio: mon: requesting PDEV_SET_HW_MODE id=0x%X", hw_mode_id);
    log(mb);
  }
  if (!ctx.send_wmi(kWmiCmdPdevSetHwMode, b, static_cast<size_t>(p - b), "PDEV_SET_HW_MODE")) {
    return false;
  }
  poll_until(ctx, _hw_mode_resp, 2000u, {}, log);
  return _hw_mode_resp && _hw_mode_status == 0u;
}

bool QcaMonSession::setup_vdev(PostReadyContext &ctx, uint16_t channel, MonVdevType vdev_type,
                               const std::array<uint8_t, 6> &vdev_mac,
                               const std::array<uint8_t, 6> &bssid, bool send_hw_mode_dbs,
                               bool enable_promisc, bool enable_mnt_filter, bool send_vif_offload,
                               bool send_bcn_tmpl, std::string &error, const LogFn &log,
                               uint32_t tx_encap_type, bool use_vht80, bool set_ba_mode,
                               bool set_wmm_aggr, bool enable_tdls,
                               uint32_t sta_beacon_interval_tu) {
  const uint16_t freq = channel_to_freq_mhz(channel);
  if (freq == 0u) {
    error = "unsupported Wi-Fi channel " + std::to_string(channel);
    return false;
  }
  _vdev_type = vdev_type;
  _vdev_mac = vdev_mac;
  _bssid = bssid;
  _send_bcn_tmpl = send_bcn_tmpl;
  _use_vht80 = use_vht80;
  _set_ba_mode = set_ba_mode;
  _set_wmm_aggr = set_wmm_aggr;
  _enable_tdls = enable_tdls;
  _sta_bcn_tu = sta_beacon_interval_tu ? sta_beacon_interval_tu : 100u;
  _vdev_suspended = false;
  _vdev_fault = false;
  _vdev_fault_reason.clear();
  _logged_wmi_evs = 0u;

  if (send_hw_mode_dbs) {
    uint32_t picked_cfg = 1u;
    const uint32_t hw_mode_id =
        pick_dual_mac_hw_mode(ctx.hw_modes, &picked_cfg, ctx.mac_phys, false);
    if (log) {
      char mb[112];
      std::snprintf(mb, sizeof(mb),
                    "radio: mon: initial dual-MAC mode id=0x%X cfg=%u (sbs_cutoff=%uMHz)",
                    hw_mode_id, picked_cfg, ctx.sbs_lower_band_end_freq);
      log(mb);
    }
    if (!set_hw_mode(ctx, hw_mode_id, log) && !_hw_mode_resp) {
      error = "PDEV_SET_HW_MODE send failed" + ctx.diag_suffix();
      return false;
    }
  }

  if (!send_scan_chan_list(ctx, log)) {
    error = "SCAN_CHAN_LIST failed" + ctx.diag_suffix();
    return false;
  }

  uint8_t vbuf[160] = {};
  const uint32_t tx_c = ctx.wmi.caps.tx_chain_mask ? ctx.wmi.caps.tx_chain_mask : 3u;
  const uint32_t rx_c = ctx.wmi.caps.rx_chain_mask ? ctx.wmi.caps.rx_chain_mask : 3u;
  const uint32_t vlen =
      build_wmi_vdev_create(vbuf, sizeof(vbuf), 0u, vdev_type, vdev_mac, 0u, tx_c, rx_c);
  if (vlen == 0u || !ctx.send_wmi(kWmiCmdVdevCreate, vbuf, vlen, "VDEV_CREATE")) {
    error = "VDEV_CREATE failed" + ctx.diag_suffix();
    return false;
  }
  _vdev_created = true;

  if (send_vif_offload) {
    /* Match qwz_mac_op_update_vif_offload: TX_ENCAP_TYPE(0x30) / RX_DECAP_TYPE(0x5B). */
    for (uint32_t pid : {0x30u, 0x5Bu}) {
      uint8_t obuf[16] = {};
      uint8_t *p = obuf;
      put32(p, (kWmiTagVdevSetParam << 16) | 12u);
      put32(p, 0u);
      put32(p, pid);
      put32(p, pid == 0x30u ? tx_encap_type : 1u);
      ctx.send_wmi(kWmiCmdVdevSetParam, obuf, 16u, "VDEV_SET_PARAM(encap/decap)");
    }
  }

  /* VDEV_SET_PARAM(NSS = 2) matching qwz_mon_vdev_create. */
  {
    uint8_t pbuf[16] = {};
    uint8_t *p = pbuf;
    put32(p, (kWmiTagVdevSetParam << 16) | 12u);
    put32(p, 0u);
    put32(p, 0x22u); /* WMI_VDEV_PARAM_NSS */
    put32(p, 2u);
    ctx.send_wmi(kWmiCmdVdevSetParam, pbuf, 16u, "VDEV_SET_PARAM(NSS)");
  }

  /* Disable STA powersave before VDEV_START (matching qwz.c:29476). */
  if (vdev_type == MonVdevType::Sta) {
    uint8_t ps[12] = {};
    uint8_t *p = ps;
    put32(p, (kWmiTagStaPowersaveMode << 16) | 8u);
    put32(p, 0u); /* vdev_id */
    put32(p, 0u); /* WMI_STA_PS_MODE_DISABLED */
    if (ctx.send_wmi(kWmiCmdStaPowersaveMode, ps, 12u, "STA_POWERSAVE_MODE(DISABLED)")) {
      emit(log, "radio: mon: WMI_STA_POWERSAVE_MODE(DISABLED) sent");
    }
  }

  /* AP uses self-peer (vdev_mac); STA/IBSS/NDI create BSS/self peer with bssid. */
  if (vdev_type == MonVdevType::Ap || vdev_type == MonVdevType::Sta ||
      vdev_type == MonVdevType::Ibss || vdev_type == MonVdevType::Ndi) {
    _self_peer_mac = (vdev_type == MonVdevType::Ap) ? vdev_mac : bssid;
    uint8_t peer[32] = {};
    uint8_t *p = peer;
    put32(p, (kWmiTagPeerCreate << 16) | (20u - 4u));
    put32(p, 0u); /* vdev_id */
    for (uint8_t b : _self_peer_mac) put8(p, b);
    put16(p, 0u);
    put32(p, 0u); /* WMI_PEER_TYPE_DEFAULT */
    put32(p, (kWmiTagArrayStruct << 16) | 8u);
    put32(p, (kWmiTagMloPeerCreateParams << 16) | 4u);
    put32(p, 0u); /* not MLO */
    if (ctx.send_wmi(kWmiCmdPeerCreate, peer, static_cast<size_t>(p - peer),
                     "PEER_CREATE(self)")) {
      _self_peer_created = true;
      emit(log, std::string("radio: mon: PEER_CREATE(self) sent for vdev_type=") +
                    std::to_string(static_cast<unsigned>(vdev_type)));
    }
  }

  const bool vht80 = _use_vht80 && freq >= 5000u;
  const uint16_t cf1 = (freq >= 5000u && vht80) ? vht80_center_freq_mhz(freq) : 0u;
  const uint32_t phy_mode = (freq < 3000u) ? kPhyMode11ngHt20
                                           : (cf1 != 0u ? kPhyMode11acVht80 : kPhyMode11naHt20);
  const uint32_t slen =
      build_wmi_vdev_start(vbuf, sizeof(vbuf), 0u, freq, phy_mode, vdev_type == MonVdevType::Ap,
                           2u, 2u, cf1, vdev_type == MonVdevType::Ibss);
  _vdev_start_resp = false;
  _vdev_start_status = 0xFFFFFFFFu;
  if (slen == 0u || !ctx.send_wmi(kWmiCmdVdevStart, vbuf, slen, "VDEV_START")) {
    error = "VDEV_START send failed" + ctx.diag_suffix();
    return false;
  }
  poll_until(ctx, _vdev_start_resp, 3000u, {}, log);
  if (!_vdev_start_resp || _vdev_start_status != 0u) {
    error = "VDEV_START failed (resp=" + std::to_string(_vdev_start_resp ? 1 : 0) +
            " status=" + std::to_string(_vdev_start_status) + ")" + ctx.diag_suffix();
    return false;
  }
  _vdev_started = true;
  _cur_freq = freq;

  if (vdev_type == MonVdevType::Ap && send_bcn_tmpl) {
    uint8_t bbuf[200] = {};
    const uint32_t blen = build_wmi_bcn_tmpl(bbuf, sizeof(bbuf), 0u, channel, vdev_mac, bssid);
    if (blen > 0u && ctx.send_wmi(kWmiCmdBcnTmpl, bbuf, blen, "BCN_TMPL")) {
      emit(log, "radio: mon: BCN_TMPL sent (" + std::to_string(blen) + " B)");
    }
  }

  /* STA vdev requires PEER_ASSOC on its BSS peer before VDEV_UP(aid=1). */
  if (vdev_type == MonVdevType::Sta && _self_peer_created) {
    uint8_t abuf[320] = {};
    const uint32_t alen = build_wmi_peer_assoc_ht20(abuf, sizeof(abuf), 0u, bssid,
                                                    freq >= 3000u, 1u, true, vht80);
    _bss_assoc_conf = false;
    if (alen > 0u && ctx.send_wmi(kWmiCmdPeerAssoc, abuf, alen, "PEER_ASSOC(sta-bss)")) {
      poll_until(ctx, _bss_assoc_conf, 1500u, {}, log);
      emit(log, std::string("radio: mon: STA BSS PEER_ASSOC ") +
                    (_bss_assoc_conf ? "confirmed" : "sent (no conf)"));
    }
  }

  uint8_t ubuf[40] = {};
  const uint32_t ulen = build_wmi_vdev_up(ubuf, 0u, vdev_type == MonVdevType::Sta ? 1u : 0u, bssid);
  if (!ctx.send_wmi(kWmiCmdVdevUp, ubuf, ulen, "VDEV_UP")) {
    error = "VDEV_UP send failed" + ctx.diag_suffix();
    return false;
  }
  _vdev_up = true;

  /* Post-VDEV_UP configuration matching ath12k_mac.c:1884/5057 & qca_wmi_tlv.c:5560/8227. */
  {
    const uint64_t t_up = ctx.bus.now_ms();
    while (ctx.bus.now_ms() - t_up < 50u && !ctx.is_fw_crashed()) {
      poll(ctx, {}, log);
      ctx.bus.sleep_ms(2u);
    }
    if (ctx.is_fw_crashed()) {
      error = "firmware crashed immediately after VDEV_UP" + ctx.diag_suffix();
      return false;
    }
  }
  if (_self_peer_created && (vdev_type == MonVdevType::Sta ||
                             (vdev_type == MonVdevType::Ap && set_wmm_aggr))) {
    uint8_t apbuf[24] = {};
    uint8_t *p = apbuf;
    put32(p, (kWmiTagPeerSetParam << 16) | 20u);
    put32(p, 0u);
    for (uint8_t b : _self_peer_mac) put8(p, b);
    put16(p, 0u);
    put32(p, kWmiPeerParamAuthorize);
    put32(p, vdev_type == MonVdevType::Sta ? 1u : kWmiPeerAuthorizeModeOpen);
    if (ctx.send_wmi(kWmiCmdPeerSetParam, apbuf, 24u, "PEER_AUTHORIZE(self)")) {
      emit(log, std::string("radio: mon: PEER_AUTHORIZE(self, ") +
                    (vdev_type == MonVdevType::Sta ? "1" : "OPEN=2") + ") sent");
    }
  }
  if (vdev_type == MonVdevType::Sta) {
    /* Re-disable STA powersave after VDEV_UP (matching ath12k_mac_bss_info_changed on assoc). */
    uint8_t ps[12] = {};
    uint8_t *p = ps;
    put32(p, (kWmiTagStaPowersaveMode << 16) | 8u);
    put32(p, 0u); /* vdev_id */
    put32(p, 0u); /* WMI_STA_PS_MODE_DISABLED */
    if (ctx.send_wmi(kWmiCmdStaPowersaveMode, ps, 12u, "STA_POWERSAVE_MODE(post-UP)")) {
      emit(log, "radio: mon: post-UP WMI_STA_POWERSAVE_MODE(DISABLED) sent");
    }
  }
  if (vdev_type == MonVdevType::Sta && enable_tdls) {
    /* Suppress STA BEACON_MISS & FW roam/power-collapse on non-beaconing AWDL BSSID.
     * Keep BMISS counts at the valid 8-bit max (255) and stretch BEACON_INTERVAL to
     * 30000 TU (~30.7 s) so (255+255) missed beacons takes >4 hours instead of 52 s. */
    auto send_vdev_param = [&](uint32_t pid, uint32_t val, const char *name) {
      uint8_t bbuf[16] = {};
      uint8_t *bp = bbuf;
      put32(bp, (kWmiTagVdevSetParam << 16) | 12u);
      put32(bp, 0u);
      put32(bp, pid);
      put32(bp, val);
      ctx.send_wmi(kWmiCmdVdevSetParam, bbuf, 16u, name);
    };
    const uint32_t bcn_int = sta_beacon_interval_tu ? sta_beacon_interval_tu : 100u;
    send_vdev_param(kWmiVdevParamBeaconInterval, bcn_int, "VDEV_SET_PARAM(BEACON_INTERVAL)");
    send_vdev_param(kWmiVdevParamEarlyRxAdjustEnable, 0u, "VDEV_SET_PARAM(EARLY_RX_ADJUST=0)");
    send_vdev_param(kWmiVdevParamStaQuickKickout, 0u, "VDEV_SET_PARAM(STA_QUICKKICKOUT=0)");
    send_vdev_param(kWmiVdevParamRoamFwOffload, 0u, "VDEV_SET_PARAM(ROAM_FW_OFFLOAD=0)");
    send_vdev_param(kWmiVdevParamIsPowerCollapseAllowed, 0u, "VDEV_SET_PARAM(POWER_COLLAPSE=0)");
    send_vdev_param(kWmiVdevParamIsAwakeOnTxrxEnabled, 1u, "VDEV_SET_PARAM(AWAKE_ON_TXRX=1)");
    for (uint32_t bpid : {kWmiVdevParamBmissCountMax, kWmiVdevParamBmissFirstBcnt,
                          kWmiVdevParamBmissFinalBcnt}) {
      send_vdev_param(bpid, 255u, "VDEV_SET_PARAM(BMISS=255)");
    }
    emit(log, "radio: mon: STA BCN_INT=" + std::to_string(bcn_int) +
                  " EARLY_RX=0 ROAM_OFFLOAD=0 POWER_COLLAPSE=0 BMISS=255 sent");

    uint8_t tbuf[68] = {};
    const uint32_t tlen = build_wmi_tdls_set_state(tbuf, 0u, 1u /* WMI_TDLS_ENABLE_PASSIVE */);
    if (ctx.send_wmi(kWmiCmdTdlsSetState, tbuf, tlen, "TDLS_SET_STATE(PASSIVE)")) {
      emit(log, "radio: mon: WMI_TDLS_SET_STATE(PASSIVE=1) sent");
    }
  }

  /* Match ath12k mac.c:9963: enable dynamic per-PPDU bandwidth fallback (160/80->40->20 MHz)
   * so busy secondary channels do not stall wide-channel TXOPs. */
  {
    uint8_t dbw[16] = {};
    build_wmi_pdev_set_param(dbw, 0u, kWmiPdevParamDynamicBw, 1u);
    ctx.send_wmi(kWmiCmdPdevSetParam, dbw, 16u, "PDEV_SET_PARAM(DYNAMIC_BW=1)");
  }

  if (set_ba_mode || set_wmm_aggr) {
    uint8_t pbuf[16] = {};
    uint8_t *p = pbuf;
    put32(p, (kWmiTagVdevSetParam << 16) | 12u);
    put32(p, 0u);
    put32(p, kWmiVdevParamBaMode);
    put32(p, 3u); /* WMI_BA_MODE_BUFFER_SIZE_256 */
    if (ctx.send_wmi(kWmiCmdVdevSetParam, pbuf, 16u, "VDEV_SET_PARAM(BA_MODE=256)")) {
      emit(log, "radio: mon: post-UP VDEV_PARAM_BA_MODE=3 (256) sent");
    }
  }

  if (set_wmm_aggr) {
    uint8_t wmm[124] = {};
    const uint32_t wlen = build_wmi_vdev_set_wmm_params(wmm, 0u);
    const bool w_ok = ctx.send_wmi(kWmiCmdVdevSetWmmParams, wmm, wlen, "VDEV_SET_WMM_PARAMS");
    uint8_t abuf[16] = {};
    uint8_t *ap = abuf;
    put32(ap, (kWmiTagVdevSetParam << 16) | 12u);
    put32(ap, 0u);
    put32(ap, kWmiVdevParamAmpduPerAc);
    put32(ap, 0xFu); /* enable A-MPDU on all 4 ACs (VO/VI/BE/BK) */
    const bool a_ok = ctx.send_wmi(kWmiCmdVdevSetParam, abuf, 16u, "VDEV_SET_PARAM(AMPDU_PER_AC)");
    uint8_t cbuf[20] = {};
    const uint32_t clen = build_wmi_vdev_set_custom_aggr_size(cbuf, 0u, 64u, 64u, 0u);
    const bool c_ok =
        ctx.send_wmi(kWmiCmdVdevSetCustomAggrSize, cbuf, clen, "VDEV_SET_CUSTOM_AGGR_SIZE");
    if (log) {
      char wb[128];
      std::snprintf(wb, sizeof(wb),
                    "radio: mon: WMM=%d AMPDU_PER_AC(0xF)=%d CUSTOM_AGGR(64/64)=%d",
                    w_ok ? 1 : 0, a_ok ? 1 : 0, c_ok ? 1 : 0);
      log(wb);
    }
  }

  if (enable_mnt_filter) {
    uint8_t mbuf[16] = {};
    uint8_t *p = mbuf;
    put32(p, (kWmiTagMntFilterCmd << 16) | 12u);
    put32(p, 0u); /* vdev_id */
    put32(p, 1u); /* set */
    put32(p, 3u); /* all frame types */
    ctx.send_wmi(kWmiCmdMntFilter, mbuf, 16u, "MNT_FILTER(all)");
  }
  if (enable_promisc) {
    uint8_t pbuf[12] = {};
    uint8_t *p = pbuf;
    put32(p, (kWmiTagPdevSetPromiscCmd << 16) | 8u);
    put32(p, 0u); /* pdev_id */
    put32(p, 1u); /* enable */
    ctx.send_wmi(kWmiCmdPdevSetPromisc, pbuf, 12u, "SET_RX_FILTER_PROMISCUOUS(1)");
  }

  if (log) {
    char msg[160];
    std::snprintf(msg, sizeof(msg),
                  "radio: checkpoint 13 (vdev_up): type=%u ch=%u (%u MHz cf1=%u mode=%u) "
                  "mac=%02X:%02X:%02X:%02X:%02X:%02X bssid=%02X:%02X:%02X:%02X:%02X:%02X",
                  static_cast<unsigned>(vdev_type), channel, freq, cf1 ? cf1 : freq, phy_mode,
                  vdev_mac[0], vdev_mac[1], vdev_mac[2], vdev_mac[3], vdev_mac[4], vdev_mac[5],
                  bssid[0], bssid[1], bssid[2], bssid[3], bssid[4], bssid[5]);
    log(msg);
  }
  return true;
}

bool QcaMonSession::change_channel(PostReadyContext &ctx, uint16_t channel, std::string &error,
                                   const LogFn &log) {
  if (!_vdev_started) {
    error = "vdev not started";
    return false;
  }
  const uint16_t freq = channel_to_freq_mhz(channel);
  if (freq == 0u) {
    error = "unsupported Wi-Fi channel " + std::to_string(channel);
    return false;
  }
  if (freq == _cur_freq) return true; /* skip no-op restart */
  uint8_t vbuf[160] = {};
  const bool vht80 = _use_vht80 && freq >= 5000u;
  const uint16_t cf1 = (freq >= 5000u && vht80) ? vht80_center_freq_mhz(freq) : 0u;
  const uint32_t phy_mode = (freq < 3000u) ? kPhyMode11ngHt20
                                           : (cf1 != 0u ? kPhyMode11acVht80 : kPhyMode11naHt20);
  const uint32_t slen = build_wmi_vdev_start(vbuf, sizeof(vbuf), 0u, freq, phy_mode,
                                             _vdev_type == MonVdevType::Ap, 2u, 2u, cf1,
                                             _vdev_type == MonVdevType::Ibss);
  _vdev_start_resp = false;
  _vdev_start_status = 0xFFFFFFFFu;
  if (!ctx.send_wmi(kWmiCmdVdevRestart, vbuf, slen, "VDEV_RESTART")) {
    error = "VDEV_RESTART send failed" + ctx.diag_suffix();
    return false;
  }
  poll_until(ctx, _vdev_start_resp, 2000u, {}, log);
  if (!_vdev_start_resp || _vdev_start_status != 0u) {
    error = "VDEV_RESTART failed (status=" + std::to_string(_vdev_start_status) + ")";
    return false;
  }
  _cur_freq = freq;
  if (_vdev_type == MonVdevType::Ap && _send_bcn_tmpl) {
    uint8_t bbuf[200] = {};
    const uint32_t blen = build_wmi_bcn_tmpl(bbuf, sizeof(bbuf), 0u, channel, _vdev_mac, _bssid);
    if (blen > 0u) ctx.send_wmi(kWmiCmdBcnTmpl, bbuf, blen, "BCN_TMPL(ch)");
  }
  /* Match qwz_mon_vdev_start: follow VDEV_RESTART with VDEV_UP so RX/TX resume. */
  uint8_t ubuf[40] = {};
  const uint32_t ulen =
      build_wmi_vdev_up(ubuf, 0u, _vdev_type == MonVdevType::Sta ? 1u : 0u, _bssid);
  if (!ctx.send_wmi(kWmiCmdVdevUp, ubuf, ulen, "VDEV_UP(ch)")) {
    error = "VDEV_UP after restart failed" + ctx.diag_suffix();
    return false;
  }
  if (_vdev_type == MonVdevType::Sta) {
    uint8_t ps[12] = {};
    uint8_t *p = ps;
    put32(p, (kWmiTagStaPowersaveMode << 16) | 8u);
    put32(p, 0u);
    put32(p, 0u); /* WMI_STA_PS_MODE_DISABLED */
    ctx.send_wmi(kWmiCmdStaPowersaveMode, ps, 12u, "STA_POWERSAVE_MODE(ch)");
  }
  if (_mgmt_rate_mbps != 0u) set_mgmt_rate(ctx, _mgmt_rate_mbps, log);
  return true;
}

bool QcaMonSession::suspend_vdev(PostReadyContext &ctx, const RxFrameFn &on_frame,
                                 const LogFn &log) {
  if (_vdev_suspended) return true;
  if (_vdev_type != MonVdevType::Sta || !_vdev_up || !_vdev_started || _mgmt_inflight > 0u) {
    return false;
  }
  uint8_t db[8] = {};
  uint8_t *dp = db;
  put32(dp, (0x5Eu << 16) | 4u); /* WMI_TAG_VDEV_DOWN_CMD */
  put32(dp, 0u);
  if (!ctx.send_wmi(kWmiCmdVdevDown, db, 8u, "VDEV_DOWN(mcc-suspend)")) {
    return false;
  }
  _vdev_up = false;

  uint8_t sb[8] = {};
  uint8_t *sp = sb;
  put32(sp, (0x5Du << 16) | 4u); /* WMI_TAG_VDEV_STOP_CMD */
  put32(sp, 0u);
  _vdev_stopped = false;
  if (!ctx.send_wmi(kWmiCmdVdevStop, sb, 8u, "VDEV_STOP(mcc-suspend)")) {
    return false;
  }
  poll_until(ctx, _vdev_stopped, 1000u, on_frame, log);
  if (!_vdev_stopped || ctx.is_fw_crashed()) {
    return false;
  }
  _vdev_started = false;
  _vdev_suspended = true;
  emit(log, "radio: mon: vdev=0 suspended (pure STA burst mode)");
  return true;
}

bool QcaMonSession::resume_vdev(PostReadyContext &ctx, const RxFrameFn &on_frame,
                                const LogFn &log) {
  if (!_vdev_suspended) return true;
  if (!_vdev_created || _cur_freq == 0u || ctx.is_fw_crashed()) return false;
  const bool vht80 = _use_vht80 && _cur_freq >= 5000u;
  const uint16_t cf1 = (_cur_freq >= 5000u && vht80) ? vht80_center_freq_mhz(_cur_freq) : 0u;
  const uint32_t phy_mode = (_cur_freq < 3000u)
                                ? kPhyMode11ngHt20
                                : (cf1 != 0u ? kPhyMode11acVht80 : kPhyMode11naHt20);
  uint8_t vbuf[160] = {};
  const uint32_t slen =
      build_wmi_vdev_start(vbuf, sizeof(vbuf), 0u, _cur_freq, phy_mode, false, 2u, 2u, cf1, false);
  _vdev_start_resp = false;
  _vdev_start_status = 0xFFFFFFFFu;
  if (slen == 0u || !ctx.send_wmi(kWmiCmdVdevStart, vbuf, slen, "VDEV_START(mcc-resume)")) {
    return false;
  }
  poll_until(ctx, _vdev_start_resp, 2000u, on_frame, log);
  if (!_vdev_start_resp || _vdev_start_status != 0u || ctx.is_fw_crashed()) {
    return false;
  }
  _vdev_started = true;

  if (_self_peer_created) {
    uint8_t abuf[320] = {};
    const uint32_t alen = build_wmi_peer_assoc_ht20(abuf, sizeof(abuf), 0u, _bssid,
                                                    _cur_freq >= 3000u, 1u, true, vht80);
    _bss_assoc_conf = false;
    if (alen > 0u && ctx.send_wmi(kWmiCmdPeerAssoc, abuf, alen, "PEER_ASSOC(mcc-resume)")) {
      poll_until(ctx, _bss_assoc_conf, 1000u, on_frame, log);
    }
  }

  uint8_t ubuf[40] = {};
  const uint32_t ulen = build_wmi_vdev_up(ubuf, 0u, 1u, _bssid);
  if (!ctx.send_wmi(kWmiCmdVdevUp, ubuf, ulen, "VDEV_UP(mcc-resume)")) {
    return false;
  }
  _vdev_up = true;

  auto pace_wmi_credits = [&]() {
    const uint64_t t0 = ctx.bus.now_ms();
    while (ctx.wmi_credits && ctx.wmi_credits() == 0u && !ctx.is_fw_crashed() &&
           ctx.bus.now_ms() - t0 < 500u) {
      poll(ctx, on_frame, log);
      ctx.bus.sleep_ms(1u);
    }
  };
  auto send_vdev_param = [&](uint32_t pid, uint32_t val, const char *name) {
    pace_wmi_credits();
    uint8_t bbuf[16] = {};
    uint8_t *bp = bbuf;
    put32(bp, (kWmiTagVdevSetParam << 16) | 12u);
    put32(bp, 0u);
    put32(bp, pid);
    put32(bp, val);
    ctx.send_wmi(kWmiCmdVdevSetParam, bbuf, 16u, name);
  };

  if (_self_peer_created) {
    pace_wmi_credits();
    uint8_t apbuf[24] = {};
    uint8_t *p = apbuf;
    put32(p, (kWmiTagPeerSetParam << 16) | 20u);
    put32(p, 0u);
    for (uint8_t b : _self_peer_mac) put8(p, b);
    put16(p, 0u);
    put32(p, kWmiPeerParamAuthorize);
    put32(p, 1u);
    ctx.send_wmi(kWmiCmdPeerSetParam, apbuf, 24u, "PEER_AUTHORIZE(mcc-resume)");
  }
  {
    pace_wmi_credits();
    uint8_t ps[12] = {};
    uint8_t *p = ps;
    put32(p, (kWmiTagStaPowersaveMode << 16) | 8u);
    put32(p, 0u);
    put32(p, 0u); /* WMI_STA_PS_MODE_DISABLED */
    ctx.send_wmi(kWmiCmdStaPowersaveMode, ps, 12u, "STA_POWERSAVE_MODE(mcc-resume)");
  }
  send_vdev_param(kWmiVdevParamBeaconInterval, _sta_bcn_tu, "VDEV_SET_PARAM(mcc-resume BCN_INT)");
  if (_enable_tdls) {
    send_vdev_param(kWmiVdevParamEarlyRxAdjustEnable, 0u, "VDEV_SET_PARAM(mcc-resume EARLY_RX=0)");
    send_vdev_param(kWmiVdevParamStaQuickKickout, 0u, "VDEV_SET_PARAM(mcc-resume QUICKKICKOUT=0)");
    send_vdev_param(kWmiVdevParamRoamFwOffload, 0u, "VDEV_SET_PARAM(mcc-resume ROAM_OFFLOAD=0)");
    send_vdev_param(kWmiVdevParamIsPowerCollapseAllowed, 0u,
                    "VDEV_SET_PARAM(mcc-resume POWER_COLLAPSE=0)");
    send_vdev_param(kWmiVdevParamIsAwakeOnTxrxEnabled, 1u,
                    "VDEV_SET_PARAM(mcc-resume AWAKE_ON_TXRX=1)");
    for (uint32_t bpid : {kWmiVdevParamBmissCountMax, kWmiVdevParamBmissFirstBcnt,
                          kWmiVdevParamBmissFinalBcnt}) {
      send_vdev_param(bpid, 255u, "VDEV_SET_PARAM(mcc-resume BMISS=255)");
    }
    pace_wmi_credits();
    uint8_t tbuf[68] = {};
    const uint32_t tlen = build_wmi_tdls_set_state(tbuf, 0u, 1u /* PASSIVE */);
    ctx.send_wmi(kWmiCmdTdlsSetState, tbuf, tlen, "TDLS_SET_STATE(mcc-resume)");
  }
  {
    pace_wmi_credits();
    uint8_t dbw[16] = {};
    build_wmi_pdev_set_param(dbw, 0u, kWmiPdevParamDynamicBw, 1u);
    ctx.send_wmi(kWmiCmdPdevSetParam, dbw, 16u, "PDEV_SET_PARAM(mcc-resume DYNAMIC_BW=1)");
  }
  if (_set_ba_mode || _set_wmm_aggr) {
    send_vdev_param(kWmiVdevParamBaMode, 3u /* 256 */, "VDEV_SET_PARAM(mcc-resume BA_MODE=256)");
  }
  if (_set_wmm_aggr) {
    pace_wmi_credits();
    uint8_t wmm[124] = {};
    const uint32_t wlen = build_wmi_vdev_set_wmm_params(wmm, 0u);
    ctx.send_wmi(kWmiCmdVdevSetWmmParams, wmm, wlen, "VDEV_SET_WMM_PARAMS(mcc-resume)");
    send_vdev_param(kWmiVdevParamAmpduPerAc, 0xFu, "VDEV_SET_PARAM(mcc-resume AMPDU_PER_AC)");
    pace_wmi_credits();
    uint8_t cbuf[20] = {};
    const uint32_t clen = build_wmi_vdev_set_custom_aggr_size(cbuf, 0u, 64u, 64u, 0u);
    ctx.send_wmi(kWmiCmdVdevSetCustomAggrSize, cbuf, clen,
                 "VDEV_SET_CUSTOM_AGGR_SIZE(mcc-resume)");
  }
  if (_mgmt_rate_mbps != 0u) {
    pace_wmi_credits();
    set_mgmt_rate(ctx, _mgmt_rate_mbps, log);
  }
  _vdev_suspended = false;
  emit(log, "radio: mon: vdev=0 resumed (MCC restored)");
  return true;
}

bool QcaMonSession::set_mgmt_rate(PostReadyContext &ctx, uint32_t mbps, const LogFn &log) {
  if (!_vdev_up) return false;
  const uint32_t code = ofdm_rate_code(mbps);
  if (code == 0u) {
    if (log) log("radio: mon: MGMT_RATE unsupported value " + std::to_string(mbps));
    return false;
  }
  uint8_t pbuf[16] = {};
  uint8_t *p = pbuf;
  put32(p, (kWmiTagVdevSetParam << 16) | 12u);
  put32(p, 0u);    /* vdev_id */
  put32(p, 0x19u); /* WMI_VDEV_PARAM_MGMT_RATE (qwzreg.h:1093) */
  put32(p, code);
  const bool ok = ctx.send_wmi(kWmiCmdVdevSetParam, pbuf, sizeof(pbuf), "VDEV_SET_PARAM(MGMT_RATE)");
  if (ok) _mgmt_rate_mbps = mbps;
  if (log) {
    char rb[112];
    std::snprintf(rb, sizeof(rb), "radio: mon: MGMT_RATE=%uM code=0x%08X %s", mbps, code,
                  ok ? "ok" : "FAILED");
    log(rb);
  }
  return ok;
}

uint32_t QcaMonSession::oldest_mgmt_inflight_age_ms(uint64_t now_ms) const {
  if (_mgmt_inflight == 0u) return 0u;
  uint32_t oldest = 0u;
  for (uint32_t i = 0u; i < kMgmtSlots; ++i) {
    if (_mgmt_slot_busy[i] && now_ms >= _mgmt_slot_ts[i]) {
      const uint32_t age = static_cast<uint32_t>(now_ms - _mgmt_slot_ts[i]);
      if (age > oldest) oldest = age;
    }
  }
  return oldest;
}

MgmtTxResult QcaMonSession::submit_mgmt_tx_vdev_ex(PostReadyContext &ctx, uint32_t vdev_id,
                                                   std::span<const uint8_t> frame,
                                                   uint32_t freq_mhz, std::string &error,
                                                   const TxSendParams *tx_params,
                                                   uint32_t *desc_id_out) {
  if (!_mgmt_tx_buf || frame.empty() || frame.size() > kMgmtSlotBytes) {
    error = "invalid MGMT TX buffer/length";
    return MgmtTxResult::Reject;
  }
  /* Scan for a genuinely free DMA slot; NEVER forcibly overwrite an unconfirmed slot on
   * timeout, because WCN7850 firmware does not bound DMA read completion to 500 ms. */
  uint32_t slot = _mgmt_cur % kMgmtSlots;
  uint32_t scanned = 0u;
  while (scanned < kMgmtSlots && _mgmt_slot_busy[slot]) {
    slot = (slot + 1u) % kMgmtSlots;
    ++scanned;
  }
  if (scanned >= kMgmtSlots) {
    error = "MGMT TX ring full";
    return MgmtTxResult::Busy;
  }
  /* WCN7850 FW echoes a 16-bit desc_id in WMI_MGMT_TX_COMPLETION; stay in 1..65535 with
   * (desc_id % kMgmtSlots) == slot so completion lookup stays O(1). */
  uint16_t seq = _mgmt_slot_seq[slot];
  uint32_t cur_id = static_cast<uint32_t>(seq) * kMgmtSlots + slot;
  if (cur_id == 0u || cur_id > 0xFFFFu) {
    seq = (slot == 0u) ? 1u : 0u;
    cur_id = static_cast<uint32_t>(seq) * kMgmtSlots + slot;
  }

  uint8_t *va = _mgmt_tx_buf.cpu + static_cast<size_t>(slot) * kMgmtSlotBytes;
  const uint64_t pa = _mgmt_tx_buf.pa + static_cast<uint64_t>(slot) * kMgmtSlotBytes;
  std::memcpy(va, frame.data(), frame.size());
  ctx.dma.barrier();

  uint8_t cmd[144] = {};
  const uint32_t clen =
      build_wmi_mgmt_tx(cmd, sizeof(cmd), vdev_id, cur_id, pa, frame, freq_mhz, tx_params);
  if (clen == 0u) {
    error = "build_wmi_mgmt_tx failed";
    return MgmtTxResult::Reject;
  }
  if (!ctx.send_wmi(kWmiCmdMgmtTxSend, cmd, clen, "MGMT_TX_SEND")) {
    error = "MGMT_TX_SEND failed" + ctx.diag_suffix();
    return MgmtTxResult::Busy;
  }
  _mgmt_slot_busy[slot] = true;
  _mgmt_slot_id[slot] = cur_id;
  _mgmt_slot_ts[slot] = ctx.bus.now_ms();
  _mgmt_slot_seq[slot] = static_cast<uint16_t>(seq + 1u);
  _mgmt_cur = (slot + 1u) % kMgmtSlots;
  if (desc_id_out) *desc_id_out = cur_id;
  ++_mgmt_inflight;
  return MgmtTxResult::Ok;
}

MgmtTxResult QcaMonSession::submit_mgmt_tx_ex(PostReadyContext &ctx,
                                              std::span<const uint8_t> frame, uint32_t freq_mhz,
                                              std::string &error, const TxSendParams *tx_params,
                                              uint32_t *desc_id_out) {
  return submit_mgmt_tx_vdev_ex(ctx, 0u, frame, freq_mhz, error, tx_params, desc_id_out);
}

bool QcaMonSession::submit_mgmt_tx_async(PostReadyContext &ctx, std::span<const uint8_t> frame,
                                         uint32_t freq_mhz, std::string &error,
                                         const TxSendParams *tx_params,
                                         uint32_t *desc_id_out) {
  return submit_mgmt_tx_ex(ctx, frame, freq_mhz, error, tx_params, desc_id_out) ==
         MgmtTxResult::Ok;
}

bool QcaMonSession::send_mgmt_tx(PostReadyContext &ctx, std::span<const uint8_t> frame,
                                 uint32_t freq_mhz, int32_t &status_out, std::string &error,
                                 const LogFn &log, uint32_t timeout_ms,
                                 const RxFrameFn &on_frame) {
  _mgmt_wait_id = 0u;
  _mgmt_compl_ready = 0u;
  _mgmt_compl_status = -1;
  uint32_t want_id = 0u;
  if (!submit_mgmt_tx_async(ctx, frame, freq_mhz, error, nullptr, &want_id)) {
    return false;
  }
  _mgmt_wait_id = want_id;
  const uint64_t t0 = ctx.bus.now_ms();
  while (!_mgmt_compl_ready && !ctx.is_fw_crashed() && ctx.bus.now_ms() - t0 < timeout_ms) {
    poll(ctx, on_frame, log);
    ctx.bus.sleep_ms(2u);
  }
  _mgmt_wait_id = 0u;
  status_out = _mgmt_compl_status;
  if (log) {
    char b[128];
    std::snprintf(b, sizeof(b),
                  "radio: mon: MGMT_TX desc=%u compl=%s status=%d ack_rssi=%u dt=%llums",
                  want_id, _mgmt_compl_ready ? "yes" : "timeout", status_out,
                  _mgmt_ack_rssi, static_cast<unsigned long long>(ctx.bus.now_ms() - t0));
    log(b);
  }
  return _mgmt_compl_ready != 0u;
}

void QcaMonSession::teardown(PostReadyContext &ctx, const LogFn &log) {
  _vdev_suspended = false;
  if (_vdev_up) {
    uint8_t b[8] = {};
    uint8_t *p = b;
    put32(p, (0x5Eu << 16) | 4u); /* WMI_TAG_VDEV_DOWN_CMD */
    put32(p, 0u);
    ctx.send_wmi(kWmiCmdVdevDown, b, 8u, "VDEV_DOWN");
    _vdev_up = false;
  }
  if (_vdev_started) {
    uint8_t b[8] = {};
    uint8_t *p = b;
    put32(p, (0x5Du << 16) | 4u); /* WMI_TAG_VDEV_STOP_CMD */
    put32(p, 0u);
    _vdev_stopped = false;
    if (ctx.send_wmi(kWmiCmdVdevStop, b, 8u, "VDEV_STOP")) {
      poll_until(ctx, _vdev_stopped, 1000u, {}, log);
    }
    _vdev_started = false;
  }
  if (_self_peer_created) {
    uint8_t pb[16] = {};
    uint8_t *p = pb;
    put32(p, (kWmiTagPeerDelete << 16) | 12u);
    put32(p, 0u);
    for (uint8_t b : _self_peer_mac) put8(p, b);
    put16(p, 0u);
    _self_peer_created = false;
    _self_peer_deleted = false;
    if (ctx.send_wmi(kWmiCmdPeerDelete, pb, 16u, "PEER_DELETE(self)")) {
      poll_until(ctx, _self_peer_deleted, 1000u, {}, log);
    }
  }
  if (_vdev_created) {
    uint8_t b[8] = {};
    uint8_t *p = b;
    put32(p, (kWmiTagVdevDelete << 16) | 4u);
    put32(p, 0u);
    _vdev_created = false;
    _vdev_deleted = false;
    if (ctx.send_wmi(kWmiCmdVdevDelete, b, 8u, "VDEV_DELETE")) {
      poll_until(ctx, _vdev_deleted, 1000u, {}, log);
    }
  }
}

bool QcaMonSession::start_passive_scan(PostReadyContext &ctx, uint16_t channel, uint32_t dwell_ms,
                                       std::string &error, const LogFn &log) {
  const uint16_t freq = channel_to_freq_mhz(channel);
  if (freq == 0u) {
    error = "unsupported scan channel " + std::to_string(channel);
    return false;
  }
  /* Minimal passive single-channel START_SCAN (matching QcProbe.c:2878-2919). */
  uint8_t buf[256] = {};
  uint8_t *p = buf;
  put32(p, (0x4Du << 16) | (128u - 4u));
  put32(p, 0xA000u);   /* scan_id */
  put32(p, 1u);        /* scan_req_id */
  put32(p, 0u);        /* vdev_id */
  put32(p, 1u);        /* WMI_SCAN_PRIORITY_LOW */
  put32(p, 0x1Fu);     /* notify_scan_events */
  put32(p, 0u);        /* dwell_time_active */
  put32(p, dwell_ms);  /* dwell_time_passive */
  put32(p, 50u);       /* min_rest_time */
  put32(p, 500u);      /* max_rest_time */
  put32(p, 0u); put32(p, 0u); put32(p, 0u);
  put32(p, dwell_ms + 2000u); /* max_scan_time */
  put32(p, 5u);        /* probe_delay */
  put32(p, 0x10u);     /* WMI_SCAN_CHAN_STAT_EVENT */
  put32(p, 0u);        /* burst_duration */
  put32(p, 1u);        /* num_chan */
  put32(p, 1u);        /* num_bssid */
  put32(p, 0u);        /* num_ssids (passive) */
  put32(p, 0u);        /* ie_len */
  put32(p, 0u);        /* n_probes */
  for (int i = 0; i < 4; ++i) put32(p, 0u);
  put32(p, 0u);        /* num_vendor_oui */
  put32(p, 0u);        /* scan_ctrl_flags_ext */
  put32(p, 0u);        /* dwell_active_2g */
  put32(p, 0u);        /* dwell_active_6g */
  put32(p, 70u);       /* dwell_passive_6g */
  put32(p, 0u);        /* scan_start_offset */
  put32(p, (0x10u << 16) | 4u);
  put32(p, freq);
  put32(p, (0x13u << 16) | 8u);
  for (int i = 0; i < 6; ++i) put8(p, 0xFFu);
  put16(p, 0u);
  put32(p, (0x11u << 16) | 0u);
  if (!ctx.send_wmi(kWmiCmdStartScan, buf, static_cast<size_t>(p - buf), "START_SCAN(passive)")) {
    error = "START_SCAN(passive) send failed" + ctx.diag_suffix();
    return false;
  }
  emit(log, "radio: mon: START_SCAN(passive) sent on ch " + std::to_string(channel) + " (" +
                std::to_string(freq) + " MHz, dwell=" + std::to_string(dwell_ms) + "ms)");
  return true;
}

bool run_rx_probe(PostReadyContext &ctx, const RxProbeConfig &cfg, RxProbeStats &stats_out,
                  std::string &error, const LogFn &log) {
  QcaMonSession mon;
  if (!mon.setup_rx_datapath(ctx, cfg.fp_only, true, error, log)) return false;

  std::array<uint8_t, 6> self_mac = ctx.hw_mac;
  self_mac[0] |= 0x02u; /* locally administered AWDL address, matching qwz_mon.c */
  if (!mon.setup_vdev(ctx, cfg.channel, cfg.vdev_type, self_mac, kAwdlBssid,
                      cfg.send_hw_mode_dbs, cfg.enable_promisc, cfg.enable_mnt_filter,
                      cfg.send_vif_offload, cfg.send_bcn_tmpl, error, log)) {
    mon.teardown(ctx, log);
    return false;
  }
  if (cfg.scan_probe) {
    std::string serr;
    if (!mon.start_passive_scan(ctx, cfg.channel, std::max<uint32_t>(500u, cfg.seconds * 800u),
                                serr, log)) {
      emit(log, "radio: mon: scan warning: " + serr);
    }
  }

  uint32_t logged_samples = 0;
  auto on_frame = [&](const RxFrame &rf) {
    if (!log || logged_samples >= 12u || rf.dot11.size() < 24u) return;
    const uint8_t fc0 = rf.dot11[0];
    const auto kind = classify_awdl_frame(rf.dot11, &self_mac);
    const bool interesting = (kind != AwdlFrameKind::Other) || logged_samples < 6u;
    if (!interesting) return;
    ++logged_samples;
    char line[192];
    std::snprintf(line, sizeof(line),
                  "  rx[%s] fc=0x%02X len=%zu freq=%u rssi=%d decap=%u kind=%u "
                  "a1=%02X:%02X:%02X:%02X:%02X:%02X a2=%02X:%02X:%02X:%02X:%02X:%02X",
                  rf.source == RxFrameSource::WmiMgmt
                      ? "wmi"
                      : (rf.source == RxFrameSource::RxdmaErr
                             ? "rxdma"
                             : (rf.source == RxFrameSource::ReoDst ? "reo" : "wbm")),
                  fc0, rf.dot11.size(), rf.freq_mhz, static_cast<int>(rf.rssi_dbm), rf.decap,
                  static_cast<unsigned>(kind), rf.dot11[4], rf.dot11[5], rf.dot11[6], rf.dot11[7],
                  rf.dot11[8], rf.dot11[9], rf.dot11[10], rf.dot11[11], rf.dot11[12], rf.dot11[13],
                  rf.dot11[14], rf.dot11[15]);
    log(line);
  };

  if (cfg.tx_test_awdl) {
    /* Minimal valid Apple AWDL Action frame (subtype 0 PSF placeholder) sent with NO_ACK. */
    std::vector<uint8_t> frame(44u, 0u);
    frame[0] = 0xD0u; /* Action */
    std::memset(frame.data() + 4u, 0xFF, 6u);
    std::memcpy(frame.data() + 10u, self_mac.data(), 6u);
    std::memcpy(frame.data() + 16u, kAwdlBssid.data(), 6u);
    frame[24] = 127u;
    frame[25] = 0x00u;
    frame[26] = 0x17u;
    frame[27] = 0xF2u;
    frame[28] = 0x08u;
    frame[29] = 0x10u; /* version 1.0 */
    frame[30] = 0x00u; /* PSF */
    int32_t tx_status = -1;
    std::string tx_err;
    if (!mon.send_mgmt_tx(ctx, frame, 0u, tx_status, tx_err, log)) {
      emit(log, "radio: mon: TX self-test warning: " + tx_err);
    }
  }

  const uint64_t t0 = ctx.bus.now_ms();
  const uint64_t dur_ms = static_cast<uint64_t>(std::max<uint32_t>(1u, cfg.seconds)) * 1000ull;
  while (ctx.bus.now_ms() - t0 < dur_ms) {
    if (ctx.is_fw_crashed()) {
      error = "firmware crashed during RX probe" + ctx.diag_suffix();
      stats_out = mon.stats();
      return false;
    }
    mon.poll(ctx, on_frame, log);
    ctx.bus.sleep_ms(5u);
  }

  stats_out = mon.stats();
  if (log) {
    char sbuf[384];
    std::snprintf(sbuf, sizeof(sbuf),
                  "radio: checkpoint 14 (rx_probe): ch=%u dur=%us wmi_ev=%u wmi_mraw=%u "
                  "wmi_mfail=%u wmi_mgmt=%u rxdma_ent=%u rxdma_fr=%u reo_fr=%u reo_exc=%u "
                  "wbm_rel=%u mon_st=%u | bcn=%u preq=%u presp=%u act=%u awdl_act=%u data=%u "
                  "awdl_data=%u ctrl=%u bssids=%u bad_ck=%u bad_lnk=%u trunc=%u",
                  cfg.channel, cfg.seconds, stats_out.wmi_ev_total, stats_out.wmi_mgmt_raw,
                  stats_out.wmi_mgmt_fail, stats_out.wmi_mgmt_rx, stats_out.rxdma_entries,
                  stats_out.rxdma_frames, stats_out.reo_frames, stats_out.reo_exc,
                  stats_out.wbm_rx_rel, stats_out.mon_status_used, stats_out.beacons,
                  stats_out.probe_req, stats_out.probe_resp, stats_out.action,
                  stats_out.awdl_action, stats_out.data_frames, stats_out.awdl_data,
                  stats_out.ctrl_frames, stats_out.unique_bssids, stats_out.bad_cookie,
                  stats_out.bad_link, stats_out.trunc_frames);
    log(sbuf);
  }
  mon.teardown(ctx, log);
  return true;
}

} // namespace qca
