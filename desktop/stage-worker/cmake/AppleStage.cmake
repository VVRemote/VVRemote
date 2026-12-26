if(NOT VIBE_SDL2_FOUND OR NOT VIBE_FFMPEG_FOUND)
    message(FATAL_ERROR "VV Remote on macOS needs SDL2 and FFmpeg with VideoToolbox and Opus")
endif()

target_sources(vibe_host_video PRIVATE src/host_apple_capture.mm src/host_apple_encoder.mm src/host_audio_macos.mm)
target_link_libraries(vibe_host_video PUBLIC
    "-framework Foundation" "-framework CoreGraphics" "-framework CoreAudio"
    "-framework AudioToolbox" "-framework CoreMedia" "-framework CoreVideo"
    "-framework ScreenCaptureKit" "-framework VideoToolbox")

# The v1.91.8 completion callback retains the Metal context, but the lock
# dereferences ImGui's already-freed backend after a renderer switch.
set(metal_backend_file "${dear_imgui_SOURCE_DIR}/backends/imgui_impl_metal.mm")
set(vt_shader "${CMAKE_CURRENT_SOURCE_DIR}/vendor/moonlight-qt/shaders/vt_renderer.metal")
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${metal_backend_file}" "${vt_shader}")
file(READ "${metal_backend_file}" metal_backend)
string(REPLACE "@synchronized(bd->SharedMetalContext.bufferCache)" "@synchronized(sharedMetalContext.bufferCache)"
    metal_backend "${metal_backend}")
file(CONFIGURE OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/imgui_impl_metal.mm" CONTENT "@metal_backend@" @ONLY)
target_sources(vibe_dear_imgui PRIVATE "${CMAKE_CURRENT_BINARY_DIR}/imgui_impl_metal.mm")
target_link_libraries(vibe_dear_imgui PUBLIC "-framework Metal" "-framework QuartzCore" "-framework AppKit")

file(READ "${vt_shader}" vt_source)
file(CONFIGURE OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/stage_metal_library.inc" CONTENT [=[R"shader(@vt_source@)shader"]=] @ONLY)
target_include_directories(vibe_stage_core PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
target_sources(vibe_stage_core PRIVATE src/stage_metal_presenter.mm src/clipboard_macos.mm)
target_link_libraries(vibe_stage_core PUBLIC "-framework Metal" "-framework QuartzCore" "-framework CoreVideo" "-framework CoreGraphics" "-framework CoreText"
    "-framework VideoToolbox" "-framework CoreMedia" "-framework AppKit")
if(TARGET vv-host-daemon)
    target_sources(vv-host-daemon PRIVATE src/host_input_macos.cpp src/host_cursor_macos.mm
        src/clipboard_macos.mm src/host_apple_events.mm)
    target_link_libraries(vv-host-daemon PRIVATE "-framework AppKit" "-framework ApplicationServices")
endif()
foreach(helper IN ITEMS vv-stage-worker vv-host-daemon)
    if(TARGET ${helper})
        set(plist "${CMAKE_CURRENT_SOURCE_DIR}/../src-tauri/Info.plist")
        set_property(TARGET ${helper} APPEND PROPERTY LINK_DEPENDS "${plist}")
        target_link_options(${helper} PRIVATE "LINKER:-sectcreate,__TEXT,__info_plist,${plist}")
    endif()
endforeach()
if(VIBE_STAGE_BUILD_TESTS)
    target_link_libraries(test_host_audio_macos PRIVATE "-framework CoreMedia" "-framework CoreFoundation")
    add_executable(test_stage_metal_decode tests/test_stage_metal_decode.mm)
    target_link_libraries(test_stage_metal_decode PRIVATE vibe_stage_core)
    add_test(NAME test_stage_metal_decode COMMAND test_stage_metal_decode)
    add_executable(test_host_apple tests/test_host_apple.cpp)
    target_link_libraries(test_host_apple PRIVATE vibe_host_video)
    add_test(NAME test_host_apple COMMAND test_host_apple)
    set_tests_properties(test_host_apple PROPERTIES SKIP_RETURN_CODE 77 TIMEOUT 45)
endif()
