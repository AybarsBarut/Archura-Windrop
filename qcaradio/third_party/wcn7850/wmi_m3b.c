#include "wmi_m3b.h"
#include <string.h>

/* Local aliases; values are generated from qwz (tools/wcn-constants.ps1). */
enum { ArrayU32 = WcnWmiTagArrayU32, ArrayStruct = WcnWmiTagArrayStruct,
       ServiceReadyTag = WcnWmiTagServiceReady, HostMemReqTag = WcnWmiTagHostMemReq,
       ReadyTag = WcnWmiTagReady, InitTag = WcnWmiTagInit, ResourceTag = WcnWmiTagResource,
       HostMemChunkTag = WcnWmiTagHostMemChunk, ServiceExtTag = WcnWmiTagServiceExt,
       HwModeCommandTag = WcnWmiTagHwModeCommand, HwModeResponseTag = WcnWmiTagHwModeResponse,
       HwModeTag = WcnWmiTagHwMode, SocHwModeTag = WcnWmiTagSocHwMode,
       ServiceAvailableTag = WcnWmiTagServiceAvailable, ServiceExt2Tag = WcnWmiTagServiceExt2,
       MacPhyTag = WcnWmiTagMacPhyCaps, SocHalRegTag = WcnWmiTagSocHalRegCaps };

static uint16_t Get16(const uint8_t *p)
{
    return (uint16_t)(p[0] | (uint16_t)p[1] << 8);
}

static uint32_t Get32(const uint8_t *p)
{
    return Get16(p) | (uint32_t)Get16(p + 2) << 16;
}

static void Put32(uint8_t *p, uint32_t value)
{
    for (unsigned i = 0; i < 4; ++i) p[i] = (uint8_t)(value >> (i * 8));
}

void WcnHtcStart(WcnHtc *htc, WcnHtcReady ready)
{
    memset(htc, 0, sizeof(*htc));
    htc->ready = ready;
    htc->endpoints[0].connected = 1;
    htc->endpoints[0].limit = 256;
    htc->endpoints[0].rx_pipe = 2;
}

WcnResult WcnHtcReceive(WcnHtc *htc, unsigned pipe, const uint8_t *p, size_t bytes, WcnHtcPacket *packet)
{
    unsigned ep, trailer;
    size_t len;
    if (bytes < WcnHtcHeader) return WcnInvalid;
    ep = p[0];
    len = Get16(p + 2);
    trailer = (p[1] & 2) ? p[4] : 0;
    if (ep >= WcnHtcEndpoints || !htc->endpoints[ep].connected ||
        (pipe != htc->endpoints[ep].rx_pipe && (ep || pipe != 1)) ||
        (p[1] & ~2u) || len > bytes - WcnHtcHeader || trailer > len ||
        ((p[1] & 2) && trailer < 4)) return WcnInvalid;
    memset(packet, 0, sizeof(*packet));
    packet->endpoint = ep;
    packet->body = p + WcnHtcHeader;
    packet->bytes = len - trailer;
    p += WcnHtcHeader + packet->bytes;
    while (trailer) {
        unsigned n;
        if (trailer < 4 || p[1] > trailer - 4) return WcnInvalid;
        n = p[1];
        if (p[0] == 1) {
            if (!n || (n & 3)) return WcnInvalid;
            for (unsigned i = 0; i < n; i += 4) {
                unsigned eid = p[4 + i], returned = p[5 + i];
                if (eid >= WcnHtcEndpoints || !htc->endpoints[eid].connected) return WcnInvalid;
                if (!htc->endpoints[eid].flow) continue;
                if (htc->endpoints[eid].credits + packet->credits[eid] + returned > htc->ready.credits)
                    return WcnInvalid;
                packet->credits[eid] = (uint16_t)(packet->credits[eid] + returned);
            }
        }
        p += 4 + n;
        trailer -= 4 + n;
    }
    for (unsigned i = 0; i < WcnHtcEndpoints; ++i)
        htc->endpoints[i].credits = (uint16_t)(htc->endpoints[i].credits + packet->credits[i]);
    return WcnOk;
}

