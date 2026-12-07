# One-off READ-ONLY dump of I²C EEPROM 0x50. Runs purely from RAM (esptool load-ram),
# never touching flash. Usage: tools/eeprom_dump/dump.sh (see README.md).
cmake_minimum_required(VERSION 3.16)
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
idf_build_set_property(MINIMAL_BUILD ON)
project(eeprom_dump)
