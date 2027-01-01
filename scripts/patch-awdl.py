# Applies windrop's changes to winawdl's awdld sources before they are built.
# Usage: python patch-awdl.py <winawdl folder>
#
# - awdl0 is retried when Wintun says it already exists (#30).  The service
#   restarts awdld whenever the radio restarts (a channel move, a Wi-Fi join),
#   and the old awdld is killed, so its Wintun adapter (same fixed GUID) can
#   still be on its way out when the new one asks for it.  CreateAdapter then
#   fails with ERROR_ALREADY_EXISTS (183) and awdld runs on without a host
#   interface: every AWDL data frame is dropped, so the iPhone sees the PC but
#   no AirDrop gets through until the next restart.  Waiting for the old one
#   to go fixes it; other errors fail at once, as before.
# - awdl0 IPv6 setup retries ERROR_NOT_FOUND across the IP Helper calls
#   while Windows attaches the stack to the new Wintun adapter.
# - Experimental high-throughput flags (-H for Apple AWDL TLV 12 Wi-Fi 6 HE80
#   capability on 5 GHz 80 MHz; -M <mtu> for Wintun MTU up to 1500, inspired by
#   YiHoooong/owly feat/windows-mtkradio, #65). Both stay off/1450 unless passed.
# - OWL RX safety fixes: bounded 512-entry A-MSDU frame output vector, exact
#   Ethernet frame allocation + write check, unconditional cleanup on partial
#   A-MSDU decode failure, malloc NULL checks, and initialized rssi/flags.
# - Apple N1 / iOS 26 unicast black-hole prevention & self-healing (#231):
#   Layer 1 cleans up Slave 5 GHz MIF/PSF/chanseq/sync/country formatting;
#   Layer 2 adds a conservative per-peer black-hole watchdog that hot-rotates
#   the AWDL MAC + Wintun IPv6 in place (zero driver/radio/Wintun restart,
#   -R opt-out) with a 2.5 s post-rotation PSF+MIF discovery burst.
# - OWL peer aging: a peer stays 10 s after its last Action or Data frame (was
#   2 s after its last Action frame, losing every frame both ways mid-transfer);
#   only peers heard in the last 2 s take part in the election.
#
# Idempotent; exits with an error when the source no longer matches.
import pathlib
import sys

root = pathlib.Path(sys.argv[1])


def patch_once(path: pathlib.Path, marker: str, old: str, new: str, label: str) -> None:
    text = path.read_text(encoding='utf-8')
    if marker in text:
        print(f'{path.name}: {label} already patched')
        return
    if text.count(old) != 1:
        sys.exit(f'{path.name}: anchor for {label} moved; update patch-awdl.py')
    path.write_text(text.replace(old, new, 1), encoding='utf-8')
    print(f'{path.name}: {label}')


# 1. host_if.c: retry CreateAdapter while previous awdld adapter is closing (#30)
host_if_c = root / 'awdl' / 'win' / 'host_if.c'
patch_once(
    host_if_c,
    'windrop (#30)',
    '\thost->adapter = host->api.CreateAdapter(ADAPTER_NAME, TUNNEL_TYPE, &adapter_guid);\n',
    '\n'.join([
        '\t/* windrop (#30): the previous awdld\'s adapter may still be going away. */',
        '\tfor (int tries = 0;; tries++) {',
        '\t\thost->adapter = host->api.CreateAdapter(ADAPTER_NAME, TUNNEL_TYPE, &adapter_guid);',
        '\t\tif (host->adapter || GetLastError() != ERROR_ALREADY_EXISTS || tries >= 40)',
        '\t\t\tbreak;',
        '\t\tSleep(250);',
        '\t}',
        '',
    ]),
    'awdl0 CreateAdapter retry',
)

# 2. host_if.h & host_if.c: configurable Wintun IPv6 MTU (-M 1500, default 1450)
host_if_h = root / 'awdl' / 'win' / 'host_if.h'
patch_once(
    host_if_h,
    'host_if_set_mtu',
    'struct host_if *host_if_open(const uint8_t address[16], char *error, size_t error_len);\n',
    '/* Optional experimental MTU override (clamped 1280..1500; default 1450). */\n'
    'void host_if_set_mtu(unsigned long mtu);\n'
    'struct host_if *host_if_open(const uint8_t address[16], char *error, size_t error_len);\n',
    'host_if_set_mtu declaration',
)
patch_once(
    host_if_c,
    'host_if_set_mtu',
    '#define HOST_MTU 1450\n',
    '#define HOST_MTU 1450\n'
    'static unsigned long host_mtu = HOST_MTU;\n'
    'void host_if_set_mtu(unsigned long mtu) {\n'
    '\tif (mtu < 1280) mtu = 1280;\n'
    '\tif (mtu > 1500) mtu = 1500;\n'
    '\thost_mtu = mtu;\n'
    '}\n',
    'host_if_set_mtu definition',
)
patch_once(
    host_if_c,
    'row.NlMtu = host_mtu;',
    '\trow.NlMtu = HOST_MTU;\n',
    '\trow.NlMtu = host_mtu;\n',
    'configure_ip6 uses host_mtu',
)

# 2b. Retry the complete IPv6 configuration while the stack attaches to awdl0.
patch_once(
    host_if_c,
    '#define STACK_WAIT_MS 10000',
    '#define STACK_WAIT_MS 3000\n',
    '#define STACK_WAIT_MS 10000\n',
    'awdl0 IPv6 retry deadline',
)
patch_once(
    host_if_c,
    'const char **api)',
    '/* The IPv6 stack attaches to a new adapter a moment after it is created. */\n'
    'static DWORD wait_for_ip6(const NET_LUID *luid, MIB_IPINTERFACE_ROW *row) {\n'
    '\tfor (int waited = 0;; waited += STACK_POLL_MS) {\n'
    '\t\tInitializeIpInterfaceEntry(row);\n'
    '\t\trow->Family = AF_INET6;\n'
    '\t\trow->InterfaceLuid = *luid;\n'
    '\t\tDWORD error = GetIpInterfaceEntry(row);\n'
    '\t\tif (error != ERROR_NOT_FOUND || waited >= STACK_WAIT_MS)\n'
    '\t\t\treturn error;\n'
    '\t\tSleep(STACK_POLL_MS);\n'
    '\t}\n'
    '}\n'
    '\n'
    'static DWORD configure_ip6(const struct host_if *host) {\n'
    '\tMIB_IPINTERFACE_ROW row;\n'
    '\tDWORD error = wait_for_ip6(&host->luid, &row);\n',
    'static DWORD configure_ip6(const struct host_if *host, const char **api) {\n'
    '\tMIB_IPINTERFACE_ROW row;\n'
    '\tInitializeIpInterfaceEntry(&row);\n'
    '\trow.Family = AF_INET6;\n'
    '\trow.InterfaceLuid = host->luid;\n'
    '\t*api = "GetIpInterfaceEntry";\n'
    '\tDWORD error = GetIpInterfaceEntry(&row);\n',
    'awdl0 IPv6 configuration uses a fresh interface entry',
)
patch_once(
    host_if_c,
    '*api = "SetIpInterfaceEntry";',
    '\terror = SetIpInterfaceEntry(&row);\n',
    '\t*api = "SetIpInterfaceEntry";\n'
    '\terror = SetIpInterfaceEntry(&row);\n',
    'awdl0 IPv6 interface settings stage',
)
patch_once(
    host_if_c,
    'configure_ip6_with_retry(',
    '\terror = CreateUnicastIpAddressEntry(&address);\n'
    '\treturn error == ERROR_OBJECT_ALREADY_EXISTS ? NO_ERROR : error;\n'
    '}\n',
    '\t*api = "CreateUnicastIpAddressEntry";\n'
    '\terror = CreateUnicastIpAddressEntry(&address);\n'
    '\treturn error == ERROR_OBJECT_ALREADY_EXISTS ? NO_ERROR : error;\n'
    '}\n'
    '\n'
    'static void log_ip6(const struct host_if *host, const char *api, DWORD error,\n'
    '\t\t    ULONGLONG started, const char *status) {\n'
    '\tNET_IFINDEX index = 0;\n'
    '\tif (ConvertInterfaceLuidToIndex(&host->luid, &index) != NO_ERROR)\n'
    '\t\tindex = 0;\n'
    '\tfprintf(stderr, "awdl0 IPv6 %s: %s (error %lu, LUID 0x%016llx, "\n'
    '\t\t"ifIndex %lu, elapsed %llu ms)\\n", api, status, error,\n'
    '\t\t(unsigned long long) host->luid.Value, (unsigned long) index,\n'
    '\t\t(unsigned long long) (GetTickCount64() - started));\n'
    '}\n'
    '\n'
    'static DWORD configure_ip6_with_retry(const struct host_if *host, ULONGLONG started) {\n'
    '\tconst char *api;\n'
    '\tconst char *last_retry_api = NULL;\n'
    '\tDWORD error = configure_ip6(host, &api);\n'
    '\twhile (error == ERROR_NOT_FOUND) {\n'
    '\t\tif (last_retry_api == NULL || strcmp(last_retry_api, api) != 0) {\n'
    '\t\t\tlog_ip6(host, api, error, started, "waiting for interface");\n'
    '\t\t\tlast_retry_api = api;\n'
    '\t\t}\n'
    '\t\tULONGLONG elapsed = GetTickCount64() - started;\n'
    '\t\tif (elapsed >= STACK_WAIT_MS)\n'
    '\t\t\tbreak;\n'
    '\t\tDWORD remaining = (DWORD) (STACK_WAIT_MS - elapsed);\n'
    '\t\tSleep(remaining < STACK_POLL_MS ? remaining : STACK_POLL_MS);\n'
    '\t\tif (GetTickCount64() - started >= STACK_WAIT_MS)\n'
    '\t\t\tbreak;\n'
    '\t\terror = configure_ip6(host, &api);\n'
    '\t}\n'
    '\tif (error != NO_ERROR)\n'
    '\t\tlog_ip6(host, api, error, started,\n'
    '\t\t\terror == ERROR_NOT_FOUND ? "retry deadline reached" : "failed");\n'
    '\telse if (last_retry_api)\n'
    '\t\tlog_ip6(host, api, error, started, "configured after retry");\n'
    '\treturn error;\n'
    '}\n',
    'awdl0 IPv6 configuration retry and diagnostics',
)
patch_once(
    host_if_c,
    'cannot register IPv6 address notifications',
    '\tDWORD code = configure_ip6(host);\n'
    '\tif (code == NO_ERROR)\n'
    '\t\tcode = NotifyUnicastIpAddressChange(AF_INET6, on_address_change, host, TRUE,\n'
    '\t\t\t\t\t\t    &host->address_watch);\n'
    '\tif (code != NO_ERROR)\n'
    '\t\treturn fail(host, error, error_len, "cannot configure IPv6 on the adapter", code);\n',
    '\tULONGLONG started = GetTickCount64();\n'
    '\tDWORD code = configure_ip6_with_retry(host, started);\n'
    '\tif (code != NO_ERROR)\n'
    '\t\treturn fail(host, error, error_len, "cannot configure IPv6 on the adapter", code);\n'
    '\tcode = NotifyUnicastIpAddressChange(AF_INET6, on_address_change, host, TRUE,\n'
    '\t\t\t\t\t    &host->address_watch);\n'
    '\tif (code != NO_ERROR) {\n'
    '\t\tlog_ip6(host, "NotifyUnicastIpAddressChange", code, started, "failed");\n'
    '\t\treturn fail(host, error, error_len, "cannot register IPv6 address notifications", code);\n'
    '\t}\n',
    'awdl0 IPv6 address notification diagnostics',
)

# 3. owl tx.c, frame_fixup.h, frame_fixup.c, frame_fixup_test.c:
#    - Emit HT Capabilities TLV (7) on BOTH PSF and MIF (Apple AWDL-6) with
#      Apple-compatible 5 GHz HT caps (0x016f, ampdu_params=0x13).
#    - Fix 2-stream HT TLV 7 wire corruption: expand 8-byte 1SS TLV to a valid
#      9-byte 2SS TLV (ff ff 00 00) instead of overwriting unknown2 in place.
#    - Clear SGI40 when short GI is disabled; advertise VHT RX LDPC + RX STBC 1.
#    - Optional experimental AWDL TLV 12 Wi-Fi 6 HE80 capability (-H).
owl_tx_c = root / 'upstream' / 'owl' / 'src' / 'tx.c'
patch_once(
    owl_tx_c,
    'ht_capabilities = htole16(0x016f)',
    '\t/* TODO extract capabilities from nl80211 (nl80211_band_attr) */\n'
    '\ttlv->ht_capabilities = htole16(0x11ce);\n'
    '\ttlv->ampdu_params = 0x1b;\n'
    '\ttlv->rx_mcs = 0xff; /* one stream, all MCS */\n',
    '\t/* Match Apple 5 GHz HT caps: RX LDPC, 40 MHz, SMPS off, SGI20/40, RX STBC 1, 3839B A-MSDU */\n'
    '\ttlv->ht_capabilities = htole16(0x016f);\n'
    '\ttlv->ampdu_params = 0x13;\n'
    '\ttlv->rx_mcs = 0xff; /* frame_fixup expands to 9-byte 2SS when -s 2 */\n',
    'owl tx.c Apple-compatible 5 GHz HT capabilities (0x016f, 0x13)',
)
patch_once(
    owl_tx_c,
    '/* Emit HT/VHT capabilities on both PSF and MIF (Apple AWDL-6) */',
    '\tif (type == AWDL_ACTION_MIF)\n'
    '\t\tptr += awdl_init_ht_capabilities_tlv(ptr, state);\n',
    '\t/* Emit HT/VHT capabilities on both PSF and MIF (Apple AWDL-6) */\n'
    '\tptr += awdl_init_ht_capabilities_tlv(ptr, state);\n',
    'owl tx.c emit HT TLV 7 on both PSF and MIF',
)

frame_fixup_h = root / 'awdl' / 'win' / 'frame_fixup.h'
frame_fixup_c = root / 'awdl' / 'win' / 'frame_fixup.c'
frame_fixup_test_c = root / 'awdl' / 'tests' / 'frame_fixup_test.c'
patch_once(
    frame_fixup_h,
    'frame_fixup_set_he',
    'void frame_fixup_announce(int two_streams, int short_guard_interval, int width_mhz);\n',
    'void frame_fixup_announce(int two_streams, int short_guard_interval, int width_mhz);\n'
    '/* Optional experimental Wi-Fi 6 HE80 flag in AWDL Data Path State TLV (12). */\n'
    'void frame_fixup_set_he(int enable);\n',
    'frame_fixup_set_he declaration',
)
patch_once(
    frame_fixup_c,
    'VHT_INFO_RX_LDPC',
    '#define VHT_INFO_MAX_AMPDU 0x03800000u\n'
    '#define VHT_INFO_SHORT_GI_80MHZ 0x00000020u\n',
    '#define VHT_INFO_MAX_AMPDU 0x03800000u\n'
    '#define VHT_INFO_RX_LDPC 0x00000010u\n'
    '#define VHT_INFO_SHORT_GI_80MHZ 0x00000020u\n'
    '#define VHT_INFO_RX_STBC_1 0x00000100u\n',
    'frame_fixup.c VHT RX LDPC & RX STBC 1 bits',
)
patch_once(
    frame_fixup_c,
    'announce_he',
    'static int announce_width_mhz = 20;\n',
    'static int announce_width_mhz = 20;\n'
    'static int announce_he;\n'
    '#define TLV_DATA_PATH_STATE 12\n'
    'void frame_fixup_set_he(int enable) {\n'
    '\tannounce_he = enable ? 1 : 0;\n'
    '}\n',
    'frame_fixup_set_he definition',
)
patch_once(
    frame_fixup_c,
    'VHT_INFO_RX_LDPC | VHT_INFO_RX_STBC_1',
    '\tunsigned info = VHT_INFO_MAX_AMPDU | (announce_short_gi ? VHT_INFO_SHORT_GI_80MHZ : 0);\n',
    '\tunsigned info = VHT_INFO_MAX_AMPDU | VHT_INFO_RX_LDPC | VHT_INFO_RX_STBC_1 |\n'
    '\t\t\t(announce_short_gi ? VHT_INFO_SHORT_GI_80MHZ : 0);\n',
    'frame_fixup.c VHT info 0x03800130 (LDPC + RX STBC 1 + SGI80 + 1MiB)',
)
patch_once(
    frame_fixup_c,
    'write_le16(frame + found + 1, 9u);',
    '\tif (announce_width_mhz < 40)\n'
    '\t\tannounced &= ~HT_CAPABILITIES_40MHZ;\n'
    '\tif (announce_short_gi)\n'
    '\t\tannounced |= HT_CAPABILITIES_SHORT_GI_20MHZ;\n'
    '\twrite_le16(caps, announced);\n'
    '\tif (announce_two_streams && value_len > HT_SECOND_STREAM_RATES_OFFSET)\n'
    '\t\tvalue[HT_SECOND_STREAM_RATES_OFFSET] = HT_ALL_RATES;\n',
    '\tif (announce_width_mhz < 40)\n'
    '\t\tannounced &= ~HT_CAPABILITIES_40MHZ;\n'
    '\tif (announce_short_gi)\n'
    '\t\tannounced |= HT_CAPABILITIES_SHORT_GI_20MHZ;\n'
    '\telse\n'
    '\t\tannounced &= ~(HT_CAPABILITIES_SHORT_GI_20MHZ | 0x0040u);\n'
    '\twrite_le16(caps, announced);\n'
    '\t/* Grow 8-byte 1SS HT TLV to valid 9-byte 2SS HT TLV (ff ff 00 00) instead\n'
    '\t * of overwriting unknown2 in place and leaving a truncated 1-byte trailer. */\n'
    '\tif (announce_two_streams) {\n'
    '\t\tif (value_len == 8 && length + 1 <= capacity) {\n'
    '\t\t\tint tlv_end = found + TLV_HEADER_LEN + value_len;\n'
    '\t\t\tmemmove(frame + tlv_end + 1, frame + tlv_end, (size_t) (length - tlv_end));\n'
    '\t\t\twrite_le16(frame + found + 1, 9u);\n'
    '\t\t\tvalue[5] = HT_ALL_RATES;\n'
    '\t\t\tvalue[6] = HT_ALL_RATES;\n'
    '\t\t\tvalue[7] = 0;\n'
    '\t\t\tvalue[8] = 0;\n'
    '\t\t\tlength += 1;\n'
    '\t\t\tend += 1;\n'
    '\t\t} else if (value_len >= 9) {\n'
    '\t\t\tvalue[5] = HT_ALL_RATES;\n'
    '\t\t\tvalue[6] = HT_ALL_RATES;\n'
    '\t\t}\n'
    '\t}\n',
    'frame_fixup.c 9-byte 2SS HT TLV growth and SGI40 clear',
)
patch_once(
    frame_fixup_c,
    'dp_val[14] |= 0x01u;',
    '\t/* Only a frame that ends on a TLV, as OWL\'s do, can take one more. */\n'
    '\tif (announce_width_mhz < 80 || fcs_len || end != length || length + VHT_TLV_LEN > capacity)\n'
    '\t\treturn length;\n'
    '\twrite_vht_tlv(frame + length);\n'
    '\treturn length + VHT_TLV_LEN;\n',
    '\t/* Experimental Wi-Fi 6 HE80 flag in Data Path State TLV (12): ext_flags |= 0x0100\n'
    '\t * (bit 0 of high byte at TLV value offset 14 when flags bit 0x8000 is set, #65). */\n'
    '\tif (announce_he && announce_width_mhz >= 80) {\n'
    '\t\tint dp = -1;\n'
    '\t\twalk_tlvs(frame, offset, length - fcs_len, TLV_DATA_PATH_STATE, &dp);\n'
    '\t\tif (dp >= 0) {\n'
    '\t\t\tint dp_len = (int) read_le16(frame + dp + 1);\n'
    '\t\t\tuint8_t *dp_val = frame + dp + TLV_HEADER_LEN;\n'
    '\t\t\tif (dp_len >= 15 && (read_le16(dp_val) & 0x8000u))\n'
    '\t\t\t\tdp_val[14] |= 0x01u;\n'
    '\t\t}\n'
    '\t}\n'
    '\t/* Only a frame that ends on a TLV, as OWL\'s do, can take one more. */\n'
    '\tif (announce_width_mhz < 80 || fcs_len || end != length || length + VHT_TLV_LEN > capacity)\n'
    '\t\treturn length;\n'
    '\twrite_vht_tlv(frame + length);\n'
    '\treturn length + VHT_TLV_LEN;\n',
    'TLV 12 HE80 ext_flags patch',
)
patch_once(
    frame_fixup_test_c,
    'expands to 9 bytes with 2-byte trailer',
    '\tsent = add(frame, start_frame(frame, 0), ht_tlv, sizeof(ht_tlv));\n'
    '\tframe_fixup_announce(1, 1, 20);\n'
    '\tframe_fixup_sent(frame, sent, sizeof(frame));\n'
    '\texpect(frame[caps] == 0xAC && frame[caps + 1] == 0x01,\n'
    '\t       "the short guard interval at 20 MHz can be announced");\n'
    '\texpect(frame[caps + 3] == 0xFF && frame[caps + 4] == 0xFF && frame[caps + 5] == 0,\n'
    '\t       "and so can the rates of a second stream");\n'
    '\n'
    '\tsent = add(frame, start_frame(frame, 0), ht_tlv, sizeof(ht_tlv));\n'
    '\tframe_fixup_announce(0, 0, 40);\n'
    '\texpect(frame_fixup_sent(frame, sent, sizeof(frame)) == sent && frame[caps] == 0xCE &&\n'
    '\t\t       frame[caps + 1] == 0x11,\n'
    '\t       "a radio tuned to 40 MHz keeps OWL\'s 40 MHz capabilities");\n'
    '\n'
    '\tstatic const uint8_t vht_two_streams[] = {17,\t14,   0, 191, 12,   0x20, 0x00, 0x80, 0x03,\n'
    '\t\t\t\t\t\t  0xFA, 0xFF, 0, 0,   0xFA, 0xFF, 0,\t0};\n'
    '\tsent = add(frame, start_frame(frame, 0), ht_tlv, sizeof(ht_tlv));\n'
    '\tframe_fixup_announce(1, 1, 80);\n'
    '\tint grown = frame_fixup_sent(frame, sent, sizeof(frame));\n'
    '\texpect(grown == sent + (int) sizeof(vht_two_streams) &&\n'
    '\t\t       memcmp(frame + sent, vht_two_streams, sizeof(vht_two_streams)) == 0,\n'
    '\t       "at 80 MHz the frame gains VHT capabilities for two streams");\n'
    '\texpect(frame[caps] == 0xEE && frame[caps + 1] == 0x11, "and keeps the 40 MHz ones");\n'
    '\n'
    '\tsent = add(frame, start_frame(frame, 0), ht_tlv, sizeof(ht_tlv));\n'
    '\tframe_fixup_announce(0, 0, 80);\n'
    '\tgrown = frame_fixup_sent(frame, sent, sizeof(frame));\n'
    '\texpect(grown == sent + 17 && frame[sent + 5] == 0x00 && frame[sent + 9] == 0xFE &&\n'
    '\t\t       frame[sent + 13] == 0xFE,\n'
    '\t       "one stream and the long guard interval are announced as such");\n',
    '\tsent = add(frame, start_frame(frame, 0), ht_tlv, sizeof(ht_tlv));\n'
    '\tframe_fixup_announce(1, 1, 20);\n'
    '\tint grown20 = frame_fixup_sent(frame, sent, sizeof(frame));\n'
    '\texpect(grown20 == sent + 1 && frame[caps - 4] == 9 && frame[caps - 3] == 0,\n'
    '\t       "2-stream HT TLV expands to 9 bytes with 2-byte trailer");\n'
    '\texpect(frame[caps] == 0xAC && frame[caps + 1] == 0x01,\n'
    '\t       "the short guard interval at 20 MHz can be announced");\n'
    '\texpect(frame[caps + 3] == 0xFF && frame[caps + 4] == 0xFF &&\n'
    '\t\t       frame[caps + 5] == 0 && frame[caps + 6] == 0,\n'
    '\t       "and so can the rates of a second stream");\n'
    '\n'
    '\tsent = add(frame, start_frame(frame, 0), ht_tlv, sizeof(ht_tlv));\n'
    '\tframe_fixup_announce(0, 0, 40);\n'
    '\texpect(frame_fixup_sent(frame, sent, sizeof(frame)) == sent && frame[caps] == 0x8E &&\n'
    '\t\t       frame[caps + 1] == 0x11,\n'
    '\t       "a radio tuned to 40 MHz keeps 40 MHz capabilities while clearing SGI40 when disabled");\n'
    '\n'
    '\tstatic const uint8_t vht_two_streams[] = {17,\t14,   0, 191, 12,   0x30, 0x01, 0x80, 0x03,\n'
    '\t\t\t\t\t\t  0xFA, 0xFF, 0, 0,   0xFA, 0xFF, 0,\t0};\n'
    '\tsent = add(frame, start_frame(frame, 0), ht_tlv, sizeof(ht_tlv));\n'
    '\tframe_fixup_announce(1, 1, 80);\n'
    '\tint grown = frame_fixup_sent(frame, sent, sizeof(frame));\n'
    '\texpect(grown == sent + 1 + (int) sizeof(vht_two_streams) &&\n'
    '\t\t       memcmp(frame + sent + 1, vht_two_streams, sizeof(vht_two_streams)) == 0,\n'
    '\t       "at 80 MHz the frame gains 9-byte 2SS HT TLV plus VHT LDPC/STBC capabilities");\n'
    '\texpect(frame[caps] == 0xEE && frame[caps + 1] == 0x11, "and keeps the 40 MHz ones");\n'
    '\n'
    '\t/* Mid-frame HT TLV followed by TLV 12 (Data Path State) + TLV 21 + HE80=1 */\n'
    '\tstatic const uint8_t dp_tlv[] = {12, 16, 0, 0x00, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x00};\n'
    '\tstatic const uint8_t tail_ver[] = {21, 2, 0, 0xA2, 0x02};\n'
    '\tsent = add(frame, start_frame(frame, 0), ht_tlv, sizeof(ht_tlv));\n'
    '\tint dp_start = sent;\n'
    '\tsent = add(frame, sent, dp_tlv, sizeof(dp_tlv));\n'
    '\tint ver_start = sent;\n'
    '\tsent = add(frame, sent, tail_ver, sizeof(tail_ver));\n'
    '\tframe_fixup_announce(1, 1, 80);\n'
    '\tframe_fixup_set_he(1);\n'
    '\tgrown = frame_fixup_sent(frame, sent, sizeof(frame));\n'
    '\tframe_fixup_set_he(0);\n'
    '\texpect(grown == sent + 1 + (int) sizeof(vht_two_streams) &&\n'
    '\t\t       frame[dp_start + 1] == 12 && frame[dp_start + 1 + 3 + 14] == 0x01 &&\n'
    '\t\t       memcmp(frame + ver_start + 1, tail_ver, sizeof(tail_ver)) == 0 &&\n'
    '\t\t       memcmp(frame + sent + 1, vht_two_streams, sizeof(vht_two_streams)) == 0,\n'
    '\t       "mid-frame 2SS HT growth shifts TLV 12/21 cleanly, sets HE80 bit, and appends VHT");\n'
    '\n'
    '\tsent = add(frame, start_frame(frame, 0), ht_tlv, sizeof(ht_tlv));\n'
    '\tframe_fixup_announce(0, 0, 80);\n'
    '\tgrown = frame_fixup_sent(frame, sent, sizeof(frame));\n'
    '\texpect(grown == sent + 17 && frame[sent + 5] == 0x10 && frame[sent + 6] == 0x01 &&\n'
    '\t\t       frame[sent + 9] == 0xFE && frame[sent + 13] == 0xFE,\n'
    '\t       "one stream and the long guard interval keep VHT LDPC/STBC without SGI80");\n',
    'frame_fixup_test.c verify 9-byte 2SS HT TLV, mid-frame shift + HE80, and VHT LDPC/STBC caps',
)