size_t WcnHtcConnectBody(uint8_t *out, unsigned service, unsigned credits)
{
    if ((service != WcnHtcHtt && service != WcnHtcWmi) || credits > UINT8_MAX) return 0;
    Put32(out, 2 | (service << 16));
    Put32(out + 4, service == WcnHtcWmi ? credits << 8 : 8);
    return 8;
}

WcnResult WcnHtcConnect(WcnHtc *htc, unsigned service, const WcnHtcPacket *packet)
{
    const uint8_t *p = packet->body;
    unsigned ep;
    uint16_t limit;
    if (packet->endpoint || packet->bytes < 12 || Get16(p) != 3 ||
        Get16(p + 2) != service || p[4] || p[8] > packet->bytes - 12) return WcnInvalid;
    ep = p[5];
    limit = Get16(p + 6);
    if (!ep || ep >= WcnHtcEndpoints || ep >= htc->ready.endpoints ||
        !limit || htc->endpoints[ep].connected) return WcnInvalid;
    if (service != WcnHtcWmi && service != WcnHtcHtt) return WcnInvalid;
    htc->endpoints[ep].connected = 1;
    htc->endpoints[ep].limit = limit;
    htc->endpoints[ep].flow = (uint8_t)(service == WcnHtcWmi);
    if (service == WcnHtcWmi) {
        htc->wmi = ep;
        htc->endpoints[ep].tx_pipe = 3;
        htc->endpoints[ep].rx_pipe = 2;
        htc->endpoints[ep].credits = htc->ready.credits;
    } else {
        htc->htt = ep;
        htc->endpoints[ep].tx_pipe = 4;
        htc->endpoints[ep].rx_pipe = 1;
    }
    return WcnOk;
}

WcnResult WcnHtcHeaderWrite(WcnHtc *htc, unsigned endpoint, size_t bytes, uint8_t *p)
{
    WcnHtcEndpoint *ep;
    if (endpoint >= WcnHtcEndpoints) return WcnInvalid;
    ep = &htc->endpoints[endpoint];
    if (!ep->connected || !bytes || bytes > ep->limit) return WcnInvalid;
    if (ep->flow) {
        size_t used;
        if (!htc->ready.credit_size) return WcnInvalid;
        used = (bytes + WcnHtcHeader + htc->ready.credit_size - 1) / htc->ready.credit_size;
        if (used > ep->credits) return WcnMissing;
        ep->credits = (uint16_t)(ep->credits - used);
    }
    Put32(p, endpoint | ((uint32_t)ep->flow << 8) | ((uint32_t)bytes << 16));
    Put32(p + 4, (uint32_t)ep->sequence++ << 8);
    return WcnOk;
}

typedef struct { const uint8_t *p; size_t len; unsigned tag; } WcnTlv;

static int NextTlv(const uint8_t **p, size_t *left, WcnTlv *tlv)
{
    if (*left < 4) return 0;
    tlv->len = Get16(*p);
    tlv->tag = Get16(*p + 2);
    tlv->p = *p + 4;
    if ((tlv->len & 3) || tlv->len > *left - 4) return 0;
    *left -= 4 + tlv->len;
    *p = tlv->p + tlv->len;
    return 1;
}

static int ReadServiceReady(WcnWmi *wmi, const uint8_t *p, size_t bytes)
{
    unsigned expected = UINT32_MAX;
    int bitmap = 0;
    WcnTlv tlv;
    while (bytes) {
        if (!NextTlv(&p, &bytes, &tlv)) return 0;
        if (tlv.tag == ServiceReadyTag) {
            if (tlv.len < 76 || expected != UINT32_MAX) return 0;
            wmi->rx_chains = Get32(tlv.p + 36);
            wmi->hw_min_tx_power = Get32(tlv.p + 52);
            wmi->hw_max_tx_power = Get32(tlv.p + 56);
            expected = Get32(tlv.p + 72);
            if (expected > WcnWmiMemMax || !wmi->rx_chains || wmi->rx_chains > 8) return 0;
        } else if (tlv.tag == ArrayU32 && !bitmap) {
            if (tlv.len < 128) return 0;
            for (unsigned i = 0; i < 32; ++i)
                wmi->services[i / 8] |= (Get32(tlv.p + i * 4) & 15u) << (4 * (i % 8));
            bitmap = 1;
        }
    }
    if (!bitmap || expected == UINT32_MAX) return 0;
    wmi->count = expected;
    return 1;
}

