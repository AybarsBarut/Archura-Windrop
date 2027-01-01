#include "ce_m3a.h"
#include <string.h>

/* WCN7850 host CE sizes and UMAC register layout, checked against OpenBSD qwz. */
static const struct {
    unsigned pipe, slots;
    WcnCeKind kind;
} HostRings[WcnCeRingCount] = {
    {0, 16, WcnCeTx}, {1, 512, WcnCeRx}, {1, 512, WcnCeStatus},
    {2, 64, WcnCeRx}, {2, 64, WcnCeStatus}, {3, 32, WcnCeTx}, {4, 2048, WcnCeTx}
};

static size_t Align(size_t bytes)
{
    return (bytes + WcnCeAlignment - 1) & ~(size_t)(WcnCeAlignment - 1);
}

void WcnCeMakeLayout(WcnCeLayout *layout)
{
    size_t end = 0;
    for (unsigned i = 0; i < WcnCeRingCount; ++i) {
        WcnCeRing *r = &layout->rings[i];
        uint32_t pipe_base = 0x1b80000u + HostRings[i].pipe * 0x2000u;
        r->kind = HostRings[i].kind;
        r->pipe = HostRings[i].pipe;
        r->slots = HostRings[i].slots;
        r->words = r->kind == WcnCeRx ? 2 : 4;
        if (r->kind != WcnCeTx) pipe_base += 0x1000;
        r->base = pipe_base + (r->kind == WcnCeStatus ? 0x58u : 0u);
        r->head = pipe_base + (r->kind == WcnCeStatus ? 0x408u : 0x400u);
        r->descriptors = end;
        r->writeback = end + (size_t)r->slots * r->words * 4;
        r->payload = Align(r->writeback + 4);
        end = r->payload;
        r->buffer_bytes = 0;
        if (r->kind != WcnCeStatus) r->buffer_bytes = r->pipe == 4 ? 256 : WcnCeRxBytes;
        end += (size_t)r->slots * r->buffer_bytes;
        r->consumer = 0;
        r->posted = r->kind == WcnCeRx ? r->slots - 2 : 0;
    }
    layout->bytes = end;
}

int WcnCePrepare(const WcnCeLayout *layout, WcnMappedBuffer buf)
{
    if (!buf.cpu || layout->bytes > buf.capacity ||
        (buf.device_address & (WcnCeAlignment - 1)) ||
        ((uintptr_t)buf.cpu & (sizeof(uint32_t) - 1)) ||
        !WcnDmaRange32(buf.device_address, layout->bytes))
        return 0;
    memset(buf.cpu, 0, layout->bytes);
    for (unsigned i = 0; i < WcnCeRingCount; ++i) {
        const WcnCeRing *r = &layout->rings[i];
        if (r->kind != WcnCeRx) continue;
        for (unsigned slot = 0; slot < r->slots; ++slot) {
            uint32_t address = (uint32_t)(buf.device_address + r->payload + (size_t)slot * WcnCeRxBytes);
            uint8_t *desc = buf.cpu + r->descriptors + (size_t)slot * r->words * 4;
            for (unsigned b = 0; b < 4; ++b) desc[b] = (uint8_t)(address >> (8 * b));
        }
    }
    return 1;
}

uint32_t WcnCeHostRegister(const WcnCeRing *r)
{
    return r->head + (r->kind == WcnCeStatus ? 4u : 0u);
}

int WcnCeMapRegister(uint32_t address, size_t bar_bytes, uint32_t *offset, uint32_t *selector)
{
    if ((address & 3) || address >= (WcnCeWindow << 6)) return 0;
    *offset = address;
    *selector = 0;
    if (address >= WcnCeWindow) {
        *selector = UINT32_C(0x40000000) | (address >> 19);
        *offset = WcnCeWindow + (address & (WcnCeWindow - 1));
    }
    return bar_bytes >= 4 && *offset <= bar_bytes - 4;
}

unsigned WcnCeMsi(unsigned count, unsigned pipe)
{
    if (!count || pipe >= 4) return UINT32_MAX;
    return WcnCeFirstMsi + pipe % count;
}

