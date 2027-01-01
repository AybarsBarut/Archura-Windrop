// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "mtk_regs.h"

namespace mtk {

// The same reset sequence is used at bring-up, shutdown and RX recovery.
// Keep its register-window and I/O boundaries testable without opening a card.
template <class Registers>
bool reset_wfsys(Registers &regs) {
  if (regs.failed()) return false;
  regs.invalidate_remap();
  uint32_t value = regs.read(MT_WFSYS_SW_RST_B);
  if (regs.failed() || value == UINT32_MAX || value == 0xdeadfeedu) return false;
  regs.write(MT_WFSYS_SW_RST_B, value & ~WFSYS_SW_RST_B);
  if (regs.failed()) return false;
  regs.sleep_ms(50);
  // The subsystem reset can restore the hardware remap while its cached base
  // still names WFSYS. Re-select it before releasing reset and polling ROM.
  regs.invalidate_remap();
  value = regs.read(MT_WFSYS_SW_RST_B);
  if (regs.failed() || value == UINT32_MAX || value == 0xdeadfeedu) return false;
  regs.write(MT_WFSYS_SW_RST_B, value | WFSYS_SW_RST_B);
  if (regs.failed()) return false;
  regs.invalidate_remap();
  if (!regs.poll_reg(MT_WFSYS_SW_RST_B, WFSYS_SW_INIT_DONE, WFSYS_SW_INIT_DONE, 2000))
    return false;
  regs.sleep_ms(50);
  regs.invalidate_remap();
  return !regs.failed();
}

} // namespace mtk
