// SPDX-License-Identifier: GPL-2.0-only
#include "aic8800dc_device.h"
#include "aic8800dc_tables.h"

#include <chrono>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iostream>
#include <sstream>

namespace {

bool read_file_bytes(const std::string &path, std::vector<uint8_t> &out, std::string &err) {
  std::ifstream ifs(path, std::ios::binary);
  if (!ifs) {
    err = "Cannot open firmware file: " + path;
    return false;
  }
  ifs.seekg(0, std::ios::end);
  const std::streamoff sz = ifs.tellg();
  if (sz <= 0) {
    err = "Empty or unreadable firmware file: " + path;
    return false;
  }
  ifs.seekg(0, std::ios::beg);
  out.resize(static_cast<size_t>(sz));
  if (!ifs.read(reinterpret_cast<char *>(out.data()), sz)) {
    err = "Failed reading firmware file: " + path;
    return false;
  }
  return true;
}

std::string join_path(const std::string &dir, const std::string &name) {
  if (dir.empty()) return name;
  const char last = dir.back();
  if (last == '\\' || last == '/') return dir + name;
  return dir + "\\" + name;
}

} // namespace

Aic8800DcDevice::~Aic8800DcDevice() { close(); }

void Aic8800DcDevice::set_rx_callback(MonitorRxCallback cb) {
  std::lock_guard<std::mutex> lk(rx_cb_mtx_);
  rx_cb_ = std::move(cb);
}

void Aic8800DcDevice::set_error_callback(DeviceErrorCallback cb) {
  {
    std::lock_guard<std::mutex> lk(rx_cb_mtx_);
    err_cb_ = cb;
  }
  if (cb && transport_failed_.load()) {
    std::string msg;
    {
      std::lock_guard<std::mutex> lk(cfm_mtx_);
      msg = transport_error_.empty() ? "USB RX transport failed" : transport_error_;
    }
    cb(msg);
  }
}

void Aic8800DcDevice::on_usb_error(uint8_t /*ep*/, uint32_t /*win32_err*/, const std::string &msg) {
  transport_failed_.store(true);
  {
    std::lock_guard<std::mutex> lk(cfm_mtx_);
    if (transport_error_.empty()) transport_error_ = msg;
  }
  cfm_cv_.notify_all();
  {
    std::lock_guard<std::mutex> lk(tx_cfm_mtx_);
  }
  tx_cfm_cv_.notify_all();

  DeviceErrorCallback cb_copy;
  {
    std::lock_guard<std::mutex> lk(rx_cb_mtx_);
    cb_copy = err_cb_;
  }
  if (cb_copy) cb_copy(msg);
}

void Aic8800DcDevice::on_usb_rx(const uint8_t *buf, size_t len, uint8_t ep) {
  rx_usb_pkts_.fetch_add(1u, std::memory_order_relaxed);
  const rwnx::ParsedUsbRx pkt = rwnx::parse_usb_rx_packet(buf, len);
  switch (pkt.kind) {
    case rwnx::UsbRxKind::Data: {
      rx_data_pkts_.fetch_add(1u, std::memory_order_relaxed);
      MonitorRxCallback cb_copy;
      {
        std::lock_guard<std::mutex> lk(rx_cb_mtx_);
        cb_copy = rx_cb_;
      }
      if (cb_copy) cb_copy(pkt.data);
      break;
    }
    case rwnx::UsbRxKind::CmdRsp: {
      if (opts_.verbose) {
        std::printf("  [E2A ep=0x%02x] id=0x%04x len=%u pat=0x%08x\n",
                    ep, pkt.cmd_rsp.id, pkt.cmd_rsp.param_len, pkt.cmd_rsp.pattern);
      }
      std::lock_guard<std::mutex> lk(cfm_mtx_);
      if (waiting_cfm_ && pkt.cmd_rsp.id == expected_cfm_id_) {
        cfm_payload_.assign(pkt.cmd_rsp.param, pkt.cmd_rsp.param + pkt.cmd_rsp.param_len);
        got_cfm_ = true;
        waiting_cfm_ = false;
        cfm_cv_.notify_one();
      }
      break;
    }
    case rwnx::UsbRxKind::DataCfm: {
      tx_cfm_pkts_.fetch_add(1u, std::memory_order_relaxed);
      if (opts_.verbose) {
        std::printf("  [TX_CFM ep=0x%02x] idx=%u status=0x%08x (done=%d retry=%d sw_retry=%d ack=%d)\n",
                    ep, pkt.data_cfm.used_idx, pkt.data_cfm.status,
                    pkt.data_cfm.tx_done() ? 1 : 0,
                    pkt.data_cfm.retry_required() ? 1 : 0,
                    pkt.data_cfm.sw_retry_required() ? 1 : 0,
                    pkt.data_cfm.acknowledged() ? 1 : 0);
      }
      {
        std::lock_guard<std::mutex> lk(tx_cfm_mtx_);
        if (tx_cfm_queue_.size() >= 256u) tx_cfm_queue_.pop_front();
        tx_cfm_queue_.push_back(pkt.data_cfm);
      }
      tx_cfm_cv_.notify_all();
      break;
    }
    case rwnx::UsbRxKind::FwPrint: {
      if (opts_.verbose && !pkt.fw_print.empty()) {
        std::printf("  [FW] %s", pkt.fw_print.c_str());
        if (pkt.fw_print.back() != '\n') std::printf("\n");
      }
      break;
    }
    case rwnx::UsbRxKind::Invalid:
      if (opts_.verbose) {
        std::printf("  [RX ep=0x%02x] invalid/short packet len=%zu\n", ep, len);
      }
      break;
  }
}

