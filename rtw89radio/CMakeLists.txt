cmake_minimum_required(VERSION 3.20)
project(rtw89radio LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_MSVC_RUNTIME_LIBRARY MultiThreaded)
add_compile_definitions(_CRT_SECURE_NO_WARNINGS UNICODE _UNICODE)

add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../radiocommon ${CMAKE_CURRENT_BINARY_DIR}/radiocommon)

add_library(rtw89core STATIC
    src/rtw89_fw.cpp
    src/rtw89_elm.cpp
    src/rtw89_gain.cpp
    src/rtw89_mac_phy.cpp
    src/rtw89_phy_stage.cpp
    src/rtw89_rfk.cpp
    src/rtw89_rx.cpp
    src/rtw8922a.cpp)
target_include_directories(rtw89core PUBLIC src)
target_link_libraries(rtw89core PUBLIC radiocommon)

add_executable(rtw89probe src/probe_main.cpp)
target_link_libraries(rtw89probe PRIVATE rtw89core winmm)
add_executable(windrop-radio-rtw89 src/radio_rtw89_main.cpp)
target_link_libraries(windrop-radio-rtw89 PRIVATE rtw89core winmm advapi32)
add_executable(rtw89_selftest tests/rtw89_selftest.cpp)
target_link_libraries(rtw89_selftest PRIVATE rtw89core)

foreach(target rtw89core rtw89probe windrop-radio-rtw89 rtw89_selftest)
    target_compile_options(${target} PRIVATE /W4 /permissive- /utf-8)
endforeach()

enable_testing()
add_test(NAME rtw89_selftest COMMAND rtw89_selftest
    --fw-dir "${CMAKE_CURRENT_SOURCE_DIR}/../third_party/linux-firmware-rtw8922a")
