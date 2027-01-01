# SPDX-License-Identifier: GPL-2.0-only
# User-mode MediaTek MT7922 / MT7921 radio daemon for windrop / winawdl.
cmake_minimum_required(VERSION 3.20)
project(mtkradio CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded")

add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../radiocommon ${CMAKE_CURRENT_BINARY_DIR}/radiocommon)

set(MTK_DEFS UNICODE _UNICODE WIN32_LEAN_AND_MEAN NOMINMAX _CRT_SECURE_NO_WARNINGS)
if(CMAKE_CXX_COMPILER_ID STREQUAL "Clang")
  set(MTK_OPTS /W3 /EHsc -Wno-address-of-packed-member -Wno-unused-function)
else()
  set(MTK_OPTS /W3 /EHsc /wd4005 /utf-8)
endif()

add_executable(windrop-radio-mtk
  src/mtk_main.cpp
  src/mtk_dev.cpp
  src/mtk_station.cpp
)
target_include_directories(windrop-radio-mtk PRIVATE src)
target_compile_definitions(windrop-radio-mtk PRIVATE ${MTK_DEFS})
target_compile_options(windrop-radio-mtk PRIVATE ${MTK_OPTS})
target_link_libraries(windrop-radio-mtk PRIVATE radiocommon_sta winmm advapi32)

add_executable(ccmp_test ../mtradio/tests/ccmp_test.cpp)
target_compile_definitions(ccmp_test PRIVATE ${MTK_DEFS})
target_compile_options(ccmp_test PRIVATE ${MTK_OPTS})
target_link_libraries(ccmp_test PRIVATE radiocommon)

add_executable(mtk_patch_test tests/mtk_patch_test.cpp)
target_include_directories(mtk_patch_test PRIVATE src)
target_compile_options(mtk_patch_test PRIVATE /UNDEBUG ${MTK_OPTS})

add_executable(mtk_awdl_test tests/mtk_awdl_test.cpp)
target_include_directories(mtk_awdl_test PRIVATE src)
target_link_libraries(mtk_awdl_test PRIVATE radiocommon)
target_compile_definitions(mtk_awdl_test PRIVATE ${MTK_DEFS})
target_compile_options(mtk_awdl_test PRIVATE /UNDEBUG ${MTK_OPTS})

enable_testing()
add_executable(mtk_dma_test tests/mtk_dma_test.cpp)
target_include_directories(mtk_dma_test PRIVATE src)
target_compile_options(mtk_dma_test PRIVATE /UNDEBUG ${MTK_OPTS})
add_test(NAME mtk_dma COMMAND mtk_dma_test)
add_executable(mtk_wfsys_test tests/mtk_wfsys_test.cpp)
target_include_directories(mtk_wfsys_test PRIVATE src)
target_compile_options(mtk_wfsys_test PRIVATE /UNDEBUG ${MTK_OPTS})
add_test(NAME mtk_wfsys COMMAND mtk_wfsys_test)
add_executable(mtk_io_test tests/mtk_io_test.cpp src/mtk_dev.cpp)
target_include_directories(mtk_io_test PRIVATE src)
target_compile_definitions(mtk_io_test PRIVATE ${MTK_DEFS})
target_compile_options(mtk_io_test PRIVATE /UNDEBUG ${MTK_OPTS})
target_link_libraries(mtk_io_test PRIVATE radiocommon winmm advapi32)
add_test(NAME mtk_io COMMAND mtk_io_test)
add_executable(mtk_peer_caps_test tests/mtk_peer_caps_test.cpp src/mtk_dev.cpp)
target_include_directories(mtk_peer_caps_test PRIVATE src)
target_compile_definitions(mtk_peer_caps_test PRIVATE ${MTK_DEFS})
target_compile_options(mtk_peer_caps_test PRIVATE ${MTK_OPTS})
target_link_libraries(mtk_peer_caps_test PRIVATE radiocommon winmm advapi32)
add_test(NAME mtk_peer_caps COMMAND mtk_peer_caps_test)
add_executable(mtk_recovery_test tests/mtk_recovery_test.cpp src/mtk_dev.cpp)
target_include_directories(mtk_recovery_test PRIVATE src)
target_compile_definitions(mtk_recovery_test PRIVATE ${MTK_DEFS})
target_compile_options(mtk_recovery_test PRIVATE /UNDEBUG ${MTK_OPTS})
target_link_libraries(mtk_recovery_test PRIVATE radiocommon winmm advapi32)
add_test(NAME mtk_recovery COMMAND mtk_recovery_test)
add_test(NAME mtk_patch COMMAND mtk_patch_test)
add_test(NAME mtk_awdl COMMAND mtk_awdl_test)
