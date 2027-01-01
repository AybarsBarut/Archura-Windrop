# Four adapter exercises / 网卡练习

Run from the repository root. These are offline identification exercises, not instructions to bind a driver.

| Exercise | Input after `./dev.ps1 card` | Expected result and boundary |
|---|---|---|
| Existing family | `'USB\VID_0BDA&PID_C811'` | Listed, devourer. Compare [#614](https://github.com/AybarsBarut/Archura-Windrop/pull/614); a single Wi-Fi interface, unlike C820. Reject PID_C8110. |
| Board variant | `'PCI\VEN_8086&DEV_A840&SUBSYS_00948086'` | AX211 Bz/GF, [#383](https://github.com/AybarsBarut/Archura-Windrop/issues/383). Drop SUBSYS: ask for the board, not an inferred BE201. |
| USB composite | `'USB\VID_0BDA&PID_C820&REV_0200&MI_02'` | WLAN on MI_02; MI_00 is Bluetooth and must not be bound. [#525](https://github.com/AybarsBarut/Archura-Windrop/pull/525). |
| Independent radio | `'PCI\VEN_8086&DEV_A370&SUBSYS_00348086&REV_10'` | Community iwmradio work, not the Qu/QuZ 9560. Follow [Radio SDK](../../sdk/radio/README.md). |

Run `./dev.ps1 test` for positive and negative fixtures. The first field result is **radio ready**, not success. Continue with [the owner's checklist](../../.agents/skills/add-wifi-card/references/field-testing.md).
