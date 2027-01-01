# Applies the Kestrel USB (RTL8852CU / RTL8832CU) transport to winawdl's RTL
# radio daemon before it is built. Runs AFTER patch-radio-rtl.py.
# Usage: python patch-radio-usb.py <winawdl folder>
#
# - winawdl_radio.cpp opens only the PCIe register proxy today. This adds
#   --usb vid:pid: libusb (WinUSB on Windows) -> claim_interface_reset_reopen
#   -> WiFiDriver::CreateRadio, the same IRadio the PCIe path serves. The
#   pipe protocol, block-ack session and rate ladder are transport-agnostic;
#   only the PCIe doorbell batching (tx_kick / set_tx_kick_deferred) has no
#   USB counterpart and is skipped when card is null.
# - KestrelUsbIds.h gains the TP-Link 2357:0150 (RTL8832CU). Evidence: the
#   TP-Link Windows driver oem43.inf maps USB\VID_2357&PID_0150 to
#   %RTL8832cu.DeviceDesc% under the RTL8852cu.ndi install section, i.e. the
#   C8852C die the Kestrel HAL already drives (0bda:c832 is the same silicon).
# - radio/CMakeLists.txt adds examples/common to winawdl_radio's include path
#   for DeviceSession.h, the canonical libusb teardown-order holder.
#
# Idempotent; exits with an error when the source no longer matches.
import pathlib
import sys

NL = chr(10)
root = pathlib.Path(sys.argv[1])
radio = root / 'radio' / 'winawdl_radio.cpp'
text = radio.read_text(encoding='utf-8')
MARKER = 'windrop (USB)'

INC_OLD = '#include "PcieTransport.h"' + NL
INC_NEW = NL.join([
    '#include "PcieTransport.h"',
    '#include <libusb.h>',
    '#include "DeviceSession.h"',
    '#include "UsbOpen.h"',
    '#include "kestrel/KestrelUsbIds.h"',
    '',
])

USAGE_OLD = '                 "[--no-quick-submit]\\n",' + NL
USAGE_NEW = '                 "[--no-quick-submit] [--usb vid:pid]\\n",' + NL

SIG_OLD = ('bool serve_client(PipeServer &pipe, IRadio &radio, '
           'devourer::PcieTransport &bus,' + NL)
SIG_NEW = ('bool serve_client(PipeServer &pipe, IRadio &radio, '
           'devourer::PcieTransport *bus,' + NL)

KICK_OLD = '    tellings += bus.tx_kick();' + NL
KICK_NEW = ('    if (bus) tellings += bus->tx_kick(); '
            '/* windrop (USB): no doorbell on USB */' + NL)

OPT_OLD = '  bool quick_submit = true;' + NL + '};' + NL
OPT_NEW = ('  bool quick_submit = true;' + NL +
           '  std::string usb_id; /* windrop (USB): vid:pid, empty = PCIe */' +
           NL + '};' + NL)

PARSE_OLD = NL.join([
    '    else if (argument == "--data-rate" && i + 1 < argc)',
    '      options.data_rate = argv[++i];',
    '',
])
PARSE_NEW = NL.join([
    '    else if (argument == "--data-rate" && i + 1 < argc)',
    '      options.data_rate = argv[++i];',
    '    else if (argument == "--usb" && i + 1 < argc)',
    '      options.usb_id = argv[++i];',
    '',
])

MAIN_OLD = NL.join([
    '  devourer::PcieTransport::Config bus;',
    '  bus.tx_quick_submit = options->quick_submit;',
    '  auto transport = devourer::PcieTransport::Open("win", logger, bus);',
    '  if (!transport) return 1;',
    '  /* The driver owns it from here on; this is for the calls no radio has. */',
    '  const std::shared_ptr<devourer::PcieTransport> card = transport;',
    '  WiFiDriver driver(logger);',
    '  devourer::DeviceConfig config;',
    '  config.tx.retry_limit = options->retries;',
    '  /* windrop (RTL8852B carrier sense): devourer leaves the RTL8852B die\'s',
    '   * CCA gates cleared, as unmeasured, and the card then sends over the',
    '   * phone\'s frames: an iPhone\'s upload ran at 6-10 MB/s with 25-50% of its',
    '   * frames retried, and at 31 MB/s with the gates on. The RTL8852C has them',
    '   * on already. */',
    '  config.debug.kestrel_cca_on = true;',
    '  auto radio = driver.CreateRadioPcie(std::move(transport), config);',
    '  if (!radio) return 1;',
    '',
])
MAIN_NEW = NL.join([
    '  WiFiDriver driver(logger);',
    '  devourer::DeviceConfig config;',
    '  config.tx.retry_limit = options->retries;',
    '  /* windrop (RTL8852B carrier sense): devourer leaves the RTL8852B die\'s',
    '   * CCA gates cleared, as unmeasured, and the card then sends over the',
    '   * phone\'s frames: an iPhone\'s upload ran at 6-10 MB/s with 25-50% of its',
    '   * frames retried, and at 31 MB/s with the gates on. The RTL8852C has them',
    '   * on already. */',
    '  config.debug.kestrel_cca_on = true;',
    '  /* windrop (USB): --usb vid:pid drives a Kestrel USB adapter through',
    '   * libusb (WinUSB on Windows); without it the PCIe register-proxy path',
    '   * below is the original. card stays null on USB: the doorbell batching',
    '   * it serves has no USB counterpart. DeviceSession owns the teardown',
    '   * order (radio -> release -> close -> exit) on every return path. */',
    '  std::shared_ptr<devourer::PcieTransport> card;',
    '  devourer::DeviceSession usb_session{logger};',
    '  std::unique_ptr<IRadio> radio_owner;',
    '  if (!options->usb_id.empty()) {',
    '    uint16_t vid = 0, pid = 0;',
    '    if (std::sscanf(options->usb_id.c_str(), "%hx:%hx", &vid, &pid) != 2 ||',
    '        !kestrel::variant_for_usb_id(vid, pid)) {',
    '      logger->error("radio: --usb {} is not a Kestrel USB vid:pid",',
    '                    options->usb_id);',
    '      return 2;',
    '    }',
    '    libusb_context *ctx = nullptr;',
    '    if (libusb_init(&ctx) < 0) {',
    '      logger->error("radio: libusb_init failed");',
    '      return 1;',
    '    }',
    '    usb_session.adopt_context(ctx);',
    '    libusb_device_handle *handle =',
    '        libusb_open_device_with_vid_pid(ctx, vid, pid);',
    '    if (!handle) {',
    '      logger->error("radio: USB {:04x}:{:04x} not found; is WinUSB bound?",',
    '                    vid, pid);',
    '      return 1;',
    '    }',
    '    std::shared_ptr<devourer::UsbDeviceLock> lock;',
    '    if (devourer::claim_interface_reset_reopen(ctx, handle, logger, true,',
    '                                               lock) != 0) {',
    '      usb_session.adopt_handle(handle);',
    '      return 1;',
    '    }',
    '    usb_session.adopt_handle(handle);',
    '    usb_session.adopt_lock(lock);',
    '    radio_owner = driver.CreateRadio(handle, ctx, lock, config);',
    '  } else {',
    '    devourer::PcieTransport::Config bus;',
    '    bus.tx_quick_submit = options->quick_submit;',
    '    auto transport = devourer::PcieTransport::Open("win", logger, bus);',
    '    if (!transport) return 1;',
    '    /* The driver owns it from here on; this is for the calls no radio has. */',
    '    card = transport;',
    '    radio_owner = driver.CreateRadioPcie(std::move(transport), config);',
    '  }',
    '  if (!radio_owner) return 1;',
    '  usb_session.adopt_device(std::move(radio_owner));',
    '  IRadio *radio = usb_session.device();',
    '',
])

