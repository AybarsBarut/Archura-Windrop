#ifndef WCN_BOOT_PROTOCOL_H
#define WCN_BOOT_PROTOCOL_H
#include <stdint.h>
typedef struct {
    uint64_t first_address, vector_address;
    uint32_t first_size, vector_size;
} WcnBootImage;
typedef enum { WcnBhi, WcnBhie } WcnBootBlock;
enum {
    WcnBhiExecEnv = 0x28, WcnBhiStatus = 0x2c, WcnBhiErrCode = 0x30,
    WcnBhiErrDbg1 = 0x34, WcnBhiErrDbg2 = 0x38, WcnBhiErrDbg3 = 0x3c,
    WcnBhieTxStatus = 0x44,
    /* M7-8, R3: written 0 after MHI RESET (qwz_mhi_reset_device) */
    WcnBhiIntVec = 0x20
};
enum { WcnMhiMessageCount = 3, WcnMhiSysErr = 1u << 2 };
enum { WcnEeSbl = 1, WcnEeAmss = 2 };
typedef struct {
    void *context;
    int (*read)(void *, WcnBootBlock, uint32_t, uint32_t *);
    int (*write)(void *, WcnBootBlock, uint32_t, uint32_t);
} WcnBootIo;
typedef enum {
    WcnBootIdle, WcnNeedPbl, WcnWaitBhi, WcnWaitSbl, WcnWaitBhie,
    WcnWaitMission, WcnBootComplete, WcnBootFailed
} WcnBootStage;
typedef enum {
    WcnProgress, WcnComplete, WcnBadInput, WcnIoFailed, WcnTransferError,
    WcnUnexpectedEnvironment, WcnTimedOut, WcnCancelled
} WcnBootResult;
typedef struct {
    WcnBootImage image;
    WcnBootStage stage, failure_stage;
    WcnBootResult result;
    uint32_t first_id, vector_id, last_status, last_ee, timeout_ms;
    uint32_t bhi_status, bhie_status, bhi_error[4];
    uint64_t stage_start;
} WcnBoot;

/* A single cold-start attempt; call Init only after a quiesced reset.
   IDs must be fresh nonzero 30-bit values. Serialize Tick with reset/removal.
   now_ms is monotonic. host_ready means MHI host contexts/rings are armed.
   No blocking or automatic retry. DMA ownership remains with the caller. */
WcnBootResult WcnBootInit(WcnBoot *, WcnBootImage, uint32_t, uint32_t, uint64_t, uint32_t);
WcnBootResult WcnBootTick(WcnBoot *, const WcnBootIo *, uint64_t now_ms,
                          int host_ready, int cancelled);
int WcnMhiMessageEnabled(uint32_t enabled, uint32_t message);
/* BHI-only transactions. Submit must have exclusive ownership of the doorbell. */
int WcnBhiD1Submit(const WcnBootIo *, uint64_t address, uint32_t size, uint32_t id);
WcnBootResult WcnBhiD1Observe(uint32_t bhi_status, uint32_t ee, uint32_t mhi_status,
                              int cancelled, int timed_out);
int WcnBhiD1ReleaseAllowed(WcnBootResult result);
/* Evaluate samples taken after an AMSS SoC reset pulse. */
WcnBootResult WcnSocResetObserve(uint32_t soc, uint32_t ctrl, uint32_t status,
                                 uint32_t ee, uint32_t context_registers,
                                 int cancelled, int timed_out);
/* Starting a BHIe transfer requires SBL and an active M0 host. */
int WcnBhieStart(const WcnBootIo *, uint64_t address, uint32_t size, uint32_t *id);
WcnBootResult WcnBhieObserve(uint32_t id, uint32_t tx_status, uint32_t ee,
                             uint32_t mhi_status, int timed_out,
                             int *acknowledged);
#endif
