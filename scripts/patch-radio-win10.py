# Lets winawdl's Realtek PCIe radio start on Windows 10 (#497).
# Usage: python patch-radio-win10.py <winawdl folder>
#
# devourer gets its 2 MiB DMA blocks from AllocateUserPhysicalPages2, which
# Windows 10 22H2 does not have: every request came back empty, the radio
# exited, and the message blamed fragmented memory.  Without that call the
# blocks are now put together from single locked pages that lie next to each
# other.  Windows 11 keeps using the call.
#
# Runs after patch-radio-c822.py, which finds its places by line number.
# Idempotent; exits with an error when the source no longer matches.
import pathlib
import sys

pcie = pathlib.Path(sys.argv[1]) / 'upstream' / 'devourer' / 'src' / 'PcieTransportWin.cpp'
ptext = pcie.read_text(encoding='utf-8')
WIN10_MARKER = 'windrop (#497)'
WIN10_EDITS = [
    ('the block allocation', '''/* Allocates `count` locked 2 MiB blocks; each entry of the result is the
 * frame number of a block's first 4 KiB page. May return fewer. */
std::vector<ULONG_PTR> allocate_blocks(size_t count) {
''', '''/* windrop (#497): Windows 10 has no AllocateUserPhysicalPages2. There a block
 * is 512 single pages that lie next to each other, aligned as a large page. */
bool blocks_are_pages = false;

/* Takes the aligned blocks out of `pages`; what is left over stays in it. */
std::vector<ULONG_PTR> take_page_blocks(std::vector<ULONG_PTR> &pages, size_t count) {
  std::sort(pages.begin(), pages.end());
  std::vector<ULONG_PTR> blocks, rest;
  for (size_t i = 0; i < pages.size();) {
    if (blocks.size() < count && pages[i] % kPagesPerBlock == 0 &&
        i + kPagesPerBlock <= pages.size() &&
        pages[i + kPagesPerBlock - 1] == pages[i] + kPagesPerBlock - 1) {
      blocks.push_back(pages[i]);
      i += kPagesPerBlock;
    } else {
      rest.push_back(pages[i++]);
    }
  }
  pages.swap(rest);
  return blocks;
}

std::vector<ULONG_PTR> allocate_page_blocks(size_t count) {
  constexpr uint64_t kReserve = uint64_t{256} << 20;
  constexpr size_t kMaxAsk = size_t{1} << 16, kMinAsk = 1024; /* 256 MiB, 4 MiB */
  std::vector<ULONG_PTR> held;
  size_t ask = kMaxAsk;
  while (held.size() < count * kPagesPerBlock) {
    MEMORYSTATUSEX ms{};
    ms.dwLength = sizeof(ms);
    if (!GlobalMemoryStatusEx(&ms) || ms.ullAvailPhys <= kReserve + kMinAsk * kPageBytes) break;
    ask = std::min(ask, static_cast<size_t>((ms.ullAvailPhys - kReserve) / kPageBytes));
    std::vector<ULONG_PTR> frames(ask);
    ULONG_PTR got = ask;
    if (!AllocateUserPhysicalPages(GetCurrentProcess(), &got, frames.data()) || !got) {
      if (ask <= kMinAsk) break;
      ask /= 2;
      continue;
    }
    held.insert(held.end(), frames.begin(), frames.begin() + got);
  }
  std::vector<ULONG_PTR> blocks = take_page_blocks(held, count);
  ULONG_PTR extra = held.size();
  if (extra) FreeUserPhysicalPages(GetCurrentProcess(), &extra, held.data());
  return blocks;
}

/* Allocates `count` locked 2 MiB blocks; each entry of the result is the
 * frame number of a block's first 4 KiB page. May return fewer. */
std::vector<ULONG_PTR> allocate_blocks(size_t count) {
'''),
    ('the large page call', '''      GetModuleHandleW(L"kernelbase.dll"), "AllocateUserPhysicalPages2"));
''', '''      GetModuleHandleW(L"kernelbase.dll"), "AllocateUserPhysicalPages2"));
  if (!allocate) {
    blocks_are_pages = true;
    return allocate_page_blocks(count);
  }
'''),
    ('free_blocks', '''/* "PCI\\VEN_10EC&DEV_C852&..." -> the hex field after `key`. */
''', '''/* For 2 MiB blocks: gives back every page of each. */
void free_large_blocks(std::vector<ULONG_PTR> &blocks) {
  if (!blocks_are_pages) return free_blocks(blocks);
  std::vector<ULONG_PTR> pages;
  pages.reserve(blocks.size() * kPagesPerBlock);
  for (ULONG_PTR first : blocks)
    for (size_t page = 0; page < kPagesPerBlock; page++) pages.push_back(first + page);
  free_blocks(pages);
  blocks.clear();
}

/* "PCI\\VEN_10EC&DEV_C852&..." -> the hex field after `key`. */
'''),
]
if WIN10_MARKER in ptext:
    print('PcieTransportWin.cpp: Windows 10 blocks already patched')
else:
    for what, old, new in WIN10_EDITS:
        if ptext.count(old) != 1:
            sys.exit(f'PcieTransportWin.cpp: {what} moved; update patch-radio-win10.py (#497)')
        ptext = ptext.replace(old, new)
    # `frames` right after allocate_blocks(request) holds blocks, not pages.
    ask = 'std::vector<ULONG_PTR> frames = allocate_blocks(request);'
    parts = ptext.split(ask)
    if len(parts) != 3 or any('free_blocks(frames);' not in p for p in parts[1:]):
        sys.exit('PcieTransportWin.cpp: the block requests moved; update patch-radio-win10.py (#497)')
    ptext = ask.join([parts[0]] + [p.replace('free_blocks(frames);', 'free_large_blocks(frames);', 1)
                                   for p in parts[1:]])
    if ptext.count('free_blocks(_os->blocks);') != 2:
        sys.exit('PcieTransportWin.cpp: the block release moved; update patch-radio-win10.py (#497)')
    ptext = ptext.replace('free_blocks(_os->blocks);', 'free_large_blocks(_os->blocks);')
    pcie.write_text(ptext, encoding='utf-8')
    print('PcieTransportWin.cpp: 2 MiB blocks without AllocateUserPhysicalPages2 (#497)')
