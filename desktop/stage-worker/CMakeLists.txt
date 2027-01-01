cmake_minimum_required(VERSION 3.20)
project(VibeStageWorker VERSION 1.1.1 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)
if(APPLE)
    enable_language(C OBJC OBJCXX)
    set(CMAKE_OBJCXX_STANDARD 23)
    set(CMAKE_OBJCXX_STANDARD_REQUIRED ON)
    # SDL compiles several plain Objective-C files without ARC.
    add_compile_options("$<$<COMPILE_LANGUAGE:OBJCXX>:-fobjc-arc>")
endif()
set(VV_BUILD_NUMBER 0)
if(DEFINED ENV{VV_BUILD_NUMBER})
    set(VV_BUILD_NUMBER "$ENV{VV_BUILD_NUMBER}")
    if(NOT VV_BUILD_NUMBER MATCHES "^[0-9]+$" OR VV_BUILD_NUMBER GREATER 65535)
        message(FATAL_ERROR "Invalid Windows resource build number")
    endif()
endif()
add_compile_definitions(VV_PRODUCT_VERSION="${PROJECT_VERSION}"
    VV_MAJOR=${PROJECT_VERSION_MAJOR} VV_MINOR=${PROJECT_VERSION_MINOR} VV_PATCH=${PROJECT_VERSION_PATCH})


if(WIN32)
    add_compile_definitions(NOMINMAX WIN32_LEAN_AND_MEAN SDL_MAIN_HANDLED _CRT_SECURE_NO_WARNINGS)
endif()
if(MSVC)
    # `easytier_ffi.lib` uses Rust's default x86_64-pc-windows-msvc `/MD` CRT and includes
    # `pnet_datalink` (`Packet.dll`), which is never invoked in Route A+ (`no_tun = true`,
    # `enable_udp_broadcast_relay = false`). Delay-loading `Packet.dll` allows all binaries and
    # CTest suites to run cleanly on Windows machines without Npcap/WinPcap installed.
    add_link_options("/DELAYLOAD:Packet.dll" "/IGNORE:4199" "/IGNORE:4098")
endif()

option(VIBE_BUILD_MEDIA_BENCHMARKS "Build paced synthetic GPU benchmarks" OFF)
option(VIBE_STAGE_BUILD_TESTS "Build vv-stage-worker contract & zero-copy tests" ON)
option(VIBE_BUILD_VIBEPOLLO_IPC_AND_E2E_TESTS "Build Vibepollo L4 local IPC & VSP/1 E2E tests alongside stage-worker" OFF)
option(VIBE_BUILD_HOST_DAEMON "Build standalone real L4 vv-host-daemon sidecar" ON)

include(FetchContent)
# CI restores only this directory, so URL_HASH runs before any cached source is unpacked.
set(vv_archive_dir "${FETCHCONTENT_BASE_DIR}/archives")

find_package(nlohmann_json QUIET)
if(NOT nlohmann_json_FOUND)
    FetchContent_Declare(
        nlohmann_json
        URL https://github.com/nlohmann/json/releases/download/v3.11.3/json.tar.xz
        URL_HASH SHA256=d6c65aca6b1ed68e7a182f4757257b107ae403032760ed6ef121c9d55e81757d
        TLS_VERIFY TRUE
        DOWNLOAD_DIR "${vv_archive_dir}"
        DOWNLOAD_EXTRACT_TIMESTAMP TRUE
    )
    FetchContent_MakeAvailable(nlohmann_json)
endif()

# ---------------------------------------------------------------------------
# 1. FFmpeg (`libavcodec`, `libavutil`, `libswscale`)
# ---------------------------------------------------------------------------
set(VIBE_FFMPEG_FOUND FALSE)
set(VIBE_FFMPEG_INCLUDE_DIRS "")
set(VIBE_FFMPEG_LIBS "")

if(CMAKE_SYSTEM_NAME STREQUAL "Linux" AND CMAKE_SYSTEM_PROCESSOR MATCHES "^(x86_64|amd64|AMD64)$")
    option(VV_STATIC_FFMPEG "Build the self-contained x64 media pipeline" ON)
endif()
if(APPLE AND DEFINED FFMPEG_ROOT AND EXISTS "${FFMPEG_ROOT}/lib/libavcodec.a")
    include(cmake/AppleStaticMedia.cmake)
elseif(VV_STATIC_FFMPEG)
    include(cmake/LinuxStaticMedia.cmake)
elseif(DEFINED FFMPEG_ROOT AND EXISTS "${FFMPEG_ROOT}/include/libavcodec/avcodec.h")
    find_library(FFMPEG_AVCODEC_LIB NAMES avcodec PATHS "${FFMPEG_ROOT}/lib" NO_DEFAULT_PATH)
    find_library(FFMPEG_AVUTIL_LIB NAMES avutil PATHS "${FFMPEG_ROOT}/lib" NO_DEFAULT_PATH)
    find_library(FFMPEG_SWSCALE_LIB NAMES swscale PATHS "${FFMPEG_ROOT}/lib" NO_DEFAULT_PATH)
    if(FFMPEG_AVCODEC_LIB AND FFMPEG_AVUTIL_LIB AND FFMPEG_SWSCALE_LIB)
        set(VIBE_FFMPEG_FOUND TRUE)
        set(VIBE_FFMPEG_INCLUDE_DIRS "${FFMPEG_ROOT}/include")
        set(VIBE_FFMPEG_LIBS "${FFMPEG_AVCODEC_LIB}" "${FFMPEG_AVUTIL_LIB}" "${FFMPEG_SWSCALE_LIB}")
    endif()
endif()

find_package(PkgConfig QUIET)
if(NOT VIBE_FFMPEG_FOUND AND PkgConfig_FOUND)
    pkg_check_modules(FFMPEG_PKG QUIET IMPORTED_TARGET libavcodec libavutil libswscale)
    if(TARGET PkgConfig::FFMPEG_PKG)
        set(VIBE_FFMPEG_FOUND TRUE)
        set(VIBE_FFMPEG_LIBS PkgConfig::FFMPEG_PKG)
    else()
        pkg_check_modules(AVCODEC QUIET IMPORTED_TARGET libavcodec libavutil)
    endif()
    if(TARGET PkgConfig::FFMPEG_PKG)
        pkg_check_modules(AVFORMAT_PKG QUIET IMPORTED_TARGET libavformat)
    endif()
