# debug-mate-fw — ESP-IDF v6.1 project for the Seeed Studio XIAO Debug Mate.
#
# Build: tools/build.sh            (auto-source IDF v6.1, set-target only when needed)
# Host tests (no IDF): make -C tests/native test
cmake_minimum_required(VERSION 3.16)

set(EXTRA_COMPONENT_DIRS components)

include($ENV{IDF_PATH}/tools/cmake/project.cmake)
project(debug-mate-fw)