# 4. main.c: parse -H (HE80) and -M <mtu> CLI flags
main_c = root / 'awdl' / 'win' / 'main.c'
patch_once(
    main_c,
    'int enable_he = 0;',
    '\tint short_guard_interval = 1;\n'
    '\tint option;\n'
    '\twinawdl_join_segments(DEFAULT_JOIN_WAIT_US);\n'
    '\twhile ((option = getopt(argc, argv, "c:nrs:lj:v")) != -1) {\n',
    '\tint short_guard_interval = 1;\n'
    '\tint enable_he = 0;\n'
    '\tunsigned long host_mtu = 1450;\n'
    '\tint option;\n'
    '\twinawdl_join_segments(DEFAULT_JOIN_WAIT_US);\n'
    '\twhile ((option = getopt(argc, argv, "c:nrs:lj:HM:v")) != -1) {\n',
    'main.c getopt -H and -M',
)
patch_once(
    main_c,
    'option == \'H\'',
    '\t\t} else if (option == \'j\') {\n'
    '\t\t\twinawdl_join_segments(atoi(optarg));\n'
    '\t\t} else if (option == \'v\') {\n',
    '\t\t} else if (option == \'j\') {\n'
    '\t\t\twinawdl_join_segments(atoi(optarg));\n'
    '\t\t} else if (option == \'H\') {\n'
    '\t\t\tenable_he = 1;\n'
    '\t\t} else if (option == \'M\') {\n'
    '\t\t\thost_mtu = (unsigned long) atoi(optarg);\n'
    '\t\t\thost_if_set_mtu(host_mtu);\n'
    '\t\t} else if (option == \'v\') {\n',
    'main.c handle -H and -M',
)
patch_once(
    main_c,
    'frame_fixup_set_he(enable_he)',
    '\tframe_fixup_announce(streams == 2, short_guard_interval,\n'
    '\t\t\t     radio_client_width_mhz(winawdl_radio()));\n',
    '\tframe_fixup_announce(streams == 2, short_guard_interval,\n'
    '\t\t\t     radio_client_width_mhz(winawdl_radio()));\n'
    '\tframe_fixup_set_he(enable_he);\n'
    '\tif (enable_he || host_mtu != 1450)\n'
    '\t\tlog_info("experimental high-throughput: HE80=%d, MTU=%lu", enable_he, host_mtu);\n',
    'main.c apply HE80 and log high-throughput',
)

# 5. host_if.c: 8 MiB Wintun ring (2x default) to absorb bursty 500+ Mbit/s AWDL slots
patch_once(
    host_if_c,
    '#define RING_BYTES 0x800000',
    '#define RING_BYTES 0x400000\n',
    '#define RING_BYTES 0x800000 /* windrop: 8 MiB Wintun ring for bursty HE80 throughput */\n',
    'host_if.c 8 MiB Wintun ring',
)

# 5b. radio_client.h: raise RADIO_CLIENT_MAX_FRAME to 12800 so 8/12 KiB RX A-MSDUs pass through
radio_client_h = root / 'awdl' / 'win' / 'radio_client.h'
patch_once(
    radio_client_h,
    '#define RADIO_CLIENT_MAX_FRAME 12800',
    '#define RADIO_CLIENT_MAX_FRAME 4096\n',
    '#define RADIO_CLIENT_MAX_FRAME 12800 /* windrop: fit 8/12 KiB RX A-MSDUs + radiotap */\n',
    'radio_client.h 12800-byte RX A-MSDU frame buffer',
)

# 6. radio_client.c: lock-free shared-memory SPSC data plane (matches iwxradio/src/radio_shm.h)
#    plus 64 KiB buffered Named Pipe fallback for radios without SHM (e.g. RTL8852CE / MT7902).
radio_client_c = root / 'awdl' / 'win' / 'radio_client.c'
SHM_DEFS = '\n'.join([
    '#define SLOT_COUNT 2048',
    '#define PIPE_READ_BUF 65536',
    '#define RADIO_SHM_MAGIC 0x4E4B5348u',
    '#define RADIO_SHM_VERSION 1u',
    '#define RADIO_SHM_RING_SIZE (4u * 1024u * 1024u)',
    '#define RADIO_SHM_RING_MASK (RADIO_SHM_RING_SIZE - 1u)',
    '#define RADIO_LINK_CAP_SHM_GLOBAL 1u',
    '#define RADIO_LINK_CAP_SHM_LOCAL 2u',
    '',
    'struct radio_shm_ring {',
    '\tvolatile LONG write_pos;',
    '\tvolatile LONG pad0[15];',
    '\tvolatile LONG read_pos;',
    '\tvolatile LONG waiting;',
    '\tvolatile LONG pad1[14];',
    '\tuint8_t data[RADIO_SHM_RING_SIZE];',
    '};',
    '',
    'struct radio_shm_layout {',
    '\tuint32_t magic;',
    '\tuint32_t version;',
    '\tvolatile LONG epoch;',
    '\tvolatile LONG client_ready;',
    '\tuint32_t reserved[12];',
    '\tstruct radio_shm_ring rx;',
    '\tstruct radio_shm_ring tx;',
    '};',
    '_Static_assert(sizeof(struct radio_shm_ring) == 128u + RADIO_SHM_RING_SIZE, "shm ring ABI");',
    '_Static_assert(sizeof(struct radio_shm_layout) == 64u + 2u * sizeof(struct radio_shm_ring), "shm layout ABI");',
    '',
    'static void shm_write_bytes(uint8_t *ring, uint32_t pos, const uint8_t *src, uint32_t n) {',
    '\tuint32_t idx = pos & RADIO_SHM_RING_MASK;',
    '\tuint32_t first = RADIO_SHM_RING_SIZE - idx;',
    '\tif (first > n) first = n;',
    '\tmemcpy(ring + idx, src, first);',
    '\tif (n > first) memcpy(ring, src + first, n - first);',
    '}',
    '',
    'static void shm_read_bytes(const uint8_t *ring, uint32_t pos, uint8_t *dst, uint32_t n) {',
    '\tuint32_t idx = pos & RADIO_SHM_RING_MASK;',
    '\tuint32_t first = RADIO_SHM_RING_SIZE - idx;',
    '\tif (first > n) first = n;',
    '\tmemcpy(dst, ring + idx, first);',
    '\tif (n > first) memcpy(dst + first, ring, n - first);',
    '}',
    '',
])
patch_once(
    radio_client_c,
    'RADIO_SHM_MAGIC',
    '#define SLOT_COUNT 2048\n',
    SHM_DEFS,
    'radio_client.c SHM ring definitions',
)
patch_once(
    radio_client_c,
    'struct radio_shm_layout *shm;',
    '\tvolatile LONG closing;\n\tvoid (*on_disconnect)(void);\n};\n',
    '\tvolatile LONG closing;\n'
    '\tvoid (*on_disconnect)(void);\n'
    '\tuint8_t *pipe_buf;\n'
    '\tDWORD pipe_pos, pipe_len;\n'
    '\tHANDLE shm_map;\n'
    '\tHANDLE shm_rx_event;\n'
    '\tHANDLE shm_tx_event;\n'
    '\tstruct radio_shm_layout *shm;\n'
    '};\n',
    'radio_client.c SHM & pipe buffer fields',
)
patch_once(
    radio_client_c,
    'client->pipe_buf',
    'static BOOL read_exact(struct radio_client *client, void *data, DWORD length) {\n'
    '\tuint8_t *bytes = data;\n'
    '\twhile (length > 0) {\n'
    '\t\tOVERLAPPED io = {.hEvent = client->read_done};\n'
    '\t\tDWORD got = 0;\n'
    '\t\tBOOL started = ReadFile(client->pipe, bytes, length, &got, &io);\n'
    '\t\tif (!finish(client, &io, started, &got) || got == 0)\n'
    '\t\t\treturn FALSE;\n'
    '\t\tbytes += got;\n'
    '\t\tlength -= got;\n'
    '\t}\n'
    '\treturn TRUE;\n'
    '}\n',
    'static BOOL read_exact(struct radio_client *client, void *data, DWORD length) {\n'
    '\tuint8_t *bytes = data;\n'
    '\twhile (length > 0) {\n'
    '\t\tif (client->pipe_pos == client->pipe_len) {\n'
    '\t\t\tOVERLAPPED io = {.hEvent = client->read_done};\n'
    '\t\t\tDWORD got = 0;\n'
    '\t\t\tBOOL started = ReadFile(client->pipe, client->pipe_buf, PIPE_READ_BUF, &got, &io);\n'
    '\t\t\tif (!finish(client, &io, started, &got) || got == 0)\n'
    '\t\t\t\treturn FALSE;\n'
    '\t\t\tclient->pipe_pos = 0;\n'
    '\t\t\tclient->pipe_len = got;\n'
    '\t\t}\n'
    '\t\tDWORD avail = client->pipe_len - client->pipe_pos;\n'
    '\t\tDWORD step = length < avail ? length : avail;\n'
    '\t\tmemcpy(bytes, client->pipe_buf + client->pipe_pos, step);\n'
    '\t\tclient->pipe_pos += step;\n'
    '\t\tbytes += step;\n'
    '\t\tlength -= step;\n'
    '\t}\n'
    '\treturn TRUE;\n'
    '}\n'
    '\n'
    'static void try_open_shm(struct radio_client *client, uint8_t cap) {\n'
    '\tconst char *map_name = (cap & RADIO_LINK_CAP_SHM_GLOBAL) ? "Global\\\\windrop-radio-shm-v1"\n'
    '\t                     : (cap & RADIO_LINK_CAP_SHM_LOCAL)  ? "Local\\\\windrop-radio-shm-v1" : NULL;\n'
    '\tconst char *rx_name  = (cap & RADIO_LINK_CAP_SHM_GLOBAL) ? "Global\\\\windrop-radio-shm-rx-v1"\n'
    '\t                     : "Local\\\\windrop-radio-shm-rx-v1";\n'
    '\tconst char *tx_name  = (cap & RADIO_LINK_CAP_SHM_GLOBAL) ? "Global\\\\windrop-radio-shm-tx-v1"\n'
    '\t                     : "Local\\\\windrop-radio-shm-tx-v1";\n'
    '\tif (!map_name)\n'
    '\t\treturn;\n'
    '\tHANDLE map = OpenFileMappingA(FILE_MAP_ALL_ACCESS, FALSE, map_name);\n'
    '\tif (!map)\n'
    '\t\treturn;\n'
    '\tstruct radio_shm_layout *shm =\n'
    '\t    MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, sizeof(struct radio_shm_layout));\n'
    '\tif (!shm || shm->magic != RADIO_SHM_MAGIC || shm->version != RADIO_SHM_VERSION) {\n'
    '\t\tif (shm) UnmapViewOfFile(shm);\n'
    '\t\tCloseHandle(map);\n'
    '\t\treturn;\n'
    '\t}\n'
    '\tHANDLE rx_ev = OpenEventA(SYNCHRONIZE | EVENT_MODIFY_STATE, FALSE, rx_name);\n'
    '\tHANDLE tx_ev = OpenEventA(SYNCHRONIZE | EVENT_MODIFY_STATE, FALSE, tx_name);\n'
    '\tif (!rx_ev || !tx_ev) {\n'
    '\t\tif (rx_ev) CloseHandle(rx_ev);\n'
    '\t\tif (tx_ev) CloseHandle(tx_ev);\n'
    '\t\tUnmapViewOfFile(shm);\n'
    '\t\tCloseHandle(map);\n'
    '\t\treturn;\n'
    '\t}\n'
    '\tclient->shm_map = map;\n'
    '\tclient->shm_rx_event = rx_ev;\n'
    '\tclient->shm_tx_event = tx_ev;\n'
    '\tclient->shm = shm;\n'
    '\tEnterCriticalSection(&client->queue_lock);\n'
    '\tif (client->count == 0 && client->slots) {\n'
    '\t\tfree(client->slots);\n'
    '\t\tclient->slots = NULL;\n'
    '\t}\n'
    '\tLeaveCriticalSection(&client->queue_lock);\n'
    '\tInterlockedExchange(&shm->rx.waiting, 1);\n'
    '\tMemoryBarrier();\n'
    '\tInterlockedExchange(&shm->client_ready, 1);\n'
    '\tlog_info("radio data plane: zero-pipe shared-memory rings active (4 MiB RX + 4 MiB TX)");\n'
    '}\n',
    'radio_client.c buffered pipe read + try_open_shm',
)
patch_once(
    radio_client_c,
    'try_open_shm(client, hello->reserved[0]);',
    '\t\tif (header.type == RADIO_LINK_RX) {\n'
    '\t\t\tqueue_frame(client, payload, header.length);\n'
    '\t\t} else if (header.type == RADIO_LINK_HELLO &&\n'
    '\t\t\t   header.length == sizeof(struct radio_link_hello)) {\n'
    '\t\t\tconst struct radio_link_hello *hello = (const void *) payload;\n'
    '\t\t\tclient->version = hello->version;\n'
    '\t\t\tclient->channel = hello->channel;\n'
    '\t\t\tclient->width_mhz = hello->width_mhz;\n'
    '\t\t\tSetEvent(client->hello_event);\n',
    '\t\tif (header.type == RADIO_LINK_RX) {\n'
    '\t\t\tif (!client->shm && client->slots)\n'
    '\t\t\t\tqueue_frame(client, payload, header.length);\n'
    '\t\t} else if (header.type == RADIO_LINK_HELLO &&\n'
    '\t\t\t   header.length == sizeof(struct radio_link_hello)) {\n'
    '\t\t\tconst struct radio_link_hello *hello = (const void *) payload;\n'
    '\t\t\tclient->version = hello->version;\n'
    '\t\t\tclient->channel = hello->channel;\n'
    '\t\t\tclient->width_mhz = hello->width_mhz;\n'
    '\t\t\ttry_open_shm(client, hello->reserved[0]);\n'
    '\t\t\tSetEvent(client->hello_event);\n',
    'radio_client.c negotiate SHM on HELLO',
)
patch_once(
    radio_client_c,
    'client->pipe_buf = malloc(PIPE_READ_BUF);',
    '\tclient->slots = calloc(SLOT_COUNT, sizeof(*client->slots));\n',
    '\tclient->slots = calloc(SLOT_COUNT, sizeof(*client->slots));\n'
    '\tclient->pipe_buf = malloc(PIPE_READ_BUF);\n',
    'radio_client.c allocate pipe_buf',
)
patch_once(
    radio_client_c,
    'if (client->shm)',
    '\tfree(client->slots);\n\tfree(client);\n',
    '\tif (client->shm) {\n'
    '\t\tInterlockedExchange(&client->shm->client_ready, 0);\n'
    '\t\tUnmapViewOfFile(client->shm);\n'
    '\t}\n'
    '\tif (client->shm_map) CloseHandle(client->shm_map);\n'
    '\tif (client->shm_rx_event) CloseHandle(client->shm_rx_event);\n'
    '\tif (client->shm_tx_event) CloseHandle(client->shm_tx_event);\n'
    '\tfree(client->pipe_buf);\n'
    '\tfree(client->slots);\n'
    '\tfree(client);\n',
    'radio_client.c close SHM handles',
)
patch_once(
    radio_client_c,
    'client->shm_rx_event ? client->shm_rx_event',
    'void *radio_client_rx_event(const struct radio_client *client) {\n'
    '\treturn client->rx_event;\n'
    '}\n',
    'void *radio_client_rx_event(const struct radio_client *client) {\n'
    '\treturn client->shm_rx_event ? client->shm_rx_event : client->rx_event;\n'
    '}\n',
    'radio_client.c return SHM rx_event',
)
patch_once(
    radio_client_c,
    'shm_pop_rx',
    'int radio_client_pop(struct radio_client *client, uint8_t *frame) {\n'
    '\tint length = 0;\n'
    '\tEnterCriticalSection(&client->queue_lock);\n'
    '\tif (client->count > 0) {\n'
    '\t\tconst struct slot *slot = &client->slots[client->head];\n'
    '\t\tlength = slot->length;\n'
    '\t\tmemcpy(frame, slot->frame, (size_t) length);\n'
    '\t\tclient->head = (client->head + 1) % SLOT_COUNT;\n'
    '\t\tclient->count--;\n'
    '\t}\n'
    '\tLeaveCriticalSection(&client->queue_lock);\n'
    '\treturn length;\n'
    '}\n'
    '\n'
    'int radio_client_has_frame(struct radio_client *client) {\n'
    '\tEnterCriticalSection(&client->queue_lock);\n'
    '\tint waiting = client->count > 0;\n'
    '\tLeaveCriticalSection(&client->queue_lock);\n'
    '\treturn waiting;\n'
    '}\n'
    '\n'
    'int radio_client_send(struct radio_client *client, uint16_t type, const uint8_t *payload,\n'
    '\t\t      uint32_t length) {\n',
    'static int shm_pop_rx(struct radio_client *client, uint8_t *frame) {\n'
    '\tstruct radio_shm_ring *ring = &client->shm->rx;\n'
    '\tfor (int attempt = 0; attempt < 2; attempt++) {\n'
    '\t\tuint32_t r = (uint32_t) ring->read_pos;\n'
    '\t\tuint32_t w = (uint32_t) InterlockedCompareExchange(&ring->write_pos, 0, 0);\n'
    '\t\tif (w == r) {\n'
    '\t\t\tif (attempt == 0) {\n'
    '\t\t\t\tResetEvent(client->shm_rx_event);\n'
    '\t\t\t\tInterlockedExchange(&ring->waiting, 1);\n'
    '\t\t\t\tMemoryBarrier();\n'
    '\t\t\t\tcontinue;\n'
    '\t\t\t}\n'
    '\t\t\treturn 0;\n'
    '\t\t}\n'
    '\t\tif (attempt == 1) {\n'
    '\t\t\tInterlockedExchange(&ring->waiting, 0);\n'
    '\t\t\tSetEvent(client->shm_rx_event);\n'
    '\t\t}\n'
    '\t\tMemoryBarrier();\n'
    '\t\tuint32_t len = 0;\n'
    '\t\tshm_read_bytes(ring->data, r, (uint8_t *) &len, 4u);\n'
    '\t\tuint32_t total = (4u + len + 3u) & ~3u;\n'
    '\t\tif (len == 0 || len > RADIO_CLIENT_MAX_FRAME || (w - r) < total) {\n'
    '\t\t\tInterlockedExchange(&ring->read_pos, (LONG) w);\n'
    '\t\t\treturn 0;\n'
    '\t\t}\n'
    '\t\tshm_read_bytes(ring->data, r + 4u, frame, len);\n'
    '\t\tMemoryBarrier();\n'
    '\t\tInterlockedExchange(&ring->read_pos, (LONG) (r + total));\n'
    '\t\treturn (int) len;\n'
    '\t}\n'
    '\treturn 0;\n'
    '}\n'
    '\n'
    'int radio_client_pop(struct radio_client *client, uint8_t *frame) {\n'
    '\tif (client->shm)\n'
    '\t\treturn shm_pop_rx(client, frame);\n'
    '\tint length = 0;\n'
    '\tEnterCriticalSection(&client->queue_lock);\n'
    '\tif (client->count > 0) {\n'
    '\t\tconst struct slot *slot = &client->slots[client->head];\n'
    '\t\tlength = slot->length;\n'
    '\t\tmemcpy(frame, slot->frame, (size_t) length);\n'
    '\t\tclient->head = (client->head + 1) % SLOT_COUNT;\n'
    '\t\tclient->count--;\n'
    '\t}\n'
    '\tLeaveCriticalSection(&client->queue_lock);\n'
    '\treturn length;\n'
    '}\n'
    '\n'
    'int radio_client_has_frame(struct radio_client *client) {\n'
    '\tif (client->shm) {\n'
    '\t\tstruct radio_shm_ring *ring = &client->shm->rx;\n'
    '\t\treturn (uint32_t) InterlockedCompareExchange(&ring->write_pos, 0, 0) !=\n'
    '\t\t       (uint32_t) ring->read_pos;\n'
    '\t}\n'
    '\tEnterCriticalSection(&client->queue_lock);\n'
    '\tint waiting = client->count > 0;\n'
    '\tLeaveCriticalSection(&client->queue_lock);\n'
    '\treturn waiting;\n'
    '}\n'
    '\n'
    'int radio_client_send(struct radio_client *client, uint16_t type, const uint8_t *payload,\n'
    '\t\t      uint32_t length) {\n'
    '\tif (type == RADIO_LINK_TX && client->shm && length > 0 && length <= RADIO_LINK_MAX_PAYLOAD) {\n'
    '\t\tstruct radio_shm_ring *ring = &client->shm->tx;\n'
    '\t\tuint32_t total = (4u + length + 3u) & ~3u;\n'
    '\t\tfor (int spins = 0; spins < 2000; spins++) {\n'
    '\t\t\tuint32_t w = (uint32_t) ring->write_pos;\n'
    '\t\t\tuint32_t r = (uint32_t) InterlockedCompareExchange(&ring->read_pos, 0, 0);\n'
    '\t\t\tif (RADIO_SHM_RING_SIZE - (w - r) >= total) {\n'
    '\t\t\t\tshm_write_bytes(ring->data, w, (const uint8_t *) &length, 4u);\n'
    '\t\t\t\tshm_write_bytes(ring->data, w + 4u, payload, length);\n'
    '\t\t\t\tMemoryBarrier();\n'
    '\t\t\t\tInterlockedExchange(&ring->write_pos, (LONG) (w + total));\n'
    '\t\t\t\tif (client->shm_tx_event && InterlockedCompareExchange(&ring->waiting, 0, 1) == 1)\n'
    '\t\t\t\t\tSetEvent(client->shm_tx_event);\n'
    '\t\t\t\treturn 0;\n'
    '\t\t\t}\n'
    '\t\t\tYieldProcessor();\n'
    '\t\t}\n'
    '\t\treturn 0; /* ring full under stall: drop rather than block AWDL sync */\n'
    '\t}\n',
    'radio_client.c lock-free SHM RX pop + TX push',
)

