#include "htt_m4a.h"
#include <string.h>

/* qwz: refill = SW2RXDMA_BUF0 (0xa0) -> HOST1_TO_FW_RXBUF, SW_TO_SW, 4096 entries;
   mac_buf[i] = ring 0xa1 + 7*i -> RXDMA_HOST_BUF, SW_TO_HW, 2048 entries;
   rxdma_err_dst = WMAC1_RXDMA2SW0 (0xb9) -> RXDMA_NON_MONITOR_DEST, HW_TO_SW, 1024 entries.
   RXDMA_BUF entries are 8 bytes, RXDMA_DST entries 32 bytes. */
const WcnM4aRingSpec WcnM4aRings[WcnM4aRingCount] = {
    {"rx_refill_buf", 0xa0, 0, WcnHttHost1ToFwRxbuf, WcnHttSwToSw, 2, 1, 4096},
    {"rx_mac_buf0", 0xa1, 0, WcnHttRxdmaHostBuf, WcnHttSwToHw, 2, 1, 2048},
    {"rx_mac_buf1", 0xa8, 1, WcnHttRxdmaHostBuf, WcnHttSwToHw, 2, 1, 2048},
    {"rxdma_err_dst", 0xb9, 0, WcnHttRxdmaNonMonitorDest, WcnHttHwToSw, 8, 0, 1024}
};

static void Put32(uint8_t *p, uint32_t value)
{
    for (unsigned i = 0; i < 4; ++i) p[i] = (uint8_t)(value >> (i * 8));
}

static uint32_t PdevField(unsigned htt_type, unsigned mac_id)
{
    /* DP_SW2HW_MACID for SW<->HW rings, plain mac id for SW_TO_SW. */
    return (htt_type == WcnHttSwToHw || htt_type == WcnHttHwToSw ? mac_id + 1u : mac_id) & 0xff;
}

size_t WcnHttSringSetupBody(uint8_t *out, const WcnM4aRingSpec *r,
                            uint32_t ring_dma, uint32_t head_dma, uint32_t tail_dma)
{
    uint32_t words = (uint32_t)r->entries * r->entry_words;
    uint32_t info1 = ((uint32_t)r->entry_words << 16) | (words & 0xffff);
    uint32_t intr, info2 = 0;
    if (r->htt_type == WcnHttSwToHw) info1 |= WcnHttLoopCountDisable;
    if (r->source) {
        /* RXDMA_BUF: no batch, RX timer, low threshold = entries/8 (in words). */
        intr = (uint32_t)(WcnHttTimerRx >> 3) << 16;
        info2 = ((uint32_t)(r->entries >> 3) * r->entry_words) & 0xffff;
    } else {
        intr = ((WcnHttBatchOther * r->entry_words) & 0x7fff) | ((uint32_t)(WcnHttTimerOther >> 3) << 16);
    }
    memset(out, 0, WcnHttSringSetupBytes);
    Put32(out, WcnHttSringSetup | PdevField(r->htt_type, r->mac_id) << 8 |
               (uint32_t)r->htt_ring << 16 | (uint32_t)r->htt_type << 24);
    Put32(out + 4, ring_dma);           /* base hi = 0: below 4 GB */
    Put32(out + 12, info1);
    Put32(out + 16, head_dma);
    Put32(out + 24, tail_dma);
    /* MSI addr/data stay 0: WCN7850 host2rxdma mask is empty in qwz. PRE_FETCH and
       RESPONSE_REQUIRED stay 0 (review decision). */
    Put32(out + 44, intr);
    Put32(out + 48, info2);
    return WcnHttSringSetupBytes;
}

uint32_t WcnRefillCookie(unsigned index)
{
    return (uint32_t)(WcnRxSptFirstPage + index / WcnSptEntries) << 9 | (index % WcnSptEntries);
}

size_t WcnRefillEntry(uint8_t *out, uint64_t buffer_dma, unsigned index)
{
    /* info0 = address[31:0]; info1 = address[39:32] | RBM << 8 | cookie << 12. */
    if (index >= WcnRefillBuffers || buffer_dma >> 32 || (buffer_dma & 127)) return 0;
    Put32(out, (uint32_t)buffer_dma);
    Put32(out + 4, (uint32_t)WcnRefillRbm << 8 | WcnRefillCookie(index) << 12);
    return WcnRefillEntryBytes;
}

uint32_t WcnRefillHead(unsigned count)
{
    return (uint32_t)count * (WcnRefillEntryBytes / 4);
}

size_t WcnHttRxSelectionBody(uint8_t *out, unsigned mac_id)
{
    memset(out, 0, WcnHttRxSelectionBytes);
    Put32(out, WcnHttRxRingSelection | PdevField(WcnHttSwToHw, mac_id) << 8 |
               (uint32_t)WcnHttRxdmaHostBuf << 16 | WcnHttOffsetValid);
    Put32(out + 4, WcnHttRxBufferBytes);
    Put32(out + 16, WcnHttFlags2Bar);
    Put32(out + 20, WcnHttFlags3Data);
    Put32(out + 24, WcnHttRxFilterTlv);
    Put32(out + 28, WcnHttRxDescBytes | (uint32_t)WcnHttRxHeaderOffset << 16);
    Put32(out + 32, (uint32_t)WcnHttRxMpduStartOffset << 16);
    Put32(out + 36, WcnHttRxMsduEndOffset);
    return WcnHttRxSelectionBytes;
}
