#include "wcn.h"
#include <string.h>

static uint16_t Read16(const uint8_t *p)
{
    return (uint16_t)(p[0] | ((uint16_t)p[1] << 8));
}

static uint32_t Read32(const uint8_t *p)
{
    return Read16(p) | ((uint32_t)Read16(p + 2) << 16);
}

WcnResult WcnIdentifyPci(WcnSpan config, WcnPciId *id)
{
    const uint8_t *p = config.bytes;
    if (!id)
        return WcnInvalid;
    memset(id, 0, sizeof(*id));
    if (!p || config.size < 64)
        return WcnInvalid;
    if (Read16(p) != 0x17cb || Read16(p + 2) != 0x1107 ||
        (p[14] & 0x7f) != 0)
        return WcnWrongDevice;
    id->vendor = Read16(p);
    id->device = Read16(p + 2);
    id->subvendor = Read16(p + 44);
    id->subdevice = Read16(p + 46);
    id->pci_revision = p[8];
    return WcnOk;
}

/* Linux ath12k board API 2: little-endian lengths, four-byte alignment. */
static WcnResult Next(WcnSpan *sequence, uint32_t *type, WcnSpan *value)
{
    size_t length, padding, available;
    if (sequence->size < 8)
        return WcnInvalid;
    *type = Read32(sequence->bytes);
    length = Read32(sequence->bytes + 4);
    available = sequence->size - 8;
    padding = (4 - (length & 3)) & 3;
    if (length > available || padding > available - length)
        return WcnInvalid;
    value->bytes = sequence->bytes + 8;
    value->size = length;
    sequence->bytes = value->bytes + length + padding;
    sequence->size = available - length - padding;
    return WcnOk;
}

static WcnResult InspectBoard(WcnSpan fields, WcnSpan name, WcnSpan *found)
{
    int matched = 0;
    while (fields.size) {
        uint32_t type;
        WcnSpan field;
        if (Next(&fields, &type, &field) != WcnOk)
            return WcnInvalid;
        if (type == 0) {
            /* Multiple names may precede the same data. */
            if (field.size == name.size &&
                memcmp(field.bytes, name.bytes, name.size) == 0)
                matched = 1;
        } else if (type == 1) {
            if (matched) {
                if (!field.size)
                    return WcnInvalid;
                if (found->bytes)
                    return WcnAmbiguous;
                *found = field;
            }
            matched = 0;
        }
    }
    return WcnOk;
}

WcnResult WcnSelectBoard(WcnSpan firmware, WcnSpan name, WcnSpan *board)
{
    static const char magic[] = "QCA-ATH12K-BOARD";
    const size_t start = (sizeof(magic) + 3u) & ~(size_t)3;
    WcnSpan found = {0};
    if (!board)
        return WcnInvalid;
    *board = found;
    if (!firmware.bytes || !name.bytes || !name.size ||
        firmware.size < start || memcmp(firmware.bytes, magic, sizeof(magic)))
        return WcnInvalid;
    firmware.bytes += start;
    firmware.size -= start;
    while (firmware.size) {
        uint32_t type;
        WcnSpan record;
        WcnResult status = Next(&firmware, &type, &record);
        if (status != WcnOk)
            return status;
        if (type == 0) {
            status = InspectBoard(record, name, &found);
            if (status != WcnOk)
                return status;
        }
    }
    if (!found.bytes)
        return WcnMissing;
    *board = found;
    return WcnOk;
}