# 7. ev_win.c: fair poll all ready I/O handles after WaitForMultipleObjects so a
#    persistently signaled manual-reset shm_rx_event never starves host_fd (TCP ACKs!).
ev_win_c = root / 'awdl' / 'win' / 'ev_win.c'
patch_once(
    ev_win_c,
    'Fair poll: never starve later handles',
    '\tDWORD result = WaitForMultipleObjects(count, handles, FALSE, INFINITE);\n'
    '\tDWORD index = result - WAIT_OBJECT_0;\n'
    '\tif (index < count && watchers[index])\n'
    '\t\tev_feed_event(loop, watchers[index], EV_READ);\n',
    '\tDWORD result = WaitForMultipleObjects(count, handles, FALSE, INFINITE);\n'
    '\tDWORD index = result - WAIT_OBJECT_0;\n'
    '\tif (index < count && watchers[index])\n'
    '\t\tev_feed_event(loop, watchers[index], EV_READ);\n'
    '\t/* Fair poll: never starve later handles (e.g. host_fd TCP ACKs) behind\n'
    '\t * a persistently signaled manual-reset SHM RX event. */\n'
    '\tfor (DWORD i = index + 1; i < count; i++) {\n'
    '\t\tif (watchers[i] && WaitForSingleObject(handles[i], 0) == WAIT_OBJECT_0)\n'
    '\t\t\tev_feed_event(loop, watchers[i], EV_READ);\n'
    '\t}\n',
    'ev_win.c fair poll all ready handles',
)

# 8. io_win.c: batch up to 32 RX frames per pcap_dispatch call (32x fewer kernel
#    WaitForMultipleObjects + SetWaitableTimer syscalls during high-rate RX bursts).
io_win_c = root / 'awdl' / 'win' / 'io_win.c'
patch_once(
    io_win_c,
    'int handled = 0;',
    'int pcap_dispatch(pcap_t *handle, int count, pcap_handler callback, unsigned char *user) {\n'
    '\t(void) count;\n'
    '\tstatic uint8_t frame[RADIO_CLIENT_MAX_FRAME];\n'
    '\tint length = radio_client_pop(handle->radio, frame);\n'
    '\tif (length == 0 && merge.length) {\n'
    '\t\t/* The queue is empty, but the rest of an aggregate may still be\n'
    '\t\t * on its way from the radio. */\n'
    '\t\tif (frame_before_delivery())\n'
    '\t\t\tlength = radio_client_pop(handle->radio, frame);\n'
    '\t\telse\n'
    '\t\t\tdeliver_joined();\n'
    '\t}\n'
    '\tif (length == 0)\n'
    '\t\treturn 0;\n'
    '\tjoining.last_frame_us = now_us();\n'
    '\tlength = frame_fixup_received(frame, length);\n'
    '\tstatic uint8_t announced[SERVICE_BRIDGE_MAX_PACKET];\n'
    '\tint announced_len = service_bridge_packet(frame, length, announced);\n'
    '\tif (announced_len && host)\n'
    '\t\thost_if_write(host, announced, announced_len);\n'
    '\tstruct pcap_pkthdr header = {.caplen = (uint32_t) length, .len = (uint32_t) length};\n'
    '\tcallback(user, &header, frame);\n'
    '\treturn 1;\n'
    '}\n',
    'int pcap_dispatch(pcap_t *handle, int count, pcap_handler callback, unsigned char *user) {\n'
    '\t(void) count;\n'
    '\tstatic uint8_t frame[RADIO_CLIENT_MAX_FRAME];\n'
    '\tstatic uint8_t announced[SERVICE_BRIDGE_MAX_PACKET];\n'
    '\tint handled = 0;\n'
    '\twhile (handled < 32) {\n'
    '\t\tint length = radio_client_pop(handle->radio, frame);\n'
    '\t\tif (length == 0 && merge.length) {\n'
    '\t\t\t/* The queue is empty, but the rest of an aggregate may still be\n'
    '\t\t\t * on its way from the radio. */\n'
    '\t\t\tif (frame_before_delivery())\n'
    '\t\t\t\tlength = radio_client_pop(handle->radio, frame);\n'
    '\t\t\telse\n'
    '\t\t\t\tdeliver_joined();\n'
    '\t\t}\n'
    '\t\tif (length == 0)\n'
    '\t\t\tbreak;\n'
    '\t\tjoining.last_frame_us = now_us();\n'
    '\t\tlength = frame_fixup_received(frame, length);\n'
    '\t\tint announced_len = service_bridge_packet(frame, length, announced);\n'
    '\t\tif (announced_len && host)\n'
    '\t\t\thost_if_write(host, announced, announced_len);\n'
    '\t\tstruct pcap_pkthdr header = {.caplen = (uint32_t) length, .len = (uint32_t) length};\n'
    '\t\tcallback(user, &header, frame);\n'
    '\t\thandled++;\n'
    '\t}\n'
    '\treturn handled;\n'
    '}\n',
    'io_win.c batch up to 32 RX frames per pcap_dispatch',
)

# 9. upstream/owl/src/rx.c: strip optional +HTC control field and unwrap Apple
#    RFC 1042-encapsulated 802.3 A-MSDU subframes (#30, #66, #87, #88).
owl_rx_c = root / 'upstream' / 'owl' / 'src' / 'rx.c'
patch_once(
    owl_rx_c,
    'windrop (#30, #66): +HTC control field',
    '\t\tcase IEEE80211_FTYPE_DATA | IEEE80211_STYPE_DATA | IEEE80211_STYPE_QOS_DATA:\n'
    '\t\t\tREAD_LE16(frame, 0, &qosc);\n'
    '\t\t\tBUF_STRIP(frame, IEEE80211_QOS_CTL_LEN);\n',
    '\t\tcase IEEE80211_FTYPE_DATA | IEEE80211_STYPE_DATA | IEEE80211_STYPE_QOS_DATA:\n'
    '\t\t\tREAD_LE16(frame, 0, &qosc);\n'
    '\t\t\tBUF_STRIP(frame, IEEE80211_QOS_CTL_LEN);\n'
    '\t\t\tif (fc & 0x8000u) /* windrop (#30, #66): +HTC control field */\n'
    '\t\t\t\tBUF_STRIP(frame, 4);\n',
    'owl rx.c strip +HTC control field when Order bit set',
)
patch_once(
    owl_rx_c,
    'windrop (#30, #66, v2): iOS/iPadOS/macOS TX A-MSDU',
    '\tif (!awdl_valid_llc_header(frame))\n'
    '\t\treturn RX_UNEXPECTED_FORMAT;\n',
    '\t/* windrop (#30, #66, v2): iOS/iPadOS/macOS TX A-MSDU bridge converter wraps\n'
    '\t * inner 802.3 AWDL length (< 0x0600) in an extra 8-byte RFC 1042 LLC/SNAP\n'
    '\t * header (aa aa 03 00 00 00 <be16 len>) ahead of AWDL\'s aa aa 03 00 17 f2 08 00\n'
    '\t * (PID 0x0800, big-endian). v1 compared the PID as 00 08 and never matched, so\n'
    '\t * these frames were still dropped. Unwrap any inner LLC/SNAP header; the\n'
    '\t * check below then logs what is really inside if it is not AWDL\'s. */\n'
    '\tif (buf_len(frame) >= 16 && buf_data(frame)[4] == 0x00 && buf_data(frame)[5] == 0x00 &&\n'
    '\t    buf_data(frame)[0] == 0xaa && buf_data(frame)[1] == 0xaa &&\n'
    '\t    buf_data(frame)[2] == 0x03 && buf_data(frame)[3] == 0x00) {\n'
    '\t\tuint16_t inner_len = ((uint16_t) buf_data(frame)[6] << 8) | buf_data(frame)[7];\n'
    '\t\tif (inner_len >= 16 && inner_len < 0x0600 && 8 + (int) inner_len <= buf_len(frame)) {\n'
    '\t\t\t/* The wrapped 802.3 frame is either the bare LLC part or a whole one\n'
    '\t\t\t * (DA, SA, length, then LLC); take whichever carries an LLC header. */\n'
    '\t\t\tint skip = !memcmp(buf_data(frame) + 8, "\\xaa\\xaa\\x03", 3) ? 8\n'
    '\t\t\t         : (inner_len >= 30 && !memcmp(buf_data(frame) + 22, "\\xaa\\xaa\\x03", 3)) ? 22 : 0;\n'
    '\t\t\tif (skip) {\n'
    '\t\t\t\tint keep = (int) inner_len - (skip - 8);\n'
    '\t\t\t\tbuf_strip(frame, skip);\n'
    '\t\t\t\tif (buf_len(frame) > keep)\n'
    '\t\t\t\t\tbuf_take(frame, buf_len(frame) - keep);\n'
    '\t\t\t}\n'
    '\t\t}\n'
    '\t}\n'
    '\tif (!awdl_valid_llc_header(frame)) {\n'
    '\t\t/* windrop (#30): the first bytes of a few frames we still cannot read,\n'
    '\t\t * so the next diagnostic report shows what the peer really sends. */\n'
    '\t\tstatic int dumped;\n'
    '\t\tif (dumped < 8) {\n'
    '\t\t\tchar hex[3 * 32 + 1] = "";\n'
    '\t\t\tint n = buf_len(frame) < 32 ? buf_len(frame) : 32;\n'
    '\t\t\tfor (int i = 0; i < n; i++) {\n'
    '\t\t\t\thex[3 * i] = "0123456789abcdef"[buf_data(frame)[i] >> 4];\n'
    '\t\t\t\thex[3 * i + 1] = "0123456789abcdef"[buf_data(frame)[i] & 15];\n'
    '\t\t\t\thex[3 * i + 2] = \' \';\n'
    '\t\t\t\thex[3 * i + 3] = 0;\n'
    '\t\t\t}\n'
    '\t\t\tlog_warn("llc: unreadable data frame %d/8 from %s, %d bytes: %s", ++dumped, ether_ntoa(src), buf_len(frame), hex);\n'
    '\t\t}\n'
    '\t\treturn RX_UNEXPECTED_FORMAT;\n'
    '\t}\n',
    'owl rx.c unwrap RFC 1042-encapsulated 802.3 AWDL A-MSDU subframes',
)

# 10. upstream/owl: RX A-MSDU bounds checking, exact-sized Ethernet allocation,
#     unconditional cleanup on partial A-MSDU errors, malloc NULL checks, and
#     initialized rssi/flags in awdl_rx().
owl_wire_c = root / 'upstream' / 'owl' / 'src' / 'wire.c'
owl_rx_h = root / 'upstream' / 'owl' / 'src' / 'rx.h'
owl_core_c = root / 'upstream' / 'owl' / 'daemon' / 'core.c'

patch_once(
    owl_wire_c,
    'if (!buf->data && len)',
    'struct buf *buf_new_owned(int len) {\n'
    '\tif (len < 0)\n'
    '\t\treturn NULL;\n'
    '\tstruct buf *buf = (struct buf *) malloc(sizeof(struct buf));\n'
    '\tbuf->data = (uint8_t *) malloc(len);\n'
    '\tbuf->orig = buf->data;\n'
    '\tbuf->len = len;\n'
    '\tbuf->owned = 1;\n'
    '\treturn buf;\n'
    '}\n'
    '\n'
    'const struct buf *buf_new_const(const uint8_t *data, int len) {\n'
    '\tif (len < 0)\n'
    '\t\treturn NULL;\n'
    '\tstruct buf *buf = (struct buf *) malloc(sizeof(struct buf));\n',
    'struct buf *buf_new_owned(int len) {\n'
    '\tif (len < 0)\n'
    '\t\treturn NULL;\n'
    '\tstruct buf *buf = (struct buf *) malloc(sizeof(struct buf));\n'
    '\tif (!buf)\n'
    '\t\treturn NULL;\n'
    '\tbuf->data = (uint8_t *) malloc(len);\n'
    '\tif (!buf->data && len) {\n'
    '\t\tfree(buf);\n'
    '\t\treturn NULL;\n'
    '\t}\n'
    '\tbuf->orig = buf->data;\n'
    '\tbuf->len = len;\n'
    '\tbuf->owned = 1;\n'
    '\treturn buf;\n'
    '}\n'
    '\n'
    'const struct buf *buf_new_const(const uint8_t *data, int len) {\n'
    '\tif (len < 0)\n'
    '\t\treturn NULL;\n'
    '\tstruct buf *buf = (struct buf *) malloc(sizeof(struct buf));\n'
    '\tif (!buf)\n'
    '\t\treturn NULL;\n',
    'owl wire.c NULL checks in buf_new_owned/buf_new_const',
)

patch_once(
    owl_rx_h,
    'struct awdl_rx_frames',
    'int awdl_rx_data(const struct buf *frame, struct buf ***out,\n'
    '                 const struct ether_addr *src, const struct ether_addr *dst, struct awdl_state *state);\n'
    '\n'
    'int awdl_rx_data_amsdu(const struct buf *frame, struct buf ***out,\n'
    '                       const struct ether_addr *src, const struct ether_addr *dst, struct awdl_state *state);\n'
    '\n'
    '/** @brief Receive and process AWDL action and data frame\n'
    ' *\n'
    ' * @param frame input frame\n'
    ' * @param data if {@code frame} points to a valid AWDL data frame, will point to converted Ethernet frame after function returns\n'
    ' * @param state\n'
    ' * @return RX_OK\n'
    ' */\n'
    'int awdl_rx(const struct buf *frame, struct buf ***data_frames, struct awdl_state *state);\n',
    'struct awdl_rx_frames {\n'
    '\tstruct buf **next;\n'
    '\tstruct buf **end;\n'
    '};\n'
    '\n'
    'int awdl_rx_data(const struct buf *frame, struct awdl_rx_frames *out,\n'
    '                 const struct ether_addr *src, const struct ether_addr *dst, struct awdl_state *state);\n'
    '\n'
    'int awdl_rx_data_amsdu(const struct buf *frame, struct awdl_rx_frames *out,\n'
    '                       const struct ether_addr *src, const struct ether_addr *dst, struct awdl_state *state);\n'
    '\n'
    '/** @brief Receive and process AWDL action and data frame\n'
    ' *\n'
    ' * @param frame input frame\n'
    ' * @param data_frames output Ethernet frames in [next, end). The caller frees each\n'
    ' *        appended frame, including when a later A-MSDU subframe fails to decode.\n'
    ' * @param state\n'
    ' * @return RX_OK\n'
    ' */\n'
    'int awdl_rx(const struct buf *frame, struct awdl_rx_frames *data_frames, struct awdl_state *state);\n',
    'owl rx.h bounded struct awdl_rx_frames output',
)

patch_once(
    owl_rx_c,
    'if (!tlv_buf)\n\t\t\treturn RX_UNEXPECTED_VALUE;',
    '\twhile ((len = read_tlv(frame, 0, &tlv_type, &tlv_len, &tlv_value)) > 0) {\n'
    '\t\tconst struct buf *tlv_buf = buf_new_const(tlv_value, tlv_len);\n',
    '\twhile ((len = read_tlv(frame, 0, &tlv_type, &tlv_len, &tlv_value)) > 0) {\n'
    '\t\tconst struct buf *tlv_buf = buf_new_const(tlv_value, tlv_len);\n'
    '\t\tif (!tlv_buf)\n'
    '\t\t\treturn RX_UNEXPECTED_VALUE;\n',
    'owl rx.c NULL check on tlv_buf',
)

patch_once(
    owl_rx_c,
    'int awdl_rx_data(const struct buf *frame, struct awdl_rx_frames *out,',
    'int awdl_rx_data(const struct buf *frame, struct buf ***out, const struct ether_addr *src,\n',
    'int awdl_rx_data(const struct buf *frame, struct awdl_rx_frames *out, const struct ether_addr *src,\n',
    'owl rx.c awdl_rx_data bounded output signature',
)

patch_once(
    owl_rx_c,
    'buf_new_owned(2 * ETHER_ADDR_LEN + 2 + buf_len(frame))',
    '\t**out = buf_new_owned(ETHER_MAX_LEN);\n'
    '\n'
    '\t/* TODO use checked write methods */\n'
    '\toffset += write_ether_addr(**out, offset, dst);\n'
    '\toffset += write_ether_addr(**out, offset, src);\n'
    '\toffset += write_be16(**out, offset, ether_type);\n'
    '\t/* TODO avoid copying bytes */\n'
    '\toffset += write_bytes(**out, offset, buf_data(frame), buf_len(frame));\n'
    '\n'
    '\t(*out)++;\n',
    '\tif (out->next == out->end)\n'
    '\t\treturn RX_UNEXPECTED_VALUE;\n'
    '\tstruct buf *ethernet = buf_new_owned(2 * ETHER_ADDR_LEN + 2 + buf_len(frame));\n'
    '\tif (!ethernet)\n'
    '\t\treturn RX_UNEXPECTED_VALUE;\n'
    '\toffset += write_ether_addr(ethernet, offset, dst);\n'
    '\toffset += write_ether_addr(ethernet, offset, src);\n'
    '\toffset += write_be16(ethernet, offset, ether_type);\n'
    '\tif (write_bytes(ethernet, offset, buf_data(frame), buf_len(frame)) < 0) {\n'
    '\t\tbuf_free(ethernet);\n'
    '\t\treturn RX_UNEXPECTED_FORMAT;\n'
    '\t}\n'
    '\t*out->next++ = ethernet;\n',
    'owl rx.c bounds check and exact-sized Ethernet allocation',
)

