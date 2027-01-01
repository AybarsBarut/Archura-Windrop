// SPDX-License-Identifier: GPL-2.0-only
// Intel Wireless-AC 9560 (8086:A370) and 9260 (8086:2526), 9000-series bring-up implementation.
#include "iwm.h"

#include <windows.h>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <sstream>

#include "awdl_fcs.h"
#include "plat.h"

namespace {

constexpr uint16_t kIntelVendor = 0x8086;
constexpr uint16_t kDev9560 = 0xA370;
constexpr uint16_t kDev9260 = 0x2526;
constexpr uint16_t kDev8265 = 0x24FD;
constexpr uint64_t kDmaCeiling32Bit = 1ULL << 32;
constexpr uint64_t kDmaCeiling36Bit = 1ULL << 36;
constexpr uint32_t kFwChunkMax = 32768; /* 8 contiguous pages (<= 128 KiB FH max) */
constexpr size_t kDmaScanPages = 65536; /* 256 MiB initial scan (fast on 16 GB RAM) */
constexpr size_t kDmaMinPages = 4096;
constexpr int kDmaGrowRounds = 6;
constexpr uint32_t kTxTb0Size = 20;

std::string hex32(uint32_t v) {
  char buf[16];
  std::snprintf(buf, sizeof(buf), "0x%08X", v);
  return buf;
}

std::string hex16(uint16_t v) {
  char buf[16];
  std::snprintf(buf, sizeof(buf), "0x%04X", v);
  return buf;
}

std::string mac_str(const uint8_t m[6]) {
  char buf[24];
  std::snprintf(buf, sizeof(buf), "%02x:%02x:%02x:%02x:%02x:%02x",
                m[0], m[1], m[2], m[3], m[4], m[5]);
  return buf;
}

int primary80_ctrl_pos(uint8_t ch) {
  /* 5 GHz 80 MHz blocks: 36-48, 52-64, 100-112, 116-128, 132-144, 149-161 */
  static constexpr uint8_t kStarts[] = {36, 52, 100, 116, 132, 149};
  for (uint8_t s : kStarts) {
    if (ch == s) return IWM_PHY_VHT_CTRL_POS_2_BELOW;
    if (ch == s + 4) return IWM_PHY_VHT_CTRL_POS_1_BELOW;
    if (ch == s + 8) return IWM_PHY_VHT_CTRL_POS_1_ABOVE;
    if (ch == s + 12) return IWM_PHY_VHT_CTRL_POS_2_ABOVE;
  }
  return -1;
}

int primary40_ctrl_pos(uint8_t ch) {
  if (ch >= 1 && ch <= 7) return IWM_PHY_VHT_CTRL_POS_1_BELOW;
  if (ch >= 8 && ch <= 13) return IWM_PHY_VHT_CTRL_POS_1_ABOVE;
  /* 5 GHz 40 MHz pairs: (36,40), (44,48), (52,56), (60,64),
   * (100,104), (108,112), (116,120), (124,128), (132,136), (140,144),
   * (149,153), (157,161). Channel 165 has no 40 MHz pair. */
  static constexpr uint8_t kPairs[] = {36, 44, 52, 60, 100, 108, 116, 124, 132, 140, 149, 157};
  for (uint8_t s : kPairs) {
    if (ch == s) return IWM_PHY_VHT_CTRL_POS_1_BELOW;
    if (ch == s + 4) return IWM_PHY_VHT_CTRL_POS_1_ABOVE;
  }
  return -1;
}

size_t ieee80211_hdrlen(const uint8_t *frame, size_t len) {
  if (len < 2) return 0;
  const uint8_t fc0 = frame[0];
  const uint8_t fc1 = frame[1];
  const uint8_t type = fc0 & 0x0Cu;
  const uint8_t subtype = (fc0 >> 4) & 0x0Fu;
  if (type == 0x04) { /* Control */
    if (subtype == 0x0C || subtype == 0x0D) return 10; /* CTS/ACK */
    return 16;
  }
  size_t hlen = 24;
  if (type == 0x08) { /* Data */
    if ((fc1 & 0x03) == 0x03) hlen += 6; /* 4-addr */
    if (subtype & 0x08) hlen += 2;       /* QoS */
  }
  if ((fc1 & 0x80) && (type == 0x00 || (type == 0x08 && (subtype & 0x08)))) {
    hlen += 4; /* HT Control (Order bit) */
  }
  return hlen;
}

} // namespace

IwmDevice::IwmDevice(LogFn log_fn, IwmOptions opt)
    : _log(std::move(log_fn)),
      _opt(std::move(opt)),
      _reorder([this](const RxFrame &rf) { deliver_rx_frame(rf); }) {}

IwmDevice::~IwmDevice() { stop(); }

/* ---- Low-level MMIO / PRPH / SRAM helpers ---- */

uint32_t IwmDevice::rd(uint32_t off) {
  const uint64_t t0 = now_us();
  const uint32_t v = _proxy.read32(off);
  _io_rd_us += now_us() - t0;
  _io_rd_n++;
  return v;
}
void IwmDevice::wr(uint32_t off, uint32_t val) {
  const uint64_t t0 = now_us();
  _proxy.write32(off, val);
  _io_wr_us += now_us() - t0;
  _io_wr_n++;
}
void IwmDevice::wr8(uint32_t off, uint8_t val) { _proxy.write8(off, val); }
void IwmDevice::setb(uint32_t off, uint32_t bits) { _proxy.set_bits(off, bits); }
void IwmDevice::clrb(uint32_t off, uint32_t bits) { _proxy.clear_bits(off, bits); }

bool IwmDevice::poll_bit(uint32_t off, uint32_t bits, uint32_t mask, unsigned timeout_us) {
  constexpr unsigned kStepUs = 10;
  for (unsigned t = 0; t <= timeout_us; t += kStepUs) {
    if ((rd(off) & mask) == (bits & mask)) return true;
    delay_us(kStepUs);
  }
  return false;
}

bool IwmDevice::nic_lock() {
  if (_nic_locks > 0) {
    _nic_locks++;
    return true;
  }
  setb(IWM_CSR_GP_CNTRL, IWM_CSR_GP_CNTRL_REG_FLAG_MAC_ACCESS_REQ);
  delay_us(2);
  if (poll_bit(IWM_CSR_GP_CNTRL, IWM_CSR_GP_CNTRL_REG_VAL_MAC_ACCESS_EN,
               IWM_CSR_GP_CNTRL_REG_FLAG_MAC_CLOCK_READY |
                   IWM_CSR_GP_CNTRL_REG_FLAG_GOING_TO_SLEEP,
               150000)) {
    _nic_locks++;
    return true;
  }
  _log("ERR: nic_lock failed (CSR_GP_CNTRL=" + hex32(rd(IWM_CSR_GP_CNTRL)) + ")");
  return false;
}

void IwmDevice::nic_unlock() {
  if (_nic_locks > 0 && --_nic_locks == 0) {
    clrb(IWM_CSR_GP_CNTRL, IWM_CSR_GP_CNTRL_REG_FLAG_MAC_ACCESS_REQ);
  }
}

uint32_t IwmDevice::read_prph(uint32_t addr) {
  std::vector<RegOp> ops{
      {IWM_HBUS_TARG_PRPH_RADDR, (addr & 0x000FFFFFu) | (3u << 24), 1},
      {IWM_HBUS_TARG_PRPH_RDAT, 0, 0},
  };
  return _proxy.batch(ops) ? ops[1].value : 0xFFFFFFFFu;
}

void IwmDevice::write_prph(uint32_t addr, uint32_t val) {
  std::vector<RegOp> ops{
      {IWM_HBUS_TARG_PRPH_WADDR, (addr & 0x000FFFFFu) | (3u << 24), 1},
      {IWM_HBUS_TARG_PRPH_WDAT, val, 1},
  };
  _proxy.batch(ops);
}

void IwmDevice::write_prph64(uint32_t addr, uint64_t val) {
  write_prph(addr, static_cast<uint32_t>(val & 0xFFFFFFFFu));
  write_prph(addr + 4, static_cast<uint32_t>(val >> 32));
}

uint32_t IwmDevice::read_prph_unlocked(uint32_t addr) { return read_prph(addr); }
void IwmDevice::write_prph_unlocked(uint32_t addr, uint32_t val) { write_prph(addr, val); }

void IwmDevice::set_bits_prph(uint32_t addr, uint32_t bits) {
  if (nic_lock()) {
    write_prph(addr, read_prph(addr) | bits);
    nic_unlock();
  }
}

void IwmDevice::clear_bits_prph(uint32_t addr, uint32_t bits) {
  if (nic_lock()) {
    write_prph(addr, read_prph(addr) & ~bits);
    nic_unlock();
  }
}

bool IwmDevice::write_mem(uint32_t addr, const uint32_t *vals, unsigned dwords) {
  if (!nic_lock()) return false;
  wr(IWM_HBUS_TARG_MEM_WADDR, addr);
  for (unsigned i = 0; i < dwords; i++) {
    wr(IWM_HBUS_TARG_MEM_WDAT, vals ? vals[i] : 0u);
  }
  nic_unlock();
  return true;
}

bool IwmDevice::read_mem(uint32_t addr, void *out, unsigned dwords) {
  if (!nic_lock()) return false;
  wr(IWM_HBUS_TARG_MEM_RADDR, addr);
  auto *dst = reinterpret_cast<uint32_t *>(out);
  for (unsigned i = 0; i < dwords; i++) {
    dst[i] = rd(IWM_HBUS_TARG_MEM_RDAT);
  }
  nic_unlock();
  return true;
}

/* ---- Hardware Power / Reset / Interrupt Control ---- */

bool IwmDevice::set_hw_ready() {
  setb(IWM_CSR_HW_IF_CONFIG_REG, IWM_CSR_HW_IF_CONFIG_REG_BIT_NIC_READY);
  const bool ready = poll_bit(IWM_CSR_HW_IF_CONFIG_REG,
                              IWM_CSR_HW_IF_CONFIG_REG_BIT_NIC_READY,
                              IWM_CSR_HW_IF_CONFIG_REG_BIT_NIC_READY, 50);
  if (ready) {
    setb(IWM_CSR_MBOX_SET_REG, IWM_CSR_MBOX_SET_REG_OS_ALIVE);
  }
  return ready;
}

bool IwmDevice::prepare_card_hw() {
  if (set_hw_ready()) return true;
  setb(IWM_CSR_DBG_LINK_PWR_MGMT_REG, IWM_CSR_RESET_LINK_PWR_MGMT_DISABLED);
  delay_us(1000);
  for (int ntries = 0; ntries < 10; ntries++) {
    setb(IWM_CSR_HW_IF_CONFIG_REG, IWM_CSR_HW_IF_CONFIG_REG_PREPARE);
    for (int t = 0; t < 150000; t += 200) {
      if (set_hw_ready()) return true;
      delay_us(200);
    }
    delay_us(25000);
  }
  return false;
}

bool IwmDevice::clear_persistence_bit() {
  const uint32_t hpm = read_prph_unlocked(IWM_HPM_DEBUG);
  if (hpm != 0xA5A5A5A0u && (hpm & IWM_HPM_PERSISTENCE_BIT)) {
    const uint32_t wprot = read_prph_unlocked(IWM_PREG_PRPH_WPROT_9000);
    if (wprot & IWM_PREG_WFPM_ACCESS) {
      _log("ERR: cannot clear persistence bit (WFPM write-protected)");
      return false;
    }
    write_prph_unlocked(IWM_HPM_DEBUG, hpm & ~IWM_HPM_PERSISTENCE_BIT);
    _log("Cleared HPM persistence bit");
  }
  return true;
}

void IwmDevice::sw_reset() {
  wr(IWM_CSR_RESET, IWM_CSR_RESET_REG_FLAG_SW_RESET);
  delay_us(5000);
}

bool IwmDevice::apm_init() {
  setb(IWM_CSR_GIO_CHICKEN_BITS, IWM_CSR_GIO_CHICKEN_BITS_REG_BIT_L1A_NO_L0S_RX);
  setb(IWM_CSR_DBG_HPET_MEM_REG, IWM_CSR_DBG_HPET_MEM_REG_VAL);
  setb(IWM_CSR_HW_IF_CONFIG_REG, IWM_CSR_HW_IF_CONFIG_REG_BIT_HAP_WAKE_L1A);
  setb(IWM_CSR_GIO_REG, IWM_CSR_GIO_REG_VAL_L0S_DISABLED);

  setb(IWM_CSR_GP_CNTRL, IWM_CSR_GP_CNTRL_REG_FLAG_INIT_DONE);
  if (!poll_bit(IWM_CSR_GP_CNTRL, IWM_CSR_GP_CNTRL_REG_FLAG_MAC_CLOCK_READY,
                IWM_CSR_GP_CNTRL_REG_FLAG_MAC_CLOCK_READY, 25000)) {
    _log("ERR: apm_init timeout waiting for MAC_CLOCK_READY (GP_CNTRL=" +
         hex32(rd(IWM_CSR_GP_CNTRL)) + ")");
    return false;
  }
  return true;
}

void IwmDevice::apm_stop() {
  setb(IWM_CSR_DBG_LINK_PWR_MGMT_REG, IWM_CSR_RESET_LINK_PWR_MGMT_DISABLED);
  setb(IWM_CSR_HW_IF_CONFIG_REG,
       IWM_CSR_HW_IF_CONFIG_REG_PREPARE | IWM_CSR_HW_IF_CONFIG_REG_ENABLE_PME);
  delay_us(1000);
  clrb(IWM_CSR_DBG_LINK_PWR_MGMT_REG, IWM_CSR_RESET_LINK_PWR_MGMT_DISABLED);
  delay_us(5000);

  setb(IWM_CSR_RESET, IWM_CSR_RESET_REG_FLAG_STOP_MASTER);
  if (!poll_bit(IWM_CSR_RESET, IWM_CSR_RESET_REG_FLAG_MASTER_DISABLED,
                IWM_CSR_RESET_REG_FLAG_MASTER_DISABLED, 1000)) {
    _log("WARN: timeout waiting for STOP_MASTER / MASTER_DISABLED");
  }
  clrb(IWM_CSR_GP_CNTRL, IWM_CSR_GP_CNTRL_REG_FLAG_INIT_DONE);
}

void IwmDevice::disable_interrupts() {
  wr(IWM_CSR_INT_MASK, 0);
  wr(IWM_CSR_INT, 0xFFFFFFFFu);
  wr(IWM_CSR_FH_INT_STATUS, 0xFFFFFFFFu);
}

void IwmDevice::enable_interrupts() {
  wr(IWM_CSR_INT_MASK, IWM_CSR_INI_SET_MASK);
}

void IwmDevice::enable_fwload_interrupt() {
  wr(IWM_CSR_INT_MASK, IWM_CSR_INT_BIT_FH_TX);
}

void IwmDevice::arm_close_ops() {
  /* Safety net: if this process crashes or exits unexpectedly, RegProxy replays
   * these writes in kernel/UMDF before closing the device handle so the card
   * halts all DMA into freed host RAM immediately! */
  std::vector<RegOp> ops{
      {IWM_CSR_INT_MASK, 0, 1},
      {IWM_CSR_RESET, IWM_CSR_RESET_REG_FLAG_STOP_MASTER, 2},
      {IWM_CSR_RESET, IWM_CSR_RESET_REG_FLAG_SW_RESET, 1},
      {IWM_CSR_GP_CNTRL, IWM_CSR_GP_CNTRL_REG_FLAG_INIT_DONE | IWM_CSR_GP_CNTRL_REG_FLAG_MAC_ACCESS_REQ, 3},
  };
  if (!_proxy.set_close_ops(ops)) {
    _log("WARN: failed to arm RegProxy close ops");
  }
}

bool IwmDevice::start_hw(std::string &error) {
  if (!prepare_card_hw()) {
    error = "prepare_card_hw failed";
    return false;
  }
  if (!iwm_is_8265(_proxy.device()) && !clear_persistence_bit()) {
    error = "clear_persistence_bit failed";
    return false;
  }
  sw_reset();
  if (!apm_init()) {
    error = "apm_init failed";
    return false;
  }
  /* 9000-series defaults to MSI-X; force legacy MSI/CSR_INT mode for clean MMIO polling. */
  if (!iwm_is_8265(_proxy.device()) && nic_lock()) {
    write_prph(IWM_UREG_CHICK, IWM_UREG_CHICK_MSI_ENABLE);
    nic_unlock();
  }
  disable_interrupts();
  setb(IWM_CSR_GP_CNTRL, IWM_CSR_GP_CNTRL_REG_FLAG_RFKILL_WAKE_L1A_EN);
  _rfkill = (rd(IWM_CSR_GP_CNTRL) & IWM_CSR_GP_CNTRL_REG_FLAG_HW_RF_KILL_SW) == 0;
  return true;
}

void IwmDevice::stop_device() {
  if (!_proxy.is_open()) return;
  disable_interrupts();

  if (nic_lock()) {
    write_prph(IWM_SCD_TXFACT, 0);
    for (uint32_t ch = 0; ch < IWM_FH_TCSR_CHNL_NUM; ch++) {
      wr(IWM_FH_TCSR_CHNL_TX_CONFIG_REG(ch), 0);
      for (int i = 0; i < 200; i++) {
        if (rd(IWM_FH_TSSR_TX_STATUS_REG) & IWM_FH_TSSR_TX_STATUS_REG_MSK_CHNL_IDLE(ch)) break;
        delay_us(20);
      }
    }
    if (iwm_uses_legacy_rx(_proxy.device())) {
      wr(IWM_FH_MEM_RCSR_CHNL0_CONFIG_REG, 0);
      bool rx_idle = false;
      for (int i = 0; i < 1000; i++) {
        if (rd(IWM_FH_MEM_RSSR_RX_STATUS_REG) &
            IWM_FH_RSSR_CHNL0_RX_STATUS_CHNL_IDLE) {
          rx_idle = true;
          break;
        }
        delay_us(10);
      }
      if (!rx_idle) _log("WARN: legacy RX DMA did not become idle before reset");
    } else {
      /* Disable MQ-RX RFH DMA */
      write_prph(IWM_RFH_RXF_DMA_CFG, 0);
      for (int i = 0; i < 1000; i++) {
        if (read_prph(IWM_RFH_GEN_STATUS) & IWM_RXF_DMA_IDLE) break;
        delay_us(10);
      }
    }
    nic_unlock();
  }

  clrb(IWM_CSR_GP_CNTRL, IWM_CSR_GP_CNTRL_REG_FLAG_MAC_ACCESS_REQ);
  _nic_locks = 0;

  apm_stop();
  sw_reset();

  reset_rx_ring();
  reset_tx_ring(_cmdq);
  reset_tx_ring(_auxq);
  reset_tx_ring(_monq);
  reset_tx_ring(_aggq);
  reset_tx_ring(_sta_aggq);
  for (auto &r : _sta_q) reset_tx_ring(r);

  disable_interrupts();
  prepare_card_hw();
}

void IwmDevice::nic_config() {
  const uint8_t radio_type = (_fw.phy_config & IWM_FW_PHY_CFG_RADIO_TYPE) >> IWM_FW_PHY_CFG_RADIO_TYPE_POS;
  const uint8_t radio_step = (_fw.phy_config & IWM_FW_PHY_CFG_RADIO_STEP) >> IWM_FW_PHY_CFG_RADIO_STEP_POS;
  const uint8_t radio_dash = (_fw.phy_config & IWM_FW_PHY_CFG_RADIO_DASH) >> IWM_FW_PHY_CFG_RADIO_DASH_POS;

  uint32_t reg_val = 0;
  reg_val |= iwm_hw_rev_step(_hw_rev) << IWM_CSR_HW_IF_CONFIG_REG_POS_MAC_STEP;
  reg_val |= iwm_hw_rev_dash(_hw_rev) << IWM_CSR_HW_IF_CONFIG_REG_POS_MAC_DASH;
  reg_val |= uint32_t(radio_type) << IWM_CSR_HW_IF_CONFIG_REG_POS_PHY_TYPE;
  reg_val |= uint32_t(radio_step) << IWM_CSR_HW_IF_CONFIG_REG_POS_PHY_STEP;
  reg_val |= uint32_t(radio_dash) << IWM_CSR_HW_IF_CONFIG_REG_POS_PHY_DASH;

  const uint32_t mask = IWM_CSR_HW_IF_CONFIG_REG_MSK_MAC_DASH |
                        IWM_CSR_HW_IF_CONFIG_REG_MSK_MAC_STEP |
                        IWM_CSR_HW_IF_CONFIG_REG_MSK_PHY_STEP |
                        IWM_CSR_HW_IF_CONFIG_REG_MSK_PHY_DASH |
                        IWM_CSR_HW_IF_CONFIG_REG_MSK_PHY_TYPE |
                        IWM_CSR_HW_IF_CONFIG_REG_BIT_RADIO_SI |
                        IWM_CSR_HW_IF_CONFIG_REG_BIT_MAC_SI;

  uint32_t val = rd(IWM_CSR_HW_IF_CONFIG_REG);
  val = (val & ~mask) | reg_val;
  wr(IWM_CSR_HW_IF_CONFIG_REG, val);
}

bool IwmDevice::nic_rx_mq_init() {
  reset_rx_ring();

  /* Populate all 512 free descriptor entries with 64-bit physical addresses */
  auto *free_descs = reinterpret_cast<uint64_t *>(_rx_free.va);
  for (unsigned i = 0; i < IWM_RX_MQ_RING_COUNT; i++) {
    free_descs[i] = htole64(_rx_bufs[i].pa);
  }
  MemoryBarrier();

  if (!nic_lock()) return false;

  write_prph(IWM_RFH_RXF_DMA_CFG, 0);
  write_prph(IWM_RFH_RXF_RXQ_ACTIVE, 0);

  write_prph64(IWM_RFH_Q0_FRBDCB_BA_LSB, _rx_free.pa);
  write_prph64(IWM_RFH_Q0_URBDCB_BA_LSB, _rx_used.pa);
  write_prph64(IWM_RFH_Q0_URBD_STTS_WPTR_LSB, _rx_stat.pa);
  write_prph(IWM_RFH_Q0_FRBDCB_WIDX, 0);
  write_prph(IWM_RFH_Q0_FRBDCB_RIDX, 0);
  write_prph(IWM_RFH_Q0_URBDCB_WIDX, 0);

  /* Queue 0 only. RB chunk size: 64B behind the CNVi, 128B on the discrete PCIe card (iwlwifi). */
  write_prph(IWM_RFH_RXF_DMA_CFG,
             IWM_RFH_DMA_EN_ENABLE_VAL |
             IWM_RFH_RXF_DMA_RB_SIZE_4K |
             IWM_RFH_RXF_DMA_MIN_RB_4_8 |
             IWM_RFH_RXF_DMA_DROP_TOO_LARGE_MASK |
             IWM_RFH_RXF_DMA_RBDCB_SIZE_512);

  write_prph(IWM_RFH_GEN_CFG,
             IWM_RFH_GEN_CFG_RFH_DMA_SNOOP |
             IWM_RFH_GEN_CFG_SERVICE_DMA_SNOOP |
             (iwm_is_discrete(_proxy.device()) ? IWM_RFH_GEN_CFG_RB_CHUNK_SIZE_128
                                               : IWM_RFH_GEN_CFG_RB_CHUNK_SIZE_64));

  const uint32_t enabled = ((1u << 0) << 16) | (1u << 0);
  write_prph(IWM_RFH_RXF_RXQ_ACTIVE, enabled);

  nic_unlock();

  wr8(IWM_CSR_INT_COALESCING, IWM_HOST_INT_TIMEOUT_DEF);
  _last_rx_doorbell = (IWM_RX_MQ_RING_COUNT - 1) & ~7u;
  wr(IWM_RFH_Q0_FRBDCB_WIDX_TRG, _last_rx_doorbell);
  return true;
}

