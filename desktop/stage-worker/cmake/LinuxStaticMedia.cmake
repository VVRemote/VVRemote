# Use exact SDK archives for the codecs, and retain the system GPU driver ABI.
if(NOT DEFINED FFMPEG_ROOT)
    set(FFMPEG_ROOT "${CMAKE_BINARY_DIR}/ffmpeg-static")
    execute_process(COMMAND bash "${CMAKE_CURRENT_LIST_DIR}/../../../.github/ci/desktop_linux_ffmpeg.sh"
        "${CMAKE_BINARY_DIR}/media-downloads" "${FFMPEG_ROOT}" RESULT_VARIABLE ffmpeg_status)
    if(NOT ffmpeg_status EQUAL 0)
        message(FATAL_ERROR "Unable to prepare the verified Linux FFmpeg SDK")
    endif()
endif()
find_package(PkgConfig REQUIRED)
include(CheckLibraryExists)
find_library(VV_SYSTEM_VA NAMES va REQUIRED)
find_library(VV_SYSTEM_VA_DRM NAMES va-drm REQUIRED)
find_library(VV_SYSTEM_NUMA NAMES numa REQUIRED)
find_package(Threads REQUIRED)
check_library_exists("${VV_SYSTEM_VA}" vaMapBuffer2 "" VV_SYSTEM_VA_HAS_MAP_BUFFER2)
execute_process(
    COMMAND ${CMAKE_COMMAND} -E env "PKG_CONFIG_LIBDIR=${FFMPEG_ROOT}/lib/pkgconfig"
        "PKG_CONFIG_PATH=" "${PKG_CONFIG_EXECUTABLE}" --static --libs-only-l
        libavcodec libswscale libswresample libavutil
    OUTPUT_VARIABLE media_flags OUTPUT_STRIP_TRAILING_WHITESPACE
    RESULT_VARIABLE pkg_status)
if(NOT pkg_status EQUAL 0)
    message(FATAL_ERROR "Missing static FFmpeg link metadata in ${FFMPEG_ROOT}")
endif()
separate_arguments(media_flags UNIX_COMMAND "${media_flags}")
set(archives "")
foreach(name avcodec avutil swscale swresample dav1d opus SvtAv1Enc x264 x265)
    set(archive "${FFMPEG_ROOT}/lib/lib${name}.a")
    if(NOT EXISTS "${archive}" OR NOT "-l${name}" IN_LIST media_flags)
        message(FATAL_ERROR "Missing static media component ${name}")
    endif()
    list(APPEND archives "${archive}")
endforeach()
set(VV_VA_COMPAT_LIB "")
if(NOT VV_SYSTEM_VA_HAS_MAP_BUFFER2)
    set(vv_va_compat_src "${CMAKE_CURRENT_BINARY_DIR}/vv_va_map_buffer2_compat.cpp")
    file(WRITE "${vv_va_compat_src}" [=[
#include <cstdint>
#include <va/va.h>
extern "C" VAStatus vaMapBuffer2(VADisplay dpy, VABufferID buf_id, void **pbuf, uint32_t /*flags*/) {
    return vaMapBuffer(dpy, buf_id, pbuf);
}
]=])
    add_library(vv_va_compat STATIC "${vv_va_compat_src}")
    target_include_directories(vv_va_compat SYSTEM PRIVATE "${FFMPEG_ROOT}/include")
    set(VV_VA_COMPAT_LIB vv_va_compat)
endif()
add_library(vv_linux_media INTERFACE)
target_include_directories(vv_linux_media SYSTEM INTERFACE "${FFMPEG_ROOT}/include")
target_link_libraries(vv_linux_media INTERFACE
    "-Wl,--start-group" ${archives} "-Wl,--end-group"
    ${VV_VA_COMPAT_LIB} ${VV_SYSTEM_VA_DRM} ${VV_SYSTEM_VA} ${VV_SYSTEM_NUMA} Threads::Threads ${CMAKE_DL_LIBS} m atomic rt)
set(VIBE_FFMPEG_LIBS vv_linux_media)
set(VIBE_FFMPEG_INCLUDE_DIRS "${FFMPEG_ROOT}/include")
set(VIBE_FFMPEG_FOUND TRUE)
