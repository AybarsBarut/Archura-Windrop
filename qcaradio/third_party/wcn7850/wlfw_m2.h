#ifndef WCN_WLFW_M2_H
#define WCN_WLFW_M2_H
#include "qrtr_m1.h"
#include "ce_m3a.h"

enum {
    WlfwWlanMode = 0x22, WlfwWlanCfg = 0x23, WlfwWlanIni = 0x2f,
    WlfwRegister = 0x20, WlfwFwReady = 0x21, WlfwTargetCap = 0x24, WlfwBdf = 0x25, WlfwHostCap = 0x34,
    WlfwRequestMemory = 0x35, WlfwRespondMemory = 0x36, WlfwMemoryReady = 0x37,
    WlfwFwInitDone = 0x38, WlfwM3 = 0x3c, WlfwMaxSegments = 52, WlfwBdfChunk = 6144,
    WlfwMaxBody = WlfwBdfChunk + 40, WlfwBoardFile = 1, WlfwRegDb = 4,
    WlfwMemoryBudget = 64 * 1024 * 1024, WlfwDefaultBoard = 0xff,
    /* qwz ath12k_firmware_mode NORMAL (mission) and OFF -- checked by tools\wcn-constants.ps1 */
    WlfwModeNormal = 0, WlfwModeOff = 4
};
typedef struct { uint32_t size, type; uint64_t address; } WcnWlfwMemory;
typedef struct { uint8_t type; uint16_t txn, id; const uint8_t *body; size_t length; } WcnWlfwMessage;

int WcnWlfwDecode(const WcnQrtrPacket *, WcnWlfwEndpoint, WcnWlfwMessage *);
int WcnWlfwResult(const WcnWlfwMessage *, uint16_t *result, uint16_t *error);
/* Returns 1 for a reported board, 0 for the default, or -1 for malformed data. */
int WcnWlfwBoardId(const WcnWlfwMessage *, uint32_t *board);
int WcnWlfwCmem(const WcnWlfwMessage *, uint32_t *base, uint32_t *bytes);
void WcnWlfwFirmwareId(const WcnWlfwMessage *, uint32_t *version, char build[129]);
int WcnWlfwMemoryRequest(const WcnWlfwMessage *, WcnWlfwMemory *, unsigned *count);
size_t WcnWlfwRegisterBody(uint8_t *);
size_t WcnWlfwHostBody(uint8_t *);
size_t WcnWlfwMemoryBody(uint8_t *, const WcnWlfwMemory *, unsigned count);
size_t WcnWlfwBdfBody(uint8_t *, const uint8_t *, uint32_t remaining, uint32_t segment,
                      uint32_t board, uint8_t type, uint32_t *sent);
size_t WcnWlfwM3Body(uint8_t *, uint64_t address, uint32_t length);
size_t WcnWlfwWlanBody(uint8_t *, uint16_t message, const WcnCeLayout *);
/* WLAN_MODE request body: mode (TLV 1, 4 bytes), hw_debug 0 (TLV 0x10), as qwz_qmi_wlanfw_mode_send */
size_t WcnWlfwModeBody(uint8_t *, uint32_t mode);
#endif
