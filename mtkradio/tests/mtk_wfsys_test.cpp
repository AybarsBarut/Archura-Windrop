// SPDX-License-Identifier: GPL-2.0-only
#include "mtk_wfsys_reset.h"
#include <cassert>
#include <cstdio>
#include <cstdint>
#include <initializer_list>

struct Registers {
  bool lose_on_assert = false;
  bool lose_on_release = false;
  bool io_error = false;
  unsigned fail_at_write = 0;
  bool ready = true;
  uint32_t cached_base = 0x1800;
  uint32_t hardware_base = 0x1800;
  uint32_t reset = 0x11;
  unsigned writes = 0;
  unsigned wrong_writes = 0;
  unsigned sleeps = 0;
  unsigned polls = 0;
  unsigned unreadable_at_read = 0;
  uint32_t unreadable_value = UINT32_MAX;
  unsigned reads = 0;
  unsigned invalid_writes = 0;

  bool failed() const { return io_error; }
  void invalidate_remap() { cached_base = UINT32_MAX; }
  void select_window() {
    if (cached_base != 0x1800) hardware_base = cached_base = 0x1800;
  }
  uint32_t read(uint32_t address) {
    assert(address == mtk::MT_WFSYS_SW_RST_B);
    select_window();
    if (++reads == unreadable_at_read) return unreadable_value;
    return reset;
  }
  void write(uint32_t address, uint32_t value) {
    assert(address == mtk::MT_WFSYS_SW_RST_B);
    assert(!io_error);
    select_window();
    if (++writes == fail_at_write) { io_error = true; return; }
    if (hardware_base != 0x1800) { ++wrong_writes; return; }
    const bool set = (value & mtk::WFSYS_SW_RST_B) != 0;
    if ((value & ~mtk::WFSYS_SW_RST_B) != (reset & ~mtk::WFSYS_SW_RST_B)) ++invalid_writes;
    reset = value;
    if (set ? lose_on_release : lose_on_assert) hardware_base = 0;
  }
  void clear(uint32_t address, uint32_t bits) { write(address, read(address) & ~bits); }
  void set(uint32_t address, uint32_t bits) { write(address, read(address) | bits); }
  void sleep_ms(unsigned ms) { assert(ms == 50); ++sleeps; }
  bool poll_reg(uint32_t address, uint32_t mask, uint32_t want, unsigned timeout) {
    assert(!io_error);
    assert(address == mtk::MT_WFSYS_SW_RST_B && mask == mtk::WFSYS_SW_INIT_DONE);
    assert(want == mask && timeout == 2000);
    ++polls;
    select_window();
    return hardware_base == 0x1800 && (reset & mtk::WFSYS_SW_RST_B) && ready;
  }
};

int main() {
  for (bool assert_loses_window : {false, true}) {
    for (bool release_loses_window : {false, true}) {
      Registers regs;
      regs.lose_on_assert = assert_loses_window;
      regs.lose_on_release = release_loses_window;
      assert(mtk::reset_wfsys(regs));
      assert(regs.wrong_writes == 0 && regs.writes == 2 && regs.polls == 1 && regs.sleeps == 2);
    }
  }
  Registers failed;
  failed.io_error = true;
  assert(!mtk::reset_wfsys(failed) && failed.writes == 0 && failed.sleeps == 0);
  for (unsigned write : {1u, 2u}) {
    Registers regs;
    regs.fail_at_write = write;
    assert(!mtk::reset_wfsys(regs) && regs.writes == write && regs.polls == 0);
    assert(regs.sleeps == write - 1);
  }
  Registers not_ready;
  not_ready.ready = false;
  assert(!mtk::reset_wfsys(not_ready) && not_ready.sleeps == 1);
  for (uint32_t value : {UINT32_MAX, 0xdeadfeedu}) {
    for (unsigned read : {1u, 2u}) {
      Registers regs;
      regs.unreadable_at_read = read;
      regs.unreadable_value = value;
      assert(!mtk::reset_wfsys(regs));
      assert(regs.writes == read - 1 && regs.invalid_writes == 0 && regs.polls == 0);
    }
  }
  std::puts("mtk_wfsys_test: lost reset windows, I/O failure and readiness timeout passed");
}
