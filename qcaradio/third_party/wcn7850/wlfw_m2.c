#include "wlfw_m2.h"
#include <string.h>

static uint16_t Read16(const uint8_t *p)
{
    return (uint16_t)(p[0] | (uint16_t)p[1] << 8);
}

static uint32_t Read32(const uint8_t *p)
{
    return Read16(p) | (uint32_t)Read16(p + 2) << 16;
}

static void WriteValue(uint8_t *p, unsigned bytes, uint64_t value)
{
    for (unsigned i = 0; i < bytes; ++i) {
        p[i] = (uint8_t)value;
        value >>= 8;
    }
}

static uint8_t *TlvValue(uint8_t *p, uint8_t type, unsigned width, uint64_t value)
{
    p[0] = type;
    WriteValue(p + 1, 2, width);
    WriteValue(p + 3, width, value);
    return p + 3 + width;
}

static int NextTlv(const uint8_t **cursor, size_t *left)
{
    size_t bytes;
    if (*left < 3) return 0;
    bytes = 3u + Read16(*cursor + 1);
    if (bytes > *left) return 0;
    *cursor += bytes;
    *left -= bytes;
    return 1;
}

static int FindTlv(const WcnWlfwMessage *m, uint8_t type, const uint8_t **value, size_t *length)
{
    const uint8_t *p = m->body;
    size_t left = m->length;
    *value = NULL;
    *length = 0;
    while (left) {
        const uint8_t *entry = p;
        if (!NextTlv(&p, &left)) return -1;
        if (entry[0] == type) {
            if (*value) return -1;
            *value = entry + 3;
            *length = Read16(entry + 1);
        }
    }
    return *value != NULL;
}

int WcnWlfwDecode(const WcnQrtrPacket *p, WcnWlfwEndpoint server, WcnWlfwMessage *m)
{
    const uint8_t *cursor;
    size_t left;
    if (p->type != WcnQrtrData || p->node != server.node || p->port != server.port ||
        p->dst_node != WcnQrtrLocalNode || p->dst_port != WcnQrtrClientPort)
        return 0;
    if (p->size < 7 || Read16(p->payload + 5) != p->size - 7) return -1;
    m->type = p->payload[0];
    m->txn = Read16(p->payload + 1);
    m->id = Read16(p->payload + 3);
    m->body = p->payload + 7;
    m->length = p->size - 7;
    cursor = m->body;
    left = m->length;
    while (left)
        if (!NextTlv(&cursor, &left)) return -1;
    return 1;
}

int WcnWlfwResult(const WcnWlfwMessage *m, uint16_t *result, uint16_t *error)
{
    size_t length;
    const uint8_t *v;
    if (FindTlv(m, 2, &v, &length) != 1 || length != 4) return 0;
    *result = Read16(v);
    *error = Read16(v + 2);
    return 1;
}

int WcnWlfwBoardId(const WcnWlfwMessage *m, uint32_t *board)
{
    size_t length;
    const uint8_t *v;
    int found = FindTlv(m, 0x11, &v, &length);
    if (found < 0 || (found && length != 4)) return -1;
    *board = found ? Read32(v) : WlfwDefaultBoard;
    return found;
}

int WcnWlfwCmem(const WcnWlfwMessage *m, uint32_t *base, uint32_t *bytes)
{
    const uint8_t *value;
    size_t size;
    int found = FindTlv(m, 0x1c, &value, &size);
    if (found <= 0) return found;
    if (size != 64 || Read32(value + 4) || Read32(value + 12)) return -1;
    *base = Read32(value);
    *bytes = Read32(value + 8);
    return 1;
}

void WcnWlfwFirmwareId(const WcnWlfwMessage *m, uint32_t *version, char build[129])
{
    size_t length;
    const uint8_t *v;
    *version = FindTlv(m, 0x13, &v, &length) == 1 && length >= 4 ? Read32(v) : 0;
    if (FindTlv(m, 0x14, &v, &length) != 1 || length > 128) length = 0;
    for (size_t i = 0; i < length; ++i)
        build[i] = v[i] >= 32 && v[i] <= 126 ? (char)v[i] : '.';
    build[length] = 0;
}

int WcnWlfwMemoryRequest(const WcnWlfwMessage *m, WcnWlfwMemory *memory, unsigned *count)
{
    size_t left;
    const uint8_t *p;
    uint32_t total = 0;
    unsigned n;
    if (FindTlv(m, 1, &p, &left) != 1 || !left) return 0;
    n = *p++;
    --left;
    if (!n || n > WlfwMaxSegments) return 0;
    for (unsigned i = 0; i < n; ++i) {
        unsigned layouts;
        uint32_t bytes, type;
        if (left < 9) return 0;
        bytes = Read32(p);
        type = Read32(p + 4);
        layouts = p[8];
        p += 9;
        left -= 9;
        if (!bytes || bytes > WlfwMemoryBudget - total || type > 5 ||
            layouts > 2 || left < layouts * 13u)
            return 0;
        for (unsigned j = 0; j < layouts; ++j) {
            uint32_t offset = Read32(p), size = Read32(p + 8);
            if (p[12] || Read32(p + 4) || offset > bytes || size > bytes - offset) return 0;
            p += 13;
            left -= 13;
        }
        memory[i].size = bytes;
        memory[i].type = type;
        memory[i].address = 0;
        total += bytes;
    }
    if (left) return 0;
    *count = n;
    return 1;
}

size_t WcnWlfwRegisterBody(uint8_t *body)
{
    uint8_t *p = TlvValue(body, 0x10, 1, 1);
    p = TlvValue(p, 0x15, 4, 0x4b4e454c);
    p = TlvValue(p, 0x16, 1, 1);
    p = TlvValue(p, 0x17, 1, 1);
    p = TlvValue(p, 0x18, 1, 1);
    return (size_t)(TlvValue(p, 0x1b, 1, 1) - body);
}