int WcnWmiHasService(const WcnWmi *wmi, unsigned service)
{
    return service < 384 && (wmi->services[service / 32] & (UINT32_C(1) << (service % 32)));
}

/* Capability errors do not reject SERVICE_READY_EXT (M3b is unchanged); they leave caps.state set and
   M4b refuses to start. The first error is kept. */
static void CapsFail(WcnWmiCaps *caps, WcnCapsState state)
{
    if (caps->state == WcnCapsNone || caps->state == WcnCapsOk) caps->state = state;
}

static unsigned BitLength(uint32_t map)
{
    unsigned n = 0;
    for (; map; map >>= 1) ++n;
    return n;
}

static const uint8_t HwModePriority[WcnWmiHwModeMax] = {
    [WcnWmiHwModeSingle] = WcnWmiHwModeSinglePri, [WcnWmiHwModeDbs] = WcnWmiHwModeDbsPri,
    [WcnWmiHwModeSbsPassive] = WcnWmiHwModeSbsPassivePri, [WcnWmiHwModeSbs] = WcnWmiHwModeSbsPri,
    [WcnWmiHwModeDbsSbs] = WcnWmiHwModeDbsSbsPri, [WcnWmiHwModeDbsOrSbs] = WcnWmiHwModeDbsOrSbsPri };

/* qwz_wmi_tlv_hw_mode_caps (qwz.c:9954-9992): count phys (bit length of each phy_id_map) and pick
   the preferred mode, starting from SINGLE (single_pdev_only, qwz.c:9428). A mode id >= HW_MODE_MAX
   is skipped as in ath12k (wmi.c:4743); qwz would index its priority map out of range. */
static void ReadHwModes(WcnWmiCaps *caps, const uint8_t *p, size_t bytes)
{
    uint32_t pref = WcnWmiHwModeSingle;
    WcnTlv mode;
    caps->pref_mode = WcnWmiHwModeSingle;
    if (!caps->num_hw_modes) { CapsFail(caps, WcnCapsNoHwModeCaps); return; }
    while (bytes) {
        if (!NextTlv(&p, &bytes, &mode) || mode.tag != HwModeTag || mode.len < 12 ||
            caps->hw_modes >= caps->num_hw_modes || caps->hw_modes >= WcnWmiHwModesMax) {
            CapsFail(caps, WcnCapsHwModeArray);
            return;
        }
        caps->mode[caps->hw_modes].id = Get32(mode.p);
        caps->mode[caps->hw_modes].phy_map = Get32(mode.p + 4);
        caps->tot_phy += BitLength(Get32(mode.p + 4));
        ++caps->hw_modes;
    }
    for (unsigned i = 0; i < caps->hw_modes; ++i) {
        uint32_t id = caps->mode[i].id;
        if (id >= WcnWmiHwModeMax) continue;
        if (HwModePriority[id] < HwModePriority[pref]) {
            pref = id;
            caps->pref_mode = id;
            caps->pref_phy_map = caps->mode[i].phy_map;
        }
    }
}

/* qwz_wmi_tlv_mac_phy_caps_parse (qwz.c:9995-10021): at most tot_phy entries. */
static void ReadMacPhys(WcnWmiCaps *caps, const uint8_t *p, size_t bytes)
{
    WcnTlv phy;
    while (bytes) {
        if (!NextTlv(&p, &bytes, &phy) || phy.tag != MacPhyTag || phy.len < WcnWmiMacPhyMinBytes ||
            caps->mac_phys >= caps->tot_phy || caps->mac_phys >= WcnWmiMacPhyMax) {
            CapsFail(caps, WcnCapsMacPhyArray);
            return;
        }
        caps->phy[caps->mac_phys].bands = Get32(phy.p + 16);
        caps->phy[caps->mac_phys].tx_2g = Get32(phy.p + 48);
        caps->phy[caps->mac_phys].rx_2g = Get32(phy.p + 52);
        caps->phy[caps->mac_phys].tx_5g = Get32(phy.p + 80);
        caps->phy[caps->mac_phys].rx_5g = Get32(phy.p + 84);
        ++caps->mac_phys;
    }
}