LOOP_OLD = NL.join([
    '    card->set_tx_kick_deferred(options->quick_submit);',
    '    served = serve_client(pipe, *radio, *card, session, capture.get(), channel,',
    '                          logger);',
    '    card->set_tx_kick_deferred(false);',
    '',
])
LOOP_NEW = NL.join([
    '    if (card) card->set_tx_kick_deferred(options->quick_submit);',
    '    served = serve_client(pipe, *radio, card.get(), session, capture.get(),',
    '                          channel, logger);',
    '    if (card) card->set_tx_kick_deferred(false);',
    '',
])

if MARKER in text:
    print('winawdl_radio.cpp: USB transport already patched')
else:
    for what, old in (('the include block', INC_OLD), ('the usage line', USAGE_OLD),
                      ('the serve_client signature', SIG_OLD), ('the doorbell lambda', KICK_OLD),
                      ('the options struct', OPT_OLD), ('the option parser', PARSE_OLD),
                      ('the transport open', MAIN_OLD), ('the client loop', LOOP_OLD)):
        if text.count(old) != 1:
            sys.exit(f'winawdl_radio.cpp: {what} moved; update patch-radio-usb.py')
    text = (text.replace(INC_OLD, INC_NEW).replace(USAGE_OLD, USAGE_NEW)
                .replace(SIG_OLD, SIG_NEW).replace(KICK_OLD, KICK_NEW)
                .replace(OPT_OLD, OPT_NEW).replace(PARSE_OLD, PARSE_NEW)
                .replace(MAIN_OLD, MAIN_NEW).replace(LOOP_OLD, LOOP_NEW))
    radio.write_text(text, encoding='utf-8')
    print('winawdl_radio.cpp: --usb vid:pid drives a Kestrel USB adapter')

# pipe_server.h defines NOMINMAX/WIN32_LEAN_AND_MEAN unconditionally before
# including windows.h. The USB headers pull windows.h in earlier (and the
# target now defines NOMINMAX on the command line), so guard these to avoid
# C4005 macro redefinition under /WX.
ps = root / 'radio' / 'pipe_server.h'
ptext = ps.read_text(encoding='utf-8')
PS_OLD = ('#define WIN32_LEAN_AND_MEAN' + NL + '#define NOMINMAX' + NL)
PS_NEW = NL.join([
    '#ifndef WIN32_LEAN_AND_MEAN',
    '#define WIN32_LEAN_AND_MEAN',
    '#endif',
    '#ifndef NOMINMAX',
    '#define NOMINMAX',
    '#endif',
    '',
])
if '#ifndef NOMINMAX' in ptext:
    print('pipe_server.h: NOMINMAX already guarded')
else:
    if ptext.count(PS_OLD) != 1:
        sys.exit('pipe_server.h: the windows.h setup moved; update patch-radio-usb.py')
    ps.write_text(ptext.replace(PS_OLD, PS_NEW), encoding='utf-8')
    print('pipe_server.h: guarded NOMINMAX/WIN32_LEAN_AND_MEAN')

# The TP-Link RTL8832CU id, from its Windows driver INF (see header comment).
ids = root / 'upstream' / 'devourer' / 'src' / 'kestrel' / 'KestrelUsbIds.h'
itext = ids.read_text(encoding='utf-8')
ID_OLD = ('    {0x35bc, 0x0102, ChipVariant::C8852C}, '
          '/* TP-Link Archer TXE70UH(EU) V1 */' + NL + '};' + NL)
ID_NEW = ('    {0x35bc, 0x0102, ChipVariant::C8852C}, '
          '/* TP-Link Archer TXE70UH(EU) V1 */' + NL +
          '    {0x2357, 0x0150, ChipVariant::C8852C}, '
          '/* TP-Link RTL8832CU (oem43.inf: RTL8832cu -> RTL8852cu.ndi) */' + NL +
          '};' + NL)
if '0x2357, 0x0150' in itext:
    print('KestrelUsbIds.h: TP-Link 2357:0150 already listed')