bool Aic8800DcDevice::send_cmd_wait_cfm(uint16_t req_id, uint16_t dest_id,
                                        const uint8_t *param, uint16_t param_len,
                                        uint16_t expect_cfm_id,
                                        std::vector<uint8_t> *out_cfm_param,
                                        uint32_t timeout_ms, std::string &err) {
  std::lock_guard<std::mutex> op_lk(cmd_op_mtx_);
  auto wire = rwnx::build_usb_cmd_packet(req_id, dest_id, rwnx::kDrvTaskId, param, param_len);
  if (wire.empty()) {
    err = "USB command payload exceeds 12-bit framing limit";
    return false;
  }

  {
    std::lock_guard<std::mutex> lk(cfm_mtx_);
    if (transport_failed_.load()) {
      err = transport_error_.empty() ? "USB RX transport failed" : transport_error_;
      return false;
    }
    waiting_cfm_ = true;
    expected_cfm_id_ = expect_cfm_id;
    got_cfm_ = false;
    cfm_payload_.clear();
  }

  if (opts_.verbose) {
    std::printf("  [A2E] id=0x%04x dest=%u param_len=%u wire=%zu\n",
                req_id, dest_id, param_len, wire.size());
  }

  if (!usb_.write_msg(wire.data(), wire.size(), timeout_ms, err)) {
    std::lock_guard<std::mutex> lk(cfm_mtx_);
    waiting_cfm_ = false;
    return false;
  }

  std::unique_lock<std::mutex> lk(cfm_mtx_);
  const bool woke = cfm_cv_.wait_for(lk, std::chrono::milliseconds(timeout_ms),
                                     [this]() { return got_cfm_ || transport_failed_.load(); });
  if (!woke || !got_cfm_) {
    waiting_cfm_ = false;
    if (transport_failed_.load()) {
      err = transport_error_.empty() ? "USB RX transport failed" : transport_error_;
      return false;
    }
    char buf[128];
    std::snprintf(buf, sizeof(buf),
                  "Command 0x%04x timed out waiting for CFM 0x%04x (%u ms)",
                  req_id, expect_cfm_id, timeout_ms);
    err = buf;
    return false;
  }
  if (out_cfm_param) {
    *out_cfm_param = std::move(cfm_payload_);
  }
  return true;
}

bool Aic8800DcDevice::dbg_mem_read(uint32_t addr, uint32_t &val, std::string &err) {
  uint8_t p[4] = {};
  rwnx::put_u32(p, addr);
  std::vector<uint8_t> cfm;
  if (!send_cmd_wait_cfm(rwnx::kDbgMemReadReq, rwnx::kTaskDbg, p, 4,
                         rwnx::kDbgMemReadCfm, &cfm, 4000, err)) {
    return false;
  }
  if (cfm.size() < 8u) {
    err = "DBG_MEM_READ_CFM too short (" + std::to_string(cfm.size()) + " bytes)";
    return false;
  }
  val = rwnx::get_u32(&cfm[4]);
  return true;
}

bool Aic8800DcDevice::dbg_mem_write(uint32_t addr, uint32_t val, std::string &err) {
  uint8_t p[8] = {};
  rwnx::put_u32(&p[0], addr);
  rwnx::put_u32(&p[4], val);
  return send_cmd_wait_cfm(rwnx::kDbgMemWriteReq, rwnx::kTaskDbg, p, 8,
                           rwnx::kDbgMemWriteCfm, nullptr, 4000, err);
}

bool Aic8800DcDevice::dbg_mem_mask_write(uint32_t addr, uint32_t mask, uint32_t val,
                                         std::string &err) {
  uint8_t p[12] = {};
  rwnx::put_u32(&p[0], addr);
  rwnx::put_u32(&p[4], mask);
  rwnx::put_u32(&p[8], val);
  return send_cmd_wait_cfm(rwnx::kDbgMemMaskWriteReq, rwnx::kTaskDbg, p, 12,
                           rwnx::kDbgMemMaskWriteCfm, nullptr, 4000, err);
}

bool Aic8800DcDevice::dbg_mem_block_write(uint32_t addr, const uint8_t *data, uint32_t len,
                                          std::string &err) {
  if (len > 512u) {
    err = "dbg_mem_block_write len > 512";
    return false;
  }
  // Exact struct dbg_mem_block_write_req size: 4 + 4 + 512 = 520 bytes
  std::vector<uint8_t> p(520u, 0u);
  rwnx::put_u32(&p[0], addr);
  rwnx::put_u32(&p[4], len);
  if (data && len > 0) std::memcpy(&p[8], data, len);
  return send_cmd_wait_cfm(rwnx::kDbgMemBlockWriteReq, rwnx::kTaskDbg, p.data(),
                           static_cast<uint16_t>(p.size()),
                           rwnx::kDbgMemBlockWriteCfm, nullptr, 4000, err);
}

bool Aic8800DcDevice::dbg_start_app(uint32_t boot_addr, uint32_t boot_type, std::string &err) {
  uint8_t p[8] = {};
  rwnx::put_u32(&p[0], boot_addr);
  rwnx::put_u32(&p[4], boot_type);
  return send_cmd_wait_cfm(rwnx::kDbgStartAppReq, rwnx::kTaskDbg, p, 8,
                           rwnx::kDbgStartAppCfm, nullptr, 6000, err);
}

bool Aic8800DcDevice::upload_bin_file(uint32_t target_addr, const std::string &filename,
                                      std::string &err) {
  std::vector<uint8_t> blob;
  const std::string full = join_path(opts_.fw_dir, filename);
  if (!read_file_bytes(full, blob, err)) return false;

  std::printf("  uploading %s (%zu bytes) -> 0x%08x\n", filename.c_str(), blob.size(), target_addr);
  for (size_t off = 0; off < blob.size(); off += 512u) {
    const uint32_t chunk = static_cast<uint32_t>(
        (blob.size() - off > 512u) ? 512u : (blob.size() - off));
    if (!dbg_mem_block_write(target_addr + static_cast<uint32_t>(off),
                             blob.data() + off, chunk, err)) {
      err = "upload " + filename + " failed at offset " + std::to_string(off) + ": " + err;
      return false;
    }
  }
  return true;
}

