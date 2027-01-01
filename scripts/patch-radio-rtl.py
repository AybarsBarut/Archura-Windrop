# Applies windrop's changes to winawdl's RTL8852CE radio daemon sources
# (radio/winawdl_radio.cpp) before they are built.
# Usage: python patch-radio-rtl.py <winawdl folder>
#
# - The radio reports the iPhone's 5 GHz AWDL channel (#32).  windrop starts
#   every card on channel 6 and moves to the phone's 44 or 149 when the radio
#   says "event: peer-channel N", as the Intel and MediaTek radios do.  This
#   radio never said it, so the RTL8852CE stayed on 2.4 GHz channel 6 at
#   20 MHz, where the phone spends only a few slots: 1 MB to an iPhone took
#   about 30 s and often failed.  winawdl itself runs this card on channel 44
#   (9-14 MB/s sending).  The channel comes from the sequence in the phone's
#   AWDL frames (TLV 18), by the rule of iwxradio/src/awdl_policy.h
#   peer_channel(); the receive thread notes it, the pipe thread logs it.
#   2.1.0 still never moved: the radio now also logs each new sequence it
#   reads (at most 20 a run), so the next report shows what the phone names.
#
# - Low DMA pages on PCs with much RAM (#148).  devourer needs one 2 MiB block,
#   or 512 single pages, below 4 GiB.  When no such block is free it asked
#   Windows for at most 2 GiB of single pages and gave them back, but on a
#   freshly booted 32-128 GiB PC Windows hands out the highest pages first, so
#   none of them was low and bring-up failed about 9 times in 10.  It now keeps
#   asking, holding what it got, until enough low pages are in hand or only a
#   small reserve of free memory is left, as mtradio/src/dma.cpp does (#138).
#
# - RTL8852BE TX power.  devourer drives the RTL8852B die at a fixed 20 dBm
#   with no TSSI or DPK, and at that level the phone cannot decode its 64-QAM:
#   the rate ladder never left 6 Mbit/s and sending ran at about 0.4 MB/s.
#   The radio now drops this die (only) to 14 dBm.
#
# - RTL8852BE carrier sense.  devourer leaves this die's CCA gates cleared
#   (unmeasured), so the card sent over the iPhone's frames: receiving ran at
#   6-10 MB/s with 25-50% of the phone's frames sent again.  With carrier sense
#   on, 31 MB/s and about 4% sent again.
#
# - RTL8852BE Bluetooth.  devourer pins the combo die's antenna grant to Wi-Fi,
#   which keeps the combo's own Bluetooth off the air: Windows' BLE
#   advertisement never woke the iPhone, so the PC found no one (the iPhone
#   still found the PC).  Bluetooth now shares the grant while no data flows,
#   and Wi-Fi has it alone while the station sends us data: shared all the
#   time, half of what the card received failed the FCS and an iPhone's upload
#   timed out.  Found in about 4 s; 31.8 MB/s from and 27.8 MB/s to an iPhone.
#
# Idempotent; exits with an error when the source no longer matches.
import pathlib
import sys

NL = chr(10)
radio = pathlib.Path(sys.argv[1]) / 'radio' / 'winawdl_radio.cpp'
text = radio.read_text(encoding='utf-8')
MARKER = 'windrop (#32)'

