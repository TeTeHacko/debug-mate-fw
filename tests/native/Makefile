# Host-side unit tests (no ESP-IDF) for the pure logic in components/dm_core.
#
#   make -C tests/native test    # build + run all tests
#   make -C tests/native clean
#
# test_current compares the port against hashes of the stock firmware's outputs (golden_current.h).
# `make golden` regenerates them from the stock Tool.cpp in stock_oracle/ (private tree only: the
# stock code has no license and is not part of the public tree).
# -ffp-contract=off: no FMA contraction — the port and the oracle must compute identically
# as on the ESP32-S3 (soft-float double, no FMA).

CC       ?= gcc
CXX      ?= g++
CLANG_TIDY ?= clang-tidy
FPFLAGS  := -ffp-contract=off -fno-fast-math
CFLAGS   ?= -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -Wconversion -Wno-sign-conversion
CXXFLAGS ?= -std=c++17 -O2 -Wall -Wextra -Werror
CFLAGS   += $(FPFLAGS)
CXXFLAGS += $(FPFLAGS)

CORE     := ../../components/dm_core
BUILD    := build
INC      := -I$(CORE)/include

CORE_SRCS := $(wildcard $(CORE)/src/*.c)
CORE_OBJS := $(patsubst $(CORE)/src/%.c,$(BUILD)/core_%.o,$(CORE_SRCS))

TESTS := $(BUILD)/test_current $(BUILD)/test_ui $(BUILD)/test_power $(BUILD)/test_bridge $(BUILD)/test_remote $(BUILD)/test_settings $(BUILD)/test_sampler $(BUILD)/test_stream $(BUILD)/test_chart $(BUILD)/test_uartlog $(BUILD)/test_target $(BUILD)/test_nrfpins $(BUILD)/test_i2c $(BUILD)/test_io $(BUILD)/test_i2csniff $(BUILD)/test_i2cemu $(BUILD)/test_i2ccensus $(BUILD)/test_la $(BUILD)/test_i2cwatch $(BUILD)/test_uartrx $(BUILD)/test_ota $(BUILD)/test_coredump $(BUILD)/test_display $(BUILD)/test_dispenc $(BUILD)/test_games $(BUILD)/test_cmsis_dap $(BUILD)/test_usbwatch $(BUILD)/test_pcbar $(BUILD)/test_client $(BUILD)/test_rxsense $(BUILD)/test_dark $(BUILD)/test_saver $(BUILD)/test_steps $(BUILD)/test_health $(BUILD)/test_bootarea $(BUILD)/test_vectors

.PHONY: all test clean
all: $(TESTS)

test: $(TESTS)
	@set -e; for t in $(TESTS); do echo "── $$t"; ./$$t; done

$(BUILD):
	mkdir -p $@

$(BUILD)/core_%.o: $(CORE)/src/%.c $(wildcard $(CORE)/include/*.h) | $(BUILD)
	$(CC) $(CFLAGS) $(INC) -c $< -o $@

ORACLE := stock_oracle
# Stock Tool.cpp: third-party code, compiled verbatim — without -Werror and with its own warnings suppressed.
$(BUILD)/stock_Tool.o: $(ORACLE)/stock/Tool.cpp $(ORACLE)/stock/Tool.h $(wildcard $(ORACLE)/shim/*.h) | $(BUILD)
	$(CXX) -std=c++17 -O2 $(FPFLAGS) -w -I$(ORACLE)/shim -I$(ORACLE)/stock -c $< -o $@

$(BUILD)/gen_golden: $(ORACLE)/gen_golden.cpp current_vectors.h $(CORE_OBJS) $(BUILD)/stock_Tool.o | $(BUILD)
	$(CXX) $(CXXFLAGS) $(INC) -I. -I$(ORACLE)/shim -I$(ORACLE)/stock $< $(CORE_OBJS) $(BUILD)/stock_Tool.o -o $@

.PHONY: golden
golden: $(BUILD)/gen_golden
	$(BUILD)/gen_golden > golden_current.h.new && mv golden_current.h.new golden_current.h

$(BUILD)/test_%: test_%.cpp check.h $(CORE_OBJS) | $(BUILD)
	$(CXX) $(CXXFLAGS) $(INC) $< $(CORE_OBJS) -lm -o $@

# test_games: the console's games.c (C) and its display-protocol sender
$(BUILD)/games.o: ../../tools/xiao-console/games.c ../../tools/xiao-console/games.h ../../tools/xiao-console/dispenc.h | $(BUILD)
	$(CC) $(CFLAGS) -I../../tools/xiao-console -c $< -o $@

$(BUILD)/test_games: test_games.cpp check.h ../../tools/xiao-console/games.h $(BUILD)/games.o $(CORE_OBJS) | $(BUILD)
	$(CXX) $(CXXFLAGS) $(INC) -I../../tools/xiao-console $< $(BUILD)/games.o $(CORE_OBJS) -lm -o $@

# test_display: zlib stands in for the ROM's inflate (DEFLATE-encoded pixels)
$(BUILD)/test_display: test_display.cpp check.h $(CORE_OBJS) | $(BUILD)
	$(CXX) $(CXXFLAGS) $(INC) $< $(CORE_OBJS) -lm -lz -o $@

# test_vectors / gen_vectors: the shared protocol vectors (../vectors/proto); zlib deflates / inflates the
# display's DEFLATE pixels. `make vectors` rewrites the committed files from the C reference.
$(BUILD)/test_vectors: test_vectors.cpp check.h minijson.h vectors_ref.h $(CORE_OBJS) | $(BUILD)
	$(CXX) $(CXXFLAGS) $(INC) $< $(CORE_OBJS) -lm -lz -o $@

$(BUILD)/gen_vectors: gen_vectors.cpp vectors_ref.h $(CORE_OBJS) | $(BUILD)
	$(CXX) $(CXXFLAGS) $(INC) $< $(CORE_OBJS) -lm -lz -o $@

.PHONY: vectors
vectors: $(BUILD)/gen_vectors
	$(BUILD)/gen_vectors ../vectors/proto

# test_cmsis_dap: the vendored ARM CMSIS-DAP core against mocked pins (cmsis_dap_host/DAP_config.h).
# ARM code: compiled without -Werror. -D__CC_ARM picks DAP.h's plain C PIN_DELAY_SLOW loop; -O0 keeps
# that empty loop, so a delay of 0 (2^32 iterations) would really hang and trip the test's alarm.
DAP       := ../../components/cmsis_dap
DAP_INC   := -Icmsis_dap_host -I$(DAP)/vendor/Include -I$(DAP)/port
DAP_SRCS  := DAP.c SW_DP.c DAP_vendor.c
DAP_OBJS  := $(patsubst %.c,$(BUILD)/dap_%.o,$(DAP_SRCS))

$(BUILD)/dap_%.o: $(DAP)/vendor/Source/%.c $(DAP)/vendor/Include/DAP.h cmsis_dap_host/DAP_config.h | $(BUILD)
	$(CC) -std=c11 -O0 -w -D__CC_ARM $(DAP_INC) -c $< -o $@

$(BUILD)/test_cmsis_dap: test_cmsis_dap.cpp check.h cmsis_dap_host/DAP_config.h $(DAP_OBJS) | $(BUILD)
	$(CXX) $(CXXFLAGS) -D__CC_ARM $(DAP_INC) $< $(DAP_OBJS) -o $@

$(BUILD)/test_current: test_current.cpp check.h current_vectors.h golden_current.h $(CORE_OBJS) | $(BUILD)
	$(CXX) $(CXXFLAGS) $(INC) $< $(CORE_OBJS) -lm -o $@

# Keep this check on native tests. In the firmware and dm_core, it also flags
# arithmetic whose operands are bounded by target widths or by preceding checks.
WIDENING_CHECK := bugprone-implicit-widening-of-multiplication-result
TIDY_FLAGS := --config='{}' --checks='-*,${WIDENING_CHECK}' --warnings-as-errors='${WIDENING_CHECK}' --header-filter='^$(CURDIR)/[^/]+\.h$$'

.PHONY: lint-multiplication
lint-multiplication:
	$(CLANG_TIDY) $(TIDY_FLAGS) $(filter-out test_cmsis_dap.cpp,$(wildcard *.cpp)) -- -std=c++17 $(INC)
	$(CLANG_TIDY) $(TIDY_FLAGS) test_cmsis_dap.cpp -- -std=c++17 $(INC) -D__CC_ARM $(DAP_INC)

clean:
	rm -rf $(BUILD)
