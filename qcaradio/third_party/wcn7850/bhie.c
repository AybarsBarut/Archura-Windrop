#include "bhie.h"
#include <string.h>

static void PutLe64(uint8_t *out, uint64_t value)
{
    size_t byte;
    for (byte = 0; byte < 8; byte++) {
        out[byte] = (uint8_t)value;
        value >>= 8;
    }
}

static size_t SegmentLength(size_t remaining)
{
    return remaining < WCN_BOOT_SEGMENT_SIZE ? remaining : WCN_BOOT_SEGMENT_SIZE;
}

WcnResult WcnPrepareBhie(WcnSpan image, const WcnMappedBuffer *segments,
                         size_t count, uint8_t *vector, size_t vector_capacity)
{
    size_t i, offset = 0;
    if (!image.bytes || !image.size || !segments || !vector ||
        count != 1 + (image.size - 1) / WCN_BOOT_SEGMENT_SIZE ||
        count > vector_capacity / 16)
        return WcnInvalid;
    for (i = 0; i < count; ++i) {
        size_t length = SegmentLength(image.size - offset);
        if (!segments[i].cpu || length > segments[i].capacity ||
            segments[i].device_address > UINT64_MAX - (length - 1))
            return WcnInvalid;
        offset += length;
    }
    offset = 0;
    for (i = 0; i < count; ++i) {
        size_t length = SegmentLength(image.size - offset);
        memcpy(segments[i].cpu, image.bytes + offset, length);
        PutLe64(vector + i * 16, segments[i].device_address);
        PutLe64(vector + i * 16 + 8, length);
        offset += length;
    }
    return WcnOk;
}
