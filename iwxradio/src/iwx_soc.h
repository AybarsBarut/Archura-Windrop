#pragma once

#include "iwxreg.h"

constexpr uint32_t iwx_soc_ltr_flags(uint32_t delay, bool ax201_sof_hr2, uint8_t version) {
  return ((ax201_sof_hr2 && version == 2) ? delay << 2 : delay) & IWX_SOC_FLAGS_LTR_APPLY_DELAY_MASK;
}