HELPER = NL.join([
    '/* windrop (#32): the phone\'s 5 GHz AWDL channel, 44 or 149 (0 if neither),',
    ' * from the channel sequence (TLV 18) of an AWDL action frame. The same rule',
    ' * as windrop\'s iwxradio/src/awdl_policy.h peer_channel(): slots 6, 7, 14',
    ' * and 15 are the phone\'s own Wi-Fi, and 44 wins over 149. The receive',
    ' * thread notes a change, the pipe thread logs it for the service. */',
    'namespace windrop {',
    'std::atomic<unsigned> peer_channel_news{0};',
    'unsigned peer_channel_told = 0; /* receive thread only */',
    '/* The last sequence seen, for the log (2.1.0 never moved off 6 and its log',
    ' * could not say why, #32): 16 channel numbers packed in two words. */',
    'std::atomic<uint64_t> seq_lo{0}, seq_hi{0};',
    'std::atomic<bool> seq_news{false};',
    'uint64_t seq_told_lo = 0, seq_told_hi = 0; /* receive thread only */',
    'unsigned seq_logged = 0; /* pipe thread only */',
    '',
    'unsigned peer_channel(std::span<const uint8_t> f) {',
    '  if (f.size() < 40 || f[0] != 0xd0 || f[24] != 0x7f || f[25] != 0x00 ||',
    '      f[26] != 0x17 || f[27] != 0xf2 || f[28] != 0x08)',
    '    return 0;',
    '  uint8_t seq[16] = {};',
    '  bool found = false;',
    '  for (size_t i = 40; i + 3 <= f.size();) {',
    '    const size_t value = size_t(f[i + 1]) | size_t(f[i + 2]) << 8;',
    '    if (i + 3 + value > f.size()) return 0;',
    '    if (f[i] == 18) {',
    '      if (value < 6 + 32) return 0;',
    '      for (size_t n = 0; n < 16; ++n) seq[n] = f[i + 3 + 6 + 2 * n];',
    '      found = true;',
    '      break;',
    '    }',
    '    i += 3 + value;',
    '  }',
    '  if (!found) return 0;',
    '  uint64_t lo = 0, hi = 0;',
    '  for (size_t n = 0; n < 8; ++n) {',
    '    lo |= uint64_t(seq[n]) << (8 * n);',
    '    hi |= uint64_t(seq[n + 8]) << (8 * n);',
    '  }',
    '  if (lo != seq_told_lo || hi != seq_told_hi) {',
    '    seq_told_lo = lo;',
    '    seq_told_hi = hi;',
    '    seq_lo = lo;',
    '    seq_hi = hi;',
    '    seq_news = true;',
    '  }',
    '  const auto names = [&seq](unsigned ch, bool wifi_too) {',
    '    const auto at = [&seq](size_t n) { return unsigned(seq[n]); };',
    '    if (!wifi_too && (at(6) == ch || at(7) == ch || at(14) == ch || at(15) == ch))',
    '      return false;',
    '    for (size_t n = 0; n < 16; ++n)',
    '      if ((n & 7) < 6 && at(n) == ch) return true;',
    '    return false;',
    '  };',
    '  const bool names149 = names(149, false);',
    '  if (names(44, !names149)) return 44;',
    '  return names149 ? 149u : 0u;',
    '}',
    '} // namespace windrop',
    '',
    '',
])

RX_OLD = '  if (packet.RxAtrib.crc_err) return;' + NL + '  note_station(frame, session);' + NL
RX_NEW = NL.join([
    '  if (packet.RxAtrib.crc_err) return;',
    '  const auto body = (packet.RxAtrib.fcs_present && frame.size() >= 44) ? frame.first(frame.size() - 4) : frame;',
    '  if (const unsigned ch = windrop::peer_channel(body);',
    '      ch && ch != windrop::peer_channel_told) { /* windrop (#32) */',
    '    windrop::peer_channel_told = ch;',
    '    windrop::peer_channel_news = ch;',
    '  }',
    '  note_station(frame, session);',
    '',
])

LOOP_OLD = '    messages++;' + NL + '    untold++;' + NL
LOOP_NEW = NL.join([
    '    messages++;',
    '    untold++;',
    '    /* Must be warn: winawdl_radio raises logger level to Warn during serve_client (#32). */',
    '    if (const unsigned ch = windrop::peer_channel_news.exchange(0)) /* windrop (#32) */',
    '      logger->warn("radio: event: peer-channel {}", ch);',
    '    if (windrop::seq_news.exchange(false) && windrop::seq_logged < 20) { /* windrop (#32) */',
    '      windrop::seq_logged++;',
    '      const uint64_t lo = windrop::seq_lo, hi = windrop::seq_hi;',
    '      std::string seq;',
    '      for (unsigned n = 0; n < 16; ++n)',
    '        seq += (n ? " " : "") + std::to_string(unsigned(((n < 8 ? lo : hi) >> (8 * (n & 7))) & 0xff));',
    '      logger->warn("radio: peer sequence {}", seq);',
    '    }',
    '',
])

