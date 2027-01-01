// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "rtw89_fw.h"
#include "rtw89_proxy.h"
#include "rtw89_stage.h"

namespace rtw89 {

// The first late calibration runs with a freshly cleared RFK table. SCC
// retunes supply the new channel for both paths in the first table slot.
bool calibrate_initial(Rtw89Proxy& proxy, const FirmwareImage& image, uint8_t rfe,
                       const Channel& channel, const SendH2c& send, std::string& error);
// Send the channel-lock commands after the caller has paused TX and granted RFK.
bool run_channel_rfk_commands(Rtw89Proxy& proxy, const FirmwareImage& image, uint8_t cv,
                              uint8_t rfe, uint16_t aid, std::span<const uint8_t> efuse,
                              const Channel& channel, const SendH2c& send, std::string& error);
bool calibrate_channel(Rtw89Proxy& proxy, const FirmwareImage& image, uint8_t cv,
                       uint8_t rfe, uint16_t aid, std::span<const uint8_t> efuse, const Channel& channel,
                       bool band_changed, const SendH2c& send, std::string& error);

} // namespace rtw89
