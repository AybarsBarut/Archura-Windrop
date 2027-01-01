#ifndef WCN_MHI_HOST_H
#define WCN_MHI_HOST_H
#include "bhie.h"
/* Contexts are packed 44-byte little-endian records. The backing buffer
   may be unaligned: reserve 4095 bytes extra for DMA alignment. */
#define WCN_HOST_ARENA_BYTES 20480u
#define WCN_HOST_BYTES (WCN_HOST_ARENA_BYTES + 4095u)
typedef struct {
    uint8_t *cpu;
    uint64_t dma;
    uint16_t read_slot[2], write_slot[2];
    int primed;
} WcnHost;
typedef struct { uint64_t pointer; uint32_t data, control; } WcnEvent;
enum { WcnMhiMaxEventSlots = 256 };
WcnResult WcnHostInit(WcnHost *, WcnMappedBuffer, uint32_t ctrl_msi, uint32_t data_msi);
uint64_t WcnChannelContext(const WcnHost *);
uint64_t WcnEventContext(const WcnHost *);
uint64_t WcnCommandContext(const WcnHost *);
/* Prime once, before notifying the device. Refresh doorbell after consumption. */
WcnResult WcnHostPrime(WcnHost *);
uint64_t WcnEventDoorbell(const WcnHost *, unsigned ring);
/* Producer is the device RP observed with DMA acquire ordering. WcnMissing
   means empty. Caller serializes access, handles event, and barriers before DB. */
WcnResult WcnTakeEvent(WcnHost *, unsigned ring, uint64_t producer, WcnEvent *);
/* Diagnostic cursor over a copy of the host state. Does not publish credits. */
WcnResult WcnReadPendingEvent(WcnHost *, unsigned ring, uint64_t producer, WcnEvent *);
/* Diagnostic raw slot after DMA has stopped. */
void WcnReadFirstEvent(const WcnHost *, unsigned ring, WcnEvent *);
int WcnMhiControlEventIsSysErr(const WcnEvent *);

enum { WcnIpcrTx = 20, WcnIpcrRx = 21, WcnIpcrSlots = 64, WcnMhiTreBytes = 16,
       WcnIpcrRingBytes = WcnIpcrSlots * WcnMhiTreBytes };
int WcnDmaRange32(uint64_t address, size_t bytes);
WcnResult WcnIpcrStartCommand(WcnHost *, unsigned channel, uint64_t ring, uint64_t *command);
WcnResult WcnIpcrCommandDone(const WcnEvent *, uint64_t command);
/* M7-6: STOP_CHAN of channel 20, then 21 (slots 2, 3 of the command ring); completion: WcnIpcrCommandDone */
enum { WcnMhiCmdStop = 0x11, WcnMhiCmdStart = 0x12, WcnMhiCmdCompletion = 0x21, WcnMhiCcSuccess = 1 };
WcnResult WcnIpcrStopCommand(WcnHost *, unsigned channel, uint64_t *command);
uint32_t WcnIpcrChannelState(const WcnHost *, unsigned channel);   /* word 0 of the channel context, as the card left it */
WcnResult WcnIpcrWriteTre(uint8_t *tre, uint64_t payload, unsigned length);
WcnResult WcnIpcrTransferDone(const WcnEvent *, unsigned channel, uint64_t ring,
                              unsigned first, unsigned end, unsigned max_bytes,
                              unsigned *slot, unsigned *length);
void WcnIpcrSetWriteSlot(WcnHost *, unsigned channel, uint64_t ring, unsigned slot);
#endif
