// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "rtw89_proxy.h"
#include "rtw89_regs.h"
#include "rtw89_fw.h"
#include "rtw89_gain.h"
#include "rtw89_mac_phy.h"
#include "rtw89_rx.h"
#include "dma.h"

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <functional>
#include <memory>
#include <optional>
#include <span>
#include <string>
#include <string_view>

// pci.h: rtw89_pci_tx_bd_32 and rtw89_pci_rx_bd_32.
struct TxBd { uint16_t length, opt; uint32_t dma; };
struct RxBd { uint16_t buf_size, opt; uint32_t dma; };
// core.h: rtw89_rxdesc_short_v2, used by core.c: rtw89_core_fill_txdesc_fwcmd_v2.
struct FwTxd { std::array<uint32_t, 6> words; };
static_assert(sizeof(TxBd) == 8 && offsetof(TxBd, dma) == 4);
static_assert(sizeof(RxBd) == 8 && offsetof(RxBd, dma) == 4);
static_assert(sizeof(FwTxd) == 24);

constexpr TxBd pack_txbd(uint16_t length, uint64_t address) {
    using namespace rtw89_regs;
    return {length, static_cast<uint16_t>(RTW89_PCI_TXBD_OPT_LS |
             ((address >> 26) & RTW89_PCI_TXBD_OPT_DMA_HI)),
            static_cast<uint32_t>(address)};
}

// Assemble the same MPDU payload/TXWD/WP/address-info sequence used by the
// runtime TX path.  Keeping this in the header lets the offline descriptor
// checks compare the bytes that the device actually receives.
inline std::optional<TxBd> pack_mpdu_dma(std::span<const uint8_t> frame,
                                       rtw89::TxDescInfo info, uint16_t slot,
                                       uint64_t payload_dma, uint64_t txwd_dma,
                                       std::span<uint8_t> payload,
                                       std::span<uint8_t> txwd) {
    const size_t wd_len = rtw89::txwd_size(info);
    constexpr size_t wp_len = sizeof(rtw89::PciTxWpInfo);
    constexpr size_t addr_len = sizeof(rtw89::PciTxAddrInfoV1);
    // TXBD holds eight high address bits. A v1 payload pointer holds four.
    constexpr uint64_t txbd_dma_limit = 1ull << 40;
    constexpr uint64_t addr_dma_limit = 1ull << 36;

    if (frame.empty() || frame.size() > 0x3fffu || frame.size() > payload.size() ||
        info.pkt_size != frame.size() || slot >= rtw89::kPciTxWpValid ||
        txwd_dma >= txbd_dma_limit || payload_dma >= addr_dma_limit ||
        frame.size() > addr_dma_limit - payload_dma)
        return std::nullopt;

    // The address-info helper emits at most one six-byte entry per 2044 bytes.
    const size_t addr_count = (frame.size() + rtw89::kPciAddrLenV1Max - 1) /
                              rtw89::kPciAddrLenV1Max;
    const size_t total_wd_len = wd_len + wp_len + addr_count * addr_len;
    if (addr_count > rtw89::kTxAddrInfoNrV1Max || total_wd_len > txwd.size() ||
        total_wd_len > txbd_dma_limit - txwd_dma)
        return std::nullopt;

    std::memcpy(payload.data(), frame.data(), frame.size());
    const rtw89::PciTxWpInfo wp{static_cast<uint16_t>(slot | rtw89::kPciTxWpValid), 0, 0, 0};
    std::memcpy(txwd.data() + wd_len, &wp, sizeof(wp));
    auto *addr = txwd.data() + wd_len + wp_len;
    const uint32_t addr_bytes = rtw89::fill_txaddr_info_v1(
        addr, info.pkt_size, payload_dma, info.addr_info_nr);
    if (wd_len + wp_len + addr_bytes != total_wd_len) return std::nullopt;
    rtw89::fill_txdesc_v2(info, txwd.data());
    return pack_txbd(static_cast<uint16_t>(total_wd_len), txwd_dma);
}

constexpr RxBd pack_rxbd(uint16_t size, uint64_t address) {
    return {size, static_cast<uint16_t>((address >> 26) & rtw89_regs::RTW89_PCI_RXBD_OPT_DMA_HI),
            static_cast<uint32_t>(address)};
}

constexpr FwTxd pack_fw_txd(uint16_t length, bool download) {
    // core.h: RTW89_CORE_RX_TYPE_FWDL / RTW89_CORE_RX_TYPE_H2C.
    return {{static_cast<uint32_t>(length & rtw89_regs::BE_RXD_RPKT_LEN_MASK) |
             ((download ? 14u : 13u) << 24)}};
}