FWD = 'void forward_received(const Packet &packet, PipeServer &pipe, Session &session,'


# #148: devourer's low single pages (upstream/devourer/src/PcieTransportWin.cpp).
pcie = pathlib.Path(sys.argv[1]) / 'upstream' / 'devourer' / 'src' / 'PcieTransportWin.cpp'
ptext = pcie.read_text(encoding='utf-8')
PCIE_MARKER = 'windrop (#148)'
PCIE_OLD = NL.join([
    '    for (size_t request : kPageRequests) {',
    '      if (_os->blocks.empty() || !_os->head.empty())',
    '        break;',
    '      std::vector<ULONG_PTR> frames = allocate_pages(request);',
    '      const auto low = std::count_if(',
    '          frames.begin(), frames.end(),',
    '          [](ULONG_PTR frame) { return frame < kFrameAt4GiB; });',
    '      _logger->info("PcieTransport: of {} single pages, {} are below 4 GiB "',
    '                    "({} wanted)",',
    '                    frames.size(), low, head_pages);',
    '      _os->head = take_lowest_blocks(frames, head_pages, 1, kFrameAt4GiB);',
    '      free_blocks(frames);',
    '    }',
    '',
])
PCIE_NEW = NL.join([
    '    /* windrop (#148): Windows hands out the highest pages first, so on a',
    '     * PC with much free RAM a fixed number of single pages held none below',
    '     * 4 GiB. Keep asking, holding every page got, until enough low ones are',
    '     * in hand or only a small reserve of free memory is left; then keep the',
    '     * lowest and give the rest back (as windrop\'s mtradio/src/dma.cpp). */',
    '    constexpr uint64_t kReserveBytes = uint64_t{256} << 20;',
    '    constexpr size_t kMaxAsk = size_t{1} << 16, kMinAsk = 1024; /* 256 MiB, 4 MiB */',
    '    for (int attempt = 0; attempt < 2 && !_os->blocks.empty() && _os->head.empty(); attempt++) {',
    '      if (attempt) Sleep(150);',
    '      std::vector<ULONG_PTR> held;',
    '      size_t low = 0, ask = kMaxAsk;',
    '      while (low < head_pages) {',
    '        MEMORYSTATUSEX ms{};',
    '        ms.dwLength = sizeof(ms);',
    '        if (GlobalMemoryStatusEx(&ms)) {',
    '          if (ms.ullAvailPhys <= kReserveBytes) break;',
    '          const size_t budget = static_cast<size_t>((ms.ullAvailPhys - kReserveBytes) / kPageBytes);',
    '          if (budget == 0) break;',
    '          if (ask > budget) ask = budget < kMinAsk ? kMinAsk : budget;',
    '        }',
    '        std::vector<ULONG_PTR> frames = allocate_pages(ask);',
    '        if (frames.empty()) {',
    '          if (ask > kMinAsk) { ask /= 2; continue; }',
    '          break;',
    '        }',
    '        for (ULONG_PTR frame : frames) low += frame < kFrameAt4GiB;',
    '        held.insert(held.end(), frames.begin(), frames.end());',
    '      }',
    '      _logger->info("PcieTransport: of {} single pages, {} are below 4 GiB "',
    '                    "({} wanted)",',
    '                    held.size(), low, head_pages);',
    '      _os->head = take_lowest_blocks(held, head_pages, 1, kFrameAt4GiB);',
    '      free_blocks(held);',
    '    }',
    '',
])
if PCIE_MARKER in ptext or 'GlobalMemoryStatusEx' in ptext:
    print('PcieTransportWin.cpp: already patched')
