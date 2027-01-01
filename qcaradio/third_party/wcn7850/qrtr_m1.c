#include "qrtr_m1.h"
#include <string.h>

static uint16_t Load16(const uint8_t *p)
{
    return (uint16_t)(p[0] | (uint16_t)p[1] << 8);
}

static uint32_t Load32(const uint8_t *p)
{
    return Load16(p) | (uint32_t)Load16(p + 2) << 16;
}

static void Store16(uint8_t *p, uint16_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}

static void Store32(uint8_t *p, uint32_t v)
{
    Store16(p, (uint16_t)v);
    Store16(p + 2, (uint16_t)(v >> 16));
}

static uint32_t Port16(const uint8_t *p)
{
    uint32_t port = Load16(p);
    return port == 0xfffeu ? WCN_QRTR_CONTROL : port;
}

int WcnDecodeQrtr(const uint8_t *frame, size_t bytes, WcnQrtrPacket *p)
{
    size_t header;
    if (!bytes) return 0;
    if (frame[0] == 1 && bytes >= 32 && Load32(frame) == 1) {
        header = 32;
        p->type = Load32(frame + 4);
        p->node = Load32(frame + 8);
        p->port = Load32(frame + 12);
        p->confirm = Load32(frame + 16) != 0;
        p->size = Load32(frame + 20);
        p->dst_node = Load32(frame + 24);
        p->dst_port = Load32(frame + 28);
    } else if (frame[0] == 3 && bytes >= 16) {
        header = 16u + frame[3];
        p->type = frame[1];
        p->confirm = (frame[2] & 1u) != 0;
        p->size = Load32(frame + 4);
        p->node = Load16(frame + 8);
        p->port = Port16(frame + 10);
        p->dst_node = Load16(frame + 12);
        p->dst_port = Port16(frame + 14);
    } else {
        return 0;
    }
    if (header > bytes || !p->size || p->size > bytes - header ||
        bytes - header - p->size != ((4u - (p->size & 3u)) & 3u))
        return 0;
    p->payload = frame + header;
    return 1;
}

int WcnDecodeWlfw(const WcnQrtrPacket *p, WcnWlfwEndpoint *server)
{
    const uint8_t *b = p->payload;
    if (p->type != WcnQrtrNewServer || p->size != 20 || p->port != WCN_QRTR_CONTROL ||
        p->dst_port != WCN_QRTR_CONTROL || (p->dst_node != WcnQrtrLocalNode &&
        p->dst_node != UINT32_MAX && p->dst_node != UINT16_MAX) ||
        Load32(b) != WcnQrtrNewServer || Load32(b + 4) != WcnWlfwService)
        return 0;
    server->instance = Load32(b + 8);
    server->node = Load32(b + 12);
    server->port = Load32(b + 16);
    return (server->instance & 0xffu) == 1 &&
           server->node != WcnQrtrLocalNode && server->node != UINT32_MAX &&
           server->port && server->port < WCN_QRTR_CONTROL;
}

static void EncodeHeader(uint8_t *b, uint32_t type, uint32_t port, uint32_t node,
                         uint32_t remote_port, uint32_t bytes)
{
    memset(b, 0, 32);
    Store32(b, 1);
    Store32(b + 4, type);
    Store32(b + 8, WcnQrtrLocalNode);
    Store32(b + 12, port);
    Store32(b + 20, bytes);
    Store32(b + 24, node);
    Store32(b + 28, remote_port);
}

size_t WcnEncodeHello(uint8_t frame[WcnM1FrameBytes], uint32_t peer)
{
    memset(frame + 32, 0, 20);
    EncodeHeader(frame, WcnQrtrHello, WCN_QRTR_CONTROL, peer, WCN_QRTR_CONTROL, 20);
    Store32(frame + 32, WcnQrtrHello);
    return 52;
}

size_t WcnEncodeSilentHello(uint8_t frame[WcnM1FrameBytes], uint64_t elapsed_ms,
                            unsigned received, int sent)
{
    if (elapsed_ms < 2000 || received || sent) return 0;
    return WcnEncodeHello(frame, WcnQwzWlanNode);
}

size_t WcnEncodeResume(uint8_t frame[WcnM1FrameBytes], const WcnQrtrPacket *p)
{
    memset(frame + 32, 0, 20);
    EncodeHeader(frame, WcnQrtrResume, p->dst_port, p->node, p->port, 20);
    Store32(frame + 32, WcnQrtrResume);
    Store32(frame + 36, WcnQrtrLocalNode);
    Store32(frame + 40, p->dst_port);
    return 52;
}

size_t WcnEncodePhyRequest(uint8_t frame[WcnM1FrameBytes], WcnWlfwEndpoint server, uint16_t txn)
{
    return WcnEncodeQmiRequest(frame, WcnM1FrameBytes, server, txn, WcnPhyCapability, NULL, 0);
}

size_t WcnEncodeQmiRequest(uint8_t *frame, size_t capacity, WcnWlfwEndpoint server, uint16_t txn,
                           uint16_t message, const uint8_t *tlvs, size_t length)
{
    size_t wire;
    if (length > UINT16_MAX) return 0;
    wire = (39u + length + 3u) & ~(size_t)3;
    if (wire > capacity) return 0;
    EncodeHeader(frame, WcnQrtrData, WcnQrtrClientPort, server.node, server.port,
                 (uint32_t)(7 + length));
    frame[32] = 0;
    Store16(frame + 33, txn);
    Store16(frame + 35, message);
    Store16(frame + 37, (uint16_t)length);
    if (length) memcpy(frame + 39, tlvs, length);
    memset(frame + 39 + length, 0, wire - 39 - length);
    return wire;
}

int WcnDecodePhyResponse(const WcnQrtrPacket *p, WcnWlfwEndpoint server, uint16_t txn,
                         uint16_t *result, uint16_t *error)
{
    const uint8_t *b = p->payload;
    size_t left;
    int found = 0;
    if (p->type != WcnQrtrData || p->node != server.node || p->port != server.port ||
        p->dst_node != WcnQrtrLocalNode || p->dst_port != WcnQrtrClientPort ||
        p->size < 5 || b[0] != 2 || Load16(b + 1) != txn || Load16(b + 3) != WcnPhyCapability)
        return 0;
    if (p->size < 7 || Load16(b + 5) != p->size - 7) return -1;
    left = p->size - 7;
    b += 7;
    while (left) {
        size_t length;
        if (left < 3) return -1;
        length = Load16(b + 1);
        if (length > left - 3) return -1;
        if (b[0] == 2) {
            if (found || length != 4) return -1;
            *result = Load16(b + 3);
            *error = Load16(b + 5);
            found = 1;
        }
        b += 3 + length;
        left -= 3 + length;
    }
    return found ? 1 : -1;
}