bool Aic8800DcDevice::stage_usb_and_sys_config(std::string &err) {
  std::printf("[2/8] USB & system config (chip_id / chip_sub_id / PMU / BBPLL)...\n");

  // aicwf_usb_config (rwnx_main.c:8374-8398)
  uint32_t usb_reg = 0;
  if (!dbg_mem_read(0x40200024u, usb_reg, err)) return false;
  std::printf("  [0x40200024] = 0x%08x\n", usb_reg);
  if ((usb_reg & 0xFFFFu) == 0x0119u) {
    for (const auto &row : aic8800dc_tables::usbcfg_tbl) {
      if (!dbg_mem_write(row[0], row[1], err)) return false;
    }
    std::printf("  applied usbcfg_tbl (0x0119 -> 0x011d)\n");
  }

  // system_config_8800dc (aicwf_compat_8800dc.c:3594-3701)
  uint32_t reg_sys = 0;
  if (!dbg_mem_read(0x40500000u, reg_sys, err)) return false;
  info_.chip_id = static_cast<uint8_t>((reg_sys >> 16) & 0xFFu);
  if (info_.chip_id != 0x07) {
    err = "Unsupported AIC chip revision";
    return false;
  }
  info_.is_chip_h = (info_.chip_id & rwnx::kChipIdHMask) == rwnx::kChipIdHMask;
  info_.chip_mcu_id = (((reg_sys >> 25) & 0x01u) == 0x00u) ? 1u : 0u;

  if (info_.chip_mcu_id) {
    uint32_t cache_reg = 0;
    if (!dbg_mem_read(0x40100020u, cache_reg, err)) return false;
    if (!dbg_mem_write(0x40100020u, cache_reg | 0x01u, err)) return false;
  }

  uint32_t reg_sub = 0;
  if (!dbg_mem_read(0x00000020u, reg_sub, err)) return false;
  info_.chip_sub_id = static_cast<uint8_t>(reg_sub & 0xFFu);

  std::printf("  [0x40500000]=0x%08x -> chip_id=0x%02x (H=%d), chip_mcu_id=%u, chip_sub_id=%u\n",
              reg_sys, info_.chip_id, info_.is_chip_h ? 1 : 0, info_.chip_mcu_id, info_.chip_sub_id);

  if (info_.chip_sub_id != 1) {
    err = "Unsupported AIC sub-revision";
    return false;
  }
  // set_bbpll_config (aicwf_compat_8800dc.c:3554-3590)
  uint32_t xtal_reg = 0;
  if (!dbg_mem_read(0x40500148u, xtal_reg, err)) return false;
  if ((xtal_reg & 0x01u) != 0u) {
    uint32_t bbpll = 0;
    if (!dbg_mem_read(0x40505010u, bbpll, err)) return false;
    if ((bbpll >> 29) != 3u) {
      bbpll |= (1u << 29) | (1u << 30);
      bbpll &= ~(1u << 31);
      if (!dbg_mem_write(0x40505010u, bbpll, err)) return false;
    }
  }

  uint32_t reg_10 = 0;
  if (!dbg_mem_read(0x40500010u, reg_10, err)) return false;
  std::printf("  [0x40500010] = 0x%08x\n", reg_10);

  for (const auto &row : aic8800dc_tables::syscfg_tbl_8800dc) {
    if (!dbg_mem_write(row[0], row[1], err)) return false;
  }

  const uint32_t (*msk_tbl)[3] = info_.is_chip_h
                                     ? aic8800dc_tables::syscfg_tbl_masked_8800dc_h
                                     : aic8800dc_tables::syscfg_tbl_masked_8800dc;
  for (size_t i = 0; msk_tbl[i][0] != 0u; ++i) {
    uint32_t addr = msk_tbl[i][0];
    uint32_t mask = msk_tbl[i][1];
    uint32_t val = msk_tbl[i][2];
    if (addr == 0x70001000u && info_.chip_mcu_id == 0u) {
      mask |= (1u << 8) | (1u << 15);
      val |= (1u << 8) | (1u << 15);
    }
    if (!dbg_mem_mask_write(addr, mask, val, err)) return false;
  }

  if (info_.chip_sub_id == 0u) {
    for (const auto &row : aic8800dc_tables::syscfg_tbl_masked_8800dc_u01) {
      if (!dbg_mem_mask_write(row[0], row[1], row[2], err)) return false;
    }
  }
  return true;
}

bool Aic8800DcDevice::stage_patch_load_and_config(std::string &err) {
  std::printf("[3/8] Loading ROM FMAC patch, LDPC/AGC/TXGAIN RAM, and patch table...\n");

  const char *patch_bin = nullptr;
  const char *patch_tbl_bin = nullptr;
  if (info_.chip_sub_id == 0u) {
    patch_bin = "fmacfw_patch_8800dc.bin";
  } else if (info_.chip_sub_id == 1u) {
    patch_bin = "fmacfw_patch_8800dc_u02.bin";
    patch_tbl_bin = "fmacfw_patch_tbl_8800dc_u02.bin";
  } else if (info_.chip_sub_id == 2u) {
    patch_bin = "fmacfw_patch_8800dc_h_u02.bin";
    patch_tbl_bin = "fmacfw_patch_tbl_8800dc_h_u02.bin";
  } else {
    err = "Unsupported chip_sub_id=" + std::to_string(info_.chip_sub_id);
    return false;
  }

  if (!upload_bin_file(rwnx::kRomFmacPatchAddr, patch_bin, err)) return false;

  // Read pointer table at cfg_base = 0x10164 (aicwf_compat_8800dc.c:2696-2863)
  uint32_t wifisetting_addr = 0, jump_tbl_addr = 0, ldpc_addr = 0, agc_addr = 0, txgain_addr = 0;
  if (!dbg_mem_read(rwnx::kCfgBaseAddr + 0x00u, wifisetting_addr, err)) return false;
  if (info_.chip_sub_id == 0u) {
    if (!dbg_mem_read(rwnx::kCfgBaseAddr + 0x04u, jump_tbl_addr, err)) return false;
  }
  if (!dbg_mem_read(rwnx::kCfgBaseAddr + 0x08u, ldpc_addr, err)) return false;
  if (!dbg_mem_read(rwnx::kCfgBaseAddr + 0x0Cu, agc_addr, err)) return false;
  if (!dbg_mem_read(rwnx::kCfgBaseAddr + 0x10u, txgain_addr, err)) return false;

  std::printf("  cfg ptrs: wifiset=0x%08x ldpc=0x%08x agc=0x%08x txgain=0x%08x\n",
              wifisetting_addr, ldpc_addr, agc_addr, txgain_addr);

  for (const auto &row : aic8800dc_tables::patch_tbl_wifisetting) {
    if (!dbg_mem_write(wifisetting_addr + row[0], row[1], err)) return false;
  }

  auto write_u32_array = [&](uint32_t dst_addr, const uint32_t *arr, size_t byte_len) -> bool {
    const auto *raw = reinterpret_cast<const uint8_t *>(arr);
    for (size_t off = 0; off < byte_len; off += 512u) {
      const uint32_t chunk = static_cast<uint32_t>(
          (byte_len - off > 512u) ? 512u : (byte_len - off));
      if (!dbg_mem_block_write(dst_addr + static_cast<uint32_t>(off), raw + off, chunk, err)) {
        return false;
      }
    }
    return true;
  };

  if (!write_u32_array(ldpc_addr, aic8800dc_tables::ldpc_cfg_ram,
                       sizeof(aic8800dc_tables::ldpc_cfg_ram))) {
    return false;
  }
  if (!write_u32_array(agc_addr, aic8800dc_tables::agc_cfg_ram,
                       sizeof(aic8800dc_tables::agc_cfg_ram))) {
    return false;
  }
  if (info_.is_chip_h) {
    if (!write_u32_array(txgain_addr, aic8800dc_tables::txgain_map_h,
                         sizeof(aic8800dc_tables::txgain_map_h))) {
      return false;
    }
  } else {
    if (!write_u32_array(txgain_addr, aic8800dc_tables::txgain_map,
                         sizeof(aic8800dc_tables::txgain_map))) {
      return false;
    }
  }

  if (info_.chip_sub_id == 0u) {
    for (const auto &row : aic8800dc_tables::jump_tbl) {
      if (!dbg_mem_write(jump_tbl_addr + row[0] * 4u, row[1], err)) return false;
    }
    for (const auto &row : aic8800dc_tables::patch_tbl_func) {
      if (!dbg_mem_write(row[0], row[1], err)) return false;
    }
  } else if (patch_tbl_bin) {
    // aicwf_patch_table_load (aicwf_compat_8800dc.c:2572-2629)
    std::vector<uint8_t> tbl;
    if (!read_file_bytes(join_path(opts_.fw_dir, patch_tbl_bin), tbl, err)) return false;
    if (tbl.size() < 128u || (tbl.size() % 4u) != 0u) {
      err = std::string("Invalid patch table size for ") + patch_tbl_bin;
      return false;
    }
    const uint32_t desc_base = rwnx::get_u32(&tbl[0]);
    if (!dbg_mem_block_write(desc_base, tbl.data(), 128u, err)) return false;
    char desc_str[125] = {};
    std::memcpy(desc_str, &tbl[4], 124u);
    std::printf("  patch_tbl %s (desc_base=0x%08x): %s\n", patch_tbl_bin, desc_base, desc_str);
    for (size_t off = 128u; off + 8u <= tbl.size(); off += 8u) {
      const uint32_t a = rwnx::get_u32(&tbl[off]);
      const uint32_t v = rwnx::get_u32(&tbl[off + 4u]);
      if (!dbg_mem_write(a, v, err)) return false;
    }
  }

  return true;
}

