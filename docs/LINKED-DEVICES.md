# Linked devices · manual acceptance plan

The Windows build is a fork prototype. Use a matching client and engine together. Keep signed drivers, service and app assets from a compatible installation. The Taildrop plugin has its own build. CI artifacts are unsigned development binaries, not an installer.

| Scenario | Expected result |
| --- | --- |
| Two identical names and models | Remain separate. Inspect the ID endings before choosing either. |
| Link AirDrop, LocalSend and Taildrop, then add a fourth protocol | One card with ordered routes. No platform-specific restriction. |
| Disable the preferred route, then all routes | Offer another choice without sending. Fully offline groups remain in management. |
| Change a certificate or switch Tailscale node | Never bind the replacement to the saved identity automatically. |
| Stop discovery and restart the client | Keep the alias and order. Only stable routes reattach. |
| Restore a session entry, ignore another and disable suggestions | Each confirmation affects the selected entry only. No send occurs. |
| Unlink one, dissolve a group and merge two groups | No duplicate membership. Detached peers regain individual cards. |
| Drop onto multiple cards | Require a choice per group. Closing before the final choice sends nothing. |
| Disconnect between file selection and dispatch | Reject the stale selection. Do not resend. |
| Change priority or unlink during transfer | Preserve the original job, progress, cancel and history. |
| Two simultaneous incoming offers | Keep independent controls, PINs and acceptance settings. |
| Existing relay rules, legacy defaults, CLI and MCP | No new permissions or routing to a sibling endpoint. |
| Old plugin, scoped plugin and show-offline Taildrop | Distinguish unknown, online and offline. Verify scope isolation. |

Record client and engine revisions, adapter, peer OS, plugin version and observed outcomes when testing. These steps require real peers and are not implied by a green build.
