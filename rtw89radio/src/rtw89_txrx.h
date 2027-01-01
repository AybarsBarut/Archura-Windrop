// SPDX-License-Identifier: GPL-2.0 OR BSD-3-Clause
/* Realtek rtw89 BE (RTL8922AE) TX/RX descriptor, WP info, and address-info
 * bitfield helpers, ported from upstream Linux drivers/net/wireless/realtek/rtw89/:
 *   - txrx.h (BE_TXD_*, BE_RXD_*, DATA_RATE_*)
 *   - core.h / core.c (rtw89_txwd_body_v2, rtw89_txwd_info_v2,
 *       rtw89_rxdesc_short_v2, rtw89_rxdesc_long_v2, rtw89_rxdesc_phy_rpt_v2,
 *       rtw89_core_fill_txdesc_v2, rtw89_core_fill_txdesc_fwcmd_v2,
 *       rtw89_core_query_rxdesc_v2)
 *   - pci.h / pci.c (rtw89_pci_tx_wp_info, rtw89_pci_tx_addr_info_32_v1,
 *       rtw89_pci_fill_txaddr_info_v1)
 */
#pragma once

#include "awdl_rate.h"

#include <array>
#include <bit>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <optional>
#include <span>

namespace rtw89 {

static_assert(std::endian::native == std::endian::little); // RTL8922AE DMA descriptors

inline uint32_t read_le32(const uint8_t* bytes) {
  uint32_t value;
  std::memcpy(&value, bytes, sizeof(value));
  return value;
}

/* enum rtw89_core_rx_type (core.h) */
enum class RxPktType : uint8_t {
  Wifi = 0,
  PpduStat = 1,
  ChanInfo = 2,
  BbScope = 3,
  F2pTxcmd = 4,
  Ss2Fw = 5,
  TxReport = 6,
  TxRelHost = 7,
  DfsReport = 8,
  TxRelCpu = 9,
  C2h = 10,
  Csi = 11,
  Cqi = 12,
  H2c = 13,
  Fwdl = 14,
};

/* enum rtw89_tx_channel (txrx.h) */
enum class TxChannel : uint8_t {
  Ach0 = 0,
  Ch8MgmtB0 = 8,
  Ch9HiB0 = 9,
  Ch12FwCmd = 12,
};

/* enum rtw89_tx_qsel (txrx.h) */
enum class TxQsel : uint8_t {
  Be0 = 0x00,
  Bk0 = 0x01,
  Vi0 = 0x02,
  Vo0 = 0x03,
  B0Bcn = 0x10,
  B0Hi = 0x11,
  B0Mgmt = 0x12,
  B0NoPs = 0x13,
  B0MgmtFast = 0x14,
};

/* BE_RXD_* (txrx.h) */
constexpr uint32_t kBeRxdRpktLenMask = 0x00003FFFu;
constexpr uint32_t kBeRxdShiftMask = 0x0000C000u;
constexpr uint32_t kBeRxdDrvInfoSzMask = 0x000C0000u;
constexpr uint32_t kBeRxdHdrCnvSzMask = 0x00300000u;
constexpr uint32_t kBeRxdPhyRptSzMask = 0x00C00000u;
constexpr uint32_t kBeRxdRpktTypeMask = 0x3F000000u;
constexpr uint32_t kBeRxdBbSel = (1u << 30);
constexpr uint32_t kBeRxdLongRxd = (1u << 31);

/* BE_RXD dword2 */
constexpr uint32_t kBeRxdMacIdMask = 0x000000FFu;
constexpr uint32_t kBeRxdTypeMask = 0x00000C00u;
constexpr uint32_t kBeRxdAddrCamVld = (1u << 14);
constexpr uint32_t kBeRxdSeqMask = 0x0FFF0000u;
constexpr uint32_t kBeRxdTidMask = 0xF0000000u;

/* BE_RXD dword3 */
constexpr uint32_t kBeRxdSecTypeMask = 0x0000000Fu;
constexpr uint32_t kBeRxdCrc32Err = (1u << 6);
constexpr uint32_t kBeRxdIcvErr = (1u << 7);
constexpr uint32_t kBeRxdHwDec = (1u << 8);
constexpr uint32_t kBeRxdSwDec = (1u << 9);
constexpr uint32_t kBeRxdA1Match = (1u << 10);
constexpr uint32_t kBeRxdAmpdu = (1u << 11);

/* BE_RXD dword4 */
constexpr uint32_t kBeRxdPpduTypeMask = 0x000000FFu;
constexpr uint32_t kBeRxdPpduCntMask = 0x00000700u;
constexpr uint32_t kBeRxdBwMask = 0x00007000u;
constexpr uint32_t kBeRxdGiLtfMask = 0x00070000u;
constexpr uint32_t kBeRxdDataRateMask = 0xFFF00000u;

/* BE_RXD PHY RPT dword0 */
constexpr uint32_t kBeRxdPhyRssiMask = 0x00000FFFu;

/* struct rtw89_rxdesc_short_v2 (core.h) */
struct alignas(4) RxDescShortV2 {
  uint32_t dword0;
  uint32_t dword1;
  uint32_t dword2;
  uint32_t dword3;
  uint32_t dword4;
  uint32_t dword5;
};
static_assert(sizeof(RxDescShortV2) == 24, "RxDescShortV2 must be 24 bytes");

/* struct rtw89_rxdesc_long_v2 (core.h) */
struct alignas(4) RxDescLongV2 {
  uint32_t dword0;
  uint32_t dword1;
  uint32_t dword2;
  uint32_t dword3;
  uint32_t dword4;
  uint32_t dword5;
  uint32_t dword6;
  uint32_t dword7;
  uint32_t dword8;
  uint32_t dword9;
};
static_assert(sizeof(RxDescLongV2) == 40, "RxDescLongV2 must be 40 bytes");

/* struct rtw89_rxdesc_phy_rpt_v2 (core.h) */
struct alignas(4) RxDescPhyRptV2 {
  uint32_t dword0;
  uint32_t dword1;
};
static_assert(sizeof(RxDescPhyRptV2) == 8, "RxDescPhyRptV2 must be 8 bytes");

/* struct rtw89_txwd_body_v2 (core.h) */
struct alignas(4) TxWdBodyV2 {
  uint32_t dword0;
  uint32_t dword1;
  uint32_t dword2;
  uint32_t dword3;
  uint32_t dword4;
  uint32_t dword5;
  uint32_t dword6;
  uint32_t dword7;
};
static_assert(sizeof(TxWdBodyV2) == 32, "TxWdBodyV2 must be 32 bytes");

/* struct rtw89_txwd_info_v2 (core.h) */
struct alignas(4) TxWdInfoV2 {
  uint32_t dword0;
  uint32_t dword1;
  uint32_t dword2;
  uint32_t dword3;
  uint32_t dword4;
  uint32_t dword5;
  uint32_t dword6;
  uint32_t dword7;
};
static_assert(sizeof(TxWdInfoV2) == 32, "TxWdInfoV2 must be 32 bytes");

/* struct rtw89_pci_tx_wp_info (pci.h) */
struct alignas(2) PciTxWpInfo {
  uint16_t seq0;
  uint16_t seq1;
  uint16_t seq2;
  uint16_t seq3;
};
static_assert(sizeof(PciTxWpInfo) == 8, "PciTxWpInfo must be 8 bytes");
constexpr uint16_t kPciTxWpValid = (1u << 15);

/* BE_TXD_BODY6_NO_ACK and BE_TXD_BODY6_UPD_WLAN_HDR (txrx.h) */
constexpr uint32_t kBeTxdBody6NoAck = (1u << 12);
constexpr uint32_t kBeTxdBody6UpdWlanHdr = (1u << 13);
constexpr uint32_t kBeTxdInfo1NavUseHdr = (1u << 10);

/* struct rtw89_pci_tx_addr_info_32_v1 (pci.h) */
struct alignas(2) PciTxAddrInfoV1 {
  uint16_t length_opt;
  uint16_t dma_low_lsb;
  uint16_t dma_low_msb;
};
static_assert(sizeof(PciTxAddrInfoV1) == 6, "PciTxAddrInfoV1 must be 6 bytes");

constexpr uint16_t kPciAddrLenV1Max = 2044; /* ALIGN_DOWN(BIT(11) - 1, 4) */
constexpr size_t kTxAddrInfoNrV1Max = 10;

struct RxDescInfo {
  uint16_t pkt_size = 0;
  uint8_t pkt_type = 0;
  uint8_t drv_info_size = 0;
  uint8_t phy_rpt_size = 0;
  uint8_t hdr_cnv_size = 0;
  uint8_t shift = 0;
  bool long_rxdesc = false;
  bool bb_sel = false;
  bool crc32_err = false;
  bool icv_err = false;
  bool addr1_match = false;
  bool ampdu = false;
  uint16_t data_rate = 0;
  uint8_t gi_ltf = 0;
  uint8_t bw = 0;
  uint8_t ppdu_cnt = 0;
  uint8_t ppdu_type = 0;
  uint32_t free_run_cnt = 0;
  uint16_t seq = 0;
  uint8_t frame_type = 0;
  uint8_t mac_id = 0;
  uint16_t offset = 0;
  uint16_t rxd_len = 0;
  uint16_t rssi = 0;
};

struct TxDescInfo {
  uint16_t pkt_size = 0;
  uint16_t seq = 0;
  uint16_t data_rate = 0;
  uint16_t data_retry_lowest_rate = 0;
  uint8_t wp_offset = 0;
  uint8_t ch_dma = 0;
  uint8_t qsel = 0;
  uint8_t mac_id = 0;
  uint8_t hdr_llc_len = 0;
  uint8_t addr_info_nr = 0;
  uint8_t data_bw = 0;
  uint8_t gi_ltf = 0;
  uint8_t port = 0;
  uint8_t tx_cnt_lmt = 0;
  uint8_t ampdu_num = 0;
  uint8_t ampdu_density = 0;
  uint8_t sn = 0;
  bool wd_page = false;
  bool en_wd_info = false;
  bool tid_indicate = false;
  bool agg_en = false;
  bool bk = false;
  bool mlo = false;
  bool sw_mld = false;
  bool use_rate = false;
  bool er_cap = false;
  bool stbc = false;
  bool ldpc = false;
  bool dis_data_fb = false;
  bool tx_cnt_lmt_en = false;
  bool is_bmc = false;
  bool no_ack = false;
  bool report = false;
  bool fw_dl = false;
  bool upd_wlan_hdr = false;
};

constexpr size_t txwd_size(const TxDescInfo &info) {
  return sizeof(TxWdBodyV2) + (info.en_wd_info ? sizeof(TxWdInfoV2) : 0);
}

// Conservative 3839-byte on-air limit, excluding the four-byte FCS added by the card.
inline constexpr size_t kTxAmsduMaxMpduBytes = 3835;
inline constexpr uint8_t kQosAmsduPresent = 0x80;

// Match core.c's data/management TXWD fields for a raw injected MPDU.
inline std::optional<TxDescInfo> build_tx_mpdu_desc(std::span<const uint8_t> frame,
                                                    uint16_t rate, uint8_t bw, bool no_ack,
                                                    uint8_t gi_ltf = 0, bool amsdu = false) {
  const size_t max_size = amsdu ? kTxAmsduMaxMpduBytes : 2400;
  if (frame.size() < 24 || frame.size() > max_size || (frame[0] & 3u)) return std::nullopt;
  if (amsdu && (frame.size() < 26 || frame[0] != 0x88 || (frame[1] & 0x83u) ||
                frame[24] != kQosAmsduPresent || frame[25] || no_ack || (frame[4] & 1u)))
    return std::nullopt;
  const auto type = frame[0] & 0x0cu;
  const bool data = type == 0x08u;
  if (type != 0 && !data) return std::nullopt;
  const auto mode = rate >> 8;
  if (bw > 2 || gi_ltf > 1 ||
      (mode == 0 && rate > 0x00bu) ||
      (mode == 1 && ((rate & 0xffu) > 15 || bw > 1)) ||
      (mode == 2 && ((rate & 0x1fu) > 9 || (rate & 0xc0u))) ||
      mode > 2) return std::nullopt;

  size_t header_bytes = 24;
  if (data && (frame[1] & 3u) == 3u) header_bytes += 6;
  const size_t qos_offset = header_bytes;
  const bool qos = data && (frame[0] & 0x80u);
  if (qos) {
    header_bytes += 2;
    if (frame[1] & 0x80u) header_bytes += 4;
  }
  if (frame.size() < header_bytes) return std::nullopt;

  TxDescInfo info{};
  info.pkt_size = static_cast<uint16_t>(frame.size());
  const unsigned seq_control = frame[22] | (static_cast<unsigned>(frame[23]) << 8);
  info.seq = static_cast<uint16_t>(seq_control >> 4);
  info.hdr_llc_len = data ? static_cast<uint8_t>(header_bytes / 2) : uint8_t{0};
  info.data_rate = rate;
  info.data_retry_lowest_rate = rate;
  info.ch_dma = static_cast<uint8_t>(data ? TxChannel::Ach0 : TxChannel::Ch8MgmtB0);
  const unsigned tid = qos ? frame[qos_offset] & 0x0fu : 0;
  // txrx.h: rtw89_core_get_qsel/get_tid_indicate. BE and VO use ACH0
  // on RTL8922AE. The raw backend uses BE for TIDs requiring ACH2.
  const bool voice = tid == 6 || tid == 7;
  info.qsel = static_cast<uint8_t>(data ? (voice ? TxQsel::Vo0 : TxQsel::Be0) : TxQsel::B0Mgmt);
  info.tid_indicate = tid == 2 || tid == 3 || tid == 5 || tid == 7;
  const bool use_mcs = data && mode != 0;
  info.data_bw = use_mcs ? bw : uint8_t{0};
  info.gi_ltf = use_mcs ? gi_ltf : uint8_t{0};
  info.wd_page = true;
  info.en_wd_info = true;
  info.sw_mld = !data;
  info.use_rate = true;
  info.dis_data_fb = true;
  info.is_bmc = (frame[4] & 1u) != 0;
  const bool qos_no_ack = qos && (frame[qos_offset] & 0x60u) == 0x20u;
  info.no_ack = no_ack || info.is_bmc || qos_no_ack;
  if (info.no_ack) {
    info.tx_cnt_lmt_en = true;
    info.tx_cnt_lmt = 1;
  }
  info.report = true;
  return info;
}

/* BE (CHIP_BE) V1 hardware TX rates (core.h) */
namespace HwRateV1 {
inline constexpr uint16_t Cck1 = 0x000u;
inline constexpr uint16_t Cck2 = 0x001u;
inline constexpr uint16_t Cck5_5 = 0x002u;
inline constexpr uint16_t Cck11 = 0x003u;
inline constexpr uint16_t Ofdm6 = 0x004u;
inline constexpr uint16_t Ofdm9 = 0x005u;
inline constexpr uint16_t Ofdm12 = 0x006u;
inline constexpr uint16_t Ofdm18 = 0x007u;
inline constexpr uint16_t Ofdm24 = 0x008u;
inline constexpr uint16_t Ofdm36 = 0x009u;
inline constexpr uint16_t Ofdm48 = 0x00au;
inline constexpr uint16_t Ofdm54 = 0x00bu;
inline constexpr uint16_t HtMcs0 = 0x100u;
inline constexpr uint16_t VhtNss1Mcs0 = 0x200u;
inline constexpr uint16_t VhtNss2Mcs0 = 0x220u;
inline constexpr uint16_t HeNss1Mcs0 = 0x300u;
inline constexpr uint16_t HeNss2Mcs0 = 0x320u;
} // namespace HwRateV1

// Use the Intel backend's ACK-driven rate policy with RTL8922AE rate codes.
// A completion from before a peer/rate change must not train the new rate.
class BulkRateControl {
public:
  uint16_t rate() const {
    const auto step = ladder_.step;
    if (vht()) {
      const auto base = vht_streams_ == 2 ? HwRateV1::VhtNss2Mcs0 : HwRateV1::VhtNss1Mcs0;
      return static_cast<uint16_t>(base + awdl::kRateMcs[step]);
    }
    if (ht_rates_) return step == 0 ? HwRateV1::Ofdm24 :
        static_cast<uint16_t>(HwRateV1::HtMcs0 + awdl::kRateMcs[step]);
    return legacy_rates_[step];
  }
  bool vht() const { return ladder_.step >= legacy_rates_.size(); }
  uint64_t generation() const { return generation_; }