else:
    if itext.count(ID_OLD) != 1:
        sys.exit('KestrelUsbIds.h: the C8852C id table moved; update patch-radio-usb.py')
    ids.write_text(itext.replace(ID_OLD, ID_NEW), encoding='utf-8')
    print('KestrelUsbIds.h: TP-Link 2357:0150 (RTL8832CU) added')

# SetStationIdentity (the AWDL address-CAM / ACK identity) is gated to PCIe in
# the fork, but HalKestrel::set_station_identity is bus-neutral (H2C addr-cam
# over CH12 + register writes), so allow it on USB too. Without it the card
# never ACKs the iPhone's unicast frames.
dev = root / 'upstream' / 'devourer' / 'src' / 'kestrel' / 'RtlKestrelDevice.cpp'
dtext = dev.read_text(encoding='utf-8')
DEV_OLD = NL.join([
    '  if (!_tx_up || _device.is_usb()) {',
    '    _logger->error("Kestrel: SetStationIdentity needs a PCIe RTL8852BE/CE "',
    '                   "after InitWrite");',
    '    return false;',
    '  }',
    '',
])
DEV_NEW = NL.join([
    '  if (!_tx_up) { /* windrop (USB): HAL identity is bus-neutral */',
    '    _logger->error("Kestrel: SetStationIdentity needs InitWrite first");',
    '    return false;',
    '  }',
    '',
])
if 'windrop (USB): HAL identity is bus-neutral' in dtext:
    print('RtlKestrelDevice.cpp: USB station identity already enabled')
else:
    if dtext.count(DEV_OLD) != 1:
        sys.exit('RtlKestrelDevice.cpp: SetStationIdentity gate moved; update patch-radio-usb.py')
    dev.write_text(dtext.replace(DEV_OLD, DEV_NEW), encoding='utf-8')
    print('RtlKestrelDevice.cpp: USB station identity enabled')

# DeviceSession.h lives in examples/common, off the radio's include path.
cmake = root / 'radio' / 'CMakeLists.txt'
ctext = cmake.read_text(encoding='utf-8')
CMAKE_OLD = 'winawdl_radio_program(winawdl_radio winawdl_radio.cpp radio_link.h)' + NL
INC_LINE = ('target_include_directories(winawdl_radio PRIVATE '
            '"${WINAWDL_ROOT}/upstream/devourer/examples/common")' + NL)
CMAKE_NEW = (CMAKE_OLD +
             INC_LINE +
             '# libusb/WinUSB headers pull in windows.h; its min/max macros break' + NL +
             '# std::min/std::max in the radio headers.' + NL +
             'target_compile_definitions(winawdl_radio PRIVATE NOMINMAX)' + NL)
if 'examples/common' in ctext and 'NOMINMAX' in ctext:
    print('radio/CMakeLists.txt: DeviceSession include path and NOMINMAX already set')
else:
    # Normalize a previous include-only patch so re-runs converge.
    ctext = ctext.replace(INC_LINE, '')
    if ctext.count(CMAKE_OLD) != 1:
        sys.exit('radio/CMakeLists.txt: winawdl_radio target moved; update patch-radio-usb.py')
    cmake.write_text(ctext.replace(CMAKE_OLD, CMAKE_NEW), encoding='utf-8')
    print('radio/CMakeLists.txt: DeviceSession.h include path and NOMINMAX added')

# awdl_sniff: add the same --usb vid:pid open path so the pure-monitor RX census
# (Init, CCA on) can run on the USB adapter. Decisive RX diagnostic: it counts
# every frame heard, AWDL or not.
sniff = root / 'radio' / 'awdl_sniff.cpp'
stext = sniff.read_text(encoding='utf-8')
SNIFF_INC_OLD = '#include "PcieTransport.h"' + NL
SNIFF_INC_NEW = NL.join([
    '#include "PcieTransport.h"',
    '#include <libusb.h>',
    '#include <string>',
    '#include <string_view>',
    '#include "DeviceSession.h"',
    '#include "UsbOpen.h"',
    '#include "kestrel/KestrelUsbIds.h"',
    '',
])
SNIFF_OPEN_OLD = NL.join([
    '  auto transport = devourer::PcieTransport::Open("win", logger);',
    '  if (!transport) return 1;',
    '  WiFiDriver driver(logger);',
    '  auto radio =',
    '      driver.CreateRadioPcie(std::move(transport), devourer::DeviceConfig{});',
    '  if (!radio) return 1;',
    '',
])
SNIFF_OPEN_NEW = NL.join([
    '  std::string usb_id; /* windrop (USB) */',
    '  ChannelWidth_t width = CHANNEL_WIDTH_20;',
    '  bool use_tx = false;',
    '  for (int i = 1; i < argc; i++) {',
    '    const std::string_view a = argv[i];',
    '    if (a == "--usb" && i + 1 < argc) usb_id = argv[++i];',
    '    else if (a == "--width" && i + 1 < argc) {',
    '      const int w = std::atoi(argv[++i]);',
    '      width = w == 80 ? CHANNEL_WIDTH_80 : w == 40 ? CHANNEL_WIDTH_40',
    '                                                   : CHANNEL_WIDTH_20;',
    '    } else if (a == "--tx") use_tx = true;',
    '  }',
    '  WiFiDriver driver(logger);',
    '  devourer::DeviceSession usb_session{logger};',
    '  std::unique_ptr<IRadio> radio_owner;',
    '  if (!usb_id.empty()) {',
    '    uint16_t vid = 0, pid = 0;',
    '    if (std::sscanf(usb_id.c_str(), "%hx:%hx", &vid, &pid) != 2 ||',
    '        !kestrel::variant_for_usb_id(vid, pid)) {',
    '      logger->error("sniff: --usb {} is not a Kestrel USB vid:pid", usb_id);',
    '      return 2;',
    '    }',
    '    libusb_context *ctx = nullptr;',
    '    if (libusb_init(&ctx) < 0) return 1;',
    '    usb_session.adopt_context(ctx);',
    '    libusb_device_handle *handle =',
    '        libusb_open_device_with_vid_pid(ctx, vid, pid);',
    '    if (!handle) {',
    '      logger->error("sniff: USB {:04x}:{:04x} not found", vid, pid);',
    '      return 1;',
    '    }',
    '    std::shared_ptr<devourer::UsbDeviceLock> lock;',
    '    if (devourer::claim_interface_reset_reopen(ctx, handle, logger, true,',
    '                                               lock) != 0) {',
    '      usb_session.adopt_handle(handle);',
    '      return 1;',
    '    }',
    '    usb_session.adopt_handle(handle);',
    '    usb_session.adopt_lock(lock);',
    '    radio_owner = driver.CreateRadio(handle, ctx, lock, devourer::DeviceConfig{});',
    '  } else {',
    '    auto transport = devourer::PcieTransport::Open("win", logger);',
    '    if (!transport) return 1;',
    '    radio_owner = driver.CreateRadioPcie(std::move(transport),',
    '                                         devourer::DeviceConfig{});',
    '  }',
    '  if (!radio_owner) return 1;',
    '  /* Hand the radio to DeviceSession so it destructs before libusb closes',
    '   * (the upstream review caught the reverse order). */',
    '  usb_session.adopt_device(std::move(radio_owner));',
    '  IRadio *radio = usb_session.device();',
    '',
])
SNIFF_INIT_OLD = NL.join([
    '    radio->Init([&census](const Packet &packet) { census.on_packet(packet); },',
    '                SelectedChannel{.Channel = static_cast<uint8_t>(channel),',
    '                                .ChannelOffset = 0,',
    '                                .ChannelWidth = CHANNEL_WIDTH_20,',
    '                                .Band = 0});',
    '',
])
SNIFF_INIT_NEW = NL.join([
    '    const SelectedChannel sel{.Channel = static_cast<uint8_t>(channel),',
    '                              .ChannelOffset = 0,',
    '                              .ChannelWidth = width,',
    '                              .Band = 0};',
    '    if (use_tx) {',
    '      radio->InitWrite(sel);',
    '      radio->StartRxLoop(',
    '          [&census](const Packet &packet) { census.on_packet(packet); });',
    '    } else {',
    '      radio->Init([&census](const Packet &packet) { census.on_packet(packet); },',
    '                  sel);',
    '    }',
    '',
])
if 'windrop (USB)' in stext:
    print('awdl_sniff.cpp: USB open path already present')
