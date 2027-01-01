#ifndef WCN_HTT_M4A_H
#define WCN_HTT_M4A_H
#include <stddef.h>
#include <stdint.h>

/* M4a: host RXDMA rings and their HTT setup. Values were checked against ath12k by
   tools/ref-layout.ps1 (build/ref-layout-0.7.0.27.md); ring sizes follow qwz per review. */
enum {
    WcnHttSringSetup = 0xb, WcnHttRxRingSelection = 0xc,
    WcnHttSringSetupBytes = 52, WcnHttRxSelectionBytes = 68,
    WcnHttSwToHw = 1, WcnHttHwToSw = 0, WcnHttSwToSw = 2,
    WcnHttRxdmaHostBuf = 0, WcnHttHost1ToFwRxbuf = 5, WcnHttRxdmaNonMonitorDest = 7,
    WcnHttLoopCountDisable = 1u << 25, WcnHttOffsetValid = 1u << 26,
    WcnHttTimerRx = 500, WcnHttTimerOther = 256, WcnHttBatchOther = 1,
    /* RX TLV filter and hal_rx_desc_wcn7850 layout (400 bytes). */
    WcnHttRxFilterTlv = 0x1 | 0x4 | 0x8, WcnHttFlags2Bar = 0x1000000,
    WcnHttFlags3Data = 0x40000 | 0x200000 | 0x1000000,
    WcnHttRxBufferBytes = 2048, WcnHttRxDescBytes = 400, WcnHttRxHeaderOffset = 272,
    WcnHttRxMpduStartOffset = 144, WcnHttRxMsduEndOffset = 0,
    WcnM4aRingCount = 4,
    /* 0.7.0.30: host RX buffers on rx_refill_buf before SRING_SETUP, as qwz_dp_rxbufs_replenish
       (build/m4a-buffers-ref-0.7.0.30.md): ring entries - 1 buffers of DP_RX_BUFFER_SIZE, RBM SW1_BM,
       cookie (ppt << 9) | spt with RX PPT pages after the 256 TX pages. */
    WcnRefillBuffers = 4095, WcnRefillBufferBytes = 2048, WcnRefillRbm = 6,
    WcnRxSptFirstPage = 256, WcnSptEntries = 512, WcnRefillEntryBytes = 8
};

typedef struct {
    const char *name;
    uint8_t hal_id;         /* qwz ring number, log only */
    uint8_t mac_id, htt_ring, htt_type, entry_words, source;
    uint16_t entries;
} WcnM4aRingSpec;

extern const WcnM4aRingSpec WcnM4aRings[WcnM4aRingCount];

/* ring/head/tail are 32-bit DMA addresses; head and tail are this ring's own pointer slots. */
size_t WcnHttSringSetupBody(uint8_t *out, const WcnM4aRingSpec *ring,
                            uint32_t ring_dma, uint32_t head_dma, uint32_t tail_dma);
size_t WcnHttRxSelectionBody(uint8_t *out, unsigned mac_id);
/* buffer_addr_info of refill entry `index` (0..WcnRefillBuffers-1); returns 0 on bad input. */
uint32_t WcnRefillCookie(unsigned index);
size_t WcnRefillEntry(uint8_t *out, uint64_t buffer_dma, unsigned index);
/* Head pointer (in 32-bit words) after `count` entries were posted. */
uint32_t WcnRefillHead(unsigned count);
#endif