  void reset() {
    ladder_.step = 0;
    ht_rates_ = false;
    vht_streams_ = 0;
    invalidate_feedback();
  }

  void set_peer_modes(bool ht_rates, unsigned vht_streams) {
    const auto previous_rate = rate();
    ht_rates_ = ht_rates;
    vht_streams_ = vht_streams;
    const auto limit = step_limit();
    if (ladder_.step >= limit) ladder_.step = limit - 1;
    if (previous_rate != rate()) invalidate_feedback();
  }

  void note(uint64_t generation, bool acked) {
    if (generation != generation_) return;
    const auto previous_step = ladder_.step;
    ladder_.note_with_limit(acked, step_limit());
    if (ladder_.step != previous_step) ++generation_;
  }

private:
  unsigned step_limit() const {
    // Every valid VHT MCS map supports 0-7 on its advertised streams.
    return vht_streams_ ? 6u : 4u;
  }

  void invalidate_feedback() {
    ++generation_;
    ladder_.ok = ladder_.failed = ladder_.consec_fail = 0;
  }

  static constexpr std::array<uint16_t, 4> legacy_rates_{
      HwRateV1::Ofdm12, HwRateV1::Ofdm24, HwRateV1::Ofdm36, HwRateV1::Ofdm48};
  awdl::RateLadder ladder_{};
  uint64_t generation_ = 1;
  bool ht_rates_ = false;
  unsigned vht_streams_ = 0;
};

struct RppInfo {
  uint16_t seq = 0;
  uint8_t tx_status = 0;
  uint8_t qsel = 0;
  uint8_t mac_id = 0;
  bool polluted = false;
};

/* Matches rtw89_pci_parse_rpp() in pci.c (RTL8922AE) */
inline RppInfo parse_rpp_v0(uint32_t dword) {
  RppInfo r{};
  r.polluted = (dword & (1u << 31)) != 0;
  r.seq = static_cast<uint16_t>((dword & 0x7FFF0000u) >> 16);
  r.tx_status = static_cast<uint8_t>((dword & 0x0000E000u) >> 13);
  r.qsel = static_cast<uint8_t>((dword & 0x00001F00u) >> 8);
  r.mac_id = static_cast<uint8_t>(dword & 0x000000FFu);
  return r;
}

// core.c: rtw89_core_get_ch_dma_v2, restricted to the two owned TX rings.
constexpr std::optional<size_t> tx_release_ring(uint8_t qsel) {
  switch (static_cast<TxQsel>(qsel)) {
  case TxQsel::Be0:
  case TxQsel::Vo0: return 0;
  case TxQsel::B0Mgmt:
  case TxQsel::B0Hi: return 1;
  default: return std::nullopt;
  }
}

// Keep each TXWD and its payload pinned until HAXI consumes the TXBD and
// WDRLS returns the matching WP sequence on RPQ. Either event can arrive first.
class TxReleaseTracker {
public:
  static constexpr uint16_t ring_size = 64;

