#include "boot_protocol.h"
#include <string.h>

enum { ImgLo=0x08, ImgHi=0x0c, ImgSize=0x10, ImgDb=0x18,
       VecLo=0x2c, VecHi=0x30, VecSize=0x34, VecDb=0x3c };
enum { Pbl=0, Sbl=1, Mission=2, Complete=2, Failed=3 };
#define ID_MASK UINT32_C(0x3fffffff)

int WcnMhiMessageEnabled(uint32_t enabled, uint32_t message)
{
    return message < WcnMhiMessageCount && (enabled & (UINT32_C(1) << message)) != 0;
}

static WcnBootResult Fail(WcnBoot *s, WcnBootResult result)
{
    s->failure_stage = s->stage;
    s->stage = WcnBootFailed;
    s->result = result;
    return result;
}

WcnBootResult WcnBootInit(WcnBoot *s, WcnBootImage image, uint32_t first_id,
                          uint32_t vector_id, uint64_t now, uint32_t timeout)
{
    if (!s)
        return WcnBadInput;
    memset(s, 0, sizeof(*s));
    if (!timeout || !first_id || first_id > ID_MASK || !vector_id || vector_id > ID_MASK ||
        !image.first_size || image.first_size > 512u * 1024u ||
        !image.vector_size || image.vector_size % 16 ||
        image.first_address > UINT64_MAX - (image.first_size - 1) ||
        image.vector_address > UINT64_MAX - (image.vector_size - 1))
        return Fail(s, WcnBadInput);
    s->stage = WcnNeedPbl;
    s->image = image;
    s->first_id = first_id;
    s->vector_id = vector_id;
    s->timeout_ms = timeout;
    s->stage_start = now;
    return WcnProgress;
}

static int Read(const WcnBootIo *io, WcnBootBlock block, uint32_t reg, uint32_t *value)
{
    return io->read(io->context, block, reg, value) && *value != UINT32_MAX;
}

int WcnBhiD1Submit(const WcnBootIo *io, uint64_t address, uint32_t size, uint32_t id)
{
    uint32_t status;
    return size == 512u * 1024u && id != 0 && id <= ID_MASK &&
           address <= UINT64_MAX - (size - 1) &&
           io->write(io->context, WcnBhi, WcnBhiStatus, 0) &&
           Read(io, WcnBhi, WcnBhiStatus, &status) && status == 0 &&
           io->write(io->context, WcnBhi, ImgHi, (uint32_t)(address >> 32)) &&
           io->write(io->context, WcnBhi, ImgLo, (uint32_t)address) &&
           io->write(io->context, WcnBhi, ImgSize, size) &&
           io->write(io->context, WcnBhi, ImgDb, id);
}

WcnBootResult WcnBhiD1Observe(uint32_t bhi_status, uint32_t ee, uint32_t mhi_status,
                              int cancelled, int timed_out)
{
    if (cancelled) return WcnCancelled;
    if (mhi_status == UINT32_MAX || (mhi_status & WcnMhiSysErr) ||
        bhi_status == UINT32_MAX || ee == UINT32_MAX)
        return WcnIoFailed;
    if (timed_out) return WcnTimedOut;
    if (ee != Pbl && ee != Sbl) return WcnUnexpectedEnvironment;
    if ((bhi_status >> 30) == Failed) return WcnTransferError;
    if ((bhi_status >> 30) == Complete && ee == Sbl) return WcnComplete;
    return WcnProgress;
}

int WcnBhiD1ReleaseAllowed(WcnBootResult result)
{
    return result == WcnComplete || result == WcnTransferError;
}

WcnBootResult WcnSocResetObserve(uint32_t soc, uint32_t ctrl, uint32_t status,
                                 uint32_t ee, uint32_t context_registers,
                                 int cancelled, int timed_out)
{
    uint32_t state = status & 0xff00u;
    if (cancelled) return WcnCancelled;
    if (timed_out) return WcnTimedOut;
    if (soc == UINT32_MAX || ctrl == UINT32_MAX || status == UINT32_MAX ||
        ee == UINT32_MAX || (status & WcnMhiSysErr))
        return WcnIoFailed;
    if ((soc & 1u) == 0 && (ctrl & 0xff02u) == 0 && ee == Pbl &&
        (state == 0 || state == 0x100u) && context_registers == 0)
        return WcnComplete;
    return WcnProgress;
}

static int WriteBhie(const WcnBootIo *io, uint64_t address, uint32_t size, uint32_t db)
{
    return io->write(io->context, WcnBhie, VecHi, (uint32_t)(address >> 32)) &&
           io->write(io->context, WcnBhie, VecLo, (uint32_t)address) &&
           io->write(io->context, WcnBhie, VecSize, size) &&
           io->write(io->context, WcnBhie, VecDb, db);
}

int WcnBhieStart(const WcnBootIo *io, uint64_t address, uint32_t size, uint32_t *id)
{
    uint32_t db, status;
    if (!io || !io->read || !io->write || !id || !size || (size & 15u) ||
        (address & 15u) || address > UINT64_MAX - (size - 1) ||
        !Read(io, WcnBhie, VecDb, &db) || !Read(io, WcnBhie, WcnBhieTxStatus, &status))
        return 0;
    *id &= ID_MASK;
    while (!*id || *id == (db & ID_MASK) || *id == (status & ID_MASK))
        *id = (*id + 1) & ID_MASK;
    return WriteBhie(io, address, size, (db & ~ID_MASK) | *id);
}

