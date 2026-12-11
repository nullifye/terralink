cmake_minimum_required(VERSION 3.22.1)
project("terralink_audio" CXX)

add_library(terralink_audio SHARED aaudio_bridge.cpp)
# Use API-28+ AAudio calls behind __builtin_available on API 26/27 devices.
target_compile_definitions(terralink_audio PRIVATE __ANDROID_UNAVAILABLE_SYMBOLS_ARE_WEAK__)
target_compile_options(terralink_audio PRIVATE -Os -fno-exceptions -fno-rtti -Werror=unguarded-availability)
target_link_libraries(terralink_audio aaudio log dl)
target_link_options(terralink_audio PRIVATE -Wl,--gc-sections -s)
