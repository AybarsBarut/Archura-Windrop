#ifndef WCN7850_CORE_H
#define WCN7850_CORE_H
#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint16_t vendor, device, subvendor, subdevice;
    uint8_t pci_revision;
} WcnPciId;

typedef struct {
    const uint8_t *bytes;
    size_t size;
} WcnSpan;

typedef enum {
    WcnOk, WcnInvalid, WcnWrongDevice, WcnMissing, WcnAmbiguous
} WcnResult;

WcnResult WcnIdentifyPci(WcnSpan config, WcnPciId *id);
/* Output aliases the immutable firmware buffer for its lifetime.
   Supply the exact board name, excluding its terminating NUL. */
WcnResult WcnSelectBoard(WcnSpan firmware, WcnSpan name, WcnSpan *board);
#endif