bool Aic8800DcDevice::stage_dpd_calib(std::string &err) {
  std::printf("[4/8] Checking / running DPD calibration...\n");
  if (info_.chip_sub_id == 0u || opts_.skip_dpd) {
    std::printf("  skipped (chip_sub_id=%u, skip_dpd=%d)\n",
                info_.chip_sub_id, opts_.skip_dpd ? 1 : 0);
    return true;
  }

  // aicwf_misc_ram_valid_check_8800dc (aicwf_compat_8800dc.c:3030-3096)
  uint32_t misc_ram_addr = 0;
  if (!dbg_mem_read(rwnx::kCfgBaseAddr + 0x14u, misc_ram_addr, err)) return false;
  uint32_t bm[4] = {};
  for (uint32_t i = 0; i < 4u; ++i) {
    if (!dbg_mem_read(misc_ram_addr + i * 4u, bm[i], err)) return false;
  }
  const bool valid = (bm[0] == 0u) && ((bm[1] & 0xFFF00000u) == 0x80000000u) &&
                     (bm[2] == 0u) && ((bm[3] & 0xFFFFFF00u) == 0x00000000u);
  std::printf("  misc_ram=0x%08x bit_mask={%08x,%08x,%08x,%08x} valid=%d\n",
              misc_ram_addr, bm[0], bm[1], bm[2], bm[3], valid ? 1 : 0);
  if (valid) {
    std::printf("  misc_ram already calibrated -> skipping calib upload\n");
    return true;
  }

  const char *calib_bin = (info_.chip_sub_id == 2u)
                              ? "fmacfw_calib_8800dc_h_u02.bin"
                              : "fmacfw_calib_8800dc_u02.bin";
  if (!upload_bin_file(rwnx::kRomFmacCalibAddr, calib_bin, err)) return false;
  std::printf("  executing DPD calibration at 0x%08x...\n", rwnx::kCalibEntryAddr);
  if (!dbg_start_app(rwnx::kCalibEntryAddr, rwnx::kHostStartAppFncall, err)) return false;
  std::printf("  DPD calibration complete\n");
  return true;
}