size_t WcnWlfwHostBody(uint8_t *body)
{
    enum { WlfwQdssConfigMissing = 1u << 3, WlfwPciePerstNoPull = 1u << 4 };
    uint8_t *p = TlvValue(body, 0x10, 4, 1);
    p = TlvValue(p, 0x13, 1, 6); /* Non-modem host and internal sleep clock. */
    p = TlvValue(p, 0x14, 1, 1);
    p = TlvValue(p, 0x16, 1, 1);
    p = TlvValue(p, 0x17, 1, 1);
    p = TlvValue(p, 0x1a, 1, 0);
    p = TlvValue(p, 0x1c, 1, 0);
    return (size_t)(TlvValue(p, 0x27, 8, WlfwQdssConfigMissing | WlfwPciePerstNoPull) - body);
}

size_t WcnWlfwMemoryBody(uint8_t *body, const WcnWlfwMemory *memory, unsigned count)
{
    uint8_t *p = body + 4;
    if (!count || count > WlfwMaxSegments) return 0;
    body[0] = 1;
    WriteValue(body + 1, 2, 1 + count * 17u);
    body[3] = (uint8_t)count;
    for (unsigned i = 0; i < count; ++i) {
        WriteValue(p, 8, memory[i].address);
        WriteValue(p + 8, 4, memory[i].size);
        WriteValue(p + 12, 4, memory[i].type);
        p[16] = 0;
        p += 17;
    }
    return (size_t)(p - body);
}

size_t WcnWlfwBdfBody(uint8_t *body, const uint8_t *source, uint32_t remaining, uint32_t segment,
                      uint32_t board, uint8_t type, uint32_t *sent)
{
    uint8_t *p = TlvValue(body, 1, 1, 1);
    *sent = remaining < WlfwBdfChunk ? remaining : WlfwBdfChunk;
    p = TlvValue(p, 0x10, 4, board);
    p = TlvValue(p, 0x11, 4, remaining);
    p = TlvValue(p, 0x12, 4, segment);
    p[0] = 0x13;
    WriteValue(p + 1, 2, *sent + 2u);
    WriteValue(p + 3, 2, *sent);
    memcpy(p + 5, source, *sent);
    p += 5 + *sent;
    p = TlvValue(p, 0x14, 1, *sent == remaining);
    p = TlvValue(p, 0x15, 1, type);
    return (size_t)(p - body);
}

size_t WcnWlfwM3Body(uint8_t *body, uint64_t address, uint32_t length)
{
    uint8_t *p = TlvValue(body, 1, 8, address);
    return (size_t)(TlvValue(p, 2, 4, length) - body);
}

/* Target CE provisioning is independent of the host descriptor counts. */
size_t WcnWlfwModeBody(uint8_t *body, uint32_t mode)
{
    return (size_t)(TlvValue(TlvValue(body, 0x01, 4, mode), 0x10, 1, 0) - body);
}

size_t WcnWlfwWlanBody(uint8_t *body, uint16_t message, const WcnCeLayout *layout)
{
    enum { In = 1, Out, InOut, HostToHost, NoInterrupt = 8 };
    static const uint32_t target[][4] = {
        {Out, 32, 2048, 0}, {In, 32, 2048, 0}, {In, 32, 2048, 0},
        {Out, 32, 2048, 0}, {Out, 256, 256, NoInterrupt}, {In, 32, 2048, 0},
        {InOut, 32, 16384, 0}, {HostToHost, 0, 0, NoInterrupt}, {InOut, 32, 16384, 0}
    };
    static const uint32_t services[][3] = {
        {0x104, Out, 3}, {0x104, In, 2}, {0x102, Out, 3}, {0x102, In, 2},
        {0x101, Out, 3}, {0x101, In, 2}, {0x103, Out, 3}, {0x103, In, 2},
        {0x100, Out, 3}, {0x100, In, 2}, {1, Out, 0}, {1, In, 2},
        {0x300, Out, 4}, {0x300, In, 1}
    };
    uint8_t *p = body;
    if (message == WlfwWlanIni) return (size_t)(TlvValue(p, 0x10, 1, 1) - body);
    if (message == WlfwWlanMode) return WcnWlfwModeBody(body, WlfwModeNormal);   /* mission mode */
    if (message != WlfwWlanCfg || !layout) return 0;

    *p++ = 0x10;
    WriteValue(p, 2, 3);
    p += 2;
    memcpy(p, "WIN", 3);
    p += 3;

    *p++ = 0x11;
    WriteValue(p, 2, 1 + 9 * 20);
    p += 2;
    *p++ = 9;
    for (unsigned i = 0; i < 9; ++i) {
        WriteValue(p, 4, i);
        p += 4;
        for (unsigned field = 0; field < 4; ++field, p += 4)
            WriteValue(p, 4, target[i][field]);
    }

    *p++ = 0x12;
    WriteValue(p, 2, 1 + 14 * 12);
    p += 2;
    *p++ = 14;
    for (unsigned i = 0; i < 14; ++i)
        for (unsigned field = 0; field < 3; ++field, p += 4)
            WriteValue(p, 4, services[i][field]);

    *p++ = 0x17;
    WriteValue(p, 2, 1 + WcnCeRingCount * 4);
    p += 2;
    *p++ = WcnCeRingCount;
    for (unsigned i = 0; i < WcnCeRingCount; ++i, p += 4)
        WriteValue(p, 4, WcnCeHostRegister(&layout->rings[i]));
    return (size_t)(p - body);
}