bool IwmDevice::nic_rx_legacy_init() {
  reset_rx_ring();

  auto *free_descs = reinterpret_cast<uint32_t *>(_rx_free.va);
  for (unsigned i = 0; i < IWM_RX_LEGACY_RING_COUNT; i++) {
    free_descs[i] = htole32(static_cast<uint32_t>(_rx_bufs[i].pa >> 8));
  }
  MemoryBarrier();

  if (!nic_lock()) return false;

  wr(IWM_FH_MEM_RCSR_CHNL0_CONFIG_REG, 0);
  wr(IWM_FH_MEM_RCSR_CHNL0_RBDCB_WPTR, 0);
  wr(IWM_FH_MEM_RCSR_CHNL0_FLUSH_RB_REQ, 0);
  wr(IWM_FH_RSCSR_CHNL0_RDPTR, 0);
  wr(IWM_FH_RSCSR_CHNL0_RBDCB_WPTR_REG, 0);
  wr(IWM_FH_RSCSR_CHNL0_RBDCB_BASE_REG, static_cast<uint32_t>(_rx_free.pa >> 8));
  wr(IWM_FH_RSCSR_CHNL0_STTS_WPTR_REG, static_cast<uint32_t>(_rx_stat.pa >> 4));
  wr(IWM_FH_MEM_RCSR_CHNL0_CONFIG_REG,
     IWM_FH_RCSR_RX_CONFIG_CHNL_EN_ENABLE_VAL |
         IWM_FH_RCSR_CHNL0_RX_IGNORE_RXF_EMPTY |
         IWM_FH_RCSR_CHNL0_RX_CONFIG_IRQ_DEST_INT_HOST_VAL |
         (IWM_RX_RB_TIMEOUT << IWM_FH_RCSR_RX_CONFIG_REG_IRQ_RBTH_POS) |
         IWM_FH_RCSR_RX_CONFIG_REG_VAL_RB_SIZE_4K |
         (8u << IWM_FH_RCSR_RX_CONFIG_RBDCB_SIZE_POS));
  wr8(IWM_CSR_INT_COALESCING, IWM_HOST_INT_TIMEOUT_DEF);

  nic_unlock();

  _last_rx_doorbell = 8;
  wr(IWM_FH_RSCSR_CHNL0_WPTR, _last_rx_doorbell);
  return true;
}

bool IwmDevice::nic_tx_init() {
  if (!nic_lock()) return false;

  write_prph(IWM_SCD_TXFACT, 0);
  wr(IWM_FH_KW_MEM_ADDR_REG, static_cast<uint32_t>(_kw_dma.pa >> 4));

  for (uint32_t q = 0; q < IWM_MAX_QUEUES; q++) {
    uint64_t pa = 0;
    if (q == _cmdq.qid) pa = _cmdq.desc.pa;
    else if (q == _auxq.qid) pa = _auxq.desc.pa;
    else if (q == _monq.qid) pa = _monq.desc.pa;
    else if (q == _aggq.qid) pa = _aggq.desc.pa;
    else if (q == _sta_aggq.qid) pa = _sta_aggq.desc.pa;
    /* STA mgmt queues 5..8 (DQA): without their CBBC TFD base the 9560 FW
     * cannot fetch the TFD for AUTH/ASSOC and stalls TX + command path. */
    else if (q >= IWM_DQA_MIN_MGMT_QUEUE &&
             q < IWM_DQA_MIN_MGMT_QUEUE + IWM_DQA_NUM_MGMT_QUEUES)
      pa = _sta_q[q - IWM_DQA_MIN_MGMT_QUEUE].desc.pa;
    wr(IWM_FH_MEM_CBBC_QUEUE(q), static_cast<uint32_t>(pa >> 8));
  }

  set_bits_prph(IWM_SCD_GP_CTRL,
                IWM_SCD_GP_CTRL_AUTO_ACTIVE_MODE | IWM_SCD_GP_CTRL_ENABLE_31_QUEUES);

  nic_unlock();
  return true;
}

bool IwmDevice::nic_init() {
  if (!apm_init()) return false;
  nic_config();
  if (iwm_uses_legacy_rx(_proxy.device())) {
    if (!nic_rx_legacy_init()) return false;
  } else if (!nic_rx_mq_init()) {
    return false;
  }
  if (!nic_tx_init()) return false;
  setb(IWM_CSR_MAC_SHADOW_REG_CTRL, 0x800FFFFFu);
  return true;
}

/* ---- DMA Ring Allocation ---- */

bool IwmDevice::alloc_tx_ring(TxRing &ring, uint8_t qid, bool with_payload_bufs) {
  ring.qid = qid;
  ring.cur = 0;
  ring.tail = 0;
  ring.queued = 0;
  ring.desc = _dma.alloc(IWM_TX_RING_COUNT * sizeof(iwm_tfd), 256);
  if (!ring.desc) return false;
  for (unsigned i = 0; i < IWM_TX_RING_COUNT; i++) {
    ring.cmd_buf[i] = _dma.alloc(sizeof(iwm_device_cmd), 16);
    if (!ring.cmd_buf[i]) return false;
    if (with_payload_bufs) {
      ring.tx_payload[i] = _dma.alloc_page();
      if (!ring.tx_payload[i]) return false;
    }
  }
  return true;
}

void IwmDevice::reset_tx_ring(TxRing &ring) {
  if (ring.desc) std::memset(ring.desc.va, 0, ring.desc.size);
  ring.cur = 0;
  ring.tail = 0;
  ring.queued = 0;
}

void IwmDevice::reset_rx_ring() {
  _rx_cur = 0;
  _last_rx_doorbell = 0;
  _last_rx_phy_info = {};
  _last_rx_phy_valid = false;
  if (_rx_stat) std::memset(_rx_stat.va, 0, sizeof(iwm_rb_status));
  if (_rx_used) std::memset(_rx_used.va, 0, _rx_used.size);
  const unsigned ring_count = iwm_uses_legacy_rx(_proxy.device())
                                  ? IWM_RX_LEGACY_RING_COUNT
                                  : IWM_RX_MQ_RING_COUNT;
  for (unsigned i = 0; i < ring_count; i++) {
    if (_rx_bufs[i]) std::memset(_rx_bufs[i].va, 0, 16);
  }
}

bool IwmDevice::alloc_rings(std::string &error) {
  if (!enable_lock_memory_privilege()) {
    _log("WARN: SeLockMemoryPrivilege could not be enabled (trying AWE anyway)");
  }
  if (!_dma.init(kDmaScanPages, kDmaMinPages, error, kDmaCeiling32Bit)) {
    _log("WARN: <4GiB DMA init failed (" + error + "), falling back to <64GiB");
    error.clear();
    if (!_dma.init(kDmaScanPages, kDmaMinPages, error, kDmaCeiling36Bit)) {
      return false;
    }
  }

  /* Compute multi-page contiguous runs we need (max single run is ONLY 8 pages = 32 KiB!) */
  const auto pages_of = [](size_t b) { return (b + DmaPool::kPageBytes - 1) / DmaPool::kPageBytes; };
  std::vector<size_t> need;
  need.push_back(pages_of(kFwChunkMax));                                  /* 8 pages: fw_dma */
  need.push_back(pages_of(IWM_MAX_QUEUES * sizeof(iwm_agn_scd_bc_tbl)));  /* 5 pages: sched_dma */
  need.push_back(pages_of(IWM_TX_RING_COUNT * sizeof(iwm_tfd)));          /* 8 pages: cmdq desc */
  need.push_back(pages_of(IWM_TX_RING_COUNT * sizeof(iwm_tfd)));          /* 8 pages: auxq desc */
  need.push_back(pages_of(IWM_TX_RING_COUNT * sizeof(iwm_tfd)));          /* 8 pages: monq desc */
  need.push_back(pages_of(IWM_TX_RING_COUNT * sizeof(iwm_tfd)));          /* 8 pages: aggq desc */
  need.push_back(pages_of(IWM_TX_RING_COUNT * sizeof(iwm_tfd)));          /* 8 pages: sta aggq desc */
  for (unsigned i = 0; i < IWM_AC_NUM; i++)
    need.push_back(pages_of(IWM_TX_RING_COUNT * sizeof(iwm_tfd)));        /* 8 pages: sta mgmt q desc */

  if (_fw.paging_mem_size > 0) {
    const uint32_t npages = _fw.paging_mem_size / IWM_FW_PAGING_SIZE;
    if (npages == 0) {
      error = "invalid FW paging size (< 4096 B)";
      return false;
    }
    _num_paging_blk = ((npages - 1) / IWM_NUM_OF_PAGE_PER_GROUP) + 1;
    if (_num_paging_blk >= IWM_NUM_OF_FW_PAGING_BLOCKS) {
      error = "FW paging block count exceeds hardware limit";
      return false;
    }
    _num_pages_last_blk = npages - IWM_NUM_OF_PAGE_PER_GROUP * (_num_paging_blk - 1);
    for (uint32_t i = 0; i < _num_paging_blk; i++) {
      need.push_back(pages_of(IWM_PAGING_BLOCK_SIZE)); /* 8 pages per 32 KiB paging block */
    }
  }

  for (int round = 0; round < kDmaGrowRounds && !_dma.fits(need); round++) {
    std::string why;
    if (!_dma.grow(kDmaScanPages, why)) {
      _log("DMA grow stopped: " + why);
      break;
    }
  }

  _log("DMA pool: locked " + std::to_string(_dma.pages_locked()) + " pages (<64GiB), longest run " +
       std::to_string(_dma.longest_run()) + " pages, runs_of(8)=" + std::to_string(_dma.runs_of(8)));

  if (!_dma.reserve_runs(need)) {
    error = "insufficient contiguous 36-bit DMA runs (need " + std::to_string(need.size()) + " runs up to 8 pages)";
    return false;
  }

  _fw_dma = _dma.alloc(kFwChunkMax, 4096);
  _sched_dma = _dma.alloc(IWM_MAX_QUEUES * sizeof(iwm_agn_scd_bc_tbl), 1024);
  _kw_dma = _dma.alloc_page();
  _large_cmd_dma = _dma.alloc_page();

  _rx_free = _dma.alloc(IWM_RX_MQ_RING_COUNT * sizeof(uint64_t), 256);
  _rx_used = _dma.alloc(IWM_RX_MQ_RING_COUNT * sizeof(uint32_t), 256);
  _rx_stat = _dma.alloc(sizeof(iwm_rb_status), 16);
  if (!_fw_dma || !_sched_dma || !_kw_dma || !_large_cmd_dma || !_rx_free || !_rx_used || !_rx_stat) {
    error = "failed to allocate core DMA buffers";
    return false;
  }
  for (unsigned i = 0; i < IWM_RX_MQ_RING_COUNT; i++) {
    _rx_bufs[i] = _dma.alloc_page();
    if (!_rx_bufs[i]) {
      error = "failed to allocate 512 RX pages";
      return false;
    }
  }

  if (!alloc_tx_ring(_cmdq, _cmdqid, false) ||
      !alloc_tx_ring(_auxq, _auxqid, false) ||
      !alloc_tx_ring(_monq, _monqid, true) ||
      !alloc_tx_ring(_aggq, _aggqid, true) ||
      !alloc_tx_ring(_sta_aggq, _sta_aggqid, true)) {
    error = "failed to allocate TX rings";
    return false;
  }
  for (unsigned i = 0; i < IWM_AC_NUM; i++) {
    if (!alloc_tx_ring(_sta_q[i], static_cast<uint8_t>(IWM_DQA_MIN_MGMT_QUEUE + i), true)) {
      error = "failed to allocate STA mgmt TX rings";
      return false;
    }
  }

  if (_num_paging_blk > 0) {
    _paging_blocks.resize(_num_paging_blk + 1);
    _paging_blocks[0] = _dma.alloc_page(); /* 4 KiB CSS */
    if (!_paging_blocks[0]) {
      error = "failed to allocate FW paging CSS block";
      return false;
    }
    for (uint32_t i = 1; i <= _num_paging_blk; i++) {
      _paging_blocks[i] = _dma.alloc(IWM_PAGING_BLOCK_SIZE, 4096);
      if (!_paging_blocks[i]) {
        error = "failed to allocate FW paging 32K block #" + std::to_string(i);
        return false;
      }
    }
  }

  _dma.trim();
  _log("DMA trimmed: keeping " + std::to_string(_dma.pages_used()) + " pages (" +
       std::to_string((_dma.pages_used() * 4) / 1024) + " MiB), sched_pa=" + hex32(uint32_t(_sched_dma.pa)));
  return true;
}

void IwmDevice::update_sched(uint8_t qid, uint16_t cur, uint8_t sta_id, uint16_t len) {
  auto *tbl = reinterpret_cast<iwm_agn_scd_bc_tbl *>(_sched_dma.va);
  const uint16_t bc = iwm_scd_bc_entry(sta_id, len);
  tbl[qid].tfd_offset[cur] = bc;
  if (cur < IWM_TFD_QUEUE_SIZE_BC_DUP) {
    tbl[qid].tfd_offset[IWM_TFD_QUEUE_SIZE_MAX + cur] = bc;
  }
  MemoryBarrier();
}

void IwmDevice::reset_sched(uint8_t qid, uint16_t idx, uint8_t sta_id) {
  auto *tbl = reinterpret_cast<iwm_agn_scd_bc_tbl *>(_sched_dma.va);
  const uint16_t val = iwm_scd_bc_reset(sta_id);
  tbl[qid].tfd_offset[idx] = val;
  if (idx < IWM_TFD_QUEUE_SIZE_BC_DUP) {
    tbl[qid].tfd_offset[IWM_TFD_QUEUE_SIZE_MAX + idx] = val;
  }
  MemoryBarrier();
}

/* ---- Firmware Chunk DMA & 8000/9000 Dual-CPU Boot ---- */

bool IwmDevice::load_chunk(uint32_t dst_addr, const uint8_t *data, uint32_t len) {
  std::memcpy(_fw_dma.va, data, len);
  MemoryBarrier();

  const bool extended = (dst_addr >= IWM_FW_MEM_EXTENDED_START && dst_addr <= IWM_FW_MEM_EXTENDED_END);
  if (extended) set_bits_prph(IWM_LMPM_CHICK, IWM_LMPM_CHICK_EXTENDED_ADDR_SPACE);

  _fw_chunk_done = false;
  if (!nic_lock()) {
    if (extended) clear_bits_prph(IWM_LMPM_CHICK, IWM_LMPM_CHICK_EXTENDED_ADDR_SPACE);
    return false;
  }

  wr(IWM_FH_TCSR_CHNL_TX_CONFIG_REG(IWM_FH_SRVC_CHNL), IWM_FH_TCSR_TX_CONFIG_REG_VAL_DMA_CHNL_PAUSE);
  wr(IWM_FH_SRVC_CHNL_SRAM_ADDR_REG(IWM_FH_SRVC_CHNL), dst_addr);
  wr(IWM_FH_TFDIB_CTRL0_REG(IWM_FH_SRVC_CHNL), static_cast<uint32_t>(_fw_dma.pa & 0xFFFFFFFFu));
  wr(IWM_FH_TFDIB_CTRL1_REG(IWM_FH_SRVC_CHNL),
     (uint32_t(iwm_get_dma_hi_addr(_fw_dma.pa)) << IWM_FH_MEM_TFDIB_REG1_ADDR_BITSHIFT) | len);
  wr(IWM_FH_TCSR_CHNL_TX_BUF_STS_REG(IWM_FH_SRVC_CHNL),
     (1u << IWM_FH_TCSR_CHNL_TX_BUF_STS_REG_POS_TB_NUM) |
     (1u << IWM_FH_TCSR_CHNL_TX_BUF_STS_REG_POS_TB_IDX) |
     IWM_FH_TCSR_CHNL_TX_BUF_STS_REG_VAL_TFDB_VALID);
  wr(IWM_FH_TCSR_CHNL_TX_CONFIG_REG(IWM_FH_SRVC_CHNL),
     IWM_FH_TCSR_TX_CONFIG_REG_VAL_DMA_CHNL_ENABLE |
     IWM_FH_TCSR_TX_CONFIG_REG_VAL_DMA_CREDIT_DISABLE |
     IWM_FH_TCSR_TX_CONFIG_REG_VAL_CIRQ_HOST_ENDTFD);

  nic_unlock();

  _intr_poll = true;
  const bool ok = wait_for([&] { return _fw_chunk_done; }, 1000);
  _intr_poll = false;
  if (extended) clear_bits_prph(IWM_LMPM_CHICK, IWM_LMPM_CHICK_EXTENDED_ADDR_SPACE);

  if (!ok) {
    _log("ERR: FW chunk timeout dst=" + hex32(dst_addr) + " len=" + std::to_string(len) +
         " CSR_INT=" + hex32(rd(IWM_CSR_INT)) + " FH_INT=" + hex32(rd(IWM_CSR_FH_INT_STATUS)));
  }
  return ok;
}

bool IwmDevice::load_sect(uint32_t dst_addr, const uint8_t *data, uint32_t len) {
  for (uint32_t off = 0; off < len; off += kFwChunkMax) {
    const uint32_t n = std::min<uint32_t>(kFwChunkMax, len - off);
    if (!load_chunk(dst_addr + off, data + off, n)) return false;
  }
  return true;
}

bool IwmDevice::load_cpu_sections(const std::vector<IwmFwSect> &sects, int cpu, size_t &idx) {
  const int shift = (cpu == 1) ? 0 : 16;
  uint32_t sec_num = 1;
  if (cpu == 1) idx = 0;
  else idx++;

  for (; idx < sects.size(); idx++) {
    const auto &s = sects[idx];
    if (!s.data || s.devoff == IWM_CPU1_CPU2_SEPARATOR_SECTION ||
        s.devoff == IWM_PAGING_SEPARATOR_SECTION) {
      break;
    }
    if (!load_sect(s.devoff, s.data, s.len)) return false;
    if (!nic_lock()) return false;
    const uint32_t val = rd(IWM_FH_UCODE_LOAD_STATUS) | (sec_num << shift);
    wr(IWM_FH_UCODE_LOAD_STATUS, val);
    sec_num = (sec_num << 1) | 1u;
    nic_unlock();
  }

  if (!nic_lock()) return false;
  wr(IWM_FH_UCODE_LOAD_STATUS, (cpu == 1) ? 0x0000FFFFu : 0xFFFFFFFFu);
  nic_unlock();
  return true;
}

bool IwmDevice::load_ucode_wait_alive(IwmUcodeType type, std::string &error) {
  const char *tname = (type == IwmUcodeType::Init) ? "INIT" : "REGULAR";
  const auto &sects = (type == IwmUcodeType::Init) ? _fw.init : _fw.regular;

  disable_interrupts();
  if (!nic_init()) {
    error = std::string("nic_init failed before ") + tname;
    return false;
  }
  enable_fwload_interrupt();

  _alive_seen = false;
  _alive_ok = false;

  if (!nic_lock()) {
    error = "nic_lock failed before releasing CPU reset";
    return false;
  }
  write_prph(IWM_RELEASE_CPU_RESET, IWM_RELEASE_CPU_RESET_BIT);
  nic_unlock();

  size_t idx = 0;
  if (!load_cpu_sections(sects, 1, idx)) {
    error = std::string("failed loading CPU1 sections (") + tname + ")";
    return false;
  }
  if (!load_cpu_sections(sects, 2, idx)) {
    error = std::string("failed loading CPU2 sections (") + tname + ")";
    return false;
  }

  enable_interrupts();

  if (!wait_for([&] { return _alive_seen; }, 2000)) {
    error = std::string("timeout waiting for ALIVE (") + tname + "), CSR_INT=" + hex32(rd(IWM_CSR_INT));
    dump_fw_error();
    return false;
  }
  if (!_alive_ok) {
    error = std::string("firmware ALIVE reported error (") + tname + ")";
    dump_fw_error();
    return false;
  }

  _log(std::string("FW ALIVE OK (") + tname + "): sched_base=" + hex32(_sched_base) +
       " lmac_err=" + hex32(_lmac_err_ptr) + " umac_err=" + hex32(_umac_err_ptr));

  if (!post_alive()) {
    error = std::string("post_alive failed (") + tname + ")";
    return false;
  }
  return true;
}

bool IwmDevice::enable_ac_txq(uint8_t qid, uint8_t fifo) {
  wr(IWM_HBUS_TARG_WRPTR, (uint32_t(qid) << 8) | 0u);
  write_prph(IWM_SCD_QUEUE_STATUS_BITS(qid),
             (0u << IWM_SCD_QUEUE_STTS_REG_POS_ACTIVE) |
             (1u << IWM_SCD_QUEUE_STTS_REG_POS_SCD_ACT_EN));
  write_prph(IWM_SCD_AGGR_SEL, read_prph(IWM_SCD_AGGR_SEL) & ~(1u << qid));
  write_prph(IWM_SCD_QUEUE_RDPTR(qid), 0);

  const uint32_t reg2 =
      ((IWM_FRAME_LIMIT << IWM_SCD_QUEUE_CTX_REG2_WIN_SIZE_POS) & IWM_SCD_QUEUE_CTX_REG2_WIN_SIZE_MSK) |
      ((IWM_FRAME_LIMIT << IWM_SCD_QUEUE_CTX_REG2_FRAME_LIMIT_POS) & IWM_SCD_QUEUE_CTX_REG2_FRAME_LIMIT_MSK);
  const uint32_t ctx[2] = {0, reg2};
  write_mem(_sched_base + IWM_SCD_CONTEXT_QUEUE_OFFSET(qid), ctx, 2);

  write_prph(IWM_SCD_QUEUE_STATUS_BITS(qid),
             (1u << IWM_SCD_QUEUE_STTS_REG_POS_ACTIVE) |
             (uint32_t(fifo) << IWM_SCD_QUEUE_STTS_REG_POS_TXF) |
             (1u << IWM_SCD_QUEUE_STTS_REG_POS_WSL) |
             IWM_SCD_QUEUE_STTS_REG_MSK);

  if (qid == _cmdqid) {
    write_prph(IWM_SCD_EN_CTRL, read_prph(IWM_SCD_EN_CTRL) | (1u << qid));
  }
  return true;
}

bool IwmDevice::enable_txq(uint8_t sta_id, uint8_t qid, uint8_t fifo, uint16_t ssn, uint8_t tid, uint8_t agg) {
  const uint16_t idx = ssn & 0xFFu;
  TxRing *ring = &_cmdq;
  if (qid == _auxqid) ring = &_auxq;
  else if (qid == _monqid) ring = &_monq;
  else if (qid == _aggqid) ring = &_aggq;
  else if (qid == _sta_aggqid) ring = &_sta_aggq;
  else if (qid >= IWM_DQA_MIN_MGMT_QUEUE && qid < IWM_DQA_MIN_MGMT_QUEUE + IWM_DQA_NUM_MGMT_QUEUES)
    ring = &_sta_q[qid - IWM_DQA_MIN_MGMT_QUEUE];
  ring->cur = idx;
  ring->tail = idx;
  ring->queued = 0;

  wr(IWM_HBUS_TARG_WRPTR, (uint32_t(qid) << 8) | idx);

  if (!nic_lock()) return false;
  write_prph(IWM_SCD_AGGR_SEL, agg ? (read_prph(IWM_SCD_AGGR_SEL) | (1u << qid))
                                   : (read_prph(IWM_SCD_AGGR_SEL) & ~(1u << qid)));
  write_prph(IWM_SCD_QUEUE_RDPTR(qid), ssn);

  const uint32_t reg2 =
      ((IWM_FRAME_LIMIT << IWM_SCD_QUEUE_CTX_REG2_WIN_SIZE_POS) & IWM_SCD_QUEUE_CTX_REG2_WIN_SIZE_MSK) |
      ((IWM_FRAME_LIMIT << IWM_SCD_QUEUE_CTX_REG2_FRAME_LIMIT_POS) & IWM_SCD_QUEUE_CTX_REG2_FRAME_LIMIT_MSK);
  const uint32_t ctx[2] = {0, reg2};
  write_mem(_sched_base + IWM_SCD_CONTEXT_QUEUE_OFFSET(qid), ctx, 2);

  write_prph(IWM_SCD_QUEUE_STATUS_BITS(qid),
             (1u << IWM_SCD_QUEUE_STTS_REG_POS_ACTIVE) |
             (uint32_t(fifo) << IWM_SCD_QUEUE_STTS_REG_POS_TXF) |
             (1u << IWM_SCD_QUEUE_STTS_REG_POS_WSL) |
             IWM_SCD_QUEUE_STTS_REG_MSK);
  write_prph(IWM_SCD_EN_CTRL, read_prph(IWM_SCD_EN_CTRL) | (1u << qid));
  nic_unlock();

  iwm_scd_txq_cfg_cmd cmd{};
  cmd.scd_queue = qid;
  cmd.enable = IWM_SCD_CFG_ENABLE_QUEUE;
  cmd.window = IWM_FRAME_LIMIT;
  cmd.sta_id = sta_id;
  cmd.ssn = htole16(ssn);
  cmd.tx_fifo = fifo;
  cmd.aggregate = agg;
  cmd.tid = tid;

  const int err = send_cmd(IWM_SCD_QUEUE_CFG, &cmd, sizeof(cmd), false);
  if (err) {
    _log("ERR: SCD_QUEUE_CFG qid=" + std::to_string(qid) + " sta=" + std::to_string(sta_id) + " err=" + std::to_string(err));
    return false;
  }
  if (nic_lock()) {
    write_prph(IWM_SCD_EN_CTRL, read_prph(IWM_SCD_EN_CTRL) | (1u << qid));
    nic_unlock();
  }
  return true;
}