patch_once(
    owl_rx_c,
    'int awdl_rx_data_amsdu(const struct buf *frame, struct awdl_rx_frames *out,',
    'int awdl_rx_data_amsdu(const struct buf *frame, struct buf ***out, const struct ether_addr *src __attribute__((unused)),\n',
    'int awdl_rx_data_amsdu(const struct buf *frame, struct awdl_rx_frames *out, const struct ether_addr *src __attribute__((unused)),\n',
    'owl rx.c awdl_rx_data_amsdu bounded output signature',
)

patch_once(
    owl_rx_c,
    'if (!subframe)\n\t\t\treturn RX_UNEXPECTED_VALUE;',
    '\t\t/* create subview of buf */\n'
    '\t\tsubframe = buf_new_const(buf_data(frame), len_a);\n',
    '\t\t/* create subview of buf */\n'
    '\t\tsubframe = buf_new_const(buf_data(frame), len_a);\n'
    '\t\tif (!subframe)\n'
    '\t\t\treturn RX_UNEXPECTED_VALUE;\n',
    'owl rx.c NULL check on A-MSDU subframe',
)

patch_once(
    owl_rx_c,
    'int awdl_rx(const struct buf *frame, struct awdl_rx_frames *data_frame,',
    'int awdl_rx(const struct buf *frame, struct buf ***data_frame, struct awdl_state *state) {\n'
    '\tconst struct ieee80211_hdr *ieee80211;\n'
    '\tconst struct ether_addr *from, *to;\n'
    '\tuint16_t fc, qosc; /* frame and QoS control */\n'
    '\tsigned char rssi;\n'
    '\tuint64_t tsft;\n'
    '\tuint8_t flags;\n',
    'int awdl_rx(const struct buf *frame, struct awdl_rx_frames *data_frame, struct awdl_state *state) {\n'
    '\tconst struct ieee80211_hdr *ieee80211;\n'
    '\tconst struct ether_addr *from, *to;\n'
    '\tuint16_t fc, qosc; /* frame and QoS control */\n'
    '\tsigned char rssi = 0;\n'
    '\tuint64_t tsft;\n'
    '\tuint8_t flags = 0;\n',
    'owl rx.c bounded awdl_rx signature and initialized rssi/flags',
)

patch_once(
    owl_core_c,
    'struct awdl_rx_frames data = {packets, packets + 512};',
    'void awdl_receive_frame(uint8_t *user, const struct pcap_pkthdr *hdr, const uint8_t *buf) {\n'
    '#define MAX_NUM_AMPDU 16 /* TODO lookup this constant from the standard */\n'
    '\tstruct daemon_state *state = (void *) user;\n'
    '\tint result;\n'
    '\tconst struct buf *frame = buf_new_const(buf, hdr->caplen);\n'
    '\tstruct buf *data_arr[MAX_NUM_AMPDU];\n'
    '\tstruct buf **data = &data_arr[0];\n'
    '\tresult = awdl_rx(frame, &data, &state->awdl_state);\n'
    '\tif (result == RX_OK) {\n'
    '\t\tfor (struct buf **data_start = &data_arr[0]; data_start < data; data_start++) {\n'
    '\t\t\thost_send(&state->io, buf_data(*data_start), buf_len(*data_start));\n'
    '\t\t\tbuf_free(*data_start);\n'
    '\t\t}\n'
    '\t} else if (result < RX_OK) {\n',
    'void awdl_receive_frame(uint8_t *user, const struct pcap_pkthdr *hdr, const uint8_t *buf) {\n'
    '\tstruct daemon_state *state = (void *) user;\n'
    '\tconst struct buf *frame = buf_new_const(buf, hdr->caplen);\n'
    '\tif (!frame)\n'
    '\t\treturn;\n'
    '\t/* Every nonfinal A-MSDU subframe occupies at least 32 bytes (Ethernet\n'
    '\t * subheader, LLC, AWDL, alignment). 512 pointers cover a 16 KiB MPDU. */\n'
    '\tstruct buf *packets[512];\n'
    '\tstruct awdl_rx_frames data = {packets, packets + 512};\n'
    '\tint result = awdl_rx(frame, &data, &state->awdl_state);\n'
    '\tfor (struct buf **packet = packets; packet < data.next; packet++) {\n'
    '\t\tif (result == RX_OK)\n'
    '\t\t\thost_send(&state->io, buf_data(*packet), buf_len(*packet));\n'
    '\t\tbuf_free(*packet);\n'
    '\t}\n'
    '\tif (result < RX_OK) {\n',
    'owl core.c 512-entry bounded RX vector and unconditional cleanup',
)

# 11. host_frame.c & io_win.c: send to the MAC a peer actually uses (#30).
# The Wintun adapter carries bare IPv6, so awdld has to pick each frame's
# destination MAC itself, and winawdl takes it from the link-local address
# (EUI-64).  An iPhone whose link-local address doesn't name its current AWDL
# MAC (or isn't EUI-64 at all) then gets every unicast frame sent to a MAC that
# OWL doesn't know, which OWL drops as "non-peer": mDNS (multicast) works both
# ways, but every TCP connection to the phone times out.  The MAC each
# link-local source really uses is learned from the frames it sends, used ahead
# of the address, and logged once when the two differ.
host_frame_c = root / 'awdl' / 'win' / 'host_frame.c'
host_frame_h = root / 'awdl' / 'win' / 'host_frame.h'
patch_once(
    host_frame_h,
    'host_frame_take_learned',
    'const uint8_t *host_frame_ip6(const uint8_t *frame, int frame_len, int *packet_len);\n',
    'const uint8_t *host_frame_ip6(const uint8_t *frame, int frame_len, int *packet_len);\n'
    '\n'
    '/* windrop (#30): host_frame_ip6 remembers the MAC each link-local source\n'
    ' * sends from when its address names another, and host_frame_from_ip6 sends\n'
    ' * there.  Returns 1 once for each new or changed pairing, with what it was. */\n'
    'int host_frame_take_learned(uint8_t ip6[16], uint8_t mac[6]);\n',
    'host_frame.h learned peer MACs',
)
patch_once(
    host_frame_c,
    'windrop (#30): learned peer MACs',
    'static int mac_for_destination(const uint8_t *ip6, uint8_t *mac) {\n'
    '\tif (ip6[0] == 0xff) {\n'
    '\t\t/* RFC 2464: 33:33 followed by the last four address bytes. */\n'
    '\t\tmac[0] = mac[1] = 0x33;\n'
    '\t\tmemcpy(mac + 2, ip6 + 12, 4);\n'
    '\t\treturn 0;\n'
    '\t}\n',
    '/* windrop (#30): learned peer MACs, for link-local sources whose address\n'
    ' * names another MAC than the one they send from. */\n'
    '#define LEARNED_MAX 32\n'
    'static struct {\n'
    '\tuint8_t ip6[16];\n'
    '\tuint8_t mac[MAC_LEN];\n'
    '} learned[LEARNED_MAX];\n'
    'static int learned_count, learned_next, learned_fresh = -1;\n'
    '\n'
    'static int eui64_mac(const uint8_t *ip6, uint8_t *mac) {\n'
    '\tif (ip6[11] != 0xff || ip6[12] != 0xfe)\n'
    '\t\treturn -1;\n'
    '\tmac[0] = ip6[8] ^ 0x02;\n'
    '\tmac[1] = ip6[9];\n'
    '\tmac[2] = ip6[10];\n'
    '\tmemcpy(mac + 3, ip6 + 13, 3);\n'
    '\treturn 0;\n'
    '}\n'
    '\n'
    'static int learned_find(const uint8_t *ip6) {\n'
    '\tfor (int i = 0; i < learned_count; i++)\n'
    '\t\tif (memcmp(learned[i].ip6, ip6, 16) == 0)\n'
    '\t\t\treturn i;\n'
    '\treturn -1;\n'
    '}\n'
    '\n'
    'static void learn(const uint8_t *ip6, const uint8_t *mac) {\n'
    '\tif (memcmp(ip6, link_local_prefix, sizeof(link_local_prefix)) != 0 || (mac[0] & 1))\n'
    '\t\treturn;\n'
    '\tint i = learned_find(ip6);\n'
    '\tif (i >= 0) {\n'
    '\t\tif (memcmp(learned[i].mac, mac, MAC_LEN) != 0) {\n'
    '\t\t\tmemcpy(learned[i].mac, mac, MAC_LEN);\n'
    '\t\t\tlearned_fresh = i;\n'
    '\t\t}\n'
    '\t\treturn;\n'
    '\t}\n'
    '\tuint8_t named[MAC_LEN];\n'
    '\tif (eui64_mac(ip6, named) == 0 && memcmp(named, mac, MAC_LEN) == 0)\n'
    '\t\treturn;\n'
    '\ti = learned_count < LEARNED_MAX ? learned_count++ : learned_next++ % LEARNED_MAX;\n'
    '\tmemcpy(learned[i].ip6, ip6, 16);\n'
    '\tmemcpy(learned[i].mac, mac, MAC_LEN);\n'
    '\tlearned_fresh = i;\n'
    '}\n'
    '\n'
    'int host_frame_take_learned(uint8_t ip6[16], uint8_t mac[6]) {\n'
    '\tif (learned_fresh < 0)\n'
    '\t\treturn 0;\n'
    '\tmemcpy(ip6, learned[learned_fresh].ip6, 16);\n'
    '\tmemcpy(mac, learned[learned_fresh].mac, MAC_LEN);\n'
    '\tlearned_fresh = -1;\n'
    '\treturn 1;\n'
    '}\n'
    '\n'
    'static int mac_for_destination(const uint8_t *ip6, uint8_t *mac) {\n'
    '\tif (ip6[0] == 0xff) {\n'
    '\t\t/* RFC 2464: 33:33 followed by the last four address bytes. */\n'
    '\t\tmac[0] = mac[1] = 0x33;\n'
    '\t\tmemcpy(mac + 2, ip6 + 12, 4);\n'
    '\t\treturn 0;\n'
    '\t}\n'
    '\tint known = learned_find(ip6);\n'
    '\tif (known >= 0) {\n'
    '\t\tmemcpy(mac, learned[known].mac, MAC_LEN);\n'
    '\t\treturn 0;\n'
    '\t}\n',
    'host_frame.c learned peer MACs',
)
patch_once(
    host_frame_c,
    'learn(packet + 8, frame + MAC_LEN);',
    '\t*packet_len = length;\n\treturn packet;\n',
    '\t*packet_len = length;\n'
    '\tlearn(packet + 8, frame + MAC_LEN);\n'
    '\treturn packet;\n',
    'host_frame.c learn from received frames',
)
patch_once(
    io_win_c,
    'host_frame_take_learned(',
    '\tconst uint8_t *packet = host_frame_ip6(buf, len, &packet_len);\n'
    '\tif (!host || !packet)\n'
    '\t\treturn 0;\n',
    '\tconst uint8_t *packet = host_frame_ip6(buf, len, &packet_len);\n'
    '\tif (!host || !packet)\n'
    '\t\treturn 0;\n'
    '\tuint8_t learned_ip6[16], learned_mac[6];\n'
    '\tif (host_frame_take_learned(learned_ip6, learned_mac))\n'
    '\t\tlog_info("fe80::%02x%02x:%02x%02x:%02x%02x:%02x%02x sends from "\n'
    '\t\t\t "%02x:%02x:%02x:%02x:%02x:%02x, not the MAC its address names; "\n'
    '\t\t\t "replies go there",\n'
    '\t\t\t learned_ip6[8], learned_ip6[9], learned_ip6[10], learned_ip6[11],\n'
    '\t\t\t learned_ip6[12], learned_ip6[13], learned_ip6[14], learned_ip6[15],\n'
    '\t\t\t learned_mac[0], learned_mac[1], learned_mac[2], learned_mac[3],\n'
    '\t\t\t learned_mac[4], learned_mac[5]);\n',
    'io_win.c log learned peer MACs',
)

# 12. io_win.c, win_internal.h & main.c: count unicast data for the host and
# print it in the status line ("| unicast rx N").  OWL's "data" counts mDNS
# and other multicast too, which a nearby iPhone keeps sending while its AWDL
# is up; the service took any of it as use, so on demand the card was never
# given back while an iPhone was around (#153, #157).
win_internal_h = root / 'awdl' / 'win' / 'win_internal.h'
main_c = root / 'awdl' / 'win' / 'main.c'
patch_once(
    win_internal_h,
    'winawdl_unicast_rx',
    'unsigned long long winawdl_segments_joined(void);\n',
    'unsigned long long winawdl_segments_joined(void);\n'
    '/* windrop: data frames addressed to us alone that went to the host. */\n'
    'unsigned long long winawdl_unicast_rx(void);\n',
    'win_internal.h unicast rx counter',
)
patch_once(
    io_win_c,
    'winawdl_unicast_rx(void)',
    'unsigned long long winawdl_segments_joined(void) {\n'
    '\treturn joining.joined;\n'
    '}\n',
    'unsigned long long winawdl_segments_joined(void) {\n'
    '\treturn joining.joined;\n'
    '}\n'
    '\n'
    'static unsigned long long unicast_rx;\n'
    '\n'
    'unsigned long long winawdl_unicast_rx(void) {\n'
    '\treturn unicast_rx;\n'
    '}\n',
    'io_win.c unicast rx counter',
)
patch_once(
    io_win_c,
    'unicast_rx++;',
    '\tif (host_frame_take_learned(learned_ip6, learned_mac))\n',
    '\tif (!(buf[0] & 1))\n'
    '\t\tunicast_rx++;\n'
    '\tif (host_frame_take_learned(learned_ip6, learned_mac))\n',
    'io_win.c count unicast rx',
)
patch_once(
    main_c,
    'unicast rx %llu',
    '\tlog_info("peers %d | rx action %llu, data %llu%s | tx action %llu, data %llu | "\n'
    '\t\t "sync tree %s",\n'
    '\t\t awdl_peers_length(state->awdl_state.peers.peers), stats->rx_action, stats->rx_data,\n'
    '\t\t joined, stats->tx_action, stats->tx_data, tree);\n',
    '\tlog_info("peers %d | rx action %llu, data %llu%s | tx action %llu, data %llu | "\n'
    '\t\t "unicast rx %llu | sync tree %s",\n'
    '\t\t awdl_peers_length(state->awdl_state.peers.peers), stats->rx_action, stats->rx_data,\n'
    '\t\t joined, stats->tx_action, stats->tx_data, winawdl_unicast_rx(), tree);\n',
    'main.c print unicast rx',
)

# 13. main.c, io_win.c & win_internal.h: a fixed AWDL address (-a).  A random
# address per run changes the link-local IPv6 address (EUI-64), so every peer's
# neighbour and mDNS caches keep pointing at an address that no longer exists:
# macOS starts listing the PC several times and PC to PC transfers connect to
# the previous address.  The service derives the address from MachineGuid and
# the system volume serial and passes it here; without -a the address stays
# random, as before (#142).
win_internal_h = root / 'awdl' / 'win' / 'win_internal.h'
patch_once(
    win_internal_h,
    'winawdl_set_fixed_mac',
    '#pragma once\n'
    '\n'
    'struct radio_client;\n',
    '#pragma once\n'
    '\n'
    'struct radio_client;\n'
    '\n'
    '/* windrop (#142): use this address for AWDL instead of a random one;\n'
    ' * "xx:xx:xx:xx:xx:xx", locally administered and unicast. 0 on success. */\n'
    'int winawdl_set_fixed_mac(const char *text);\n',
    'win_internal.h fixed AWDL address',
)
patch_once(
    io_win_c,
    'windrop (#142): the AWDL address the service derived',
    '#include <bcrypt.h>\n'
    '#include <errno.h>\n'
    '#include <string.h>\n',
    '#include <bcrypt.h>\n'
    '#include <errno.h>\n'
    '#include <stdio.h>\n'
    '#include <string.h>\n'
    '\n'
    '/* windrop (#142): the AWDL address the service derived for this machine.\n'
    ' * A fresh random one per run makes every peer\'s neighbour cache and mDNS\n'
    ' * record stale, so they keep answering on an address that is gone. */\n'
    'static struct ether_addr fixed_ether_addr;\n'
    'static int fixed_ether_addr_set;\n'
    '\n'
    'int winawdl_set_fixed_mac(const char *text) {\n'
    '\tunsigned v[ETHER_ADDR_LEN];\n'
    '\tint i;\n'
    '\n'
    '\tif (sscanf(text, "%x:%x:%x:%x:%x:%x", &v[0], &v[1], &v[2], &v[3], &v[4],\n'
    '\t\t   &v[5]) != ETHER_ADDR_LEN)\n'
    '\t\treturn -EINVAL;\n'
    '\tfor (i = 0; i < ETHER_ADDR_LEN; i++) {\n'
    '\t\tif (v[i] > 0xff)\n'
    '\t\t\treturn -EINVAL;\n'
    '\t\tfixed_ether_addr.ether_addr_octet[i] = (uint8_t) v[i];\n'
    '\t}\n'
    '\t/* Locally administered and unicast: never a real card\'s address. */\n'
    '\tif (!(fixed_ether_addr.ether_addr_octet[0] & 0x02) ||\n'
    '\t    (fixed_ether_addr.ether_addr_octet[0] & 0x01))\n'
    '\t\treturn -EINVAL;\n'
    '\tfixed_ether_addr_set = 1;\n'
    '\treturn 0;\n'
    '}\n',
    'io_win.c fixed AWDL address parser',
)
patch_once(
    io_win_c,
    'static int choose_ether_addr',
    '\taddr->ether_addr_octet[0] = (uint8_t) ((addr->ether_addr_octet[0] | 0x02) & 0xFE);\n'
    '\treturn 0;\n'
    '}\n',
    '\taddr->ether_addr_octet[0] = (uint8_t) ((addr->ether_addr_octet[0] | 0x02) & 0xFE);\n'
    '\treturn 0;\n'
    '}\n'
    '\n'
    '/* The address the service asked for, or a random one. */\n'
    'static int choose_ether_addr(struct ether_addr *addr) {\n'
    '\tif (fixed_ether_addr_set) {\n'
    '\t\t*addr = fixed_ether_addr;\n'
    '\t\treturn 0;\n'
    '\t}\n'
    '\treturn random_ether_addr(addr);\n'
    '}\n',
    'io_win.c choose the fixed AWDL address',
)
patch_once(
    io_win_c,
    'choose_ether_addr(&state->if_ether_addr)',
    '\tif (random_ether_addr(&state->if_ether_addr) < 0 ||\n',
    '\tif (choose_ether_addr(&state->if_ether_addr) < 0 ||\n',
    'io_win.c use the fixed AWDL address',
)
patch_once(
    main_c,
    'getopt(argc, argv, "a:c:nrs:lj:HM:',
    '\twhile ((option = getopt(argc, argv, "c:nrs:lj:HM:v")) != -1) {\n',
    '\twhile ((option = getopt(argc, argv, "a:c:nrs:lj:HM:v")) != -1) {\n',
    'main.c getopt -a',
)
patch_once(
    main_c,
    "option == 'a'",
    "\t\t} else if (option == 'v') {\n",
    "\t\t} else if (option == 'a') {\n"
    '\t\t\tif (winawdl_set_fixed_mac(optarg) < 0) {\n'
    '\t\t\t\tfprintf(stderr, "awdld: -a wants xx:xx:xx:xx:xx:xx, locally "\n'
    '\t\t\t\t\t\t "administered\\n");\n'
    '\t\t\t\treturn EXIT_FAILURE;\n'
    '\t\t\t}\n'
    "\t\t} else if (option == 'v') {\n",
    'main.c handle -a',
)
patch_once(
    main_c,
    '[-a mac]',
    '\t\t\t\t"usage: %s [-c 6|44|149] [-n] [-r] [-s 1|2] [-l] [-j us] [-v] "\n',
    '\t\t\t\t"usage: %s [-c 6|44|149] [-a mac] [-n] [-r] [-s 1|2] [-l] [-j us] [-v] "\n',
    'main.c usage -a',
)