else:
    if ptext.count(PCIE_OLD) != 1:
        sys.exit('PcieTransportWin.cpp: the single-page fallback moved; update patch-radio-rtl.py')
    pcie.write_text(ptext.replace(PCIE_OLD, PCIE_NEW), encoding='utf-8')
    print('PcieTransportWin.cpp: low DMA pages found on PCs with much RAM (#148)')

# #205: an RTL8852CE PC heard the iPhone's AWDL frames but listed nothing;
# its awdld counted almost only unicast data (325 of 334) where an MT7922 PC
# counts mostly group-addressed data (mDNS, 119 of 128). Count the
# group-addressed data frames the card hands over, and say it when the client
# goes, so a report tells whether the card drops them or the phone sent none.
GROUP_MARKER = 'windrop (#205)'
GROUP_FIELD_OLD = '  std::atomic<uint64_t> for_us_retried{0};' + NL + '};' + NL
GROUP_FIELD_NEW = ('  std::atomic<uint64_t> for_us_retried{0};' + NL +
                   '  std::atomic<uint64_t> group_data{0}; /* windrop (#205) */' + NL + '};' + NL)
GROUP_RX_OLD = '    if (frame[1] & kRetryFlag) session.for_us_retried++;' + NL + '  }' + NL
GROUP_RX_NEW = ('    if (frame[1] & kRetryFlag) session.for_us_retried++;' + NL + '  }' + NL +
                '  if ((frame[0] & kFrameTypeMask) == kFrameTypeData &&' + NL +
                '      (frame[kReceiverOffset] & kGroupAddressBit))' + NL +
                '    session.group_data++;' + NL)
GROUP_LOG_OLD = '                 session.reorder.waited());' + NL
GROUP_LOG_NEW = ('                 session.reorder.waited());' + NL +
                 '    logger->warn("radio: received {} group-addressed data frames (mDNS and the like)",' + NL +
                 '                 session.group_data.load());' + NL)
if GROUP_MARKER in text:
    print('winawdl_radio.cpp: group data already counted')
else:
    for what, old in (('the session counters', GROUP_FIELD_OLD), ('the data frame count', GROUP_RX_OLD),
                      ('the client-gone summary', GROUP_LOG_OLD)):
        if text.count(old) != 1:
            sys.exit(f'winawdl_radio.cpp: {what} moved; update patch-radio-rtl.py (#205)')
    text = text.replace(GROUP_FIELD_OLD, GROUP_FIELD_NEW).replace(GROUP_RX_OLD, GROUP_RX_NEW).replace(GROUP_LOG_OLD, GROUP_LOG_NEW)
    radio.write_text(text, encoding='utf-8')
    print('winawdl_radio.cpp: counts group-addressed data frames (#205)')

# RTL8852BE: 14 dBm instead of devourer's fixed 20 dBm. Measured on one
# RTL8852BE (10EC:B852) sending to an iPhone on channel 149, 80 MHz, by rate
# and TX power: MCS7, VHT MCS7 and VHT 2SS MCS7 acknowledged 4-16% at 20 dBm,
# 90-98% at 16 dBm, 98-99.9% at 14 dBm; 6-36 Mbit/s and 16-QAM (MCS3/4)
# 98-100% at 20, 14 and 8 dBm alike.
POWER_MARKER = 'windrop (RTL8852B TX power)'
POWER_OLD = ('    logger->error("radio: bring-up failed: {}", error.what());' + NL +
             '    return 1;' + NL + '  }' + NL)
POWER_NEW = POWER_OLD + NL.join([
    '  /* windrop (RTL8852B TX power): devourer drives the RTL8852B die (0x51) at',
    '   * a fixed 20 dBm with no TSSI or DPK, where a phone decodes almost none of',
    '   * its 64-QAM frames, so the rate ladder never leaves 6 Mbit/s. At 14 dBm',
    '   * MCS7 and VHT MCS7 get through 98-99.9%. The RTL8852C keeps 20 dBm. */',
    '  if (radio->GetAdapterCaps().chip_id == 0x51)',
    '    logger->info("radio: RTL8852B TX power set {} qdB from the fixed level",',
    '                 radio->SetTxPowerOffsetQdb(-24));',
    ''])
