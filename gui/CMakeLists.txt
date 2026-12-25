cmake_minimum_required(VERSION 3.21)
project(angrysearch LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_AUTOMOC ON)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE Release)
endif()

find_package(Qt6 6.4 REQUIRED COMPONENTS Widgets Network)
find_package(Qt6 6.4 QUIET COMPONENTS Test)
find_program(CARGO cargo REQUIRED)

# The window looks for angrysearch-update next to itself.
get_filename_component(WORKSPACE "${CMAKE_CURRENT_SOURCE_DIR}/.." ABSOLUTE)
set(OUT "${WORKSPACE}/target/release")
if(NOT CMAKE_RUNTIME_OUTPUT_DIRECTORY)
  set(CMAKE_RUNTIME_OUTPUT_DIRECTORY "${OUT}")
endif()

add_custom_target(engine
  COMMAND "${CARGO}" build --release --locked -p angrysearch-ffi -p angrysearch-update
  WORKING_DIRECTORY "${WORKSPACE}"
  BYPRODUCTS "${OUT}/libangrysearch_ffi.a"
  USES_TERMINAL)

add_library(window STATIC window.cpp window.h results.cpp results.h settings.cpp settings.h icons.cpp icons.h look.cpp look.h single.cpp single.h angry.h)
target_compile_options(window PRIVATE -Wall -Wextra)
target_link_libraries(window PUBLIC Qt6::Widgets Qt6::Network "${OUT}/libangrysearch_ffi.a" pthread dl m)
add_dependencies(window engine)
# Only for coming forward on X11.
find_library(XCB xcb)
find_path(XCB_INCLUDE xcb/xcb.h)
if(XCB AND XCB_INCLUDE AND QT_FEATURE_xcb)
  target_compile_definitions(window PRIVATE ANGRY_XCB)
  target_include_directories(window PRIVATE "${XCB_INCLUDE}")
  target_link_libraries(window PRIVATE "${XCB}")
endif()
message(STATUS "Coming forward on X11: ${XCB} ${QT_FEATURE_xcb}")

add_executable(angrysearch main.cpp)
target_link_libraries(angrysearch PRIVATE window)
# The version is kept in one place, the workspace's Cargo.toml.
file(STRINGS "${WORKSPACE}/Cargo.toml" VERSION_LINE REGEX "^version = " LIMIT_COUNT 1)
string(REGEX REPLACE "^version = \"(.*)\"$" "\\1" ANGRY_VERSION "${VERSION_LINE}")
target_compile_definitions(angrysearch PRIVATE ANGRY_VERSION="${ANGRY_VERSION}")

if(Qt6Test_FOUND)
  enable_testing()
  add_test(NAME version COMMAND angrysearch --version)
  set_tests_properties(version PROPERTIES
    ENVIRONMENT "QT_QPA_PLATFORM=offscreen" PASS_REGULAR_EXPRESSION "^angrysearch [0-9]" TIMEOUT 10)
  add_executable(angrysearch-gui-test test.cpp)
  target_link_libraries(angrysearch-gui-test PRIVATE window Qt6::Test)
  # One of the tests starts it.
  add_dependencies(angrysearch-gui-test angrysearch)
  add_test(NAME window COMMAND angrysearch-gui-test)
  # No window appears on the desktop.
  set_tests_properties(window PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen")
endif()
