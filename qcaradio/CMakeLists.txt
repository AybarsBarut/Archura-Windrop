# SPDX-License-Identifier: GPL-2.0-only
# Qualcomm WCN7850 (FastConnect 7800, PCI 17CB:1107) user-mode radio daemon (windrop-radio-qca).
cmake_minimum_required(VERSION 3.20)
project(qcaradio LANGUAGES C CXX)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
if(NOT DEFINED CMAKE_MSVC_RUNTIME_LIBRARY)
  set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
endif()

add_compile_definitions(_CRT_SECURE_NO_WARNINGS UNICODE _UNICODE)

add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../radiocommon ${CMAKE_CURRENT_BINARY_DIR}/radiocommon)

# ISC-licensed pure-C WCN7850 protocol state machines (zero WDK dependencies).
add_library(wcn7850_core STATIC
  third_party/wcn7850/wcn.c
  third_party/wcn7850/bhie.c
  third_party/wcn7850/boot_protocol.c
  third_party/wcn7850/mhi_host.c
  third_party/wcn7850/qrtr_m1.c
  third_party/wcn7850/ce_m3a.c
  third_party/wcn7850/wlfw_m2.c
  third_party/wcn7850/wmi_m3b.c
  third_party/wcn7850/htt_m4a.c
)
target_include_directories(wcn7850_core PUBLIC third_party/wcn7850)
target_compile_options(wcn7850_core PRIVATE /W4 /utf-8)

add_library(qcaradio_core STATIC
  src/qca_bus.cpp
  src/qca_mem_plan.cpp
  src/qca_aligned_dma.cpp
  src/qca_awdl.cpp
  src/qca_board.cpp
  src/qca_dp.cpp
  src/qca_mon.cpp
  src/qca_dptx.cpp
  src/qca_station.cpp
  src/qca_bringup.cpp
  src/qca_serve.cpp
)
target_include_directories(qcaradio_core PUBLIC src)
target_link_libraries(qcaradio_core PUBLIC wcn7850_core radiocommon_sta)
target_compile_options(qcaradio_core PRIVATE /W4 /permissive- /utf-8 /EHsc)

add_executable(windrop-radio-qca src/qcaradio_main.cpp)
target_link_libraries(windrop-radio-qca PRIVATE qcaradio_core)
target_compile_options(windrop-radio-qca PRIVATE /W4 /permissive- /utf-8 /EHsc)

add_executable(qcaradio_selftest tests/qcaradio_selftest.cpp)
target_link_libraries(qcaradio_selftest PRIVATE qcaradio_core)
target_compile_options(qcaradio_selftest PRIVATE /W4 /permissive- /utf-8 /EHsc /UNDEBUG)

enable_testing()
add_test(NAME qcaradio_selftest COMMAND qcaradio_selftest
  --fw-dir "${CMAKE_CURRENT_SOURCE_DIR}/../third_party/linux-firmware-wcn7850")
