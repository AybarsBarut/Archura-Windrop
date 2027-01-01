# SPDX-License-Identifier: GPL-2.0-only
# Intel 8000/9000-series (Wireless-AC 8265/9560/9260) radio bring-up and NPP-Radio v1 daemon.
cmake_minimum_required(VERSION 3.20)
project(iwmradio CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded")

add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../radiocommon ${CMAKE_CURRENT_BINARY_DIR}/radiocommon)

set(IWM_DEFS UNICODE _UNICODE WIN32_LEAN_AND_MEAN NOMINMAX _CRT_SECURE_NO_WARNINGS)
if(CMAKE_CXX_COMPILER_ID STREQUAL "Clang")
  set(IWM_OPTS /W3 /EHsc -Wno-address-of-packed-member -Wno-gnu-variable-sized-type-not-at-end
      -Wno-zero-length-array -Wno-unused-function -Wno-microsoft-anon-tag)
else()
  set(IWM_OPTS /W3 /EHsc /wd4005 /utf-8)
endif()

add_executable(iwm_probe
  src/iwm_probe.cpp
  src/iwm.cpp
  src/iwm_fw.cpp
)
target_compile_definitions(iwm_probe PRIVATE ${IWM_DEFS})
target_compile_options(iwm_probe PRIVATE ${IWM_OPTS})
target_link_libraries(iwm_probe PRIVATE radiocommon winmm advapi32)

add_executable(windrop-radio-iwm
  src/iwm_radio_main.cpp
  src/iwm.cpp
  src/iwm_sta.cpp
  src/iwm_fw.cpp
)
target_compile_definitions(windrop-radio-iwm PRIVATE ${IWM_DEFS})
target_compile_options(windrop-radio-iwm PRIVATE ${IWM_OPTS})
target_link_libraries(windrop-radio-iwm PRIVATE radiocommon_sta winmm advapi32)

add_executable(iwm_selftest
  tests/iwm_selftest.cpp
  src/iwm_fw.cpp
)
target_include_directories(iwm_selftest PRIVATE src)
target_compile_definitions(iwm_selftest PRIVATE ${IWM_DEFS})
target_compile_options(iwm_selftest PRIVATE ${IWM_OPTS})
