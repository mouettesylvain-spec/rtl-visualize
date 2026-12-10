# rtlv-slang: slang-compatible AST dumper for rtl-visualize (ADR-0010).
# Links the prebuilt slang static library; nothing under the slang tree is modified.
cmake_minimum_required(VERSION 3.20)
project(rtlv-slang LANGUAGES CXX)

set(RTLV_SLANG_BUILD "" CACHE PATH "slang build directory (contains lib/ or lib64/libsvlang.a)")
# slang's build tree uses GNUInstallDirs: `lib`, or `lib64` on RHEL/Fedora/openSUSE.
# Looked up again at each configure (RTLV_SLANG_BUILD may change).
unset(SVLANG_LIB CACHE)
unset(FMT_LIB CACHE)
find_library(SVLANG_LIB NAMES libsvlang.a svlang PATHS "${RTLV_SLANG_BUILD}"
  PATH_SUFFIXES lib lib64 NO_DEFAULT_PATH)
find_library(FMT_LIB NAMES libfmt.a fmt PATHS "${RTLV_SLANG_BUILD}"
  PATH_SUFFIXES lib lib64 NO_DEFAULT_PATH)
if(NOT SVLANG_LIB OR NOT FMT_LIB)
  message(FATAL_ERROR "no libsvlang.a/libfmt.a in lib or lib64 of RTLV_SLANG_BUILD='${RTLV_SLANG_BUILD}'")
endif()
if(APPLE OR WIN32)
  message(FATAL_ERROR "rtlv-slang is only supported with an ELF toolchain (GNU objcopy)")
endif()

# Facts about the slang build come from its cache, so headers and ABI defines match.
load_cache("${RTLV_SLANG_BUILD}" READ_WITH_PREFIX SL_
  CMAKE_HOME_DIRECTORY CMAKE_BUILD_TYPE SLANG_USE_THREADS)
set(SLANG_SRC "${SL_CMAKE_HOME_DIRECTORY}")
if(NOT EXISTS "${SLANG_SRC}/include/slang/ast/ASTSerializer.h")
  message(FATAL_ERROR "slang sources not found at '${SLANG_SRC}'")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE "${SL_CMAKE_BUILD_TYPE}" CACHE STRING "" FORCE)
endif()

# Wide-literal elision (ADR-0010): take a copy of slang's ASTSerializer object and
# redirect its one call to ConstantValue::toString to our function. Only the
# serializer is affected; elaboration and diagnostics keep the original.
set(CV_TOSTRING "_ZNK5slang13ConstantValue8toStringB5cxx11Ejbb")
set(SERIALIZER_ORIG "${CMAKE_CURRENT_BINARY_DIR}/ASTSerializer.orig.o")
set(SERIALIZER_OBJ "${CMAKE_CURRENT_BINARY_DIR}/ASTSerializer.rtlv.o")
add_custom_command(
  OUTPUT "${SERIALIZER_OBJ}"
  COMMAND "${CMAKE_COMMAND}"
    -DAR=${CMAKE_AR} -DNM=${CMAKE_NM} -DOBJCOPY=${CMAKE_OBJCOPY}
    -DLIB=${SVLANG_LIB} -DSYM=${CV_TOSTRING}
    -DORIG=${SERIALIZER_ORIG} -DOUT=${SERIALIZER_OBJ}
    -P "${CMAKE_CURRENT_SOURCE_DIR}/redirect.cmake"
  DEPENDS "${SVLANG_LIB}" "${CMAKE_CURRENT_SOURCE_DIR}/redirect.cmake"
  VERBATIM)

add_executable(rtlv-slang src/main.cpp src/elide.cpp "${SERIALIZER_OBJ}")
target_compile_definitions(rtlv-slang PRIVATE SLANG_STATIC_DEFINE)
if(SL_SLANG_USE_THREADS)
  target_compile_definitions(rtlv-slang PRIVATE SLANG_USE_THREADS)
endif()
target_compile_options(rtlv-slang PRIVATE -Wall -Wextra)
target_include_directories(rtlv-slang SYSTEM PRIVATE
  "${SLANG_SRC}/include"
  "${RTLV_SLANG_BUILD}/source"
  "${SLANG_SRC}/external"
  "${RTLV_SLANG_BUILD}/_deps/fmt-src/include"
  "${RTLV_SLANG_BUILD}/_deps/boost_regex-src/include")
find_package(Threads REQUIRED)
# The redirected object precedes the archive, so the archive's own copy is never pulled in.
target_link_libraries(rtlv-slang PRIVATE
  "${SVLANG_LIB}"
  "${FMT_LIB}"
  Threads::Threads ${CMAKE_DL_LIBS})
