#ifndef WCN_CE_M3A_H
#define WCN_CE_M3A_H
#include "mhi_host.h"

enum { WcnCeRingCount = 7, WcnCeRxBytes = 2048, WcnCeAlignment = 64,
       WcnCeFirstMsi = 3, WcnCeMsiCount = 5, WcnCeMessageLimit = 8,
       WcnCeWindow = 0x80000, WcnCeWindowSelect = 0x310c, WcnCeWakeThreshold = 0xfe0,
       WcnCeShadowBase = 0x8fc };
typedef enum { WcnCeTx, WcnCeRx, WcnCeStatus } WcnCeKind;
typedef struct {
    WcnCeKind kind;
    unsigned pipe, slots, words, buffer_bytes;
    uint32_t base, head;
    size_t descriptors, writeback, payload;
    unsigned consumer, posted;
} WcnCeRing;
typedef struct {
    WcnCeRing rings[WcnCeRingCount];
    size_t bytes;
} WcnCeLayout;
typedef struct { uint16_t credits, credit_size; uint8_t endpoints; } WcnHtcReady;

void WcnCeMakeLayout(WcnCeLayout *);
int WcnCePrepare(const WcnCeLayout *, WcnMappedBuffer);
uint32_t WcnCeHostRegister(const WcnCeRing *);
int WcnCeMapRegister(uint32_t address, size_t bar_bytes, uint32_t *offset, uint32_t *selector);
unsigned WcnCeMsi(unsigned count, unsigned pipe);
WcnResult WcnCePollRx(const WcnCeRing *, const WcnCeRing *, const uint8_t *, uint32_t producer,
                      unsigned *length, const uint8_t **packet);
WcnResult WcnCeTxSlot(WcnCeRing *, uint32_t writeback, size_t *payload);
WcnResult WcnCeTxDescriptor(WcnCeRing *, uint8_t *, uint64_t address, unsigned bytes);
/* 0.7.0.64 (H1): 1 = the descriptor in slot (posted before) has been read: the read index of the card (writeback, as
   WcnCeTxSlot reads it) is past it and not past posted. 0: still outstanding, or writeback not a valid index. */
int WcnCeTxConsumed(const WcnCeRing *, uint32_t writeback, unsigned slot);
void WcnCeRecycle(WcnCeRing *rx, WcnCeRing *status);
WcnResult WcnDecodeHtcReady(const uint8_t *, size_t, WcnHtcReady *);
#endif