else:
    for what, old in (('the include block', SNIFF_INC_OLD),
                      ('the transport open', SNIFF_OPEN_OLD),
                      ('the Init call', SNIFF_INIT_OLD)):
        if stext.count(old) != 1:
            sys.exit(f'awdl_sniff.cpp: {what} moved; update patch-radio-usb.py')
    stext = (stext.replace(SNIFF_INC_OLD, SNIFF_INC_NEW)
                  .replace(SNIFF_OPEN_OLD, SNIFF_OPEN_NEW)
                  .replace(SNIFF_INIT_OLD, SNIFF_INIT_NEW))
    sniff.write_text(stext, encoding='utf-8')
    print('awdl_sniff.cpp: --usb vid:pid + --width/--tx monitor census added')

# awdl_sniff needs the DeviceSession include path too.
if 'awdl_sniff PRIVATE' not in ctext:
    ctext2 = cmake.read_text(encoding='utf-8')
    SNIFF_CMAKE_OLD = 'winawdl_radio_program(awdl_sniff awdl_sniff.cpp)' + NL
    SNIFF_CMAKE_NEW = (SNIFF_CMAKE_OLD +
                       'target_include_directories(awdl_sniff PRIVATE '
                       '"${WINAWDL_ROOT}/upstream/devourer/examples/common")' + NL +
                       'target_compile_definitions(awdl_sniff PRIVATE NOMINMAX)' + NL)
    if ctext2.count(SNIFF_CMAKE_OLD) == 1:
        cmake.write_text(ctext2.replace(SNIFF_CMAKE_OLD, SNIFF_CMAKE_NEW), encoding='utf-8')
        print('radio/CMakeLists.txt: awdl_sniff include path added')
    else:
        sys.exit('radio/CMakeLists.txt: awdl_sniff target moved; update patch-radio-usb.py')

# USB data TX must be pipelined. send_packet's synchronous bulk-OUT blocks the
# pipe thread until the card consumes each frame, so the card never holds more
# than one MPDU and cannot build A-MPDUs: TX stays latency-bound (~0.4 MB/s).
# ITransport::tx_async is the fire-and-forget hot path (Jaguar1 uses it); post
# the URB and reap completions on the next submit so the card can aggregate.
adapter = root / 'upstream' / 'devourer' / 'src' / 'RtlAdapter.h'
atext = adapter.read_text(encoding='utf-8')
AD_OLD = NL.join([
    '  int bulk_send_data_sync_ep(uint8_t ep, uint8_t *packet, size_t length,',
    '                             int timeout_ms) {',
    '    return _transport->tx_sync_data(ep, packet, length, timeout_ms);',
    '  }',
    '  void bulk_clear_halt(uint8_t ep) { _transport->clear_halt(ep); }',
    '',
])
AD_NEW = NL.join([
    '  int bulk_send_data_sync_ep(uint8_t ep, uint8_t *packet, size_t length,',
    '                             int timeout_ms) {',
    '    return _transport->tx_sync_data(ep, packet, length, timeout_ms);',
    '  }',
    '  /* Fire-and-forget data TX (ITransport::tx_async): post the URB and reap',
    '   * completions on the next submit. The pipelined USB send path - it lets',
    '   * the card hold several MPDUs at once and build A-MPDUs. */',
    '  bool bulk_send_data_async_ep(uint8_t ep, uint8_t *packet, size_t length,',
    '                               unsigned timeout_ms) {',
    '    return _transport->tx_async(ep, packet, length, timeout_ms);',
    '  }',
    '  void bulk_clear_halt(uint8_t ep) { _transport->clear_halt(ep); }',
    '',
])
if 'bulk_send_data_async_ep' in atext:
    print('RtlAdapter.h: async data TX wrapper already present')
