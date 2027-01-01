#ifndef WCN_WMI_M3B_H
#define WCN_WMI_M3B_H
#include "ce_m3a.h"
#include "wmi_tags.h"

/* WMI tags, event/command ids and service bits come from wmi_tags.h (generated). */
enum { WcnHtcEndpoints = 9, WcnHtcHeader = 8,
       WcnWmiUnitsMaxBytes = 64 * 1024 * 1024, WcnWmiVdevs = 4, WcnWmiPeers = 16,
       WcnHtcHtt = 0x300, WcnHtcWmi = 0x100 };
typedef struct {
    uint16_t limit, credits;
    uint8_t sequence, tx_pipe, rx_pipe, connected, flow;
} WcnHtcEndpoint;
typedef struct {
    WcnHtcEndpoint endpoints[WcnHtcEndpoints];
    WcnHtcReady ready;
    unsigned htt, wmi;
} WcnHtc;
typedef struct {
    const uint8_t *body;
    size_t bytes;
    unsigned endpoint;
    uint16_t credits[WcnHtcEndpoints];
} WcnHtcPacket;
typedef struct {
    uint32_t id, flags, unit, units, bytes, dma;
} WcnWmiMemory;
/* SERVICE_READY_EXT capabilities as qwz derives pdev->cap (qwz.c:9734-9910, 9954-9992, 10202-10278);
   layouts: build/ref-layout-m4c-0.7.0.31.md (qwz = ath12k). */
enum { WcnWmiHwModesMax = 8, WcnWmiMacPhyMax = 8,
       WcnWmiMacPhyMinBytes = 88 /* through rx_chain_mask_5g (offset 84) */ };
typedef enum {
    WcnCapsNone = 0, WcnCapsOk, WcnCapsNoHwModeCaps, WcnCapsHwModeArray, WcnCapsMacPhyArray,
    WcnCapsHalRegOrder, WcnCapsPrefNotFound, WcnCapsPhyRange, WcnCapsNoBand, WcnCapsNoChainMask
} WcnCapsState;
typedef struct { uint32_t id, phy_map; } WcnWmiHwModeCap;
typedef struct { uint32_t bands, tx_2g, rx_2g, tx_5g, rx_5g; } WcnWmiMacPhyCap;
typedef struct {
    WcnCapsState state;
    uint32_t num_hw_modes, hw_modes, tot_phy, mac_phys, num_phy, radios;
    uint32_t pref_mode, pref_phy_map, supported_bands, tx_chain_mask, rx_chain_mask;
    int hw_mode_done, mac_phy_done;
    WcnWmiHwModeCap mode[WcnWmiHwModesMax];
    WcnWmiMacPhyCap phy[WcnWmiMacPhyMax];
} WcnWmiCaps;
typedef struct {
    uint32_t services[12], phy_mask, rx_chains, peer_metadata, status;
    uint32_t hw_min_tx_power, hw_max_tx_power;
    unsigned count;
    uint8_t mac[6];
    int service_ready, ext, ext2;
    WcnWmiCaps caps;
    WcnWmiMemory memory[WcnWmiMemMax];
} WcnWmi;

void WcnHtcStart(WcnHtc *, WcnHtcReady);
WcnResult WcnHtcReceive(WcnHtc *, unsigned pipe, const uint8_t *, size_t, WcnHtcPacket *);
WcnResult WcnHtcConnect(WcnHtc *, unsigned service, const WcnHtcPacket *);
size_t WcnHtcConnectBody(uint8_t *, unsigned service, unsigned credits);
WcnResult WcnHtcHeaderWrite(WcnHtc *, unsigned endpoint, size_t body, uint8_t *);
WcnResult WcnWmiEvent(WcnWmi *, const uint8_t *, size_t, uint32_t *id);
int WcnWmiHasService(const WcnWmi *, unsigned service);
int WcnWmiCanInit(const WcnWmi *);
size_t WcnWmiInitBody(const WcnWmi *, uint8_t *, size_t);
size_t WcnWmiDbsBody(uint8_t *);
WcnResult WcnHttVersion(const uint8_t *, size_t, uint8_t *major, uint8_t *minor);
#endif