bool IwmDevice::disable_txq(uint8_t sta_id, uint8_t qid, uint8_t tid) {
  iwm_scd_txq_cfg_cmd cmd{};
  cmd.scd_queue = qid;
  cmd.enable = IWM_SCD_CFG_DISABLE_QUEUE;
  cmd.sta_id = sta_id;
  cmd.tid = tid;
  const int err = send_cmd(IWM_SCD_QUEUE_CFG, &cmd, sizeof(cmd), false);
  if (err) {
    _log("ERR: SCD_QUEUE_CFG(disable) qid=" + std::to_string(qid) +
         " sta=" + std::to_string(sta_id) + " err=" + std::to_string(err));
    return false;
  }
  return true;
}

bool IwmDevice::post_alive() {
  /* Clear TX scheduler SRAM context */
  const unsigned nwords = (IWM_SCD_TRANS_TBL_MEM_UPPER_BOUND - IWM_SCD_CONTEXT_MEM_LOWER_BOUND) / 4;
  if (!write_mem(_sched_base + IWM_SCD_CONTEXT_MEM_LOWER_BOUND, nullptr, nwords)) return false;

  if (!nic_lock()) return false;
  write_prph(IWM_SCD_DRAM_BASE_ADDR, static_cast<uint32_t>(_sched_dma.pa >> 10));
  write_prph(IWM_SCD_CHAINEXT_EN, 0);

  enable_ac_txq(_cmdqid, IWM_TX_FIFO_CMD);
  write_prph(IWM_SCD_TXFACT, 0xFF);

  for (uint32_t ch = 0; ch < IWM_FH_TCSR_CHNL_NUM; ch++) {
    wr(IWM_FH_TCSR_CHNL_TX_CONFIG_REG(ch),
       IWM_FH_TCSR_TX_CONFIG_REG_VAL_DMA_CHNL_ENABLE |
       IWM_FH_TCSR_TX_CONFIG_REG_VAL_DMA_CREDIT_ENABLE);
  }
  setb(IWM_FH_TX_CHICKEN_BITS_REG, IWM_FH_TX_CHICKEN_BITS_SCD_AUTO_RETRY_EN);
  nic_unlock();
  return true;
}

bool IwmDevice::setup_and_send_paging() {
  if (_num_paging_blk == 0) return true;

  /* Locate CSS & paging image sections after IWM_PAGING_SEPARATOR_SECTION in regular FW */
  size_t sec_idx = _fw.regular.size();
  for (size_t i = 0; i < _fw.regular.size(); i++) {
    if (_fw.regular[i].devoff == IWM_PAGING_SEPARATOR_SECTION) {
      sec_idx = i + 1;
      break;
    }
  }
  if (sec_idx + 1 >= _fw.regular.size()) {
    _log("ERR: FW missing paging CSS/image sections");
    return false;
  }

  /* Copy CSS (4 KiB max) to paging_blocks[0] */
  const auto &css = _fw.regular[sec_idx];
  const auto &img = _fw.regular[sec_idx + 1];
  const size_t full_blocks_bytes = size_t(_num_paging_blk - 1) * IWM_PAGING_BLOCK_SIZE;
  const size_t last_bytes = size_t(_num_pages_last_blk) * IWM_FW_PAGING_SIZE;
  if (img.len < full_blocks_bytes + last_bytes) {
    _log("ERR: FW paging image truncated (" + std::to_string(img.len) + " < " +
         std::to_string(full_blocks_bytes + last_bytes) + ")");
    return false;
  }
  std::memset(_paging_blocks[0].va, 0, IWM_FW_PAGING_SIZE);
  std::memcpy(_paging_blocks[0].va, css.data, std::min<size_t>(css.len, IWM_FW_PAGING_SIZE));

  /* Copy 32 KiB paging blocks 1.._num_paging_blk */
  size_t off = 0;
  for (uint32_t i = 1; i < _num_paging_blk; i++) {
    std::memcpy(_paging_blocks[i].va, img.data + off, IWM_PAGING_BLOCK_SIZE);
    off += IWM_PAGING_BLOCK_SIZE;
  }
  if (_num_pages_last_blk > 0) {
    std::memset(_paging_blocks[_num_paging_blk].va, 0, IWM_PAGING_BLOCK_SIZE);
    std::memcpy(_paging_blocks[_num_paging_blk].va, img.data + off, last_bytes);
  }
  MemoryBarrier();

  iwm_fw_paging_cmd cmd{};
  cmd.flags = htole32(IWM_PAGING_CMD_IS_SECURED | IWM_PAGING_CMD_IS_ENABLED | _num_pages_last_blk);
  cmd.block_size = htole32(IWM_BLOCK_2_EXP_SIZE);
  cmd.block_num = htole32(_num_paging_blk);
  for (uint32_t i = 0; i <= _num_paging_blk; i++) {
    cmd.device_phy_addr[i] = htole32(static_cast<uint32_t>(_paging_blocks[i].pa >> IWM_PAGE_2_EXP_SIZE));
  }

  const int err = send_cmd(IWM_WIDE_ID(IWM_LONG_GROUP, IWM_FW_PAGING_BLOCK_CMD), &cmd, sizeof(cmd), false);
  if (err) _log("ERR: FW_PAGING_BLOCK_CMD failed (" + std::to_string(err) + ")");
  else _log("FW paging configured (" + std::to_string(_num_paging_blk) + " x 32K blocks + CSS)");
  return err == 0;
}

/* ---- Host Command Transport & RX Ring Polling ---- */

int IwmDevice::send_cmd(uint32_t cmd_id, const void *data, size_t len, bool want_resp,
                        std::vector<uint8_t> *resp_out, bool async) {
  if (_fw_error || _proxy.failed()) return -1;

  const uint8_t grp = iwm_cmd_groupid(cmd_id);
  const uint8_t op = iwm_cmd_opcode(cmd_id);
  const size_t hdrlen = (grp != 0) ? sizeof(iwm_cmd_header_wide) : sizeof(iwm_cmd_header);
  const size_t datasz = (grp != 0) ? (IWM_DEF_CMD_PAYLOAD_SIZE - 4) : IWM_DEF_CMD_PAYLOAD_SIZE;

  if (hdrlen + len > 4092) return -2;

  const uint16_t idx = _cmdq.cur;
  DmaBuf buf = (len > datasz) ? _large_cmd_dma : _cmdq.cmd_buf[idx];
  auto *devcmd = reinterpret_cast<iwm_device_cmd *>(buf.va);

  uint8_t *dst = nullptr;
  if (grp != 0) {
    devcmd->hdr_wide.opcode = op;
    devcmd->hdr_wide.group_id = grp;
    devcmd->hdr_wide.idx = static_cast<uint8_t>(idx);
    devcmd->hdr_wide.qid = _cmdq.qid;
    devcmd->hdr_wide.length = htole16(static_cast<uint16_t>(len));
    devcmd->hdr_wide.reserved = 0;
    devcmd->hdr_wide.version = 0;
    dst = devcmd->data_wide;
  } else {
    devcmd->hdr.code = op;
    devcmd->hdr.flags = 0;
    devcmd->hdr.idx = static_cast<uint8_t>(idx);
    devcmd->hdr.qid = _cmdq.qid;
    dst = devcmd->data;
  }
  if (len > 0 && data) std::memcpy(dst, data, len);

  auto *descs = reinterpret_cast<iwm_tfd *>(_cmdq.desc.va);
  iwm_tfd &d = descs[idx];
  std::memset(&d, 0, sizeof(d));
  d.num_tbs = 1;
  d.tbs[0].lo = htole32(static_cast<uint32_t>(buf.pa & 0xFFFFFFFFu));
  d.tbs[0].hi_n_len = htole16(static_cast<uint16_t>(
      iwm_get_dma_hi_addr(buf.pa) | ((hdrlen + len) << 4)));
  MemoryBarrier();

  _cmd_waiting = !async;
  _cmd_wait_idx = static_cast<uint8_t>(idx);
  _cmd_done = false;
  _cmd_failed = false;
  _cmd_resp.clear();

  update_sched(_cmdq.qid, idx, 0, 0);
  _cmdq.cur = static_cast<uint16_t>((_cmdq.cur + 1) % IWM_TX_RING_COUNT);
  wr(IWM_HBUS_TARG_WRPTR, (uint32_t(_cmdq.qid) << 8) | _cmdq.cur);

  if (async) return 0;

  const bool got = wait_for([&] { return _cmd_done; }, 2000);
  _cmd_waiting = false;
  if (!got) {
    _log("ERR: command " + hex16(uint16_t(cmd_id)) + " timed out (idx=" + std::to_string(idx) + ")");
    if (_fw_error) dump_fw_error();
    return -3;
  }
  if (_cmd_failed) {
    _log("ERR: command " + hex16(uint16_t(cmd_id)) + " rejected by FW (FAILED flag)");
    return -4;
  }
  if (want_resp && resp_out) {
    *resp_out = std::move(_cmd_resp);
  }
  return 0;
}

int IwmDevice::send_cmd_status(uint32_t cmd_id, const void *data, size_t len, uint32_t *status_out) {
  std::vector<uint8_t> resp;
  const int err = send_cmd(cmd_id, data, len, true, &resp);
  if (err) return err;
  if (resp.size() < sizeof(uint32_t)) return -5;
  uint32_t st = 0;
  std::memcpy(&st, resp.data(), 4);
  if (status_out) *status_out = le32toh(st);
  return 0;
}

bool IwmDevice::wait_for(const std::function<bool()> &pred, unsigned timeout_ms) {
  const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);
  while (!pred()) {
    if (poll_once(nullptr) < 0) return false;
    if (pred()) return true;
    if (std::chrono::steady_clock::now() >= deadline) return false;
    delay_us(200);
  }
  return true;
}

int IwmDevice::poll(const RxFn &on_rx) {
  const RxFn *prev = _active_rx_cb;
  _active_rx_cb = &on_rx;
  drain_deferred_rx();
  const int n = poll_once(&on_rx);
  _reorder.expire(now_us());
  _active_rx_cb = prev;
  return n;
}

int IwmDevice::poll_intr_now() {
  const uint32_t r1 = rd(IWM_CSR_INT);
  if (r1 == 0xFFFFFFFFu || (r1 & 0xFFFFFFF0u) == 0xA5A5A5A0u) {
    _log("ERR: card returned " + hex32(r1) + " on CSR_INT");
    _fw_error = true;
    return -1;
  }
  if (r1 != 0) {
    wr(IWM_CSR_INT, r1);
    if (r1 & IWM_CSR_INT_BIT_FH_TX) {
      wr(IWM_CSR_FH_INT_STATUS, IWM_CSR_FH_INT_TX_MASK);
      _fw_chunk_done = true;
    }
    if (r1 & (IWM_CSR_INT_BIT_FH_RX | IWM_CSR_INT_BIT_SW_RX)) {
      wr(IWM_CSR_FH_INT_STATUS, IWM_CSR_FH_INT_RX_MASK);
    }
    if (r1 & (IWM_CSR_INT_BIT_SW_ERR | IWM_CSR_INT_BIT_HW_ERR)) {
      _log("ERR: fatal interrupt CSR_INT=" + hex32(r1) + " FH_INT=" + hex32(rd(IWM_CSR_FH_INT_STATUS)));
      _fw_error = true;
      dump_fw_error();
      return -1;
    }
  }
  return 0;
}

int IwmDevice::poll_once(const RxFn *on_rx) {
  /* CSR_INT is a register-proxy read: one DeviceIoControl per read through the
   * winawdl driver. Reading it on every loop pass cost ~0.75 core at idle. RX
   * and command completions are polled from the DMA rings (closed_rb_num and
   * the cmd queue) directly, so CSR_INT is read only while boot waits for
   * FH_TX chunk completion (_intr_poll) and by the main loop's periodic
   * health check (poll_intr_now). */
  if (_intr_poll && poll_intr_now() < 0) return -1;

  /* Both RX engines report the next closed buffer in the shared status block. */
  const auto *stat = reinterpret_cast<volatile iwm_rb_status *>(_rx_stat.va);
  if (!stat) return 0;

  const bool legacy_rx = iwm_uses_legacy_rx(_proxy.device());
  const unsigned ring_count = legacy_rx ? IWM_RX_LEGACY_RING_COUNT : IWM_RX_MQ_RING_COUNT;
  MemoryBarrier();
  const unsigned hw = static_cast<unsigned>(le16toh(stat->closed_rb_num) & 0x0FFFu) & (ring_count - 1);
  int processed = 0;
  while (_rx_cur != hw) {
    handle_rx_slot(_rx_cur, on_rx);
    _rx_cur = (_rx_cur + 1) & (ring_count - 1);
    processed++;
    _rb_n++;
  }
  if (processed > 0) {
    const unsigned w = ((_rx_cur == 0) ? (ring_count - 1) : (_rx_cur - 1)) & ~7u;
    if (w != _last_rx_doorbell) {
      _last_rx_doorbell = w;
      wr(legacy_rx ? IWM_FH_RSCSR_CHNL0_WPTR : IWM_RFH_Q0_FRBDCB_WIDX_TRG, w);
    }
  }
  return processed;
}