# 14. RX burst ACK fairness + Wintun host_if_write drop visibility:
#     - ev_win.c: non-blocking poll remaining I/O watchers when pending_count > 0
#       so outbound host_fd TCP ACKs are never starved behind continuous SHM RX
#       re-feeds during multi-GB transfers.
#     - win_internal.h / io_win.c / main.c: count and surface Wintun
#       host_if_write drops when non-zero.
patch_once(
    ev_win_c,
    'poll_ready_ios(loop);',
    'void ev_run(struct ev_loop *loop, int flags) {\n'
    '\t(void) flags;\n'
    '\twhile (!loop->stop) {\n'
    '\t\trun_pending(loop);\n'
    '\t\trun_due_timers(loop);\n'
    '\t\tif (loop->pending_count == 0)\n'
    '\t\t\twait_for_work(loop);\n'
    '\t}\n'
    '}\n',
    'static void poll_ready_ios(struct ev_loop *loop) {\n'
    '\t/* When a busy watcher re-feeds itself (pending_count > 0), wait_for_work is\n'
    '\t * skipped; non-blocking poll remaining I/O watchers (e.g. host_fd TCP ACKs)\n'
    '\t * so outbound ACKs are never starved behind continuous RX bursts. */\n'
    '\tfor (int i = 0; i < MAX_IOS; i++) {\n'
    '\t\tev_io *io = loop->ios[i];\n'
    '\t\tif (!io)\n'
    '\t\t\tcontinue;\n'
    '\t\tint queued = 0;\n'
    '\t\tfor (int j = 0; j < loop->pending_count; j++) {\n'
    '\t\t\tif (loop->pending[j].watcher == (ev_watcher *) io) {\n'
    '\t\t\t\tqueued = 1;\n'
    '\t\t\t\tbreak;\n'
    '\t\t\t}\n'
    '\t\t}\n'
    '\t\tif (queued)\n'
    '\t\t\tcontinue;\n'
    '\t\tHANDLE h = handle_for_fd(loop, io->fd);\n'
    '\t\tif (h && WaitForSingleObject(h, 0) == WAIT_OBJECT_0)\n'
    '\t\t\tev_feed_event(loop, io, EV_READ);\n'
    '\t}\n'
    '}\n'
    '\n'
    'void ev_run(struct ev_loop *loop, int flags) {\n'
    '\t(void) flags;\n'
    '\twhile (!loop->stop) {\n'
    '\t\trun_pending(loop);\n'
    '\t\trun_due_timers(loop);\n'
    '\t\tif (loop->pending_count == 0)\n'
    '\t\t\twait_for_work(loop);\n'
    '\t\telse\n'
    '\t\t\tpoll_ready_ios(loop);\n'
    '\t}\n'
    '}\n',
    'ev_win.c poll remaining ready I/O handles when pending_count > 0',
)
patch_once(
    win_internal_h,
    'winawdl_host_drops',
    'unsigned long long winawdl_unicast_rx(void);\n',
    'unsigned long long winawdl_unicast_rx(void);\n'
    '/* Packets dropped because the Wintun host ring was full. */\n'
    'unsigned long long winawdl_host_drops(void);\n',
    'win_internal.h host drop counter',
)
patch_once(
    io_win_c,
    'winawdl_host_drops(void)',
    'unsigned long long winawdl_unicast_rx(void) {\n'
    '\treturn unicast_rx;\n'
    '}\n',
    'unsigned long long winawdl_unicast_rx(void) {\n'
    '\treturn unicast_rx;\n'
    '}\n'
    '\n'
    'static unsigned long long host_drops;\n'
    '\n'
    'unsigned long long winawdl_host_drops(void) {\n'
    '\treturn host_drops;\n'
    '}\n'
    '\n'
    'static int write_to_host(const uint8_t *packet, int length) {\n'
    '\tif (host_if_write(host, packet, length) < 0) {\n'
    '\t\thost_drops++;\n'
    '\t\treturn -ENOBUFS;\n'
    '\t}\n'
    '\treturn 0;\n'
    '}\n',
    'io_win.c add host_drops counter and write_to_host helper',
)
patch_once(
    io_win_c,
    'write_to_host(packet, length);',
    'static void deliver_joined(void) {\n'
    '\tstatic uint8_t packet[TCP_MERGE_MAX_PACKET];\n'
    '\tint length = tcp_merge_take(&merge, packet);\n'
    '\tif (length && host)\n'
    '\t\thost_if_write(host, packet, length);\n'
    '}\n',
    'static void deliver_joined(void) {\n'
    '\tstatic uint8_t packet[TCP_MERGE_MAX_PACKET];\n'
    '\tint length = tcp_merge_take(&merge, packet);\n'
    '\tif (length && host)\n'
    '\t\twrite_to_host(packet, length);\n'
    '}\n',
    'io_win.c count host drops in deliver_joined',
)
patch_once(
    io_win_c,
    'write_to_host(announced, announced_len);',
    '\t\tint announced_len = service_bridge_packet(frame, length, announced);\n'
    '\t\tif (announced_len && host)\n'
    '\t\t\thost_if_write(host, announced, announced_len);\n',
    '\t\tint announced_len = service_bridge_packet(frame, length, announced);\n'
    '\t\tif (announced_len && host)\n'
    '\t\t\twrite_to_host(announced, announced_len);\n',
    'io_win.c count host drops in pcap_dispatch service_bridge',
)
patch_once(
    io_win_c,
    'return write_to_host(packet, packet_len);',
    '\t\t\tif (!tcp_merge_offer(&merge, packet, packet_len))\n'
    '\t\t\t\treturn host_if_write(host, packet, packet_len) < 0 ? -ENOBUFS : 0;\n'
    '\t\t}\n'
    '\t\tif (continued)\n'
    '\t\t\tjoining.joined++;\n'
    '\t\telse\n'
    '\t\t\tjoining.since_us = now_us();\n'
    '\t\tif (merge.closed)\n'
    '\t\t\tdeliver_joined();\n'
    '\t\treturn 0;\n'
    '\t}\n'
    '\treturn host_if_write(host, packet, packet_len) < 0 ? -ENOBUFS : 0;\n',
    '\t\t\tif (!tcp_merge_offer(&merge, packet, packet_len))\n'
    '\t\t\t\treturn write_to_host(packet, packet_len);\n'
    '\t\t}\n'
    '\t\tif (continued)\n'
    '\t\t\tjoining.joined++;\n'
    '\t\telse\n'
    '\t\t\tjoining.since_us = now_us();\n'
    '\t\tif (merge.closed)\n'
    '\t\t\tdeliver_joined();\n'
    '\t\treturn 0;\n'
    '\t}\n'
    '\treturn write_to_host(packet, packet_len);\n',
    'io_win.c count host drops in host_send',
)
patch_once(
    main_c,
    'winawdl_host_drops()',
    '\tlog_info("peers %d | rx action %llu, data %llu%s | tx action %llu, data %llu | "\n'
    '\t\t "unicast rx %llu | sync tree %s",\n'
    '\t\t awdl_peers_length(state->awdl_state.peers.peers), stats->rx_action, stats->rx_data,\n'
    '\t\t joined, stats->tx_action, stats->tx_data, winawdl_unicast_rx(), tree);\n',
    '\tchar host_drop[48] = "";\n'
    '\tif (winawdl_host_drops())\n'
    '\t\tsnprintf(host_drop, sizeof(host_drop), " | host drop %llu", winawdl_host_drops());\n'
    '\tlog_info("peers %d | rx action %llu, data %llu%s | tx action %llu, data %llu | "\n'
    '\t\t "unicast rx %llu%s | sync tree %s",\n'
    '\t\t awdl_peers_length(state->awdl_state.peers.peers), stats->rx_action, stats->rx_data,\n'
    '\t\t joined, stats->tx_action, stats->tx_data, winawdl_unicast_rx(), host_drop, tree);\n',
    'main.c print Wintun host drops when non-zero',
)


# 15. Layer-1 Apple N1 / iOS 26 unicast black-hole prevention (#231):
#     - Rounded TU sync math + unsigned-underflow guard in sync.c
#     - Single timestamp snapshot (phy_tx == target_tx == TLV4), non-zero
#       remaining_aw_length (1..16), MIF at +8 TU (dc=56, 24 ms clear of Apple's MIF)
#     - Suppress steady-state Slave PSF when synced (height > 0)
#     - Slave-only (height > 0 on 5 GHz ch 44/149) Apple-compatible TLV4 legacy
#       chanseq + master_channel=6 + TLV18 slot 8=ch6 + TLV4 flags=0x1000 &
#       ap_alignment=0 + TLV12 peer-inherited country code (default "US", never "X0")
#       & social=0x0007. Local channel.sequence[] stays 100% 5 GHz (preserves BT
#       coexistence) and Master role (height == 0) NEVER advertises ch 6.
owl_state_h = root / 'upstream' / 'owl' / 'src' / 'state.h'
owl_state_c = root / 'upstream' / 'owl' / 'src' / 'state.c'
owl_sync_c = root / 'upstream' / 'owl' / 'src' / 'sync.c'
owl_tx_c = root / 'upstream' / 'owl' / 'src' / 'tx.c'

patch_once(
    owl_state_h,
    'char country_code[3];',
    '\tchar name[HOST_NAME_LENGTH_MAX + 1];\n',
    '\tchar name[HOST_NAME_LENGTH_MAX + 1];\n'
    '\tchar country_code[3];\n',
    'owl state.h country_code field',
)
patch_once(
    owl_state_c,
    "state->country_code[0] = 'U';",
    '\tstrncpy(state->name, hostname, HOST_NAME_LENGTH_MAX);\n',
    '\tstrncpy(state->name, hostname, HOST_NAME_LENGTH_MAX);\n'
    "\tstate->country_code[0] = 'U';\n"
    "\tstate->country_code[1] = 'S';\n"
    "\tstate->country_code[2] = '\\0';\n",
    'owl state.c initialize default country_code to US',
)
patch_once(
    owl_rx_c,
    'state->country_code[0] = src->country_code[0];',
    'int awdl_handle_data_path_state_tlv(struct awdl_peer *src, const struct buf *val,\n'
    '                                    struct awdl_state *state __attribute__((unused))) {\n'
    '\tuint16_t flags;\n'
    '\tint offset = 0;\n'
    '\tREAD_LE16(val, offset, &flags);\n'
    '\toffset += 2;\n'
    '\n'
    '\tif (flags & AWDL_DATA_PATH_FLAG_COUNTRY_CODE) {\n'
    '\t\tREAD_BYTES_COPY(val, offset, (uint8_t *) src->country_code, 3);\n'
    '\t\toffset += 3;\n'
    '\t}\n',
    'int awdl_handle_data_path_state_tlv(struct awdl_peer *src, const struct buf *val,\n'
    '                                    struct awdl_state *state) {\n'
    '\tuint16_t flags;\n'
    '\tint offset = 0;\n'
    '\tREAD_LE16(val, offset, &flags);\n'
    '\toffset += 2;\n'
    '\n'
    '\tif (flags & AWDL_DATA_PATH_FLAG_COUNTRY_CODE) {\n'
    '\t\tREAD_BYTES_COPY(val, offset, (uint8_t *) src->country_code, 3);\n'
    '\t\toffset += 3;\n'
    '\t\tif (state && src->country_code[0] >= \'A\' && src->country_code[0] <= \'Z\' &&\n'
    '\t\t    src->country_code[1] >= \'A\' && src->country_code[1] <= \'Z\' &&\n'
    '\t\t    !(src->country_code[0] == \'X\' && src->country_code[1] == \'0\')) {\n'
    '\t\t\tstate->country_code[0] = src->country_code[0];\n'
    '\t\t\tstate->country_code[1] = src->country_code[1];\n'
    '\t\t\tstate->country_code[2] = \'\\0\';\n'
    '\t\t}\n'
    '\t}\n',
    'owl rx.c inherit valid 2-letter peer country code in TLV 12',
)
patch_once(
    owl_sync_c,
    '(delta_us + 512u) >> 10',
    'uint16_t awdl_sync_next_aw_tu(uint64_t now_usec, const struct awdl_sync_state *state) {\n'
    '\tuint64_t eaw_period = state->presence_mode * state->aw_period;\n'
    '\tuint64_t time_since = ieee80211_usec_to_tu(now_usec - state->last_update);\n'
    '\tuint64_t next_aw_tu = eaw_period - (time_since % eaw_period);\n'
    '\treturn (uint16_t) next_aw_tu;\n'
    '}\n'
    '\n'
    'uint64_t awdl_sync_next_aw_us(uint64_t now_usec, const struct awdl_sync_state *state) {\n'
    '\tuint64_t eaw_period = ieee80211_tu_to_usec(state->presence_mode * state->aw_period);\n'
    '\tuint64_t time_since = now_usec - state->last_update;\n'
    '\tuint64_t next_aw_us = eaw_period - (time_since % eaw_period);\n'
    '\treturn next_aw_us;\n'
    '}\n'
    '\n'
    'uint16_t awdl_sync_current_aw(uint64_t now_usec, const struct awdl_sync_state *state) {\n'
    '\tuint64_t eaw_period = state->presence_mode * state->aw_period;\n'
    '\tuint64_t time_since = ieee80211_usec_to_tu(now_usec - state->last_update);\n',
    'uint16_t awdl_sync_next_aw_tu(uint64_t now_usec, const struct awdl_sync_state *state) {\n'
    '\tuint64_t eaw_period = state->presence_mode * state->aw_period;\n'
    '\tuint64_t delta_us = (now_usec >= state->last_update) ? (now_usec - state->last_update) : 0;\n'
    '\tuint64_t time_since = (delta_us + 512u) >> 10;\n'
    '\tuint64_t next_aw_tu = eaw_period - (time_since % eaw_period);\n'
    '\treturn (uint16_t) next_aw_tu;\n'
    '}\n'
    '\n'
    'uint64_t awdl_sync_next_aw_us(uint64_t now_usec, const struct awdl_sync_state *state) {\n'
    '\tuint64_t eaw_period = ieee80211_tu_to_usec(state->presence_mode * state->aw_period);\n'
    '\tuint64_t time_since = (now_usec >= state->last_update) ? (now_usec - state->last_update) : 0;\n'
    '\tuint64_t next_aw_us = eaw_period - (time_since % eaw_period);\n'
    '\treturn next_aw_us;\n'
    '}\n'
    '\n'
    'uint16_t awdl_sync_current_aw(uint64_t now_usec, const struct awdl_sync_state *state) {\n'
    '\tuint64_t eaw_period = state->presence_mode * state->aw_period;\n'
    '\tuint64_t delta_us = (now_usec >= state->last_update) ? (now_usec - state->last_update) : 0;\n'
    '\tuint64_t time_since = (delta_us + 512u) >> 10;\n',
    'owl sync.c rounded TU conversion and underflow guard',
)
patch_once(
    owl_tx_c,
    'static uint64_t g_tx_snap_us;',
    'int awdl_init_action(uint8_t *buf, enum awdl_action_type type) {\n'
    '\tstruct awdl_action *af = (struct awdl_action *) buf;\n'
    '\n'
    '\tuint32_t steady_time = (uint32_t) clock_time_us(); /* TODO awdl_init_* methods should not call clock_time_us() themselves but rather be given as parameter to avoid inconsistent calculation of stuff, e.g., fields in sync parameters should be calculated based on the timestamp indicated in af->target_tx */\n',
    'static uint64_t g_tx_snap_us;\n'
    '\n'
    'static int awdl_is_slave_5g(const struct awdl_state *state) {\n'
    '\tuint8_t ch = awdl_chan_num(state->channel.master, state->channel.enc);\n'
    '\treturn state->election.height > 0 && (ch == 44 || ch == 149);\n'
    '}\n'
    '\n'
    'int awdl_init_action(uint8_t *buf, enum awdl_action_type type) {\n'
    '\tstruct awdl_action *af = (struct awdl_action *) buf;\n'
    '\n'
    '\tuint64_t now_ts = clock_time_us();\n'
    '\tg_tx_snap_us = now_ts;\n'
    '\tuint32_t steady_time = (uint32_t) now_ts;\n',
    'owl tx.c single timestamp snapshot and slave_5g helper',
)
patch_once(
    owl_tx_c,
    'awdl_is_slave_5g(state) && i == 8',
    '\tfor (int i = 0; i < AWDL_CHANSEQ_LENGTH; i++) {\n'
    '\t\t/* copy based on length */\n'
    '\t\tmemcpy(buf + offset, &(state->channel.sequence[i]), enc_len);\n'
    '\t\toffset += enc_len;\n'
    '\t}\n',
    '\tfor (int i = 0; i < AWDL_CHANSEQ_LENGTH; i++) {\n'
    '\t\tif (awdl_is_slave_5g(state) && i == 8 && state->channel.enc == AWDL_CHAN_ENC_OPCLASS) {\n'
    '\t\t\tstruct awdl_chan ch6 = CHAN_OPCLASS_6;\n'
    '\t\t\tmemcpy(buf + offset, &ch6, enc_len);\n'
    '\t\t} else {\n'
    '\t\t\tmemcpy(buf + offset, &(state->channel.sequence[i]), enc_len);\n'
    '\t\t}\n'
    '\t\toffset += enc_len;\n'
    '\t}\n',
    'owl tx.c Apple-compatible Slave TLV18 slot 8 = ch 6 (local RF stays 5 GHz)',
)
patch_once(
    owl_tx_c,
    'int slave_5g = awdl_is_slave_5g(state);',
    '\tnow = clock_time_us();\n'
    '\n'
    '\ttlv->type = AWDL_SYNCHRONIZATON_PARAMETERS_TLV;\n'
    '\n'
    '\t/* static info: appears to be fixed in current AWDL implementation */\n'
    '\ttlv->guard_time = 0;\n'
    '\ttlv->aw_period = htole16(state->sync.aw_period);\n'
    '\ttlv->aw_ext_length = htole16(state->sync.aw_period);\n'
    '\ttlv->aw_com_length = htole16(state->sync.aw_period);\n'
    '\ttlv->min_ext = state->sync.presence_mode - 1;\n'
    '\ttlv->max_ext_unicast = state->sync.presence_mode - 1;\n'
    '\ttlv->max_ext_multicast = state->sync.presence_mode - 1;\n'
    '\ttlv->max_ext_af = state->sync.presence_mode - 1;\n'
    '\n'
    '\ttlv->flags = htole16(0x1800); /* TODO: not sure what they do */\n'
    '\n'
    '\ttlv->reserved = 0;\n'
    '\n'
    '\t/* TODO: dynamic info needs to be adjusted during runtime */\n'
    '\ttlv->next_aw_channel = awdl_chan_num(state->channel.current,\n'
    '\t                                     state->channel.enc); /* TODO need to calculate this from current seq */\n'
    '\ttlv->next_aw_seq = htole16(awdl_sync_current_aw(now, &state->sync));\n'
    '\ttlv->ap_alignment = tlv->next_aw_seq; /* awdl_fill_sync_params(..) */\n'
    '\ttlv->tx_down_counter = htole16(awdl_sync_next_aw_tu(now, &state->sync));\n'
    '\ttlv->af_period = htole16(state->psf_interval);\n'
    '\ttlv->presence_mode = state->sync.presence_mode; /* always available, usually 4 */\n'
    '\ttlv->master_addr = state->election.master_addr;\n'
    '\ttlv->master_channel = awdl_chan_num(state->channel.master, state->channel.enc);\n'
    '\t/* lower bound is 0 */\n'
    '\tif (le16toh(tlv->aw_com_length) < (le16toh(tlv->aw_period) * tlv->presence_mode - le16toh(tlv->tx_down_counter)))\n'
    '\t\ttlv->remaining_aw_length = htole16(0);\n'
    '\telse\n'
    '\t\ttlv->remaining_aw_length = htole16(le16toh(tlv->aw_com_length) -\n'
    '\t\t                                   (le16toh(tlv->aw_period) * tlv->presence_mode - le16toh(tlv->tx_down_counter)));\n'
    '\n'
    '\tlen = sizeof(struct awdl_sync_params_tlv);\n'
    '\tlen += awdl_init_chanseq(buf + sizeof(struct awdl_sync_params_tlv), state);\n',
    '\tnow = g_tx_snap_us ? g_tx_snap_us : clock_time_us();\n'
    '\tg_tx_snap_us = 0;\n'
    '\n'
    '\ttlv->type = AWDL_SYNCHRONIZATON_PARAMETERS_TLV;\n'
    '\n'
    '\t/* static info: appears to be fixed in current AWDL implementation */\n'
    '\ttlv->guard_time = 0;\n'
    '\ttlv->aw_period = htole16(state->sync.aw_period);\n'
    '\ttlv->aw_ext_length = htole16(state->sync.aw_period);\n'
    '\ttlv->aw_com_length = htole16(state->sync.aw_period);\n'
    '\ttlv->min_ext = state->sync.presence_mode - 1;\n'
    '\ttlv->max_ext_unicast = state->sync.presence_mode - 1;\n'
    '\ttlv->max_ext_multicast = state->sync.presence_mode - 1;\n'
    '\ttlv->max_ext_af = state->sync.presence_mode - 1;\n'
    '\n'
    '\tint slave_5g = awdl_is_slave_5g(state);\n'
    '\tuint8_t own_chan = awdl_chan_num(state->channel.master, state->channel.enc);\n'
    '\ttlv->flags = htole16(slave_5g ? 0x1000 : 0x1800);\n'
    '\ttlv->reserved = 0;\n'
    '\n'
    '\ttlv->next_aw_channel = awdl_chan_num(state->channel.current, state->channel.enc);\n'
    '\tuint16_t cur_aw = awdl_sync_current_aw(now, &state->sync);\n'
    '\tuint16_t dc = awdl_sync_next_aw_tu(now, &state->sync);\n'
    '\ttlv->next_aw_seq = htole16(cur_aw);\n'
    '\ttlv->ap_alignment = slave_5g ? htole16(0) : tlv->next_aw_seq;\n'
    '\ttlv->tx_down_counter = htole16(dc);\n'
    '\ttlv->af_period = htole16(state->psf_interval);\n'
    '\ttlv->presence_mode = state->sync.presence_mode;\n'
    '\ttlv->master_addr = state->election.master_addr;\n'
    '\ttlv->master_channel = slave_5g ? 6u : own_chan;\n'
    '\tuint16_t rem = (uint16_t) (dc % state->sync.aw_period);\n'
    '\ttlv->remaining_aw_length = htole16(rem ? rem : state->sync.aw_period);\n'
    '\n'
    '\tlen = sizeof(struct awdl_sync_params_tlv);\n'
    '\tif (slave_5g) {\n'
    '\t\t/* Match Apple TLV4 legacy chanseq (enc=1: 0x2b06=ch6, 0x1d (ch+2)=5 GHz 40MHz centre). */\n'
    '\t\tstruct awdl_chanseq *cs = (struct awdl_chanseq *) (buf + len);\n'
    '\t\tcs->count = AWDL_CHANSEQ_LENGTH - 1;\n'
    '\t\tcs->encoding = AWDL_CHAN_ENC_LEGACY;\n'
    '\t\tcs->duplicate_count = 0;\n'
    '\t\tcs->step_count = 3;\n'
    '\t\tcs->fill_channel = htole16(0xffff);\n'
    '\t\tint off = (int) sizeof(struct awdl_chanseq);\n'
    '\t\tfor (int i = 0; i < AWDL_CHANSEQ_LENGTH; i++) {\n'
    '\t\t\tuint8_t *p = buf + len + off;\n'
    '\t\t\tif (i == 8) {\n'
    '\t\t\t\tp[0] = 0x2b;\n'
    '\t\t\t\tp[1] = 0x06;\n'
    '\t\t\t} else {\n'
    '\t\t\t\tp[0] = 0x1d;\n'
    '\t\t\t\tp[1] = (uint8_t) (own_chan + 2u);\n'
    '\t\t\t}\n'
    '\t\t\toff += 2;\n'
    '\t\t}\n'
    '\t\tlen += off;\n'
    '\t} else {\n'
    '\t\tlen += awdl_init_chanseq(buf + sizeof(struct awdl_sync_params_tlv), state);\n'
    '\t}\n',
    'owl tx.c TLV4 snapshot + non-zero rem + Slave Apple legacy chanseq',
)
patch_once(
    owl_tx_c,
    'state->country_code[0]',
    '\ttlv->country_code[0] = \'X\';\n'
    '\ttlv->country_code[1] = \'0\';\n'
    '\ttlv->country_code[2] = 0;\n'
    '\n'
    '\tif (awdl_chan_num(state->channel.master, AWDL_CHAN_ENC_OPCLASS) == 6)\n'
    '\t\ttlv->social_channels = htole16(AWDL_SOCIAL_CHANNEL_6_BIT);\n'
    '\telse if (awdl_chan_num(state->channel.master, AWDL_CHAN_ENC_OPCLASS) == 44) {\n'
    '\t\ttlv->social_channels = htole16(AWDL_SOCIAL_CHANNEL_44_BIT);\n'
    '\t} else { // 149\n'
    '\t\ttlv->social_channels = htole16(AWDL_SOCIAL_CHANNEL_149_BIT);\n'
    '\t}\n',
    '\ttlv->country_code[0] = (state->country_code[0] >= \'A\' && state->country_code[0] <= \'Z\')\n'
    '\t\t? state->country_code[0] : \'U\';\n'
    '\ttlv->country_code[1] = (state->country_code[1] >= \'A\' && state->country_code[1] <= \'Z\')\n'
    '\t\t? state->country_code[1] : \'S\';\n'
    '\ttlv->country_code[2] = 0;\n'
    '\n'
    '\tif (awdl_is_slave_5g(state)) {\n'
    '\t\ttlv->social_channels = htole16(AWDL_SOCIAL_CHANNEL_6_BIT |\n'
    '\t\t                               AWDL_SOCIAL_CHANNEL_44_BIT |\n'
    '\t\t                               AWDL_SOCIAL_CHANNEL_149_BIT);\n'
    '\t} else if (awdl_chan_num(state->channel.master, AWDL_CHAN_ENC_OPCLASS) == 6) {\n'
    '\t\ttlv->social_channels = htole16(AWDL_SOCIAL_CHANNEL_6_BIT);\n'
    '\t} else if (awdl_chan_num(state->channel.master, AWDL_CHAN_ENC_OPCLASS) == 44) {\n'
    '\t\ttlv->social_channels = htole16(AWDL_SOCIAL_CHANNEL_44_BIT);\n'
    '\t} else { // 149\n'
    '\t\ttlv->social_channels = htole16(AWDL_SOCIAL_CHANNEL_149_BIT);\n'
    '\t}\n',
    'owl tx.c TLV12 peer-inherited country code and Slave social_channels 0x0007',
)
patch_once(
    owl_core_c,
    'Only Sync Master (height == 0) emits steady-state PSFs',
    'void awdl_send_psf(struct ev_loop *loop, ev_timer *handle, int revents) {\n'
    '\t(void) loop;\n'
    '\t(void) revents;\n'
    '\tawdl_send_action(handle->data, AWDL_ACTION_PSF);\n'
    '}\n',
    'void awdl_send_psf(struct ev_loop *loop, ev_timer *handle, int revents) {\n'
    '\t(void) loop;\n'
    '\t(void) revents;\n'
    '\tstruct daemon_state *state = handle->data;\n'
    '\t/* Only Sync Master (height == 0) emits steady-state PSFs; Slave stays silent\n'
    '\t * except during a short 2.5 s discovery burst right after hot MAC rotation. */\n'
    '\tif (state->awdl_state.election.height > 0 && clock_time_us() >= g_psf_burst_until_us)\n'
    '\t\treturn;\n'
    '\tawdl_send_action(state, AWDL_ACTION_PSF);\n'
    '}\n',
    'owl core.c suppress Slave PSF except during post-rotation burst',
)
patch_once(
    owl_core_c,
    'uint64_t mif_offset = awdl_state->sync.aw_period / 2;',
    '\t/* schedule next in the middle of EAW */\n'
    '\tev_timer_rearm(loop, timer, usec_to_sec(next_aw + ieee80211_tu_to_usec(eaw_len / 2)));\n',
    '\t/* Schedule MIF at +8 TU (half AW) into AW#0 (dc=56, rem=8), 24 ms clear of\n'
    '\t * Apple\'s MIF at dc=31..33 to reduce collision and sync jitter. */\n'
    '\tuint64_t mif_offset = awdl_state->sync.aw_period / 2;\n'
    '\tif (mif_offset == 0)\n'
    '\t\tmif_offset = eaw_len / 2;\n'
    '\tev_timer_rearm(loop, timer, usec_to_sec(next_aw + ieee80211_tu_to_usec(mif_offset)));\n',
    'owl core.c MIF phase at +8 TU (dc=56)',
)

