CXX      ?= g++
CXXFLAGS ?= -O2 -g0
PACKAGES  = hyprland pixman-1 libdrm libinput libudev wayland-server xkbcommon cairo pangocairo hyprgraphics lua
FLAGS     = -std=c++26 -fPIC -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers \
            $(shell pkg-config --cflags $(PACKAGES))
SOURCES   = src/main.cpp src/titlebar.cpp src/input.cpp src/icons.cpp src/paint.cpp
BUILD    ?= build
TARGET    = $(BUILD)/mesh-titlebars.so

ifeq ($(CXX),g++)
# Unique symbols would keep the library mapped after Hyprland unloads it.
FLAGS += -fno-gnu-unique
endif

all: $(TARGET)

$(TARGET): $(SOURCES:src/%.cpp=$(BUILD)/%.o)
	@echo "  $@"
	@$(CXX) -shared $(LDFLAGS) $^ -o $@

$(BUILD)/%.o: src/%.cpp $(wildcard src/*.hpp)
	@mkdir -p $(BUILD)
	@echo "  $@"
	@$(CXX) $(CXXFLAGS) $(FLAGS) -c $< -o $@

# Paints a skin to a PNG without a compositor.
$(BUILD)/preview: src/preview.cpp src/paint.cpp src/paint.hpp
	@mkdir -p $(BUILD)
	@echo "  $@"
	@$(CXX) $(CXXFLAGS) -std=c++23 src/preview.cpp src/paint.cpp $(shell pkg-config --cflags --libs pangocairo) -o $@

preview: $(BUILD)/preview

clean:
	rm -rf $(BUILD)

.PHONY: all preview clean