static uint16_t Le16(const uint8_t *p)
{
    return (uint16_t)(p[0] | (uint16_t)p[1] << 8);
}

WcnResult WcnCePollRx(const WcnCeRing *rx, const WcnCeRing *status, const uint8_t *arena,
                      uint32_t producer, unsigned *length, const uint8_t **packet)
{
    unsigned next, available, outstanding;
    const uint8_t *entry;
    if (producer >= status->slots * status->words || producer % status->words) return WcnInvalid;
    next = producer / status->words;
    available = (next + status->slots - status->consumer) % status->slots;
    if (!available) return WcnMissing;
    outstanding = (rx->posted + rx->slots - rx->consumer) % rx->slots;
    if (available > outstanding) return WcnInvalid;
    entry = arena + status->descriptors + (size_t)status->consumer * status->words * 4;
    *length = Le16(entry + 2);
    if (!*length || *length > WcnCeRxBytes) return WcnInvalid;
    *packet = arena + rx->payload + (size_t)rx->consumer * WcnCeRxBytes;
    return WcnOk;
}

void WcnCeRecycle(WcnCeRing *rx, WcnCeRing *status)
{
    rx->consumer = (rx->consumer + 1) % rx->slots;
    rx->posted = (rx->posted + 1) % rx->slots;
    status->consumer = (status->consumer + 1) % status->slots;
}

WcnResult WcnDecodeHtcReady(const uint8_t *packet, size_t bytes, WcnHtcReady *ready)
{
    unsigned payload, trailer = 0;
    if (bytes < 8 || bytes > WcnCeRxBytes || packet[0] || (packet[1] & ~2u)) return WcnInvalid;
    payload = Le16(packet + 2);
    if (payload > bytes - 8) return WcnInvalid;
    if (packet[1] & 2) {
        trailer = packet[4];
        if (trailer < 4 || trailer > payload) return WcnInvalid;
    }
    if (payload - trailer < 8) return WcnInvalid;
    if (Le16(packet + 8) != 1) return WcnMissing;
    ready->credits = Le16(packet + 10);
    ready->credit_size = Le16(packet + 12);
    ready->endpoints = packet[14];
    return ready->credits && ready->credit_size && ready->endpoints ? WcnOk : WcnInvalid;
}

WcnResult WcnCeTxSlot(WcnCeRing *r, uint32_t writeback, size_t *payload)
{
    unsigned tail, completed, outstanding;
    if (r->kind != WcnCeTx || writeback >= r->slots * r->words || writeback % r->words)
        return WcnInvalid;
    tail = writeback / r->words;
    completed = (tail + r->slots - r->consumer) % r->slots;
    outstanding = (r->posted + r->slots - r->consumer) % r->slots;
    if (completed > outstanding) return WcnInvalid;
    r->consumer = tail;
    if ((r->posted + 1) % r->slots == tail) return WcnMissing;
    *payload = r->payload + (size_t)r->posted * r->buffer_bytes;
    return WcnOk;
}

WcnResult WcnCeTxDescriptor(WcnCeRing *r, uint8_t *base, uint64_t address, unsigned bytes)
{
    uint8_t *desc;
    if (r->kind != WcnCeTx || bytes > r->buffer_bytes || (address & 3) ||
        !WcnDmaRange32(address, bytes)) return WcnInvalid;
    desc = base + r->descriptors + (size_t)r->posted * r->words * 4;
    memset(desc, 0, r->words * 4);
    for (unsigned i = 0; i < 4; ++i) desc[i] = (uint8_t)(address >> (i * 8));
    desc[6] = (uint8_t)bytes;
    desc[7] = (uint8_t)(bytes >> 8);
    r->posted = (r->posted + 1) % r->slots;
    return WcnOk;
}

int WcnCeTxConsumed(const WcnCeRing *r, uint32_t writeback, unsigned slot)
{
    unsigned tail, done, sent;
    if (r->kind != WcnCeTx || !r->slots || slot >= r->slots || writeback >= r->slots * r->words ||
        writeback % r->words) return 0;
    tail = writeback / r->words;
    done = (tail + r->slots - slot) % r->slots;
    sent = (r->posted + r->slots - slot) % r->slots;
    return done != 0 && done <= sent;
}
