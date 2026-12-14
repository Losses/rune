cmake_minimum_required(VERSION 3.14)

set(PROJECT_NAME "rune_gl_texture")
project(${PROJECT_NAME} LANGUAGES CXX)

set(PLUGIN_NAME "${PROJECT_NAME}_plugin")

add_library(${PLUGIN_NAME} SHARED
  "angle_loader.cc"
  "rune_gl_texture_windows.cc"
  "rune_gl_texture_plugin.cc"
)

apply_standard_settings(${PLUGIN_NAME})

set_target_properties(${PLUGIN_NAME} PROPERTIES
  CXX_VISIBILITY_PRESET hidden
)

target_compile_definitions(${PLUGIN_NAME} PRIVATE
  FLUTTER_PLUGIN_IMPL
  NOMINMAX
  WIN32_LEAN_AND_MEAN
)

target_include_directories(${PLUGIN_NAME} INTERFACE
  "${CMAKE_CURRENT_SOURCE_DIR}/include"
)

target_link_libraries(${PLUGIN_NAME} PRIVATE
  flutter
  flutter_wrapper_plugin
  d3d11
  dxgi
)

set(_rune_angle_dll_dir "")
if(DEFINED RUNE_ANGLE_DLL_DIR AND NOT "${RUNE_ANGLE_DLL_DIR}" STREQUAL "")
  set(_rune_angle_dll_dir "${RUNE_ANGLE_DLL_DIR}")
elseif(DEFINED ENV{RUNE_ANGLE_DLL_DIR} AND NOT "$ENV{RUNE_ANGLE_DLL_DIR}" STREQUAL "")
  set(_rune_angle_dll_dir "$ENV{RUNE_ANGLE_DLL_DIR}")
elseif(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/angle")
  set(_rune_angle_dll_dir "${CMAKE_CURRENT_SOURCE_DIR}/angle")
endif()

if(NOT "${_rune_angle_dll_dir}" STREQUAL "")
  file(TO_CMAKE_PATH "${_rune_angle_dll_dir}" _rune_angle_dll_dir)
endif()

set(_rune_gl_bundled_libs)
if(NOT "${_rune_angle_dll_dir}" STREQUAL "")
  foreach(_angle_file "libEGL.dll" "libGLESv2.dll" "ANGLE-LICENSE.txt")
    if(EXISTS "${_rune_angle_dll_dir}/${_angle_file}")
      list(APPEND _rune_gl_bundled_libs "${_rune_angle_dll_dir}/${_angle_file}")
    endif()
  endforeach()
endif()

set(rune_gl_texture_bundled_libraries
  ${_rune_gl_bundled_libs}
  PARENT_SCOPE
)