bool Aic8800DcDevice::stage_boot_and_rf(std::string &err) {
  std::printf("[5/8] Booting ROM FMAC stack & querying version...\n");

  if (opts_.skip_boot) {
    // Warm-state mode: read & validate chip IDs non-destructively and query FW version only;
    // do not re-download patch/DPD or re-issue DBG_START_APP / RF calibration.
    uint32_t reg_sys = 0, reg_sub = 0;
    if (!dbg_mem_read(0x40500000u, reg_sys, err)) return false;
    info_.chip_id = static_cast<uint8_t>((reg_sys >> 16) & 0xFFu);
    if (info_.chip_id != 0x07u) {
      err = "Unsupported AIC chip revision";
      return false;
    }
    info_.is_chip_h = (info_.chip_id & rwnx::kChipIdHMask) == rwnx::kChipIdHMask;
    info_.chip_mcu_id = (((reg_sys >> 25) & 0x01u) == 0x00u) ? 1u : 0u;

    if (!dbg_mem_read(0x00000020u, reg_sub, err)) return false;
    info_.chip_sub_id = static_cast<uint8_t>(reg_sub & 0xFFu);
    if (info_.chip_sub_id != 1u) {
      err = "Unsupported AIC sub-revision";
      return false;
    }
    std::printf("  (--skip-boot) chip_id=0x%02x (H=%d) sub_id=%u; skipping patch/DPD/RF init\n",
                info_.chip_id, info_.is_chip_h ? 1 : 0, info_.chip_sub_id);

    uint8_t p[1] = {0u};
    std::vector<uint8_t> cfm;
    if (!send_cmd_wait_cfm(rwnx::kMmGetFwVersionReq, rwnx::kTaskMm, p, 1,
                           rwnx::kMmGetFwVersionCfm, &cfm, 4000, err)) {
      return false;
    }
    if (cfm.size() >= 2u) {
      size_t n = cfm[0];
      if (n > cfm.size() - 1u) n = cfm.size() - 1u;
      while (n > 0 && cfm[n] == 0) --n;
      info_.fw_version.assign(reinterpret_cast<const char *>(&cfm[1]), n);
    }
    std::printf("  FW version: %s\n", info_.fw_version.c_str());
    return true;
  }

  if (info_.chip_sub_id < 2u) {
    const auto &w = aic8800dc_tables::wdt_tbl_masked[0];
    if (!dbg_mem_mask_write(w[0], w[1], w[2], err)) return false;
  }
  uint32_t lmac_word = 0;
  if (!dbg_mem_read(rwnx::kRamLmacFwAddr, lmac_word, err)) return false;
  std::printf("  [0x%08x] = 0x%08x -> DBG_START_APP(DUMMY)\n", rwnx::kRamLmacFwAddr, lmac_word);
  if (!dbg_start_app(rwnx::kRamLmacFwAddr, rwnx::kHostStartAppDummy, err)) return false;

  // MM_SET_STACK_START_REQ (rwnx_main.c:8695)
  {
    uint8_t p[4] = {1u, 0u, 0u, 0u};
    std::vector<uint8_t> cfm;
    if (!send_cmd_wait_cfm(rwnx::kMmSetStackStartReq, rwnx::kTaskMm, p, 4,
                           rwnx::kMmSetStackStartCfm, &cfm, 5000, err)) {
      return false;
    }
    stack_started_ = true;
    if (cfm.size() >= 2u) {
      info_.is_5g_support = cfm[0];
      info_.vendor_info = cfm[1];
    }
    std::printf("  MM_SET_STACK_START_CFM: is_5g_support=%u, vendor_info=0x%02x\n",
                info_.is_5g_support, info_.vendor_info);
  }

  // MM_GET_FW_VERSION_REQ
  {
    uint8_t p[1] = {0u};
    std::vector<uint8_t> cfm;
    if (!send_cmd_wait_cfm(rwnx::kMmGetFwVersionReq, rwnx::kTaskMm, p, 1,
                           rwnx::kMmGetFwVersionCfm, &cfm, 4000, err)) {
      return false;
    }
    if (cfm.size() >= 2u) {
      size_t n = cfm[0];
      if (n > cfm.size() - 1u) n = cfm.size() - 1u;
      while (n > 0 && cfm[n] == 0) --n;
      info_.fw_version.assign(reinterpret_cast<const char *>(&cfm[1]), n);
    }
    std::printf("  FW version: %s\n", info_.fw_version.c_str());
  }

  // [6/8] RF configuration (aicwf_set_rf_config_8800dc)
  std::printf("[6/8] Configuring 2.4 GHz TX power, TX/RX gain tables & RF calibration...\n");
  {
    // MM_SET_TXPWR_IDX_LVL_REQ (95 bytes union, txpwr_lvl_conf_v2_t from aic_userconfig_8800dw.txt)
    std::vector<uint8_t> p(95u, 0u);
    if (info_.chip_sub_id == 0u) {
      // Legacy txpwr_lvl_conf_t (10 bytes)
      p[0] = 1;  // enable
      p[1] = 20; // dsss
      p[2] = 18; // ofdmlowrate_2g4
      p[3] = 16; // ofdm64qam_2g4
      p[4] = 16; // ofdm256qam_2g4
      p[5] = 15; // ofdm1024qam_2g4
      p[6] = 13; p[7] = 13; p[8] = 13; p[9] = 13;
    } else {
      // txpwr_lvl_conf_v2_t (35 bytes)
      const int8_t lvl_bg[12] = {20, 20, 20, 20, 20, 20, 20, 20, 18, 18, 16, 16};
      const int8_t lvl_n[10] = {20, 20, 20, 20, 18, 18, 16, 16, 16, 16};
      const int8_t lvl_ax[12] = {20, 20, 20, 20, 18, 18, 16, 16, 16, 16, 15, 15};
      p[0] = 1;
      std::memcpy(&p[1], lvl_bg, 12);
      std::memcpy(&p[13], lvl_n, 10);
      std::memcpy(&p[23], lvl_ax, 12);
    }
    if (!send_cmd_wait_cfm(rwnx::kMmSetTxpwrIdxLvlReq, rwnx::kTaskMm, p.data(),
                           static_cast<uint16_t>(p.size()),
                           rwnx::kMmSetTxpwrIdxLvlCfm, nullptr, 4000, err)) {
      return false;
    }
  }

  auto send_rf_tbl = [&](uint8_t ofst, uint8_t sel, const uint32_t *tbl, size_t bytes) -> bool {
    std::vector<uint8_t> p(4u + 256u, 0u);
    p[0] = sel;
    p[1] = ofst;
    p[2] = 16u;
    p[3] = 0u;
    std::memcpy(&p[4], tbl, bytes);
    return send_cmd_wait_cfm(rwnx::kMmSetRfConfigReq, rwnx::kTaskMm, p.data(),
                             static_cast<uint16_t>(p.size()),
                             rwnx::kMmSetRfConfigCfm, nullptr, 4000, err);
  };

  if (info_.is_chip_h) {
    if (!send_rf_tbl(0, 1, aic8800dc_tables::wifi_txgain_table_24g_8800dcdw_h, 128u)) return false;
    if (!send_rf_tbl(16, 1, aic8800dc_tables::wifi_txgain_table_24g_1_8800dcdw_h, 128u)) return false;
  } else {
    if (!send_rf_tbl(0, 1, aic8800dc_tables::wifi_txgain_table_24g_8800dcdw, 128u)) return false;
    if (!send_rf_tbl(16, 1, aic8800dc_tables::wifi_txgain_table_24g_1_8800dcdw, 128u)) return false;
  }
  if (!send_rf_tbl(0, 0, aic8800dc_tables::wifi_rxgain_table_24g_20m_8800dcdw, 256u)) return false;
  if (!send_rf_tbl(32, 0, aic8800dc_tables::wifi_rxgain_table_24g_40m_8800dcdw, 256u)) return false;

  // MM_SET_RF_CALIB_REQ (24 bytes with 4B struct alignment)
  {
    std::vector<uint8_t> p(24u, 0u);
    rwnx::put_u32(&p[0], 0x00000F8Fu);  // cal_cfg_24g
    rwnx::put_u32(&p[4], 0x00000000u);  // cal_cfg_5g (0 on 8800DC/DW)
    rwnx::put_u32(&p[8], 0x0C34C008u);  // param_alpha
    rwnx::put_u32(&p[12], 0x00000000u); // bt_calib_en
    rwnx::put_u32(&p[16], 0x00264203u); // bt_calib_param
    p[20] = 0u;                         // xtal_cap
    p[21] = 0u;                         // xtal_cap_fine
    std::vector<uint8_t> cfm;
    if (!send_cmd_wait_cfm(rwnx::kMmSetRfCalibReq, rwnx::kTaskMm, p.data(),
                           static_cast<uint16_t>(p.size()),
                           rwnx::kMmSetRfCalibCfm, &cfm, 6000, err)) {
      return false;
    }
    if (cfm.size() >= 16u) {
      std::printf("  RF_CALIB ok (rxgain24=0x%08x txgain24=0x%08x)\n",
                  rwnx::get_u32(&cfm[0]), rwnx::get_u32(&cfm[8]));
    }
  }
  return true;
}