endif()

# Use the muxer from the same SDK as the decoder. Never fall back to a
# system libavformat when the selected SDK does not include the muxer.
if(TARGET PkgConfig::AVFORMAT_PKG)
    set(VV_STAGE_AVFORMAT PkgConfig::AVFORMAT_PKG)
elseif(VIBE_FFMPEG_FOUND AND DEFINED FFMPEG_ROOT AND EXISTS "${FFMPEG_ROOT}/include/libavformat/avformat.h")
    if(TARGET vv_linux_media)
        set(VV_STAGE_AVFORMAT vv_linux_media)
    elseif(TARGET vv_apple_media)
        if(EXISTS "${FFMPEG_ROOT}/lib/libavformat.a")
            set(VV_STAGE_AVFORMAT "${FFMPEG_ROOT}/lib/libavformat.a")
        endif()
    else()
        find_library(VV_STAGE_AVFORMAT NAMES avformat PATHS "${FFMPEG_ROOT}/lib" NO_DEFAULT_PATH)
    endif()
endif()

# ---------------------------------------------------------------------------
# 2. SDL2 + Dear ImGui v1.91.8 (`SDL_Renderer` single-SwapChain HUD)
# ---------------------------------------------------------------------------
set(VIBE_SDL2_FOUND FALSE)
set(VIBE_SDL2_INCLUDE_DIRS "")
set(VIBE_SDL2_LIBS "")

if(APPLE AND NOT DEFINED SDL2_ROOT)
    # Keep the app relocatable, with no run-time Homebrew dependency.
    set(SDL_STATIC ON CACHE BOOL "" FORCE)
    set(SDL_SHARED OFF CACHE BOOL "" FORCE)
    set(SDL_TEST OFF CACHE BOOL "" FORCE)
    set(SDL_TESTS OFF CACHE BOOL "" FORCE)
    FetchContent_Declare(vv_sdl
        URL https://github.com/libsdl-org/SDL/releases/download/release-2.32.10/SDL2-2.32.10.tar.gz
        URL_HASH SHA256=5f5993c530f084535c65a6879e9b26ad441169b3e25d789d83287040a9ca5165
        TLS_VERIFY TRUE
        DOWNLOAD_DIR "${vv_archive_dir}"
        DOWNLOAD_EXTRACT_TIMESTAMP TRUE)
    FetchContent_MakeAvailable(vv_sdl)
    set(VIBE_SDL2_FOUND TRUE)
    set(VIBE_SDL2_LIBS SDL2::SDL2-static)
elseif(DEFINED SDL2_ROOT AND EXISTS "${SDL2_ROOT}/include/SDL.h")
    find_library(SDL2_MAIN_LIB NAMES SDL2 PATHS "${SDL2_ROOT}/lib/x64" "${SDL2_ROOT}/lib" NO_DEFAULT_PATH)
    if(SDL2_MAIN_LIB)
        set(VIBE_SDL2_FOUND TRUE)
        set(VIBE_SDL2_INCLUDE_DIRS "${SDL2_ROOT}/include")
        set(VIBE_SDL2_LIBS "${SDL2_MAIN_LIB}")
    endif()
endif()

if(NOT VIBE_SDL2_FOUND AND PkgConfig_FOUND)
    pkg_check_modules(SDL2_PKG QUIET IMPORTED_TARGET sdl2)
    if(TARGET PkgConfig::SDL2_PKG)
        set(VIBE_SDL2_FOUND TRUE)
        set(VIBE_SDL2_LIBS PkgConfig::SDL2_PKG)
    endif()
endif()

if(VIBE_SDL2_FOUND)
    FetchContent_Declare(
        dear_imgui
        URL https://github.com/ocornut/imgui/archive/refs/tags/v1.91.8.tar.gz
        URL_HASH SHA256=db3a2e02bfd6c269adf0968950573053d002f40bdfb9ef2e4a90bce804b0f286
        TLS_VERIFY TRUE
        DOWNLOAD_DIR "${vv_archive_dir}"
        SOURCE_SUBDIR __no_cmake_subdir__
        DOWNLOAD_EXTRACT_TIMESTAMP TRUE
    )
    FetchContent_MakeAvailable(dear_imgui)
    add_library(vibe_dear_imgui STATIC
        "${dear_imgui_SOURCE_DIR}/imgui.cpp"
        "${dear_imgui_SOURCE_DIR}/imgui_draw.cpp"
        "${dear_imgui_SOURCE_DIR}/imgui_tables.cpp"
        "${dear_imgui_SOURCE_DIR}/imgui_widgets.cpp"
        "${dear_imgui_SOURCE_DIR}/backends/imgui_impl_sdl2.cpp"
        "${dear_imgui_SOURCE_DIR}/backends/imgui_impl_sdlrenderer2.cpp"
    )
    if(WIN32)
        target_sources(vibe_dear_imgui PRIVATE "${dear_imgui_SOURCE_DIR}/backends/imgui_impl_dx11.cpp")
        target_link_libraries(vibe_dear_imgui PUBLIC d3d11 d3dcompiler dxgi)
    endif()
    target_include_directories(vibe_dear_imgui SYSTEM PUBLIC
        "${dear_imgui_SOURCE_DIR}"
        "${dear_imgui_SOURCE_DIR}/backends"
        ${VIBE_SDL2_INCLUDE_DIRS}
    )
    target_link_libraries(vibe_dear_imgui PUBLIC ${VIBE_SDL2_LIBS})
    if(MSVC)
        target_compile_options(vibe_dear_imgui PRIVATE /W0 /utf-8)
    else()
        target_compile_options(vibe_dear_imgui PRIVATE -w)
    endif()
endif()

# ---------------------------------------------------------------------------
# 3. Linux X11 + XTest for `vv-host-daemon` real capture & input injection
# ---------------------------------------------------------------------------
set(VIBE_X11_FOUND FALSE)
set(VIBE_X11_LIBS "")
if(UNIX AND NOT APPLE AND PkgConfig_FOUND)
    pkg_check_modules(X11_PKG QUIET IMPORTED_TARGET x11 xtst xfixes xrandr xcb xcb-damage xcb-xfixes xcb-randr xcb-shm)
    pkg_check_modules(XCB_CLIP QUIET IMPORTED_TARGET xcb xcb-xfixes)
    pkg_check_modules(PULSE_AUDIO QUIET IMPORTED_TARGET libpulse)
    pkg_check_modules(GIO_THEME QUIET IMPORTED_TARGET gio-2.0)
    if(TARGET PkgConfig::X11_PKG)
        set(VIBE_X11_FOUND TRUE)
        set(VIBE_X11_LIBS PkgConfig::X11_PKG)
    endif()