/* qwz_wmi_tlv_ext_soc_hal_reg_caps_parse + qwz_pull_mac_phy_cap_svc_ready_ext (qwz.c:9734-9910):
   every phy of the preferred mode goes into pdev 0 (single_pdev_only); bands are OR-ed, the chain
   masks of the last phy win, 5 GHz masks over 2 GHz. */
static void ReadSocHalReg(WcnWmiCaps *caps, const uint8_t *p, size_t bytes)
{
    uint32_t map = caps->pref_phy_map;
    if (bytes < 4 || !caps->hw_mode_done || !caps->mac_phy_done) { CapsFail(caps, WcnCapsHalRegOrder); return; }
    caps->num_phy = Get32(p);
    for (caps->radios = 0; map && caps->radios < WcnWmiMaxRadios; ++caps->radios, map >>= 1) {
        unsigned hw, index = 0;
        const WcnWmiMacPhyCap *phy;
        for (hw = 0; hw < caps->hw_modes && caps->mode[hw].id != caps->pref_mode; ++hw)
            index += BitLength(caps->mode[hw].phy_map);
        if (hw == caps->hw_modes) { CapsFail(caps, WcnCapsPrefNotFound); return; }
        index += caps->radios;
        if (caps->radios >= caps->num_phy || index >= caps->mac_phys) { CapsFail(caps, WcnCapsPhyRange); return; }
        phy = &caps->phy[index];
        caps->supported_bands |= phy->bands;
        if (!(phy->bands & (WcnWmiWlan2gCap | WcnWmiWlan5gCap))) { CapsFail(caps, WcnCapsNoBand); return; }
        if (phy->bands & WcnWmiWlan2gCap) { caps->tx_chain_mask = phy->tx_2g; caps->rx_chain_mask = phy->rx_2g; }
        if (phy->bands & WcnWmiWlan5gCap) { caps->tx_chain_mask = phy->tx_5g; caps->rx_chain_mask = phy->rx_5g; }
    }
    if (!caps->supported_bands) { CapsFail(caps, WcnCapsNoBand); return; }
    if (!caps->tx_chain_mask || !caps->rx_chain_mask) { CapsFail(caps, WcnCapsNoChainMask); return; }
    if (caps->state == WcnCapsNone) caps->state = WcnCapsOk;
}

