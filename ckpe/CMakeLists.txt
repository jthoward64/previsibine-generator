# SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
# SPDX-License-Identifier: GPL-3.0-or-later

cmake_minimum_required(VERSION 3.25)

project(pvb-ckpe VERSION 0.1.0 LANGUAGES CXX)

set(CKPE_SOURCE "" CACHE PATH "Checkout of CKPE")
if(NOT IS_DIRECTORY "${CKPE_SOURCE}")
	message(FATAL_ERROR "CKPE_SOURCE is not a folder: '${CKPE_SOURCE}'")
endif()

set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreadedDLL")

add_library(pvb-ckpe SHARED
	src/active_plugin.cpp
	src/ask.cpp
	src/build.cpp
	src/cells.cpp
	src/dump.cpp
	src/game_files.cpp
	src/index.cpp
	src/inflate.cpp
	src/load_order.cpp
	src/main.cpp
	src/mapped_file.cpp
	src/past.cpp
	src/plugin_file.cpp
	src/progress.cpp
	src/settings.cpp
	src/share_geometry.cpp
	src/snapshot.cpp
	src/write_back.cpp
)
target_compile_features(pvb-ckpe PRIVATE cxx_std_23)
target_compile_options(pvb-ckpe PRIVATE /utf-8 /W4 /permissive- /EHsc -Wno-missing-designated-field-initializers)
# as CKPE builds its own
target_compile_definitions(pvb-ckpe PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX _CRT_SECURE_NO_WARNINGS)
target_include_directories(pvb-ckpe PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/../crates/previsibine-ffi/include")
target_include_directories(
	pvb-ckpe
	SYSTEM
	PRIVATE
		"${CKPE_SOURCE}/CKPE/Include"
		"${CKPE_SOURCE}/CKPE.Common/Include"
		"${CKPE_SOURCE}/CKPE.PluginAPI/Include"
		"${CKPE_SOURCE}/CKPE.Fallout4/Include"
)
target_link_libraries(pvb-ckpe PRIVATE gdi32 user32)

# CKPE ships no import libraries. The .def files name what is used of its DLLs
foreach(name CKPE CKPE.Common)
	set(def "${CMAKE_CURRENT_SOURCE_DIR}/cmake/${name}.def")
	set(lib "${CMAKE_CURRENT_BINARY_DIR}/${name}.lib")
	add_custom_command(
		OUTPUT "${lib}"
		COMMAND "${CMAKE_AR}" /nologo /machine:x64 "/def:${def}" "/out:${lib}"
		DEPENDS "${def}"
		VERBATIM
	)
	target_sources(pvb-ckpe PRIVATE "${lib}")
	target_link_libraries(pvb-ckpe PRIVATE "${lib}")
endforeach()