bool Aic8800DcDevice::stage_mac_stack_init(std::string &err) {
  std::printf("[7/8] Reading eFuse MAC, resetting & starting MAC/ME stack...\n");

  // MM_GET_MAC_ADDR_REQ
  {
    uint8_t p[4] = {};
    rwnx::put_u32(p, 1u);
    std::vector<uint8_t> cfm;
    if (!send_cmd_wait_cfm(rwnx::kMmGetMacAddrReq, rwnx::kTaskMm, p, 4,
                           rwnx::kMmGetMacAddrCfm, &cfm, 4000, err)) {
      return false;
    }
    if (cfm.size() >= 6u) {
      std::memcpy(info_.efuse_mac.data(), cfm.data(), 6u);
    }
  }

  // MM_RESET_REQ
  if (!send_cmd_wait_cfm(rwnx::kMmResetReq, rwnx::kTaskMm, nullptr, 0,
                         rwnx::kMmResetCfm, nullptr, 4000, err)) {
    return false;
  }

  // MM_VERSION_REQ
  {
    std::vector<uint8_t> cfm;
    if (!send_cmd_wait_cfm(rwnx::kMmVersionReq, rwnx::kTaskMm, nullptr, 0,
                           rwnx::kMmVersionCfm, &cfm, 4000, err)) {
      return false;
    }
    if (cfm.size() >= 24u) {
      info_.version_lmac = rwnx::get_u32(&cfm[0]);
      info_.version_machw_1 = rwnx::get_u32(&cfm[4]);
      info_.version_phy_1 = rwnx::get_u32(&cfm[12]);
      info_.version_phy_2 = rwnx::get_u32(&cfm[16]);
      info_.features = rwnx::get_u32(&cfm[20]);
    }
    std::printf("  LMAC=0x%08x MACHW1=0x%08x PHY1=0x%08x PHY2=0x%08x FEAT=0x%08x\n",
                info_.version_lmac, info_.version_machw_1, info_.version_phy_1,
                info_.version_phy_2, info_.features);
  }

  // ME_CONFIG_REQ (112 bytes; HT=1, VHT=0, HE=1, PS=0, BW=20MHz)
  {
    std::vector<uint8_t> p(112u, 0u);
    // ht_cap [0..31]
    rwnx::put_u16(&p[0], 0x016Fu); // LDPC + SGI20/40 + DSSS_CCK40 + 40MHz
    p[2] = 0x1Bu;                  // a_mpdu_param (64K, 8us)
    p[3] = 0xFFu;                  // rx_mask[0] = MCS 0..7 (1SS)
    // he_cap [44..99]: minimal valid 1SS HE cap
    p[44] = 0x01u;
    rwnx::put_u16(&p[62], 0xFFFEu); // rx_mcs_80: 1SS MCS 0..11
    rwnx::put_u16(&p[64], 0xFFFEu); // tx_mcs_80: 1SS MCS 0..11
    rwnx::put_u16(&p[66], 0xFFFFu);
    rwnx::put_u16(&p[68], 0xFFFFu);
    rwnx::put_u16(&p[70], 0xFFFFu);
    rwnx::put_u16(&p[72], 0xFFFFu);
    rwnx::put_u16(&p[100], 1000u); // tx_lft = 1000 TUs
    p[102] = rwnx::kPhyChnlBw20;   // phy_bw_max = 20 MHz
    p[103] = 1u;                   // ht_supp
    p[104] = 0u;                   // vht_supp
    p[105] = 1u;                   // he_supp
    p[106] = 0u;                   // he_ul_on
    p[107] = 0u;                   // ps_on = false (never sleep in monitor mode!)
    p[108] = 0u;                   // ant_div_on
    p[109] = 0u;                   // dpsm = false
    if (!send_cmd_wait_cfm(rwnx::kMeConfigReq, rwnx::kTaskMe, p.data(),
                           static_cast<uint16_t>(p.size()),
                           rwnx::kMeConfigCfm, nullptr, 4000, err)) {
      return false;
    }
  }

  // ME_CHAN_CONFIG_REQ (256 bytes: 14 * 6B chan2G4 + 28 * 6B chan5G + cnts + pad)
  {
    std::vector<uint8_t> p(256u, 0u);
    for (uint8_t ch = 1u; ch <= 13u; ++ch) {
      uint8_t *e = &p[(ch - 1u) * 6u];
      rwnx::put_u16(&e[0], rwnx::channel_24g_to_freq(ch));
      e[2] = rwnx::kPhyBand2G4;
      e[3] = 0u;                    // flags = active
      e[4] = static_cast<uint8_t>(20); // tx_power = 20 dBm
    }
    p[252] = 13u; // chan2G4_cnt
    p[253] = 0u;  // chan5G_cnt (8800DC is 2.4 GHz only)
    if (!send_cmd_wait_cfm(rwnx::kMeChanConfigReq, rwnx::kTaskMe, p.data(),
                           static_cast<uint16_t>(p.size()),
                           rwnx::kMeChanConfigCfm, nullptr, 4000, err)) {
      return false;
    }
  }

  // MM_START_REQ (72 bytes: 64B phy_cfg + 4B uapsd_timeout + 2B lp_clk_accuracy + 2B pad)
  {
    std::vector<uint8_t> p(72u, 0u);
    for (size_t i = 0; i < 8u; ++i) {
      rwnx::put_u32(&p[i * 4u], 0x01000000u); // Karst default IQ comp
    }
    p[32] = 2u;                   // default path_used
    rwnx::put_u32(&p[64], 300u);  // uapsd_timeout
    rwnx::put_u16(&p[68], 20u);   // lp_clk_accuracy
    if (!send_cmd_wait_cfm(rwnx::kMmStartReq, rwnx::kTaskMm, p.data(),
                           static_cast<uint16_t>(p.size()),
                           rwnx::kMmStartCfm, nullptr, 4000, err)) {
      return false;
    }
  }

  // RX gain register tweak for 8800DC/DW (rwnx_main.c:1345)
  if (!dbg_mem_mask_write(0x4033B300u, 0xFFu, 0x0Eu, err)) return false;

  return true;
}