void IwmDevice::handle_rx_slot(unsigned slot, const RxFn *on_rx) {
  const uint8_t *base = _rx_bufs[slot].va;
  constexpr size_t kMinSz = sizeof(uint32_t) + sizeof(iwm_cmd_header);
  size_t offset = 0;

  while (offset + kMinSz <= IWM_RBUF_SIZE) {
    const auto *pkt = reinterpret_cast<const iwm_rx_packet *>(base + offset);
    if (pkt->len_n_flags == htole32(IWM_FH_RSCSR_FRAME_INVALID)) break;

    const uint8_t raw_qid = pkt->hdr.qid;
    const uint8_t qid = raw_qid & 0x7Fu;
    const bool unsolicited = (raw_qid & 0x80u) != 0;
    const uint8_t idx = pkt->hdr.idx;
    const uint8_t grp_or_flags = pkt->hdr.flags;
    const uint32_t code = IWM_WIDE_ID(grp_or_flags & 0x3Fu, pkt->hdr.code);

    if (qid == 0 && idx == 0 && pkt->hdr.code == 0 && grp_or_flags == 0) break;

    const uint32_t pkt_len = iwm_rx_packet_len(pkt);
    const uint32_t total_len = sizeof(uint32_t) + pkt_len;
    if (total_len < kMinSz || offset + total_len > IWM_RBUF_SIZE) break;

    const size_t pay_len = iwm_rx_packet_payload_len(pkt);
    const uint8_t *pay = pkt->data;

    /* Command response? */
    if (!unsolicited && qid == _cmdqid) {
      if (_cmd_waiting && idx == _cmd_wait_idx) {
        _cmd_failed = (pkt->hdr.flags & IWM_CMD_FAILED_MSK) != 0;
        _cmd_resp.assign(pay, pay + pay_len);
        _cmd_done = true;
      }
    } else if (code == IWM_ALIVE) {
      if (pay_len == sizeof(iwm_alive_resp_v3)) {
        const auto *r = reinterpret_cast<const iwm_alive_resp_v3 *>(pay);
        _sched_base = le32toh(r->scd_base_ptr);
        _lmac_err_ptr = le32toh(r->error_event_table_ptr);
        _umac_err_ptr = le32toh(r->error_info_addr);
        _alive_ok = (le16toh(r->status) == IWM_ALIVE_STATUS_OK);
      } else if (pay_len >= 44) {
        /* Fallback for v1/v2 ALIVE layout */
        uint16_t status = 0;
        std::memcpy(&status, pay, 2);
        std::memcpy(&_lmac_err_ptr, pay + 20, 4);
        std::memcpy(&_sched_base, pay + 40, 4);
        _alive_ok = (le16toh(status) == IWM_ALIVE_STATUS_OK);
      }
      _alive_seen = true;
    } else if (code == IWM_CALIB_RES_NOTIF_PHY_DB) {
      if (pay_len >= 4) {
        store_phy_db(reinterpret_cast<const iwm_calib_res_notif_phy_db *>(pay), pay_len);
      }
    } else if (code == IWM_WIDE_ID(IWM_LONG_GROUP, IWM_SCAN_COMPLETE_UMAC) ||
               code == IWM_SCAN_COMPLETE_UMAC) {
      /* Only the full UMAC scan-complete notification ends a scan; the
       * per-iteration complete must not. Verify the uid so a stale notification
       * from an earlier scan cannot terminate a newer one. */
      if (_scan_running && pay_len >= sizeof(iwm_umac_scan_complete)) {
        uint32_t uid = 0;
        std::memcpy(&uid, pay, 4);
        if (le32toh(uid) == _scan_uid) {
          _scan_running = false;
          _scan_done = true;
        }
      }
    } else if (code == IWM_INIT_COMPLETE_NOTIF) {
      _init_complete = true;
    } else if (code == IWM_REPLY_RX_PHY_CMD && iwm_uses_legacy_rx(_proxy.device())) {
      if (pay_len >= sizeof(_last_rx_phy_info)) {
        std::memcpy(&_last_rx_phy_info, pay, sizeof(_last_rx_phy_info));
        _last_rx_phy_valid = true;
      }
    } else if (code == IWM_REPLY_RX_MPDU_CMD) {
      if (iwm_uses_legacy_rx(_proxy.device())) handle_rx_mpdu_legacy(pay, pay_len, on_rx);
      else handle_rx_mpdu(pay, pay_len, on_rx);
    } else if (code == IWM_FRAME_RELEASE) {
      if (pay_len >= sizeof(iwm_frame_release)) {
        const auto *r = reinterpret_cast<const iwm_frame_release *>(pay);
        const uint8_t baid = r->baid;
        const uint16_t nssn = static_cast<uint16_t>(le16toh(r->nssn) & 0x0FFFu);
        if (!on_rx || !(*on_rx)) {
          if (_mac_added && _deferred_rx.size() < IWM_RX_MQ_RING_COUNT) {
            DeferredRx d{};
            d.is_release = true;
            d.rel_baid = baid;
            d.rel_nssn = nssn;
            _deferred_rx.push_back(std::move(d));
          }
        } else {
          _reorder.release(baid, nssn);
        }
      }
    } else if (code == IWM_BAR_FRAME_RELEASE) {
      if (pay_len >= sizeof(iwm_bar_frame_release)) {
        const auto *r = reinterpret_cast<const iwm_bar_frame_release *>(pay);
        const uint32_t info = le32toh(r->ba_info);
        const uint8_t baid = static_cast<uint8_t>((info & IWM_BAR_FRAME_RELEASE_BAID_MASK) >> 24);
        const uint16_t nssn = static_cast<uint16_t>(info & IWM_BAR_FRAME_RELEASE_NSSN_MASK);
        if (!on_rx || !(*on_rx)) {
          if (_mac_added && _deferred_rx.size() < IWM_RX_MQ_RING_COUNT) {
            DeferredRx d{};
            d.is_release = true;
            d.rel_baid = baid;
            d.rel_nssn = nssn;
            _deferred_rx.push_back(std::move(d));
          }
        } else {
          _reorder.release(baid, nssn);
        }
      }
    } else if (code == IWM_BA_NOTIF) {
      if (pay_len >= sizeof(iwm_ba_notif)) {
        const auto *ba = reinterpret_cast<const iwm_ba_notif *>(pay);
        const uint16_t flow = le16toh(ba->scd_flow);
        if (flow == _aggqid && _agg_queue_enabled) {
          /* Compare the full 12-bit SSN against the oldest in-flight sequence.
           * A delta in the upper half of the sequence space is a stale or
           * duplicate BA_NOTIF for an already-reclaimed frame: ignore it so
           * the tracked in-flight entries are not discarded. */
          const uint16_t ssn = static_cast<uint16_t>(le16toh(ba->scd_ssn) & 0x0FFFu);
          const uint16_t tail_seq = static_cast<uint16_t>((_agg_seq - _aggq.queued) & 0x0FFFu);
          const uint16_t delta = static_cast<uint16_t>((ssn - tail_seq) & 0x0FFFu);
          if (delta < 0x0800u) {
            const uint16_t next_tail = static_cast<uint16_t>(ssn & (IWM_TX_RING_COUNT - 1u));
            if (delta <= _aggq.queued) {
              for (uint16_t k = 0; k < delta; k++) {
                const uint16_t slot_idx = _aggq.tail;
                reset_sched(_aggqid, slot_idx, _agg_sta_id);
                _aggq.tail = static_cast<uint16_t>((slot_idx + 1u) % IWM_TX_RING_COUNT);
                _aggq.queued--;
              }
            } else {
              /* Firmware SSN is ahead of every tracked entry; reclaim what we
               * still track and resync ring, cursor and sequence to firmware. */
              while (_aggq.queued > 0) {
                reset_sched(_aggqid, _aggq.tail, _agg_sta_id);
                _aggq.tail = static_cast<uint16_t>((_aggq.tail + 1u) % IWM_TX_RING_COUNT);
                _aggq.queued--;
              }
              _aggq.tail = next_tail;
              _aggq.cur = next_tail;
              _agg_seq = ssn;
            }
          }
          _agg_stats.notifs++;
          _agg_stats.txed += ba->txed;
          _agg_stats.acked += ba->txed_2_done;
        } else if (flow == _sta_aggqid && _sta_agg_queue_enabled) {
          const uint16_t ssn = static_cast<uint16_t>(le16toh(ba->scd_ssn) & 0x0FFFu);
          const uint16_t tail_seq = static_cast<uint16_t>((_sta_agg_seq - _sta_aggq.queued) & 0x0FFFu);
          const uint16_t delta = static_cast<uint16_t>((ssn - tail_seq) & 0x0FFFu);
          if (delta < 0x0800u) {
            const uint16_t next_tail = static_cast<uint16_t>(ssn & (IWM_TX_RING_COUNT - 1u));
            if (delta <= _sta_aggq.queued) {
              for (uint16_t k = 0; k < delta; k++) {
                const uint16_t slot_idx = _sta_aggq.tail;
                reset_sched(_sta_aggqid, slot_idx, IWM_STATION_ID);
                _sta_aggq.tail = static_cast<uint16_t>((slot_idx + 1u) % IWM_TX_RING_COUNT);
                _sta_aggq.queued--;
              }
            } else {
              while (_sta_aggq.queued > 0) {
                reset_sched(_sta_aggqid, _sta_aggq.tail, IWM_STATION_ID);
                _sta_aggq.tail = static_cast<uint16_t>((_sta_aggq.tail + 1u) % IWM_TX_RING_COUNT);
                _sta_aggq.queued--;
              }
              _sta_aggq.tail = next_tail;
              _sta_aggq.cur = next_tail;
              _sta_agg_seq = ssn;
            }
          }
          _sta_agg_notifs++;
          _sta_agg_txed += ba->txed;
          _sta_agg_acked += ba->txed_2_done;
        }
      }
    } else if (code == IWM_TX_CMD) {
      /* TX completion on data queue */
      if (qid == _monqid) {
        uint8_t frame_count = 1;
        uint32_t init_rate = 0;
        uint16_t frame_ctrl = 0;
        uint16_t tx_status = 0;
        uint16_t next_tail = static_cast<uint16_t>((idx + 1u) % IWM_TX_RING_COUNT);
        if (pay_len >= 40) {
          /* iwm_tx_resp (36 bytes) + iwm_agg_tx_status[frame_count] (4B each) + u32 scd_ssn */
          frame_count = pay[0];
          std::memcpy(&init_rate, pay + 4, 4);
          init_rate = le32toh(init_rate);
          std::memcpy(&frame_ctrl, pay + 34, 2);
          frame_ctrl = le16toh(frame_ctrl);
          std::memcpy(&tx_status, pay + 36, 2);
          tx_status = le16toh(tx_status);
          const size_t ssn_off = 36u + size_t(frame_count) * 4u;
          if (frame_count > 0 && ssn_off + 4u <= pay_len) {
            uint32_t raw_ssn = 0;
            std::memcpy(&raw_ssn, pay + ssn_off, 4);
            next_tail = static_cast<uint16_t>(le32toh(raw_ssn) & (IWM_TX_RING_COUNT - 1u));
          }
        }
        const uint16_t advance = static_cast<uint16_t>((next_tail - _monq.tail) & (IWM_TX_RING_COUNT - 1u));
        const uint16_t reclaim = (advance > 0 && advance <= _monq.queued) ? advance
                                 : (_monq.queued > 0 ? 1u : 0u);
        for (uint16_t k = 0; k < reclaim; k++) {
          const uint16_t slot_idx = _monq.tail;
          reset_sched(_monqid, slot_idx, IWM_MONITOR_STA_ID);
          _monq.tail = static_cast<uint16_t>((slot_idx + 1u) % IWM_TX_RING_COUNT);
          if (_monq.queued > 0) _monq.queued--;
        }
        _tx_resp_count++;
        _last_tx_status = tx_status;
        if (init_rate != 0) {
          _last_tx_rate = init_rate;
          if ((frame_ctrl & 0x000Cu) == 0x0008u) _last_data_tx_rate = init_rate;
        }
        const uint8_t st_code = static_cast<uint8_t>(tx_status & 0xFFu);
        if (st_code == 0x01 || st_code == 0x02) _tx_acked_count++;
        else _tx_failed_count++;
        if (_opt.verbose && _tx_resp_count <= 6) {
          _log("  [tx-resp #" + std::to_string(_tx_resp_count) + "] qid=" + std::to_string(qid) +
               " idx=" + std::to_string(idx) + " status=" + hex16(tx_status) +
               " rate=" + hex32(init_rate) + " reclaim=" + std::to_string(reclaim) +
               " len=" + std::to_string(pay_len));
        }
      } else if (qid == _aggqid && _agg_queue_enabled) {
        uint8_t frame_count = 1;
        uint32_t init_rate = 0;
        uint16_t tx_status = 0;
        uint16_t next_tail = static_cast<uint16_t>((idx + 1u) % IWM_TX_RING_COUNT);
        if (pay_len >= 40) {
          frame_count = pay[0];
          std::memcpy(&init_rate, pay + 4, 4);
          init_rate = le32toh(init_rate);
          std::memcpy(&tx_status, pay + 36, 2);
          tx_status = le16toh(tx_status);
          const size_t ssn_off = 36u + size_t(frame_count) * 4u;
          if (frame_count > 0 && ssn_off + 4u <= pay_len) {
            uint32_t raw_ssn = 0;
            std::memcpy(&raw_ssn, pay + ssn_off, 4);
            next_tail = static_cast<uint16_t>(le32toh(raw_ssn) & (IWM_TX_RING_COUNT - 1u));
          }
        }
        if (init_rate != 0) {
          _agg_stats.last_rate = init_rate;
          _last_data_tx_rate = init_rate;
        }
        /* For aggregated bursts (frame_count > 1), IWM_BA_NOTIF advances _aggq.tail;
         * for single-frame fallbacks (frame_count <= 1), firmware sends only IWM_TX_CMD. */
        if (frame_count <= 1) {
          const uint16_t advance = static_cast<uint16_t>((next_tail - _aggq.tail) & (IWM_TX_RING_COUNT - 1u));
          const uint16_t reclaim = (advance > 0 && advance <= _aggq.queued) ? advance : 0u;
          for (uint16_t k = 0; k < reclaim; k++) {
            const uint16_t slot_idx = _aggq.tail;
            reset_sched(_aggqid, slot_idx, _agg_sta_id);
            _aggq.tail = static_cast<uint16_t>((slot_idx + 1u) % IWM_TX_RING_COUNT);
            if (_aggq.queued > 0) _aggq.queued--;
          }
          _agg_stats.singles++;
          const uint8_t st_code = static_cast<uint8_t>(tx_status & 0xFFu);
          if (st_code == 0x01 || st_code == 0x02) _agg_stats.singles_ok++;
          else {
            _agg_stats.singles_fail++;
            _agg_stats.last_fail_status = tx_status;
          }
        }
      } else if (qid == _sta_aggqid && _sta_agg_queue_enabled) {
        uint8_t frame_count = 1;
        uint16_t tx_status = 0;
        uint16_t next_tail = static_cast<uint16_t>((idx + 1u) % IWM_TX_RING_COUNT);
        if (pay_len >= 40) {
          frame_count = pay[0];
          std::memcpy(&tx_status, pay + 36, 2);
          tx_status = le16toh(tx_status);
          const size_t ssn_off = 36u + size_t(frame_count) * 4u;
          if (frame_count > 0 && ssn_off + 4u <= pay_len) {
            uint32_t raw_ssn = 0;
            std::memcpy(&raw_ssn, pay + ssn_off, 4);
            next_tail = static_cast<uint16_t>(le32toh(raw_ssn) & (IWM_TX_RING_COUNT - 1u));
          }
        }
        _sta_agg_txresp++;
        /* Aggregated bursts advance the tail through IWM_BA_NOTIF; single-frame
         * fallbacks come back as plain TX_CMD responses. */
        if (frame_count <= 1) {
          const uint16_t advance = static_cast<uint16_t>((next_tail - _sta_aggq.tail) & (IWM_TX_RING_COUNT - 1u));
          const uint16_t reclaim = (advance > 0 && advance <= _sta_aggq.queued) ? advance : 0u;
          for (uint16_t k = 0; k < reclaim; k++) {
            const uint16_t slot_idx = _sta_aggq.tail;
            reset_sched(_sta_aggqid, slot_idx, IWM_STATION_ID);
            _sta_aggq.tail = static_cast<uint16_t>((slot_idx + 1u) % IWM_TX_RING_COUNT);
            if (_sta_aggq.queued > 0) _sta_aggq.queued--;
          }
        }
      } else if (qid >= IWM_DQA_MIN_MGMT_QUEUE && qid < IWM_DQA_MIN_MGMT_QUEUE + IWM_DQA_NUM_MGMT_QUEUES && _sta_active) {
        TxRing &sr = _sta_q[qid - IWM_DQA_MIN_MGMT_QUEUE];
        uint8_t frame_count = 1;
        uint32_t init_rate = 0;
        uint16_t tx_status = 0;
        uint16_t next_tail = static_cast<uint16_t>((idx + 1u) % IWM_TX_RING_COUNT);
        if (pay_len >= 40) {
          frame_count = pay[0];
          std::memcpy(&init_rate, pay + 4, 4);
          init_rate = le32toh(init_rate);
          std::memcpy(&tx_status, pay + 36, 2);
          tx_status = le16toh(tx_status);
          const size_t ssn_off = 36u + size_t(frame_count) * 4u;
          if (frame_count > 0 && ssn_off + 4u <= pay_len) {
            uint32_t raw_ssn = 0;
            std::memcpy(&raw_ssn, pay + ssn_off, 4);
            next_tail = static_cast<uint16_t>(le32toh(raw_ssn) & (IWM_TX_RING_COUNT - 1u));
          }
        }
        const uint16_t advance = static_cast<uint16_t>((next_tail - sr.tail) & (IWM_TX_RING_COUNT - 1u));
        const uint16_t reclaim = (advance > 0 && advance <= sr.queued) ? advance : (sr.queued > 0 ? 1u : 0u);
        for (uint16_t k = 0; k < reclaim; k++) {
          const uint16_t slot_idx = sr.tail;
          reset_sched(qid, slot_idx, IWM_STATION_ID);
          sr.tail = static_cast<uint16_t>((slot_idx + 1u) % IWM_TX_RING_COUNT);
          if (sr.queued > 0) sr.queued--;
        }
        _sta_last_tx_status = tx_status;
        const uint8_t st_code = static_cast<uint8_t>(tx_status & 0xFFu);
        if (st_code == 0x01 || st_code == 0x02) _sta_tx_acked++;
        else _sta_tx_failed++;
        if (_sta_tx_acked + _sta_tx_failed <= 16) {
          _log("station: tx-done qid=" + std::to_string(qid) + " idx=" + std::to_string(idx) +
               " fc=" + std::to_string(frame_count) + " status=0x" + hex16(tx_status) +
               " rate=0x" + hex32(init_rate) + " pay_len=" + std::to_string(pay_len));
        }
      }
    } else if (_opt.verbose && _other_notif_logged < 12) {
      _other_notif_logged++;
      _log("  [rx-notif] qid=" + hex16(raw_qid) + " idx=" + std::to_string(idx) +
           " code=" + hex16(uint16_t(code)) + " flags=" + hex16(grp_or_flags) +
           " len=" + std::to_string(pay_len));
    }

    const size_t step = (total_len + IWM_FH_RSCSR_FRAME_ALIGN - 1) & ~size_t(IWM_FH_RSCSR_FRAME_ALIGN - 1);
    if (step == 0) break;
    offset += step;
  }

  /* Mark buffer invalid so stale descriptors can't be re-parsed on wrap */
  std::memset(_rx_bufs[slot].va, 0, sizeof(uint32_t) + sizeof(iwm_cmd_header));
}

void IwmDevice::deliver_rx_frame(const RxFrame &rf) {
  if (!_active_rx_cb || !(*_active_rx_cb)) return;
  IwmRxFrame f;
  f.data = rf.data;
  f.len = rf.len;
  f.channel = rf.channel;
  f.rssi_dbm = rf.dbm;
  f.rate_n_flags = rf.rate_n_flags;
  f.tsf = 0;
  f.status = rf.status;
  (*_active_rx_cb)(f);
}

void IwmDevice::handle_rx_mpdu_legacy(const uint8_t *payload, size_t payload_len, const RxFn *on_rx) {
  iwm_legacy_rx_mpdu_view mpdu{};
  if (!iwm_parse_legacy_rx_mpdu(payload, payload_len, mpdu)) {
    _last_rx_phy_valid = false;
    return;
  }
  if ((mpdu.status & (IWM_RX_MPDU_RES_STATUS_CRC_OK | IWM_RX_MPDU_RES_STATUS_OVERRUN_OK)) !=
      (IWM_RX_MPDU_RES_STATUS_CRC_OK | IWM_RX_MPDU_RES_STATUS_OVERRUN_OK)) {
    _last_rx_phy_valid = false;
    return;
  }

  size_t frame_len = awdl::strip_valid_fcs(mpdu.frame, mpdu.frame_len);
  if (frame_len < 10) {
    _last_rx_phy_valid = false;
    return;
  }

  int rssi = -100;
  uint8_t channel = _channel;
  uint32_t rate_n_flags = 0;
  if (_last_rx_phy_valid) {
    const uint32_t energy = le32toh(_last_rx_phy_info.non_cfg_phy[IWM_RX_INFO_ENERGY_ANT_ABC_IDX]);
    const int energy_a = static_cast<int>(energy & IWM_RX_INFO_ENERGY_ANT_A_MSK);
    const int energy_b = static_cast<int>((energy & IWM_RX_INFO_ENERGY_ANT_B_MSK) >> 8);
    const int energy_c = static_cast<int>((energy & IWM_RX_INFO_ENERGY_ANT_C_MSK) >> 16);
    const int max_energy = (std::max)({energy_a, energy_b, energy_c});
    if (max_energy != 0) rssi = -max_energy;

    const uint16_t phy_channel = le16toh(_last_rx_phy_info.channel);
    if (phy_channel > 0 && phy_channel <= 233) channel = static_cast<uint8_t>(phy_channel);
    rate_n_flags = le32toh(_last_rx_phy_info.rate_n_flags);
  }
  _last_rx_phy_valid = false;

  RxFrame rf{};
  rf.data = mpdu.frame;
  rf.len = frame_len;
  rf.dbm = static_cast<int8_t>(std::clamp(rssi, -120, -10));
  rf.channel = channel;
  rf.rate_n_flags = rate_n_flags;
  rf.status = static_cast<uint16_t>(mpdu.status);

  if (!on_rx || !(*on_rx)) {
    if (_mac_added && _deferred_rx.size() < IWM_RX_LEGACY_RING_COUNT) {
      DeferredRx d{};
      d.bytes.assign(mpdu.frame, mpdu.frame + frame_len);
      d.meta = rf;
      _deferred_rx.push_back(std::move(d));
    }
    return;
  }
  deliver_rx_frame(rf);
}

void IwmDevice::drain_deferred_rx() {
  while (!_deferred_rx.empty()) {
    DeferredRx d = std::move(_deferred_rx.front());
    _deferred_rx.pop_front();
    if (d.is_release) {
      _reorder.release(d.rel_baid, d.rel_nssn);
      continue;
    }
    d.meta.data = d.bytes.data();
    d.meta.len = d.bytes.size();
    if (!_reorder.frame(d.meta, d.reorder_data, d.amsdu, d.last_subframe, now_us())) {
      deliver_rx_frame(d.meta);
    }
  }
}

void IwmDevice::handle_rx_mpdu(const uint8_t *payload, size_t payload_len, const RxFn *on_rx) {
  if (payload_len < sizeof(iwm_rx_mpdu_desc)) return;
  const auto *desc = reinterpret_cast<const iwm_rx_mpdu_desc *>(payload);
  const uint16_t st = le16toh(desc->status);
  if ((st & IWM_RX_MPDU_RES_STATUS_CRC_OK) == 0 || (st & IWM_RX_MPDU_RES_STATUS_OVERRUN_OK) == 0) {
    return;
  }
  const uint16_t mpdu_len = le16toh(desc->mpdu_len);
  if (mpdu_len < 10 || sizeof(iwm_rx_mpdu_desc) + mpdu_len > payload_len) return;

  const uint8_t *raw = payload + sizeof(iwm_rx_mpdu_desc);
  uint8_t unpadded[4096];
  const uint8_t *frame_ptr = raw;
  size_t frame_len = mpdu_len;

  if (desc->mac_flags2 & IWM_RX_MPDU_MFLG2_PAD) {
    const size_t hlen = ieee80211_hdrlen(raw, mpdu_len);
    if (hlen == 0 || hlen + 2 > mpdu_len || mpdu_len > sizeof(unpadded)) return;
    std::memcpy(unpadded, raw, hlen);
    std::memcpy(unpadded + hlen, raw + hlen + 2, mpdu_len - hlen - 2);
    frame_ptr = unpadded;
    frame_len = mpdu_len - 2;
  }

  /* Strip trailing 4-byte FCS ONLY when it actually matches the frame's IEEE CRC-32.
   * With IN_PROMISC=0 on a peer STA_LINK (RX Block Ack), Intel 9000 firmware may omit
   * the trailing FCS on unicast BA MPDUs; unconditionally subtracting 4 bytes truncates
   * IPv6 payloads and causes awdld to drop every unicast packet! */
  frame_len = awdl::strip_valid_fcs(frame_ptr, frame_len);

  const int ea = -int(desc->v1.energy_a);
  const int eb = -int(desc->v1.energy_b);
  int rssi = -100;
  if (desc->v1.energy_a && desc->v1.energy_b) rssi = std::max(ea, eb);
  else if (desc->v1.energy_a) rssi = ea;
  else if (desc->v1.energy_b) rssi = eb;

  if (frame_len >= 16) {
    auto &rt = _rx_trace[_rx_trace_pos % _rx_trace.size()];
    rt.len = static_cast<uint16_t>(frame_len);
    rt.fc0 = frame_ptr[0];
    rt.fc1 = frame_ptr[1];
    rt.ch = desc->v1.channel;
    rt.rate_n_flags = le32toh(desc->v1.rate_n_flags);
    std::memcpy(rt.da, frame_ptr + 4, 6);
    std::memcpy(rt.sa, frame_ptr + 10, 6);
    rt.valid = true;
    _rx_trace_pos++;
  }

  RxFrame rf{};
  rf.data = frame_ptr;
  rf.len = frame_len;
  rf.dbm = static_cast<int8_t>(std::clamp(rssi, -120, -10));
  rf.channel = desc->v1.channel;
  rf.rate_n_flags = le32toh(desc->v1.rate_n_flags);
  rf.status = st;

  const uint32_t reorder_data = le32toh(desc->reorder_data);
  const bool amsdu = (desc->mac_flags2 & IWM_RX_MPDU_MFLG2_AMSDU) != 0;
  const bool last_subframe = (desc->amsdu_info & IWM_RX_MPDU_AMSDU_LAST_SUBFRAME) != 0;

  if (!on_rx || !(*on_rx)) {
    if (_mac_added && _deferred_rx.size() < IWM_RX_MQ_RING_COUNT) {
      DeferredRx d{};
      d.bytes.assign(frame_ptr, frame_ptr + frame_len);
      d.meta = rf;
      d.reorder_data = reorder_data;
      d.amsdu = amsdu;
      d.last_subframe = last_subframe;
      _deferred_rx.push_back(std::move(d));
    }
    return;
  }

  const RxFn *prev = _active_rx_cb;
  _active_rx_cb = on_rx;
  if (!_reorder.frame(rf, reorder_data, amsdu, last_subframe, now_us())) {
    IwmRxFrame f;
    f.data = frame_ptr;
    f.len = frame_len;
    f.channel = rf.channel;
    f.rssi_dbm = rf.dbm;
    f.rate_n_flags = rf.rate_n_flags;
    f.tsf = le64toh(desc->v1.tsf_on_air_rise);
    f.status = rf.status;
    (*on_rx)(f);
  }
  _active_rx_cb = prev;
}

/* ---- NVM, PHY_DB, and MVM Initialization Commands ---- */

bool IwmDevice::nvm_read_section(uint16_t section, std::vector<uint8_t> &out) {
  out.clear();
  constexpr uint16_t kChunk = 2048;
  uint16_t offset = 0;
  while (offset < 32768) {
    iwm_nvm_access_cmd cmd{};
    cmd.op_code = 0; /* READ */
    cmd.target = 0;
    cmd.type = htole16(section);
    cmd.offset = htole16(offset);
    cmd.length = htole16(kChunk);

    std::vector<uint8_t> resp;
    if (send_cmd(IWM_NVM_ACCESS_CMD, &cmd, sizeof(cmd), true, &resp) != 0) return false;
    if (resp.size() < 8) return false;

    const auto *r = reinterpret_cast<const iwm_nvm_access_resp *>(resp.data());
    const uint16_t status = le16toh(r->status);
    const uint16_t rlen = le16toh(r->length);
    if (status != 0) return !out.empty();
    if (8u + rlen > resp.size()) return false;

    out.insert(out.end(), r->data, r->data + rlen);
    offset = static_cast<uint16_t>(offset + rlen);
    if (rlen < kChunk) break;
  }
  return !out.empty();
}

bool IwmDevice::read_nvm() {
  std::vector<uint8_t> sw, hw8k, mac_ov, phy_sku, reg;
  const bool has_sw = nvm_read_section(IWM_NVM_SECTION_TYPE_SW, sw);
  const bool has_hw = nvm_read_section(IWM_NVM_SECTION_TYPE_HW_8000, hw8k);
  const bool has_ov = nvm_read_section(IWM_NVM_SECTION_TYPE_MAC_OVERRIDE, mac_ov);
  const bool has_sku = nvm_read_section(IWM_NVM_SECTION_TYPE_PHY_SKU, phy_sku);
  const bool has_reg = nvm_read_section(IWM_NVM_SECTION_TYPE_REGULATORY, reg);

  _log("NVM sections: SW=" + std::to_string(sw.size()) +
       " HW8K=" + std::to_string(hw8k.size()) +
       " MAC_OV=" + std::to_string(mac_ov.size()) +
       " PHY_SKU=" + std::to_string(phy_sku.size()) +
       " REG=" + std::to_string(reg.size()));

  if (has_sku && phy_sku.size() >= 4) {
    uint32_t radio_cfg = 0;
    std::memcpy(&radio_cfg, phy_sku.data(), 4);
    radio_cfg = le32toh(radio_cfg);
    _nvm_tx_ant = static_cast<uint8_t>((radio_cfg >> 24) & 0xFu);
    _nvm_rx_ant = static_cast<uint8_t>((radio_cfg >> 28) & 0xFu);
  }

  /* Extract MAC from MAC_OVERRIDE or HW_8000 (Intel 8000/9000 layout) */
  bool got_mac = false;
  if (has_ov && mac_ov.size() >= 8) {
    /* MAO section at word offset 1 (byte offset 2), no byte swapping (mac80211.cpp:697) */
    const uint8_t *cand = mac_ov.data() + 2;
    if (!(cand[0] == 0 && cand[1] == 0 && cand[2] == 0) &&
        !(cand[0] == 0xFF && cand[1] == 0xFF && cand[2] == 0xFF) &&
        (cand[0] & 1) == 0) {
      std::memcpy(_hw_mac.data(), cand, 6);
      got_mac = true;
    }
  }
  if (!got_mac && nic_lock()) {
    /* Read OTP MAC address from WFMP PRPH registers (mac80211.cpp:725) */
    const uint32_t m0 = read_prph(IWM_WFMP_MAC_ADDR_0);
    const uint32_t m1 = read_prph(IWM_WFMP_MAC_ADDR_1);
    nic_unlock();
    const uint8_t cand[6] = {
        uint8_t((m0 >> 24) & 0xFF), uint8_t((m0 >> 16) & 0xFF),
        uint8_t((m0 >> 8) & 0xFF),  uint8_t((m0 >> 0) & 0xFF),
        uint8_t((m1 >> 8) & 0xFF),  uint8_t((m1 >> 0) & 0xFF),
    };
    if (!(cand[0] == 0 && cand[1] == 0 && cand[2] == 0) &&
        !(cand[0] == 0xFF && cand[1] == 0xFF && cand[2] == 0xFF)) {
      std::memcpy(_hw_mac.data(), cand, 6);
      got_mac = true;
    }
  }
  if (has_sw && sw.size() >= 2 && has_reg) {
    uint16_t nvm_ver = 0;
    std::memcpy(&nvm_ver, sw.data(), 2);
    const size_t lar_word = (le16toh(nvm_ver) < 0xE39) ? IWM_NVM_LAR_OFFSET_8000_OLD : IWM_NVM_LAR_OFFSET_8000;
    if (reg.size() >= (lar_word + 1) * 2) {
      uint16_t lar = 0;
      std::memcpy(&lar, reg.data() + lar_word * 2, 2);
      _nvm_lar_enabled = (le16toh(lar) & IWM_NVM_LAR_ENABLED_8000) != 0;
    }
  }

  _log("NVM parsed: hw_mac=" + mac_str(_hw_mac.data()) +
       " tx_ant=" + hex16(valid_tx_ant()) + " rx_ant=" + hex16(valid_rx_ant()) +
       " lar=" + (_nvm_lar_enabled ? "on" : "off"));
  return true;
}

uint8_t IwmDevice::valid_tx_ant() const {
  uint8_t a = static_cast<uint8_t>((_fw.phy_config & IWM_FW_PHY_CFG_TX_CHAIN) >> IWM_FW_PHY_CFG_TX_CHAIN_POS);
  if (_nvm_tx_ant) a &= _nvm_tx_ant;
  return a ? a : 0x3u;
}