else:
    if atext.count(AD_OLD) != 1:
        sys.exit('RtlAdapter.h: bulk_send_data_sync_ep moved; update patch-radio-usb.py')
    adapter.write_text(atext.replace(AD_OLD, AD_NEW), encoding='utf-8')
    print('RtlAdapter.h: bulk_send_data_async_ep (pipelined USB TX) added')

dtext = dev.read_text(encoding='utf-8')
ASYNC_OLD = NL.join([
    '  if (use_data_q)',
    '    ep = _tx_data_q;',
    '  int rc = _device.bulk_send_data_sync_ep(ep, buf.data(),',
    '',
])
ASYNC_NEW = NL.join([
    '  if (use_data_q)',
    '    ep = _tx_data_q;',
    '  /* USB: pipeline the frame plane. A synchronous bulk-OUT blocks the pipe',
    '   * thread until the card consumes each frame, so the card never holds more',
    '   * than one MPDU and cannot build A-MPDUs - TX stays latency-bound. tx_async',
    '   * posts the URB and reaps completions on the next submit (bounded by',
    '   * kMaxInflight), letting the card aggregate. PCIe keeps the sync path: its',
    '   * doorbell batching (tx_kick) already pipelines the ring. */',
    '  if (_device.is_usb()) {',
    '    if (!_device.bulk_send_data_async_ep(ep, buf.data(), buf.size(), 1000)) {',
    '      _logger->error("Kestrel: send_packet bulk-OUT ep 0x{:02x} async submit "',
    '                     "failed (wanted {})", ep, buf.size());',
    '      return false;',
    '    }',
    '    return true;',
    '  }',
    '  int rc = _device.bulk_send_data_sync_ep(ep, buf.data(),',
    '',
])
if 'pipeline the frame plane' in dtext:
    print('RtlKestrelDevice.cpp: USB async TX already present')
else:
    if dtext.count(ASYNC_OLD) != 1:
        sys.exit('RtlKestrelDevice.cpp: send_packet submission moved; update patch-radio-usb.py')
    dev.write_text(dtext.replace(ASYNC_OLD, ASYNC_NEW), encoding='utf-8')
    print('RtlKestrelDevice.cpp: USB data TX pipelined (tx_async)')

# The destructor comment predates the pipelined USB send path: quiesce_tx now
# drains outstanding USB TX URBs (it was inert when send_packet was synchronous).
dtext = dev.read_text(encoding='utf-8')
DTOR_OLD = NL.join([
    '  /* Inert on this generation (its send path is synchronous), but the invariant',
    '   * belongs to every device: nothing gets released while a transfer the',
    '   * transport still owns is outstanding. */',
    '',
])
DTOR_NEW = NL.join([
    '  /* USB TX is pipelined (tx_async), so this drains the outstanding URBs before',
    '   * teardown; the PCIe ring is quiesced below. The invariant belongs to every',
    '   * device: nothing gets released while a transfer the transport still owns is',
    '   * outstanding. */',
    '',
])
if 'USB TX is pipelined (tx_async), so this drains' in dtext:
    print('RtlKestrelDevice.cpp: destructor comment already updated')
else:
    if dtext.count(DTOR_OLD) != 1:
        sys.exit('RtlKestrelDevice.cpp: destructor comment moved; update patch-radio-usb.py')
    dev.write_text(dtext.replace(DTOR_OLD, DTOR_NEW), encoding='utf-8')
    print('RtlKestrelDevice.cpp: destructor comment reflects pipelined USB TX')

# USB auto rate: the firmware delivers no per-frame TX verdict to the host (the
# store-and-forward release path recycles pages internally), so the adaptive
# ladder has no feedback to climb on and pins to the non-aggregated base rate.
# Operate at an aggregated rate directly; PCIe keeps the adaptive ladder.
text = radio.read_text(encoding='utf-8')
DR_SIG_OLD = ('std::optional<std::vector<DataRate>> data_rates(const std::string &spec,' + NL +
              '                                                uint8_t width_mhz) {' + NL)
DR_SIG_NEW = ('std::optional<std::vector<DataRate>> data_rates(const std::string &spec,' + NL +
              '                                                uint8_t width_mhz,' + NL +
              '                                                bool usb = false) {' + NL)
DR_BODY_OLD = '  std::vector rates{as_given, *data_rate("MCS7", width_mhz)};' + NL
DR_BODY_NEW = NL.join([
    '  /* USB: the firmware delivers no per-frame TX verdict to the host (the',
    '   * store-and-forward release path recycles pages internally), so the ladder',
    '   * has no feedback to climb on. Operate at an aggregated rate directly; the',
    '   * card retries each frame internally and the AirDrop ARQ recovers any loss.',
    '   * PCIe keeps the adaptive ladder below, fed by its release-report queue. */',
    '  if (usb) {',
    '    const char *top = width_mhz == 80 ? "VHT2SS_MCS7/80/SGI" : "MCS7";',
    '    const auto rate = data_rate(top, width_mhz);',
    '    if (!rate) return std::nullopt;',
    '    return std::vector{*rate};',
    '  }',
    '  std::vector rates{as_given, *data_rate("MCS7", width_mhz)};',
    '',
])
DR_CALL1_OLD = '  if (!data_rates(options.data_rate, options.width_mhz)) return std::nullopt;' + NL
DR_CALL1_NEW = NL.join([
    '  if (!data_rates(options.data_rate, options.width_mhz, !options.usb_id.empty()))',
    '    return std::nullopt;',
    '',
])
DR_CALL2_OLD = '  session.data_rates = *data_rates(options->data_rate, options->width_mhz);' + NL
DR_CALL2_NEW = NL.join([
    '  session.data_rates =',
    '      *data_rates(options->data_rate, options->width_mhz,',
    '                  !options->usb_id.empty());',
    '',
])
if 'bool usb = false' in text:
    print('winawdl_radio.cpp: USB auto aggregated rate already set')