# 16. Layer-2 deterministic black-hole self-healing (#231): in-process ephemeral
#     AWDL MAC rotation (host_if_set_address + RADIO_LINK_SET_ADDRESS + bh_watchdog)
#     with ZERO Wintun teardown, ZERO radio restart, and ZERO driver/firmware touch.
_awdl_helpers = pathlib.Path(__file__).resolve().parent / 'awdl'
(root / 'awdl' / 'win' / 'bh_watchdog.h').write_bytes((_awdl_helpers / 'bh_watchdog.h').read_bytes())
(root / 'awdl' / 'tests' / 'bh_watchdog_test.c').write_bytes((_awdl_helpers / 'bh_watchdog_test.c').read_bytes())
(root / 'awdl' / 'tests' / 'slave_frame_test.c').write_bytes((_awdl_helpers / 'slave_frame_test.c').read_bytes())
print('bh_watchdog.h + bh_watchdog_test.c + slave_frame_test.c: staged')

patch_once(
    host_if_h,
    'host_if_set_address',
    '/* Removes the adapter again. */\n'
    'void host_if_close(struct host_if *host);\n',
    '/* Atomically swaps the adapter\'s sole IPv6 link-local address in place\n'
    ' * (creates new preferred address before removing old). Returns 0 on success. */\n'
    'int host_if_set_address(struct host_if *host, const uint8_t address[16]);\n'
    '/* Removes the adapter again. */\n'
    'void host_if_close(struct host_if *host);\n',
    'host_if.h host_if_set_address declaration',
)
patch_once(
    host_if_c,
    'CRITICAL_SECTION address_lock;',
    '\tNET_LUID luid;\n'
    '\tIN6_ADDR address;\n'
    '\tHANDLE address_watch;\n'
    '};\n',
    '\tNET_LUID luid;\n'
    '\tCRITICAL_SECTION address_lock;\n'
    '\tint lock_init;\n'
    '\tIN6_ADDR address;\n'
    '\tIN6_ADDR pending_address;\n'
    '\tint has_pending;\n'
    '\tHANDLE address_watch;\n'
    '};\n',
    'host_if.c address_lock and pending_address fields',
)
patch_once(
    host_if_c,
    'int host_if_set_address(struct host_if *host, const uint8_t address[16])',
    'static void remove_other_link_local(const struct host_if *host) {\n'
    '\tMIB_UNICASTIPADDRESS_TABLE *table;\n'
    '\tif (GetUnicastIpAddressTable(AF_INET6, &table) != NO_ERROR)\n'
    '\t\treturn;\n'
    '\tfor (ULONG i = 0; i < table->NumEntries; i++) {\n'
    '\t\tMIB_UNICASTIPADDRESS_ROW *row = &table->Table[i];\n'
    '\t\tconst IN6_ADDR *address = &row->Address.Ipv6.sin6_addr;\n'
    '\t\tif (row->InterfaceLuid.Value == host->luid.Value &&\n'
    '\t\t    IN6_IS_ADDR_LINKLOCAL(address) && !IN6_ADDR_EQUAL(address, &host->address))\n'
    '\t\t\tDeleteUnicastIpAddressEntry(row);\n'
    '\t}\n'
    '\tFreeMibTable(table);\n'
    '}\n',
    'static int is_in6_linklocal(const IN6_ADDR *a) {\n'
    '\treturn a->s6_bytes[0] == 0xfe && (a->s6_bytes[1] & 0xc0u) == 0x80u;\n'
    '}\n'
    '\n'
    'static int in6_equal(const IN6_ADDR *a, const IN6_ADDR *b) {\n'
    '\treturn memcmp(a->s6_bytes, b->s6_bytes, 16) == 0;\n'
    '}\n'
    '\n'
    'static void remove_other_link_local(struct host_if *host) {\n'
    '\tMIB_UNICASTIPADDRESS_TABLE *table;\n'
    '\tif (GetUnicastIpAddressTable(AF_INET6, &table) != NO_ERROR)\n'
    '\t\treturn;\n'
    '\t/* Snapshot allowed addresses AFTER enumerating the table: because\n'
    '\t * host_if_set_address publishes pending_address under address_lock BEFORE\n'
    '\t * CreateUnicastIpAddressEntry, any newly created address visible in `table`\n'
    '\t * is guaranteed to match `keep` or `pending` (eliminates TOCTOU deletion). */\n'
    '\tIN6_ADDR keep, pending;\n'
    '\tint has_pending;\n'
    '\tEnterCriticalSection(&host->address_lock);\n'
    '\tkeep = host->address;\n'
    '\tpending = host->pending_address;\n'
    '\thas_pending = host->has_pending;\n'
    '\tLeaveCriticalSection(&host->address_lock);\n'
    '\n'
    '\tfor (ULONG i = 0; i < table->NumEntries; i++) {\n'
    '\t\tMIB_UNICASTIPADDRESS_ROW *row = &table->Table[i];\n'
    '\t\tconst IN6_ADDR *address = &row->Address.Ipv6.sin6_addr;\n'
    '\t\tif (row->InterfaceLuid.Value == host->luid.Value &&\n'
    '\t\t    is_in6_linklocal(address) && !in6_equal(address, &keep) &&\n'
    '\t\t    !(has_pending && in6_equal(address, &pending)))\n'
    '\t\t\tDeleteUnicastIpAddressEntry(row);\n'
    '\t}\n'
    '\tFreeMibTable(table);\n'
    '}\n'
    '\n'
    'int host_if_set_address(struct host_if *host, const uint8_t address[16]) {\n'
    '\tif (!host)\n'
    '\t\treturn -1;\n'
    '\tIN6_ADDR next;\n'
    '\tmemcpy(&next, address, sizeof(next));\n'
    '\n'
    '\tEnterCriticalSection(&host->address_lock);\n'
    '\tif (in6_equal(&host->address, &next)) {\n'
    '\t\tLeaveCriticalSection(&host->address_lock);\n'
    '\t\treturn 0;\n'
    '\t}\n'
    '\thost->pending_address = next;\n'
    '\thost->has_pending = 1;\n'
    '\tLeaveCriticalSection(&host->address_lock);\n'
    '\n'
    '\tMIB_UNICASTIPADDRESS_ROW row;\n'
    '\tInitializeUnicastIpAddressEntry(&row);\n'
    '\trow.InterfaceLuid = host->luid;\n'
    '\trow.Address.Ipv6.sin6_family = AF_INET6;\n'
    '\trow.Address.Ipv6.sin6_addr = next;\n'
    '\trow.OnLinkPrefixLength = LINK_LOCAL_PREFIX_BITS;\n'
    '\trow.DadState = IpDadStatePreferred;\n'
    '\tDWORD error = CreateUnicastIpAddressEntry(&row);\n'
    '\tif (error != NO_ERROR && error != ERROR_OBJECT_ALREADY_EXISTS) {\n'
    '\t\tEnterCriticalSection(&host->address_lock);\n'
    '\t\thost->has_pending = 0;\n'
    '\t\tLeaveCriticalSection(&host->address_lock);\n'
    '\t\tfprintf(stderr, "awdl0 IPv6 rotate CreateUnicastIpAddressEntry failed (error %lu)\\n",\n'
    '\t\t\terror);\n'
    '\t\treturn -1;\n'
    '\t}\n'
    '\n'
    '\tEnterCriticalSection(&host->address_lock);\n'
    '\thost->address = next;\n'
    '\thost->has_pending = 0;\n'
    '\tLeaveCriticalSection(&host->address_lock);\n'
    '\n'
    '\tremove_other_link_local(host);\n'
    '\treturn 0;\n'
    '}\n',
    'host_if.c thread-safe remove_other_link_local and host_if_set_address',
)
patch_once(
    host_if_c,
    'row->InterfaceLuid.Value != host->luid.Value',
    'static VOID CALLBACK on_address_change(PVOID context, PMIB_UNICASTIPADDRESS_ROW row,\n'
    '\t\t\t\t       MIB_NOTIFICATION_TYPE type) {\n'
    '\t(void) row;\n'
    '\tif (type != MibDeleteInstance)\n'
    '\t\tremove_other_link_local(context);\n'
    '}\n',
    'static VOID CALLBACK on_address_change(PVOID context, PMIB_UNICASTIPADDRESS_ROW row,\n'
    '\t\t\t\t       MIB_NOTIFICATION_TYPE type) {\n'
    '\tstruct host_if *host = context;\n'
    '\tif (row && row->InterfaceLuid.Value != host->luid.Value)\n'
    '\t\treturn;\n'
    '\tif (type != MibDeleteInstance)\n'
    '\t\tremove_other_link_local(host);\n'
    '}\n',
    'host_if.c filter unrelated NIC notifications in on_address_change',
)
patch_once(
    host_if_c,
    'InitializeCriticalSection(&host->address_lock);',
    '\tif (!host)\n'
    '\t\treturn fail(host, error, error_len, "out of memory", ERROR_OUTOFMEMORY);\n'
    '\tmemcpy(&host->address, address, sizeof(host->address));\n',
    '\tif (!host)\n'
    '\t\treturn fail(host, error, error_len, "out of memory", ERROR_OUTOFMEMORY);\n'
    '\tInitializeCriticalSection(&host->address_lock);\n'
    '\thost->lock_init = 1;\n'
    '\tmemcpy(&host->address, address, sizeof(host->address));\n',
    'host_if.c init address_lock',
)
patch_once(
    host_if_c,
    'DeleteCriticalSection(&host->address_lock);',
    '\tif (host->dll)\n'
    '\t\tFreeLibrary(host->dll);\n'
    '\tfree(host);\n',
    '\tif (host->dll)\n'
    '\t\tFreeLibrary(host->dll);\n'
    '\tif (host->lock_init)\n'
    '\t\tDeleteCriticalSection(&host->address_lock);\n'
    '\tfree(host);\n',
    'host_if.c delete address_lock after CancelMibChangeNotify2',
)

patch_once(
    win_internal_h,
    'winawdl_rotate_host_and_radio',
    'unsigned long long winawdl_unicast_rx(void);\n',
    'unsigned long long winawdl_unicast_rx(void);\n'
    'struct io_state;\n'
    'struct ether_addr;\n'
    '/* Hot-rotates radio MAC + Wintun IPv6 in place (zero adapter/radio restart). */\n'
    'int winawdl_rotate_host_and_radio(struct io_state *io, struct ether_addr *new_mac);\n'
    '/* Enables (default 1) or disables (-R) automatic black-hole MAC rotation. */\n'
    'void winawdl_set_bh_rotation(int enable);\n'
    'int winawdl_bh_rotation_enabled(void);\n',
    'win_internal.h hot MAC rotation & watchdog toggle declarations',
)
patch_once(
    io_win_c,
    'winawdl_rotate_host_and_radio(struct io_state *io',
    '/* The address the service asked for, or a random one. */\n'
    'static int choose_ether_addr(struct ether_addr *addr) {\n'
    '\tif (fixed_ether_addr_set) {\n'
    '\t\t*addr = fixed_ether_addr;\n'
    '\t\treturn 0;\n'
    '\t}\n'
    '\treturn random_ether_addr(addr);\n'
    '}\n',
    '/* The address the service asked for, or a random one. */\n'
    'static int choose_ether_addr(struct ether_addr *addr) {\n'
    '\tif (fixed_ether_addr_set) {\n'
    '\t\t*addr = fixed_ether_addr;\n'
    '\t\treturn 0;\n'
    '\t}\n'
    '\treturn random_ether_addr(addr);\n'
    '}\n'
    '\n'
    'static int bh_rotation_enabled = 1;\n'
    'static int has_cur_ip6;\n'
    'static uint8_t cur_ip6[16];\n'
    '\n'
    'void winawdl_set_bh_rotation(int enable) {\n'
    '\tbh_rotation_enabled = enable ? 1 : 0;\n'
    '}\n'
    '\n'
    'int winawdl_bh_rotation_enabled(void) {\n'
    '\treturn bh_rotation_enabled;\n'
    '}\n'
    '\n'
    'int winawdl_rotate_host_and_radio(struct io_state *io, struct ether_addr *new_mac) {\n'
    '\tif (!io || !wlan.radio || !new_mac)\n'
    '\t\treturn -EINVAL;\n'
    '\tstruct ether_addr old_mac = io->if_ether_addr;\n'
    '\tstruct ether_addr cand;\n'
    '\tint got = 0;\n'
    '\tfor (int tries = 0; tries < 4; tries++) {\n'
    '\t\tif (random_ether_addr(&cand) < 0)\n'
    '\t\t\treturn -EIO;\n'
    '\t\tif (memcmp(&cand, &old_mac, sizeof(cand)) != 0) {\n'
    '\t\t\tgot = 1;\n'
    '\t\t\tbreak;\n'
    '\t\t}\n'
    '\t}\n'
    '\tif (!got)\n'
    '\t\treturn -EIO;\n'
    '\n'
    '\t/* 1. Update radio MAC first (resets radio HW MAC/BA/retry state in place). */\n'
    '\tif (radio_client_send(wlan.radio, RADIO_LINK_SET_ADDRESS,\n'
    '\t\t\t      cand.ether_addr_octet, ETHER_ADDR_LEN) < 0)\n'
    '\t\treturn -EIO;\n'
    '\n'
    '\t/* 2. Swap Wintun IPv6 link-local in place (gives radio pipe time to apply). */\n'
    '\tstruct in6_addr new_in6;\n'
    '\trfc4291_addr(&cand, &new_in6);\n'
    '\tif (host && host_if_set_address(host, new_in6.s6_addr) < 0) {\n'
    '\t\t/* Roll back radio MAC if Windows IP Helper rejected the new IPv6. */\n'
    '\t\tradio_client_send(wlan.radio, RADIO_LINK_SET_ADDRESS,\n'
    '\t\t\t\t  old_mac.ether_addr_octet, ETHER_ADDR_LEN);\n'
    '\t\treturn -EIO;\n'
    '\t}\n'
    '\n'
    '\t/* 3. Drop half-merged segments for the retired IPv6 & update allowlist. */\n'
    '\tmemset(&merge, 0, sizeof(merge));\n'
    '\tmemcpy(cur_ip6, new_in6.s6_addr, sizeof(cur_ip6));\n'
    '\thas_cur_ip6 = 1;\n'
    '\tio->if_ether_addr = cand;\n'
    '\t*new_mac = cand;\n'
    '\treturn 0;\n'
    '}\n',
    'io_win.c winawdl_rotate_host_and_radio implementation',
)
patch_once(
    io_win_c,
    'memcpy(cur_ip6, address.s6_addr, sizeof(cur_ip6));',
    '\tif (!host) {\n'
    '\t\tlog_warn("no host interface, AWDL data will be dropped: %s", error);\n'
    '\t\treturn;\n'
    '\t}\n'
    '\tstate->host_fd = ev_win_fd_for_handle(host_if_read_event(host));\n',
    '\tif (!host) {\n'
    '\t\tlog_warn("no host interface, AWDL data will be dropped: %s", error);\n'
    '\t\treturn;\n'
    '\t}\n'
    '\tmemcpy(cur_ip6, address.s6_addr, sizeof(cur_ip6));\n'
    '\thas_cur_ip6 = 1;\n'
    '\tstate->host_fd = ev_win_fd_for_handle(host_if_read_event(host));\n',
    'io_win.c record initial cur_ip6 allowlist',
)
patch_once(
    io_win_c,
    'if (has_cur_ip6 && packet_len >= 40 && packet[8] == 0xfe && packet[9] == 0x80 &&',
    '\t\tint packet_len = host_if_read(host, packet);\n'
    '\t\tif (packet_len == 0)\n'
    '\t\t\treturn -EWOULDBLOCK;\n'
    '\t\tint frame_len = host_frame_from_ip6(\n',
    '\t\tint packet_len = host_if_read(host, packet);\n'
    '\t\tif (packet_len == 0)\n'
    '\t\t\treturn -EWOULDBLOCK;\n'
    '\t\t/* Drop lingering packets from any retired or auto-assigned link-local IPv6. */\n'
    '\t\tif (has_cur_ip6 && packet_len >= 40 && packet[8] == 0xfe && packet[9] == 0x80 &&\n'
    '\t\t    memcmp(packet + 8, cur_ip6, 16) != 0)\n'
    '\t\t\tcontinue;\n'
    '\t\tint frame_len = host_frame_from_ip6(\n',
    'io_win.c drop stale packets from non-current link-local IPv6',
)

owl_peers_h = root / 'upstream' / 'owl' / 'src' / 'peers.h'
owl_peers_c = root / 'upstream' / 'owl' / 'src' / 'peers.c'
patch_once(
    owl_peers_h,
    'signed char last_rssi;',
    '\tuint8_t version;\n'
    '\tuint8_t devclass;\n',
    '\tuint8_t version;\n'
    '\tuint8_t devclass;\n'
    '\tsigned char last_rssi;\n',
    'owl peers.h record latest Action-frame RSSI per peer for black-hole watchdog',
)
patch_once(
    owl_peers_c,
    'peer->last_rssi = 0;',
    '\tpeer->devclass = 0;\n'
    '\tpeer->version = 0;\n',
    '\tpeer->devclass = 0;\n'
    '\tpeer->version = 0;\n'
    '\tpeer->last_rssi = 0;\n',
    'owl peers.c zero-initialize last_rssi in awdl_peer_new',
)
patch_once(
    owl_rx_c,
    'peer->last_rssi = rssi;',
    '\tlog_trace("awdl_action: receive %s from %s (rssi %d)", awdl_frame_as_str(subtype), ether_ntoa(&peer->addr), rssi);\n',
    '\tpeer->last_rssi = rssi;\n'
    '\tlog_trace("awdl_action: receive %s from %s (rssi %d)", awdl_frame_as_str(subtype), ether_ntoa(&peer->addr), rssi);\n',
    'owl rx.c store latest Action-frame RSSI on peer',
)

