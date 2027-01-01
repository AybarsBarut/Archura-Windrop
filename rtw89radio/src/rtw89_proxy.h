// SPDX-License-Identifier: GPL-2.0-only
/* Thin Realtek RTL8922AE (10EC:8922) adapter over radiocommon's canonical RegProxy. */
#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <winioctl.h>

#include "regproxy_ioctl.h"
#include "proxy.h"

class Rtw89Proxy : public RegProxy {
public:
  bool open(std::string &error) { return RegProxy::open(error, 0x10ECu, 0x8922u); }
  bool batch(std::span<REGPROXY_OP> ops) { return RegProxy::batch_raw(ops); }
  bool set_close_ops(std::span<const REGPROXY_OP> ops) { return RegProxy::set_close_ops_raw(ops); }
};