else:
    for what, old in (('the data_rates signature', DR_SIG_OLD),
                      ('the data_rates body', DR_BODY_OLD),
                      ('the data_rates validation call', DR_CALL1_OLD),
                      ('the data_rates session call', DR_CALL2_OLD)):
        if text.count(old) != 1:
            sys.exit(f'winawdl_radio.cpp: {what} moved; update patch-radio-usb.py')
    text = (text.replace(DR_SIG_OLD, DR_SIG_NEW).replace(DR_BODY_OLD, DR_BODY_NEW)
                .replace(DR_CALL1_OLD, DR_CALL1_NEW).replace(DR_CALL2_OLD, DR_CALL2_NEW))
    radio.write_text(text, encoding='utf-8')
    print('winawdl_radio.cpp: USB auto uses an aggregated rate (no TX-verdict feedback)')

# RX stop path: bound the cancel-drain like quiesce_tx and the destructor. A
# cancelled URB the driver never completes (stalled or yanked adapter) otherwise
# hangs teardown forever in `while (sh.active > 0)`, leaving an unkillable radio.
usb = root / 'upstream' / 'devourer' / 'src' / 'UsbTransport.cpp'
utext = usb.read_text(encoding='utf-8')
RX_DRAIN_OLD = NL.join([
    '  for (auto *t : xfers)',
    '    libusb_cancel_transfer(t);',
    '  while (sh.active > 0) {',
    '    struct timeval tv {0, 100000};',
    '    libusb_handle_events_timeout_completed(_ctx, &tv, nullptr);',
    '  }',
    '  for (auto *t : xfers)',
    '    libusb_free_transfer(t);',
    '',
])
RX_DRAIN_NEW = NL.join([
    '  for (auto *t : xfers)',
    '    libusb_cancel_transfer(t);',
    '  /* Bounded drain, as quiesce_tx and the destructor do: a cancelled URB the',
    '   * driver never completes (stalled or yanked adapter) must not hang teardown',
    '   * forever. Past the deadline, leak the live transfers and their buffers',
    '   * rather than free memory libusb still owns. */',
    '  const auto rx_deadline =',
    '      std::chrono::steady_clock::now() + std::chrono::seconds(2);',
    '  while (sh.active > 0 && std::chrono::steady_clock::now() < rx_deadline) {',
    '    struct timeval tv {0, 100000};',
    '    if (libusb_handle_events_timeout_completed(_ctx, &tv, nullptr) != 0)',
    '      break;',
    '  }',
    '  const bool rx_stuck = sh.active > 0;',
    '  if (rx_stuck)',
    '    _logger->error("RX: {} URB(s) still in flight after cancel — leaking them "',
    '                   "and their buffers rather than hang or free live memory",',
    '                   sh.active.load());',
    '  if (!rx_stuck)',
    '    for (auto *t : xfers)',
    '      libusb_free_transfer(t);',
    '',
])
RX_POOL_OLD = NL.join([
    '  for (int i = 0; i < n_pool; i++) {',
    '    if (!bufs[i])',
    '      continue;',
    '    if (is_devmem[i])',
    '      libusb_dev_mem_free(_dev_handle, bufs[i], buf_size);',
    '    else',
    '      free(bufs[i]);',
    '  }',
    '',
])
RX_POOL_NEW = NL.join([
    '  if (!rx_stuck)',
    '    for (int i = 0; i < n_pool; i++) {',
    '      if (!bufs[i])',
    '        continue;',
    '      if (is_devmem[i])',
    '        libusb_dev_mem_free(_dev_handle, bufs[i], buf_size);',
    '      else',
    '        free(bufs[i]);',
    '    }',
    '',
])
if 'rx_deadline' in utext:
    print('UsbTransport.cpp: RX cancel-drain already bounded')
else:
    for what, old in (('the RX cancel-drain', RX_DRAIN_OLD),
                      ('the RX pool release', RX_POOL_OLD)):
        if utext.count(old) != 1:
            sys.exit(f'UsbTransport.cpp: {what} moved; update patch-radio-usb.py')
    utext = utext.replace(RX_DRAIN_OLD, RX_DRAIN_NEW).replace(RX_POOL_OLD, RX_POOL_NEW)
    usb.write_text(utext, encoding='utf-8')
    print('UsbTransport.cpp: RX cancel-drain bounded (leak on stuck URB)')

