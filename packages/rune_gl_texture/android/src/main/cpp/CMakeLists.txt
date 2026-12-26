cmake_minimum_required(VERSION 3.18.1)
project(rune_gl_texture_android LANGUAGES CXX)

add_library(rune_gl_texture_android SHARED
    rune_gl_texture_android.cpp
    spectrum_underlay_android.cpp
)

target_compile_features(rune_gl_texture_android PRIVATE cxx_std_17)
target_compile_options(rune_gl_texture_android PRIVATE
    -Wall
    -Wextra
    -Werror
    -Wno-unused-parameter
)

find_library(ANDROID_LIB android REQUIRED)
find_library(EGL_LIB EGL REQUIRED)
find_library(GLESV3_LIB GLESv3 REQUIRED)
find_library(LOG_LIB log REQUIRED)

target_link_libraries(rune_gl_texture_android
    ${ANDROID_LIB}
    ${EGL_LIB}
    ${GLESV3_LIB}
    ${LOG_LIB}
    dl
)