  std::optional<uint16_t> next_slot() const {
    if (in_flight_ >= ring_size - 1) return std::nullopt;
    for (uint16_t n = 0; n < ring_size; ++n) {
      const auto slot = advance(next_slot_, n);
      if (!bd_pending_[slot] && !report_pending_[slot]) return slot;
    }
    return std::nullopt;
  }

  // Commit a slot returned by next_slot().  The producer can be published
  // immediately or held for a bounded software batch.
  void commit(uint16_t slot) {
    bd_pending_[slot] = true;
    report_pending_[slot] = true;
    bd_slots_[producer_] = slot;
    ++in_flight_;
    next_slot_ = advance(slot);
    producer_ = advance(producer_);
  }

  bool consume(uint16_t hardware) {
    if (hardware >= ring_size || distance(consumer_, hardware) > distance(consumer_, producer_))
      return false;
    while (consumer_ != hardware) {
      const auto slot = bd_slots_[consumer_];
      bd_pending_[slot] = false;
      if (!report_pending_[slot]) --in_flight_;
      consumer_ = advance(consumer_);
    }
    return true;
  }

  bool release(uint16_t slot) {
    if (slot >= ring_size || !report_pending_[slot]) return false;
    report_pending_[slot] = false;
    if (!bd_pending_[slot]) --in_flight_;
    return true;
  }