uint8_t IwmDevice::valid_rx_ant() const {
  uint8_t a = static_cast<uint8_t>((_fw.phy_config & IWM_FW_PHY_CFG_RX_CHAIN) >> IWM_FW_PHY_CFG_RX_CHAIN_POS);
  if (_nvm_rx_ant) a &= _nvm_rx_ant;
  return a ? a : 0x3u;
}

void IwmDevice::store_phy_db(const iwm_calib_res_notif_phy_db *notif, size_t payload_len) {
  const uint16_t type = le16toh(notif->type);
  const uint16_t len = le16toh(notif->length);
  if (4u + len > payload_len) return;

  uint16_t chg_id = 0;
  if ((type == IWM_PHY_DB_CALIB_CHG_PAPD || type == IWM_PHY_DB_CALIB_CHG_TXP) && len >= 2) {
    std::memcpy(&chg_id, notif->data, 2);
    chg_id = le16toh(chg_id);
  }
  for (auto &e : _phy_db) {
    if (e.type == type && e.chg_id == chg_id) {
      e.data.assign(notif->data, notif->data + len);
      return;
    }
  }
  PhyDbEntry e;
  e.type = type;
  e.chg_id = chg_id;
  e.data.assign(notif->data, notif->data + len);
  _phy_db.push_back(std::move(e));
}

bool IwmDevice::send_phy_db_data() {
  /* Replay in standard order: CFG (1), CALIB_NCH (2), PAPD (4), TXP (5) */
  const uint16_t order[] = {IWM_PHY_DB_CFG, IWM_PHY_DB_CALIB_NCH,
                            IWM_PHY_DB_CALIB_CHG_PAPD, IWM_PHY_DB_CALIB_CHG_TXP};
  unsigned sent = 0;
  for (uint16_t t : order) {
    for (const auto &e : _phy_db) {
      if (e.type != t || e.data.empty()) continue;
      std::vector<uint8_t> buf(sizeof(iwm_phy_db_cmd_hdr) + e.data.size());
      auto *hdr = reinterpret_cast<iwm_phy_db_cmd_hdr *>(buf.data());
      hdr->type = htole16(e.type);
      hdr->length = htole16(static_cast<uint16_t>(e.data.size()));
      std::memcpy(buf.data() + sizeof(*hdr), e.data.data(), e.data.size());
      if (send_cmd(IWM_PHY_DB_CMD, buf.data(), buf.size(), false, nullptr, false) != 0) {
        _log("ERR: PHY_DB_CMD failed for type=" + std::to_string(e.type) + " chg=" + std::to_string(e.chg_id));
        return false;
      }
      sent++;
    }
  }
  _log("Replayed " + std::to_string(sent) + " PHY_DB calibration sections");
  return true;
}

bool IwmDevice::send_sf_config(uint32_t state) {
  iwm_sf_cfg_cmd sf{};
  sf.state = htole32(state);
  sf.watermark[IWM_SF_LONG_DELAY_ON] = htole32(IWM_SF_W_MARK_SCAN);
  sf.watermark[IWM_SF_FULL_ON] = htole32(state == IWM_SF_FULL_ON ? IWM_SF_W_MARK_LEGACY : IWM_SF_W_MARK_MIMO2);
  for (unsigned i = 0; i < IWM_SF_NUM_SCENARIO; i++) {
    for (unsigned j = 0; j < IWM_SF_NUM_TIMEOUT_TYPES; j++) {
      sf.long_delay_timeouts[i][j] = htole32(IWM_SF_LONG_DELAY_AGING_TIMER);
    }
  }
  if (state == IWM_SF_FULL_ON) {
    for (unsigned i = 0; i < IWM_SF_NUM_SCENARIO; i++) {
      sf.full_on_timeouts[i][0] = htole32(i == 2 ? IWM_SF_MCAST_AGING : IWM_SF_UNICAST_AGING);
      sf.full_on_timeouts[i][1] = htole32(i == 2 ? IWM_SF_MCAST_IDLE : IWM_SF_UNICAST_IDLE);
    }
  } else {
    for (unsigned i = 0; i < IWM_SF_NUM_SCENARIO; i++) {
      sf.full_on_timeouts[i][0] = htole32(IWM_SF_AGING_DEF);
      sf.full_on_timeouts[i][1] = htole32(IWM_SF_IDLE_DEF);
    }
  }
  return send_cmd(IWM_REPLY_SF_CFG_CMD, &sf, sizeof(sf), false) == 0;
}

