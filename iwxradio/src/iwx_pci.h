#pragma once

#include <cstdint>
#include <cwchar>

inline uint32_t iwx_pci_subsystem_id(const wchar_t *uppercase_instance) {
  constexpr auto hex_digits = L"0123456789ABCDEF";
  if (std::wcsncmp(uppercase_instance, L"PCI\\VEN_", 8) != 0) return 0;
  const wchar_t *vendor = uppercase_instance + 8;
  if (std::wcsspn(vendor, hex_digits) != 4 || std::wcsncmp(vendor + 4, L"&DEV_", 5) != 0) return 0;
  const wchar_t *device = vendor + 9;
  if (std::wcsspn(device, hex_digits) != 4 || std::wcsncmp(device + 4, L"&SUBSYS_", 8) != 0) return 0;
  const wchar_t *digits = device + 12;
  if (std::wcsspn(digits, hex_digits) != 8 || (digits[8] && digits[8] != L'&' && digits[8] != L'\\')) return 0;
  return static_cast<uint32_t>(std::wcstoul(digits, nullptr, 16));
}
