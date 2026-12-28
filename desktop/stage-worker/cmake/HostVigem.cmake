# The notification adapter accesses two private fields of our pinned static
# client. Do not enable it for imported targets or mismatched source overrides.
function(vv_enable_vigem_notifications source)
    if(NOT TARGET ViGEmClient)
        return()
    endif()
    get_target_property(imported ViGEmClient IMPORTED)
    get_target_property(origin ViGEmClient SOURCE_DIR)
    get_target_property(kind ViGEmClient TYPE)
    if(imported OR NOT origin STREQUAL source OR NOT kind STREQUAL "STATIC_LIBRARY")
        return()
    endif()
    set(files CMakeLists.txt src/Internal.h src/ViGEmClient.cpp
        include/ViGEm/km/BusShared.h include/ViGEm/Common.h include/ViGEm/Client.h)
    set(hashes
        488d86154cd7cf7a05600bd105f1bed202a7943084a7bcb58e56af76f4f02761
        e3e2b31643072138ef1f2bf79c93bb1b887d800702c2d4a98f7233b2be9f6873
        e3df9788823fc9b99c5cb7badbedf03c4c368e1e49f64f32431f8c0dfeb3d5f8
        7e21cef8a670c61dd26568d7e5506accfd5893ffae1062c5a0d134613aaf751f
        766527c639a93f5fc0acfd1c873599f9e4a482e89c809a2192fa4d5c372f37bf
        c2ac455f4c468b59b6772aa2960a454a2aa40312ad4351e5369cddef2217ba2f)
    foreach(path expected IN ZIP_LISTS files hashes)
        if(NOT EXISTS "${source}/${path}")
            return()
        endif()
        file(SHA256 "${source}/${path}" actual)
        if(NOT actual STREQUAL expected)
            message(STATUS "ViGEm notifications disabled for an unrecognized client")
            return()
        endif()
    endforeach()
    foreach(target vv-host-daemon test_host_gamepad)
        if(TARGET ${target})
            target_include_directories(${target} BEFORE PRIVATE "${source}" "${source}/include")
            target_compile_definitions(${target} PRIVATE VV_VIGEM_PINNED=1)
        endif()
    endforeach()
endfunction()
