#include "mhi_host.h"
#include <string.h>

/* Power-of-two ring alignments on a 4-KiB-aligned DMA allocation.
   Channel table: 128*44; event table: 2*44; command table: 44. */
enum { DataRing=0, CtrlRing=4096, CmdRing=8192, ChannelTable=10240,
       EventTable=15872, CmdTable=16000, Record=44, Element=16 };
static const unsigned RingOffset[] = {CtrlRing, DataRing};
static const unsigned RingSlots[] = {WcnMhiMaxEventSlots, WcnMhiMaxEventSlots};

static void Put32(uint8_t *p, uint32_t x)
{
    for (unsigned i=0; i<4; ++i) p[i] = (uint8_t)(x >> (8*i));
}
static uint32_t Get32(const uint8_t *p)
{
    return (uint32_t)p[0] | (uint32_t)p[1]<<8 | (uint32_t)p[2]<<16 | (uint32_t)p[3]<<24;
}
static void ReadEvent(const uint8_t *p, WcnEvent *event)
{
    event->pointer=Get32(p) | (uint64_t)Get32(p+4)<<32;
    event->data=Get32(p+8);
    event->control=Get32(p+12);
}

void WcnReadFirstEvent(const WcnHost *h, unsigned ring, WcnEvent *event)
{
    ReadEvent(h->cpu+RingOffset[ring],event);
}
int WcnMhiControlEventIsSysErr(const WcnEvent *event)
{
    unsigned type = (event->control >> 16) & 0xff;
    unsigned value = event->data >> 24;
    return (type == 0x20 && value == 0xff) || /* MHI state SYSERR */
           (type == 0x40 && value == 3);      /* RDDM execution environment */
}
static void Put64(uint8_t *p, uint64_t x)
{
    Put32(p,(uint32_t)x); Put32(p+4,(uint32_t)(x>>32));
}
static void RingContext(uint8_t *p, uint64_t base, unsigned bytes)
{
    Put64(p+12,base);
    Put64(p+20,bytes);
    Put64(p+28,base);
    Put64(p+36,base);
}

WcnResult WcnHostInit(WcnHost *h, WcnMappedBuffer buf, uint32_t ctrl_msi, uint32_t data_msi)
{
    size_t skip = (size_t)((0u-buf.device_address) & 4095u);
    if (!h || !buf.cpu || skip > buf.capacity || buf.capacity-skip < WCN_HOST_ARENA_BYTES ||
        buf.device_address > UINT32_MAX - skip || !WcnDmaRange32(buf.device_address + skip, WCN_HOST_ARENA_BYTES))
        return WcnInvalid;
    memset(h,0,sizeof(*h));
    h->cpu = buf.cpu+skip;
    h->dma = buf.device_address+skip;
    memset(h->cpu,0,WCN_HOST_ARENA_BYTES);
    for (unsigned i=0; i<2; ++i) {
        uint8_t *chan = h->cpu+ChannelTable+(20+i)*Record;
        uint8_t *event = h->cpu+EventTable+i*Record;
        Put32(chan, 2u<<8); /* disabled state, burst disabled */
        Put32(chan+4, i+1); /* outbound, inbound */
        Put32(chan+8, 1);
        Put32(event, i<<16); /* 0 / 1 ms interrupt moderation */
        Put32(event+4,1);
        Put32(event+8,i ? data_msi : ctrl_msi);
        RingContext(event,h->dma+RingOffset[i],RingSlots[i]*Element);
    }
    RingContext(h->cpu+CmdTable,h->dma+CmdRing,128*Element);
    return WcnOk;
}
uint64_t WcnChannelContext(const WcnHost *h) { return h->dma+ChannelTable; }
uint64_t WcnEventContext(const WcnHost *h) { return h->dma+EventTable; }
uint64_t WcnCommandContext(const WcnHost *h) { return h->dma+CmdTable; }

uint64_t WcnEventDoorbell(const WcnHost *h, unsigned i)
{
    if (!h || !h->cpu || i>1) return 0;
    return h->dma+RingOffset[i]+(uint64_t)h->write_slot[i]*Element;
}

WcnResult WcnHostPrime(WcnHost *h)
{
    if (!h || !h->cpu || h->primed) return WcnInvalid;
    for (unsigned i=0; i<2; ++i) {
        h->write_slot[i]=(uint16_t)(RingSlots[i]-1);
        Put64(h->cpu+EventTable+i*Record+36,WcnEventDoorbell(h,i));
    }
    h->primed=1;
    return WcnOk;
}

WcnResult WcnReadPendingEvent(WcnHost *h, unsigned i, uint64_t producer, WcnEvent *event)
{
    uint64_t base, distance;
    if (!h || !h->primed || i>1 || !event) return WcnInvalid;
    base=h->dma+RingOffset[i];
    if (producer<base) return WcnInvalid;
    distance=producer-base;
    if (distance>=RingSlots[i]*Element || distance%Element) return WcnInvalid;
    if (distance/Element==h->read_slot[i]) return WcnMissing;
    ReadEvent(h->cpu+RingOffset[i]+h->read_slot[i]*Element,event);
    h->read_slot[i]=(uint16_t)((h->read_slot[i]+1)%RingSlots[i]);
    return WcnOk;
}