WcnBootResult WcnBhieObserve(uint32_t id, uint32_t tx_status, uint32_t ee,
                             uint32_t mhi_status, int timed_out,
                             int *acknowledged)
{
    if (!id || id > ID_MASK || !acknowledged) return WcnBadInput;
    if (mhi_status == UINT32_MAX || (mhi_status & WcnMhiSysErr) ||
        (!*acknowledged && tx_status == UINT32_MAX) || ee == UINT32_MAX)
        return WcnIoFailed;
    if (ee != Sbl && ee != Mission) return WcnUnexpectedEnvironment;
    if (!*acknowledged && (tx_status & ID_MASK) == id) {
        if ((tx_status >> 30) == Failed) return WcnTransferError;
        if ((tx_status >> 30) == Complete) *acknowledged = 1;
    }
    if (timed_out) return WcnTimedOut;
    return *acknowledged && ee == Mission ? WcnComplete : WcnProgress;
}

static int Submit(const WcnBootIo *io, WcnBootBlock block, const WcnBoot *s)
{
    int first = block == WcnBhi;
    uint64_t addr = first ? s->image.first_address : s->image.vector_address;
    uint32_t db, bytes = first ? s->image.first_size : s->image.vector_size;
    if (first) {
        if (!io->write(io->context, block, WcnBhiStatus, 0))
            return 0;
        db = s->first_id;
    } else {
        if (!Read(io, block, VecDb, &db))
            return 0;
        return WriteBhie(io, addr, bytes, (db & ~ID_MASK) | s->vector_id);
    }
    return io->write(io->context, block, ImgHi, (uint32_t)(addr >> 32)) &&
           io->write(io->context, block, ImgLo, (uint32_t)addr) &&
           io->write(io->context, block, ImgSize, bytes) &&
           io->write(io->context, block, ImgDb, db);
}

WcnBootResult WcnBootTick(WcnBoot *s, const WcnBootIo *io, uint64_t now,
                          int host_ready, int cancelled)
{
    uint32_t value, status;
    int first;
    if (!s || s->stage == WcnBootIdle)
        return WcnBadInput;
    if (s->stage == WcnBootFailed || s->stage == WcnBootComplete)
        return s->result;
    if (cancelled)
        return Fail(s, WcnCancelled);
    if (!io || !io->read || !io->write || now < s->stage_start)
        return Fail(s, WcnBadInput);
    if (now - s->stage_start >= s->timeout_ms)
        return Fail(s, WcnTimedOut);

    s->bhi_status = UINT32_MAX;
    s->bhie_status = UINT32_MAX;
    if (!Read(io, WcnBhi, WcnBhiStatus, &s->bhi_status))
        s->bhi_status = UINT32_MAX;
    if (!Read(io, WcnBhie, WcnBhieTxStatus, &s->bhie_status))
        s->bhie_status = UINT32_MAX;
    switch (s->stage) {
    case WcnWaitBhi:
    case WcnWaitBhie:
        first = s->stage == WcnWaitBhi;
        value = first ? s->bhi_status : s->bhie_status;
        if (value == UINT32_MAX)
            return Fail(s, WcnIoFailed);
        s->last_status = value;
        status = value >> 30;
        if (!first && (value & ID_MASK) != s->vector_id)
            return WcnProgress; /* Completion belongs to another submission. */
        if (status == Failed) {
            if (Read(io, WcnBhi, WcnBhiExecEnv, &value) && (value == Pbl || value == Sbl)) {
                for (unsigned i = 0; i != 4; ++i) {
                    s->bhi_error[i] = UINT32_MAX;
                    if (!Read(io, WcnBhi, WcnBhiErrCode + 4 * i, &s->bhi_error[i]))
                        s->bhi_error[i] = UINT32_MAX;
                }
            }
            return Fail(s, WcnTransferError);
        }
        if (status != Complete)
            return WcnProgress;
        s->stage = first ? WcnWaitSbl : WcnWaitMission;
        break;
    case WcnNeedPbl:
    case WcnWaitSbl:
    case WcnWaitMission:
        if (!Read(io, WcnBhi, WcnBhiExecEnv, &value))
            return Fail(s, WcnIoFailed);
        s->last_ee = value;
        if (s->stage == WcnNeedPbl) {
            if (value != Pbl)
                return Fail(s, WcnUnexpectedEnvironment);
            if (!Submit(io, WcnBhi, s))
                return Fail(s, WcnIoFailed);
            s->stage = WcnWaitBhi;
        } else if (s->stage == WcnWaitSbl) {
            if (value == Pbl || (value == Sbl && !host_ready))
                return WcnProgress;
            if (value != Sbl)
                return Fail(s, WcnUnexpectedEnvironment);
            if (!Submit(io, WcnBhie, s))
                return Fail(s, WcnIoFailed);
            s->stage = WcnWaitBhie;
        } else {
            if (value == Sbl)
                return WcnProgress;
            if (value != Mission)
                return Fail(s, WcnUnexpectedEnvironment);
            s->stage = WcnBootComplete;
            s->result = WcnComplete;
        }
        break;
    default:
        return Fail(s, WcnBadInput);
    }
    s->stage_start = now;
    return s->result;
}
