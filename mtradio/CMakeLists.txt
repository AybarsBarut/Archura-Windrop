cmake_minimum_required(VERSION 3.20)
project(mtradio CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
add_compile_definitions(_CRT_SECURE_NO_WARNINGS UNICODE _UNICODE)

add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../radiocommon ${CMAKE_CURRENT_BINARY_DIR}/radiocommon)

add_library(mtcore STATIC src/mt7902.cpp src/mt7902_radio.cpp src/mt7902_sta.cpp src/mt7925_radio.cpp)
target_include_directories(mtcore PUBLIC src)
target_compile_options(mtcore PRIVATE /W4 /permissive- /utf-8)
target_link_libraries(mtcore PUBLIC radiocommon)

add_library(mtsta STATIC src/mt_station.cpp)
target_compile_options(mtsta PRIVATE /W4 /permissive- /utf-8)
target_link_libraries(mtsta PUBLIC mtcore radiocommon_sta)

add_executable(mtprobe src/probe_main.cpp)
target_compile_options(mtprobe PRIVATE /W4 /permissive- /utf-8)
target_link_libraries(mtprobe PRIVATE mtcore winmm)

add_executable(mtprobe7925 src/probe_main.cpp)
target_compile_definitions(mtprobe7925 PRIVATE MT7925_PROBE)
target_compile_options(mtprobe7925 PRIVATE /W4 /permissive- /utf-8)
target_link_libraries(mtprobe7925 PRIVATE mtcore winmm)

add_executable(mtprobe7927 src/probe_main.cpp)
target_compile_definitions(mtprobe7927 PRIVATE MT7927_PROBE)
target_compile_options(mtprobe7927 PRIVATE /W4 /permissive- /utf-8)
target_link_libraries(mtprobe7927 PRIVATE mtcore winmm)

add_executable(windrop-radio-mt src/radio_mt_main.cpp)
target_compile_options(windrop-radio-mt PRIVATE /W4 /permissive- /utf-8)
target_link_libraries(windrop-radio-mt PRIVATE mtsta winmm advapi32)

add_executable(test-mt7925-nic-reply tests/test_mt7925_nic_reply.cpp)
target_include_directories(test-mt7925-nic-reply PRIVATE src)
target_compile_options(test-mt7925-nic-reply PRIVATE /W4 /permissive- /utf-8 /UNDEBUG)
enable_testing()
add_test(NAME mt7925-nic-reply COMMAND test-mt7925-nic-reply)

add_executable(test-mt7925-rx tests/test_mt7925_rx.cpp)
target_compile_options(test-mt7925-rx PRIVATE /W4 /permissive- /utf-8 /UNDEBUG)
target_link_libraries(test-mt7925-rx PRIVATE mtcore)
add_test(NAME mt7925-rx COMMAND test-mt7925-rx)

add_executable(ccmp_test tests/ccmp_test.cpp)
target_compile_options(ccmp_test PRIVATE /W4 /permissive- /utf-8)
target_link_libraries(ccmp_test PRIVATE radiocommon)

add_executable(test-awdl-policy tests/test_awdl_policy.cpp)
target_compile_options(test-awdl-policy PRIVATE /W4 /permissive- /utf-8)
target_link_libraries(test-awdl-policy PRIVATE radiocommon)
add_test(NAME awdl-policy COMMAND test-awdl-policy)

add_executable(test-mt-peer-policy tests/test_mt_peer_policy.cpp)
target_include_directories(test-mt-peer-policy PRIVATE src)
target_compile_options(test-mt-peer-policy PRIVATE /W4 /permissive- /utf-8 /UNDEBUG)
add_test(NAME mt-peer-policy COMMAND test-mt-peer-policy)
