# SPDX-License-Identifier: GPL-2.0-only
# AICSemi / UGREEN AIC8800DC (USB A69C:88DE) user-mode WinUSB radio daemon and offline self-test.
cmake_minimum_required(VERSION 3.20)
project(aicradio LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
if(NOT DEFINED CMAKE_MSVC_RUNTIME_LIBRARY)
  set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
endif()

add_compile_definitions(_CRT_SECURE_NO_WARNINGS UNICODE _UNICODE)

add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../radiocommon ${CMAKE_CURRENT_BINARY_DIR}/radiocommon)

add_library(aicradio_core STATIC
  src/aic8800dc_device.cpp
  src/winusb_transport.cpp
)
target_include_directories(aicradio_core PUBLIC src)
target_link_libraries(aicradio_core PUBLIC radiocommon winusb setupapi cfgmgr32 ole32 advapi32)
target_compile_options(aicradio_core PRIVATE /W4 /WX /utf-8 /EHsc)

add_executable(windrop-radio-aic src/radio_main.cpp)
target_link_libraries(windrop-radio-aic PRIVATE aicradio_core)
target_compile_options(windrop-radio-aic PRIVATE /W4 /WX /utf-8 /EHsc)

add_executable(aic8800dc_probe src/probe_main.cpp)
target_link_libraries(aic8800dc_probe PRIVATE aicradio_core)
target_compile_options(aic8800dc_probe PRIVATE /W4 /WX /utf-8 /EHsc)

add_executable(aic8800dc_selftest tests/aic8800dc_selftest.cpp)
target_link_libraries(aic8800dc_selftest PRIVATE aicradio_core)
target_compile_options(aic8800dc_selftest PRIVATE /W4 /WX /utf-8 /EHsc)

enable_testing()
add_test(NAME aic8800dc_selftest COMMAND aic8800dc_selftest
  --fw-dir "${CMAKE_CURRENT_SOURCE_DIR}/../third_party/aic8800dc-firmware")
add_test(NAME aicradio_daemon_selftest COMMAND windrop-radio-aic --self-test)
