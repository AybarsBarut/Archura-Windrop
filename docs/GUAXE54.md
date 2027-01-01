# MSI GUAXE54 on-demand AirDrop trial

This Windows experiment follows [#863](https://github.com/AybarsBarut/Archura-Windrop/pull/863).
The service still prefers channel 6 for automatic selection on this adapter.
The foreground helper explicitly requests a pinned profile for a field test.
It does not change the automatic channel policy, learn a peer channel, install
a driver, or register a startup task.

## Field observations

One Windows 11 PC used the 3.8.6 client with a locally patched 3.8.2-based
service, an MSI GUAXE54 (USB 0DB0:991D) and an earlier local version of the
helper. This setup predates the packaged support for this adapter. The phone
was unlocked, with Wi-Fi and Bluetooth on. AirDrop was toggled off and back
to Everyone for 10 Minutes before the successful run. The PC client stayed
in the background.

| iPhone to PC, same wake on channel 149 | Approx. MB | Receiver time | MB/s |
| --- | ---: | ---: | ---: |
| Photo | 1.506 | 123 ms | 12.24 |
| Larger file | 40.93 | 1,002 ms | 40.85 |

Both receives finished with matching file sizes. MB/s uses decimal bytes
divided by the engine's receive time, excluding discovery, driver handoff
and user interaction. The first wake took about 11 seconds to reach radio
readiness. After idle, Windows regained the vendor driver and the next
wake was armed for 149. These two observations do not establish sustained
throughput or a discovery success rate.

Other attempts heard peers on 149 with zero direct traffic. A single fallback
to 6 restored discovery in one run, but the larger transfer timed out.
Keeping high throughput on at 6 also produced handshake failures. The phone
setting, discovery state and radio conditions varied. Repeat with the same
phone settings and payload across multiple cold wakes before changing defaults.

## Running the experiment

Use Python 3.10+ on Windows with a build that already supports this card.
Use a trusted, installed Windrop MCP executable with read-only overview
available. Close the radar panel and wait for Windows to regain the adapter.
Start from **pin 6, high throughput off, automatic width, on demand, 180 s
idle, quick release off**. Keep any other profile managers stopped.

Run from the repository root. Set `$mcp` to the absolute path of your installed
`windrop-mcp.exe`. Without a mode flag the helper only checks status.

```powershell
python -B scripts/guaxe54_trial.py --mcp $mcp
python -B scripts/guaxe54_trial.py --apply --mcp $mcp
```

- While released, the helper sets pin 149 with high throughput on. The existing
  BLE wake and idle hand-back mechanisms stay in control.
- The 22-second timer starts at radio readiness. Any positive unicast RX
  counter keeps 149 for this wake. Peer announcements alone are insufficient.
- Fallback needs at least four recent zero readings, a fresh status, an idle
  client and no active link-local IPv6 TCP connection. It changes both options
  in one service request. Only a confirmed hand-back permits another attempt.
- These checks are conservative. Another peer's traffic can suppress fallback.
  The service profile command and the checks are separate operations. A new
  transfer can start in that interval. Use only for supervised testing.
- **The service saves profiles.** Stop with Ctrl+C. After the adapter returns
  to Windows, run the following even if the trial was interrupted. It restores
  pin 6 and high throughput off. It leaves other settings alone.

```powershell
python -B scripts/guaxe54_trial.py --restore --mcp $mcp
```

Run `python -B scripts/test_guaxe54_trial.py` for the offline checks.
When sharing results, report only aggregate timings, channel choices and
success or failure. Omit raw logs, addresses, filenames and account details.