constexpr std::array<REGPROXY_OP, 3> build_close_ops() {
    using namespace rtw89_regs;
    // pci_be.c: rtw89_pci_ctrl_trxdma_pcie_be and rtw89_pci_ctrl_txdma_ch_be.
    return {{{R_BE_HAXI_INIT_CFG1, B_BE_STOP_AXI_MST, 4, REGPROXY_SET_BITS, 0},
             {R_BE_HAXI_DMA_STOP1, B_BE_TX_STOP1_MASK, 4, REGPROXY_SET_BITS, 0},
             {R_BE_HAXI_INIT_CFG1, B_BE_TXDMA_EN | B_BE_RXDMA_EN, 4, REGPROXY_CLEAR_BITS, 0}}};
}

class Rtw8922a {
public:
    using Logger = std::function<void(const std::string&)>;
    using RawRxHandler = std::function<void(std::span<const uint8_t>, const rtw89::RxDescInfo&)>;
    using C2hHandler = std::function<void(std::span<const uint8_t>)>;
    enum class TxResult { Submitted, Busy, InvalidFrame, Failed };
    enum class TxPublish { Immediate, BatchData };
    // AdaptiveBulk is deliberately separate from batching: callers must opt
    // into rate changes independently of the existing producer batching.
    enum class TxRatePolicy { Fixed, AdaptiveBulk, AggregateBulk };
    explicit Rtw8922a(Logger logger);
    ~Rtw8922a();

    bool attach(std::string& error);
    bool power_on_and_efuse(std::string& error);
    bool init_dma(std::string& error);
    bool load_firmware(const std::filesystem::path& fw_dir, std::string& error);
    bool start_mac_phy(std::string& error);
    bool set_channel(rtw89::Band band, int primary, int center, int width_mhz, std::string& error);
    bool set_regulatory_domain(rtw89::mac::RegulatoryDomain domain, std::string& error);
    bool set_mac_address(const rtw89::MacAddress& mac, std::string& error,
                         const rtw89::MacAddress& bssid = rtw89::kAwdlBssid);
    bool set_monitor_rx(bool enable, std::string& error);
    bool set_mac_loopback(bool enable, std::string& error);
    bool poll_rx(rtw89::MonitorStats& stats, const rtw89::FrameHandler& frame, std::string& error,
                 const C2hHandler& c2h = {});
    bool poll_raw(const RawRxHandler& on_raw, std::string& error);
    bool poll_tx(const C2hHandler& c2h, std::string& error);
    bool note_awdl_peer_rates(const rtw89::MacAddress& peer, bool ht_rates, uint8_t vht_streams,
                             uint8_t ampdu_density = 0);
    bool begin_tx_ba(const rtw89::MacAddress& peer, uint16_t window, std::string& error);
    bool end_tx_ba(std::string& error);
    bool begin_rx_ba(const rtw89::MacAddress& peer, uint8_t tid, uint16_t ssn,
                     uint16_t window, std::string& error);
    bool end_rx_ba(uint8_t tid, std::string& error);
    bool end_all_ba(std::string& error);
    TxResult transmit(std::span<const uint8_t> frame, uint16_t data_rate, uint8_t bw, bool no_ack,
                      std::string& error, uint8_t gi_ltf = 0, uint16_t radiotap_len = 0,
                      TxPublish publish = TxPublish::Immediate,
                      TxRatePolicy rate_policy = TxRatePolicy::Fixed);
    // Publish data queued with TxPublish::BatchData.
    bool flush_tx(std::string& error);
    bool log_rx_diagnostics(std::string& error);
    bool log_tx_diagnostics(std::string_view sample, std::string& error);
    uint64_t firmware_halt_reports() const { return firmware_halt_reports_; }
    const rtw89::TxStats& tx_stats() const { return tx_stats_; }
    bool tx_idle() const { return tx_[0].releases.pending() == 0 && tx_[1].releases.pending() == 0; }
    const rtw89::MacAddress& mac_address() const { return mac_addr_; }
    std::optional<rtw89::Channel> current_channel() const { return channel_; }
    bool close(std::string& error);
    void close();

private:
    static constexpr uint16_t ring_size = rtw89::TxReleaseTracker::ring_size;
    static constexpr size_t txwd_slot_stride = 128;
    static_assert(DmaPool::kPageBytes % txwd_slot_stride == 0);
    static_assert(rtw89::kTxAmsduMaxMpduBytes <= DmaPool::kPageBytes);
    static constexpr size_t txwd_slots_per_page = DmaPool::kPageBytes / txwd_slot_stride;
    static constexpr size_t txwd_pages_per_ring = (ring_size + txwd_slots_per_page - 1) / txwd_slots_per_page;
    struct RxRing {
        DmaBuf descriptors;
        std::array<DmaBuf, ring_size> buffers{};
        rtw89::RxBdCursor cursor;
        rtw89::RxQueueAssembler packets;
    };
    struct TxRing {
        struct BulkTx {
            uint64_t generation = 0;
            bool vht = false;
            bool ampdu = false;
            bool amsdu = false;
        };
        uint8_t ch_dma = 0;
        uint32_t count_reg = 0;
        uint32_t index_reg = 0;
        uint32_t base_reg = 0;
        DmaBuf descriptors;
        std::array<DmaBuf, txwd_pages_per_ring> txwd_pages{};
        std::array<DmaBuf, ring_size> payloads{};
        rtw89::TxReleaseTracker releases;
        std::array<bool, ring_size> no_ack{};
        std::array<BulkTx, ring_size> bulk{};
    };
    struct PeerRates {
        rtw89::MacAddress address{};
        bool ht_rates = false;
        uint8_t vht_streams = 0;
        uint8_t ampdu_density = 0;
    };