static int ReadWmiTlvs(WcnWmi *wmi, uint32_t id, const uint8_t *p, size_t bytes)
{
    int fixed = 0;
    WcnTlv tlv;
    while (bytes) {
        if (!NextTlv(&p, &bytes, &tlv)) return 0;
        if (id == WcnWmiAvailable && tlv.tag == ServiceAvailableTag) {
            if (fixed || tlv.len < 4 + 4 * WcnWmiServiceSegmentWords) return 0;
            for (unsigned i = 0; i < WcnWmiServiceSegmentWords; ++i)
                wmi->services[4 + i] |= Get32(tlv.p + 4 + 4 * i);
            fixed = 1;
        } else if (id == WcnWmiAvailable && tlv.tag == ArrayU32) {
            /* qwz: ext2 bitmap of any length, first WMI_SERVICE_SEGMENT_BM_SIZE32 words used. */
            if (tlv.len < 4 * WcnWmiServiceSegmentWords || (tlv.len & 3)) return 0;
            for (unsigned i = 0; i < WcnWmiServiceSegmentWords; ++i)
                wmi->services[8 + i] |= Get32(tlv.p + 4 * i);
        } else if (id == WcnWmiServiceExt && tlv.tag == ServiceExtTag) {
            if (fixed || tlv.len < 60) return 0;
            fixed = 1;
        } else if (id == WcnWmiServiceExt && tlv.tag == SocHwModeTag) {
            if (tlv.len < 8 || !Get32(tlv.p)) return 0;
            wmi->caps.num_hw_modes = Get32(tlv.p);
        } else if (id == WcnWmiServiceExt && tlv.tag == ArrayStruct && !wmi->caps.hw_mode_done) {
            /* qwz: the first ARRAY_STRUCT holds HW_MODE_CAPABILITIES. */
            wmi->caps.hw_mode_done = 1;
            if (tlv.len >= 4 && Get16(tlv.p + 2) == HwModeTag) {
                const uint8_t *entry = tlv.p;
                size_t remaining = tlv.len;
                WcnTlv mode;
                while (remaining) {
                    if (!NextTlv(&entry, &remaining, &mode) || mode.tag != HwModeTag || mode.len < 12)
                        return 0;
                    if (!wmi->phy_mask || Get32(mode.p + 8) == 1) wmi->phy_mask = Get32(mode.p + 4);
                }
            }
            ReadHwModes(&wmi->caps, tlv.p, tlv.len);
        } else if (id == WcnWmiServiceExt && tlv.tag == ArrayStruct && !wmi->caps.mac_phy_done) {
            /* qwz: the second ARRAY_STRUCT holds MAC_PHY_CAPABILITIES. */
            wmi->caps.mac_phy_done = 1;
            ReadMacPhys(&wmi->caps, tlv.p, tlv.len);
        } else if (id == WcnWmiServiceExt && tlv.tag == SocHalRegTag) {
            ReadSocHalReg(&wmi->caps, tlv.p, tlv.len);
        } else if (id == WcnWmiServiceExt2 && tlv.tag == ServiceExt2Tag) {
            if (fixed || tlv.len < 32) return 0;
            wmi->peer_metadata = Get32(tlv.p + 28) & 3;
            fixed = 1;
        } else if (id == WcnWmiReady && tlv.tag == ReadyTag) {
            uint8_t nonzero = 0;
            if (fixed || tlv.len < 36) return 0;
            wmi->status = Get32(tlv.p + 32);
            memcpy(wmi->mac, tlv.p + 24, sizeof(wmi->mac));
            for (unsigned i = 0; i < sizeof(wmi->mac); ++i) nonzero |= wmi->mac[i];
            if (wmi->status || !nonzero || (wmi->mac[0] & 1)) return 0;
            fixed = 1;
        } else if (id == WcnWmiHwModeResponse && tlv.tag == HwModeResponseTag) {
            if (fixed || tlv.len < 16 || Get32(tlv.p + 4) || Get32(tlv.p + 8) != 1) return 0;
            fixed = 1;
        }
    }
    return fixed;
}

WcnResult WcnWmiEvent(WcnWmi *wmi, const uint8_t *p, size_t bytes, uint32_t *id)
{
    if (bytes < 4) return WcnInvalid;
    *id = Get32(p) & 0x00ffffff;
    p += 4;
    bytes -= 4;
    switch (*id) {
    case WcnWmiServiceReady:
        if (wmi->service_ready || !ReadServiceReady(wmi, p, bytes)) return WcnInvalid;
        wmi->service_ready = 1;
        return WcnOk;
    case WcnWmiServiceExt:
        if (wmi->ext || !ReadWmiTlvs(wmi, *id, p, bytes) || !wmi->phy_mask) return WcnInvalid;
        wmi->ext = 1;
        return WcnOk;
    case WcnWmiServiceExt2:
        if (!wmi->ext || wmi->ext2 || !ReadWmiTlvs(wmi, *id, p, bytes)) return WcnInvalid;
        wmi->ext2 = 1;
        return WcnOk;
    case WcnWmiAvailable: {
        /* A rejected SERVICE_AVAILABLE leaves the service bitmap unchanged. */
        uint32_t saved[sizeof(wmi->services) / sizeof(wmi->services[0])];
        memcpy(saved, wmi->services, sizeof(saved));
        if (ReadWmiTlvs(wmi, *id, p, bytes)) return WcnOk;
        memcpy(wmi->services, saved, sizeof(saved));
        return WcnInvalid;
    }
    case WcnWmiReady:
    case WcnWmiHwModeResponse:
        return ReadWmiTlvs(wmi, *id, p, bytes) ? WcnOk : WcnInvalid;
    default:
        return WcnMissing;
    }
}

