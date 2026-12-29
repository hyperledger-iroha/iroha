# Generates call_engine_contract.h containing the CallEngineDemo
# creation bytecode as a C string literal.
#
# Two modes:
#   -DBIN_DIR=<dir>   : pick the newest *.bin produced by solc in <dir>
#   -DFALLBACK=<file> : use a pre-generated hex file checked into the repo
#   -DOUT=<file>      : output header path (required)

if(NOT DEFINED OUT)
    message(FATAL_ERROR "bytecode_to_header.cmake: -DOUT is required")
endif()

set(hex "")
if(DEFINED BIN_DIR)
    file(GLOB bins "${BIN_DIR}/*.bin")
    if(NOT bins)
        message(FATAL_ERROR "bytecode_to_header.cmake: no .bin files in ${BIN_DIR}")
    endif()
    list(SORT bins)
    list(GET bins -1 bin_file)
    file(READ "${bin_file}" hex)
    string(STRIP "${hex}" hex)
    # solc may prefix the .bin with a "Binary:" line - keep hex chars only
    string(REGEX REPLACE "[^0-9a-fA-F]" "" hex "${hex}")
elseif(DEFINED FALLBACK)
    file(READ "${FALLBACK}" hex)
    string(STRIP "${hex}" hex)
    string(REGEX REPLACE "[^0-9a-fA-F]" "" hex "${hex}")
else()
    message(FATAL_ERROR "bytecode_to_header.cmake: pass -DBIN_DIR or -DFALLBACK")
endif()

if(NOT hex)
    message(FATAL_ERROR "bytecode_to_header.cmake: empty bytecode")
endif()

file(WRITE "${OUT}"
"#pragma once\n"
"// Generated from CallEngineDemo.sol - do not edit.\n"
"static const char kCallEngineContractCode[] =\n"
"    \"${hex}\";\n")