patch_once(
    owl_core_c,
    '#include "bh_watchdog.h"',
    '#include "schedule.h"\n',
    '#include "schedule.h"\n'
    '#include "bh_watchdog.h"\n'
    '#include "win_internal.h"\n',
    'owl core.c include bh_watchdog.h and win_internal.h',
)
patch_once(
    owl_core_c,
    'static struct bh_watchdog g_bh_wd;',
    '#define POLL_NEW_UNICAST 0x1\n'
    '#define POLL_NEW_MULTICAST 0x2\n',
    '#define POLL_NEW_UNICAST 0x1\n'
    '#define POLL_NEW_MULTICAST 0x2\n'
    '\n'
    'static struct bh_watchdog g_bh_wd;\n'
    'static uint64_t g_psf_burst_until_us;\n'
    '\n'
    'static void awdl_check_blackhole(struct daemon_state *state, const struct awdl_peer *peer,\n'
    '\t\t\t\t uint64_t now) {\n'
    '\tif (!bh_watchdog_on_tx(&g_bh_wd, peer->addr.ether_addr_octet, now, peer->last_update,\n'
    '\t\t\t       (int) peer->last_rssi))\n'
    '\t\treturn;\n'
    '\tstruct ether_addr old_mac = state->io.if_ether_addr;\n'
    '\tstruct ether_addr new_mac;\n'
    '\tif (winawdl_rotate_host_and_radio(&state->io, &new_mac) < 0) {\n'
    '\t\tlog_warn("unicast black hole detected, but hot MAC rotation failed; backing off 5 s");\n'
    '\t\tbh_watchdog_note_failed(&g_bh_wd, now);\n'
    '\t\treturn;\n'
    '\t}\n'
    '\tstate->awdl_state.self_address = new_mac;\n'
    '\tstate->awdl_state.election.self_addr = new_mac;\n'
    '\tif (state->awdl_state.election.height == 0) {\n'
    '\t\tstate->awdl_state.election.master_addr = new_mac;\n'
    '\t\tstate->awdl_state.election.sync_addr = new_mac;\n'
    '\t}\n'
    '\tstate->awdl_state.sequence_number = 0;\n'
    '\tstate->ieee80211_state.sequence_number = 0;\n'
    '\t/* Discard queued multicast frames stamped with the retired MAC. */\n'
    '\twhile (!circular_buf_empty(state->tx_queue_multicast)) {\n'
    '\t\tvoid *stale = NULL;\n'
    '\t\tif (circular_buf_get(state->tx_queue_multicast, &stale, 0) == 0 && stale)\n'
    '\t\t\tbuf_free((struct buf *) stale);\n'
    '\t}\n'
    '\tbh_watchdog_note_rotated(&g_bh_wd, now);\n'
    '\tchar old_s[18], new_s[18], peer_s[18];\n'
    '\tsnprintf(old_s, sizeof(old_s), "%s", ether_ntoa(&old_mac));\n'
    '\tsnprintf(new_s, sizeof(new_s), "%s", ether_ntoa(&new_mac));\n'
    '\tsnprintf(peer_s, sizeof(peer_s), "%s", ether_ntoa(&peer->addr));\n'
    '\tlog_warn("unicast black hole detected (%u unanswered tx over %llu ms while peer %s active, rssi=%d); "\n'
    '\t\t "rotated AWDL MAC %s -> %s (rotation #%u)",\n'
    '\t\t g_bh_wd.trigger_tx, (unsigned long long) (g_bh_wd.trigger_elapsed_us / 1000ULL),\n'
    '\t\t peer_s, (int) peer->last_rssi, old_s, new_s, g_bh_wd.rotate_count);\n'
    '\t/* Briefly emit PSFs for 2.5 s alongside MIFs so an idle peer (present=3/16)\n'
    '\t * executes PEER_ADD(new_mac) promptly instead of waiting 10-18 s on MIF alone. */\n'
    '\tg_psf_burst_until_us = now + 2500000ULL;\n'
    '\tif (awdl_chan_num(state->awdl_state.channel.current, state->awdl_state.channel.enc) > 0) {\n'
    '\t\tawdl_send_action(state, AWDL_ACTION_PSF);\n'
    '\t\tawdl_send_action(state, AWDL_ACTION_MIF);\n'
    '\t}\n'
    '}\n',
    'owl core.c awdl_check_blackhole hot MAC rotation handler',
)
patch_once(
    owl_core_c,
    'bh_watchdog_on_rx(&g_bh_wd, clock_time_us());',
    '\tfor (struct buf **packet = packets; packet < data.next; packet++) {\n'
    '\t\tif (result == RX_OK)\n'
    '\t\t\thost_send(&state->io, buf_data(*packet), buf_len(*packet));\n'
    '\t\tbuf_free(*packet);\n'
    '\t}\n',
    '\tfor (struct buf **packet = packets; packet < data.next; packet++) {\n'
    '\t\tif (result == RX_OK) {\n'
    '\t\t\tif (buf_len(*packet) >= ETHER_LENGTH &&\n'
    '\t\t\t    memcmp(buf_data(*packet), state->awdl_state.self_address.ether_addr_octet,\n'
    '\t\t\t           ETHER_ADDR_LEN) == 0) {\n'
    '\t\t\t\tg_psf_burst_until_us = 0;\n'
    '\t\t\t\tbh_watchdog_on_rx(&g_bh_wd, clock_time_us());\n'
    '\t\t\t}\n'
    '\t\t\thost_send(&state->io, buf_data(*packet), buf_len(*packet));\n'
    '\t\t}\n'
    '\t\tbuf_free(*packet);\n'
    '\t}\n',
    'owl core.c reset black-hole watchdog on over-the-air unicast RX addressed to self',
)
patch_once(
    owl_core_c,
    'bh_watchdog_eth_expects_reply(',
    '\t\t\t\tawdl_send_data(state->next, &state->io, &state->awdl_state, &state->ieee80211_state);\n'
    '\t\t\t\tbuf_free(state->next);\n'
    '\t\t\t\tstate->next = NULL;\n'
    '\t\t\t\tstate->awdl_state.stats.tx_data_unicast++;\n',
    '\t\t\t\tint expect_reply = bh_watchdog_eth_expects_reply(buf_data(state->next), buf_len(state->next));\n'
    '\t\t\t\tint tx_rc = awdl_send_data(state->next, &state->io, &state->awdl_state, &state->ieee80211_state);\n'
    '\t\t\t\tbuf_free(state->next);\n'
    '\t\t\t\tstate->next = NULL;\n'
    '\t\t\t\tstate->awdl_state.stats.tx_data_unicast++;\n'
    '\t\t\t\tif (expect_reply && tx_rc == TX_OK)\n'
    '\t\t\t\t\tawdl_check_blackhole(state, peer, now);\n',
    'owl core.c run black-hole watchdog on reply-expecting unicast TX (TCP / ICMPv6 Echo)',
)
patch_once(
    owl_core_c,
    'bh_watchdog_init(&g_bh_wd, winawdl_bh_rotation_enabled());',
    '\tstate->next = NULL;\n'
    '\tstate->tx_queue_multicast = circular_buf_init(16);\n',
    '\tbh_watchdog_init(&g_bh_wd, winawdl_bh_rotation_enabled());\n'
    '\tg_psf_burst_until_us = 0;\n'
    '\tstate->next = NULL;\n'
    '\tstate->tx_queue_multicast = circular_buf_init(16);\n',
    'owl core.c init bh_watchdog in awdl_init',
)
# 16b. Tell the watchdog in how many slots the peer is on our channel, so that it
#      does not take an idle iPhone for a black hole (bh_watchdog.h, #537).
patch_once(
    owl_core_c,
    'peer_slots, (int) peer->last_rssi',
    '\tif (!bh_watchdog_on_tx(&g_bh_wd, peer->addr.ether_addr_octet, now, peer->last_update,\n'
    '\t\t\t       (int) peer->last_rssi))\n',
    '\t/* Our own sequence has the same channel in every slot. */\n'
    '\tconst struct awdl_channel_state *own = &state->awdl_state.channel;\n'
    '\tint peer_slots = 0;\n'
    '\tfor (int i = 0; i < AWDL_CHANSEQ_LENGTH; i++)\n'
    '\t\tif (awdl_chan_num(peer->sequence[i], own->enc) == awdl_chan_num(own->sequence[i], own->enc))\n'
    '\t\t\tpeer_slots++;\n'
    '\tif (!bh_watchdog_on_tx(&g_bh_wd, peer->addr.ether_addr_octet, now, peer->last_update,\n'
    '\t\t\t       peer_slots, (int) peer->last_rssi))\n',
    'owl core.c black-hole watchdog gets the slots the peer spends on our channel',
)

patch_once(
    main_c,
    'getopt(argc, argv, "a:c:nrs:lj:HM:R',
    '\twhile ((option = getopt(argc, argv, "a:c:nrs:lj:HM:v")) != -1) {\n',
    '\twhile ((option = getopt(argc, argv, "a:c:nrs:lj:HM:Rv")) != -1) {\n',
    'main.c getopt -R (disable auto MAC rotation)',
)
patch_once(
    main_c,
    "option == 'R'",
    "\t\t} else if (option == 'M') {\n"
    '\t\t\thost_mtu = (unsigned long) atoi(optarg);\n'
    '\t\t\thost_if_set_mtu(host_mtu);\n'
    "\t\t} else if (option == 'a') {\n",
    "\t\t} else if (option == 'M') {\n"
    '\t\t\thost_mtu = (unsigned long) atoi(optarg);\n'
    '\t\t\thost_if_set_mtu(host_mtu);\n'
    "\t\t} else if (option == 'R') {\n"
    '\t\t\twinawdl_set_bh_rotation(0);\n'
    "\t\t} else if (option == 'a') {\n",
    'main.c handle -R flag',
)
patch_once(
    main_c,
    '[-R]',
    '\t\t\t\t"usage: %s [-c 6|44|149] [-a mac] [-n] [-r] [-s 1|2] [-l] [-j us] [-v] "\n',
    '\t\t\t\t"usage: %s [-c 6|44|149] [-a mac] [-H] [-M mtu] [-R] [-n] [-r] "\n'
    '\t\t\t\t"[-s 1|2] [-l] [-j us] [-v] "\n',
    'main.c usage -R',
)
patch_once(
    main_c,
    'automatic black-hole MAC rotation disabled (-R)',
    '\tif (enable_he || host_mtu != 1450)\n'
    '\t\tlog_info("experimental high-throughput: HE80=%d, MTU=%lu", enable_he, host_mtu);\n',
    '\tif (enable_he || host_mtu != 1450)\n'
    '\t\tlog_info("experimental high-throughput: HE80=%d, MTU=%lu", enable_he, host_mtu);\n'
    '\tif (!winawdl_bh_rotation_enabled())\n'
    '\t\tlog_info("automatic black-hole MAC rotation disabled (-R)");\n',
    'main.c log when -R disables rotation',
)

awdl_cmake = root / 'awdl' / 'CMakeLists.txt'
patch_once(
    awdl_cmake,
    'bh_watchdog_test',
    'add_executable(redact_test tests/redact_test.c win/redact.c)\n'
    'target_include_directories(redact_test PRIVATE win)\n'
    'target_compile_options(redact_test PRIVATE -Wall -Wextra -Werror)\n'
    'target_link_options(redact_test PRIVATE -static)\n',
    'add_executable(redact_test tests/redact_test.c win/redact.c)\n'
    'target_include_directories(redact_test PRIVATE win)\n'
    'target_compile_options(redact_test PRIVATE -Wall -Wextra -Werror)\n'
    'target_link_options(redact_test PRIVATE -static)\n'
    '\n'
    'add_executable(bh_watchdog_test tests/bh_watchdog_test.c)\n'
    'target_include_directories(bh_watchdog_test PRIVATE win)\n'
    'target_compile_options(bh_watchdog_test PRIVATE -Wall -Wextra -Werror)\n'
    'target_link_options(bh_watchdog_test PRIVATE -static)\n'
    '\n'
    'add_executable(slave_frame_test tests/slave_frame_test.c compat/ether.c)\n'
    'target_compile_options(slave_frame_test PRIVATE -Wall -Wextra -Werror)\n'
    'target_link_libraries(slave_frame_test PRIVATE awdl)\n'
    'target_link_options(slave_frame_test PRIVATE -static)\n',
    'CMakeLists.txt add bh_watchdog_test and slave_frame_test',
)

# 17. upstream/owl: keep a peer while it is still talking.  OWL drops a peer 2 s
#     after its last Action frame, and then drops every frame to and from it
#     (rx.c RX_IGNORE_PEER, core.c "Drop frame to non-peer") until its next MIF.
#     An iPhone or iPad in the middle of a transfer often sends no Action frame
#     we hear for 2-9 s (it is on our channel in a few slots only) while it keeps
#     sending Data: the TCP stream stalls, the black-hole watchdog (#16) then
#     rotates our address and the PC drops out of the share sheet.  Keep a peer
#     10 s after its last Action or Data frame, and let only peers heard in the
#     last 2 s take part in the election, as before.
owl_peers_h = root / 'upstream' / 'owl' / 'src' / 'peers.h'
owl_peers_c = root / 'upstream' / 'owl' / 'src' / 'peers.c'
owl_election_c = root / 'upstream' / 'owl' / 'src' / 'election.c'
owl_rx_c = root / 'upstream' / 'owl' / 'src' / 'rx.c'
owl_core_c = root / 'upstream' / 'owl' / 'daemon' / 'core.c'
patch_once(
    owl_peers_h,
    'uint64_t last_data;',
    'struct awdl_peer {\n'
    '\tconst struct ether_addr addr;\n'
    '\tuint64_t last_update;\n',
    '/* windrop: a peer stays in the table this long after its last Action or Data frame\n'
    ' * (PEERS_DEFAULT_TIMEOUT), but only peers whose Action frames were heard within\n'
    ' * AWDL_PEER_SYNC_TIMEOUT_US take part in the election. */\n'
    '#define AWDL_PEER_SYNC_TIMEOUT_US 2000000ULL\n'
    '\n'
    'struct awdl_peer {\n'
    '\tconst struct ether_addr addr;\n'
    '\tuint64_t last_update; /* last Action frame */\n'
    '\tuint64_t last_data; /* windrop: last Data frame */\n',
    'owl peers.h last_data and sync timeout',
)
patch_once(
    owl_peers_h,
    'uint64_t sync_after;',
    '\tuint64_t timeout;\n'
    '\tuint64_t clean_interval;\n'
    '};\n',
    '\tuint64_t timeout;\n'
    '\tuint64_t clean_interval;\n'
    '\tuint64_t sync_after; /* windrop: the election skips peers not heard since then */\n'
    '};\n',
    'owl peers.h sync_after',
)
patch_once(
    owl_peers_c,
    'PEERS_DEFAULT_TIMEOUT        10000000',
    '#define PEERS_DEFAULT_TIMEOUT        2000000 /* in ms */\n'
    '#define PEERS_DEFAULT_CLEAN_INTERVAL 1000000 /* in ms */\n',
    '/* windrop: was 2 s. An iPhone or iPad keeps sending Data while we hear none of its\n'
    ' * Action frames for 2-9 s (it is on our channel in a few slots only), and a peer\n'
    ' * dropped from this table loses every frame both ways until its next MIF: the\n'
    ' * transfer stalls and the black-hole watchdog then rotates our address. (Apple\n'
    ' * devices themselves age a silent peer out only after more than 12 s, see\n'
    ' * bh_watchdog.h.) Data frames from the peer also keep it here. */\n'
    '#define PEERS_DEFAULT_TIMEOUT        10000000 /* in us */\n'
    '#define PEERS_DEFAULT_CLEAN_INTERVAL 1000000 /* in us */\n',
    'owl peers.c 10 s peer timeout',
)
patch_once(
    owl_peers_c,
    'state->sync_after = 0;',
    '\tstate->clean_interval = PEERS_DEFAULT_CLEAN_INTERVAL;\n'
    '}\n',
    '\tstate->clean_interval = PEERS_DEFAULT_CLEAN_INTERVAL;\n'
    '\tstate->sync_after = 0;\n'
    '}\n',
    'owl peers.c init sync_after',
)
patch_once(
    owl_peers_c,
    'peer->last_data = 0;',
    '\tpeer->last_update = 0;\n',
    '\tpeer->last_update = 0;\n'
    '\tpeer->last_data = 0;\n',
    'owl peers.c init last_data',
)
patch_once(
    owl_peers_c,
    'uint64_t heard =',
    '\t\tif (peer->last_update < before) {\n',
    '\t\tuint64_t heard = peer->last_data > peer->last_update ? peer->last_data : peer->last_update;\n'
    '\t\tif (heard < before) {\n',
    'owl peers.c Data keeps a peer',
)
patch_once(
    owl_rx_c,
    'peer->last_data = clock_time_us();',
    '\tif (awdl_peer_get(state->peers.peers, src, NULL) != PEERS_OK)\n'
    '\t\treturn RX_IGNORE_PEER;\n',
    '\tstruct awdl_peer *peer;\n'
    '\tif (awdl_peer_get(state->peers.peers, src, &peer) != PEERS_OK)\n'
    '\t\treturn RX_IGNORE_PEER;\n'
    '\t/* windrop: a peer sending Data is on our channel; keep it in the table. */\n'
    '\tpeer->last_data = clock_time_us();\n',
    'owl rx.c Data refreshes the peer',
)
patch_once(
    owl_election_c,
    'peers->sync_after',
    '\t\tif (!peer->is_valid)\n'
    '\t\t\tcontinue; /* reject: not a valid peer */\n',
    '\t\tif (!peer->is_valid)\n'
    '\t\t\tcontinue; /* reject: not a valid peer */\n'
    '\t\tif (peer->last_update < peers->sync_after)\n'
    '\t\t\tcontinue; /* reject (windrop): kept for its Data, but its Action frames are old */\n',
    'owl election.c follow only fresh peers',
)
patch_once(
    owl_core_c,
    'peers.sync_after =',
    '\tstate = (struct daemon_state *) timer->data;\n'
    '\tcutoff_time = clock_time_us() - state->awdl_state.peers.timeout;\n',
    '\tstate = (struct daemon_state *) timer->data;\n'
    '\tuint64_t now = clock_time_us();\n'
    '\tcutoff_time = now - state->awdl_state.peers.timeout;\n'
    '\t/* windrop: follow only peers heard in the last 2 s, as before the longer timeout */\n'
    '\tstate->awdl_state.peers.sync_after = now > AWDL_PEER_SYNC_TIMEOUT_US ? now - AWDL_PEER_SYNC_TIMEOUT_US : 0;\n',
    'owl core.c election cutoff',
)
(root / 'awdl' / 'tests' / 'peer_aging_test.c').write_bytes((_awdl_helpers / 'peer_aging_test.c').read_bytes())
print('peer_aging_test.c: staged')
patch_once(
    awdl_cmake,
    'peer_aging_test',
    'add_executable(slave_frame_test tests/slave_frame_test.c compat/ether.c)\n'
    'target_compile_options(slave_frame_test PRIVATE -Wall -Wextra -Werror)\n'
    'target_link_libraries(slave_frame_test PRIVATE awdl)\n'
    'target_link_options(slave_frame_test PRIVATE -static)\n',
    'add_executable(slave_frame_test tests/slave_frame_test.c compat/ether.c)\n'
    'target_compile_options(slave_frame_test PRIVATE -Wall -Wextra -Werror)\n'
    'target_link_libraries(slave_frame_test PRIVATE awdl)\n'
    'target_link_options(slave_frame_test PRIVATE -static)\n'
    '\n'
    'add_executable(peer_aging_test tests/peer_aging_test.c compat/ether.c)\n'
    'target_compile_options(peer_aging_test PRIVATE -Wall -Wextra -Werror)\n'
    'target_link_libraries(peer_aging_test PRIVATE awdl)\n'
    'target_link_options(peer_aging_test PRIVATE -static)\n',
    'CMakeLists.txt add peer_aging_test',
)