# Bounded control transfers (register read/write). libusb_control_transfer
# blocks forever on a cancellation the driver never completes (stalled or
# yanked adapter), leaving an unkillable radio holding its image. control_bounded
# submits async, pumps with a 2 s deadline, cancels on timeout, and leaks the
# callback-owned op if even the cancel will not complete -- the same bound as
# the RX cancel-drain and quiesce_tx.
usbh = root / 'upstream' / 'devourer' / 'src' / 'UsbTransport.h'
htext = usbh.read_text(encoding='utf-8')
H_W32_OLD = NL.join([
    '        libusb_control_transfer(',
    '               _dev_handle, REALTEK_USB_VENQT_WRITE, 5,',
    '               static_cast<uint16_t>(addr & 0xFFFF),',
    '               static_cast<uint16_t>(addr >> 16), (uint8_t *)&v, sizeof(v),',
    '               USB_TIMEOUT) == static_cast<int>(sizeof(v));',
])
H_W32_NEW = NL.join([
    '        control_bounded(REALTEK_USB_VENQT_WRITE,',
    '               static_cast<uint16_t>(addr & 0xFFFF),',
    '               static_cast<uint16_t>(addr >> 16), (uint8_t *)&v, sizeof(v))',
    '        == static_cast<int>(sizeof(v));',
])
H_R32_OLD = NL.join([
    '    if (libusb_control_transfer(_dev_handle, REALTEK_USB_VENQT_READ, 5,',
    '                                static_cast<uint16_t>(addr & 0xFFFF),',
    '                                static_cast<uint16_t>(addr >> 16),',
    '                                (uint8_t *)&data, sizeof(data),',
    '                                USB_TIMEOUT) == static_cast<int>(sizeof(data)))',
])
H_R32_NEW = NL.join([
    '    if (control_bounded(REALTEK_USB_VENQT_READ,',
    '                        static_cast<uint16_t>(addr & 0xFFFF),',
    '                        static_cast<uint16_t>(addr >> 16),',
    '                        (uint8_t *)&data, sizeof(data))',
    '        == static_cast<int>(sizeof(data)))',
])
H_DECL_OLD = NL.join([
    '  template <typename T> T ctrl_read(uint16_t reg);',
    '  template <typename T> bool ctrl_write(uint16_t reg, T value);',
])
H_DECL_NEW = NL.join([
    '  template <typename T> T ctrl_read(uint16_t reg);',
    '  template <typename T> bool ctrl_write(uint16_t reg, T value);',
    '  /* Bounded control transfer: submit async, pump with a deadline, cancel on',
    '   * timeout. Unlike libusb_control_transfer it never blocks forever waiting on',
    '   * a cancellation the driver will not complete (stalled adapter), which would',
    '   * leave an unkillable radio process holding its image. */',
    '  int control_bounded(uint8_t request_type, uint16_t value, uint16_t index,',
    '                      uint8_t *data, size_t length);',
])
H_CR_OLD = NL.join([
    '  if (libusb_control_transfer(_dev_handle, REALTEK_USB_VENQT_READ, 5, reg_num,',
    '                              0, (uint8_t *)&data, sizeof(T),',
    '                              USB_TIMEOUT) == sizeof(T)) {',
])
H_CR_NEW = NL.join([
    '  if (control_bounded(REALTEK_USB_VENQT_READ, reg_num, 0,',
    '                      (uint8_t *)&data, sizeof(T)) == sizeof(T)) {',
])
H_CW_OLD = NL.join([
    '      libusb_control_transfer(_dev_handle, REALTEK_USB_VENQT_WRITE, 5, reg_num,',
    '                              0, (uint8_t *)&value, sizeof(T),',
    '                              USB_TIMEOUT) == sizeof(T);',
])
H_CW_NEW = NL.join([
    '      control_bounded(REALTEK_USB_VENQT_WRITE, reg_num, 0,',
    '                      (uint8_t *)&value, sizeof(T)) == sizeof(T);',
])
if 'control_bounded' in htext:
    print('UsbTransport.h: bounded control already present')
else:
    for what, old in (('write32_wide', H_W32_OLD), ('read32_wide', H_R32_OLD),
                      ('the control_bounded declaration site', H_DECL_OLD),
                      ('ctrl_read', H_CR_OLD), ('ctrl_write', H_CW_OLD)):
        if htext.count(old) != 1:
            sys.exit(f'UsbTransport.h: {what} moved; update patch-radio-usb.py')
    htext = (htext.replace(H_W32_OLD, H_W32_NEW).replace(H_R32_OLD, H_R32_NEW)
                  .replace(H_DECL_OLD, H_DECL_NEW).replace(H_CR_OLD, H_CR_NEW)
                  .replace(H_CW_OLD, H_CW_NEW))
    usbh.write_text(htext, encoding='utf-8')
    print('UsbTransport.h: control transfers bounded (control_bounded)')

usb = root / 'upstream' / 'devourer' / 'src' / 'UsbTransport.cpp'
utext = usb.read_text(encoding='utf-8')
C_INC_OLD = NL.join([
    '#include <algorithm>',
    '#include <chrono>',
])
C_INC_NEW = NL.join([
    '#include <algorithm>',
    '#include <atomic>',
    '#include <chrono>',
])
C_WB_OLD = NL.join([
    '  return libusb_control_transfer(_dev_handle, REALTEK_USB_VENQT_WRITE, 5,',
    '                                 reg_num, 0, const_cast<uint8_t *>(ptr), n,',
    '                                 USB_TIMEOUT) == static_cast<int>(n);',
    '}',
])
C_WB_NEW = NL.join([
    '  return control_bounded(REALTEK_USB_VENQT_WRITE, reg_num, 0,',
    '                         const_cast<uint8_t *>(ptr), n) == static_cast<int>(n);',
    '}',
    '',
    'namespace {',
    '/* State for a bounded control transfer. Heap-owned so that if the transfer is',
    ' * stuck and must be leaked, a late callback still writes to live memory. */',
    'struct BoundedCtrl {',
    '  libusb_transfer *t = nullptr;',
    '  uint8_t *buf = nullptr;',
    '  std::atomic<int> done{0};',
    '  int status = 0;',
    '  int actual = 0;',
    '};',
    'void LIBUSB_CALL bounded_ctrl_cb(libusb_transfer *t) {',
    '  auto *o = static_cast<BoundedCtrl *>(t->user_data);',
    '  o->status = t->status;',
    '  o->actual = t->actual_length;',
    '  o->done.store(1, std::memory_order_release);',
    '}',
    '} /* namespace */',
    '',
    'int UsbTransport::control_bounded(uint8_t request_type, uint16_t value,',
    '                                  uint16_t index, uint8_t *data,',
    '                                  size_t length) {',
    '  auto *o = new BoundedCtrl;',
    '  o->buf = static_cast<uint8_t *>(',
    '      std::malloc(LIBUSB_CONTROL_SETUP_SIZE + length));',
    '  o->t = libusb_alloc_transfer(0);',
    '  if (!o->buf || !o->t) {',
    '    if (o->t)',
    '      libusb_free_transfer(o->t);',
    '    std::free(o->buf);',
    '    delete o;',
    '    return LIBUSB_ERROR_NO_MEM;',
    '  }',
    '  libusb_fill_control_setup(o->buf, request_type, 5, value, index,',
    '                            static_cast<uint16_t>(length));',
    '  const bool is_read = (request_type & LIBUSB_ENDPOINT_IN) != 0;',
    '  if (!is_read && length)',
    '    std::memcpy(o->buf + LIBUSB_CONTROL_SETUP_SIZE, data, length);',
    '  libusb_fill_control_transfer(o->t, _dev_handle, o->buf, bounded_ctrl_cb, o,',
    '                               USB_TIMEOUT);',
    '  if (libusb_submit_transfer(o->t) != 0) {',
    '    libusb_free_transfer(o->t);',
    '    std::free(o->buf);',
    '    delete o;',
    '    return LIBUSB_ERROR_IO;',
    '  }',
    '  const auto deadline =',
    '      std::chrono::steady_clock::now() + std::chrono::seconds(2);',
    '  while (!o->done.load(std::memory_order_acquire) &&',
    '         std::chrono::steady_clock::now() < deadline)',
    '    if (!pump_once(100))',
    '      break;',
    '  if (!o->done.load(std::memory_order_acquire)) {',
    '    libusb_cancel_transfer(o->t);',
    '    const auto cancel_deadline =',
    '        std::chrono::steady_clock::now() + std::chrono::seconds(2);',
    '    while (!o->done.load(std::memory_order_acquire) &&',
    '           std::chrono::steady_clock::now() < cancel_deadline)',
    '      if (!pump_once(100))',
    '        break;',
    '  }',
    '  if (!o->done.load(std::memory_order_acquire)) {',
    '    /* The driver will not complete even the cancellation: leak the op (the',
    '     * callback owns it) rather than free memory libusb still references, and',
    '     * return instead of blocking forever as libusb_control_transfer would. */',
    '    _logger->error("USB: control transfer stuck after cancel; leaking it");',
    '    return LIBUSB_ERROR_TIMEOUT;',
    '  }',
    '  const int result =',
    '      (o->status == LIBUSB_TRANSFER_COMPLETED) ? o->actual : LIBUSB_ERROR_IO;',
    '  if (is_read && result == static_cast<int>(length))',
    '    std::memcpy(data, o->buf + LIBUSB_CONTROL_SETUP_SIZE, length);',
    '  libusb_free_transfer(o->t);',
    '  std::free(o->buf);',
    '  delete o;',
    '  return result;',
    '}',
])
if 'control_bounded' in utext:
    print('UsbTransport.cpp: bounded control already present')