int WcnWmiCanInit(const WcnWmi *wmi)
{
    return wmi->service_ready && !wmi->count &&
           wmi->ext &&
           (!WcnWmiHasService(wmi, WcnWmiServiceExt2Bit) || wmi->ext2);
}

static void TlvHeader(uint8_t *p, unsigned tag, unsigned bytes)
{
    Put32(p, (tag << 16) | bytes);
}

size_t WcnWmiInitBody(const WcnWmi *wmi, uint8_t *out, size_t capacity)
{
    /* WCN7850 single-pdev WMI resource profile. Fields are in wire order. */
    uint32_t chain_mask = wmi->rx_chains <= 8 ? (1u << wmi->rx_chains) - 1 : 0;
    uint32_t config[] = {
        WcnWmiVdevs, WcnWmiPeers, 3, 3, 2, 32, 16, chain_mask, chain_mask,
        100, 100, 100, 40, 1, 4, 3, 3, 8, 0, 0, 0, 1024, 0, 0, 0, 0, 0,
        2, 0x400, 10, 1, 8, 2, 32, 22, 0, 0, 0, 0, 0, 0, 0, 0,
        (1u << 5) | (1u << 18), 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        (1u << 9) | ((WcnWmiHasService(wmi, WcnWmiServicePeerMetadataV1) ? 2u : wmi->peer_metadata) << 4),
        WcnWmiHasService(wmi, WcnWmiServiceRegCcExt) ? 16u : 0, 0, 0, 0
    };
    const size_t bytes = 4 + 32 + 4 + sizeof(config) + 4 + wmi->count * 16;
    uint8_t *p;
    if (!WcnWmiCanInit(wmi) || !chain_mask || wmi->count > WcnWmiMemMax || capacity < bytes) return 0;
    memset(out, 0, bytes);
    Put32(out, WcnWmiCmdInit);
    TlvHeader(out + 4, InitTag, 28);
    Put32(out + 32, wmi->count);
    p = out + 36;
    TlvHeader(p, ResourceTag, (unsigned)sizeof(config));
    p += 4;
    for (unsigned i = 0; i < sizeof(config) / sizeof(config[0]); ++i, p += 4)
        Put32(p, config[i]);
    TlvHeader(p, ArrayStruct, wmi->count * 16);
    p += 4;
    for (unsigned i = 0; i < wmi->count; ++i, p += 16) {
        const WcnWmiMemory *mem = &wmi->memory[i];
        if (!mem->dma || (mem->dma & 3) || !WcnDmaRange32(mem->dma, mem->bytes)) return 0;
        TlvHeader(p, HostMemChunkTag, 12);
        Put32(p + 4, mem->id);
        Put32(p + 8, mem->dma);
        Put32(p + 12, mem->bytes);
    }
    return bytes;
}

size_t WcnWmiDbsBody(uint8_t *out)
{
    Put32(out, WcnWmiCmdSetHwMode);
    TlvHeader(out + 4, HwModeCommandTag, 12);
    Put32(out + 8, 0); /* SOC pdev */
    Put32(out + 12, 1); /* DBS */
    Put32(out + 16, 0);
    return 20;
}

WcnResult WcnHttVersion(const uint8_t *p, size_t bytes, uint8_t *major, uint8_t *minor)
{
    if (!bytes) return WcnInvalid;
    if (p[0]) return WcnMissing;
    if (bytes < 4) return WcnInvalid;
    *major = p[2];
    *minor = p[1];
    return *major == 3 ? WcnOk : WcnInvalid;
}
