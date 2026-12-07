# display-sender: a test sender of the Mate display protocol (docs/DISPLAY.md) for a XIAO ESP32-S3.
cmake_minimum_required(VERSION 3.22)
set(COMPONENTS main)
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
project(display-sender)
