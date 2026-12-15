# Merges all Iroha project static libraries into a single archive.
# Runs in script mode (-P); invoked by the iroha_lib_all custom target.
#
#   cmake -DINPUT_LIBS=<list-of-archives> -DOUTPUT_FILE=<out>
#         -DMERGE_MODE=<ar|lib> [-DMERGE_TOOL=<path-to-ar-or-lib.exe>]
#         [-DSTRIP_TOOL=<strip>] [-DCONFIG=<build-config>]
#         [-DDEFAULT_CONFIG=<single-config>]
#         -P merge-static-libs.cmake
#
# INPUT_LIBS is a CMake list of the intended static-library artifacts for
# the selected configuration (callers pass $<TARGET_FILE:...> paths).
# Filesystem globbing is deliberately not used: it picks up the previous
# merged output (self-ingestion -> duplicated "<name>__<member>" objects)
# and archives belonging to other build configurations.
#
# MERGE_MODE=ar  : GNU ar — objects are extracted and re-archived with
#                  unique member names (ar stores only basenames).
# MERGE_MODE=lib : MSVC lib.exe — concatenates archives directly.

cmake_minimum_required(VERSION 3.20)

if(NOT DEFINED OUTPUT_FILE OR NOT DEFINED MERGE_MODE OR NOT DEFINED INPUT_LIBS)
    message(FATAL_ERROR "OUTPUT_FILE, MERGE_MODE and INPUT_LIBS are required")
endif()
if(NOT DEFINED MERGE_TOOL)
    set(MERGE_TOOL ar)
endif()

# Normalize to forward slashes for matching and verify every input exists
# up-front so a missing artifact fails before any partial work is done.
set(libs "")
foreach(lib IN LISTS INPUT_LIBS)
    string(REPLACE "\\" "/" lib "${lib}")
    if(NOT EXISTS "${lib}")
        message(FATAL_ERROR "input archive not found: ${lib}")
    endif()
    list(APPEND libs "${lib}")
endforeach()

list(LENGTH libs nlibs)
if(nlibs EQUAL 0)
    message(FATAL_ERROR "INPUT_LIBS is empty")
endif()
get_filename_component(out_dir "${OUTPUT_FILE}" DIRECTORY)
file(MAKE_DIRECTORY "${out_dir}")
# Always merge into a fresh archive: `ar rcs`/`lib /OUT` on an existing
# file can retain members whose inputs have since disappeared.
file(REMOVE "${OUTPUT_FILE}")
message(STATUS "Merging ${nlibs} archives into ${OUTPUT_FILE}")

if(MERGE_MODE STREQUAL "lib")
    # MSVC: lib.exe /OUT merges archives in one step
    if(NOT EXISTS "${MERGE_TOOL}")
        message(FATAL_ERROR "merge tool not found: ${MERGE_TOOL}")
    endif()
    message(STATUS "Using merge tool: ${MERGE_TOOL}")
    execute_process(
        COMMAND "${MERGE_TOOL}" /NOLOGO /OUT:${OUTPUT_FILE} ${libs}
        RESULT_VARIABLE rc
    )
    if(NOT rc EQUAL 0)
        message(FATAL_ERROR "${MERGE_TOOL} failed with ${rc}")
    endif()
else()
    # GNU ar: unique member names are required because ar stores only
    # basenames and different modules can contain same-named objects.
    set(tmp "${OUTPUT_FILE}.merge-tmp")
    file(REMOVE_RECURSE "${tmp}")
    file(MAKE_DIRECTORY "${tmp}/objects")

    set(i 0)
    foreach(archive IN LISTS libs)
        math(EXPR i "${i} + 1")
        get_filename_component(aname "${archive}" NAME_WE)
        string(REGEX REPLACE "^lib" "" aname "${aname}")
        set(srcdir "${tmp}/src${i}")
        file(MAKE_DIRECTORY "${srcdir}")
        execute_process(
            COMMAND "${MERGE_TOOL}" x "${archive}"
            WORKING_DIRECTORY "${srcdir}"
            RESULT_VARIABLE rc
        )
        if(NOT rc EQUAL 0)
            message(FATAL_ERROR "ar x failed on ${archive} (rc=${rc})")
        endif()
        execute_process(COMMAND "${MERGE_TOOL}" t "${archive}"
            OUTPUT_VARIABLE listing OUTPUT_STRIP_TRAILING_WHITESPACE
            COMMAND_ERROR_IS_FATAL ANY)
        string(REPLACE "\n" ";" members "${listing}")
        set(unique_members "${members}")
        list(REMOVE_DUPLICATES unique_members)
        foreach(member IN LISTS unique_members)
            set("count_${member}" 0)
        endforeach()
        foreach(member IN LISTS members)
            math(EXPR "count_${member}" "${count_${member}} + 1")
        endforeach()
        foreach(member IN LISTS unique_members)
            # A c-archive can contain the same basename more than once.
            # Plain `ar x` leaves only one copy; recover each occurrence.
            foreach(n RANGE 1 ${count_${member}})
                if(count_${member} GREATER 1)
                    execute_process(COMMAND "${MERGE_TOOL}" xN "${n}" "${archive}" "${member}"
                        WORKING_DIRECTORY "${srcdir}" COMMAND_ERROR_IS_FATAL ANY)
                endif()
                file(RENAME "${srcdir}/${member}" "${tmp}/objects/${i}_${aname}__${n}__${member}")
            endforeach()
        endforeach()
        file(REMOVE_RECURSE "${srcdir}")
    endforeach()

    file(GLOB objects "${tmp}/objects/*")
    execute_process(
        COMMAND "${MERGE_TOOL}" rcs "${OUTPUT_FILE}" ${objects}
        RESULT_VARIABLE rc
    )
    file(REMOVE_RECURSE "${tmp}")
    if(NOT rc EQUAL 0)
        message(FATAL_ERROR "ar rcs failed (rc=${rc})")
    endif()
    # refresh the archive index (ranlib is a no-op if unavailable)
    execute_process(COMMAND ranlib "${OUTPUT_FILE}" RESULT_VARIABLE rc)

    # Strip debug info only from release configurations — a Debug archive
    # is ~10x larger mostly due to debug sections. --strip-debug removes
    # .debug_* sections while preserving the symbol table, so the merged
    # archive stays linkable for SDK consumers. RelWithDebInfo keeps its
    # -g lineinfo intentionally, so only pure release configs are stripped.
    if(NOT CONFIG)
        set(CONFIG "${DEFAULT_CONFIG}")
    endif()
    if(CONFIG MATCHES "^(Release|MinSizeRel)$" AND STRIP_TOOL)
        execute_process(
            COMMAND "${STRIP_TOOL}" --strip-debug "${OUTPUT_FILE}"
            RESULT_VARIABLE strip_rc
        )
        if(NOT strip_rc EQUAL 0)
            message(WARNING "strip failed (rc=${strip_rc}); archive left unstripped")
        else()
            message(STATUS "Stripped ${OUTPUT_FILE} (${CONFIG})")
        endif()
    endif()
endif()

message(STATUS "Merged archive written to ${OUTPUT_FILE}")
