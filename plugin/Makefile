# Builds the in-game indicator telemetry plugin.
#
# The game loads every *.so in <install>/bin/linux_x64/plugins (*.dll in
# bin/win_x64/plugins). The directory does not exist in a fresh install, so
# `make install` creates it.
#
# Which one you need depends on how the game runs, not on your OS: under
# Proton the game is the Windows depot, so a Linux machine running it through
# Proton needs the .dll in win_x64, not the .so. `make both` covers either.

SDK ?= vendor/scs_sdk
BUILD ?= build
NAME := ets_to_moza_telemetry

CXXFLAGS += -std=c++14 -O2 -fPIC -Wall -Wextra -fvisibility=hidden
CXXFLAGS += -Iinclude -I$(SDK) -I$(SDK)/common
LDFLAGS += -shared

SOURCES := src/plugin.cpp
TARGET := $(BUILD)/$(NAME).so
WIN_TARGET := $(BUILD)/$(NAME).dll

# Cross-compiler for the Windows build.
WIN_CXX ?= x86_64-w64-mingw32-g++
# Statically linked so the DLL has no runtime dependencies to find inside the
# Wine prefix, where a missing libstdc++ would simply fail to load.
WIN_FLAGS := -std=c++14 -O2 -Wall -Wextra -static-libgcc -static-libstdc++ \
             -static -Iinclude -I$(SDK) -I$(SDK)/common
WIN_LIBS := -lws2_32

.PHONY: all both windows clean install install-windows check-sdk

all: check-sdk $(TARGET)

both: all windows

windows: check-sdk $(WIN_TARGET)

check-sdk:
	@test -f "$(SDK)/scssdk_telemetry.h" || { \
	  echo "SDK headers not found under $(SDK)."; \
	  echo "Build with SDK=/path/to/scs_sdk"; \
	  exit 1; }

$(TARGET): $(SOURCES) include/etm_wire.h | $(BUILD)
	$(CXX) $(CXXFLAGS) $(LDFLAGS) -o $@ $(SOURCES) $(LDLIBS)

$(WIN_TARGET): $(SOURCES) include/etm_wire.h | $(BUILD)
	$(WIN_CXX) $(WIN_FLAGS) -shared -o $@ $(SOURCES) $(WIN_LIBS)

$(BUILD):
	mkdir -p $(BUILD)

# GAME_DIR must point at the install root, e.g.
#   make install GAME_DIR="$HOME/.steam/steam/steamapps/common/Euro Truck Simulator 2"
install: $(TARGET)
	@test -n "$(GAME_DIR)" || { echo "set GAME_DIR=<install root>"; exit 1; }
	mkdir -p "$(GAME_DIR)/bin/linux_x64/plugins"
	cp $(TARGET) "$(GAME_DIR)/bin/linux_x64/plugins/"
	@echo "installed to $(GAME_DIR)/bin/linux_x64/plugins/$(NAME).so"

# Under Proton the plugin goes beside the Windows executable, not the Linux one.
install-windows: $(WIN_TARGET)
	@test -n "$(GAME_DIR)" || { echo "set GAME_DIR=<install root>"; exit 1; }
	mkdir -p "$(GAME_DIR)/bin/win_x64/plugins"
	cp $(WIN_TARGET) "$(GAME_DIR)/bin/win_x64/plugins/"
	@echo "installed to $(GAME_DIR)/bin/win_x64/plugins/$(NAME).dll"

clean:
	rm -rf $(BUILD)
