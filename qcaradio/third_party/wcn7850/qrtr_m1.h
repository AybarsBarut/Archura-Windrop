#ifndef WCN_QRTR_M1_H
#define WCN_QRTR_M1_H
#include <stddef.h>
#include <stdint.h>

enum { WcnQrtrData = 1, WcnQrtrHello = 2, WcnQrtrBye = 3, WcnQrtrNewServer = 4,
       WcnQrtrResume = 7, WcnQrtrLocalNode = 1, WcnQrtrClientPort = 0x4000,
       WcnWlfwService = 69, WcnPhyCapability = 0x57, WcnM1FrameBytes = 52,
       WcnQwzWlanNode = 7 };
#define WCN_QRTR_CONTROL UINT32_C(0xfffffffe)

typedef struct {
    uint32_t type, node, port, dst_node, dst_port;
    const uint8_t *payload;
    size_t size;
    int confirm;
} WcnQrtrPacket;

typedef struct { uint32_t node, port, instance; } WcnWlfwEndpoint;

int WcnDecodeQrtr(const uint8_t *, size_t, WcnQrtrPacket *);
int WcnDecodeWlfw(const WcnQrtrPacket *, WcnWlfwEndpoint *);
size_t WcnEncodeHello(uint8_t frame[WcnM1FrameBytes], uint32_t peer);
size_t WcnEncodeSilentHello(uint8_t frame[WcnM1FrameBytes], uint64_t elapsed_ms,
                            unsigned received, int sent);
size_t WcnEncodeResume(uint8_t frame[WcnM1FrameBytes], const WcnQrtrPacket *);
size_t WcnEncodePhyRequest(uint8_t frame[WcnM1FrameBytes], WcnWlfwEndpoint, uint16_t txn);
/* 1: matching result, 0: unrelated packet, -1: malformed matching response. */
int WcnDecodePhyResponse(const WcnQrtrPacket *, WcnWlfwEndpoint, uint16_t txn,
                         uint16_t *result, uint16_t *error);
size_t WcnEncodeQmiRequest(uint8_t *, size_t capacity, WcnWlfwEndpoint, uint16_t txn,
                           uint16_t message, const uint8_t *tlvs, size_t length);
#endif