    void log(const std::string& message);
    bool power_off(std::string& error);
    bool stop_dma(std::string& error);
    bool submit_command(std::span<const uint8_t> packet, bool download, std::string& error);
    bool send_h2c(const rtw89::H2cCommand& command, std::string& error);
    bool wait_for_log_ack(std::string& error);
    bool wait_for_tx_idle(const char* operation, std::string& error);
    bool publish_tx_ring(TxRing& ring, std::string& error);
    bool ensure_ba_peer(const rtw89::MacAddress& peer, std::string& error);
    bool release_unused_ba_peer(std::string& error);
    void reset_bulk_rate();
    bool bulk_frame_candidate(std::span<const uint8_t> frame,
                              const rtw89::TxDescInfo& info) const;
    void log_tx_power(const rtw89::Channel& channel, const rtw89::mac::TxPowerBeConfig& power);
    bool refresh_coex(std::string& error);
    bool service_firmware_halt(uint32_t control, std::string& error);
    bool drain_rx(rtw89::MonitorStats* stats, const rtw89::FrameHandler& frame,
                  const RawRxHandler& raw_rx, const C2hHandler& c2h, std::string& error);
    bool release_tx_rpp(const rtw89::RppInfo& rpp);

    Logger logger_;
    Rtw89Proxy proxy_;
    uint8_t cv_ = 0;
    uint8_t rfe_type_ = 0;
    uint8_t board_info_ = 0;
    uint8_t acv_ = 0;
    uint16_t aid_ = 0;
    rtw89::MacAddress mac_addr_{};
    rtw89::MacAddress bssid_ = rtw89::kAwdlBssid;
    std::array<uint8_t, 0x240> rf_efuse_{};
    std::array<uint8_t, 0x38> phycap_{};
    rtw89::FirmwareImage firmware_;
    rtw89::BeBbGain bb_gain_;
    rtw89::BeEfuseGain efuse_gain_;
    std::optional<rtw89::Channel> channel_;
    rtw89::mac::RegulatoryDomain requested_regd_ = rtw89::mac::RegulatoryDomain::Worldwide;
    rtw89::mac::RegulatoryDomain active_regd_ = rtw89::mac::RegulatoryDomain::Worldwide;
    std::chrono::steady_clock::time_point next_coex_check_{};
    uint16_t secure_selector_ = 0xffff;
    bool attached_ = false;
    bool powered_ = false;
    bool efuse_ready_ = false;
    bool dma_armed_ = false;
    bool dma_ready_ = false;
    bool fw_started_ = false;
    bool mac_phy_started_ = false;
    bool coex_started_ = false;
    bool mac_phy_ready_ = false;
    bool monitor_enabled_ = false;
    bool mac_loopback_enabled_ = false;
    std::unique_ptr<DmaPool> pool_;
    DmaBuf fw_ring_;
    std::array<TxRing, 2> tx_{};
    std::optional<rtw89::MacAddress> bulk_peer_;
    rtw89::BulkRateControl bulk_rate_;
    std::array<PeerRates, 16> peer_rates_{};
    size_t next_peer_rates_ = 0;
    std::optional<rtw89::MacAddress> ba_peer_;
    bool ba_peer_ready_ = false;
    std::array<bool, 8> rx_ba_tids_{};
    uint16_t tx_ba_window_ = 0;
    uint8_t tx_ba_density_ = 0;
    uint16_t tx_ba_min_rate_ = rtw89::HwRateV1::HtMcs0 + 4;
    DmaBuf command_buffer_;
    std::array<RxRing, 2> rx_{};
    rtw89::TxStats tx_stats_{};
    uint8_t tx_trace_action_ = 0;
    uint8_t tx_trace_group_data_ = 0;
    uint8_t tx_trace_unicast_data_ = 0;
    uint64_t firmware_halt_reports_ = 0;
    uint16_t fw_write_ = 0;
    uint8_t h2c_seq_ = 0;
};
