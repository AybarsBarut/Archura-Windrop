#ifndef WCN_BHIE_H
#define WCN_BHIE_H
#include "wcn.h"
#define WCN_BOOT_SEGMENT_SIZE (512u * 1024u)
/* BHI prefix for New/Wlan. The OEM-derived laboratory alternative is
   256u * 1024u. BHIe segment size stays at 512 KiB. */
#ifndef WCN_BHI_PREFIX_SIZE
#define WCN_BHI_PREFIX_SIZE (512u * 1024u)
#endif
#if WCN_BHI_PREFIX_SIZE != (512u * 1024u) && WCN_BHI_PREFIX_SIZE != (256u * 1024u)
#error Unsupported BHI prefix size
#endif
typedef struct {
    uint8_t *cpu;
    size_t capacity;
    uint64_t device_address;
} WcnMappedBuffer;

/* Prepare one full-image BHIe transfer in caller-owned buffers. Source,
   segment array, segment storage and vector storage must be disjoint.
   Each segment has a contiguous DMA mapping for its entire used length.
   Caller supplies mappings, synchronization and their complete lifetime. */
WcnResult WcnPrepareBhie(WcnSpan image, const WcnMappedBuffer *segments,
                         size_t count, uint8_t *vector, size_t vector_capacity);
#endif