if POWER_MARKER in text:
    print('winawdl_radio.cpp: RTL8852B TX power already set')
else:
    if text.count(POWER_OLD) != 1:
        sys.exit('winawdl_radio.cpp: the bring-up check moved; update patch-radio-rtl.py (RTL8852B TX power)')
    text = text.replace(POWER_OLD, POWER_NEW)
    radio.write_text(text, encoding='utf-8')
    print('winawdl_radio.cpp: the RTL8852B sends at 14 dBm')

# RTL8852BE: carrier sense on. Measured on one RTL8852BE receiving a 372 MB
# video from an iPhone on channel 149, 80 MHz: 6-10 MB/s with the gates
# cleared (25-50% of the phone's frames retried), 30.8-31.8 MB/s with them on
# (VHT 2SS MCS9/40, 4-9% retried). The RTL8852C has them on already.
CCA_MARKER = 'windrop (RTL8852B carrier sense)'
CCA_OLD = ('  devourer::DeviceConfig config;' + NL +
           '  config.tx.retry_limit = options->retries;' + NL)
CCA_NEW = CCA_OLD + NL.join([
    '  /* windrop (RTL8852B carrier sense): devourer leaves the RTL8852B die\'s',
    '   * CCA gates cleared, as unmeasured, and the card then sends over the',
    '   * phone\'s frames: an iPhone\'s upload ran at 6-10 MB/s with 25-50% of its',
    '   * frames retried, and at 31 MB/s with the gates on. The RTL8852C has them',
    '   * on already. */',
    '  config.debug.kestrel_cca_on = true;',
    ''])
if CCA_MARKER in text:
    print('winawdl_radio.cpp: RTL8852B carrier sense already on')
else:
    if text.count(CCA_OLD) != 1:
        sys.exit('winawdl_radio.cpp: the device config moved; update patch-radio-rtl.py (RTL8852B carrier sense)')
    text = text.replace(CCA_OLD, CCA_NEW)
    radio.write_text(text, encoding='utf-8')
    print('winawdl_radio.cpp: carrier sense on for the RTL8852B')

