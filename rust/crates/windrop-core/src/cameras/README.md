# AirDrop camera display names

**names.txt** is a sorted list of complete sender names, not a list of devices
tested for AirDrop. It is embedded in the desktop client and GPUI. Neither
builds nor lookups fetch data from a network. A match changes only the icon.

## Source and changes

- Derived from [LibRaw cameralist.cpp](https://github.com/LibRaw/LibRaw/blob/237a617d075375926ca19aeebaa0d465d0266ece/src/tables/cameralist.cpp),
  Copyright 2019–2026 LibRaw LLC (info@libraw.org). The list is distributed
  under [LGPL 2.1](LICENSE.LGPL). Original source SHA-256:
  934ad6e16b57d6caff42b75c1a9c65ca863ca3cf63eb3bb3f9cfdfe1838057a7.
- Changes by windrop: select camera families, exclude phones and sensors,
  remove decoder notes, expand regional and marketing aliases, add local names,
  fold ASCII case, sort and deduplicate. Several rows can refer to one model.
- [GRKit](https://github.com/ahonn/GRKit/blob/81aad9f15829308ce4a9b6fe25939f44582a3fbf/crates/grkit-wireless/src/page.rs#L511-L514)
  can send a custom name or fall back to RICOH GR. Do not match arbitrary
  prefixes, SSIDs or short IDs without a brand. The three GR model names
  in EXTRA are explicit exceptions.

## Refresh

Download the reviewed cameralist.cpp linked above, then run from this folder:

    python generate.py /path/to/cameralist.cpp

For an upstream refresh, update the commit, copyright and checksum here.
Review the resulting diff for phones, generic names and ambiguous aliases.
Edit EXTRA in the generator for additional confirmed names. Keep the
generated file in the same commit. The desktop and GPUI tests check ordering,
full-name matching, false positives, and incoming AirDrop requests.

## Live feed

Camera catalog CI reproduces the embedded list on pull requests. On main
and weekly, it also generates cameras-v1.json from the current LibRaw table
plus the bundled list. Only the camera-data branch receives that feed.
The source revision and digest are recorded there. A changed parser or
large upstream removal requires review. Update both validators when
adding a new brand or character outside the v1 format.

When automatic update checks are enabled, both desktop frontends check
the fixed GitHub raw URL in the background (first opportunity 60 seconds
after startup, then every six hours, with a 24-hour successful cache).
No discovery data or device names are sent. The client checks size, format,
SHA-256, known makes, mobile exclusions and ordering before replacing the
local cache. HTTPS authenticates the endpoint; the checksum detects corruption.
A failed refresh keeps the last good index. No restart or release is required
for new names on clients that already include this reader.