WcnResult WcnTakeEvent(WcnHost *h, unsigned i, uint64_t producer, WcnEvent *event)
{
    WcnResult result = WcnReadPendingEvent(h, i, producer, event);
    if (result != WcnOk) return result;
    h->write_slot[i]=(uint16_t)((h->write_slot[i]+1)%RingSlots[i]);
    Put64(h->cpu+EventTable+i*Record+36,WcnEventDoorbell(h,i));
    return WcnOk;
}

int WcnDmaRange32(uint64_t address, size_t bytes)
{
    return bytes && address <= UINT32_MAX && bytes - 1 <= UINT32_MAX - address;
}

static uint8_t *IpcrChannel(WcnHost *h, unsigned channel)
{
    return h->cpu + ChannelTable + channel * Record;
}

WcnResult WcnIpcrStartCommand(WcnHost *h, unsigned channel, uint64_t ring, uint64_t *command)
{
    unsigned slot;
    uint8_t *context, *tre;
    if (!h->primed || (channel != WcnIpcrTx && channel != WcnIpcrRx) ||
        !WcnDmaRange32(ring, WcnIpcrRingBytes) || (ring & (WcnIpcrRingBytes - 1)))
        return WcnInvalid;
    slot = channel - WcnIpcrTx; /* Exactly two STARTs in a cold M1 session. */
    context = IpcrChannel(h, channel);
    if ((Get32(context) & 0xffu) != 0) return WcnInvalid;
    RingContext(context, ring, WcnIpcrRingBytes);
    Put32(context, (Get32(context) & ~0xffu) | 1u);
    tre = h->cpu + CmdRing + slot * Element;
    Put64(tre, 0);
    Put32(tre + 8, 0);
    Put32(tre + 12, (channel << 24) | (0x12u << 16));
    *command = h->dma + CmdRing + slot * Element;
    Put64(h->cpu + CmdTable + 36, *command + Element);
    return WcnOk;
}

WcnResult WcnIpcrCommandDone(const WcnEvent *event, uint64_t command)
{
    if (((event->control >> 16) & 0xffu) != 0x21u) return WcnMissing;
    return event->pointer == command && (event->data >> 24) == 1u ? WcnOk : WcnInvalid;
}

WcnResult WcnIpcrWriteTre(uint8_t *tre, uint64_t payload, unsigned length)
{
    if (length > UINT16_MAX || !WcnDmaRange32(payload, length)) return WcnInvalid;
    Put64(tre, payload);
    Put32(tre + 8, length);
    Put32(tre + 12, (2u << 16) | (1u << 9)); /* Transfer, interrupt on EOT. */
    return WcnOk;
}

WcnResult WcnIpcrTransferDone(const WcnEvent *event, unsigned channel, uint64_t ring,
                              unsigned first, unsigned end, unsigned max_bytes,
                              unsigned *slot, unsigned *length)
{
    uint64_t offset;
    if (((event->control >> 16) & 0xffu) != 0x22u || (event->control >> 24) != channel ||
        (event->data >> 24) != 2u || event->pointer < ring || end >= WcnIpcrSlots)
        return WcnInvalid;
    offset = event->pointer - ring;
    if (offset % Element || offset / Element < first || offset / Element >= end)
        return WcnInvalid;
    *length = event->data & 0xffffu;
    if (*length > max_bytes || (channel == WcnIpcrRx && (!*length || offset / Element != first)))
        return WcnInvalid;
    *slot = (unsigned)(offset / Element);
    return WcnOk;
}

void WcnIpcrSetWriteSlot(WcnHost *h, unsigned channel, uint64_t ring, unsigned slot)
{
    Put64(IpcrChannel(h, channel) + 36, ring + slot * Element);
}

static uint64_t Get64(const uint8_t *p)
{
    return (uint64_t)Get32(p) | (uint64_t)Get32(p + 4) << 32;
}

/* M7-6 (D5b R1): STOP_CHAN (0x11, qwz MHI_CMD_STOP_CHAN) of an IPCR channel the cold session started. The command
   ring holds START 20, START 21 in slots 0 and 1; STOP 20 goes to slot 2, STOP 21 to slot 3, in this order only:
   the write pointer of the command context must stand on that slot. The channel context is left as it is (qwz). */
WcnResult WcnIpcrStopCommand(WcnHost *h, unsigned channel, uint64_t *command)
{
    unsigned slot;
    uint32_t state;
    uint8_t *tre;
    if (!h || !h->primed || !command || (channel != WcnIpcrTx && channel != WcnIpcrRx)) return WcnInvalid;
    slot = 2 + channel - WcnIpcrTx;
    state = Get32(IpcrChannel(h, channel)) & 0xffu;   /* 1 we wrote at START, 2 if the card marked it running */
    if ((state != 1u && state != 2u) ||
        Get64(h->cpu + CmdTable + 36) != h->dma + CmdRing + slot * Element) return WcnInvalid;
    tre = h->cpu + CmdRing + slot * Element;
    Put64(tre, 0);
    Put32(tre + 8, 0);
    Put32(tre + 12, (channel << 24) | ((uint32_t)WcnMhiCmdStop << 16));
    *command = h->dma + CmdRing + slot * Element;
    Put64(h->cpu + CmdTable + 36, *command + Element);
    return WcnOk;
}

uint32_t WcnIpcrChannelState(const WcnHost *h, unsigned channel)
{
    if (!h || !h->cpu || (channel != WcnIpcrTx && channel != WcnIpcrRx)) return UINT32_MAX;
    return Get32(h->cpu + ChannelTable + channel * Record);
}