# RTL8852BE: Bluetooth shares the antenna grant while no data flows. Measured
# on one RTL8852BE (its Bluetooth is the combo's) with an iPhone on channel
# 149, 80 MHz. Grant pinned to Wi-Fi (devourer, LTE_SW_CFG_1/2 = 0x77007700/
# 0xF5): the PC never found the iPhone. Both pinned on (0xFF00FF00/0xFF): found
# in 6 s, but 54% of received frames failed the FCS (2% before) and the
# iPhone's upload timed out at 50-150 KB/s. Switched as below: found about 4 s
# after the grant was shared again; 372 MB from the iPhone at 31.8 MB/s (4.1%
# FCS failures) and to it at 27.8 MB/s.
GRANT_MARKER = 'windrop (RTL8852B Bluetooth grant)'
GRANT_CLASS_OLD = 'int main(int argc, char **argv) {' + NL
GRANT_CLASS_NEW = NL.join([
    '/* windrop (RTL8852B Bluetooth grant): who has the RTL8852B combo die\'s',
    ' * antenna. devourer pins the grant to Wi-Fi, which keeps the combo\'s own',
    ' * Bluetooth off the air, so Windows cannot wake a phone over BLE. Both',
    ' * pinned on, about half of what the card receives fails the FCS. So',
    ' * Bluetooth shares the grant while the station is quiet, and Wi-Fi has it',
    ' * alone while the station sends us data (kBusyFrames or more in a kTick,',
    ' * and for kHold after). Runs on its own thread; nothing else uses the LTE',
    ' * indirect interface once the radio is up. */',
    'class BluetoothGrant {',
    'public:',
    '  BluetoothGrant(std::shared_ptr<devourer::PcieTransport> card,',
    '                 const std::atomic<uint64_t> &station_frames)',
    '      : _card(std::move(card)), _frames(station_frames),',
    '        _thread([this] { run(); }) {}',
    '  ~BluetoothGrant() { stop(); }',
    '  /* Leaves the grant shared and returns once the thread is done. */',
    '  void stop() {',
    '    _stop = true;',
    '    if (_thread.joinable()) _thread.join();',
    '  }',
    '  /* How many times Wi-Fi took the grant for itself. */',
    '  uint64_t busy_spells() const { return _busy_spells; }',
    '',
    'private:',
    '  static constexpr auto kTick = std::chrono::milliseconds(100);',
    '  static constexpr uint64_t kBusyFrames = 5;',
    '  static constexpr auto kHold = std::chrono::seconds(3);',
    '  /* R_AX_LTE_SW_CFG_1 (LTE space 0x38): GNT WL and BT, RFC and BB, S1 and',
    '   * S0, each SW_CTRL|SW_VAL; R_AX_LTE_SW_CFG_2 (0x3C): GNT WL RX/TX and BT',
    '   * RX/TX the same way. Wi-Fi alone is devourer\'s coex_mac_init setting. */',
    '  static constexpr uint32_t kWifiOnly[2] = {0x77007700u, 0xF5u};',
    '  static constexpr uint32_t kShared[2] = {0xFF00FF00u, 0xFFu};',
    '',
    '  void write_lte(uint32_t offset, uint32_t value) {',
    '    /* R_AX_LTE_CTRL 0xDAF0 (ready: bit 29), R_AX_LTE_WDATA 0xDAF4. */',
    '    for (int i = 0; i < 1000 && !(_card->read32(0xDAF0) & (1u << 29)); i++)',
    '      std::this_thread::sleep_for(std::chrono::microseconds(50));',
    '    _card->write32(0xDAF4, value);',
    '    _card->write32(0xDAF0, 0xC00F0000u | offset);',
    '  }',
    '  void grant(const uint32_t (&cfg)[2]) {',
    '    write_lte(0x38, cfg[0]);',
    '    write_lte(0x3C, cfg[1]);',
    '  }',
    '  void run() {',
    '    using Clock = std::chrono::steady_clock;',
    '    uint64_t seen = _frames.load();',
    '    Clock::time_point busy_until{};',
    '    bool shared = true;',
    '    grant(kShared);',
    '    while (!_stop) {',
    '      std::this_thread::sleep_for(kTick);',
    '      const auto now = Clock::now();',
    '      const uint64_t frames = _frames.load();',
    '      if (frames - seen >= kBusyFrames) busy_until = now + kHold;',
    '      seen = frames;',
    '      const bool want_shared = now >= busy_until;',
    '      if (want_shared == shared) continue;',
    '      grant(want_shared ? kShared : kWifiOnly);',
    '      shared = want_shared;',
    '      if (!shared) _busy_spells++;',
    '    }',
    '    if (!shared) grant(kShared);',
    '  }',
    '',
    '  std::shared_ptr<devourer::PcieTransport> _card;',
    '  const std::atomic<uint64_t> &_frames;',
    '  std::atomic<bool> _stop{false};',
    '  std::atomic<uint64_t> _busy_spells{0};',
    '  std::thread _thread; /* last: starts once the rest is set up */',
    '};',
    '',
    'int main(int argc, char **argv) {',
    ''])
GRANT_START_OLD = ('  session.aggregate = options->aggregate;' + NL +
                   '  std::thread receiver([&] {' + NL)