endif()

set(VIBEPOLLO_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../../server/Vibepollo")
if(WIN32)
    add_executable(vv-update-guard WIN32 src/update_guard.cpp)
    target_include_directories(vv-update-guard PRIVATE "${VIBEPOLLO_ROOT}")
    target_link_libraries(vv-update-guard PRIVATE user32 gdi32 wtsapi32 dwmapi advapi32 shell32)
    if(MSVC)
        set_property(TARGET vv-update-guard PROPERTY MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
        target_compile_options(vv-update-guard PRIVATE /utf-8 /EHsc)
    else()
        target_link_options(vv-update-guard PRIVATE -municode -static)
    endif()
endif()
set(EASYTIER_WIN_PACKET_LIB "${CMAKE_CURRENT_SOURCE_DIR}/../../core/easytier-v2.7.2/easytier/third_party/x86_64/Packet.lib")

add_library(vibe_video STATIC src/d3d11_video.cpp src/d3d11_spatial.cpp)
target_include_directories(vibe_video PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/src")
if(VIBE_FFMPEG_FOUND)
    target_compile_definitions(vibe_video PUBLIC VIBE_HAS_FFMPEG=1)
    target_include_directories(vibe_video SYSTEM PUBLIC ${VIBE_FFMPEG_INCLUDE_DIRS})
    target_link_libraries(vibe_video PUBLIC ${VIBE_FFMPEG_LIBS})
endif()
if(WIN32)
    target_link_libraries(vibe_video PUBLIC d3d11 dxgi dxguid d3dcompiler)
endif()

if(WIN32)
    add_library(vibe_winlogon_broker_client STATIC
        "${VIBEPOLLO_ROOT}/src/platform/windows/winlogon_broker_client.cpp"
    )
    target_include_directories(vibe_winlogon_broker_client PUBLIC "${VIBEPOLLO_ROOT}")
    target_link_libraries(vibe_winlogon_broker_client PUBLIC advapi32 user32 dxgi d3d11 wtsapi32)
    if(MSVC)
        target_compile_options(vibe_winlogon_broker_client PRIVATE /W4 /utf-8)
    endif()
endif()

add_library(vibe_host_video STATIC
    src/host_audio_streamer.cpp
    src/host_session_display.cpp
    src/host_spatial_input.cpp
    src/host_display_scale.cpp
    src/host_video_encoder.cpp
    src/d3d11_encoder_input.cpp
    src/d3d11_fused_color.cpp
    src/d3d11_damage.cpp
    src/d3d11_scroll.cpp
    src/dda_cursor.cpp
    src/d3d11_sdr.cpp
    src/desktop_patch.cpp
    src/video_engine_meter.cpp
    src/host_screen_capture.cpp
    src/host_winlogon_capture.cpp
    src/wgc_capture.cpp
)
target_include_directories(vibe_host_video PRIVATE "${VIBEPOLLO_ROOT}")
target_link_libraries(vibe_host_video PUBLIC vibe_video)
if(WIN32)
    target_link_libraries(vibe_host_video PUBLIC vibe_winlogon_broker_client)
endif()
if(TARGET PkgConfig::PULSE_AUDIO)
    target_compile_definitions(vibe_host_video PRIVATE VIBE_HAS_PULSE=1)
    target_link_libraries(vibe_host_video PRIVATE PkgConfig::PULSE_AUDIO)
endif()
if(WIN32)
    target_link_libraries(vibe_host_video PRIVATE cfgmgr32 ole32 user32 gdi32 d3dcompiler wtsapi32 shell32)
    # Keep shader compilation out of the first scroll's frame budget.
    set(scroll_hlsl "${CMAKE_CURRENT_SOURCE_DIR}/src/d3d11_scroll.hlsl")
    set(scroll_dir "${CMAKE_CURRENT_BINARY_DIR}/shaders")
    file(MAKE_DIRECTORY "${scroll_dir}")
    target_include_directories(vibe_host_video PRIVATE "${scroll_dir}")
    find_program(VIBE_FXC NAMES fxc.exe fxc
        HINTS "$ENV{WindowsSdkVerBinPath}/x64" "$ENV{WindowsSdkDir}/bin/$ENV{WindowsSDKVersion}/x64"
              "$ENV{WindowsSdkDir}/bin/${CMAKE_VS_WINDOWS_TARGET_PLATFORM_VERSION}/x64")
    if(VIBE_FXC)
        foreach(entry IN ITEMS search verify)
            set(output "${scroll_dir}/scroll_${entry}.inc")
            add_custom_command(OUTPUT "${output}"
                COMMAND "${VIBE_FXC}" /nologo /O3 /T cs_5_0 /E "${entry}"
                    /Vn "vibe_${entry}" /Fh "${output}" "${scroll_hlsl}"
                DEPENDS "${scroll_hlsl}" VERBATIM)
            target_sources(vibe_host_video PRIVATE "${output}")
        endforeach()
        set_property(SOURCE src/d3d11_scroll.cpp APPEND PROPERTY COMPILE_DEFINITIONS VIBE_SCROLL_BYTECODE=1)
    else()
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${scroll_hlsl}")
        file(READ "${scroll_hlsl}" scroll_source)
        file(CONFIGURE OUTPUT "${scroll_dir}/scroll_source.inc"
            CONTENT [=[constexpr char program[] = R"shader(@scroll_source@)shader";]=] @ONLY)
    endif()
    if(MSVC)
        target_link_libraries(vibe_host_video PRIVATE windowsapp)
    endif()
endif()
if(VIBE_X11_FOUND)
    target_compile_definitions(vibe_host_video PRIVATE VIBE_HAS_X11=1)
    target_link_libraries(vibe_host_video PRIVATE ${VIBE_X11_LIBS})
endif()
if(MSVC)
    target_compile_options(vibe_video PRIVATE /W4 /utf-8)
    target_compile_options(vibe_host_video PRIVATE /W4 /utf-8)
else()
    target_compile_options(vibe_video PRIVATE -Wall -Wextra -Wpedantic)
    target_compile_options(vibe_host_video PRIVATE -Wall -Wextra -Wpedantic)
endif()

add_library(vibe_stage_core STATIC
    src/vsp_stream_transport.cpp
    src/imgui_stage_hud.cpp
    src/stage_appearance.cpp
    src/stage_ffmpeg_decoder.cpp
    src/stage_live_window.cpp
    src/stage_local_capture.cpp
    src/stage_recording.cpp
    src/stage_controls.cpp
    src/stage_ui_font.cpp
    src/clipboard_platform.cpp
    src/stage_video_output.cpp
    src/d3d11_presenter.cpp
)
# IMPORTANT: Pass "${VIBEPOLLO_ROOT}" (never "${VIBEPOLLO_ROOT}/src") on -I so
# Vibepollo's internal `src/process.h` never shadows Windows UCRT `<process.h>`!
target_include_directories(vibe_stage_core PUBLIC
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
    "${CMAKE_CURRENT_SOURCE_DIR}/vendor/moonlight-qt"
    "${VIBEPOLLO_ROOT}"
)
target_include_directories(vibe_stage_core SYSTEM PUBLIC
    ${VIBE_SDL2_INCLUDE_DIRS}
)
target_link_libraries(vibe_stage_core PUBLIC nlohmann_json::nlohmann_json vibe_video)
function(vibe_enable_xcb target)
    if(TARGET PkgConfig::XCB_CLIP)
        target_compile_definitions(${target} PRIVATE VIBE_HAS_XCB_CLIPBOARD=1)
        target_sources(${target} PRIVATE src/clipboard_x11.cpp)
        target_link_libraries(${target} PRIVATE PkgConfig::XCB_CLIP)
    endif()
endfunction()
vibe_enable_xcb(vibe_stage_core)
if(UNIX AND NOT APPLE AND VIBE_SDL2_FOUND)
    find_package(PNG REQUIRED)
    if(TARGET PNG::PNG)
        set(UI_PNG "${CMAKE_CURRENT_SOURCE_DIR}/../src-tauri/icons/interface.png")
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${UI_PNG}")
        file(READ "${UI_PNG}" VV_STAGE_ICON_HEX HEX)
        string(REGEX REPLACE "([a-fA-F0-9][a-fA-F0-9])" "0x\\1," VV_STAGE_ICON "${VV_STAGE_ICON_HEX}")
        file(GENERATE OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/stage_icon_data.inc" CONTENT "${VV_STAGE_ICON}\n")
        target_compile_definitions(vibe_stage_core PRIVATE VV_WITH_STAGE_ICON=1)
        target_include_directories(vibe_stage_core PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
        target_link_libraries(vibe_stage_core PRIVATE PNG::PNG)
    endif()
endif()
if(TARGET PkgConfig::GIO_THEME)
    target_compile_definitions(vibe_stage_core PRIVATE VV_WITH_DESKTOP_SETTINGS=1)
    target_link_libraries(vibe_stage_core PRIVATE PkgConfig::GIO_THEME)
elseif(WIN32)
    target_link_libraries(vibe_stage_core PRIVATE advapi32 shell32 ole32 uuid)
endif()

if(NOT VIBE_FFMPEG_FOUND AND TARGET PkgConfig::AVCODEC)
    target_link_libraries(vibe_stage_core PUBLIC PkgConfig::AVCODEC)
endif()
if(VV_STAGE_AVFORMAT)
    target_compile_definitions(vibe_stage_core PUBLIC VIBE_HAS_AVFORMAT=1)
    target_link_libraries(vibe_stage_core PUBLIC ${VV_STAGE_AVFORMAT})
endif()

if(VIBE_SDL2_FOUND)
    # Build the atlas from the actual translations, including punctuation.
    set(vv_menu_font "${CMAKE_CURRENT_SOURCE_DIR}/assets/VVRemoteUI.ttf")
    set(vv_menu_messages "${CMAKE_CURRENT_SOURCE_DIR}/src/ui_messages.h")
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${vv_menu_font}" "${vv_menu_messages}")
    file(READ "${vv_menu_font}" vv_font_hex HEX)
    string(REGEX REPLACE "(..)" "0x\\1," vv_font_data "${vv_font_hex}")
    file(GENERATE OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/vv_ui_font.inc" CONTENT "${vv_font_data}\n")
    file(STRINGS "${vv_menu_messages}" vv_messages REGEX "^VV_TRANSLATE[(]" ENCODING UTF-8)
    string(JOIN "\n" vv_message_list ${vv_messages})
    file(GENERATE OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/vv_menu_labels.inc" CONTENT "${vv_message_list}\n")
    # Relink the embedded font even if localized MSVC include tracing is unavailable.
    set_property(SOURCE src/stage_ui_font.cpp APPEND PROPERTY OBJECT_DEPENDS
        "${CMAKE_CURRENT_BINARY_DIR}/vv_ui_font.inc" "${CMAKE_CURRENT_BINARY_DIR}/vv_menu_labels.inc")
    target_include_directories(vibe_stage_core PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
    target_compile_definitions(vibe_stage_core PUBLIC VIBE_HAS_SDL2=1 VIBE_HAS_DEAR_IMGUI=1 SDL_MAIN_HANDLED=1)
    target_link_libraries(vibe_stage_core PUBLIC vibe_dear_imgui ${VIBE_SDL2_LIBS})
endif()

set(VIBE_FFI_PLATFORM_LIBS "")
if(WIN32)
    list(APPEND VIBE_FFI_PLATFORM_LIBS
        ws2_32 userenv bcrypt ntdll advapi32 user32 gdi32 wtsapi32
        iphlpapi secur32 crypt32 ole32 shell32 pdh netapi32 rpcrt4
        d3d11 dxgi delayimp
    )
    if(EXISTS "${EASYTIER_WIN_PACKET_LIB}")
        list(APPEND VIBE_FFI_PLATFORM_LIBS "${EASYTIER_WIN_PACKET_LIB}")
    endif()
elseif(APPLE)
    list(APPEND VIBE_FFI_PLATFORM_LIBS pthread dl m "-framework CoreFoundation" "-framework Security"
        "-framework SystemConfiguration" "-framework IOKit" "-framework Foundation" "-framework Network"
        "-framework CoreAudio")
elseif(UNIX)
    list(APPEND VIBE_FFI_PLATFORM_LIBS pthread dl m)
endif()

if(DEFINED EASYTIER_FFI_STATIC_LIB AND EXISTS "${EASYTIER_FFI_STATIC_LIB}")
    target_link_libraries(vibe_stage_core PUBLIC "${EASYTIER_FFI_STATIC_LIB}" ${VIBE_FFI_PLATFORM_LIBS})
    target_compile_definitions(vibe_stage_core PUBLIC VIBE_WITH_VSP_QUIC_FFI=1 VIBE_WITH_EASYTIER_FFI=1)
elseif(DEFINED VIBE_QUIC_CORE_STATIC_LIB AND EXISTS "${VIBE_QUIC_CORE_STATIC_LIB}")
    target_link_libraries(vibe_stage_core PUBLIC "${VIBE_QUIC_CORE_STATIC_LIB}" ${VIBE_FFI_PLATFORM_LIBS})
    target_compile_definitions(vibe_stage_core PUBLIC VIBE_WITH_VSP_QUIC_FFI=1)
endif()

if(MSVC)
    target_compile_options(vibe_stage_core PRIVATE /W4 PUBLIC /utf-8)
else()
    target_compile_options(vibe_stage_core PRIVATE -Wall -Wextra -Wpedantic)
endif()

add_executable(vv-stage-worker src/stage_ipc_main.cpp)
if(WIN32)
    enable_language(RC)
    # Only the two Windows version resources change on every CI run.
    # Passing the build number to C++ would invalidate every sccache direct key.
    set_property(SOURCE src/worker.rc APPEND PROPERTY COMPILE_DEFINITIONS VV_BUILD_NUMBER=${VV_BUILD_NUMBER})
    set_property(SOURCE src/worker.rc APPEND PROPERTY OBJECT_DEPENDS
        "${CMAKE_CURRENT_SOURCE_DIR}/../src-tauri/icons/icon.ico"
        "${CMAKE_CURRENT_SOURCE_DIR}/../src-tauri/icons/interface.ico")
    target_sources(vv-stage-worker PRIVATE src/worker.rc)
endif()
target_link_libraries(vv-stage-worker PRIVATE vibe_stage_core)

if(WIN32 AND VIBE_FFMPEG_FOUND AND VIBE_BUILD_MEDIA_BENCHMARKS)
    add_executable(bench_text_quality tests/bench_text_quality.cpp)
    target_link_libraries(bench_text_quality PRIVATE vibe_host_video)
    add_executable(bench_desktop_cadence tests/bench_desktop_cadence.cpp)
    target_link_libraries(bench_desktop_cadence PRIVATE vibe_host_video)
    if(DEFINED EASYTIER_FFI_STATIC_LIB AND EXISTS "${EASYTIER_FFI_STATIC_LIB}")
        add_executable(bench_video_cost tests/bench_video_cost.cpp)
        target_link_libraries(bench_video_cost PRIVATE vibe_host_video vibe_stage_core)
        add_executable(bench_stream_experiments tests/bench_stream_experiments.cpp)
        target_link_libraries(bench_stream_experiments PRIVATE vibe_host_video vibe_stage_core)
    endif()
endif()

if(VIBE_STAGE_BUILD_TESTS)
    enable_testing()
    foreach(test IN ITEMS test_host_input_macos test_host_audio_macos test_stage_metal_math)
        add_executable(${test} tests/${test}.cpp)
        target_include_directories(${test} PRIVATE src)
        add_test(NAME ${test} COMMAND ${test})
    endforeach()
    if(TARGET vv_linux_media)
        add_executable(test_static_ffmpeg tests/test_static_ffmpeg.cpp)
        target_link_libraries(test_static_ffmpeg PRIVATE vv_linux_media)
        add_test(NAME test_static_ffmpeg COMMAND test_static_ffmpeg)
    endif()
    add_executable(test_frame_budget tests/test_frame_budget.cpp)
    target_include_directories(test_frame_budget PRIVATE src)
    add_test(NAME test_frame_budget COMMAND test_frame_budget)
    add_executable(test_completed_video tests/test_completed_video.cpp)
    target_include_directories(test_completed_video PRIVATE src)
    add_test(NAME test_completed_video COMMAND test_completed_video)
    add_executable(test_host_gamepad tests/test_host_gamepad.cpp)
    target_include_directories(test_host_gamepad PRIVATE src "${VIBEPOLLO_ROOT}")
    add_test(NAME test_host_gamepad COMMAND test_host_gamepad)

    add_executable(test_stage_clipboard tests/test_stage_clipboard.cpp)
    target_include_directories(test_stage_clipboard PRIVATE src "${VIBEPOLLO_ROOT}")
    add_test(NAME test_stage_clipboard COMMAND test_stage_clipboard)
    add_executable(test_host_mesh_settings tests/test_host_mesh_settings.cpp
        "${VIBEPOLLO_ROOT}/src/easytier/pipe_spec_compiler.cpp"
        "${VIBEPOLLO_ROOT}/src/easytier/peer_pipe_config_ast.cpp")
    target_include_directories(test_host_mesh_settings PRIVATE src "${VIBEPOLLO_ROOT}")
    target_link_libraries(test_host_mesh_settings PRIVATE nlohmann_json::nlohmann_json)
    add_test(NAME test_host_mesh_settings COMMAND test_host_mesh_settings)
    if(UNIX)
        add_executable(test_host_state_posix tests/test_host_state_posix.cpp)
        target_include_directories(test_host_state_posix PRIVATE src "${VIBEPOLLO_ROOT}")
        target_link_libraries(test_host_state_posix PRIVATE pthread ${CMAKE_DL_LIBS})
        add_test(NAME test_host_state_posix COMMAND test_host_state_posix)
    endif()
    add_executable(test_host_settings tests/test_host_settings.cpp)
    target_include_directories(test_host_settings PRIVATE src "${VIBEPOLLO_ROOT}")
    target_link_libraries(test_host_settings PRIVATE nlohmann_json::nlohmann_json)
    add_test(NAME test_host_settings COMMAND test_host_settings)
    add_executable(test_cursor_display tests/test_cursor_display.cpp)
    target_include_directories(test_cursor_display PRIVATE src)
    target_link_libraries(test_cursor_display PRIVATE nlohmann_json::nlohmann_json)
    if(WIN32)
        add_executable(test_encoder_replacement tests/test_encoder_replacement.cpp)
        target_include_directories(test_encoder_replacement PRIVATE src)
        add_test(NAME test_encoder_replacement COMMAND test_encoder_replacement)
        set_tests_properties(test_encoder_replacement PROPERTIES TIMEOUT 10)
        add_executable(test_host_privacy_curtain tests/test_host_privacy_curtain.cpp)
        target_include_directories(test_host_privacy_curtain PRIVATE "${VIBEPOLLO_ROOT}")
        target_compile_definitions(test_host_privacy_curtain PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
        target_link_libraries(test_host_privacy_curtain PRIVATE user32 gdi32 wtsapi32 advapi32)
        add_test(NAME test_host_privacy_curtain COMMAND test_host_privacy_curtain)
        set_tests_properties(test_host_privacy_curtain PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 20)
        add_executable(test_winlogon_uac tests/test_winlogon_uac.cpp)
        target_include_directories(test_winlogon_uac PRIVATE src "${VIBEPOLLO_ROOT}")
        target_link_libraries(test_winlogon_uac PRIVATE vibe_host_video)
        add_test(NAME test_winlogon_uac COMMAND test_winlogon_uac)
        add_executable(test_host_display_diagnostics tests/test_host_display_diagnostics.cpp)
        target_include_directories(test_host_display_diagnostics PRIVATE src)
        target_link_libraries(test_host_display_diagnostics PRIVATE user32 cfgmgr32 nlohmann_json::nlohmann_json)
        add_test(NAME test_host_display_diagnostics COMMAND test_host_display_diagnostics)
        add_executable(test_host_gpu_upload tests/test_host_gpu_upload.cpp)
        target_include_directories(test_host_gpu_upload PRIVATE src)
        target_link_libraries(test_host_gpu_upload PRIVATE d3d11 dxgi gdi32)
        add_test(NAME test_host_gpu_upload COMMAND test_host_gpu_upload)
        set_tests_properties(test_host_gpu_upload PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 30)
        add_executable(test_host_gpu_capabilities tests/test_host_gpu_capabilities.cpp)
        target_link_libraries(test_host_gpu_capabilities PRIVATE vibe_host_video)
        add_test(NAME test_host_gpu_capabilities COMMAND test_host_gpu_capabilities)
        set_tests_properties(test_host_gpu_capabilities PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 60)
        add_executable(test_host_state_acl tests/test_host_state_acl.cpp)
        target_include_directories(test_host_state_acl PRIVATE src "${VIBEPOLLO_ROOT}")
        target_link_libraries(test_host_state_acl PRIVATE advapi32 shell32)
        add_test(NAME test_host_state_acl COMMAND test_host_state_acl)
        target_link_libraries(test_cursor_display PRIVATE user32 gdi32)
        target_compile_definitions(test_cursor_display PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
    endif()
    add_test(NAME test_cursor_display COMMAND test_cursor_display)
    add_executable(test_experiment_policy tests/test_experiment_policy.cpp)
    target_link_libraries(test_experiment_policy PRIVATE vibe_host_video nlohmann_json::nlohmann_json)
    add_test(NAME test_experiment_policy COMMAND test_experiment_policy)
    add_executable(test_desktop_moves tests/test_desktop_moves.cpp)
    target_link_libraries(test_desktop_moves PRIVATE vibe_host_video)
    add_test(NAME test_desktop_moves COMMAND test_desktop_moves)
    add_executable(test_fixed_center tests/test_fixed_center.cpp)
    target_link_libraries(test_fixed_center PRIVATE vibe_host_video)
    add_test(NAME test_fixed_center COMMAND test_fixed_center)
    set_tests_properties(test_fixed_center PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 30)
    add_executable(test_stage_worker_contracts tests/test_stage_worker_contracts.cpp)
    target_link_libraries(test_stage_worker_contracts PRIVATE vibe_stage_core)
    target_compile_definitions(test_stage_worker_contracts PRIVATE
        VIBE_STAGE_WORKER_BIN_PATH="$<TARGET_FILE:vv-stage-worker>"
    )
    add_test(NAME test_stage_worker_contracts COMMAND test_stage_worker_contracts)
    add_executable(test_stage_recording tests/test_stage_recording.cpp)
    target_link_libraries(test_stage_recording PRIVATE vibe_stage_core)
    add_test(NAME test_stage_recording COMMAND test_stage_recording)
    if(VIBE_SDL2_FOUND)
        add_executable(test_stage_panel tests/test_stage_panel.cpp)
        target_link_libraries(test_stage_panel PRIVATE vibe_stage_core)
        add_test(NAME test_stage_panel COMMAND test_stage_panel)
    endif()
    add_executable(test_host_touch_input tests/test_host_touch_input.cpp)
    target_include_directories(test_host_touch_input PRIVATE src "${VIBEPOLLO_ROOT}")
    add_test(NAME test_host_touch_input COMMAND test_host_touch_input)
    add_executable(test_host_display_scale tests/test_host_display_scale.cpp)
    target_include_directories(test_host_display_scale PRIVATE src)
    target_link_libraries(test_host_display_scale PRIVATE vibe_host_video)
    add_test(NAME test_host_display_scale COMMAND test_host_display_scale)
    add_executable(test_host_audio_streamer tests/test_host_audio_streamer.cpp)
    target_include_directories(test_host_audio_streamer PRIVATE src)
    target_link_libraries(test_host_audio_streamer PRIVATE vibe_host_video vibe_stage_core)
    add_test(NAME test_host_audio_streamer COMMAND test_host_audio_streamer)
    if(VIBE_FFMPEG_FOUND)
        add_executable(test_desktop_sdr tests/test_desktop_sdr.cpp)
        target_link_libraries(test_desktop_sdr PRIVATE vibe_host_video)
        add_test(NAME test_desktop_sdr COMMAND test_desktop_sdr)

        add_executable(test_host_video_encoder tests/test_host_video_encoder.cpp)
        target_link_libraries(test_host_video_encoder PRIVATE vibe_host_video)
        add_test(NAME test_host_video_encoder COMMAND test_host_video_encoder)
        set_tests_properties(test_host_video_encoder PROPERTIES SKIP_RETURN_CODE 77)
        if(WIN32)
            if(DEFINED EASYTIER_FFI_STATIC_LIB AND EXISTS "${EASYTIER_FFI_STATIC_LIB}")
                add_executable(test_experiment_restart tests/test_experiment_restart.cpp)
                target_link_libraries(test_experiment_restart PRIVATE vibe_stage_core vibe_host_video)
                add_test(NAME test_experiment_restart COMMAND test_experiment_restart)
                set_tests_properties(test_experiment_restart PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 70)
            endif()
            add_executable(test_codec_experiments tests/test_codec_experiments.cpp)
            target_link_libraries(test_codec_experiments PRIVATE vibe_stage_core vibe_host_video)
            add_test(NAME test_codec_experiments COMMAND test_codec_experiments)
            set_tests_properties(test_codec_experiments PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 45)
            add_executable(test_verified_scroll tests/test_verified_scroll.cpp)
            target_link_libraries(test_verified_scroll PRIVATE vibe_host_video)
            add_test(NAME test_verified_scroll COMMAND test_verified_scroll 256)
            set_tests_properties(test_verified_scroll PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 60)
            add_executable(test_parallel_damage tests/test_parallel_damage.cpp)
            target_link_libraries(test_parallel_damage PRIVATE vibe_host_video)
            add_test(NAME test_parallel_damage COMMAND test_parallel_damage 4096)
            set_tests_properties(test_parallel_damage PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 45)
            add_executable(test_wgc_capture tests/test_wgc_capture.cpp)
            target_link_libraries(test_wgc_capture PRIVATE vibe_host_video)
            add_test(NAME test_wgc_capture COMMAND test_wgc_capture)
            set_tests_properties(test_wgc_capture PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 15)
            add_executable(test_d3d11_media tests/test_d3d11_media.cpp)
            target_link_libraries(test_d3d11_media PRIVATE vibe_stage_core vibe_host_video)
            add_test(NAME test_d3d11_media COMMAND test_d3d11_media)
            add_test(NAME test_d3d11_fused COMMAND test_d3d11_media --fused)
            add_test(NAME test_d3d11_qsv COMMAND test_d3d11_media --qsv)
            set_tests_properties(test_d3d11_qsv PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 30)
            set_tests_properties(test_d3d11_fused PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 30)
            set_tests_properties(test_d3d11_media PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 30)
            if(VIBE_SDL2_FOUND AND DEFINED EASYTIER_FFI_STATIC_LIB AND EXISTS "${EASYTIER_FFI_STATIC_LIB}")
                add_executable(test_live_stage_media tests/test_live_stage_media.cpp)
                target_link_libraries(test_live_stage_media PRIVATE vibe_stage_core vibe_host_video)
                add_test(NAME test_live_stage_media COMMAND test_live_stage_media)
                add_test(NAME test_display_negotiation COMMAND test_live_stage_media --display)
                add_test(NAME test_display_scale_session COMMAND test_live_stage_media --scale)
                add_test(NAME test_projected_session COMMAND test_live_stage_media --center)
                set_tests_properties(test_projected_session PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 30)
                set_tests_properties(test_live_stage_media PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 30)
            endif()
        endif()
    endif()
endif()

set(VIBEPOLLO_VSP_PRODUCT_SOURCES
    "${VIBEPOLLO_ROOT}/src/config_easytier.cpp"
    "${VIBEPOLLO_ROOT}/src/easytier/peer_pipe_config_ast.cpp"
    "${VIBEPOLLO_ROOT}/src/easytier/pipe_spec_compiler.cpp"
    "${VIBEPOLLO_ROOT}/src/easytier/easytier_runtime.cpp"
    "${VIBEPOLLO_ROOT}/src/vibe_abr/vibe_target_abr.cpp"
    "${VIBEPOLLO_ROOT}/src/vibe_quic/vibe_quic_runtime.cpp"
    "${VIBEPOLLO_ROOT}/src/vibe_quic/vsp_virtual_mic_backend.cpp"
    "${VIBEPOLLO_ROOT}/src/vsp_session_bridge.cpp"
    "${VIBEPOLLO_ROOT}/src/vsp_host_coordinator.cpp"
    "${VIBEPOLLO_ROOT}/src/vsp_local_ipc_server.cpp"
)

if(VIBE_BUILD_HOST_DAEMON AND DEFINED EASYTIER_FFI_STATIC_LIB AND EXISTS "${EASYTIER_FFI_STATIC_LIB}")
    add_executable(vv-host-daemon
        src/host_daemon_main.cpp
        src/host_win_service.cpp
        src/clipboard_platform.cpp
        src/host_cursor.cpp
        src/host_gamepad.cpp
        src/host_os_bridge.cpp
        ${VIBEPOLLO_VSP_PRODUCT_SOURCES}
    )
    if(WIN32)
        # Same MIT client used by Vibepollo. The bus driver is optional and is
        # never installed by the stage worker. Resolve only for Windows hosts.
        if(NOT TARGET ViGEmClient::ViGEmClient)
            FetchContent_Declare(vigemclient
                URL "https://codeload.github.com/LizardByte/Virtual-Gamepad-Emulation-Client/tar.gz/8d71f6740ffff4671cdadbca255ce528e3cd3fef"
                DOWNLOAD_NAME vigemclient.tar.gz
                URL_HASH SHA256=27907cba8c017de220b66e036ed04a39f5eacb9182846700047420aef2f5cd0e
                TLS_VERIFY TRUE
                DOWNLOAD_DIR "${vv_archive_dir}"
                DOWNLOAD_EXTRACT_TIMESTAMP TRUE)
            FetchContent_MakeAvailable(vigemclient)
            include(cmake/HostVigem.cmake)
            vv_enable_vigem_notifications("${vigemclient_SOURCE_DIR}")
        endif()
        target_link_libraries(vv-host-daemon PRIVATE ViGEmClient::ViGEmClient setupapi)
        target_sources(vv-host-daemon PRIVATE src/worker.rc)
        target_compile_definitions(vv-host-daemon PRIVATE VIBE_HOST_RESOURCE=1)
    endif()
    target_include_directories(vv-host-daemon PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/src"
        "${VIBEPOLLO_ROOT}"
    )
    target_link_libraries(vv-host-daemon PRIVATE vibe_host_video)
    vibe_enable_xcb(vv-host-daemon)
    target_compile_definitions(vv-host-daemon PRIVATE
        VIBE_WITH_EASYTIER_FFI=1
        VIBE_WITH_VSP_QUIC_FFI=1
        VIBE_VSP_COORDINATOR_STANDALONE_TEST=1
    )
    if(VIBE_X11_FOUND)
        target_compile_definitions(vv-host-daemon PRIVATE VIBE_HAS_X11=1)
        target_link_libraries(vv-host-daemon PRIVATE ${VIBE_X11_LIBS})
    endif()
    if(TARGET PkgConfig::PULSE_AUDIO)
        target_compile_definitions(vv-host-daemon PRIVATE VIBE_HAS_PULSE=1)
        target_link_libraries(vv-host-daemon PRIVATE PkgConfig::PULSE_AUDIO)
    endif()
    if(MSVC)
        target_compile_options(vv-host-daemon PRIVATE /W4 /utf-8)
    else()
        target_compile_options(vv-host-daemon PRIVATE -Wall -Wextra)
    endif()
    target_link_libraries(vv-host-daemon PRIVATE
        nlohmann_json::nlohmann_json
        "${EASYTIER_FFI_STATIC_LIB}"
        ${VIBE_FFI_PLATFORM_LIBS}
    )
    if(VIBE_STAGE_BUILD_TESTS)
        enable_testing()
        add_test(NAME test_vibe_host_daemon_selftest COMMAND vv-host-daemon --self-test)
        if(VIBE_X11_FOUND AND TARGET PkgConfig::XCB_CLIP)
            find_program(VIBE_XVFB_RUN xvfb-run)
            find_program(VIBE_XCLIP xclip)
            if(VIBE_XVFB_RUN AND VIBE_XCLIP)
                add_executable(test_host_x11 tests/test_host_x11.cpp
                    src/host_os_bridge.cpp src/host_gamepad.cpp src/clipboard_platform.cpp)
                target_include_directories(test_host_x11 PRIVATE "${VIBEPOLLO_ROOT}")
                target_compile_definitions(test_host_x11 PRIVATE VIBE_HAS_X11=1
                    VIBE_WITH_VSP_QUIC_FFI=1 VIBE_WITH_EASYTIER_FFI=1 VIBE_VSP_COORDINATOR_STANDALONE_TEST=1)
                vibe_enable_xcb(test_host_x11)
                target_link_libraries(test_host_x11 PRIVATE vibe_host_video nlohmann_json::nlohmann_json
                    ${VIBE_X11_LIBS} ${VIBE_FFI_PLATFORM_LIBS})
                # Isolate synthetic pointer, key and clipboard events from the user's own desktop.
                add_test(NAME test_host_x11 COMMAND ${CMAKE_COMMAND} -E env VIBE_TEST_X11=1
                    "${VIBE_XVFB_RUN}" -a -s "-screen 0 640x480x24 -nolisten tcp" $<TARGET_FILE:test_host_x11>)
                set_tests_properties(test_host_x11 PROPERTIES TIMEOUT 20)
            endif()
        endif()
    endif()
endif()

if(VIBE_BUILD_VIBEPOLLO_IPC_AND_E2E_TESTS AND DEFINED EASYTIER_FFI_STATIC_LIB AND EXISTS "${EASYTIER_FFI_STATIC_LIB}")
    enable_testing()

    add_executable(test_vsp_local_ipc_server
        "${VIBEPOLLO_ROOT}/tests/unit/test_vsp_local_ipc_server.cpp"
        ${VIBEPOLLO_VSP_PRODUCT_SOURCES}
    )
    target_include_directories(test_vsp_local_ipc_server PRIVATE "${VIBEPOLLO_ROOT}")
    target_compile_definitions(test_vsp_local_ipc_server PRIVATE
        VIBE_WITH_EASYTIER_FFI=1
        VIBE_WITH_VSP_QUIC_FFI=1
        VIBE_VSP_COORDINATOR_STANDALONE_TEST=1
    )
    if(MSVC)
        target_compile_options(test_vsp_local_ipc_server PRIVATE /utf-8)
    endif()
    target_link_libraries(test_vsp_local_ipc_server PRIVATE
        nlohmann_json::nlohmann_json
        "${EASYTIER_FFI_STATIC_LIB}"
        ${VIBE_FFI_PLATFORM_LIBS}
        $<$<BOOL:${WIN32}>:vibe_winlogon_broker_client>
        $<$<TARGET_EXISTS:PkgConfig::PULSE_AUDIO>:PkgConfig::PULSE_AUDIO>
    )
    if(TARGET PkgConfig::PULSE_AUDIO)
        target_compile_definitions(test_vsp_local_ipc_server PRIVATE VIBE_HAS_PULSE=1)
    endif()
    add_test(NAME test_vsp_local_ipc_server COMMAND test_vsp_local_ipc_server)

    add_executable(test_vibe_vsp1_e2e
        "${VIBEPOLLO_ROOT}/tests/unit/test_vibe_vsp1_e2e.cpp"
        ${VIBEPOLLO_VSP_PRODUCT_SOURCES}
    )
    target_include_directories(test_vibe_vsp1_e2e PRIVATE "${VIBEPOLLO_ROOT}")
    target_compile_definitions(test_vibe_vsp1_e2e PRIVATE
        VIBE_TEST_CURTAIN_POLICY_ONLY=1
        VIBE_WITH_EASYTIER_FFI=1
        VIBE_WITH_VSP_QUIC_FFI=1
        VIBE_VSP_COORDINATOR_STANDALONE_TEST=1
    )
    if(MSVC)
        target_compile_options(test_vibe_vsp1_e2e PRIVATE /utf-8)
    endif()
    target_link_libraries(test_vibe_vsp1_e2e PRIVATE
        nlohmann_json::nlohmann_json
        "${EASYTIER_FFI_STATIC_LIB}"
        ${VIBE_FFI_PLATFORM_LIBS}
        $<$<BOOL:${WIN32}>:vibe_winlogon_broker_client>
        $<$<TARGET_EXISTS:PkgConfig::PULSE_AUDIO>:PkgConfig::PULSE_AUDIO>
    )
    if(TARGET PkgConfig::PULSE_AUDIO)
        target_compile_definitions(test_vibe_vsp1_e2e PRIVATE VIBE_HAS_PULSE=1)
    endif()
    add_test(NAME test_vibe_vsp1_e2e COMMAND test_vibe_vsp1_e2e)
endif()

if(APPLE)
    include(cmake/AppleStage.cmake)
endif()
include(cmake/HostPlatform.cmake)