bool Aic8800DcDevice::open_and_init(const AicOpenOptions &opts, std::string &err) {
  close();
  opts_ = opts;
  info_ = AicDeviceInfo{};
  transport_failed_.store(false);
  {
    std::lock_guard<std::mutex> lk(cfm_mtx_);
    transport_error_.clear();
  }

  std::printf("[1/8] Opening WinUSB device %04x:%04x...\n", opts.vid, opts.pid);
  if (!usb_.open(opts.vid, opts.pid, err, opts.instance_id)) return false;

  const auto &ep = usb_.endpoints();

  std::printf("  endpoints: bulk_in=0x%02x(%u) msg_in=0x%02x(%u) bulk_out=0x%02x(%u) msg_out=0x%02x(%u)\n",
              ep.bulk_in, ep.bulk_in_max_pkt, ep.msg_in, ep.msg_in_max_pkt,
              ep.bulk_out, ep.bulk_out_max_pkt, ep.msg_out, ep.msg_out_max_pkt);

  if (!usb_.start_rx(
          [this](const uint8_t *d, size_t n, uint8_t ep_id) { on_usb_rx(d, n, ep_id); },
          err,
          [this](uint8_t ep_id, uint32_t ec, const std::string &msg) {
            on_usb_error(ep_id, ec, msg);
          })) {
    close();
    return false;
  }

  if (!opts_.skip_boot) {
    if (!stage_usb_and_sys_config(err)) { close(); return false; }
    if (!stage_patch_load_and_config(err)) { close(); return false; }
    if (!stage_dpd_calib(err)) { close(); return false; }
  }
  if (!stage_boot_and_rf(err)) { close(); return false; }
  if (!stage_mac_stack_init(err)) { close(); return false; }

  return true;
}

bool Aic8800DcDevice::start_monitor(uint8_t channel, const std::array<uint8_t, 6> &mac,
                                    bool auto_reply, uint32_t rx_filter, std::string &err) {
  // Recreate the VIF when awdld supplies its session address for hardware ACK.
  if (info_.monitor_vif_idx != 0xFFu) {
    uint8_t old = info_.monitor_vif_idx;
    if (!send_cmd_wait_cfm(rwnx::kMmRemoveIfReq, rwnx::kTaskMm, &old, 1,
                           rwnx::kMmRemoveIfCfm, nullptr, 1000, err)) return false;
    info_.monitor_vif_idx = 0xFFu;
  }

  // MM_ADD_IF_REQ: offset 0=type, 1=pad, 2..7=mac_addr, 8=p2p, 9=pad (10 bytes)
  {
    uint8_t p[10] = {};
    p[0] = rwnx::kMmMonitor;
    std::memcpy(&p[2], mac.data(), 6u);
    p[8] = 0u;
    std::vector<uint8_t> cfm;
    if (!send_cmd_wait_cfm(rwnx::kMmAddIfReq, rwnx::kTaskMm, p, 10,
                           rwnx::kMmAddIfCfm, &cfm, 4000, err)) {
      return false;
    }
    if (cfm.size() < 2u || cfm[0] != 0u) {
      err = "MM_ADD_IF_CFM failed (status=" +
            std::to_string(cfm.empty() ? 255 : static_cast<int>(cfm[0])) + ")";
      return false;
    }
    info_.monitor_vif_idx = cfm[1];
    std::printf("  MM_ADD_IF_CFM: status=0 vif_idx=%u\n", info_.monitor_vif_idx);
  }

  if (!set_monitor_channel(channel, auto_reply, err)) return false;

  // MM_SET_FILTER_REQ (4 bytes)
  {
    uint8_t p[4] = {};
    rwnx::put_u32(p, rx_filter);
    if (!send_cmd_wait_cfm(rwnx::kMmSetFilterReq, rwnx::kTaskMm, p, 4,
                           rwnx::kMmSetFilterCfm, nullptr, 4000, err)) {
      return false;
    }
    std::printf("  MM_SET_FILTER_CFM ok (rx_filter=0x%08x)\n", rx_filter);
  }

  // AIC8800DC U02 ROM FW (Aug 2022) ignores ME_CONFIG_MONITOR_REQ.auto_reply and leaves
  // NXMAC_MAC_CNTRL_1 (0x4032004C) bits 8..10 (disableACKResp/disableCTSResp/disableBARResp)
  // set (0x0208c7e1 vs MM_STA's 0x0208c0e1) and MAC_ADDR_HI_MASK (0x4032001C) = 0x300.
  // NOTE: Peripheral writes to 0x4032xxxx require DBG_MEM_MASK_WRITE_REQ (plain DBG_MEM_WRITE_REQ is ignored).
  // Enable hardware auto-ACK strictly for our exact 6-byte MAC when auto_reply is requested;
  // when disabled, explicitly restore the ROM monitor disable bits and MAC_ADDR_HI_MASK so
  // prior register state is never inherited across mode switches.
  if (auto_reply) {
    if (!dbg_mem_mask_write(0x40320018u, 0xFFFFFFFFu, 0u, err)) return false;
    if (!dbg_mem_mask_write(0x4032001Cu, 0xFFFFFFFFu, 0u, err)) return false;
    if (!dbg_mem_mask_write(0x4032004Cu, 0x00000700u, 0u, err)) return false;
  } else {
    if (!dbg_mem_mask_write(0x40320018u, 0xFFFFFFFFu, 0u, err)) return false;
    if (!dbg_mem_mask_write(0x4032001Cu, 0xFFFFFFFFu, 0x00000300u, err)) return false;
    if (!dbg_mem_mask_write(0x4032004Cu, 0x00000700u, 0x00000700u, err)) return false;
  }

  return true;
}

bool Aic8800DcDevice::set_monitor_channel(uint8_t channel, bool auto_reply, std::string &err) {
  const uint16_t freq = rwnx::channel_24g_to_freq(channel);
  if (freq == 0u) {
    err = "Unsupported 2.4 GHz channel " + std::to_string(channel) + " (AIC8800DC supports ch 1..13)";
    return false;
  }

  // ME_CONFIG_MONITOR_REQ (14 bytes):
  // [0]=band, [1]=type, [2..3]=prim20, [4..5]=center1, [6..7]=center2, [8]=tx_power, [9]=flags
  // [10]=chan_set, [11]=uf, [12]=auto_reply, [13]=pad
  uint8_t p[14] = {};
  p[0] = rwnx::kPhyBand2G4;
  p[1] = rwnx::kPhyChnlBw20;
  rwnx::put_u16(&p[2], freq);
  rwnx::put_u16(&p[4], freq);
  rwnx::put_u16(&p[6], 0u);
  p[8] = static_cast<uint8_t>(20);
  p[9] = 0u;
  p[10] = 1u; // chan_set = true
  p[11] = 0u; // uf = false
  p[12] = auto_reply ? 1u : 0u;

  std::vector<uint8_t> cfm;
  if (!send_cmd_wait_cfm(rwnx::kMeConfigMonitorReq, rwnx::kTaskMe, p, 14,
                         rwnx::kMeConfigMonitorCfm, &cfm, 4000, err)) {
    return false;
  }
  if (cfm.size() < 12u) {
    err = "ME_CONFIG_MONITOR_CFM too short (" + std::to_string(cfm.size()) + " bytes)";
    return false;
  }
  info_.monitor_chan_idx = cfm[0];
  info_.monitor_freq_mhz = rwnx::get_u16(&cfm[4]); // offset 2 + 2 = prim20_freq
  std::printf("  ME_CONFIG_MONITOR_CFM: chan_idx=%u freq=%u MHz (band=%u bw=%u)\n",
              info_.monitor_chan_idx, info_.monitor_freq_mhz, cfm[2], cfm[3]);
  if (info_.monitor_chan_idx == 0xFFu) {
    err = "ME_CONFIG_MONITOR_CFM returned chan_idx=0xFF (firmware rejected monitor channel)";
    return false;
  }
  return true;
}

