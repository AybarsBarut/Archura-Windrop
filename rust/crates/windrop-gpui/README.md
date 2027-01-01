# Windrop GPUI · Windows Alpha

The Rust installer stages windrop-gpui.exe as windrop.exe next to the
multi-call engine, native plugin host, Huawei Share worker and Clash shim.
Normal startup uses the live desktop runtime. --background starts in the tray.
For an isolated visual preview without the service, from rust/:

    cargo run --locked -p windrop-gpui -- --demo

* --snapshot freezes animation for visual comparison and expands the main
  window to the reference height. --receiving uses the compact window.
* --list / --grid switch the initial layout.
* --history / --wifi / --settings / --send select a preview window.
* --measure samples five seconds of GPUI Render intervals, skipping the first
  twelve intervals. Use stdout redirection on Windows. Not a GPU present test.

Reference: app/client/Radar.cs, RadarView.xaml and WPF snapshot states.
The Chinese light layout is the primary target. Apple ID onboarding, Finder,
theme/store management and some advanced settings are not yet fully ported.
The update channel uses the shared core and the verified installer launcher.
No Tauri or WebView is used for drawing.