GRANT_START_NEW = NL.join([
    '  session.aggregate = options->aggregate;',
    '  std::optional<BluetoothGrant> bluetooth; /* windrop (RTL8852B Bluetooth grant) */',
    '  if (radio->GetAdapterCaps().chip_id == 0x51) {',
    '    bluetooth.emplace(card, session.for_us);',
    '    logger->info("radio: RTL8852B: Bluetooth shares the antenna while no data flows");',
    '  }',
    '  std::thread receiver([&] {',
    ''])
GRANT_STOP_OLD = '  g_devourer_should_stop = true;' + NL + '  radio->StopRxLoop();' + NL
GRANT_STOP_NEW = NL.join([
    '  if (bluetooth) { /* windrop (RTL8852B Bluetooth grant): before the card stops */',
    '    bluetooth->stop();',
    '    logger->info("radio: RTL8852B: Wi-Fi took the antenna from Bluetooth {} times",',
    '                 bluetooth->busy_spells());',
    '  }',
    '']) + GRANT_STOP_OLD
if GRANT_MARKER in text:
    print('winawdl_radio.cpp: RTL8852B Bluetooth grant already shared')
else:
    for what, old in (('main', GRANT_CLASS_OLD), ('the session setup', GRANT_START_OLD),
                      ('the shutdown', GRANT_STOP_OLD)):
        if text.count(old) != 1:
            sys.exit(f'winawdl_radio.cpp: {what} moved; update patch-radio-rtl.py (RTL8852B Bluetooth grant)')
    text = (text.replace(GRANT_CLASS_OLD, GRANT_CLASS_NEW).replace(GRANT_START_OLD, GRANT_START_NEW)
            .replace(GRANT_STOP_OLD, GRANT_STOP_NEW))
    radio.write_text(text, encoding='utf-8')
    print('winawdl_radio.cpp: the RTL8852B shares its antenna with Bluetooth while idle')

if MARKER in text:
    print('winawdl_radio.cpp: already patched')
    sys.exit(0)
for what, old in (('forward_received', FWD), ('the receive check', RX_OLD), ('the pipe loop', LOOP_OLD)):
    if text.count(old) != 1:
        sys.exit(f'winawdl_radio.cpp: {what} moved; update patch-radio-rtl.py')
text = text.replace(FWD, HELPER + FWD).replace(RX_OLD, RX_NEW).replace(LOOP_OLD, LOOP_NEW)
radio.write_text(text, encoding='utf-8')
print('winawdl_radio.cpp: the radio reports the phone\'s 5 GHz AWDL channel')

# Enable RTL8852BE (DEVOURER_KESTREL_8852B=ON) in winawdl/radio/CMakeLists.txt.
cmake = pathlib.Path(sys.argv[1]) / 'radio' / 'CMakeLists.txt'
ctext = cmake.read_text(encoding='utf-8')
CMAKE_OLD = ('             JAGUAR3_8822E 8733B KESTREL_8852B)' + NL +
             '    set(DEVOURER_${chip} OFF CACHE BOOL "" FORCE)' + NL +
             'endforeach()' + NL +
             'set(DEVOURER_KESTREL_8852C ON CACHE BOOL "" FORCE)')
CMAKE_NEW = ('             JAGUAR3_8822E 8733B)' + NL +
             '    set(DEVOURER_${chip} OFF CACHE BOOL "" FORCE)' + NL +
             'endforeach()' + NL +
             'set(DEVOURER_KESTREL_8852B ON CACHE BOOL "" FORCE)' + NL +
             'set(DEVOURER_KESTREL_8852C ON CACHE BOOL "" FORCE)')
if 'set(DEVOURER_KESTREL_8852B ON' in ctext:
    print('radio/CMakeLists.txt: DEVOURER_KESTREL_8852B already enabled')
else:
    if ctext.count(CMAKE_OLD) != 1:
        sys.exit('radio/CMakeLists.txt: KESTREL options moved; update patch-radio-rtl.py')
    cmake.write_text(ctext.replace(CMAKE_OLD, CMAKE_NEW), encoding='utf-8')
    print('radio/CMakeLists.txt: enabled DEVOURER_KESTREL_8852B for RTL8852BE')
