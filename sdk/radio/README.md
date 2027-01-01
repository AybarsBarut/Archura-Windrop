# Radio SDK · NPP-Radio v1

A radio is a service-managed native daemon, **not** a user protocol plugin. Start by deciding whether the hardware needs a new daemon at all. For a new board on a known bus, prefer a scoped profile and a negative match test.

1. From the repository root, run `./dev.ps1 new demo-radio`. This creates a local, non-installable draft. Empty hardware is deliberate. The command refuses existing folders and paths.
2. Use the [external manifest schema](../protocol/npp-radio-v1.schema.json) and [Rust parser](../../rust/crates/windrop-contracts/src/radio_manifest.rs). External manifests use entry/hardware, whereas bundled examples such as [iwxradio](../../iwxradio/radio.json) use exe/adapters. Start with only the observed bus, vendor, product and required board restrictions. Check that the **service and INF** enforce those restrictions; a schema field alone does not establish a match.
3. Build the daemon against [radiocommon](../../radiocommon/include/). See [backend capabilities](../../radiocommon/include/radio_backend.h), [radio pipe](../../radiocommon/include/radio_link.h), [MT example](../../mtradio/) and [bring-up](../../.agents/skills/add-wifi-card/references/radio-bringup.md). Implement setup, channel selection, RX/TX and orderly shutdown. Keep Concurrent off until tested. No AirDrop or desktop UI implementation is required.
4. Run `./dev.ps1 check` for the built-in catalog. This does **not** certify an external plugin. Include a daemon self-test, an upstream revision and firmware hash and license, plus a negative fixture for a sibling device. Official distribution requires the [host's trust and hash checks](../../rust/crates/windrop-service/src/radio_plugin_host.rs). Never commit credentials, firmware dumps or private signing keys.
5. Use [Card Lab](../../docs/CARD-LAB.md) for the Windows test, restore and handoff. See [#659](https://github.com/AybarsBarut/Archura-Windrop/pull/659) for a community backend in review, not a released driver.

## Shared data

`routes.json` holds **research leads**, never runtime matches. `catalog.json` is built by `dev.ps1 sync` from bundled manifests, INF hardware IDs, Rust subsystem exceptions and the external Realtek installer declarations. It is used for offline advice and embedded in MCP. Add cases to `cases.json` to exercise both consumers. Driver authority remains in the service and INF. `docs/cards.json` is the separately reviewed evidence ledger, not a driver allowlist.