else:
    for what, old in (('the include block', C_INC_OLD), ('write_bytes', C_WB_OLD)):
        if utext.count(old) != 1:
            sys.exit(f'UsbTransport.cpp: {what} moved; update patch-radio-usb.py')
    utext = utext.replace(C_INC_OLD, C_INC_NEW).replace(C_WB_OLD, C_WB_NEW)
    usb.write_text(utext, encoding='utf-8')
    print('UsbTransport.cpp: control transfers bounded (control_bounded)')

# RX shared state heap-owned (windrop). The bounded drain above leaks the URBs
# on a stuck/yanked adapter and lets rx_loop return; the callback target must
# outlive that return and own its callbacks, or a late URB completion runs on a
# freed stack frame (use-after-free). Allocate AsyncRxShared on the heap, point
# cb/stop at owned copies, and leak the whole state when the drain is stuck so
# any late callback writes live memory. `sh` stays a reference so the rest of
# the ring is unchanged.
usb = root / 'upstream' / 'devourer' / 'src' / 'UsbTransport.cpp'
utext = usb.read_text(encoding='utf-8')
RX_STRUCT_OLD = NL.join([
    'struct AsyncRxShared {',
    '  const std::function<void(const uint8_t *, int)> *cb;',
    '  const std::function<bool()> *stop;',
])
RX_STRUCT_NEW = NL.join([
    'struct AsyncRxShared {',
    '  const std::function<void(const uint8_t *, int)> *cb;',
    '  const std::function<bool()> *stop;',
    '  /* Owned callback copies (windrop): the shared state is heap-owned and',
    '   * leaked on a stuck drain, so cb/stop must not dangle when the caller',
    '   * frame unwinds. cb/stop point at these. */',
    '  std::function<void(const uint8_t *, int)> cb_store;',
    '  std::function<bool()> stop_store;',
])
RX_ALLOC_OLD = '  AsyncRxShared sh{&on_data, &should_stop};' + NL
RX_ALLOC_NEW = NL.join([
    '  /* Heap-owned (windrop): a stuck/yanked drain leaks the URBs and keeps',
    '   * this state alive so late callbacks write live memory; cb/stop are',
    '   * owned copies, not pointers into the caller frame. */',
    '  auto sh_owner = std::make_unique<AsyncRxShared>();',
    '  sh_owner->cb_store = on_data;',
    '  sh_owner->stop_store = should_stop;',
    '  sh_owner->cb = &sh_owner->cb_store;',
    '  sh_owner->stop = &sh_owner->stop_store;',
    '  AsyncRxShared &sh = *sh_owner;',
    '',
])
RX_LEAK_OLD = '  const bool rx_stuck = sh.active > 0;' + NL
RX_LEAK_NEW = NL.join([
    '  const bool rx_stuck = sh.active > 0;',
    '  if (rx_stuck)',
    '    sh_owner.release(); /* keep the shared state alive for late URB callbacks */',
])
if 'sh_owner' in utext:
    print('UsbTransport.cpp: RX shared state already heap-owned')
else:
    for what, old in (('the AsyncRxShared struct', RX_STRUCT_OLD),
                      ('the RX shared allocation', RX_ALLOC_OLD),
                      ('the RX stuck leak', RX_LEAK_OLD)):
        if utext.count(old) != 1:
            sys.exit(f'UsbTransport.cpp: {what} moved; update patch-radio-usb.py')
    utext = (utext.replace(RX_STRUCT_OLD, RX_STRUCT_NEW)
                  .replace(RX_ALLOC_OLD, RX_ALLOC_NEW)
                  .replace(RX_LEAK_OLD, RX_LEAK_NEW))
    usb.write_text(utext, encoding='utf-8')
    print('UsbTransport.cpp: RX shared state heap-owned (leak-safe callbacks)')