# 18. OWL election iterator leak fix, immediate first-peer sync/election, and
#     throttled 3.5 s Slave PSF wake bursts for fast Apple PEER_ADD on peer
#     arrival, deep-idle slot wake (<=2 -> >=4), multicast mDNS, and outbound
#     unicast after >=10 s RX silence (zero idle MAC rotation; keeps #537 guard).
patch_once(
    owl_election_c,
    'awdl_peers_it_free(it);',
    '\t\t/* accept: otherwise */\n'
    '\t\tmaster_state = peer_state;\n'
    '\t}\n'
    '\n'
    '\tif (state != master_state) { /* adopt new master */\n',
    '\t\t/* accept: otherwise */\n'
    '\t\tmaster_state = peer_state;\n'
    '\t}\n'
    '\tawdl_peers_it_free(it);\n'
    '\n'
    '\tif (state != master_state) { /* adopt new master */\n',
    'owl election.c free peer iterator in awdl_election_run',
)
patch_once(
    owl_rx_c,
    'Immediate election on first valid peer',
    '\twhile ((len = read_tlv(frame, 0, &tlv_type, &tlv_len, &tlv_value)) > 0) {\n'
    '\t\tconst struct buf *tlv_buf = buf_new_const(tlv_value, tlv_len);\n'
    '\t\tif (!tlv_buf)\n'
    '\t\t\treturn RX_UNEXPECTED_VALUE;\n'
    '\t\tint result = awdl_handle_tlv(peer, tlv_type, tlv_buf, state, tsft);\n'
    '\t\tif (state->tlv_cb)\n'
    '\t\t\tstate->tlv_cb(peer, tlv_type, tlv_buf, state, state->tlv_cb_data);\n'
    '\t\tbuf_free(tlv_buf);\n'
    '\t\tif (result < 0) {\n'
    '\t\t\tlog_warn("awdl_action: parsing error %s", awdl_tlv_as_str(tlv_type));\n'
    '\t\t\treturn RX_UNEXPECTED_FORMAT;\n'
    '\t\t}\n'
    '\t\tbuf_strip(frame, len);\n'
    '\t}\n'
    '\n'
    '\tif (buf_len(frame) > 0) {\n'
    '\t\tlog_debug("awdl_action: unexpected bytes (%d) at end of frame", buf_len(frame));\n'
    '\t\treturn RX_UNEXPECTED_FORMAT;\n'
    '\t}\n'
    '\n'
    '\tif (subtype == AWDL_ACTION_MIF)\n'
    '\t\tpeer->sent_mif = 1;\n'
    '\n'
    '\t/* update peer info after parsing all TLVs */\n'
    '\tawdl_peer_add(state->peers.peers, src, tsft, state->peer_cb, state->peer_cb_data);\n',
    '\tint has_sync = 0;\n'
    '\tuint16_t sync_next_aw = 0, sync_aw_counter = 0;\n'
    '\twhile ((len = read_tlv(frame, 0, &tlv_type, &tlv_len, &tlv_value)) > 0) {\n'
    '\t\tif (tlv_type == AWDL_SYNCHRONIZATON_PARAMETERS_TLV && tlv_len >= 31) {\n'
    '\t\t\tsync_next_aw = (uint16_t) (tlv_value[1] | (tlv_value[2] << 8));\n'
    '\t\t\tsync_aw_counter = (uint16_t) (tlv_value[29] | (tlv_value[30] << 8));\n'
    '\t\t\thas_sync = 1;\n'
    '\t\t}\n'
    '\t\tconst struct buf *tlv_buf = buf_new_const(tlv_value, tlv_len);\n'
    '\t\tif (!tlv_buf)\n'
    '\t\t\treturn RX_UNEXPECTED_VALUE;\n'
    '\t\tint result = awdl_handle_tlv(peer, tlv_type, tlv_buf, state, tsft);\n'
    '\t\tif (result >= 0 && state->tlv_cb)\n'
    '\t\t\tstate->tlv_cb(peer, tlv_type, tlv_buf, state, state->tlv_cb_data);\n'
    '\t\tbuf_free(tlv_buf);\n'
    '\t\tif (result < 0) {\n'
    '\t\t\tlog_warn("awdl_action: parsing error %s", awdl_tlv_as_str(tlv_type));\n'
    '\t\t\treturn RX_UNEXPECTED_FORMAT;\n'
    '\t\t}\n'
    '\t\tbuf_strip(frame, len);\n'
    '\t}\n'
    '\n'
    '\tif (buf_len(frame) > 0) {\n'
    '\t\tlog_debug("awdl_action: unexpected bytes (%d) at end of frame", buf_len(frame));\n'
    '\t\treturn RX_UNEXPECTED_FORMAT;\n'
    '\t}\n'
    '\n'
    '\tif (subtype == AWDL_ACTION_MIF)\n'
    '\t\tpeer->sent_mif = 1;\n'
    '\n'
    '\t/* update peer info after parsing all TLVs */\n'
    '\tint was_valid = peer->is_valid;\n'
    '\tawdl_peer_add(state->peers.peers, src, tsft, state->peer_cb, state->peer_cb_data);\n'
    '\n'
    '\t/* Immediate election on first valid peer transition so our AW clock locks\n'
    '\t * before the first SYN instead of waiting up to 1 s for awdl_clean_peers. */\n'
    '\tif (!was_valid && peer->is_valid &&\n'
    '\t    awdl_election_is_sync_master(&state->election, &state->self_address)) {\n'
    '\t\tawdl_election_run(&state->election, &state->peers);\n'
    '\t\tuint64_t eaw_tu = (uint64_t) state->sync.presence_mode * state->sync.aw_period;\n'
    '\t\tif (has_sync && sync_next_aw <= eaw_tu &&\n'
    '\t\t    awdl_election_is_sync_master(&state->election, &peer->addr))\n'
    '\t\t\tawdl_sync_update_last(tsft, sync_next_aw, sync_aw_counter, &state->sync);\n'
    '\t}\n',
    'owl rx.c immediate election/sync on first valid peer and valid-only tlv_cb',
)
patch_once(
    owl_peers_h,
    'signed char last_slots;',
    '\tsigned char last_rssi;\n',
    '\tsigned char last_rssi;\n'
    '\tsigned char last_slots;\n',
    'owl peers.h track previous matching channel slots per peer',
)
patch_once(
    owl_peers_c,
    'peer->last_slots = -1;',
    '\tpeer->last_rssi = 0;\n',
    '\tpeer->last_rssi = 0;\n'
    '\tpeer->last_slots = -1;\n',
    'owl peers.c initialize last_slots=-1 for new peer',
)
patch_once(
    owl_core_c,
    'awdl_maybe_peer_psf_wake(',
    'static struct bh_watchdog g_bh_wd;\n'
    'static uint64_t g_psf_burst_until_us;\n',
    '#define AWDL_PSF_BURST_US 3500000ULL\n'
    '\n'
    'static struct bh_watchdog g_bh_wd;\n'
    'static uint64_t g_psf_burst_until_us;\n'
    'static int g_new_peer_psf_pending;\n'
    'static struct ether_addr g_new_peer_mac;\n'
    'static int g_new_peer_rssi;\n'
    'static int g_wake_psf_pending;\n'
    'static struct ether_addr g_wake_psf_mac;\n'
    'static int g_wake_psf_rssi;\n'
    'static int g_wake_psf_prev_slots;\n'
    'static int g_wake_psf_cur_slots;\n'
    '\n'
    'static int awdl_peer_matching_slots(const struct awdl_state *awdl_state,\n'
    '\t\t\t\t    const struct awdl_peer *peer) {\n'
    '\tconst struct awdl_channel_state *own = &awdl_state->channel;\n'
    '\tint slots = 0;\n'
    '\tfor (int i = 0; i < AWDL_CHANSEQ_LENGTH; i++) {\n'
    '\t\tuint8_t own_ch = awdl_chan_num(own->sequence[i], own->enc);\n'
    '\t\tif (own_ch != 0 && own_ch == awdl_chan_num(peer->sequence[i], own->enc))\n'
    '\t\t\tslots++;\n'
    '\t}\n'
    '\treturn slots;\n'
    '}\n'
    '\n'
    'static void awdl_on_peer_tlv(struct awdl_peer *peer, uint8_t type,\n'
    '\t\t\t     const struct buf *val, struct awdl_state *awdl_state, void *arg) {\n'
    '\t(void) val;\n'
    '\t(void) arg;\n'
    '\tif (type != AWDL_CHAN_SEQ_TLV || !peer || !awdl_state)\n'
    '\t\treturn;\n'
    '\tint cur_slots = awdl_peer_matching_slots(awdl_state, peer);\n'
    '\tint prev_slots = (int) peer->last_slots;\n'
    '\t/* Preserve deep-idle low watermark across a 2->3->4 staircase wake. */\n'
    '\tif (!(cur_slots == 3 && prev_slots >= 0 && prev_slots <= BH_WD_WAKE_IDLE_SLOTS_MAX))\n'
    '\t\tpeer->last_slots = (signed char) cur_slots;\n'
    '\tif (prev_slots >= 0 && prev_slots <= BH_WD_WAKE_IDLE_SLOTS_MAX &&\n'
    '\t    cur_slots >= BH_WD_WAKE_ACTIVE_SLOTS_MIN) {\n'
    '\t\tg_wake_psf_pending = 1;\n'
    '\t\tg_wake_psf_mac = peer->addr;\n'
    '\t\tg_wake_psf_rssi = (int) peer->last_rssi;\n'
    '\t\tg_wake_psf_prev_slots = prev_slots;\n'
    '\t\tg_wake_psf_cur_slots = cur_slots;\n'
    '\t}\n'
    '}\n'
    '\n'
    'static void awdl_maybe_peer_psf_wake(struct daemon_state *state, uint64_t now,\n'
    '\t\t\t\t     const struct ether_addr *mac, int prev_slots,\n'
    '\t\t\t\t     int cur_slots, int is_mcast_data, int rssi,\n'
    '\t\t\t\t     const char *reason) {\n'
    '\tif (state->awdl_state.election.height == 0)\n'
    '\t\treturn;\n'
    '\tif (!bh_watchdog_check_peer_psf_wake(&g_bh_wd, mac->ether_addr_octet, now,\n'
    '\t\t\t\t\t     g_psf_burst_until_us, prev_slots, cur_slots,\n'
    '\t\t\t\t\t     is_mcast_data, rssi))\n'
    '\t\treturn;\n'
    '\tif (now + AWDL_PSF_BURST_US > g_psf_burst_until_us)\n'
    '\t\tg_psf_burst_until_us = now + AWDL_PSF_BURST_US;\n'
    '\tif (awdl_chan_num(state->awdl_state.channel.current, state->awdl_state.channel.enc) > 0) {\n'
    '\t\tawdl_send_action(state, AWDL_ACTION_PSF);\n'
    '\t\tawdl_send_action(state, AWDL_ACTION_MIF);\n'
    '\t}\n'
    '\tlog_info("peer wake (%s, peer %s, slots %d->%d, rssi=%d): armed 3.5 s Slave PSF burst",\n'
    '\t\t reason, ether_ntoa(mac), prev_slots, cur_slots, rssi);\n'
    '}\n',
    'owl core.c Slave PSF wake helpers and tlv_cb',
)
patch_once(
    owl_core_c,
    'g_new_peer_psf_pending = 1;',
    'static void awdl_neighbor_add(struct awdl_peer *p, void *_io_state) {\n'
    '\tstruct io_state *io_state = _io_state;\n'
    '\tneighbor_add_rfc4291(io_state->host_ifindex, &p->addr);\n'
    '}\n',
    'static void awdl_neighbor_add(struct awdl_peer *p, void *_io_state) {\n'
    '\tstruct io_state *io_state = _io_state;\n'
    '\tneighbor_add_rfc4291(io_state->host_ifindex, &p->addr);\n'
    '\tg_new_peer_psf_pending = 1;\n'
    '\tg_new_peer_mac = p->addr;\n'
    '\tg_new_peer_rssi = (int) p->last_rssi;\n'
    '}\n',
    'owl core.c arm throttled Slave PSF wake on new peer arrival',
)
patch_once(
    owl_core_c,
    'bh_watchdog_check_tx_psf_wake(',
    '\t/* Our own sequence has the same channel in every slot. */\n'
    '\tconst struct awdl_channel_state *own = &state->awdl_state.channel;\n'
    '\tint peer_slots = 0;\n'
    '\tfor (int i = 0; i < AWDL_CHANSEQ_LENGTH; i++)\n'
    '\t\tif (awdl_chan_num(peer->sequence[i], own->enc) == awdl_chan_num(own->sequence[i], own->enc))\n'
    '\t\t\tpeer_slots++;\n'
    '\tif (!bh_watchdog_on_tx(&g_bh_wd, peer->addr.ether_addr_octet, now, peer->last_update,\n'
    '\t\t\t       peer_slots, (int) peer->last_rssi))\n'
    '\t\treturn;\n',
    '\tint peer_slots = awdl_peer_matching_slots(&state->awdl_state, peer);\n'
    '\tif (state->awdl_state.election.height > 0 &&\n'
    '\t    bh_watchdog_check_tx_psf_wake(&g_bh_wd, peer->addr.ether_addr_octet, now,\n'
    '\t\t\t\t\t  g_psf_burst_until_us, peer_slots, (int) peer->last_rssi)) {\n'
    '\t\tif (now + AWDL_PSF_BURST_US > g_psf_burst_until_us)\n'
    '\t\t\tg_psf_burst_until_us = now + AWDL_PSF_BURST_US;\n'
    '\t\tif (awdl_chan_num(state->awdl_state.channel.current, state->awdl_state.channel.enc) > 0) {\n'
    '\t\t\tawdl_send_action(state, AWDL_ACTION_PSF);\n'
    '\t\t\tawdl_send_action(state, AWDL_ACTION_MIF);\n'
    '\t\t}\n'
    '\t\tlog_info("outbound unicast wake (peer %s, slots=%d, rssi=%d): armed 3.5 s Slave PSF burst",\n'
    '\t\t         ether_ntoa(&peer->addr), peer_slots, (int) peer->last_rssi);\n'
    '\t}\n'
    '\tif (!bh_watchdog_on_tx(&g_bh_wd, peer->addr.ether_addr_octet, now, peer->last_update,\n'
    '\t\t\t       peer_slots, (int) peer->last_rssi))\n'
    '\t\treturn;\n',
    'owl core.c arm throttled Slave PSF burst on outbound unicast after RX silence',
)
patch_once(
    owl_core_c,
    'int did_new_peer_burst = 0;',
    '\tfor (struct buf **packet = packets; packet < data.next; packet++) {\n'
    '\t\tif (result == RX_OK) {\n'
    '\t\t\tif (buf_len(*packet) >= ETHER_LENGTH &&\n'
    '\t\t\t    memcmp(buf_data(*packet), state->awdl_state.self_address.ether_addr_octet,\n'
    '\t\t\t           ETHER_ADDR_LEN) == 0) {\n'
    '\t\t\t\tg_psf_burst_until_us = 0;\n'
    '\t\t\t\tbh_watchdog_on_rx(&g_bh_wd, clock_time_us());\n'
    '\t\t\t}\n'
    '\t\t\thost_send(&state->io, buf_data(*packet), buf_len(*packet));\n'
    '\t\t}\n'
    '\t\tbuf_free(*packet);\n'
    '\t}\n',
    '\tint did_new_peer_burst = 0;\n'
    '\tif (g_new_peer_psf_pending) {\n'
    '\t\tg_new_peer_psf_pending = 0;\n'
    '\t\tif (result == RX_OK) {\n'
    '\t\t\tdid_new_peer_burst = 1;\n'
    '\t\t\tawdl_maybe_peer_psf_wake(state, clock_time_us(), &g_new_peer_mac,\n'
    '\t\t\t\t\t\t 0, BH_WD_WAKE_ACTIVE_SLOTS_MIN, 0,\n'
    '\t\t\t\t\t\t g_new_peer_rssi, "new_peer");\n'
    '\t\t}\n'
    '\t}\n'
    '\tif (g_wake_psf_pending) {\n'
    '\t\tg_wake_psf_pending = 0;\n'
    '\t\tif (result == RX_OK && !did_new_peer_burst)\n'
    '\t\t\tawdl_maybe_peer_psf_wake(state, clock_time_us(), &g_wake_psf_mac,\n'
    '\t\t\t\t\t\t g_wake_psf_prev_slots, g_wake_psf_cur_slots, 0,\n'
    '\t\t\t\t\t\t g_wake_psf_rssi, "slot_wake");\n'
    '\t}\n'
    '\tfor (struct buf **packet = packets; packet < data.next; packet++) {\n'
    '\t\tif (result == RX_OK) {\n'
    '\t\t\tif (buf_len(*packet) >= ETHER_LENGTH) {\n'
    '\t\t\t\tconst uint8_t *eth = buf_data(*packet);\n'
    '\t\t\t\tif (memcmp(eth, state->awdl_state.self_address.ether_addr_octet,\n'
    '\t\t\t\t           ETHER_ADDR_LEN) == 0) {\n'
    '\t\t\t\t\tg_psf_burst_until_us = 0;\n'
    '\t\t\t\t\tbh_watchdog_on_rx(&g_bh_wd, clock_time_us());\n'
    '\t\t\t\t} else if ((eth[0] & 0x01u) != 0u) {\n'
    '\t\t\t\t\tstruct ether_addr src_mac;\n'
    '\t\t\t\t\tmemcpy(src_mac.ether_addr_octet, eth + ETHER_SRC_OFFSET, ETHER_ADDR_LEN);\n'
    '\t\t\t\t\tstruct awdl_peer *src_peer = NULL;\n'
    '\t\t\t\t\tif (awdl_peer_get(state->awdl_state.peers.peers, &src_mac, &src_peer) == PEERS_OK && src_peer) {\n'
    '\t\t\t\t\t\tint cur_slots = awdl_peer_matching_slots(&state->awdl_state, src_peer);\n'
    '\t\t\t\t\t\tawdl_maybe_peer_psf_wake(state, clock_time_us(), &src_mac,\n'
    '\t\t\t\t\t\t\t\t\t cur_slots, cur_slots, 1,\n'
    '\t\t\t\t\t\t\t\t\t (int) src_peer->last_rssi, "mcast_data");\n'
    '\t\t\t\t\t}\n'
    '\t\t\t\t}\n'
    '\t\t\t}\n'
    '\t\t\thost_send(&state->io, buf_data(*packet), buf_len(*packet));\n'
    '\t\t}\n'
    '\t\tbuf_free(*packet);\n'
    '\t}\n',
    'owl core.c fire throttled Slave PSF wake bursts on new peer, slot wake, or multicast Data',
)
patch_once(
    owl_core_c,
    'state->awdl_state.tlv_cb = awdl_on_peer_tlv;',
    '\tstate->awdl_state.peer_remove_cb = awdl_neighbor_remove;\n'
    '\tstate->awdl_state.peer_remove_cb_data = (void *) &state->io;\n',
    '\tstate->awdl_state.peer_remove_cb = awdl_neighbor_remove;\n'
    '\tstate->awdl_state.peer_remove_cb_data = (void *) &state->io;\n'
    '\tstate->awdl_state.tlv_cb = awdl_on_peer_tlv;\n'
    '\tstate->awdl_state.tlv_cb_data = (void *) state;\n',
    'owl core.c register awdl_on_peer_tlv callback in awdl_init',
)
patch_once(
    owl_core_c,
    'g_psf_burst_until_us = 0;\n\tg_new_peer_psf_pending = 0;',
    '\tbh_watchdog_init(&g_bh_wd, winawdl_bh_rotation_enabled());\n'
    '\tg_psf_burst_until_us = 0;\n',
    '\tbh_watchdog_init(&g_bh_wd, winawdl_bh_rotation_enabled());\n'
    '\tg_psf_burst_until_us = 0;\n'
    '\tg_new_peer_psf_pending = 0;\n'
    '\tg_wake_psf_pending = 0;\n',
    'owl core.c reset PSF wake pending flags in awdl_init',
)

# 19. -L: do not announce that we receive LDPC (#694). The RTL8821C cannot decode
#     it (rtw88: rtw8821c_hw_spec.rx_ldpc = false), so an iPhone that believes the
#     announcement sends unicast frames the card never delivers.
patch_once(
    frame_fixup_h,
    'frame_fixup_set_rx_ldpc',
    'void frame_fixup_set_he(int enable);\n',
    'void frame_fixup_set_he(int enable);\n'
    'void frame_fixup_set_rx_ldpc(int enable);\n',
    'frame_fixup_set_rx_ldpc declaration',
)
patch_once(
    frame_fixup_c,
    'static int announce_rx_ldpc = 1;',
    'static int announce_he;\n',
    'static int announce_he;\n'
    'static int announce_rx_ldpc = 1;\n'
    '\n'
    'void frame_fixup_set_rx_ldpc(int enable) {\n'
    '\tannounce_rx_ldpc = enable ? 1 : 0;\n'
    '}\n',
    'frame_fixup_set_rx_ldpc definition',
)
patch_once(
    frame_fixup_c,
    'announced &= ~0x0001u;',
    '\twrite_le16(caps, announced);\n',
    '\tif (!announce_rx_ldpc)\n'
    '\t\tannounced &= ~0x0001u; /* HT RX LDPC */\n'
    '\twrite_le16(caps, announced);\n',
    'frame_fixup.c HT capabilities without RX LDPC',
)
patch_once(
    frame_fixup_c,
    'info &= ~VHT_INFO_RX_LDPC;',
    '\tunsigned rates = announce_two_streams ? VHT_RATES_TWO_STREAMS : VHT_RATES_ONE_STREAM;\n',
    '\tif (!announce_rx_ldpc)\n'
    '\t\tinfo &= ~VHT_INFO_RX_LDPC;\n'
    '\tunsigned rates = announce_two_streams ? VHT_RATES_TWO_STREAMS : VHT_RATES_ONE_STREAM;\n',
    'frame_fixup.c VHT capabilities without RX LDPC',
)
patch_once(
    frame_fixup_test_c,
    'a radio without LDPC does not announce it',
    '\t       "one stream and the long guard interval keep VHT LDPC/STBC without SGI80");\n',
    '\t       "one stream and the long guard interval keep VHT LDPC/STBC without SGI80");\n'
    '\n'
    '\tstatic const uint8_t apple_ht[] = {7, 8, 0, 0, 0, 0x6F, 0x01, 0x13, 0xFF, 0, 0};\n'
    '\tframe_fixup_announce(0, 1, 80);\n'
    '\tsent = add(frame, start_frame(frame, 0), apple_ht, sizeof(apple_ht));\n'
    '\tgrown = frame_fixup_sent(frame, sent, sizeof(frame));\n'
    '\texpect(grown == sent + 17 && frame[caps] == 0x6F && frame[sent + 5] == 0x30,\n'
    '\t       "LDPC is announced by default");\n'
    '\tframe_fixup_set_rx_ldpc(0);\n'
    '\tsent = add(frame, start_frame(frame, 0), apple_ht, sizeof(apple_ht));\n'
    '\tgrown = frame_fixup_sent(frame, sent, sizeof(frame));\n'
    '\tframe_fixup_set_rx_ldpc(1);\n'
    '\texpect(grown == sent + 17 && frame[caps] == 0x6E && frame[caps + 1] == 0x01 &&\n'
    '\t\t       frame[sent + 5] == 0x20 && frame[sent + 6] == 0x01,\n'
    '\t       "a radio without LDPC does not announce it");\n',
    'frame_fixup_test.c a radio without LDPC',
)
patch_once(
    main_c,
    'getopt(argc, argv, "a:c:nrs:lj:HM:RLv")',
    '\twhile ((option = getopt(argc, argv, "a:c:nrs:lj:HM:Rv")) != -1) {\n',
    '\twhile ((option = getopt(argc, argv, "a:c:nrs:lj:HM:RLv")) != -1) {\n',
    'main.c getopt -L (no RX LDPC)',
)
patch_once(
    main_c,
    "option == 'L'",
    "\t\t} else if (option == 'R') {\n"
    '\t\t\twinawdl_set_bh_rotation(0);\n',
    "\t\t} else if (option == 'R') {\n"
    '\t\t\twinawdl_set_bh_rotation(0);\n'
    "\t\t} else if (option == 'L') {\n"
    '\t\t\tframe_fixup_set_rx_ldpc(0);\n',
    'main.c handle -L flag',
)
patch_once(
    main_c,
    '[-L]',
    '[-R] [-n] [-r] "\n',
    '[-R] [-L] [-n] [-r] "\n',
    'main.c usage -L',
)