AicTxResult Aic8800DcDevice::send_raw_frame(const uint8_t *frame, size_t len,
                                            rwnx::TxPathMode mode,
                                            uint16_t txu_flags,
                                            uint16_t rate_config,
                                            uint32_t cfm_timeout_ms) {
  AicTxResult res{};
  if (info_.monitor_vif_idx == 0xFFu) {
    res.error = "Monitor VIF not started";
    return res;
  }

  const uint32_t ring_idx = tx_ring_idx_.fetch_add(1u) & 0x3FFFFFFFu;
  auto pkt = rwnx::build_usb_raw_tx_packet(frame, len, info_.monitor_vif_idx, mode,
                                           ring_idx, rate_config, txu_flags);
  if (pkt.empty()) {
    res.error = "Raw TX frame is empty or exceeds AIC USB 12-bit length limit";
    return res;
  }

  if (mode == rwnx::TxPathMode::CfmRing) {
    std::lock_guard<std::mutex> lk(tx_cfm_mtx_);
    for (auto it = tx_cfm_queue_.begin(); it != tx_cfm_queue_.end();) {
      if (it->used_idx == ring_idx) {
        it = tx_cfm_queue_.erase(it);
      } else {
        ++it;
      }
    }
  }

  const auto t0 = std::chrono::steady_clock::now();
  if (!usb_.write_data(pkt.data(), pkt.size(), 2000u, res.error)) {
    return res;
  }
  res.usb_ok = true;

  if (mode != rwnx::TxPathMode::CfmRing || cfm_timeout_ms == 0u) {
    const auto t1 = std::chrono::steady_clock::now();
    res.latency_ms = std::chrono::duration<double, std::milli>(t1 - t0).count();
    return res;
  }

  bool rx_lost = false;
  {
    std::unique_lock<std::mutex> lk(tx_cfm_mtx_);
    const auto deadline = t0 + std::chrono::milliseconds(cfm_timeout_ms);
    while (true) {
      for (auto it = tx_cfm_queue_.begin(); it != tx_cfm_queue_.end(); ++it) {
        if (it->used_idx == ring_idx) {
          res.cfm = *it;
          res.cfm_received = true;
          tx_cfm_queue_.erase(it);
          const auto t1 = std::chrono::steady_clock::now();
          res.latency_ms = std::chrono::duration<double, std::milli>(t1 - t0).count();
          return res;
        }
      }
      if (transport_failed_.load()) {
        rx_lost = true;
        break;
      }
      if (tx_cfm_cv_.wait_until(lk, deadline) == std::cv_status::timeout) {
        break;
      }
    }
  }

  const auto t1 = std::chrono::steady_clock::now();
  res.latency_ms = std::chrono::duration<double, std::milli>(t1 - t0).count();
  if (rx_lost) {
    std::lock_guard<std::mutex> lk(cfm_mtx_);
    res.error = transport_error_.empty() ? "USB RX transport failed" : transport_error_;
  } else {
    res.error = "Timed out waiting for USB_TYPE_CFG_DATA_CFM (ring_idx=" +
                std::to_string(ring_idx) + ")";
  }
  return res;
}

void Aic8800DcDevice::close() {
  if (usb_.is_open() && !transport_failed_.load()) {
    std::string ignored;
    if (info_.monitor_vif_idx != 0xFFu) {
      uint8_t p[1] = {info_.monitor_vif_idx};
      send_cmd_wait_cfm(rwnx::kMmRemoveIfReq, rwnx::kTaskMm, p, 1,
                        rwnx::kMmRemoveIfCfm, nullptr, 1000, ignored);
      info_.monitor_vif_idx = 0xFFu;
    }
    if (stack_started_) {
      // Mirrors rwnx_cfg80211_deinit() (rwnx_main.c:9019) so warm restarts work cleanly.
      uint8_t p[4] = {0u, 0u, 0u, 0u};
      send_cmd_wait_cfm(rwnx::kMmSetStackStartReq, rwnx::kTaskMm, p, 4,
                        rwnx::kMmSetStackStartCfm, nullptr, 1000, ignored);
      stack_started_ = false;
    }
  } else {
    info_.monitor_vif_idx = 0xFFu;
    stack_started_ = false;
  }
  set_rx_callback(nullptr);
  set_error_callback(nullptr);
  usb_.close();
}

bool Aic8800DcDevice::add_if_raw(uint8_t vif_type, const std::array<uint8_t, 6> &mac,
                                 uint8_t &vif_idx, std::string &err) {
  uint8_t p[10] = {};
  p[0] = vif_type;
  std::memcpy(&p[2], mac.data(), 6u);
  std::vector<uint8_t> cfm;
  if (!send_cmd_wait_cfm(rwnx::kMmAddIfReq, rwnx::kTaskMm, p, 10,
                         rwnx::kMmAddIfCfm, &cfm, 4000, err)) {
    return false;
  }
  if (cfm.size() < 2u || cfm[0] != 0u) {
    err = "MM_ADD_IF_CFM failed";
    return false;
  }
  vif_idx = cfm[1];
  return true;
}

bool Aic8800DcDevice::remove_if_raw(uint8_t vif_idx, std::string &err) {
  return send_cmd_wait_cfm(rwnx::kMmRemoveIfReq, rwnx::kTaskMm, &vif_idx, 1,
                           rwnx::kMmRemoveIfCfm, nullptr, 4000, err);
}

bool Aic8800DcDevice::set_filter_raw(uint32_t rx_filter, std::string &err) {
  uint8_t p[4] = {};
  rwnx::put_u32(p, rx_filter);
  return send_cmd_wait_cfm(rwnx::kMmSetFilterReq, rwnx::kTaskMm, p, 4,
                           rwnx::kMmSetFilterCfm, nullptr, 4000, err);
}