bool IwmDevice::send_tx_ant_cfg() {
  iwm_tx_ant_cfg_cmd cmd{};
  cmd.valid = htole32(valid_tx_ant());
  return send_cmd(IWM_TX_ANT_CONFIGURATION_CMD, &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::send_phy_cfg(IwmUcodeType type) {
  const unsigned idx = static_cast<unsigned>(type);
  iwm_phy_cfg_cmd cmd{};
  cmd.phy_cfg = htole32(_fw.phy_config);
  cmd.calib_control.flow_trigger = htole32(_fw.calib_flow[idx]);
  cmd.calib_control.event_trigger = htole32(_fw.calib_event[idx]);
  return send_cmd(IWM_PHY_CONFIGURATION_CMD, &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::send_bt_coex() {
  iwm_bt_coex_cmd cmd{};
  cmd.mode = htole32(_opt.bt_coex);
  cmd.enabled_modules = 0;
  _log("BT_CONFIG: mode=" + std::to_string(_opt.bt_coex) + " enabled_modules=0");
  return send_cmd(IWM_BT_CONFIG, &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::send_soc_conf() {
  if (!_fw.has_capa(IWM_UCODE_TLV_CAPA_SOC_LATENCY_SUPPORT)) return true;
  iwm_soc_configuration_cmd cmd{};
  if (iwm_is_discrete(_proxy.device())) {
    /* The 9260 has its own crystal: no SoC latency to declare (iwl_set_soc_latency). */
    cmd.flags = htole32(IWM_SOC_CONFIG_CMD_FLAGS_DISCRETE);
    cmd.latency = 0;
  } else {
    /* Integrated CNVi 9560: VER_2 bitmask, LTR delay 200us, xtal latency 650us (from hal_iwm) */
    cmd.flags = htole32(IWM_SOC_FLAGS_LTR_APPLY_DELAY_200 & IWM_SOC_FLAGS_LTR_APPLY_DELAY_MASK);
    cmd.latency = htole32(650);
  }
  return send_cmd(IWM_WIDE_ID(IWM_SYSTEM_GROUP, IWM_SOC_CONFIGURATION_CMD), &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::send_dqa_enable() {
  if (!_fw.has_capa(IWM_UCODE_TLV_CAPA_DQA_SUPPORT)) return true;
  iwm_dqa_enable_cmd cmd{};
  cmd.cmd_queue = htole32(_cmdqid);
  return send_cmd(IWM_WIDE_ID(IWM_DATA_PATH_GROUP, IWM_DQA_ENABLE_CMD), &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::add_aux_sta() {
  if (!enable_txq(IWM_AUX_STA_ID, _auxqid, IWM_TX_FIFO_MCAST, 0, IWM_MAX_TID_COUNT, 0)) return false;

  iwm_add_sta_cmd cmd{};
  cmd.sta_id = IWM_AUX_STA_ID;
  if (_fw.has_api(IWM_UCODE_TLV_API_STA_TYPE)) cmd.station_type = IWM_STA_AUX_ACTIVITY;
  cmd.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(IWM_MAC_INDEX_AUX, 0));
  cmd.tfd_queue_msk = htole32(1u << _auxqid);
  cmd.tid_disable_tx = htole16(0xFFFFu);

  uint32_t st = 0;
  const int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
  if (err || (st & IWM_ADD_STA_STATUS_MASK) != IWM_ADD_STA_SUCCESS) {
    _log("ERR: add_aux_sta failed err=" + std::to_string(err) + " status=" + hex32(st));
    return false;
  }
  return true;
}

bool IwmDevice::send_phy_ctxt(unsigned phy_id, uint8_t channel, unsigned width_mhz, uint32_t action) {
  const bool is_2g = (channel <= 14);
  uint8_t width = (width_mhz >= 80 && !is_2g) ? IWM_PHY_VHT_CHANNEL_MODE80
                  : (width_mhz >= 40)         ? IWM_PHY_VHT_CHANNEL_MODE40
                                              : IWM_PHY_VHT_CHANNEL_MODE20;
  uint8_t pos = IWM_PHY_VHT_CTRL_POS_1_BELOW;
  if (width == IWM_PHY_VHT_CHANNEL_MODE80) {
    const int p = primary80_ctrl_pos(channel);
    if (p >= 0) pos = static_cast<uint8_t>(p);
    else width = IWM_PHY_VHT_CHANNEL_MODE20;
  } else if (width == IWM_PHY_VHT_CHANNEL_MODE40) {
    const int p = primary40_ctrl_pos(channel);
    if (p >= 0) pos = static_cast<uint8_t>(p);
    else width = IWM_PHY_VHT_CHANNEL_MODE20;
  }

  const uint8_t rx_ant = valid_rx_ant();
  const uint8_t chains = (rx_ant & (rx_ant - 1)) ? 2 : 1;
  const uint32_t rxchain = (uint32_t(rx_ant) << IWM_PHY_RX_CHAIN_VALID_POS) |
                           (uint32_t(chains) << IWM_PHY_RX_CHAIN_CNT_POS) |
                           (uint32_t(chains) << IWM_PHY_RX_CHAIN_MIMO_CNT_POS);

  if (_fw.has_capa(IWM_UCODE_TLV_CAPA_ULTRA_HB_CHANNELS)) {
    iwm_phy_context_cmd_uhb cmd{};
    cmd.id_and_color = htole32(IWM_FW_CMD_ID_AND_COLOR(phy_id, 0));
    cmd.action = htole32(action);
    cmd.ci.channel = htole32(channel);
    cmd.ci.band = is_2g ? IWM_PHY_BAND_24 : IWM_PHY_BAND_5;
    cmd.ci.width = width;
    cmd.ci.ctrl_pos = pos;
    cmd.txchain_info = htole32(valid_tx_ant());
    cmd.rxchain_info = htole32(rxchain);
    return send_cmd(IWM_PHY_CONTEXT_CMD, &cmd, sizeof(cmd), false) == 0;
  }
  iwm_phy_context_cmd cmd{};
  cmd.id_and_color = htole32(IWM_FW_CMD_ID_AND_COLOR(phy_id, 0));
  cmd.action = htole32(action);
  cmd.ci.band = is_2g ? IWM_PHY_BAND_24 : IWM_PHY_BAND_5;
  cmd.ci.channel = channel;
  cmd.ci.width = width;
  cmd.ci.ctrl_pos = pos;
  cmd.txchain_info = htole32(valid_tx_ant());
  cmd.rxchain_info = htole32(rxchain);
  return send_cmd(IWM_PHY_CONTEXT_CMD, &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::send_mac_ctxt(uint32_t action, const uint8_t mac[6]) {
  static constexpr uint8_t kBcast[6] = {0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF};
  static constexpr uint8_t kAwdlBssid[6] = {0x00, 0x25, 0x00, 0xFF, 0x94, 0x73};
  iwm_mac_ctx_cmd cmd{};
  /* ROLE SWAP EXPERIMENT: listener owns MAC1/TSF B, STA owns MAC0/TSF A
   * (matches the verified PoC COEX-SHARED layout). */
  cmd.id_and_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
  cmd.action = htole32(action);
  cmd.mac_type = htole32(IWM_FW_MAC_TYPE_LISTENER);
  cmd.tsf_id = htole32(IWM_TSF_ID_B);
  std::memcpy(cmd.node_addr, mac, 6);
  /* When IN_PROMISC is cleared for an active RX Block Ack peer station, set the
   * AWDL BSSID so Intel firmware keeps accepting unicast AWDL frames and sends
   * hardware Block ACKs (matches iwx.cpp / ForbiddenItlwm PR #57). */
  const bool rx_ba_filtered = (!_promisc && _ba_station);
  std::memcpy(cmd.bssid_addr, rx_ba_filtered ? kAwdlBssid : kBcast, 6);
  cmd.cck_rates = htole32(_channel <= 14 ? 0x0Fu : 0u);
  cmd.ofdm_rates = htole32(0x15u); /* 6, 12, 24 Mbps basic ACK rates — required for fast RX ACKs on 9560 */
  cmd.short_slot = htole32(_channel > 14 ? IWM_MAC_FLG_SHORT_SLOT : 0u);
  /* Initialize EDCA / FIFO mapping on the LISTENER MAC context (matches ForbiddenItlwm-iwm):
   * zeroed cw_min/cw_max/aifsn/fifos_mask leaves LMAC TX FIFO_BE without valid EDCA timing. */
  struct EdcaDef {
    uint8_t ac, fifo, aifsn;
    uint16_t cw_min, cw_max, txop_us;
  };
  const EdcaDef edca[IWM_AC_NUM] = {
      {IWM_AC_BK, IWM_TX_FIFO_BK, 7, 15, 1023, 0},
      {IWM_AC_BE, IWM_TX_FIFO_BE, 3, 15, 1023, _opt.edca_txop_us},
      {IWM_AC_VI, IWM_TX_FIFO_VI, 2, 7, 15, 3008},
      {IWM_AC_VO, IWM_TX_FIFO_VO, 2, 3, 7, 1504},
  };
  for (const auto &e : edca) {
    auto &a = cmd.ac[e.ac];
    a.cw_min = htole16(e.cw_min);
    a.cw_max = htole16(e.cw_max);
    a.aifsn = e.aifsn;
    a.fifos_mask = static_cast<uint8_t>(1u << e.fifo);
    a.edca_txop = htole16(e.txop_us);
  }
  cmd.qos_flags = htole32(IWM_MAC_QOS_FLG_UPDATE_EDCA);
  const uint32_t filter = (_promisc ? IWM_MAC_FILTER_IN_PROMISC : 0u) |
                          IWM_MAC_FILTER_IN_CONTROL_AND_MGMT |
                          IWM_MAC_FILTER_ACCEPT_GRP |
                          IWM_MAC_FILTER_IN_BEACON |
                          IWM_MAC_FILTER_IN_PROBE_REQUEST |
                          IWM_MAC_FILTER_IN_CRC32;
  cmd.filter_flags = htole32(filter);
  return send_cmd(IWM_MAC_CONTEXT_CMD, &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::send_binding(uint32_t action) {
  iwm_binding_cmd cmd{};
  cmd.id_and_color = htole32(IWM_FW_CMD_ID_AND_COLOR(0, 0));
  cmd.action = htole32(action);
  cmd.macs[0] = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
  for (unsigned i = 1; i < IWM_MAX_MACS_IN_BINDING; i++) cmd.macs[i] = htole32(IWM_FW_CTXT_INVALID);
  cmd.phy = htole32(IWM_FW_CMD_ID_AND_COLOR(0, 0));
  cmd.lmac_id = htole32((_channel <= 14 || !_fw.has_capa(IWM_UCODE_TLV_CAPA_CDB_SUPPORT))
                            ? IWM_LMAC_24G_INDEX
                            : IWM_LMAC_5G_INDEX);

  const size_t sz = _fw.has_capa(IWM_UCODE_TLV_CAPA_BINDING_CDB_SUPPORT)
                        ? sizeof(iwm_binding_cmd)
                        : sizeof(iwm_binding_cmd_v1);
  uint32_t st = 0;
  const int err = send_cmd_status(IWM_BINDING_CONTEXT_CMD, &cmd, sz, &st);
  if (err || st != 0) {
    _log("ERR: BINDING_CONTEXT_CMD err=" + std::to_string(err) + " status=" + hex32(st));
    return false;
  }
  return true;
}

bool IwmDevice::add_monitor_sta() {
  iwm_add_sta_cmd cmd{};
  cmd.sta_id = IWM_MONITOR_STA_ID;
  if (_fw.has_api(IWM_UCODE_TLV_API_STA_TYPE)) cmd.station_type = IWM_STA_GENERAL_PURPOSE;
  cmd.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
  /* Advertise supported width + 2SS MIMO (on 2x2 cards like 9560) so monitor TX
   * can use 2-stream HT MCS 15 (0xC10F/0xE10F) and 40/80 MHz rates cleanly. */
  const uint8_t tx_ant = valid_tx_ant();
  const bool mimo2 = (tx_ant & (tx_ant - 1u)) != 0;
  const uint32_t fat = (_width_mhz >= 80 && _channel > 14) ? IWM_STA_FLG_FAT_EN_80MHZ
                       : (_width_mhz >= 40)                ? IWM_STA_FLG_FAT_EN_40MHZ
                                                           : IWM_STA_FLG_FAT_EN_20MHZ;
  cmd.tfd_queue_msk = htole32(1u << _monqid);
  cmd.station_flags = htole32(fat | (mimo2 ? IWM_STA_FLG_MIMO_EN_MIMO2 : IWM_STA_FLG_MIMO_EN_SISO));
  cmd.station_flags_msk = htole32(IWM_STA_FLG_FAT_EN_MSK | IWM_STA_FLG_MIMO_EN_MSK);
  cmd.tid_disable_tx = htole16(0xFFFFu);

  uint32_t st = 0;
  const int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
  if (err || (st & IWM_ADD_STA_STATUS_MASK) != IWM_ADD_STA_SUCCESS) {
    _log("ERR: ADD_STA(monitor) err=" + std::to_string(err) + " status=" + hex32(st));
    return false;
  }
  return true;
}

bool IwmDevice::send_mcc_update(const char alpha2[2]) {
  if (!_fw.has_capa(IWM_UCODE_TLV_CAPA_LAR_SUPPORT)) return true;
  iwm_mcc_update_cmd cmd{};
  cmd.mcc = htole16(static_cast<uint16_t>((uint16_t(uint8_t(alpha2[0])) << 8) | uint8_t(alpha2[1])));
  cmd.source_id = (_fw.has_api(IWM_UCODE_TLV_API_WIFI_MCC_UPDATE) ||
                   _fw.has_capa(IWM_UCODE_TLV_CAPA_LAR_MULTI_MCC))
                      ? IWM_MCC_SOURCE_GET_CURRENT
                      : IWM_MCC_SOURCE_OLD_FW;
  std::vector<uint8_t> resp;
  const int err = send_cmd(IWM_MCC_UPDATE_CMD, &cmd, sizeof(cmd), true, &resp);
  if (err == 0 && resp.size() >= sizeof(iwm_mcc_update_resp_v3)) {
    const auto *r = reinterpret_cast<const iwm_mcc_update_resp_v3 *>(resp.data());
    const uint16_t got = le16toh(r->mcc);
    char cc[3] = {char((got >> 8) & 0xFF), char(got & 0xFF), 0};
    _log(std::string("LAR MCC_UPDATE('") + alpha2[0] + alpha2[1] + "') -> country='" + cc +
         "' channels=" + std::to_string(le32toh(r->n_channels)) +
         " status=" + std::to_string(le32toh(r->status)));
  }
  return err == 0;
}

bool IwmDevice::send_mcast_filter_pass_all() {
  iwm_mcast_filter_cmd cmd{};
  cmd.filter_own = 0;
  cmd.pass_all = 1;
  return send_cmd(IWM_MCAST_FILTER_CMD, &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::send_mac_power_for(uint32_t mac_id_and_color) {
  iwm_mac_power_cmd cmd{};
  cmd.id_and_color = htole32(mac_id_and_color);
  cmd.keep_alive_seconds = htole16(25);
  return send_cmd(IWM_MAC_PM_POWER_TABLE, &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::send_mac_power() {
  return send_mac_power_for(IWM_FW_CMD_ID_AND_COLOR(1, 0));
}

bool IwmDevice::send_time_quota(bool with_sta_binding) {
  if (_fw.has_capa(IWM_UCODE_TLV_CAPA_DYNAMIC_QUOTA)) {
    if (!with_sta_binding)
      _log("Firmware uses DYNAMIC_QUOTA (skipping static TIME_QUOTA_CMD)");
    return true;
  }
  iwm_time_quota_cmd cmd{};
  for (unsigned i = 0; i < IWM_MAX_BINDINGS; i++) {
    cmd.quotas[i].id_and_color = htole32(IWM_FW_CTXT_INVALID);
  }
  cmd.quotas[0].id_and_color = htole32(IWM_FW_CMD_ID_AND_COLOR(0, 0));
  if (with_sta_binding) {
    cmd.quotas[0].quota = htole32(IWM_MAX_QUOTA / 2);
    cmd.quotas[1].id_and_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
    cmd.quotas[1].quota = htole32(IWM_MAX_QUOTA / 2);
  } else {
    cmd.quotas[0].quota = htole32(IWM_MAX_QUOTA);
  }
  return send_cmd(IWM_TIME_QUOTA_CMD, &cmd, sizeof(cmd), false) == 0;
}

bool IwmDevice::disable_beacon_filter() {
  iwm_beacon_filter_cmd cmd{};
  return send_cmd(IWM_REPLY_BEACON_FILTERING_CMD, &cmd, sizeof(cmd), false) == 0;
}

void IwmDevice::dump_fw_error() {
  if (_lmac_err_ptr >= 0x800000) {
    iwm_error_event_table t{};
    if (read_mem(_lmac_err_ptr, &t, sizeof(t) / 4) && t.valid) {
      _log("LMAC ERROR: id=" + hex32(t.error_id) + " valid=" + std::to_string(t.valid) +
           " pc=" + hex32(t.log_pc) + " blink2=" + hex32(t.blink2) +
           " ilink1=" + hex32(t.ilink1) + " data1=" + hex32(t.data1) +
           " data2=" + hex32(t.data2) + " data3=" + hex32(t.data3) +
           " last_cmd=" + hex32(t.last_cmd_id) + " fh=" + hex32(t.flow_handler));
    }
  }
  if (_umac_err_ptr >= 0x800000) {
    iwm_umac_error_event_table u{};
    if (read_mem(_umac_err_ptr, &u, sizeof(u) / 4) && u.valid) {
      _log("UMAC ERROR: id=" + hex32(u.error_id) + " valid=" + std::to_string(u.valid) +
           " blink1=" + hex32(u.blink1) + " blink2=" + hex32(u.blink2) +
           " data1=" + hex32(u.data1) + " data2=" + hex32(u.data2) +
           " cmd_hdr=" + hex32(u.cmd_header));
    }
  }
  _log("  MONQ cur=" + std::to_string(_monq.cur) + " tail=" + std::to_string(_monq.tail) +
       " queued=" + std::to_string(_monq.queued) + " tx_resp=" + std::to_string(_tx_resp_count));
  for (unsigned k = 0; k < _tx_trace.size(); k++) {
    const auto &t = _tx_trace[(_tx_trace_pos + k) % _tx_trace.size()];
    if (!t.valid) continue;
    _log("  LAST_TX idx=" + hex16(t.idx) + " len=" + std::to_string(t.len) +
         " hdr=" + std::to_string(t.hdrlen) + " tb1=" + std::to_string(t.tb1_len) +
         " fc=" + hex16(uint16_t(t.fc0 | (uint16_t(t.fc1) << 8))) +
         " da=" + mac_str(t.da) + " rnf=" + hex32(t.rate_n_flags) + " flg=" + hex32(t.tx_flags));
  }
  for (unsigned k = 0; k < _rx_trace.size(); k++) {
    const auto &r = _rx_trace[(_rx_trace_pos + k) % _rx_trace.size()];
    if (!r.valid) continue;
    _log("  LAST_RX ch=" + std::to_string(r.ch) + " len=" + std::to_string(r.len) +
         " fc=" + hex16(uint16_t(r.fc0 | (uint16_t(r.fc1) << 8))) +
         " sa=" + mac_str(r.sa) + " da=" + mac_str(r.da) + " rnf=" + hex32(r.rate_n_flags));
  }
}

/* ---- Top-level Bring-up Sequences ---- */

bool IwmDevice::start(std::string &error) {
  /* STAGE 1: Open RegProxy & Identify Hardware (retry briefly after UMDF driver bind) */
  _log("=== STAGE 1: Open RegProxy & Probe Registers ===");
  bool opened = false;
  for (int attempt = 0; attempt < 8; attempt++) {
    std::string open_err;
    if (_proxy.open(open_err, kIntelVendor, kDev9560) ||
        _proxy.open(open_err, kIntelVendor, kDev9260) ||
        _proxy.open(open_err, kIntelVendor, kDev8265)) {
      _hw_rev_raw = rd(IWM_CSR_HW_REV);
      if (_hw_rev_raw != 0xFFFFFFFFu && _hw_rev_raw != 0u) {
        opened = true;
        break;
      }
      _proxy.close();
      open_err = "CSR_HW_REV read " + hex32(_hw_rev_raw) + " (waiting for PCIe wake)";
    }
    error = open_err;
    delay_us(250000);
  }
  if (!opened) return false;

  /* Load the card's own firmware before the first register write. */
  const bool is_8265 = iwm_is_8265(_proxy.device());
  const std::string &fw_path = is_8265 ? _opt.fw_path_8265
                                       : (iwm_is_discrete(_proxy.device()) ? _opt.fw_path_9260 : _opt.fw_path);
  if (!iwm_load_firmware_file(fw_path, _fw, error)) {
    _proxy.close();
    return false;
  }
  if (is_8265 && _fw.api_ver != 36u) {
    error = "Intel 8265 requires API 36 firmware; loaded API " + std::to_string(_fw.api_ver);
    _proxy.close();
    return false;
  }
  _log("Loaded firmware: " + _fw.version_str + " (API " + std::to_string(_fw.api_ver) +
       ", PHY_SKU=" + hex32(_fw.phy_config) +
       ", paging=" + std::to_string(_fw.paging_mem_size) + " B" +
       ", DQA=" + (_fw.has_capa(IWM_UCODE_TLV_CAPA_DQA_SUPPORT) ? "1" : "0") +
       ", UHB=" + (_fw.has_capa(IWM_UCODE_TLV_CAPA_ULTRA_HB_CHANNELS) ? "1" : "0") + ")");

  _cmdqid = _fw.has_capa(IWM_UCODE_TLV_CAPA_DQA_SUPPORT) ? IWM_DQA_CMD_QUEUE : IWM_CMD_QUEUE_LEGACY;
  _auxqid = _fw.has_capa(IWM_UCODE_TLV_CAPA_DQA_SUPPORT) ? IWM_DQA_AUX_QUEUE : IWM_AUX_QUEUE_LEGACY;
  _monqid = _fw.has_capa(IWM_UCODE_TLV_CAPA_DQA_SUPPORT) ? IWM_DQA_INJECT_MONITOR_QUEUE : IWM_AUX_QUEUE_LEGACY;

  _hw_rev = (_hw_rev_raw & 0xFFF0u) | (iwm_hw_rev_step(_hw_rev_raw << 2) << 2);
  _hw_rf_id = rd(IWM_CSR_HW_RF_ID);
  _log("Opened PCI " + hex16(_proxy.vendor()) + ":" + hex16(_proxy.device()) +
       " subsys " + hex16(_proxy.subsystem_vendor()) + ":" + hex16(_proxy.subsystem()) +
       " BAR0=" + std::to_string(_proxy.bar_len()) +
       " HW_REV=" + hex32(_hw_rev_raw) + " (norm " + hex32(_hw_rev) + ")" +
       " RF_ID=" + hex32(_hw_rf_id));

  if (!start_hw(error)) return false;

  if (is_8265) {
    if (!nic_lock()) {
      error = "Stage 1 nic_lock failed";
      return false;
    }
    nic_unlock();
    _log("STAGE 1 OK: 8000-family CSR/PRPH access verified; legacy RX selected, rfkill=" +
         std::string(_rfkill ? "ON" : "OFF"));
  } else if (nic_lock()) {
    /* 9000-series WFPM + C-step check (from hal_iwm ItlIwm/iwm_attach) */
    write_prph(IWM_WFPM_CTRL_REG, read_prph(IWM_WFPM_CTRL_REG) | IWM_ENABLE_WFPM);
    const uint32_t aux_misc = read_prph(IWM_AUX_MISC_REG);
    const uint32_t hw_step = (aux_misc >> IWM_HW_STEP_LOCATION_BITS) & 0xFu;
    nic_unlock();
    _log("STAGE 1 OK: nic_lock/PRPH verified! AUX_MISC=" + hex32(aux_misc) +
         " hw_step=" + std::to_string(hw_step) + " rfkill=" + (_rfkill ? "ON" : "OFF"));
  } else {
    error = "Stage 1 nic_lock failed";
    return false;
  }

  if (_rfkill) {
    error = "Hardware RF-Kill switch is active";
    return false;
  }

  /* STAGE 2: Allocate 36-bit DMA Rings & Arm Close Ops BEFORE any DMA */
  _log("=== STAGE 2: Allocate 36-bit DMA Rings & Arm Close Ops ===");
  if (!alloc_rings(error)) return false;
  arm_close_ops();
  _started = true;

  /* STAGE 3A: Boot INIT Firmware (NVM + PHY_DB calibration) */
  _log("=== STAGE 3A: Boot INIT uCode (NVM + PHY Calibration) ===");
  _init_complete = false;
  _phy_db.clear();
  if (!load_ucode_wait_alive(IwmUcodeType::Init, error)) return false;

  read_nvm();

  if (!send_sf_config(IWM_SF_INIT_OFF)) { error = "INIT SF_CFG failed"; return false; }
  if (!send_tx_ant_cfg()) { error = "INIT TX_ANT_CFG failed"; return false; }
  if (!send_phy_cfg(IwmUcodeType::Init)) { error = "INIT PHY_CFG failed"; return false; }

  if (!wait_for([&] { return _init_complete; }, 4000)) {
    error = "timeout waiting for INIT_COMPLETE_NOTIF (got " + std::to_string(_phy_db.size()) + " PHY_DB sections)";
    dump_fw_error();
    return false;
  }
  _log("STAGE 3A OK: INIT_COMPLETE received! Collected " + std::to_string(_phy_db.size()) + " PHY_DB sections");

  /* STAGE 3B: Stop -> Restart -> Boot REGULAR Firmware + Paging + Init HW */
  _log("=== STAGE 3B: Boot REGULAR uCode + Paging + MVM Init ===");
  stop_device();
  if (!start_hw(error)) return false;
  if (!load_ucode_wait_alive(IwmUcodeType::Regular, error)) return false;

  if (!setup_and_send_paging()) { error = "FW paging setup failed"; return false; }
  if (!send_tx_ant_cfg()) { error = "RT TX_ANT_CFG failed"; return false; }
  if (!send_phy_db_data()) { error = "PHY_DB replay failed"; return false; }
  if (!send_phy_cfg(IwmUcodeType::Regular)) { error = "RT PHY_CFG failed"; return false; }
  if (!send_bt_coex()) { error = "BT_CONFIG failed"; return false; }
  if (!send_soc_conf()) { error = "SOC_CONFIGURATION failed"; return false; }
  if (!send_dqa_enable()) { error = "DQA_ENABLE failed"; return false; }
  if (!add_aux_sta()) { error = "ADD_AUX_STA failed"; return false; }

  /* Add the 3 initial PHY contexts (hal_iwm iwm_init_hw does this before monitor/run) */
  for (unsigned i = 0; i < IWM_NUM_PHY_CTX; i++) {
    if (!send_phy_ctxt(i, 1, 20, IWM_FW_CTXT_ACTION_ADD)) {
      error = "initial PHY_CONTEXT_CMD(ADD) #" + std::to_string(i) + " failed";
      return false;
    }
  }

  /* FW thermal thresholds (CT_KILL_BY_FW) + Device power save OFF */
  {
    if (_fw.has_capa(IWM_UCODE_TLV_CAPA_CT_KILL_BY_FW)) {
      uint8_t ths[20]{};
      send_cmd(IWM_WIDE_ID(0x4u, 0x04u), ths, sizeof(ths), false);
    }
    iwm_device_power_cmd pwr{};
    if (send_cmd(IWM_POWER_TABLE_CMD, &pwr, sizeof(pwr), false) != 0) {
      error = "POWER_TABLE_CMD failed";
      return false;
    }
  }

  /* LAR regulatory init ("ZZ" world domain) */
  send_mcc_update("ZZ");

  /* Enable monitor inject TX queue BEFORE ADD_STA(monitor): 9000 FW asserts 0x21A0
   * if ADD_STA references a queue bit in tfd_queue_msk that SCD_QUEUE_CFG hasn't enabled yet. */
  if (!enable_txq(IWM_MONITOR_STA_ID, _monqid, IWM_TX_FIFO_BE, 0, IWM_MAX_TID_COUNT, 0)) {
    error = "enable monitor TX queue failed";
    return false;
  }

  disable_beacon_filter();

  _log("STAGE 3B OK: REGULAR firmware fully initialized and ready!");
  return true;
}

bool IwmDevice::start_monitor(uint8_t channel, unsigned width_mhz, const uint8_t mac[6]) {
  _log("=== STAGE 4: Start Monitor/Listener on Ch " + std::to_string(channel) +
       " @ " + std::to_string(width_mhz) + " MHz (MAC " + mac_str(mac) + ") ===");
  _channel = channel;
  _width_mhz = width_mhz;
  std::memcpy(_mon_mac.data(), mac, 6);

  if (!send_phy_ctxt(0, channel, width_mhz, IWM_FW_CTXT_ACTION_MODIFY)) {
    _log("ERR: PHY_CONTEXT_CMD(MODIFY) failed for ch " + std::to_string(channel));
    return false;
  }
  if (!send_mac_ctxt(IWM_FW_CTXT_ACTION_ADD, mac)) {
    _log("ERR: MAC_CONTEXT_CMD(ADD) failed");
    return false;
  }
  if (!send_binding(IWM_FW_CTXT_ACTION_ADD)) {
    _log("ERR: BINDING_CONTEXT_CMD(ADD) failed");
    return false;
  }
  if (!add_monitor_sta()) {
    _log("ERR: ADD_STA(monitor) failed");
    return false;
  }
  if (!send_mac_ctxt(IWM_FW_CTXT_ACTION_MODIFY, mac)) {
    _log("ERR: MAC_CONTEXT_CMD(MODIFY) failed");
    return false;
  }
  if (!send_sf_config(IWM_SF_FULL_ON)) {
    _log("ERR: SF_CFG(FULL_ON) failed");
    return false;
  }
  if (!send_mcast_filter_pass_all()) {
    _log("ERR: MCAST_FILTER_CMD failed");
    return false;
  }
  if (!send_mac_power()) {
    _log("ERR: MAC_PM_POWER_TABLE failed");
    return false;
  }
  if (!send_time_quota()) {
    _log("ERR: TIME_QUOTA_CMD failed");
    return false;
  }

  _mac_added = true;
  _promisc = true;
  _log("STAGE 4 OK: Radio is LIVE and listening on Ch " + std::to_string(channel) +
       " (" + std::to_string(width_mhz) + " MHz)!");
  return true;
}

/* ---- RX Block Ack (ADDBA) peer station pool & promiscuous control ---- */

void IwmDevice::recount_ba() {
  _ba_tids = 0;
  _ba_station = false;
  for (const auto &p : _peers) {
    if (!p.used) continue;
    _ba_station = true;
    _ba_tids |= p.valid;
  }
}

bool IwmDevice::peer_drop(unsigned slot, bool emit_delba) {
  if (slot >= kPeerSlots) return false;
  PeerBaSlot &p = _peers[slot];
  if (!p.used) return true;
  const uint8_t sta_id = peer_sta_id(slot);
  if (sta_id == _agg_sta_id && (_agg_active || _agg_queue_enabled)) {
    agg_enable(false);
    _agg_sta_id = 0;
  }
  iwm_rm_sta_cmd rm{};
  rm.sta_id = sta_id;
  if (const int err = send_cmd(IWM_REMOVE_STA, &rm, sizeof(rm), true, nullptr)) {
    _log("Block Ack: peer station " + std::to_string(sta_id) + " remove refused (" +
         std::to_string(err) + ")");
    return false;
  }
  for (unsigned t = 0; t < 8; t++) {
    if (!((p.valid >> t) & 1)) continue;
    _reorder.close(p.baid[t]);
    if (emit_delba && _closed_rx_ba.size() < 32) {
      ClosedRxBa c{};
      std::memcpy(c.addr, p.addr, 6);
      c.tid = static_cast<uint8_t>(t);
      _closed_rx_ba.push_back(c);
    }
  }
  p = PeerBaSlot{};
  _ba_epoch++;
  recount_ba();
  return true;
}

int IwmDevice::peer_station(const uint8_t peer[6], bool for_tx_agg) {
  const uint64_t t_now = now_us();
  int free_slot = -1;
  int oldest = -1;
  uint64_t oldest_us = UINT64_MAX;
  for (unsigned i = 0; i < kPeerSlots; i++) {
    PeerBaSlot &p = _peers[i];
    if (p.used && std::memcmp(p.addr, peer, 6) == 0) {
      if (!p.open_us) p.open_us = t_now;
      return static_cast<int>(i);
    }
    if (!p.used && free_slot < 0) free_slot = static_cast<int>(i);
    if (p.used && !(peer_sta_id(i) == _agg_sta_id && (_agg_active || _agg_queue_enabled))) {
      const uint64_t stamp = std::max(p.open_us, p.last_rx_us);
      if (oldest < 0 || stamp < oldest_us) {
        oldest = static_cast<int>(i);
        oldest_us = stamp;
      }
    }
  }
  if (free_slot < 0) {
    if (oldest < 0) return -1;
    const PeerBaSlot &cand = _peers[oldest];
    const uint64_t cand_last = std::max(cand.open_us, cand.last_rx_us);
    if (!for_tx_agg && cand_last && t_now >= cand_last && t_now - cand_last < 10000000ull) return -1;
    if (!peer_drop(static_cast<unsigned>(oldest), true)) return -1;
    free_slot = oldest;
  }
  const uint8_t sta_id = peer_sta_id(static_cast<unsigned>(free_slot));
  iwm_add_sta_cmd cmd{};
  cmd.sta_id = sta_id;
  if (_fw.has_api(IWM_UCODE_TLV_API_STA_TYPE)) cmd.station_type = IWM_STA_LINK;
  cmd.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
  std::memcpy(cmd.addr, peer, 6);
  cmd.tid_disable_tx = htole16(0xFFFFu);
  const bool wide = _width_mhz >= 80 && _channel > 14;
  const uint8_t rx_ant = valid_rx_ant();
  const bool mimo2 = (rx_ant & (rx_ant - 1u)) != 0;
  const uint32_t flags = (wide ? IWM_STA_FLG_FAT_EN_80MHZ : IWM_STA_FLG_FAT_EN_20MHZ) |
                         (mimo2 ? IWM_STA_FLG_MIMO_EN_MIMO2 : IWM_STA_FLG_MIMO_EN_SISO) |
                         (wide ? IWM_STA_FLG_MAX_AGG_SIZE_1024K : IWM_STA_FLG_MAX_AGG_SIZE_64K);
  cmd.station_flags = htole32(flags);
  cmd.station_flags_msk = htole32(IWM_STA_FLG_FAT_EN_MSK | IWM_STA_FLG_MIMO_EN_MSK |
                                  IWM_STA_FLG_MAX_AGG_SIZE_MSK | IWM_STA_FLG_AGG_MPDU_DENS_MSK);
  uint32_t st = IWM_ADD_STA_SUCCESS;
  const int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
  if (err || (st & IWM_ADD_STA_STATUS_MASK) != IWM_ADD_STA_SUCCESS) {
    _log("Block Ack: peer station " + std::to_string(sta_id) + " refused (err=" +
         std::to_string(err) + " status=" + hex32(st) + ")");
    return -1;
  }
  PeerBaSlot &p = _peers[free_slot];
  p = PeerBaSlot{};
  p.used = true;
  std::memcpy(p.addr, peer, 6);
  p.open_us = t_now;
  recount_ba();
  return free_slot;
}

bool IwmDevice::add_rx_ba(const uint8_t peer[6], unsigned tid, uint16_t ssn, uint16_t window,
                          uint8_t token) {
  if (tid >= 8 || !_mac_added || !healthy()) return false;
  const int slot = peer_station(peer);
  if (slot < 0) return false;
  PeerBaSlot &p = _peers[slot];
  const uint8_t sta_id = peer_sta_id(static_cast<unsigned>(slot));

  /* A new dialog token replaces an older session on this peer+TID. */
  if (((p.valid >> tid) & 1u) && p.token[tid] != token) {
    iwm_add_sta_cmd rm{};
    rm.sta_id = sta_id;
    rm.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
    rm.add_modify = IWM_STA_MODE_MODIFY;
    rm.remove_immediate_ba_tid = static_cast<uint8_t>(tid);
    rm.modify_mask = IWM_STA_MODIFY_REMOVE_BA_TID;
    uint32_t rm_st = IWM_ADD_STA_SUCCESS;
    send_cmd_status(IWM_ADD_STA, &rm, sizeof(rm), &rm_st);
    _reorder.close(p.baid[tid]);
    p.baid[tid] = 0xff;
    p.valid &= static_cast<uint8_t>(~(1u << tid));
  }

  if (!((p.valid >> tid) & 1u)) {
    iwm_add_sta_cmd cmd{};
    cmd.sta_id = sta_id;
    cmd.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
    cmd.add_modify = IWM_STA_MODE_MODIFY;
    cmd.add_immediate_ba_tid = static_cast<uint8_t>(tid);
    cmd.add_immediate_ba_ssn = htole16(ssn);
    cmd.rx_ba_window = htole16(window);
    cmd.modify_mask = IWM_STA_MODIFY_ADD_BA_TID;
    uint32_t st = IWM_ADD_STA_SUCCESS;
    const int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
    if (err || (st & IWM_ADD_STA_STATUS_MASK) != IWM_ADD_STA_SUCCESS ||
        !(st & IWM_ADD_STA_BAID_VALID_MASK)) {
      if (p.valid == 0 && !(sta_id == _agg_sta_id && (_agg_active || _agg_queue_enabled))) {
        peer_drop(static_cast<unsigned>(slot), false);
      } else {
        recount_ba();
      }
      _log("Block Ack: RX session refused on station " + std::to_string(sta_id) +
           " (err=" + std::to_string(err) + " status=" + hex32(st) + ")");
      return false;
    }
    const unsigned baid = (st & IWM_ADD_STA_BAID_MASK) >> IWM_ADD_STA_BAID_SHIFT;
    if (baid >= 0x7Fu || baid >= RxReorder::kMaxBaid) {
      iwm_add_sta_cmd rm{};
      rm.sta_id = sta_id;
      rm.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
      rm.add_modify = IWM_STA_MODE_MODIFY;
      rm.remove_immediate_ba_tid = static_cast<uint8_t>(tid);
      rm.modify_mask = IWM_STA_MODIFY_REMOVE_BA_TID;
      uint32_t rm_st = IWM_ADD_STA_SUCCESS;
      send_cmd_status(IWM_ADD_STA, &rm, sizeof(rm), &rm_st);
      if (p.valid == 0 && !(sta_id == _agg_sta_id && (_agg_active || _agg_queue_enabled))) {
        peer_drop(static_cast<unsigned>(slot), false);
      } else {
        recount_ba();
      }
      return false;
    }
    p.valid |= static_cast<uint8_t>(1u << tid);
    p.token[tid] = token;
    p.baid[tid] = static_cast<uint8_t>(baid);
    p.open_us = now_us();
    _reorder.open(baid, ssn, window, RxReorder::kAwdlTimeoutUs);
    _log("Block Ack: RX session open (BAID " + std::to_string(baid) + "), station " +
         std::to_string(sta_id) + ", peer " + mac_str(peer) + ", tid " + std::to_string(tid) +
         ", ssn " + std::to_string(ssn) + ", window " + std::to_string(window));
  }
  recount_ba();
  return true;
}

bool IwmDevice::remove_rx_ba(unsigned tid, const uint8_t *peer) {
  if (tid >= 8 || !((_ba_tids >> tid) & 1u)) return true;
  bool ok = true;
  uint8_t closed[kPeerSlots]{};
  unsigned nclosed = 0;
  for (unsigned i = 0; i < kPeerSlots; i++) {
    PeerBaSlot &p = _peers[i];
    if (!p.used || !((p.valid >> tid) & 1u)) continue;
    if (peer && std::memcmp(p.addr, peer, 6) != 0) continue;
    const uint8_t sta_id = peer_sta_id(i);
    iwm_add_sta_cmd cmd{};
    cmd.sta_id = sta_id;
    cmd.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
    cmd.add_modify = IWM_STA_MODE_MODIFY;
    cmd.remove_immediate_ba_tid = static_cast<uint8_t>(tid);
    cmd.modify_mask = IWM_STA_MODIFY_REMOVE_BA_TID;
    uint32_t st = IWM_ADD_STA_SUCCESS;
    const int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
    if (err || (st & IWM_ADD_STA_STATUS_MASK) != IWM_ADD_STA_SUCCESS) {
      ok = false;
      continue;
    }
    closed[nclosed++] = p.baid[tid];
    p.baid[tid] = 0xff;
    p.valid &= static_cast<uint8_t>(~(1u << tid));
    if (p.valid == 0 && !(sta_id == _agg_sta_id && (_agg_active || _agg_queue_enabled))) {
      iwm_rm_sta_cmd rm{};
      rm.sta_id = sta_id;
      if (send_cmd(IWM_REMOVE_STA, &rm, sizeof(rm), true, nullptr) == 0) {
        p = PeerBaSlot{};
      } else {
        ok = false;
      }
    }
  }
  recount_ba();
  for (unsigned i = 0; i < nclosed; i++) _reorder.close(closed[i]);
  return ok;
}

void IwmDevice::clear_all_rx_ba(bool send_fw_remove) {
  if (_agg_active || _agg_queue_enabled) {
    if (send_fw_remove && _mac_added && healthy()) {
      agg_enable(false);
    } else {
      _agg_active = false;
      _agg_queue_enabled = false;
      reset_tx_ring(_aggq);
    }
    _agg_sta_id = 0;
  }
  for (unsigned i = 0; i < kPeerSlots; i++) {
    if (!_peers[i].used) continue;
    if (send_fw_remove && _mac_added && healthy()) {
      peer_drop(i, false);
    } else {
      _peers[i] = PeerBaSlot{};
    }
  }
  _reorder.clear();
  _closed_rx_ba.clear();
  _deferred_rx.clear();
  _ba_epoch++;
  recount_ba();
}

/* ---- TX A-MPDU (Block Ack transmit) on DQA queue 10 + IWM_LQ_CMD ---- */

bool IwmDevice::send_peer_lq_cmd(uint8_t sta_id, bool vht80, bool mimo) {
  const uint8_t tx_ant = valid_tx_ant();
  const bool has_2ss = mimo && ((tx_ant & (tx_ant - 1u)) != 0);
  const uint8_t ss_ant_bits = (tx_ant & 1u) ? 1u : 2u;
  const uint32_t ss_ant = uint32_t(ss_ant_bits) << IWM_RATE_MCS_ANT_POS;
  const uint32_t ab_ant = IWM_RATE_MCS_ANT_AB_MSK;

  iwm_lq_cmd cmd{};
  cmd.sta_id = sta_id;
  cmd.single_stream_ant_msk = ss_ant_bits;
  cmd.dual_stream_ant_msk = has_2ss ? (tx_ant & 0x3u) : ss_ant_bits;
  cmd.agg_time_limit = htole16(4000); /* 4 ms max A-MPDU air duration */
  cmd.agg_disable_start_th = 3;
  cmd.agg_frame_cnt_limit = 63; /* Intel 9000 Gen1 max subframes per A-MPDU */

  unsigned idx = 0;
  auto push_rate = [&](uint32_t rnf) {
    if (idx < IWM_LQ_MAX_RETRY_NUM) cmd.rs_table[idx++] = htole32(rnf);
  };

  if (vht80 && has_2ss) {
    const uint32_t base_2ss = (1u << IWM_RATE_VHT_MCS_NSS_POS) | IWM_RATE_MCS_VHT_MSK |
                              IWM_RATE_MCS_LDPC_MSK | IWM_RATE_MCS_CHAN_WIDTH_80 |
                              IWM_RATE_MCS_SGI_MSK | ab_ant;
    for (uint32_t mcs = 9; mcs >= 4; mcs--) push_rate(mcs | base_2ss);
    cmd.mimo_delim = static_cast<uint8_t>(idx);
    const uint32_t base_1ss = IWM_RATE_MCS_VHT_MSK | IWM_RATE_MCS_LDPC_MSK |
                              IWM_RATE_MCS_CHAN_WIDTH_80 | IWM_RATE_MCS_SGI_MSK | ss_ant;
    for (uint32_t mcs = 7; mcs >= 2; mcs--) push_rate(mcs | base_1ss);
    push_rate(0x09u | ss_ant); /* 24 Mbps OFDM */
    push_rate(0x0Bu | ss_ant); /* 18 Mbps OFDM */
    push_rate(0x05u | ss_ant); /* 12 Mbps OFDM */
    push_rate(0x0Du | ss_ant); /*  6 Mbps OFDM */
  } else if (vht80) {
    const uint32_t base_1ss = IWM_RATE_MCS_VHT_MSK | IWM_RATE_MCS_LDPC_MSK |
                              IWM_RATE_MCS_CHAN_WIDTH_80 | IWM_RATE_MCS_SGI_MSK | ss_ant;
    for (int mcs = 9; mcs >= 0; mcs--) push_rate(uint32_t(mcs) | base_1ss);
    push_rate(0x0Du | ss_ant); /* fill remaining slots with safe 6M..36M OFDM */
    push_rate(0x09u | ss_ant);
    push_rate(0x0Bu | ss_ant);
    push_rate(0x05u | ss_ant);
    push_rate(0x0Fu | ss_ant);
    push_rate(0x0Du | ss_ant);
  } else if (has_2ss) {
    const uint32_t base_2ss = IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_CHAN_WIDTH_20 |
                              IWM_RATE_MCS_SGI_MSK | ab_ant;
    for (uint32_t mcs = 15; mcs >= 10; mcs--) push_rate(mcs | base_2ss);
    cmd.mimo_delim = static_cast<uint8_t>(idx);
    const uint32_t base_1ss = IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_CHAN_WIDTH_20 |
                              IWM_RATE_MCS_SGI_MSK | ss_ant;
    for (uint32_t mcs = 7; mcs >= 2; mcs--) push_rate(mcs | base_1ss);
    push_rate(0x09u | ss_ant);
    push_rate(0x0Bu | ss_ant);
    push_rate(0x05u | ss_ant);
    push_rate(0x0Du | ss_ant);
  } else {
    const uint32_t base_1ss = IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_CHAN_WIDTH_20 |
                              IWM_RATE_MCS_SGI_MSK | ss_ant;
    for (int mcs = 7; mcs >= 0; mcs--) push_rate(uint32_t(mcs) | base_1ss);
    const uint8_t ofdm[8] = {0x0Cu, 0x08u, 0x0Au, 0x09u, 0x0Bu, 0x05u, 0x0Fu, 0x0Du};
    for (uint8_t p : ofdm) push_rate(uint32_t(p) | ss_ant);
  }
  while (idx < IWM_LQ_MAX_RETRY_NUM) push_rate(0x0Du | ss_ant);

  const int err = send_cmd(IWM_LQ_CMD, &cmd, sizeof(cmd), false);
  if (err) {
    _log("ERR: LQ_CMD sta=" + std::to_string(sta_id) + " err=" + std::to_string(err));
    return false;
  }
  _log("aggregate: LQ_CMD sta=" + std::to_string(sta_id) +
       " top=" + hex32(le32toh(cmd.rs_table[0])) +
       " mimo_delim=" + std::to_string(cmd.mimo_delim) +
       " vht80=" + (vht80 ? "1" : "0") + " 2ss=" + (has_2ss ? "1" : "0"));
  return true;
}

bool IwmDevice::agg_setup(const uint8_t peer[6], bool vht80, bool mimo) {
  if (!_mac_added || !healthy()) return false;
  if (_agg_active || _agg_queue_enabled) agg_enable(false);

  const int slot = peer_station(peer, true);
  if (slot < 0) return false;
  const uint8_t sta_id = peer_sta_id(static_cast<unsigned>(slot));

  if (!send_peer_lq_cmd(sta_id, vht80, mimo)) return false;

  _agg_sta_id = sta_id;
  _agg_active = false;
  _agg_seq = 0;
  _agg_stats = {};
  return true;
}

bool IwmDevice::agg_enable(bool on) {
  if (!_mac_added || !healthy()) {
    if (!on) {
      _agg_active = false;
      _agg_queue_enabled = false;
      reset_tx_ring(_aggq);
    }
    return !on;
  }
  if (on) {
    if (_agg_sta_id == 0) return false;
    if (_agg_active) return true;

    reset_tx_ring(_aggq);
    if (!enable_txq(_agg_sta_id, _aggqid, IWM_TX_FIFO_BE, _agg_seq, 0, 1)) {
      return false;
    }
    _agg_queue_enabled = true;

    iwm_add_sta_cmd cmd{};
    cmd.sta_id = _agg_sta_id;
    cmd.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
    cmd.add_modify = IWM_STA_MODE_MODIFY;
    cmd.modify_mask = IWM_STA_MODIFY_QUEUES | IWM_STA_MODIFY_TID_DISABLE_TX;
    cmd.tfd_queue_msk = htole32(1u << _aggqid);
    cmd.tid_disable_tx = htole16(0xFFFEu); /* enable TID 0 TX A-MPDU */
    uint32_t st = IWM_ADD_STA_SUCCESS;
    const int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
    if (err || (st & IWM_ADD_STA_STATUS_MASK) != IWM_ADD_STA_SUCCESS) {
      _log("ERR: agg_enable(on) ADD_STA sta=" + std::to_string(_agg_sta_id) +
           " err=" + std::to_string(err) + " status=" + hex32(st));
      disable_txq(_agg_sta_id, _aggqid, 0);
      _agg_queue_enabled = false;
      return false;
    }
    _agg_active = true;
    return true;
  }

  /* Disable TX A-MPDU: flush FIFO first, then unbind queue & disable SCD queue 10 */
  if (!_agg_active && !_agg_queue_enabled) return true;
  if (_agg_queue_enabled) agg_flush();

  if (_agg_sta_id != 0) {
    /* Intel 9000 DQA asserts LMAC 0x21A0 if ADD_STA(IWM_STA_MODIFY_QUEUES) clears
     * a queue bit while SCD still has that queue enabled (data1=0 vs data2=1<<10).
     * Disable TID 0 TX first (without IWM_STA_MODIFY_QUEUES), then disable SCD qid 10
     * via SCD_QUEUE_CFG(disable), matching hal_iwm/power.cpp:479-493. */
    iwm_add_sta_cmd cmd{};
    cmd.sta_id = _agg_sta_id;
    cmd.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
    cmd.add_modify = IWM_STA_MODE_MODIFY;
    cmd.modify_mask = IWM_STA_MODIFY_TID_DISABLE_TX;
    cmd.tid_disable_tx = htole16(0xFFFFu);
    cmd.station_flags_msk = htole32(IWM_STA_FLG_DISABLE_TX);
    cmd.station_flags = 0;
    uint32_t st = IWM_ADD_STA_SUCCESS;
    send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
    if (_agg_queue_enabled) disable_txq(_agg_sta_id, _aggqid, 0);
  }
  _agg_active = false;
  _agg_queue_enabled = false;
  reset_tx_ring(_aggq);
  return true;
}

bool IwmDevice::agg_pause(bool on) {
  if (!_agg_active || _agg_sta_id == 0 || !healthy()) return !on;
  iwm_add_sta_cmd cmd{};
  cmd.sta_id = _agg_sta_id;
  cmd.mac_id_n_color = htole32(IWM_FW_CMD_ID_AND_COLOR(1, 0));
  cmd.add_modify = IWM_STA_MODE_MODIFY;
  cmd.station_flags_msk = htole32(IWM_STA_FLG_DISABLE_TX);
  cmd.station_flags = htole32(on ? IWM_STA_FLG_DISABLE_TX : 0u);
  uint32_t st = IWM_ADD_STA_SUCCESS;
  const int err = send_cmd_status(IWM_ADD_STA, &cmd, sizeof(cmd), &st);
  return err == 0 && (st & IWM_ADD_STA_STATUS_MASK) == IWM_ADD_STA_SUCCESS;
}

bool IwmDevice::agg_flush() {
  if (!_agg_queue_enabled || !healthy()) {
    _aggq.tail = _aggq.cur;
    _aggq.queued = 0;
    return true;
  }
  iwm_tx_path_flush_cmd_v1 cmd{};
  cmd.queues_ctl = htole32(1u << _aggqid);
  cmd.flush_ctl = htole16(IWM_DUMP_TX_FIFO_FLUSH);
  const int err = send_cmd(IWM_TXPATH_FLUSH, &cmd, sizeof(cmd), false);
  while (_aggq.tail != _aggq.cur) {
    reset_sched(_aggqid, _aggq.tail, _agg_sta_id);
    _aggq.tail = static_cast<uint16_t>((_aggq.tail + 1u) % IWM_TX_RING_COUNT);
  }
  _aggq.queued = 0;
  return err == 0;
}

bool IwmDevice::transmit_agg(const uint8_t *qos_frame, size_t len, bool kick) {
  if (!healthy() || !_agg_active || !_agg_queue_enabled || !qos_frame || len < 26 || len > 3500) {
    return false;
  }
  if (_aggq.queued >= 64) return false;

  const size_t hdrlen = ieee80211_hdrlen(qos_frame, len);
  if (hdrlen < 26 || hdrlen > len) return false;
  const size_t body_len = len - hdrlen;

  const uint16_t idx = _aggq.cur;
  if (idx != (_agg_seq & 0xFFu)) {
    _log("ERR: agg ring/seq desync cur=" + std::to_string(idx) +
         " seq=" + std::to_string(_agg_seq));
    return false;
  }

  DmaBuf cmd_buf = _aggq.cmd_buf[idx];
  DmaBuf pay_buf = _aggq.tx_payload[idx];
  auto *devcmd = reinterpret_cast<iwm_device_cmd *>(cmd_buf.va);
  std::memset(devcmd, 0, sizeof(iwm_cmd_header) + sizeof(iwm_tx_cmd) + hdrlen + 4);

  devcmd->hdr.code = IWM_TX_CMD;
  devcmd->hdr.flags = 0;
  devcmd->hdr.idx = static_cast<uint8_t>(idx);
  devcmd->hdr.qid = _aggq.qid;

  auto *tx = reinterpret_cast<iwm_tx_cmd *>(devcmd->data);
  tx->len = htole16(static_cast<uint16_t>(len));
  tx->sta_id = _agg_sta_id;
  tx->initial_rate_index = 0;
  tx->tid_tspec = 0;
  tx->life_time = htole32(IWM_TX_CMD_LIFE_TIME_INFINITE);
  tx->rts_retry_limit = 7;
  tx->data_retry_limit = 15;

  uint32_t flags = IWM_TX_CMD_FLG_ACK | IWM_TX_CMD_FLG_STA_RATE;
  const uint64_t scratch_pa = cmd_buf.pa + sizeof(iwm_cmd_header) + offsetof(iwm_tx_cmd, scratch);
  tx->dram_lsb_ptr = htole32(static_cast<uint32_t>(scratch_pa & 0xFFFFFFFFu));
  tx->dram_msb_ptr = iwm_get_dma_hi_addr(scratch_pa);

  const size_t raw_tb1 = sizeof(iwm_cmd_header) + sizeof(iwm_tx_cmd) + hdrlen - kTxTb0Size;
  const size_t tb1_len = (raw_tb1 + 3u) & ~size_t(3u);
  if (tb1_len != raw_tb1) {
    flags |= IWM_TX_CMD_FLG_MH_PAD;
    tx->offload_assist |= htole16(IWM_TX_CMD_OFFLD_PAD);
  }
  tx->tx_flags = htole32(flags);

  uint8_t *hdr_dst = devcmd->data + sizeof(iwm_tx_cmd);
  std::memcpy(hdr_dst, qos_frame, hdrlen);
  const uint16_t seq_ctrl = static_cast<uint16_t>((_agg_seq & 0x0FFFu) << 4);
  hdr_dst[22] = static_cast<uint8_t>(seq_ctrl & 0xFFu);
  hdr_dst[23] = static_cast<uint8_t>((seq_ctrl >> 8) & 0xFFu);
  if (body_len > 0) {
    std::memcpy(pay_buf.va, qos_frame + hdrlen, body_len);
  }

  auto *descs = reinterpret_cast<iwm_tfd *>(_aggq.desc.va);
  iwm_tfd &d = descs[idx];
  std::memset(&d, 0, sizeof(d));
  d.tbs[0].lo = htole32(static_cast<uint32_t>(cmd_buf.pa & 0xFFFFFFFFu));
  d.tbs[0].hi_n_len = htole16(static_cast<uint16_t>(
      iwm_get_dma_hi_addr(cmd_buf.pa) | (kTxTb0Size << 4)));
  const uint64_t tb1_pa = cmd_buf.pa + kTxTb0Size;
  d.tbs[1].lo = htole32(static_cast<uint32_t>(tb1_pa & 0xFFFFFFFFu));
  d.tbs[1].hi_n_len = htole16(static_cast<uint16_t>(
      iwm_get_dma_hi_addr(tb1_pa) | (tb1_len << 4)));
  if (body_len > 0) {
    d.tbs[2].lo = htole32(static_cast<uint32_t>(pay_buf.pa & 0xFFFFFFFFu));
    d.tbs[2].hi_n_len = htole16(static_cast<uint16_t>(
        iwm_get_dma_hi_addr(pay_buf.pa) | (body_len << 4)));
    d.num_tbs = 3;
  } else {
    d.num_tbs = 2;
  }
  MemoryBarrier();

  update_sched(_aggq.qid, idx, _agg_sta_id, static_cast<uint16_t>(len));
  _aggq.cur = static_cast<uint16_t>((_aggq.cur + 1u) % IWM_TX_RING_COUNT);
  _aggq.queued++;
  _agg_seq = static_cast<uint16_t>((_agg_seq + 1u) & 0x0FFFu);
  _agg_stats.frames++;

  if (kick) kick_agg();
  return true;
}

void IwmDevice::kick_agg() {
  if (!_agg_queue_enabled || !healthy()) return;
  wr(IWM_HBUS_TARG_WRPTR, (uint32_t(_aggq.qid) << 8) | _aggq.cur);
}

bool IwmDevice::set_promiscuous(bool on) {
  if (on == _promisc) return true;
  /* A station on the listener's channel needs the listener NOT promiscuous:
   * with IN_PROMISC the firmware hands the station's unicast frames up as
   * listener RX (status 0x071b) and sends no hardware ACK, so the AP retries
   * and its rate control collapses the link to 6 Mb/s legacy (ForbiddenItlwm
   * iface108; WiFi+AirDrop concurrent mode 2026-12-27: 0.5 vs 2.5+ MB/s). */
  if (on && (_sta_active || _sta_mac_added || _sta_leave_pending) && _sta_shared_binding) {
    _log("Block Ack: promiscuous on refused while a same-channel station is active");
    return false;
  }
  const bool prev = _promisc;
  _promisc = on;
  if (!_mac_added || !healthy()) return true;
  const bool ok = send_mac_ctxt(IWM_FW_CTXT_ACTION_MODIFY, _mon_mac.data());
  if (!ok) {
    _promisc = prev;
    _log(std::string("Block Ack: promiscuous=") + (on ? "on" : "off") + " failed");
  }
  return ok;
}

void IwmDevice::note_rx_data_from(const uint8_t peer[6], uint64_t t_now) {
  for (auto &p : _peers) {
    if (p.used && std::memcmp(p.addr, peer, 6) == 0) {
      p.last_rx_us = t_now;
      return;
    }
  }
}

bool IwmDevice::retire_idle_rx_ba(uint64_t t_now, uint64_t idle_limit_us) {
  if (!_ba_tids) return false;
  bool any_retired = false;
  for (unsigned i = 0; i < kPeerSlots; i++) {
    const PeerBaSlot &p = _peers[i];
    if (!p.used || !p.valid) continue;
    const uint64_t last = std::max(p.open_us, p.last_rx_us);
    if (!last || t_now < last || t_now - last < idle_limit_us) continue;
    uint8_t addr[6];
    std::memcpy(addr, p.addr, 6);
    const uint8_t mask = p.valid;
    for (unsigned t = 0; t < 8; t++) {
      if (!((mask >> t) & 1u)) continue;
      if (remove_rx_ba(t, addr)) {
        any_retired = true;
        if (_closed_rx_ba.size() < 32) {
          ClosedRxBa c{};
          std::memcpy(c.addr, addr, 6);
          c.tid = static_cast<uint8_t>(t);
          _closed_rx_ba.push_back(c);
        }
      }
    }
  }
  return any_retired;
}

bool IwmDevice::take_closed_rx_ba(uint8_t peer_out[6], uint8_t &tid_out) {
  if (_closed_rx_ba.empty()) return false;
  const ClosedRxBa c = _closed_rx_ba.front();
  _closed_rx_ba.pop_front();
  std::memcpy(peer_out, c.addr, 6);
  tid_out = c.tid;
  return true;
}

/* ---- Firmware UMAC scan (Wi-Fi list beside the listener / station) ---- */

namespace {
constexpr uint8_t kScanChannels[] = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13,
                                     36, 40, 44, 48, 52, 56, 60, 64,
                                     100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140,
                                     149, 153, 157, 161, 165};
constexpr unsigned kScanChannelCount = sizeof(kScanChannels);

void fill_scan_probe_req(iwm_scan_probe_req_v1 *v1, iwm_scan_probe_req *v2, const uint8_t mac[6]) {
  uint8_t *buf = v2 ? v2->buf : v1->buf;
  std::memset(buf, 0, IWM_SCAN_OFFLOAD_PROBE_REQ_SIZE);
  buf[0] = 0x40; /* probe request */
  buf[1] = 0x00;
  std::memset(buf + 4, 0xff, 6);  /* addr1: broadcast */
  std::memcpy(buf + 10, mac, 6);  /* addr2 */
  std::memset(buf + 16, 0xff, 6); /* addr3: broadcast */
  size_t off = 24;
  buf[off++] = 0; /* SSID IE, empty: firmware fills in the SSID */
  buf[off++] = 0;
  const size_t mac_hdr_len = off;

  const size_t band0_off = off;
  static constexpr uint8_t kRates2g[] = {0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24};
  static constexpr uint8_t kXRates[] = {0x30, 0x48, 0x60, 0x6c};
  buf[off++] = 1;
  buf[off++] = sizeof(kRates2g);
  std::memcpy(buf + off, kRates2g, sizeof(kRates2g));
  off += sizeof(kRates2g);
  buf[off++] = 50;
  buf[off++] = sizeof(kXRates);
  std::memcpy(buf + off, kXRates, sizeof(kXRates));
  off += sizeof(kXRates);
  const size_t band0_len = off - band0_off;

  const size_t band1_off = off;
  static constexpr uint8_t kRates5g[] = {0x0c, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6c};
  buf[off++] = 1;
  buf[off++] = sizeof(kRates5g);
  std::memcpy(buf + off, kRates5g, sizeof(kRates5g));
  off += sizeof(kRates5g);
  const size_t band1_len = off - band1_off;

  const uint16_t mac_len = htole16(static_cast<uint16_t>(mac_hdr_len));
  const uint16_t b0_off = htole16(static_cast<uint16_t>(band0_off));
  const uint16_t b0_len = htole16(static_cast<uint16_t>(band0_len));
  const uint16_t b1_off = htole16(static_cast<uint16_t>(band1_off));
  const uint16_t b1_len = htole16(static_cast<uint16_t>(band1_len));
  const uint16_t com_off = htole16(static_cast<uint16_t>(off));
  if (v2) {
    v2->mac_header = {0, mac_len};
    v2->band_data[0] = {b0_off, b0_len};
    v2->band_data[1] = {b1_off, b1_len};
    v2->band_data[2] = {0, 0};
    v2->common_data = {com_off, 0};
  } else {
    v1->mac_header = {0, mac_len};
    v1->band_data[0] = {b0_off, b0_len};
    v1->band_data[1] = {b1_off, b1_len};
    v1->common_data = {com_off, 0};
  }
}
} // namespace

bool IwmDevice::send_scan_config() {
  /* The firmware sizes its scan channel table by the N_SCAN_CHANNELS TLV (52 on the
   * 9560 image): the trailing channel array must occupy that many bytes even when fewer
   * channels are listed, or the firmware reads past the command and asserts. */
  const unsigned nslots = std::clamp<unsigned>(_fw.n_scan_channels, 1u, 52u);
  const unsigned nchan = std::min<unsigned>(kScanChannelCount, nslots);
  std::vector<uint8_t> buf(sizeof(iwm_scan_config) + nslots, 0);
  auto *cfg = reinterpret_cast<iwm_scan_config *>(buf.data());
  cfg->tx_chains = htole32(valid_tx_ant());
  cfg->rx_chains = htole32(valid_rx_ant());
  const uint32_t rates = IWM_SCAN_CONFIG_RATE_1M | IWM_SCAN_CONFIG_RATE_2M | IWM_SCAN_CONFIG_RATE_5M |
                         IWM_SCAN_CONFIG_RATE_11M | IWM_SCAN_CONFIG_RATE_6M | IWM_SCAN_CONFIG_RATE_9M |
                         IWM_SCAN_CONFIG_RATE_12M | IWM_SCAN_CONFIG_RATE_18M | IWM_SCAN_CONFIG_RATE_24M |
                         IWM_SCAN_CONFIG_RATE_36M | IWM_SCAN_CONFIG_RATE_48M | IWM_SCAN_CONFIG_RATE_54M;
  cfg->legacy_rates = htole32(rates | IWM_SCAN_CONFIG_SUPPORTED_RATE(rates));
  cfg->dwell_active = 10;
  cfg->dwell_passive = 110;
  cfg->dwell_fragmented = 44;
  cfg->dwell_extended = 90;
  cfg->out_of_channel_time = 0;
  cfg->suspend_time = 0;
  std::memcpy(cfg->mac_addr, _mon_mac.data(), 6);
  cfg->bcast_sta_id = IWM_AUX_STA_ID;
  cfg->channel_flags = 0;
  std::memcpy(buf.data() + sizeof(iwm_scan_config), kScanChannels, nchan);
  cfg->flags = htole32(IWM_SCAN_CONFIG_FLAG_ACTIVATE | IWM_SCAN_CONFIG_FLAG_ALLOW_CHUB_REQS |
                       IWM_SCAN_CONFIG_FLAG_SET_TX_CHAINS | IWM_SCAN_CONFIG_FLAG_SET_RX_CHAINS |
                       IWM_SCAN_CONFIG_FLAG_SET_AUX_STA_ID | IWM_SCAN_CONFIG_FLAG_SET_ALL_TIMES |
                       IWM_SCAN_CONFIG_FLAG_SET_LEGACY_RATES | IWM_SCAN_CONFIG_FLAG_SET_MAC_ADDR |
                       IWM_SCAN_CONFIG_FLAG_SET_CHANNEL_FLAGS |
                       IWM_SCAN_CONFIG_N_CHANNELS(nchan) |
                       IWM_SCAN_CONFIG_FLAG_CLEAR_FRAGMENTED);
  return send_cmd(IWM_WIDE_ID(IWM_LONG_GROUP, IWM_SCAN_CFG_CMD), buf.data(), buf.size(), false) == 0;
}

bool IwmDevice::umac_scan(const uint8_t *ssid, size_t ssid_len) {
  if (_scan_running || !healthy() || !_mac_added) return false;
  if (ssid_len > 32) ssid_len = 32;
  const bool active = ssid_len != 0;
  const unsigned nslots = std::clamp<unsigned>(_fw.n_scan_channels, 1u, 52u);
  const unsigned nchan = std::min<unsigned>(kScanChannelCount, nslots);
  if (!send_scan_config()) {
    _log("scan: SCAN_CFG_CMD failed");
    return false;
  }
  const bool adwell2 = _fw.has_api(IWM_UCODE_TLV_API_ADAPTIVE_DWELL_V2);
  const bool adwell = _fw.has_api(IWM_UCODE_TLV_API_ADAPTIVE_DWELL);
  const bool ext_ver = _fw.has_api(IWM_UCODE_TLV_API_SCAN_EXT_CHAN_VER);
  const uint32_t uid = ++_scan_uid;

  uint16_t gen = IWM_UMAC_SCAN_GEN_FLAGS_PASS_ALL | IWM_UMAC_SCAN_GEN_FLAGS_ITER_COMPLETE;
  if (adwell) gen |= IWM_UMAC_SCAN_GEN_FLAGS_ADAPTIVE_DWELL;
  else gen |= IWM_UMAC_SCAN_GEN_FLAGS_EXTENDED_DWELL;
  if (!active) gen |= IWM_UMAC_SCAN_GEN_FLAGS_PASSIVE;
  if (_fw.has_capa(IWM_UCODE_TLV_CAPA_DS_PARAM_SET_IE_SUPPORT) &&
      _fw.has_capa(IWM_UCODE_TLV_CAPA_WFA_TPC_REP_IE_SUPPORT))
    gen |= IWM_UMAC_SCAN_GEN_FLAGS_RRM_ENABLED;

  /* Leave the serving channel for short slices only, so the AWDL listener and an
   * associated station keep their airtime while the list is scanned. */
  constexpr uint32_t kSlice = 120; /* TU */

  const size_t tail_size = ext_ver ? sizeof(iwm_scan_req_umac_tail_v2) : sizeof(iwm_scan_req_umac_tail_v1);
  size_t base = 0;
  std::vector<uint8_t> req;

  if (adwell2) {
    iwm_scan_req_umac_v8 h{};
    h.uid = htole32(uid);
    h.ooc_priority = htole32(IWM_SCAN_PRIORITY_HIGH);
    h.general_flags = htole16(gen);
    h.active_dwell[0] = 10;
    h.adwell_default_n_aps = 8;
    h.adwell_default_n_aps_social = 10;
    h.general_flags2 = IWM_UMAC_SCAN_GEN_FLAGS2_ALLOW_CHNL_REORDER;
    h.adwell_max_budget = htole16(static_cast<uint16_t>(active ? 100 : 300));
    h.max_out_time[0] = htole32(kSlice);
    h.suspend_time[0] = htole32(kSlice);
    h.scan_priority = htole32(IWM_SCAN_PRIORITY_HIGH);
    h.passive_dwell[0] = 110;
    h.channel.count = static_cast<uint8_t>(nchan);
    base = sizeof(h);
    req.assign(base + nslots * sizeof(iwm_scan_channel_cfg_umac) + tail_size, 0);
    std::memcpy(req.data(), &h, sizeof(h));
  } else if (adwell) {
    iwm_scan_req_umac_v7 h{};
    h.uid = htole32(uid);
    h.ooc_priority = htole32(IWM_SCAN_PRIORITY_HIGH);
    h.general_flags = htole16(gen);
    h.active_dwell = 10;
    h.passive_dwell = 110;
    h.fragmented_dwell = 44;
    h.adwell_default_n_aps = 2;
    h.adwell_default_n_aps_social = 10;
    h.adwell_max_budget = htole16(static_cast<uint16_t>(active ? 100 : 300));
    h.max_out_time[0] = htole32(kSlice);
    h.suspend_time[0] = htole32(kSlice);
    h.scan_priority = htole32(IWM_SCAN_PRIORITY_HIGH);
    h.channel.count = static_cast<uint8_t>(nchan);
    base = sizeof(h);
    req.assign(base + nslots * sizeof(iwm_scan_channel_cfg_umac) + tail_size, 0);
    std::memcpy(req.data(), &h, sizeof(h));
  } else {
    iwm_scan_req_umac_v1 h{};
    h.uid = htole32(uid);
    h.ooc_priority = htole32(IWM_SCAN_PRIORITY_HIGH);
    h.general_flags = htole16(gen);
    h.extended_dwell = 90;
    h.active_dwell = 10;
    h.passive_dwell = 110;
    h.fragmented_dwell = 44;
    h.max_out_time = htole32(kSlice);
    h.suspend_time = htole32(kSlice);
    h.scan_priority = htole32(IWM_SCAN_PRIORITY_HIGH);
    h.channel.count = static_cast<uint8_t>(nchan);
    base = sizeof(h);
    req.assign(base + nslots * sizeof(iwm_scan_channel_cfg_umac) + tail_size, 0);
    std::memcpy(req.data(), &h, sizeof(h));
  }

  uint8_t *p = req.data() + base;
  for (unsigned i = 0; i < nchan; i++) {
    iwm_scan_channel_cfg_umac c{};
    c.flags = htole32(active ? 1u : 0u); /* bit 0 selects directed SSID 0 */
    c.channel_num = kScanChannels[i];
    c.iter_count = 1;
    c.iter_interval = 0;
    std::memcpy(p, &c, sizeof(c));
    p += sizeof(c);
  }
  /* The firmware finds the probe-request tail after nslots channel entries, not nchan. */
  p = req.data() + base + nslots * sizeof(iwm_scan_channel_cfg_umac);
  if (ext_ver) {
    auto *tail = reinterpret_cast<iwm_scan_req_umac_tail_v2 *>(p);
    fill_scan_probe_req(nullptr, &tail->preq, _mon_mac.data());
    tail->schedule[0].interval = 0;
    tail->schedule[0].iter_count = 1;
    if (active) {
      tail->direct_scan[0].id = 0;
      tail->direct_scan[0].len = static_cast<uint8_t>(ssid_len);
      std::memcpy(tail->direct_scan[0].ssid, ssid, ssid_len);
    }
  } else {
    auto *tail = reinterpret_cast<iwm_scan_req_umac_tail_v1 *>(p);
    fill_scan_probe_req(&tail->preq, nullptr, _mon_mac.data());
    tail->schedule[0].interval = 0;
    tail->schedule[0].iter_count = 1;
    if (active) {
      tail->direct_scan[0].id = 0;
      tail->direct_scan[0].len = static_cast<uint8_t>(ssid_len);
      std::memcpy(tail->direct_scan[0].ssid, ssid, ssid_len);
    }
  }

  const int err = send_cmd(IWM_WIDE_ID(IWM_LONG_GROUP, IWM_SCAN_REQ_UMAC), req.data(), req.size(), false);
  if (err) {
    _log("scan: SCAN_REQ_UMAC failed (" + std::to_string(err) + ")");
    return false;
  }
  _scan_running = true;
  _scan_done = false;
  _log(std::string("scan: started uid=") + std::to_string(uid) + " active=" + (active ? "1" : "0") +
       " api=" + (adwell2 ? "v8" : (adwell ? "v7" : "v1")) + " tail=" + (ext_ver ? "v2" : "v1") +
       " channels=" + std::to_string(nchan) + "/" + std::to_string(nslots));
  return true;
}

bool IwmDevice::take_scan_complete() {
  if (!_scan_done) return false;
  _scan_done = false;
  return true;
}

void IwmDevice::scan_abort() {
  if (!_scan_running) return;
  iwm_umac_scan_abort cmd{};
  cmd.uid = htole32(_scan_uid);
  if (send_cmd(IWM_WIDE_ID(IWM_LONG_GROUP, IWM_SCAN_ABORT_UMAC), &cmd, sizeof(cmd), false) != 0)
    _log("scan: SCAN_ABORT_UMAC failed");
  _scan_running = false;
  _scan_done = false;
}

bool IwmDevice::set_channel(uint8_t channel, unsigned width_mhz) {
  if (channel == _channel && width_mhz == _width_mhz) return true;
  /* Changing band (5 GHz <-> 2.4 GHz) under a live CDB binding asserts Intel 9000 firmware
   * (same rule as iwx/itlwm). Same-band moves (e.g. Ch 44 <-> Ch 149) are safe live. */
  if ((_channel <= 14) != (channel <= 14)) {
    _log("channel change across bands (" + std::to_string(_channel) + " -> " +
         std::to_string(channel) + ") skipped live");
    return false;
  }
  if (_sta_active || _sta_mac_added) {
    if (_sta_shared_binding && channel != _sta_params.channel) {
      _log("channel change (" + std::to_string(_channel) + " -> " + std::to_string(channel) +
           ") skipped while shared-PHY station is on ch " + std::to_string(_sta_params.channel));
      return false;
    }
    if (!_sta_shared_binding && channel == _sta_params.channel) {
      _log("channel change (" + std::to_string(_channel) + " -> " + std::to_string(channel) +
           ") skipped to avoid colliding with cross-channel station on PHY 1");
      return false;
    }
  }
  clear_all_rx_ba(true);
  /* Keep IN_PROMISC off while a same-channel station shares PHY 0: turning it
   * back on would bring back the 6 Mb/s legacy collapse. */
  if (!_promisc && !((_sta_active || _sta_mac_added || _sta_leave_pending) && _sta_shared_binding))
    set_promiscuous(true);
  const uint8_t old_ch = _channel;
  const unsigned old_w = _width_mhz;
  _channel = channel;
  _width_mhz = width_mhz;
  if (!send_phy_ctxt(0, channel, width_mhz, IWM_FW_CTXT_ACTION_MODIFY)) {
    _channel = old_ch;
    _width_mhz = old_w;
    return false;
  }
  _log("now on channel " + std::to_string(channel) + " (" + std::to_string(width_mhz) + " MHz)");
  return true;
}

bool IwmDevice::set_mac_address(const uint8_t mac[6]) {
  if (std::memcmp(_mon_mac.data(), mac, 6) == 0) return true;
  clear_all_rx_ba(true);
  /* awdld sets its address right after connecting (1 s after the station
   * associated). Keep IN_PROMISC off while a same-channel station shares
   * PHY 0; on cross-channel (separate PHY 1/binding 1) keep IN_PROMISC on
   * unless an AWDL RX BA session needs it off. */
  _promisc = !((_sta_active || _sta_mac_added) && _sta_shared_binding) && !_ba_station;
  std::memcpy(_mon_mac.data(), mac, 6);
  return send_mac_ctxt(IWM_FW_CTXT_ACTION_MODIFY, mac);
}

bool IwmDevice::set_country(const std::string &alpha2) {
  _country = alpha2;
  if (!_fw.has_capa(IWM_UCODE_TLV_CAPA_LAR_SUPPORT) || alpha2.size() != 2) return false;
  static constexpr uint8_t kSources[] = {2, 5, 1, 9, IWM_MCC_SOURCE_GET_CURRENT}; /* BIOS, WIFI, ME, MCC_API, CURRENT */
  for (uint8_t src : kSources) {
    iwm_mcc_update_cmd cmd{};
    cmd.mcc = htole16(static_cast<uint16_t>((uint16_t(uint8_t(alpha2[0])) << 8) | uint8_t(alpha2[1])));
    cmd.source_id = src;
    std::vector<uint8_t> resp;
    if (send_cmd(IWM_MCC_UPDATE_CMD, &cmd, sizeof(cmd), true, &resp) == 0 &&
        resp.size() >= sizeof(iwm_mcc_update_resp_v3)) {
      const auto *r = reinterpret_cast<const iwm_mcc_update_resp_v3 *>(resp.data());
      const uint16_t got = le16toh(r->mcc);
      char cc[3] = {char((got >> 8) & 0xFF), char(got & 0xFF), 0};
      if (std::string(cc) == alpha2) {
        _log("LAR country set to '" + alpha2 + "' via source " + std::to_string(src));
        return true;
      }
    }
  }
  return false;
}

uint16_t IwmDevice::rx_closed_rb() const {
  if (!_rx_stat) return 0;
  const auto *stat = reinterpret_cast<const volatile iwm_rb_status *>(_rx_stat.va);
  return le16toh(stat->closed_rb_num) & 0x0FFFu;
}

void IwmDevice::dump_tx_debug() {
  if (!nic_lock()) return;
  const uint32_t en = read_prph(IWM_SCD_EN_CTRL);
  const uint32_t rdptr = read_prph(IWM_SCD_QUEUE_RDPTR(_monqid));
  const uint32_t wrptr = read_prph(IWM_SCD_QUEUE_WRPTR(_monqid));
  const uint32_t stts = read_prph(IWM_SCD_QUEUE_STATUS_BITS(_monqid));
  const uint32_t txfact = read_prph(IWM_SCD_TXFACT);
  const uint32_t tssr = rd(IWM_FH_TSSR_TX_STATUS_REG);
  nic_unlock();
  _log("TX DBG q=" + std::to_string(_monqid) + " SCD_EN=" + hex32(en) + " TXFACT=" + hex32(txfact) +
       " RD=" + hex32(rdptr) + " WR=" + hex32(wrptr) + " STTS=" + hex32(stts) + " TSSR=" + hex32(tssr));
}

bool IwmDevice::transmit_frame(const uint8_t *frame, size_t len, bool expect_ack, uint32_t rate_n_flags) {
  if (!healthy() || !frame || len < 24 || len > 3500) return false;
  if (_monq.queued >= IWM_TX_RING_COUNT - 2) return false;

  const size_t hdrlen = ieee80211_hdrlen(frame, len);
  if (hdrlen < 24 || hdrlen > len) return false;
  const size_t body_len = len - hdrlen;

  const uint16_t idx = _monq.cur;
  DmaBuf cmd_buf = _monq.cmd_buf[idx];
  DmaBuf pay_buf = _monq.tx_payload[idx];
  auto *devcmd = reinterpret_cast<iwm_device_cmd *>(cmd_buf.va);
  std::memset(devcmd, 0, sizeof(iwm_cmd_header) + sizeof(iwm_tx_cmd) + hdrlen + 4);

  devcmd->hdr.code = IWM_TX_CMD;
  devcmd->hdr.flags = 0;
  devcmd->hdr.idx = static_cast<uint8_t>(idx);
  devcmd->hdr.qid = _monq.qid;

  const bool is_data = (frame[0] & 0x0Cu) == 0x08u;

  auto *tx = reinterpret_cast<iwm_tx_cmd *>(devcmd->data);
  tx->len = htole16(static_cast<uint16_t>(len));
  tx->sta_id = IWM_MONITOR_STA_ID;
  tx->tid_tspec = IWM_MAX_TID_COUNT;
  /* 40 ms lifetime matches ForbiddenItlwm-iwm: stale AWDL Action frames expire cleanly
   * instead of wedging LMAC during BT coex or channel-switch bursts (0x3706). */
  tx->life_time = htole32(IWM_TX_CMD_LIFE_TIME_PROBE_RESP);
  tx->rts_retry_limit = 7;
  tx->data_retry_limit = expect_ack ? (is_data ? 10u : 3u) : 0u;

  /* Default 6 Mbps OFDM on 5 GHz (plcp 0x0D) or 1 Mbps CCK on 2.4 GHz */
  if (rate_n_flags == 0) {
    const uint32_t ant = (valid_tx_ant() & 1) ? IWM_RATE_MCS_ANT_A_MSK : IWM_RATE_MCS_ANT_B_MSK;
    rate_n_flags = (_channel > 14) ? (0x0Du | ant) : (0x0Au | IWM_RATE_MCS_CCK_MSK | ant);
  }
  tx->rate_n_flags = htole32(rate_n_flags);

  /* Do NOT set IWM_TX_CMD_FLG_SEQ_CTL on AWDL monitor-queue frames: awdld already stamps
   * 802.11 sequence numbers, and forcing FW seq-ctl on IWM_MONITOR_STA_ID (tid_disable=0xFFFF)
   * matches ForbiddenItlwm-iwm's exclusion and triggers 9560 LMAC assert 0x3706 on Action bursts. */
  uint32_t flags = 0;
  if (expect_ack) flags |= IWM_TX_CMD_FLG_ACK;

  const uint64_t scratch_pa = cmd_buf.pa + sizeof(iwm_cmd_header) + offsetof(iwm_tx_cmd, scratch);
  tx->dram_lsb_ptr = htole32(static_cast<uint32_t>(scratch_pa & 0xFFFFFFFFu));
  tx->dram_msb_ptr = iwm_get_dma_hi_addr(scratch_pa);

  const size_t raw_tb1 = sizeof(iwm_cmd_header) + sizeof(iwm_tx_cmd) + hdrlen - kTxTb0Size;
  const size_t tb1_len = (raw_tb1 + 3u) & ~size_t(3u);
  if (tb1_len != raw_tb1) {
    flags |= IWM_TX_CMD_FLG_MH_PAD;
    tx->offload_assist |= htole16(IWM_TX_CMD_OFFLD_PAD);
  }
  tx->tx_flags = htole32(flags);

  std::memcpy(devcmd->data + sizeof(iwm_tx_cmd), frame, hdrlen);
  if (body_len > 0) {
    std::memcpy(pay_buf.va, frame + hdrlen, body_len);
  }

  auto *descs = reinterpret_cast<iwm_tfd *>(_monq.desc.va);
  iwm_tfd &d = descs[idx];
  std::memset(&d, 0, sizeof(d));
  d.tbs[0].lo = htole32(static_cast<uint32_t>(cmd_buf.pa & 0xFFFFFFFFu));
  d.tbs[0].hi_n_len = htole16(static_cast<uint16_t>(
      iwm_get_dma_hi_addr(cmd_buf.pa) | (kTxTb0Size << 4)));
  const uint64_t tb1_pa = cmd_buf.pa + kTxTb0Size;
  d.tbs[1].lo = htole32(static_cast<uint32_t>(tb1_pa & 0xFFFFFFFFu));
  d.tbs[1].hi_n_len = htole16(static_cast<uint16_t>(
      iwm_get_dma_hi_addr(tb1_pa) | (tb1_len << 4)));
  if (body_len > 0) {
    d.tbs[2].lo = htole32(static_cast<uint32_t>(pay_buf.pa & 0xFFFFFFFFu));
    d.tbs[2].hi_n_len = htole16(static_cast<uint16_t>(
        iwm_get_dma_hi_addr(pay_buf.pa) | (body_len << 4)));
    d.num_tbs = 3;
  } else {
    d.num_tbs = 2;
  }
  MemoryBarrier();

  {
    auto &tr = _tx_trace[_tx_trace_pos % _tx_trace.size()];
    tr.idx = idx;
    tr.len = static_cast<uint16_t>(len);
    tr.hdrlen = static_cast<uint8_t>(hdrlen);
    tr.fc0 = frame[0];
    tr.fc1 = frame[1];
    tr.tb1_len = static_cast<uint8_t>(tb1_len);
    tr.rate_n_flags = rate_n_flags;
    tr.tx_flags = flags;
    std::memcpy(tr.da, frame + 4, 6);
    tr.valid = true;
    _tx_trace_pos++;
  }

  update_sched(_monq.qid, idx, IWM_MONITOR_STA_ID, static_cast<uint16_t>(len));
  _monq.cur = static_cast<uint16_t>((_monq.cur + 1) % IWM_TX_RING_COUNT);
  _monq.queued++;
  wr(IWM_HBUS_TARG_WRPTR, (uint32_t(_monq.qid) << 8) | _monq.cur);
  return true;
}

bool IwmDevice::recover(std::string &error) {
  if (!_started || _proxy.failed()) {
    error = "proxy unavailable";
    return false;
  }
  _log("=== Recovering Intel 9560 firmware in-process ===");
  _fw_error = false;
  _mac_added = false;
  _promisc = true;
  _sta_active = false;
  _sta_assoc = false;
  _sta_leave_pending = false;
  _sta_mac_added = false;
  _sta_binding_added = false;
  _sta_shared_binding = false;
  _sta_time_event_active = false;
  _sta_ptk_valid = _sta_gtk_valid = false;
  _sta_ba_tids = 0;
  _sta_ba_pending.clear();
  std::memset(_sta_baid, 0xff, sizeof(_sta_baid));
  _scan_running = false;
  _scan_done = false;
  _sta_agg_active = false;
  _sta_agg_queue_enabled = false;
  _sta_agg_seq = 0;
  reset_tx_ring(_sta_aggq);
  for (auto &r : _sta_q) reset_tx_ring(r);
  clear_all_rx_ba(false);
  _tx_trace = {};
  _tx_trace_pos = 0;
  _rx_trace = {};
  _rx_trace_pos = 0;

  /* 9000-series requires WFPM + INIT uCode pass before REGULAR paging after a crash,
   * otherwise REGULAR asserts UMAC 0x20100243 on FW_PAGING_BLOCK_CMD. */
  stop_device();
  if (!start_hw(error)) return false;
  if (nic_lock()) {
    write_prph(IWM_WFPM_CTRL_REG, read_prph(IWM_WFPM_CTRL_REG) | IWM_ENABLE_WFPM);
    nic_unlock();
  } else {
    error = "recover nic_lock failed";
    return false;
  }
  _init_complete = false;
  if (!load_ucode_wait_alive(IwmUcodeType::Init, error)) return false;
  if (!send_sf_config(IWM_SF_INIT_OFF)) { error = "recover INIT SF_CFG failed"; return false; }
  if (!send_tx_ant_cfg()) { error = "recover INIT TX_ANT_CFG failed"; return false; }
  if (!send_phy_cfg(IwmUcodeType::Init)) { error = "recover INIT PHY_CFG failed"; return false; }
  if (!wait_for([&] { return _init_complete; }, 4000)) {
    error = "recover INIT_COMPLETE timeout";
    dump_fw_error();
    return false;
  }

  stop_device();
  if (!start_hw(error)) return false;
  if (!load_ucode_wait_alive(IwmUcodeType::Regular, error)) return false;
  if (!setup_and_send_paging()) { error = "paging failed"; return false; }
  if (!send_tx_ant_cfg()) { error = "TX_ANT_CFG failed"; return false; }
  if (!send_phy_db_data()) { error = "PHY_DB replay failed"; return false; }
  if (!send_phy_cfg(IwmUcodeType::Regular)) { error = "PHY_CFG failed"; return false; }
  if (!send_bt_coex()) { error = "BT_CONFIG failed"; return false; }
  if (!send_soc_conf()) { error = "SOC_CONF failed"; return false; }
  if (!send_dqa_enable()) { error = "DQA_ENABLE failed"; return false; }
  if (!add_aux_sta()) { error = "ADD_AUX_STA failed"; return false; }
  for (unsigned i = 0; i < IWM_NUM_PHY_CTX; i++) {
    if (!send_phy_ctxt(i, 1, 20, IWM_FW_CTXT_ACTION_ADD)) {
      error = "PHY_CONTEXT(ADD) failed";
      return false;
    }
  }
  if (_fw.has_capa(IWM_UCODE_TLV_CAPA_CT_KILL_BY_FW)) {
    uint8_t ths[20]{};
    send_cmd(IWM_WIDE_ID(0x4u, 0x04u), ths, sizeof(ths), false);
  }
  {
    iwm_device_power_cmd pwr{};
    if (send_cmd(IWM_POWER_TABLE_CMD, &pwr, sizeof(pwr), false) != 0) {
      error = "POWER_TABLE_CMD failed";
      return false;
    }
  }
  send_mcc_update("ZZ");
  if (_country.size() == 2 && _country != "ZZ" && _country != "00") {
    set_country(_country);
  }
  if (!enable_txq(IWM_MONITOR_STA_ID, _monqid, IWM_TX_FIFO_BE, 0, IWM_MAX_TID_COUNT, 0)) {
    error = "enable monitor TX queue failed";
    return false;
  }
  disable_beacon_filter();
  if (!start_monitor(_channel, _width_mhz, _mon_mac.data())) {
    error = "start_monitor failed";
    return false;
  }
  _log("=== Recovery OK on Ch " + std::to_string(_channel) + " ===");
  return true;
}

void IwmDevice::stop() {
  _mac_added = false;
  _promisc = true;
  clear_all_rx_ba(false);
  if (_started) {
    _log("=== Stopping Intel 9560 cleanly ===");
    stop_device();
    _proxy.set_close_ops({});
    _started = false;
  }
  _proxy.close();
}