  uint16_t pending() const { return in_flight_; }
  uint16_t producer() const { return producer_; }
  uint16_t unpublished() const { return distance(published_, producer_); }
  void mark_published() { published_ = producer_; }

private:
  static constexpr uint16_t advance(uint16_t index, uint16_t step = 1) {
    return static_cast<uint16_t>((index + step) % ring_size);
  }

  static constexpr uint16_t distance(uint16_t from, uint16_t to) {
    return static_cast<uint16_t>((to + ring_size - from) % ring_size);
  }

  std::array<bool, ring_size> bd_pending_{};
  std::array<bool, ring_size> report_pending_{};
  std::array<uint16_t, ring_size> bd_slots_{};
  uint16_t consumer_ = 0;
  uint16_t producer_ = 0;
  uint16_t published_ = 0;
  uint16_t next_slot_ = 0;
  uint16_t in_flight_ = 0;
};

struct TxStats {
  uint64_t submitted = 0;
  uint64_t producer_index_writes = 0;
  uint64_t ack_requested_submitted = 0;
  uint64_t no_ack_submitted = 0;
  uint64_t released = 0;
  uint64_t ok = 0;
  uint64_t ack_requested_ok = 0;
  uint64_t no_ack_ok = 0;
  uint64_t retry_fail = 0;
  uint64_t lifetime_drop = 0;
  uint64_t macid_drop = 0;
  uint64_t other_fail = 0;
  uint64_t unexpected_rpp = 0;
  uint64_t rxq_tx_report = 0;
  uint64_t rxq_tx_release = 0;
  uint64_t ring_full = 0;
  // Report-driven legacy OFDM ladder used only by explicitly opted-in bulk TX.
  uint64_t bulk_submitted = 0;
  uint64_t bulk_elevated_submitted = 0;
  uint64_t bulk_vht_submitted = 0;
  uint64_t bulk_vht_acked = 0;
  uint64_t ampdu_submitted = 0;
  uint64_t ampdu_acked = 0;
  uint64_t amsdu_submitted = 0;
  uint64_t amsdu_acked = 0;
  uint64_t bulk_rate_upshifts = 0;
  uint64_t bulk_rate_fallbacks = 0;
  uint64_t bulk_retry_fail = 0;
  uint16_t bulk_current_rate = HwRateV1::Ofdm12;
};

constexpr uint32_t bits_get(uint32_t v, uint32_t mask, unsigned shift) {
  return (v & mask) >> shift;
}

constexpr uint32_t bits_prep(uint32_t v, uint32_t mask, unsigned shift) {
  return (v << shift) & mask;
}

/* Matches rtw89_core_query_rxdesc_v2() in core.c */
inline RxDescInfo query_rxdesc_v2(const uint8_t *data, uint32_t data_offset = 0) {
  RxDescShortV2 s{};
  std::memcpy(&s, data + data_offset, sizeof(s));

  RxDescInfo d{};
  d.pkt_size = static_cast<uint16_t>(bits_get(s.dword0, kBeRxdRpktLenMask, 0));
  d.shift = static_cast<uint8_t>(bits_get(s.dword0, kBeRxdShiftMask, 14));
  d.drv_info_size = static_cast<uint8_t>(bits_get(s.dword0, kBeRxdDrvInfoSzMask, 18));
  d.hdr_cnv_size = static_cast<uint8_t>(bits_get(s.dword0, kBeRxdHdrCnvSzMask, 20));
  d.phy_rpt_size = static_cast<uint8_t>(bits_get(s.dword0, kBeRxdPhyRptSzMask, 22));
  d.pkt_type = static_cast<uint8_t>(bits_get(s.dword0, kBeRxdRpktTypeMask, 24));
  d.bb_sel = (s.dword0 & kBeRxdBbSel) != 0;
  d.long_rxdesc = (s.dword0 & kBeRxdLongRxd) != 0;

  d.mac_id = static_cast<uint8_t>(bits_get(s.dword2, kBeRxdMacIdMask, 0));
  d.frame_type = static_cast<uint8_t>(bits_get(s.dword2, kBeRxdTypeMask, 10));
  d.seq = static_cast<uint16_t>(bits_get(s.dword2, kBeRxdSeqMask, 16));

  d.crc32_err = (s.dword3 & kBeRxdCrc32Err) != 0;
  d.icv_err = (s.dword3 & kBeRxdIcvErr) != 0;
  d.addr1_match = (s.dword3 & kBeRxdA1Match) != 0;
  d.ampdu = (s.dword3 & kBeRxdAmpdu) != 0;

  d.ppdu_type = static_cast<uint8_t>(bits_get(s.dword4, kBeRxdPpduTypeMask, 0));
  d.ppdu_cnt = static_cast<uint8_t>(bits_get(s.dword4, kBeRxdPpduCntMask, 8));
  d.bw = static_cast<uint8_t>(bits_get(s.dword4, kBeRxdBwMask, 12));
  d.gi_ltf = static_cast<uint8_t>(bits_get(s.dword4, kBeRxdGiLtfMask, 16));
  d.data_rate = static_cast<uint16_t>(bits_get(s.dword4, kBeRxdDataRateMask, 20));
  d.free_run_cnt = s.dword5;

  const uint16_t shift_len = static_cast<uint16_t>(d.shift << 1);
  const uint16_t drv_info_len = static_cast<uint16_t>(d.drv_info_size << 3);
  const uint16_t phy_rpt_len = static_cast<uint16_t>(d.phy_rpt_size << 3);
  const uint16_t hdr_cnv_len = static_cast<uint16_t>(d.hdr_cnv_size << 4);
  d.offset = static_cast<uint16_t>(data_offset + shift_len + drv_info_len + phy_rpt_len + hdr_cnv_len);
  d.rxd_len = static_cast<uint16_t>(d.long_rxdesc ? sizeof(RxDescLongV2) : sizeof(RxDescShortV2));

  if (phy_rpt_len == sizeof(RxDescPhyRptV2)) {
    RxDescPhyRptV2 rpt{};
    std::memcpy(&rpt, data + data_offset + d.rxd_len, sizeof(rpt));
    d.rssi = static_cast<uint16_t>(bits_get(rpt.dword0, kBeRxdPhyRssiMask, 0));
  }
  return d;
}

/* Matches rtw89_core_fill_txdesc_fwcmd_v2() in core.c */
inline void fill_txdesc_fwcmd_v2(const TxDescInfo &info, void *txdesc) {
  RxDescShortV2 s{};
  const uint8_t pkt_type =
      static_cast<uint8_t>(info.fw_dl ? RxPktType::Fwdl : RxPktType::H2c);
  s.dword0 = bits_prep(info.pkt_size, kBeRxdRpktLenMask, 0) |
             bits_prep(pkt_type, kBeRxdRpktTypeMask, 24);
  std::memcpy(txdesc, &s, sizeof(s));
}

/* Raw injection uses the BE v2 descriptor layout from core.c. */
inline void fill_txdesc_v2(const TxDescInfo &info, void *txdesc) {
  TxWdBodyV2 body{};
  body.dword0 = bits_prep(info.wp_offset, 0x0F000000u, 24) |
                bits_prep(info.en_wd_info ? 1u : 0u, (1u << 22), 22) |
                bits_prep(info.ch_dma, 0x000F0000u, 16) |
                bits_prep(info.hdr_llc_len, 0x0000F800u, 11) |
                bits_prep(info.wd_page ? 1u : 0u, (1u << 7), 7);
  body.dword1 = bits_prep(info.addr_info_nr, 0xFC000000u, 26);
  body.dword2 = bits_prep(info.tid_indicate ? 1u : 0u, (1u << 23), 23) |
                bits_prep(info.qsel, 0x007E0000u, 17) |
                bits_prep(info.pkt_size, 0x00003FFFu, 0) |
                bits_prep(info.agg_en ? 1u : 0u, (1u << 14), 14) |
                bits_prep(info.bk ? 1u : 0u, (1u << 15), 15) |
                bits_prep(info.mac_id, 0xFF000000u, 24);
  body.dword3 = bits_prep(info.seq, 0x00000FFFu, 0) |
                bits_prep(info.mlo ? 1u : 0u, (1u << 12), 12) |
                bits_prep(info.sw_mld ? 1u : 0u, (1u << 13), 13);
  // The Linux BE builder leaves BODY6_BMC clear.
  body.dword6 = (info.no_ack ? kBeTxdBody6NoAck : 0u) |
                (info.upd_wlan_hdr ? kBeTxdBody6UpdWlanHdr : 0u);
  body.dword7 = bits_prep(info.use_rate ? 1u : 0u, (1u << 31), 31) |
                bits_prep(info.data_bw, 0x70000000u, 28) |
                bits_prep(info.gi_ltf, 0x0000E000u, 13) |
                bits_prep(info.er_cap ? 1u : 0u, (1u << 10), 10) |
                bits_prep(info.data_rate, 0x0FFF0000u, 16);
  std::memcpy(txdesc, &body, sizeof(body));

  if (!info.en_wd_info) return;

  TxWdInfoV2 wd_info{};
  wd_info.dword0 = bits_prep(info.stbc ? 1u : 0u, (1u << 12), 12) |
                   bits_prep(info.ldpc ? 1u : 0u, (1u << 11), 11) |
                   bits_prep(info.dis_data_fb ? 1u : 0u, (1u << 10), 10) |
                   bits_prep(info.port, 0x00000070u, 4) |
                   bits_prep(info.tx_cnt_lmt_en ? 1u : 0u, (1u << 22), 22) |
                   bits_prep(info.tx_cnt_lmt, 0x003F0000u, 16);
  // Use the input Duration/ID for no-ACK frames. NO_ACK alone does not
  // select the header's Duration/ID in CMAC.
  wd_info.dword1 = bits_prep(info.ampdu_num, 0x000000FFu, 0) |
                   (info.no_ack ? kBeTxdInfo1NavUseHdr : 0u) |
                   bits_prep(info.data_retry_lowest_rate, 0x0FFF0000u, 16) |
                   bits_prep(info.sn, 0xF0000000u, 28);
  // BE_TXD_INFO2_AMPDU_DENSITY and BE_TXD_INFO2_SPE_RPT_V1 from txrx.h.
  // The report selector is bit 30 on RTL8922A's v2 descriptor (bit 23 is
  // reserved here); using the older layout can silently disable RPQ reports.
  wd_info.dword2 = bits_prep(info.ampdu_density, 0x001C0000u, 18) |
                   bits_prep(info.report ? 1u : 0u, (1u << 30), 30);
  // Disable RTS_EN and HW_RTS_EN: AWDL's CAM TMA contains the synthetic BSSID.
  wd_info.dword4 = 0u;
  std::memcpy(static_cast<uint8_t *>(txdesc) + sizeof(TxWdBodyV2), &wd_info, sizeof(wd_info));
}

/* Matches rtw89_pci_fill_txaddr_info_v1() in pci.c */
inline uint32_t fill_txaddr_info_v1(void *out, uint32_t total_len, uint64_t dma,
                                    uint8_t &add_info_nr) {
  auto *bytes = static_cast<uint8_t *>(out);
  uint32_t remain = total_len;
  uint8_t n = 0;
  for (; n < kTxAddrInfoNrV1Max && remain > 0; ++n) {
    const uint32_t len = remain >= kPciAddrLenV1Max ? kPciAddrLenV1Max : remain;
    remain -= len;
    const uint32_t dma_hi = static_cast<uint32_t>(dma >> 32);
    const uint16_t opt = static_cast<uint16_t>((len & 0x07FFu) | ((dma_hi & 0x0Fu) << 11) |
                                               (remain == 0 ? (1u << 15) : 0u));
    const PciTxAddrInfoV1 info{opt, static_cast<uint16_t>(dma), static_cast<uint16_t>(dma >> 16)};
    std::memcpy(bytes + n * sizeof(info), &info, sizeof(info));
    dma += len;
  }
  add_info_nr = n;
  return static_cast<uint32_t>(n * sizeof(PciTxAddrInfoV1));
}

} // namespace rtw89
