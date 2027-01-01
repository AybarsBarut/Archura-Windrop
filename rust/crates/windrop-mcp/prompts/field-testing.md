# Field testing with the card's owner

Most cards are adapted by someone who does not have the card, together with someone who does. Treat the owner's time and network as the scarce resource.

## Before the first build

* Agree on the test PC, the Apple device, the mode and how the owner gets Windows Wi-Fi back if the build breaks it: the restore entry point in the Start menu, `installer\restore.ps1`, or uninstalling windrop. Make sure they know these before they install anything.
* Ask for a diagnostic report from the vendor driver state, before windrop touches the card. It is the baseline for every later report.

## Each test round

* One change per test build. Name the build after the change, and say in one sentence what it should change in the log.
* PR CI skips the installer job. Hand over a maintainer-provided test build or an existing preview matching the change. Record its exact commit and hash. Use radio_test_status for a live snapshot, then card_handoff or .\dev.ps1 handoff with the ID. Record local observations separately from peer confirmation; a local decode is not over-air TX evidence. Do not ask the owner to build from source unless they offer.
* Give a fixed script: install, wait for the radio to report ready, send the same file to the Apple device, receive it back, stop AirDrop, check Windows Wi-Fi, then run `report.ps1` and attach both files.
* Before stopping, if two Apple devices are available, repeat both directions in quick succession A -> B -> A (ideally an HE80 iPhone and an older VHT80 Mac). Keep the radio running. Record each leg's speed and retry delay to expose TLC slot contention, cooldown and RX BA loss on return to A.
* For each Concurrent run record AP and AWDL channels, same-channel or cross-channel operation, and whether Windows background traffic was idle. Repeat with sync and downloads paused.
* Read the whole report before answering. The first failing stage decides the next build: driver handoff, BAR mapping, firmware load, radio ready, AWDL frames, application transfer.
* Add instrumentation in the build before guessing. A log line naming the failing register, command or stage costs one round; a wrong guess costs several.

## When it works

* Ask for one more run on a fresh boot and one after sleep.
* Mark the card experimental with the exact ID, board and modes that were tested, and credit the owner in the changelog and the compatibility table.
