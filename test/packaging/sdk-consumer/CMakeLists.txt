cmake_minimum_required(VERSION 3.20)
project(iroha_deb_consumer LANGUAGES CXX)

find_package(Protobuf CONFIG REQUIRED)
find_package(ed25519 CONFIG REQUIRED)

add_executable(consumer main.cpp)
target_compile_features(consumer PRIVATE cxx_std_23)
foreach(dir iroha-lib shared_model libs irohad gen/schema)
  target_include_directories(consumer PRIVATE "${SDK_PREFIX}/include/${dir}")
endforeach()
target_link_libraries(consumer PRIVATE "${SDK_PREFIX}/lib/libiroha_all.a"
  protobuf::libprotobuf iroha::ed25519)
if(SDK_VARIANT STREQUAL "burrow")
  # Require the real Go entry point and resolve its callbacks from the SDK.
  target_link_options(consumer PRIVATE "LINKER:--require-defined,VmCall")
endif()
