# SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
# SPDX-License-Identifier: GPL-3.0-or-later

# Makes the import library OUT of DLL from its export table.

execute_process(
	COMMAND "${READOBJ}" --coff-exports "${DLL}"
	OUTPUT_VARIABLE exports
	COMMAND_ERROR_IS_FATAL ANY
)
string(REGEX MATCHALL "Name: [^\n]+" names "${exports}")
if(NOT names)
	message(FATAL_ERROR "no exports in ${DLL}")
endif()
list(TRANSFORM names REPLACE "^Name: " "    ")
list(JOIN names "\n" names)
cmake_path(GET DLL FILENAME file)
file(WRITE "${OUT}.def" "LIBRARY \"${file}\"\nEXPORTS\n${names}\n")
execute_process(
	COMMAND "${LIB}" /nologo /machine:x64 "/def:${OUT}.def" "/out:${OUT}"
	COMMAND_ERROR_IS_FATAL ANY
)
